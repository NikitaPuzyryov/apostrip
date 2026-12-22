//! Pack an LSP LV2 bundle into the compressed archive embedded by the
//! single-file controller.
//!
//! Usage: lsp-pack <bundle-dir> <output-file>

use std::fs;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(dir), Some(output)) = (args.next(), args.next()) else {
        eprintln!("usage: lsp-pack <bundle-dir> <output-file>");
        std::process::exit(2);
    };
    if args.next().is_some() {
        eprintln!("usage: lsp-pack <bundle-dir> <output-file>");
        std::process::exit(2);
    }
    let dir = PathBuf::from(dir);
    let output = PathBuf::from(output);
    let archive = lsp_payload::pack_dir(&dir).unwrap_or_else(|e| {
        eprintln!("lsp-pack: cannot pack {}: {e}", dir.display());
        std::process::exit(1);
    });
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", parent.display()));
    }
    fs::write(&output, archive)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", output.display()));
}
