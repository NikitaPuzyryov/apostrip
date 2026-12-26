//! LSP-lookalike egui chain overview for the Windows controller.
//!
//! [`ChainEditor`] draws the graph-only chain view: stage toggles,
//! time and gain-reduction graphs, and input/output meters. Per-plugin controls
//! live in the native LSP windows opened from the stage boxes.
//!
//! ```text
//! input ─ HPF ─ Gate ─ Compressor ─ Limiter ─ output
//! ```

mod graph;
mod group;
mod meter;
mod panels;
pub mod theme;

use std::collections::VecDeque;
use std::time::Instant;

use apostrip_settings::{Meters, Settings};
use lsp_meta::PluginKind;

pub use graph::{area, curve, dot, h_marker, label, v_marker, Axis, Graph, Map, Ticks};
pub use group::{group, led, value_row};
pub use meter::{Channel, MeterCluster};
pub use theme::{apply as apply_theme, font_data};

/// Points kept in the time and gain-reduction histories.
const HISTORY: usize = 240;

/// OBS Studio's default "Fast" meter decay: 40 dB / 1.7 s.
/// `frontend/settings/OBSBasicSettings.hpp`: VOLUME_METER_DECAY_FAST = 23.53.
const OBS_PEAK_DECAY_DB_PER_S: f32 = 23.53;
/// 300 ms true-power RMS integration (99%).
const RMS_INTEGRATION_S: f32 = 0.3;
/// Peak hold falls back to the current peak after 20 s.
const OBS_PEAK_HOLD_S: f32 = 20.0;
/// Meter floor for the displayed RMS; the peak may go lower.
const METER_FLOOR_DB: f32 = -60.0;

/// One channel of meter ballistics. Peak/peak-hold follow OBS
/// `VolumeMeter.cpp`; RMS uses a true-power integration.
#[derive(Clone, Copy)]
struct Ballistics {
    peak: f32,
    peak_hold: f32,
    peak_hold_age: f32,
    magnitude: f32,
}

impl Ballistics {
    const fn new() -> Self {
        Self {
            peak: f32::NEG_INFINITY,
            peak_hold: f32::NEG_INFINITY,
            peak_hold_age: 0.0,
            magnitude: f32::NEG_INFINITY,
        }
    }

    fn update(&mut self, peak: f32, magnitude: f32, dt: f32) {
        let peak = if peak.is_finite() {
            peak.clamp(-160.0, 0.0)
        } else {
            -160.0
        };
        let magnitude = if magnitude.is_finite() {
            magnitude.clamp(METER_FLOOR_DB, 0.0)
        } else {
            METER_FLOOR_DB
        };

        if peak >= self.peak || !self.peak.is_finite() {
            // OBS: attack of peak is immediate.
            self.peak = peak;
        } else {
            let decay = OBS_PEAK_DECAY_DB_PER_S * dt;
            self.peak = (self.peak - decay).clamp(peak, 0.0);
        }

        if peak >= self.peak_hold || !self.peak_hold.is_finite() {
            self.peak_hold = peak;
            self.peak_hold_age = 0.0;
        } else if dt > 0.0 {
            self.peak_hold_age += dt;
            if self.peak_hold_age > OBS_PEAK_HOLD_S {
                self.peak_hold = peak;
                self.peak_hold_age = 0.0;
            }
        }

        if !self.magnitude.is_finite() {
            self.magnitude = magnitude;
        } else {
            // 300 ms integration to 99%, in the power domain. Averaging dB
            // values reads several dB low on dynamic material; power averaging
            // is the RMS a measurement tool reports.
            let current = 10f32.powf(self.magnitude / 10.0);
            let target = 10f32.powf(magnitude / 10.0);
            let step = (target - current) * (dt / RMS_INTEGRATION_S) * 0.99;
            let power = (current + step).max(10f32.powf(METER_FLOOR_DB / 10.0));
            self.magnitude = (10.0 * power.log10()).clamp(METER_FLOOR_DB, 0.0);
        }
    }
}

#[derive(Clone, Copy)]
struct MeterBallistics {
    input: [Ballistics; 2],
    output: [Ballistics; 2],
}

impl MeterBallistics {
    const fn new() -> Self {
        Self {
            input: [Ballistics::new(); 2],
            output: [Ballistics::new(); 2],
        }
    }

    fn update(&mut self, meters: &Meters, dt: f32) {
        self.input[0].update(meters.in_peak_l_db, meters.in_rms_l_db, dt);
        self.input[1].update(meters.in_peak_r_db, meters.in_rms_r_db, dt);
        self.output[0].update(meters.out_peak_l_db, meters.out_rms_l_db, dt);
        self.output[1].update(meters.out_peak_r_db, meters.out_rms_r_db, dt);
    }

    fn display(&self, meters: &Meters) -> Meters {
        let mut display = *meters;
        display.in_peak_l_db = self.input[0].peak;
        display.in_peak_r_db = self.input[1].peak;
        display.in_rms_l_db = self.input[0].magnitude;
        display.in_rms_r_db = self.input[1].magnitude;
        display.out_peak_l_db = self.output[0].peak;
        display.out_peak_r_db = self.output[1].peak;
        display.out_rms_l_db = self.output[0].magnitude;
        display.out_rms_r_db = self.output[1].magnitude;
        display
    }
}

/// Shared meter ballistics snapshot used by the Signal pane and calibration.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeterDisplay {
    pub in_rms_db: f32,
    pub in_peak_db: f32,
    pub in_hold_db: f32,
    pub out_rms_db: f32,
    pub out_peak_db: f32,
    pub out_hold_db: f32,
}

/// Outcome of one frame of the chain editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChainResponse {
    /// A setting changed and should be saved and pushed.
    pub changed: bool,
    /// A stage box was clicked to open or close its native plugin window.
    pub clicked_plugin: Option<PluginKind>,
}

#[derive(Clone)]
pub struct ChainEditor {
    lim_hist: VecDeque<f32>,
    in_hist: VecDeque<f32>,
    out_hist: VecDeque<f32>,
    /// Peak/peak-hold and true-power RMS ballistics for In and Out.
    ballistics: MeterBallistics,
    display: Meters,
    last_meter_at: Instant,
    primed: bool,
}

impl Default for ChainEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl ChainEditor {
    pub fn new() -> Self {
        Self {
            lim_hist: VecDeque::from(vec![0.0; HISTORY]),
            in_hist: VecDeque::from(vec![-120.0; HISTORY]),
            out_hist: VecDeque::from(vec![-120.0; HISTORY]),
            ballistics: MeterBallistics::new(),
            display: Meters::silent(),
            last_meter_at: Instant::now(),
            primed: false,
        }
    }

    /// Draw the chain overview. `open_plugins` lists the native plugin windows
    /// currently open; `plugins_available` enables the stage boxes when the LSP
    /// runtime can host them.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut Settings,
        meters: &Meters,
        plugins_available: bool,
        open_plugins: &[PluginKind],
    ) -> ChainResponse {
        // Meters and history graphs are animated. Ask for a repaint on a
        // fixed cadence so the UI does not run at a different rate only
        // because a mouse-move event happened to arrive.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
        self.update_meter_ballistics(meters);
        self.push_history(meters);
        let in_hold = self.ballistics.input[0].peak_hold;
        let out_hold = self.ballistics.output[0].peak_hold;
        let before = *settings;

        group::header(ui, "CHAIN", settings.enabled);
        ui.add_space(2.0);
        let mut clicked_plugin = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                clicked_plugin = panels::chain(
                    ui,
                    settings,
                    &self.display,
                    &self.in_hist,
                    &self.out_hist,
                    in_hold,
                    out_hold,
                    &self.lim_hist,
                    plugins_available,
                    open_plugins,
                );
            });
        let changed = *settings != before;
        if changed {
            *settings = settings.sanitized();
        }
        ChainResponse {
            changed,
            clicked_plugin,
        }
    }

    /// Ballistics-filtered In/Out values matching the Signal pane meters.
    pub fn meter_display(&self) -> MeterDisplay {
        MeterDisplay {
            in_rms_db: self.display.in_rms_l_db,
            in_peak_db: self.display.in_peak_l_db,
            in_hold_db: self.ballistics.input[0].peak_hold,
            out_rms_db: self.display.out_rms_l_db,
            out_peak_db: self.display.out_peak_l_db,
            out_hold_db: self.ballistics.output[0].peak_hold,
        }
    }

    fn update_meter_ballistics(&mut self, meters: &Meters) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_meter_at)
            .as_secs_f32()
            .clamp(0.0, 0.25);
        self.last_meter_at = now;
        self.ballistics.update(meters, dt);
        self.display = self.ballistics.display(meters);
    }

    fn push_history(&mut self, meters: &Meters) {
        if !self.primed {
            fill(&mut self.lim_hist, meters.lim_gr_db);
            fill(&mut self.in_hist, meters.in_rms_l_db);
            fill(&mut self.out_hist, meters.out_rms_l_db);
            self.primed = true;
            return;
        }
        push(&mut self.lim_hist, meters.lim_gr_db);
        push(&mut self.in_hist, meters.in_rms_l_db);
        push(&mut self.out_hist, meters.out_rms_l_db);
    }
}

fn fill(buffer: &mut VecDeque<f32>, value: f32) {
    for slot in buffer.iter_mut() {
        *slot = value;
    }
}

fn push(buffer: &mut VecDeque<f32>, value: f32) {
    if buffer.len() >= HISTORY {
        buffer.pop_front();
    }
    buffer.push_back(if value.is_finite() { value } else { 0.0 });
}

/// Points for a history graph: x is seconds ago (0 = now on the right).
pub(crate) fn history_points(buffer: &VecDeque<f32>, span: f32) -> Vec<(f32, f32)> {
    let n = buffer.len();
    if n == 0 {
        return Vec::new();
    }
    let step = span / (n.saturating_sub(1).max(1)) as f32;
    buffer
        .iter()
        .enumerate()
        .map(|(i, &v)| (span - i as f32 * step, v))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paints_the_chain_without_panicking() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut editor = ChainEditor::new();
        let mut settings = Settings::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 800.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            editor.ui(ui, &mut settings, &Meters::silent(), true, &[]);
        });
        output.drop_without_applying_deltas();
    }

    #[test]
    fn obs_peak_attack_is_immediate_and_decays_at_fast_rate() {
        let mut b = Ballistics::new();
        b.update(-20.0, -120.0, 0.016);
        assert!((b.peak + 20.0).abs() < 1.0e-3);
        b.update(-80.0, -120.0, 1.0);
        assert!((b.peak + 43.53).abs() < 0.01);
    }

    #[test]
    fn obs_peak_hold_falls_back_after_twenty_seconds() {
        let mut b = Ballistics::new();
        b.update(-10.0, -60.0, 0.0);
        b.update(-40.0, -60.0, 19.0);
        assert_eq!(b.peak_hold, -10.0);
        b.update(-40.0, -60.0, 2.0);
        assert_eq!(b.peak_hold, -40.0);
    }

    #[test]
    fn rms_integrates_to_99_percent_in_300_ms() {
        let mut b = Ballistics::new();
        b.update(-60.0, -60.0, 0.0);
        b.update(-60.0, 0.0, 0.3);
        assert!((b.magnitude + 0.0436).abs() < 0.01);
    }

    #[test]
    fn history_ends_at_now() {
        let buffer: VecDeque<f32> = (0..5).map(|i| i as f32).collect();
        let points = history_points(&buffer, 4.0);
        assert_eq!(points.len(), 5);
        assert!((points.last().unwrap().0 - 0.0).abs() < 1.0e-5);
        assert!((points[0].0 - 4.0).abs() < 1.0e-5);
    }
}
