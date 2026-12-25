//! The controllers of this computer in the browser's standard layout, and their
//! motors.
//!
//! On Windows `gilrs` reads XInput, which knows Xbox controllers and those that
//! pass for one. It could read the other makes too, but then not XInput, and
//! an unplugged controller can panic there, which ends a game. So `hid` reads
//! PlayStation and Switch controllers beside it, by their own reports.
use crate::input::{Family, Pad, RumbleBatch};
use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod hid;
#[cfg(any(windows, test))]
mod reports;
#[cfg(any(windows, test))]
mod session;

pub struct Controllers {
    gilrs: Option<gilrs::Gilrs>,
    /// Rumble effects still playing, keyed by controller index with end time.
    /// gilrs stops an effect when its handle is dropped.
    effects: Vec<(usize, gilrs::ff::Effect, Instant)>,
    #[cfg(windows)]
    makes: Option<hid::Makes>,
}
impl Controllers {
    pub fn new() -> Self {
        Self {
            gilrs: gilrs::Gilrs::new().ok(),
            effects: vec![],
            #[cfg(windows)]
            makes: hid::Makes::new().map_err(|e| render::journal::say(&format!("controllers other than Xbox: {e}"))).ok(),
        }
    }
    /// Every connected controller.
    pub fn read(&mut self) -> Vec<Pad> {
        let mut list = vec![];
        if let Some(gilrs) = &mut self.gilrs {
            while gilrs.next_event().is_some() {}
            list.extend(gilrs.gamepads().filter(|(_, g)| g.is_connected()).map(|(id, g)| pad(usize::from(id), &g)));
        }
        #[cfg(windows)]
        if let Some(makes) = &self.makes {
            makes.read(&mut list);
        }
        list
    }
    /// Stop every motor.
    pub fn still(&mut self) {
        self.effects.clear();
        #[cfg(windows)]
        if let Some(makes) = &self.makes {
            makes.still();
        }
    }
    /// Stop every motor and let go of the controllers, at the end of the game.
    pub fn close(&mut self) {
        self.still();
        #[cfg(windows)]
        drop(self.makes.take());
    }
    /// Play rumble on the real controllers. Both motors run for the duration;
    /// a controller without force feedback was already counted as unsupported.
    /// Per-pad cancellations (on disconnect or zero-level stop) drop only that
    /// controller's active effect, and a new pulse replaces any prior effect on
    /// the same controller.
    pub fn rumble(&mut self, batch: RumbleBatch) {
        #[cfg(windows)]
        if let Some(makes) = &self.makes {
            makes.rumble(&batch);
        }
        let Self { gilrs: Some(pads), effects, .. } = self else { return };
        let now = Instant::now();
        if batch.stop {
            effects.clear();
        }
        effects.retain(|(_, _, end)| *end > now);
        if !batch.cancelled.is_empty() {
            effects.retain(|(index, _, _)| !batch.cancelled.contains(index));
        }
        for pulse in batch.pulses {
            effects.retain(|(index, _, _)| *index != pulse.index);
            if pulse.strong <= 0. && pulse.weak <= 0. {
                continue;
            }
            let Some(id) = pads
                .gamepads()
                .filter(|(_, g)| g.is_connected() && g.is_ff_supported())
                .map(|(id, _)| id)
                .find(|id| usize::from(*id) == pulse.index)
            else {
                continue;
            };
            let duration = Ticks::from_ms(pulse.ms);
            let motor = |kind| BaseEffect {
                kind,
                scheduling: Replay { after: Ticks::from_ms(0), play_for: duration, with_delay: Ticks::from_ms(0) },
                envelope: Default::default(),
            };
            let magnitude = |level: f64| (level.clamp(0., 1.) * u16::MAX as f64).round() as u16;
            let built = EffectBuilder::new()
                .add_effect(motor(BaseEffectType::Strong { magnitude: magnitude(pulse.strong) }))
                .add_effect(motor(BaseEffectType::Weak { magnitude: magnitude(pulse.weak) }))
                .gamepads(&[id])
                .repeat(Repeat::For(duration))
                .finish(pads);
            match built.and_then(|effect| effect.play().map(|_| effect)) {
                Ok(effect) => effects.push((pulse.index, effect, now + Duration::from_millis(pulse.ms as u64 + 50))),
                Err(e) => render::journal::say(&format!("rumble: {e}")),
            }
        }
    }
}
fn pad(index: usize, g: &gilrs::Gamepad) -> Pad {
    use gilrs::{Axis, Button};
    const BUTTONS: [Button; 16] = [
        Button::South, Button::East, Button::West, Button::North, Button::LeftTrigger, Button::RightTrigger, Button::LeftTrigger2, Button::RightTrigger2,
        Button::Select, Button::Start, Button::LeftThumb, Button::RightThumb, Button::DPadUp, Button::DPadDown, Button::DPadLeft, Button::DPadRight,
    ];
    let level = |b: Button| g.button_data(b).map_or(if g.is_pressed(b) { 1. } else { 0. }, |d| (d.value() as f64).max(if d.is_pressed() { 1. } else { 0. }));
    Pad {
        index,
        id: g.name().to_string(),
        buttons: BUTTONS.map(level).to_vec(),
        // Sticks read down and right as positive, as the page's do.
        axes: [g.value(Axis::LeftStickX) as f64, -g.value(Axis::LeftStickY) as f64, g.value(Axis::RightStickX) as f64, -g.value(Axis::RightStickY) as f64],
        rumble: g.is_ff_supported(),
        family: g.vendor_id().and_then(|vendor| Family::made(vendor, g.product_id().unwrap_or(0))),
    }
}
