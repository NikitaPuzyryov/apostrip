//! Graph-only chain overview, laid out like the LSP plugin UIs: a wide time
//! graph, a column of segmented meters, gain-reduction graphs and the
//! input/output meters.

use std::collections::VecDeque;

use apostrip_settings::{Meters, Settings};
use lsp_meta::PluginKind;

use crate::{graph, group, history_points, meter, theme};

const HISTORY_SPAN: f32 = 5.0;

// ---------------------------------------------------------------------------
// Chain overview
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn chain(
    ui: &mut egui::Ui,
    settings: &mut Settings,
    meters: &Meters,
    in_hist: &VecDeque<f32>,
    out_hist: &VecDeque<f32>,
    in_peak_hold_db: f32,
    out_peak_hold_db: f32,
    lim_hist: &VecDeque<f32>,
    plugins_available: bool,
    open_plugins: &[PluginKind],
) -> Option<PluginKind> {
    let mut clicked_plugin = None;
    group(ui, "Chain", |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut settings.enabled, "Processing enabled");
            ui.separator();
            let stages = [
                (PluginKind::Hpf, "HPF", &mut settings.hpf_enabled),
                (PluginKind::Gate, "Gate", &mut settings.gate_enabled),
                (
                    PluginKind::Compressor,
                    "Compressor",
                    &mut settings.comp_enabled,
                ),
                (PluginKind::Limiter, "Limiter", &mut settings.lim_enabled),
            ];
            for (index, (kind, name, enabled)) in stages.into_iter().enumerate() {
                if index > 0 {
                    arrow(ui);
                }
                let open = open_plugins.contains(&kind);
                if stage(ui, kind, name, enabled, plugins_available, open) {
                    clicked_plugin = Some(kind);
                }
            }
        });
    });

    ui.add_space(4.0);
    let in_rms = meters.in_rms_l_db;
    let out_rms = meters.out_rms_l_db;
    // `meters` already carries the display peak and true-power RMS; the
    // hold values come from the same ballistics state.
    let channels = [
        meter::Channel::new(meters.in_peak_l_db, theme::LEFT_IN)
            .rms(in_rms)
            .hold(in_peak_hold_db),
        meter::Channel::new(meters.out_peak_l_db, theme::LEFT)
            .rms(out_rms)
            .hold(out_peak_hold_db),
    ];
    // The right column holds the meters and the gain-reduction readouts. Give
    // it an explicit width: a shrinking column used to collapse to the width
    // of the meter bars and leave dead space beside the graph.
    let right_width = 168.0;
    let graph_width = (ui.available_width() - right_width - ui.spacing().item_spacing.x).max(240.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(graph_width, 340.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                group(ui, "TIME GRAPH", |ui| {
                    time_graph(ui, 300.0, in_hist, out_hist, lim_hist, -1.0, true);
                });
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(right_width, 340.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                group(ui, "Signal", |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 215.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.horizontal(|ui| {
                                meter::MeterCluster::new("In", &channels[..1], -60.0, 0.0)
                                    .show(ui, 215.0);
                                meter::MeterCluster::new("Out", &channels[1..], -60.0, 0.0)
                                    .show(ui, 215.0);
                            });
                        },
                    );
                    ui.label(
                        egui::RichText::new("RMS / peak hold")
                            .size(8.0)
                            .color(theme::TEXT_PRIM),
                    )
                    .on_hover_text(
                        "RMS: 300 ms true-power integration. Peak: fast decay with \
                         a 20 s hold.",
                    );
                    group::value_row(ui, "In", &format!("{in_rms:.1} / {in_peak_hold_db:.1} dB"));
                    group::value_row(
                        ui,
                        "Out",
                        &format!("{out_rms:.1} / {out_peak_hold_db:.1} dB"),
                    );
                    group::value_row(ui, "Gate GR", &format!("{:.1} dB", meters.gate_gr_db));
                    group::value_row(ui, "Comp GR", &format!("{:.1} dB", meters.comp_gr_db));
                    group::value_row(ui, "Lim GR", &format!("{:.1} dB", meters.lim_gr_db));
                });
            },
        );
    });

    clicked_plugin
}

fn stage(
    ui: &mut egui::Ui,
    kind: PluginKind,
    name: &str,
    enabled: &mut bool,
    plugins_available: bool,
    open: bool,
) -> bool {
    let mut clicked = false;
    egui::Frame::NONE
        .fill(if open {
            theme::BG_LIGHT
        } else {
            theme::BG_GRAPH
        })
        .stroke(if open {
            egui::Stroke::new(1.0, theme::KSCALE)
        } else {
            egui::Stroke::new(1.0, theme::BORDER)
        })
        .inner_margin(egui::Margin::same(5))
        .show(ui, |ui| {
            // Without a width a centered column claims everything that is
            // left in the row, so only the first stage stayed visible.
            ui.set_width(72.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(name)
                        .size(theme::TITLE_SIZE)
                        .color(theme::TEXT_GROUP),
                );
                group::led(ui, *enabled, theme::GRAPH_MESH);
                ui.checkbox(enabled, "on");
                let label = if open { "Close" } else { "Open" };
                let tooltip = if !plugins_available {
                    "The LSP runtime is not installed.".to_string()
                } else if open {
                    format!("Close the native LSP {} window.", kind.name())
                } else {
                    format!("Open the native LSP {} window.", kind.name())
                };
                if ui
                    .add_enabled(plugins_available, egui::Button::new(label))
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    clicked = true;
                }
            });
        });
    clicked
}

fn arrow(ui: &mut egui::Ui) {
    // Drawn rather than typed: the bundled font has no U+2192 and the arrow
    // showed up as a missing-glyph box.
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 12.0), egui::Sense::hover());
    let y = rect.center().y;
    let stroke = egui::Stroke::new(1.2, theme::TEXT_PRIM);
    let tip = egui::pos2(rect.right() - 4.0, y);
    let painter = ui.painter();
    painter.line_segment([egui::pos2(rect.left() + 2.0, y), tip], stroke);
    painter.line_segment([egui::pos2(tip.x - 3.5, y - 3.0), tip], stroke);
    painter.line_segment([egui::pos2(tip.x - 3.5, y + 3.0), tip], stroke);
}

// ---------------------------------------------------------------------------
// Shared time graph
// ---------------------------------------------------------------------------

fn time_graph(
    ui: &mut egui::Ui,
    height: f32,
    in_hist: &VecDeque<f32>,
    out_hist: &VecDeque<f32>,
    gr_hist: &VecDeque<f32>,
    threshold_db: f32,
    gr_from_zero: bool,
) {
    graph::Graph::new(
        graph::Axis::seconds(HISTORY_SPAN),
        graph::Axis::db(-60.0, 12.0),
        height,
    )
    .show(ui, |map, painter| {
        if !in_hist.is_empty() {
            let points = history_points(in_hist, HISTORY_SPAN);
            graph::area(
                painter,
                map,
                &points,
                egui::Color32::from_rgba_unmultiplied(0xBF, 0x64, 0x55, 28),
            );
            graph::curve(painter, map, &points, theme::LEFT_IN, 1.0);
        }
        if !out_hist.is_empty() {
            let points = history_points(out_hist, HISTORY_SPAN);
            graph::curve(painter, map, &points, theme::LEFT, 1.0);
        }
        if !gr_hist.is_empty() {
            let points: Vec<(f32, f32)> = history_points(gr_hist, HISTORY_SPAN)
                .into_iter()
                .map(|(t, gr)| {
                    let gr = gr.clamp(0.0, 72.0);
                    (t, if gr_from_zero { -gr } else { -60.0 + gr })
                })
                .collect();
            graph::band(
                painter,
                map,
                &points,
                if gr_from_zero { 0.0 } else { -60.0 },
                egui::Color32::from_rgba_unmultiplied(0x56, 0x8E, 0xFF, 110),
            );
            graph::curve(painter, map, &points, theme::BRIGHT_BLUE, 1.0);
        }
        graph::h_marker(painter, map, threshold_db, theme::THRESHOLD, false);
    });
}
