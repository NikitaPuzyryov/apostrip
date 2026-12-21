//! LSP host proof for the LSP integration.
//!
//! Two modes:
//!
//! * `--probe` (default) instantiates the real LSP LV2 chain, measures the
//!   limiter's `out_latency`, and feeds an impulse through it to prove the
//!   reported latency is the real audio delay.
//! * `--ui` opens the four genuine LSP UIs against a shadow chain and feeds it
//!   a looping WAV (or a generated sine) so knobs, meters and graphs are live.
//!
//! No audio is played in either mode; this is a host/harness, not the APO.

#[path = "wav.rs"]
mod wav;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use apostrip_core::Processor;
use apostrip_settings::{to_lsp_ports, to_processor_config, Settings};
use lsp_host::dsp::{Chain, Lv2Library};
use lsp_host::ui::{UiInstance, UiLibrary};
use lsp_meta::{PluginKind, Variant};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, IsWindow, KillTimer, MoveWindow, SetTimer, ShowWindow,
    TranslateMessage, MSG, SW_SHOW, WM_TIMER,
};

use wav::read_wav;

const DEFAULT_BUNDLE: &str = r"C:\Program Files\Common Files\LV2\lsp-plugins.lv2";

struct Args {
    bundle: PathBuf,
    dsp: Option<PathBuf>,
    ui: Option<PathBuf>,
    wav: Option<PathBuf>,
    sample_rate: u32,
    channels: usize,
    max_frames: usize,
    probe: bool,
    ui_mode: bool,
    ab: bool,
    preset: String,
    solo: Option<String>,
    seconds: u64,
}

impl Default for Args {
    fn default() -> Self {
        let local = PathBuf::from("dist/lsp/lv2/lsp-plugins.lv2");
        let bundle = if local.exists() {
            local
        } else {
            PathBuf::from(DEFAULT_BUNDLE)
        };
        Self {
            bundle,
            dsp: None,
            ui: None,
            wav: None,
            sample_rate: 48_000,
            channels: 1,
            max_frames: 4096,
            probe: false,
            ui_mode: false,
            ab: false,
            preset: "voice".to_string(),
            solo: None,
            seconds: 8,
        }
    }
}

fn usage() -> ! {
    eprintln!(
        "lsp-ui-demo [--probe] [--ui] [--bundle DIR] [--dsp DLL] [--ui-dll DLL]\n\
         \x20             [--wav FILE] [--rate HZ] [--channels N] [--seconds N]\n\
         \n\
         --probe       run the impulse latency proof (default when --ui is absent)\n\
         --ui          open the four native LSP UIs\n\
         --ab          process --wav through the Rust chain and the LSP chain\n\
         --preset      voice (default), music or lsp for --ab\n\
         --solo        hpf, gate, compressor or limiter for --ab\n\
         --seconds 0   keep the UI windows open until they are closed\n\
         --bundle      default: {DEFAULT_BUNDLE}"
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--probe" => args.probe = true,
            "--ui" => args.ui_mode = true,
            "--ab" => args.ab = true,
            "--preset" => args.preset = it.next().unwrap_or_else(|| usage()),
            "--solo" => args.solo = Some(it.next().unwrap_or_else(|| usage())),
            "--bundle" => args.bundle = PathBuf::from(it.next().unwrap_or_else(|| usage())),
            "--dsp" => args.dsp = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--ui-dll" => args.ui = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--wav" => args.wav = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--rate" => {
                args.sample_rate = it
                    .next()
                    .unwrap_or_else(|| usage())
                    .parse()
                    .unwrap_or_else(|_| usage())
            }
            "--channels" => {
                args.channels = it
                    .next()
                    .unwrap_or_else(|| usage())
                    .parse()
                    .unwrap_or_else(|_| usage())
            }
            "--max-frames" => {
                args.max_frames = it
                    .next()
                    .unwrap_or_else(|| usage())
                    .parse()
                    .unwrap_or_else(|_| usage())
            }
            "--seconds" => {
                args.seconds = it
                    .next()
                    .unwrap_or_else(|| usage())
                    .parse()
                    .unwrap_or_else(|_| usage())
            }
            "-h" | "--help" => usage(),
            other => {
                eprintln!("unknown argument: {other}");
                usage();
            }
        }
    }
    if !args.probe && !args.ui_mode && !args.ab {
        args.probe = true;
    }
    args
}

fn dsp_path(args: &Args) -> PathBuf {
    args.dsp
        .clone()
        .unwrap_or_else(|| args.bundle.join("lsp-plugins-lv2.dll"))
}

fn ui_path(args: &Args) -> PathBuf {
    args.ui
        .clone()
        .unwrap_or_else(|| args.bundle.join("lsp-plugins-lv2ui.dll"))
}

pub fn main() {
    let args = parse_args();
    if let Err(e) = run(&args) {
        eprintln!("lsp-ui-demo: {e}");
        std::process::exit(1);
    }
}

fn run(args: &Args) -> Result<(), Box<dyn std::error::Error>> {
    let dsp_path = dsp_path(args);
    let ui_path = ui_path(args);
    if !dsp_path.exists() {
        return Err(format!("DSP DLL not found: {}", dsp_path.display()).into());
    }
    println!("lsp-ui-demo: LSP metadata {}", lsp_meta::LSP_VERSION);
    println!("  bundle: {}", args.bundle.display());
    println!("  DSP:    {}", dsp_path.display());
    if args.ui_mode {
        println!("  UI:     {}", ui_path.display());
    }
    println!(
        "  {} Hz, {} channel(s), max block {}",
        args.sample_rate, args.channels, args.max_frames
    );

    if args.ab {
        return run_ab(args, &dsp_path);
    }

    let lib = Lv2Library::load(&dsp_path)?;
    let descriptors = lib.descriptors();
    println!("  lv2_descriptor exports {} plugins", descriptors.len());
    for desc in &descriptors {
        let uri = unsafe { std::ffi::CStr::from_ptr(desc.uri) }.to_string_lossy();
        if ["filter", "gate", "compressor", "limiter"]
            .iter()
            .any(|needle| uri.contains(needle))
        {
            println!("    {uri}");
        }
    }

    let mut chain = Chain::new(
        lib.clone(),
        args.sample_rate,
        args.channels,
        args.max_frames,
        &args.bundle,
    )?;
    configure_chain(&mut chain);
    let probed = chain.probe_latency(512)?;
    print_latencies(&chain, probed);

    if args.probe {
        impulse_probe(&mut chain)?;
    }
    if args.ui_mode {
        run_ui(args, &ui_path, lib.clone(), chain)?;
    }
    Ok(())
}

fn configure_chain(chain: &mut Chain) {
    // The same starting point as the ApoStrip voice chain: IIR high-pass, no
    // gate/compressor lookahead, 5 ms limiter lookahead, all stages enabled.
    chain.set_port(PluginKind::Hpf, "mode", 0.0);
    chain.set_port(PluginKind::Hpf, "enabled", 1.0);
    chain.set_port(PluginKind::Gate, "scl", 0.0);
    chain.set_port(PluginKind::Gate, "enabled", 1.0);
    chain.set_port(PluginKind::Compressor, "sla", 0.0);
    chain.set_port(PluginKind::Compressor, "enabled", 1.0);
    chain.set_port(PluginKind::Limiter, "lk", 5.0);
    chain.set_port(PluginKind::Limiter, "enabled", 1.0);
}

fn run_ab(args: &Args, dsp_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let wav_path = args.wav.as_ref().ok_or("--ab requires --wav <file>")?;
    let wav = read_wav(wav_path).map_err(|e| format!("{}: {e}", wav_path.display()))?;
    let channels = wav.channels as usize;
    if channels == 0 || channels > 2 {
        return Err(format!("--ab supports mono or stereo WAV, got {channels}").into());
    }
    if wav.samples.len() % channels != 0 {
        return Err("WAV sample count is not a multiple of the channel count".into());
    }
    let sample_rate = wav.sample_rate;
    let settings = match args.preset.as_str() {
        "voice" => Settings::voice_defaults(),
        "music" => Settings::music_defaults(),
        "lsp" => Settings::lsp_defaults(),
        other => return Err(format!("unknown preset {other}").into()),
    };
    let settings = if let Some(solo) = args.solo.as_deref() {
        let mut s = settings;
        match solo {
            "hpf" => {
                s.hpf_enabled = true;
                s.gate_enabled = false;
                s.comp_enabled = false;
                s.lim_enabled = false;
            }
            "gate" => {
                s.hpf_enabled = false;
                s.gate_enabled = true;
                s.comp_enabled = false;
                s.lim_enabled = false;
            }
            "compressor" | "comp" => {
                s.hpf_enabled = false;
                s.gate_enabled = false;
                s.comp_enabled = true;
                s.lim_enabled = false;
            }
            "limiter" | "lim" => {
                s.hpf_enabled = false;
                s.gate_enabled = false;
                s.comp_enabled = false;
                s.lim_enabled = true;
            }
            other => return Err(format!("unknown solo stage {other}").into()),
        }
        s.enabled = true;
        s
    } else {
        settings
    };

    let max_frames = args.max_frames.max(1);
    let mut rust = Processor::new(to_processor_config(sample_rate, channels, &settings));
    rust.set_enabled(settings.enabled);

    let lib = Lv2Library::load(dsp_path)?;
    let mut lsp = Chain::new(lib, sample_rate, channels, max_frames, &args.bundle)?;
    for port in to_lsp_ports(&settings).iter() {
        lsp.set_port(port.kind, port.symbol, port.value);
    }
    lsp.probe_latency(max_frames.min(512))?;

    let mut rust_out = vec![0.0f32; wav.samples.len()];
    let mut lsp_out = vec![0.0f32; wav.samples.len()];
    let block_frames = 480usize.min(max_frames).max(1);
    let block_samples = block_frames * channels;
    let mut pos = 0usize;
    while pos < wav.samples.len() {
        let end = (pos + block_samples).min(wav.samples.len());
        let frames = (end - pos) / channels;
        rust.process(&wav.samples[pos..end], &mut rust_out[pos..end]);
        lsp.process(&wav.samples[pos..end], &mut lsp_out[pos..end], frames)?;
        pos = end;
    }

    let rust_lat = rust.latency_samples();
    let lsp_lat = lsp.latency_samples() as usize;
    let rust_start = rust_lat * channels;
    let lsp_start = lsp_lat * channels;
    let aligned = rust_out
        .len()
        .saturating_sub(rust_start)
        .min(lsp_out.len().saturating_sub(lsp_start));
    let mut max_diff = 0.0f32;
    let mut sum_diff = 0.0f64;
    let mut sum_ref = 0.0f64;
    let mut sum_sig = 0.0f64;
    for i in 0..aligned {
        let a = rust_out[rust_start + i];
        let b = lsp_out[lsp_start + i];
        let d = (a - b).abs();
        if d > max_diff {
            max_diff = d;
        }
        sum_diff += (d as f64) * (d as f64);
        sum_ref += (a as f64) * (a as f64);
        sum_sig += (b as f64) * (b as f64);
    }
    let rms_diff = if aligned > 0 {
        (sum_diff / aligned as f64).sqrt()
    } else {
        0.0
    };
    let rms_ref = (sum_ref / aligned.max(1) as f64).sqrt();
    let rms_sig = (sum_sig / aligned.max(1) as f64).sqrt();
    let rust_peak = peak_of(&rust_out);
    let lsp_peak = peak_of(&lsp_out);

    std::fs::create_dir_all("dist")?;
    let rust_path = Path::new("dist/lsp-ab-rust.wav");
    let lsp_path = Path::new("dist/lsp-ab-lsp.wav");
    wav::write_wav(
        rust_path,
        &wav::Wav {
            sample_rate,
            channels: wav.channels,
            samples: rust_out,
        },
        wav::SampleFormat::Float32,
    )
    .map_err(|e| format!("{}: {e}", rust_path.display()))?;
    wav::write_wav(
        lsp_path,
        &wav::Wav {
            sample_rate,
            channels: wav.channels,
            samples: lsp_out,
        },
        wav::SampleFormat::Float32,
    )
    .map_err(|e| format!("{}: {e}", lsp_path.display()))?;

    println!(
        "  A/B preset={} rate={} ch={} frames={}",
        args.preset,
        sample_rate,
        channels,
        wav.samples.len() / channels
    );
    println!(
        "    Rust: latency {} samples, RMS {:.2} dB, peak {:.2} dB",
        rust_lat,
        apostrip_core::lin_to_db(rms_ref as f32),
        apostrip_core::lin_to_db(rust_peak)
    );
    println!(
        "    LSP:  latency {} samples, RMS {:.2} dB, peak {:.2} dB",
        lsp_lat,
        apostrip_core::lin_to_db(rms_sig as f32),
        apostrip_core::lin_to_db(lsp_peak)
    );
    println!(
        "    aligned {} samples: max |diff| {:.6}, RMS diff {:.2} dB",
        aligned,
        max_diff,
        apostrip_core::lin_to_db(rms_diff as f32)
    );
    println!(
        "    wrote {} and {}",
        rust_path.display(),
        lsp_path.display()
    );
    Ok(())
}

fn peak_of(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |a, b| a.max(b.abs()))
}

fn print_latencies(chain: &Chain, probed: u64) {
    println!("  latency probe: {probed} samples");
    for plugin in chain.plugins() {
        println!(
            "    {:<11} {} ({} ports): {} samples",
            plugin.meta().kind.name(),
            plugin.meta().variant_name(),
            plugin.meta().ports.len(),
            plugin.latency_samples()
        );
    }
    println!(
        "  chain latency: {} samples ({} us, {} ms)",
        chain.latency_samples(),
        chain.latency_samples() as u128 * 1_000_000 / chain.sample_rate() as u128,
        chain.latency_samples() as f64 * 1000.0 / chain.sample_rate() as f64
    );
}

fn impulse_probe(chain: &mut Chain) -> Result<(), Box<dyn std::error::Error>> {
    let channels = chain.channels();
    let n = 4096usize;
    let mut input: Vec<Vec<f32>> = (0..channels).map(|_| vec![0.0; n]).collect();
    let mut output: Vec<Vec<f32>> = (0..channels).map(|_| vec![0.0; n]).collect();
    for channel in &mut input {
        channel[0] = 1.0;
    }
    let limiter = chain
        .plugin_mut(PluginKind::Limiter)
        .ok_or("limiter plugin missing")?;
    let reported = limiter.latency_samples();
    limiter.process_planar(&input, &mut output, n)?;

    let mut peak = 0usize;
    let mut peak_value = 0.0f32;
    for channel in &output {
        for (i, &sample) in channel.iter().enumerate() {
            if sample.abs() > peak_value.abs() {
                peak_value = sample;
                peak = i;
            }
        }
    }
    println!("  limiter impulse:");
    println!("    reported out_latency: {reported} samples");
    println!("    output peak at:       {peak} samples (value {peak_value:.6})");
    let first_nonzero = output[0]
        .iter()
        .position(|sample| sample.abs() > 1e-6)
        .unwrap_or(0);
    println!("    first non-zero at:    {first_nonzero} samples");
    if reported == 0 {
        println!("    WARNING: out_latency is zero; the probe cannot validate it");
    } else if (peak as i64 - reported as i64).abs() <= 1 {
        println!("    OK: measured delay matches out_latency");
    } else {
        println!(
            "    MISMATCH: measured {peak}, reported {reported} (delta {})",
            peak as i64 - reported as i64
        );
    }
    chain.reset();
    Ok(())
}

struct Demo {
    chain: Chain,
    uis: Vec<(PluginKind, UiInstance)>,
    wav: Option<wav::Wav>,
    wav_pos: usize,
    phase: f32,
    frames: u64,
    ui_writes: u64,
    atom_writes: u64,
    host_events: u64,
    idle_calls: u64,
    last_report: Instant,
    started: Instant,
    seconds: u64,
    channels: usize,
    sample_rate: u32,
    frames_per_tick: usize,
}

fn run_ui(
    args: &Args,
    ui_path: &Path,
    lib: Arc<Lv2Library>,
    mut chain: Chain,
) -> Result<(), Box<dyn std::error::Error>> {
    if !ui_path.exists() {
        return Err(format!("UI DLL not found: {}", ui_path.display()).into());
    }
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            return Err(format!("CoInitializeEx failed: {hr:?}").into());
        }
    }
    let ui_lib = UiLibrary::load(ui_path)?;
    println!(
        "  lv2ui_descriptor exports {} UIs",
        ui_lib.descriptor_count()
    );

    let (wav, sample_rate, channels) = match &args.wav {
        Some(path) => {
            let wav = read_wav(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let rate = wav.sample_rate;
            let channels = args.channels.max(1);
            println!(
                "  WAV: {} ({} Hz, {} ch, {} frames)",
                path.display(),
                wav.sample_rate,
                wav.channels,
                wav.samples.len() / wav.channels.max(1) as usize
            );
            (Some(wav), rate, channels)
        }
        None => (None, args.sample_rate, args.channels.max(1)),
    };

    // The WAV sample rate can differ from the chain's; rebuild the chain in
    // that case so the LSP plugins and the UI agree on the rate.
    if sample_rate != chain.sample_rate() || channels != chain.channels() {
        chain = Chain::new(
            lib.clone(),
            sample_rate,
            channels,
            args.max_frames,
            &args.bundle,
        )?;
        configure_chain(&mut chain);
        chain.probe_latency(512)?;
        print_latencies(&chain, chain.latency_samples());
    }

    let mut uis = Vec::new();
    for kind in PluginKind::ALL {
        let plugin = chain.plugin(kind).ok_or("plugin missing")?;
        match UiInstance::new(
            ui_lib.clone(),
            plugin.meta(),
            plugin.handle(),
            plugin.urid_map(),
            sample_rate,
            args.max_frames,
            None,
            &args.bundle,
        ) {
            Ok(ui_instance) => {
                let widget = ui_instance.widget();
                println!(
                    "  UI {:<11} {} -> HWND {:?}",
                    kind.name(),
                    plugin.meta().ui_uri,
                    widget.0
                );
                unsafe {
                    let _ = ShowWindow(widget, SW_SHOW);
                    if let Some((w, h)) = ui_instance.requested_size() {
                        let _ = MoveWindow(
                            widget,
                            120 + uis.len() as i32 * 40,
                            120 + uis.len() as i32 * 40,
                            w,
                            h,
                            true,
                        );
                    }
                }
                uis.push((kind, ui_instance));
            }
            Err(e) => {
                eprintln!("  UI {} failed: {e}", kind.name());
            }
        }
    }
    if uis.is_empty() {
        unsafe { CoUninitialize() };
        return Err("no LSP UI could be instantiated".into());
    }

    // Push the shadow chain's current control-port values into each native UI
    // so its widgets start in sync.  The LSP UI also has direct instance
    // access for subsequent syncs; this exercises the host -> UI path.
    let mut host_events = 0u64;
    for (kind, ui) in &uis {
        if let Some(plugin) = chain.plugin(*kind) {
            for port in plugin.meta().ports.iter().filter(|p| p.is_control()) {
                if let Some(value) = plugin.port_value(port.symbol) {
                    ui.port_event_float(port.index, value);
                    host_events += 1;
                }
            }
        }
    }
    println!("  host->UI port events: {host_events}");

    let frames_per_tick = (sample_rate / 30).max(64) as usize;
    let mut demo = Demo {
        chain,
        uis,
        wav,
        wav_pos: 0,
        phase: 0.0,
        frames: 0,
        ui_writes: 0,
        atom_writes: 0,
        host_events,
        idle_calls: 0,
        last_report: Instant::now(),
        started: Instant::now(),
        seconds: args.seconds,
        channels,
        sample_rate,
        frames_per_tick,
    };
    demo.message_loop();
    // The UI holds the instance-access pointer; drop it while the chain is
    // still alive (and before leaving COM).
    demo.uis.clear();
    unsafe { CoUninitialize() };
    Ok(())
}

impl Demo {
    fn message_loop(&mut self) {
        let timer = unsafe { SetTimer(None, 0, 33, None) };
        if timer == 0 {
            eprintln!("  SetTimer failed; running without a UI refresh timer");
        }
        let mut msg = MSG::default();
        loop {
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if !ret.as_bool() {
                break;
            }
            if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
                self.tick();
                if self.seconds > 0 && self.started.elapsed() >= Duration::from_secs(self.seconds) {
                    break;
                }
                if self.seconds == 0
                    && self
                        .uis
                        .iter()
                        .all(|(_, ui)| !unsafe { IsWindow(Some(ui.widget())) }.as_bool())
                {
                    break;
                }
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if timer != 0 {
            unsafe {
                let _ = KillTimer(None, timer);
            }
        }
        self.report();
    }

    fn tick(&mut self) {
        let frames = self.frames_per_tick;
        let mut input = vec![0.0f32; frames * self.channels];
        self.fill_input(&mut input, frames);
        let mut output = vec![0.0f32; frames * self.channels];
        if let Err(e) = self.chain.process(&input, &mut output, frames) {
            eprintln!("  process failed: {e}");
        }
        self.frames += frames as u64;

        let writes = self
            .uis
            .iter()
            .flat_map(|(kind, ui)| ui.drain_writes().into_iter().map(move |w| (*kind, w)))
            .collect::<Vec<_>>();
        for (kind, write) in writes {
            if write.format == 0 && write.data.len() == 4 {
                let value = f32::from_ne_bytes([
                    write.data[0],
                    write.data[1],
                    write.data[2],
                    write.data[3],
                ]);
                let symbol = self.chain.plugin(kind).and_then(|plugin| {
                    plugin
                        .meta()
                        .ports
                        .iter()
                        .find(|p| p.index == write.port)
                        .map(|p| p.symbol)
                });
                if let Some(symbol) = symbol {
                    self.chain.set_port(kind, symbol, value);
                }
                self.ui_writes += 1;
            } else {
                self.atom_writes += 1;
            }
        }

        for (_, ui) in &self.uis {
            ui.idle();
            self.idle_calls += 1;
            if let Some((w, h)) = ui.requested_size() {
                let widget = ui.widget();
                unsafe {
                    let _ = MoveWindow(widget, 120, 120, w, h, true);
                }
            }
        }

        if self.last_report.elapsed() >= Duration::from_secs(2) {
            self.report();
        }
    }

    fn fill_input(&mut self, out: &mut [f32], frames: usize) {
        if let Some(wav) = &self.wav {
            let wav_channels = wav.channels.max(1) as usize;
            let wav_frames = wav.samples.len() / wav_channels;
            for frame in 0..frames {
                if wav_frames == 0 {
                    break;
                }
                let pos = self.wav_pos % wav_frames;
                for ch in 0..self.channels {
                    let sample = if wav_channels == 1 {
                        wav.samples[pos]
                    } else if self.channels == 1 {
                        let mut sum = 0.0;
                        for c in 0..wav_channels {
                            sum += wav.samples[pos * wav_channels + c];
                        }
                        sum / wav_channels as f32
                    } else {
                        wav.samples[pos * wav_channels + ch.min(wav_channels - 1)]
                    };
                    out[frame * self.channels + ch] = sample;
                }
                self.wav_pos += 1;
            }
        } else {
            let step = 2.0 * std::f32::consts::PI * 440.0 / self.sample_rate as f32;
            for frame in 0..frames {
                let sample = self.phase.sin() * 0.25;
                self.phase += step;
                if self.phase > 2.0 * std::f32::consts::PI {
                    self.phase -= 2.0 * std::f32::consts::PI;
                }
                for ch in 0..self.channels {
                    out[frame * self.channels + ch] = sample;
                }
            }
        }
    }

    fn report(&mut self) {
        self.last_report = Instant::now();
        println!(
            "  tick: frames={} elapsed={:.1}s ui_writes={} atom_writes={} host_events={} idle={} latency={} samples",
            self.frames,
            self.started.elapsed().as_secs_f32(),
            self.ui_writes,
            self.atom_writes,
            self.host_events,
            self.idle_calls,
            self.chain.latency_samples()
        );
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        // The UIs hold the DSP handle through LV2 instance-access; destroy them
        // before the chain's plugins are unloaded.
        self.uis.clear();
    }
}

/// Used by the demo to print `Mono` / `Stereo` without pulling a Display impl
/// into the portable metadata crate.
trait VariantName {
    fn variant_name(&self) -> &'static str;
}

impl VariantName for lsp_meta::PluginMeta {
    fn variant_name(&self) -> &'static str {
        match self.variant {
            Variant::Mono => "mono",
            Variant::Stereo => "stereo",
        }
    }
}
