//! DSP side of the host: load the LSP LV2 DLL, create the four plugins, and
//! run them as a block chain.

use std::ffi::{c_char, c_void, CString};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;

use lsp_meta::{PluginKind, PluginMeta, PortKind};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

use crate::lv2::{
    LV2_Atom, LV2_BUF_SIZE__maxBlockLength, LV2_Descriptor, LV2_Feature, LV2_Handle,
    LV2_OPTIONS__options, LV2_OPTIONS__sampleRate, LV2_Options_Option, LV2_UI__scaleFactor,
    LV2_UI__updateRate, LV2_URID_Map, LV2_URID__map, ATOM__FLOAT, ATOM__INT, ATOM__SEQUENCE,
    LV2_OPTIONS_INSTANCE,
};
use crate::urid::UridMap;
use crate::HostError;

pub struct DynamicLibrary {
    handle: HMODULE,
}

impl DynamicLibrary {
    pub fn load(path: &Path) -> Result<Self, HostError> {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR requires an absolute path; a
        // relative path returns ERROR_INVALID_PARAMETER.
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe {
            LoadLibraryExW(
                PCWSTR(wide.as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|e| HostError::win("LoadLibraryExW", e))?;
        Ok(Self { handle })
    }

    pub fn symbol(&self, name: &str) -> Option<*mut c_void> {
        let name = CString::new(name).ok()?;
        let proc = unsafe {
            GetProcAddress(
                self.handle,
                windows::core::PCSTR(name.as_ptr() as *const u8),
            )
        }?;
        Some(proc as *mut c_void)
    }
}

impl Drop for DynamicLibrary {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.handle);
        }
    }
}

type DescriptorFn = unsafe extern "C" fn(u32) -> *const LV2_Descriptor;

pub struct Lv2Library {
    #[allow(dead_code)]
    lib: Arc<DynamicLibrary>,
    descriptor: DescriptorFn,
}

impl Lv2Library {
    pub fn load(path: &Path) -> Result<Arc<Self>, HostError> {
        let lib = Arc::new(DynamicLibrary::load(path)?);
        let symbol = lib
            .symbol("lv2_descriptor")
            .ok_or_else(|| HostError::new("lv2_descriptor", "symbol not found"))?;
        let descriptor: DescriptorFn = unsafe { std::mem::transmute(symbol) };
        Ok(Arc::new(Self { lib, descriptor }))
    }

    pub fn descriptors(&self) -> Vec<&'static LV2_Descriptor> {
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

    pub fn find(&self, uri: &str) -> Option<&'static LV2_Descriptor> {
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

#[repr(C)]
struct OptionValues {
    max_block: i32,
    sample_rate: f32,
    update_rate: f32,
    scale: f32,
}

/// Host features shared by the DSP and UI instances.
#[allow(dead_code)]
pub struct HostFeatures {
    pub map: Arc<UridMap>,
    map_handle: Box<LV2_URID_Map>,
    values: Box<OptionValues>,
    options: Box<[LV2_Options_Option; 5]>,
    features: Vec<LV2_Feature>,
    ptrs: Vec<*const LV2_Feature>,
    _strings: Vec<CString>,
}

impl HostFeatures {
    pub fn new(
        map: Arc<UridMap>,
        sample_rate: f64,
        max_block: usize,
        update_rate: f32,
        scale: f32,
    ) -> Self {
        let map_handle = Box::new(map.as_ffi());
        let values = Box::new(OptionValues {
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
                map.map(LV2_BUF_SIZE__maxBlockLength),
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
        if std::env::var_os("LSP_HOST_NO_OPTIONS").is_none() {
            push_feature(
                &mut strings,
                &mut features,
                LV2_OPTIONS__options,
                options.as_ptr() as *mut c_void,
            );
            push_feature(
                &mut strings,
                &mut features,
                "http://lv2plug.in/ns/ext/buf-size#boundedBlockLength",
                std::ptr::null_mut(),
            );
        }

        let mut ptrs: Vec<*const LV2_Feature> = features.iter().map(|f| f as *const _).collect();
        ptrs.push(std::ptr::null());
        Self {
            map,
            map_handle,
            values,
            options,
            features,
            ptrs,
            _strings: strings,
        }
    }

    pub fn features_ptr(&self) -> *const *const LV2_Feature {
        self.ptrs.as_ptr()
    }

    pub fn map_handle_ptr(&self) -> *mut LV2_URID_Map {
        &*self.map_handle as *const LV2_URID_Map as *mut LV2_URID_Map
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

enum PortBuffer {
    // LSP uses `float*` for every LV2 control port, including ports the TTL
    // tags `lv2:integer`.  Allocating an int32 buffer makes nonzero enums read
    // as denormal floats (and silently become zero).
    Float(Box<f32>),
    Atom(AtomBuffer),
}

struct AtomBuffer {
    data: Box<[u8]>,
    #[allow(dead_code)]
    size: u32,
}

pub struct Plugin {
    _lib: Arc<Lv2Library>,
    _features: HostFeatures,
    desc: &'static LV2_Descriptor,
    handle: LV2_Handle,
    meta: &'static PluginMeta,
    channels: usize,
    max_frames: usize,
    sample_rate: u32,
    buffers: Vec<Option<PortBuffer>>,
    audio_in_indices: Vec<u32>,
    audio_out_indices: Vec<u32>,
    in_planar: Vec<Vec<f32>>,
    out_planar: Vec<Vec<f32>>,
    latency: u64,
}

impl Plugin {
    pub fn new(
        lib: Arc<Lv2Library>,
        meta: &'static PluginMeta,
        sample_rate: u32,
        channels: usize,
        max_frames: usize,
        bundle_path: &Path,
    ) -> Result<Self, HostError> {
        let desc = lib
            .find(meta.uri)
            .ok_or_else(|| HostError::new("descriptor", format!("{} not found", meta.uri)))?;
        let map = Arc::new(UridMap::new());
        //
        // The map must be shared with the UI.  The caller can ask the plugin
        // for it after construction; see `urid_map()`.
        let features = HostFeatures::new(map, sample_rate as f64, max_frames.max(1), 30.0, 1.0);
        let bundle = CString::new(bundle_path.to_string_lossy().as_bytes())
            .map_err(|_| HostError::new("bundle", "interior NUL"))?;
        let instantiate = desc
            .instantiate
            .ok_or_else(|| HostError::new("instantiate", "missing entry point"))?;
        let trace = std::env::var_os("LSP_HOST_TRACE").is_some();
        if trace {
            eprintln!(
                "  [host] map cb={:?} handle={:?}",
                features.map_handle.map, features.map_handle.handle
            );
            for (i, feature) in features.features.iter().enumerate() {
                let uri = if feature.uri.is_null() {
                    "(null)".to_string()
                } else {
                    unsafe { std::ffi::CStr::from_ptr(feature.uri) }
                        .to_string_lossy()
                        .into_owned()
                };
                eprintln!("  [host] feature {i}: {uri} data={:?}", feature.data);
            }
            eprintln!("  [host] features ptr {:p}", features.ptrs.as_ptr());
        }
        if trace {
            eprintln!("  [host] instantiate {}", meta.uri);
        }
        let handle = unsafe {
            instantiate(
                desc,
                sample_rate as f64,
                bundle.as_ptr(),
                features.features_ptr(),
            )
        };
        if trace {
            eprintln!("  [host] instantiate -> {handle:?}");
        }
        if handle.is_null() {
            return Err(HostError::new(
                "instantiate",
                format!("{} returned NULL", meta.uri),
            ));
        }

        let audio_inputs = meta.audio_inputs().count();
        let audio_outputs = meta.audio_outputs().count();
        if audio_inputs != channels || audio_outputs != channels {
            unsafe {
                if let Some(cleanup) = desc.cleanup {
                    cleanup(handle);
                }
            }
            return Err(HostError::new(
                "audio ports",
                format!(
                    "{} has {audio_inputs}/{audio_outputs} audio ports, expected {channels}/{channels}",
                    meta.uri
                ),
            ));
        }

        let mut plugin = Self {
            _lib: lib,
            _features: features,
            desc,
            handle,
            meta,
            channels,
            max_frames: max_frames.max(1),
            sample_rate,
            buffers: (0..=meta.max_index()).map(|_| None).collect(),
            audio_in_indices: Vec::new(),
            audio_out_indices: Vec::new(),
            in_planar: (0..channels)
                .map(|_| vec![0.0; max_frames.max(1)])
                .collect(),
            out_planar: (0..channels)
                .map(|_| vec![0.0; max_frames.max(1)])
                .collect(),
            latency: 0,
        };

        for port in meta.ports {
            if trace {
                eprintln!(
                    "  [host] port {} {} {:?}",
                    port.index, port.symbol, port.kind
                );
            }
            match port.kind {
                PortKind::Audio => {
                    if port.is_audio_input() {
                        let ch = plugin.audio_in_indices.len();
                        plugin.audio_in_indices.push(port.index);
                        let ptr = plugin.in_planar[ch].as_mut_ptr() as *mut c_void;
                        plugin.connect(port.index, ptr);
                    } else if port.is_audio_output() {
                        let ch = plugin.audio_out_indices.len();
                        plugin.audio_out_indices.push(port.index);
                        let ptr = plugin.out_planar[ch].as_mut_ptr() as *mut c_void;
                        plugin.connect(port.index, ptr);
                    }
                }
                PortKind::Control => {
                    let buffer = PortBuffer::Float(Box::new(port.default));
                    plugin.connect_buffer(port.index, buffer);
                }
                PortKind::Atom => {
                    let size = port.atom.map(|a| a.min_size).unwrap_or(8).max(8) as usize;
                    let mut data = vec![0u8; size].into_boxed_slice();
                    // An empty LV2 atom sequence: size = 0, type = atom:Sequence.
                    let atom = LV2_Atom {
                        size: 0,
                        type_: plugin._features.map.map(ATOM__SEQUENCE),
                    };
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            &atom as *const LV2_Atom as *const u8,
                            data.as_mut_ptr(),
                            std::mem::size_of::<LV2_Atom>(),
                        );
                    }
                    plugin.connect_buffer(
                        port.index,
                        PortBuffer::Atom(AtomBuffer {
                            data,
                            size: size as u32,
                        }),
                    );
                }
            }
        }

        if let Some(activate) = desc.activate {
            unsafe { activate(handle) };
        }
        Ok(plugin)
    }

    fn connect(&mut self, index: u32, ptr: *mut c_void) {
        if let Some(connect) = self.desc.connect_port {
            unsafe { connect(self.handle, index, ptr) };
        }
    }

    fn connect_buffer(&mut self, index: u32, buffer: PortBuffer) {
        let ptr = match &buffer {
            PortBuffer::Float(v) => &**v as *const f32 as *mut c_void,
            PortBuffer::Atom(a) => a.data.as_ptr() as *mut c_void,
        };
        self.buffers[index as usize] = Some(buffer);
        self.connect(index, ptr);
    }

    pub fn meta(&self) -> &'static PluginMeta {
        self.meta
    }

    pub fn handle(&self) -> LV2_Handle {
        self.handle
    }

    pub fn urid_map(&self) -> Arc<UridMap> {
        self._features.map.clone()
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn set_port(&mut self, symbol: &str, value: f32) -> bool {
        let mut found = false;
        for port in self.meta.ports {
            if port.symbol != symbol {
                continue;
            }
            if let Some(Some(PortBuffer::Float(v))) = self.buffers.get_mut(port.index as usize) {
                **v = value;
                found = true;
            }
        }
        found
    }

    pub fn port_value(&self, symbol: &str) -> Option<f32> {
        let port = self.meta.port(symbol)?;
        match self.buffers.get(port.index as usize)?.as_ref()? {
            PortBuffer::Float(v) => Some(**v),
            PortBuffer::Atom(_) => None,
        }
    }

    pub fn latency_samples(&self) -> u64 {
        self.latency
    }

    pub fn process_planar(
        &mut self,
        input: &[Vec<f32>],
        output: &mut [Vec<f32>],
        frames: usize,
    ) -> Result<(), HostError> {
        if frames > self.max_frames {
            return Err(HostError::new(
                "process",
                format!("{frames} frames exceeds max {}", self.max_frames),
            ));
        }
        if input.len() != self.channels || output.len() != self.channels {
            return Err(HostError::new("process", "channel count mismatch"));
        }
        for ch in 0..self.channels {
            self.in_planar[ch][..frames].copy_from_slice(&input[ch][..frames]);
            self.out_planar[ch][..frames].fill(0.0);
        }
        let run = self
            .desc
            .run
            .ok_or_else(|| HostError::new("run", "missing entry point"))?;
        unsafe { run(self.handle, frames as u32) };
        for ch in 0..self.channels {
            output[ch][..frames].copy_from_slice(&self.out_planar[ch][..frames]);
        }
        if let Some(port) = self.meta.latency_port() {
            if let Some(slot) = self.buffers.get(port.index as usize) {
                self.latency = match slot {
                    Some(PortBuffer::Float(v)) => (**v).max(0.0).round() as u64,
                    _ => self.latency,
                };
            }
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        unsafe {
            if let Some(deactivate) = self.desc.deactivate {
                deactivate(self.handle);
            }
            if let Some(activate) = self.desc.activate {
                activate(self.handle);
            }
        }
        self.latency = 0;
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        unsafe {
            if let Some(deactivate) = self.desc.deactivate {
                deactivate(self.handle);
            }
            if let Some(cleanup) = self.desc.cleanup {
                cleanup(self.handle);
            }
        }
    }
}

pub struct Chain {
    plugins: Vec<Plugin>,
    channels: usize,
    max_frames: usize,
    sample_rate: u32,
    buf_a: Vec<Vec<f32>>,
    buf_b: Vec<Vec<f32>>,
}

impl Chain {
    pub fn new(
        lib: Arc<Lv2Library>,
        sample_rate: u32,
        channels: usize,
        max_frames: usize,
        bundle_path: &Path,
    ) -> Result<Self, HostError> {
        let mut plugins = Vec::with_capacity(4);
        for meta in lsp_meta::chain(channels) {
            plugins.push(Plugin::new(
                lib.clone(),
                meta,
                sample_rate,
                channels,
                max_frames,
                bundle_path,
            )?);
        }
        Ok(Self {
            plugins,
            channels,
            max_frames: max_frames.max(1),
            sample_rate,
            buf_a: (0..channels)
                .map(|_| vec![0.0; max_frames.max(1)])
                .collect(),
            buf_b: (0..channels)
                .map(|_| vec![0.0; max_frames.max(1)])
                .collect(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }

    pub fn plugin(&self, kind: PluginKind) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.meta.kind == kind)
    }

    pub fn plugin_mut(&mut self, kind: PluginKind) -> Option<&mut Plugin> {
        self.plugins.iter_mut().find(|p| p.meta.kind == kind)
    }

    pub fn set_port(&mut self, kind: PluginKind, symbol: &str, value: f32) -> bool {
        self.plugin_mut(kind)
            .map(|p| p.set_port(symbol, value))
            .unwrap_or(false)
    }

    pub fn latency_samples(&self) -> u64 {
        self.plugins.iter().map(|p| p.latency_samples()).sum()
    }

    pub fn latency_100ns(&self) -> i64 {
        (self.latency_samples() as i128 * 10_000_000 / self.sample_rate.max(1) as i128) as i64
    }

    pub fn process(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
    ) -> Result<(), HostError> {
        if frames > self.max_frames {
            return Err(HostError::new(
                "process",
                format!("{frames} frames exceeds max {}", self.max_frames),
            ));
        }
        let needed = frames * self.channels;
        if input.len() < needed || output.len() < needed {
            return Err(HostError::new("process", "buffer too small"));
        }
        for ch in 0..self.channels {
            for frame in 0..frames {
                let sample = input[frame * self.channels + ch];
                self.buf_a[ch][frame] = if sample.is_finite() { sample } else { 0.0 };
                self.buf_b[ch][frame] = 0.0;
            }
        }
        for plugin in &mut self.plugins {
            plugin.process_planar(&self.buf_a, &mut self.buf_b, frames)?;
            std::mem::swap(&mut self.buf_a, &mut self.buf_b);
        }
        for ch in 0..self.channels {
            for frame in 0..frames {
                let sample = self.buf_a[ch][frame];
                output[frame * self.channels + ch] = if sample.is_finite() { sample } else { 0.0 };
            }
        }
        Ok(())
    }

    /// Run silence through the chain so every `out_latency` port is populated,
    /// then return the sum in samples.
    pub fn probe_latency(&mut self, frames: usize) -> Result<u64, HostError> {
        let frames = frames.clamp(1, self.max_frames);
        let silent = vec![0.0f32; frames * self.channels];
        let mut out = vec![0.0f32; frames * self.channels];
        self.process(&silent, &mut out, frames)?;
        Ok(self.latency_samples())
    }

    pub fn reset(&mut self) {
        for plugin in &mut self.plugins {
            plugin.reset();
        }
    }
}
