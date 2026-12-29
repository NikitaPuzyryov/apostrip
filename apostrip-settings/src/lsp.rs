//! Mapping from the portable [`Settings`](crate::Settings) model to LSP LV2
//! port values.
//!
//! The mapping is intentionally a plain list of `(plugin, symbol, value)`
//! triples: the APO applies it to the already-created `lsp_host::Chain`
//! without allocating, and the offline tools can feed the same list to the
//! same chain.  Symbols are used instead of numeric port indices so an LSP
//! version bump only has to regenerate `lsp-meta`, not this file.

use apostrip_core::{db_to_lin, lin_to_db};
use lsp_meta::PluginKind;

use crate::Settings;

const MAX_LSP_PORTS: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LspPort {
    pub kind: PluginKind,
    pub symbol: &'static str,
    pub value: f32,
}

const EMPTY_PORT: LspPort = LspPort {
    kind: PluginKind::Hpf,
    symbol: "",
    value: 0.0,
};

/// Fixed-capacity, allocation-free list of LSP port writes.
#[derive(Clone, Copy)]
pub struct LspPorts {
    entries: [LspPort; MAX_LSP_PORTS],
    len: usize,
}

impl Default for LspPorts {
    fn default() -> Self {
        Self {
            entries: [EMPTY_PORT; MAX_LSP_PORTS],
            len: 0,
        }
    }
}

impl LspPorts {
    pub fn iter(&self) -> impl Iterator<Item = &LspPort> {
        self.entries[..self.len].iter()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, kind: PluginKind, symbol: &str) -> Option<f32> {
        self.iter()
            .find(|p| p.kind == kind && p.symbol == symbol)
            .map(|p| p.value)
    }

    fn push(&mut self, kind: PluginKind, symbol: &'static str, value: f32) {
        if self.len < MAX_LSP_PORTS {
            self.entries[self.len] = LspPort {
                kind,
                symbol,
                value: if value.is_finite() { value } else { 0.0 },
            };
            self.len += 1;
        }
    }
}

fn on(value: bool) -> f32 {
    if value {
        1.0
    } else {
        0.0
    }
}

/// Translate the user-facing settings into the LSP chain's control ports.
///
/// Parameters that the ApoStrip model does not expose (sidechain routing, FFT
/// graph controls, oversampling) are deliberately left at the LSP defaults.
pub fn to_lsp_ports(settings: &Settings) -> LspPorts {
    let s = settings.sanitized();
    let mut ports = LspPorts::default();

    // High-pass: one LSP `filter` band in IIR mode.  `s` is LSP's slope index
    // (x1..x4 for 12/24/36/48 dB/oct); `fm` is BWC or LRX.
    ports.push(PluginKind::Hpf, "enabled", on(s.hpf_enabled));
    ports.push(PluginKind::Hpf, "mode", 0.0); // IIR: zero added latency
    ports.push(PluginKind::Hpf, "ft", 1.0); // high-pass
    ports.push(
        PluginKind::Hpf,
        "fm",
        if s.hpf_mode == 1 { 4.0 } else { 2.0 },
    );
    ports.push(PluginKind::Hpf, "s", (s.hpf_slope.clamp(1, 4) - 1) as f32);
    ports.push(PluginKind::Hpf, "f", s.hpf_freq_hz);
    ports.push(PluginKind::Hpf, "w", 4.0);
    ports.push(PluginKind::Hpf, "g", 1.0);
    ports.push(PluginKind::Hpf, "q", 0.0);
    ports.push(PluginKind::Hpf, "g_in", 1.0);
    ports.push(PluginKind::Hpf, "g_out", 1.0);

    // Gate.  LSP uses linear gains for threshold/zone/reduction/makeup.
    ports.push(PluginKind::Gate, "enabled", on(s.gate_enabled));
    ports.push(PluginKind::Gate, "gt", db_to_lin(s.gate_threshold_db));
    ports.push(PluginKind::Gate, "gz", db_to_lin(s.gate_zone_db));
    ports.push(PluginKind::Gate, "at", s.gate_attack_ms);
    ports.push(PluginKind::Gate, "rt", s.gate_release_ms);
    ports.push(PluginKind::Gate, "hold", s.gate_hold_ms);
    ports.push(PluginKind::Gate, "gr", db_to_lin(s.gate_reduction_db));
    ports.push(PluginKind::Gate, "mk", db_to_lin(s.gate_makeup_db));
    ports.push(PluginKind::Gate, "sla", s.gate_lookahead_ms);
    ports.push(PluginKind::Gate, "gh", 0.0); // no hysteresis, as in the port
    ports.push(PluginKind::Gate, "sci", 0.0); // internal sidechain
    ports.push(PluginKind::Gate, "scm", 0.0); // peak detector
    ports.push(PluginKind::Gate, "shpm", 0.0);
    ports.push(PluginKind::Gate, "slpm", 0.0);
    ports.push(PluginKind::Gate, "cdr", 0.0);
    ports.push(PluginKind::Gate, "cwt", 1.0);
    ports.push(PluginKind::Gate, "cdw", 100.0);
    ports.push(PluginKind::Gate, "g_in", 1.0);
    ports.push(PluginKind::Gate, "g_out", 1.0);

    // Compressor.  `al` is LSP's attack threshold (the downward threshold);
    // `rrl` stays zero so the release curve is not shifted.
    ports.push(PluginKind::Compressor, "enabled", on(s.comp_enabled));
    ports.push(PluginKind::Compressor, "al", db_to_lin(s.comp_threshold_db));
    ports.push(PluginKind::Compressor, "rrl", 0.0);
    ports.push(PluginKind::Compressor, "cr", s.comp_ratio);
    ports.push(PluginKind::Compressor, "kn", db_to_lin(s.comp_knee_db));
    ports.push(PluginKind::Compressor, "at", s.comp_attack_ms);
    ports.push(PluginKind::Compressor, "rt", s.comp_release_ms);
    ports.push(PluginKind::Compressor, "hold", s.comp_hold_ms);
    ports.push(PluginKind::Compressor, "mk", db_to_lin(s.comp_makeup_db));
    ports.push(PluginKind::Compressor, "sla", s.comp_lookahead_ms);
    ports.push(PluginKind::Compressor, "cm", 0.0); // downward
    ports.push(PluginKind::Compressor, "sct", 0.0); // feed-forward
    ports.push(PluginKind::Compressor, "scm", 0.0); // peak detector
    ports.push(PluginKind::Compressor, "scp", 1.0);
    ports.push(PluginKind::Compressor, "shpm", 0.0);
    ports.push(PluginKind::Compressor, "slpm", 0.0);
    ports.push(PluginKind::Compressor, "cdr", 0.0);
    ports.push(PluginKind::Compressor, "cwt", 1.0);
    ports.push(PluginKind::Compressor, "cdw", 100.0);
    ports.push(PluginKind::Compressor, "g_in", 1.0);
    ports.push(PluginKind::Compressor, "g_out", 1.0);

    // Limiter.
    ports.push(PluginKind::Limiter, "enabled", on(s.lim_enabled));
    ports.push(PluginKind::Limiter, "th", db_to_lin(s.lim_threshold_db));
    ports.push(PluginKind::Limiter, "knee", db_to_lin(s.lim_knee_db));
    ports.push(PluginKind::Limiter, "smooth", s.lim_knee_smooth_db);
    ports.push(PluginKind::Limiter, "mode", s.lim_mode as f32);
    ports.push(PluginKind::Limiter, "lk", s.lim_lookahead_ms);
    ports.push(PluginKind::Limiter, "at", s.lim_attack_ms);
    ports.push(PluginKind::Limiter, "rt", s.lim_release_ms);
    ports.push(PluginKind::Limiter, "alr", on(s.lim_alr));
    ports.push(PluginKind::Limiter, "alr_at", s.lim_alr_attack_ms);
    ports.push(PluginKind::Limiter, "alr_rt", s.lim_alr_release_ms);
    // LSP's boost divides the output by the threshold; the ApoStrip limiter has no
    // such gain, so keep it off or the whole chain reads +1 dB.
    ports.push(PluginKind::Limiter, "boost", 0.0);
    // Stereo-only port; `set_port` ignores it on the mono limiter.
    ports.push(PluginKind::Limiter, "slink", s.lim_linking);
    ports.push(PluginKind::Limiter, "g_in", 1.0);
    ports.push(PluginKind::Limiter, "g_out", 1.0);

    ports
}

/// Apply one native LSP UI port write back to [`Settings`].
///
/// The LSP UI writes floats in the plugin's own units (linear gain for
/// thresholds and makeup, milliseconds for time, index for enums). Only the
/// parameters the ApoStrip model exposes are translated; controls the model does
/// not own (sidechain routing, FFT graph zoom, input/output gain) stay in the
/// shadow chain and are not persisted to the APO.
///
/// Returns `true` when the stored settings changed. The caller sanitizes and
/// publishes the result.
pub fn apply_lsp_port(settings: &mut Settings, kind: PluginKind, symbol: &str, value: f32) -> bool {
    if !value.is_finite() {
        return false;
    }
    let before = *settings;
    let on = value >= 0.5;
    match (kind, symbol) {
        (PluginKind::Hpf, "enabled") => settings.hpf_enabled = on,
        (PluginKind::Hpf, "fm") => {
            // Only the two modes ApoStrip exposes are mapped; RLC/MT variants from
            // the UI collapse to the default Butterworth selection.
            settings.hpf_mode = if value.round() == 4.0 { 1 } else { 0 };
        }
        (PluginKind::Hpf, "s") => {
            settings.hpf_slope = (value.round() as i64 + 1).clamp(1, 4) as u32;
        }
        (PluginKind::Hpf, "f") => settings.hpf_freq_hz = value,

        (PluginKind::Gate, "enabled") => settings.gate_enabled = on,
        (PluginKind::Gate, "gt") => settings.gate_threshold_db = lin_to_db(value),
        (PluginKind::Gate, "gz") => settings.gate_zone_db = lin_to_db(value),
        (PluginKind::Gate, "at") => settings.gate_attack_ms = value,
        (PluginKind::Gate, "rt") => settings.gate_release_ms = value,
        (PluginKind::Gate, "hold") => settings.gate_hold_ms = value,
        (PluginKind::Gate, "gr") => settings.gate_reduction_db = lin_to_db(value),
        (PluginKind::Gate, "mk") => settings.gate_makeup_db = lin_to_db(value),
        (PluginKind::Gate, "sla") => settings.gate_lookahead_ms = value,

        (PluginKind::Compressor, "enabled") => settings.comp_enabled = on,
        (PluginKind::Compressor, "al") => settings.comp_threshold_db = lin_to_db(value),
        (PluginKind::Compressor, "cr") => settings.comp_ratio = value,
        (PluginKind::Compressor, "kn") => settings.comp_knee_db = lin_to_db(value),
        (PluginKind::Compressor, "at") => settings.comp_attack_ms = value,
        (PluginKind::Compressor, "rt") => settings.comp_release_ms = value,
        (PluginKind::Compressor, "hold") => settings.comp_hold_ms = value,
        (PluginKind::Compressor, "mk") => settings.comp_makeup_db = lin_to_db(value),
        (PluginKind::Compressor, "sla") => settings.comp_lookahead_ms = value,

        (PluginKind::Limiter, "enabled") => settings.lim_enabled = on,
        (PluginKind::Limiter, "th") => settings.lim_threshold_db = lin_to_db(value),
        (PluginKind::Limiter, "knee") => settings.lim_knee_db = lin_to_db(value),
        (PluginKind::Limiter, "smooth") => settings.lim_knee_smooth_db = value,
        (PluginKind::Limiter, "mode") => {
            settings.lim_mode = value.round().clamp(0.0, 11.0) as u32;
        }
        (PluginKind::Limiter, "lk") => settings.lim_lookahead_ms = value,
        (PluginKind::Limiter, "at") => settings.lim_attack_ms = value,
        (PluginKind::Limiter, "rt") => settings.lim_release_ms = value,
        (PluginKind::Limiter, "alr") => settings.lim_alr = on,
        (PluginKind::Limiter, "alr_at") => settings.lim_alr_attack_ms = value,
        (PluginKind::Limiter, "alr_rt") => settings.lim_alr_release_ms = value,
        (PluginKind::Limiter, "slink") => settings.lim_linking = value,
        _ => {}
    }
    *settings != before
}

/// True when `symbol` is one of the parameters the ApoStrip [`Settings`] model
/// owns, either as a user-facing field or as a fixed chain choice (`ft` is
/// always high-pass and `mode` is always IIR for zero added latency). These are
/// applied from `Settings`; the full LSP snapshot must leave them alone so stage
/// toggles and presets stay coherent and a snapshot can never turn the
/// high-pass stage into a low-pass filter.
pub fn is_settings_port(kind: PluginKind, symbol: &str) -> bool {
    matches!(
        (kind, symbol),
        (
            PluginKind::Hpf,
            "enabled" | "mode" | "ft" | "fm" | "s" | "f"
        ) | (
            PluginKind::Gate,
            "enabled" | "gt" | "gz" | "at" | "rt" | "hold" | "gr" | "mk" | "sla"
        ) | (
            PluginKind::Compressor,
            "enabled" | "al" | "cr" | "kn" | "at" | "rt" | "hold" | "mk" | "sla"
        ) | (
            PluginKind::Limiter,
            "enabled"
                | "th"
                | "knee"
                | "smooth"
                | "mode"
                | "lk"
                | "at"
                | "rt"
                | "alr"
                | "alr_at"
                | "alr_rt"
                | "slink"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_meta::Variant;

    #[test]
    fn voice_defaults_map_to_expected_ports() {
        let ports = to_lsp_ports(&Settings::default());
        assert_eq!(ports.get(PluginKind::Hpf, "ft"), Some(1.0));
        assert_eq!(ports.get(PluginKind::Hpf, "fm"), Some(2.0));
        assert_eq!(ports.get(PluginKind::Hpf, "mode"), Some(0.0));
        assert!((ports.get(PluginKind::Hpf, "f").unwrap() - 80.0).abs() < 1e-6);

        let gt = ports.get(PluginKind::Gate, "gt").unwrap();
        assert!((gt - 0.005623).abs() < 1e-4, "gate threshold {gt}");
        let gz = ports.get(PluginKind::Gate, "gz").unwrap();
        assert!((gz - 0.501187).abs() < 1e-4, "gate zone {gz}");
        let al = ports.get(PluginKind::Compressor, "al").unwrap();
        assert!((al - 0.125893).abs() < 1e-4, "comp threshold {al}");
        let th = ports.get(PluginKind::Limiter, "th").unwrap();
        assert!((th - 0.891251).abs() < 1e-4, "limiter threshold {th}");
        assert_eq!(ports.get(PluginKind::Limiter, "lk"), Some(5.0));
        assert_eq!(ports.get(PluginKind::Limiter, "alr"), Some(0.0));
        assert_eq!(ports.get(PluginKind::Limiter, "slink"), Some(100.0));
        assert_eq!(ports.get(PluginKind::Limiter, "boost"), Some(0.0));
    }

    #[test]
    fn every_mapped_symbol_exists_in_the_generated_metadata() {
        for p in to_lsp_ports(&Settings::default()).iter() {
            let mono = lsp_meta::plugin(p.kind, Variant::Mono).port(p.symbol);
            let stereo = lsp_meta::plugin(p.kind, Variant::Stereo).port(p.symbol);
            assert!(
                mono.is_some() || stereo.is_some(),
                "unknown LSP port {}:{}",
                p.kind.name(),
                p.symbol
            );
        }
    }

    #[test]
    fn all_values_are_finite() {
        for p in to_lsp_ports(&Settings::default()).iter() {
            assert!(p.value.is_finite(), "port {} is not finite", p.symbol);
        }
    }

    #[test]
    fn ui_ports_round_trip_to_settings() {
        let original = Settings {
            hpf_enabled: true,
            hpf_freq_hz: 123.0,
            hpf_slope: 3,
            hpf_mode: 1,
            gate_enabled: false,
            gate_threshold_db: -51.0,
            gate_zone_db: -4.0,
            gate_attack_ms: 3.5,
            gate_release_ms: 210.0,
            gate_reduction_db: -48.0,
            gate_makeup_db: 2.0,
            comp_enabled: true,
            comp_threshold_db: -31.0,
            comp_ratio: 4.5,
            comp_knee_db: -9.0,
            comp_attack_ms: 7.0,
            comp_release_ms: 140.0,
            comp_makeup_db: 11.0,
            lim_enabled: true,
            lim_threshold_db: -2.5,
            lim_knee_db: -3.0,
            lim_knee_smooth_db: -10.0,
            lim_mode: 3,
            lim_lookahead_ms: 6.0,
            lim_attack_ms: 4.0,
            lim_release_ms: 12.0,
            lim_alr: true,
            lim_alr_attack_ms: 8.0,
            lim_alr_release_ms: 80.0,
            lim_linking: 65.0,
            ..Settings::default()
        };

        let mut back = Settings::default();
        for p in to_lsp_ports(&original).iter() {
            apply_lsp_port(&mut back, p.kind, p.symbol, p.value);
        }
        back = back.sanitized();
        let original = original.sanitized();

        assert_eq!(back.hpf_enabled, original.hpf_enabled);
        assert!((back.hpf_freq_hz - original.hpf_freq_hz).abs() < 1e-3);
        assert_eq!(back.hpf_slope, original.hpf_slope);
        assert_eq!(back.hpf_mode, original.hpf_mode);
        assert_eq!(back.gate_enabled, original.gate_enabled);
        for (a, b) in [
            (back.gate_threshold_db, original.gate_threshold_db),
            (back.gate_zone_db, original.gate_zone_db),
            (back.gate_attack_ms, original.gate_attack_ms),
            (back.gate_release_ms, original.gate_release_ms),
            (back.gate_reduction_db, original.gate_reduction_db),
            (back.gate_makeup_db, original.gate_makeup_db),
            (back.comp_threshold_db, original.comp_threshold_db),
            (back.comp_ratio, original.comp_ratio),
            (back.comp_knee_db, original.comp_knee_db),
            (back.comp_attack_ms, original.comp_attack_ms),
            (back.comp_release_ms, original.comp_release_ms),
            (back.comp_makeup_db, original.comp_makeup_db),
            (back.lim_threshold_db, original.lim_threshold_db),
            (back.lim_knee_db, original.lim_knee_db),
            (back.lim_knee_smooth_db, original.lim_knee_smooth_db),
            (back.lim_lookahead_ms, original.lim_lookahead_ms),
            (back.lim_attack_ms, original.lim_attack_ms),
            (back.lim_release_ms, original.lim_release_ms),
            (back.lim_alr_attack_ms, original.lim_alr_attack_ms),
            (back.lim_alr_release_ms, original.lim_alr_release_ms),
            (back.lim_linking, original.lim_linking),
        ] {
            assert!((a - b).abs() < 1e-3, "{a} != {b}");
        }
        assert_eq!(back.comp_enabled, original.comp_enabled);
        assert_eq!(back.lim_enabled, original.lim_enabled);
        assert_eq!(back.lim_mode, original.lim_mode);
        assert_eq!(back.lim_alr, original.lim_alr);
    }

    #[test]
    fn unmapped_ui_ports_do_not_touch_settings() {
        let mut settings = Settings::default();
        let before = settings;
        assert!(!apply_lsp_port(
            &mut settings,
            PluginKind::Compressor,
            "cdr",
            0.5
        ));
        assert!(!apply_lsp_port(
            &mut settings,
            PluginKind::Hpf,
            "zoom",
            0.25
        ));
        assert_eq!(settings, before);
    }

    #[test]
    fn settings_ports_include_fixed_filter_choices_and_leave_lsp_only_ports() {
        for (kind, symbol) in [
            (PluginKind::Hpf, "enabled"),
            (PluginKind::Hpf, "mode"),
            (PluginKind::Hpf, "ft"),
            (PluginKind::Hpf, "fm"),
            (PluginKind::Hpf, "s"),
            (PluginKind::Hpf, "f"),
            (PluginKind::Gate, "enabled"),
            (PluginKind::Gate, "gt"),
            (PluginKind::Gate, "gz"),
            (PluginKind::Gate, "at"),
            (PluginKind::Gate, "rt"),
            (PluginKind::Gate, "hold"),
            (PluginKind::Gate, "gr"),
            (PluginKind::Gate, "mk"),
            (PluginKind::Gate, "sla"),
            (PluginKind::Compressor, "enabled"),
            (PluginKind::Compressor, "al"),
            (PluginKind::Compressor, "cr"),
            (PluginKind::Compressor, "kn"),
            (PluginKind::Compressor, "at"),
            (PluginKind::Compressor, "rt"),
            (PluginKind::Compressor, "hold"),
            (PluginKind::Compressor, "mk"),
            (PluginKind::Compressor, "sla"),
            (PluginKind::Limiter, "enabled"),
            (PluginKind::Limiter, "th"),
            (PluginKind::Limiter, "knee"),
            (PluginKind::Limiter, "smooth"),
            (PluginKind::Limiter, "mode"),
            (PluginKind::Limiter, "lk"),
            (PluginKind::Limiter, "at"),
            (PluginKind::Limiter, "rt"),
            (PluginKind::Limiter, "alr"),
            (PluginKind::Limiter, "alr_at"),
            (PluginKind::Limiter, "alr_rt"),
            (PluginKind::Limiter, "slink"),
        ] {
            assert!(is_settings_port(kind, symbol), "{}:{}", kind.name(), symbol);
        }
        for (kind, symbol) in [
            (PluginKind::Hpf, "g_in"),
            (PluginKind::Hpf, "g_out"),
            (PluginKind::Hpf, "zoom"),
            (PluginKind::Gate, "sci"),
            (PluginKind::Gate, "cdr"),
            (PluginKind::Gate, "cdw"),
            (PluginKind::Gate, "scm"),
            (PluginKind::Gate, "showmx"),
            (PluginKind::Compressor, "scm"),
            (PluginKind::Compressor, "scr"),
            (PluginKind::Limiter, "boost"),
            (PluginKind::Limiter, "ovs"),
            (PluginKind::Limiter, "dith"),
        ] {
            assert!(
                !is_settings_port(kind, symbol),
                "{}:{} is LSP-only",
                kind.name(),
                symbol
            );
        }
    }
}
