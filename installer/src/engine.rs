//! High-level install operations.
//!
//! Both the CLI installer and the controller's elevated helper call these
//! functions. Mutating operations require an elevated process; the callers
//! check that before calling in. Each operation appends human-readable lines to
//! `log` so a GUI child can persist them even when it has no console.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::registry::{self, Slot};

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub com_registered: bool,
    pub metadata_present: bool,
    pub installed_dll: Option<PathBuf>,
    pub dll_exists: bool,
    pub endpoint: Option<String>,
    /// False when the recorded endpoint's registry key is gone, for example
    /// after a driver or Windows update re-enumerated the device under a new
    /// GUID. The APO is registered but bound to nothing.
    pub endpoint_present: bool,
    pub bound_slots: Vec<Slot>,
    pub lsp_version: Option<String>,
    pub lsp_dll: Option<PathBuf>,
    pub lsp_exists: bool,
}

impl Status {
    pub fn is_installed(&self) -> bool {
        self.com_registered
            && self.metadata_present
            && self.endpoint.is_some()
            && self.endpoint_present
    }
}

pub fn status() -> Status {
    let installed_dll = registry::get_state("InstalledDll")
        .or_else(registry::com_registration_dll)
        .map(PathBuf::from);
    let dll_exists = installed_dll
        .as_ref()
        .map(|path| path.is_file())
        .unwrap_or(false);
    let endpoint = registry::get_state("InstalledEndpoint");
    let endpoint_present = endpoint
        .as_deref()
        .map(registry::endpoint_exists)
        .unwrap_or(false);
    let bound_slots = endpoint
        .as_deref()
        .map(|endpoint| {
            [Slot::Sfx, Slot::Mfx, Slot::Efx]
                .into_iter()
                .filter(|slot| registry::endpoint_bound(endpoint, *slot))
                .collect()
        })
        .unwrap_or_default();
    let lsp_version = registry::get_state("LspVersion");
    let lsp_dll = registry::get_state("LspDll").map(PathBuf::from);
    let lsp_exists = lsp_dll.as_ref().map(|path| path.is_file()).unwrap_or(false);
    Status {
        com_registered: registry::com_registration_dll().is_some(),
        metadata_present: registry::apo_metadata_present(),
        installed_dll,
        dll_exists,
        endpoint,
        endpoint_present,
        bound_slots,
        lsp_version,
        lsp_dll,
        lsp_exists,
    }
}

fn install_dir() -> Result<PathBuf, String> {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .map(|path| path.join("ApoStrip"))
        .ok_or_else(|| "ProgramFiles is not set".to_string())
}

fn lsp_root() -> Result<PathBuf, String> {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .map(|path| path.join("ApoStrip").join("lsp"))
        .ok_or_else(|| "ProgramData is not set".to_string())
}

/// Install the pinned LSP runtime and point `current` at it. The APO's
/// `runtime_paths` looks for `<root>\current\lsp-plugins-lv2.dll`.
fn install_lsp_runtime(lsp: &LspRuntime<'_>, log: &mut Vec<String>) -> Result<(), String> {
    let root = lsp_root()?;
    let version = lsp.version.trim();
    if version.is_empty() {
        return Err("the LSP runtime version is empty".to_string());
    }
    let dest = root.join(version);
    let dsp = dest.join("lsp-plugins-lv2.dll");
    let ui = dest.join("lsp-plugins-lv2ui.dll");

    remove_current(&root, log);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)
            .map_err(|e| format!("cannot replace {}: {e}", dest.display()))?;
    }
    let report = lsp_payload::extract(lsp.archive, &dest)?;
    log.push(format!(
        "Installed LSP runtime {version}: {} files, {:.1} MiB at {}.",
        report.files,
        report.bytes as f64 / (1024.0 * 1024.0),
        dest.display()
    ));
    if !dsp.is_file() || !ui.is_file() {
        return Err(format!(
            "the LSP runtime at {} is incomplete (missing the DSP or UI DLL)",
            dest.display()
        ));
    }

    ensure_current(&root, &dest, log)?;
    grant_lsp_access(&root, log)?;
    let current_dll = root.join("current").join("lsp-plugins-lv2.dll");
    if !current_dll.is_file() {
        return Err(format!(
            "the LSP current pointer does not resolve to {}",
            current_dll.display()
        ));
    }
    registry::set_state("LspVersion", version).map_err(|e| e.to_string())?;
    registry::set_state("LspDll", &current_dll.to_string_lossy()).map_err(|e| e.to_string())?;
    Ok(())
}

fn ensure_current(root: &Path, dest: &Path, log: &mut Vec<String>) -> Result<(), String> {
    let current = root.join("current");
    let same = match (std::fs::canonicalize(&current), std::fs::canonicalize(dest)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same && current.join("lsp-plugins-lv2.dll").is_file() {
        return Ok(());
    }

    remove_current(root, log);
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let output = Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(&current)
        .arg(dest)
        .output()
        .map_err(|e| format!("cannot run mklink: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cannot create the LSP current junction at {}: {}",
            current.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    log.push(format!("LSP current -> {}.", dest.display()));
    Ok(())
}

fn grant_lsp_access(root: &Path, log: &mut Vec<String>) -> Result<(), String> {
    for sid in ["*S-1-5-19", "*S-1-5-32-545"] {
        let grant = format!("{sid}:(OI)(CI)RX");
        let output = Command::new("icacls.exe")
            .arg(root)
            .arg("/grant")
            .arg(&grant)
            .arg("/T")
            .arg("/Q")
            .output()
            .map_err(|e| format!("cannot run icacls: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let detail = if stderr.is_empty() {
                String::from_utf8_lossy(&output.stdout).trim().to_string()
            } else {
                stderr
            };
            return Err(format!(
                "cannot grant LSP runtime access to {sid}: {detail}"
            ));
        }
    }
    log.push("Granted LOCAL SERVICE and Users read access to the LSP runtime.".to_string());
    Ok(())
}

fn remove_current(root: &Path, log: &mut Vec<String>) {
    let current = root.join("current");
    if std::fs::symlink_metadata(&current).is_err() {
        return;
    }
    match std::fs::remove_dir(&current) {
        Ok(()) => log.push("Removed the LSP current pointer.".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            let output = Command::new("cmd")
                .arg("/C")
                .arg("rmdir")
                .arg(&current)
                .output();
            match output {
                Ok(output) if output.status.success() => {
                    log.push("Removed the LSP current pointer.".to_string())
                }
                Ok(output) => log.push(format!(
                    "warning: cannot remove the LSP current pointer: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )),
                Err(e) => log.push(format!(
                    "warning: cannot remove the LSP current pointer: {e}"
                )),
            }
        }
    }
}

fn remove_lsp_runtime(log: &mut Vec<String>) {
    let Ok(root) = lsp_root() else {
        return;
    };
    remove_current(&root, log);
    match std::fs::remove_dir_all(&root) {
        Ok(()) => log.push(format!("Removed the LSP runtime at {}.", root.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => log.push(format!(
            "warning: cannot remove the LSP runtime at {}: {e}",
            root.display()
        )),
    }
}

/// One pinned LSP runtime archive to install alongside the APO.
#[derive(Clone, Copy)]
pub struct LspRuntime<'a> {
    pub version: &'a str,
    pub archive: &'a [u8],
}

/// Copy `dll` into Program Files, register it, and bind `endpoint`/`slot`.
/// The APO uses the Rust fallback if no LSP runtime is installed.
pub fn install(
    endpoint: &str,
    slot: Slot,
    dll: &[u8],
    restart: bool,
    log: &mut Vec<String>,
) -> Result<(), String> {
    install_with_lsp(endpoint, slot, dll, None, restart, log)
}

/// Install the APO and, when supplied, the pinned LSP runtime. The runtime is
/// versioned under `%ProgramData%\ApoStrip\lsp\<version>` and selected by the
/// `current` junction, so an upgrade never overwrites DLLs loaded by a running
/// controller or audiodg.
pub fn install_with_lsp(
    endpoint: &str,
    slot: Slot,
    dll: &[u8],
    lsp: Option<LspRuntime<'_>>,
    restart: bool,
    log: &mut Vec<String>,
) -> Result<(), String> {
    let dir = install_dir()?;

    // audiodg.exe holds the DLL loaded while a stream is active, so the copy
    // would fail with a sharing violation.
    if restart {
        stop_audio(log);
    }

    let result = (|| -> Result<(), String> {
        if let Some(lsp) = lsp {
            install_lsp_runtime(&lsp, log)?;
        }

        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let target = dir.join("apostrip.dll");
        std::fs::write(&target, dll)
            .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
        log.push(format!("DLL: {}", target.display()));

        registry::write_com_registration(&target).map_err(|e| format!("COM registration: {e}"))?;
        registry::write_apo_metadata().map_err(|e| format!("APO metadata: {e}"))?;
        log.push("Registered COM class and APO metadata.".to_string());

        // Create the file-backed shared block now, while elevated, so the APO
        // and the controller both inherit an ACL that allows LOCAL SERVICE and
        // the interactive user to map it.
        match shared::Mapping::create_or_open() {
            Ok(_) => log.push("Shared settings file ready.".to_string()),
            Err(e) => log.push(format!(
                "warning: cannot prepare the shared settings file: {e}"
            )),
        }

        registry::ensure_backup(endpoint).map_err(|e| format!("backup: {e}"))?;
        let removed = match registry::bind_endpoint(endpoint, slot) {
            Ok(removed) => removed,
            Err(error) => {
                match registry::restore_backup(endpoint) {
                    Ok(_) => log.push("Rolled back the endpoint after a bind failure.".to_string()),
                    Err(rollback) => log.push(format!(
                        "warning: cannot roll back the endpoint after a bind failure: {rollback}"
                    )),
                }
                return Err(format!("bind endpoint: {error}"));
            }
        };
        for slot in removed {
            log.push(format!(
                "Removed a previous ApoStrip binding from the {} slot.",
                slot.as_str().to_uppercase()
            ));
        }
        log.push(format!("Bound the {} slot.", slot.as_str()));

        registry::set_state("InstalledEndpoint", endpoint).map_err(|e| e.to_string())?;
        registry::set_state("InstalledDll", &target.to_string_lossy())
            .map_err(|e| e.to_string())?;
        Ok(())
    })();

    if restart {
        start_audio(log);
    }
    result
}

/// Install on a new endpoint, restoring the previous endpoint first.
pub fn move_to(
    endpoint: &str,
    slot: Slot,
    dll: &[u8],
    restart: bool,
    log: &mut Vec<String>,
) -> Result<(), String> {
    move_to_with_lsp(endpoint, slot, dll, None, restart, log)
}

pub fn move_to_with_lsp(
    endpoint: &str,
    slot: Slot,
    dll: &[u8],
    lsp: Option<LspRuntime<'_>>,
    restart: bool,
    log: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(old) = registry::get_state("InstalledEndpoint") {
        if is_different_endpoint(Some(&old), endpoint) {
            if !registry::endpoint_exists(&old) {
                log.push(format!(
                    "The previous device {old} no longer exists; dropped its backup."
                ));
                registry::forget_backup(&old);
            } else {
                log.push(format!("Restoring the previous endpoint {old}."));
                match registry::restore_backup(&old) {
                    Ok(true) => log.push("Restored the previous endpoint backup.".to_string()),
                    Ok(false) => {
                        registry::remove_our_values(&old)
                            .map_err(|e| format!("remove old values: {e}"))?;
                        log.push(
                            "No backup for the old endpoint; removed our values only.".to_string(),
                        );
                    }
                    Err(e) => return Err(format!("restore old endpoint: {e}")),
                }
            }
        }
    }
    install_with_lsp(endpoint, slot, dll, lsp, restart, log)
}

fn is_different_endpoint(recorded: Option<&str>, target: &str) -> bool {
    recorded.map(|old| old != target).unwrap_or(false)
}

pub fn uninstall(
    endpoint: Option<&str>,
    remove_files: bool,
    restart: bool,
    log: &mut Vec<String>,
) -> Result<(), String> {
    let endpoint = endpoint
        .map(str::to_string)
        .or_else(|| registry::get_state("InstalledEndpoint"));

    if restart {
        stop_audio(log);
    }

    let result = (|| -> Result<(), String> {
        if let Some(endpoint) = endpoint.as_deref() {
            log.push(format!("Endpoint: {endpoint}"));
            if !registry::endpoint_exists(endpoint) {
                log.push("The device no longer exists; dropped its backup.".to_string());
                registry::forget_backup(endpoint);
            } else {
                match registry::restore_backup(endpoint) {
                    Ok(true) => log.push("Restored the endpoint backup.".to_string()),
                    Ok(false) => {
                        registry::remove_our_values(endpoint)
                            .map_err(|e| format!("remove EFX values: {e}"))?;
                        log.push("No backup found; removed our EFX values only.".to_string());
                    }
                    Err(e) => return Err(format!("restore backup: {e}")),
                }
            }
        } else {
            log.push("No installed endpoint recorded; nothing to restore.".to_string());
        }

        registry::delete_com_registration();
        registry::delete_apo_metadata();
        log.push("Removed COM registration and APO metadata.".to_string());

        if remove_files {
            if let Some(program_files) = std::env::var_os("ProgramFiles") {
                let dir = PathBuf::from(program_files).join("ApoStrip");
                match std::fs::remove_dir_all(&dir) {
                    Ok(()) => log.push(format!("Removed {}.", dir.display())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => log.push(format!("warning: cannot remove {}: {e}", dir.display())),
                }
            }
            remove_lsp_runtime(log);
        }

        registry::clear_state();
        Ok(())
    })();

    if restart {
        start_audio(log);
    }
    result
}

fn stop_audio(log: &mut Vec<String>) {
    log.push("Stopping audio services (playback and recording will be interrupted)...".to_string());
    // `net stop` waits for the service to reach STOPPED, unlike `sc stop`,
    // which returns while the stop is still pending.
    run_net("stop", "Audiosrv", log);
    run_net("stop", "AudioEndpointBuilder", log);
}

fn start_audio(log: &mut Vec<String>) {
    log.push("Starting audio services...".to_string());
    run_net("start", "AudioEndpointBuilder", log);
    run_net("start", "Audiosrv", log);
}

fn run_net(verb: &str, service: &str, log: &mut Vec<String>) {
    let mut command = Command::new("net.exe");
    command.args([verb, service]);
    if verb == "stop" {
        command.arg("/y");
    }
    match command.status() {
        Ok(status) if status.success() => log.push(format!("  net {verb} {service}: ok")),
        Ok(status) => log.push(format!(
            "  net {verb} {service}: exit code {}",
            status.code().unwrap_or(-1)
        )),
        Err(e) => log.push(format!("  net {verb} {service}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::is_different_endpoint;

    #[test]
    fn move_only_when_the_endpoint_changes() {
        assert!(!is_different_endpoint(None, "a"));
        assert!(!is_different_endpoint(Some("a"), "a"));
        assert!(is_different_endpoint(Some("a"), "b"));
    }
}
