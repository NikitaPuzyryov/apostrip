//! The complete dynamics chain: HPF → gate → compressor → limiter.
//!
//! Owns one instance of every stage and the per-channel buffers the limiter
//! needs. All buffers are allocated in [`DynamicsChain::new`]; `set_config`,
//! `process` and `reset` never allocate.

use crate::compressor::{Compressor, CompressorConfig, MAX_LOOKAHEAD_MS as COMP_LOOKAHEAD};
use crate::gate::{Gate, GateConfig, MAX_LOOKAHEAD_MS as GATE_LOOKAHEAD};
use crate::hpf::{Hpf, HpfConfig};
use crate::limiter::{Limiter, LimiterConfig};
use crate::math::{lin_to_db, ms_to_samples_allow_zero};

/// Maximum number of frames processed per internal chunk.
pub const MAX_BLOCK: usize = 8192;
/// True-peak interpolator group delay.
pub const TRUE_PEAK_DELAY: usize = 8;
/// Taps in the true-peak interpolator.
const TRUE_PEAK_TAPS: usize = 16;

/// Everything the chain needs to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainConfig {
    pub enabled: bool,
    pub hpf: HpfConfig,
    pub gate: GateConfig,
    pub comp: CompressorConfig,
    pub lim: LimiterConfig,
}

impl Default for ChainConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hpf: HpfConfig::default(),
            gate: GateConfig::default(),
            comp: CompressorConfig::default(),
            lim: LimiterConfig::default(),
        }
    }
}

impl ChainConfig {
    pub fn sanitized(self) -> Self {
        Self {
            enabled: self.enabled,
            hpf: self.hpf.sanitized(),
            gate: self.gate.sanitized(),
            comp: self.comp.sanitized(),
            lim: self.lim.sanitized(COMP_LOOKAHEAD.max(GATE_LOOKAHEAD)),
        }
    }
}

/// Meter values for one block.
#[derive(Clone, Copy, Debug)]
pub struct ChainMeters {
    pub in_peak_db: [f32; 2],
    pub out_peak_db: [f32; 2],
    pub in_rms_db: [f32; 2],
    pub out_rms_db: [f32; 2],
    pub gate_gr_db: f32,
    pub comp_gr_db: f32,
    pub lim_gr_db: f32,
    pub gate_open: bool,
    pub comp_active: bool,
    pub lim_active: bool,
}

impl Default for ChainMeters {
    fn default() -> Self {
        Self {
            in_peak_db: [lin_to_db(0.0); 2],
            out_peak_db: [lin_to_db(0.0); 2],
            in_rms_db: [lin_to_db(0.0); 2],
            out_rms_db: [lin_to_db(0.0); 2],
            gate_gr_db: 0.0,
            comp_gr_db: 0.0,
            lim_gr_db: 0.0,
            gate_open: true,
            comp_active: false,
            lim_active: false,
        }
    }
}

pub struct DynamicsChain {
    sample_rate: f32,
    channels: usize,
    config: ChainConfig,

    hpf: Hpf,
    gate: Gate,
    comp: Compressor,
    limiters: Vec<Limiter>,

    /// Per-channel audio, deinterleaved.
    audio: Vec<Vec<f32>>,
    /// Per-channel true-peak sidechain.
    scratch: Vec<Vec<f32>>,
    gain: Vec<Vec<f32>>,
    /// True-peak interpolator history per channel.
    peak_history: Vec<[f32; TRUE_PEAK_TAPS]>,
    true_peak: [[f32; TRUE_PEAK_TAPS]; 3],
    /// Lookahead + true-peak audio delay per channel.
    delay: Vec<Vec<f32>>,
    delay_pos: usize,
    delay_len: usize,
    max_delay_frames: usize,

    meters: ChainMeters,
}

impl DynamicsChain {
    /// `max_lookahead_ms` must cover every lookahead value the configuration
    /// can produce; buffers are sized once here.
    pub fn new(
        sample_rate: f32,
        channels: usize,
        max_lookahead_ms: f32,
        config: ChainConfig,
    ) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let channels = channels.clamp(1, 2);
        let config = config.sanitized();
        let max_lookahead_ms = max_lookahead_ms
            .max(GATE_LOOKAHEAD)
            .max(COMP_LOOKAHEAD)
            .max(20.0);

        let limiters = (0..channels)
            .map(|_| Limiter::new(sample_rate, max_lookahead_ms, config.lim))
            .collect();

        // The ring must be larger than one block so a block never wraps onto
        // itself while it is being written.
        let ring_frames = MAX_BLOCK
            + ms_to_samples_allow_zero(max_lookahead_ms, sample_rate)
            + TRUE_PEAK_DELAY
            + 2;

        let mut chain = Self {
            sample_rate,
            channels,
            config,
            hpf: Hpf::new(sample_rate, channels, config.hpf),
            gate: Gate::new(sample_rate, channels, config.gate),
            comp: Compressor::new(sample_rate, channels, config.comp),
            limiters,
            audio: (0..channels).map(|_| vec![0.0; MAX_BLOCK]).collect(),
            scratch: (0..channels).map(|_| vec![0.0; MAX_BLOCK]).collect(),
            gain: (0..channels).map(|_| vec![1.0; MAX_BLOCK]).collect(),
            peak_history: vec![[0.0; TRUE_PEAK_TAPS]; channels],
            true_peak: true_peak_coefficients(),
            delay: (0..channels).map(|_| vec![0.0; ring_frames]).collect(),
            delay_pos: 0,
            delay_len: 0,
            max_delay_frames: ring_frames,
            meters: ChainMeters::default(),
        };
        chain.rebuild();
        chain
    }

    pub fn config(&self) -> ChainConfig {
        self.config
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn set_config(&mut self, config: ChainConfig) {
        let config = config.sanitized();
        if config == self.config {
            return;
        }
        self.config = config;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let config = self.config;
        self.hpf.set_config(config.hpf);
        self.gate.set_config(config.gate);
        self.comp.set_config(config.comp);
        for limiter in &mut self.limiters {
            limiter.set_config(config.lim);
        }
        let lookahead = if config.lim.enabled {
            self.limiters
                .first()
                .map(|l| l.lookahead_samples())
                .unwrap_or(0)
                + TRUE_PEAK_DELAY
        } else {
            0
        };
        let delay_len = lookahead.min(self.max_delay_frames.saturating_sub(1));
        if delay_len != self.delay_len {
            // The ring holds audio aligned to the old lookahead. Keeping it
            // would replay a burst of stale audio after a lookahead change or
            // a limiter enable, so restart the delay line.
            for channel in &mut self.delay {
                channel.fill(0.0);
            }
            self.delay_pos = 0;
            self.delay_len = delay_len;
        }
    }

    pub fn reset(&mut self) {
        self.hpf.reset();
        self.gate.reset();
        self.comp.reset();
        for limiter in &mut self.limiters {
            limiter.reset();
        }
        for channel in &mut self.delay {
            channel.fill(0.0);
        }
        self.peak_history.fill([0.0; TRUE_PEAK_TAPS]);
        self.delay_pos = 0;
        self.meters = ChainMeters::default();
    }

    /// Total latency introduced by the enabled stages, in samples.
    pub fn latency_samples(&self) -> usize {
        if !self.config.enabled {
            return 0;
        }
        self.gate.lookahead_samples() + self.comp.lookahead_samples() + self.delay_len
    }

    pub fn meters(&self) -> &ChainMeters {
        &self.meters
    }

    /// Process interleaved samples in place.
    pub fn process(&mut self, buf: &mut [f32], frames: usize) {
        let frames = frames.min(buf.len() / self.channels);
        if frames == 0 {
            return;
        }
        if !self.config.enabled {
            // Global bypass is bit-exact: nothing is touched.
            self.meters.gate_gr_db = 0.0;
            self.meters.comp_gr_db = 0.0;
            self.meters.lim_gr_db = 0.0;
            self.meters.gate_open = true;
            self.meters.comp_active = false;
            self.meters.lim_active = false;
            return;
        }

        self.measure_input(buf, frames);

        self.hpf.process(buf, frames);
        self.meters.gate_gr_db = self.gate.process(buf, frames);
        self.meters.gate_open = self.gate.is_open();
        self.meters.comp_gr_db = self.comp.process(buf, frames);
        self.meters.comp_active = self.meters.comp_gr_db > 0.05;

        if self.config.lim.enabled {
            self.process_limiter(buf, frames);
        } else {
            self.meters.lim_gr_db = 0.0;
            self.meters.lim_active = false;
        }

        self.measure_output(buf, frames);
    }

    fn process_limiter(&mut self, buf: &mut [f32], frames: usize) {
        let channels = self.channels;
        let mut offset = 0usize;
        let mut min_gain = 1.0f32;

        while offset < frames {
            let to_do = (frames - offset).min(MAX_BLOCK);

            // Deinterleave into the audio buffers.
            for ch in 0..channels {
                let dest = &mut self.audio[ch][..to_do];
                for frame in 0..to_do {
                    let x = buf[(offset + frame) * channels + ch];
                    dest[frame] = if x.is_finite() { x } else { 0.0 };
                }
            }

            // Build the true-peak sidechain in a single pass per channel.
            for ch in 0..channels {
                let mut history = self.peak_history[ch];
                for frame in 0..to_do {
                    let x = self.audio[ch][frame];
                    history.copy_within(1.., 0);
                    history[TRUE_PEAK_TAPS - 1] = x;

                    let mut channel_peak = history[7].abs().max(history[8].abs());
                    for coefficients in &self.true_peak {
                        let mut value = 0.0f32;
                        for (&coefficient, &sample) in coefficients.iter().zip(history.iter()) {
                            value += coefficient * sample;
                        }
                        let magnitude = value.abs();
                        if magnitude > channel_peak {
                            channel_peak = magnitude;
                        }
                    }
                    self.scratch[ch][frame] = channel_peak;
                }
                self.peak_history[ch] = history;
            }

            // Run each channel through its own LSP limiter.
            let linking = (self.config.lim.linking * 0.01).clamp(0.0, 1.0);
            for ch in 0..channels {
                let gain = &mut self.gain[ch][..to_do];
                self.limiters[ch].process(&self.scratch[ch][..to_do], gain);
                let value = self.limiters[ch].min_gain();
                if value < min_gain {
                    min_gain = value;
                }
            }

            // Stereo linking, matching the LSP plugin.
            if channels == 2 && linking < 1.0 {
                let (left, right) = self.gain.split_at_mut(1);
                let left = &mut left[0][..to_do];
                let right = &mut right[0][..to_do];
                for frame in 0..to_do {
                    let gl = left[frame];
                    let gr = right[frame];
                    if gl < gr {
                        right[frame] = gr + (gl - gr) * linking;
                    } else {
                        left[frame] = gl + (gr - gl) * linking;
                    }
                }
            }

            // Delay the audio by lookahead + true-peak group delay and apply
            // the limiter gain.
            let delay_len = self.delay_len;
            if delay_len == 0 {
                for ch in 0..channels {
                    let gain = &self.gain[ch][..to_do];
                    for frame in 0..to_do {
                        let index = (offset + frame) * channels + ch;
                        let audio = self.audio[ch][frame];
                        buf[index] = audio * gain[frame];
                    }
                }
            } else {
                let ring = self.max_delay_frames;
                let read_frame = (self.delay_pos + ring - delay_len) % ring;
                for ch in 0..channels {
                    let gain = &self.gain[ch][..to_do];
                    let delay = &mut self.delay[ch];
                    for frame in 0..to_do {
                        let write = (self.delay_pos + frame) % ring;
                        let read = (read_frame + frame) % ring;
                        let delayed = delay[read];
                        delay[write] = self.audio[ch][frame];
                        let index = (offset + frame) * channels + ch;
                        buf[index] = delayed * gain[frame];
                    }
                }
                self.delay_pos = (self.delay_pos + to_do) % ring;
            }

            offset += to_do;
        }

        self.meters.lim_gr_db = (-lin_to_db(min_gain)).max(0.0);
        self.meters.lim_active = self.meters.lim_gr_db > 0.05;
    }

    fn measure_input(&mut self, buf: &[f32], frames: usize) {
        let mut peaks = [0.0f32; 2];
        let mut sums = [0.0f32; 2];
        for frame in 0..frames {
            for ch in 0..self.channels {
                let x = buf[frame * self.channels + ch];
                let a = if x.is_finite() { x.abs() } else { 0.0 };
                if a > peaks[ch] {
                    peaks[ch] = a;
                }
                sums[ch] += a * a;
            }
        }
        let n = frames as f32;
        for ch in 0..self.channels {
            self.meters.in_peak_db[ch] = lin_to_db(peaks[ch]);
            self.meters.in_rms_db[ch] = lin_to_db((sums[ch] / n).sqrt());
        }
    }

    fn measure_output(&mut self, buf: &[f32], frames: usize) {
        let mut peaks = [0.0f32; 2];
        let mut sums = [0.0f32; 2];
        for frame in 0..frames {
            for ch in 0..self.channels {
                let x = buf[frame * self.channels + ch];
                let a = if x.is_finite() { x.abs() } else { 0.0 };
                if a > peaks[ch] {
                    peaks[ch] = a;
                }
                sums[ch] += a * a;
            }
        }
        let n = frames as f32;
        for ch in 0..self.channels {
            self.meters.out_peak_db[ch] = lin_to_db(peaks[ch]);
            self.meters.out_rms_db[ch] = lin_to_db((sums[ch] / n).sqrt());
        }
    }

    /// Static compressor transfer curve for the UI.
    pub fn compressor_curve_db(&self, input_db: f32) -> f32 {
        self.comp.curve_gain_db(input_db)
    }

    /// Gate gain curve for the UI (input in dB, gain in dB).
    pub fn gate_curve_db(&self, input_db: f32) -> f32 {
        crate::gate::curve_gain_db(self.config.gate, input_db)
    }
}

fn true_peak_coefficients() -> [[f32; TRUE_PEAK_TAPS]; 3] {
    let mut table = [[0.0f32; TRUE_PEAK_TAPS]; 3];
    for (phase, u) in [0.25f32, 0.5, 0.75].into_iter().enumerate() {
        let mut sum = 0.0f64;
        for (j, slot) in table[phase].iter_mut().enumerate() {
            let t = 7.0 + u as f64 - j as f64;
            let sinc = if t.abs() < 1.0e-12 {
                1.0
            } else {
                (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
            };
            let x = 2.0 * std::f64::consts::PI * j as f64 / (TRUE_PEAK_TAPS - 1) as f64;
            let window = 0.42 - 0.5 * x.cos() + 0.08 * (2.0 * x).cos();
            let value = sinc * window;
            *slot = value as f32;
            sum += value;
        }
        if sum.abs() > 1.0e-12 {
            let scale = (1.0 / sum) as f32;
            for slot in table[phase].iter_mut() {
                *slot *= scale;
            }
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::db_to_lin;

    const SR: f32 = 48_000.0;

    fn impulse_chain() -> DynamicsChain {
        DynamicsChain::new(SR, 1, 20.0, ChainConfig::default())
    }

    #[test]
    fn bypass_is_bit_exact() {
        let mut chain = DynamicsChain::new(
            SR,
            1,
            20.0,
            ChainConfig {
                enabled: false,
                ..ChainConfig::default()
            },
        );
        let original: Vec<f32> = (0..1_000).map(|i| ((i as f32) * 0.1).sin()).collect();
        let mut buf = original.clone();
        chain.process(&mut buf, 1_000);
        assert_eq!(buf, original);
    }

    #[test]
    fn every_stage_can_be_disabled() {
        let mut chain = DynamicsChain::new(
            SR,
            1,
            20.0,
            ChainConfig {
                hpf: HpfConfig {
                    enabled: false,
                    ..HpfConfig::default()
                },
                gate: GateConfig {
                    enabled: false,
                    ..GateConfig::default()
                },
                comp: CompressorConfig {
                    enabled: false,
                    ..CompressorConfig::default()
                },
                lim: LimiterConfig {
                    enabled: false,
                    ..LimiterConfig::default()
                },
                ..ChainConfig::default()
            },
        );
        let original: Vec<f32> = (0..1_000).map(|i| ((i as f32) * 0.1).sin()).collect();
        let mut buf = original.clone();
        chain.process(&mut buf, 1_000);
        assert_eq!(buf, original);
        assert_eq!(chain.latency_samples(), 0);
    }

    #[test]
    fn latency_is_reported() {
        let chain = impulse_chain();
        // 5 ms limiter lookahead (240 at 48 kHz) + 8 true-peak samples.
        assert_eq!(chain.latency_samples(), 248);
    }

    #[test]
    fn makeup_does_not_hide_compressor_metering() {
        let mut chain = DynamicsChain::new(
            SR,
            1,
            20.0,
            ChainConfig {
                hpf: HpfConfig {
                    enabled: false,
                    ..HpfConfig::default()
                },
                gate: GateConfig {
                    enabled: false,
                    ..GateConfig::default()
                },
                comp: CompressorConfig {
                    threshold_db: -30.0,
                    ratio: 4.0,
                    knee_db: 0.0,
                    attack_ms: 0.0,
                    release_ms: 0.0,
                    makeup_db: 20.0,
                    ..CompressorConfig::default()
                },
                lim: LimiterConfig {
                    enabled: false,
                    ..LimiterConfig::default()
                },
                ..ChainConfig::default()
            },
        );
        let mut buf = vec![db_to_lin(-10.0); 4_800];
        chain.process(&mut buf, 4_800);
        assert!(
            chain.meters().comp_gr_db > 10.0,
            "compressor meter did not show reduction: {}",
            chain.meters().comp_gr_db
        );
    }

    #[test]
    fn reset_clears_state() {
        let mut chain = impulse_chain();
        let mut buf = vec![0.5f32; 4_800];
        chain.process(&mut buf, 4_800);
        chain.reset();
        let mut zero = vec![0.0f32; 128];
        chain.process(&mut zero, 128);
        assert!(zero.iter().all(|x| x.abs() < 1.0e-6));
    }
}
