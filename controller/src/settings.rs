//! JSON persistence for the controller's settings.
//!
//! `shared::Settings` deliberately does not derive serde, so a local mirror
//! struct owns the on-disk format and converts to/from the shared type. The
//! mirror also carries the removed AGC/VAD fields as optional legacy keys, so
//! an old settings file is migrated on first load. The optional
//! `lsp_plugins` block stores every input control port of the four LSP
//! plugins; see `docs/LSP-STATE.md`.
//!
//! The live file (`%APPDATA%\ApoStrip\settings.json`) is a list of per-device
//! profiles; exported presets stay a single flat `Persisted` chain.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use apostrip_installer::endpoints::Endpoint;
use serde::{Deserialize, Serialize};
use shared::Settings;

/// One plugin's full control-port state, keyed by LV2 port symbol. The port
/// map is exactly what the native LSP window exposes, not only the ApoStrip
/// subset, so a centralized file round-trips the plugins 1:1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PluginPorts {
    pub stage: String,
    #[serde(default)]
    pub ports: BTreeMap<String, f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Persisted {
    pub enabled: bool,

    pub hpf_enabled: bool,
    pub hpf_freq_hz: f32,
    pub hpf_slope: u32,
    pub hpf_mode: u32,

    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub gate_zone_db: f32,
    pub gate_attack_ms: f32,
    pub gate_hold_ms: f32,
    pub gate_release_ms: f32,
    pub gate_reduction_db: f32,
    pub gate_makeup_db: f32,
    pub gate_lookahead_ms: f32,

    pub comp_enabled: bool,
    pub comp_threshold_db: f32,
    pub comp_ratio: f32,
    pub comp_knee_db: f32,
    pub comp_attack_ms: f32,
    pub comp_hold_ms: f32,
    pub comp_release_ms: f32,
    pub comp_makeup_db: f32,
    pub comp_lookahead_ms: f32,

    pub lim_enabled: bool,
    pub lim_threshold_db: f32,
    pub lim_lookahead_ms: f32,
    pub lim_attack_ms: f32,
    pub lim_release_ms: f32,
    pub lim_knee_db: f32,
    pub lim_knee_smooth_db: f32,
    pub lim_linking: f32,
    pub lim_mode: u32,
    pub lim_alr: bool,
    pub lim_alr_attack_ms: f32,
    pub lim_alr_release_ms: f32,

    // Removed fields, kept read-only for migration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_open_dbfs: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_close_dbfs: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_attenuation_db: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter_threshold_db: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lookahead_ms: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter_attack_ms: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter_release_ms: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter_alr: Option<bool>,

    /// Version and full per-plugin control state for centralized save/load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lsp_plugins: Option<Vec<PluginPorts>>,
}

impl Default for Persisted {
    fn default() -> Self {
        Self::from(&Settings::default())
    }
}

impl From<&Settings> for Persisted {
    fn from(s: &Settings) -> Self {
        Self {
            enabled: s.enabled,
            hpf_enabled: s.hpf_enabled,
            hpf_freq_hz: s.hpf_freq_hz,
            hpf_slope: s.hpf_slope,
            hpf_mode: s.hpf_mode,
            gate_enabled: s.gate_enabled,
            gate_threshold_db: s.gate_threshold_db,
            gate_zone_db: s.gate_zone_db,
            gate_attack_ms: s.gate_attack_ms,
            gate_hold_ms: s.gate_hold_ms,
            gate_release_ms: s.gate_release_ms,
            gate_reduction_db: s.gate_reduction_db,
            gate_makeup_db: s.gate_makeup_db,
            gate_lookahead_ms: s.gate_lookahead_ms,
            comp_enabled: s.comp_enabled,
            comp_threshold_db: s.comp_threshold_db,
            comp_ratio: s.comp_ratio,
            comp_knee_db: s.comp_knee_db,
            comp_attack_ms: s.comp_attack_ms,
            comp_hold_ms: s.comp_hold_ms,
            comp_release_ms: s.comp_release_ms,
            comp_makeup_db: s.comp_makeup_db,
            comp_lookahead_ms: s.comp_lookahead_ms,
            lim_enabled: s.lim_enabled,
            lim_threshold_db: s.lim_threshold_db,
            lim_lookahead_ms: s.lim_lookahead_ms,
            lim_attack_ms: s.lim_attack_ms,
            lim_release_ms: s.lim_release_ms,
            lim_knee_db: s.lim_knee_db,
            lim_knee_smooth_db: s.lim_knee_smooth_db,
            lim_linking: s.lim_linking,
            lim_mode: s.lim_mode,
            lim_alr: s.lim_alr,
            lim_alr_attack_ms: s.lim_alr_attack_ms,
            lim_alr_release_ms: s.lim_alr_release_ms,
            gate_open_dbfs: None,
            gate_close_dbfs: None,
            gate_attenuation_db: None,
            limiter_threshold_db: None,
            lookahead_ms: None,
            limiter_attack_ms: None,
            limiter_release_ms: None,
            limiter_alr: None,
            lsp_version: None,
            lsp_plugins: None,
        }
    }
}

impl From<Persisted> for Settings {
    fn from(p: Persisted) -> Self {
        let mut s = Self {
            enabled: p.enabled,
            hpf_enabled: p.hpf_enabled,
            hpf_freq_hz: p.hpf_freq_hz,
            hpf_slope: p.hpf_slope,
            hpf_mode: p.hpf_mode,
            gate_enabled: p.gate_enabled,
            gate_threshold_db: p.gate_threshold_db,
            gate_zone_db: p.gate_zone_db,
            gate_attack_ms: p.gate_attack_ms,
            gate_hold_ms: p.gate_hold_ms,
            gate_release_ms: p.gate_release_ms,
            gate_reduction_db: p.gate_reduction_db,
            gate_makeup_db: p.gate_makeup_db,
            gate_lookahead_ms: p.gate_lookahead_ms,
            comp_enabled: p.comp_enabled,
            comp_threshold_db: p.comp_threshold_db,
            comp_ratio: p.comp_ratio,
            comp_knee_db: p.comp_knee_db,
            comp_attack_ms: p.comp_attack_ms,
            comp_hold_ms: p.comp_hold_ms,
            comp_release_ms: p.comp_release_ms,
            comp_makeup_db: p.comp_makeup_db,
            comp_lookahead_ms: p.comp_lookahead_ms,
            lim_enabled: p.lim_enabled,
            lim_threshold_db: p.lim_threshold_db,
            lim_lookahead_ms: p.lim_lookahead_ms,
            lim_attack_ms: p.lim_attack_ms,
            lim_release_ms: p.lim_release_ms,
            lim_knee_db: p.lim_knee_db,
            lim_knee_smooth_db: p.lim_knee_smooth_db,
            lim_linking: p.lim_linking,
            lim_mode: p.lim_mode,
            lim_alr: p.lim_alr,
            lim_alr_attack_ms: p.lim_alr_attack_ms,
            lim_alr_release_ms: p.lim_alr_release_ms,
        };

        if let Some(open) = p.gate_open_dbfs {
            s.gate_threshold_db = open;
            if let Some(close) = p.gate_close_dbfs {
                s.gate_zone_db = (close - open).clamp(-60.0, 0.0);
            }
        }
        if let Some(attenuation) = p.gate_attenuation_db {
            s.gate_reduction_db = -attenuation;
        }
        if let Some(value) = p.limiter_threshold_db {
            s.lim_threshold_db = value;
        }
        if let Some(value) = p.lookahead_ms {
            s.lim_lookahead_ms = value;
        }
        if let Some(value) = p.limiter_attack_ms {
            s.lim_attack_ms = value;
        }
        if let Some(value) = p.limiter_release_ms {
            s.lim_release_ms = value;
        }
        if let Some(value) = p.limiter_alr {
            s.lim_alr = value;
        }
        s
    }
}

fn nonempty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// One recording device's settings. `profile_id` stays stable when Windows
/// re-enumerates the device under a new endpoint GUID; `endpoint_id` follows
/// the current GUID.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceProfile {
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub endpoint_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_instance: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enumerator: Option<String>,
    #[serde(flatten)]
    pub state: Persisted,
}

impl DeviceProfile {
    fn bound(profile_id: String, endpoint: &Endpoint, state: Persisted) -> Self {
        let mut profile = Self {
            profile_id,
            state,
            ..Self::default()
        };
        profile.set_identity(endpoint);
        profile
    }

    fn unassigned(profile_id: String, state: Persisted) -> Self {
        Self {
            profile_id,
            state,
            ..Self::default()
        }
    }

    fn set_identity(&mut self, endpoint: &Endpoint) {
        self.endpoint_id = endpoint.id.clone();
        self.device_instance = nonempty(&endpoint.device_instance);
        self.name = endpoint.name.trim().to_string();
        self.adapter = nonempty(&endpoint.adapter);
        self.enumerator = nonempty(&endpoint.enumerator);
    }

    fn claimed_by_other(&self, present: &[Endpoint], target_id: &str) -> bool {
        // Only a currently active endpoint claims its profile. A stale
        // "not present"/"unplugged" registry entry from the old GUID must not
        // prevent the re-enumerated device from inheriting the profile.
        !self.endpoint_id.is_empty()
            && present.iter().any(|endpoint| {
                endpoint.is_active()
                    && !endpoint.id.eq_ignore_ascii_case(target_id)
                    && endpoint.id.eq_ignore_ascii_case(&self.endpoint_id)
            })
    }

    fn same_instance(&self, endpoint: &Endpoint) -> bool {
        match (
            nonempty(&self.device_instance),
            nonempty(&endpoint.device_instance),
        ) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
            _ => false,
        }
    }

    fn same_weak(&self, endpoint: &Endpoint) -> bool {
        let name_matches = !self.name.trim().is_empty()
            && self.name.trim().eq_ignore_ascii_case(endpoint.name.trim());
        let opt_matches = |a: &Option<String>, b: &Option<String>| match (nonempty(a), nonempty(b))
        {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
            (None, None) => true,
            _ => false,
        };
        name_matches
            && opt_matches(&self.adapter, &endpoint.adapter)
            && opt_matches(&self.enumerator, &endpoint.enumerator)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveStore {
    pub profiles: Vec<DeviceProfile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Exact match, or an automatic relink of a unique candidate.
    Matched {
        index: usize,
        relinked: bool,
    },
    /// Several old profiles could be this device; the user must choose.
    Ambiguous(Vec<usize>),
    New,
}

impl LiveStore {
    fn next_profile_id(&self, base: &str) -> String {
        let base = if base.trim().is_empty() {
            "unassigned"
        } else {
            base
        };
        if !self.profiles.iter().any(|p| p.profile_id == base) {
            return base.to_string();
        }
        let mut n = 1u32;
        loop {
            let candidate = format!("{base}-{n}");
            if !self.profiles.iter().any(|p| p.profile_id == candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Find the profile for `endpoint_id`. A unique hardware-identity match or
    /// a unique friendly-name fingerprint is relinked automatically; ambiguous
    /// candidates are returned for the UI to ask the user.
    pub fn resolve(
        &mut self,
        endpoint_id: &str,
        endpoint: Option<&Endpoint>,
        present: &[Endpoint],
    ) -> Resolution {
        if let Some(index) = self
            .profiles
            .iter()
            .position(|p| p.endpoint_id.eq_ignore_ascii_case(endpoint_id))
        {
            if let Some(endpoint) = endpoint {
                self.profiles[index].set_identity(endpoint);
            }
            return Resolution::Matched {
                index,
                relinked: false,
            };
        }

        let Some(endpoint) = endpoint else {
            // Installed endpoint vanished after a driver/Windows update and
            // there is only an unassigned legacy profile: show that until the
            // user picks the replacement device.
            if !endpoint_id.is_empty() {
                let unassigned: Vec<usize> = self
                    .profiles
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.endpoint_id.is_empty())
                    .map(|(i, _)| i)
                    .collect();
                if unassigned.len() == 1 {
                    return Resolution::Matched {
                        index: unassigned[0],
                        relinked: false,
                    };
                }
            }
            return Resolution::New;
        };

        let strong: Vec<usize> = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                !p.claimed_by_other(present, &endpoint.id) && p.same_instance(endpoint)
            })
            .map(|(i, _)| i)
            .collect();
        if strong.len() == 1 {
            let index = strong[0];
            self.profiles[index].set_identity(endpoint);
            return Resolution::Matched {
                index,
                relinked: true,
            };
        }
        if strong.len() > 1 {
            return Resolution::Ambiguous(strong);
        }

        let weak: Vec<usize> = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.claimed_by_other(present, &endpoint.id) && p.same_weak(endpoint))
            .map(|(i, _)| i)
            .collect();
        if weak.len() == 1 {
            let index = weak[0];
            self.profiles[index].set_identity(endpoint);
            return Resolution::Matched {
                index,
                relinked: true,
            };
        }
        if weak.len() > 1 {
            return Resolution::Ambiguous(weak);
        }

        // A legacy flat file migrated before any device was known becomes an
        // unassigned profile; attach it to the first device the user installs.
        let unassigned: Vec<usize> = self
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.endpoint_id.is_empty() && p.device_instance.is_none() && p.name.is_empty()
            })
            .map(|(i, _)| i)
            .collect();
        if unassigned.len() == 1 {
            let index = unassigned[0];
            self.profiles[index].set_identity(endpoint);
            return Resolution::Matched {
                index,
                relinked: true,
            };
        }
        Resolution::New
    }

    pub fn relink(&mut self, index: usize, endpoint: &Endpoint) {
        if index >= self.profiles.len() {
            return;
        }
        if self.profiles[index].profile_id.is_empty() {
            let id = self.next_profile_id(&endpoint.id);
            self.profiles[index].profile_id = id;
        }
        self.profiles[index].set_identity(endpoint);
    }

    /// Save the active chain state into the active profile (or create one).
    pub fn save_state(
        &mut self,
        active: Option<usize>,
        endpoint_id: &str,
        endpoint: Option<&Endpoint>,
        settings: &Settings,
        plugins: Option<&[PluginPorts]>,
    ) -> usize {
        let state = persisted_with_plugins(settings, plugins);
        if let Some(index) = active.filter(|index| *index < self.profiles.len()) {
            let profile = &mut self.profiles[index];
            profile.state = state;
            if let Some(endpoint) = endpoint {
                if profile.endpoint_id.is_empty()
                    || profile.endpoint_id.eq_ignore_ascii_case(&endpoint.id)
                {
                    profile.set_identity(endpoint);
                }
            }
            return index;
        }

        let profile = match endpoint {
            Some(endpoint) => {
                let id = self.next_profile_id(&endpoint.id);
                DeviceProfile::bound(id, endpoint, state)
            }
            None => {
                // No installed endpoint (or only a vanished one): keep the
                // settings in an unassigned profile that a later device adopts.
                let _ = endpoint_id;
                let id = self.next_profile_id("");
                DeviceProfile::unassigned(id, state)
            }
        };
        self.profiles.push(profile);
        self.profiles.len() - 1
    }

    pub fn profile_label(&self, index: usize) -> String {
        let Some(profile) = self.profiles.get(index) else {
            return String::new();
        };
        let mut label = if profile.name.trim().is_empty() {
            "(unnamed device)".to_string()
        } else {
            profile.name.clone()
        };
        if let Some(adapter) = &profile.adapter {
            if !label
                .to_ascii_lowercase()
                .contains(&adapter.to_ascii_lowercase())
            {
                label.push_str(" · ");
                label.push_str(adapter);
            }
        }
        if !profile.endpoint_id.is_empty() {
            let short: String = profile
                .endpoint_id
                .trim_start_matches('{')
                .chars()
                .take(8)
                .collect();
            label.push_str(&format!(" ({short})"));
        }
        label
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| format!("cannot encode settings: {e}"))?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

fn settings_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("ApoStrip").join("settings.json"))
}

/// Directory that holds the live settings file.
pub fn folder() -> Option<PathBuf> {
    settings_path().and_then(|path| path.parent().map(Path::to_path_buf))
}

/// Where a save/load dialog should start: Documents, then the settings folder.
pub fn export_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|home| home.join("Documents"))
        .filter(|dir| dir.is_dir())
        .or_else(folder)
}

/// A loaded central settings file: the ApoStrip settings plus optional full LSP
/// plugin state.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub settings: Settings,
    pub plugins: Option<Vec<PluginPorts>>,
    pub lsp_version: Option<String>,
}

/// Build the persisted form with optional full plugin state.
fn persisted_with_plugins(settings: &Settings, plugins: Option<&[PluginPorts]>) -> Persisted {
    let mut persisted = Persisted::from(settings);
    if let Some(plugins) = plugins {
        persisted.lsp_version = Some(lsp_meta::LSP_VERSION.to_string());
        persisted.lsp_plugins = Some(plugins.to_vec());
    }
    persisted
}

/// Write the chain settings and, when supplied, the full plugin state.
pub fn save_to_with_plugins(
    settings: &Settings,
    plugins: Option<&[PluginPorts]>,
    path: &Path,
) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&persisted_with_plugins(settings, plugins))
        .map_err(|e| format!("cannot encode settings: {e}"))?;
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Read a settings file: the live file, an exported file, or an old AGC/VAD
/// file. The ApoStrip settings are sanitized before they reach the APO; plugin
/// states are returned verbatim for the caller to validate against the
/// current LSP metadata.
pub fn load_from(path: &Path) -> Result<Loaded, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    // `Persisted` has no required fields, so any JSON object would deserialize
    // into defaults and silently reset the chain. Require at least one field we
    // write ourselves.
    if !looks_like_settings(&text) {
        return Err(format!(
            "{} does not look like an ApoStrip settings file",
            path.display()
        ));
    }
    let persisted: Persisted = serde_json::from_str(&text)
        .map_err(|e| format!("{} is not valid settings JSON: {e}", path.display()))?;
    Ok(Loaded {
        settings: Settings::from(persisted.clone()).sanitized(),
        plugins: persisted.lsp_plugins,
        lsp_version: persisted.lsp_version,
    })
}

fn looks_like_settings(text: &str) -> bool {
    const KEYS: [&str; 8] = [
        "enabled",
        "hpf_freq_hz",
        "gate_threshold_db",
        "comp_threshold_db",
        "lim_threshold_db",
        "lim_mode",
        "lim_lookahead_ms",
        "lsp_plugins",
    ];
    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text)
        .map(|fields| KEYS.iter().any(|key| fields.contains_key(*key)))
        .unwrap_or(false)
}

/// The active device selected from the live profile file.
pub struct LoadedLive {
    pub store: LiveStore,
    pub profile: Option<usize>,
    pub settings: Settings,
    pub plugins: Option<Vec<PluginPorts>>,
    /// Candidate old profiles when the endpoint GUID changed ambiguously.
    pub ambiguous: Vec<usize>,
}

/// Load the live per-device settings file, migrating the old flat format.
pub fn load_live(
    endpoint_id: Option<&str>,
    endpoint: Option<&Endpoint>,
    present: &[Endpoint],
) -> LoadedLive {
    load_live_path(settings_path().as_deref(), endpoint_id, endpoint, present)
}

fn load_live_path(
    path: Option<&Path>,
    endpoint_id: Option<&str>,
    endpoint: Option<&Endpoint>,
    present: &[Endpoint],
) -> LoadedLive {
    let mut store = LiveStore::default();
    let mut migrated = false;
    let mut legacy_settings = None;

    if let Some(path) = path {
        if let Ok(text) = std::fs::read_to_string(path) {
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(value) if value.get("profiles").is_some() => {
                    if let Ok(parsed) = serde_json::from_value::<LiveStore>(value) {
                        store = parsed;
                    }
                }
                Ok(_) if looks_like_settings(&text) => {
                    if let Ok(persisted) = serde_json::from_str::<Persisted>(&text) {
                        legacy_settings = Some(Settings::from(persisted).sanitized());
                    }
                }
                _ => {}
            }
        }
    }

    if let Some(settings) = legacy_settings {
        // The old flat file's `lsp_plugins` came from an untagged raw-index
        // snapshot; it cannot be attributed to a mono/stereo layout, so drop it.
        let state = Persisted::from(&settings);
        let profile = match endpoint {
            Some(endpoint) => {
                let id = store.next_profile_id(&endpoint.id);
                DeviceProfile::bound(id, endpoint, state)
            }
            None => {
                let id = store.next_profile_id("");
                DeviceProfile::unassigned(id, state)
            }
        };
        store.profiles.push(profile);
        migrated = true;
    }

    let id = endpoint_id.unwrap_or("");
    let (profile, settings, plugins, ambiguous, relinked) =
        match store.resolve(id, endpoint, present) {
            Resolution::Matched { index, relinked } => {
                let profile = &store.profiles[index];
                (
                    Some(index),
                    Settings::from(profile.state.clone()).sanitized(),
                    profile.state.lsp_plugins.clone(),
                    Vec::new(),
                    relinked,
                )
            }
            Resolution::Ambiguous(indices) => (None, Settings::default(), None, indices, false),
            Resolution::New => (None, Settings::default(), None, Vec::new(), false),
        };

    if migrated || relinked {
        if let Some(path) = path {
            let _ = store.save_to(path);
        }
    }

    LoadedLive {
        store,
        profile,
        settings,
        plugins,
        ambiguous,
    }
}

/// Save the live per-device file.
pub fn save_live(store: &LiveStore) {
    let Some(path) = settings_path() else {
        return;
    };
    let _ = store.save_to(&path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(
        id: &str,
        instance: Option<&str>,
        name: &str,
        adapter: Option<&str>,
        enumerator: Option<&str>,
    ) -> Endpoint {
        Endpoint {
            id: id.to_string(),
            state: 1,
            name: name.to_string(),
            device_instance: instance.map(str::to_string),
            adapter: adapter.map(str::to_string),
            enumerator: enumerator.map(str::to_string),
            label: String::new(),
        }
    }

    #[test]
    fn legacy_agc_file_migrates() {
        let json = r#"{
            "enabled": true,
            "gate_open_dbfs": -45.0,
            "gate_close_dbfs": -52.0,
            "gate_attenuation_db": 80.0,
            "limiter_threshold_db": -2.0,
            "lookahead_ms": 3.0,
            "limiter_attack_ms": 4.0,
            "limiter_release_ms": 50.0,
            "limiter_alr": true,
            "vad_enabled": true,
            "target_dbfs": -20.0
        }"#;
        let persisted: Persisted = serde_json::from_str(json).expect("legacy json");
        let settings = Settings::from(persisted).sanitized();
        assert!(settings.enabled);
        assert_eq!(settings.gate_threshold_db, -45.0);
        assert_eq!(settings.gate_zone_db, -7.0);
        // The old file asked for 80 dB of attenuation; the LSP gate stops at 72.
        assert_eq!(settings.gate_reduction_db, -72.0);
        assert_eq!(settings.lim_threshold_db, -2.0);
        assert_eq!(settings.lim_lookahead_ms, 3.0);
        assert_eq!(settings.lim_attack_ms, 4.0);
        // The old file asked for a 50 ms release; the LSP limiter stops at 20.
        assert_eq!(settings.lim_release_ms, 20.0);
        assert!(settings.lim_alr);
    }

    #[test]
    fn new_file_round_trips() {
        let settings = Settings::lsp_defaults();
        let persisted = Persisted::from(&settings);
        let text = serde_json::to_string(&persisted).expect("serialize");
        assert!(!text.contains("gate_open_dbfs"));
        assert!(!text.contains("vad_enabled"));
        let back: Persisted = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(Settings::from(back).sanitized(), settings);
    }

    fn temp_file(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "apostrip-{tag}-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn exported_settings_load_back_unchanged() {
        let path = temp_file("settings");
        let settings = Settings::quiet_mic_defaults();
        save_to_with_plugins(&settings, None, &path).expect("save");

        // The export must be interchangeable with the old flat live format.
        let text = std::fs::read_to_string(&path).expect("read");
        let persisted: Persisted = serde_json::from_str(&text).expect("flat format");

        let loaded = load_from(&path).expect("load");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            Persisted::from(&settings).comp_makeup_db,
            persisted.comp_makeup_db
        );
        assert_eq!(loaded.settings, settings);
        assert!(loaded.plugins.is_none());
    }

    #[test]
    fn plugin_state_round_trips_verbatim() {
        let path = temp_file("plugins");
        let settings = Settings::lsp_defaults();
        let plugins = vec![
            PluginPorts {
                stage: "gate".to_string(),
                ports: [
                    ("enabled".to_string(), 1.0),
                    ("gt".to_string(), 0.005623413),
                    ("custom_lsp_only".to_string(), 0.75),
                ]
                .into_iter()
                .collect(),
            },
            PluginPorts {
                stage: "limiter".to_string(),
                ports: [("boost".to_string(), 0.0), ("mode".to_string(), 3.0)]
                    .into_iter()
                    .collect(),
            },
        ];
        save_to_with_plugins(&settings, Some(&plugins), &path).expect("save");
        let loaded = load_from(&path).expect("load");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.settings, settings);
        assert_eq!(loaded.plugins.as_deref(), Some(plugins.as_slice()));
        assert_eq!(loaded.lsp_version.as_deref(), Some(lsp_meta::LSP_VERSION));
    }

    #[test]
    fn unrelated_json_is_rejected() {
        let path = temp_file("unrelated");
        std::fs::write(&path, r#"{"name":"not settings"}"#).expect("write");
        let result = load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err(), "a random object must not reset the chain");
    }

    #[test]
    fn legacy_live_file_migrates_into_profile_and_drops_plugins() {
        let path = temp_file("legacy-live");
        let mut persisted = Persisted::from(&Settings::lsp_defaults());
        persisted.comp_threshold_db = -33.0;
        persisted.lsp_version = Some("1.2.38".to_string());
        persisted.lsp_plugins = Some(vec![PluginPorts {
            stage: "hpf".to_string(),
            ports: [("g_in".to_string(), 0.0)].into_iter().collect(),
        }]);
        std::fs::write(&path, serde_json::to_string_pretty(&persisted).unwrap()).unwrap();

        let ep = endpoint(
            "{new}",
            Some("USB\\VID_08BB&PID_2902\\1"),
            "Behringer X1222 Input",
            Some("USB Audio CODEC"),
            Some("USB"),
        );
        let loaded = load_live_path(
            Some(&path),
            Some(&ep.id),
            Some(&ep),
            std::slice::from_ref(&ep),
        );
        assert_eq!(loaded.profile, Some(0));
        assert_eq!(loaded.settings.comp_threshold_db, -33.0);
        assert!(
            loaded.plugins.is_none(),
            "untagged snapshot must be dropped"
        );
        assert_eq!(loaded.store.profiles.len(), 1);
        let profile = &loaded.store.profiles[0];
        assert_eq!(profile.endpoint_id, "{new}");
        assert_eq!(
            profile.device_instance.as_deref(),
            Some("USB\\VID_08BB&PID_2902\\1")
        );
        assert!(profile.state.lsp_plugins.is_none());

        // The file was converged to the profile list.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"profiles\""));
        assert!(!text.contains("lsp_plugins"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn changed_guid_relinks_by_device_instance() {
        let old = endpoint(
            "{old}",
            Some("USB\\VID_1\\inst"),
            "Mic",
            Some("Adapter"),
            Some("USB"),
        );
        let new = endpoint(
            "{new}",
            Some("USB\\VID_1\\inst"),
            "Mic",
            Some("Adapter"),
            Some("USB"),
        );
        let mut store = LiveStore::default();
        let index = store.save_state(
            None,
            &old.id,
            Some(&old),
            &Settings::quiet_mic_defaults(),
            None,
        );
        assert_eq!(store.profiles[index].profile_id, "{old}");

        let resolved = store.resolve(&new.id, Some(&new), std::slice::from_ref(&new));
        assert_eq!(
            resolved,
            Resolution::Matched {
                index,
                relinked: true
            }
        );
        assert_eq!(store.profiles[index].profile_id, "{old}");
        assert_eq!(store.profiles[index].endpoint_id, "{new}");
    }

    #[test]
    fn changed_guid_and_instance_relinks_by_unique_fingerprint() {
        let old = endpoint(
            "{old}",
            Some("old-inst"),
            "Mic",
            Some("Adapter"),
            Some("USB"),
        );
        let new = endpoint(
            "{new}",
            Some("new-inst"),
            "Mic",
            Some("Adapter"),
            Some("USB"),
        );
        let mut store = LiveStore::default();
        let index = store.save_state(
            None,
            &old.id,
            Some(&old),
            &Settings::quiet_mic_defaults(),
            None,
        );

        let resolved = store.resolve(&new.id, Some(&new), std::slice::from_ref(&new));
        assert_eq!(
            resolved,
            Resolution::Matched {
                index,
                relinked: true
            }
        );
        assert_eq!(store.profiles[index].endpoint_id, "{new}");
    }

    #[test]
    fn ambiguous_fingerprint_does_not_relink() {
        let old_a = endpoint("{a}", Some("a-inst"), "Mic", Some("Adapter"), Some("USB"));
        let old_b = endpoint("{b}", Some("b-inst"), "Mic", Some("Adapter"), Some("USB"));
        let new = endpoint(
            "{new}",
            Some("new-inst"),
            "Mic",
            Some("Adapter"),
            Some("USB"),
        );
        let mut store = LiveStore::default();
        store.save_state(
            None,
            &old_a.id,
            Some(&old_a),
            &Settings::quiet_mic_defaults(),
            None,
        );
        store.save_state(
            None,
            &old_b.id,
            Some(&old_b),
            &Settings::lsp_defaults(),
            None,
        );

        let resolved = store.resolve(&new.id, Some(&new), std::slice::from_ref(&new));
        assert_eq!(resolved, Resolution::Ambiguous(vec![0, 1]));
        assert_eq!(store.profiles[0].endpoint_id, "{a}");
        assert_eq!(store.profiles[1].endpoint_id, "{b}");

        store.relink(1, &new);
        assert_eq!(store.profiles[1].endpoint_id, "{new}");
        assert_eq!(store.profiles[1].profile_id, "{b}");
        assert_eq!(store.profiles[0].endpoint_id, "{a}");
    }

    #[test]
    fn profile_claimed_by_present_endpoint_is_not_stolen() {
        let old = endpoint("{old}", Some("inst"), "Mic", Some("Adapter"), Some("USB"));
        let other = endpoint(
            "{other}",
            Some("inst-2"),
            "Mic 2",
            Some("Adapter"),
            Some("USB"),
        );
        let mut store = LiveStore::default();
        store.save_state(None, &old.id, Some(&old), &Settings::default(), None);

        // The old endpoint is still active, so identical hardware cannot take
        // its profile.
        let resolved = store.resolve(&other.id, Some(&other), &[old.clone(), other.clone()]);
        assert_eq!(resolved, Resolution::New);
        assert_eq!(store.profiles[0].endpoint_id, "{old}");
    }

    #[test]
    fn stale_endpoint_entry_does_not_claim_profile() {
        let mut old = endpoint("{old}", Some("inst"), "Mic", Some("Adapter"), Some("USB"));
        let new = endpoint("{new}", Some("inst"), "Mic", Some("Adapter"), Some("USB"));
        old.state = 4; // not present: the old registry entry lingers
        let mut store = LiveStore::default();
        let index = store.save_state(None, &old.id, Some(&old), &Settings::default(), None);

        let resolved = store.resolve(&new.id, Some(&new), &[old.clone(), new.clone()]);
        assert_eq!(
            resolved,
            Resolution::Matched {
                index,
                relinked: true
            }
        );
        assert_eq!(store.profiles[index].endpoint_id, "{new}");
    }

    #[test]
    fn profiles_round_trip_with_plugins() {
        let path = temp_file("store");
        let ep = endpoint("{ep}", Some("inst"), "Mic", Some("Adapter"), Some("USB"));
        let mut store = LiveStore::default();
        let plugins = vec![PluginPorts {
            stage: "gate".to_string(),
            ports: [("cdw".to_string(), 42.0)].into_iter().collect(),
        }];
        store.save_state(
            None,
            &ep.id,
            Some(&ep),
            &Settings::lsp_defaults(),
            Some(&plugins),
        );
        store.save_to(&path).expect("save");
        let loaded: LiveStore =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).expect("parse");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.profiles.len(), 1);
        assert_eq!(loaded.profiles[0].endpoint_id, "{ep}");
        assert_eq!(loaded.profiles[0].device_instance.as_deref(), Some("inst"));
        assert_eq!(
            loaded.profiles[0].state.lsp_plugins.as_deref(),
            Some(plugins.as_slice())
        );
    }
}
