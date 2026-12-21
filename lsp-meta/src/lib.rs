//! Portable metadata for the four LSP LV2 plugins in the ApoStrip chain.
//!
//! The data in [`generated`] is produced by `tools/lsp-ports` from the TTL
//! files of a specific LSP build.  Keeping it portable lets the APO, the
//! controller, the offline tools and the tests agree on port indices without
//! linking anything Windows-specific.

#![forbid(unsafe_code)]

pub mod generated;

pub use generated::LSP_VERSION;

/// One of the four processing stages, in signal order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PluginKind {
    Hpf,
    Gate,
    Compressor,
    Limiter,
}

impl PluginKind {
    pub const ALL: [PluginKind; 4] = [
        PluginKind::Hpf,
        PluginKind::Gate,
        PluginKind::Compressor,
        PluginKind::Limiter,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            PluginKind::Hpf => "high-pass",
            PluginKind::Gate => "gate",
            PluginKind::Compressor => "compressor",
            PluginKind::Limiter => "limiter",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    Mono,
    Stereo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    Audio,
    Control,
    Atom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomBufferType {
    Sequence,
    Chunk,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtomInfo {
    pub buffer_type: AtomBufferType,
    pub min_size: u32,
}

/// One LV2 port of a plugin.
#[derive(Clone, Copy, Debug)]
pub struct PortMeta {
    pub index: u32,
    pub symbol: &'static str,
    pub name: &'static str,
    pub direction: PortDirection,
    pub kind: PortKind,
    pub default: f32,
    pub min: f32,
    pub max: f32,
    /// Port is an `lv2:integer` / `lv2:enumeration` control port.
    pub integer: bool,
    pub toggled: bool,
    pub unit: &'static str,
    pub atom: Option<AtomInfo>,
    pub labels: &'static [(&'static str, f32)],
}

impl PortMeta {
    pub const fn is_audio_input(&self) -> bool {
        matches!(
            (self.kind, self.direction),
            (PortKind::Audio, PortDirection::Input)
        )
    }

    pub const fn is_audio_output(&self) -> bool {
        matches!(
            (self.kind, self.direction),
            (PortKind::Audio, PortDirection::Output)
        )
    }

    pub const fn is_control(&self) -> bool {
        matches!(self.kind, PortKind::Control)
    }

    pub const fn is_atom(&self) -> bool {
        matches!(self.kind, PortKind::Atom)
    }

    /// `out_latency` is the only output the host must interpret for
    /// `GetLatency`; LSP also tags it with `lv2:reportsLatency`.
    pub fn is_latency(&self) -> bool {
        self.symbol == "out_latency"
    }

    pub fn label_for(&self, value: f32) -> Option<&'static str> {
        self.labels
            .iter()
            .find(|(_, v)| (*v - value).abs() < 0.5)
            .map(|(label, _)| *label)
    }
}

/// One plugin in a specific channel variant.
#[derive(Clone, Copy, Debug)]
pub struct PluginMeta {
    pub kind: PluginKind,
    pub variant: Variant,
    pub uri: &'static str,
    pub ui_uri: &'static str,
    pub ports: &'static [PortMeta],
}

impl PluginMeta {
    pub fn port(&self, symbol: &str) -> Option<&'static PortMeta> {
        self.ports.iter().find(|p| p.symbol == symbol)
    }

    pub fn audio_inputs(&self) -> impl Iterator<Item = &'static PortMeta> + '_ {
        self.ports.iter().filter(|p| p.is_audio_input())
    }

    pub fn audio_outputs(&self) -> impl Iterator<Item = &'static PortMeta> + '_ {
        self.ports.iter().filter(|p| p.is_audio_output())
    }

    pub fn latency_port(&self) -> Option<&'static PortMeta> {
        self.ports.iter().find(|p| p.is_latency())
    }

    pub fn max_index(&self) -> u32 {
        self.ports.iter().map(|p| p.index).max().unwrap_or(0)
    }

    pub fn variant_for_channels(channels: usize) -> Variant {
        if channels <= 1 {
            Variant::Mono
        } else {
            Variant::Stereo
        }
    }
}

pub fn plugin(kind: PluginKind, variant: Variant) -> &'static PluginMeta {
    generated::plugin(kind, variant)
}

/// The four plugins in signal order for an endpoint's channel count.
pub fn chain(channels: usize) -> [&'static PluginMeta; 4] {
    generated::chain(channels)
}

pub fn latency_samples(
    channels: usize,
    sample_rate: u32,
    ports: impl Fn(PluginKind) -> i32,
) -> u64 {
    let _ = (channels, sample_rate);
    PluginKind::ALL
        .iter()
        .map(|kind| ports(*kind).max(0) as u64)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_has_four_stages_in_order() {
        let chain = chain(1);
        assert_eq!(chain[0].kind, PluginKind::Hpf);
        assert_eq!(chain[1].kind, PluginKind::Gate);
        assert_eq!(chain[2].kind, PluginKind::Compressor);
        assert_eq!(chain[3].kind, PluginKind::Limiter);
    }

    #[test]
    fn mono_and_stereo_have_matching_latency_ports() {
        for kind in PluginKind::ALL {
            let mono = plugin(kind, Variant::Mono);
            let stereo = plugin(kind, Variant::Stereo);
            assert!(mono.latency_port().is_some(), "{kind:?} mono");
            assert!(stereo.latency_port().is_some(), "{kind:?} stereo");
        }
    }

    #[test]
    fn audio_port_counts_match_variant() {
        for kind in PluginKind::ALL {
            let mono = plugin(kind, Variant::Mono);
            assert_eq!(mono.audio_inputs().count(), 1, "{kind:?} mono in");
            assert_eq!(mono.audio_outputs().count(), 1, "{kind:?} mono out");
            let stereo = plugin(kind, Variant::Stereo);
            assert_eq!(stereo.audio_inputs().count(), 2, "{kind:?} stereo in");
            assert_eq!(stereo.audio_outputs().count(), 2, "{kind:?} stereo out");
        }
    }

    #[test]
    fn filter_defaults_to_iir() {
        let filter = plugin(PluginKind::Hpf, Variant::Mono);
        let mode = filter.port("mode").expect("filter mode port");
        assert_eq!(mode.default, 0.0, "LSP filter mode 0 is IIR");
    }

    #[test]
    fn limiter_lookahead_is_present_and_defaults_to_five_ms() {
        let limiter = plugin(PluginKind::Limiter, Variant::Mono);
        let lookahead = limiter.port("lk").expect("limiter lookahead");
        assert!((lookahead.default - 5.0).abs() < 1e-6);
    }
}
