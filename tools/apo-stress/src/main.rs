//! Drive the ApoStrip shared settings block while the APO is streaming.
//!
//! This is the live-knob stress client: it writes a continuous sweep of
//! settings at a fixed rate and reads the meter/heartbeat side.  Run it from an
//! unelevated shell while a capture stream is active.
//!
//!   apo-stress --seconds 30 --hz 60
//!   apo-stress --read-only --seconds 5
//!
//! It intentionally includes a slow limiter-lookahead sweep, which is the most
//! expensive live parameter change (LSP rebuilds its delay alignment).

use std::time::{Duration, Instant};

use apostrip_settings::Settings;
use shared::Mapping;

#[derive(Clone, Copy)]
struct Args {
    seconds: f32,
    hz: f32,
    read_only: bool,
}

fn main() {
    if let Err(message) = run() {
        eprintln!("apo-stress: {message}");
        std::process::exit(1);
    }
}

fn parse_args() -> Args {
    let mut seconds = 30.0f32;
    let mut hz = 60.0f32;
    let mut read_only = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--seconds" => {
                seconds = it.next().and_then(|v| v.parse().ok()).unwrap_or(30.0);
            }
            "--hz" => {
                hz = it.next().and_then(|v| v.parse().ok()).unwrap_or(60.0);
            }
            "--read-only" => read_only = true,
            "--help" | "-h" => {
                println!("apo-stress [--seconds N] [--hz N] [--read-only]");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    Args {
        seconds: seconds.clamp(0.0, 3600.0),
        hz: hz.clamp(1.0, 1000.0),
        read_only,
    }
}

fn run() -> Result<(), String> {
    let args = parse_args();
    let mapping = Mapping::create_or_open().map_err(|e| format!("shared block: {e}"))?;
    let block = mapping.block();
    let (rate, channels) = block.format();
    let mut current = Settings::default();
    let _ = block.read_settings(&mut current);
    println!(
        "apo-stress: format={rate} Hz/{channels} ch, {:.0}s at {:.0} Hz, read_only={}",
        args.seconds, args.hz, args.read_only
    );
    println!(
        "  current settings: hpf={:.1} Hz slope {} gate={:.1}/{:.1} comp={:.1}:{:.2} makeup {:.1} lim={:.1} dB/{:.2} ms mode {}",
        current.hpf_freq_hz,
        current.hpf_slope,
        current.gate_threshold_db,
        current.gate_zone_db,
        current.comp_threshold_db,
        current.comp_ratio,
        current.comp_makeup_db,
        current.lim_threshold_db,
        current.lim_lookahead_ms,
        current.lim_mode
    );

    let start = Instant::now();
    let mut original = Settings::default();
    let have_original = !args.read_only && block.read_settings(&mut original);
    let tick = Duration::from_secs_f32(1.0 / args.hz);
    let mut updates = 0u64;
    let mut meter_reads = 0u64;
    let mut heartbeat = block.heartbeat();
    let mut heartbeat_changes = 0u64;
    let mut in_min = f32::INFINITY;
    let mut in_max = f32::NEG_INFINITY;
    let mut out_min = f32::INFINITY;
    let mut out_max = f32::NEG_INFINITY;
    let mut gate_max = 0.0f32;
    let mut comp_max = 0.0f32;
    let mut lim_max = 0.0f32;
    let mut last_report = Instant::now();
    let mut result: Result<(), String> = Ok(());

    while start.elapsed() < Duration::from_secs_f32(args.seconds) {
        let t = start.elapsed().as_secs_f32();
        if !args.read_only {
            let mut s = Settings::voice_defaults();
            // Smooth, continuous knob motion; all values stay inside the
            // sanitized ranges and cross the useful part of each curve.
            s.gate_threshold_db = -45.0 + 12.0 * (t * 0.9).sin();
            s.gate_zone_db = -6.0 + 3.0 * (t * 0.7).sin();
            s.gate_release_ms = 100.0 + 60.0 * (t * 0.5).sin();
            s.comp_threshold_db = -18.0 + 8.0 * (t * 0.6).sin();
            s.comp_ratio = 3.0 + 1.5 * (t * 0.4).sin();
            s.comp_attack_ms = 10.0 + 5.0 * (t * 0.8).sin();
            s.comp_release_ms = 120.0 + 60.0 * (t * 0.3).sin();
            s.lim_threshold_db = -1.0 + 0.5 * (t * 0.5).sin();
            s.lim_lookahead_ms = 5.0 + 1.0 * (t * 0.25).sin();
            s.lim_linking = 50.0 + 50.0 * (t * 0.2).sin();
            block.write_settings(&s);
            updates += 1;
        }

        if let Some(meters) = block.meters() {
            meter_reads += 1;
            if meters.in_rms_l_db.is_finite() {
                in_min = in_min.min(meters.in_rms_l_db);
                in_max = in_max.max(meters.in_rms_l_db);
            }
            if meters.out_rms_l_db.is_finite() {
                out_min = out_min.min(meters.out_rms_l_db);
                out_max = out_max.max(meters.out_rms_l_db);
            }
            gate_max = gate_max.max(meters.gate_gr_db);
            comp_max = comp_max.max(meters.comp_gr_db);
            lim_max = lim_max.max(meters.lim_gr_db);
        }

        let hb = block.heartbeat();
        if hb != heartbeat {
            heartbeat = hb;
            heartbeat_changes += 1;
        }

        if last_report.elapsed() >= Duration::from_secs(2) {
            last_report = Instant::now();
            println!(
                "  t={:.1}s updates={updates} meters={meter_reads} heartbeats={heartbeat_changes} in_rms=[{in_min:.1},{in_max:.1}] out_rms=[{out_min:.1},{out_max:.1}]",
                start.elapsed().as_secs_f32()
            );
        }
        std::thread::sleep(tick);
    }

    println!(
        "apo-stress done: updates={updates} meters={meter_reads} heartbeat_changes={heartbeat_changes}"
    );
    println!(
        "  input RMS dB range [{in_min:.2}, {in_max:.2}], output [{out_min:.2}, {out_max:.2}]"
    );
    println!(
        "  max GR: gate {gate_max:.2} dB, compressor {comp_max:.2} dB, limiter {lim_max:.2} dB"
    );
    if updates == 0 && !args.read_only {
        result = Err("no settings were written".into());
    }
    if meter_reads == 0 {
        result = Err("no meter snapshots were readable; is the APO running?".into());
    }
    if have_original {
        block.write_settings(&original);
        println!("restored the pre-soak shared settings");
    }
    result
}
