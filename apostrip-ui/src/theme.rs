//! The LSP dark theme: palette from `modern.xml` (the schema used by recent
//! LSP builds and the Easy Effects embedding), bundled Noto Sans Display, and
//! compact egui styling to match the plugin widget density.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};

// ---------------------------------------------------------------------------
// Palette (LSP `res/main/schema/modern.xml`, exact values)
// ---------------------------------------------------------------------------

pub const BG: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x22);
pub const BG_LIGHT: Color32 = Color32::from_rgb(0x25, 0x27, 0x2E);
pub const BG_SCHEMA: Color32 = Color32::from_rgb(0x25, 0x27, 0x2E);
pub const BG_GRAPH: Color32 = Color32::from_rgb(0x1F, 0x20, 0x25);
pub const TEXT_PRIM: Color32 = Color32::from_rgb(0x80, 0x88, 0xB3);
pub const TEXT_SEC: Color32 = Color32::from_rgb(0xA8, 0xAE, 0xD3);
pub const TEXT_GROUP: Color32 = Color32::from_rgb(0x9E, 0xA6, 0xD1);
pub const BORDER: Color32 = Color32::from_rgb(0x37, 0x39, 0x44);

pub const GRAPH_PRIM: Color32 = Color32::from_rgb(0x63, 0x66, 0x7B);
pub const GRAPH_SEC: Color32 = Color32::from_rgb(0x3D, 0x3F, 0x4B);
pub const GRAPH_ALT_1: Color32 = Color32::from_rgb(0x35, 0x38, 0x41);
pub const GRAPH_ALT_2: Color32 = Color32::from_rgb(0x3D, 0x3F, 0x4B);
pub const GRAPH_ALT_3: Color32 = Color32::from_rgb(0x2A, 0x2C, 0x33);
pub const GRAPH_MESH: Color32 = Color32::from_rgb(0x00, 0xA4, 0xB2);
pub const GRAPH_CENTER: Color32 = Color32::from_rgb(0x00, 0xA4, 0xB2);
pub const GRAPH_MARKER: Color32 = Color32::from_rgb(0x95, 0x33, 0x3B);

pub const KSCALE: Color32 = Color32::from_rgb(0x34, 0x96, 0xAB);
pub const KSCALE_INACTIVE: Color32 = Color32::from_rgb(0x6F, 0x71, 0x85);
pub const KCAP: Color32 = Color32::from_rgb(0x1B, 0x1C, 0x22);

pub const MONO_IN: Color32 = Color32::from_rgb(0xBF, 0x64, 0x55);
pub const MONO: Color32 = Color32::from_rgb(0xCE, 0x6E, 0x5F);
pub const LEFT_IN: Color32 = Color32::from_rgb(0xBF, 0x64, 0x55);
pub const RIGHT_IN: Color32 = Color32::from_rgb(0x71, 0x7E, 0xAE);
pub const LEFT: Color32 = Color32::from_rgb(0xD8, 0x41, 0x2A);
pub const RIGHT: Color32 = Color32::from_rgb(0x50, 0x72, 0xF4);

pub const THRESHOLD: Color32 = Color32::from_rgb(0xC3, 0x44, 0xD3);
pub const THRESHOLD_INACTIVE: Color32 = Color32::from_rgb(0x62, 0x52, 0x63);
pub const ENVELOPE: Color32 = Color32::from_rgb(0x9E, 0x60, 0xEE);
pub const SIDECHAIN: Color32 = Color32::from_rgb(0xC6, 0x52, 0x19);
pub const ATTACK: Color32 = Color32::from_rgb(0xC2, 0x48, 0x7B);
pub const RELEASE: Color32 = Color32::from_rgb(0x00, 0x95, 0x55);
pub const BRIGHT_BLUE: Color32 = Color32::from_rgb(0x56, 0x8E, 0xFF);
pub const CYAN: Color32 = Color32::from_rgb(0x00, 0x90, 0x9E);
pub const BLUE: Color32 = Color32::from_rgb(0x37, 0x7B, 0xFF);
pub const GREEN: Color32 = Color32::from_rgb(0x00, 0x96, 0x00);
pub const RED: Color32 = Color32::from_rgb(0xE5, 0x3F, 0x40);

/// Bundled font, SIL OFL (see `assets/OFL.txt`).
pub const FONT: &[u8] = include_bytes!("../assets/NotoSansDisplay-Regular.ttf");

pub const TITLE_SIZE: f32 = 12.0;
pub const BODY_SIZE: f32 = 10.0;
pub const TICK_SIZE: f32 = 8.0;

pub fn font_data() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(FontData::from_static(FONT)),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "noto".into());
    }
    fonts
}

/// Install the palette and typography into a context. Idempotent.
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(font_data());
    ctx.set_theme(egui::ThemePreference::Dark);

    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(TITLE_SIZE)),
            (TextStyle::Body, FontId::proportional(BODY_SIZE)),
            (TextStyle::Monospace, FontId::monospace(TICK_SIZE)),
            (TextStyle::Button, FontId::proportional(BODY_SIZE)),
            (TextStyle::Small, FontId::proportional(TICK_SIZE)),
        ]
        .into();

        let visuals = &mut style.visuals;
        visuals.dark_mode = true;
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = BG_GRAPH;
        visuals.faint_bg_color = BG_GRAPH;
        visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
        visuals.widgets.noninteractive.bg_fill = BG_SCHEMA;
        visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER);
        visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIM);
        visuals.widgets.inactive.bg_fill = BG_LIGHT;
        visuals.widgets.inactive.weak_bg_fill = BG_LIGHT;
        visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, BORDER);
        visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIM);
        visuals.widgets.hovered.bg_fill = GRAPH_ALT_1;
        visuals.widgets.hovered.weak_bg_fill = GRAPH_ALT_1;
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, GRAPH_PRIM);
        visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT_SEC);
        visuals.widgets.active.bg_fill = GRAPH_ALT_2;
        visuals.widgets.active.weak_bg_fill = GRAPH_ALT_2;
        visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, KSCALE);
        visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT_SEC);
        visuals.selection.bg_fill = KSCALE;
        visuals.selection.stroke = egui::Stroke::new(1.0, TEXT_SEC);
        visuals.override_text_color = Some(TEXT_PRIM);
        style.spacing.item_spacing = egui::vec2(4.0, 3.0);
        style.spacing.button_padding = egui::vec2(6.0, 2.0);
        style.spacing.slider_width = 70.0;
    });
}

/// A group title in the LSP style.
pub fn group_title(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(TITLE_SIZE).color(TEXT_GROUP)
}

/// LSP cyan that is used for active values and markers.
pub fn accent() -> Color32 {
    KSCALE
}
