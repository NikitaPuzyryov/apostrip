//! Portable settings and meter types for ApoStrip.
//!
//! The Windows APO stores these settings in a file-backed shared block and the
//! controller edits them; both feed the same [`apostrip_core::Processor`].
//! Keeping the plain-data types and the settings to processor mapping here
//! avoids duplicate definitions.
//!
//! This crate has no Windows dependencies.

use apostrip_core::{
    CompressorConfig, GateConfig, HpfConfig, HpfMode, LimiterConfig, ProcessorConfig,
};

pub mod lsp;
pub use lsp::{apply_lsp_port, is_settings_port, to_lsp_ports, LspPort, LspPorts};

/// Settings shared by the APO and controller. The Windows shared block stores
/// each field in an atomic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,

    // High-pass filter.
    pub hpf_enabled: bool,
    pub hpf_freq_hz: f32,
    /// 1 = 12 dB/oct, 2 = 24, 3 = 36, 4 = 48.
    pub hpf_slope: u32,
    /// 0 = Butterworth, 1 = Linkwitz-Riley.
    pub hpf_mode: u32,

    // Gate.
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub gate_zone_db: f32,
    pub gate_attack_ms: f32,
    pub gate_hold_ms: f32,
    pub gate_release_ms: f32,
    pub gate_reduction_db: f32,
    pub gate_makeup_db: f32,
    pub gate_lookahead_ms: f32,

    // Compressor.
    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_knee_db: f32,
    pub comp_attack_ms: f32,
    pub comp_hold_ms: f32,
    pub comp_release_ms: f32,
    pub comp_makeup_db: f32,
    pub comp_lookahead_ms: f32,

    // Limiter.
    pub lim_enabled: bool,
    pub lim_threshold_db: f32,
    pub lim_lookahead_ms: f32,
    pub lim_attack_ms: f32,
    pub lim_release_ms: f32,
    pub lim_knee_db: f32,
    pub lim_knee_smooth_db: f32,
    pub lim_linking: f32,
    /// 0..11, see [`apostrip_core::LimiterMode`].
    pub lim_mode: u32,
    pub lim_alr: bool,
    pub lim_alr_attack_ms: f32,
    pub lim_alr_release_ms: f32,
}

impl Default for Settings {
    /// Voice-tuned defaults, the preset shipped out of the box.
    fn default() -> Self {
        Self::voice_defaults()
    }
}

impl Settings {
    /// Voice preset: high-pass at 80 Hz, a gentle gate, a 3:1 compressor and a
    /// −1 dB limiter.
    pub fn voice_defaults() -> Self {
        Self {
            enabled: true,

            hpf_enabled: true,
            hpf_freq_hz: 80.0,
            hpf_slope: 2,
            hpf_mode: 0,

            gate_enabled: true,
            gate_threshold_db: -45.0,
            gate_zone_db: -6.0,
            gate_attack_ms: 2.0,
            gate_hold_ms: 0.0,
            gate_release_ms: 100.0,
            gate_reduction_db: -60.0,
            gate_makeup_db: 0.0,
            gate_lookahead_ms: 0.0,

            comp_enabled: true,
            comp_threshold_db: -18.0,
            comp_ratio: 3.0,
            comp_knee_db: -6.0,
            comp_attack_ms: 10.0,
            comp_hold_ms: 0.0,
            comp_release_ms: 120.0,
            comp_makeup_db: 0.0,
            comp_lookahead_ms: 0.0,

            lim_enabled: true,
            lim_threshold_db: -1.0,
            lim_lookahead_ms: 5.0,
            lim_attack_ms: 5.0,
            lim_release_ms: 5.0,
            lim_knee_db: 0.0,
            lim_knee_smooth_db: -5.0,
            lim_linking: 100.0,
            lim_mode: 0,
            lim_alr: false,
            lim_alr_attack_ms: 5.0,
            lim_alr_release_ms: 50.0,
        }
    }

    /// Every parameter at the LSP metadata default.
    pub fn lsp_defaults() -> Self {
        Self {
            enabled: true,

            hpf_enabled: true,
            hpf_freq_hz: 10_000.0,
            hpf_slope: 1,
            hpf_mode: 0,

            gate_enabled: true,
            gate_threshold_db: -24.0,
            gate_zone_db: -6.0,
            gate_attack_ms: 20.0,
            gate_hold_ms: 0.0,
            gate_release_ms: 100.0,
            gate_reduction_db: -24.0,
            gate_makeup_db: 0.0,
            gate_lookahead_ms: 0.0,

            comp_enabled: true,
            comp_threshold_db: -12.0,
            comp_ratio: 4.0,
            comp_knee_db: -6.0,
            comp_attack_ms: 20.0,
            comp_hold_ms: 0.0,
            comp_release_ms: 100.0,
            comp_makeup_db: 0.0,
            comp_lookahead_ms: 0.0,

            lim_enabled: true,
            lim_threshold_db: 0.0,
            lim_lookahead_ms: 5.0,
            lim_attack_ms: 5.0,
            lim_release_ms: 5.0,
            lim_knee_db: 0.0,
            lim_knee_smooth_db: -5.0,
            lim_linking: 100.0,
            lim_mode: 0,
            lim_alr: false,
            lim_alr_attack_ms: 5.0,
            lim_alr_release_ms: 50.0,
        }
    }

    /// Light music preset: lower high-pass, gate off, gentle compression.
    pub fn music_defaults() -> Self {
        Self {
            hpf_freq_hz: 40.0,
            gate_enabled: false,
            comp_threshold_db: -24.0,
            comp_ratio: 2.0,
            ..Self::voice_defaults()
        }
    }

    /// Quiet-microphone preset: the voice chain plus a wide-open gate and
    /// enough makeup gain that a low-output capsule is usable without any
    /// tuning. A fixed guess, so `calibrate` in the controller is the better
    /// path when the mic is at hand.
    pub fn quiet_mic_defaults() -> Self {
        Self {
            gate_threshold_db: -55.0,
            comp_threshold_db: -32.0,
            comp_ratio: 2.5,
            comp_makeup_db: 12.0,
            ..Self::voice_defaults()
        }
    }

    /// Clamp to values that cannot produce non-finite DSP math. Non-finite
    /// input (a corrupt mapping, a buggy writer) falls back to the default for
    /// that field rather than propagating NaN into the DSP state.
    pub fn sanitized(self) -> Self {
        let d = Settings::default();
        let fix = |value: f32, fallback: f32| if value.is_finite() { value } else { fallback };

        Self {
            enabled: self.enabled,

            hpf_enabled: self.hpf_enabled,
            hpf_freq_hz: fix(self.hpf_freq_hz, d.hpf_freq_hz).clamp(20.0, 20_000.0),
            hpf_slope: self.hpf_slope.clamp(1, 4),
            hpf_mode: if self.hpf_mode == 1 { 1 } else { 0 },

            gate_enabled: self.gate_enabled,
            gate_threshold_db: fix(self.gate_threshold_db, d.gate_threshold_db).clamp(-96.0, 0.0),
            gate_zone_db: fix(self.gate_zone_db, d.gate_zone_db).clamp(-60.0, 0.0),
            gate_attack_ms: fix(self.gate_attack_ms, d.gate_attack_ms).clamp(0.0, 2000.0),
            gate_hold_ms: fix(self.gate_hold_ms, d.gate_hold_ms).clamp(0.0, 1000.0),
            gate_release_ms: fix(self.gate_release_ms, d.gate_release_ms).clamp(0.0, 5000.0),
            gate_reduction_db: fix(self.gate_reduction_db, d.gate_reduction_db).clamp(-72.0, 72.0),
            gate_makeup_db: fix(self.gate_makeup_db, d.gate_makeup_db).clamp(-60.0, 60.0),
            gate_lookahead_ms: fix(self.gate_lookahead_ms, d.gate_lookahead_ms).clamp(0.0, 20.0),

            comp_enabled: self.comp_enabled,
            comp_threshold_db: fix(self.comp_threshold_db, d.comp_threshold_db).clamp(-60.0, 0.0),
            comp_ratio: fix(self.comp_ratio, d.comp_ratio).clamp(1.0, 100.0),
            comp_knee_db: fix(self.comp_knee_db, d.comp_knee_db).clamp(-24.0, 0.0),
            comp_attack_ms: fix(self.comp_attack_ms, d.comp_attack_ms).clamp(0.0, 2000.0),
            comp_hold_ms: fix(self.comp_hold_ms, d.comp_hold_ms).clamp(0.0, 1000.0),
            comp_release_ms: fix(self.comp_release_ms, d.comp_release_ms).clamp(0.0, 5000.0),
            comp_makeup_db: fix(self.comp_makeup_db, d.comp_makeup_db).clamp(-60.0, 60.0),
            comp_lookahead_ms: fix(self.comp_lookahead_ms, d.comp_lookahead_ms).clamp(0.0, 20.0),

            lim_enabled: self.lim_enabled,
            lim_threshold_db: fix(self.lim_threshold_db, d.lim_threshold_db).clamp(-48.0, 0.0),
            lim_lookahead_ms: fix(self.lim_lookahead_ms, d.lim_lookahead_ms).clamp(0.1, 20.0),
            lim_attack_ms: fix(self.lim_attack_ms, d.lim_attack_ms).clamp(0.25, 20.0),
            lim_release_ms: fix(self.lim_release_ms, d.lim_release_ms).clamp(0.25, 20.0),
            lim_knee_db: fix(self.lim_knee_db, d.lim_knee_db).clamp(-12.0, 12.0),
            lim_knee_smooth_db: fix(self.lim_knee_smooth_db, d.lim_knee_smooth_db)
                .clamp(-48.0, 0.0),
            lim_linking: fix(self.lim_linking, d.lim_linking).clamp(0.0, 100.0),
            lim_mode: self.lim_mode.min(11),
            lim_alr: self.lim_alr,
            lim_alr_attack_ms: fix(self.lim_alr_attack_ms, d.lim_alr_attack_ms).clamp(0.1, 200.0),
            lim_alr_release_ms: fix(self.lim_alr_release_ms, d.lim_alr_release_ms)
                .clamp(10.0, 1000.0),
        }
    }
}

/// Meter snapshot read by a frontend.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meters {
    pub in_peak_l_db: f32,
    pub in_peak_r_db: f32,
    pub out_peak_l_db: f32,
    pub out_peak_r_db: f32,
    pub in_rms_l_db: f32,
    pub in_rms_r_db: f32,
    pub out_rms_l_db: f32,
    pub out_rms_r_db: f32,
    pub gate_gr_db: f32,
    pub comp_gr_db: f32,
    pub lim_gr_db: f32,
    pub gate_open: bool,
    pub comp_active: bool,
    pub lim_active: bool,
}

impl Meters {
    /// A meter snapshot for a silent block (peaks at the floor, all stages
    /// idle). `Default` cannot be used for this because zero means 0 dBFS.
    pub fn silent() -> Self {
        Self {
            in_peak_l_db: -120.0,
            in_peak_r_db: -120.0,
            out_peak_l_db: -120.0,
            out_peak_r_db: -120.0,
            in_rms_l_db: -120.0,
            in_rms_r_db: -120.0,
            out_rms_l_db: -120.0,
            out_rms_r_db: -120.0,
            gate_gr_db: 0.0,
            comp_gr_db: 0.0,
            lim_gr_db: 0.0,
            gate_open: false,
            comp_active: false,
            lim_active: false,
        }
    }
}

/// The settings to DSP mapping used by the APO.
///
/// Channel count and sample rate are fixed for the lifetime of a locked APO
/// stream, so they are supplied separately.
pub fn to_processor_config(sample_rate: u32, channels: usize, s: &Settings) -> ProcessorConfig {
    let s = s.sanitized();
    ProcessorConfig {
        sample_rate,
        channels,
        enabled: s.enabled,
        hpf: HpfConfig {
            enabled: s.hpf_enabled,
            freq_hz: s.hpf_freq_hz,
            slope: s.hpf_slope,
            mode: if s.hpf_mode == 1 {
                HpfMode::LinkwitzRiley
            } else {
                HpfMode::Butterworth
            },
        },
        gate: GateConfig {
            enabled: s.gate_enabled,
            threshold_db: s.gate_threshold_db,
            zone_db: s.gate_zone_db,
            attack_ms: s.gate_attack_ms,
            hold_ms: s.gate_hold_ms,
            release_ms: s.gate_release_ms,
            reduction_db: s.gate_reduction_db,
            makeup_db: s.gate_makeup_db,
            lookahead_ms: s.gate_lookahead_ms,
        },
        comp: CompressorConfig {
            enabled: s.comp_enabled,
            threshold_db: s.comp_threshold_db,
            ratio: s.comp_ratio,
            knee_db: s.comp_knee_db,
            attack_ms: s.comp_attack_ms,
            hold_ms: s.comp_hold_ms,
            release_ms: s.comp_release_ms,
            makeup_db: s.comp_makeup_db,
            lookahead_ms: s.comp_lookahead_ms,
        },
        lim: LimiterConfig {
            enabled: s.lim_enabled,
            threshold_db: s.lim_threshold_db,
            lookahead_ms: s.lim_lookahead_ms,
            attack_ms: s.lim_attack_ms,
            release_ms: s.lim_release_ms,
            knee_db: s.lim_knee_db,
            knee_smooth_db: s.lim_knee_smooth_db,
            linking: s.lim_linking,
            mode: s.lim_mode,
            alr: s.lim_alr,
            alr_attack_ms: s.lim_alr_attack_ms,
            alr_release_ms: s.lim_alr_release_ms,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_map_to_expected_processor_config() {
        let cfg = to_processor_config(48_000, 2, &Settings::default());
        assert_eq!(cfg.sample_rate, 48_000);
        assert_eq!(cfg.channels, 2);
        assert!(cfg.enabled);
        assert!(cfg.hpf.enabled);
        assert_eq!(cfg.hpf.freq_hz, 80.0);
        assert!(cfg.gate.enabled);
        assert!(cfg.comp.enabled);
        assert!(cfg.lim.enabled);
        assert_eq!(cfg.lim.mode, 0);
    }

    #[test]
    fn non_finite_and_out_of_range_values_are_sanitized() {
        let s = Settings {
            hpf_freq_hz: f32::NAN,
            gate_threshold_db: 30.0,
            comp_ratio: 0.0,
            lim_lookahead_ms: 1.0e9,
            lim_mode: 99,
            hpf_slope: 0,
            hpf_mode: 7,
            ..Settings::default()
        };
        let s = s.sanitized();
        assert_eq!(s.hpf_freq_hz, 80.0);
        assert_eq!(s.gate_threshold_db, 0.0);
        assert_eq!(s.comp_ratio, 1.0);
        assert_eq!(s.lim_lookahead_ms, 20.0);
        assert_eq!(s.lim_mode, 11);
        assert_eq!(s.hpf_slope, 1);
        assert_eq!(s.hpf_mode, 0);
    }

    #[test]
    fn mapped_config_is_accepted_by_processor() {
        let cfg = to_processor_config(48_000, 2, &Settings::default());
        let mut p = apostrip_core::Processor::new(cfg);
        let input = vec![0.0f32; 2 * 480];
        let mut output = vec![0.0f32; input.len()];
        p.process(&input, &mut output);
        assert!(output.iter().all(|x| x.is_finite()));
    }

    #[test]
    fn presets_are_all_sanitized() {
        for preset in [
            Settings::voice_defaults(),
            Settings::lsp_defaults(),
            Settings::music_defaults(),
            Settings::quiet_mic_defaults(),
        ] {
            assert_eq!(preset.sanitized(), preset);
        }
    }
}
