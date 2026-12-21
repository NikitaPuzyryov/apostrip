//! Minimal in-process LV2 host for the LSP plugins used by ApoStrip.
//!
//! Windows-only: the APO and the controller both load the MinGW-built LSP
//! LV2 DLLs with `LoadLibraryExW` and drive them through the C ABI.

#![cfg(windows)]
// LV2 libraries are single-threaded; Arc is only for shared ownership within one thread.
#![allow(clippy::arc_with_non_send_sync)]

pub mod dsp;
pub mod lv2;
pub mod ui;
pub mod urid;

pub use dsp::{Chain, Plugin};
pub use ui::{UiInstance, UiLibrary};
pub use urid::UridMap;

/// Errors surfaced by the host.  The numeric code is logged by the APO.
#[derive(Debug)]
pub struct HostError {
    pub what: &'static str,
    pub code: u32,
    pub detail: String,
}

impl HostError {
    pub fn new(what: &'static str, detail: impl Into<String>) -> Self {
        Self {
            what,
            code: 0,
            detail: detail.into(),
        }
    }

    pub fn win(what: &'static str, error: windows::core::Error) -> Self {
        Self {
            what,
            code: error.code().0 as u32,
            detail: error.message(),
        }
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code == 0 {
            write!(f, "{}: {}", self.what, self.detail)
        } else {
            write!(f, "{}: {} (0x{:08x})", self.what, self.detail, self.code)
        }
    }
}

impl std::error::Error for HostError {}
