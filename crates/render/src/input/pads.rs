//! Controllers: buttons, sticks, local seats and rumble.
use super::family::{Family, Shown};
use super::{ActionQueue, Binding, Controls, Levels, Order, clamp, round, round3};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

/// The most seats that can share one screen.
pub const LOCAL_SEATS: usize = 4;

/// Remove a stick's dead zone and stretch what remains to the full range.
pub fn radial(x: f64, y: f64, deadzone: f64) -> (f64, f64) {
    if !x.is_finite() || !y.is_finite() || !deadzone.is_finite() || deadzone >= 1. {
        return (0., 0.);
    }
    let deadzone = deadzone.max(0.);
    let length = x.hypot(y);
    if !length.is_finite() || length <= deadzone {
        return (0., 0.);
    }
    let k = clamp((length - deadzone) / (1. - deadzone)) / length;
    (x * k, y * k)
}

/// A controller in the browser's standard layout: buttons from A to D-pad
/// right, then the left and right sticks with down and right positive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pad {
    /// The device's slot, like the browser's `Gamepad.index`.
    pub index: usize,
    pub id: String,
    /// How far each button is pressed. A digital press reads as one.
    pub buttons: Vec<f64>,
    pub axes: [f64; 4],
    /// Whether the player can drive a rumble motor on this device.
    pub rumble: bool,
    /// The make, if the player knows it better than the name says it.
    pub family: Option<Family>,
}
impl Pad {
    fn down(&self, button: usize, trigger: f64) -> bool {
        self.buttons.get(button).is_some_and(|v| *v > 0. && *v >= trigger)
    }
}

/// The key that a button sends to the interface.
fn menu_key(button: usize, menu: bool) -> Option<&'static str> {
    Some(match button {
        0 => "Accept",
        1 => "Back",
        // X lifts and drops a draggable item. The shoulders change tabs.
        2 => "Grab",
        4 => "TabPrevious",
        5 => "TabNext",
        9 if menu => "Accept",
        9 => "Back",
        12 => "DPadUp",
        13 => "DPadDown",
        14 => "DPadLeft",
        15 => "DPadRight",
        _ => return None,
    })
}

/// Each controller must pass through neutral after attachment, a focus
/// change, or leaving a modal UI.
#[derive(Default)]
struct PadAdapter {
    id: Option<String>,
    pressed: Vec<bool>,
    blocked: HashSet<usize>,
    neutral: [bool; 2],
    mapped: Vec<(usize, Binding)>,
    menu: Option<bool>,
    /// Prefixes this controller's entries in the shared queue.
    source: String,
    /// Renames every action and stick to the local seat the controller owns.
    suffix: String,
    used: bool,
    /// The last poll found a new press or a stick away from its centre.
    moved: bool,
}
impl PadAdapter {
    fn reset(&mut self) {
        let (source, suffix) = (std::mem::take(&mut self.source), std::mem::take(&mut self.suffix));
        *self = Self { source, suffix, used: self.used, ..Self::default() };
    }
    fn detach(&mut self, queue: &mut ActionQueue, order: Order) {
        let mut mapped = std::mem::take(&mut self.mapped);
        if order == Order::Index {
            mapped.sort_by_key(|(button, _)| *button);
        }
        for (button, binding) in mapped {
            queue.set(&format!("{}{button}", self.source), &binding, false);
        }
        self.reset();
    }
    /// Raises analog levels. Menu keys go to `routes` as interface events.
    fn poll(&mut self, pad: &Pad, controls: &Controls, menu: bool, order: Order, queue: &mut ActionQueue, levels: &mut Levels, routes: &mut Vec<&'static str>) {
        self.moved = false;
        let device = format!("{}-{}", pad.index, pad.id);
        if self.id.as_ref() != Some(&device) || self.menu != Some(menu) {
            self.detach(queue, order);
            self.id = Some(device);
            self.menu = Some(menu);
            self.blocked = (0..pad.buttons.len()).filter(|i| pad.down(*i, controls.trigger)).collect();
        }
        if self.pressed.len() < pad.buttons.len() {
            self.pressed.resize(pad.buttons.len(), false);
        }
        for i in 0..self.pressed.len() {
            let down = pad.down(i, controls.trigger);
            if !down {
                self.blocked.remove(&i);
            }
            if self.blocked.contains(&i) || down == self.pressed[i] {
                continue;
            }
            self.pressed[i] = down;
            self.used |= down;
            self.moved |= down;
            let action = controls.bindings.iter().find(|b| b.button == Some(i as u32)).filter(|_| !menu);
            if let Some(action) = action {
                let action = action.seated(&self.suffix);
                queue.set(&format!("{}{i}", self.source), &action, down);
                self.mapped.retain(|(button, _)| *button != i);
                if down {
                    self.mapped.push((i, action));
                }
            } else if let Some(key) = menu_key(i, menu).filter(|_| down && (menu || i == 9)) {
                routes.push(key);
            }
        }
        if menu {
            return;
        }
        for (stick, name, on, deadzone, invert) in [
            (0, "move", controls.movement, controls.move_deadzone, false),
            (1, "look", controls.look, controls.look_deadzone, controls.invert_y),
        ] {
            if !on {
                continue;
            }
            let (x, y) = radial(pad.axes[stick * 2], pad.axes[stick * 2 + 1], deadzone);
            let resting = x == 0. && y == 0.;
            self.neutral[stick] |= resting;
            if resting || !self.neutral[stick] {
                continue;
            }
            self.used = true;
            self.moved = true;
            levels.raise(&format!("{name}X{}", self.suffix), x);
            levels.raise(&format!("{name}Y{}", self.suffix), if invert { y } else { -y });
        }
    }
}

/// A motor level in `[0, 1]`. Anything that is not a number is still.
fn motor(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}
/// How long a request in 60 Hz ticks lasts, up to five seconds.
fn duration_ms(ticks: f64) -> u32 {
    let ticks = if ticks.is_nan() { 1. } else { ticks.clamp(1., 300.) };
    round(ticks * 1000. / 60.) as u32
}
/// One rumble effect for one controller, which the player hands to the device.
#[derive(Clone, Debug, PartialEq)]
pub struct Pulse {
    pub index: usize,
    pub strong: f64,
    pub weak: f64,
    pub ms: u32,
}
impl Pulse {
    pub fn new(index: usize, strong: f64, weak: f64, ticks: f64) -> Self {
        Self { index, strong: motor(strong), weak: motor(weak), ms: duration_ms(ticks) }
    }
}
/// Rumble the player has yet to carry out: a global stop, controllers to
/// cancel (unplugged, or asked for zero), then new effects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RumbleBatch {
    pub pulses: Vec<Pulse>,
    pub cancelled: Vec<usize>,
    pub stop: bool,
}
/// An effect that is still running, followed for diagnostics.
#[derive(Clone, Debug, PartialEq)]
struct ActiveRumble {
    pulse: Pulse,
    elapsed_ms: f64,
    decay_ms: u32,
}
impl ActiveRumble {
    fn new(pulse: Pulse) -> Self {
        let decay_ms = if pulse.ms >= 80 { (pulse.ms / 4).min(60) } else { 0 };
        Self { pulse, elapsed_ms: 0., decay_ms }
    }
    fn remaining_ms(&self) -> f64 {
        (self.pulse.ms as f64 - self.elapsed_ms).max(0.)
    }
    /// The motor levels now, fading over the last moments of the effect.
    fn levels(&self) -> (f64, f64) {
        let remaining = self.remaining_ms();
        let fade = if remaining < self.decay_ms as f64 { remaining / self.decay_ms as f64 } else { 1. };
        (round3(self.pulse.strong * fade), round3(self.pulse.weak * fade))
    }
}

struct Slot {
    index: usize,
    name: String,
    seat: Option<usize>,
    armed: bool,
    adapter: PadAdapter,
    rumble: bool,
    family: Family,
}
/// Every connected controller, keyed by its index. With one local seat all
/// of them drive the same actions, so plugging in a second pad or swapping
/// pads needs no menu. With several seats a controller claims one on its
/// first press and keeps it. A seat stays reserved for its controller across
/// an unplug, and only a different controller pressing with no free seat
/// takes it. Controllers with the same name cannot be told apart, so the first
/// to return gets the seat that was left first.
pub struct PadHub {
    order: Order,
    slots: Vec<Slot>,
    /// The controllers somebody plays with. With one seat that is the one that
    /// gave the last input, unless a key or the pointer did.
    in_use: Vec<usize>,
    shown: Shown,
    /// Seats kept for controllers that left, the longest wait first.
    reserved: Vec<(usize, String)>,
    suffixes: Vec<String>,
    changes: VecDeque<Value>,
    played: u32,
    unsupported: u32,
    active: BTreeMap<usize, ActiveRumble>,
    cancelled_count: u32,
    stop_count: u32,
    batch: RumbleBatch,
}
impl PadHub {
    pub fn new(order: Order) -> Self {
        Self {
            order,
            slots: vec![],
            in_use: vec![],
            shown: Shown::default(),
            reserved: vec![],
            suffixes: vec![String::new()],
            changes: VecDeque::new(),
            played: 0,
            unsupported: 0,
            active: BTreeMap::new(),
            cancelled_count: 0,
            stop_count: 0,
            batch: RumbleBatch::default(),
        }
    }
    /// One suffix per local seat. Seat 0 is the keyboard's and uses plain names.
    pub fn configure(&mut self, suffixes: &Value, queue: &mut ActionQueue) {
        let name = |s: &Value| s.as_str().map_or_else(|| s.to_string(), String::from);
        let mut list: Vec<String> = suffixes.as_array().into_iter().flatten().take(LOCAL_SEATS).map(name).collect();
        if list.is_empty() {
            list.push(String::new());
        }
        if list == self.suffixes {
            return;
        }
        for slot in &mut self.slots {
            slot.adapter.detach(queue, self.order);
        }
        // An effect was meant for a seat that may now be someone else's.
        self.stop();
        self.suffixes = list;
        self.in_use.clear();
        self.shown.seats(self.suffixes.len());
        self.reserved.clear();
        let seat = (self.seats() == 1).then_some(0);
        for at in 0..self.slots.len() {
            self.seat(at, seat);
        }
    }
    pub fn seats(&self) -> usize {
        self.suffixes.len()
    }
    /// The seats somebody plays at: the keyboard's, and each that a controller has joined.
    pub fn taken_seats(&self) -> Vec<usize> {
        (0..self.seats()).filter(|seat| *seat == 0 || self.taken(*seat)).collect()
    }
    pub fn connected(&self) -> bool {
        !self.slots.is_empty()
    }
    /// Forget transient button state. Seats and reservations survive a pause.
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            slot.adapter.reset();
        }
    }
    fn note(&mut self, kind: &str, at: usize) {
        if self.changes.len() >= 32 {
            self.changes.pop_front();
        }
        let slot = &self.slots[at];
        self.changes.push_back(json!({"kind":kind,"index":slot.index,"id":slot.name,"seat":slot.seat}));
    }
    fn seat(&mut self, at: usize, seat: Option<usize>) {
        let slot = &mut self.slots[at];
        slot.seat = seat;
        slot.adapter.suffix = seat.map_or_else(String::new, |s| self.suffixes[s].clone());
        slot.adapter.reset();
    }
    fn taken(&self, seat: usize) -> bool {
        self.slots.iter().any(|s| s.seat == Some(seat))
    }
    /// Add a controller, in the player's order. The first one keeps the
    /// historical source names.
    fn connect(&mut self, pad: &Pad) -> usize {
        let source = if pad.index == 0 { "pad".into() } else { format!("pad{}.", pad.index) };
        let at = match self.order {
            Order::Arrival => self.slots.len(),
            Order::Index => self.slots.partition_point(|s| s.index < pad.index),
        };
        let adapter = PadAdapter { source, ..PadAdapter::default() };
        self.slots.insert(at, Slot { index: pad.index, name: pad.id.clone(), seat: None, armed: false, adapter, rumble: pad.rumble, family: pad.family() });
        self.shown.arrives(pad.index, pad.family());
        self.note("connect", at);
        if self.seats() == 1 {
            self.seat(at, Some(0));
        } else if let Some(i) = self.reserved.iter().position(|(seat, name)| *name == pad.id && !self.taken(*seat)) {
            // A returning controller resumes its own seat without a press.
            let (seat, _) = self.reserved.remove(i);
            self.seat(at, Some(seat));
            self.uses(pad.index);
            self.note("rejoin", at);
        }
        at
    }
    /// Controllers fill the seats beside the keyboard first, then share seat 0.
    fn claim(&mut self, at: usize) {
        let owner = |seat: usize| self.reserved.iter().find(|(s, _)| *s == seat).map(|(_, name)| name);
        let open: Vec<usize> = (1..self.seats()).chain([0]).filter(|seat| !self.taken(*seat)).collect();
        let seat = open
            .iter()
            .find(|seat| owner(**seat) == Some(&self.slots[at].name))
            .or_else(|| open.iter().find(|seat| owner(**seat).is_none()))
            .or(open.first())
            .copied();
        if let Some(seat) = seat {
            self.reserved.retain(|(s, _)| *s != seat);
            self.seat(at, Some(seat));
            self.uses(self.slots[at].index);
            self.note("join", at);
        }
    }
    /// A key or the pointer is in use now.
    pub(super) fn set_aside(&mut self) {
        if self.seats() == 1 {
            self.in_use.clear();
        }
    }
    fn uses(&mut self, index: usize) {
        self.set_aside();
        if !self.in_use.contains(&index) {
            self.in_use.push(index);
        }
        if let Some(slot) = self.slots.iter().find(|s| s.index == index) {
            self.shown.uses(index, slot.family, slot.seat);
        }
    }
    /// Release what a controller held and keep its seat for it. The rumble of
    /// other controllers goes on. Returns whether somebody played with it, so
    /// that the player pauses the game.
    pub fn drop_pad(&mut self, index: usize, queue: &mut ActionQueue) -> bool {
        let used = self.in_use.iter().position(|i| *i == index).map(|at| self.in_use.remove(at)).is_some();
        let next = self.slots.iter().find(|s| s.index != index).map(|s| (s.index, s.family));
        self.shown.leaves(index, next);
        // Without the focus no controller has a slot.
        let Some(at) = self.slots.iter().position(|s| s.index == index) else { return used };
        self.note("disconnect", at);
        let mut slot = self.slots.remove(at);
        slot.adapter.detach(queue, self.order);
        let waiting = self.batch.pulses.len();
        self.batch.pulses.retain(|p| p.index != index);
        if self.active.remove(&index).is_some() || self.batch.pulses.len() < waiting {
            self.cancelled_count += 1;
        }
        self.cancel(index);
        if let (Some(seat), true) = (slot.seat, self.seats() > 1) {
            match self.reserved.iter_mut().find(|(s, _)| *s == seat) {
                Some((_, name)) => *name = slot.name,
                None => self.reserved.push((seat, slot.name)),
            }
        }
        used
    }
    /// Read every controller. Sticks raise the analog levels and menu keys go
    /// to `routes`. One that is missing from the list has gone away.
    pub fn poll(&mut self, list: &[Pad], controls: &Controls, menu: bool, queue: &mut ActionQueue, levels: &mut Levels, routes: &mut Vec<&'static str>) {
        let mut present = HashSet::new();
        for pad in list {
            if !present.insert(pad.index) {
                continue;
            }
            if self.slots.iter().any(|s| s.index == pad.index && s.name != pad.id) {
                self.drop_pad(pad.index, queue);
            }
            let at = self.slots.iter().position(|s| s.index == pad.index).unwrap_or_else(|| self.connect(pad));
            self.slots[at].rumble = pad.rumble;
            if self.slots[at].seat.is_none() {
                // Wait for a release, so a button held while plugging in cannot join.
                if !(0..pad.buttons.len()).any(|i| pad.down(i, controls.trigger)) {
                    self.slots[at].armed = true;
                } else if std::mem::take(&mut self.slots[at].armed) {
                    self.claim(at);
                }
            }
            let slot = &mut self.slots[at];
            if slot.seat.is_some() {
                slot.adapter.poll(pad, controls, menu, self.order, queue, levels, routes);
                if slot.adapter.moved {
                    self.uses(pad.index);
                }
            }
        }
        let gone: Vec<usize> = self.slots.iter().map(|s| s.index).filter(|i| !present.contains(i)).collect();
        let kept = (self.in_use.clone(), self.shown.clone());
        for index in gone {
            self.drop_pad(index, queue);
        }
        // Without the focus the list is empty, though no controller has left.
        // For one that has left the player calls `drop_pad`.
        (self.in_use, self.shown) = kept;
    }
    fn cancel(&mut self, index: usize) {
        if !self.batch.cancelled.contains(&index) {
            self.batch.cancelled.push(index);
        }
    }
    /// Reach the controllers of one seat, or all of them. A controller that
    /// was never touched stays still when every pad shares the single seat.
    pub fn rumble(&mut self, seat: Option<usize>, strong: f64, weak: f64, ticks: f64) -> u32 {
        let single = self.seats() == 1;
        let targets: Vec<(usize, bool)> = self
            .slots
            .iter()
            .filter(|s| s.seat.is_some() && (seat.is_none() || s.seat == seat) && (!single || s.adapter.used))
            .map(|s| (s.index, s.rumble))
            .collect();
        let mut reached = 0;
        for (index, rumble) in targets {
            if !rumble {
                self.unsupported += 1;
                continue;
            }
            let pulse = Pulse::new(index, strong, weak, ticks);
            if pulse.strong == 0. && pulse.weak == 0. {
                if self.active.remove(&index).is_some() {
                    self.cancelled_count += 1;
                }
                self.cancel(index);
            } else {
                self.active.insert(index, ActiveRumble::new(pulse.clone()));
                self.batch.cancelled.retain(|i| *i != index);
            }
            self.batch.pulses.push(pulse);
            reached += 1;
            self.played += 1;
        }
        reached
    }
    /// A device refused an effect that `rumble` had counted as played.
    pub fn refused(&mut self) {
        self.played -= 1;
        self.unsupported += 1;
    }
    pub fn stop(&mut self) {
        self.active.clear();
        self.batch = RumbleBatch { stop: true, ..RumbleBatch::default() };
        self.stop_count += 1;
    }
    pub fn take_rumble(&mut self) -> RumbleBatch {
        std::mem::take(&mut self.batch)
    }
    /// Advance running effects and retire the ones that ended.
    pub fn advance_rumble(&mut self, dt_ms: f64) {
        if dt_ms.is_finite() && dt_ms > 0. {
            self.active.retain(|_, a| {
                a.elapsed_ms += dt_ms;
                a.remaining_ms() > 0.
            });
        }
    }
    /// The controller used last and the names of its buttons, or null. The
    /// interface reads it as `u.game.controller`.
    pub fn controller(&self) -> Value {
        self.shown.describe(&self.in_use)
    }
    pub fn inspect(&self) -> Value {
        json!({
            "seats": self.seats(),
            "played": self.played,
            "unsupported": self.unsupported,
            "changes": self.changes,
            "reserved": self.reserved.iter().map(|(seat, name)| (seat.to_string(), json!(name))).collect::<Map<String, Value>>(),
            "pads": self.slots.iter().map(|s| json!({"index":s.index,"id":s.name,"seat":s.seat,"used":s.adapter.used,"rumble":s.rumble,"family":s.family.name()})).collect::<Vec<_>>(),
        })
    }
    /// Running effects and how often rumble was cut short.
    pub fn inspect_rumble(&self) -> Value {
        let active: Vec<Value> = self
            .active
            .iter()
            .map(|(index, a)| {
                let (strong, weak) = a.levels();
                json!({"index":index,"strong":strong,"weak":weak,"durationMs":a.pulse.ms,"remainingMs":round3(a.remaining_ms())})
            })
            .collect();
        json!({"active":active,"cancelled":self.cancelled_count,"stops":self.stop_count})
    }
}
