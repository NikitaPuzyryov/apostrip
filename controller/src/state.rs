//! Full LSP plugin state across the shared block and the central settings file.
//!
//! The ApoStrip `Settings` model owns a subset of each plugin's ports. Everything
//! else the native LSP windows expose lives in the shared snapshot, indexed by
//! LV2 port index. These helpers convert between that snapshot, the
//! `PluginPorts` maps stored in JSON, and the ApoStrip-owned overlay.

use std::collections::BTreeMap;

use apostrip_settings::{is_settings_port, to_lsp_ports, Settings};
use lsp_meta::{PluginKind, PortDirection, Variant};
use shared::{SharedBlock, LSP_PORT_SLOTS, LSP_SNAPSHOT_VALUES};

use crate::settings::PluginPorts;

pub fn variant_for_channels(channels: u32) -> Variant {
    if channels <= 1 {
        Variant::Mono
    } else {
        Variant::Stereo
    }
}

/// Only 1- and 2-channel layouts exist in the LSP chain. Zero means the APO
/// has not reported the stream format yet, so a raw-index snapshot cannot be
/// interpreted safely.
pub fn variant_for_known_channels(channels: u32) -> Option<Variant> {
    match channels {
        0 => None,
        1 => Some(Variant::Mono),
        _ => Some(Variant::Stereo),
    }
}

pub fn stage_index(kind: PluginKind) -> usize {
    match kind {
        PluginKind::Hpf => 0,
        PluginKind::Gate => 1,
        PluginKind::Compressor => 2,
        PluginKind::Limiter => 3,
    }
}

pub fn stage_key(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Hpf => "hpf",
        PluginKind::Gate => "gate",
        PluginKind::Compressor => "compressor",
        PluginKind::Limiter => "limiter",
    }
}

pub fn stage_from_key(key: &str) -> Option<PluginKind> {
    match key.to_ascii_lowercase().as_str() {
        "hpf" | "high-pass" | "filter" => Some(PluginKind::Hpf),
        "gate" => Some(PluginKind::Gate),
        "comp" | "compressor" => Some(PluginKind::Compressor),
        "lim" | "limiter" => Some(PluginKind::Limiter),
        _ => None,
    }
}

fn input_control_index(kind: PluginKind, variant: Variant, symbol: &str) -> Option<u32> {
    lsp_meta::plugin(kind, variant)
        .port(symbol)
        .filter(|port| port.direction == PortDirection::Input && port.is_control())
        .map(|port| port.index)
}

/// Overlay the ApoStrip-owned ports from `settings`. The remaining slots keep the
/// exact LSP plugin state.
pub fn overlay_mapped_ports(values: &mut [f32], settings: &Settings, variant: Variant) {
    for port in to_lsp_ports(settings).iter() {
        if !is_settings_port(port.kind, port.symbol) {
            continue;
        }
        let Some(index) = input_control_index(port.kind, variant, port.symbol) else {
            continue;
        };
        let slot = stage_index(port.kind) * LSP_PORT_SLOTS + index as usize;
        if slot < values.len() {
            values[slot] = port.value;
        }
    }
}

/// Convert a snapshot to one `PluginPorts` map per stage, including every
/// input control port the pinned LSP build exposes.
pub fn collect_plugins(values: &[f32], settings: &Settings, variant: Variant) -> Vec<PluginPorts> {
    let mut values = values.to_vec();
    overlay_mapped_ports(&mut values, settings, variant);
    let mut result = Vec::with_capacity(PluginKind::ALL.len());
    for kind in PluginKind::ALL {
        let meta = lsp_meta::plugin(kind, variant);
        let stage = stage_index(kind);
        let mut ports = BTreeMap::new();
        for port in meta
            .ports
            .iter()
            .filter(|port| port.direction == PortDirection::Input && port.is_control())
        {
            let slot = stage * LSP_PORT_SLOTS + port.index as usize;
            if slot < values.len() {
                ports.insert(
                    port.symbol.to_string(),
                    if values[slot].is_finite() {
                        values[slot]
                    } else {
                        0.0
                    },
                );
            }
        }
        result.push(PluginPorts {
            stage: stage_key(kind).to_string(),
            ports,
        });
    }
    result
}

/// Merge a loaded plugin map into a snapshot. Unknown stages/symbols are
/// ignored, so a file made on another variant or LSP build still loads what it
/// can. The ApoStrip settings overlay wins for their ports.
pub fn merge_plugins(
    values: &mut [f32],
    settings: &Settings,
    variant: Variant,
    plugins: &[PluginPorts],
) {
    for plugin in plugins {
        let Some(kind) = stage_from_key(&plugin.stage) else {
            continue;
        };
        let stage = stage_index(kind);
        for (symbol, value) in &plugin.ports {
            if !value.is_finite() {
                continue;
            }
            let Some(index) = input_control_index(kind, variant, symbol) else {
                continue;
            };
            let slot = stage * LSP_PORT_SLOTS + index as usize;
            if slot < values.len() {
                values[slot] = *value;
            }
        }
    }
    overlay_mapped_ports(values, settings, variant);
}

/// Fresh port defaults for one channel layout, starting from ApoStrip's chain
/// choices rather than raw LSP defaults (high-pass `ft=1`, peak detector,
/// limiter boost off, ...). LSP-only ports may still be overridden by a loaded
/// profile or preset via [`merge_plugins`].
pub fn default_values(variant: Variant) -> [f32; LSP_SNAPSHOT_VALUES] {
    let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
    for kind in PluginKind::ALL {
        let stage = stage_index(kind);
        for port in lsp_meta::plugin(kind, variant)
            .ports
            .iter()
            .filter(|port| port.direction == PortDirection::Input && port.is_control())
        {
            let slot = stage * LSP_PORT_SLOTS + port.index as usize;
            if slot < values.len() {
                values[slot] = port.default;
            }
        }
    }
    for port in to_lsp_ports(&Settings::default()).iter() {
        let Some(index) = input_control_index(port.kind, variant, port.symbol) else {
            continue;
        };
        let slot = stage_index(port.kind) * LSP_PORT_SLOTS + index as usize;
        if slot < values.len() {
            values[slot] = port.value;
        }
    }
    values
}

/// Read the full plugin state from the shared block and convert it to maps.
/// Returns `None` when the snapshot is absent, busy, or written for the other
/// channel layout.
pub fn snapshot_from_block(block: &SharedBlock, settings: &Settings) -> Option<Vec<PluginPorts>> {
    if block.lsp_generation() == 0 {
        return None;
    }
    let (_, channels) = block.format();
    let variant = variant_for_known_channels(channels)?;
    let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
    if !block.read_lsp_ports(&mut values, channels) {
        return None;
    }
    Some(collect_plugins(&values, settings, variant))
}

/// Publish a loaded plugin map to the shared block. Existing LSP-only values
/// are preserved when the file is partial; the ApoStrip overlay is applied last.
pub fn apply_to_block(
    block: &SharedBlock,
    settings: &Settings,
    plugins: &[PluginPorts],
) -> Result<(), String> {
    let (_, channels) = block.format();
    let variant = variant_for_known_channels(channels)
        .ok_or_else(|| "the audio stream format is not known yet".to_string())?;
    let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
    if block.lsp_generation() != 0 && block.read_lsp_ports(&mut values, channels) {
        // keep the exact existing LSP-only values for a partial file
    } else {
        values = default_values(variant);
    }
    merge_plugins(&mut values, settings, variant, plugins);
    if block.write_lsp_ports(&values, channels) {
        Ok(())
    } else {
        Err("could not publish the LSP plugin state".to_string())
    }
}

/// Publish a complete device-profile snapshot. Unlike [`apply_to_block`], a
/// missing plugin map means LSP defaults instead of preserving whatever the
/// previous device left in the shared block.
pub fn apply_profile_to_block(
    block: &SharedBlock,
    settings: &Settings,
    plugins: Option<&[PluginPorts]>,
) -> Result<(), String> {
    let (_, channels) = block.format();
    let variant = variant_for_known_channels(channels)
        .ok_or_else(|| "the audio stream format is not known yet".to_string())?;
    let mut values = default_values(variant);
    merge_plugins(&mut values, settings, variant, plugins.unwrap_or(&[]));
    if block.write_lsp_ports(&values, channels) {
        Ok(())
    } else {
        Err("could not publish the LSP plugin state".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_port_fits_the_shared_slots() {
        for variant in [Variant::Mono, Variant::Stereo] {
            for kind in PluginKind::ALL {
                for port in lsp_meta::plugin(kind, variant)
                    .ports
                    .iter()
                    .filter(|port| port.direction == PortDirection::Input && port.is_control())
                {
                    assert!(
                        (port.index as usize) < LSP_PORT_SLOTS,
                        "{} {} port {} does not fit",
                        kind.name(),
                        if variant == Variant::Mono {
                            "mono"
                        } else {
                            "stereo"
                        },
                        port.symbol
                    );
                }
            }
        }
    }

    #[test]
    fn profile_defaults_keep_apostrip_chain_choices() {
        let block = Box::new(SharedBlock::default());
        block.set_format(48_000, 1);
        let settings = Settings::default();
        apply_profile_to_block(&block, &settings, None).expect("publish defaults");

        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        assert!(block.read_lsp_ports(&mut values, 1));
        for port in to_lsp_ports(&settings).iter() {
            let Some(index) = input_control_index(port.kind, Variant::Mono, port.symbol) else {
                continue;
            };
            let slot = stage_index(port.kind) * LSP_PORT_SLOTS + index as usize;
            assert_eq!(
                values[slot],
                port.value,
                "snapshot default overrode {}:{}",
                port.kind.name(),
                port.symbol
            );
        }
        // Explicitly pin the ports whose LSP defaults are wrong for ApoStrip:
        // high-pass (not LSP's default low-pass), peak detector, boost off.
        let hpf_ft = input_control_index(PluginKind::Hpf, Variant::Mono, "ft").unwrap();
        assert_eq!(
            values[stage_index(PluginKind::Hpf) * LSP_PORT_SLOTS + hpf_ft as usize],
            1.0
        );
        let lim_boost = input_control_index(PluginKind::Limiter, Variant::Mono, "boost").unwrap();
        assert_eq!(
            values[stage_index(PluginKind::Limiter) * LSP_PORT_SLOTS + lim_boost as usize],
            0.0
        );
    }

    #[test]
    fn stale_lowpass_in_profile_is_corrected_to_highpass() {
        let block = Box::new(SharedBlock::default());
        block.set_format(48_000, 2);
        let settings = Settings::default();
        let variant = Variant::Stereo;
        let hpf_ft = input_control_index(PluginKind::Hpf, variant, "ft").unwrap();
        let gate_cdw = input_control_index(PluginKind::Gate, variant, "cdw").unwrap();
        let plugins = vec![
            PluginPorts {
                stage: "hpf".into(),
                ports: BTreeMap::from([("ft".to_string(), 0.0)]),
            },
            PluginPorts {
                stage: "gate".into(),
                ports: BTreeMap::from([("cdw".to_string(), 42.0)]),
            },
        ];

        apply_profile_to_block(&block, &settings, Some(&plugins)).expect("publish profile");
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        assert!(block.read_lsp_ports(&mut values, 2));
        assert_eq!(
            values[stage_index(PluginKind::Hpf) * LSP_PORT_SLOTS + hpf_ft as usize],
            1.0
        );
        // LSP-only values still round-trip.
        assert_eq!(
            values[stage_index(PluginKind::Gate) * LSP_PORT_SLOTS + gate_cdw as usize],
            42.0
        );
    }

    #[test]
    fn merged_plugin_state_round_trips_through_maps() {
        let settings = Settings::lsp_defaults();
        let variant = Variant::Mono;
        let mut values = [0.0f32; LSP_SNAPSHOT_VALUES];
        // Pretend the APO published defaults for every stage.
        for kind in PluginKind::ALL {
            let meta = lsp_meta::plugin(kind, variant);
            let stage = stage_index(kind);
            for port in meta
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.is_control())
            {
                values[stage * LSP_PORT_SLOTS + port.index as usize] = port.default;
            }
        }
        // An LSP-only value that the ApoStrip model does not own.
        let gate_stage = stage_index(PluginKind::Gate);
        let gate_meta = lsp_meta::plugin(PluginKind::Gate, variant);
        let cdw = gate_meta.port("cdw").expect("gate cdw");
        values[gate_stage * LSP_PORT_SLOTS + cdw.index as usize] = 42.0;

        let plugins = collect_plugins(&values, &settings, variant);
        let gate = plugins
            .iter()
            .find(|plugin| plugin.stage == "gate")
            .expect("gate state");
        assert_eq!(gate.ports.get("cdw"), Some(&42.0));

        let mut restored = [0.0f32; LSP_SNAPSHOT_VALUES];
        merge_plugins(&mut restored, &settings, variant, &plugins);
        assert_eq!(
            restored[gate_stage * LSP_PORT_SLOTS + cdw.index as usize],
            42.0
        );

        // Every ApoStrip-owned port is exactly the value derived from Settings.
        for port in to_lsp_ports(&settings).iter() {
            if !is_settings_port(port.kind, port.symbol) {
                continue;
            }
            let Some(index) = input_control_index(port.kind, variant, port.symbol) else {
                continue;
            };
            let slot = stage_index(port.kind) * LSP_PORT_SLOTS + index as usize;
            assert_eq!(
                restored[slot],
                port.value,
                "{}:{}",
                port.kind.name(),
                port.symbol
            );
        }
    }
}
