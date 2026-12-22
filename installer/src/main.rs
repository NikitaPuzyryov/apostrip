//! Command-line installer for the ApoStrip capture APO.
//!
//! Mutating commands self-elevate through `ShellExecuteW(..., "runas", ...)`.
//! `list` and `status` are read-only and work unelevated.
//!
//! This installer is intended for a disposable test VM; see `docs/DESIGN.md`.

use std::io::{self, Write};
use std::path::PathBuf;

use apostrip_installer::{endpoints, engine, registry, win};

const USAGE: &str = "\
ApoStrip capture APO installer

Usage:
  apostrip-installer list
  apostrip-installer status
  apostrip-installer install [--dll <path>] [--endpoint <id>] [--slot efx|sfx|mfx] [--lsp-dir <dir>] [--lsp-version <v>] [--no-restart]
  apostrip-installer uninstall [--endpoint <id>] [--keep-files] [--no-restart]
  apostrip-installer restore-backup --endpoint <id>

The APO must only be installed in a disposable test VM. Run from an elevated
prompt or let the tool relaunch itself. `install` reuses the recorded endpoint
when one exists, uses `apostrip.dll` next to the installer, and prompts only
when it cannot choose an endpoint. Pass `--lsp-dir` to install a pinned LSP
runtime from a bundle directory; the packaged controller embeds it.
";

#[derive(Default, Clone)]
struct Args {
    dll: Option<PathBuf>,
    endpoint: Option<String>,
    slot: registry::Slot,
    no_restart: bool,
    keep_files: bool,
    lsp_dir: Option<PathBuf>,
    lsp_version: String,
    /// Hidden marker set on the elevated child. It allows the child to show a
    /// message box instead of closing its console with the error lost.
    elevated_child: bool,
}

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = argv.first().map(String::as_str) else {
        print!("{USAGE}");
        return 2;
    };

    let parsed = match parse_args(&argv[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };

    match command {
        "list" => cmd_list(),
        "status" => cmd_status(),
        "install" => {
            let parsed = match prepare_install(parsed) {
                Ok(args) => args,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            if let Some(code) = elevate_if_needed("install", &parsed) {
                return code;
            }
            cmd_install(parsed)
        }
        "uninstall" => {
            let parsed = prepare_uninstall(parsed);
            if let Some(code) = elevate_if_needed("uninstall", &parsed) {
                return code;
            }
            cmd_uninstall(parsed)
        }
        "restore-backup" => {
            let parsed = match prepare_restore(parsed) {
                Ok(args) => args,
                Err(e) => {
                    eprintln!("error: {e}");
                    return 2;
                }
            };
            if let Some(code) = elevate_if_needed("restore-backup", &parsed) {
                return code;
            }
            cmd_restore(parsed)
        }
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            0
        }
        other => {
            eprintln!("error: unknown command `{other}`\n\n{USAGE}");
            2
        }
    }
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        lsp_version: "1.2.38".to_string(),
        ..Default::default()
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dll" => {
                i += 1;
                out.dll = Some(PathBuf::from(
                    args.get(i).ok_or("--dll needs a path")?.clone(),
                ));
            }
            "--lsp-dir" => {
                i += 1;
                out.lsp_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--lsp-dir needs a directory")?.clone(),
                ));
            }
            "--lsp-version" => {
                i += 1;
                out.lsp_version = args.get(i).ok_or("--lsp-version needs a version")?.clone();
            }
            "--endpoint" => {
                i += 1;
                out.endpoint = Some(args.get(i).ok_or("--endpoint needs an id")?.clone());
            }
            "--slot" => {
                i += 1;
                let value = args.get(i).ok_or("--slot needs efx, sfx, or mfx")?;
                out.slot = registry::Slot::parse(value).ok_or("--slot must be efx, sfx, or mfx")?;
            }
            "--no-restart" => out.no_restart = true,
            "--keep-files" => out.keep_files = true,
            "--elevated-child" => out.elevated_child = true,
            other => return Err(format!("unknown option `{other}`")),
        }
        i += 1;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Read-only commands
// ---------------------------------------------------------------------------

fn cmd_list() -> i32 {
    match endpoints::list_capture_endpoints() {
        Ok(list) if list.is_empty() => {
            println!("No capture endpoints found.");
            0
        }
        Ok(list) => {
            for endpoint in list {
                println!(
                    "{:<12} {}\n             {}",
                    endpoint.state_text(),
                    endpoint.label,
                    endpoint.id
                );
            }
            0
        }
        Err(e) => {
            eprintln!("error: cannot enumerate capture endpoints: {e}");
            1
        }
    }
}

fn cmd_status() -> i32 {
    let status = engine::status();
    println!("ApoStrip status");
    println!("  CLSID:            {}", registry::clsid_plain());
    println!(
        "  COM registration: {}",
        if status.com_registered {
            "present"
        } else {
            "absent"
        }
    );
    if let Some(dll) = &status.installed_dll {
        println!(
            "  Installed DLL:    {} ({})",
            dll.display(),
            if status.dll_exists {
                "present"
            } else {
                "missing"
            }
        );
    }
    println!(
        "  APO metadata:     {}",
        if status.metadata_present {
            "present"
        } else {
            "absent"
        }
    );
    match &status.lsp_version {
        Some(version) => println!(
            "  LSP runtime:      {version} ({})",
            if status.lsp_exists {
                "present"
            } else {
                "missing or not installed"
            }
        ),
        None => println!("  LSP runtime:      not installed (APO falls back to Rust)"),
    }
    match &status.endpoint {
        Some(endpoint) => {
            println!("  Installed endpoint: {endpoint}");
            if !status.endpoint_present {
                println!("  Device:             gone (Windows re-enumerated it under a new id?)");
                println!("  Pick the device with `list`, then `install --endpoint <id>`.");
            }
            for slot in [
                registry::Slot::Sfx,
                registry::Slot::Mfx,
                registry::Slot::Efx,
            ] {
                println!(
                    "  {} binding:      {}",
                    slot.as_str().to_uppercase(),
                    if status.bound_slots.contains(&slot) {
                        "bound"
                    } else {
                        "not bound"
                    }
                );
            }
        }
        None => println!("  Installed endpoint: none recorded"),
    }
    0
}

// ---------------------------------------------------------------------------
// Mutating commands
// ---------------------------------------------------------------------------

fn cmd_install(args: Args) -> i32 {
    match install(args.clone()) {
        Ok(()) => {
            println!("Install complete.");
            0
        }
        Err(e) => {
            if args.elevated_child {
                win::error_box("ApoStrip installer", &format!("Install failed:\n\n{e}"));
            }
            eprintln!("error: {e}");
            1
        }
    }
}

fn install(args: Args) -> Result<(), String> {
    let source = args
        .dll
        .or_else(default_dll)
        .ok_or("no DLL found; pass --dll or build target\\release\\apostrip.dll")?;
    let dll =
        std::fs::read(&source).map_err(|e| format!("cannot read {}: {e}", source.display()))?;
    let endpoint = args
        .endpoint
        .as_deref()
        .ok_or("no endpoint chosen")?
        .to_string();

    let runtime = match &args.lsp_dir {
        Some(dir) => {
            let archive = lsp_payload::pack_dir(dir)
                .map_err(|e| format!("cannot pack {}: {e}", dir.display()))?;
            Some((args.lsp_version.clone(), archive))
        }
        None => None,
    };

    let mut log = Vec::new();
    let lsp = runtime
        .as_ref()
        .map(|(version, archive)| engine::LspRuntime { version, archive });
    let result =
        engine::install_with_lsp(&endpoint, args.slot, &dll, lsp, !args.no_restart, &mut log);
    for line in &log {
        println!("{line}");
    }
    result
}

fn cmd_uninstall(args: Args) -> i32 {
    match uninstall(args.clone()) {
        Ok(()) => {
            println!("Uninstall complete.");
            0
        }
        Err(e) => {
            if args.elevated_child {
                win::error_box("ApoStrip installer", &format!("Uninstall failed:\n\n{e}"));
            }
            eprintln!("error: {e}");
            1
        }
    }
}

fn uninstall(args: Args) -> Result<(), String> {
    let mut log = Vec::new();
    let result = engine::uninstall(
        args.endpoint.as_deref(),
        !args.keep_files,
        !args.no_restart,
        &mut log,
    );
    for line in &log {
        println!("{line}");
    }
    result
}

fn cmd_restore(args: Args) -> i32 {
    let Some(endpoint) = args.endpoint else {
        eprintln!("error: restore-backup needs --endpoint <id>");
        return 2;
    };
    match registry::restore_backup(&endpoint) {
        Ok(true) => {
            println!("Restored {endpoint}.");
            0
        }
        Ok(false) => {
            eprintln!("error: no backup found for {endpoint}");
            1
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn default_dll() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("apostrip.dll"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for sub in ["target\\release", "target\\debug"] {
            candidates.push(cwd.join(sub).join("apostrip.dll"));
        }
    }
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        candidates.push(
            PathBuf::from(program_files)
                .join("ApoStrip")
                .join("apostrip.dll"),
        );
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn recorded_or_single_active_endpoint() -> Option<String> {
    let list = endpoints::list_capture_endpoints().ok()?;
    if let Some(recorded) = registry::get_state("InstalledEndpoint") {
        if list
            .iter()
            .any(|endpoint| endpoint.id == recorded && endpoint.is_active())
        {
            return Some(recorded);
        }
    }
    let active: Vec<_> = list
        .into_iter()
        .filter(|endpoint| endpoint.is_active())
        .collect();
    if active.len() == 1 {
        Some(active[0].id.clone())
    } else {
        None
    }
}

fn prepare_install(mut args: Args) -> Result<Args, String> {
    let source = args
        .dll
        .take()
        .or_else(default_dll)
        .ok_or("no DLL found; build target\\release\\apostrip.dll or pass --dll")?;
    args.dll = Some(
        std::fs::canonicalize(&source)
            .map_err(|e| format!("cannot read {}: {e}", source.display()))?,
    );

    if let Some(dir) = args.lsp_dir.take() {
        args.lsp_dir = Some(
            std::fs::canonicalize(&dir)
                .map_err(|e| format!("cannot read {}: {e}", dir.display()))?,
        );
    }

    if args.endpoint.is_none() {
        args.endpoint = Some(match recorded_or_single_active_endpoint() {
            Some(endpoint) => endpoint,
            None => choose_endpoint()?,
        });
    }
    Ok(args)
}

fn prepare_uninstall(mut args: Args) -> Args {
    if args.endpoint.is_none() {
        args.endpoint = registry::get_state("InstalledEndpoint");
    }
    args
}

fn prepare_restore(args: Args) -> Result<Args, String> {
    if args.endpoint.is_none() {
        return Err("restore-backup needs --endpoint <id>".to_string());
    }
    Ok(args)
}

fn choose_endpoint() -> Result<String, String> {
    let list = endpoints::list_capture_endpoints().map_err(|e| e.to_string())?;
    if list.is_empty() {
        return Err("no capture endpoints found".to_string());
    }
    for (index, endpoint) in list.iter().enumerate() {
        println!(
            "  [{}] {:<10} {}  {}",
            index,
            endpoint.state_text(),
            endpoint.label,
            endpoint.id
        );
    }
    print!("Choose an endpoint number: ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let index: usize = line
        .trim()
        .parse()
        .map_err(|_| "invalid endpoint number".to_string())?;
    list.get(index)
        .map(|endpoint| endpoint.id.clone())
        .ok_or_else(|| "endpoint number out of range".to_string())
}

fn elevate_if_needed(command: &str, args: &Args) -> Option<i32> {
    if win::is_elevated() {
        return None;
    }

    println!("Administrator rights are required; requesting elevation...");
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("error: cannot locate the installer: {e}");
            return Some(1);
        }
    };
    let parameters = child_parameters(command, args);
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| ".".to_string());

    match win::shell_execute_runas(&exe.to_string_lossy(), &parameters, &cwd) {
        Ok(0) => {
            println!("Elevated installer completed successfully.");
            Some(0)
        }
        Ok(code) => {
            eprintln!("Elevated installer failed with exit code {code}.");
            Some(code as i32)
        }
        Err(err) => {
            eprintln!("error: elevation failed (Win32 error {err})");
            Some(1)
        }
    }
}

fn child_parameters(command: &str, args: &Args) -> String {
    fn push(parts: &mut Vec<String>, name: &str, value: &str) {
        parts.push(name.to_string());
        parts.push(quote_arg(value));
    }

    let mut parts = vec![command.to_string()];
    if let Some(dll) = &args.dll {
        push(&mut parts, "--dll", &dll.to_string_lossy());
    }
    if let Some(endpoint) = &args.endpoint {
        push(&mut parts, "--endpoint", endpoint);
    }
    if command == "install" {
        push(&mut parts, "--slot", args.slot.as_str());
        if let Some(dir) = &args.lsp_dir {
            push(&mut parts, "--lsp-dir", &dir.to_string_lossy());
            push(&mut parts, "--lsp-version", &args.lsp_version);
        }
    }
    if command == "uninstall" && args.keep_files {
        parts.push("--keep-files".to_string());
    }
    if args.no_restart {
        parts.push("--no-restart".to_string());
    }
    parts.push("--elevated-child".to_string());
    parts.join(" ")
}

/// Minimal Windows command-line quoting for the `runas` relaunch.
fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                out.push(ch);
            }
            '"' => {
                for _ in 0..=backslashes {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}
