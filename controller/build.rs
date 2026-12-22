//! Embeds the APO DLL and the pinned LSP runtime when the packaging script
//! sets `APOSTRIP_APO_DLL`, `APOSTRIP_LSP_DIR` and `APOSTRIP_LSP_VERSION`.
//!
//! Plain `cargo build` leaves them as `None`; the controller then falls back to
//! sibling files or asks for the packaged build.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=APOSTRIP_APO_DLL");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_DIR");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_ARCHIVE");
    println!("cargo:rerun-if-env-changed=APOSTRIP_LSP_VERSION");

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let mut generated = String::new();
    generated.push_str(&embed("APO_DLL", "APOSTRIP_APO_DLL", &out));
    generated.push_str(&embed_lsp(&out));
    fs::write(out.join("embedded.rs"), generated).expect("write embedded.rs");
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
