//! Noise gate, ported from `lsp-dsp-units` `src/main/dynamics/Gate.cpp`.
//!
//! Original: Copyright (C) Linux Studio Plugins Project <https://lsp-plug.in/>
//! SPDX-License-Identifier: LGPL-3.0-or-later
//!
//! The envelope is a peak follower with separate attack and release time
//! constants, a hold counter and a hysteresis state machine. The gain applied
//! to the signal is a cubic Hermite curve in the log domain, exactly like
//! LSP's `gate_x1_gain`.

use crate::biquad::{cubic, hermite_cubic};
use crate::math::{ballistic_coeff, db_to_lin, lin_to_db, ms_to_samples_allow_zero};

/// Maximum lookahead supported by the gate delay line, in milliseconds.
pub const MAX_LOOKAHEAD_MS: f32 = 20.0;

/// User-visible gate parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateConfig {
    pub enabled: bool,
    /// Open threshold in dBFS (linear amplitude `db_to_lin`).
    pub threshold_db: f32,
    /// Hysteresis zone in dB: the gate closes again `zone` dB below the
    /// threshold. Negative, so the close point is below the open point.
    pub zone_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    /// Closed-state attenuation in dB (negative).
    pub reduction_db: f32,
    pub makeup_db: f32,
    pub lookahead_ms: f32,
}

impl Default for GateConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -45.0,
            zone_db: -6.0,
            attack_ms: 2.0,
            hold_ms: 150.0,
            release_ms: 250.0,
            reduction_db: -60.0,
            makeup_db: 0.0,
            lookahead_ms: 0.0,
        }
    }
}

impl GateConfig {
    pub fn sanitized(self) -> Self {
        let finite_or = |value: f32, fallback: f32| {
            if value.is_finite() {
                value
            } else {
                fallback
            }
        };
        Self {
            enabled: self.enabled,
            threshold_db: finite_or(self.threshold_db, -45.0).clamp(-96.0, 0.0),
            zone_db: finite_or(self.zone_db, -6.0).clamp(-60.0, 0.0),
            attack_ms: finite_or(self.attack_ms, 2.0).clamp(0.0, 2000.0),
            hold_ms: finite_or(self.hold_ms, 150.0).clamp(0.0, 1000.0),
            release_ms: finite_or(self.release_ms, 250.0).clamp(0.0, 5000.0),
            reduction_db: finite_or(self.reduction_db, -60.0).clamp(-72.0, 72.0),
            makeup_db: finite_or(self.makeup_db, 0.0).clamp(-60.0, 60.0),
            lookahead_ms: finite_or(self.lookahead_ms, 0.0).clamp(0.0, MAX_LOOKAHEAD_MS),
        }
    }
}

/// Gain curve (LSP's `gate_knee_t` for one threshold/zone pair).
#[derive(Clone, Copy, Debug)]
struct Curve {
    start: f32,
    end: f32,
    gain_start: f32,
    gain_end: f32,
    herm: [f32; 4],
}

impl Curve {
    const IDENTITY: Self = Self {
        start: 0.0,
        end: 0.0,
        gain_start: 1.0,
        gain_end: 1.0,
        herm: [0.0; 4],
    };

    fn build(threshold: f32, zone: f32, reduction: f32) -> Self {
        let threshold = threshold.max(1.0e-9);
        let start = (threshold * zone).max(1.0e-9);
        let end = threshold;
        let gain_start = if reduction <= 1.0 { reduction } else { 1.0 };
        let gain_end = if reduction <= 1.0 {
            1.0
        } else {
            1.0 / reduction
        };
        let mut herm = [0.0f32; 4];
        hermite_cubic(
            &mut herm,
            start.ln(),
            gain_start.max(1.0e-9).ln(),
            0.0,
            end.ln(),
            gain_end.max(1.0e-9).ln(),
            0.0,
        );
        Self {
            start,
            end,
            gain_start,
            gain_end,
            herm,
        }
    }

    /// LSP `gate_x1_gain`: envelope in, linear gain out.
    #[inline]
    fn gain(&self, x: f32) -> f32 {
        let x = x.abs();
        if x <= self.start {
            self.gain_start
        } else if x >= self.end {
            self.gain_end
        } else {
            cubic(&self.herm, x.ln()).exp()
        }
    }
}

pub struct Gate {
    cfg: GateConfig,
    sample_rate: f32,
    channels: usize,

    tau_attack: f32,
    tau_release: f32,
    hold_samples: u32,

    curve: Curve,
    /// `false` = closed/holding state, `true` = open state.
    open: bool,

    envelope: f32,
    peak: f32,
    hold_counter: u32,

    makeup_lin: f32,

    delay: Vec<f32>,
    delay_len: usize,
    delay_pos: usize,

    min_gain: f32,
}

/// Static gain in dB the gate curve applies at `input_db`, for the UI.
/// Ignores ballistics and the current open/closed state.
pub fn curve_gain_db(cfg: GateConfig, input_db: f32) -> f32 {
    let cfg = cfg.sanitized();
    let open = db_to_lin(cfg.threshold_db);
    let close = db_to_lin(cfg.threshold_db + cfg.zone_db);
    let zone = (close / open.max(1.0e-9)).clamp(1.0e-6, 1.0);
    let reduction = db_to_lin(cfg.reduction_db);
    let curve = Curve::build(open, zone, reduction);
    lin_to_db(curve.gain(db_to_lin(input_db)) * db_to_lin(cfg.makeup_db))
}

impl Gate {
    pub fn new(sample_rate: f32, channels: usize, cfg: GateConfig) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let cfg = cfg.sanitized();
        let channels = channels.clamp(1, 2);
        let ring_frames = ms_to_samples_allow_zero(MAX_LOOKAHEAD_MS, sample_rate) + 1;
        let mut gate = Self {
            cfg,
            sample_rate,
            channels,
            tau_attack: 1.0,
            tau_release: 1.0,
            hold_samples: 0,
            curve: Curve::IDENTITY,
            open: false,
            envelope: 0.0,
            peak: 0.0,
            hold_counter: 0,
            makeup_lin: 1.0,
            delay: vec![0.0; ring_frames * channels],
            delay_len: 0,
            delay_pos: 0,
            min_gain: 1.0,
        };
        gate.rebuild();
        gate
    }

    pub fn config(&self) -> GateConfig {
        self.cfg
    }

    pub fn set_config(&mut self, cfg: GateConfig) {
        let cfg = cfg.sanitized();
        if cfg == self.cfg {
            return;
        }
        self.cfg = cfg;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let cfg = self.cfg;
        self.tau_attack = ballistic_coeff(cfg.attack_ms, self.sample_rate);
        self.tau_release = ballistic_coeff(cfg.release_ms, self.sample_rate);
        self.hold_samples = ms_to_samples_allow_zero(cfg.hold_ms, self.sample_rate) as u32;
        self.makeup_lin = db_to_lin(cfg.makeup_db);

        let open = db_to_lin(cfg.threshold_db);
        let close = db_to_lin(cfg.threshold_db + cfg.zone_db);
        let zone = (close / open.max(1.0e-9)).clamp(1.0e-6, 1.0);
        let reduction = db_to_lin(cfg.reduction_db);
        self.curve = Curve::build(open, zone, reduction);

        let ring_frames = self.delay.len() / self.channels.max(1);
        self.delay_len = ms_to_samples_allow_zero(cfg.lookahead_ms, self.sample_rate)
            .min(ring_frames.saturating_sub(1));
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.peak = 0.0;
        self.hold_counter = 0;
        self.open = false;
        self.delay.fill(0.0);
        self.delay_pos = 0;
        self.min_gain = 1.0;
    }

    /// Current linear gate gain, before makeup.
    pub fn gain(&self) -> f32 {
        self.curve.gain(self.envelope)
    }

    /// Gain curve evaluated at an arbitrary envelope level, for the UI.
    pub fn gain_at(&self, envelope: f32) -> f32 {
        self.curve.gain(envelope)
    }

    /// Envelope value in linear amplitude.
    pub fn envelope(&self) -> f32 {
        self.envelope
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Lookahead in samples (the audio delay this stage introduces).
    pub fn lookahead_samples(&self) -> usize {
        if self.cfg.enabled {
            self.delay_len
        } else {
            0
        }
    }

    /// Process interleaved samples in place. Returns the peak gain reduction
    /// in positive dB over the block.
    pub fn process(&mut self, buf: &mut [f32], frames: usize) -> f32 {
        if !self.cfg.enabled || self.channels == 0 {
            self.min_gain = 1.0;
            return 0.0;
        }
        let frames = frames.min(buf.len() / self.channels);
        if frames == 0 {
            return 0.0;
        }
        let mut min_gain = 1.0f32;
        let ring_frames = self.delay.len() / self.channels;

        for frame in 0..frames {
            let base = frame * self.channels;

            // Stereo-linked peak detector.
            let mut peak_input = 0.0f32;
            for ch in 0..self.channels {
                let sample = buf[base + ch];
                if sample.is_finite() {
                    let magnitude = sample.abs();
                    if magnitude > peak_input {
                        peak_input = magnitude;
                    }
                }
            }

            // LSP Gate::process ballistics. Release is the detector's
            // one-pole time constant, not a separate hold: the gain stays at
            // unity until the envelope falls through the threshold and then
            // follows the LSP knee curve.
            let d = peak_input - self.envelope;
            if d < 0.0 {
                if self.hold_counter > 0 {
                    self.hold_counter -= 1;
                } else {
                    self.envelope += self.tau_release * d;
                    self.peak = self.envelope;
                }
            } else {
                self.envelope += self.tau_attack * d;
                if self.envelope > self.peak {
                    self.peak = self.envelope;
                    self.hold_counter = self.hold_samples;
                }
            }

            // Hysteresis across the knee: open above `end`, close below `start`.
            if self.envelope > self.curve.end {
                self.open = true;
            } else if self.envelope < self.curve.start {
                self.open = false;
            }

            let compression = self.curve.gain(self.envelope);
            if compression < min_gain {
                min_gain = compression;
            }
            let gain = compression * self.makeup_lin;

            if self.delay_len == 0 {
                for ch in 0..self.channels {
                    buf[base + ch] *= gain;
                }
            } else {
                let read_frame = (self.delay_pos + ring_frames - self.delay_len) % ring_frames;
                for ch in 0..self.channels {
                    let write = self.delay_pos * self.channels + ch;
                    let read = read_frame * self.channels + ch;
                    let delayed = self.delay[read];
                    self.delay[write] = buf[base + ch];
                    buf[base + ch] = delayed * gain;
                }
                self.delay_pos = (self.delay_pos + 1) % ring_frames;
            }
        }

        self.min_gain = min_gain;
        (-lin_to_db(min_gain)).max(0.0)
    }

    /// Peak gain reduction of the last block, positive dB.
    pub fn gain_reduction_db(&self) -> f32 {
        (-lin_to_db(self.min_gain)).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn run(gate: &mut Gate, amplitude: f32, frames: usize) -> f32 {
        let mut buf = vec![amplitude; frames];
        gate.process(&mut buf, frames);
        buf.iter().fold(0.0f32, |acc, x| acc.max(x.abs()))
    }

    #[test]
    fn opens_on_signal_and_closes_on_silence() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -40.0,
                zone_db: -6.0,
                attack_ms: 0.0,
                release_ms: 10.0,
                hold_ms: 0.0,
                ..GateConfig::default()
            },
        );
        let loud = run(&mut gate, 0.5, 4_800);
        assert!(loud > 0.1, "loud output = {loud}");
        let silence = run(&mut gate, 0.0, 48_000);
        assert!(silence < 0.01, "silence output = {silence}");
    }

    #[test]
    fn hysteresis_holds_the_gate_open() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -20.0,
                zone_db: -12.0,
                attack_ms: 0.0,
                release_ms: 1.0,
                hold_ms: 0.0,
                ..GateConfig::default()
            },
        );
        // Open the gate well above the threshold.
        run(&mut gate, 0.5, 1_000);
        assert!(gate.is_open());
        // Drop to a level between the close and open thresholds: stays open.
        run(&mut gate, 0.2, 10_000);
        assert!(gate.is_open(), "envelope = {}", gate.envelope());
        // Drop below the close threshold: closes.
        run(&mut gate, 0.01, 48_000);
        assert!(!gate.is_open(), "envelope = {}", gate.envelope());
    }

    #[test]
    fn zero_hold_closes_within_the_release_time() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -24.0,
                zone_db: -6.0,
                attack_ms: 0.0,
                release_ms: 50.0,
                hold_ms: 0.0,
                reduction_db: -60.0,
                ..GateConfig::default()
            },
        );
        // Sit just above the threshold, then drop to silence.
        run(&mut gate, 0.06, 2_400);
        run(&mut gate, 0.0, 4_800); // 100 ms
        assert!(
            gate.gain() < 0.01,
            "gate still open after 100 ms with 50 ms release: gain = {}",
            gate.gain()
        );
        assert!(!gate.is_open());
    }

    #[test]
    fn hold_keeps_gain_up() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -30.0,
                attack_ms: 0.0,
                release_ms: 0.0,
                hold_ms: 50.0,
                ..GateConfig::default()
            },
        );
        run(&mut gate, 0.5, 1_000);
        let before = gate.gain();
        // Silent for less than the hold time: gain should not have dropped.
        run(&mut gate, 0.0, 2_000);
        assert!((gate.gain() - before).abs() < 1.0e-4);
    }

    #[test]
    fn reduction_sets_closed_gain() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -30.0,
                reduction_db: -20.0,
                attack_ms: 0.0,
                release_ms: 0.0,
                ..GateConfig::default()
            },
        );
        let mut buf = vec![0.001f32; 8_000];
        gate.process(&mut buf, 8_000);
        let closed_db = lin_to_db(gate.gain());
        assert!(
            (closed_db + 20.0).abs() < 0.5,
            "closed gain = {closed_db} dB"
        );
    }

    #[test]
    fn lookahead_delays_the_signal() {
        let mut gate = Gate::new(
            SR,
            1,
            GateConfig {
                threshold_db: -60.0,
                attack_ms: 0.0,
                release_ms: 0.0,
                lookahead_ms: 10.0,
                ..GateConfig::default()
            },
        );
        let mut buf = vec![0.5f32; 1_000];
        gate.process(&mut buf, 1_000);
        assert!(buf[479].abs() < 0.01, "early sample = {}", buf[479]);
        assert!(buf[480].abs() > 0.4, "step at 480 = {}", buf[480]);
    }
}
