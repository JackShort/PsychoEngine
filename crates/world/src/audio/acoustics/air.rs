//! Atmospheric absorption as a moving low-pass. Above 2 kHz the ISO 9613-1
//! loss at 20 °C and 50 % relative humidity is close to quadratic in
//! frequency (29.4 dB/km at 4 kHz, 104 dB/km at 8 kHz). A two-pole Butterworth
//! response falls by 3 dB at its corner and 12.3 dB one octave above, which is
//! the same quadratic law, so one corner frequency per path is enough.
use super::*;

/// Decibels per metre per Hz², fitted at 4 kHz.
pub const LOSS: f32 = 29.4e-3 / (4000. * 4000.);
const FLOOR: f32 = 160.;

/// Corner where the path has lost 3 dB. `scale` multiplies the absorption.
pub fn cutoff(distance: f32, scale: f32) -> f32 {
    let loss = LOSS * distance * scale;
    if loss * OPEN * OPEN <= 3. {
        OPEN
    } else {
        (3. / loss).sqrt().max(FLOOR)
    }
}

/// Corner of two low-passes in series. `OPEN` stands for no filter.
pub fn series(a: f32, b: f32) -> f32 {
    let inverse = |hz: f32| if hz >= OPEN { 0. } else { 1. / (hz * hz) };
    let sum = inverse(a) + inverse(b);
    if sum == 0. {
        OPEN
    } else {
        (1. / sum.sqrt()).clamp(FLOOR * 0.5, OPEN)
    }
}
