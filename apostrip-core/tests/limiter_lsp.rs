//! Integration tests for the ported LSP limiter.
//!
//! The first test mirrors `lsp-dsp-units/src/test/utest/dynamics/limiter.cpp`:
//! a triangular peak through the limiter, checking the ceiling, the reported
//! latency and that the peak is delayed by exactly the lookahead.

use apostrip_core::limiter::LimiterMode;
use apostrip_core::{db_to_lin, lin_to_db, Limiter, LimiterConfig};

const SR: f32 = 48_000.0;

fn triangle(len: usize) -> Vec<f32> {
    let mut input = vec![0.0f32; len];
    let mut s = 0.0f32;
    let mut i = 0usize;
    while s < 0.999 && i < len {
        input[i] = s;
        s += 0.05;
        i += 1;
    }
    while s > 0.001 && i < len {
        input[i] = s;
        s -= 0.05;
        i += 1;
    }
    input
}

fn delay(input: &[f32], latency: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; input.len()];
    out[latency..].copy_from_slice(&input[..input.len() - latency]);
    out
}

#[test]
fn lsp_triangle_peak() {
    let buf_size = 4096;
    let input = triangle(buf_size);
    let latency = (5.0 * SR * 0.001) as usize;
    assert_eq!(latency, 240);

    let mut limiter = Limiter::new(
        SR,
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
    assert!(
        (gain[buf_size - 1] - 1.0).abs() < 1.0e-4,
        "gain[last] = {}",
        gain[buf_size - 1]
    );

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
fn trapezoid_peak_stays_below_threshold() {
    let buf_size = 4096;
    let mut input = triangle(buf_size);
    // Flatten the top into a trapezoid.
    for sample in input.iter_mut() {
        if *sample > 0.9 {
            *sample = 0.99;
        }
    }

    let mut limiter = Limiter::new(
        SR,
        20.0,
        LimiterConfig {
            threshold_db: lin_to_db(0.5),
            lookahead_ms: 5.0,
            attack_ms: 1.5,
            release_ms: 1.5,
            ..LimiterConfig::default()
        },
    );
    let latency = limiter.lookahead_samples();
    let mut gain = vec![0.0f32; buf_size];
    limiter.process(&input, &mut gain);

    let delayed = delay(&input, latency);
    for i in latency..buf_size {
        let out = delayed[i] * gain[i];
        assert!(out <= 0.6, "out = {out} at {i}");
    }
}

#[test]
fn ceiling_holds_at_every_mode_and_rate() {
    for sample_rate in [44_100.0f32, 48_000.0, 96_000.0] {
        for mode in 0..12 {
            let mut limiter = Limiter::new(
                sample_rate,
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
            let ceiling = db_to_lin(-0.1) * 1.001;
            for i in latency..input.len() {
                let out = input[i - latency] * gain[i];
                assert!(
                    out <= ceiling,
                    "{sample_rate} Hz mode {mode}: out = {out} at {i}"
                );
            }
        }
    }
}

#[test]
fn mode_enum_round_trips() {
    for value in 0..12u32 {
        let mode = LimiterMode::from_u32(value);
        assert_eq!(mode.to_u32(), value);
    }
    assert_eq!(LimiterMode::from_u32(99).to_u32(), 0);
}
