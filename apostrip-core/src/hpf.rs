//! High-pass stage of the dynamics chain.
//!
//! Wraps [`crate::biquad`] with the LSP filter semantics: Butterworth (BWC)
//! or Linkwitz-Riley (LRX, the same cascade applied twice) and a slope of
//! 12, 24, 36 or 48 dB/octave.
//!
//! Derived from `lsp-dsp-units` `src/main/filters/Filter.cpp`.
//! SPDX-License-Identifier: LGPL-3.0-or-later

use crate::biquad::{design_highpass, Biquad, SectionCoeffs, MAX_SECTIONS};

/// Filters are per channel; the capture chain is mono or stereo.
pub const MAX_CHANNELS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HpfMode {
    /// Butterworth-Chebyshev cascade.
    Butterworth,
    /// Linkwitz-Riley: the Butterworth cascade applied twice.
    LinkwitzRiley,
}

impl HpfMode {
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::LinkwitzRiley,
            _ => Self::Butterworth,
        }
    }

    pub const fn to_u32(self) -> u32 {
        match self {
            Self::Butterworth => 0,
            Self::LinkwitzRiley => 1,
        }
    }
}

/// User-visible high-pass parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HpfConfig {
    pub enabled: bool,
    /// Corner frequency in Hz.
    pub freq_hz: f32,
    /// 1 = 12 dB/oct, 2 = 24, 3 = 36, 4 = 48.
    pub slope: u32,
    pub mode: HpfMode,
}

impl Default for HpfConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            freq_hz: 80.0,
            slope: 2,
            mode: HpfMode::Butterworth,
        }
    }
}

impl HpfConfig {
    pub fn sanitized(self) -> Self {
        Self {
            enabled: self.enabled,
            freq_hz: if self.freq_hz.is_finite() {
                self.freq_hz.clamp(20.0, 20_000.0)
            } else {
                80.0
            },
            slope: self.slope.clamp(1, 4),
            mode: self.mode,
        }
    }
}

/// Magnitude in dB of the configured high-pass at `freq`, for the UI.
pub fn response_db(cfg: HpfConfig, sample_rate: f32, freq: f32) -> f32 {
    let cfg = cfg.sanitized();
    if !cfg.enabled {
        return 0.0;
    }
    let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
        sample_rate
    } else {
        48_000.0
    };
    let order = usize::try_from(cfg.slope).unwrap_or(2) * 2;
    let mut coeffs = [SectionCoeffs::default(); MAX_SECTIONS];
    let half_count = design_highpass(sample_rate, cfg.freq_hz, order, 0.0, &mut coeffs);
    let count = if cfg.mode == HpfMode::LinkwitzRiley {
        // `design_highpass` caps the cascade at MAX_SECTIONS, and the slider
        // caps the order at 8 poles, so the doubled cascade always fits.
        let doubled = (half_count * 2).min(MAX_SECTIONS);
        coeffs.copy_within(0..half_count, half_count);
        doubled
    } else {
        half_count
    };
    cascade_response_db(&coeffs[..count], sample_rate, freq)
}

fn cascade_response_db(coeffs: &[SectionCoeffs], sample_rate: f32, freq: f32) -> f32 {
    let w = 2.0 * core::f32::consts::PI * freq / sample_rate;
    let (mut re, mut im) = (1.0f64, 0.0f64);
    for c in coeffs {
        let z1r = w.cos() as f64;
        let z1i = -(w.sin() as f64);
        let z2r = (2.0 * w).cos() as f64;
        let z2i = -(2.0 * w).sin() as f64;

        let nr = f64::from(c.b0) + f64::from(c.b1) * z1r + f64::from(c.b2) * z2r;
        let ni = f64::from(c.b1) * z1i + f64::from(c.b2) * z2i;
        let dr = 1.0 - f64::from(c.a1) * z1r - f64::from(c.a2) * z2r;
        let di = -(f64::from(c.a1) * z1i + f64::from(c.a2) * z2i);

        let den = dr * dr + di * di;
        let hr = (nr * dr + ni * di) / den;
        let hi = (ni * dr - nr * di) / den;
        let (r2, i2) = (re * hr - im * hi, re * hi + im * hr);
        re = r2;
        im = i2;
    }
    let magnitude = (re * re + im * im).sqrt().max(1.0e-12);
    (20.0 * magnitude.log10()) as f32
}

pub struct Hpf {
    cfg: HpfConfig,
    sample_rate: f32,
    channels: usize,
    count: usize,
    coeffs: [SectionCoeffs; MAX_SECTIONS],
    /// One cascade per channel.
    state: Vec<[Biquad; MAX_SECTIONS]>,
}

impl Hpf {
    pub fn new(sample_rate: f32, channels: usize, cfg: HpfConfig) -> Self {
        let channels = channels.clamp(1, MAX_CHANNELS);
        let mut hpf = Self {
            cfg: cfg.sanitized(),
            sample_rate: if sample_rate.is_finite() && sample_rate > 0.0 {
                sample_rate
            } else {
                48_000.0
            },
            channels,
            count: 0,
            coeffs: [SectionCoeffs::default(); MAX_SECTIONS],
            state: vec![[Biquad::identity(); MAX_SECTIONS]; channels],
        };
        hpf.rebuild();
        hpf
    }

    pub fn config(&self) -> HpfConfig {
        self.cfg
    }

    pub fn set_config(&mut self, cfg: HpfConfig) {
        let cfg = cfg.sanitized();
        if cfg == self.cfg {
            return;
        }
        self.cfg = cfg;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let order = usize::try_from(self.cfg.slope).unwrap_or(2) * 2;

        if self.cfg.enabled {
            let mut half = [SectionCoeffs::default(); MAX_SECTIONS];
            let half_count =
                design_highpass(self.sample_rate, self.cfg.freq_hz, order, 0.0, &mut half);

            if self.cfg.mode == HpfMode::LinkwitzRiley {
                // LRX is the Butterworth cascade applied twice.
                let mut count = 0;
                for _ in 0..2 {
                    for section in half.iter().take(half_count) {
                        if count < MAX_SECTIONS {
                            self.coeffs[count] = *section;
                            count += 1;
                        }
                    }
                }
                self.count = count;
            } else {
                self.coeffs[..half_count].copy_from_slice(&half[..half_count]);
                self.count = half_count;
            }
        } else {
            self.count = 0;
        }

        for channel in &mut self.state {
            for (slot, coeffs) in channel.iter_mut().zip(self.coeffs.iter()) {
                slot.set_coefficients(coeffs);
            }
        }
    }

    pub fn reset(&mut self) {
        for channel in &mut self.state {
            for section in channel.iter_mut() {
                section.reset();
            }
        }
    }

    /// Effective order in poles, for the transfer-curve graph.
    pub fn order(&self) -> usize {
        if !self.cfg.enabled {
            0
        } else {
            usize::try_from(self.cfg.slope).unwrap_or(2) * 2
        }
    }

    /// Magnitude of the cascade at `freq` in dB, for the UI response curve.
    pub fn response_db(&self, freq: f32) -> f32 {
        if !self.cfg.enabled {
            return 0.0;
        }
        cascade_response_db(&self.coeffs[..self.count], self.sample_rate, freq)
    }

    /// Process interleaved samples in place.
    pub fn process(&mut self, buf: &mut [f32], frames: usize) {
        if self.count == 0 || self.channels == 0 {
            return;
        }
        let frames = frames.min(buf.len() / self.channels);
        for frame in 0..frames {
            for (channel, item) in buf[frame * self.channels..]
                .iter_mut()
                .take(self.channels)
                .enumerate()
            {
                let mut sample = *item;
                for section in self.state[channel].iter_mut().take(self.count) {
                    sample = section.process(sample);
                }
                *item = sample;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(buf: &[f32]) -> f32 {
        if buf.is_empty() {
            return 0.0;
        }
        (buf.iter().map(|x| x * x).sum::<f32>() / buf.len() as f32).sqrt()
    }

    #[test]
    fn unity_above_the_corner() {
        let mut hpf = Hpf::new(48_000.0, 1, HpfConfig::default());
        let mut buf: Vec<f32> = (0..4_800)
            .map(|i| (2.0 * core::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let before = rms(&buf);
        hpf.process(&mut buf, 4_800);
        let after = rms(&buf[1_000..]);
        assert!(
            (20.0 * (after / before).log10()).abs() < 0.1,
            "1 kHz passed at {} dB",
            20.0 * (after / before).log10()
        );
    }

    #[test]
    fn attenuates_below_the_corner() {
        let mut hpf = Hpf::new(48_000.0, 1, HpfConfig::default());
        let mut buf: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * core::f32::consts::PI * 20.0 * i as f32 / 48_000.0).sin())
            .collect();
        let before = rms(&buf);
        hpf.process(&mut buf, 48_000);
        let after = rms(&buf[10_000..]);
        let db = 20.0 * (after / before).log10();
        assert!(db < -20.0, "20 Hz passed at {db} dB");
    }

    #[test]
    fn linkwitz_riley_doubles_the_slope() {
        let bwc = Hpf::new(
            48_000.0,
            1,
            HpfConfig {
                mode: HpfMode::Butterworth,
                slope: 2,
                ..HpfConfig::default()
            },
        );
        let lrx = Hpf::new(
            48_000.0,
            1,
            HpfConfig {
                mode: HpfMode::LinkwitzRiley,
                slope: 2,
                ..HpfConfig::default()
            },
        );
        let b = bwc.response_db(40.0);
        let l = lrx.response_db(40.0);
        assert!((l - 2.0 * b).abs() < 1.0, "BWC {b} dB, LRX {l} dB");
    }

    #[test]
    fn linkwitz_riley_response_matches_the_cascade_at_max_slope() {
        let cfg = HpfConfig {
            mode: HpfMode::LinkwitzRiley,
            slope: 4,
            ..HpfConfig::default()
        };
        let hpf = Hpf::new(48_000.0, 1, cfg);
        for freq in [20.0, 80.0, 1_000.0, 10_000.0] {
            let a = hpf.response_db(freq);
            let b = response_db(cfg, 48_000.0, freq);
            assert!((a - b).abs() < 1.0e-3, "{freq} Hz: {a} vs {b}");
        }
    }

    #[test]
    fn disabled_is_pass_through() {
        let mut hpf = Hpf::new(
            48_000.0,
            1,
            HpfConfig {
                enabled: false,
                ..HpfConfig::default()
            },
        );
        let input: Vec<f32> = (0..128).map(|i| (i as f32 * 0.1).sin()).collect();
        let mut buf = input.clone();
        hpf.process(&mut buf, 128);
        assert_eq!(buf, input);
    }
}
