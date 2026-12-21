//! Small numeric helpers shared by the DSP modules.

/// Convert a linear gain to dB. Zero and negative inputs map to the floor.
#[inline]
pub fn lin_to_db(gain: f32) -> f32 {
    if gain > 0.0 && gain.is_finite() {
        20.0 * gain.log10()
    } else {
        -160.0
    }
}

/// Convert dB to a linear gain.
#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    if db.is_finite() {
        10.0f32.powf(db / 20.0)
    } else if db > 0.0 {
        1.0e6
    } else {
        0.0
    }
}

/// Round a duration in milliseconds to samples, at least one.
#[inline]
pub fn ms_to_samples(ms: f32, sample_rate: f32) -> usize {
    if !(ms.is_finite() && ms > 0.0 && sample_rate.is_finite() && sample_rate > 0.0) {
        return 1;
    }
    (((ms * 0.001) * sample_rate).round() as usize).max(1)
}

/// Truncate a duration in milliseconds to samples, allowing zero.
///
/// LSP's `millis_to_samples` returns a float that is then truncated on every
/// assignment to an integer, so the limiter uses floor semantics.
#[inline]
pub fn ms_to_samples_floor(ms: f32, sample_rate: f32) -> usize {
    if !(ms.is_finite() && ms > 0.0 && sample_rate.is_finite() && sample_rate > 0.0) {
        return 0;
    }
    ((ms * 0.001) * sample_rate) as usize
}

/// Round a duration in milliseconds to samples, allowing zero.
#[inline]
pub fn ms_to_samples_allow_zero(ms: f32, sample_rate: f32) -> usize {
    if !(ms.is_finite() && ms > 0.0 && sample_rate.is_finite() && sample_rate > 0.0) {
        return 0;
    }
    ((ms * 0.001) * sample_rate).round() as usize
}

/// `ln(1 - 1/sqrt(2))`, the LSP ballistic constant. After the configured
/// number of samples the envelope has covered `1 - 1/sqrt(2)` of the distance
/// to its target (the remaining fraction is `1/sqrt(2)`).
pub const LSP_BALLISTIC: f32 = -1.227_947_2;

/// One-pole coefficient for a target `time_ms` at `sample_rate`.
///
/// LSP uses `1 - exp(ln(1 - 1/sqrt(2)) / samples)` for gate, compressor and
/// ALR ballistics.
#[inline]
pub fn ballistic_coeff(time_ms: f32, sample_rate: f32) -> f32 {
    let samples = ms_to_samples_allow_zero(time_ms, sample_rate);
    if samples == 0 {
        return 1.0;
    }
    1.0 - (LSP_BALLISTIC / samples as f32).exp()
}

/// True when a float is usable as audio.
#[inline]
pub fn finite_or_zero(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ballistic_reaches_lsp_fraction_after_the_configured_time() {
        let sr = 48_000.0;
        let time_ms = 10.0;
        let samples = ms_to_samples_allow_zero(time_ms, sr);
        let tau = ballistic_coeff(time_ms, sr);
        let mut envelope = 0.0f32;
        for _ in 0..samples {
            envelope += tau * (1.0 - envelope);
        }
        // Starting at 0 and targeting 1, LSP reaches 1/sqrt(2) after `samples`.
        assert!(
            (envelope - 1.0 / 2.0f32.sqrt()).abs() < 1.0e-4,
            "envelope after {samples} samples = {envelope}"
        );
    }
}
