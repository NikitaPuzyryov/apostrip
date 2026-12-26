//! Read and set the Windows capture endpoint level through Core Audio.
//!
//! This changes the endpoint's digital slider only; hardware gain dials on USB
//! microphones and audio interfaces are untouched.

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelInfo {
    pub level_db: f32,
    pub min_db: f32,
    pub max_db: f32,
    pub step_db: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelResult {
    pub before_db: f32,
    pub after_db: f32,
}

fn full_endpoint_id(endpoint: &str) -> String {
    if endpoint.contains('.') {
        endpoint.to_string()
    } else {
        format!("{{0.0.1.00000000}}.{endpoint}")
    }
}

fn with_endpoint<T>(
    endpoint: Option<&str>,
    action: impl FnOnce(&IAudioEndpointVolume) -> Result<T, String>,
) -> Result<T, String> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _com = ComGuard(initialized.is_ok());
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|error| format!("cannot open the audio endpoint enumerator: {error}"))?;
        let device = if let Some(endpoint) = endpoint {
            let full = full_endpoint_id(endpoint);
            let wide: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
            enumerator.GetDevice(PCWSTR(wide.as_ptr()))
        } else {
            enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)
        }
        .map_err(|error| format!("cannot open the microphone endpoint: {error}"))?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).map_err(|error| {
            format!("microphone does not expose a Windows volume control: {error}")
        })?;
        action(&volume)
    }
}

pub fn read_level(endpoint: Option<&str>) -> Result<LevelInfo, String> {
    with_endpoint(endpoint, |volume| unsafe {
        let level_db = volume
            .GetMasterVolumeLevel()
            .map_err(|error| format!("cannot read the microphone level: {error}"))?;
        let mut min_db = 0.0;
        let mut max_db = 0.0;
        let mut step_db = 0.0;
        if volume
            .GetVolumeRange(&mut min_db, &mut max_db, &mut step_db)
            .is_err()
        {
            min_db = 0.0;
            max_db = 0.0;
            step_db = 0.0;
        }
        Ok(LevelInfo {
            level_db,
            min_db,
            max_db,
            step_db,
        })
    })
}

pub fn set_zero_db(endpoint: Option<&str>) -> Result<LevelResult, String> {
    with_endpoint(endpoint, |volume| unsafe {
        let before_db = volume
            .GetMasterVolumeLevel()
            .map_err(|error| format!("cannot read the microphone level: {error}"))?;
        let mut min_db = 0.0;
        let mut max_db = 0.0;
        let mut step_db = 0.0;
        if volume
            .GetVolumeRange(&mut min_db, &mut max_db, &mut step_db)
            .is_ok()
            && !(min_db <= 0.0 && 0.0 <= max_db)
        {
            return Err(format!(
                "this microphone supports {min_db:.1} to {max_db:.1} dB, not 0 dB"
            ));
        }
        volume
            .SetMasterVolumeLevel(0.0, std::ptr::null())
            .map_err(|error| format!("cannot set the microphone level to 0 dB: {error}"))?;
        let after_db = volume
            .GetMasterVolumeLevel()
            .map_err(|error| format!("cannot verify the microphone level: {error}"))?;
        Ok(LevelResult {
            before_db,
            after_db,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_ids_get_the_capture_prefix() {
        assert_eq!(
            full_endpoint_id("{eeb11911-165d-49aa-919d-7001ddcc851b}"),
            "{0.0.1.00000000}.{eeb11911-165d-49aa-919d-7001ddcc851b}"
        );
        assert_eq!(
            full_endpoint_id("{0.0.1.00000000}.{eeb11911-165d-49aa-919d-7001ddcc851b}"),
            "{0.0.1.00000000}.{eeb11911-165d-49aa-919d-7001ddcc851b}"
        );
    }
}
