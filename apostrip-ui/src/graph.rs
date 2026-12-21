//! Graph primitive: dB and log-frequency axes, LSP grid, meshes, markers.

use egui::{Color32, Painter, Pos2, Rect, Response, Sense, Ui, Vec2};

use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ticks {
    Db,
    Db24,
    Freq,
    Time,
    Number,
}

#[derive(Clone, Copy, Debug)]
pub struct Axis {
    pub min: f32,
    pub max: f32,
    pub logarithmic: bool,
    pub ticks: Ticks,
    /// Put `min` at the top (gain-reduction histories).
    pub inverted: bool,
}

impl Axis {
    pub const fn db(min: f32, max: f32) -> Self {
        Self {
            min,
            max,
            logarithmic: false,
            ticks: Ticks::Db,
            inverted: false,
        }
    }

    pub const fn gain_reduction(max: f32) -> Self {
        Self {
            min: 0.0,
            max,
            logarithmic: false,
            ticks: Ticks::Db,
            inverted: true,
        }
    }

    pub const fn freq(min: f32, max: f32) -> Self {
        Self {
            min,
            max,
            logarithmic: true,
            ticks: Ticks::Freq,
            inverted: false,
        }
    }

    pub const fn seconds(max: f32) -> Self {
        Self {
            min: 0.0,
            max,
            logarithmic: false,
            ticks: Ticks::Time,
            // LSP time graphs run 5 s on the left to 0 s on the right.
            inverted: true,
        }
    }

    pub const fn db24(min: f32, max: f32) -> Self {
        Self {
            min,
            max,
            logarithmic: false,
            ticks: Ticks::Db24,
            inverted: false,
        }
    }

    pub const fn linear(min: f32, max: f32) -> Self {
        Self {
            min,
            max,
            logarithmic: false,
            ticks: Ticks::Number,
            inverted: false,
        }
    }

    pub fn norm(&self, value: f32) -> f32 {
        if self.max <= self.min || !value.is_finite() {
            return 0.0;
        }
        let t = if self.logarithmic && self.min > 0.0 {
            (value.clamp(self.min, self.max).ln() - self.min.ln()) / (self.max.ln() - self.min.ln())
        } else {
            (value.clamp(self.min, self.max) - self.min) / (self.max - self.min)
        };
        if self.inverted {
            1.0 - t
        } else {
            t
        }
    }

    pub fn tick_values(&self) -> Vec<f32> {
        match self.ticks {
            Ticks::Db | Ticks::Db24 => {
                let mut out = Vec::new();
                let mut v = self.min.max(-108.0);
                let step = if matches!(self.ticks, Ticks::Db24) {
                    24.0
                } else {
                    12.0
                };
                while v <= self.max {
                    out.push(v);
                    v += step;
                }
                out
            }
            Ticks::Freq => [
                20.0, 50.0, 100.0, 200.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0, 20_000.0,
            ]
            .into_iter()
            .filter(|v| *v >= self.min && *v <= self.max)
            .collect(),
            Ticks::Time => {
                let mut out = Vec::new();
                let mut v = self.min;
                while v <= self.max + 1.0e-4 {
                    out.push(v);
                    v += 0.5;
                }
                out
            }
            Ticks::Number => {
                let step = ((self.max - self.min) / 8.0).max(1.0);
                let mut out = Vec::new();
                let mut v = self.min;
                while v <= self.max + 1.0e-3 {
                    out.push(v);
                    v += step;
                }
                out
            }
        }
    }

    pub fn tick_label(&self, value: f32) -> String {
        match self.ticks {
            Ticks::Freq if value >= 1_000.0 => format!("{:.0}k", value / 1_000.0),
            Ticks::Freq => format!("{value:.0}"),
            Ticks::Time => {
                if (value - value.round()).abs() < 1.0e-3 {
                    format!("{value:.0}s")
                } else {
                    format!("{value:.1}s")
                }
            }
            Ticks::Db | Ticks::Db24 => format!("{value:.0}"),
            Ticks::Number => format!("{value:.0}"),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Map {
    pub rect: Rect,
    pub x: Axis,
    pub y: Axis,
}

impl Map {
    pub fn px(&self, x: f32) -> f32 {
        self.rect.left() + self.x.norm(x) * self.rect.width()
    }

    pub fn py(&self, y: f32) -> f32 {
        // `norm` already flipped for inverted axes; screen y grows downwards,
        // so a normal axis maps 0 to the bottom.
        self.rect.bottom() - self.y.norm(y) * self.rect.height()
    }

    pub fn point(&self, x: f32, y: f32) -> Pos2 {
        egui::pos2(self.px(x), self.py(y))
    }
}

pub struct Graph {
    pub x: Axis,
    pub y: Axis,
    pub height: f32,
    pub min_width: f32,
}

impl Graph {
    pub fn new(x: Axis, y: Axis, height: f32) -> Self {
        Self {
            x,
            y,
            height,
            min_width: 120.0,
        }
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Draw the frame and grid, then hand the map and painter to `contents`.
    pub fn show(self, ui: &mut Ui, contents: impl FnOnce(&Map, &Painter)) -> Response {
        let width = ui.available_width().max(self.min_width);
        let (outer, response) =
            ui.allocate_exact_size(Vec2::new(width, self.height.max(90.0)), Sense::hover());
        let painter = ui.painter_at(outer);
        painter.rect_filled(outer, egui::CornerRadius::ZERO, theme::BG_GRAPH);

        // Reserve room for the axis labels, like LSP's graph margins.
        let rect = egui::Rect::from_min_max(
            egui::pos2(outer.left() + 20.0, outer.top() + 4.0),
            egui::pos2(outer.right() - 14.0, outer.bottom() - 13.0),
        );
        let map = Map {
            rect,
            x: self.x,
            y: self.y,
        };

        // Grid.
        for value in self.x.tick_values() {
            let x = map.px(value);
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(1.0, theme::GRAPH_ALT_1),
            );
            painter.text(
                egui::pos2(x, rect.bottom() + 2.0),
                egui::Align2::CENTER_TOP,
                self.x.tick_label(value),
                egui::FontId::monospace(theme::TICK_SIZE),
                theme::TEXT_PRIM,
            );
        }
        for value in self.y.tick_values() {
            let y = map.py(value);
            let color = if value == 0.0 {
                theme::GRAPH_PRIM
            } else {
                theme::GRAPH_ALT_1
            };
            let width = if value == 0.0 { 2.0 } else { 1.0 };
            painter.line_segment(
                [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                egui::Stroke::new(width, color),
            );
            painter.text(
                egui::pos2(rect.left() - 2.0, y),
                egui::Align2::RIGHT_CENTER,
                self.y.tick_label(value),
                egui::FontId::monospace(theme::TICK_SIZE),
                theme::TEXT_PRIM,
            );
        }

        painter.rect_stroke(
            outer,
            egui::CornerRadius::ZERO,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Inside,
        );

        contents(&map, &painter);
        response
    }
}

/// Polyline through `(x, y)` data points.
pub fn curve(painter: &Painter, map: &Map, points: &[(f32, f32)], color: Color32, width: f32) {
    if points.len() < 2 {
        return;
    }
    let line: Vec<Pos2> = points.iter().map(|&(x, y)| map.point(x, y)).collect();
    painter.add(egui::Shape::line(line, egui::Stroke::new(width, color)));
}

/// Filled area under a curve, using the graph floor as the baseline. Drawn
/// as adjacent quads so a varying input curve does not fan-triangulate into
/// spikes.
pub fn area(painter: &Painter, map: &Map, points: &[(f32, f32)], color: Color32) {
    if points.len() < 2 {
        return;
    }
    let baseline = if map.y.inverted {
        map.rect.top()
    } else {
        map.rect.bottom()
    };
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        let p0 = map.point(x0, y0);
        let p1 = map.point(x1, y1);
        let b0 = egui::pos2(p0.x, baseline);
        let b1 = egui::pos2(p1.x, baseline);
        painter.add(egui::Shape::convex_polygon(
            vec![p0, p1, b1, b0],
            color,
            egui::Stroke::NONE,
        ));
    }
}

/// Filled band between a curve and a horizontal baseline (gain reduction).
/// Drawn as adjacent quads so the curve can go up and down without the
/// convex-polygon restriction.
pub fn band(painter: &Painter, map: &Map, points: &[(f32, f32)], baseline: f32, color: Color32) {
    if points.len() < 2 {
        return;
    }
    let base = map.py(baseline);
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        let p0 = map.point(x0, y0);
        let p1 = map.point(x1, y1);
        let b0 = egui::pos2(p0.x, base);
        let b1 = egui::pos2(p1.x, base);
        painter.add(egui::Shape::convex_polygon(
            vec![p0, p1, b1, b0],
            color,
            egui::Stroke::NONE,
        ));
    }
}

/// Dashed vertical marker at `x`, with an optional translucent band.
pub fn v_marker(painter: &Painter, map: &Map, x: f32, color: Color32, band: bool) {
    let px = map.px(x);
    if band {
        let band = Rect::from_min_max(
            egui::pos2(px - 3.0, map.rect.top()),
            egui::pos2(px + 3.0, map.rect.bottom()),
        );
        painter.rect_filled(
            band,
            egui::CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26),
        );
    }
    dashed_line(
        painter,
        egui::pos2(px, map.rect.top()),
        egui::pos2(px, map.rect.bottom()),
        color,
    );
}

/// Dashed horizontal marker at `y`, with an optional translucent band.
pub fn h_marker(painter: &Painter, map: &Map, y: f32, color: Color32, band: bool) {
    let py = map.py(y);
    if band {
        let band = Rect::from_min_max(
            egui::pos2(map.rect.left(), py - 3.0),
            egui::pos2(map.rect.right(), py + 3.0),
        );
        painter.rect_filled(
            band,
            egui::CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26),
        );
    }
    dashed_line(
        painter,
        egui::pos2(map.rect.left(), py),
        egui::pos2(map.rect.right(), py),
        color,
    );
}

pub fn dashed_line(painter: &Painter, a: Pos2, b: Pos2, color: Color32) {
    let dash = 4.0;
    let total = (b - a).length();
    if total <= 0.0 {
        return;
    }
    let dir = (b - a) / total;
    let mut t = 0.0;
    while t < total {
        let end = (t + dash).min(total);
        painter.line_segment([a + dir * t, a + dir * end], egui::Stroke::new(1.0, color));
        t += dash * 2.0;
    }
}

pub fn dot(painter: &Painter, map: &Map, x: f32, y: f32, color: Color32) {
    painter.circle_filled(map.point(x, y), 3.0, color);
}

pub fn label(painter: &Painter, at: Pos2, text: &str, align: egui::Align2, color: Color32) {
    painter.text(
        at,
        align,
        text,
        egui::FontId::proportional(theme::TICK_SIZE),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> Rect {
        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0))
    }

    #[test]
    fn db_axis_maps_zero_to_top() {
        let map = Map {
            rect: rect(),
            x: Axis::db(-96.0, 0.0),
            y: Axis::db(-96.0, 0.0),
        };
        assert!((map.py(0.0) - 0.0).abs() < 1.0e-3);
        assert!((map.py(-96.0) - 100.0).abs() < 1.0e-3);
    }

    #[test]
    fn log_axis_is_monotonic() {
        let axis = Axis::freq(20.0, 20_000.0);
        assert!(axis.norm(100.0) < axis.norm(1_000.0));
        assert!((axis.norm(20.0)).abs() < 1.0e-5);
        assert!((axis.norm(20_000.0) - 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn inverted_axis_starts_at_top() {
        let map = Map {
            rect: rect(),
            x: Axis::seconds(4.0),
            y: Axis::gain_reduction(24.0),
        };
        assert!((map.py(0.0) - 0.0).abs() < 1.0e-3);
        assert!((map.py(24.0) - 100.0).abs() < 1.0e-3);
    }
}
