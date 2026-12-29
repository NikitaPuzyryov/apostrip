//! LSP LV2 chain adapter for the APO.
//!
//! It exposes the same small surface as `apostrip_core::Processor`, so the APO can
//! switch between the Rust port and the real LSP plugins without changing its
//! real-time call sites.  Construction happens off the real-time thread; the
//! steady-state `process` path only writes existing port buffers, runs the
//! plugins, and reads their meter ports.

use std::path::{Path, PathBuf};

use apostrip_core::{lin_to_db, ProcessorStats};
use apostrip_settings::{is_settings_port, to_lsp_ports, Settings};
use lsp_host::dsp::{Chain, Lv2Library};
use lsp_meta::{PluginKind, PortDirection};
use shared::{SharedBlock, LSP_PORT_SLOTS, LSP_SNAPSHOT_VALUES};

#[derive(Debug)]
pub struct LspError {
    pub code: u32,
    #[allow(dead_code)]
    pub message: String,
}

impl LspError {
    fn new(code: u32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub struct LspProcessor {
    chain: Chain,
    channels: usize,
    sample_rate: u32,
    enabled: bool,
    settings: Settings,
    /// Latency reported at lock time (and refreshed after each processed block).
    latency: usize,
    stats: ProcessorStats,
    last_lsp_generation: u64,
}

#[allow(dead_code)]
impl LspProcessor {
    pub fn new(
        settings: &Settings,
        sample_rate: u32,
        channels: usize,
        max_frames: usize,
    ) -> Result<Self, LspError> {
        if channels == 0 || channels > 2 {
            return Err(LspError::new(
                1,
                format!("LSP chain supports 1 or 2 channels, got {channels}"),
            ));
        }
        let (dll, bundle) = runtime_paths()?;
        let lib = Lv2Library::load(&dll)
            .map_err(|e| LspError::new(2, format!("load {}: {e}", dll.display())))?;
        let mut chain = Chain::new(lib, sample_rate, channels, max_frames.max(1), &bundle)
            .map_err(|e| LspError::new(3, format!("instantiate LSP chain: {e}")))?;

        let ports = to_lsp_ports(settings);
        for port in ports.iter() {
            chain.set_port(port.kind, port.symbol, port.value);
        }
        chain
            .probe_latency(max_frames.clamp(1, 512))
            .map_err(|e| LspError::new(4, format!("LSP latency probe: {e}")))?;

        let enabled = settings.enabled;
        let latency = if enabled {
            chain.latency_samples() as usize
        } else {
            0
        };
        Ok(Self {
            chain,
            channels,
            sample_rate,
            enabled,
            settings: settings.sanitized(),
            latency,
            stats: ProcessorStats::default(),
            last_lsp_generation: 0,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn latency_samples(&self) -> usize {
        if self.enabled {
            self.latency
        } else {
            0
        }
    }

    pub fn latency_100ns(&self) -> i64 {
        (self.latency_samples() as i64 * 10_000_000) / self.sample_rate.max(1) as i64
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled != self.enabled {
            self.enabled = enabled;
            // Both directions reset the envelopes; a re-enabled chain starts
            // from a known state instead of replaying the last silence.
            self.chain.reset();
            if !enabled {
                self.stats = ProcessorStats::default();
            }
        }
    }

    /// Apply live tunable parameters.  No allocation and no latency probe on
    /// this path: the engine only reads `GetLatency` when the stream starts.
    pub fn set_config(&mut self, settings: &Settings) {
        if settings.enabled != self.enabled {
            self.set_enabled(settings.enabled);
        }
        self.settings = settings.sanitized();
        let ports = to_lsp_ports(settings);
        for port in ports.iter() {
            self.chain.set_port(port.kind, port.symbol, port.value);
        }
    }

    /// Re-run the latency probe after the plugin-only ports were applied.
    /// `LockForProcess` calls this once; the process callback only updates the
    /// cached value from the running chain.
    pub fn refresh_latency(&mut self, max_frames: usize) {
        if self.chain.probe_latency(max_frames.clamp(1, 512)).is_ok() {
            self.latency = self.chain.latency_samples() as usize;
        }
    }

    pub fn reset(&mut self) {
        self.chain.reset();
        self.stats = ProcessorStats::default();
    }

    /// Publish every control port of the shadow chain to the shared snapshot.
    /// This makes the full plugin state available to the controller's save
    /// path and to other frontends.
    pub fn publish_full_state(&mut self, block: &SharedBlock) {
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        for plugin in self.chain.plugins() {
            let stage = stage_index(plugin.meta().kind);
            for port in plugin
                .meta()
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.is_control())
            {
                let slot = stage * LSP_PORT_SLOTS + port.index as usize;
                if slot < values.len() {
                    values[slot] = plugin.port_value(port.symbol).unwrap_or(port.default);
                }
            }
        }
        if block.write_lsp_ports(&values, self.channels as u32) {
            self.last_lsp_generation = block.lsp_generation();
        }
    }

    /// Apply the LSP-only control ports from a changed shared snapshot. The
    /// ApoStrip-owned ports stay driven by [`Self::set_config`], so stage toggles
    /// and presets cannot be overwritten by a stale snapshot. A snapshot written
    /// for the other channel layout is ignored: its raw port indices would map
    /// to different controls.
    pub fn apply_full_state(&mut self, block: &SharedBlock) {
        let generation = block.lsp_generation();
        if generation == self.last_lsp_generation {
            return;
        }
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        if !block.read_lsp_ports(&mut values, self.channels as u32) {
            return;
        }
        for kind in PluginKind::ALL {
            let meta = {
                let Some(plugin) = self.chain.plugin(kind) else {
                    continue;
                };
                plugin.meta()
            };
            let stage = stage_index(kind);
            for port in meta
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.is_control())
            {
                if is_settings_port(kind, port.symbol) {
                    continue;
                }
                let slot = stage * LSP_PORT_SLOTS + port.index as usize;
                if slot >= values.len() {
                    continue;
                }
                let value = values[slot];
                if value.is_finite() {
                    self.chain.set_port(kind, port.symbol, value);
                }
            }
        }
        self.last_lsp_generation = generation;
    }

    /// Process an interleaved block.  No allocation, locks, or syscalls.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> ProcessorStats {
        let frames = input.len().min(output.len()) / self.channels;
        if frames == 0 {
            return self.stats;
        }
        let n = frames * self.channels;

        if !self.enabled {
            for i in 0..n {
                let x = input[i];
                output[i] = if x.is_finite() { x } else { 0.0 };
            }
            self.stats = measure(&output[..n], &output[..n]);
            return self.stats;
        }

        if self.chain.process(input, output, frames).is_err() {
            // A buffer-contract error must not take down the audio path.
            output[..n].copy_from_slice(&input[..n]);
        }
        self.latency = self.chain.latency_samples() as usize;
        self.stats = measure(&input[..n], &output[..n]);
        if self.settings.gate_enabled {
            self.stats.gate_gain_db = meter_gain_db(&self.chain, PluginKind::Gate, "rlm");
        }
        if self.settings.comp_enabled {
            self.stats.comp_gain_db = meter_gain_db(&self.chain, PluginKind::Compressor, "rlm");
        }
        if self.settings.lim_enabled {
            self.stats.limiter_gr_db = -meter_gain_db(&self.chain, PluginKind::Limiter, "grlm");
        }
        self.stats
    }
}

fn measure(input: &[f32], output: &[f32]) -> ProcessorStats {
    let (in_peak, in_rms) = peak_rms(input);
    let (out_peak, out_rms) = peak_rms(output);
    ProcessorStats {
        input_peak: in_peak,
        output_peak: out_peak,
        input_rms_db: lin_to_db(in_rms),
        output_rms_db: lin_to_db(out_rms),
        input_peak_hold_db: lin_to_db(in_peak),
        output_peak_hold_db: lin_to_db(out_peak),
        gate_gain_db: 0.0,
        comp_gain_db: 0.0,
        limiter_gr_db: 0.0,
    }
}

fn peak_rms(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut peak = 0.0f32;
    let mut sum = 0.0f32;
    for &x in samples {
        let a = x.abs();
        if a > peak {
            peak = a;
        }
        sum += x * x;
    }
    (peak, (sum / samples.len() as f32).sqrt())
}

fn stage_index(kind: PluginKind) -> usize {
    match kind {
        PluginKind::Hpf => 0,
        PluginKind::Gate => 1,
        PluginKind::Compressor => 2,
        PluginKind::Limiter => 3,
    }
}

fn meter_gain_db(chain: &Chain, kind: PluginKind, symbol: &str) -> f32 {
    let value = chain
        .plugin(kind)
        .and_then(|p| p.port_value(symbol))
        .unwrap_or(1.0);
    if value <= 1e-9 {
        -120.0
    } else {
        lin_to_db(value).clamp(-120.0, 60.0)
    }
}

fn runtime_paths() -> Result<(PathBuf, PathBuf), LspError> {
    let dll_name = "lsp-plugins-lv2.dll";
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(program_data) = std::env::var_os("ProgramData") {
        let root = PathBuf::from(program_data).join("ApoStrip").join("lsp");
        candidates.push(root.join("current").join(dll_name));
        candidates.push(root.join("1.2.38").join(dll_name));
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(program_files)
                .join("Common Files")
                .join("LV2")
                .join("lsp-plugins.lv2")
                .join(dll_name),
        );
    }
    for dll in candidates {
        if dll.is_file() {
            let bundle = dll.parent().unwrap_or(Path::new(".")).to_path_buf();
            return Ok((dll, bundle));
        }
    }
    Err(LspError::new(
        0,
        "no LSP DSP DLL in %ProgramData%\\ApoStrip\\lsp or Program Files\\Common Files\\LV2",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use apostrip_settings::Settings;
    use shared::{SharedBlock, LSP_PORT_SLOTS, LSP_SNAPSHOT_VALUES};

    #[test]
    fn snapshot_applies_lsp_only_ports_and_leaves_apostrip_ports() {
        let Ok(mut processor) = LspProcessor::new(&Settings::default(), 48_000, 1, 512) else {
            eprintln!("skipping: the installed LSP runtime is not available");
            return;
        };
        let block = Box::new(SharedBlock::default());
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        let gate_stage = stage_index(PluginKind::Gate);
        let gate = lsp_meta::plugin(PluginKind::Gate, lsp_meta::Variant::Mono);
        let cdw = gate.port("cdw").expect("gate cdw");
        let gt = gate.port("gt").expect("gate gt");
        values[gate_stage * LSP_PORT_SLOTS + cdw.index as usize] = 0.75;
        values[gate_stage * LSP_PORT_SLOTS + gt.index as usize] = 0.5;
        assert!(block.write_lsp_ports(&values, 1));

        processor.apply_full_state(&block);
        let plugin = processor.chain.plugin(PluginKind::Gate).expect("gate");
        assert!((plugin.port_value("cdw").unwrap() - 0.75).abs() < 1e-6);
        // `gt` belongs to Settings and must not be taken from the snapshot.
        let expected = to_lsp_ports(&Settings::default())
            .get(PluginKind::Gate, "gt")
            .expect("mapped gt");
        assert!((plugin.port_value("gt").unwrap() - expected).abs() < 1e-6);
        // A stale snapshot's zeroed `ft` slot must not flip the ApoStrip HPF
        // stage to a low-pass filter.
        let hpf = processor.chain.plugin(PluginKind::Hpf).expect("hpf");
        assert_eq!(hpf.port_value("ft"), Some(1.0));
    }

    #[test]
    fn snapshot_for_other_channel_layout_is_ignored() {
        let Ok(mut processor) = LspProcessor::new(&Settings::default(), 48_000, 1, 512) else {
            eprintln!("skipping: the installed LSP runtime is not available");
            return;
        };
        let block = Box::new(SharedBlock::default());
        let gate_stage = stage_index(PluginKind::Gate);
        let gate = lsp_meta::plugin(PluginKind::Gate, lsp_meta::Variant::Mono);
        let cdw = gate.port("cdw").expect("gate cdw");
        let slot = gate_stage * LSP_PORT_SLOTS + cdw.index as usize;
        let before = processor
            .chain
            .plugin(PluginKind::Gate)
            .and_then(|plugin| plugin.port_value("cdw"))
            .expect("gate cdw");

        // The same raw index written for a stereo chain must not reach a mono chain.
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        values[slot] = 0.25;
        assert!(block.write_lsp_ports(&values, 2));
        processor.apply_full_state(&block);

        let after = processor
            .chain
            .plugin(PluginKind::Gate)
            .and_then(|plugin| plugin.port_value("cdw"))
            .expect("gate cdw");
        assert!((after - before).abs() < 1e-6);
        assert_eq!(block.lsp_channels(), 2);
    }
}
