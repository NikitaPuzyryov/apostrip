//! LSP-style segmented LED meters: narrow vertical bargraphs, 2 px segments,
//! one bar per channel, values under the bar in the channel colour.

use egui::{Color32, Response, Sense, Ui, Vec2};

use crate::theme;

/// Gutter on the left of the bars for the scale labels.
const SCALE_WIDTH: f32 = 15.0;
const SCALE_STEP: f32 = 6.0;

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
}

impl<'a> MeterCluster<'a> {
    pub fn new(label: &'a str, channels: &'a [Channel], min: f32, max: f32) -> Self {
        Self {
            label,
            channels,
            min,
            max,
            inverted: false,
        }
    }

    pub fn inverted(mut self, inverted: bool) -> Self {
        self.inverted = inverted;
        self
    }

    pub fn show(self, ui: &mut Ui, height: f32) -> Response {
        let bars = self.channels.len().max(1);
        let width = SCALE_WIDTH + (bars as f32 * 12.0 + 6.0).max(18.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, height.max(80.0)), Sense::hover());
        let painter = ui.painter_at(rect);

        let bars_left = rect.left() + SCALE_WIDTH + 3.0;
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

        // Scale notches and labels every 6 dB. The faint line runs across the
        // bars; the label sits in the gutter on the left.
        let mut value = (self.min / SCALE_STEP).ceil() * SCALE_STEP;
        while value <= self.max + 1.0e-3 {
            let t = ((value - self.min) / span).clamp(0.0, 1.0);
            let y = if self.inverted {
                bar_top + t * bar_height
            } else {
                bar_bottom - t * bar_height
            };
            painter.line_segment(
                [
                    egui::pos2(bars_left, y),
                    egui::pos2(bars_left + (bars.saturating_sub(1)) as f32 * 9.0 + 5.0, y),
                ],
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
                let t = ((rms - self.min) / span).clamp(0.0, 1.0);
                let y = if self.inverted {
                    bar.top() + t * bar_height
                } else {
                    bar.bottom() - t * bar_height
                };
                painter.line_segment(
                    [egui::pos2(bar.left(), y), egui::pos2(bar.right(), y)],
                    egui::Stroke::new(2.0, theme::TEXT_SEC),
                );
            }

            if let Some(hold) = channel.hold {
                let t = ((hold - self.min) / span).clamp(0.0, 1.0);
                let y = if self.inverted {
                    bar.top() + t * bar_height
                } else {
                    bar.bottom() - t * bar_height
                };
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
}
