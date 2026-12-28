//! ApoStrip capture APO.
//!
//! Loaded by `audiodg.exe` through the endpoint EFX slot. The object exposes
//! `IAudioProcessingObject`, `IAudioProcessingObjectConfiguration`,
//! `IAudioProcessingObjectRT`, and the `IAudioSystemEffects` marker.
//!
//! Threading contract (see `docs/DESIGN.md`):
//! * `Initialize`, `LockForProcess`, `UnlockForProcess`, `Reset`, and every
//!   getter run on a host control thread.
//! * `APOProcess` runs on the real-time thread after `LockForProcess` and
//!   before `UnlockForProcess`.
//! * The two never overlap, so the real-time state is a plain `UnsafeCell`
//!   guarded by that contract. Nothing on the real-time path allocates, locks,
//!   or calls into the OS except atomic operations on the shared mapping.
//! * Every FFI entry point is wrapped in `catch_unwind`; a panic degrades to a
//!   sample-for-sample copy rather than escaping into `audiodg.exe`.

#![allow(non_snake_case)]

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use apostrip_core::{lin_to_db, Processor, ProcessorConfig, ProcessorStats};
use apostrip_settings::to_processor_config;
use shared::{Mapping, Meters, Settings, SharedBlock};
use windows::core::{implement, IUnknown, Interface, Ref, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, S_FALSE, S_OK,
};
use windows::Win32::Media::Audio::Apo::{
    APOInitBaseStruct, IAudioMediaType, IAudioProcessingObject,
    IAudioProcessingObjectConfiguration, IAudioProcessingObjectConfiguration_Impl,
    IAudioProcessingObjectConfiguration_Vtbl, IAudioProcessingObjectRT,
    IAudioProcessingObjectRT_Impl, IAudioProcessingObjectRT_Vtbl, IAudioProcessingObject_Impl,
    IAudioProcessingObject_Vtbl, IAudioSystemEffects, IAudioSystemEffects_Impl,
    APOERR_FORMAT_NOT_SUPPORTED, APOERR_INVALID_APO_CLSID, APOERR_INVALID_CONNECTION_FORMAT,
    APOERR_NUM_CONNECTIONS_INVALID, APO_CONNECTION_DESCRIPTOR, APO_CONNECTION_PROPERTY, APO_FLAG,
    APO_FLAG_DEFAULT, APO_FLAG_INPLACE, APO_REG_PROPERTIES, BUFFER_INVALID, BUFFER_SILENT,
    BUFFER_VALID,
};
use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoTaskMemAlloc, IClassFactory, IClassFactory_Impl};
use windows_core::IUnknown_Vtbl;

#[cfg(feature = "lsp-dsp")]
mod lsp;
#[cfg(feature = "lsp-dsp")]
use lsp::LspProcessor;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// `{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}`.
const CLSID: GUID = GUID::from_u128(0x6D2A9E4B_1C3F_4B7A_9E5D_8A0C2F6B1D47);

const E_UNEXPECTED: HRESULT = HRESULT(0x8000_FFFFu32 as i32);
const CLASS_E_CLASSNOTAVAILABLE_HR: HRESULT = CLASS_E_CLASSNOTAVAILABLE;

const LOG_CAP: u64 = 256;

const LOG_INIT: u32 = 1;
const LOG_MAPPING_FAIL: u32 = 2;
const LOG_LOCKED: u32 = 3;
const LOG_LOCK_FAIL: u32 = 4;
const LOG_PANIC: u32 = 5;
const LOG_BAD_CLSID: u32 = 6;
const LOG_UNLOCKED: u32 = 7;
#[cfg(feature = "lsp-probe")]
const LOG_LSP_PROBE_OK: u32 = 8;
#[cfg(feature = "lsp-probe")]
const LOG_LSP_PROBE_FAIL: u32 = 9;
#[cfg(feature = "lsp-dsp")]
const LOG_LSP_ACTIVE: u32 = 10;
#[cfg(feature = "lsp-dsp")]
const LOG_LSP_FALLBACK: u32 = 11;

/// Number of live COM objects. `DllCanUnloadNow` keeps the module loaded while
/// any object (or its log helper thread) exists.
static LIVE: AtomicU32 = AtomicU32::new(0);
static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);

// ---------------------------------------------------------------------------
// Lock-free log ring
// ---------------------------------------------------------------------------

/// Fixed-size single-producer/single-consumer ring of numeric records.
/// Records are `(code << 32) | arg`. No allocation, no locks.
struct LogRing {
    buf: [AtomicU64; LOG_CAP as usize],
    head: AtomicU64,
    tail: AtomicU64,
    dropped: AtomicU32,
}

impl LogRing {
    fn new() -> Self {
        Self {
            buf: std::array::from_fn(|_| AtomicU64::new(0)),
            head: AtomicU64::new(0),
            tail: AtomicU64::new(0),
            dropped: AtomicU32::new(0),
        }
    }

    #[inline]
    fn push(&self, code: u32, arg: u32) {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) >= LOG_CAP {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let record = ((code as u64) << 32) | arg as u64;
        self.buf[(head % LOG_CAP) as usize].store(record, Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
    }

    fn pop(&self) -> Option<u64> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let value = self.buf[(tail % LOG_CAP) as usize].load(Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(value)
    }
}

fn log_thread_main(ring: Arc<LogRing>, stop: Arc<AtomicBool>) {
    let dir = std::env::temp_dir().join("ApoStrip");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("apo.log"))
    else {
        return;
    };
    use std::fmt::Write as _;
    use std::io::Write as _;
    let mut buf = String::new();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let stopping = stop.load(Ordering::Acquire);
        buf.clear();
        while let Some(record) = ring.pop() {
            let code = (record >> 32) as u32;
            let arg = record as u32;
            let _ = writeln!(buf, "code={code} arg={arg}");
        }
        if !buf.is_empty() {
            let _ = file.write_all(buf.as_bytes());
            let _ = file.flush();
        }
        if stopping {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// Real-time state
// ---------------------------------------------------------------------------

struct RtState {
    processor: Option<ActiveProcessor>,
    /// Preallocated copy target for in-place buffers.
    scratch: Vec<f32>,
    max_frames: usize,
    channels: usize,
    sample_rate: u32,
    last_settings: Settings,
    last_stats: ProcessorStats,
    locked: bool,
}

/// The active DSP implementation: the Rust port or the real LSP chain.
#[allow(clippy::large_enum_variant)]
enum ActiveProcessor {
    Rust(Processor),
    #[cfg(feature = "lsp-dsp")]
    Lsp(LspProcessor),
}

impl ActiveProcessor {
    fn process(&mut self, input: &[f32], output: &mut [f32]) -> ProcessorStats {
        match self {
            Self::Rust(p) => p.process(input, output),
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.process(input, output),
        }
    }

    fn set_config(&mut self, cfg: &ProcessorConfig, _settings: &Settings) {
        match self {
            Self::Rust(p) => p.set_config(cfg),
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.set_config(_settings),
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        match self {
            Self::Rust(p) => p.set_enabled(enabled),
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.set_enabled(enabled),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Rust(p) => p.reset(),
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.reset(),
        }
    }

    fn apply_lsp_snapshot(&mut self, block: &SharedBlock) {
        match self {
            Self::Rust(_) => {}
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.apply_full_state(block),
        }
    }

    fn latency_100ns(&self) -> i64 {
        match self {
            Self::Rust(p) => p.latency_100ns(),
            #[cfg(feature = "lsp-dsp")]
            Self::Lsp(p) => p.latency_100ns(),
        }
    }
}

impl RtState {
    fn new() -> Self {
        Self {
            processor: None,
            scratch: Vec::new(),
            max_frames: 0,
            channels: 1,
            sample_rate: 48_000,
            last_settings: Settings::default(),
            last_stats: ProcessorStats::default(),
            locked: false,
        }
    }
}

/// Interior mutability for the real-time state. Soundness relies on the host's
/// documented contract that `APOProcess` is not concurrent with any other
/// method on the same object.
struct RtCell(UnsafeCell<RtState>);

// SAFETY: access is serialized by the host contract described above.
unsafe impl Send for RtCell {}
unsafe impl Sync for RtCell {}

impl RtCell {
    fn new() -> Self {
        Self(UnsafeCell::new(RtState::new()))
    }

    #[inline]
    fn get(&self) -> *mut RtState {
        self.0.get()
    }
}

// ---------------------------------------------------------------------------
// COM object
// ---------------------------------------------------------------------------

#[implement(
    IAudioProcessingObject,
    IAudioProcessingObjectConfiguration,
    IAudioProcessingObjectRT,
    IAudioSystemEffects,
    Agile = false
)]
struct Apo {
    rt: RtCell,
    /// Mapping handle, owned off the real-time thread.
    mapping: Mutex<Option<Mapping>>,
    /// Raw view of the same mapping for `APOProcess`.
    block: AtomicPtr<SharedBlock>,
    latency_100ns: AtomicI64,
    channels: AtomicU32,
    /// Set by `Reset` (control thread) and consumed by `APOProcess`. This keeps
    /// `Reset` from ever touching the real-time state directly.
    reset_requested: AtomicBool,
    /// Channel count of the most recently accepted format, used by
    /// `GetInputChannelCount`. Starts at 1 (single-mic default).
    hint_channels: AtomicU32,
    log: Arc<LogRing>,
    log_stop: Arc<AtomicBool>,
    log_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Apo {
    fn new() -> Self {
        LIVE.fetch_add(1, Ordering::Relaxed);
        Self {
            rt: RtCell::new(),
            mapping: Mutex::new(None),
            block: AtomicPtr::new(ptr::null_mut()),
            latency_100ns: AtomicI64::new(0),
            channels: AtomicU32::new(1),
            reset_requested: AtomicBool::new(false),
            hint_channels: AtomicU32::new(1),
            log: Arc::new(LogRing::new()),
            log_stop: Arc::new(AtomicBool::new(false)),
            log_thread: Mutex::new(None),
        }
    }

    #[inline]
    fn block(&self) -> Option<&SharedBlock> {
        let p = self.block.load(Ordering::Acquire);
        if p.is_null() {
            None
        } else {
            // SAFETY: the mapping outlives every APOProcess call (it is only
            // dropped in `Drop`, after streaming has stopped).
            Some(unsafe { &*p })
        }
    }

    fn start_log_thread(&self) {
        let mut slot = match self.log_thread.lock() {
            Ok(s) => s,
            Err(p) => p.into_inner(),
        };
        if slot.is_some() {
            return;
        }
        let ring = self.log.clone();
        let stop = self.log_stop.clone();
        match std::thread::Builder::new()
            .name("apostrip-log".into())
            .spawn(move || log_thread_main(ring, stop))
        {
            Ok(handle) => *slot = Some(handle),
            Err(_) => { /* logging is best-effort */ }
        }
    }

    fn store_meters(&self, meters: Meters) {
        if let Some(block) = self.block() {
            block.store_meters(meters);
        }
    }

    /// LSP probe diagnostic: prove that `audiodg.exe` can load the LSP LV2 DSP
    /// DLL and enumerate its descriptors.  This does not instantiate anything
    /// and never fails the stream; the result is only a numeric log record.
    #[cfg(feature = "lsp-probe")]
    fn lsp_probe(&self) {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use std::path::PathBuf;
        use windows::core::{PCSTR, PCWSTR};
        use windows::Win32::System::LibraryLoader::{
            GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        };

        static PROBED: AtomicBool = AtomicBool::new(false);
        if PROBED.swap(true, Ordering::AcqRel) {
            return;
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(program_data) = std::env::var_os("ProgramData") {
            candidates.push(
                PathBuf::from(program_data)
                    .join("ApoStrip")
                    .join("lsp")
                    .join("current")
                    .join("lsp-plugins-lv2.dll"),
            );
        }
        // Development fallback: the same LV2 bundle the demo uses.  It is
        // admin-writable and exists on the test machine.
        candidates.push(PathBuf::from(
            r"C:\Program Files\Common Files\LV2\lsp-plugins.lv2\lsp-plugins-lv2.dll",
        ));

        for path in candidates {
            if !path.exists() {
                continue;
            }
            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            match unsafe {
                LoadLibraryExW(
                    PCWSTR(wide.as_ptr()),
                    None,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            } {
                Ok(module) => {
                    let Some(proc) =
                        (unsafe { GetProcAddress(module, PCSTR(b"lv2_descriptor\0".as_ptr())) })
                    else {
                        self.log.push(LOG_LSP_PROBE_FAIL, 1);
                        return;
                    };
                    let descriptor: unsafe extern "system" fn(u32) -> *const c_void =
                        unsafe { std::mem::transmute(proc) };
                    let mut count = 0u32;
                    while count < 4096 {
                        let ptr = unsafe { descriptor(count) };
                        if ptr.is_null() {
                            break;
                        }
                        count += 1;
                    }
                    self.log.push(LOG_LSP_PROBE_OK, count);
                    // Deliberately keep the module loaded: the probe proves
                    // the loader path, and a later lock can reuse it.
                    return;
                }
                Err(error) => {
                    self.log.push(LOG_LSP_PROBE_FAIL, error.code().0 as u32);
                }
            }
        }
        self.log.push(LOG_LSP_PROBE_FAIL, 0);
    }

    fn apply_settings(&self, rt: &mut RtState, settings: Settings) {
        if settings == rt.last_settings {
            return;
        }
        if settings.enabled != rt.last_settings.enabled {
            if let Some(p) = rt.processor.as_mut() {
                p.set_enabled(settings.enabled);
            }
        }
        let cfg = to_processor_config(rt.sample_rate, rt.channels, &settings);
        if let Some(p) = rt.processor.as_mut() {
            p.set_config(&cfg, &settings);
        }
        rt.last_settings = settings;
        let latency = rt
            .processor
            .as_ref()
            .map(|p| p.latency_100ns())
            .unwrap_or(0);
        self.latency_100ns.store(latency, Ordering::Release);
    }

    fn initialize_impl(&self, cbdatasize: u32, pbydata: *const u8) -> windows::core::Result<()> {
        self.start_log_thread();

        if cbdatasize as usize >= std::mem::size_of::<APOInitBaseStruct>() && !pbydata.is_null() {
            // SAFETY: the host promises at least `cbdatasize` readable bytes.
            let base = unsafe { &*(pbydata as *const APOInitBaseStruct) };
            if base.clsid != CLSID {
                self.log.push(LOG_BAD_CLSID, 0);
                return Err(APOERR_INVALID_APO_CLSID.into());
            }
        }

        let mut slot = match self.mapping.lock() {
            Ok(s) => s,
            Err(p) => p.into_inner(),
        };
        if slot.is_none() {
            match Mapping::create_or_open() {
                Ok(m) => {
                    let block = m.block() as *const SharedBlock as *mut SharedBlock;
                    self.block.store(block, Ordering::Release);
                    *slot = Some(m);
                    self.log.push(LOG_INIT, 1);
                }
                Err(e) => {
                    self.log
                        .push(LOG_MAPPING_FAIL, e.raw_os_error().unwrap_or(0) as u32);
                }
            }
        }
        Ok(())
    }

    fn lock_impl(
        &self,
        num_input: u32,
        inputs: *const *const APO_CONNECTION_DESCRIPTOR,
        num_output: u32,
        outputs: *const *const APO_CONNECTION_DESCRIPTOR,
    ) -> windows::core::Result<()> {
        if num_input != 1 || num_output != 1 {
            return Err(APOERR_NUM_CONNECTIONS_INVALID.into());
        }
        if inputs.is_null() || outputs.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the host passes one descriptor pointer per connection.
        let in_desc = unsafe { *inputs };
        let out_desc = unsafe { *outputs };
        if in_desc.is_null() || out_desc.is_null() {
            return Err(E_POINTER.into());
        }
        let in_desc = unsafe { &*in_desc };
        let out_desc = unsafe { &*out_desc };

        let in_format = match in_desc.pFormat.as_ref() {
            Some(f) => f,
            None => return Err(APOERR_FORMAT_NOT_SUPPORTED.into()),
        };
        let out_format = match out_desc.pFormat.as_ref() {
            Some(f) => f,
            None => return Err(APOERR_FORMAT_NOT_SUPPORTED.into()),
        };
        // SAFETY: IAudioMediaType guarantees a readable WAVEFORMATEX pointer.
        let (rate, channels) = unsafe { format_info(in_format) }
            .ok_or_else(|| windows::core::Error::from(APOERR_FORMAT_NOT_SUPPORTED))?;
        let (out_rate, out_channels) = unsafe { format_info(out_format) }
            .ok_or_else(|| windows::core::Error::from(APOERR_FORMAT_NOT_SUPPORTED))?;
        if rate != out_rate || channels != out_channels {
            self.log
                .push(LOG_LOCK_FAIL, APOERR_INVALID_CONNECTION_FORMAT.0 as u32);
            return Err(APOERR_INVALID_CONNECTION_FORMAT.into());
        }

        #[cfg(feature = "lsp-probe")]
        self.lsp_probe();

        let mut settings = Settings::default();
        if let Some(block) = self.block() {
            let _ = block.read_settings(&mut settings);
            // Advertise the layout before the snapshot is published/applied,
            // so a controller reacting to the new format never tags a snapshot
            // with the previous stream's channel count.
            block.set_format(rate, channels as u32);
        }

        let cfg = to_processor_config(rate, channels, &settings);
        let mut rust = Processor::new(cfg);
        rust.set_enabled(settings.enabled);

        let max_frames = (in_desc.u32MaxFrameCount.max(out_desc.u32MaxFrameCount)).max(1) as usize;

        #[cfg(feature = "lsp-dsp")]
        let processor = match LspProcessor::new(&settings, rate, channels, max_frames) {
            Ok(mut p) => {
                if let Some(block) = self.block() {
                    if block.lsp_generation() == 0 || block.lsp_channels() != channels as u32 {
                        // No snapshot yet, or it belongs to the other channel
                        // layout: publish this chain's defaults for its layout.
                        p.publish_full_state(block);
                    } else {
                        p.apply_full_state(block);
                        // The plugin-only ports (limiter oversampling, ...) can
                        // change the real latency, so probe again after applying
                        // the snapshot. This runs in LockForProcess, not in the
                        // audio callback.
                        p.refresh_latency(max_frames);
                    }
                }
                self.log.push(LOG_LSP_ACTIVE, p.latency_samples() as u32);
                ActiveProcessor::Lsp(p)
            }
            Err(error) => {
                self.log.push(LOG_LSP_FALLBACK, error.code);
                ActiveProcessor::Rust(rust)
            }
        };
        #[cfg(not(feature = "lsp-dsp"))]
        let processor = ActiveProcessor::Rust(rust);

        let scratch = vec![0.0f32; max_frames.saturating_mul(channels)];
        let latency = processor.latency_100ns();

        // SAFETY: LockForProcess is serialized with APOProcess by the host.
        let rt = unsafe { &mut *self.rt.get() };
        rt.processor = Some(processor);
        rt.scratch = scratch;
        rt.max_frames = max_frames;
        rt.channels = channels;
        rt.sample_rate = rate;
        rt.last_settings = settings;
        rt.last_stats = ProcessorStats::default();
        rt.locked = true;

        self.latency_100ns.store(latency, Ordering::Release);
        self.channels.store(channels as u32, Ordering::Release);
        self.log.push(LOG_LOCKED, rate);
        Ok(())
    }

    fn unlock_impl(&self) -> windows::core::Result<()> {
        // SAFETY: serialized with APOProcess by the host.
        let rt = unsafe { &mut *self.rt.get() };
        rt.processor = None;
        rt.scratch = Vec::new();
        rt.locked = false;
        rt.last_stats = ProcessorStats::default();
        self.latency_100ns.store(0, Ordering::Release);
        self.log.push(LOG_UNLOCKED, 0);
        Ok(())
    }

    /// The real-time path. Must not allocate, lock, or make syscalls.
    unsafe fn process_impl(
        &self,
        num_input: u32,
        inputs: *const *const APO_CONNECTION_PROPERTY,
        num_output: u32,
        outputs: *mut *mut APO_CONNECTION_PROPERTY,
    ) {
        if let Some(block) = self.block() {
            block.bump_heartbeat();
        }
        if num_input != 1 || num_output != 1 || inputs.is_null() || outputs.is_null() {
            return;
        }
        let in_ptr = *inputs;
        let out_ptr = *outputs;
        if in_ptr.is_null() || out_ptr.is_null() {
            return;
        }
        let in_prop = &*in_ptr;
        let out_prop = &mut *out_ptr;

        let rt = &mut *self.rt.get();
        if !rt.locked {
            return;
        }

        // `Reset` is published as a flag because it may run on a control thread.
        if self.reset_requested.swap(false, Ordering::AcqRel) {
            if let Some(p) = rt.processor.as_mut() {
                p.reset();
            }
            rt.last_stats = ProcessorStats::default();
        }

        let frames_in = in_prop.u32ValidFrameCount as usize;
        let flags = in_prop.u32BufferFlags.0;

        if flags == BUFFER_SILENT.0 {
            let frames = frames_in.min(rt.max_frames);
            let n = frames.saturating_mul(rt.channels);
            if n > 0 {
                ptr::write_bytes(out_prop.pBuffer as *mut f32, 0, n);
            }
            out_prop.u32ValidFrameCount = frames as u32;
            out_prop.u32BufferFlags = BUFFER_SILENT;
            self.store_meters(Meters::silent());
            return;
        }
        if flags != BUFFER_VALID.0 {
            // Discontinuity: drop the re-framer state, emit silence, and tell
            // the host this block is not usable.
            if let Some(p) = rt.processor.as_mut() {
                p.reset();
            }
            let frames = frames_in.min(rt.max_frames);
            let n = frames.saturating_mul(rt.channels);
            if n > 0 {
                ptr::write_bytes(out_prop.pBuffer as *mut f32, 0, n);
            }
            out_prop.u32ValidFrameCount = frames as u32;
            out_prop.u32BufferFlags = BUFFER_INVALID;
            return;
        }

        let frames = frames_in.min(rt.max_frames);
        let n = frames.saturating_mul(rt.channels);
        if n == 0 {
            out_prop.u32ValidFrameCount = 0;
            out_prop.u32BufferFlags = BUFFER_VALID;
            return;
        }

        let mut settings = rt.last_settings;
        if let Some(block) = self.block() {
            let _ = block.read_settings(&mut settings);
        }
        self.apply_settings(rt, settings);
        if let Some(block) = self.block() {
            if let Some(p) = rt.processor.as_mut() {
                p.apply_lsp_snapshot(block);
            }
        }

        let in_addr = in_prop.pBuffer;
        let out_addr = out_prop.pBuffer;
        let in_place = in_addr == out_addr;

        // Publish the pre-DSP microphone block for the controller's LSP UI
        // shadow chain. This is a bounded copy into shared memory with no
        // allocation; if the UI is closed the ring simply fills and drops.
        if let Some(block) = self.block() {
            let input = std::slice::from_raw_parts(in_addr as *const f32, n);
            block.publish_input(input);
        }

        let stats = if in_place {
            // Copy through the preallocated scratch buffer so the input and
            // output slices never alias.
            ptr::copy_nonoverlapping(in_addr as *const f32, rt.scratch.as_mut_ptr(), n);
            let input = &rt.scratch[..n];
            let output = std::slice::from_raw_parts_mut(out_addr as *mut f32, n);
            match rt.processor.as_mut() {
                Some(p) => p.process(input, output),
                None => ProcessorStats::default(),
            }
        } else {
            let input = std::slice::from_raw_parts(in_addr as *const f32, n);
            let output = std::slice::from_raw_parts_mut(out_addr as *mut f32, n);
            match rt.processor.as_mut() {
                Some(p) => p.process(input, output),
                None => {
                    output.copy_from_slice(input);
                    ProcessorStats::default()
                }
            }
        };

        rt.last_stats = stats;
        out_prop.u32ValidFrameCount = frames as u32;
        out_prop.u32BufferFlags = BUFFER_VALID;

        self.store_meters(Meters {
            in_peak_l_db: lin_to_db(stats.input_peak),
            in_peak_r_db: lin_to_db(stats.input_peak),
            out_peak_l_db: lin_to_db(stats.output_peak),
            out_peak_r_db: lin_to_db(stats.output_peak),
            in_rms_l_db: stats.input_rms_db,
            in_rms_r_db: stats.input_rms_db,
            out_rms_l_db: stats.output_rms_db,
            out_rms_r_db: stats.output_rms_db,
            gate_gr_db: -stats.gate_gain_db,
            comp_gr_db: -stats.comp_gain_db,
            lim_gr_db: stats.limiter_gr_db,
            gate_open: stats.gate_gain_db > -0.5,
            comp_active: stats.comp_gain_db < -0.05,
            lim_active: stats.limiter_gr_db > 0.05,
        });
    }
}

impl Drop for Apo {
    fn drop(&mut self) {
        self.log_stop.store(true, Ordering::Release);
        if let Ok(mut slot) = self.log_thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
        LIVE.fetch_sub(1, Ordering::Release);
    }
}

/// Accept only uncompressed 32-bit float with a consistent block alignment.
///
/// # Safety
/// `format` must be a valid `IAudioMediaType`.
unsafe fn format_info(format: &IAudioMediaType) -> Option<(u32, usize)> {
    let compressed = unsafe { format.IsCompressedFormat() }.ok()?;
    if compressed.as_bool() {
        return None;
    }
    let wf = unsafe { format.GetAudioFormat() };
    if wf.is_null() {
        return None;
    }
    let wf = unsafe { &*wf };
    if wf.nChannels == 0 || wf.nSamplesPerSec == 0 || wf.wBitsPerSample != 32 {
        return None;
    }
    let tag = wf.wFormatTag as u32;
    let is_float = tag == WAVE_FORMAT_IEEE_FLOAT
        || (tag == WAVE_FORMAT_EXTENSIBLE && wf.cbSize >= 22 && {
            // SAFETY: `cbSize` covers the WAVEFORMATEXTENSIBLE extension.
            let ext = unsafe { &*(wf as *const WAVEFORMATEX as *const WAVEFORMATEXTENSIBLE) };
            let sub = ext.SubFormat;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        });
    if !is_float {
        return None;
    }
    if wf.nBlockAlign as u32 != wf.nChannels as u32 * 4 {
        return None;
    }
    Some((wf.nSamplesPerSec, wf.nChannels as usize))
}

fn check_format(format: &Ref<IAudioMediaType>) -> windows::core::Result<()> {
    let format = format.ok()?;
    // SAFETY: the reference came from the host and is non-null.
    match unsafe { format_info(format) } {
        Some(_) => Ok(()),
        None => Err(APOERR_FORMAT_NOT_SUPPORTED.into()),
    }
}

// ---------------------------------------------------------------------------
// Interface implementations
// ---------------------------------------------------------------------------

impl IAudioProcessingObject_Impl for Apo_Impl {
    fn Reset(&self) -> windows::core::Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            // The docs say Reset may be called from a non-real-time thread and
            // is not synchronized with APOProcess. Only publish a request here;
            // the real-time path performs the actual reset at its next call.
            self.reset_requested.store(true, Ordering::Release);
            self.store_meters(Meters::silent());
            Ok(())
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn GetLatency(&self) -> windows::core::Result<i64> {
        Ok(self.latency_100ns.load(Ordering::Acquire))
    }

    fn GetRegistrationProperties(&self) -> windows::core::Result<*mut APO_REG_PROPERTIES> {
        catch_unwind(AssertUnwindSafe(|| {
            // The docs require the caller to free this block, so it must come
            // from the COM task allocator -- never a static.
            // SAFETY: `CoTaskMemAlloc` returns a suitably aligned block for any
            // type, and we initialize it before returning.
            let raw = unsafe { CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) };
            if raw.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            let props = raw as *mut APO_REG_PROPERTIES;
            unsafe { props.write(registration_properties()) };
            Ok(props)
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn Initialize(&self, cbdatasize: u32, pbydata: *const u8) -> windows::core::Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            self.initialize_impl(cbdatasize, pbydata)
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn IsInputFormatSupported(
        &self,
        _opposite: Ref<IAudioMediaType>,
        requested: Ref<IAudioMediaType>,
    ) -> windows::core::Result<IAudioMediaType> {
        catch_unwind(AssertUnwindSafe(|| {
            check_format(&requested)?;
            let format = requested.ok()?;
            // The audio engine uses this hint to decide how many channels to
            // hand the APO, so report the negotiated format's channel count.
            if let Some((_, channels)) = unsafe { format_info(format) } {
                self.hint_channels.store(channels as u32, Ordering::Release);
            }
            Ok(format.clone())
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn IsOutputFormatSupported(
        &self,
        _opposite: Ref<IAudioMediaType>,
        requested: Ref<IAudioMediaType>,
    ) -> windows::core::Result<IAudioMediaType> {
        catch_unwind(AssertUnwindSafe(|| {
            check_format(&requested)?;
            Ok(requested.ok()?.clone())
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn GetInputChannelCount(&self) -> windows::core::Result<u32> {
        // Report the channel count of the format the engine last negotiated,
        // falling back to the single-mic default.
        Ok(self.hint_channels.load(Ordering::Acquire).max(1))
    }
}

impl IAudioProcessingObjectConfiguration_Impl for Apo_Impl {
    fn LockForProcess(
        &self,
        num_input: u32,
        inputs: *const *const APO_CONNECTION_DESCRIPTOR,
        num_output: u32,
        outputs: *const *const APO_CONNECTION_DESCRIPTOR,
    ) -> windows::core::Result<()> {
        catch_unwind(AssertUnwindSafe(|| {
            self.lock_impl(num_input, inputs, num_output, outputs)
        }))
        .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }

    fn UnlockForProcess(&self) -> windows::core::Result<()> {
        catch_unwind(AssertUnwindSafe(|| self.unlock_impl()))
            .unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
    }
}

impl IAudioProcessingObjectRT_Impl for Apo_Impl {
    fn APOProcess(
        &self,
        num_input: u32,
        inputs: *const *const APO_CONNECTION_PROPERTY,
        num_output: u32,
        outputs: *mut *mut APO_CONNECTION_PROPERTY,
    ) {
        let result = catch_unwind(AssertUnwindSafe(|| unsafe {
            self.process_impl(num_input, inputs, num_output, outputs)
        }));
        if result.is_err() {
            self.log.push(LOG_PANIC, 0);
            if let Some(block) = self.block() {
                block.set_last_error(LOG_PANIC);
            }
            // Degrade to a straight copy for this block, then clear DSP state
            // so the next block starts from a known-good point.
            let channels = self.channels.load(Ordering::Acquire) as usize;
            let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                passthrough(num_input, inputs, num_output, outputs, channels);
                let rt = &mut *self.rt.get();
                if let Some(p) = rt.processor.as_mut() {
                    p.reset();
                }
            }));
        }
    }

    fn CalcInputFrames(&self, output_frame_count: u32) -> u32 {
        output_frame_count
    }

    fn CalcOutputFrames(&self, input_frame_count: u32) -> u32 {
        input_frame_count
    }
}

impl IAudioSystemEffects_Impl for Apo_Impl {}

/// Last-resort copy used when the processing path panics.
///
/// # Safety
/// The pointers must follow the APO connection contract.
unsafe fn passthrough(
    num_input: u32,
    inputs: *const *const APO_CONNECTION_PROPERTY,
    num_output: u32,
    outputs: *mut *mut APO_CONNECTION_PROPERTY,
    channels: usize,
) {
    if num_input != 1 || num_output != 1 || inputs.is_null() || outputs.is_null() {
        return;
    }
    let in_ptr = *inputs;
    let out_ptr = *outputs;
    if in_ptr.is_null() || out_ptr.is_null() {
        return;
    }
    let in_prop = &*in_ptr;
    let out_prop = &mut *out_ptr;
    if in_prop.u32BufferFlags.0 != BUFFER_VALID.0 {
        out_prop.u32BufferFlags = in_prop.u32BufferFlags;
        out_prop.u32ValidFrameCount = 0;
        return;
    }
    let frames = in_prop.u32ValidFrameCount as usize;
    let samples = frames.saturating_mul(channels.max(1));
    if in_prop.pBuffer != out_prop.pBuffer && samples > 0 {
        ptr::copy_nonoverlapping(
            in_prop.pBuffer as *const f32,
            out_prop.pBuffer as *mut f32,
            samples,
        );
    }
    out_prop.u32ValidFrameCount = in_prop.u32ValidFrameCount;
    out_prop.u32BufferFlags = BUFFER_VALID;
}

// ---------------------------------------------------------------------------
// Registration properties
// ---------------------------------------------------------------------------

fn copy_wide(dst: &mut [u16; 256], text: &str) {
    let mut i = 0;
    for unit in text.encode_utf16() {
        if i + 1 >= dst.len() {
            break;
        }
        dst[i] = unit;
        i += 1;
    }
    dst[i] = 0;
}

fn registration_properties() -> APO_REG_PROPERTIES {
    let mut props = APO_REG_PROPERTIES {
        clsid: CLSID,
        Flags: APO_FLAG(APO_FLAG_DEFAULT.0 | APO_FLAG_INPLACE.0),
        u32MajorVersion: 1,
        u32MinorVersion: 0,
        u32MinInputConnections: 1,
        u32MaxInputConnections: 1,
        u32MinOutputConnections: 1,
        u32MaxOutputConnections: 1,
        u32MaxInstances: u32::MAX,
        u32NumAPOInterfaces: 1,
        iidAPOInterfaceList: [IAudioProcessingObject::IID],
        ..Default::default()
    };
    copy_wide(&mut props.szFriendlyName, "ApoStrip");
    copy_wide(&mut props.szCopyrightInfo, "AGPL-3.0-or-later");
    props
}

// ---------------------------------------------------------------------------
// Class factory and DLL exports
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Aggregation-aware COM wrapper
// ---------------------------------------------------------------------------
//
// audiodg activates APOs as COM aggregates: it passes a non-null outer unknown
// and first asks for IUnknown. The inner object must expose a non-delegating
// IUnknown to the outer, while the interface pointers handed to the host
// delegate AddRef/Release to the outer. The `#[implement]` object is not
// aggregatable, so it is wrapped in custom vtables. This mirrors the pattern
// used by EqualizerAPO and CBaseAudioProcessingObject.

#[repr(C)]
struct View {
    vtbl: *const c_void,
    owner: *mut AggApo,
}

struct AggApo {
    refs: AtomicU32,
    /// Outer unknown when aggregated; null means "use self_view".
    outer: *mut c_void,
    self_view: *mut View,
    apo_view: *mut View,
    cfg_view: *mut View,
    rt_view: *mut View,
    fx_view: *mut View,
    apo: IAudioProcessingObject,
    cfg: IAudioProcessingObjectConfiguration,
    rt: IAudioProcessingObjectRT,
}

impl AggApo {
    fn new(outer: *mut c_void) -> Option<Box<Self>> {
        let unknown: IUnknown = Apo::new().into();
        let apo: IAudioProcessingObject = unknown.cast().ok()?;
        let cfg: IAudioProcessingObjectConfiguration = unknown.cast().ok()?;
        let rt: IAudioProcessingObjectRT = unknown.cast().ok()?;

        let mut wrapper = Box::new(Self {
            refs: AtomicU32::new(1),
            outer,
            self_view: ptr::null_mut(),
            apo_view: ptr::null_mut(),
            cfg_view: ptr::null_mut(),
            rt_view: ptr::null_mut(),
            fx_view: ptr::null_mut(),
            apo,
            cfg,
            rt,
        });
        let owner = &mut *wrapper as *mut Self;
        // SAFETY: every view is heap allocated and points back at the boxed
        // wrapper, whose address does not change.
        wrapper.self_view = Box::into_raw(Box::new(View {
            vtbl: &ND_UNKNOWN_VTBL as *const _ as *const c_void,
            owner,
        }));
        wrapper.apo_view = Box::into_raw(Box::new(View {
            vtbl: &APO_VTBL as *const _ as *const c_void,
            owner,
        }));
        wrapper.cfg_view = Box::into_raw(Box::new(View {
            vtbl: &CFG_VTBL as *const _ as *const c_void,
            owner,
        }));
        wrapper.rt_view = Box::into_raw(Box::new(View {
            vtbl: &RT_VTBL as *const _ as *const c_void,
            owner,
        }));
        wrapper.fx_view = Box::into_raw(Box::new(View {
            vtbl: &DELEG_UNKNOWN_VTBL as *const _ as *const c_void,
            owner,
        }));
        Some(wrapper)
    }

    fn outer_ptr(&self) -> *mut c_void {
        if self.outer.is_null() {
            self.self_view as *mut c_void
        } else {
            self.outer
        }
    }
}

impl Drop for AggApo {
    fn drop(&mut self) {
        // SAFETY: each pointer came from Box::into_raw in `new` and is freed
        // exactly once here.
        unsafe {
            drop(Box::from_raw(self.self_view));
            drop(Box::from_raw(self.apo_view));
            drop(Box::from_raw(self.cfg_view));
            drop(Box::from_raw(self.rt_view));
            drop(Box::from_raw(self.fx_view));
        }
    }
}

unsafe fn owner_of(this: *mut c_void) -> *mut AggApo {
    // SAFETY: every `this` pointer is a `View` created by `AggApo::new`.
    unsafe { (*(this as *mut View)).owner }
}

unsafe fn inner_apo(wrapper: *mut AggApo) -> (*mut c_void, *const IAudioProcessingObject_Vtbl) {
    let raw = unsafe { (*wrapper).apo.as_raw() };
    // SAFETY: `raw` is a live COM interface pointer.
    let vtbl = unsafe { *(raw as *mut *const IAudioProcessingObject_Vtbl) };
    (raw, vtbl)
}

unsafe fn inner_cfg(
    wrapper: *mut AggApo,
) -> (*mut c_void, *const IAudioProcessingObjectConfiguration_Vtbl) {
    let raw = unsafe { (*wrapper).cfg.as_raw() };
    let vtbl = unsafe { *(raw as *mut *const IAudioProcessingObjectConfiguration_Vtbl) };
    (raw, vtbl)
}

unsafe fn inner_rt(wrapper: *mut AggApo) -> (*mut c_void, *const IAudioProcessingObjectRT_Vtbl) {
    let raw = unsafe { (*wrapper).rt.as_raw() };
    let vtbl = unsafe { *(raw as *mut *const IAudioProcessingObjectRT_Vtbl) };
    (raw, vtbl)
}

// --- non-delegating IUnknown (handed to the aggregating outer) --------------

unsafe extern "system" fn nd_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        if iid.is_null() || out.is_null() {
            return E_POINTER;
        }
        let wrapper = owner_of(this);
        let view = if *iid == IUnknown::IID {
            (*wrapper).self_view
        } else if *iid == IAudioProcessingObject::IID {
            (*wrapper).apo_view
        } else if *iid == IAudioProcessingObjectConfiguration::IID {
            (*wrapper).cfg_view
        } else if *iid == IAudioProcessingObjectRT::IID {
            (*wrapper).rt_view
        } else if *iid == IAudioSystemEffects::IID {
            (*wrapper).fx_view
        } else {
            *out = ptr::null_mut();
            return E_NOINTERFACE;
        };
        *out = view as *mut c_void;
        if *iid == IUnknown::IID {
            nd_add_ref(view as *mut c_void);
        } else {
            // Match the aggregation contract: references handed out for
            // non-IUnknown interfaces belong to the outer object.
            deleg_add_ref(view as *mut c_void);
        }
        S_OK
    }
}

unsafe extern "system" fn nd_add_ref(this: *mut c_void) -> u32 {
    unsafe {
        let wrapper = owner_of(this);
        (*wrapper).refs.fetch_add(1, Ordering::Relaxed) + 1
    }
}

unsafe extern "system" fn nd_release(this: *mut c_void) -> u32 {
    unsafe {
        let wrapper = owner_of(this);
        let remaining = (*wrapper).refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if remaining == 0 {
            drop(Box::from_raw(wrapper));
        }
        remaining
    }
}

// --- delegating IUnknown (used by the interface views) ----------------------

unsafe extern "system" fn deleg_query_interface(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let wrapper = owner_of(this);
        let outer = (*wrapper).outer_ptr();
        let vtbl = *(outer as *mut *const IUnknown_Vtbl);
        ((*vtbl).QueryInterface)(outer, iid, out)
    }
}

unsafe extern "system" fn deleg_add_ref(this: *mut c_void) -> u32 {
    unsafe {
        let wrapper = owner_of(this);
        let outer = (*wrapper).outer_ptr();
        let vtbl = *(outer as *mut *const IUnknown_Vtbl);
        ((*vtbl).AddRef)(outer)
    }
}

unsafe extern "system" fn deleg_release(this: *mut c_void) -> u32 {
    unsafe {
        let wrapper = owner_of(this);
        let outer = (*wrapper).outer_ptr();
        let vtbl = *(outer as *mut *const IUnknown_Vtbl);
        ((*vtbl).Release)(outer)
    }
}

// --- IAudioProcessingObject ------------------------------------------------

unsafe extern "system" fn apo_reset(this: *mut c_void) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).Reset)(raw)
    }
}

unsafe extern "system" fn apo_get_latency(this: *mut c_void, latency: *mut i64) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).GetLatency)(raw, latency)
    }
}

unsafe extern "system" fn apo_get_registration_properties(
    this: *mut c_void,
    properties: *mut *mut APO_REG_PROPERTIES,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).GetRegistrationProperties)(raw, properties)
    }
}

unsafe extern "system" fn apo_initialize(
    this: *mut c_void,
    cb_data: u32,
    data: *const u8,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).Initialize)(raw, cb_data, data)
    }
}

unsafe extern "system" fn apo_is_input_format_supported(
    this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    supported: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).IsInputFormatSupported)(raw, opposite, requested, supported)
    }
}

unsafe extern "system" fn apo_is_output_format_supported(
    this: *mut c_void,
    opposite: *mut c_void,
    requested: *mut c_void,
    supported: *mut *mut c_void,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).IsOutputFormatSupported)(raw, opposite, requested, supported)
    }
}

unsafe extern "system" fn apo_input_channel_count(
    this: *mut c_void,
    channels: *mut u32,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_apo(owner_of(this));
        ((*vtbl).GetInputChannelCount)(raw, channels)
    }
}

// --- IAudioProcessingObjectConfiguration -----------------------------------

unsafe extern "system" fn cfg_lock_for_process(
    this: *mut c_void,
    num_input: u32,
    inputs: *const *const APO_CONNECTION_DESCRIPTOR,
    num_output: u32,
    outputs: *const *const APO_CONNECTION_DESCRIPTOR,
) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_cfg(owner_of(this));
        ((*vtbl).LockForProcess)(raw, num_input, inputs, num_output, outputs)
    }
}

unsafe extern "system" fn cfg_unlock_for_process(this: *mut c_void) -> HRESULT {
    unsafe {
        let (raw, vtbl) = inner_cfg(owner_of(this));
        ((*vtbl).UnlockForProcess)(raw)
    }
}

// --- IAudioProcessingObjectRT ----------------------------------------------

unsafe extern "system" fn rt_apo_process(
    this: *mut c_void,
    num_input: u32,
    inputs: *const *const APO_CONNECTION_PROPERTY,
    num_output: u32,
    outputs: *mut *mut APO_CONNECTION_PROPERTY,
) {
    unsafe {
        let (raw, vtbl) = inner_rt(owner_of(this));
        ((*vtbl).APOProcess)(raw, num_input, inputs, num_output, outputs)
    }
}

unsafe extern "system" fn rt_calc_input_frames(this: *mut c_void, output_frames: u32) -> u32 {
    unsafe {
        let (raw, vtbl) = inner_rt(owner_of(this));
        ((*vtbl).CalcInputFrames)(raw, output_frames)
    }
}

unsafe extern "system" fn rt_calc_output_frames(this: *mut c_void, input_frames: u32) -> u32 {
    unsafe {
        let (raw, vtbl) = inner_rt(owner_of(this));
        ((*vtbl).CalcOutputFrames)(raw, input_frames)
    }
}

const ND_UNKNOWN_VTBL: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: nd_query_interface,
    AddRef: nd_add_ref,
    Release: nd_release,
};

const DELEG_UNKNOWN_VTBL: IUnknown_Vtbl = IUnknown_Vtbl {
    QueryInterface: deleg_query_interface,
    AddRef: deleg_add_ref,
    Release: deleg_release,
};

const APO_VTBL: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: DELEG_UNKNOWN_VTBL,
    Reset: apo_reset,
    GetLatency: apo_get_latency,
    GetRegistrationProperties: apo_get_registration_properties,
    Initialize: apo_initialize,
    IsInputFormatSupported: apo_is_input_format_supported,
    IsOutputFormatSupported: apo_is_output_format_supported,
    GetInputChannelCount: apo_input_channel_count,
};

const CFG_VTBL: IAudioProcessingObjectConfiguration_Vtbl =
    IAudioProcessingObjectConfiguration_Vtbl {
        base__: DELEG_UNKNOWN_VTBL,
        LockForProcess: cfg_lock_for_process,
        UnlockForProcess: cfg_unlock_for_process,
    };

const RT_VTBL: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl {
    base__: DELEG_UNKNOWN_VTBL,
    APOProcess: rt_apo_process,
    CalcInputFrames: rt_calc_input_frames,
    CalcOutputFrames: rt_calc_output_frames,
};

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        unsafe {
            if riid.is_null() || ppv.is_null() {
                return Err(E_POINTER.into());
            }
            let outer_raw = if outer.is_null() {
                ptr::null_mut()
            } else {
                // Aggregation only supports an IUnknown request; the outer
                // then queries the APO interfaces through the inner unknown.
                if *riid != IUnknown::IID {
                    return Err(E_NOINTERFACE.into());
                }
                outer.ok()?.as_raw()
            };
            *ppv = ptr::null_mut();
            let wrapper =
                AggApo::new(outer_raw).ok_or_else(|| windows::core::Error::from(E_UNEXPECTED))?;
            let raw = Box::into_raw(wrapper);
            let hr = nd_query_interface((*raw).self_view as *mut c_void, riid, ppv);
            nd_release((*raw).self_view as *mut c_void);
            hr.ok()
        }
    }

    fn LockServer(&self, lock: windows::core::BOOL) -> windows::core::Result<()> {
        if lock.as_bool() {
            SERVER_LOCKS.fetch_add(1, Ordering::Relaxed);
        } else {
            // `LockServer(FALSE)` is only issued for a matching `TRUE`.
            SERVER_LOCKS.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers per the `DllGetClassObject` contract.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        *ppv = ptr::null_mut();
        if *rclsid != CLSID {
            return CLASS_E_CLASSNOTAVAILABLE_HR;
        }
        let factory: IClassFactory = Factory.into();
        factory.query(riid, ppv)
    }));
    match result {
        Ok(hr) => hr,
        Err(_) => E_UNEXPECTED,
    }
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if LIVE.load(Ordering::Acquire) == 0 && SERVER_LOCKS.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clsid_matches_registry_string() {
        let text = format!(
            "{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            CLSID.data1,
            CLSID.data2,
            CLSID.data3,
            CLSID.data4[0],
            CLSID.data4[1],
            CLSID.data4[2],
            CLSID.data4[3],
            CLSID.data4[4],
            CLSID.data4[5],
            CLSID.data4[6],
            CLSID.data4[7],
        );
        assert_eq!(text, shared::APO_CLSID_STR);
    }

    #[test]
    fn registration_properties_are_stable() {
        let props = registration_properties();
        assert_eq!(props.clsid, CLSID);
        assert_eq!(props.u32NumAPOInterfaces, 1);
        assert_eq!(props.iidAPOInterfaceList[0], IAudioProcessingObject::IID);
        assert_eq!(props.Flags.0 & APO_FLAG_INPLACE.0, APO_FLAG_INPLACE.0);
    }

    #[test]
    fn log_ring_wraps_without_overwriting_unread_records() {
        let ring = LogRing::new();
        for i in 0..(LOG_CAP + 10) {
            ring.push(i as u32, i as u32);
        }
        let mut count = 0;
        while ring.pop().is_some() {
            count += 1;
        }
        assert_eq!(count, LOG_CAP as usize);
        assert_eq!(ring.dropped.load(Ordering::Relaxed), 10);
    }

    #[test]
    fn log_ring_is_fifo() {
        let ring = LogRing::new();
        ring.push(1, 10);
        ring.push(2, 20);
        assert_eq!(ring.pop(), Some((1u64 << 32) | 10));
        assert_eq!(ring.pop(), Some((2u64 << 32) | 20));
        assert_eq!(ring.pop(), None);
    }
}
