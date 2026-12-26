//! Embeds the APO DLL and the pinned LSP runtime when the packaging script
//! sets `APOSTRIP_APO_DLL`, `APOSTRIP_LSP_DIR` and `APOSTRIP_LSP_VERSION`.
//!
//! Plain `cargo build` leaves them as `None`; the controller then falls back to
//! sibling files or asks for the packaged build.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=APOSTRIP_APO_DLL");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_DIR");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_ARCHIVE");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_VERSION");

    embed_icon();
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let mut generated = String::new();
    generated.push_str(&embed("APO_DLL", "APOSTRIP_APO_DLL", &out));
    generated.push_str(&embed_lsp(&out));
    fs::write(out.join("embedded.rs"), generated).expect("write embedded.rs");
}

/// Embed the application icon as a Win32 resource so Explorer, the taskbar
/// and native LSP windows can use the same logo as the egui window icon.
fn embed_icon() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let assets =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")).join("assets");
    let rc_file = assets.join("apostrip.rc");
    let ico_file = assets.join("apostrip.ico");
    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!("cargo:rerun-if-changed={}", ico_file.display());
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let res = out.join("apostrip-icon.res");
    let rc = find_rc().expect("rc.exe from the Windows SDK is required to embed the app icon");
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(&rc_file)
        .current_dir(&assets)
        .status()
        .unwrap_or_else(|error| panic!("failed to run {}: {error}", rc.display()));
    if !status.success() {
        panic!("rc.exe failed with {status}");
    }
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn find_rc() -> Option<PathBuf> {
    if let Ok(rc) = env::var("RC") {
        let path = PathBuf::from(rc);
        if path.is_file() {
            return Some(path);
        }
    }
    let mut roots = Vec::new();
    if let Ok(root) = env::var("WindowsSdkDir") {
        roots.push(PathBuf::from(root));
    }
    for variable in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(root) = env::var(variable) {
            roots.push(PathBuf::from(root).join("Windows Kits").join("10"));
        }
    }
    for root in roots {
        let Ok(entries) = fs::read_dir(root.join("bin")) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        versions.sort();
        for version in versions.into_iter().rev() {
            let candidate = version.join("x64").join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn embed(name: &str, env_name: &str, out: &Path) -> String {
    match env::var(env_name) {
        Ok(path) => {
            println!("cargo:rerun-if-changed={path}");
            let bytes = fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
            let compressed = lsp_payload::compress_blob(&bytes)
                .unwrap_or_else(|e| panic!("cannot compress {path}: {e}"));
            let dest = out.join(format!("{name}.bin"));
            fs::write(&dest, compressed)
                .unwrap_or_else(|e| panic!("cannot write {}: {e}", dest.display()));
            format!("pub static {name}: Option<&[u8]> = Some(include_bytes!({dest:?}));\n")
        }
        Err(_) => format!("pub static {name}: Option<&[u8]> = None;\n"),
    }
}

fn embed_lsp(out: &Path) -> String {
    let version = env::var("APOSTRIP_LSP_VERSION").unwrap_or_else(|_| "1.2.38".to_string());
    if let Ok(path) = env::var("APOSTRIP_LSP_ARCHIVE") {
        println!("cargo:rerun-if-changed={path}");
        let archive = fs::read(&path).unwrap_or_else(|e| panic!("cannot read {path}: {e}"));
        let dest = out.join("LSP_ARCHIVE.bin");
        fs::write(&dest, archive).expect("write LSP_ARCHIVE.bin");
        return format!(
            "pub static LSP_ARCHIVE: Option<&[u8]> = Some(include_bytes!({dest:?}));\n\
             pub static LSP_VERSION: &str = {version:?};\n"
        );
    }
    let Ok(dir) = env::var("APOSTRIP_LSP_DIR") else {
        return "pub static LSP_ARCHIVE: Option<&[u8]> = None;\n\
                pub static LSP_VERSION: &str = \"\";\n"
            .to_string();
    };
    println!("cargo:rerun-if-changed={dir}");
    let archive = lsp_payload::pack_dir(Path::new(&dir))
        .unwrap_or_else(|e| panic!("cannot pack the LSP runtime at {dir}: {e}"));
    let dest = out.join("LSP_ARCHIVE.bin");
    fs::write(&dest, archive).expect("write LSP_ARCHIVE.bin");
    format!(
        "pub static LSP_ARCHIVE: Option<&[u8]> = Some(include_bytes!({dest:?}));\n\
         pub static LSP_VERSION: &str = {version:?};\n"
    )
}
