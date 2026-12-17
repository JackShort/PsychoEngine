//! Explicit author-supplied phonetic timing. No audio decoding or inference.
use crate::math::{V3, V4, hash, lerp, normalized, saturate, smooth};

pub type Speech = [V4; 8];
// Jaw, rounding, spread, bilabial closure. Coordinates are normalized rig weights.
const SHAPES: [V4; 9] = [
    [0., 0., 0., 0.],         // rest
    [0.95, 0.08, 0.12, 0.],   // A
    [0.41, 0.01, 0.89, 0.],   // I/E
    [0.63, 0.82, 0., 0.],     // O
    [0.30, 0.98, 0., 0.],     // U/W
    [0.01, 0., 0., 1.],       // P/B/M
    [0.13, 0.01, 0.26, 0.48], // F/V
    [0.34, 0.04, 0.22, 0.06], // T/D/L/N
    [0.17, 0.26, 0.44, 0.12], // S/Z/SH
];
pub fn articulate(seconds: f32, speech: &Speech) -> (V4, u32, bool) {
    let mut out = V4::default();
    let mut total: f32 = 0.;
    let mut seal: f32 = 0.;
    let mut count = 0;
    for &[mid, width, phoneme, amount] in speech {
        if amount == 0. {
            continue;
        }
        let i = phoneme as usize;
        if i >= SHAPES.len() || i as f32 != phoneme || amount > 1. || !(0.01..=3.).contains(&width)
        {
            return (V4::default(), 0, false);
        }
        // Anticipate rounding and bilabials ahead of the acoustic centre.
        let lead = if seconds >= mid {
            1.
        } else if (3..=5).contains(&i) {
            1.38
        } else {
            1.13
        };
        let envelope = smooth(1. - (seconds - mid).abs() / (width * lead));
        if envelope == 0. {
            continue;
        }
        count += 1;
        let strength = amount * envelope;
        if i == 5 {
            seal = seal.max(strength);
        }
        for (v, goal) in out.iter_mut().zip(SHAPES[i]) {
            *v += goal * strength;
        }
        total += envelope;
    }
    for value in &mut out {
        *value /= total.max(1.);
    }
    out[3] = out[3].max(seal);
    for value in &mut out[..3] {
        *value *= 1. - seal;
    }
    (out, count, true)
}

#[derive(Default, Clone, Copy)]
#[repr(C)]
pub struct Face {
    pub focus: V3,
    pub mouth: V4,
    pub expression: V4,
    pub eyes: V4,
}

impl Face {
    pub fn drive(
        &mut self,
        tick: u32,
        seed: u32,
        gaze: V3,
        mood: V4,
        auto: bool,
        blink: f32,
        mouth: V4,
        initial: bool,
    ) {
        let look = normalized(gaze, [0., 0., 1.]);
        let mut next = lerp(self.focus, look, if initial { 1. } else { 0.141 });
        // Choose a turn side for a target directly behind the current gaze.
        if !initial && crate::math::len_sq(crate::math::add(self.focus, look)) < 0.001 {
            next[if self.focus[0].abs() < 0.8 { 0 } else { 2 }] += 0.14;
        }
        self.focus = normalized(next, look);
        // The eyes lead the heavier head. Saccades update only on fixed ticks.
        let saccade = hash(seed ^ (tick / 15));
        let dx = ((saccade & 1023) as f32 - 511.5) * 0.000046;
        let dy = (((saccade >> 10) & 1023) as f32 - 511.5) * 0.000030;
        let eye_x = (2.4 * look[0] - 1.65 * self.focus[0] + dx).clamp(-1., 1.);
        let eye_y = (2.6 * look[1] - 1.79 * self.focus[1] + dy).clamp(-1., 1.);
        let [warmth, brow, narrowing, activation] = mood;
        let affect = [
            saturate(warmth),
            saturate(-warmth),
            brow,
            saturate(narrowing),
        ];
        self.expression = lerp(self.expression, affect, if initial { 1. } else { 0.19 });
        // One seeded blink per window. Closing is quicker than reopening.
        let period = 197;
        let onset = 24 + hash(seed ^ (tick / period).wrapping_mul(7919)) % 132;
        let time = (tick % period) as f32 - onset as f32;
        let lid = |lag: f32| {
            let t = time - lag;
            let cycle = if auto {
                smooth(t / 3.) * smooth((10. - t) / 6.)
            } else {
                0.
            };
            blink
                .max(cycle)
                .max(0.28 * saturate(narrowing) + 0.12 * saturate(-activation))
        };
        self.eyes = [lid(0.), lid(0.38), eye_x, eye_y];
        // A fully sealed consonant overrides the jaw without an extra lag.
        self.mouth = lerp(
            self.mouth,
            mouth,
            if initial { 1. } else { 0.61 + 0.39 * mouth[3] },
        );
    }
}
