//! Guided microphone setup for people who do not want to learn the chain.
//!
//! The controller reads the APO's meters, so it can measure the room's noise
//! floor and the user's speech, then set the gate, the compressor threshold and
//! the makeup gain. It then measures the result and corrects the makeup once,
//! so the output lands on the target instead of on a model of the compressor.
//! No other stage is touched.

use std::time::{Duration, Instant};

use apostrip_ui::{theme, Channel, MeterCluster, MeterDisplay};
use eframe::egui;
use shared::{Meters, Settings};

/// Time the user is asked to stay quiet.
const QUIET: Duration = Duration::from_secs(2);
/// Time the user is asked to speak.
const SPEAK: Duration = Duration::from_secs(5);
/// Extra time to measure the result while the user keeps reading.
const CONFIRM: Duration = Duration::from_secs(2);
/// Active speech RMS the chain aims for. -18 dBFS is the usual digital
/// alignment level for voice, and leaves the peaks just under the limiter.
const TARGET_ACTIVE_DB: f32 = -18.0;
/// Makeup gain range the wizard is willing to apply. Matches the LSP
/// compressor's +60 dB makeup limit so quiet laptop arrays can reach the target;
/// the Done step warns when this also raises the noise floor too far.
const MAKEUP_RANGE: std::ops::RangeInclusive<f32> = -24.0..=60.0;

/// Raw-input gain staging: peaks in this range leave 6–24 dB of headroom.
/// Normal speech RMS can sit much lower and is not the target. Peaks above the
/// upper bound are in the red low-headroom band.
const GAIN_TARGET_MIN_DB: f32 = -24.0;
const GAIN_TARGET_MAX_DB: f32 = -6.0;
/// Peaks below this are treated as "no speech yet" during the gain stage.
const GAIN_SILENT_DB: f32 = -50.0;
/// Keep the loudest recent peak visible long enough to read while adjusting.
const GAIN_PEAK_HOLD: Duration = Duration::from_secs(2);
/// Flag when makeup pushes the measured room/preamp noise above this.
const AMPLIFIED_NOISE_WARNING_DB: f32 = -45.0;
/// Flag an unreachable output target when the final makeup misses it by more.
const TARGET_TOLERANCE_DB: f32 = 1.0;

const READING: &str = "The quick brown fox jumps over the lazy dog, \
                       and keeps reading at a normal volume for a few seconds.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Gain,
    Quiet,
    Speak,
    Confirm,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GainHint {
    Silent,
    Low,
    Good,
    LowHeadroom,
}

fn gain_hint(peak_db: f32) -> GainHint {
    if !peak_db.is_finite() || peak_db < GAIN_SILENT_DB {
        GainHint::Silent
    } else if peak_db < GAIN_TARGET_MIN_DB {
        GainHint::Low
    } else if peak_db <= GAIN_TARGET_MAX_DB {
        GainHint::Good
    } else {
        GainHint::LowHeadroom
    }
}

/// The three values calibration computes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub gate_threshold_db: f32,
    pub comp_threshold_db: f32,
    pub makeup_db: f32,
}

/// Set the chain from measured levels.
///
/// `noise_db` is the room during silence, `active_db` is the average speech
/// level (blocks near the loudest, not one outlier), and `loudest_block_db`
/// places the compressor threshold. The makeup is only the first estimate:
/// [`correct_makeup`] uses the measured output to land on the target.
pub fn calibrate(noise_db: f32, active_db: f32, loudest_block_db: f32) -> Calibration {
    // Meters are already finite in practice; a corrupt mapping should not
    // propagate NaN into the chain.
    let noise = finite_or(noise_db, -96.0).clamp(-96.0, 0.0);
    let active = finite_or(active_db, -96.0).clamp(-96.0, 0.0);
    let loudest = finite_or(loudest_block_db, active).clamp(active, 0.0);

    // Six dB above the room, but never so high that normal speech is cut.
    let gate_threshold_db = (noise + 6.0).min(active - 12.0).clamp(-96.0, 0.0);

    // Leave the quietest part of speech uncompressed: the threshold sits below
    // the loudest block, so the compressor mostly tames peaks.
    let comp_threshold_db = (loudest - 8.0).clamp(-60.0, 0.0);

    let makeup_db = (TARGET_ACTIVE_DB - active).clamp(*MAKEUP_RANGE.start(), *MAKEUP_RANGE.end());

    Calibration {
        gate_threshold_db,
        comp_threshold_db,
        makeup_db,
    }
}

/// One correction pass after the first makeup estimate. The compressor's gain
/// reduction is not known in advance, but it does not depend on the makeup, so
/// measuring the output once tells us exactly what is missing.
fn correct_makeup(makeup_db: f32, measured_output_db: f32) -> f32 {
    if !measured_output_db.is_finite() {
        return makeup_db;
    }
    (makeup_db + TARGET_ACTIVE_DB - measured_output_db)
        .clamp(*MAKEUP_RANGE.start(), *MAKEUP_RANGE.end())
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// Highest `fraction` boundary of the samples (0.95 is a robust loudest).
fn percentile(samples: &mut Vec<f32>, fraction: f32) -> f32 {
    samples.retain(|value| value.is_finite());
    if samples.is_empty() {
        return -120.0;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let index = ((samples.len() - 1) as f32 * fraction.clamp(0.0, 1.0)).round() as usize;
    samples[index]
}

/// Average power of the blocks that are at or above `threshold_db`, in dBFS.
fn active_rms_db(blocks_db: &[f32], threshold_db: f32) -> f32 {
    let mut power = 0.0f64;
    let mut count = 0usize;
    for &db in blocks_db {
        if db.is_finite() && db >= threshold_db {
            power += 10f64.powf(db as f64 / 10.0);
            count += 1;
        }
    }
    if count == 0 {
        return -120.0;
    }
    (10.0 * (power / count as f64).log10()) as f32
}

/// Average speech level of a recording: blocks within 12 dB of the loudest.
fn active_average(blocks_db: &[f32]) -> f32 {
    let loudest = blocks_db.iter().copied().fold(-120.0f32, f32::max);
    active_rms_db(blocks_db, loudest - 12.0)
}

pub struct Calibrator {
    open: bool,
    close_requested: bool,
    phase: Phase,
    started: Instant,
    reading_started: Instant,
    noise_samples: Vec<f32>,
    speech_samples: Vec<f32>,
    output_samples: Vec<f32>,
    noise_db: f32,
    active_in_db: f32,
    active_out_db: f32,
    /// Makeup used while measuring the output in `Confirm`; `None` until the
    /// confirmation pass has usable speech.
    confirm_makeup_db: Option<f32>,
    gain_peak_db: f32,
    gain_peak_at: Instant,
    windows_level: Option<Result<crate::mic_level::LevelInfo, String>>,
    windows_level_checked: Instant,
    gain_error: Option<String>,
    result: Option<Calibration>,
    warning: Option<String>,
}

impl Default for Calibrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calibrator {
    pub fn new() -> Self {
        Self {
            open: false,
            close_requested: false,
            phase: Phase::Idle,
            started: Instant::now(),
            reading_started: Instant::now(),
            noise_samples: Vec::new(),
            speech_samples: Vec::new(),
            output_samples: Vec::new(),
            noise_db: -120.0,
            active_in_db: -120.0,
            active_out_db: -120.0,
            confirm_makeup_db: None,
            gain_peak_db: -120.0,
            gain_peak_at: Instant::now(),
            windows_level: None,
            windows_level_checked: Instant::now(),
            gain_error: None,
            result: None,
            warning: None,
        }
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    /// Draw the window and apply the result. Returns `true` when a setting
    /// changed. `running` is false while the APO is not processing audio.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        settings: &mut Settings,
        meters: &Meters,
        endpoint: Option<&str>,
        display: &MeterDisplay,
        running: bool,
    ) -> bool {
        if !self.open {
            return false;
        }
        let before = *settings;
        let mut open = self.open;
        egui::Window::new("Set up your microphone")
            .collapsible(false)
            .resizable(false)
            .default_width(450.0)
            .open(&mut open)
            .show(ctx, |ui| {
                self.window(ui, settings, meters, endpoint, display, running)
            });
        if self.close_requested {
            self.close_requested = false;
            open = false;
        }
        if open {
            self.open = true;
        } else {
            // Reopening after X or Close starts from the first stage again.
            *self = Self::new();
        }
        let changed = *settings != before;
        if changed {
            *settings = settings.sanitized();
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn window(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut Settings,
        meters: &Meters,
        endpoint: Option<&str>,
        display: &MeterDisplay,
        running: bool,
    ) {
        if running {
            self.advance(meters, settings);
        }

        if !running {
            ui.colored_label(
                egui::Color32::from_rgb(220, 190, 60),
                "Waiting for the microphone to be in use.",
            );
            ui.label(
                "Open the app you make calls in (Discord, Zoom, Teams…) or Windows \
                 Sound settings and speak. The meters below have to move first.",
            );
            ui.add_space(4.0);
            horizontal_meters(ui, display, false);
            return;
        }

        match self.phase {
            Phase::Idle => {
                ui.label(
                    "This checks your raw input level, measures your room and your voice, \
                     then sets the noise gate, the compressor and the loudness. It takes \
                     about ten seconds.",
                );
                ui.add_space(4.0);
                if ui.button("Start").clicked() {
                    self.start(settings);
                }
                if let Some(warning) = &self.warning {
                    ui.colored_label(egui::Color32::from_rgb(220, 70, 70), warning);
                }
            }
            Phase::Gain => self.gain_stage(ui, endpoint, display),
            Phase::Quiet => {
                ui.label(egui::RichText::new("Stay quiet for a moment.").strong());
                ui.label("Let the room settle; do not speak or type.");
                progress(ui, self.started, QUIET);
                horizontal_meters(ui, display, false);
            }
            Phase::Speak | Phase::Confirm => {
                ui.label(
                    egui::RichText::new("Read this out loud until the bar finishes.").strong(),
                );
                ui.label(READING);
                progress(ui, self.reading_started, SPEAK + CONFIRM);
                horizontal_meters(ui, display, false);
            }
            Phase::Done => self.done(ui, settings),
        }
    }

    fn gain_stage(&mut self, ui: &mut egui::Ui, endpoint: Option<&str>, display: &MeterDisplay) {
        ui.label(egui::RichText::new("Check your raw input level.").strong());
        ui.label(
            "Read this out loud in your normal call voice, including a louder word or \
             two. Adjust the gain dial on a USB mic / audio interface until loud peaks \
             reach the green band and stay out of the red band.",
        );
        ui.small(
            "If the Windows level button below is amber, click it to set the Windows \
             input level to 0 dB, or the closest supported level.",
        );
        ui.small(
            "Green: -24 to -6 dBFS (6 to 24 dB headroom). Red: above -6 dBFS \
             (less than 6 dB headroom).",
        );
        ui.add_space(4.0);
        horizontal_meters(ui, display, true);
        ui.add_space(2.0);
        let hint = gain_hint(self.gain_peak_db);
        let (color, text) = match hint {
            GainHint::Silent => (
                egui::Color32::from_rgb(160, 170, 190),
                "Speak to check your input level.".to_string(),
            ),
            GainHint::Low => (
                egui::Color32::from_rgb(220, 190, 60),
                format!(
                    "Peak {:.1} dBFS is low - raise the mic / interface gain dial.",
                    self.gain_peak_db
                ),
            ),
            GainHint::Good => (
                egui::Color32::from_rgb(70, 200, 90),
                format!(
                    "Peaks look good at {:.1} dBFS ({:.1} dB headroom).",
                    self.gain_peak_db, -self.gain_peak_db
                ),
            ),
            GainHint::LowHeadroom => (
                egui::Color32::from_rgb(220, 70, 70),
                format!(
                    "Headroom low: peak {:.1} dBFS is above -6 dBFS - lower the mic / \
                     interface gain dial or use the Windows level button below.",
                    self.gain_peak_db
                ),
            ),
        };
        ui.colored_label(color, text);
        ui.add_space(4.0);
        self.refresh_windows_level(endpoint);
        let (enabled, label, color, hover) = match &self.windows_level {
            Some(Ok(info)) if info.at_target() => {
                let (label, hover) = if info.has_zero_db() {
                    (
                        format!("Windows level: {:.1} dB", info.level_db),
                        "The Windows microphone level is already 0 dB.".to_string(),
                    )
                } else {
                    (
                        format!("Windows level: {:+.1} dB (closest to 0 dB)", info.level_db),
                        format!(
                            "0 dB is outside this microphone's range ({:.1} to {:.1} dB); \
                             this is the closest supported level.",
                            info.min_db, info.max_db
                        ),
                    )
                };
                (false, label, egui::Color32::from_rgb(70, 200, 90), hover)
            }
            Some(Ok(info)) => {
                let target = info.target_db();
                let (label, hover) = if info.has_zero_db() {
                    (
                        format!(
                            "Windows level: {:+.1} dB - not 0 dB (click to set to 0)",
                            info.level_db
                        ),
                        "Set this microphone's Windows Levels slider to 0 dB. \
                         Hardware gain dials are not changed."
                            .to_string(),
                    )
                } else {
                    (
                        format!(
                            "Windows level: {:+.1} dB - click to set to {:+.1} dB",
                            info.level_db, target
                        ),
                        format!(
                            "0 dB is outside this microphone's range ({:.1} to {:.1} dB). \
                             Set it to the closest supported level, {:.1} dB. \
                             Hardware gain dials are not changed.",
                            info.min_db, info.max_db, target
                        ),
                    )
                };
                (true, label, egui::Color32::from_rgb(220, 190, 60), hover)
            }
            Some(Err(error)) => (
                false,
                "Windows level unavailable".to_string(),
                egui::Color32::from_rgb(160, 170, 190),
                error.clone(),
            ),
            None => (
                false,
                "Windows level unavailable".to_string(),
                egui::Color32::from_rgb(160, 170, 190),
                String::new(),
            ),
        };
        ui.horizontal_wrapped(|ui| {
            let button = egui::Button::new(egui::RichText::new(label).color(color));
            if ui
                .add_enabled(enabled, button)
                .on_hover_text(hover)
                .clicked()
            {
                match crate::mic_level::set_target_level(endpoint) {
                    Ok(_) => {
                        self.windows_level = Some(crate::mic_level::read_level(endpoint));
                        self.windows_level_checked = Instant::now();
                        self.gain_error = None;
                    }
                    Err(error) => self.gain_error = Some(error),
                }
            }
            if ui.button("Continue").clicked() || ui.button("Skip level check").clicked() {
                self.begin_quiet();
            }
        });
        if let Some(error) = &self.gain_error {
            ui.colored_label(
                egui::Color32::from_rgb(220, 190, 60),
                format!("Could not set the Windows level: {error}"),
            );
        }
    }

    fn refresh_windows_level(&mut self, endpoint: Option<&str>) {
        if self.windows_level.is_none()
            || self.windows_level_checked.elapsed() >= Duration::from_millis(500)
        {
            self.windows_level = Some(crate::mic_level::read_level(endpoint));
            self.windows_level_checked = Instant::now();
        }
    }

    fn begin_quiet(&mut self) {
        self.phase = Phase::Quiet;
        self.started = Instant::now();
        self.reading_started = self.started;
        self.noise_samples.clear();
        self.speech_samples.clear();
        self.output_samples.clear();
        self.noise_db = -120.0;
        self.active_in_db = -120.0;
        self.active_out_db = -120.0;
        self.confirm_makeup_db = None;
        self.result = None;
        self.warning = None;
    }

    fn start(&mut self, settings: &mut Settings) {
        // Measurement needs the chain to run: a globally bypassed APO does not
        // update its meters.
        settings.enabled = true;
        self.begin_quiet();
        self.phase = Phase::Gain;
        self.gain_peak_db = -120.0;
        self.gain_peak_at = Instant::now();
        self.windows_level = None;
        self.gain_error = None;
    }

    /// Accumulate meters and move between phases.
    fn advance(&mut self, meters: &Meters, settings: &mut Settings) {
        let elapsed = self.started.elapsed();
        match self.phase {
            Phase::Gain => {
                let now = Instant::now();
                let peak = finite_or(meters.in_peak_l_db, -120.0);
                if now.duration_since(self.gain_peak_at) >= GAIN_PEAK_HOLD
                    || peak > self.gain_peak_db
                {
                    self.gain_peak_db = peak;
                    self.gain_peak_at = now;
                }
            }
            Phase::Quiet => {
                self.noise_samples.push(meters.in_rms_l_db);
                if elapsed >= QUIET {
                    self.noise_db = percentile(&mut self.noise_samples, 0.95);
                    self.phase = Phase::Speak;
                    self.started = Instant::now();
                    self.reading_started = self.started;
                }
            }
            Phase::Speak => {
                self.speech_samples.push(meters.in_rms_l_db);
                if elapsed >= SPEAK {
                    self.measure_speech(settings);
                }
            }
            Phase::Confirm => {
                self.output_samples.push(meters.out_rms_l_db);
                if elapsed >= CONFIRM {
                    self.correct(settings);
                }
            }
            Phase::Idle | Phase::Done => {}
        }
    }

    /// Turn the input recording into a first calibration and start checking it.
    fn measure_speech(&mut self, settings: &mut Settings) {
        let loudest = self
            .speech_samples
            .iter()
            .copied()
            .fold(-120.0f32, f32::max);
        // Average of the blocks near the loudest, so pauses and room noise do
        // not drag the speech level down. The same statistic is corrected after
        // the check, so both passes agree on what "speech level" means.
        let active = active_average(&self.speech_samples);
        self.active_in_db = active;
        if active <= -80.0 {
            self.phase = Phase::Idle;
            self.warning = Some(
                "No speech was detected. Check that the right microphone is selected and \
                 that it is not muted, then try again."
                    .to_string(),
            );
            return;
        }
        let calibration = calibrate(self.noise_db, active, loudest);
        apply(settings, calibration);
        self.result = Some(calibration);
        self.phase = Phase::Confirm;
        self.started = Instant::now();
        self.output_samples.clear();
    }

    /// One correction pass: the compressor's gain reduction is unknown, so
    /// measure the output and move the makeup by the difference.
    fn correct(&mut self, settings: &mut Settings) {
        let active_out = active_average(&self.output_samples);
        self.active_out_db = active_out;
        if active_out <= -60.0 {
            // The user stopped reading, or the chain is not passing audio.
            // Keep the first estimate rather than adding 30 dB of gain to a
            // silent signal.
            self.phase = Phase::Done;
            self.warning = Some(
                "I could not hear you during the check. The Loudness control may need \
                 a nudge; run the check again if the result sounds wrong."
                    .to_string(),
            );
            return;
        }
        if let Some(calibration) = self.result.as_mut() {
            let measured_makeup_db = calibration.makeup_db;
            calibration.makeup_db = correct_makeup(measured_makeup_db, active_out);
            settings.comp_makeup_db = calibration.makeup_db;
            self.confirm_makeup_db = Some(measured_makeup_db);
        }
        self.phase = Phase::Done;
    }

    fn amplified_noise_warning(&self, makeup_db: f32) -> Option<String> {
        let noise_db = self.noise_db + makeup_db;
        if !noise_db.is_finite() || noise_db <= AMPLIFIED_NOISE_WARNING_DB {
            return None;
        }
        Some(format!(
            "Loudness also raises room/preamp noise to about {noise_db:.0} dBFS. \
             The gate suppresses it between words, but noise during speech remains."
        ))
    }

    fn unreachable_target_warning(&self, makeup_db: f32) -> Option<String> {
        let measured_makeup_db = self.confirm_makeup_db?;
        if makeup_db < *MAKEUP_RANGE.end() - 0.05 {
            return None;
        }
        let output_db = self.active_out_db + (makeup_db - measured_makeup_db);
        if !output_db.is_finite() || output_db >= TARGET_ACTIVE_DB - TARGET_TOLERANCE_DB {
            return None;
        }
        Some(format!(
            "This microphone is too quiet for the target: at {makeup_db:+.0} dB loudness \
             speech only reached {output_db:.0} dBFS (target {TARGET_ACTIVE_DB:.0} dBFS). \
             A different microphone or closer placement may be needed."
        ))
    }

    fn done(&mut self, ui: &mut egui::Ui, settings: &mut Settings) {
        let Some(calibration) = self.result else {
            return;
        };

        ui.colored_label(
            egui::Color32::from_rgb(70, 200, 90),
            egui::RichText::new("Done. Speak normally and watch the Output meter.").strong(),
        );
        ui.add_space(4.0);
        ui.label(format!("Room noise: {:.0} dBFS", self.noise_db));
        if self.gain_peak_db > GAIN_SILENT_DB {
            ui.label(format!("Raw input peak: {:.1} dBFS", self.gain_peak_db));
        }
        ui.label(format!("Your voice: {:.0} dBFS", self.active_in_db));
        if self.active_out_db > -60.0 {
            ui.label(format!("Output now: {:.0} dBFS", self.active_out_db));
        }
        ui.add_space(6.0);
        ui.label(format!(
            "Noise gate opens above {:.0} dBFS",
            calibration.gate_threshold_db
        ));
        ui.label(format!(
            "Compressor starts at {:.0} dBFS ({:.1}:1)",
            calibration.comp_threshold_db, settings.comp_ratio
        ));

        ui.add_space(6.0);
        ui.label("Loudness");
        ui.add(
            egui::Slider::new(&mut settings.comp_makeup_db, MAKEUP_RANGE)
                .suffix(" dB")
                .fixed_decimals(1),
        );
        ui.small(
            "Raise it if you are still quiet in calls. Lower it if the Limiter meter \
             works all the time.",
        );

        if let Some(warning) = &self.warning {
            ui.colored_label(egui::Color32::from_rgb(220, 190, 60), warning);
        }
        if let Some(warning) = self.amplified_noise_warning(settings.comp_makeup_db) {
            ui.colored_label(egui::Color32::from_rgb(220, 190, 60), warning);
        }
        if let Some(warning) = self.unreachable_target_warning(settings.comp_makeup_db) {
            ui.colored_label(egui::Color32::from_rgb(220, 70, 70), warning);
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Measure again").clicked() {
                self.start(settings);
            }
            if ui.button("Close").clicked() {
                self.close_requested = true;
            }
        });
    }
}

/// Write the measured values. The compressor must be on, because its makeup
/// gain is the loudness control.
fn apply(settings: &mut Settings, calibration: Calibration) {
    settings.enabled = true;
    settings.gate_enabled = true;
    settings.comp_enabled = true;
    settings.gate_threshold_db = calibration.gate_threshold_db;
    settings.comp_threshold_db = calibration.comp_threshold_db;
    settings.comp_makeup_db = calibration.makeup_db;
}

fn progress(ui: &mut egui::Ui, started: Instant, total: Duration) {
    let done = (started.elapsed().as_secs_f32() / total.as_secs_f32()).clamp(0.0, 1.0);
    let left = total.as_secs_f32() * (1.0 - done);
    ui.add(
        egui::ProgressBar::new(done)
            .desired_width(ui.available_width())
            .text(format!("{left:.1} s")),
    );
}

fn horizontal_meters(ui: &mut egui::Ui, display: &MeterDisplay, target: bool) {
    let input = Channel::new(display.in_peak_db, theme::LEFT_IN)
        .rms(display.in_rms_db)
        .hold(display.in_hold_db);
    let output = Channel::new(display.out_peak_db, theme::LEFT)
        .rms(display.out_rms_db)
        .hold(display.out_hold_db);
    let mut in_meter = MeterCluster::horizontal("In", std::slice::from_ref(&input), -60.0, 0.0);
    if target {
        in_meter = in_meter
            .target_band(GAIN_TARGET_MIN_DB, GAIN_TARGET_MAX_DB)
            .danger_band(GAIN_TARGET_MAX_DB, 0.0);
    }
    in_meter.show(ui, 44.0);
    MeterCluster::horizontal("Out", std::slice::from_ref(&output), -60.0, 0.0).show(ui, 44.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_range(c: Calibration) -> bool {
        (-96.0..=0.0).contains(&c.gate_threshold_db)
            && (-60.0..=0.0).contains(&c.comp_threshold_db)
            && MAKEUP_RANGE.contains(&c.makeup_db)
    }

    #[test]
    fn a_quiet_microphone_gets_boosted() {
        // The real sample: active -29.3, loudest block -23.1.
        let c = calibrate(-53.0, -29.3, -23.1);
        assert!(c.makeup_db > 10.0, "{c:?}");
        assert!(in_range(c));
    }

    #[test]
    fn a_loud_microphone_is_turned_down() {
        let c = calibrate(-60.0, -14.0, -10.0);
        assert!(c.makeup_db < 0.0, "{c:?}");
        assert!(in_range(c));
    }

    #[test]
    fn a_very_quiet_microphone_reaches_the_makeup_ceiling() {
        let c = calibrate(-90.0, -78.0, -70.0);
        assert_eq!(c.makeup_db, *MAKEUP_RANGE.end());
        assert_eq!(*MAKEUP_RANGE.end(), 60.0);
        assert!(in_range(c));
    }

    #[test]
    fn the_gate_sits_above_the_room_and_below_speech() {
        let c = calibrate(-72.0, -30.0, -25.0);
        assert!(c.gate_threshold_db > -72.0);
        assert!(c.gate_threshold_db < -30.0);
    }

    #[test]
    fn a_noisy_room_does_not_park_the_gate_on_top_of_speech() {
        let c = calibrate(-38.0, -30.0, -25.0);
        assert!(c.gate_threshold_db <= -42.0, "{c:?}");
    }

    #[test]
    fn the_compressor_threshold_follows_the_loudest_block() {
        let c = calibrate(-70.0, -30.0, -20.0);
        assert!((c.comp_threshold_db - (-28.0)).abs() < 0.001, "{c:?}");
    }

    #[test]
    fn the_confirmation_pass_moves_the_output_to_the_target() {
        // The first estimate is 8 dB short of the target; measuring -26 dBFS
        // active adds exactly 8 dB.
        assert_eq!(correct_makeup(10.0, -26.0), 18.0);
        assert_eq!(correct_makeup(10.0, -18.0), 10.0);
        assert_eq!(correct_makeup(10.0, f32::NAN), 10.0);
    }

    #[test]
    fn the_confirmation_pass_stays_in_range() {
        assert_eq!(correct_makeup(30.0, -80.0), *MAKEUP_RANGE.end());
        assert_eq!(correct_makeup(-20.0, 0.0), *MAKEUP_RANGE.start());
    }

    #[test]
    fn the_check_phase_corrects_the_applied_makeup() {
        let mut calibrator = Calibrator::new();
        calibrator.phase = Phase::Confirm;
        calibrator.result = Some(Calibration {
            gate_threshold_db: -50.0,
            comp_threshold_db: -30.0,
            makeup_db: 10.0,
        });
        // The chain delivered -24 dBFS active, six dB below the target.
        calibrator.output_samples = vec![-24.0; 100];
        let mut settings = Settings::default();
        calibrator.correct(&mut settings);
        assert_eq!(calibrator.phase, Phase::Done);
        assert!((settings.comp_makeup_db - 16.0).abs() < 0.01);
        assert!(calibrator.warning.is_none());
        assert_eq!(calibrator.confirm_makeup_db, Some(10.0));
        assert!(calibrator.amplified_noise_warning(16.0).is_none());
        assert!(calibrator.unreachable_target_warning(16.0).is_none());
    }

    #[test]
    fn an_unreachable_target_is_flagged_at_the_makeup_ceiling() {
        let mut calibrator = Calibrator::new();
        calibrator.phase = Phase::Confirm;
        calibrator.result = Some(Calibration {
            gate_threshold_db: -50.0,
            comp_threshold_db: -30.0,
            makeup_db: 60.0,
        });
        calibrator.output_samples = vec![-30.0; 100];
        let mut settings = Settings {
            comp_makeup_db: 60.0,
            ..Settings::default()
        };
        calibrator.correct(&mut settings);
        assert_eq!(calibrator.phase, Phase::Done);
        assert_eq!(settings.comp_makeup_db, 60.0);
        assert_eq!(calibrator.confirm_makeup_db, Some(60.0));
        let warning = calibrator
            .unreachable_target_warning(settings.comp_makeup_db)
            .expect("ceiling shortfall should warn");
        assert!(warning.contains("-30 dBFS"), "{warning}");

        // Lowering Loudness after calibration clears the ceiling warning.
        assert!(calibrator.unreachable_target_warning(50.0).is_none());
    }

    #[test]
    fn a_one_db_target_shortfall_is_tolerated() {
        let mut calibrator = Calibrator::new();
        calibrator.active_out_db = -19.0;
        calibrator.confirm_makeup_db = Some(60.0);
        assert!(calibrator.unreachable_target_warning(60.0).is_none());
        calibrator.active_out_db = -19.1;
        assert!(calibrator.unreachable_target_warning(60.0).is_some());
    }

    #[test]
    fn amplified_noise_is_flagged_above_the_limit() {
        let mut calibrator = Calibrator::new();
        calibrator.noise_db = -70.0;
        assert!(calibrator.amplified_noise_warning(24.9).is_none());
        assert!(calibrator.amplified_noise_warning(25.0).is_none());
        let warning = calibrator
            .amplified_noise_warning(25.1)
            .expect("noise above -45 dBFS should warn");
        assert!(warning.contains("-45 dBFS"), "{warning}");
    }

    #[test]
    fn a_silent_check_keeps_the_first_estimate() {
        let mut calibrator = Calibrator::new();
        calibrator.phase = Phase::Confirm;
        calibrator.result = Some(Calibration {
            gate_threshold_db: -50.0,
            comp_threshold_db: -30.0,
            makeup_db: 10.0,
        });
        calibrator.output_samples = vec![-90.0; 100];
        let mut settings = Settings {
            comp_makeup_db: 10.0,
            ..Settings::default()
        };
        calibrator.correct(&mut settings);
        assert_eq!(calibrator.phase, Phase::Done);
        assert_eq!(settings.comp_makeup_db, 10.0);
        assert!(calibrator.warning.is_some());
        assert!(calibrator.confirm_makeup_db.is_none());
    }

    #[test]
    fn speech_sets_the_chain_and_starts_the_check() {
        let mut calibrator = Calibrator::new();
        calibrator.noise_db = -55.0;
        calibrator.speech_samples = vec![-70.0, -30.0, -30.0, -40.0, -70.0];
        let mut settings = Settings::default();
        calibrator.measure_speech(&mut settings);
        assert_eq!(calibrator.phase, Phase::Confirm);
        assert!(
            calibrator.active_in_db > -35.0,
            "{:?}",
            calibrator.active_in_db
        );
        assert!(settings.comp_makeup_db > 0.0);
        assert_eq!(
            settings.comp_makeup_db,
            calibrator.result.unwrap().makeup_db
        );
    }

    #[test]
    fn silence_is_reported_instead_of_calibrated() {
        let mut calibrator = Calibrator::new();
        calibrator.noise_db = -70.0;
        calibrator.speech_samples = vec![-95.0; 50];
        let mut settings = Settings::default();
        let before = settings;
        calibrator.measure_speech(&mut settings);
        assert_eq!(calibrator.phase, Phase::Idle);
        assert!(calibrator.warning.is_some());
        assert_eq!(settings, before);
    }

    #[test]
    fn active_level_ignores_pauses() {
        let blocks = [-70.0, -30.0, -30.0, -70.0];
        assert!((active_rms_db(&blocks, -50.0) + 30.0).abs() < 0.01);
        assert!((active_average(&blocks) + 30.0).abs() < 0.01);
    }

    #[test]
    fn active_level_uses_power_not_decibels() {
        let blocks = [-40.0, -20.0];
        // Mean power of -40 and -20 dBFS is about -22.97 dBFS.
        assert!((active_rms_db(&blocks, -120.0) + 22.97).abs() < 0.05);
        assert_eq!(active_rms_db(&[-20.0; 3], -120.0), -20.0);
    }

    #[test]
    fn a_percentile_ignores_one_loud_sample() {
        let mut samples: Vec<f32> = (-60..0).map(|v| v as f32).collect();
        samples.push(0.0);
        assert!(percentile(&mut samples, 0.95) < -1.0);
    }

    #[test]
    fn any_measurement_stays_in_the_sanitized_range() {
        for noise in [-120.0, -96.0, -60.0, -20.0, 3.0, f32::NAN] {
            for active in [-120.0, -80.0, -40.0, -6.0, 0.0, f32::NAN] {
                for loudest in [-120.0, -30.0, -1.0, 0.0, f32::NAN] {
                    let c = calibrate(noise, active, loudest);
                    assert!(c.gate_threshold_db.is_finite(), "{c:?}");
                    assert!(
                        in_range(c),
                        "noise={noise} active={active} loudest={loudest}: {c:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn applying_switches_the_stages_back_on() {
        let mut settings = Settings {
            enabled: false,
            gate_enabled: false,
            comp_enabled: false,
            ..Settings::default()
        };
        let c = Calibration {
            gate_threshold_db: -62.0,
            comp_threshold_db: -33.0,
            makeup_db: 14.0,
        };
        apply(&mut settings, c);
        assert!(settings.enabled);
        assert!(settings.gate_enabled);
        assert!(settings.comp_enabled);
        assert_eq!(settings.gate_threshold_db, -62.0);
        assert_eq!(settings.comp_threshold_db, -33.0);
        assert_eq!(settings.comp_makeup_db, 14.0);
    }

    fn paint(calibrator: &mut Calibrator, settings: &mut Settings, running: bool) {
        let ctx = egui::Context::default();
        let mut meters = Meters::silent();
        meters.in_rms_l_db = -32.0;
        meters.in_peak_l_db = -20.0;
        meters.out_rms_l_db = -18.0;
        meters.out_peak_l_db = -3.0;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let display = MeterDisplay {
            in_rms_db: meters.in_rms_l_db,
            in_peak_db: meters.in_peak_l_db,
            in_hold_db: -10.0,
            out_rms_db: meters.out_rms_l_db,
            out_peak_db: meters.out_peak_l_db,
            out_hold_db: -2.0,
        };
        let output = ctx.run_ui(input, |ui| {
            calibrator.window(ui, settings, &meters, None, &display, running)
        });
        output.drop_without_applying_deltas();
    }

    #[test]
    fn gain_hint_uses_peak_headroom() {
        assert_eq!(gain_hint(-120.0), GainHint::Silent);
        assert_eq!(gain_hint(-60.0), GainHint::Silent);
        assert_eq!(gain_hint(-48.0), GainHint::Low);
        assert_eq!(gain_hint(-24.1), GainHint::Low);
        assert_eq!(gain_hint(-24.0), GainHint::Good);
        assert_eq!(gain_hint(-12.0), GainHint::Good);
        assert_eq!(gain_hint(-6.0), GainHint::Good);
        assert_eq!(gain_hint(-5.9), GainHint::LowHeadroom);
        assert_eq!(gain_hint(-3.0), GainHint::LowHeadroom);
        assert_eq!(gain_hint(-0.5), GainHint::LowHeadroom);
        assert_eq!(gain_hint(0.0), GainHint::LowHeadroom);
    }

    #[test]
    fn gain_stage_tracks_recent_peak() {
        let mut calibrator = Calibrator::new();
        calibrator.phase = Phase::Gain;
        let mut settings = Settings::default();
        let mut meters = Meters::silent();
        meters.in_peak_l_db = -8.0;
        calibrator.advance(&meters, &mut settings);
        assert_eq!(calibrator.gain_peak_db, -8.0);
        meters.in_peak_l_db = -3.0;
        calibrator.advance(&meters, &mut settings);
        assert_eq!(calibrator.gain_peak_db, -3.0);
        meters.in_peak_l_db = -12.0;
        calibrator.advance(&meters, &mut settings);
        assert_eq!(calibrator.gain_peak_db, -3.0);
    }

    #[test]
    fn closing_resets_calibration_state() {
        let ctx = egui::Context::default();
        let mut calibrator = Calibrator::new();
        calibrator.open();
        calibrator.phase = Phase::Done;
        calibrator.noise_db = -42.0;
        calibrator.active_in_db = -30.0;
        calibrator.result = Some(Calibration {
            gate_threshold_db: -50.0,
            comp_threshold_db: -30.0,
            makeup_db: 10.0,
        });
        calibrator.close_requested = true;
        let mut settings = Settings::default();
        let meters = Meters::silent();
        let display = MeterDisplay::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui(input, |ui| {
            calibrator.ui(ui, &mut settings, &meters, None, &display, false);
        });
        output.drop_without_applying_deltas();
        assert!(!calibrator.open);
        assert_eq!(calibrator.phase, Phase::Idle);
        assert_eq!(calibrator.noise_db, -120.0);
        assert!(calibrator.result.is_none());
        assert!(calibrator.confirm_makeup_db.is_none());

        calibrator.open();
        assert_eq!(calibrator.phase, Phase::Idle);
    }

    #[test]
    fn every_phase_paints() {
        for phase in [
            Phase::Idle,
            Phase::Gain,
            Phase::Quiet,
            Phase::Speak,
            Phase::Confirm,
            Phase::Done,
        ] {
            let mut calibrator = Calibrator::new();
            calibrator.phase = phase;
            calibrator.noise_db = -66.0;
            calibrator.active_in_db = -32.0;
            calibrator.active_out_db = -18.0;
            calibrator.result = Some(Calibration {
                gate_threshold_db: -60.0,
                comp_threshold_db: -25.0,
                makeup_db: 14.0,
            });
            let mut settings = Settings::default();
            for running in [false, true] {
                paint(&mut calibrator, &mut settings, running);
            }
        }
    }
}
