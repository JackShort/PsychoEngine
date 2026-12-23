//! Explicit author-supplied phonetic coarticulation and procedural facial micro-motion.

use crate::impl_bin_struct;
use crate::math::{V3, V4, add, hash_u32, len_sq, lerp, normalized, saturate, smooth};

pub type Speech = [V4; 8];

/// Jaw, rounding, spread, bilabial closure in normalized rig weights.
const SHAPES: [V4; 9] = [
    [0.0, 0.0, 0.0, 0.0],   // 0: rest
    [0.95, 0.08, 0.12, 0.0], // 1: A
    [0.41, 0.01, 0.89, 0.0], // 2: I/E
    [0.63, 0.82, 0.0, 0.0],  // 3: O
    [0.30, 0.98, 0.0, 0.0],  // 4: U/W
    [0.01, 0.0, 0.0, 1.0],   // 5: P/B/M
    [0.13, 0.01, 0.26, 0.48], // 6: F/V
    [0.34, 0.04, 0.22, 0.06], // 7: T/D/L/N
    [0.17, 0.26, 0.44, 0.12], // 8: S/Z/SH
];

/// Evaluate phonetic cues `[mid, width, phoneme, amount]` at `seconds`.
/// Returns `(mouth_weights, active_cue_count, valid)`.
pub fn articulate(seconds: f32, speech: &Speech) -> (V4, u32, bool) {
    let mut out = [0.0f32; 4];
    let mut total: f32 = 0.0;
    let mut seal: f32 = 0.0;
    let mut count = 0u32;
    for &[mid, width, phoneme, amount] in speech {
        if amount == 0.0 {
            continue;
        }
        let i = phoneme as usize;
        if i >= SHAPES.len()
            || i as f32 != phoneme
            || !(0.0..=1.0).contains(&amount)
            || !(0.01..=3.0).contains(&width)
            || !mid.is_finite()
        {
            return ([0.0; 4], 0, false);
        }
        // Anticipate rounding and bilabials ahead of the acoustic centre.
        let lead = if seconds >= mid {
            1.0
        } else if (3..=5).contains(&i) {
            1.38
        } else {
            1.13
        };
        let envelope = smooth(1.0 - (seconds - mid).abs() / (width * lead));
        if envelope == 0.0 {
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
    let denom = total.max(1.0);
    for value in &mut out {
        *value /= denom;
    }
    out[3] = out[3].max(seal);
    for value in &mut out[..3] {
        *value *= 1.0 - seal;
    }
    (out, count, true)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Face {
    pub focus: V3,
    pub mouth: V4,
    pub expression: V4,
    pub eyes: V4,
}

impl_bin_struct!(Face {
    focus,
    mouth,
    expression,
    eyes
});

impl Face {
    #[allow(clippy::too_many_arguments)]
    pub fn drive(
        &mut self,
        tick: u32,
        seed: u32,
        gaze: V3,
        mood: V4,
        auto_blink: bool,
        blink: f32,
        mouth: V4,
        initial: bool,
    ) {
        let look = normalized(gaze, [0.0, 0.0, 1.0]);
        let mut next = lerp(self.focus, look, if initial { 1.0 } else { 0.141 });
        // Choose a turn side for a target directly behind the current gaze.
        if !initial && len_sq(add(self.focus, look)) < 0.001 {
            next[if self.focus[0].abs() < 0.8 { 0 } else { 2 }] += 0.14;
        }
        self.focus = normalized(next, look);

        // Eyes lead the heavier head; saccades update deterministically on fixed ticks.
        let saccade = hash_u32(seed ^ (tick / 15));
        let dx = ((saccade & 1023) as f32 - 511.5) * 0.000046;
        let dy = (((saccade >> 10) & 1023) as f32 - 511.5) * 0.000030;
        let eye_x = (2.4 * look[0] - 1.65 * self.focus[0] + dx).clamp(-1.0, 1.0);
        let eye_y = (2.6 * look[1] - 1.79 * self.focus[1] + dy).clamp(-1.0, 1.0);

        let [warmth, brow, narrowing, activation] = mood;
        let affect = [
            saturate(warmth),
            saturate(-warmth),
            brow,
            saturate(narrowing),
        ];
        self.expression = lerp(self.expression, affect, if initial { 1.0 } else { 0.19 });

        // One seeded blink per 197-tick window. Closing is quicker than reopening.
        let period = 197u32;
        let onset = 24 + hash_u32(seed ^ (tick / period).wrapping_mul(7919)) % 132;
        let time = (tick % period) as f32 - onset as f32;
        let lid = |lag: f32| {
            let t = time - lag;
            let cycle = if auto_blink {
                smooth(t / 3.0) * smooth((10.0 - t) / 6.0)
            } else {
                0.0
            };
            blink
                .max(cycle)
                .max(0.28 * saturate(narrowing) + 0.12 * saturate(-activation))
        };
        self.eyes = [lid(0.0), lid(0.38), eye_x, eye_y];

        // A fully sealed consonant overrides the jaw without extra lag.
        self.mouth = lerp(
            self.mouth,
            mouth,
            if initial { 1.0 } else { 0.61 + 0.39 * mouth[3] },
        );
    }
}
