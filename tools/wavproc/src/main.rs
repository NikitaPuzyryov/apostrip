mod wav;

use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use apostrip_core::{Processor, ProcessorConfig, ProcessorStats};
use apostrip_settings::{to_processor_config, Settings};

struct Args {
    input: PathBuf,
    output: PathBuf,
    bypass: bool,
    block: usize,
    out_format: wav::SampleFormat,
    trace: Option<PathBuf>,
    report: bool,
    config: ProcessorConfig,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("run with --help for usage");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let Some(args) = parse_args()? else {
        return Ok(());
    };

    let wav = wav::read_wav(&args.input)?;
    let channels = wav.channels as usize;
    if wav.samples.len() % channels != 0 {
        return Err("sample count is not a multiple of the channel count".into());
    }

    let mut config = args.config;
    config.sample_rate = wav.sample_rate;
    config.channels = channels;

    let mut processor = Processor::new(config);
    processor.set_enabled(!args.bypass);

    let mut output = vec![0.0f32; wav.samples.len()];
    let trace = match args.trace.as_ref() {
        Some(path) => Some(BufWriter::new(
            std::fs::File::create(path).map_err(|e| format!("{path:?}: {e}"))?,
        )),
        None => None,
    };
    let mut trace = trace;
    if let Some(trace) = trace.as_mut() {
        writeln!(
            trace,
            "time_s,input_rms_db,gate_gr_db,comp_gr_db,lim_gr_db,gate_open,comp_active,lim_active"
        )
        .map_err(|e| e.to_string())?;
    }

    let block_frames = args.block.max(1);
    let block_samples = block_frames * channels;
    let mut pos = 0usize;
    let mut max_gate = 0.0f32;
    let mut max_comp = 0.0f32;
    let mut max_lim = 0.0f32;
    while pos < wav.samples.len() {
        let end = (pos + block_samples).min(wav.samples.len());
        let stats = processor.process(&wav.samples[pos..end], &mut output[pos..end]);
        max_gate = max_gate.max(-stats.gate_gain_db);
        max_comp = max_comp.max(-stats.comp_gain_db);
        max_lim = max_lim.max(stats.limiter_gr_db);
        if let Some(trace) = trace.as_mut() {
            let time_s = pos as f32 / (channels as f32 * wav.sample_rate as f32);
            write_trace_row(trace, time_s, &stats)?;
        }
        pos = end;
    }

    // Push the last block through the delay line so the output lines up with
    // the input instead of ending early.
    let flush = processor.latency_samples() * channels;
    if flush > 0 {
        let zeros = vec![0.0f32; flush];
        let mut scratch = vec![0.0f32; flush];
        let mut done = 0usize;
        while done < flush {
            let n = (flush - done).min(block_samples);
            processor.process(&zeros[done..done + n], &mut scratch[done..done + n]);
            done += n;
        }
    }

    let input_peak = wav.samples.iter().fold(0.0f32, |a, b| a.max(b.abs()));
    let output_peak = output.iter().fold(0.0f32, |a, b| a.max(b.abs()));

    wav::write_wav(
        &args.output,
        &wav::Wav {
            sample_rate: wav.sample_rate,
            channels: wav.channels,
            samples: output,
        },
        args.out_format,
    )?;

    eprintln!(
        "{} Hz, {} ch, {} frames; bypass={}; input peak {:.2} dBFS; output peak {:.2} dBFS; latency {} samples",
        wav.sample_rate,
        wav.channels,
        wav.samples.len() / channels,
        args.bypass,
        apostrip_core::lin_to_db(input_peak),
        apostrip_core::lin_to_db(output_peak),
        processor.latency_samples(),
    );
    if args.report {
        eprintln!(
            "max gain reduction: gate {max_gate:.2} dB, compressor {max_comp:.2} dB, limiter {max_lim:.2} dB"
        );
    }
    Ok(())
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut input = None;
    let mut output = None;
    let mut bypass = false;
    let mut block = 480usize;
    let mut out_format = wav::SampleFormat::Float32;
    let mut trace = None;
    let mut report = false;
    let mut config = ProcessorConfig::default();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
        match arg.as_str() {
            "--help" | "-h" => {
                print_help();
                return Ok(None);
            }
            "--in" => input = Some(PathBuf::from(value()?)),
            "--out" => output = Some(PathBuf::from(value()?)),
            "--bypass" => bypass = true,
            "--block" => {
                block = value()?
                    .parse()
                    .map_err(|_| "--block must be a frame count".to_string())?
            }
            "--out-format" => {
                out_format = match value()?.as_str() {
                    "f32" | "float" => wav::SampleFormat::Float32,
                    "i16" | "pcm" => wav::SampleFormat::Pcm16,
                    other => return Err(format!("unknown output format {other}")),
                }
            }
            "--trace" => trace = Some(PathBuf::from(value()?)),
            "--report" => report = true,
            "--preset" => {
                let settings = match value()?.as_str() {
                    "voice" => Settings::voice_defaults(),
                    "music" => Settings::music_defaults(),
                    "lsp" => Settings::lsp_defaults(),
                    other => return Err(format!("unknown preset {other}")),
                };
                config = to_processor_config(48_000, 1, &settings);
            }
            "--hpf" => config.hpf.enabled = true,
            "--no-hpf" => config.hpf.enabled = false,
            "--hpf-freq" => config.hpf.freq_hz = parse_f32(&value()?, "--hpf-freq")?,
            "--hpf-slope" => {
                config.hpf.slope = value()?
                    .parse()
                    .map_err(|_| "--hpf-slope must be 1..4".to_string())?
            }
            "--hpf-lr" => config.hpf.mode = apostrip_core::HpfMode::LinkwitzRiley,
            "--hpf-bwc" => config.hpf.mode = apostrip_core::HpfMode::Butterworth,
            "--gate" => config.gate.enabled = true,
            "--no-gate" => config.gate.enabled = false,
            "--gate-threshold-db" => {
                config.gate.threshold_db = parse_f32(&value()?, "--gate-threshold-db")?
            }
            "--gate-zone-db" => config.gate.zone_db = parse_f32(&value()?, "--gate-zone-db")?,
            "--gate-attack-ms" => config.gate.attack_ms = parse_f32(&value()?, "--gate-attack-ms")?,
            "--gate-hold-ms" => config.gate.hold_ms = parse_f32(&value()?, "--gate-hold-ms")?,
            "--gate-release-ms" => {
                config.gate.release_ms = parse_f32(&value()?, "--gate-release-ms")?
            }
            "--gate-reduction-db" => {
                config.gate.reduction_db = parse_f32(&value()?, "--gate-reduction-db")?
            }
            "--comp" => config.comp.enabled = true,
            "--no-comp" => config.comp.enabled = false,
            "--comp-threshold-db" => {
                config.comp.threshold_db = parse_f32(&value()?, "--comp-threshold-db")?
            }
            "--comp-ratio" => config.comp.ratio = parse_f32(&value()?, "--comp-ratio")?,
            "--comp-knee-db" => config.comp.knee_db = parse_f32(&value()?, "--comp-knee-db")?,
            "--comp-attack-ms" => config.comp.attack_ms = parse_f32(&value()?, "--comp-attack-ms")?,
            "--comp-hold-ms" => config.comp.hold_ms = parse_f32(&value()?, "--comp-hold-ms")?,
            "--comp-release-ms" => {
                config.comp.release_ms = parse_f32(&value()?, "--comp-release-ms")?
            }
            "--comp-makeup-db" => config.comp.makeup_db = parse_f32(&value()?, "--comp-makeup-db")?,
            "--limiter" => config.lim.enabled = true,
            "--no-limiter" => config.lim.enabled = false,
            "--limiter-threshold-db" => {
                config.lim.threshold_db = parse_f32(&value()?, "--limiter-threshold-db")?
            }
            "--lookahead-ms" => config.lim.lookahead_ms = parse_f32(&value()?, "--lookahead-ms")?,
            "--attack-ms" => config.lim.attack_ms = parse_f32(&value()?, "--attack-ms")?,
            "--release-ms" => config.lim.release_ms = parse_f32(&value()?, "--release-ms")?,
            "--limiter-knee-db" => config.lim.knee_db = parse_f32(&value()?, "--limiter-knee-db")?,
            "--limiter-knee-smooth-db" => {
                config.lim.knee_smooth_db = parse_f32(&value()?, "--limiter-knee-smooth-db")?
            }
            "--linking" => config.lim.linking = parse_f32(&value()?, "--linking")?,
            "--limiter-mode" => {
                config.lim.mode = value()?
                    .parse()
                    .map_err(|_| "--limiter-mode must be 0..11".to_string())?
            }
            "--alr" => config.lim.alr = true,
            "--no-alr" => config.lim.alr = false,
            "--alr-attack-ms" => {
                config.lim.alr_attack_ms = parse_f32(&value()?, "--alr-attack-ms")?
            }
            "--alr-release-ms" => {
                config.lim.alr_release_ms = parse_f32(&value()?, "--alr-release-ms")?
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }

    let input = input.ok_or("--in is required")?;
    let output = output.ok_or("--out is required")?;
    Ok(Some(Args {
        input,
        output,
        bypass,
        block,
        out_format,
        trace,
        report,
        config,
    }))
}

fn write_trace_row(
    out: &mut impl Write,
    time_s: f32,
    stats: &ProcessorStats,
) -> Result<(), String> {
    writeln!(
        out,
        "{:.3},{:.2},{:.2},{:.2},{:.2},{},{},{}",
        time_s,
        stats.input_rms_db,
        -stats.gate_gain_db,
        -stats.comp_gain_db,
        stats.limiter_gr_db,
        (stats.gate_gain_db > -0.01) as u32,
        (stats.comp_gain_db < -0.01) as u32,
        (stats.limiter_gr_db > 0.01) as u32,
    )
    .map_err(|e| e.to_string())
}

fn parse_f32(text: &str, name: &str) -> Result<f32, String> {
    text.parse::<f32>()
        .map_err(|_| format!("{name} expects a number, got {text}"))
}

fn print_help() {
    println!(
        "wavproc - offline LSP-style dynamics chain\n\
         \n\
         Required:\n\
           --in <file.wav>          PCM16 or float32 WAV\n\
           --out <file.wav>         output WAV\n\
         \n\
         Options:\n\
           --bypass                 bit-exact passthrough\n\
           --block <frames>         processing chunk size (default 480)\n\
           --out-format f32|i16     output format (default f32)\n\
           --trace <out.csv>        per-block DSP trace\n\
           --report                print per-stage maximum gain reduction\n\
           --preset voice|music|lsp  load a full preset before the flags above\n\
         \n\
         High-pass:\n\
           --hpf / --no-hpf         enable/disable (default on)\n\
           --hpf-freq <hz>          default 80\n\
           --hpf-slope <1..4>       default 2 (24 dB/oct)\n\
           --hpf-lr | --hpf-bwc     Linkwitz-Riley or Butterworth\n\
         \n\
         Gate:\n\
           --gate / --no-gate\n\
           --gate-threshold-db      default -45\n\
           --gate-zone-db           default -6\n\
           --gate-attack-ms         default 2\n\
           --gate-hold-ms           default 150\n\
           --gate-release-ms        default 250\n\
           --gate-reduction-db      default -60\n\
         \n\
         Compressor:\n\
           --comp / --no-comp\n\
           --comp-threshold-db      default -18\n\
           --comp-ratio             default 3\n\
           --comp-knee-db           default -6\n\
           --comp-attack-ms         default 10\n\
           --comp-hold-ms           default 0\n\
           --comp-release-ms        default 120\n\
           --comp-makeup-db         default 0\n\
         \n\
         Limiter:\n\
           --limiter / --no-limiter\n\
           --limiter-threshold-db   default -1\n\
           --lookahead-ms           default 5\n\
           --attack-ms              default 5\n\
           --release-ms             default 5\n\
           --limiter-knee-db        default 0\n\
           --limiter-knee-smooth-db default -5 (ALR)\n\
           --linking <0..100>       default 100\n\
           --limiter-mode <0..11>   default 0 (HERM_THIN)\n\
           --alr / --no-alr\n\
           --alr-attack-ms          default 5\n\
           --alr-release-ms         default 50\n"
    );
}
