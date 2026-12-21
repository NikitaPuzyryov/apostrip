//! Pure DSP for the ApoStrip capture APO: an LSP-style dynamics chain.
//!
//! This crate has no Windows dependencies and no I/O. It is deliberately
//! allocation-free after construction so the APO can call it from the
//! real-time audio thread.
//!
//! ```text
//! input ─ HPF ─ Gate ─ Compressor ─ Limiter ─ output
//! ```
//!
//! The gate, compressor and limiter are Rust ports of Linux Studio Plugins
//! DSP units; see `THIRD_PARTY_NOTICES.md` and the `LGPL-3.0-or-later`
//! headers on the ported modules.

#![forbid(unsafe_code)]

pub mod biquad;
pub mod chain;
pub mod compressor;
pub mod gate;
pub mod hpf;
pub mod limiter;
pub mod math;
pub mod processor;

pub use biquad::{Biquad, SectionCoeffs};
pub use chain::{ChainConfig, ChainMeters, DynamicsChain, TRUE_PEAK_DELAY};
pub use compressor::{Compressor, CompressorConfig};
pub use gate::{Gate, GateConfig};
pub use hpf::{Hpf, HpfConfig, HpfMode};
pub use limiter::{Limiter, LimiterConfig, LimiterMode};
pub use math::{db_to_lin, lin_to_db};
pub use processor::{ms_to_samples, Processor, ProcessorConfig, ProcessorStats, FRAME_MS};

/// The reference frame length in samples at 48 kHz.
pub const REFERENCE_FRAME_LEN: usize = 480;
