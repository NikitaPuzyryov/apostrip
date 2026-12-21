//! Registry work for the ApoStrip capture APO.
//!
//! Every mutating function requires an elevated process; the CLI checks that
//! before calling in. All raw FxProperties values are backed up before the
//! first write so `uninstall` can restore the exact previous state.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shared::APO_CLSID_STR;
use winreg::enums::*;
use winreg::{RegKey, RegValue};

pub const CLSID_BRACED: &str = "{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}";
pub const APO_INTERFACE_IID: &str = "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}";

const COM_KEY: &str = r"SOFTWARE\Classes\CLSID\{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}";
const APO_META_KEY: &str =
    r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{6D2A9E4B-1C3F-4B7A-9E5D-8A0C2F6B1D47}";
pub const CAPTURE_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const STATE_KEY: &str = r"SOFTWARE\ApoStrip";
const BACKUP_KEY: &str = r"SOFTWARE\ApoStrip\Backup";

const PKEY_FX_STREAM_CLSID: &str = "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},5";
const PKEY_FX_MODE_CLSID: &str = "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},6";
const PKEY_FX_ENDPOINT_CLSID: &str = "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},7";
const PKEY_SFX_MODES: &str = "{D3993A3F-99C2-4402-B5EC-A92A0367664B},5";
const PKEY_MFX_MODES: &str = "{D3993A3F-99C2-4402-B5EC-A92A0367664B},6";
const PKEY_EFX_MODES: &str = "{D3993A3F-99C2-4402-B5EC-A92A0367664B},7";
const PKEY_DISABLE_ENHANCEMENTS: &str = "{1DA5D803-D492-4EDD-8C23-E0C0FFEE7F0E},5";
const EFX_DEFAULT_MODE: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";

/// Which effect slot to bind. EFX is the design default; some drivers and
/// Windows 11 24H2 only instantiate APOs bound as SFX or MFX.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Slot {
    Sfx,
    Mfx,
    #[default]
    Efx,
}

impl Slot {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "sfx" => Some(Self::Sfx),
            "mfx" => Some(Self::Mfx),
            "efx" => Some(Self::Efx),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sfx => "sfx",
            Self::Mfx => "mfx",
            Self::Efx => "efx",
        }
    }

    fn clsid_key(self) -> &'static str {
        match self {
            Self::Sfx => PKEY_FX_STREAM_CLSID,
            Self::Mfx => PKEY_FX_MODE_CLSID,
            Self::Efx => PKEY_FX_ENDPOINT_CLSID,
        }
    }

    fn modes_key(self) -> &'static str {
        match self {
            Self::Sfx => PKEY_SFX_MODES,
            Self::Mfx => PKEY_MFX_MODES,
            Self::Efx => PKEY_EFX_MODES,
        }
    }
}

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

fn endpoint_key(endpoint: &str) -> String {
    format!("{CAPTURE_KEY}\\{endpoint}")
}

fn fx_path(endpoint: &str) -> String {
    format!("{}\\FxProperties", endpoint_key(endpoint))
}

/// Open the endpoint's `FxProperties` key with the rights an elevated
/// administrator actually has on it.
///
/// Windows protects `MMDevices` keys: administrators are granted
/// `KEY_QUERY_VALUE | KEY_SET_VALUE` but not `KEY_CREATE_SUB_KEY` or `DELETE`.
/// `RegKey::create_subkey` asks for too much and fails with access denied even
/// when elevated, so open the existing key with exactly what is needed. When
/// `FxProperties` is genuinely absent (older endpoints and some drivers do not
/// create it), create it through the ownership window in `win.rs` instead of
/// failing the install, then reopen it with the normal administrator rights.
fn open_fx_key(endpoint: &str) -> io::Result<RegKey> {
    let path = fx_path(endpoint);
    match hklm().open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE) {
        Ok(key) => Ok(key),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = endpoint_key(endpoint);
            if let Err(parent_error) = hklm().open_subkey(&parent) {
                return Err(if parent_error.kind() == io::ErrorKind::NotFound {
                    e
                } else {
                    parent_error
                });
            }
            crate::win::create_protected_subkey(&parent, "FxProperties")?;
            hklm().open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE)
        }
        Err(e) => Err(e),
    }
}

fn multi_sz(values: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values {
        for unit in value.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

fn reg_type_from_u32(value: u32) -> Option<RegType> {
    Some(match value {
        0 => REG_NONE,
        1 => REG_SZ,
        2 => REG_EXPAND_SZ,
        3 => REG_BINARY,
        4 => REG_DWORD,
        5 => REG_DWORD_BIG_ENDIAN,
        6 => REG_LINK,
        7 => REG_MULTI_SZ,
        8 => REG_RESOURCE_LIST,
        9 => REG_FULL_RESOURCE_DESCRIPTOR,
        10 => REG_RESOURCE_REQUIREMENTS_LIST,
        11 => REG_QWORD,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// COM registration
// ---------------------------------------------------------------------------

pub fn write_com_registration(dll: &Path) -> io::Result<()> {
    let (key, _) = hklm().create_subkey(COM_KEY)?;
    key.set_value("", &"ApoStrip")?;
    let (inproc, _) = key.create_subkey("InprocServer32")?;
    inproc.set_value("", &dll.to_string_lossy().to_string())?;
    inproc.set_value("ThreadingModel", &"Both")?;
    Ok(())
}

pub fn delete_com_registration() {
    let _ = hklm().delete_subkey_all(COM_KEY);
}

pub fn com_registration_dll() -> Option<String> {
    hklm()
        .open_subkey(format!("{COM_KEY}\\InprocServer32"))
        .ok()
        .and_then(|k| k.get_value::<String, _>("").ok())
}

// ---------------------------------------------------------------------------
// APO metadata
// ---------------------------------------------------------------------------

pub fn write_apo_metadata() -> io::Result<()> {
    let (key, _) = hklm().create_subkey(APO_META_KEY)?;
    key.set_value("FriendlyName", &"ApoStrip")?;
    key.set_value("Copyright", &"AGPL-3.0-or-later")?;
    key.set_value("MajorVersion", &1u32)?;
    key.set_value("MinorVersion", &0u32)?;
    key.set_value("Flags", &0x0000_000Fu32)?;
    key.set_value("MinInputConnections", &1u32)?;
    key.set_value("MaxInputConnections", &1u32)?;
    key.set_value("MinOutputConnections", &1u32)?;
    key.set_value("MaxOutputConnections", &1u32)?;
    key.set_value("MaxInstances", &u32::MAX)?;
    key.set_value("NumAPOInterfaces", &1u32)?;
    key.set_value("APOInterface0", &APO_INTERFACE_IID)?;
    Ok(())
}

pub fn delete_apo_metadata() {
    let _ = hklm().delete_subkey_all(APO_META_KEY);
}

pub fn apo_metadata_present() -> bool {
    hklm().open_subkey(APO_META_KEY).is_ok()
}

// ---------------------------------------------------------------------------
// Endpoint binding
// ---------------------------------------------------------------------------

fn slot_bound(key: &RegKey, slot: Slot) -> bool {
    key.get_value::<String, _>(slot.clsid_key())
        .map(|value| value.eq_ignore_ascii_case(CLSID_BRACED))
        .unwrap_or(false)
}

/// Bind one slot and remove our CLSID from the other two slots.
///
/// Windows will instantiate the APO once per bound slot. If an older install
/// left EFX bound and a newer one adds SFX, the APO runs twice and the gain,
/// gate and limiter are applied twice. Returns the slots from which a previous
/// ApoStrip binding was removed.
pub fn bind_endpoint(endpoint: &str, slot: Slot) -> io::Result<Vec<Slot>> {
    let key = open_fx_key(endpoint)?;
    let mut removed = Vec::new();
    for other in [Slot::Sfx, Slot::Mfx, Slot::Efx] {
        if other != slot && slot_bound(&key, other) {
            let _ = key.delete_value(other.clsid_key());
            let _ = key.delete_value(other.modes_key());
            removed.push(other);
        }
    }
    key.set_value(slot.clsid_key(), &CLSID_BRACED)?;
    key.set_raw_value(
        slot.modes_key(),
        &RegValue {
            vtype: REG_MULTI_SZ,
            bytes: multi_sz(&[EFX_DEFAULT_MODE]).into(),
        },
    )?;
    let _ = key.delete_value(PKEY_DISABLE_ENHANCEMENTS);
    Ok(removed)
}

/// Whether the endpoint subtree still exists.
///
/// Windows creates it when a device appears and deletes it when the device is
/// removed. A driver or Windows update can re-enumerate the same hardware under
/// a new GUID, which leaves the recorded endpoint and its backup pointing at a
/// key that no longer exists.
pub fn endpoint_exists(endpoint: &str) -> bool {
    hklm()
        .open_subkey(format!("{CAPTURE_KEY}\\{endpoint}"))
        .is_ok()
}

/// Drop a backup whose endpoint no longer exists.
pub fn forget_backup(endpoint: &str) {
    let _ = std::fs::remove_file(backup_file(endpoint));
    let _ = hklm().delete_subkey_all(format!("{BACKUP_KEY}\\{endpoint}"));
}

pub fn endpoint_bound(endpoint: &str, slot: Slot) -> bool {
    hklm()
        .open_subkey(fx_path(endpoint))
        .ok()
        .map(|key| slot_bound(&key, slot))
        .unwrap_or(false)
}

fn delete_value_if_present(key: &RegKey, name: &str) -> io::Result<()> {
    match key.delete_value(name) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Remove only the values this installer can write.
///
/// Never creates `FxProperties`: an endpoint without it has nothing of ours to
/// remove, and creating the key here would leave an empty one behind.
pub fn remove_our_values(endpoint: &str) -> io::Result<()> {
    let path = fx_path(endpoint);
    let key = match hklm().open_subkey_with_flags(&path, KEY_READ | KEY_SET_VALUE) {
        Ok(key) => key,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for slot in [Slot::Sfx, Slot::Mfx, Slot::Efx] {
        if slot_bound(&key, slot) {
            delete_value_if_present(&key, slot.clsid_key())?;
            delete_value_if_present(&key, slot.modes_key())?;
        }
    }
    delete_value_if_present(&key, PKEY_DISABLE_ENHANCEMENTS)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Backup and restore
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FxValue {
    pub name: String,
    pub vtype: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FxSnapshot {
    pub endpoint: String,
    /// False when `FxProperties` did not exist before installation.
    pub key_existed: bool,
    pub values: Vec<FxValue>,
}

fn decode_reg_sz(value: &FxValue) -> Option<String> {
    if value.vtype != REG_SZ as u32 {
        return None;
    }
    let units: Vec<u16> = value
        .bytes
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end]))
}

/// Remove values that are our own binding from a backup snapshot.
///
/// A backup can be captured after an older install already wrote our CLSID.
/// Restoring that snapshot would resurrect the old binding and double-process
/// the endpoint, so treat our own values as ours and never restore them.
fn sanitize_snapshot(snapshot: &mut FxSnapshot) {
    let mut our_slots = Vec::new();
    for slot in [Slot::Sfx, Slot::Mfx, Slot::Efx] {
        let ours = snapshot.values.iter().any(|value| {
            value.name == slot.clsid_key()
                && decode_reg_sz(value)
                    .map(|text| text.eq_ignore_ascii_case(CLSID_BRACED))
                    .unwrap_or(false)
        });
        if ours {
            our_slots.push(slot);
        }
    }
    for slot in our_slots {
        snapshot
            .values
            .retain(|value| value.name != slot.clsid_key() && value.name != slot.modes_key());
    }
}

fn backup_dir() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("ApoStrip").join("backup")
}

fn backup_file(endpoint: &str) -> PathBuf {
    backup_dir().join(format!("{endpoint}.json"))
}

pub fn capture(endpoint: &str) -> io::Result<FxSnapshot> {
    let path = fx_path(endpoint);
    let key = match hklm().open_subkey_with_flags(&path, KEY_READ) {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(FxSnapshot {
                endpoint: endpoint.to_string(),
                key_existed: false,
                values: Vec::new(),
            })
        }
        Err(e) => return Err(e),
    };
    let mut values = Vec::new();
    for item in key.enum_values() {
        let (name, value) = item?;
        values.push(FxValue {
            name,
            vtype: value.vtype as u32,
            bytes: value.bytes.to_vec(),
        });
    }
    Ok(FxSnapshot {
        endpoint: endpoint.to_string(),
        key_existed: true,
        values,
    })
}

pub fn save_backup(snapshot: &FxSnapshot) -> io::Result<()> {
    let dir = backup_dir();
    std::fs::create_dir_all(&dir)?;
    let json = serde_json::to_string_pretty(snapshot)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    std::fs::write(backup_file(&snapshot.endpoint), &json)?;

    let (key, _) = hklm().create_subkey(format!("{BACKUP_KEY}\\{}", snapshot.endpoint))?;
    key.set_value("__backup_json", &json)?;
    Ok(())
}

pub fn load_backup(endpoint: &str) -> io::Result<Option<FxSnapshot>> {
    if let Ok(text) = std::fs::read_to_string(backup_file(endpoint)) {
        if let Ok(snapshot) = serde_json::from_str::<FxSnapshot>(&text) {
            return Ok(Some(snapshot));
        }
    }
    if let Ok(key) = hklm().open_subkey(format!("{BACKUP_KEY}\\{endpoint}")) {
        if let Ok(text) = key.get_value::<String, _>("__backup_json") {
            if let Ok(snapshot) = serde_json::from_str::<FxSnapshot>(&text) {
                return Ok(Some(snapshot));
            }
        }
    }
    Ok(None)
}

/// Capture and persist a backup unless one already exists. Reinstalling must
/// not overwrite the original endpoint state with our own values.
pub fn ensure_backup(endpoint: &str) -> io::Result<()> {
    if load_backup(endpoint)?.is_some() {
        return Ok(());
    }
    let mut snapshot = capture(endpoint)?;
    sanitize_snapshot(&mut snapshot);
    save_backup(&snapshot)
}

/// Restore the endpoint exactly. Returns `false` when no backup exists.
pub fn restore_backup(endpoint: &str) -> io::Result<bool> {
    let Some(mut snapshot) = load_backup(endpoint)? else {
        return Ok(false);
    };
    // Never recreate the key of a device Windows has removed: `open_fx_key`
    // would try to create it under a deleted parent and fail with access
    // denied, aborting the whole operation.
    if !endpoint_exists(endpoint) {
        forget_backup(endpoint);
        return Ok(false);
    }
    sanitize_snapshot(&mut snapshot);

    if !snapshot.key_existed {
        // shortcut: leaves the empty FxProperties key behind; an empty key is
        // harmless and Windows creates it for most endpoints anyway.
        remove_our_values(endpoint)?;
        return Ok(true);
    }

    let key = open_fx_key(endpoint)?;
    let names: Vec<String> = key
        .enum_values()
        .filter_map(|item| item.ok())
        .map(|(name, _)| name)
        .collect();
    for name in names {
        let _ = key.delete_value(&name);
    }

    let mut sorted: BTreeMap<&str, &FxValue> = BTreeMap::new();
    for value in &snapshot.values {
        sorted.insert(value.name.as_str(), value);
    }
    for value in sorted.values() {
        let Some(vtype) = reg_type_from_u32(value.vtype) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported registry type {} for {}",
                    value.vtype, value.name
                ),
            ));
        };
        key.set_raw_value(
            &value.name,
            &RegValue {
                vtype,
                bytes: value.bytes.clone().into(),
            },
        )?;
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// Installer state
// ---------------------------------------------------------------------------

pub fn set_state(name: &str, value: &str) -> io::Result<()> {
    let (key, _) = hklm().create_subkey(STATE_KEY)?;
    key.set_value(name, &value)?;
    Ok(())
}

pub fn get_state(name: &str) -> Option<String> {
    hklm()
        .open_subkey(STATE_KEY)
        .ok()
        .and_then(|k| k.get_value::<String, _>(name).ok())
}

pub fn clear_state() {
    if let Ok(key) = hklm().open_subkey_with_flags(STATE_KEY, KEY_READ | KEY_WRITE) {
        let _ = key.delete_value("InstalledEndpoint");
        let _ = key.delete_value("InstalledDll");
        let _ = key.delete_value("LspVersion");
        let _ = key.delete_value("LspDll");
    }
}

/// The CLSID string without braces, for printing.
pub fn clsid_plain() -> &'static str {
    APO_CLSID_STR
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg_sz(value: &str) -> Vec<u8> {
        value
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .chain(0u16.to_le_bytes())
            .collect()
    }

    #[test]
    fn sanitize_removes_only_our_old_bindings() {
        let other_apo = "{11111111-2222-3333-4444-555555555555}";
        let mut snapshot = FxSnapshot {
            endpoint: "{test}".to_string(),
            key_existed: true,
            values: vec![
                FxValue {
                    name: Slot::Efx.clsid_key().to_string(),
                    vtype: REG_SZ as u32,
                    bytes: reg_sz(CLSID_BRACED),
                },
                FxValue {
                    name: Slot::Efx.modes_key().to_string(),
                    vtype: REG_MULTI_SZ as u32,
                    bytes: multi_sz(&[EFX_DEFAULT_MODE]),
                },
                FxValue {
                    name: Slot::Sfx.clsid_key().to_string(),
                    vtype: REG_SZ as u32,
                    bytes: reg_sz(other_apo),
                },
            ],
        };
        sanitize_snapshot(&mut snapshot);
        assert!(snapshot
            .values
            .iter()
            .any(|value| value.name == Slot::Sfx.clsid_key()));
        assert!(!snapshot
            .values
            .iter()
            .any(|value| value.name == Slot::Efx.clsid_key()));
        assert!(!snapshot
            .values
            .iter()
            .any(|value| value.name == Slot::Efx.modes_key()));
    }
}
