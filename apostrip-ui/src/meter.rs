//! LSP-style segmented LED meters: narrow bargraphs, 2 px segments, one bar
//! per channel, scale ticks, RMS and peak-hold markers.

use egui::{Color32, Response, Sense, Ui, Vec2};

use crate::theme;

/// Gutter on the left of vertical bars for the scale labels.
const SCALE_WIDTH: f32 = 15.0;
const SCALE_STEP: f32 = 6.0;
fn target_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(0x00, 0x96, 0x00, 36)
}

fn target_stroke() -> Color32 {
    Color32::from_rgba_unmultiplied(0x00, 0xC0, 0x40, 120)
}

fn danger_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(0xE5, 0x3F, 0x40, 48)
}

fn danger_stroke() -> Color32 {
    Color32::from_rgba_unmultiplied(0xE5, 0x3F, 0x40, 170)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Orientation {
    Vertical,
    Horizontal,
}

pub struct Channel {
    pub value: f32,
    /// Current RMS level, drawn as a dim tick inside the peak bar.
    pub rms: Option<f32>,
    /// Peak over the meter window, drawn as a bright cap.
    pub hold: Option<f32>,
    pub color: Color32,
}

impl Channel {
    pub fn new(value: f32, color: Color32) -> Self {
        Self {
            value,
            rms: None,
            hold: None,
            color,
        }
    }

    pub fn rms(mut self, rms: f32) -> Self {
        self.rms = Some(rms);
        self
    }

    pub fn hold(mut self, hold: f32) -> Self {
        self.hold = Some(hold);
        self
    }
}

/// One meter strip with a caption and one or two channel bars.
pub struct MeterCluster<'a> {
    label: &'a str,
    channels: &'a [Channel],
    min: f32,
    max: f32,
    inverted: bool,
    orientation: Orientation,
    target: Option<(f32, f32)>,
    danger: Option<(f32, f32)>,
}

impl<'a> MeterCluster<'a> {
    pub fn new(label: &'a str, channels: &'a [Channel], min: f32, max: f32) -> Self {
        Self {
            label,
            channels,
            min,
            max,
            inverted: false,
            orientation: Orientation::Vertical,
            target: None,
            danger: None,
        }
    }

    /// A left-to-right meter strip with its caption above the bar.
    pub fn horizontal(label: &'a str, channels: &'a [Channel], min: f32, max: f32) -> Self {
        Self {
            label,
            channels,
            min,
            max,
            inverted: false,
            orientation: Orientation::Horizontal,
            target: None,
            danger: None,
        }
    }

    pub fn inverted(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }

    /// Shade a target gain-staging range on the meter.
    pub fn target_band(mut self, min_db: f32, max_db: f32) -> Self {
        self.target = Some((min_db, max_db));
        self
    }

    /// Shade a danger range on the meter, such as low-headroom peaks.
    pub fn danger_band(mut self, min_db: f32, max_db: f32) -> Self {
        self.danger = Some((min_db, max_db));
        self
    }

    pub fn show(self, ui: &mut Ui, height: f32) -> Response {
        match self.orientation {
            Orientation::Vertical => self.show_vertical(ui, height),
            Orientation::Horizontal => self.show_horizontal(ui, height),
        }
    }

    fn show_vertical(self, ui: &mut Ui, height: f32) -> Response {
        let bars = self.channels.len().max(1);
        let width = SCALE_WIDTH + (bars as f32 * 12.0 + 6.0).max(18.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height.max(80.0)), Sense::hover());
        let painter = ui.painter_at(rect);

        let bars_left = rect.left() + SCALE_WIDTH + 3.0;
        let bars_right = bars_left + (bars.saturating_sub(1)) as f32 * 9.0 + 5.0;
        let bars_center = bars_left + ((bars.saturating_sub(1)) as f32 * 9.0 + 5.0) * 0.5;

        painter.text(
            egui::pos2(bars_center, rect.top()),
            egui::Align2::CENTER_TOP,
            self.label,
            egui::FontId::proportional(7.5),
            theme::TEXT_PRIM,
        );

        // The little LED row under the caption, like LSP's channel enable LEDs.
        let led_y = rect.top() + 11.0;
        for index in 0..bars {
            let x = bars_left + index as f32 * 11.0;
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, led_y), Vec2::new(7.0, 3.0)),
                egui::CornerRadius::ZERO,
                self.channels
                    .get(index)
                    .map(|channel| channel.color)
                    .unwrap_or(theme::GRAPH_ALT_1),
            );
        }

        let bar_top = rect.top() + 18.0;
        let bar_bottom = rect.bottom() - 16.0;
        let bar_height = (bar_bottom - bar_top).max(1.0);
        let span = (self.max - self.min).abs().max(1.0e-6);
        let y_at = |db: f32| {
            let t = ((db - self.min) / span).clamp(0.0, 1.0);
            if self.inverted {
                bar_top + t * bar_height
            } else {
                bar_bottom - t * bar_height
            }
        };

        if let Some((min_db, max_db)) = self.target {
            let (y0, y1) = (y_at(min_db), y_at(max_db));
            let band = egui::Rect::from_min_max(
                egui::pos2(bars_left, y0.min(y1)),
                egui::pos2(bars_right, y0.max(y1)),
            );
            painter.rect_filled(band, egui::CornerRadius::ZERO, target_fill());
        }
        if let Some((min_db, max_db)) = self.danger {
            let (y0, y1) = (y_at(min_db), y_at(max_db));
            let band = egui::Rect::from_min_max(
                egui::pos2(bars_left, y0.min(y1)),
                egui::pos2(bars_right, y0.max(y1)),
            );
            painter.rect_filled(band, egui::CornerRadius::ZERO, danger_fill());
        }

        // Scale notches and labels every 6 dB. The faint line runs across the
        // bars; the label sits in the gutter on the left.
        let mut value = (self.min / SCALE_STEP).ceil() * SCALE_STEP;
        while value <= self.max + 1.0e-3 {
            let y = y_at(value);
            painter.line_segment(
                [egui::pos2(bars_left, y), egui::pos2(bars_right, y)],
                egui::Stroke::new(1.0, theme::GRAPH_SEC),
            );
            painter.text(
                egui::pos2(rect.left() + SCALE_WIDTH - 3.0, y),
                egui::Align2::RIGHT_CENTER,
                format!("{value:.0}"),
                egui::FontId::proportional(6.0),
                theme::TEXT_PRIM,
            );
            value += SCALE_STEP;
        }

        for (index, channel) in self.channels.iter().enumerate() {
            let x = bars_left + index as f32 * 9.0;
            let bar =
                egui::Rect::from_min_max(egui::pos2(x, bar_top), egui::pos2(x + 5.0, bar_bottom));
            painter.rect_filled(bar, egui::CornerRadius::ZERO, theme::GRAPH_ALT_3);

            let level = ((channel.value - self.min) / span).clamp(0.0, 1.0);
            let steps = (bar_height / 3.0).floor() as usize;
            let lit = (level * steps as f32).round() as usize;
            for step in 0..lit.min(steps) {
                let y0 = if self.inverted {
                    bar.top() + step as f32 * 3.0
                } else {
                    bar.bottom() - (step + 1) as f32 * 3.0
                };
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(bar.left(), y0),
                        egui::pos2(bar.right(), y0 + 2.0),
                    ),
                    egui::CornerRadius::ZERO,
                    channel.color,
                );
            }

            if let Some(rms) = channel.rms {
                let y = y_at(rms);
                painter.line_segment(
                    [egui::pos2(bar.left(), y), egui::pos2(bar.right(), y)],
                    egui::Stroke::new(2.0, theme::TEXT_SEC),
                );
            }

            if let Some(hold) = channel.hold {
                let y = y_at(hold);
                painter.line_segment(
                    [
                        egui::pos2(bar.left() - 1.0, y),
                        egui::pos2(bar.right() + 1.0, y),
                    ],
                    egui::Stroke::new(1.0, theme::KSCALE),
                );
            }

            let value_y = rect.bottom() - 7.0 + index as f32 * 7.0;
            painter.text(
                egui::pos2(bar.center().x, value_y),
                egui::Align2::CENTER_BOTTOM,
                format!("{:.0}", channel.value),
                egui::FontId::proportional(6.0),
                channel.color,
            );
        }

        response
    }

    fn show_horizontal(self, ui: &mut Ui, height: f32) -> Response {
        let width = ui.available_width().max(140.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height.max(42.0)), Sense::hover());
        let painter = ui.painter_at(rect);

        let channel = self.channels.first();
        let accent = channel.map(|c| c.color).unwrap_or(theme::TEXT_PRIM);
        painter.text(
            egui::pos2(rect.left() + 1.0, rect.top()),
            egui::Align2::LEFT_TOP,
            self.label,
            egui::FontId::proportional(8.0),
            theme::TEXT_PRIM,
        );
        if let Some(channel) = channel {
            painter.text(
                egui::pos2(rect.right() - 1.0, rect.top()),
                egui::Align2::RIGHT_TOP,
                format!("{:.0} dB", channel.value),
                egui::FontId::proportional(8.0),
                accent,
            );
        }

        let bar_left = rect.left() + 1.0;
        let bar_right = rect.right() - 1.0;
        let bar_width = (bar_right - bar_left).max(1.0);
        let bar_top = rect.top() + 15.0;
        let bar_bottom = rect.bottom() - 12.0;
        let span = (self.max - self.min).abs().max(1.0e-6);
        let x_at = |db: f32| {
            let t = ((db - self.min) / span).clamp(0.0, 1.0);
            bar_left + t * bar_width
        };

        if let Some((min_db, max_db)) = self.target {
            let (x0, x1) = (x_at(min_db), x_at(max_db));
            let band = egui::Rect::from_min_max(
                egui::pos2(x0.min(x1), bar_top),
                egui::pos2(x0.max(x1), bar_bottom),
            );
            painter.rect_filled(band, egui::CornerRadius::ZERO, target_fill());
            painter.line_segment(
                [
                    egui::pos2(band.left(), bar_bottom),
                    egui::pos2(band.right(), bar_bottom),
                ],
                egui::Stroke::new(1.5, target_stroke()),
            );
        }
        if let Some((min_db, max_db)) = self.danger {
            let (x0, x1) = (x_at(min_db), x_at(max_db));
            let band = egui::Rect::from_min_max(
                egui::pos2(x0.min(x1), bar_top),
                egui::pos2(x0.max(x1), bar_bottom),
            );
            painter.rect_filled(band, egui::CornerRadius::ZERO, danger_fill());
            painter.line_segment(
                [
                    egui::pos2(band.left(), bar_bottom),
                    egui::pos2(band.right(), bar_bottom),
                ],
                egui::Stroke::new(1.5, danger_stroke()),
            );
        }

        // Scale ticks and labels every 6 dB along the bar.
        let mut value = (self.min / SCALE_STEP).ceil() * SCALE_STEP;
        while value <= self.max + 1.0e-3 {
            let x = x_at(value);
            painter.line_segment(
                [egui::pos2(x, bar_top), egui::pos2(x, bar_bottom)],
                egui::Stroke::new(1.0, theme::GRAPH_SEC),
            );
            painter.text(
                egui::pos2(x, rect.bottom() - 1.0),
                egui::Align2::CENTER_BOTTOM,
                format!("{value:.0}"),
                egui::FontId::proportional(6.0),
                theme::TEXT_PRIM,
            );
            value += SCALE_STEP;
        }

        let rows = self.channels.len().max(1);
        let row_gap = 2.0;
        let row_height = ((bar_bottom - bar_top) - row_gap * (rows.saturating_sub(1)) as f32)
            .max(1.0)
            / rows as f32;
        let bar_height = row_height.min(10.0);

        for (index, channel) in self.channels.iter().enumerate() {
            let row_top = bar_top + index as f32 * (row_height + row_gap);
            let top = row_top + (row_height - bar_height) * 0.5;
            let bar = egui::Rect::from_min_max(
                egui::pos2(bar_left, top),
                egui::pos2(bar_right, top + bar_height),
            );
            painter.rect_filled(bar, egui::CornerRadius::ZERO, theme::GRAPH_ALT_3);

            let level = ((channel.value - self.min) / span).clamp(0.0, 1.0);
            let steps = (bar_width / 3.0).floor() as usize;
            let lit = (level * steps as f32).round() as usize;
            for step in 0..lit.min(steps) {
                let x0 = bar.left() + step as f32 * 3.0;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x0, bar.top()),
                        egui::pos2(x0 + 2.0, bar.bottom()),
                    ),
                    egui::CornerRadius::ZERO,
                    channel.color,
                );
            }

            if let Some(rms) = channel.rms {
                let x = x_at(rms);
                painter.line_segment(
                    [
                        egui::pos2(x, bar.top() - 1.0),
                        egui::pos2(x, bar.bottom() + 1.0),
                    ],
                    egui::Stroke::new(2.0, theme::TEXT_SEC),
                );
            }

            if let Some(hold) = channel.hold {
                let x = x_at(hold);
                painter.line_segment(
                    [
                        egui::pos2(x, bar.top() - 1.0),
                        egui::pos2(x, bar.bottom() + 1.0),
                    ],
                    egui::Stroke::new(1.0, theme::KSCALE),
                );
            }
        }

        response
    }
}
