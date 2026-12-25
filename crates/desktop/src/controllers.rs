//! The controllers of this computer in the browser's standard layout, and their
//! motors.
//!
//! On Windows `gilrs` reads XInput, which knows Xbox controllers and those that
//! pass for one. It could read the other makes too, but then not XInput, and
//! an unplugged controller can panic there, which ends a game. So the
//! `makes` module reads PlayStation and Switch controllers beside it.
use crate::input::{Family, Pad, RumbleBatch};
use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
use std::time::{Duration, Instant};

pub struct Controllers {
    gilrs: Option<gilrs::Gilrs>,
    /// Rumble effects still playing, keyed by controller index with end time.
    /// gilrs stops an effect when its handle is dropped.
    effects: Vec<(usize, gilrs::ff::Effect, Instant)>,
    #[cfg(windows)]
    makes: Option<makes::Makes>,
}
impl Controllers {
    pub fn new() -> Self {
        Self {
            gilrs: gilrs::Gilrs::new().ok(),
            effects: vec![],
            #[cfg(windows)]
            makes: makes::Makes::new().map_err(|e| render::journal::say(&format!("controllers other than Xbox: {e}"))).ok(),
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
        if let Some(makes) = &mut self.makes {
            makes.read(&mut list);
        }
        list
    }
    /// Stop every motor.
    pub fn still(&mut self) {
        self.effects.clear();
    }
    /// Play rumble on the real controllers. Both motors run for the duration;
    /// a controller without force feedback was already counted as unsupported.
    /// Per-pad cancellations (on disconnect or zero-level stop) drop only that
    /// controller's active effect, and a new pulse replaces any prior effect on
    /// the same controller.
    pub fn rumble(&mut self, batch: RumbleBatch) {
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

/// Controllers that Windows lists but XInput does not. Windows gives them out
/// as numbered buttons and axes, so the makes known here have a table each.
/// The numbers are those of the public SDL_GameControllerDB for Windows.
#[cfg(windows)]
mod makes {
    use super::Pad;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use windows::{
        Foundation::EventHandler,
        Gaming::Input::{GameControllerSwitchPosition as Hat, RawGameController},
        core::{HSTRING, Result},
    };

    /// XInput has the four places before these.
    const FIRST: usize = 4;
    const SONY: u16 = 0x054c;
    const NINTENDO: u16 = 0x057e;

    #[derive(Debug, PartialEq)]
    pub(super) struct Make {
        name: &'static str,
        /// A, B, X, Y by place, the shoulders, both triggers, the two menu
        /// buttons and the two sticks.
        buttons: [usize; 12],
        /// Left and right trigger, where they report how far they are pulled.
        triggers: Option<[usize; 2]>,
        sticks: [usize; 4],
    }
    const fn sony(name: &'static str) -> Make {
        Make { name, buttons: [1, 2, 0, 3, 4, 5, 6, 7, 8, 9, 10, 11], triggers: Some([3, 4]), sticks: [0, 1, 2, 5] }
    }
    static PS4: Make = sony("PlayStation 4 controller");
    static PS5: Make = sony("PlayStation 5 controller");
    static SWITCH: Make = Make { name: "Switch Pro controller", buttons: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], triggers: None, sticks: [0, 1, 2, 3] };

    pub(super) fn make(vendor: u16, product: u16) -> Option<&'static Make> {
        Some(match (vendor, product) {
            (SONY, 0x05c4 | 0x09cc | 0x0ba0) => &PS4,
            (SONY, 0x0ce6 | 0x0df2) => &PS5,
            (NINTENDO, 0x2009) => &SWITCH,
            _ => return None,
        })
    }
    /// A launcher that passes a controller on as an Xbox one names the real one
    /// here, as `0x054c/0x0ce6,…`. Read as well, it would count twice.
    pub(super) fn ignored(list: &str, vendor: u16, product: u16) -> bool {
        let number = |text: &str| u16::from_str_radix(text.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
        list.split(',').filter_map(|entry| entry.split_once('/')).any(|(v, p)| number(v) == Some(vendor) && number(p) == Some(product))
    }

    #[derive(Default)]
    pub(super) struct Reading {
        pub buttons: Vec<bool>,
        pub hats: Vec<Hat>,
        /// From zero to one, with the middle at a half.
        pub axes: Vec<f64>,
    }
    impl Make {
        /// Nothing is held before the first report, when every number is zero.
        pub(super) fn pad(&self, index: usize, reading: Option<&Reading>) -> Pad {
            let mut pad = Pad { index, id: self.name.into(), buttons: vec![0.; 16], ..Pad::default() };
            let Some(r) = reading else { return pad };
            for (to, from) in self.buttons.iter().enumerate() {
                pad.buttons[to] = f64::from(r.buttons.get(*from).copied().unwrap_or(false));
            }
            let axis = |i: usize| r.axes.get(i).copied().filter(|v| v.is_finite());
            for (at, from) in self.triggers.into_iter().flatten().enumerate() {
                pad.buttons[6 + at] = pad.buttons[6 + at].max(axis(from).unwrap_or(0.).clamp(0., 1.));
            }
            let hat = r.hats.first().copied().unwrap_or_default();
            for (to, directions) in [
                [Hat::Up, Hat::UpLeft, Hat::UpRight],
                [Hat::Down, Hat::DownLeft, Hat::DownRight],
                [Hat::Left, Hat::UpLeft, Hat::DownLeft],
                [Hat::Right, Hat::UpRight, Hat::DownRight],
            ]
            .iter()
            .enumerate()
            {
                pad.buttons[12 + to] = f64::from(directions.contains(&hat));
            }
            // Down and right are the larger numbers here too.
            pad.axes = self.sticks.map(|i| axis(i).map_or(0., |v| (v * 2. - 1.).clamp(-1., 1.)));
            pad
        }
    }

    struct Known {
        /// Stays the same when the controller returns to its port.
        id: HSTRING,
        make: &'static Make,
        /// Nothing while it is away.
        device: Option<RawGameController>,
        reading: Reading,
    }
    pub struct Makes {
        /// Windows has said that a controller came or went.
        changed: Arc<AtomicBool>,
        tokens: [i64; 2],
        ignore: String,
        known: Vec<Known>,
    }
    impl Makes {
        pub fn new() -> Result<Self> {
            let changed = Arc::new(AtomicBool::new(true));
            let handler = EventHandler::<RawGameController>::new({
                let changed = changed.clone();
                move |_, _| {
                    changed.store(true, Ordering::Release);
                    Ok(())
                }
            });
            let added = RawGameController::RawGameControllerAdded(&handler)?;
            // Dropped on an error below, it takes back the first one.
            let mut makes = Self { changed, tokens: [added, 0], ignore: std::env::var("SDL_GAMECONTROLLER_IGNORE_DEVICES").unwrap_or_default(), known: vec![] };
            makes.tokens[1] = RawGameController::RawGameControllerRemoved(&handler)?;
            Ok(makes)
        }
        /// Take the list of Windows. One that returns gets its old index.
        fn list(&mut self) -> Result<()> {
            let all = RawGameController::RawGameControllers()?;
            let mut present = vec![];
            for i in 0..all.Size()? {
                let Ok(device) = all.GetAt(i) else { continue };
                let (Ok(vendor), Ok(product), Ok(id)) = (device.HardwareVendorId(), device.HardwareProductId(), device.NonRoamableId()) else { continue };
                if let Some(make) = make(vendor, product).filter(|_| !ignored(&self.ignore, vendor, product)) {
                    present.push((id, make, device));
                }
            }
            for known in &mut self.known {
                known.device = None;
            }
            for (id, make, device) in present {
                let reading = Reading {
                    buttons: vec![false; device.ButtonCount().unwrap_or(0).max(0) as usize],
                    hats: vec![Hat::Center; device.SwitchCount().unwrap_or(0).max(0) as usize],
                    axes: vec![0.; device.AxisCount().unwrap_or(0).max(0) as usize],
                };
                match self.known.iter_mut().find(|k| k.id == id) {
                    Some(known) => (known.device, known.reading) = (Some(device), reading),
                    None => self.known.push(Known { id, make, device: Some(device), reading }),
                }
            }
            Ok(())
        }
        pub fn read(&mut self, list: &mut Vec<Pad>) {
            if self.changed.swap(false, Ordering::AcqRel) {
                // A controller that leaves meanwhile is announced again.
                let _ = self.list();
            }
            for (i, known) in self.known.iter_mut().enumerate() {
                let Some(device) = &known.device else { continue };
                let r = &mut known.reading;
                // The time of the report, or zero before the first one.
                let read = device.GetCurrentReading(&mut r.buttons, &mut r.hats, &mut r.axes).is_ok_and(|time| time > 0);
                list.push(known.make.pad(FIRST + i, read.then_some(r)));
            }
        }
    }
    impl Drop for Makes {
        fn drop(&mut self) {
            let _ = RawGameController::RemoveRawGameControllerAdded(self.tokens[0]);
            let _ = RawGameController::RemoveRawGameControllerRemoved(self.tokens[1]);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn makes_are_read_in_the_standard_layout() {
            let mut buttons = vec![false; 15];
            (buttons[0], buttons[7], buttons[9]) = (true, true, true);
            let ps5 = Reading { buttons, hats: vec![Hat::UpRight], axes: vec![0.5, 1., 0., 0.25, 0.6, 0.5] };
            let pad = make(SONY, 0x0ce6).unwrap().pad(4, Some(&ps5));
            // Square is X. The right trigger is a button and an axis.
            assert_eq!(pad.buttons, [0., 0., 1., 0., 0., 0., 0.25, 1., 0., 1., 0., 0., 1., 0., 0., 1.]);
            assert_eq!(pad.axes, [0., 1., -1., 0.]);
            assert_eq!((pad.index, pad.rumble), (4, false));

            let switch = Reading { buttons: vec![true, false, false, false, false, false, true], hats: vec![Hat::Left], axes: vec![0.5, 0., 0.75, 0.5] };
            let pad = make(NINTENDO, 0x2009).unwrap().pad(5, Some(&switch));
            assert_eq!(pad.buttons, [1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 1., 0.]);
            assert_eq!(pad.axes, [0., -1., 0.5, 0.]);

            // All zeros would be a stick in the corner.
            assert_eq!(PS4.pad(4, None).axes, [0.; 4]);
            // One that reports less than expected holds nothing.
            assert_eq!(PS4.pad(4, Some(&Reading::default())), PS4.pad(4, None));
            assert_eq!(make(0x045e, 0x028e), None, "XInput reads this one");
        }
        #[test]
        fn a_launcher_hides_what_it_passes_on() {
            let list = "0x045E/0x028E,0x054c/0x0ce6,,bad";
            assert!(ignored(list, SONY, 0x0ce6) && ignored(list, 0x045e, 0x028e));
            assert!(!ignored(list, SONY, 0x09cc) && !ignored("", SONY, 0x0ce6));
        }
        /// On this computer, whatever it has. The list of Windows comes later.
        #[test]
        fn windows_answers() {
            let mut makes = Makes::new().unwrap();
            for _ in 0..20 {
                makes.read(&mut vec![]);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            makes.list().unwrap();
        }
    }
}
