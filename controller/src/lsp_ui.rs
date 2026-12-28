//! Controller-side host for the four genuine LSP plugin UIs.
//!
//! The native UI windows live in this process. They are driven by a *shadow*
//! LSP chain built from the same `apostrip_settings::to_lsp_ports` mapping as the
//! APO, fed by the pre-DSP microphone ring in the shared block. The shadow
//! chain is not in the audio path: it exists so LSP's graphs, meters and knobs
//! have real data and the APO keeps its measured latency.
//!
//! Settings are bidirectional:
//!
//! * APO/controller -> LSP UI: changes arrive through the shared block and are
//!   pushed into the UI with `port_event`.
//! * LSP UI -> APO: the UI's float writes are applied to the shadow chain and
//!   mapped back to `Settings` with `apostrip_settings::apply_lsp_port`, then
//!   published to the APO through the shared block.
//!
//! Only the parameters ApoStrip exposes are persisted; LSP-only controls stay in
//! the shadow chain and are documented in `KNOWN_LIMITATIONS.md`.

use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use apostrip_settings::{apply_lsp_port, to_lsp_ports, Settings};
use lsp_host::dsp::{Chain, Lv2Library};
use lsp_host::ui::{seed_lsp_last_version, UiInstance, UiLibrary};
use lsp_meta::{PluginKind, PortDirection};
use shared::{Mapping, AUDIO_RING_SAMPLES, LSP_PORT_SLOTS, LSP_SNAPSHOT_VALUES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect,
    IsWindow, IsWindowVisible, KillTimer, MoveWindow, SetCursorPos, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, GWLP_WNDPROC,
    HWND_NOTOPMOST, MSG, SC_CLOSE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW,
    WM_CLOSE, WM_SYSCOMMAND, WM_TIMER, WNDPROC,
};

const MAX_BLOCK: usize = 1024;
const DEFAULT_BUNDLE: &str = r"C:\Program Files\Common Files\LV2\lsp-plugins.lv2";

/// Counters and messages shared between the UI thread and the egui controller.
#[derive(Default)]
pub struct Status {
    running: AtomicBool,
    ui_count: AtomicU32,
    open_mask: AtomicU32,
    frames: AtomicU64,
    ui_writes: AtomicU64,
    atomic_writes: AtomicU64,
    host_events: AtomicU64,
    shared_updates: AtomicU64,
    external_updates: AtomicU64,
    latency: AtomicU64,
    error: Mutex<Option<String>>,
    log: Mutex<Vec<String>>,
}

fn kind_bit(kind: PluginKind) -> u32 {
    1 << match kind {
        PluginKind::Hpf => 0,
        PluginKind::Gate => 1,
        PluginKind::Compressor => 2,
        PluginKind::Limiter => 3,
    }
}

fn stage_index(kind: PluginKind) -> usize {
    match kind {
        PluginKind::Hpf => 0,
        PluginKind::Gate => 1,
        PluginKind::Compressor => 2,
        PluginKind::Limiter => 3,
    }
}

const WINDOW_WIDTH: i32 = 900;
const WINDOW_HEIGHT: i32 = 600;
const WINDOW_GAP: i32 = 24;
const WINDOW_MARGIN: i32 = 16;
const CASCADE_STEP: i32 = 32;
const CASCADE_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl WindowRect {
    fn from_rect(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }

    fn width(self) -> i32 {
        (self.right - self.left).max(1)
    }

    fn height(self) -> i32 {
        (self.bottom - self.top).max(1)
    }
}

fn clamp_to_work(rect: WindowRect, work: WindowRect) -> WindowRect {
    clamp_to_bounds(rect, work, WINDOW_MARGIN)
}

fn clamp_to_bounds(rect: WindowRect, work: WindowRect, margin: i32) -> WindowRect {
    let work_width = work.width();
    let work_height = work.height();
    let margin_x = margin.min(work_width / 4);
    let margin_y = margin.min(work_height / 4);
    let width = rect.width().min((work_width - 2 * margin_x).max(1));
    let height = rect.height().min((work_height - 2 * margin_y).max(1));
    let min_left = work.left + margin_x;
    let min_top = work.top + margin_y;
    let max_left = (work.right - margin_x - width).max(min_left);
    let max_top = (work.bottom - margin_y - height).max(min_top);
    let left = rect.left.clamp(min_left, max_left);
    let top = rect.top.clamp(min_top, max_top);
    WindowRect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn grid_rect(kind: PluginKind, work: WindowRect) -> Option<WindowRect> {
    let total_width = WINDOW_WIDTH * 2 + WINDOW_GAP;
    let total_height = WINDOW_HEIGHT * 2 + WINDOW_GAP;
    if work.width() < total_width + 2 * WINDOW_MARGIN
        || work.height() < total_height + 2 * WINDOW_MARGIN
    {
        return None;
    }
    let origin_x = work.left + (work.width() - total_width) / 2;
    let origin_y = work.top + (work.height() - total_height) / 2;
    let index = stage_index(kind) as i32;
    let left = origin_x + (index % 2) * (WINDOW_WIDTH + WINDOW_GAP);
    let top = origin_y + (index / 2) * (WINDOW_HEIGHT + WINDOW_GAP);
    Some(WindowRect {
        left,
        top,
        right: left + WINDOW_WIDTH,
        bottom: top + WINDOW_HEIGHT,
    })
}

fn initial_rect(kind: PluginKind, work: WindowRect, cascade_step: usize) -> (WindowRect, bool) {
    if let Some(rect) = grid_rect(kind, work) {
        return (rect, false);
    }
    let fitted = clamp_to_work(
        WindowRect {
            left: 0,
            top: 0,
            right: WINDOW_WIDTH,
            bottom: WINDOW_HEIGHT,
        },
        work,
    );
    let width = fitted.width();
    let height = fitted.height();
    let margin_x = WINDOW_MARGIN.min(work.width() / 4);
    let margin_y = WINDOW_MARGIN.min(work.height() / 4);
    let offset = (cascade_step % CASCADE_SLOTS) as i32 * CASCADE_STEP;
    let left = work.left + margin_x + offset;
    let top = work.top + margin_y + offset;
    let rect = clamp_to_work(
        WindowRect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        },
        work,
    );
    (rect, true)
}

fn place_window(
    kind: PluginKind,
    saved: Option<WindowRect>,
    work: WindowRect,
    cascade_step: usize,
) -> (WindowRect, bool) {
    match saved {
        Some(saved) => (clamp_to_bounds(saved, work, 0), false),
        None => initial_rect(kind, work, cascade_step),
    }
}

fn work_area() -> WindowRect {
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !monitor.is_invalid() && GetMonitorInfoW(monitor, &mut info).as_bool() {
            let work = WindowRect::from_rect(info.rcWork);
            if work.width() > 0 && work.height() > 0 {
                return work;
            }
        }
    }
    WindowRect {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    }
}

fn window_rect(widget: HWND) -> Option<WindowRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(widget, &mut rect) }.ok()?;
    let rect = WindowRect::from_rect(rect);
    (rect.width() > 0 && rect.height() > 0).then_some(rect)
}

/// LSP's own window procedure ignores WM_CLOSE/SC_CLOSE, so the title-bar X
/// does nothing. Subclass each native window: a close request hides it, the
/// host sees the hidden window on its next timer tick and performs the LSP
/// cleanup. All other messages go to LSP's original procedure.
static SUBCLASSES: Mutex<Vec<(isize, isize)>> = Mutex::new(Vec::new());

unsafe extern "system" fn close_subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_CLOSE || (message == WM_SYSCOMMAND && (wparam.0 as u32 & 0xFFF0) == SC_CLOSE) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return LRESULT(0);
    }

    let old = SUBCLASSES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .find(|(window, _)| *window == hwnd.0 as isize)
        .map(|(_, old)| *old);
    if let Some(old) = old.filter(|old| *old != 0) {
        let procedure: WNDPROC = unsafe { std::mem::transmute(old) };
        return unsafe { CallWindowProcW(procedure, hwnd, message, wparam, lparam) };
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn install_close_subclass(hwnd: HWND) -> isize {
    let old =
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, close_subclass as *const () as isize) };
    SUBCLASSES
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push((hwnd.0 as isize, old));
    old
}

fn restore_close_subclass(hwnd: HWND) {
    let old = {
        let mut subclasses = SUBCLASSES.lock().unwrap_or_else(|error| error.into_inner());
        subclasses
            .iter()
            .position(|(window, _)| *window == hwnd.0 as isize)
            .map(|index| subclasses.remove(index).1)
    };
    if let Some(old) = old.filter(|old| *old != 0) {
        if unsafe { IsWindow(Some(hwnd)).as_bool() } {
            unsafe {
                let _ = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, old);
            }
        }
    }
}

impl Status {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn is_open(&self, kind: PluginKind) -> bool {
        self.open_mask.load(Ordering::Relaxed) & kind_bit(kind) != 0
    }

    fn set_open(&self, kind: PluginKind, open: bool) {
        let bit = kind_bit(kind);
        if open {
            self.open_mask.fetch_or(bit, Ordering::Relaxed);
        } else {
            self.open_mask.fetch_and(!bit, Ordering::Relaxed);
        }
        self.ui_count.store(
            self.open_mask.load(Ordering::Relaxed).count_ones(),
            Ordering::Relaxed,
        );
    }

    fn close_all(&self) {
        self.open_mask.store(0, Ordering::Relaxed);
        self.ui_count.store(0, Ordering::Relaxed);
    }

    pub fn ui_writes(&self) -> u64 {
        self.ui_writes.load(Ordering::Relaxed)
    }

    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn shared_updates(&self) -> u64 {
        self.shared_updates.load(Ordering::Relaxed)
    }

    pub fn latency(&self) -> u64 {
        self.latency.load(Ordering::Relaxed)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_error(&self, message: String) {
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
    }

    fn push_log(&self, line: String) {
        let mut log = self.log.lock().unwrap_or_else(|e| e.into_inner());
        log.push(line);
        if log.len() > 256 {
            let drop = log.len() - 256;
            log.drain(..drop);
        }
    }
}

/// Commands sent from the egui thread to the persistent LSP UI host.
#[derive(Clone, Copy, Debug)]
pub enum Command {
    Open(PluginKind),
    Close(PluginKind),
}

/// The controller app owns one of these. A single dedicated thread runs the
/// shadow chain and the native windows with its own Win32 message pump, so
/// eframe/winit never shares its event loop. The thread stays alive with zero
/// windows; opening a stage is a command, not a new reader of the audio ring.
#[derive(Default)]
pub struct UiState {
    status: Arc<Status>,
    stop: Arc<AtomicBool>,
    commands: Option<Sender<Command>>,
    join: Option<JoinHandle<()>>,
}

impl UiState {
    pub fn status(&self) -> Arc<Status> {
        self.status.clone()
    }

    pub fn is_running(&self) -> bool {
        self.status.is_running()
    }

    pub fn is_open(&self, kind: PluginKind) -> bool {
        self.status.is_running() && self.status.is_open(kind)
    }

    fn ensure_started(&mut self) {
        if self.join.is_some() {
            return;
        }
        self.status = Arc::new(Status::default());
        self.stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        self.commands = Some(tx);
        let status = self.status.clone();
        let stop = self.stop.clone();
        let options = Options {
            seconds: 0,
            initial: Vec::new(),
            keep_alive: true,
            read_only: false,
            verbose: false,
            log_path: None,
            mouse_probe: false,
            test_tone: false,
            preset_ports: Vec::new(),
        };
        self.join = Some(
            std::thread::Builder::new()
                .name("lsp-ui-host".to_string())
                .spawn(move || {
                    if let Err(error) = run_host(status.clone(), stop, options, Some(rx)) {
                        status.set_error(error.clone());
                        status.push_log(format!("error: {error}"));
                    }
                    status.running.store(false, Ordering::Release);
                    status.close_all();
                })
                .expect("spawn the LSP UI thread"),
        );
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(command);
        }
    }

    pub fn open(&mut self, kind: PluginKind) {
        self.ensure_started();
        self.send(Command::Open(kind));
    }

    pub fn close(&mut self, kind: PluginKind) {
        self.send(Command::Close(kind));
    }

    pub fn toggle(&mut self, kind: PluginKind) {
        if self.is_open(kind) {
            self.close(kind);
        } else {
            self.open(kind);
        }
    }

    /// Open all four stages, used by the verification flag and the old
    /// all-at-once workflow.
    pub fn start_all(&mut self) {
        self.ensure_started();
        for kind in PluginKind::ALL {
            self.send(Command::Open(kind));
        }
    }

    pub fn poll(&mut self) {
        if let Some(join) = &self.join {
            if join.is_finished() {
                self.join = None;
                self.commands = None;
            }
        }
    }
}

impl Drop for UiState {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Clone, Default)]
pub struct Options {
    /// 0 keeps the host running until it is stopped.
    pub seconds: u64,
    /// Stages to open when the host starts. Empty for the interactive host.
    pub initial: Vec<PluginKind>,
    /// Keep the thread alive with zero windows and accept Open/Close commands.
    pub keep_alive: bool,
    /// Do not publish UI writes back to the shared block (diagnostics only).
    pub read_only: bool,
    /// Print every host line to stdout (headless verification).
    pub verbose: bool,
    pub log_path: Option<PathBuf>,
    /// Drive one real Win32 drag over the compressor window to prove that a
    /// native UI interaction reaches the shared settings.
    pub mouse_probe: bool,
    /// Feed a -12 dBFS 440 Hz tone instead of the microphone ring. Used to
    /// verify that the native LSP meters and graphs respond.
    pub test_tone: bool,
    /// Diagnostic writes applied to the shadow chain before the windows open.
    pub preset_ports: Vec<(PluginKind, String, f32)>,
}

/// `%ProgramData%\ApoStrip\lsp\current` or a local development bundle.
pub fn runtime_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(program_data) = std::env::var_os("ProgramData") {
        let root = PathBuf::from(program_data).join("ApoStrip").join("lsp");
        candidates.push(root.join("current"));
        candidates.push(root.join(lsp_meta::LSP_VERSION));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("lsp").join("lv2").join("lsp-plugins.lv2"));
        }
    }
    candidates.push(PathBuf::from("dist/lsp/lv2/lsp-plugins.lv2"));
    candidates.push(PathBuf::from(DEFAULT_BUNDLE));
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(program_files)
                .join("Common Files")
                .join("LV2")
                .join("lsp-plugins.lv2"),
        );
    }
    candidates
        .into_iter()
        .find(|dir| dir.join("lsp-plugins-lv2.dll").is_file())
}

pub fn runtime_available() -> bool {
    runtime_dir().is_some()
}

pub struct Report {
    pub ui_count: usize,
    pub frames: u64,
    pub ui_writes: u64,
    pub atomic_writes: u64,
    pub host_events: u64,
    pub shared_updates: u64,
    pub external_updates: u64,
    pub latency: u64,
    pub mouse_probe_writes: u64,
}

struct Reporter {
    status: Arc<Status>,
    verbose: bool,
    file: Option<File>,
}

impl Reporter {
    fn new(status: Arc<Status>, options: &Options) -> Self {
        let file = options.log_path.as_ref().and_then(|path| {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            File::create(path).ok()
        });
        Self {
            status,
            verbose: options.verbose,
            file,
        }
    }

    fn line(&mut self, line: impl AsRef<str>) {
        let line = line.as_ref();
        if self.verbose {
            println!("{line}");
        }
        if let Some(file) = self.file.as_mut() {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
        self.status.push_log(line.to_string());
    }
}

struct Host {
    block: Mapping,
    chain: Chain,
    ui_lib: Arc<UiLibrary>,
    bundle: PathBuf,
    uis: Vec<(PluginKind, UiInstance)>,
    settings: Settings,
    last_block: Settings,
    initial: Settings,
    sample_rate: u32,
    channels: usize,
    ring: Vec<f32>,
    out: Vec<f32>,
    frames: u64,
    ui_writes: u64,
    atomic_writes: u64,
    host_events: u64,
    shared_updates: u64,
    external_updates: u64,
    read_only: bool,
    format_changed: bool,
    mouse_probe: bool,
    mouse_done: bool,
    mouse_attempts: u32,
    mouse_last_writes: u64,
    mouse_writes: u64,
    mouse_next: Instant,
    test_tone: bool,
    tone_phase: f32,
    last_lsp_generation: u64,
    placements: [Option<WindowRect>; 4],
    next_cascade: usize,
}

pub fn run_host(
    status: Arc<Status>,
    stop: Arc<AtomicBool>,
    options: Options,
    commands: Option<Receiver<Command>>,
) -> Result<Report, String> {
    status.running.store(true, Ordering::Release);
    struct RunningGuard(Arc<Status>);
    impl Drop for RunningGuard {
        fn drop(&mut self) {
            self.0.running.store(false, Ordering::Release);
        }
    }
    let _running = RunningGuard(status.clone());
    let mut reporter = Reporter::new(status.clone(), &options);
    reporter.line("LSP UI host: starting");
    reporter.line(format!(
        "  options: seconds={} keep_alive={} initial={} read_only={} mouse_probe={} test_tone={}",
        options.seconds,
        options.keep_alive,
        options.initial.len(),
        options.read_only,
        options.mouse_probe,
        options.test_tone
    ));

    let bundle = runtime_dir()
        .ok_or("the LSP runtime is not installed (looked in %ProgramData%\\ApoStrip\\lsp)")?;
    let dsp_path = bundle.join("lsp-plugins-lv2.dll");
    let ui_path = bundle.join("lsp-plugins-lv2ui.dll");
    reporter.line(format!("  bundle: {}", bundle.display()));

    let block = match Mapping::open() {
        Ok(mapping) if mapping.block().is_valid() => mapping,
        Ok(_) => return Err("shared mapping has an incompatible version".to_string()),
        Err(error) => {
            return Err(format!(
                "the ApoStrip APO is not running (cannot open the shared block: {error})"
            ))
        }
    };
    let (mut sample_rate, mut channels) = block.block().format();
    if sample_rate == 0 {
        sample_rate = 48_000;
    }
    if channels == 0 || channels > 2 {
        channels = 1;
    }
    let channels = channels as usize;
    reporter.line(format!(
        "  endpoint: {sample_rate} Hz, {channels} channel(s), APO heartbeat {}",
        block.block().heartbeat()
    ));

    let mut settings = Settings::default();
    if !block.block().read_settings(&mut settings) {
        reporter.line("  warning: the shared settings snapshot was busy; using defaults");
    }
    let settings = settings.sanitized();

    if let Err(error) = seed_lsp_last_version(lsp_meta::LSP_VERSION) {
        reporter.line(format!(
            "  warning: could not seed the LSP version marker: {error}"
        ));
    }

    let lib = Lv2Library::load(&dsp_path)
        .map_err(|error| format!("cannot load {}: {error}", dsp_path.display()))?;
    let mut chain = Chain::new(lib, sample_rate, channels, MAX_BLOCK, &bundle)
        .map_err(|error| format!("cannot instantiate the LSP chain: {error}"))?;
    for port in to_lsp_ports(&settings).iter() {
        chain.set_port(port.kind, port.symbol, port.value);
    }
    if let Err(error) = chain.probe_latency(MAX_BLOCK.min(512)) {
        reporter.line(format!("  warning: chain latency probe failed: {error}"));
    }
    let latency = chain.latency_samples();
    reporter.line(format!(
        "  shadow chain latency: {latency} samples ({} ms)",
        latency as f64 * 1000.0 / sample_rate as f64
    ));

    let com_initialized = unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() {
            reporter.line(format!("  warning: CoInitializeEx failed: {hr:?}"));
            false
        } else {
            true
        }
    };
    let ui_lib = UiLibrary::load(&ui_path)
        .map_err(|error| format!("cannot load {}: {error}", ui_path.display()))?;
    reporter.line(format!(
        "  lv2ui_descriptor exports {} UIs",
        ui_lib.descriptor_count()
    ));

    let mut host = Host {
        block,
        chain,
        ui_lib: ui_lib.clone(),
        bundle: bundle.clone(),
        uis: Vec::new(),
        settings,
        last_block: settings,
        initial: settings,
        sample_rate,
        channels,
        ring: vec![0.0; AUDIO_RING_SAMPLES.min(32_768 * channels)],
        out: vec![0.0; AUDIO_RING_SAMPLES.min(32_768 * channels)],
        frames: 0,
        ui_writes: 0,
        atomic_writes: 0,
        host_events: 0,
        shared_updates: 0,
        external_updates: 0,
        read_only: options.read_only,
        format_changed: false,
        mouse_probe: options.mouse_probe,
        mouse_done: false,
        mouse_attempts: 0,
        mouse_last_writes: 0,
        mouse_writes: 0,
        mouse_next: Instant::now() + Duration::from_millis(1500),
        test_tone: options.test_tone,
        tone_phase: 0.0,
        last_lsp_generation: 0,
        placements: [None; 4],
        next_cascade: 0,
    };
    let initial = host.block.block();
    if initial.lsp_generation() == 0 || initial.lsp_channels() != host.channels as u32 {
        host.publish_lsp_state();
    } else {
        host.poll_lsp_state(&mut reporter);
    }
    for (kind, symbol, value) in options.preset_ports.iter() {
        host.chain.set_port(*kind, symbol, *value);
    }
    if !options.preset_ports.is_empty() {
        host.publish_lsp_state();
        reporter.line(format!(
            "  applied {} preset port(s) and published the LSP snapshot",
            options.preset_ports.len()
        ));
    }
    for kind in options.initial.iter().copied() {
        match host.open_ui(kind, &mut reporter) {
            Ok(()) => status.set_open(kind, true),
            Err(error) => reporter.line(format!("  UI {} failed: {error}", kind.name())),
        }
    }
    if host.uis.is_empty() && !options.keep_alive {
        if com_initialized {
            unsafe { CoUninitialize() };
        }
        return Err("no LSP UI could be instantiated".to_string());
    }
    host.push_all_to_uis(&mut reporter);
    reporter.line(format!(
        "  host->UI port events: {} across {} windows",
        host.host_events,
        host.uis.len()
    ));

    status
        .latency
        .store(host.chain.latency_samples(), Ordering::Relaxed);

    let timer = unsafe { SetTimer(None, 0, 33, None) };
    if timer == 0 {
        reporter.line("  warning: SetTimer failed; the UI will not refresh");
    }

    let started = Instant::now();
    let mut last_report = Instant::now();
    let mut message = MSG::default();
    loop {
        if stop.load(Ordering::Acquire) {
            reporter.line("  stop requested");
            break;
        }
        let has_message = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if !has_message.as_bool() {
            break;
        }
        if message.message == WM_TIMER && message.hwnd.0.is_null() {
            if let Some(rx) = commands.as_ref() {
                loop {
                    match rx.try_recv() {
                        Ok(Command::Open(kind)) => match host.open_ui(kind, &mut reporter) {
                            Ok(()) => status.set_open(kind, true),
                            Err(error) => {
                                status.set_error(format!("{}: {error}", kind.name()));
                                reporter.line(format!("  UI {} failed: {error}", kind.name()));
                            }
                        },
                        Ok(Command::Close(kind)) => {
                            host.close_ui(kind, &mut reporter);
                            status.set_open(kind, false);
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break,
                    }
                }
            }

            for kind in host.poll_windows(&mut reporter) {
                status.set_open(kind, false);
            }

            if !host.uis.is_empty() {
                if let Err(error) = host.tick(&mut reporter) {
                    reporter.line(format!("  tick failed: {error}"));
                    break;
                }
                if host.format_changed {
                    break;
                }
            }
            if options.seconds > 0 && started.elapsed() >= Duration::from_secs(options.seconds) {
                break;
            }
            if host.uis.is_empty() && !options.keep_alive {
                reporter.line("  all LSP UI windows closed");
                break;
            }
            if last_report.elapsed() >= Duration::from_secs(2) {
                last_report = Instant::now();
                reporter.line(format!(
                    "  t={:.1}s frames={} ui_writes={} host_events={} shared={} external={} latency={}",
                    started.elapsed().as_secs_f32(),
                    host.frames,
                    host.ui_writes,
                    host.host_events,
                    host.shared_updates,
                    host.external_updates,
                    host.chain.latency_samples()
                ));
                if options.verbose || options.log_path.is_some() {
                    reporter.line(format!("  meters {}", host.meter_line()));
                }
                status.frames.store(host.frames, Ordering::Relaxed);
                status.ui_writes.store(host.ui_writes, Ordering::Relaxed);
                status
                    .atomic_writes
                    .store(host.atomic_writes, Ordering::Relaxed);
                status
                    .host_events
                    .store(host.host_events, Ordering::Relaxed);
                status
                    .shared_updates
                    .store(host.shared_updates, Ordering::Relaxed);
                status
                    .external_updates
                    .store(host.external_updates, Ordering::Relaxed);
                status
                    .latency
                    .store(host.chain.latency_samples(), Ordering::Relaxed);
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }

    if timer != 0 {
        unsafe {
            let _ = KillTimer(None, timer);
        }
    }

    // Put the user's pre-session settings back: the mouse probe deliberately
    // changes a control to prove the round trip, and that should not stick.
    if !host.read_only && host.shared_updates > 0 {
        host.block.block().write_settings(&host.initial);
        reporter.line("  restored the pre-session shared settings");
    }

    // Destroy the UI instances while the DSP chain is still alive, then leave
    // COM. LSP's UI cleanup dereferences the instance-access pointer and its
    // COM/OLE state; doing this after the chain or CoUninitialize crashes.
    let ui_count = host.uis.len();
    for (_, ui) in &host.uis {
        restore_close_subclass(ui.widget());
    }
    host.uis.clear();
    if com_initialized {
        unsafe { CoUninitialize() };
    }

    let report = Report {
        ui_count,
        frames: host.frames,
        ui_writes: host.ui_writes,
        atomic_writes: host.atomic_writes,
        host_events: host.host_events,
        shared_updates: host.shared_updates,
        external_updates: host.external_updates,
        latency: host.chain.latency_samples(),
        mouse_probe_writes: host.mouse_writes,
    };

    status.frames.store(report.frames, Ordering::Relaxed);
    status.ui_writes.store(report.ui_writes, Ordering::Relaxed);
    status
        .atomic_writes
        .store(report.atomic_writes, Ordering::Relaxed);
    status
        .host_events
        .store(report.host_events, Ordering::Relaxed);
    status
        .shared_updates
        .store(report.shared_updates, Ordering::Relaxed);
    status
        .external_updates
        .store(report.external_updates, Ordering::Relaxed);
    status.latency.store(report.latency, Ordering::Relaxed);

    reporter.line(format!(
        "LSP UI HOST DONE: windows={} frames={} ui_writes={} atom_writes={} shared_updates={} external_updates={} latency={} mouse_probe_writes={}",
        report.ui_count,
        report.frames,
        report.ui_writes,
        report.atomic_writes,
        report.shared_updates,
        report.external_updates,
        report.latency,
        report.mouse_probe_writes
    ));
    Ok(report)
}

impl Drop for Host {
    fn drop(&mut self) {
        // The UI holds the instance-access pointer; destroy it before the DSP
        // chain and before the process leaves COM.
        for (_, ui) in &self.uis {
            restore_close_subclass(ui.widget());
        }
        self.uis.clear();
    }
}

impl Host {
    fn publish_lsp_state(&mut self) -> bool {
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        for plugin in self.chain.plugins() {
            let stage = stage_index(plugin.meta().kind);
            for port in plugin
                .meta()
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.is_control())
            {
                let slot = stage * LSP_PORT_SLOTS + port.index as usize;
                if slot < values.len() {
                    values[slot] = plugin.port_value(port.symbol).unwrap_or(port.default);
                }
            }
        }
        let block = self.block.block();
        if block.write_lsp_ports(&values, self.channels as u32) {
            self.last_lsp_generation = block.lsp_generation();
            true
        } else {
            false
        }
    }

    fn poll_lsp_state(&mut self, reporter: &mut Reporter) {
        let block = self.block.block();
        let generation = block.lsp_generation();
        if generation == self.last_lsp_generation || generation == 0 {
            return;
        }
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        if !block.read_lsp_ports(&mut values, self.channels as u32) {
            return;
        }
        for kind in PluginKind::ALL {
            let meta = {
                let Some(plugin) = self.chain.plugin(kind) else {
                    continue;
                };
                plugin.meta()
            };
            let stage = stage_index(kind);
            for port in meta
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.is_control())
            {
                let slot = stage * LSP_PORT_SLOTS + port.index as usize;
                if slot >= values.len() {
                    continue;
                }
                let value = values[slot];
                if value.is_finite() {
                    self.chain.set_port(kind, port.symbol, value);
                }
            }
        }
        self.last_lsp_generation = generation;
        self.push_all_to_uis(reporter);
        reporter.line("  LSP state -> UI");
    }

    /// Create the native window for one stage. The shadow chain already
    /// contains all four plugins, so the selected graph sees the real signal
    /// path. Re-reads the shared settings first because the host can sit idle
    /// with no windows while the egui knobs change.
    fn open_ui(&mut self, kind: PluginKind, reporter: &mut Reporter) -> Result<(), String> {
        if self.uis.iter().any(|(open, _)| *open == kind) {
            return Ok(());
        }

        self.poll_lsp_state(reporter);
        let mut current = self.settings;
        if self.block.block().read_settings(&mut current) {
            let current = current.sanitized();
            if current != self.settings {
                self.settings = current;
                self.last_block = current;
                for port in to_lsp_ports(&current).iter() {
                    self.chain.set_port(port.kind, port.symbol, port.value);
                }
            }
        }

        let plugin = self
            .chain
            .plugin(kind)
            .ok_or_else(|| format!("{} plugin missing from the chain", kind.name()))?;
        let ui = UiInstance::new(
            self.ui_lib.clone(),
            plugin.meta(),
            plugin.handle(),
            plugin.urid_map(),
            self.sample_rate,
            MAX_BLOCK,
            None,
            &self.bundle,
        )
        .map_err(|error| error.to_string())?;

        let widget = ui.widget();
        let title: Vec<u16> = format!("ApoStrip \u{2014} {} (LSP)\0", kind.name())
            .encode_utf16()
            .collect();
        let (rect, cascaded) = place_window(
            kind,
            self.placements[stage_index(kind)],
            work_area(),
            self.next_cascade,
        );
        if cascaded {
            self.next_cascade = (self.next_cascade + 1) % CASCADE_SLOTS;
        }
        unsafe {
            let _ = SetWindowTextW(widget, PCWSTR(title.as_ptr()));
            let _ = MoveWindow(
                widget,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                true,
            );
            let _ = ShowWindow(widget, SW_SHOW);
            // LSP's WinWindow::show() inserts the top-level window with
            // HWND_TOPMOST. Clear that so plugin windows obey normal z-order
            // and can be covered by other applications.
            let _ = SetWindowPos(
                widget,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let old_proc = install_close_subclass(widget);
        if old_proc == 0 {
            reporter.line(format!(
                "  warning: could not subclass the {} window for close handling",
                kind.name()
            ));
        }

        let mut events = 0u64;
        for port in plugin.meta().ports.iter().filter(|port| port.is_control()) {
            if let Some(value) = plugin.port_value(port.symbol) {
                ui.port_event_float(port.index, value);
                events += 1;
            }
        }
        self.host_events += events;
        reporter.line(format!(
            "  UI {:<11} {} -> HWND {:?} ({} port events)",
            kind.name(),
            plugin.meta().ui_uri,
            widget.0,
            events
        ));
        self.uis.push((kind, ui));
        Ok(())
    }

    fn close_ui(&mut self, kind: PluginKind, reporter: &mut Reporter) {
        if let Some(index) = self.uis.iter().position(|(open, _)| *open == kind) {
            let (kind, ui) = self.uis.remove(index);
            if let Some(rect) = window_rect(ui.widget()) {
                self.placements[stage_index(kind)] = Some(rect);
            }
            restore_close_subclass(ui.widget());
            drop(ui);
            reporter.line(format!("  UI {} closed", kind.name()));
        }
    }

    /// Remove windows the user closed with the title-bar X. LSP may hide the
    /// window instead of destroying it, so visibility is checked as well as
    /// the HWND validity.
    fn poll_windows(&mut self, reporter: &mut Reporter) -> Vec<PluginKind> {
        let mut closed = Vec::new();
        let mut index = 0;
        while index < self.uis.len() {
            let widget = self.uis[index].1.widget();
            let alive = unsafe { IsWindow(Some(widget)).as_bool() };
            let visible = unsafe { IsWindowVisible(widget).as_bool() };
            if alive && visible {
                index += 1;
                continue;
            }
            let (kind, ui) = self.uis.remove(index);
            if let Some(rect) = window_rect(ui.widget()) {
                self.placements[stage_index(kind)] = Some(rect);
            }
            restore_close_subclass(ui.widget());
            drop(ui);
            reporter.line(format!("  UI {} closed", kind.name()));
            closed.push(kind);
        }
        closed
    }

    /// Compact meter snapshot of the shadow chain, in dB where the plugin
    /// publishes linear gains. Used by the headless verification log.
    fn meter_line(&self) -> String {
        fn db(chain: &Chain, kind: PluginKind, symbol: &str) -> String {
            let value = chain
                .plugin(kind)
                .and_then(|plugin| plugin.port_value(symbol))
                .unwrap_or(0.0);
            if value > 1e-9 {
                format!("{:.1}", 20.0 * value.log10())
            } else {
                "-inf".to_string()
            }
        }
        format!(
            "gate in/out/red={}/{}/{} comp in/out/red={}/{}/{} lim in/out/gr={}/{}/{}",
            db(&self.chain, PluginKind::Gate, "ilm"),
            db(&self.chain, PluginKind::Gate, "olm"),
            db(&self.chain, PluginKind::Gate, "rlm"),
            db(&self.chain, PluginKind::Compressor, "ilm"),
            db(&self.chain, PluginKind::Compressor, "olm"),
            db(&self.chain, PluginKind::Compressor, "rlm"),
            db(&self.chain, PluginKind::Limiter, "ilm"),
            db(&self.chain, PluginKind::Limiter, "olm"),
            db(&self.chain, PluginKind::Limiter, "grlm"),
        )
    }

    fn tick(&mut self, reporter: &mut Reporter) -> Result<(), String> {
        let (rate, channels) = self.block.block().format();
        if rate != 0 && (rate != self.sample_rate || channels as usize != self.channels) {
            reporter.line(format!(
                "  endpoint format changed to {rate} Hz/{channels} ch; close and reopen the LSP UIs"
            ));
            self.format_changed = true;
            return Ok(());
        }

        if self.test_tone {
            self.pump_tone(reporter);
        } else {
            self.pump_audio(reporter);
        }
        self.forward_meter_ports();
        self.poll_lsp_state(reporter);
        self.apply_ui_writes(reporter);
        self.poll_shared_settings(reporter);
        self.maybe_mouse_probe(reporter);

        for (_, ui) in &self.uis {
            ui.idle();
        }
        Ok(())
    }

    fn pump_tone(&mut self, reporter: &mut Reporter) {
        let frames = ((self.sample_rate / 30) as usize).clamp(64, MAX_BLOCK);
        let count = frames * self.channels;
        if self.out.len() < count {
            self.out.resize(count, 0.0);
        }
        if self.ring.len() < count {
            self.ring.resize(count, 0.0);
        }
        let step = 2.0 * std::f32::consts::PI * 440.0 / self.sample_rate as f32;
        for frame in 0..frames {
            let value = 0.25 * self.tone_phase.sin();
            for channel in 0..self.channels {
                self.ring[frame * self.channels + channel] = value;
            }
            self.tone_phase += step;
        }
        if self.tone_phase > std::f32::consts::TAU {
            self.tone_phase -= std::f32::consts::TAU;
        }
        if let Err(error) = self
            .chain
            .process(&self.ring[..count], &mut self.out[..count], frames)
        {
            reporter.line(format!("  tone process failed: {error}"));
            return;
        }
        self.frames += frames as u64;
    }

    fn pump_audio(&mut self, reporter: &mut Reporter) {
        loop {
            let available = self.block.block().read_input(&mut self.ring);
            if available == 0 {
                break;
            }
            let mut pos = 0;
            while pos < available {
                let frames = ((available - pos) / self.channels).min(MAX_BLOCK);
                if frames == 0 {
                    break;
                }
                let count = frames * self.channels;
                if let Err(error) =
                    self.chain
                        .process(&self.ring[pos..pos + count], &mut self.out[..count], frames)
                {
                    reporter.line(format!("  shadow chain process failed: {error}"));
                    return;
                }
                pos += count;
                self.frames += frames as u64;
            }
            if available < self.ring.len() {
                break;
            }
        }
    }

    /// Push the chain's output control ports (signal meters, reduction meters,
    /// latency) into the native UI. LSP reads them through `instance-access`,
    /// but forwarding them as `port_event` as well covers UIs that only listen
    /// to host notifications.
    fn forward_meter_ports(&mut self) {
        for (kind, ui) in &self.uis {
            let Some(plugin) = self.chain.plugin(*kind) else {
                continue;
            };
            for port in plugin
                .meta()
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Output && port.is_control())
            {
                if let Some(value) = plugin.port_value(port.symbol) {
                    ui.port_event_float(port.index, value);
                }
            }
        }
    }

    fn apply_ui_writes(&mut self, reporter: &mut Reporter) {
        let writes: Vec<(PluginKind, u32, u32, Vec<u8>)> = self
            .uis
            .iter()
            .flat_map(|(kind, ui)| {
                ui.drain_writes()
                    .into_iter()
                    .map(move |write| (*kind, write.port, write.format, write.data))
            })
            .collect();
        if writes.is_empty() {
            return;
        }
        let mut changed = false;
        for (kind, port_index, format, data) in writes {
            if format != 0 || data.len() != 4 {
                self.atomic_writes += 1;
                continue;
            }
            let value = f32::from_ne_bytes([data[0], data[1], data[2], data[3]]);
            if !value.is_finite() {
                continue;
            }
            let symbol = self.chain.plugin(kind).and_then(|plugin| {
                plugin
                    .meta()
                    .ports
                    .iter()
                    .find(|port| {
                        port.index == port_index
                            && port.direction == PortDirection::Input
                            && port.is_control()
                    })
                    .map(|port| port.symbol)
            });
            let Some(symbol) = symbol else {
                continue;
            };
            self.chain.set_port(kind, symbol, value);
            if apply_lsp_port(&mut self.settings, kind, symbol, value) {
                changed = true;
            }
            self.ui_writes += 1;
        }
        if !changed {
            return;
        }
        self.settings = self.settings.sanitized();
        self.last_block = self.settings;
        if !self.read_only {
            self.block.block().write_settings(&self.settings);
            self.publish_lsp_state();
            self.shared_updates += 1;
        }
        reporter.line(format!(
            "  UI -> shared settings: hpf {:.1} Hz/{} gate {:.1} comp {:.1}:{:.2} makeup {:.1} lim {:.1}/{:.1}ms",
            self.settings.hpf_freq_hz,
            self.settings.hpf_slope,
            self.settings.gate_threshold_db,
            self.settings.comp_threshold_db,
            self.settings.comp_ratio,
            self.settings.comp_makeup_db,
            self.settings.lim_threshold_db,
            self.settings.lim_lookahead_ms
        ));
    }

    fn poll_shared_settings(&mut self, reporter: &mut Reporter) {
        let mut from_block = self.last_block;
        if !self.block.block().read_settings(&mut from_block) {
            return;
        }
        let from_block = from_block.sanitized();
        if from_block == self.last_block {
            return;
        }
        self.last_block = from_block;
        self.settings = from_block;
        for port in to_lsp_ports(&self.settings).iter() {
            self.chain.set_port(port.kind, port.symbol, port.value);
        }
        self.push_all_to_uis(reporter);
        self.external_updates += 1;
        reporter.line(format!(
            "  APO settings -> UI: hpf {:.1} Hz/{} gate {:.1} comp {:.1}:{:.2} makeup {:.1} lim {:.1}/{:.1}ms",
            self.settings.hpf_freq_hz,
            self.settings.hpf_slope,
            self.settings.gate_threshold_db,
            self.settings.comp_threshold_db,
            self.settings.comp_ratio,
            self.settings.comp_makeup_db,
            self.settings.lim_threshold_db,
            self.settings.lim_lookahead_ms
        ));
    }

    fn push_all_to_uis(&mut self, _reporter: &mut Reporter) {
        let mut events = 0u64;
        for (kind, ui) in &self.uis {
            let Some(plugin) = self.chain.plugin(*kind) else {
                continue;
            };
            for port in plugin.meta().ports.iter().filter(|port| port.is_control()) {
                if let Some(value) = plugin.port_value(port.symbol) {
                    ui.port_event_float(port.index, value);
                    events += 1;
                }
            }
        }
        self.host_events += events;
    }

    fn maybe_mouse_probe(&mut self, reporter: &mut Reporter) {
        if !self.mouse_probe || self.mouse_done {
            return;
        }
        if self.ui_writes > self.mouse_last_writes {
            let gained = self.ui_writes - self.mouse_last_writes;
            self.mouse_writes += gained;
            self.mouse_done = true;
            reporter.line(format!(
                "  mouse probe: a native LSP UI interaction produced {gained} port write(s)"
            ));
            return;
        }
        if self.mouse_attempts >= 18 || Instant::now() < self.mouse_next {
            if self.mouse_attempts >= 18 {
                self.mouse_done = true;
                reporter.line("  mouse probe: no write observed (window layout miss)");
            }
            return;
        }
        self.mouse_attempts += 1;
        self.mouse_next = Instant::now() + Duration::from_millis(450);
        self.mouse_last_writes = self.ui_writes;

        let Some((_, ui)) = self
            .uis
            .iter()
            .find(|(kind, _)| *kind == PluginKind::Compressor)
        else {
            return;
        };
        let widget = ui.widget();
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(widget, &mut rect) }.is_err() {
            return;
        }
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        // Sweep the compressor's Ratio/Knee/Makeup knobs (about 14-34% of the
        // width, 80-88% of the height). The leftmost Mode control is a combo;
        // these three are drag knobs and always produce a port write.
        let step = (self.mouse_attempts - 1) % 18;
        let fx = 0.14 + 0.04 * (step % 6) as f32;
        let fy = 0.80 + 0.04 * (step / 6) as f32;
        let x = rect.left + (width as f32 * fx) as i32;
        let y = rect.top + (height as f32 * fy) as i32;
        unsafe {
            let _ = SetForegroundWindow(widget);
            let _ = SetCursorPos(x, y);
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
            for i in 1..=8 {
                let _ = SetCursorPos(x + i * 6, y);
            }
            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
        }
        reporter.line(format!(
            "  mouse probe: drag {} at ({x}, {y})",
            self.mouse_attempts
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> WindowRect {
        WindowRect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn assert_inside(rect: WindowRect, work: WindowRect) {
        assert!(rect.left >= work.left, "{rect:?} left of {work:?}");
        assert!(rect.top >= work.top, "{rect:?} above {work:?}");
        assert!(rect.right <= work.right, "{rect:?} right of {work:?}");
        assert!(rect.bottom <= work.bottom, "{rect:?} below {work:?}");
    }

    #[test]
    fn two_by_two_grid_is_centered_when_it_fits() {
        let work = rect(0, 0, 2560, 1400);
        for kind in PluginKind::ALL {
            let (placed, cascaded) = initial_rect(kind, work, 0);
            assert!(!cascaded);
            assert_eq!(placed.width(), WINDOW_WIDTH);
            assert_eq!(placed.height(), WINDOW_HEIGHT);
            assert_inside(placed, work);
        }
        let (hpf, _) = initial_rect(PluginKind::Hpf, work, 0);
        let (gate, _) = initial_rect(PluginKind::Gate, work, 0);
        let (comp, _) = initial_rect(PluginKind::Compressor, work, 0);
        let (limit, _) = initial_rect(PluginKind::Limiter, work, 0);
        assert_eq!(hpf.left, 368);
        assert_eq!(hpf.top, 88);
        assert_eq!(gate.left, 368 + WINDOW_WIDTH + WINDOW_GAP);
        assert_eq!(gate.top, hpf.top);
        assert_eq!(comp.left, hpf.left);
        assert_eq!(comp.top, 88 + WINDOW_HEIGHT + WINDOW_GAP);
        assert_eq!(limit.left, gate.left);
        assert_eq!(limit.top, comp.top);
    }

    #[test]
    fn small_screen_cascades_and_clamps_on_screen() {
        let work = rect(0, 0, 1366, 728);
        let (first, cascaded) = initial_rect(PluginKind::Compressor, work, 0);
        let (second, cascaded_again) = initial_rect(PluginKind::Limiter, work, 1);
        assert!(cascaded);
        assert!(cascaded_again);
        assert_eq!((first.left, first.top), (16, 16));
        assert_eq!((second.left, second.top), (48, 48));
        assert_eq!(first.width(), WINDOW_WIDTH);
        assert_eq!(first.height(), WINDOW_HEIGHT);
        for step in 0..CASCADE_SLOTS {
            let (placed, _) = initial_rect(PluginKind::Gate, work, step);
            assert_inside(placed, work);
        }
    }

    #[test]
    fn shallow_work_area_falls_back_to_cascade() {
        let work = rect(0, 0, 1920, 1040);
        assert!(grid_rect(PluginKind::Hpf, work).is_none());
        let (placed, cascaded) = initial_rect(PluginKind::Hpf, work, 0);
        assert!(cascaded);
        assert_eq!(placed.width(), WINDOW_WIDTH);
        assert_eq!(placed.height(), WINDOW_HEIGHT);
        assert_inside(placed, work);
    }

    #[test]
    fn saved_rect_is_restored_and_clamped_to_current_monitor() {
        let small = rect(0, 0, 1366, 728);
        let saved = rect(300, 120, 1200, 720);
        let (placed, cascaded) = place_window(PluginKind::Gate, Some(saved), small, 0);
        assert!(!cascaded);
        assert_eq!(placed, saved);

        let offscreen = rect(3000, -400, 3900, 200);
        let (placed, _) = place_window(PluginKind::Gate, Some(offscreen), small, 0);
        assert_inside(placed, small);
        assert_eq!(placed.width(), WINDOW_WIDTH);
        assert_eq!(placed.height(), WINDOW_HEIGHT);

        let oversized = rect(-500, -500, 1500, 1000);
        let (placed, _) = place_window(PluginKind::Gate, Some(oversized), small, 0);
        assert_inside(placed, small);
        assert_eq!(placed.width(), small.width());
        assert_eq!(placed.height(), small.height());
    }

    #[test]
    fn negative_coordinates_on_a_left_monitor_work() {
        let work = rect(-1920, 0, 0, 1040);
        let (placed, _) = initial_rect(PluginKind::Limiter, work, 2);
        assert_inside(placed, work);
        assert!(placed.left < 0);
    }

    #[test]
    fn tiny_work_area_still_fits_inside() {
        let work = rect(0, 0, 420, 260);
        let (placed, _) = initial_rect(PluginKind::Hpf, work, 0);
        assert_inside(placed, work);
        assert!(placed.width() <= work.width());
        assert!(placed.height() <= work.height());
    }
}
