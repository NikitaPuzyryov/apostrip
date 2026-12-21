//! JSON persistence for the controller's settings.
//!
//! `shared::Settings` deliberately does not derive serde, so a local mirror
//! struct owns the on-disk format and converts to/from the shared type. The
//! mirror also carries the removed AGC/VAD fields as optional legacy keys, so
//! an old settings file is migrated on first load. The optional
//! `lsp_plugins` block stores every input control port of the four LSP
//! plugins; see `docs/LSP-STATE.md`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

/// Load the live central settings, including full plugin state when present.
pub fn load_live() -> Loaded {
    let Some(path) = settings_path() else {
        return Loaded {
            settings: Settings::default(),
            plugins: None,
            lsp_version: None,
        };
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Persisted>(&text) {
            Ok(persisted) => {
                let migrated = text.contains("gate_open_dbfs")
                    || text.contains("limiter_threshold_db")
                    || text.contains("limiter_shape")
                    || text.contains("vad_enabled");
                let settings = Settings::from(persisted.clone()).sanitized();
                if migrated {
                    // Converge the file once, dropping the legacy keys.
                    save_live(&settings, persisted.lsp_plugins.as_deref());
                }
                Loaded {
                    settings,
                    plugins: persisted.lsp_plugins,
                    lsp_version: persisted.lsp_version,
                }
            }
            Err(_) => Loaded {
                settings: Settings::default(),
                plugins: None,
                lsp_version: None,
            },
        },
        Err(_) => Loaded {
            settings: Settings::default(),
            plugins: None,
            lsp_version: None,
        },
    }
}

/// Save the live central file, including full plugin state when available.
pub fn save_live(settings: &Settings, plugins: Option<&[PluginPorts]>) {
    let Some(path) = settings_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&persisted_with_plugins(settings, plugins)) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // The export must be interchangeable with the live settings file.
        let text = std::fs::read_to_string(&path).expect("read");
        let persisted: Persisted = serde_json::from_str(&text).expect("live format");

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
}
