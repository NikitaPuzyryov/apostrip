//! Lookahead limiter, ported from `lsp-dsp-units`
//! `src/main/dynamics/Limiter.cpp`.
//!
//! Original: Copyright (C) Linux Studio Plugins Project <https://lsp-plug.in/>
//! SPDX-License-Identifier: LGPL-3.0-or-later
//!
//! LSP's limiter works on a lookahead gain buffer. For every block it finds
//! peaks above the threshold in the sidechain-scaled gain buffer and writes a
//! shaped gain "patch" around each peak. The patch shape is selected by the
//! mode (`HERM` / `EXP` / `LINE`, each with `THIN`/`WIDE`/`TAIL`/`DUCK`).
//! Automatic level regulation (ALR) is an optional envelope follower applied
//! on top of the gain buffer.
//!
//! Not ported: the 2x-8x oversampling chains and dither. The chain applies the
//! limiter gain to a delayed copy of the audio, exactly like the LSP plugin.

use crate::biquad::{cubic, hermite_cubic};
use crate::math::{db_to_lin, lin_to_db, ms_to_samples_floor};

const BUF_GRANULARITY: usize = 8192;
const LIMITER_PEAKS_MAX: usize = 32;
/// `GAIN_LOWERING` from LSP: 0.9886.
const GAIN_LOWERING: f32 = 0.9886;
/// `GAIN_AMP_M_9_DB`.
const GAIN_AMP_M_9_DB: f32 = 0.354_813_4;

/// LSP limiter modes, in enum order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimiterMode {
    HermThin = 0,
    HermWide = 1,
    HermTail = 2,
    HermDuck = 3,
    ExpThin = 4,
    ExpWide = 5,
    ExpTail = 6,
    ExpDuck = 7,
    LineThin = 8,
    LineWide = 9,
    LineTail = 10,
    LineDuck = 11,
}

impl LimiterMode {
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::HermWide,
            2 => Self::HermTail,
            3 => Self::HermDuck,
            4 => Self::ExpThin,
            5 => Self::ExpWide,
            6 => Self::ExpTail,
            7 => Self::ExpDuck,
            8 => Self::LineThin,
            9 => Self::LineWide,
            10 => Self::LineTail,
            11 => Self::LineDuck,
            _ => Self::HermThin,
        }
    }

    pub const fn to_u32(self) -> u32 {
        self as u32
    }

    fn is_herm(self) -> bool {
        (self as u32) < 4
    }

    fn is_exp(self) -> bool {
        (4..8).contains(&(self as u32))
    }

    fn suffix(self) -> u32 {
        (self as u32) % 4
    }
}

/// User-visible limiter parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimiterConfig {
    pub enabled: bool,
    pub threshold_db: f32,
    pub lookahead_ms: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Threshold trim in dB (`-12..+12`), LSP "knee level".
    pub knee_db: f32,
    /// ALR knee in dB (`-48..0`), LSP "knee smooth".
    pub knee_smooth_db: f32,
    /// Stereo linking, 0..100 %.
    pub linking: f32,
    pub mode: u32,
    pub alr: bool,
    pub alr_attack_ms: f32,
    pub alr_release_ms: f32,
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_db: -1.0,
            lookahead_ms: 5.0,
            attack_ms: 5.0,
            release_ms: 5.0,
            knee_db: 0.0,
            knee_smooth_db: -5.0,
            linking: 100.0,
            mode: 0,
            alr: false,
            alr_attack_ms: 5.0,
            alr_release_ms: 50.0,
        }
    }
}

impl LimiterConfig {
    pub fn sanitized(self, max_lookahead_ms: f32) -> Self {
        let finite_or = |value: f32, fallback: f32| {
            if value.is_finite() {
                value
            } else {
                fallback
            }
        };
        Self {
            enabled: self.enabled,
            threshold_db: finite_or(self.threshold_db, -1.0).clamp(-48.0, 0.0),
            lookahead_ms: finite_or(self.lookahead_ms, 5.0).clamp(0.1, max_lookahead_ms),
            attack_ms: finite_or(self.attack_ms, 5.0).clamp(0.25, 20.0),
            release_ms: finite_or(self.release_ms, 5.0).clamp(0.25, 20.0),
            knee_db: finite_or(self.knee_db, 0.0).clamp(-12.0, 12.0),
            knee_smooth_db: finite_or(self.knee_smooth_db, -5.0).clamp(-48.0, 0.0),
            linking: finite_or(self.linking, 100.0).clamp(0.0, 100.0),
            mode: self.mode.min(11),
            alr: self.alr,
            alr_attack_ms: finite_or(self.alr_attack_ms, 5.0).clamp(0.1, 200.0),
            alr_release_ms: finite_or(self.alr_release_ms, 50.0).clamp(10.0, 1000.0),
        }
    }
}

#[derive(Clone, Copy)]
struct Sat {
    n_attack: i32,
    n_plane: i32,
    n_release: i32,
    n_middle: i32,
    v_attack: [f32; 4],
    v_release: [f32; 4],
}

impl Sat {
    const ZERO: Self = Self {
        n_attack: 0,
        n_plane: 0,
        n_release: 0,
        n_middle: 0,
        v_attack: [0.0; 4],
        v_release: [0.0; 4],
    };
}

#[derive(Clone, Copy)]
struct Exp {
    n_attack: i32,
    n_plane: i32,
    n_release: i32,
    n_middle: i32,
    v_attack: [f32; 4],
    v_release: [f32; 4],
}

impl Exp {
    const ZERO: Self = Self {
        n_attack: 0,
        n_plane: 0,
        n_release: 0,
        n_middle: 0,
        v_attack: [0.0; 4],
        v_release: [0.0; 4],
    };
}

#[derive(Clone, Copy)]
struct Line {
    n_attack: i32,
    n_plane: i32,
    n_release: i32,
    n_middle: i32,
    v_attack: [f32; 2],
    v_release: [f32; 2],
}

impl Line {
    const ZERO: Self = Self {
        n_attack: 0,
        n_plane: 0,
        n_release: 0,
        n_middle: 0,
        v_attack: [0.0; 2],
        v_release: [0.0; 2],
    };
}

#[derive(Clone, Copy)]
struct Alr {
    ks: f32,
    ke: f32,
    gain: f32,
    tau_attack: f32,
    tau_release: f32,
    hermite: [f32; 3],
    attack: f32,
    release: f32,
    envelope: f32,
    enable: bool,
}

pub struct Limiter {
    sample_rate: f32,
    max_lookahead_samples: usize,
    max_lookahead_ms: f32,

    cfg: LimiterConfig,

    /// Requested threshold and the value currently baked into the buffer.
    requested_threshold: f32,
    threshold: f32,
    knee: f32,

    lookahead: usize,
    head: usize,

    gain_buffer: Vec<f32>,
    tmp: Vec<f32>,

    mode: LimiterMode,
    sat: Sat,
    exp: Exp,
    line: Line,
    alr: Alr,

    min_gain: f32,
}

impl Limiter {
    /// Create a limiter. `max_lookahead_ms` sizes the buffers once; later
    /// configuration changes never allocate.
    pub fn new(sample_rate: f32, max_lookahead_ms: f32, cfg: LimiterConfig) -> Self {
        let sample_rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            48_000.0
        };
        let max_lookahead_ms = if max_lookahead_ms.is_finite() && max_lookahead_ms > 0.0 {
            max_lookahead_ms
        } else {
            20.0
        };
        let max_lookahead_samples = ms_to_samples_floor(max_lookahead_ms, sample_rate).max(8);
        let buf_size = max_lookahead_samples * 8 + max_lookahead_samples * 4 + BUF_GRANULARITY;
        let alloc = buf_size + BUF_GRANULARITY;

        let cfg = cfg.sanitized(max_lookahead_ms);
        let mut limiter = Self {
            sample_rate,
            max_lookahead_samples,
            max_lookahead_ms,
            cfg,
            requested_threshold: db_to_lin(cfg.threshold_db),
            threshold: db_to_lin(cfg.threshold_db),
            knee: db_to_lin(cfg.knee_db),
            lookahead: ms_to_samples_floor(cfg.lookahead_ms, sample_rate),
            head: 0,
            gain_buffer: vec![1.0; alloc],
            tmp: vec![0.0; BUF_GRANULARITY],
            mode: LimiterMode::from_u32(cfg.mode),
            sat: Sat::ZERO,
            exp: Exp::ZERO,
            line: Line::ZERO,
            alr: Alr {
                ks: 0.0,
                ke: 0.0,
                gain: 1.0,
                tau_attack: 1.0,
                tau_release: 1.0,
                hermite: [0.0; 3],
                attack: cfg.alr_attack_ms,
                release: cfg.alr_release_ms,
                envelope: 0.0,
                enable: cfg.alr,
            },
            min_gain: 1.0,
        };
        limiter.update_settings();
        limiter
    }

    pub fn config(&self) -> LimiterConfig {
        self.cfg
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Latency introduced by the limiter lookahead, in samples.
    pub fn lookahead_samples(&self) -> usize {
        self.lookahead
    }

    pub fn set_config(&mut self, cfg: LimiterConfig) {
        let cfg = cfg.sanitized(self.max_lookahead_ms);
        if cfg == self.cfg {
            return;
        }
        self.cfg = cfg;
        self.requested_threshold = db_to_lin(cfg.threshold_db);
        self.mode = LimiterMode::from_u32(cfg.mode);
        self.update_settings();
    }

    fn attack_release_samples(&self) -> (i32, i32) {
        let mut attack = ms_to_samples_floor(self.cfg.attack_ms, self.sample_rate) as i32;
        let mut release = ms_to_samples_floor(self.cfg.release_ms, self.sample_rate) as i32;
        let lookahead = self.lookahead as i32;
        attack = attack.clamp(8, lookahead);
        release = release.clamp(8, lookahead * 2);
        (attack, release)
    }

    fn init_sat(&mut self, attack: i32, release: i32) {
        let mut sat = Sat::ZERO;
        match self.mode.suffix() {
            0 => {
                // THIN
                sat.n_attack = attack;
                sat.n_plane = attack;
            }
            1 => {
                // WIDE
                sat.n_attack = attack / 2;
                sat.n_plane = attack + release / 2;
            }
            2 => {
                // TAIL
                sat.n_attack = attack / 2;
                sat.n_plane = attack;
            }
            _ => {
                // DUCK
                sat.n_attack = attack;
                sat.n_plane = attack + release / 2;
            }
        }
        sat.n_release = attack + release + 1;
        sat.n_middle = attack;
        hermite_cubic(
            &mut sat.v_attack,
            -1.0,
            0.0,
            0.0,
            sat.n_attack as f32,
            1.0,
            0.0,
        );
        hermite_cubic(
            &mut sat.v_release,
            sat.n_plane as f32,
            1.0,
            0.0,
            sat.n_release as f32,
            0.0,
            0.0,
        );
        self.sat = sat;
    }

    fn init_exp(&mut self, attack: i32, release: i32) {
        let mut exp = Exp::ZERO;
        match self.mode.suffix() {
            0 => {
                exp.n_attack = attack;
                exp.n_plane = attack;
            }
            1 => {
                exp.n_attack = attack / 2;
                exp.n_plane = attack + release / 2;
            }
            2 => {
                exp.n_attack = attack / 2;
                exp.n_plane = attack;
            }
            _ => {
                exp.n_attack = attack;
                exp.n_plane = attack + release / 2;
            }
        }
        exp.n_release = attack + release + 1;
        exp.n_middle = attack;
        exponent(
            &mut exp.v_attack,
            -1.0,
            0.0,
            exp.n_attack as f32,
            1.0,
            2.0 / attack as f32,
        );
        exponent(
            &mut exp.v_release,
            exp.n_plane as f32,
            1.0,
            exp.n_release as f32,
            0.0,
            2.0 / release as f32,
        );
        self.exp = exp;
    }

    fn init_line(&mut self, attack: i32, release: i32) {
        let mut line = Line::ZERO;
        match self.mode.suffix() {
            0 => {
                line.n_attack = attack;
                line.n_plane = attack;
            }
            1 => {
                line.n_attack = attack / 2;
                line.n_plane = attack + release / 2;
            }
            2 => {
                line.n_attack = attack / 2;
                line.n_plane = attack;
            }
            _ => {
                line.n_attack = attack;
                line.n_plane = attack + release / 2;
            }
        }
        line.n_release = attack + release + 1;
        line.n_middle = attack;
        linear(&mut line.v_attack, -1.0, 0.0, line.n_attack as f32, 1.0);
        linear(
            &mut line.v_release,
            line.n_plane as f32,
            1.0,
            line.n_release as f32,
            0.0,
        );
        self.line = line;
    }

    fn update_settings(&mut self) {
        // LSP clamps attack/release to at least 8 samples, so the lookahead
        // must be at least that; otherwise `clamp(8, lookahead)` would panic.
        self.lookahead = ms_to_samples_floor(self.cfg.lookahead_ms, self.sample_rate).max(8);

        // Threshold: if it went down, lower the gains already in the buffer.
        if self.requested_threshold < self.threshold {
            let gnorm = self.requested_threshold / self.threshold.max(1.0e-9);
            let start = self.head;
            let end = (start + self.max_lookahead_samples).min(self.gain_buffer.len());
            for value in &mut self.gain_buffer[start..end] {
                *value *= gnorm;
            }
        }
        self.threshold = self.requested_threshold;
        self.knee = db_to_lin(self.cfg.knee_db);

        // ALR setup.
        let threshold = self.threshold * self.knee * GAIN_AMP_M_9_DB;
        let knee = db_to_lin(self.cfg.knee_smooth_db);
        let knee = if knee > 1.0 { 1.0 / knee } else { knee };
        let ks = threshold * knee;
        let ke = 2.0 * threshold - ks;
        let mut hermite = [0.0f32; 3];
        hermite[0] = (1.0 - 0.0) * 0.5 / (ks - ke);
        hermite[1] = 1.0 - 2.0 * hermite[0] * ks;
        hermite[2] = ks - (hermite[0] * ks + hermite[1]) * ks;
        self.alr.ks = ks;
        self.alr.ke = ke;
        self.alr.gain = threshold;
        self.alr.hermite = hermite;
        self.alr.attack = self.cfg.alr_attack_ms;
        self.alr.release = self.cfg.alr_release_ms;
        self.alr.enable = self.cfg.alr;
        let att = ms_to_samples_floor(self.cfg.alr_attack_ms, self.sample_rate) as f32;
        let rel = ms_to_samples_floor(self.cfg.alr_release_ms, self.sample_rate) as f32;
        self.alr.tau_attack = if att < 1.0 {
            1.0
        } else {
            ballistic_from_samples(att)
        };
        self.alr.tau_release = if rel < 1.0 {
            1.0
        } else {
            ballistic_from_samples(rel)
        };

        // Patch coefficients.
        let (attack, release) = self.attack_release_samples();
        if self.mode.is_herm() {
            self.init_sat(attack, release);
        } else if self.mode.is_exp() {
            self.init_exp(attack, release);
        } else {
            self.init_line(attack, release);
        }
    }

    pub fn reset(&mut self) {
        self.gain_buffer.fill(1.0);
        self.tmp.fill(0.0);
        self.head = 0;
        self.alr.envelope = 0.0;
        self.min_gain = 1.0;
    }

    /// Process one channel. `sc` is the current input; `gain` receives the
    /// linear gain to apply to the lookahead-delayed audio. Returns the
    /// minimum gain of the block.
    pub fn process(&mut self, sc: &[f32], gain: &mut [f32]) -> f32 {
        if !self.cfg.enabled {
            gain.fill(1.0);
            self.min_gain = 1.0;
            return 1.0;
        }
        let samples = sc.len().min(gain.len());
        if samples == 0 {
            return 1.0;
        }

        let lookahead = self.lookahead;
        let max_lookahead = self.max_lookahead_samples;
        let buf_gap = max_lookahead * 8;
        let mut processed = 0usize;
        let mut min_gain = 1.0f32;

        while processed < samples {
            let to_do = (samples - processed).min(BUF_GRANULARITY);
            let gbase = self.head + max_lookahead;

            // Reset the future gain area to unity.
            for i in 0..to_do {
                self.gain_buffer[gbase + max_lookahead * 3 + i] = 1.0;
            }

            // Sidechain-scaled gain buffer, absolute value.
            for i in 0..to_do {
                self.tmp[i] = (self.gain_buffer[gbase + i] * sc[processed + i]).abs();
            }

            if self.alr.enable {
                self.process_alr(gbase, &sc[processed..processed + to_do], to_do);
                for i in 0..to_do {
                    self.tmp[i] = (self.gain_buffer[gbase + i] * sc[processed + i]).abs();
                }
            }

            let mut knee = 1.0f32;
            let mut iterations = 0usize;
            loop {
                let (peak, value) = max_index(&self.tmp[..to_do]);
                if value <= self.threshold {
                    break;
                }
                let k = (value - (self.threshold * knee - 1.0e-6)) / value;
                if self.mode.is_herm() {
                    let patch = self.sat;
                    let dst = (gbase as isize + peak as isize - patch.n_middle as isize) as usize;
                    apply_sat_patch(&patch, &mut self.gain_buffer[dst..], k);
                } else if self.mode.is_exp() {
                    let patch = self.exp;
                    let dst = (gbase as isize + peak as isize - patch.n_middle as isize) as usize;
                    apply_exp_patch(&patch, &mut self.gain_buffer[dst..], k);
                } else {
                    let patch = self.line;
                    let dst = (gbase as isize + peak as isize - patch.n_middle as isize) as usize;
                    apply_line_patch(&patch, &mut self.gain_buffer[dst..], k);
                }

                for i in 0..to_do {
                    self.tmp[i] = (self.gain_buffer[gbase + i] * sc[processed + i]).abs();
                }

                iterations += 1;
                if iterations % LIMITER_PEAKS_MAX == 0 {
                    knee *= GAIN_LOWERING;
                }
            }

            // Output gain = gain buffer delayed by the lookahead.
            let out_base = gbase - lookahead;
            for i in 0..to_do {
                let value = self.gain_buffer[out_base + i];
                if value < min_gain {
                    min_gain = value;
                }
                gain[processed + i] = value;
            }

            self.head += to_do;
            if self.head >= buf_gap {
                // Keep the active window at the beginning of the buffer.
                self.gain_buffer
                    .copy_within(self.head..self.head + max_lookahead * 4, 0);
                self.head = 0;
            }

            processed += to_do;
        }

        self.min_gain = min_gain;
        min_gain
    }

    fn process_alr(&mut self, gbase: usize, sc: &[f32], samples: usize) {
        let mut e = self.alr.envelope;
        let alr = self.alr;
        for i in 0..samples {
            let s = sc[i];
            e += if s > e {
                alr.tau_attack * (s - e)
            } else {
                alr.tau_release * (s - e)
            };

            if e >= alr.ke {
                if e > 0.0 {
                    self.gain_buffer[gbase + i] *= alr.gain / e;
                }
            } else if e > alr.ks {
                self.gain_buffer[gbase + i] *=
                    alr.hermite[0] * e + alr.hermite[1] + alr.hermite[2] / e.max(1.0e-9);
            }
        }
        self.alr.envelope = e;
    }

    pub fn min_gain(&self) -> f32 {
        self.min_gain
    }

    /// Peak gain reduction of the last block, positive dB.
    pub fn gain_reduction_db(&self) -> f32 {
        (-lin_to_db(self.min_gain)).max(0.0)
    }
}

fn ballistic_from_samples(samples: f32) -> f32 {
    1.0 - (crate::math::LSP_BALLISTIC / samples).exp()
}

/// `interpolation::exponent`, stored in `[a, b, k]`.
fn exponent(p: &mut [f32; 4], x0: f32, y0: f32, x1: f32, y1: f32, k: f32) {
    let e = (k * (x0 - x1)).exp() as f64;
    let a = (f64::from(y0) - e * f64::from(y1)) / (1.0 - e);
    let b = (f64::from(y0) - a) / (k * x0).exp() as f64;
    p[0] = a as f32;
    p[1] = b as f32;
    p[2] = k;
    p[3] = 0.0;
}

/// `interpolation::linear`, stored in `[a, b]`.
fn linear(p: &mut [f32; 2], x0: f32, y0: f32, x1: f32, y1: f32) {
    let a = (y1 - y0) / (x1 - x0);
    p[0] = a;
    p[1] = y0 - a * x0;
}

#[inline]
fn max_index(buf: &[f32]) -> (usize, f32) {
    let mut index = 0usize;
    let mut max = buf.first().copied().unwrap_or(0.0);
    for (i, &value) in buf.iter().enumerate().skip(1) {
        if value > max {
            max = value;
            index = i;
        }
    }
    (index, max)
}

fn apply_sat_patch(patch: &Sat, dst: &mut [f32], amp: f32) {
    let mut t = 0i32;
    let mut i = 0usize;
    while t < patch.n_attack {
        let x = t as f32;
        dst[i] *= 1.0 - amp * cubic(&patch.v_attack, x);
        t += 1;
        i += 1;
    }
    while t < patch.n_plane {
        dst[i] *= 1.0 - amp;
        t += 1;
        i += 1;
    }
    while t < patch.n_release {
        let x = t as f32;
        dst[i] *= 1.0 - amp * cubic(&patch.v_release, x);
        t += 1;
        i += 1;
    }
}

fn apply_exp_patch(patch: &Exp, dst: &mut [f32], amp: f32) {
    let mut t = 0i32;
    let mut i = 0usize;
    while t < patch.n_attack {
        let x = t as f32;
        dst[i] *=
            1.0 - amp * (patch.v_attack[0] + patch.v_attack[1] * (patch.v_attack[2] * x).exp());
        t += 1;
        i += 1;
    }
    while t < patch.n_plane {
        dst[i] *= 1.0 - amp;
        t += 1;
        i += 1;
    }
    while t < patch.n_release {
        let x = t as f32;
        dst[i] *=
            1.0 - amp * (patch.v_release[0] + patch.v_release[1] * (patch.v_release[2] * x).exp());
        t += 1;
        i += 1;
    }
}

fn apply_line_patch(patch: &Line, dst: &mut [f32], amp: f32) {
    let mut t = 0i32;
    let mut i = 0usize;
    while t < patch.n_attack {
        let x = t as f32;
        dst[i] *= 1.0 - amp * (patch.v_attack[0] * x + patch.v_attack[1]);
        t += 1;
        i += 1;
    }
    while t < patch.n_plane {
        dst[i] *= 1.0 - amp;
        t += 1;
        i += 1;
    }
    while t < patch.n_release {
        let x = t as f32;
        dst[i] *= 1.0 - amp * (patch.v_release[0] * x + patch.v_release[1]);
        t += 1;
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn triangle(len: usize) -> Vec<f32> {
        let mut input = vec![0.0f32; len];
        let mut s = 0.0f32;
        let mut i = 0usize;
        while s < 0.999 {
            input[i] = s;
            s += 0.05;
            i += 1;
        }
        while s > 0.001 {
            input[i] = s;
            s -= 0.05;
            i += 1;
        }
        input
    }

    fn delay(input: &[f32], latency: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; input.len()];
        for i in 0..input.len() {
            if i >= latency {
                out[i] = input[i - latency];
            }
        }
        out
    }

    #[test]
    fn lsp_triangle_peak() {
        let buf_size = 4096;
        let input = triangle(buf_size);
        let latency = (5.0 * SR * 0.001) as usize;
        assert_eq!(latency, 240);

        let mut limiter = Limiter::new(
            48_000.0,
            20.0,
            LimiterConfig {
                threshold_db: lin_to_db(0.5),
                lookahead_ms: 5.0,
                attack_ms: 1.5,
                release_ms: 1.5,
                knee_db: 0.0,
                ..LimiterConfig::default()
            },
        );
        assert_eq!(limiter.lookahead_samples(), latency);

        let mut gain = vec![0.0f32; buf_size];
        limiter.process(&input, &mut gain);

        let delayed = delay(&input, latency);
        let out: Vec<f32> = delayed
            .iter()
            .zip(gain.iter())
            .map(|(x, g)| x * g)
            .collect();

        let max_out = out.iter().fold(0.0f32, |a, &b| a.max(b.abs()));
        let min_gain = gain.iter().fold(1.0f32, |a, &b| a.min(b));
        let max_gain = gain.iter().fold(0.0f32, |a, &b| a.max(b));

        assert!(max_out < 0.6, "max output = {max_out}");
        assert!(min_gain >= 0.0, "min gain = {min_gain}");
        assert!(max_gain >= 1.0, "max gain = {max_gain}");
        assert!((gain[0] - 1.0).abs() < 1.0e-4, "gain[0] = {}", gain[0]);

        let in_peak = input
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        let out_peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert_eq!(out_peak as isize - in_peak as isize, latency as isize);
    }

    #[test]
    fn ceiling_holds_for_all_modes() {
        for mode in 0..12 {
            let mut limiter = Limiter::new(
                48_000.0,
                20.0,
                LimiterConfig {
                    threshold_db: -0.1,
                    lookahead_ms: 5.0,
                    attack_ms: 2.0,
                    release_ms: 2.0,
                    mode,
                    ..LimiterConfig::default()
                },
            );
            let amplitude = db_to_lin(12.0);
            let input = vec![amplitude; 4_800];
            let mut gain = vec![0.0f32; input.len()];
            limiter.process(&input, &mut gain);
            let latency = limiter.lookahead_samples();
            for i in latency..input.len() {
                let out = input[i - latency] * gain[i];
                assert!(
                    out <= db_to_lin(-0.1) * 1.001,
                    "mode {mode}: out = {out} at {i}"
                );
            }
        }
    }

    #[test]
    fn alr_regulates_the_level() {
        // ALR is a downward level regulator in LSP: it pulls levels down
        // towards its own target, it does not boost quiet signals.
        let mut limiter = Limiter::new(
            48_000.0,
            20.0,
            LimiterConfig {
                threshold_db: 0.0,
                lookahead_ms: 5.0,
                attack_ms: 2.0,
                release_ms: 2.0,
                alr: true,
                ..LimiterConfig::default()
            },
        );
        let input = vec![0.5f32; 48_000]; // -6 dBFS, below the limiter threshold
        let mut gain = vec![0.0f32; input.len()];
        limiter.process(&input, &mut gain);
        let last = gain[gain.len() - 1];
        assert!(last < 0.8 && last > 0.1, "ALR gain = {last}");
    }

    #[test]
    fn tiny_lookahead_is_safe() {
        let mut limiter = Limiter::new(
            8_000.0,
            20.0,
            LimiterConfig {
                threshold_db: -1.0,
                lookahead_ms: 0.1,
                attack_ms: 0.25,
                release_ms: 0.25,
                ..LimiterConfig::default()
            },
        );
        assert!(limiter.lookahead_samples() >= 8);
        let input = vec![1.0f32; 256];
        let mut gain = vec![0.0f32; input.len()];
        limiter.process(&input, &mut gain);
        assert!(gain.iter().all(|g| g.is_finite() && *g <= 1.0));
    }

    #[test]
    fn bypass_passes_unity() {
        let mut limiter = Limiter::new(
            48_000.0,
            20.0,
            LimiterConfig {
                enabled: false,
                ..LimiterConfig::default()
            },
        );
        let input = vec![1.0f32; 128];
        let mut gain = vec![0.0f32; 128];
        limiter.process(&input, &mut gain);
        assert!(gain.iter().all(|&g| (g - 1.0).abs() < 1.0e-6));
    }
}
