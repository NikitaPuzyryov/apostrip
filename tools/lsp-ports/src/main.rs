//! Generate `lsp-meta/src/generated.rs` from the TTL files of an LSP LV2
//! bundle.
//!
//! The LSP TTL files are machine generated and deliberately regular, so this
//! parser only understands the small subset the host needs.  Keeping the
//! parser here (instead of pulling an RDF stack into the workspace) makes a
//! version bump a one-command operation:
//!
//! ```text
//! cargo run -p lsp-ports -- --bundle <bundle> --version 1.2.37 --write
//! ```
//!
//! `--check` is the release-mode gate: it fails when the checked-in table does
//! not match the bundle that was actually built.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Hpf,
    Gate,
    Compressor,
    Limiter,
}

impl Kind {
    fn rust(self) -> &'static str {
        match self {
            Kind::Hpf => "PluginKind::Hpf",
            Kind::Gate => "PluginKind::Gate",
            Kind::Compressor => "PluginKind::Compressor",
            Kind::Limiter => "PluginKind::Limiter",
        }
    }

    fn static_prefix(self) -> &'static str {
        match self {
            Kind::Hpf => "HPF",
            Kind::Gate => "GATE",
            Kind::Compressor => "COMPRESSOR",
            Kind::Limiter => "LIMITER",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    Mono,
    Stereo,
}

impl Variant {
    fn rust(self) -> &'static str {
        match self {
            Variant::Mono => "Variant::Mono",
            Variant::Stereo => "Variant::Stereo",
        }
    }

    fn static_suffix(self) -> &'static str {
        match self {
            Variant::Mono => "MONO",
            Variant::Stereo => "STEREO",
        }
    }
}

const FILES: &[(&str, Kind, Variant)] = &[
    ("filter_mono", Kind::Hpf, Variant::Mono),
    ("filter_stereo", Kind::Hpf, Variant::Stereo),
    ("gate_mono", Kind::Gate, Variant::Mono),
    ("gate_stereo", Kind::Gate, Variant::Stereo),
    ("compressor_mono", Kind::Compressor, Variant::Mono),
    ("compressor_stereo", Kind::Compressor, Variant::Stereo),
    ("limiter_mono", Kind::Limiter, Variant::Mono),
    ("limiter_stereo", Kind::Limiter, Variant::Stereo),
];

#[derive(Default)]
struct Args {
    bundle: Option<PathBuf>,
    version: String,
    write: bool,
    check: bool,
    stdout: bool,
}

fn usage() -> ! {
    eprintln!(
        "usage: lsp-ports --bundle <dir> [--version V] (--write | --check | --stdout)\n\
         \n\
         Defaults:\n\
           --bundle 'C:\\Program Files\\Common Files\\LV2\\lsp-plugins.lv2'\n\
           --version unknown\n\
           --check"
    );
    std::process::exit(2);
}

fn parse_args() -> Args {
    let mut args = Args {
        version: "unknown".to_string(),
        ..Args::default()
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--bundle" => args.bundle = Some(PathBuf::from(it.next().unwrap_or_else(|| usage()))),
            "--version" => args.version = it.next().unwrap_or_else(|| usage()),
            "--write" => args.write = true,
            "--check" => args.check = true,
            "--stdout" => args.stdout = true,
            "-h" | "--help" => usage(),
            other => {
                eprintln!("unknown argument: {other}");
                usage();
            }
        }
    }
    if !args.write && !args.check && !args.stdout {
        args.check = true;
    }
    if args.bundle.is_none() {
        args.bundle = Some(PathBuf::from(
            r"C:\Program Files\Common Files\LV2\lsp-plugins.lv2",
        ));
    }
    args
}

fn read_prefixes(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("@prefix ") else {
            continue;
        };
        let Some(colon) = rest.find(':') else {
            continue;
        };
        let name = rest[..colon].trim().to_string();
        let rest = rest[colon + 1..].trim_start();
        if let Some(open) = rest.find('<') {
            if let Some(close) = rest[open + 1..].find('>') {
                map.insert(name, rest[open + 1..open + 1 + close].to_string());
            }
        }
    }
    map
}

fn string_after(text: &str, key: &str) -> Option<String> {
    let rest = text.find(key).map(|i| &text[i + key.len()..])?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn number_after(text: &str, key: &str) -> Option<f32> {
    let rest = text.find(key).map(|i| &text[i + key.len()..])?;
    let token = rest
        .trim_start()
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | ',' | ']' | '['))
        .next()?;
    token.parse::<f32>().ok()
}

fn int_after(text: &str, key: &str) -> Option<u32> {
    number_after(text, key).map(|v| v as u32)
}

#[derive(Clone, Copy)]
enum Direction {
    Input,
    Output,
}

#[derive(Clone, Copy)]
enum PortKind {
    Audio,
    Control,
    Atom,
}

#[derive(Clone, Copy)]
enum AtomBuffer {
    Sequence,
    Chunk,
    Other,
}

struct Port {
    index: u32,
    symbol: String,
    name: String,
    direction: Direction,
    kind: PortKind,
    default: f32,
    min: f32,
    max: f32,
    integer: bool,
    toggled: bool,
    unit: String,
    atom: Option<(AtomBuffer, u32)>,
    labels: Vec<(String, f32)>,
}

fn parse_ports(text: &str) -> Result<Vec<Port>, String> {
    let mut ports = Vec::new();
    let mut search = 0usize;
    while let Some(rel) = find_port_marker(&text[search..]) {
        let abs = search + rel;
        let Some(start) = text[..abs].rfind('[') else {
            break;
        };
        let Some(end) = matching_bracket(text, start) else {
            return Err("unterminated port block".to_string());
        };
        let part = &text[start..=end];
        search = end + 1;

        let is_input = part.contains("a lv2:InputPort");
        let is_output = part.contains("a lv2:OutputPort");
        if !is_input && !is_output {
            continue;
        }
        let Some(index) = int_after(part, "lv2:index") else {
            continue;
        };
        let Some(symbol) = string_after(part, "lv2:symbol") else {
            continue;
        };
        let kind = if part.contains("lv2:AudioPort") {
            PortKind::Audio
        } else if part.contains("atom:AtomPort") {
            PortKind::Atom
        } else {
            PortKind::Control
        };
        let direction = if is_output {
            Direction::Output
        } else {
            Direction::Input
        };
        let name = string_after(part, "lv2:name").unwrap_or_else(|| symbol.clone());
        let default = number_after(part, "lv2:default").unwrap_or(0.0);
        let min = number_after(part, "lv2:minimum").unwrap_or(0.0);
        let max = number_after(part, "lv2:maximum").unwrap_or(0.0);
        let integer = (part.contains("lv2:integer") || part.contains("lv2:enumeration"))
            && !part.contains("lv2:toggled");
        let toggled = part.contains("lv2:toggled");
        let unit = string_after(part, "units:symbol").unwrap_or_default();
        let atom = if matches!(kind, PortKind::Atom) {
            let size = int_after(part, "rsz:minimumSize").unwrap_or(0);
            let buffer = if part.contains("atom:Sequence") {
                AtomBuffer::Sequence
            } else if part.contains("atom:Chunk") {
                AtomBuffer::Chunk
            } else {
                AtomBuffer::Other
            };
            Some((buffer, size))
        } else {
            None
        };
        let labels = parse_labels(part);
        ports.push(Port {
            index,
            symbol,
            name,
            direction,
            kind,
            default,
            min,
            max,
            integer,
            toggled,
            unit,
            atom,
            labels,
        });
    }
    ports.sort_by_key(|p| p.index);
    for pair in ports.windows(2) {
        if pair[0].index == pair[1].index {
            return Err(format!(
                "duplicate port index {} ({} and {})",
                pair[0].index, pair[0].symbol, pair[1].symbol
            ));
        }
    }
    Ok(ports)
}

fn find_port_marker(text: &str) -> Option<usize> {
    let a = text.find("a lv2:InputPort");
    let b = text.find("a lv2:OutputPort");
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn matching_bracket(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (offset, ch) in text[start..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_labels(part: &str) -> Vec<(String, f32)> {
    let Some(start) = part.find("lv2:scalePoint") else {
        return Vec::new();
    };
    let section = &part[start..];
    let mut labels = Vec::new();
    let mut rest = section;
    while let Some(pos) = rest.find("rdfs:label") {
        let after = &rest[pos..];
        if let (Some(label), Some(vpos)) =
            (string_after(after, "rdfs:label"), after.find("rdf:value"))
        {
            if let Some(value) = number_after(&after[vpos..], "rdf:value") {
                labels.push((label, value));
            }
        }
        rest = &after["rdfs:label".len()..];
        if rest.is_empty() {
            break;
        }
    }
    labels
}

fn f32_lit(value: f32) -> String {
    if value.is_nan() {
        "f32::NAN".to_string()
    } else if value.is_infinite() {
        if value.is_sign_negative() {
            "f32::NEG_INFINITY".to_string()
        } else {
            "f32::INFINITY".to_string()
        }
    } else {
        let mut s = format!("{value:?}");
        if !s.contains('.') && !s.contains('e') && !s.contains('E') {
            s.push_str(".0");
        }
        s
    }
}

fn str_lit(value: &str) -> String {
    format!("{value:?}")
}

fn emit_plugin(
    out: &mut String,
    name: &str,
    plugin_uri: &str,
    ui_uri: &str,
    kind: Kind,
    variant: Variant,
    ports: &[Port],
) {
    let prefix = format!("{}_{}", kind.static_prefix(), variant.static_suffix());
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(out, "pub static {prefix}_PORTS: &[PortMeta] = &[");
    for port in ports {
        let direction = match port.direction {
            Direction::Input => "PortDirection::Input",
            Direction::Output => "PortDirection::Output",
        };
        let kind_rust = match port.kind {
            PortKind::Audio => "PortKind::Audio",
            PortKind::Control => "PortKind::Control",
            PortKind::Atom => "PortKind::Atom",
        };
        let atom = match port.atom {
            None => "None".to_string(),
            Some((buffer, size)) => {
                let buffer = match buffer {
                    AtomBuffer::Sequence => "AtomBufferType::Sequence",
                    AtomBuffer::Chunk => "AtomBufferType::Chunk",
                    AtomBuffer::Other => "AtomBufferType::Other",
                };
                format!("Some(AtomInfo {{ buffer_type: {buffer}, min_size: {size} }})")
            }
        };
        let labels = if port.labels.is_empty() {
            "&[]".to_string()
        } else {
            let body = port
                .labels
                .iter()
                .map(|(label, value)| format!("({}, {})", str_lit(label), f32_lit(*value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("&[{body}]")
        };
        let _ = writeln!(
            out,
            "    PortMeta {{ index: {}, symbol: {}, name: {}, direction: {direction}, kind: {kind_rust}, default: {}, min: {}, max: {}, integer: {}, toggled: {}, unit: {}, atom: {atom}, labels: {labels} }},",
            port.index,
            str_lit(&port.symbol),
            str_lit(&port.name),
            f32_lit(port.default),
            f32_lit(port.min),
            f32_lit(port.max),
            port.integer,
            port.toggled,
            str_lit(&port.unit),
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out, "#[rustfmt::skip]");
    let _ = writeln!(
        out,
        "pub static {prefix}: PluginMeta = PluginMeta {{ kind: {}, variant: {}, uri: {}, ui_uri: {}, ports: {prefix}_PORTS }};",
        kind.rust(),
        variant.rust(),
        str_lit(plugin_uri),
        str_lit(ui_uri),
    );
    let _ = writeln!(out, "// {name}: {} ports\n", ports.len());
}

fn generate(bundle: &Path, version: &str) -> Result<String, String> {
    let mut plugins = Vec::new();
    for (name, kind, variant) in FILES {
        let path = bundle.join(format!("{name}.ttl"));
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let prefixes = read_prefixes(&text);
        let plugin_prefix = prefixes
            .get("plug")
            .cloned()
            .unwrap_or_else(|| "http://lsp-plug.in/plugins/lv2/".to_string());
        let ui_prefix = prefixes
            .get("plug_ui")
            .cloned()
            .unwrap_or_else(|| "http://lsp-plug.in/ui/lv2/".to_string());
        let plugin_uri = format!("{plugin_prefix}{name}");
        let ui_uri = format!("{ui_prefix}{name}");
        let subject = format!("plug:{name}");
        let ui_subject = format!("plug_ui:{name}");
        if !text.lines().any(|line| line.trim() == subject) {
            return Err(format!("{name}.ttl: plugin subject {subject} not found"));
        }
        if !text.lines().any(|line| line.trim() == ui_subject) {
            return Err(format!("{name}.ttl: UI subject {ui_subject} not found"));
        }
        let ports = parse_ports(&text)?;
        if ports.is_empty() {
            return Err(format!("{name}.ttl: no ports parsed"));
        }
        if !ports.iter().any(|p| p.symbol == "out_latency") {
            let symbols = ports
                .iter()
                .map(|p| format!("{}:{}", p.index, p.symbol))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "{name}.ttl: out_latency port missing (parsed {symbols})"
            ));
        }
        plugins.push((name.to_string(), plugin_uri, ui_uri, *kind, *variant, ports));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! @generated by `cargo run -p lsp-ports -- --write`."
    );
    let _ = writeln!(
        out,
        "//! Source: LSP {version} LV2 TTLs. Do not edit by hand.\n"
    );
    let _ = writeln!(out, "use crate::{{");
    let _ = writeln!(
        out,
        "    AtomBufferType, AtomInfo, PluginKind, PluginMeta, PortDirection, PortKind, PortMeta, Variant,"
    );
    let _ = writeln!(out, "}};\n");
    let _ = writeln!(out, "pub const LSP_VERSION: &str = {};\n", str_lit(version));
    for (name, plugin_uri, ui_uri, kind, variant, ports) in &plugins {
        emit_plugin(&mut out, name, plugin_uri, ui_uri, *kind, *variant, ports);
    }

    let _ = writeln!(
        out,
        "pub fn plugin(kind: PluginKind, variant: Variant) -> &'static PluginMeta {{"
    );
    let _ = writeln!(out, "    match (kind, variant) {{");
    for (_, _, _, kind, variant, _) in &plugins {
        let prefix = format!("{}_{}", kind.static_prefix(), variant.static_suffix());
        let _ = writeln!(
            out,
            "        ({}, {}) => &{prefix},",
            kind.rust(),
            variant.rust()
        );
    }
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}\n");

    let _ = writeln!(
        out,
        "pub fn chain(channels: usize) -> [&'static PluginMeta; 4] {{"
    );
    let _ = writeln!(out, "    let variant = if channels <= 1 {{");
    let _ = writeln!(out, "        Variant::Mono");
    let _ = writeln!(out, "    }} else {{");
    let _ = writeln!(out, "        Variant::Stereo");
    let _ = writeln!(out, "    }};");
    let _ = writeln!(out, "    [");
    for kind in [Kind::Hpf, Kind::Gate, Kind::Compressor, Kind::Limiter] {
        let _ = writeln!(out, "        plugin({}, variant),", kind.rust());
    }
    let _ = writeln!(out, "    ]");
    let _ = writeln!(out, "}}");

    Ok(out)
}

fn main() {
    let args = parse_args();
    let bundle = args.bundle.as_ref().expect("bundle");
    let text = match generate(bundle, &args.version) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("lsp-ports: {e}");
            std::process::exit(1);
        }
    };
    let dest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("lsp-meta")
        .join("src")
        .join("generated.rs");
    if args.stdout {
        print!("{text}");
    }
    if args.write {
        std::fs::write(&dest, &text).unwrap_or_else(|e| {
            eprintln!("lsp-ports: write {}: {e}", dest.display());
            std::process::exit(1);
        });
        println!("wrote {}", dest.display());
    }
    if args.check {
        match std::fs::read_to_string(&dest) {
            Ok(old) if old.replace("\r\n", "\n") == text => {
                println!("{} is up to date", dest.display())
            }
            Ok(_) => {
                eprintln!(
                    "{} is stale; run `cargo run -p lsp-ports -- --bundle <bundle> --version {} --write`",
                    dest.display(),
                    args.version
                );
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("lsp-ports: read {}: {e}", dest.display());
                std::process::exit(1);
            }
        }
    }
}
