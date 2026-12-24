//! Turning the view with a pointer: a rate for free pointers and fingers, and
//! a displacement for a captured mouse when the game asks for `lookDelta`.
use super::{Controls, clamp, round3};
use serde_json::{Map, Value, json};

/// How a movement reached the player.
#[derive(Clone, Copy, PartialEq)]
pub enum Motion {
    Touch,
    /// A pointer's movement across the screen.
    Pointer,
    /// Relative motion while the game holds the pointer.
    Captured,
}

/// Captured pointer displacement in sensitivity-adjusted device counts. It is
/// a one-tick pulse, apart from the held look axes. Sampling again without a
/// commit (no step ran, or the frame was skipped) includes the same motion,
/// and motion that arrives while a frame is in flight waits for the next one.
#[derive(Default)]
pub struct LookDelta {
    pending: [f64; 2],
    remainder: [f64; 2],
    sent: Option<([f64; 2], [f64; 2])>,
}
impl LookDelta {
    pub fn add(&mut self, dx: f64, dy: f64, controls: &Controls) {
        let y = if controls.invert_y { dy } else { -dy };
        for (pending, delta) in self.pending.iter_mut().zip([dx, y]) {
            let sum = *pending + delta * controls.sensitivity;
            if sum.is_finite() {
                *pending = sum;
            }
        }
    }
    /// Adds `lookDX` and `lookDY` to the pulse, in thousandths up to one.
    pub fn sample(&mut self, pulse: &mut Option<Map<String, Value>>) {
        self.sent = None;
        if self.pending == [0., 0.] {
            return;
        }
        let mut remainder = [0.; 2];
        for (i, name) in ["lookDX", "lookDY"].into_iter().enumerate() {
            let total = self.pending[i] + self.remainder[i];
            // A half count rounds away from zero, leaving the opposite half.
            // Don't round it again until this axis actually moves.
            let whole = if self.pending[i] == 0. { 0. } else { total.round() };
            remainder[i] = total - whole;
            if whole != 0. {
                pulse.get_or_insert_with(Map::new).insert(name.into(), json!(clamp(whole / 1000.)));
            }
        }
        self.sent = Some((self.pending, remainder));
    }
    /// Normalized uncommitted displacement `[-1, 1]` currently waiting for a
    /// simulation tick, for presentation-only camera look preview.
    pub fn preview(&self) -> [f64; 2] {
        if self.pending == [0., 0.] {
            return [0., 0.];
        }
        let mut out = [0.; 2];
        for i in 0..2 {
            let total = self.pending[i] + self.remainder[i];
            let whole = if self.pending[i] == 0. { 0. } else { total.round() };
            out[i] = clamp(whole / 1000.);
        }
        out
    }
    /// Retire the whole sample even if its pulse saturated, so a fast flick
    /// cannot trail or replay.
    pub fn commit(&mut self) {
        if let Some((counts, remainder)) = self.sent.take() {
            for i in 0..2 {
                self.pending[i] -= counts[i];
            }
            self.remainder = remainder;
        }
    }
}

/// Fingers on the screen. Each turns the view from its own last position. One
/// that landed on a control of the game's interface, such as an on-screen
/// button, does not turn it. A finger that was already down when the input was
/// reset must land again.
#[derive(Default)]
pub struct Fingers(Vec<Finger>);
struct Finger {
    id: i64,
    at: [f64; 2],
    control: bool,
}
impl Fingers {
    pub fn land(&mut self, id: i64, at: [f64; 2], control: bool) {
        match self.0.iter_mut().find(|f| f.id == id) {
            Some(finger) => *finger = Finger { id, at, control },
            None => self.0.push(Finger { id, at, control }),
        }
    }
    /// How far a finger that may turn the view has moved.
    pub fn slide(&mut self, id: i64, at: [f64; 2]) -> Option<[f64; 2]> {
        let finger = self.0.iter_mut().find(|f| f.id == id)?;
        let last = std::mem::replace(&mut finger.at, at);
        (!finger.control).then(|| [at[0] - last[0], at[1] - last[1]])
    }
    pub fn lift(&mut self, id: i64) {
        self.0.retain(|f| f.id != id);
    }
    pub fn inspect(&self) -> Value {
        self.0.iter().map(|f| json!({"control":f.control})).collect()
    }
}

/// Look as a rate. A free pointer steers the held look axes for one frame. A
/// captured one spends up to a full level per tick and keeps the rest.
#[derive(Default)]
pub struct Aim {
    pub level: [f64; 2],
    sent: Option<[f64; 2]>,
}
impl Aim {
    pub fn add(&mut self, dx: f64, dy: f64, touch: bool, locked: bool, controls: &Controls) {
        let factor = if touch { 0.059 } else { 0.034 } * controls.sensitivity;
        let limit = if locked { 4. } else { 1. };
        let invert = if controls.invert_y { 1. } else { -1. };
        self.level[0] = (self.level[0] + dx * factor).clamp(-limit, limit);
        self.level[1] = (self.level[1] + dy * factor * invert).clamp(-limit, limit);
    }
    pub fn moved(&self) -> bool {
        self.level != [0., 0.]
    }
    /// Adds the next tick's share to the pulse, on top of the held levels.
    pub fn sample(&mut self, held: &Map<String, Value>, pulse: &mut Option<Map<String, Value>>) {
        let share = self.level.map(clamp);
        let pulse = pulse.get_or_insert_with(Map::new);
        for (i, name) in ["lookX", "lookY"].into_iter().enumerate() {
            if share[i] != 0. {
                let held = held.get(name).and_then(Value::as_f64).unwrap_or(0.);
                pulse.insert(name.into(), json!(round3(clamp(held + share[i]))));
            }
        }
        self.sent = Some(share);
    }
    pub fn commit(&mut self) {
        if let Some(share) = self.sent.take() {
            for i in 0..2 {
                self.level[i] -= share[i];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controls(sensitivity: f64, invert_y: bool) -> Controls {
        Controls { sensitivity, invert_y, look: true, look_delta: true, ..Controls::default() }
    }
    fn pulse(delta: &mut LookDelta) -> Value {
        let mut out = None;
        delta.sample(&mut out);
        out.map_or(Value::Null, Value::Object)
    }

    #[test]
    fn displacement_coalesces_before_clamping_and_repeats_until_commit() {
        let mut delta = LookDelta::default();
        let c = controls(2., false);
        delta.add(700., -800., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDX":1.,"lookDY":1.}));
        // No tick committed. A reversal cancels even the excess counts.
        delta.add(-480., 840., &c);
        let expected = json!({"lookDX":0.44,"lookDY":-0.08});
        assert_eq!(pulse(&mut delta), expected);
        assert_eq!(pulse(&mut delta), expected);
        let mut other = Some(Map::from_iter([("lookX".into(), json!(-1)), ("fire".into(), json!(1))]));
        delta.sample(&mut other);
        assert_eq!(Value::Object(other.unwrap()), json!({"lookX":-1,"fire":1,"lookDX":0.44,"lookDY":-0.08}));
        delta.commit();
        assert_eq!(pulse(&mut delta), Value::Null);
    }
    #[test]
    fn motion_during_a_frame_in_flight_belongs_to_the_next_tick() {
        let mut delta = LookDelta::default();
        let c = controls(1., false);
        delta.add(500., 120., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDX":0.5,"lookDY":-0.12}));
        delta.add(-20., -120., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDX":0.48}));
        delta.add(-200., 20., &c);
        delta.commit();
        assert_eq!(pulse(&mut delta), json!({"lookDX":-0.2,"lookDY":-0.02}));
        delta.commit();
        assert_eq!(pulse(&mut delta), Value::Null);
        // Saturation is per sample, with no tail, even on a fast reversal.
        delta.add(1800., -2120., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDX":1.,"lookDY":1.}));
        delta.add(-1700., 1500., &c);
        delta.commit();
        assert_eq!(pulse(&mut delta), json!({"lookDX":-1.,"lookDY":-1.}));
        delta.commit();
        assert_eq!(pulse(&mut delta), Value::Null);
        // A commit with nothing sampled retires nothing.
        delta.add(3., 0., &c);
        delta.commit();
        assert_eq!(pulse(&mut delta), json!({"lookDX":0.003}));
    }
    #[test]
    fn fractions_of_a_count_carry_without_replaying_halves() {
        let mut delta = LookDelta::default();
        let c = controls(0.25, true);
        delta.add(1., -1., &c);
        assert_eq!(pulse(&mut delta), Value::Null);
        delta.commit();
        delta.add(1., -1., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDX":0.001,"lookDY":-0.001}));
        delta.commit();
        assert_eq!(pulse(&mut delta), Value::Null);
        delta.commit();
        delta.add(4., 2., &c);
        delta.add(-4., 0., &c);
        assert_eq!(pulse(&mut delta), json!({"lookDY":0.001}));
        delta.commit();
        delta.add(2., 0., &c);
        assert_eq!(pulse(&mut delta), Value::Null);
    }
    #[test]
    fn a_captured_rate_spends_one_level_per_tick() {
        let mut aim = Aim::default();
        let c = controls(1., false);
        aim.add(50., 0., false, true, &c);
        let held = Map::from_iter([("lookX".to_string(), json!(-0.5))]);
        let share = |aim: &mut Aim| {
            let mut out = None;
            aim.sample(&held, &mut out);
            Value::Object(out.unwrap())
        };
        assert_eq!(share(&mut aim), json!({"lookX":0.5}));
        assert_eq!(share(&mut aim), json!({"lookX":0.5}), "repeats until a tick commits");
        aim.commit();
        aim.commit();
        assert!((aim.level[0] - 0.7).abs() < 1e-9);
        aim.add(1000., 1000., false, true, &c);
        assert_eq!(aim.level, [4., -4.]);
        // A finger turns faster than a mouse, and a free pointer has no backlog.
        let mut free = Aim::default();
        free.add(10., 10., true, false, &c);
        assert_eq!(free.level, [0.59, -0.59]);
        free.add(10., 0., true, false, &c);
        assert_eq!(free.level[0], 1.);
    }
}
