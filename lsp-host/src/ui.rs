//! UI side of the host: load `lsp-plugins-lv2ui.dll`, create one native LSP
//! window per plugin, and pump its idle interface.
//!
//! The DSP and the UI must live in the same process because the LSP UI takes
//! the `instance-access` pointer to the DSP wrapper for its meter/graph mesh.

use std::ffi::{c_char, c_void, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use lsp_meta::PluginMeta;
use windows::Win32::Foundation::HWND;

use crate::dsp::DynamicLibrary;
use crate::lv2::{
    LV2UI_Controller, LV2UI_Descriptor, LV2UI_Handle, LV2UI_Widget, LV2UI_Write_Function,
    LV2_Feature, LV2_OPTIONS__options, LV2_OPTIONS__sampleRate, LV2_Options_Option, LV2_UI_Idle,
    LV2_UI_Resize, LV2_UI__idleInterface, LV2_UI__parent, LV2_UI__resize, LV2_UI__scaleFactor,
    LV2_UI__updateRate, LV2_URID_Map, LV2_URID__map, ATOM__FLOAT, ATOM__INT, LV2_INSTANCE_ACCESS,
    LV2_OPTIONS_INSTANCE,
};
use crate::urid::UridMap;
use crate::HostError;

type UiDescriptorFn = unsafe extern "C" fn(u32) -> *const LV2UI_Descriptor;

pub struct UiLibrary {
    #[allow(dead_code)]
    lib: Arc<DynamicLibrary>,
    descriptor: UiDescriptorFn,
}

impl UiLibrary {
    pub fn load(path: &std::path::Path) -> Result<Arc<Self>, HostError> {
        let lib = Arc::new(DynamicLibrary::load(path)?);
        let symbol = lib
            .symbol("lv2ui_descriptor")
            .ok_or_else(|| HostError::new("lv2ui_descriptor", "symbol not found"))?;
        let descriptor: UiDescriptorFn = unsafe { std::mem::transmute(symbol) };
        Ok(Arc::new(Self { lib, descriptor }))
    }

    pub fn descriptors(&self) -> Vec<&'static LV2UI_Descriptor> {
        let mut result = Vec::new();
        for index in 0.. {
            let desc = unsafe { (self.descriptor)(index) };
            if desc.is_null() {
                break;
            }
            result.push(unsafe { &*desc });
            if result.len() > 512 {
                break;
            }
        }
        result
    }

    pub fn find(&self, uri: &str) -> Option<&'static LV2UI_Descriptor> {
        self.descriptors()
            .into_iter()
            .find(|desc| unsafe { cstr(desc.uri) } == uri)
    }

    pub fn descriptor_count(&self) -> usize {
        self.descriptors().len()
    }
}

unsafe fn cstr(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// LSP keeps its global UI configuration and its "last shown version" marker in
/// `%LOCALAPPDATA%\lsp-plugins`.  If that directory is missing, LSP cannot
/// create `lsp-plugins.cfg`/`lsp-plugins.lock`, so the post-update greeting is
/// shown every time a UI is opened.
pub fn lsp_config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })?;
    Some(base.join("lsp-plugins"))
}

/// Create the directory LSP needs before any UI is instantiated.
pub fn ensure_lsp_config_dir() -> std::io::Result<PathBuf> {
    let dir = lsp_config_dir()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no LOCALAPPDATA"))?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Pre-seed LSP's `last_version` marker for the bundled package version.
///
/// LSP shows its post-update donation greeting once per package version.  The
/// controller bundles LSP itself, so it can record the version before opening
/// the UIs and avoid four copies of the greeting on first launch.  Other keys
/// in the global LSP config are preserved.
pub fn seed_lsp_last_version(version: &str) -> std::io::Result<()> {
    let dir = ensure_lsp_config_dir()?;
    let path = dir.join("lsp-plugins.cfg");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let key = "lsp_plugins_version";
    let line = format!("{key} = \"{version}\"");
    let mut out = String::with_capacity(text.len() + line.len() + 2);
    let mut replaced = false;
    for existing in text.lines() {
        let trimmed = existing.trim_start();
        if trimmed.starts_with(key)
            && (trimmed[key.len()..].starts_with(' ')
                || trimmed[key.len()..].starts_with('=')
                || trimmed[key.len()..].starts_with('\t'))
        {
            out.push_str(&line);
            replaced = true;
        } else {
            out.push_str(existing);
        }
        out.push('\n');
    }
    if !replaced {
        out.push_str(&line);
        out.push('\n');
    }
    std::fs::write(path, out)
}

#[derive(Debug, Clone)]
pub struct UiPortWrite {
    pub port: u32,
    pub format: u32,
    pub data: Vec<u8>,
}

impl UiPortWrite {
    pub fn as_f32(&self) -> Option<f32> {
        if self.format == 0 && self.data.len() == 4 {
            Some(f32::from_ne_bytes([
                self.data[0],
                self.data[1],
                self.data[2],
                self.data[3],
            ]))
        } else {
            None
        }
    }
}

#[derive(Default)]
pub struct UiCallbacks {
    writes: Mutex<Vec<UiPortWrite>>,
}

impl UiCallbacks {
    pub fn drain(&self) -> Vec<UiPortWrite> {
        let mut writes = self.writes.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *writes)
    }

    fn push(&self, port: u32, format: u32, data: &[u8]) {
        let mut writes = self.writes.lock().unwrap_or_else(|e| e.into_inner());
        // A UI that is being torn down can emit a burst; cap it so a stuck
        // callback cannot grow without bound.
        if writes.len() < 4096 {
            writes.push(UiPortWrite {
                port,
                format,
                data: data.to_vec(),
            });
        }
    }
}

unsafe extern "C" fn write_callback(
    controller: LV2UI_Controller,
    port_index: u32,
    buffer_size: u32,
    format: u32,
    buffer: *const c_void,
) {
    if controller.is_null() {
        return;
    }
    let callbacks = &*(controller as *const UiCallbacks);
    let data = if buffer.is_null() || buffer_size == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(buffer as *const u8, buffer_size as usize) }
    };
    callbacks.push(port_index, format, data);
}

struct ResizeState {
    width: AtomicI32,
    height: AtomicI32,
}

impl ResizeState {
    fn new() -> Self {
        Self {
            width: AtomicI32::new(0),
            height: AtomicI32::new(0),
        }
    }
}

unsafe extern "C" fn resize_callback(handle: *mut c_void, width: i32, height: i32) -> i32 {
    if handle.is_null() {
        return 1;
    }
    let state = &*(handle as *const ResizeState);
    state.width.store(width, Ordering::Release);
    state.height.store(height, Ordering::Release);
    1
}

#[repr(C)]
struct UiOptionValues {
    max_block: i32,
    sample_rate: f32,
    update_rate: f32,
    scale: f32,
}

#[allow(dead_code)]
struct UiFeatures {
    map: Arc<UridMap>,
    map_handle: Box<LV2_URID_Map>,
    values: Box<UiOptionValues>,
    options: Box<[LV2_Options_Option; 5]>,
    resize: Box<LV2_UI_Resize>,
    features: Vec<LV2_Feature>,
    ptrs: Vec<*const LV2_Feature>,
    strings: Vec<CString>,
}

impl UiFeatures {
    #[allow(clippy::too_many_arguments)]
    fn new(
        map: Arc<UridMap>,
        sample_rate: f64,
        max_block: usize,
        update_rate: f32,
        scale: f32,
        parent: Option<HWND>,
        dsp_handle: *mut c_void,
        resize: Box<LV2_UI_Resize>,
    ) -> Self {
        let map_handle = Box::new(map.as_ffi());
        let values = Box::new(UiOptionValues {
            max_block: max_block.max(1) as i32,
            sample_rate: sample_rate as f32,
            update_rate,
            scale,
        });
        let int_type = map.map(ATOM__INT);
        let float_type = map.map(ATOM__FLOAT);
        let option = |key: u32, type_: u32, size: u32, value: *const c_void| LV2_Options_Option {
            context: LV2_OPTIONS_INSTANCE,
            subject: 0,
            key,
            size,
            type_,
            value,
        };
        let options = Box::new([
            option(
                map.map("http://lv2plug.in/ns/ext/buf-size#maxBlockLength"),
                int_type,
                std::mem::size_of::<i32>() as u32,
                &values.max_block as *const i32 as *const c_void,
            ),
            option(
                map.map(LV2_OPTIONS__sampleRate),
                float_type,
                std::mem::size_of::<f32>() as u32,
                &values.sample_rate as *const f32 as *const c_void,
            ),
            option(
                map.map(LV2_UI__updateRate),
                float_type,
                std::mem::size_of::<f32>() as u32,
                &values.update_rate as *const f32 as *const c_void,
            ),
            option(
                map.map(LV2_UI__scaleFactor),
                float_type,
                std::mem::size_of::<f32>() as u32,
                &values.scale as *const f32 as *const c_void,
            ),
            LV2_Options_Option {
                context: 0,
                subject: 0,
                key: 0,
                size: 0,
                type_: 0,
                value: std::ptr::null(),
            },
        ]);

        let mut strings = Vec::new();
        let mut features = Vec::new();
        push_feature(
            &mut strings,
            &mut features,
            LV2_URID__map,
            &*map_handle as *const LV2_URID_Map as *mut c_void,
        );
        push_feature(
            &mut strings,
            &mut features,
            LV2_OPTIONS__options,
            options.as_ptr() as *mut c_void,
        );
        push_feature(&mut strings, &mut features, LV2_INSTANCE_ACCESS, dsp_handle);
        if let Some(parent) = parent {
            push_feature(&mut strings, &mut features, LV2_UI__parent, parent.0);
        }
        push_feature(
            &mut strings,
            &mut features,
            LV2_UI__resize,
            &*resize as *const LV2_UI_Resize as *mut c_void,
        );

        let mut ptrs: Vec<*const LV2_Feature> = features.iter().map(|f| f as *const _).collect();
        ptrs.push(std::ptr::null());
        Self {
            map,
            map_handle,
            values,
            options,
            resize,
            features,
            ptrs,
            strings,
        }
    }

    fn as_ptr(&self) -> *const *const LV2_Feature {
        self.ptrs.as_ptr()
    }
}

fn push_feature(
    strings: &mut Vec<CString>,
    features: &mut Vec<LV2_Feature>,
    uri: &str,
    data: *mut c_void,
) {
    let c = CString::new(uri).unwrap();
    strings.push(c);
    features.push(LV2_Feature {
        uri: strings.last().unwrap().as_ptr(),
        data,
    });
}

pub struct UiInstance {
    _lib: Arc<UiLibrary>,
    _features: UiFeatures,
    desc: &'static LV2UI_Descriptor,
    handle: LV2UI_Handle,
    widget: HWND,
    idle: Option<unsafe extern "C" fn(LV2UI_Handle) -> i32>,
    callbacks: Arc<UiCallbacks>,
    resize: Box<ResizeState>,
}

impl UiInstance {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        lib: Arc<UiLibrary>,
        meta: &'static PluginMeta,
        dsp_handle: *mut c_void,
        map: Arc<UridMap>,
        sample_rate: u32,
        max_block: usize,
        parent: Option<HWND>,
        bundle_path: &std::path::Path,
    ) -> Result<Self, HostError> {
        // LSP cannot persist its "greeting shown for version X" marker unless
        // this directory exists; without it the update notification appears
        // every time a UI is opened.
        if let Err(error) = ensure_lsp_config_dir() {
            eprintln!("lsp-host: could not create the LSP config directory: {error}");
        }
        let desc = lib
            .find(meta.ui_uri)
            .ok_or_else(|| HostError::new("ui descriptor", format!("{} not found", meta.ui_uri)))?;
        let instantiate = desc
            .instantiate
            .ok_or_else(|| HostError::new("ui instantiate", "missing entry point"))?;
        let callbacks = Arc::new(UiCallbacks::default());
        let resize_state = Box::new(ResizeState::new());
        let resize = Box::new(LV2_UI_Resize {
            handle: &*resize_state as *const ResizeState as *mut c_void,
            ui_resize: Some(resize_callback),
        });
        let features = UiFeatures::new(
            map,
            sample_rate as f64,
            max_block,
            30.0,
            1.0,
            parent,
            dsp_handle,
            resize,
        );
        let bundle = CString::new(bundle_path.to_string_lossy().as_bytes())
            .map_err(|_| HostError::new("ui bundle", "interior NUL"))?;
        let plugin_uri =
            CString::new(meta.uri).map_err(|_| HostError::new("plugin uri", "interior NUL"))?;

        let mut widget: LV2UI_Widget = std::ptr::null_mut();
        let handle = unsafe {
            instantiate(
                desc,
                plugin_uri.as_ptr(),
                bundle.as_ptr(),
                Some(write_callback as LV2UI_Write_Function),
                Arc::as_ptr(&callbacks) as LV2UI_Controller,
                &mut widget,
                features.as_ptr(),
            )
        };
        if handle.is_null() {
            return Err(HostError::new("ui instantiate", "returned NULL"));
        }

        let idle = unsafe {
            desc.extension_data.map(|f| {
                let uri = CString::new(LV2_UI__idleInterface).unwrap();
                let ptr = f(uri.as_ptr()) as *const LV2_UI_Idle;
                if ptr.is_null() {
                    None
                } else {
                    (*ptr).idle
                }
            })
        }
        .flatten();

        Ok(Self {
            _lib: lib,
            _features: features,
            desc,
            handle,
            widget: HWND(widget),
            idle,
            callbacks,
            resize: resize_state,
        })
    }

    pub fn widget(&self) -> HWND {
        self.widget
    }

    pub fn idle(&self) -> i32 {
        match self.idle {
            Some(idle) => unsafe { idle(self.handle) },
            None => 0,
        }
    }

    fn port_event(&self, port: u32, size: u32, format: u32, data: *const c_void) {
        if let Some(event) = self.desc.port_event {
            unsafe { event(self.handle, port, size, format, data) };
        }
    }

    pub fn port_event_float(&self, port: u32, value: f32) {
        self.port_event(port, 4, 0, &value as *const f32 as *const c_void);
    }

    pub fn drain_writes(&self) -> Vec<UiPortWrite> {
        self.callbacks.drain()
    }

    /// Requested size reported through `ui:resize`; `None` when the UI has not
    /// asked for a resize yet.
    pub fn requested_size(&self) -> Option<(i32, i32)> {
        let w = self.resize.width.load(Ordering::Acquire);
        let h = self.resize.height.load(Ordering::Acquire);
        if w > 0 && h > 0 {
            Some((w, h))
        } else {
            None
        }
    }
}

impl Drop for UiInstance {
    fn drop(&mut self) {
        if let Some(cleanup) = self.desc.cleanup {
            unsafe { cleanup(self.handle) };
        }
    }
}
