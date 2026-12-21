//! Group frames, the on/off pill and the LSP-style plugin header.

use egui::{Color32, Ui};

use crate::theme;

/// LSP group box: thin border, schema fill and a title bar across the top.
pub fn group<R>(ui: &mut Ui, title: &str, contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(theme::BG_SCHEMA)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Frame::NONE
                .fill(theme::BG_SCHEMA)
                .inner_margin(egui::Margin::symmetric(5, 3))
                .show(ui, |ui| {
                    ui.label(theme::group_title(title));
                });
            egui::Frame::NONE
                .fill(theme::BG_SCHEMA)
                .inner_margin(egui::Margin::same(4))
                .show(ui, contents)
                .inner
        })
        .inner
}

/// LSP-style plugin header: wordmark, title and on/off LED.
pub fn header(ui: &mut Ui, title: &str, on: bool) {
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new("LSP")
                .size(20.0)
                .strong()
                .color(theme::KSCALE),
        );
        ui.label(
            egui::RichText::new("ApoStrip")
                .size(9.0)
                .color(theme::TEXT_PRIM),
        );
        ui.add_space(10.0);
        ui.label(egui::RichText::new(title).size(13.0).color(theme::TEXT_SEC));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let color = if on {
                theme::RELEASE
            } else {
                theme::GRAPH_PRIM
            };
            ui.label(egui::RichText::new("ON").size(9.0).color(color));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, color);
        });
    });
}

/// Small on/off pill used in the chain overview.
pub fn led(ui: &mut Ui, on: bool, on_color: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    let color = if on { on_color } else { theme::GRAPH_ALT_1 };
    ui.painter().circle_filled(rect.center(), 3.0, color);
    response
}

/// A labelled value in the LSP style.
pub fn value_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).color(theme::TEXT_PRIM));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(value)
                    .monospace()
                    .color(theme::TEXT_SEC),
            );
        });
    });
}
