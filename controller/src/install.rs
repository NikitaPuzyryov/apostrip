//! Install state and the elevated helper for the controller.
//!
//! The GUI runs unelevated. Mutating operations relaunch this same executable
//! with `--elevated-op`, which runs headless and uses its own embedded payload.
//! Passing bytes from the unelevated parent would let another process swap the
//! DLL between extraction and the elevated copy.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use apostrip_installer::{endpoints, engine, registry, win};
use eframe::egui;

use crate::{APO_DLL, LSP_ARCHIVE, LSP_VERSION};

#[derive(Clone, Copy)]
pub enum Op {
    Install,
    Move,
    Uninstall { keep_files: bool },
}

pub struct InstallState {
    pub status: engine::Status,
    pub endpoints: Vec<endpoints::Endpoint>,
    pub selected: Option<String>,
    pub slot: registry::Slot,
    pub keep_files: bool,
    pub busy: bool,
    pub message: Option<String>,
    pub error: Option<String>,
    pub show_setup: bool,
    rx: Option<Receiver<Result<Vec<String>, String>>>,
}

impl InstallState {
    pub fn new() -> Self {
        let status = engine::status();
        let mut state = Self {
            show_setup: !status.is_installed(),
            status,
            endpoints: Vec::new(),
            selected: None,
            slot: registry::Slot::default(),
            keep_files: false,
            busy: false,
            message: None,
            error: None,
            rx: None,
        };
        state.refresh();
        state
    }

    pub fn refresh(&mut self) {
        self.status = engine::status();
        if let Ok(list) = endpoints::list_capture_endpoints() {
            self.endpoints = list;
        }
        // Drop a selection whose device Windows has removed entirely (a merely
        // unplugged device stays in the list with state "not present").
        if let Some(selected) = self.selected.as_deref() {
            if !self
                .endpoints
                .iter()
                .any(|endpoint| endpoint.id == selected)
            {
                self.selected = None;
            }
        }
        if self.selected.is_none() {
            self.selected = self
                .status
                .endpoint
                .clone()
                .filter(|id| self.endpoints.iter().any(|endpoint| &endpoint.id == id))
                .or_else(|| {
                    self.endpoints
                        .iter()
                        .find(|endpoint| endpoint.is_active() && !endpoint.is_virtual())
                        .or_else(|| self.endpoints.iter().find(|endpoint| endpoint.is_active()))
                        .map(|endpoint| endpoint.id.clone())
                });
        }
    }

    pub fn endpoint(&self, id: &str) -> Option<&endpoints::Endpoint> {
        self.endpoints.iter().find(|endpoint| endpoint.id == id)
    }

    pub fn device_name(&self, id: &str) -> String {
        self.endpoint(id)
            .map(|endpoint| endpoint.label.clone())
            .unwrap_or_else(|| id.to_string())
    }

    pub fn status_text(&self, active: bool) -> (&'static str, egui::Color32) {
        if self.status.endpoint.is_some() && !self.status.endpoint_present {
            (
                "Installed · device gone",
                egui::Color32::from_rgb(220, 70, 70),
            )
        } else if !self.status.is_installed() {
            ("Not installed", egui::Color32::from_rgb(220, 70, 70))
        } else if !self.status.dll_exists {
            (
                "Installed · DLL missing",
                egui::Color32::from_rgb(220, 70, 70),
            )
        } else if active {
            ("Active", egui::Color32::from_rgb(70, 200, 90))
        } else {
            ("Installed · idle", egui::Color32::from_rgb(220, 190, 60))
        }
    }

    pub fn poll(&mut self) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(log)) => {
                self.busy = false;
                self.message = Some(log.join("\n"));
                self.error = None;
                self.refresh();
            }
            Ok(Err(e)) => {
                self.busy = false;
                self.error = Some(e);
                self.refresh();
            }
            Err(TryRecvError::Empty) => self.rx = Some(rx),
            Err(TryRecvError::Disconnected) => {
                self.busy = false;
                self.error = Some("the operation thread ended unexpectedly".to_string());
            }
        }
    }

    fn start(&mut self, op: Op, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        let dll = match dll_payload() {
            Ok(dll) => dll,
            Err(e) => {
                self.error = Some(format!(
                    "{e}. Use the packaged single-file build or apostrip-installer.exe."
                ));
                return;
            }
        };
        let Some(endpoint) = self.selected.clone() else {
            self.error = Some("Select a recording device first.".to_string());
            return;
        };

        self.busy = true;
        self.message = None;
        self.error = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        let slot = self.slot;
        let exe = std::env::current_exe().unwrap_or_default();
        let elevated = win::is_elevated();
        // The elevated child has the embedded payload (or its own dist
        // fallback); do not copy the LSP archive in the unelevated parent.
        let lsp = if elevated { lsp_payload_owned() } else { None };

        std::thread::spawn(move || {
            let result = if elevated {
                let mut log = Vec::new();
                run_op(op, &endpoint, slot, &dll, lsp.as_ref(), &mut log).map(|()| log)
            } else {
                let params = elevated_parameters(op, &endpoint, slot);
                let cwd = std::env::current_dir()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| ".".to_string());
                // Drop a previous run's log so a crash cannot surface stale text.
                if let Some(path) = log_path() {
                    let _ = std::fs::remove_file(path);
                }
                match win::shell_execute_runas(&exe.to_string_lossy(), &params, &cwd) {
                    Ok(0) => Ok(read_log()),
                    Ok(code) => {
                        let log = read_log();
                        Err(if log.is_empty() {
                            format!("the elevated operation failed with exit code {code}")
                        } else {
                            log.join("\n")
                        })
                    }
                    Err(1223) => {
                        Err("The permission prompt was cancelled; nothing changed.".to_string())
                    }
                    Err(err) => Err(format!("elevation failed (Win32 error {err})")),
                }
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub fn setup_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Choose the recording device the APO should process.");
        if ui.button("Refresh devices").clicked() {
            self.refresh();
        }

        egui::ScrollArea::vertical()
            .max_height(180.0)
            .show(ui, |ui| {
                if self.endpoints.is_empty() {
                    ui.label("No recording devices found.");
                }
                let mut clicked = None;
                let weak = ui.visuals().weak_text_color();
                for endpoint in &self.endpoints {
                    let selected = self.selected.as_deref() == Some(endpoint.id.as_str());
                    let mut text = egui::RichText::new(format!(
                        "{}  [{}]",
                        endpoint.label,
                        endpoint.state_text()
                    ));
                    if endpoint.is_virtual() && !selected {
                        text = text.color(weak);
                    }
                    if ui.radio(selected, text).clicked() {
                        clicked = Some(endpoint.id.clone());
                    }
                }
                if let Some(id) = clicked {
                    self.selected = Some(id);
                }
            });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Slot");
            for slot in [
                registry::Slot::Efx,
                registry::Slot::Sfx,
                registry::Slot::Mfx,
            ] {
                ui.selectable_value(&mut self.slot, slot, slot.as_str().to_uppercase());
            }
        });
        ui.small("EFX is the default. Use SFX or MFX if the APO does not load on Windows 11 24H2.");
        ui.small(
            "Install, move and uninstall restart the Windows audio services, so playback and \
             recording stop for a few seconds.",
        );

        ui.add_space(8.0);
        let installed = self.status.is_installed();
        let same = self.status.endpoint.as_deref() == self.selected.as_deref();
        if installed && !self.status.dll_exists {
            ui.colored_label(
                egui::Color32::from_rgb(220, 70, 70),
                "The installed APO DLL is missing. Reinstall repairs it.",
            );
        }
        if self.status.endpoint.is_some() && !self.status.endpoint_present {
            ui.colored_label(
                egui::Color32::from_rgb(220, 70, 70),
                "The device this APO was bound to is gone. Windows can re-enumerate a device \
                 under a new id after a driver or Windows update; pick the device again and \
                 press Install.",
            );
        }
        match &self.status.lsp_version {
            Some(version) if self.status.lsp_exists => {
                ui.small(format!("LSP runtime {version}: ready"));
            }
            Some(version) => {
                ui.colored_label(
                    egui::Color32::from_rgb(220, 190, 60),
                    format!(
                        "LSP runtime {version} is recorded but missing. Reinstall repairs it; \
                         until then the APO uses the Rust fallback."
                    ),
                );
            }
            None => {
                ui.small("LSP runtime: not installed. The APO falls back to the Rust processor.");
            }
        }
        let label = match (installed, same) {
            (true, true) => "Reinstall",
            (true, false) => "Move here",
            (false, _) => "Install",
        };
        let enabled = !self.busy && self.selected.is_some();
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            let op = if installed && !same {
                Op::Move
            } else {
                Op::Install
            };
            self.start(op, ui.ctx());
        }

        if self.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Working... Windows may ask for permission.");
            });
        }
        if let Some(message) = &self.message {
            ui.separator();
            ui.small(message);
        }
        if let Some(error) = &self.error {
            ui.separator();
            ui.colored_label(egui::Color32::from_rgb(220, 70, 70), error);
        }

        if installed {
            ui.separator();
            ui.collapsing("Remove", |ui| {
                ui.checkbox(&mut self.keep_files, "Keep the installed APO files");
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Uninstall"))
                    .clicked()
                {
                    if let Some(endpoint) = self.status.endpoint.clone() {
                        self.selected = Some(endpoint);
                        self.start(
                            Op::Uninstall {
                                keep_files: self.keep_files,
                            },
                            ui.ctx(),
                        );
                    }
                }
            });
        }
    }
}

fn run_op(
    op: Op,
    endpoint: &str,
    slot: registry::Slot,
    dll: &[u8],
    lsp: Option<&(String, Vec<u8>)>,
    log: &mut Vec<String>,
) -> Result<(), String> {
    let runtime = lsp.map(|(version, archive)| engine::LspRuntime { version, archive });
    match op {
        Op::Install => engine::install_with_lsp(endpoint, slot, dll, runtime, true, log),
        Op::Move => engine::move_to_with_lsp(endpoint, slot, dll, runtime, true, log),
        Op::Uninstall { keep_files } => engine::uninstall(Some(endpoint), !keep_files, true, log),
    }
}

fn elevated_parameters(op: Op, endpoint: &str, slot: registry::Slot) -> String {
    let (name, keep_files) = match op {
        Op::Install => ("install", false),
        Op::Move => ("move", false),
        Op::Uninstall { keep_files } => ("uninstall", keep_files),
    };
    let mut parts = vec![
        "--elevated-op".to_string(),
        name.to_string(),
        "--endpoint".to_string(),
        endpoint.to_string(),
        "--slot".to_string(),
        slot.as_str().to_string(),
    ];
    if keep_files {
        parts.push("--keep-files".to_string());
    }
    parts.join(" ")
}

/// `--install` / `--uninstall` entry point for the single-file controller.
/// Elevates itself when needed, then runs the same operation as the GUI.
pub fn run_cli(args: &[String]) -> i32 {
    let mut operation = None;
    let mut endpoint = None;
    let mut slot = registry::Slot::default();
    let mut keep_files = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--install" => operation = Some("install"),
            "--uninstall" => operation = Some("uninstall"),
            "--endpoint" => {
                i += 1;
                endpoint = args.get(i).cloned();
            }
            "--slot" => {
                i += 1;
                slot = args
                    .get(i)
                    .and_then(|value| registry::Slot::parse(value))
                    .unwrap_or_default();
            }
            "--keep-files" => keep_files = true,
            _ => {}
        }
        i += 1;
    }
    let Some(operation) = operation else {
        eprintln!("error: pass --install or --uninstall");
        return 2;
    };

    if endpoint.is_none() {
        endpoint = registry::get_state("InstalledEndpoint");
    }
    let Some(endpoint) = endpoint else {
        eprintln!("error: choose a recording endpoint with --endpoint <id>");
        return 2;
    };

    let op = if operation == "install" {
        Op::Install
    } else {
        Op::Uninstall { keep_files }
    };

    if win::is_elevated() {
        let params = elevated_parameters(op, &endpoint, slot);
        let child: Vec<String> = params.split(' ').map(str::to_string).collect();
        let code = run_elevated_args(&child);
        for line in read_log() {
            println!("{line}");
        }
        return code;
    }

    let exe = std::env::current_exe().unwrap_or_default();
    let params = elevated_parameters(op, &endpoint, slot);
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string());
    if let Some(path) = log_path() {
        let _ = std::fs::remove_file(path);
    }
    match win::shell_execute_runas(&exe.to_string_lossy(), &params, &cwd) {
        Ok(0) => {
            for line in read_log() {
                println!("{line}");
            }
            0
        }
        Ok(code) => {
            for line in read_log() {
                println!("{line}");
            }
            eprintln!("error: the elevated operation failed with exit code {code}");
            1
        }
        Err(1223) => {
            eprintln!("error: the permission prompt was cancelled; nothing changed");
            1
        }
        Err(error) => {
            eprintln!("error: elevation failed (Win32 error {error})");
            1
        }
    }
}

/// Headless entry point for the elevated child.
pub fn run_elevated() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_elevated_args(&args)
}

fn run_elevated_args(args: &[String]) -> i32 {
    let mut op = None;
    let mut endpoint = None;
    let mut slot = registry::Slot::default();
    let mut keep_files = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--elevated-op" => {
                i += 1;
                op = args.get(i).cloned();
            }
            "--endpoint" => {
                i += 1;
                endpoint = args.get(i).cloned();
            }
            "--slot" => {
                i += 1;
                slot = args
                    .get(i)
                    .and_then(|value| registry::Slot::parse(value))
                    .unwrap_or_default();
            }
            "--keep-files" => keep_files = true,
            _ => {}
        }
        i += 1;
    }

    let mut log = Vec::new();
    let result = (|| -> Result<(), String> {
        let dll = dll_payload()?;
        let endpoint = endpoint.ok_or("missing --endpoint")?;
        let lsp = lsp_payload_owned();
        let runtime = lsp
            .as_ref()
            .map(|(version, archive)| engine::LspRuntime { version, archive });
        match op.as_deref() {
            Some("install") => {
                engine::install_with_lsp(&endpoint, slot, &dll, runtime, true, &mut log)
            }
            Some("move") => {
                engine::move_to_with_lsp(&endpoint, slot, &dll, runtime, true, &mut log)
            }
            Some("uninstall") => engine::uninstall(Some(&endpoint), !keep_files, true, &mut log),
            Some(other) => Err(format!("unknown operation `{other}`")),
            None => Err("missing --elevated-op".to_string()),
        }
    })();
    if let Err(e) = &result {
        log.push(format!("error: {e}"));
    }
    write_log(&log);
    if result.is_ok() {
        0
    } else {
        1
    }
}

/// Embedded payload for packaged builds; a sibling DLL for development builds.
/// shortcut: the sibling fallback is dev-only, the release package always embeds.
fn dll_payload() -> Result<Vec<u8>, String> {
    if let Some(bytes) = APO_DLL {
        return lsp_payload::decompress_blob(bytes);
    }
    let path = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("apostrip.dll")))
        .filter(|path| path.is_file())
        .ok_or_else(|| "no embedded APO DLL and no sibling apostrip.dll".to_string())?;
    std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Embedded runtime for packaged builds; a local `dist\lsp` bundle for
/// development builds. Returns `(version, archive)`.
fn lsp_payload_owned() -> Option<(String, Vec<u8>)> {
    if let Some(archive) = LSP_ARCHIVE {
        let version = if LSP_VERSION.is_empty() {
            lsp_meta::LSP_VERSION.to_string()
        } else {
            LSP_VERSION.to_string()
        };
        return Some((version, archive.to_vec()));
    }

    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("lsp").join("lv2").join("lsp-plugins.lv2"));
        }
    }
    candidates.push(std::path::PathBuf::from("dist/lsp/lv2/lsp-plugins.lv2"));
    let dir = candidates
        .into_iter()
        .find(|dir| dir.join("lsp-plugins-lv2.dll").is_file())?;
    let archive = lsp_payload::pack_dir(&dir).ok()?;
    Some((lsp_meta::LSP_VERSION.to_string(), archive))
}

fn log_path() -> Option<PathBuf> {
    std::env::var_os("ProgramData")
        .map(|path| PathBuf::from(path).join("ApoStrip").join("last-op.log"))
}

fn write_log(lines: &[String]) {
    if let Some(path) = log_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, lines.join("\r\n"));
    }
}

fn read_log() -> Vec<String> {
    log_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}
