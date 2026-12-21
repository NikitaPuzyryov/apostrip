//! The small subset of the LV2 C ABI the LSP plugins use.
//!
//! These are plain `#[repr(C)]` structs; LSP is MinGW-built, so the ABI is the
//! C ABI and no Rust/C++ interop layer is involved.

#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

use std::ffi::{c_char, c_void};

pub type LV2_Handle = *mut c_void;
pub type LV2_URID = u32;
pub type LV2UI_Handle = *mut c_void;
pub type LV2UI_Controller = *mut c_void;
pub type LV2UI_Widget = *mut c_void;
pub type LV2UI_Resize_Handle = *mut c_void;

#[repr(C)]
pub struct LV2_Descriptor {
    pub uri: *const c_char,
    pub instantiate: Option<
        unsafe extern "C" fn(
            descriptor: *const LV2_Descriptor,
            sample_rate: f64,
            bundle_path: *const c_char,
            features: *const *const LV2_Feature,
        ) -> LV2_Handle,
    >,
    pub connect_port: Option<unsafe extern "C" fn(LV2_Handle, u32, *mut c_void)>,
    pub activate: Option<unsafe extern "C" fn(LV2_Handle)>,
    pub run: Option<unsafe extern "C" fn(LV2_Handle, u32)>,
    pub deactivate: Option<unsafe extern "C" fn(LV2_Handle)>,
    pub cleanup: Option<unsafe extern "C" fn(LV2_Handle)>,
    pub extension_data: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}

#[repr(C)]
pub struct LV2_Feature {
    pub uri: *const c_char,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct LV2_URID_Map {
    pub handle: *mut c_void,
    pub map: Option<unsafe extern "C" fn(handle: *mut c_void, uri: *const c_char) -> LV2_URID>,
}

#[repr(C)]
pub struct LV2_Options_Option {
    pub context: i32,
    pub subject: LV2_URID,
    pub key: LV2_URID,
    pub size: u32,
    pub type_: LV2_URID,
    pub value: *const c_void,
}

pub const LV2_OPTIONS_INSTANCE: i32 = 0;

#[repr(C)]
pub struct LV2_Atom {
    pub size: u32,
    pub type_: LV2_URID,
}

pub const LV2_UI__parent: &str = "http://lv2plug.in/ns/extensions/ui#parent";
pub const LV2_UI__resize: &str = "http://lv2plug.in/ns/extensions/ui#resize";
pub const LV2_UI__touch: &str = "http://lv2plug.in/ns/extensions/ui#touch";
pub const LV2_UI__idleInterface: &str = "http://lv2plug.in/ns/extensions/ui#idleInterface";
pub const LV2_UI__updateRate: &str = "http://lv2plug.in/ns/extensions/ui#updateRate";
pub const LV2_UI__scaleFactor: &str = "http://lv2plug.in/ns/extensions/ui#scaleFactor";
pub const LV2_INSTANCE_ACCESS: &str = "http://lv2plug.in/ns/ext/instance-access";
pub const LV2_URID__map: &str = "http://lv2plug.in/ns/ext/urid#map";
pub const LV2_OPTIONS__options: &str = "http://lv2plug.in/ns/ext/options#options";
pub const LV2_OPTIONS__sampleRate: &str = "http://lv2plug.in/ns/ext/options#sampleRate";
pub const LV2_BUF_SIZE__maxBlockLength: &str = "http://lv2plug.in/ns/ext/buf-size#maxBlockLength";
pub const LV2_BUF_SIZE__boundedBlockLength: &str =
    "http://lv2plug.in/ns/ext/buf-size#boundedBlockLength";
pub const ATOM__INT: &str = "http://lv2plug.in/ns/ext/atom#Int";
pub const ATOM__FLOAT: &str = "http://lv2plug.in/ns/ext/atom#Float";
pub const ATOM__SEQUENCE: &str = "http://lv2plug.in/ns/ext/atom#Sequence";
pub const ATOM__EVENT_TRANSFER: &str = "http://lv2plug.in/ns/ext/atom#eventTransfer";

#[repr(C)]
pub struct LV2_UI_Resize {
    pub handle: LV2UI_Resize_Handle,
    pub ui_resize: Option<unsafe extern "C" fn(LV2UI_Resize_Handle, i32, i32) -> i32>,
}

#[repr(C)]
pub struct LV2_UI_Idle {
    pub idle: Option<unsafe extern "C" fn(LV2UI_Handle) -> i32>,
}

pub type LV2UI_Write_Function = unsafe extern "C" fn(
    controller: LV2UI_Controller,
    port_index: u32,
    buffer_size: u32,
    format: u32,
    buffer: *const c_void,
);

#[repr(C)]
pub struct LV2UI_Descriptor {
    pub uri: *const c_char,
    pub instantiate: Option<
        unsafe extern "C" fn(
            descriptor: *const LV2UI_Descriptor,
            plugin_uri: *const c_char,
            bundle_path: *const c_char,
            write_function: Option<LV2UI_Write_Function>,
            controller: LV2UI_Controller,
            widget: *mut LV2UI_Widget,
            features: *const *const LV2_Feature,
        ) -> LV2UI_Handle,
    >,
    pub cleanup: Option<unsafe extern "C" fn(LV2UI_Handle)>,
    pub port_event: Option<
        unsafe extern "C" fn(
            handle: LV2UI_Handle,
            port_index: u32,
            buffer_size: u32,
            format: u32,
            buffer: *const c_void,
        ),
    >,
    pub extension_data: Option<unsafe extern "C" fn(uri: *const c_char) -> *const c_void>,
}
