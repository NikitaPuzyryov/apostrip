//! About dialog: version, repository link, and the licence texts embedded in
//! the executable so a lone `apostrip.exe` still carries its notices.

use apostrip_ui::theme;
use eframe::egui;

pub const REPOSITORY_URL: &str = "https://github.com/NikitaPuzyryov/apostrip";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const LICENSE_TEXT: &str = include_str!("../../LICENSE");
const LGPL_TEXT: &str = include_str!("../../LICENSE.LESSER");
const NOTICES_TEXT: &str = include_str!("../../THIRD_PARTY_NOTICES.md");
const FONT_LICENSE_TEXT: &str = include_str!("../../apostrip-ui/assets/OFL.txt");

const TABS: [(&str, &str); 4] = [
    ("License", LICENSE_TEXT),
    ("LGPL", LGPL_TEXT),
    ("Third-party notices", NOTICES_TEXT),
    ("Font license", FONT_LICENSE_TEXT),
];

#[derive(Default)]
pub struct AboutDialog {
    open: bool,
    tab: usize,
}

impl AboutDialog {
    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let mut open = self.open;
        egui::Window::new("About ApoStrip")
            .collapsible(false)
            .resizable(true)
            .default_width(620.0)
            .default_height(520.0)
            .open(&mut open)
            .show(ctx, |ui| self.ui(ui));
        self.open = open;
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("ApoStrip");
            ui.label(VERSION);
        });
        let lsp = if crate::LSP_VERSION.is_empty() {
            "not embedded"
        } else {
            crate::LSP_VERSION
        };
        ui.label(format!("Embedded LSP runtime: {lsp}"));
        ui.horizontal_wrapped(|ui| {
            ui.label("Source code:");
            ui.hyperlink_to(REPOSITORY_URL, REPOSITORY_URL)
                .on_hover_text("Open the ApoStrip repository in your browser");
        });
        ui.small(
            "ApoStrip is licensed under AGPL-3.0-or-later. It includes \
             LGPL-3.0-or-later components and the Noto Sans Display font \
             under the SIL Open Font License 1.1. Full texts are below.",
        );
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for (index, (title, _)) in TABS.iter().enumerate() {
                ui.selectable_value(&mut self.tab, index, *title);
            }
        });
        ui.separator();
        let text = TABS[self.tab].1;
        let text_id = ui.make_persistent_id(("about-text", self.tab));
        egui::ScrollArea::vertical()
            .id_salt(("about-scroll", self.tab))
            .auto_shrink([false, false])
            .max_height(360.0)
            .show(ui, |ui| {
                let mut shown = text;
                let output = egui::TextEdit::multiline(&mut shown)
                    .id(text_id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::same(0))
                    .font(egui::TextStyle::Monospace)
                    .text_color(theme::TEXT_PRIM)
                    .desired_width(ui.available_width())
                    .desired_rows(18)
                    .show(ui);
                let selected = output
                    .cursor_range
                    .filter(|range| !range.is_empty())
                    .map(|range| range.slice_str(text).to_owned());
                output.response.context_menu(|ui| {
                    if ui
                        .add_enabled(selected.is_some(), egui::Button::new("Copy"))
                        .clicked()
                    {
                        if let Some(selected) = &selected {
                            ui.copy_text(selected.clone());
                        }
                        ui.close();
                    }
                    if ui.button("Copy all").clicked() {
                        ui.copy_text(text.to_owned());
                        ui.close();
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeds_licence_and_notice_texts() {
        assert!(LICENSE_TEXT.contains("GNU AFFERO GENERAL PUBLIC LICENSE"));
        assert!(LGPL_TEXT.contains("GNU LESSER GENERAL PUBLIC LICENSE"));
        assert!(NOTICES_TEXT.contains("Third-party notices"));
        assert!(NOTICES_TEXT.contains("Linux Studio Plugins"));
        assert!(FONT_LICENSE_TEXT.contains("SIL OPEN FONT LICENSE"));
    }
}
