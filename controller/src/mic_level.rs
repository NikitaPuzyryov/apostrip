//! Read and set the Windows capture endpoint level through Core Audio.
//!
//! This changes the endpoint's digital slider only; hardware gain dials on USB
//! microphones and audio interfaces are untouched.

use windows::core::{create_instance, init_sta, PCWSTR};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::CLSCTX_ALL;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelInfo {
    pub level_db: f32,
    pub min_db: f32,
    pub max_db: f32,
    pub step_db: f32,
}

impl LevelInfo {
    pub fn has_zero_db(&self) -> bool {
        self.min_db <= 0.0 && 0.0 <= self.max_db
    }

    pub fn target_db(&self) -> f32 {
        reference_db(self.min_db, self.max_db)
    }

    pub fn at_target(&self) -> bool {
        (self.level_db - self.target_db()).abs() <= 0.05
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelResult {
    pub before_db: f32,
    pub after_db: f32,
}

/// Prefer unity gain; some drivers (e.g. webcams) only expose a range that
/// does not include 0 dB, so use the supported level closest to it.
fn reference_db(min_db: f32, max_db: f32) -> f32 {
    if min_db > 0.0 {
        min_db
    } else if max_db < 0.0 {
        max_db
    } else {
        0.0
    }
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
    let _apartment = init_sta().ok();
    unsafe {
        let enumerator: IMMDeviceEnumerator = create_instance(&MMDeviceEnumerator)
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

pub fn set_target_level(endpoint: Option<&str>) -> Result<LevelResult, String> {
    with_endpoint(endpoint, |volume| unsafe {
        let before_db = volume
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
        }
        let target_db = reference_db(min_db, max_db);
        volume
            .SetMasterVolumeLevel(target_db, std::ptr::null())
            .map_err(|error| {
                format!("cannot set the microphone level to {target_db:.1} dB: {error}")
            })?;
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

    #[test]
    fn reference_level_prefers_zero_but_clamps_to_the_supported_range() {
        assert_eq!(reference_db(-60.0, 30.0), 0.0);
        assert_eq!(reference_db(20.0, 50.0), 20.0);
        assert_eq!(reference_db(-50.0, -20.0), -20.0);
        assert_eq!(reference_db(0.0, 0.0), 0.0);

        let webcam = LevelInfo {
            level_db: 20.0,
            min_db: 20.0,
            max_db: 50.0,
            step_db: 1.0,
        };
        assert!(!webcam.has_zero_db());
        assert_eq!(webcam.target_db(), 20.0);
        assert!(webcam.at_target());
        assert!(!LevelInfo {
            level_db: 35.0,
            ..webcam
        }
        .at_target());
    }
}
