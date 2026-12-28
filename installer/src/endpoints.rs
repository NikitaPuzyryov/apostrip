//! Capture-endpoint enumeration from the MMDevices registry tree.

use std::collections::HashMap;
use std::io;

use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

use crate::registry::CAPTURE_KEY;

const NAME_KEY_14: &str = "{A45C254E-DF1C-4EFD-8020-67D146A850E0},14";
const NAME_KEY_2: &str = "{A45C254E-DF1C-4EFD-8020-67D146A850E0},2";
const ENUMERATOR_KEY: &str = "{A45C254E-DF1C-4EFD-8020-67D146A850E0},24";
const ADAPTER_KEY: &str = "{B3F8FA53-0004-438E-9003-51A46E139BFC},6";
const INSTANCE_KEY: &str = "{B3F8FA53-0004-438E-9003-51A46E139BFC},2";

#[derive(Clone, Debug)]
pub struct Endpoint {
    pub id: String,
    pub state: u32,
    pub name: String,
    /// Device instance path such as `USB\VID_08BB&PID_2902&MI_00\...`,
    /// without the registry's `{1}.` prefix. Survives an endpoint GUID change
    /// better than the GUID itself.
    pub device_instance: Option<String>,
    /// Adapter/interface name, e.g. `USB Audio CODEC` or
    /// `Steam Streaming Microphone`.
    pub adapter: Option<String>,
    /// Device enumerator, e.g. `USB`, `HDAUDIO`, `ROOT`, `SWD`.
    pub enumerator: Option<String>,
    /// What the CLI and the controller show: the friendly name, plus the
    /// adapter when the name is shared and a `[virtual]` tag for software
    /// devices.
    pub label: String,
}

impl Endpoint {
    pub fn state_text(&self) -> &'static str {
        match self.state & 0xF {
            1 => "active",
            2 => "disabled",
            4 => "not present",
            8 => "unplugged",
            _ => "unknown",
        }
    }

    pub fn is_active(&self) -> bool {
        (self.state & 0xF) == 1
    }

    /// Software devices (Steam, Voicemeeter, VB-CABLE, remote audio) are
    /// enumerated under `ROOT` or `SWD`; physical microphones are `USB`,
    /// `HDAUDIO`, `PCI`, `BTHENUM`, and so on.
    pub fn is_virtual(&self) -> bool {
        if let Some(enumerator) = &self.enumerator {
            if enumerator.eq_ignore_ascii_case("ROOT") || enumerator.eq_ignore_ascii_case("SWD") {
                return true;
            }
        }
        let Some(adapter) = &self.adapter else {
            return false;
        };
        let adapter = adapter.to_ascii_lowercase();
        [
            "virtual",
            "voicemeeter",
            "vb-audio",
            "steam streaming",
            "nvidia broadcast",
        ]
        .into_iter()
        .any(|needle| adapter.contains(needle))
    }
}

pub fn list_capture_endpoints() -> io::Result<Vec<Endpoint>> {
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let capture = hklm.open_subkey(CAPTURE_KEY)?;
    let mut endpoints = Vec::new();

    for id in capture.enum_keys() {
        let Ok(id) = id else { continue };
        let Ok(key) = capture.open_subkey(&id) else {
            continue;
        };
        let state: u32 = key.get_value("DeviceState").unwrap_or(0);
        let props = key.open_subkey("Properties").ok();
        let name = props
            .as_ref()
            .and_then(|props| {
                read_string(props, NAME_KEY_14).or_else(|| read_string(props, NAME_KEY_2))
            })
            .unwrap_or_else(|| "(unnamed)".to_string());
        let adapter = props
            .as_ref()
            .and_then(|props| read_string(props, ADAPTER_KEY));
        let enumerator = props
            .as_ref()
            .and_then(|props| read_string(props, ENUMERATOR_KEY));
        let device_instance = props.as_ref().and_then(read_device_instance);
        endpoints.push(Endpoint {
            id,
            state,
            name,
            device_instance,
            adapter,
            enumerator,
            label: String::new(),
        });
    }

    assign_labels(&mut endpoints);

    // Active endpoints first, then by label.
    endpoints.sort_by(|a, b| {
        (!a.is_active(), a.label.to_lowercase()).cmp(&(!b.is_active(), b.label.to_lowercase()))
    });
    Ok(endpoints)
}

fn read_string(key: &RegKey, name: &str) -> Option<String> {
    let value = key.get_value::<String, _>(name).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// MMDevices stores the device instance path as an indirect value like
/// `{1}.USB\VID_08BB&PID_2902&MI_00\7&6940925&0&0000`.
fn read_device_instance(key: &RegKey) -> Option<String> {
    let raw = read_string(key, INSTANCE_KEY)?;
    strip_instance_prefix(&raw).map(str::to_string)
}

fn strip_instance_prefix(raw: &str) -> Option<&str> {
    let path = raw
        .strip_prefix('{')
        .and_then(|rest| rest.split_once("}."))
        .filter(|(prefix, _)| !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()))
        .map(|(_, path)| path)
        .unwrap_or(raw)
        .trim();
    (!path.is_empty()).then_some(path)
}

/// Give every endpoint a display label. Duplicate friendly names get the
/// adapter appended ("Микрофон · Steam Streaming Microphone"), identical
/// name+adapter pairs fall back to a short endpoint id, and software devices
/// get a `[virtual]` tag.
fn assign_labels(endpoints: &mut [Endpoint]) {
    let mut name_counts: HashMap<String, usize> = HashMap::new();
    for endpoint in endpoints.iter() {
        *name_counts.entry(endpoint.name.to_lowercase()).or_default() += 1;
    }

    for endpoint in endpoints.iter_mut() {
        let mut label = endpoint.name.clone();
        let duplicated = name_counts
            .get(&endpoint.name.to_lowercase())
            .copied()
            .unwrap_or(0)
            > 1;
        if duplicated {
            if let Some(adapter) = &endpoint.adapter {
                if !label.to_lowercase().contains(&adapter.to_lowercase()) {
                    label.push_str(" · ");
                    label.push_str(adapter);
                }
            }
        }
        endpoint.label = label;
    }

    let mut label_counts: HashMap<(String, u32), usize> = HashMap::new();
    for endpoint in endpoints.iter() {
        *label_counts
            .entry((endpoint.label.to_lowercase(), endpoint.state & 0xF))
            .or_default() += 1;
    }
    for endpoint in endpoints.iter_mut() {
        if label_counts
            .get(&(endpoint.label.to_lowercase(), endpoint.state & 0xF))
            .copied()
            .unwrap_or(0)
            > 1
        {
            endpoint
                .label
                .push_str(&format!(" · {}", short_id(&endpoint.id)));
        }
        if endpoint.is_virtual() {
            endpoint.label.push_str("  [virtual]");
        }
    }
}

fn short_id(id: &str) -> String {
    id.trim_start_matches('{').chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::{assign_labels, strip_instance_prefix, Endpoint};

    #[test]
    fn device_instance_prefix_is_stripped() {
        assert_eq!(
            strip_instance_prefix("{1}.USB\\VID_08BB&PID_2902&MI_00\\7&6940925&0&0000"),
            Some("USB\\VID_08BB&PID_2902&MI_00\\7&6940925&0&0000")
        );
        assert_eq!(
            strip_instance_prefix("HDAUDIO\\FUNC_01\\1&0000"),
            Some("HDAUDIO\\FUNC_01\\1&0000")
        );
        assert_eq!(strip_instance_prefix("  "), None);
    }

    fn endpoint(id: &str, name: &str, adapter: &str, enumerator: &str) -> Endpoint {
        Endpoint {
            id: id.to_string(),
            state: 1,
            name: name.to_string(),
            device_instance: Some(format!("USB\\VID_TEST\\{id}")),
            adapter: Some(adapter.to_string()),
            enumerator: Some(enumerator.to_string()),
            label: String::new(),
        }
    }

    #[test]
    fn virtual_devices_are_tagged_and_duplicates_get_the_adapter() {
        let mut endpoints = vec![
            endpoint(
                "{aaaaaaaa-0000-0000-0000-000000000000}",
                "Микрофон",
                "USB Audio CODEC",
                "USB",
            ),
            endpoint(
                "{bbbbbbbb-0000-0000-0000-000000000000}",
                "Микрофон",
                "Steam Streaming Microphone",
                "ROOT",
            ),
            endpoint(
                "{cccccccc-0000-0000-0000-000000000000}",
                "CABLE Output",
                "VB-Audio Virtual Cable",
                "ROOT",
            ),
        ];
        assign_labels(&mut endpoints);

        assert_eq!(endpoints[0].label, "Микрофон · USB Audio CODEC");
        assert!(endpoints[1].label.contains("Steam Streaming Microphone"));
        assert!(endpoints[1].label.ends_with("[virtual]"));
        assert!(endpoints[2].label.ends_with("[virtual]"));
        assert!(!endpoints[0].is_virtual());
        assert!(endpoints[1].is_virtual());
    }

    #[test]
    fn identical_name_and_adapter_fall_back_to_the_id() {
        let mut endpoints = vec![
            endpoint(
                "{aaaaaaaa-0000-0000-0000-000000000000}",
                "Микрофон",
                "USB Audio CODEC",
                "USB",
            ),
            endpoint(
                "{bbbbbbbb-0000-0000-0000-000000000000}",
                "Микрофон",
                "USB Audio CODEC",
                "USB",
            ),
        ];
        assign_labels(&mut endpoints);

        assert!(endpoints[0].label.contains("aaaaaaaa"));
        assert!(endpoints[1].label.contains("bbbbbbbb"));
        assert_ne!(endpoints[0].label, endpoints[1].label);
    }

    #[test]
    fn a_unique_name_keeps_the_short_label() {
        let mut endpoints = vec![endpoint(
            "{aaaaaaaa-0000-0000-0000-000000000000}",
            "Микрофон",
            "USB Audio CODEC",
            "USB",
        )];
        assign_labels(&mut endpoints);
        assert_eq!(endpoints[0].label, "Микрофон");
    }

    #[test]
    fn state_separates_otherwise_identical_labels() {
        let active = endpoint(
            "{aaaaaaaa-0000-0000-0000-000000000000}",
            "Микрофон",
            "USB Audio CODEC",
            "USB",
        );
        let mut absent = endpoint(
            "{bbbbbbbb-0000-0000-0000-000000000000}",
            "Микрофон",
            "USB Audio CODEC",
            "USB",
        );
        absent.state = 4;
        let mut endpoints = vec![active, absent];
        assign_labels(&mut endpoints);

        // The state tag already distinguishes them, so no id suffix is needed.
        assert_eq!(endpoints[0].label, "Микрофон · USB Audio CODEC");
        assert_eq!(endpoints[1].label, "Микрофон · USB Audio CODEC");
    }

    #[test]
    fn state_flags_are_masked() {
        let mut flagged = endpoint(
            "{aaaaaaaa-0000-0000-0000-000000000000}",
            "Внутренний разъем AUX",
            "Steam Streaming Speakers",
            "ROOT",
        );
        flagged.state = 0x1000_0001;
        assert!(flagged.is_active());
        assert_eq!(flagged.state_text(), "active");
    }
}
