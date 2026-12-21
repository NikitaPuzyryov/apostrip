//! A tiny `LV2_URID_Map`.  LSP requires this feature and uses it for its atom
//! and option URIs; the exact numeric IDs are host-private as long as the same
//! map is shared by the DSP and its UI.

use std::ffi::{c_char, c_void, CStr};
use std::sync::Mutex;

use crate::lv2::{LV2_URID_Map, LV2_URID};

#[derive(Default)]
pub struct UridMap {
    uris: Mutex<Vec<String>>,
}

impl UridMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn map(&self, uri: &str) -> LV2_URID {
        let mut uris = self.uris.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = uris.iter().position(|u| u == uri) {
            return (index + 1) as LV2_URID;
        }
        uris.push(uri.to_string());
        uris.len() as LV2_URID
    }

    pub fn id(&self, uri: &str) -> Option<LV2_URID> {
        let uris = self.uris.lock().unwrap_or_else(|e| e.into_inner());
        uris.iter()
            .position(|u| u == uri)
            .map(|index| (index + 1) as LV2_URID)
    }

    fn map_cstr(&self, uri: *const c_char) -> LV2_URID {
        if uri.is_null() {
            return 0;
        }
        let text = unsafe { CStr::from_ptr(uri) }.to_string_lossy();
        self.map(&text)
    }

    /// A `LV2_URID_Map` value whose `handle` points at `self`.  The caller must
    /// keep the returned value (and `self`) alive for as long as a plugin may
    /// use it.
    pub fn as_ffi(self: &std::sync::Arc<Self>) -> LV2_URID_Map {
        LV2_URID_Map {
            handle: std::sync::Arc::as_ptr(self) as *mut c_void,
            map: Some(map_callback),
        }
    }
}

unsafe extern "C" fn map_callback(handle: *mut c_void, uri: *const c_char) -> LV2_URID {
    if handle.is_null() {
        return 0;
    }
    let map = &*(handle as *const UridMap);
    map.map_cstr(uri)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_shared() {
        let map = UridMap::new();
        let a = map.map("http://lv2plug.in/ns/ext/atom#Sequence");
        let b = map.map("http://lv2plug.in/ns/ext/urid#map");
        assert_eq!(a, map.map("http://lv2plug.in/ns/ext/atom#Sequence"));
        assert_ne!(a, b);
        assert_eq!(map.id("http://lv2plug.in/ns/ext/urid#map"), Some(b));
    }

    #[test]
    fn null_uri_maps_to_zero() {
        let map = UridMap::new();
        assert_eq!(map.map_cstr(std::ptr::null()), 0);
    }
}
