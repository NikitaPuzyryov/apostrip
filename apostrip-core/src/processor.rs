//! Thin pipeline wrapper around [`DynamicsChain`].
//!
//! The host may call `APOProcess` with any valid frame count. The chain works
//! on arbitrary blocks, so there is no re-framer and no block delay: the only
//! latency is the lookahead of the enabled stages.

use crate::chain::{ChainConfig, ChainMeters, DynamicsChain};
use crate::compressor::CompressorConfig;
use crate::gate::GateConfig;
use crate::hpf::HpfConfig;
use crate::limiter::LimiterConfig;
use crate::math::{db_to_lin, lin_to_db};

/// The DSP block size in milliseconds (kept for API compatibility; the chain
/// does not require it).
pub const FRAME_MS: u32 = 10;

/// Allocation budget for the lookahead stages, in milliseconds.
pub const MAX_LOOKAHEAD_MS: f32 = 20.0;

/// Convert milliseconds to samples at the given rate.
pub fn ms_to_samples(ms: f32, sample_rate: u32) -> usize {
    if !(ms.is_finite() && ms > 0.0) || sample_rate == 0 {
        return 0;
    }
    ((ms * sample_rate as f32) / 1000.0).round() as usize
}

/// Configuration for a locked stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessorConfig {
    pub sample_rate: u32,
    pub channels: usize,
    pub enabled: bool,
    pub hpf: HpfConfig,
    pub gate: GateConfig,
    pub comp: CompressorConfig,
    pub lim: LimiterConfig,
}

impl Default for ProcessorConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 1,
            enabled: true,
            hpf: HpfConfig::default(),
            gate: GateConfig::default(),
            comp: CompressorConfig::default(),
            lim: LimiterConfig::default(),
        }
    }
}

impl ProcessorConfig {
    pub fn sanitized(self) -> Self {
        Self {
            sample_rate: self.sample_rate.max(1_000),
            channels: self.channels.clamp(1, 2),
            enabled: self.enabled,
            hpf: self.hpf.sanitized(),
            gate: self.gate.sanitized(),
            comp: self.comp.sanitized(),
            lim: self.lim.sanitized(MAX_LOOKAHEAD_MS),
        }
    }

    pub fn chain_config(&self) -> ChainConfig {
        ChainConfig {
            enabled: self.enabled,
            hpf: self.hpf,
            gate: self.gate,
            comp: self.comp,
            lim: self.lim,
        }
    }
}

/// Measurements from the most recent `process` call.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcessorStats {
    pub input_peak: f32,
    pub output_peak: f32,
    pub input_rms_db: f32,
    pub output_rms_db: f32,
    pub input_peak_hold_db: f32,
    pub output_peak_hold_db: f32,
    pub gate_gain_db: f32,
    pub comp_gain_db: f32,
    pub limiter_gr_db: f32,
}

impl ProcessorStats {
    fn from_chain(meters: &ChainMeters) -> Self {
        Self {
            input_peak: db_to_lin(meters.in_peak_db[0]),
            output_peak: db_to_lin(meters.out_peak_db[0]),
            input_rms_db: meters.in_rms_db[0],
            output_rms_db: meters.out_rms_db[0],
            input_peak_hold_db: meters.in_peak_db[0],
            output_peak_hold_db: meters.out_peak_db[0],
            gate_gain_db: -meters.gate_gr_db,
            comp_gain_db: -meters.comp_gr_db,
            limiter_gr_db: meters.lim_gr_db,
        }
    }
}

/// The full per-stream DSP pipeline.
pub struct Processor {
    cfg: ProcessorConfig,
    channels: usize,
    chain: DynamicsChain,
    meters: ChainMeters,
}

impl Processor {
    pub fn new(config: ProcessorConfig) -> Self {
        let cfg = config.sanitized();
        let channels = cfg.channels;
        let chain = DynamicsChain::new(
            cfg.sample_rate as f32,
            channels,
            MAX_LOOKAHEAD_MS,
            cfg.chain_config(),
        );
        Self {
            cfg,
            channels,
            chain,
            meters: ChainMeters::default(),
        }
    }

    pub fn config(&self) -> ProcessorConfig {
        self.cfg
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frame_len(&self) -> usize {
        (self.cfg.sample_rate as usize / 100).max(1)
    }

    pub fn sample_rate(&self) -> u32 {
        self.cfg.sample_rate
    }

    pub fn is_enabled(&self) -> bool {
        self.cfg.enabled
    }

    /// Added latency in samples for the current enable state.
    pub fn latency_samples(&self) -> usize {
        if !self.cfg.enabled {
            return 0;
        }
        self.chain.latency_samples()
    }

    /// Added latency in 100 ns units, the unit used by
    /// `IAudioProcessingObject::GetLatency`.
    pub fn latency_100ns(&self) -> i64 {
        let samples = self.latency_samples() as i64;
        (samples * 10_000_000) / self.cfg.sample_rate.max(1) as i64
    }

    /// Enable or disable processing. Disabling produces a bit-exact copy.
    pub fn set_enabled(&mut self, enabled: bool) {
        if enabled != self.cfg.enabled {
            self.cfg.enabled = enabled;
            self.chain.set_config(self.cfg.chain_config());
            if enabled {
                self.chain.reset();
            }
        }
    }

    /// Update tunable parameters. Channel count and sample rate are fixed for
    /// the lifetime of a locked stream; changing them here is ignored.
    pub fn set_config(&mut self, config: &ProcessorConfig) {
        let cfg = config.sanitized();
        debug_assert_eq!(cfg.sample_rate, self.cfg.sample_rate);
        debug_assert_eq!(cfg.channels, self.channels);
        self.cfg = cfg;
        self.chain.set_config(cfg.chain_config());
    }

    /// Clear all filter and delay state. Does not allocate.
    pub fn reset(&mut self) {
        self.chain.reset();
        self.meters = ChainMeters::default();
    }

    /// Process an interleaved block of `input.len() / channels` frames.
    ///
    /// No allocation, no locks, no syscalls. `output` and `input` may be the
    /// same slice.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> ProcessorStats {
        let frames = input.len().min(output.len()) / self.channels;
        if frames == 0 {
            return ProcessorStats::from_chain(&self.meters);
        }
        let n = frames * self.channels;

        if !self.cfg.enabled {
            for i in 0..n {
                let x = input[i];
                output[i] = if x.is_finite() { x } else { 0.0 };
            }
            // Keep a minimal meter picture while bypassed.
            let mut peak = 0.0f32;
            let mut sum = 0.0f32;
            for &x in &output[..n] {
                peak = peak.max(x.abs());
                sum += x * x;
            }
            let rms = (sum / n as f32).sqrt();
            self.meters.in_peak_db = [lin_to_db(peak); 2];
            self.meters.out_peak_db = [lin_to_db(peak); 2];
            self.meters.in_rms_db = [lin_to_db(rms); 2];
            self.meters.out_rms_db = [lin_to_db(rms); 2];
            return ProcessorStats::from_chain(&self.meters);
        }

        // Sanitize at the boundary so a single non-finite host sample cannot
        // latch NaN into a biquad or envelope follower.
        for i in 0..n {
            let x = input[i];
            output[i] = if x.is_finite() { x } else { 0.0 };
        }
        self.chain.process(&mut output[..n], frames);
        self.meters = *self.chain.meters();
        ProcessorStats::from_chain(&self.meters)
    }

    pub fn chain(&self) -> &DynamicsChain {
        &self.chain
    }

    pub fn chain_mut(&mut self) -> &mut DynamicsChain {
        &mut self.chain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_is_bit_exact() {
        let mut processor = Processor::new(ProcessorConfig {
            enabled: false,
            ..ProcessorConfig::default()
        });
        let input: Vec<f32> = (0..1_000).map(|i| ((i as f32) * 0.05).sin()).collect();
        let mut output = vec![0.0f32; input.len()];
        processor.process(&input, &mut output);
        assert_eq!(output, input);
        assert_eq!(processor.latency_samples(), 0);
    }

    #[test]
    fn limiter_meter_is_positive_reduction() {
        let mut processor = Processor::new(ProcessorConfig {
            sample_rate: 48_000,
            channels: 1,
            gate: GateConfig {
                enabled: false,
                ..GateConfig::default()
            },
            comp: CompressorConfig {
                enabled: false,
                ..CompressorConfig::default()
            },
            lim: LimiterConfig {
                threshold_db: -1.0,
                ..LimiterConfig::default()
            },
            ..ProcessorConfig::default()
        });
        let input: Vec<f32> = (0..48_000)
            .map(|i| 1.5 * ((i as f32) * 2.0 * std::f32::consts::PI * 220.0 / 48_000.0).sin())
            .collect();
        let mut output = vec![0.0f32; input.len()];
        let stats = processor.process(&input, &mut output);
        assert!(
            stats.limiter_gr_db > 1.0,
            "limiter GR should be positive dB, got {}",
            stats.limiter_gr_db
        );
        let peak = output.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        assert!(peak <= db_to_lin(-1.0) * 1.001, "peak = {peak}");
    }

    #[test]
    fn non_finite_input_is_sanitized() {
        let mut processor = Processor::new(ProcessorConfig::default());
        let input = [f32::NAN, f32::INFINITY, -f32::INFINITY, 0.25];
        let mut output = [0.0f32; 4];
        processor.process(&input, &mut output);
        assert!(output.iter().all(|x| x.is_finite()), "{output:?}");
    }

    #[test]
    fn latency_is_reported_in_100ns() {
        let processor = Processor::new(ProcessorConfig {
            sample_rate: 48_000,
            ..ProcessorConfig::default()
        });
        let samples = processor.latency_samples();
        assert!(samples > 0);
        let expected = (samples as i64 * 10_000_000) / 48_000;
        assert_eq!(processor.latency_100ns(), expected);
    }
}
