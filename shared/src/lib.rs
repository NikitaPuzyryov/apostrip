//! Shared-memory settings and meters between the APO and the controller.
//!
//! The block is a memory-mapped file under `%ProgramData%\ApoStrip` so it can
//! cross the `audiodg.exe` session boundary. A named `Global\` mapping would
//! require `SeCreateGlobalPrivilege`, which the restricted `audiodg` token does
//! not carry; a file-backed mapping needs no privilege and is still shared
//! memory. Every scalar is an atomic; grouped settings use a single-writer
//! seqlock. The APO reads, the controller writes.
//!
//! Nothing in this crate allocates in [`SharedBlock::read_settings`] or
//! [`SharedBlock::write_settings`].

#![allow(non_snake_case)]

use core::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::ptr;

/// "APOS" in little-endian byte order.
pub const MAGIC: u32 = 0x534F_5041;
/// Block ABI version: bump on any `SharedBlock`/`SettingsBlock` layout change.
/// A mismatched header is detected by [`SharedBlock::is_valid`] and reinitialised.
pub const VERSION: u32 = 2;
pub const SHARED_FILE_NAME: &str = "shared_v2.bin";
pub const MAPPING_SIZE: usize = 1 << 20;
/// Interleaved pre-DSP input samples kept for the controller's shadow chain.
/// At 48 kHz this is about 2.7 s of mono audio.
pub const AUDIO_RING_SAMPLES: usize = 1 << 17;
/// Four LSP stages, each with all control ports up to the pinned LSP build's
/// highest port index (68 in 1.2.38). Slot values are indexed by LV2 port
/// index, so the controller, APO and native UIs agree on the layout.
pub const LSP_STAGES: usize = 4;
pub const LSP_PORT_SLOTS: usize = 80;
pub const LSP_SNAPSHOT_VALUES: usize = LSP_STAGES * LSP_PORT_SLOTS;
pub const APO_CLSID_STR: &str = "6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47";

pub use apostrip_settings::{Meters, Settings};

#[repr(C)]
pub struct SettingsBlock {
    enabled: AtomicU32,
    hpf_enabled: AtomicU32,
    hpf_freq_hz: AtomicU32,
    hpf_slope: AtomicU32,
    hpf_mode: AtomicU32,
    gate_enabled: AtomicU32,
    gate_threshold_db: AtomicU32,
    gate_zone_db: AtomicU32,
    gate_attack_ms: AtomicU32,
    gate_hold_ms: AtomicU32,
    gate_release_ms: AtomicU32,
    gate_reduction_db: AtomicU32,
    gate_makeup_db: AtomicU32,
    gate_lookahead_ms: AtomicU32,
    comp_enabled: AtomicU32,
    comp_threshold_db: AtomicU32,
    comp_ratio: AtomicU32,
    comp_knee_db: AtomicU32,
    comp_attack_ms: AtomicU32,
    comp_hold_ms: AtomicU32,
    comp_release_ms: AtomicU32,
    comp_makeup_db: AtomicU32,
    comp_lookahead_ms: AtomicU32,
    lim_enabled: AtomicU32,
    lim_threshold_db: AtomicU32,
    lim_lookahead_ms: AtomicU32,
    lim_attack_ms: AtomicU32,
    lim_release_ms: AtomicU32,
    lim_knee_db: AtomicU32,
    lim_knee_smooth_db: AtomicU32,
    lim_linking: AtomicU32,
    lim_mode: AtomicU32,
    lim_alr: AtomicU32,
    lim_alr_attack_ms: AtomicU32,
    lim_alr_release_ms: AtomicU32,
}

impl SettingsBlock {
    fn store(&self, s: &Settings) {
        let r = Ordering::Relaxed;
        self.enabled.store(s.enabled as u32, r);
        self.hpf_enabled.store(s.hpf_enabled as u32, r);
        self.hpf_freq_hz.store(s.hpf_freq_hz.to_bits(), r);
        self.hpf_slope.store(s.hpf_slope, r);
        self.hpf_mode.store(s.hpf_mode, r);
        self.gate_enabled.store(s.gate_enabled as u32, r);
        self.gate_threshold_db
            .store(s.gate_threshold_db.to_bits(), r);
        self.gate_zone_db.store(s.gate_zone_db.to_bits(), r);
        self.gate_attack_ms.store(s.gate_attack_ms.to_bits(), r);
        self.gate_hold_ms.store(s.gate_hold_ms.to_bits(), r);
        self.gate_release_ms.store(s.gate_release_ms.to_bits(), r);
        self.gate_reduction_db
            .store(s.gate_reduction_db.to_bits(), r);
        self.gate_makeup_db.store(s.gate_makeup_db.to_bits(), r);
        self.gate_lookahead_ms
            .store(s.gate_lookahead_ms.to_bits(), r);
        self.comp_enabled.store(s.comp_enabled as u32, r);
        self.comp_threshold_db
            .store(s.comp_threshold_db.to_bits(), r);
        self.comp_ratio.store(s.comp_ratio.to_bits(), r);
        self.comp_knee_db.store(s.comp_knee_db.to_bits(), r);
        self.comp_attack_ms.store(s.comp_attack_ms.to_bits(), r);
        self.comp_hold_ms.store(s.comp_hold_ms.to_bits(), r);
        self.comp_release_ms.store(s.comp_release_ms.to_bits(), r);
        self.comp_makeup_db.store(s.comp_makeup_db.to_bits(), r);
        self.comp_lookahead_ms
            .store(s.comp_lookahead_ms.to_bits(), r);
        self.lim_enabled.store(s.lim_enabled as u32, r);
        self.lim_threshold_db.store(s.lim_threshold_db.to_bits(), r);
        self.lim_lookahead_ms.store(s.lim_lookahead_ms.to_bits(), r);
        self.lim_attack_ms.store(s.lim_attack_ms.to_bits(), r);
        self.lim_release_ms.store(s.lim_release_ms.to_bits(), r);
        self.lim_knee_db.store(s.lim_knee_db.to_bits(), r);
        self.lim_knee_smooth_db
            .store(s.lim_knee_smooth_db.to_bits(), r);
        self.lim_linking.store(s.lim_linking.to_bits(), r);
        self.lim_mode.store(s.lim_mode, r);
        self.lim_alr.store(s.lim_alr as u32, r);
        self.lim_alr_attack_ms
            .store(s.lim_alr_attack_ms.to_bits(), r);
        self.lim_alr_release_ms
            .store(s.lim_alr_release_ms.to_bits(), r);
    }

    fn load(&self) -> Settings {
        let r = Ordering::Relaxed;
        Settings {
            enabled: self.enabled.load(r) != 0,
            hpf_enabled: self.hpf_enabled.load(r) != 0,
            hpf_freq_hz: f32::from_bits(self.hpf_freq_hz.load(r)),
            hpf_slope: self.hpf_slope.load(r),
            hpf_mode: self.hpf_mode.load(r),
            gate_enabled: self.gate_enabled.load(r) != 0,
            gate_threshold_db: f32::from_bits(self.gate_threshold_db.load(r)),
            gate_zone_db: f32::from_bits(self.gate_zone_db.load(r)),
            gate_attack_ms: f32::from_bits(self.gate_attack_ms.load(r)),
            gate_hold_ms: f32::from_bits(self.gate_hold_ms.load(r)),
            gate_release_ms: f32::from_bits(self.gate_release_ms.load(r)),
            gate_reduction_db: f32::from_bits(self.gate_reduction_db.load(r)),
            gate_makeup_db: f32::from_bits(self.gate_makeup_db.load(r)),
            gate_lookahead_ms: f32::from_bits(self.gate_lookahead_ms.load(r)),
            comp_enabled: self.comp_enabled.load(r) != 0,
            comp_threshold_db: f32::from_bits(self.comp_threshold_db.load(r)),
            comp_ratio: f32::from_bits(self.comp_ratio.load(r)),
            comp_knee_db: f32::from_bits(self.comp_knee_db.load(r)),
            comp_attack_ms: f32::from_bits(self.comp_attack_ms.load(r)),
            comp_hold_ms: f32::from_bits(self.comp_hold_ms.load(r)),
            comp_release_ms: f32::from_bits(self.comp_release_ms.load(r)),
            comp_makeup_db: f32::from_bits(self.comp_makeup_db.load(r)),
            comp_lookahead_ms: f32::from_bits(self.comp_lookahead_ms.load(r)),
            lim_enabled: self.lim_enabled.load(r) != 0,
            lim_threshold_db: f32::from_bits(self.lim_threshold_db.load(r)),
            lim_lookahead_ms: f32::from_bits(self.lim_lookahead_ms.load(r)),
            lim_attack_ms: f32::from_bits(self.lim_attack_ms.load(r)),
            lim_release_ms: f32::from_bits(self.lim_release_ms.load(r)),
            lim_knee_db: f32::from_bits(self.lim_knee_db.load(r)),
            lim_knee_smooth_db: f32::from_bits(self.lim_knee_smooth_db.load(r)),
            lim_linking: f32::from_bits(self.lim_linking.load(r)),
            lim_mode: self.lim_mode.load(r),
            lim_alr: self.lim_alr.load(r) != 0,
            lim_alr_attack_ms: f32::from_bits(self.lim_alr_attack_ms.load(r)),
            lim_alr_release_ms: f32::from_bits(self.lim_alr_release_ms.load(r)),
        }
    }
}

/// The mapping contents. Must stay `#[repr(C)]`; the version field guards
/// layout changes.
#[repr(C)]
pub struct SharedBlock {
    pub magic: AtomicU32,
    pub version: AtomicU32,
    pub size: AtomicU32,
    /// Incremented once per `APOProcess` call. The controller uses this to
    /// distinguish "APO absent" from "APO present but idle".
    pub heartbeat: AtomicU64,
    pub sample_rate: AtomicU32,
    pub channels: AtomicU32,
    pub flags: AtomicU32,
    /// Single-writer seqlock for `settings`.
    pub settings_seq: AtomicU32,
    pub settings: SettingsBlock,
    /// Single-writer seqlock for the meter snapshot.
    pub meters_seq: AtomicU32,
    pub in_peak_l_bits: AtomicU32,
    pub in_peak_r_bits: AtomicU32,
    pub out_peak_l_bits: AtomicU32,
    pub out_peak_r_bits: AtomicU32,
    pub in_rms_l_bits: AtomicU32,
    pub in_rms_r_bits: AtomicU32,
    pub out_rms_l_bits: AtomicU32,
    pub out_rms_r_bits: AtomicU32,
    pub gate_gr_bits: AtomicU32,
    pub comp_gr_bits: AtomicU32,
    pub lim_gr_bits: AtomicU32,
    pub gate_open_bits: AtomicU32,
    pub comp_active_bits: AtomicU32,
    pub lim_active_bits: AtomicU32,
    pub dropped_blocks: AtomicU64,
    pub last_error: AtomicU32,
    /// Incremented on every `write_settings`. Lets a reader tell its own write
    /// from a write made by another frontend (the LSP UI host).
    pub settings_generation: AtomicU64,
    /// Seqlock and generation for the full LSP control-port snapshot.
    pub lsp_seq: AtomicU32,
    pub lsp_generation: AtomicU64,
    /// Channel count the snapshot's raw port indices were written for.
    pub lsp_channels: AtomicU32,
    lsp_ports: [AtomicU32; LSP_SNAPSHOT_VALUES],
    /// Single-writer/single-reader ring of pre-DSP input samples. Indices are
    /// in samples, not frames; the format is interleaved by `channels`.
    pub input_write: AtomicU64,
    pub input_read: AtomicU64,
    input_samples: [AtomicU32; AUDIO_RING_SAMPLES],
}

const _: () = assert!(core::mem::size_of::<SharedBlock>() <= MAPPING_SIZE);

impl Default for SharedBlock {
    fn default() -> Self {
        // SAFETY: every field is an integer atomic, whose all-zero bit pattern
        // is a valid value.
        unsafe { core::mem::zeroed() }
    }
}

impl SharedBlock {
    /// Stamp the header. Called once by the creator after mapping.
    pub fn init(&self) {
        // The mapping may be reused from an older file; start the audio ring
        // empty rather than replaying stale samples.
        self.input_write.store(0, Ordering::Relaxed);
        self.input_read.store(0, Ordering::Relaxed);
        self.settings_generation.store(0, Ordering::Relaxed);
        // A valid block never has an odd sequence; reset a stale writer marker
        // left by a crashed previous process.
        self.settings_seq.store(0, Ordering::Relaxed);
        self.lsp_generation.store(0, Ordering::Relaxed);
        self.lsp_channels.store(0, Ordering::Relaxed);
        self.lsp_seq.store(0, Ordering::Relaxed);
        self.magic.store(MAGIC, Ordering::Release);
        self.version.store(VERSION, Ordering::Release);
        self.size
            .store(core::mem::size_of::<Self>() as u32, Ordering::Release);
        self.write_settings(&Settings::default());
    }

    /// Generation of the current settings snapshot. A writer bumps it after
    /// publishing; readers compare it with their last seen value.
    pub fn settings_generation(&self) -> u64 {
        self.settings_generation.load(Ordering::Acquire)
    }

    /// Generation of the full LSP control-port snapshot. Zero means no
    /// snapshot has been published yet.
    pub fn lsp_generation(&self) -> u64 {
        self.lsp_generation.load(Ordering::Acquire)
    }

    /// Channel count of the current snapshot layout; zero before the first write.
    pub fn lsp_channels(&self) -> u32 {
        self.lsp_channels.load(Ordering::Acquire)
    }

    /// Publish the full four-plugin control-port snapshot. Values are indexed
    /// as `stage * LSP_PORT_SLOTS + port_index`; unused slots may be zero.
    /// `channels` records which mono/stereo port layout the indices follow.
    /// Returns `false` for a wrong-sized slice.
    pub fn write_lsp_ports(&self, values: &[f32], channels: u32) -> bool {
        if values.len() != LSP_SNAPSHOT_VALUES {
            return false;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let seq = loop {
            let current = self.lsp_seq.load(Ordering::Acquire);
            if current & 1 == 0 {
                match self.lsp_seq.compare_exchange(
                    current,
                    current.wrapping_add(1),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break current,
                    Err(_) => continue,
                }
            }
            if std::time::Instant::now() >= deadline {
                self.lsp_seq.store(0, Ordering::Release);
                continue;
            }
            std::thread::yield_now();
        };
        fence(Ordering::Release);
        for (slot, value) in self.lsp_ports.iter().zip(values.iter()) {
            slot.store(
                if value.is_finite() {
                    value.to_bits()
                } else {
                    0
                },
                Ordering::Relaxed,
            );
        }
        self.lsp_channels.store(channels, Ordering::Relaxed);
        self.lsp_seq.store(seq.wrapping_add(2), Ordering::Release);
        self.lsp_generation.fetch_add(1, Ordering::Release);
        true
    }

    /// Read a consistent full LSP control-port snapshot only if it was written
    /// for `channels`' port layout.
    pub fn read_lsp_ports(&self, out: &mut [f32], channels: u32) -> bool {
        if out.len() < LSP_SNAPSHOT_VALUES {
            return false;
        }
        for _ in 0..4 {
            let before = self.lsp_seq.load(Ordering::Acquire);
            if before & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            if self.lsp_channels.load(Ordering::Relaxed) != channels {
                return false;
            }
            for (slot, value) in self.lsp_ports.iter().zip(out.iter_mut()) {
                *value = f32::from_bits(slot.load(Ordering::Relaxed));
            }
            fence(Ordering::Acquire);
            if self.lsp_seq.load(Ordering::Acquire) == before {
                return true;
            }
        }
        false
    }

    /// True when the block was initialized by a compatible version.
    pub fn is_valid(&self) -> bool {
        self.magic.load(Ordering::Acquire) == MAGIC
            && self.version.load(Ordering::Acquire) == VERSION
            && self.size.load(Ordering::Acquire) as usize == core::mem::size_of::<Self>()
    }

    pub fn heartbeat(&self) -> u64 {
        self.heartbeat.load(Ordering::Relaxed)
    }

    pub fn bump_heartbeat(&self) {
        self.heartbeat.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_format(&self, sample_rate: u32, channels: u32) {
        self.sample_rate.store(sample_rate, Ordering::Relaxed);
        self.channels.store(channels, Ordering::Relaxed);
    }

    pub fn format(&self) -> (u32, u32) {
        (
            self.sample_rate.load(Ordering::Relaxed),
            self.channels.load(Ordering::Relaxed),
        )
    }

    pub fn store_meters(&self, meters: Meters) {
        let r = Ordering::Relaxed;
        // The APO is the only writer; the controller reads a consistent
        // snapshot even though it polls faster than the block rate.
        let seq = self.meters_seq.load(r);
        let odd = seq.wrapping_add(1) | 1;
        self.meters_seq.store(odd, Ordering::Release);
        fence(Ordering::Release);
        self.in_peak_l_bits.store(meters.in_peak_l_db.to_bits(), r);
        self.in_peak_r_bits.store(meters.in_peak_r_db.to_bits(), r);
        self.out_peak_l_bits
            .store(meters.out_peak_l_db.to_bits(), r);
        self.out_peak_r_bits
            .store(meters.out_peak_r_db.to_bits(), r);
        self.in_rms_l_bits.store(meters.in_rms_l_db.to_bits(), r);
        self.in_rms_r_bits.store(meters.in_rms_r_db.to_bits(), r);
        self.out_rms_l_bits.store(meters.out_rms_l_db.to_bits(), r);
        self.out_rms_r_bits.store(meters.out_rms_r_db.to_bits(), r);
        self.gate_gr_bits.store(meters.gate_gr_db.to_bits(), r);
        self.comp_gr_bits.store(meters.comp_gr_db.to_bits(), r);
        self.lim_gr_bits.store(meters.lim_gr_db.to_bits(), r);
        self.gate_open_bits.store(meters.gate_open as u32, r);
        self.comp_active_bits.store(meters.comp_active as u32, r);
        self.lim_active_bits.store(meters.lim_active as u32, r);
        fence(Ordering::Release);
        self.meters_seq
            .store(odd.wrapping_add(1), Ordering::Release);
    }

    /// Read a consistent meter snapshot. Returns `None` if the writer was
    /// active for all bounded retries; the caller keeps its previous snapshot.
    pub fn meters(&self) -> Option<Meters> {
        let r = Ordering::Relaxed;
        for _ in 0..4 {
            let before = self.meters_seq.load(Ordering::Acquire);
            if before & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let meters = Meters {
                in_peak_l_db: f32::from_bits(self.in_peak_l_bits.load(r)),
                in_peak_r_db: f32::from_bits(self.in_peak_r_bits.load(r)),
                out_peak_l_db: f32::from_bits(self.out_peak_l_bits.load(r)),
                out_peak_r_db: f32::from_bits(self.out_peak_r_bits.load(r)),
                in_rms_l_db: f32::from_bits(self.in_rms_l_bits.load(r)),
                in_rms_r_db: f32::from_bits(self.in_rms_r_bits.load(r)),
                out_rms_l_db: f32::from_bits(self.out_rms_l_bits.load(r)),
                out_rms_r_db: f32::from_bits(self.out_rms_r_bits.load(r)),
                gate_gr_db: f32::from_bits(self.gate_gr_bits.load(r)),
                comp_gr_db: f32::from_bits(self.comp_gr_bits.load(r)),
                lim_gr_db: f32::from_bits(self.lim_gr_bits.load(r)),
                gate_open: self.gate_open_bits.load(r) != 0,
                comp_active: self.comp_active_bits.load(r) != 0,
                lim_active: self.lim_active_bits.load(r) != 0,
            };
            fence(Ordering::Acquire);
            if self.meters_seq.load(Ordering::Acquire) == before {
                return Some(meters);
            }
        }
        None
    }

    pub fn set_last_error(&self, code: u32) {
        self.last_error.store(code, Ordering::Relaxed);
    }

    pub fn last_error(&self) -> u32 {
        self.last_error.load(Ordering::Relaxed)
    }

    /// Publish a complete settings snapshot. Only one writer may be active;
    /// the odd sequence value doubles as a cross-process writer lock so the
    /// controller and the LSP UI host cannot interleave their stores.
    pub fn write_settings(&self, settings: &Settings) {
        let settings = settings.sanitized();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let seq = loop {
            let current = self.settings_seq.load(Ordering::Acquire);
            if current & 1 == 0 {
                match self.settings_seq.compare_exchange(
                    current,
                    current.wrapping_add(1),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break current,
                    Err(_) => continue,
                }
            }
            // Another frontend is publishing; let it finish instead of
            // corrupting the snapshot. The critical section is a few dozen
            // atomic stores.
            if std::time::Instant::now() >= deadline {
                // The writer died while holding the sequence (a reader would
                // otherwise spin forever too). Recover the block.
                self.settings_seq.store(0, Ordering::Release);
                continue;
            }
            std::thread::yield_now();
        };
        fence(Ordering::Release);
        self.settings.store(&settings);
        self.settings_seq
            .store(seq.wrapping_add(2), Ordering::Release);
        self.settings_generation.fetch_add(1, Ordering::Release);
    }

    /// Read a consistent settings snapshot. Returns `false` if the writer was
    /// active for all bounded retries; the caller keeps its previous settings.
    pub fn read_settings(&self, out: &mut Settings) -> bool {
        for _ in 0..4 {
            let before = self.settings_seq.load(Ordering::Acquire);
            if before & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let snapshot = self.settings.load();
            fence(Ordering::Acquire);
            let after = self.settings_seq.load(Ordering::Acquire);
            if before == after {
                *out = snapshot;
                return true;
            }
        }
        false
    }

    // -----------------------------------------------------------------
    // Pre-DSP input ring
    // -----------------------------------------------------------------

    /// Append interleaved input samples. The audio thread is the only writer.
    /// If the reader is behind by the whole ring, the new block is dropped;
    /// overwriting unread samples would let a slow reader see a mix of old and
    /// new audio. Meters and graphs tolerate dropped blocks.
    pub fn publish_input(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let capacity = AUDIO_RING_SAMPLES;
        let samples = if samples.len() > capacity {
            &samples[samples.len() - capacity..]
        } else {
            samples
        };
        let write = self.input_write.load(Ordering::Relaxed);
        let read = self.input_read.load(Ordering::Acquire);
        let used = write.wrapping_sub(read) as usize;
        if used.saturating_add(samples.len()) > capacity {
            return;
        }
        let start = (write as usize) % capacity;
        let first = samples.len().min(capacity - start);
        for (i, sample) in samples[..first].iter().enumerate() {
            self.input_samples[start + i].store(sample.to_bits(), Ordering::Relaxed);
        }
        for (i, sample) in samples[first..].iter().enumerate() {
            self.input_samples[i].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.input_write
            .store(write.wrapping_add(samples.len() as u64), Ordering::Release);
    }

    /// Copy up to `out.len()` interleaved input samples. The controller's UI
    /// host is the only reader. If it fell more than a full ring behind, the
    /// oldest samples are skipped instead of returning a torn block.
    pub fn read_input(&self, out: &mut [f32]) -> usize {
        let capacity = AUDIO_RING_SAMPLES;
        let write = self.input_write.load(Ordering::Acquire);
        let mut read = self.input_read.load(Ordering::Relaxed);
        let mut available = write.wrapping_sub(read) as usize;
        if available > capacity {
            read = read.wrapping_add((available - capacity) as u64);
            available = capacity;
        }
        let count = available.min(out.len());
        if count == 0 {
            return 0;
        }
        let start = (read as usize) % capacity;
        let first = count.min(capacity - start);
        for i in 0..first {
            out[i] = f32::from_bits(self.input_samples[start + i].load(Ordering::Relaxed));
        }
        for i in first..count {
            out[i] = f32::from_bits(self.input_samples[i - first].load(Ordering::Relaxed));
        }
        self.input_read
            .store(read.wrapping_add(count as u64), Ordering::Release);
        count
    }
}

// ---------------------------------------------------------------------------
// Win32 mapping
// ---------------------------------------------------------------------------

type Handle = *mut c_void;

const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_READONLY: u32 = 0x02;
const FILE_MAP_WRITE: u32 = 0x0002;
const FILE_MAP_READ: u32 = 0x0004;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const OPEN_EXISTING: u32 = 3;
const OPEN_ALWAYS: u32 = 4;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_BEGIN: u32 = 0;

#[repr(C)]
struct SecurityAttributes {
    n_length: u32,
    lp_security_descriptor: *mut c_void,
    b_inherit_handle: i32,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateFileMappingW(
        file: Handle,
        attributes: *const SecurityAttributes,
        protect: u32,
        max_high: u32,
        max_low: u32,
        name: *const u16,
    ) -> Handle;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        attributes: *const SecurityAttributes,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn SetFilePointerEx(file: Handle, distance: i64, new_pos: *mut i64, method: u32) -> i32;
    fn SetEndOfFile(file: Handle) -> i32;
    fn GetFileSizeEx(file: Handle, size: *mut i64) -> i32;
    fn MapViewOfFile(
        mapping: Handle,
        access: u32,
        offset_high: u32,
        offset_low: u32,
        bytes: usize,
    ) -> *mut c_void;
    fn UnmapViewOfFile(base: *const c_void) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

#[link(name = "advapi32")]
extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        revision: u32,
        sd: *mut *mut c_void,
        sd_size: *mut u32,
    ) -> i32;
}

/// Grants LocalSystem/Administrators full access and LocalService plus
/// interactive users read/write. Both LS and IU are granted because the exact
/// audiodg account could not be verified from an authoritative page.
const SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;LS)(A;;GRGW;;;IU)";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `%ProgramData%\ApoStrip\shared_v2.bin`.
pub fn shared_file_path() -> Option<PathBuf> {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .map(|root| root.join("ApoStrip").join(SHARED_FILE_NAME))
}

fn open_shared_file(create: bool, write: bool) -> io::Result<Handle> {
    let path = shared_file_path()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ProgramData is not defined"))?;
    if create {
        if let Some(dir) = path.parent() {
            // Best effort: the installer normally creates this directory.
            let _ = std::fs::create_dir_all(dir);
        }
    }

    let mut sd: *mut c_void = ptr::null_mut();
    let mut sa = SecurityAttributes {
        n_length: 0,
        lp_security_descriptor: ptr::null_mut(),
        b_inherit_handle: 0,
    };
    let sa_ptr: *const SecurityAttributes = if create {
        let sddl = wide(SDDL);
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        sa.n_length = core::mem::size_of::<SecurityAttributes>() as u32;
        sa.lp_security_descriptor = sd;
        &sa
    } else {
        ptr::null()
    };

    let path_w = wide(&path.to_string_lossy());
    let access = if write {
        GENERIC_READ | GENERIC_WRITE
    } else {
        GENERIC_READ
    };
    let handle = unsafe {
        CreateFileW(
            path_w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            sa_ptr,
            if create { OPEN_ALWAYS } else { OPEN_EXISTING },
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    let err = io::Error::last_os_error();
    if !sd.is_null() {
        unsafe {
            LocalFree(sd);
        }
    }
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(err);
    }

    if create {
        // SAFETY: `handle` is a valid file handle opened for writing.
        unsafe {
            let mut size = 0i64;
            if GetFileSizeEx(handle, &mut size) != 0
                && size < MAPPING_SIZE as i64
                && (SetFilePointerEx(handle, MAPPING_SIZE as i64, ptr::null_mut(), FILE_BEGIN) == 0
                    || SetEndOfFile(handle) == 0)
            {
                let err = io::Error::last_os_error();
                CloseHandle(handle);
                return Err(err);
            }
        }
    }
    Ok(handle)
}

/// An open view of the shared block.
pub struct Mapping {
    handle: Handle,
    ptr: *mut SharedBlock,
    writable: bool,
}

// The mapping is process-global memory. Access is synchronized by the atomics
// inside SharedBlock, not by the handle.
unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

impl Mapping {
    /// Create the file-backed block if it does not exist, or open it.
    /// Intended for the APO's `Initialize` and the controller's fallback.
    pub fn create_or_open() -> io::Result<Self> {
        let file = open_shared_file(true, true)?;
        let mapping = Self::map(file, PAGE_READWRITE, FILE_MAP_READ | FILE_MAP_WRITE)?;
        // SAFETY: the view is at least MAPPING_SIZE bytes and page aligned.
        let block = unsafe { &*mapping.ptr };
        if !block.is_valid() {
            block.init();
        }
        Ok(mapping)
    }

    /// Open an existing shared block read/write. Intended for the controller.
    pub fn open() -> io::Result<Self> {
        let file = open_shared_file(false, true)?;
        Self::map(file, PAGE_READWRITE, FILE_MAP_READ | FILE_MAP_WRITE)
    }

    /// Open read-only. Useful for diagnostics tools.
    pub fn open_read_only() -> io::Result<Self> {
        let file = open_shared_file(false, false)?;
        Self::map(file, PAGE_READONLY, FILE_MAP_READ)
    }

    fn map(file: Handle, protect: u32, access: u32) -> io::Result<Self> {
        let handle = unsafe {
            CreateFileMappingW(
                file,
                ptr::null(),
                protect,
                0,
                MAPPING_SIZE as u32,
                ptr::null(),
            )
        };
        let err = io::Error::last_os_error();
        unsafe {
            CloseHandle(file);
        }
        if handle.is_null() {
            return Err(err);
        }
        let ptr = unsafe { MapViewOfFile(handle, access, 0, 0, MAPPING_SIZE) };
        if ptr.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                CloseHandle(handle);
            }
            return Err(err);
        }
        Ok(Self {
            handle,
            ptr: ptr as *mut SharedBlock,
            writable: protect == PAGE_READWRITE,
        })
    }

    pub fn block(&self) -> &SharedBlock {
        // SAFETY: the pointer is valid for the lifetime of the mapping.
        unsafe { &*self.ptr }
    }

    pub fn is_writable(&self) -> bool {
        self.writable
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            if !self.ptr.is_null() {
                UnmapViewOfFile(self.ptr as *const c_void);
            }
            if !self.handle.is_null() {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Convenience for the controller: open the mapping and check the header.
pub fn try_open() -> Option<Mapping> {
    Mapping::open().ok().filter(|m| m.block().is_valid())
}
