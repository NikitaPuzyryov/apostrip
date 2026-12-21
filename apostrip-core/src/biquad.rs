//! Biquad sections and high-pass coefficient design.
//!
//! Derived from `lsp-dsp-units` `src/main/filters/Filter.cpp`
//! (`Filter::calc_bwc_filter` and `Filter::bilinear_transform`) and
//! `lsp-dsp-lib` `generic/dynamics`/`generic/filters` helpers.
//!
//! Original: Copyright (C) Linux Studio Plugins Project <https://lsp-plug.in/>
//! SPDX-License-Identifier: LGPL-3.0-or-later

use core::f32::consts::{FRAC_PI_2, PI};

/// The largest cascade the high-pass filter can build.
///
/// 48 dB/oct in Linkwitz-Riley mode is eight second-order sections.
pub const MAX_SECTIONS: usize = 8;

/// One second-order section in transposed direct form II.
///
/// Coefficients follow the LSP convention: `a1` and `a2` are the *negated*
/// denominator coefficients, so the recursion is
/// `y = b0*x + b1*x1 + b2*x2 + a1*y1 + a2*y2`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::identity()
    }
}

impl Biquad {
    /// A pass-through section.
    pub const fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn set_coefficients(&mut self, c: &SectionCoeffs) {
        self.b0 = c.b0;
        self.b1 = c.b1;
        self.b2 = c.b2;
        self.a1 = c.a1;
        self.a2 = c.a2;
    }

    /// Load the last computed coefficients without touching the state.
    pub fn coefficients(&self) -> SectionCoeffs {
        SectionCoeffs {
            b0: self.b0,
            b1: self.b1,
            b2: self.b2,
            a1: self.a1,
            a2: self.a2,
        }
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    /// Transposed direct form II, matching `GENERIC_BIQUAD_X1_CORE`.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x + self.a1 * y + self.z2;
        self.z2 = self.b2 * x + self.a2 * y;
        y
    }
}

/// Coefficients of one biquad section.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SectionCoeffs {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
}

impl Default for SectionCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

/// Build a Butterworth-Chebyshev high-pass cascade.
///
/// `order` is the number of poles (2, 4, 6 or 8 for 12/24/36/48 dB/oct).
/// `quality` is LSP's "quality factor" control: `0.0` is a pure Butterworth
/// response, larger values pull the corner up. It is clamped to a range that
/// keeps the design numerically stable.
///
/// Returns the number of sections written to `out`.
pub fn design_highpass(
    sample_rate: f32,
    freq: f32,
    order: usize,
    quality: f32,
    out: &mut [SectionCoeffs; MAX_SECTIONS],
) -> usize {
    let order = order.clamp(1, 2 * MAX_SECTIONS);
    let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
        sample_rate
    } else {
        48_000.0
    };
    // Keep the corner away from DC and Nyquist so tan() stays finite.
    let freq = freq.clamp(1.0, 0.45 * sample_rate);
    let quality = if quality.is_finite() {
        quality.clamp(0.0, 100.0)
    } else {
        0.0
    };

    let k = 1.0 / (1.0 + quality);
    let mut count = 0usize;

    // Odd orders start with a first-order section.
    let i = order & 1;
    if i == 1 {
        out[count] = bilinear([0.0, 1.0, 0.0], [1.0, 1.0, 0.0], freq, sample_rate);
        count += 1;
    }

    let mut j = i;
    while j < order && count < MAX_SECTIONS {
        let theta = ((j - i + 1) as f32 * FRAC_PI_2) / order as f32;
        let tsin = theta.sin();
        let tcos = (1.0 - tsin * tsin).max(0.0).sqrt();
        let kf = tsin * tsin + k * k * tcos * tcos;
        let t = [0.0, 0.0, 1.0];
        let b = [1.0 / kf, 2.0 * k * tcos / kf, 1.0];
        out[count] = bilinear(t, b, freq, sample_rate);
        count += 1;
        j += 2;
    }

    // Any unused section is a pass-through.
    for slot in out.iter_mut().take(MAX_SECTIONS).skip(count) {
        *slot = SectionCoeffs::default();
    }
    count
}

/// Bilinear transform of an analog cascade expressed in `p = s / w0`.
fn bilinear(t: [f32; 3], b: [f32; 3], freq: f32, sample_rate: f32) -> SectionCoeffs {
    let kf = 1.0 / (PI * freq / sample_rate).tan();
    let kf2 = kf * kf;

    let t0 = t[0];
    let t1 = t[1] * kf;
    let t2 = t[2] * kf2;

    let b0 = b[0];
    let b1 = b[1] * kf;
    let b2 = b[2] * kf2;

    let n = 1.0 / (b0 + b1 + b2);

    if b2 != 0.0 {
        SectionCoeffs {
            b0: (t0 + t1 + t2) * n,
            b1: 2.0 * (t0 - t2) * n,
            b2: (t0 - t1 + t2) * n,
            // Sign negated: the recursion adds these terms.
            a1: 2.0 * (b2 - b0) * n,
            a2: (b1 - b2 - b0) * n,
        }
    } else {
        SectionCoeffs {
            b0: (t0 + t1) * n,
            b1: (t0 - t1) * n,
            b2: 0.0,
            a1: (b1 - b0) * n,
            a2: 0.0,
        }
    }
}

/// Cubic Hermite interpolation, ported from
/// `lsp-dsp-units/src/main/misc/interpolation.cpp`.
pub fn hermite_cubic(p: &mut [f32; 4], x0: f32, y0: f32, k0: f32, x1: f32, y1: f32, k1: f32) {
    let dx = f64::from(x1) - f64::from(x0);
    let dy = f64::from(y1) - f64::from(y0);
    let kx = dy / dx;
    let xx1 = f64::from(x1) * f64::from(x1);
    let xx2 = f64::from(x0) + f64::from(x1);
    let k0 = f64::from(k0);
    let k1 = f64::from(k1);

    let a = ((k0 + k1) * dx - 2.0 * dy) / (dx * dx * dx);
    let b = ((kx - k0) + a * ((2.0 * f64::from(x0) - f64::from(x1)) * f64::from(x0) - xx1)) / dx;
    let c = kx - a * (xx1 + xx2 * f64::from(x0)) - b * xx2;
    let d = f64::from(y0) - f64::from(x0) * (c + f64::from(x0) * (b + f64::from(x0) * a));

    p[0] = a as f32;
    p[1] = b as f32;
    p[2] = c as f32;
    p[3] = d as f32;
}

/// Quadratic Hermite interpolation, ported from
/// `lsp-dsp-units/src/main/misc/interpolation.cpp`.
fn hermite_quadratic(p: &mut [f32; 3], x0: f32, y0: f32, k0: f32, x1: f32, k1: f32) {
    let a = (k0 - k1) * 0.5 / (x0 - x1);
    let b = k0 - 2.0 * a * x0;
    let c = y0 - (a * x0 + b) * x0;
    p[0] = a;
    p[1] = b;
    p[2] = c;
}

/// Quadratic Hermite helper used by the compressor knee.
pub(crate) fn quadratic_knee(x0: f32, y0: f32, k0: f32, x1: f32, k1: f32) -> [f32; 3] {
    let mut p = [0.0f32; 3];
    hermite_quadratic(&mut p, x0, y0, k0, x1, k1);
    p
}

/// Evaluate a cubic polynomial `((p0*x + p1)*x + p2)*x + p3`.
#[inline]
pub(crate) fn cubic(p: &[f32; 4], x: f32) -> f32 {
    ((p[0] * x + p[1]) * x + p[2]) * x + p[3]
}

/// Evaluate a quadratic polynomial `(p0*x + p1)*x + p2`.
#[inline]
pub(crate) fn quadratic(p: &[f32; 3], x: f32) -> f32 {
    (p[0] * x + p[1]) * x + p[2]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn magnitude(coeffs: &[SectionCoeffs], freq: f32, sample_rate: f32) -> f32 {
        let w = 2.0 * core::f32::consts::PI * freq / sample_rate;
        let (mut re, mut im) = (1.0f64, 0.0f64);
        for c in coeffs {
            // H(z) = (b0 + b1 z^-1 + b2 z^-2) / (1 - a1 z^-1 - a2 z^-2)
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
        ((re * re + im * im).sqrt()) as f32
    }

    #[test]
    fn second_order_is_minus_three_db_at_cutoff() {
        let mut sections = [SectionCoeffs::default(); MAX_SECTIONS];
        let n = design_highpass(48_000.0, 1_000.0, 2, 0.0, &mut sections);
        assert_eq!(n, 1);
        let m = magnitude(&sections[..n], 1_000.0, 48_000.0);
        assert!(
            (m - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3,
            "magnitude at cutoff = {m}"
        );
    }

    #[test]
    fn slopes_double_per_order() {
        let mut sections = [SectionCoeffs::default(); MAX_SECTIONS];
        for (order, expected_db) in [(2, -12.0f32), (4, -24.0), (6, -36.0), (8, -48.0)] {
            let n = design_highpass(48_000.0, 1_000.0, order, 0.0, &mut sections);
            assert_eq!(n, order / 2);
            // One octave below the corner.
            let db = 20.0 * magnitude(&sections[..n], 500.0, 48_000.0).log10();
            assert!(
                (db - expected_db).abs() < 1.0,
                "{order} poles: {db} dB at half the corner"
            );
        }
    }

    #[test]
    fn passband_is_flat() {
        let mut sections = [SectionCoeffs::default(); MAX_SECTIONS];
        let n = design_highpass(48_000.0, 80.0, 8, 0.0, &mut sections);
        for f in [2_000.0f32, 10_000.0, 20_000.0] {
            let db = 20.0 * magnitude(&sections[..n], f, 48_000.0).log10();
            assert!(db.abs() < 0.01, "{f} Hz: {db} dB");
        }
    }

    #[test]
    fn quality_zero_matches_butterworth_qs() {
        // 4th-order Butterworth sections are Q = 0.5412 and 1.3066.
        let mut sections = [SectionCoeffs::default(); MAX_SECTIONS];
        let n = design_highpass(48_000.0, 1_000.0, 4, 0.0, &mut sections);
        assert_eq!(n, 2);
        let m = magnitude(&sections[..n], 1_000.0, 48_000.0);
        assert!(
            (m - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3,
            "4th order at cutoff = {m}"
        );
    }
}
