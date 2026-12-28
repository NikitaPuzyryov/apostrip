//! Single-window egui controller for the ApoStrip capture APO.

// Release builds are GUI-subsystem executables, so launching the controller
// does not open a console window. Debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about;
mod calibrate;
mod install;
mod lsp_ui;
mod mic_level;
mod settings;
mod state;

include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use lsp_meta::PluginKind;
use shared::{Mapping, Meters, Settings, LSP_SNAPSHOT_VALUES};

const STALE_AFTER: Duration = Duration::from_secs(2);
const RETRY_AFTER: Duration = Duration::from_secs(1);

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Headless host used by the LSP UI verification script. It opens the same
    // native LSP windows the controller button opens, runs them for a bounded
    // time, and prints a machine-readable report.
    if args.iter().any(|arg| arg == "--lsp-uis") {
        std::process::exit(run_lsp_uis(&args));
    }

    // The elevated child of an install/uninstall/move runs headless.
    if args.iter().any(|arg| arg == "--elevated-op") {
        std::process::exit(install::run_elevated());
    }

    // Headless install/uninstall for the packaged single-file controller.
    if args
        .iter()
        .any(|arg| arg == "--install" || arg == "--uninstall")
    {
        std::process::exit(install::run_cli(&args));
    }

    // Headless central state save/load (same file as the Settings file menu).
    if args
        .iter()
        .any(|arg| arg == "--save-state" || arg == "--load-state")
    {
        std::process::exit(run_state_file(&args));
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ApoStrip")
            .with_icon(app_icon())
            .with_inner_size([1000.0, 600.0])
            .with_min_inner_size([900.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ApoStrip",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}

fn app_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/apostrip.png"))
        .expect("embedded ApoStrip icon");
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    egui::IconData {
        rgba: rgba.into_raw(),
        width,
        height,
    }
}

fn run_lsp_uis(args: &[String]) -> i32 {
    let mut seconds = 0u64;
    let mut log_path = None;
    let mut mouse_probe = false;
    let mut read_only = false;
    let mut test_tone = false;
    let mut stage = None;
    let mut preset_ports = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--seconds" => {
                seconds = args
                    .get(index + 1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0);
                index += 1;
            }
            "--log" => {
                log_path = args.get(index + 1).map(std::path::PathBuf::from);
                index += 1;
            }
            "--stage" => {
                stage = args.get(index + 1).and_then(|value| stage_kind(value));
                index += 1;
            }
            "--set-port" => {
                if let Some(spec) = args.get(index + 1) {
                    if let Some((stage, rest)) = spec.split_once(':') {
                        if let Some((symbol, value)) = rest.split_once('=') {
                            if let (Some(kind), Ok(value)) =
                                (stage_kind(stage), value.parse::<f32>())
                            {
                                preset_ports.push((kind, symbol.to_string(), value));
                            }
                        }
                    }
                }
                index += 1;
            }
            "--mouse-probe" => mouse_probe = true,
            "--read-only" => read_only = true,
            "--test-tone" => test_tone = true,
            _ => {}
        }
        index += 1;
    }
    let status = Arc::new(lsp_ui::Status::default());
    let stop = Arc::new(AtomicBool::new(false));
    let options = lsp_ui::Options {
        seconds,
        initial: match stage {
            Some(kind) => vec![kind],
            None => PluginKind::ALL.to_vec(),
        },
        keep_alive: false,
        read_only,
        verbose: true,
        log_path,
        mouse_probe,
        test_tone,
        preset_ports,
    };
    match lsp_ui::run_host(status, stop, options, None) {
        Ok(_) => 0,
        Err(error) => {
            eprintln!("LSP UI HOST FAILED: {error}");
            1
        }
    }
}

fn stage_kind(name: &str) -> Option<PluginKind> {
    match name.to_ascii_lowercase().as_str() {
        "hpf" | "high-pass" | "filter" => Some(PluginKind::Hpf),
        "gate" => Some(PluginKind::Gate),
        "comp" | "compressor" => Some(PluginKind::Compressor),
        "lim" | "limiter" => Some(PluginKind::Limiter),
        _ => None,
    }
}

fn run_state_file(args: &[String]) -> i32 {
    let mut save: Option<&str> = None;
    let mut load: Option<&str> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--save-state" => {
                save = args.get(index + 1).map(String::as_str);
                index += 1;
            }
            "--load-state" => {
                load = args.get(index + 1).map(String::as_str);
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    let (save, load) = match (save, load) {
        (Some(path), None) => (Some(path), None),
        (None, Some(path)) => (None, Some(path)),
        _ => {
            eprintln!("pass exactly one of --save-state <path> or --load-state <path>");
            return 2;
        }
    };

    let mapping = match Mapping::open() {
        Ok(mapping) if mapping.block().is_valid() => mapping,
        Ok(_) => {
            eprintln!("shared mapping has an incompatible version");
            return 1;
        }
        Err(error) => {
            eprintln!("the APO is not running: {error}");
            return 1;
        }
    };
    let block = mapping.block();
    let mut settings = Settings::default();
    let _ = block.read_settings(&mut settings);
    settings = settings.sanitized();

    if let Some(path) = save {
        let path = std::path::Path::new(path);
        let plugins = state::snapshot_from_block(block, &settings);
        match settings::save_to_with_plugins(&settings, plugins.as_deref(), path) {
            Ok(()) => {
                println!(
                    "saved {} ({} plugin stage(s))",
                    path.display(),
                    plugins.as_ref().map(|p| p.len()).unwrap_or(0)
                );
                0
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        }
    } else {
        let Some(path) = load else { return 2 };
        let path = std::path::Path::new(path);
        let loaded = match settings::load_from(path) {
            Ok(loaded) => loaded,
            Err(error) => {
                eprintln!("{error}");
                return 1;
            }
        };
        let empty: Vec<settings::PluginPorts> = Vec::new();
        let plugins = loaded.plugins.as_deref().unwrap_or(&empty);
        if let Err(error) = state::apply_to_block(block, &loaded.settings, plugins) {
            eprintln!("{error}");
            return 1;
        }
        block.write_settings(&loaded.settings);
        println!(
            "loaded {} ({} plugin stage(s))",
            path.display(),
            plugins.len()
        );
        0
    }
}

fn stage_button_label(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Hpf => "HPF",
        PluginKind::Gate => "Gate",
        PluginKind::Compressor => "Comp",
        PluginKind::Limiter => "Limiter",
    }
}

/// Result of the last save/load, shown under the top row for a few seconds.
struct FileNote {
    text: String,
    error: bool,
    at: Instant,
}

/// Full plugin state that still has to reach the shared block once the APO has
/// reported the stream's channel layout.
enum PendingSnapshot {
    /// Device profile: reset LSP-only ports to defaults, then apply this map.
    Profile(Option<Vec<settings::PluginPorts>>),
    /// Portable preset: merge into the existing snapshot so a partial file
    /// leaves the other LSP-only ports untouched.
    Merge(Vec<settings::PluginPorts>),
}

struct ProfileChoice {
    candidates: Vec<usize>,
}

#[derive(Clone, Copy)]
enum ProfileAction {
    Adopt(usize),
    Fresh,
    Dismiss,
}

struct App {
    settings: Settings,
    meters: Meters,
    editor: apostrip_ui::ChainEditor,
    install: install::InstallState,
    calibrate: calibrate::Calibrator,
    lsp_ui: lsp_ui::UiState,
    mapping: Option<Mapping>,
    open_error: Option<String>,
    last_heartbeat: u64,
    last_hb_change: Instant,
    next_retry: Instant,
    needs_push: bool,
    settings_generation: u64,
    profiles: settings::LiveStore,
    active_profile: Option<usize>,
    active_endpoint: Option<String>,
    profile_choice: Option<ProfileChoice>,
    /// The ambiguous-GUID prompt was left unanswered/dismissed: keep the
    /// chain at defaults and do not create a new profile until the user picks
    /// one or edits the settings.
    hold_defaults: bool,
    pending_snapshot: Option<PendingSnapshot>,
    /// Wait briefly after a stream channel-layout change so an APO publishing
    /// its own defaults on layout mismatch cannot overwrite the profile
    /// snapshot we re-apply right after it.
    pending_not_before: Option<Instant>,
    seen_channels: u32,
    file_note: Option<FileNote>,
    about: about::AboutDialog,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apostrip_ui::apply_theme(&cc.egui_ctx);
        let install = install::InstallState::new();
        let endpoint_id = install.status.endpoint.clone();
        let endpoint = endpoint_id
            .as_deref()
            .and_then(|id| install.endpoint(id))
            .cloned();
        let loaded = settings::load_live(
            endpoint_id.as_deref(),
            endpoint.as_ref(),
            &install.endpoints,
        );
        let profile_choice = if loaded.ambiguous.is_empty() {
            None
        } else {
            Some(ProfileChoice {
                candidates: loaded.ambiguous,
            })
        };
        let hold_defaults = profile_choice.is_some();
        let mut app = Self {
            settings: loaded.settings,
            meters: Meters::silent(),
            editor: apostrip_ui::ChainEditor::new(),
            install,
            calibrate: calibrate::Calibrator::new(),
            lsp_ui: lsp_ui::UiState::default(),
            mapping: None,
            open_error: None,
            last_heartbeat: 0,
            last_hb_change: Instant::now(),
            next_retry: Instant::now(),
            needs_push: true,
            settings_generation: 0,
            profiles: loaded.store,
            active_profile: loaded.profile,
            active_endpoint: endpoint_id,
            profile_choice,
            hold_defaults,
            pending_snapshot: Some(PendingSnapshot::Profile(loaded.plugins)),
            pending_not_before: None,
            seen_channels: 0,
            file_note: None,
            about: about::AboutDialog::default(),
        };
        // Verification hook: open the same windows the button opens, without
        // relying on synthetic mouse clicks landing on the egui button.
        if std::env::args().any(|arg| arg == "--open-lsp-uis-on-start") {
            app.lsp_ui.start_all();
        }
        app
    }

    /// Short reason for the "APO not running" banner, plus optional detail.
    fn banner(&self) -> Option<(&'static str, Option<String>)> {
        if self.mapping.is_none() {
            return Some(("no mapping", self.open_error.clone()));
        }
        if self.last_hb_change.elapsed() > STALE_AFTER {
            return Some(("stale heartbeat", None));
        }
        None
    }

    fn try_connect(&mut self) {
        let opened = match Mapping::open() {
            Ok(m) if m.block().is_valid() => Ok(m),
            Ok(_) => Err("incompatible mapping header".to_string()),
            Err(e) => Err(e.to_string()),
        };
        // Creating the mapping needs SeCreateGlobalPrivilege, so this usually
        // fails without elevation; it is only a convenience for an APO that has
        // not started yet.
        let result = opened.or_else(|first| match Mapping::create_or_open() {
            Ok(m) if m.block().is_valid() => Ok(m),
            Ok(_) => Err(format!("{first}; created mapping is invalid")),
            Err(e) => Err(format!("{first}; create failed: {e}")),
        });
        match result {
            Ok(m) => {
                self.last_heartbeat = m.block().heartbeat();
                self.settings_generation = m.block().settings_generation();
                self.last_hb_change = Instant::now();
                self.open_error = None;
                self.mapping = Some(m);
                self.needs_push = true;
                self.flush_pending_snapshot();
                self.push_settings();
            }
            Err(e) => self.open_error = Some(e),
        }
    }

    /// Follow install/move operations: load the profile for the newly bound
    /// device, or ask when its old identity matches more than one profile.
    fn sync_endpoint(&mut self) {
        let installed = self.install.status.endpoint.clone();
        if installed == self.active_endpoint {
            return;
        }
        // Persist the outgoing device's latest shared state before switching.
        self.save_live();
        self.pending_not_before = None;
        if installed.is_none() {
            // Uninstalled: leave the current UI settings visible; the profile
            // itself stays saved for a later reinstall.
            self.active_endpoint = None;
            return;
        }
        self.active_endpoint = installed.clone();
        let endpoint = installed
            .as_deref()
            .and_then(|id| self.install.endpoint(id))
            .cloned();
        let present = self.install.endpoints.clone();
        let resolution = self.profiles.resolve(
            installed.as_deref().unwrap_or(""),
            endpoint.as_ref(),
            &present,
        );
        match resolution {
            settings::Resolution::Matched { index, relinked } => {
                let (settings, plugins) = {
                    let profile = &self.profiles.profiles[index];
                    (
                        Settings::from(profile.state.clone()).sanitized(),
                        profile.state.lsp_plugins.clone(),
                    )
                };
                self.settings = settings;
                self.pending_snapshot = Some(PendingSnapshot::Profile(plugins));
                self.active_profile = Some(index);
                self.profile_choice = None;
                self.hold_defaults = false;
                if relinked {
                    settings::save_live(&self.profiles);
                }
            }
            settings::Resolution::Ambiguous(candidates) => {
                self.settings = Settings::default();
                self.pending_snapshot = Some(PendingSnapshot::Profile(None));
                self.active_profile = None;
                self.profile_choice = Some(ProfileChoice { candidates });
                self.hold_defaults = true;
            }
            settings::Resolution::New => {
                self.settings = Settings::default();
                self.pending_snapshot = Some(PendingSnapshot::Profile(None));
                self.active_profile = None;
                self.profile_choice = None;
                self.hold_defaults = false;
            }
        }
        self.flush_pending_snapshot();
        self.push_settings();
        self.needs_push = true;
    }

    fn flush_pending_snapshot(&mut self) -> bool {
        if self.pending_snapshot.is_none() {
            return false;
        }
        if self
            .pending_not_before
            .is_some_and(|at| Instant::now() < at)
        {
            return false;
        }
        let Some(mapping) = &self.mapping else {
            return false;
        };
        let block = mapping.block();
        let (_, channels) = block.format();
        if !(1..=2).contains(&channels) {
            return false;
        }
        let Some(pending) = self.pending_snapshot.take() else {
            return false;
        };
        let result = match &pending {
            PendingSnapshot::Profile(plugins) => {
                state::apply_profile_to_block(block, &self.settings, plugins.as_deref())
            }
            PendingSnapshot::Merge(plugins) => {
                state::apply_to_block(block, &self.settings, plugins)
            }
        };
        if result.is_err() {
            self.pending_snapshot = Some(pending);
            return false;
        }
        self.pending_not_before = None;
        true
    }

    fn block_format_known(&self) -> bool {
        self.mapping
            .as_ref()
            .map(|mapping| matches!(mapping.block().format().1, 1 | 2))
            .unwrap_or(false)
    }

    fn existing_plugins(&self) -> Option<Vec<settings::PluginPorts>> {
        self.active_profile
            .and_then(|index| self.profiles.profiles.get(index))
            .and_then(|profile| profile.state.lsp_plugins.clone())
    }

    fn adopt_profile(&mut self, index: usize) {
        let Some(endpoint) = self
            .active_endpoint
            .as_deref()
            .and_then(|id| self.install.endpoint(id))
            .cloned()
        else {
            return;
        };
        self.profiles.relink(index, &endpoint);
        let (settings, plugins) = {
            let profile = &self.profiles.profiles[index];
            (
                Settings::from(profile.state.clone()).sanitized(),
                profile.state.lsp_plugins.clone(),
            )
        };
        self.settings = settings;
        self.pending_snapshot = Some(PendingSnapshot::Profile(plugins));
        self.pending_not_before = None;
        self.active_profile = Some(index);
        self.profile_choice = None;
        self.hold_defaults = false;
        settings::save_live(&self.profiles);
        self.flush_pending_snapshot();
        self.push_settings();
        self.needs_push = true;
    }

    fn start_fresh(&mut self) {
        self.profile_choice = None;
        self.hold_defaults = false;
        self.active_profile = None;
        self.settings = Settings::default();
        self.pending_snapshot = Some(PendingSnapshot::Profile(None));
        self.pending_not_before = None;
        self.save_live();
        self.flush_pending_snapshot();
        self.push_settings();
        self.needs_push = true;
    }

    fn poll_mapping(&mut self) {
        self.lsp_ui.poll();
        let now = Instant::now();
        if self.mapping.is_none() {
            if now >= self.next_retry {
                self.next_retry = now + RETRY_AFTER;
                self.try_connect();
            }
            return;
        }

        // Copy everything out of the mapping before changing `self`: the
        // borrow of the mapped block would otherwise keep the app borrowed.
        let (heartbeat, meters, generation, snapshot, channels) = {
            let Some(m) = &self.mapping else {
                return;
            };
            let block = m.block();
            let generation = block.settings_generation();
            let mut snapshot = None;
            if generation != self.settings_generation {
                let mut candidate = self.settings;
                if block.read_settings(&mut candidate) {
                    snapshot = Some(candidate.sanitized());
                }
            }
            (
                block.heartbeat(),
                block.meters(),
                generation,
                snapshot,
                block.format().1,
            )
        };

        // A stream layout change can make the APO republish its chain defaults
        // (for the other mono/stereo snapshot layout). Re-apply the active
        // profile's symbol-keyed plugin state once the lock has settled.
        if channels != self.seen_channels {
            self.seen_channels = channels;
            if self.active_profile.is_some() && matches!(channels, 1 | 2) {
                if self.pending_snapshot.is_none() {
                    self.pending_snapshot = Some(PendingSnapshot::Profile(self.existing_plugins()));
                }
                self.pending_not_before = Some(now + Duration::from_millis(120));
            }
        }

        if heartbeat != self.last_heartbeat {
            // If the APO was gone (audiodg restart), push our settings again as
            // soon as it comes back.
            if self.last_hb_change.elapsed() > STALE_AFTER {
                self.needs_push = true;
            }
            self.last_heartbeat = heartbeat;
            self.last_hb_change = now;
        }
        // A native LSP UI or another frontend may have changed the shared
        // settings. Adopt that snapshot so both frontends agree.
        if let Some(candidate) = snapshot {
            if candidate != self.settings {
                self.settings = candidate;
                self.hold_defaults = false;
                self.save_live();
            }
        }
        self.settings_generation = generation;
        if self.pending_not_before.is_some_and(|at| now >= at) {
            self.push_settings();
        }
        if self.needs_push {
            if let Some(m) = &self.mapping {
                m.block().write_settings(&self.settings);
            }
            self.needs_push = false;
        }
        if let Some(meters) = meters {
            self.meters = meters;
        }
    }

    fn push_settings(&mut self) {
        self.flush_pending_snapshot();
        if let Some(m) = &self.mapping {
            let block = m.block();
            let (_, channels) = block.format();
            if self.pending_snapshot.is_none()
                && block.lsp_generation() != 0
                && block.lsp_channels() == channels
                && (1..=2).contains(&channels)
            {
                let variant = state::variant_for_channels(channels);
                let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
                if block.read_lsp_ports(&mut values, channels) {
                    state::overlay_mapped_ports(&mut values, &self.settings, variant);
                    block.write_lsp_ports(&values, channels);
                }
            }
            block.write_settings(&self.settings);
        }
    }

    /// Build the full per-plugin state from the shared snapshot, overlaying
    /// the current ApoStrip-owned ports. Used by the central Save to file.
    fn snapshot_plugins(&self) -> Option<Vec<settings::PluginPorts>> {
        let mapping = self.mapping.as_ref()?;
        state::snapshot_from_block(mapping.block(), &self.settings)
    }

    /// Persist the active device profile with the full plugin state. When the
    /// shared snapshot is not available yet, keep the loaded profile's state.
    fn save_live(&mut self) {
        if self.hold_defaults && self.active_profile.is_none() {
            return;
        }
        self.flush_pending_snapshot();
        let plugins = match &self.pending_snapshot {
            // A deferred/not-yet-published snapshot is authoritative; do not
            // overwrite it with whatever defaults the APO just republished.
            Some(PendingSnapshot::Profile(plugins)) => plugins.clone(),
            Some(PendingSnapshot::Merge(plugins)) => Some(plugins.clone()),
            None => self.snapshot_plugins().or_else(|| self.existing_plugins()),
        };
        let endpoint_id = self.active_endpoint.clone().unwrap_or_default();
        let endpoint = self.install.endpoint(&endpoint_id).cloned();
        let index = self.profiles.save_state(
            self.active_profile,
            &endpoint_id,
            endpoint.as_ref(),
            &self.settings,
            plugins.as_deref(),
        );
        self.active_profile = Some(index);
        settings::save_live(&self.profiles);
    }

    /// Write a loaded full plugin state into the shared snapshot. The APO and
    /// the UI host pick it up by generation; the current ApoStrip settings then
    /// overlay their own ports so stage toggles/presets stay coherent.
    fn apply_plugins(&self, plugins: &[settings::PluginPorts]) -> Result<(), String> {
        let Some(mapping) = &self.mapping else {
            return Ok(());
        };
        state::apply_to_block(mapping.block(), &self.settings, plugins)
    }

    fn install_row(&mut self, ui: &mut egui::Ui, active: bool) {
        let (text, color) = self.install.status_text(active);
        ui.horizontal(|ui| {
            ui.colored_label(color, egui::RichText::new(text).strong());
            if ui.button("Setup...").clicked() {
                self.install.show_setup = true;
            }
            if ui.button("About…").clicked() {
                self.about.open();
            }
            ui.menu_button("Settings file", |ui| {
                if ui.button("Save to file…").clicked() {
                    ui.close();
                    self.save_to_file();
                }
                if ui.button("Load from file…").clicked() {
                    ui.close();
                    self.load_from_file();
                }
            });
            if let Some(endpoint) = &self.install.status.endpoint {
                let name = self.install.device_name(endpoint);
                let slots = self
                    .install
                    .status
                    .bound_slots
                    .iter()
                    .map(|slot| slot.as_str().to_uppercase())
                    .collect::<Vec<_>>()
                    .join("/");
                if slots.is_empty() {
                    ui.small(name);
                } else {
                    ui.small(format!("{name} · {slots}"));
                }
            }
            if self.install.status.is_installed() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Calibrate…")
                        .on_hover_text(
                            "Measure your room and your voice, then set the noise gate, \
                             compressor and loudness for you.",
                        )
                        .clicked()
                    {
                        self.calibrate.open();
                    }
                });
            }
        });
        if lsp_ui::runtime_available() {
            if self.lsp_ui.is_running() {
                let status = self.lsp_ui.status();
                let open: Vec<_> = PluginKind::ALL
                    .iter()
                    .filter(|kind| self.lsp_ui.is_open(**kind))
                    .map(|kind| stage_button_label(*kind))
                    .collect();
                if !open.is_empty() {
                    ui.small(format!(
                        "LSP: {} · {} frames · {} UI writes · {} settings updates · latency {} samples",
                        open.join(", "),
                        status.frames(),
                        status.ui_writes(),
                        status.shared_updates(),
                        status.latency()
                    ));
                }
            }
        } else {
            ui.small("LSP runtime: not installed; native plugin windows are unavailable.");
        }
        if let Some(error) = self.lsp_ui.status().error() {
            ui.colored_label(
                egui::Color32::from_rgb(220, 70, 70),
                egui::RichText::new(format!("LSP UI: {error}")).small(),
            );
        }
    }

    fn note(&mut self, error: bool, text: String) {
        self.file_note = Some(FileNote {
            text,
            error,
            at: Instant::now(),
        });
    }

    fn save_to_file(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save ApoStrip settings")
            .add_filter("ApoStrip settings", &["json"])
            .set_file_name("apostrip-settings.json");
        if let Some(dir) = settings::export_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else {
            return;
        };
        let path = with_json_extension(path);
        let plugins = self.snapshot_plugins();
        match settings::save_to_with_plugins(&self.settings, plugins.as_deref(), &path) {
            Ok(()) => self.note(
                false,
                format!(
                    "Saved {}{}.",
                    path.display(),
                    if plugins.is_some() {
                        " (ApoStrip + all plugin controls)"
                    } else {
                        " (ApoStrip settings; no live plugin snapshot)"
                    }
                ),
            ),
            Err(e) => self.note(true, e),
        }
    }

    fn load_from_file(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Load ApoStrip settings")
            .add_filter("ApoStrip settings", &["json"]);
        if let Some(dir) = settings::export_dir() {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.pick_file() else {
            return;
        };
        match settings::load_from(&path) {
            Ok(loaded) => {
                // Becomes the live settings and active device profile
                // immediately; the full plugin state is published now, or kept
                // for the next APO connection/known stream format.
                let lsp_version = loaded.lsp_version.clone();
                self.settings = loaded.settings;
                self.hold_defaults = false;
                self.pending_not_before = None;
                let had_plugins = loaded.plugins.is_some();
                self.flush_pending_snapshot();
                if let Some(plugins) = loaded.plugins {
                    if self.mapping.is_some() && self.block_format_known() {
                        if let Err(error) = self.apply_plugins(&plugins) {
                            self.note(true, error);
                            return;
                        }
                    } else {
                        self.pending_snapshot = Some(PendingSnapshot::Merge(plugins));
                    }
                }
                self.save_live();
                self.push_settings();
                self.needs_push = true;
                let detail = if had_plugins {
                    match lsp_version {
                        Some(version) => {
                            format!(" (ApoStrip + all plugin controls, LSP {version})")
                        }
                        None => " (ApoStrip + all plugin controls)".to_string(),
                    }
                } else {
                    " (ApoStrip settings; plugin controls unchanged)".to_string()
                };
                self.note(false, format!("Loaded {}{}.", path.display(), detail));
            }
            Err(e) => self.note(true, e),
        }
    }
}

/// A dialog name typed without an extension still lands on `.json`.
fn with_json_extension(mut path: std::path::PathBuf) -> std::path::PathBuf {
    if path.extension().is_none() {
        path.set_extension("json");
    }
    path
}

const NOTE_FOR: Duration = Duration::from_secs(8);

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_mapping();
        self.install.poll();
        self.sync_endpoint();
        let active = self.mapping.is_some() && self.last_hb_change.elapsed() <= STALE_AFTER;
        let before = self.settings;

        if let Some((reason, detail)) = self.banner() {
            egui::Panel::top("banner").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 70, 70),
                        egui::RichText::new("APO not running").strong(),
                    );
                    ui.label(reason);
                });
                if let Some(detail) = detail {
                    ui.small(detail);
                }
            });
        }

        egui::CentralPanel::default().show(ui, |ui| {
            self.install_row(ui, active);
            if let Some(note) = &self.file_note {
                if note.at.elapsed() < NOTE_FOR {
                    let color = if note.error {
                        egui::Color32::from_rgb(220, 70, 70)
                    } else {
                        egui::Color32::from_rgb(70, 200, 90)
                    };
                    ui.colored_label(color, egui::RichText::new(&note.text).small());
                }
            }
            ui.separator();
            let plugins_available = lsp_ui::runtime_available();
            let open_plugins: Vec<PluginKind> = PluginKind::ALL
                .into_iter()
                .filter(|kind| self.lsp_ui.is_open(*kind))
                .collect();
            let response = self.editor.ui(
                ui,
                &mut self.settings,
                &self.meters,
                plugins_available,
                &open_plugins,
            );
            if let Some(kind) = response.clicked_plugin {
                if plugins_available {
                    self.lsp_ui.toggle(kind);
                }
            }
        });

        if self.install.show_setup {
            let mut open = self.install.show_setup;
            egui::Window::new("ApoStrip Setup")
                .collapsible(false)
                .resizable(false)
                .default_width(390.0)
                .open(&mut open)
                .show(&ctx, |ui| self.install.setup_ui(ui));
            self.install.show_setup = open;
        }

        if let Some(candidates) = self.profile_choice.as_ref().map(|c| c.candidates.clone()) {
            let mut action = None;
            let device = self
                .active_endpoint
                .as_deref()
                .map(|id| self.install.device_name(id))
                .unwrap_or_default();
            egui::Window::new("Device settings")
                .collapsible(false)
                .resizable(false)
                .default_width(420.0)
                .show(&ctx, |ui| {
                    ui.label(format!(
                        "\"{device}\" may be a device whose Windows ID changed. \
                         Choose the saved settings to reuse, or start fresh."
                    ));
                    ui.add_space(4.0);
                    for index in candidates {
                        if ui.button(self.profiles.profile_label(index)).clicked() {
                            action = Some(ProfileAction::Adopt(index));
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Start fresh").clicked() {
                            action = Some(ProfileAction::Fresh);
                        }
                        if ui.button("Leave at defaults for now").clicked() {
                            action = Some(ProfileAction::Dismiss);
                        }
                    });
                    ui.small("Old profiles are always kept.");
                });
            match action {
                Some(ProfileAction::Adopt(index)) => self.adopt_profile(index),
                Some(ProfileAction::Fresh) => self.start_fresh(),
                Some(ProfileAction::Dismiss) => self.profile_choice = None,
                None => {}
            }
        }

        self.about.show(&ctx);

        let meter_display = self.editor.meter_display();
        let endpoint = self.install.status.endpoint.clone();
        self.calibrate.ui(
            &ctx,
            &mut self.settings,
            &self.meters,
            endpoint.as_deref(),
            &meter_display,
            active,
        );

        if self.settings != before {
            self.settings = self.settings.sanitized();
            self.hold_defaults = false;
            self.save_live();
            self.push_settings();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_live();
    }
}
