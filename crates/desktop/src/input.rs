//! Device state belongs to the host. The simulation receives only normalized
//! action names and levels, exactly as from `web/input.mjs`: an edge is
//! retired when a frame advances at least one tick.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

pub fn clamp(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}
/// `Math.round` in the page: halves go toward positive infinity.
pub fn round3(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.;
    }
    let r = (v * 1000. + 0.5).floor() / 1000.;
    if r == 0. { 0. } else { r }
}

/// One signed half of an axis or one action, as `Game::bindings` resolves it.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub id: String,
    pub reference: String,
    pub sign: f64,
    pub action: bool,
    pub keys: Vec<String>,
    pub button: Option<u32>,
    pub mouse: Option<u32>,
}
impl Binding {
    pub fn list(mapping: &Value) -> Vec<Binding> {
        mapping["bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some(Binding {
                    id: b["id"].as_str()?.into(),
                    reference: b["ref"].as_str().unwrap_or_default().into(),
                    sign: b["sign"].as_f64().unwrap_or(1.),
                    action: b["action"] == true,
                    keys: b["keys"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|k| k.as_str().map(String::from))
                        .collect(),
                    button: b["button"].as_u64().map(|v| v as u32),
                    mouse: b["mouse"].as_u64().map(|v| v as u32),
                })
            })
            .collect()
    }
}

#[derive(Default)]
struct Edge {
    value: f64,
    confirmed: f64,
    levels: VecDeque<f64>,
}
/// Analog devices are sampled continuously. Key, pointer and button
/// transitions use a queue so a short tap and its release never cancel.
#[derive(Default)]
pub struct ActionQueue {
    sources: Vec<(String, Binding)>,
    edges: Vec<(String, Edge)>,
    sent: Vec<(String, f64)>,
    pub dropped: u32,
}
impl ActionQueue {
    pub fn clear(&mut self) {
        self.sources.clear();
        self.edges.clear();
        self.sent.clear();
    }
    pub fn source(&self, source: &str) -> Option<&Binding> {
        self.sources.iter().find(|(s, _)| s == source).map(|(_, b)| b)
    }
    /// Returns the summed level of the binding's id when the source changed.
    pub fn set(&mut self, source: &str, binding: &Binding, down: bool) -> Option<f64> {
        let at = self.sources.iter().position(|(s, _)| s == source);
        if down == at.is_some() {
            return None;
        }
        match at {
            Some(i) => {
                self.sources.remove(i);
            }
            None => self.sources.push((source.into(), binding.clone())),
        }
        let value = clamp(
            self.sources
                .iter()
                .filter(|(_, b)| b.id == binding.id)
                .map(|(_, b)| if b.sign.is_finite() { b.sign } else { 0. })
                .sum(),
        );
        let at = match self.edges.iter().position(|(id, _)| *id == binding.id) {
            Some(i) => i,
            None => {
                self.edges.push((binding.id.clone(), Edge::default()));
                self.edges.len() - 1
            }
        };
        let q = &mut self.edges[at].1;
        if q.value == value {
            return Some(value);
        }
        q.value = value;
        // Axis reversals should respond immediately without a forced neutral tick.
        let n = q.levels.len();
        let prior = if n >= 2 { q.levels[n - 2] } else { q.confirmed };
        if !binding.action && value * prior < 0. && q.levels.back() == Some(&0.) {
            q.levels.pop_back();
        }
        if q.levels.len() >= 24 {
            q.levels.drain(1..3);
            self.dropped += 2;
        }
        q.levels.push_back(value);
        Some(value)
    }
    pub fn sample(&mut self, analog: BTreeMap<String, f64>) -> Map<String, Value> {
        let mut levels = analog;
        self.sent.clear();
        for (id, q) in &self.edges {
            let v = q.levels.front().copied().unwrap_or(q.value);
            if !q.levels.is_empty() {
                self.sent.push((id.clone(), v));
            }
            let level = levels.entry(id.clone()).or_insert(0.);
            *level = clamp(*level + v);
        }
        levels
            .into_iter()
            .map(|(k, v)| (k, round3(clamp(v))))
            .filter(|(_, v)| *v != 0.)
            .map(|(k, v)| (k, json!(v)))
            .collect()
    }
    pub fn commit(&mut self) {
        for (id, v) in std::mem::take(&mut self.sent) {
            if let Some((_, q)) = self.edges.iter_mut().find(|(e, _)| *e == id) {
                q.confirmed = v;
                if q.levels.front() == Some(&v) {
                    q.levels.pop_front();
                }
            }
        }
    }
}

pub fn radial(x: f64, y: f64, deadzone: f64) -> (f64, f64) {
    if !x.is_finite() || !y.is_finite() || !deadzone.is_finite() || deadzone >= 1. {
        return (0., 0.);
    }
    let dz = deadzone.max(0.);
    let length = x.hypot(y);
    if !length.is_finite() || length <= dz {
        return (0., 0.);
    }
    let k = clamp((length - dz) / (1. - dz)) / length;
    (x * k, y * k)
}

/// A controller in the page's standard layout: sixteen buttons from A to
/// D-pad right, then the left and right sticks with down and right positive.
#[derive(Clone, Default, PartialEq)]
pub struct Pad {
    /// The device's slot, like the browser's `Gamepad.index`.
    pub index: usize,
    pub id: String,
    pub buttons: [f64; 16],
    pub axes: [f64; 4],
    /// Whether the device has a rumble motor the player can drive.
    pub rumble: bool,
}

/// Each controller must pass through neutral after attachment, a focus
/// change, or leaving a modal UI.
pub struct PadAdapter {
    pub id: Option<String>,
    pressed: [bool; 16],
    blocked: HashSet<usize>,
    neutral: [bool; 2],
    mapped: BTreeMap<usize, Binding>,
    menu: Option<bool>,
    /// Prefixes this controller's entries in the shared queue.
    source: String,
    /// Renames every action and stick to the local seat the controller owns.
    pub suffix: String,
    pub used: bool,
}
impl Default for PadAdapter {
    fn default() -> Self {
        Self::new("pad", "")
    }
}
impl PadAdapter {
    pub fn new(source: &str, suffix: &str) -> Self {
        Self {
            id: None,
            pressed: [false; 16],
            blocked: HashSet::new(),
            neutral: [false; 2],
            mapped: BTreeMap::new(),
            menu: None,
            source: source.into(),
            suffix: suffix.into(),
            used: false,
        }
    }
    pub fn reset(&mut self) {
        let (source, suffix, used) = (std::mem::take(&mut self.source), std::mem::take(&mut self.suffix), self.used);
        *self = Self::new(&source, &suffix);
        self.used = used;
    }
    pub fn detach(&mut self, queue: &mut ActionQueue) {
        for (index, binding) in std::mem::take(&mut self.mapped) {
            queue.set(&format!("{}{index}", self.source), &binding, false);
        }
        self.reset();
    }
    /// Returns analog levels. Menu keys go to `route` as UI events.
    pub fn poll(
        &mut self,
        pad: Option<&Pad>,
        controls: &Value,
        bindings: &[Binding],
        menu: bool,
        queue: &mut ActionQueue,
        mut route: impl FnMut(&'static str),
    ) -> BTreeMap<String, f64> {
        let mut analog = BTreeMap::new();
        let trigger = controls["trigger"]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or(0.5)
            .clamp(0., 1.);
        let device = pad.map(|p| format!("{}-{}", p.index, p.id));
        if self.id != device || self.menu != Some(menu) {
            self.detach(queue);
            let Some(pad) = pad else { return analog };
            self.id = device;
            self.menu = Some(menu);
            for (i, value) in pad.buttons.iter().enumerate() {
                if *value >= trigger && *value > 0. {
                    self.blocked.insert(i);
                }
            }
        }
        let Some(pad) = pad else { return analog };
        for i in 0..16 {
            let down = pad.buttons[i] > 0. && pad.buttons[i] >= trigger;
            if !down {
                self.blocked.remove(&i);
            }
            if self.blocked.contains(&i) || down == self.pressed[i] {
                continue;
            }
            self.pressed[i] = down;
            if down {
                self.used = true;
            }
            let action = bindings.iter().find(|b| b.button == Some(i as u32)).map(|b| {
                if self.suffix.is_empty() {
                    return b.clone();
                }
                let id = format!("{}{}", b.id, self.suffix);
                Binding { reference: format!("{id}{}", if b.sign < 0. { '-' } else { '+' }), id, ..b.clone() }
            });
            let key = match i {
                0 => Some("Accept"),
                1 => Some("Back"),
                // X lifts and drops a draggable item. The shoulders change tabs.
                2 => Some("Grab"),
                4 => Some("TabPrevious"),
                5 => Some("TabNext"),
                9 => Some(if menu { "Accept" } else { "Back" }),
                12 => Some("DPadUp"),
                13 => Some("DPadDown"),
                14 => Some("DPadLeft"),
                15 => Some("DPadRight"),
                _ => None,
            };
            match (action, key) {
                (Some(action), _) if !menu => {
                    queue.set(&format!("{}{i}", self.source), &action, down);
                    if down {
                        self.mapped.insert(i, action);
                    } else {
                        self.mapped.remove(&i);
                    }
                }
                (_, Some(key)) if down && (menu || i == 9) => route(key),
                _ => {}
            }
        }
        if !menu {
            for (offset, base) in [(0, "move"), (2, "look")] {
                if controls[base].is_null()
                    || controls[base] == false
                    || controls[base] == 0
                    || controls[base] == ""
                {
                    continue;
                }
                let deadzone = controls[format!("{base}Deadzone")]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.17);
                let (x, y) = radial(pad.axes[offset], pad.axes[offset + 1], deadzone);
                if x == 0. && y == 0. {
                    self.neutral[offset / 2] = true;
                }
                if !self.neutral[offset / 2] {
                    continue;
                }
                if x != 0. || y != 0. {
                    self.used = true;
                }
                let invert = base == "look" && controls["invertY"] == true;
                analog.insert(format!("{base}X{}", self.suffix), x);
                analog.insert(format!("{base}Y{}", self.suffix), if invert { y } else { -y });
            }
        }
        analog
    }
}

/// Clamp a motor magnitude into `[0, 1]`, treating non-finite inputs as 0.
pub fn clamp_motor(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0., 1.) } else { 0. }
}

/// Convert 60 Hz rumble ticks into milliseconds in `[17, 5000]`, matching
/// `web/input.mjs` (`Math.round(Math.min(300, Math.max(1, Number(ticks)||1)) * 1000 / 60)`).
pub fn rumble_duration_ms(ticks: f64) -> u32 {
    let clamped = if ticks.is_finite() {
        ticks.clamp(1., 300.)
    } else if ticks.is_infinite() && ticks.is_sign_positive() {
        300.
    } else {
        1.
    };
    ((clamped * 1000. / 60.) + 0.5).floor() as u32
}

/// Platform force-feedback capability and diagnostics reported in `inspect`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RumbleCapability {
    pub platform: &'static str,
    pub backend: &'static str,
    pub driver_supported: bool,
    pub game_controller_present: bool,
    pub core_haptics_present: bool,
    pub reason: Option<&'static str>,
}
impl RumbleCapability {
    pub fn detect() -> Self {
        #[cfg(target_os = "macos")]
        {
            let game_controller_present = objc2::runtime::AnyClass::get("GCController").is_some()
                || std::path::Path::new("/System/Library/Frameworks/GameController.framework").exists();
            let core_haptics_present = objc2::runtime::AnyClass::get("CHHapticEngine").is_some()
                || std::path::Path::new("/System/Library/Frameworks/CoreHaptics.framework").exists();
            Self {
                platform: "macos",
                backend: "gilrs-iokit",
                driver_supported: false,
                game_controller_present,
                core_haptics_present,
                reason: Some(
                    "gilrs on macOS does not expose GameController/CoreHaptics force feedback; hardware cues count as unsupported",
                ),
            }
        }
        #[cfg(target_os = "windows")]
        {
            Self {
                platform: "windows",
                backend: "gilrs-xinput",
                driver_supported: true,
                game_controller_present: false,
                core_haptics_present: false,
                reason: None,
            }
        }
        #[cfg(target_os = "linux")]
        {
            Self {
                platform: "linux",
                backend: "gilrs-evdev",
                driver_supported: true,
                game_controller_present: false,
                core_haptics_present: false,
                reason: None,
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            Self {
                platform: std::env::consts::OS,
                backend: "none",
                driver_supported: false,
                game_controller_present: false,
                core_haptics_present: false,
                reason: Some("force feedback is unavailable on this platform"),
            }
        }
    }
    pub fn to_json(&self) -> Value {
        json!({
            "platform": self.platform,
            "backend": self.backend,
            "driverSupported": self.driver_supported,
            "gameControllerPresent": self.game_controller_present,
            "coreHapticsPresent": self.core_haptics_present,
            "reason": self.reason,
        })
    }
}

/// Active rumble state tracked per controller, including smooth end-of-pulse
/// decay so diagnostics and cancellation stay accurate across frames.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveRumble {
    pub index: usize,
    pub strong: f64,
    pub weak: f64,
    pub duration_ms: u32,
    pub elapsed_ms: f64,
    pub decay_ms: u32,
}
impl ActiveRumble {
    pub fn new(index: usize, strong: f64, weak: f64, duration_ms: u32) -> Self {
        let decay_ms = if duration_ms >= 80 { (duration_ms / 4).min(60) } else { 0 };
        Self {
            index,
            strong: clamp_motor(strong),
            weak: clamp_motor(weak),
            duration_ms,
            elapsed_ms: 0.,
            decay_ms,
        }
    }
    pub fn remaining_ms(&self) -> f64 {
        (self.duration_ms as f64 - self.elapsed_ms).max(0.)
    }
    pub fn is_finished(&self) -> bool {
        self.elapsed_ms >= self.duration_ms as f64
    }
    /// Current effective `(strong, weak)` output after applying tail decay.
    pub fn effective_levels(&self) -> (f64, f64) {
        if self.is_finished() {
            return (0., 0.);
        }
        let factor = if self.decay_ms > 0 {
            let rem = self.remaining_ms();
            if rem < self.decay_ms as f64 {
                (rem / self.decay_ms as f64).clamp(0., 1.)
            } else {
                1.
            }
        } else {
            1.
        };
        (round3(self.strong * factor), round3(self.weak * factor))
    }
}

/// One rumble request for one controller, which the window host plays.
#[derive(Clone, Debug, PartialEq)]
pub struct Pulse {
    pub index: usize,
    pub strong: f64,
    pub weak: f64,
    pub ms: u32,
}
/// Drained host rumble work for one frame: global stop, per-pad cancellations
/// (disconnect or zero-level stop), and newly scheduled pulses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RumbleBatch {
    pub pulses: Vec<Pulse>,
    pub cancelled: Vec<usize>,
    pub stop: bool,
}
pub const LOCAL_SEATS: usize = 4;
struct Slot {
    index: usize,
    name: String,
    seat: Option<usize>,
    armed: bool,
    adapter: PadAdapter,
    rumble: bool,
}
/// Every connected controller, keyed by its index. With one local seat all
/// of them drive the same actions, so plugging in a second pad or swapping
/// pads needs no menu. With several seats a controller claims one on its
/// first press and keeps it. A seat stays reserved for its controller across
/// an unplug, and only a different controller pressing with no free seat
/// takes it.
pub struct PadHub {
    slots: BTreeMap<usize, Slot>,
    reserved: BTreeMap<usize, String>,
    suffixes: Vec<String>,
    changes: VecDeque<Value>,
    played: u32,
    unsupported: u32,
    active_rumble: BTreeMap<usize, ActiveRumble>,
    cancelled_count: u32,
    stop_count: u32,
    capability: RumbleCapability,
    /// Rumble the host has yet to play, disconnected pads to cancel, and whether to stop all.
    pub pulses: Vec<Pulse>,
    pub cancelled: Vec<usize>,
    pub stopped: bool,
}
impl Default for PadHub {
    fn default() -> Self {
        Self {
            slots: BTreeMap::new(),
            reserved: BTreeMap::new(),
            suffixes: vec![String::new()],
            changes: VecDeque::new(),
            played: 0,
            unsupported: 0,
            active_rumble: BTreeMap::new(),
            cancelled_count: 0,
            stop_count: 0,
            capability: RumbleCapability::detect(),
            pulses: vec![],
            cancelled: vec![],
            stopped: false,
        }
    }
}
impl PadHub {
    /// One suffix per local seat. Seat 0 is the keyboard's and uses plain names.
    pub fn configure(&mut self, suffixes: &Value, queue: &mut ActionQueue) {
        let mut list: Vec<String> = suffixes.as_array().into_iter().flatten().take(LOCAL_SEATS).map(|s| s.as_str().map_or_else(|| s.to_string(), String::from)).collect();
        if list.is_empty() {
            list.push(String::new());
        }
        if list == self.suffixes {
            return;
        }
        self.detach(queue);
        self.stop();
        self.suffixes = list;
        self.reserved.clear();
        let single = self.suffixes.len() == 1;
        for slot in self.slots.values_mut() {
            Self::seat(&self.suffixes, slot, single.then_some(0));
        }
    }
    pub fn seats(&self) -> usize {
        self.suffixes.len()
    }
    pub fn connected(&self) -> bool {
        !self.slots.is_empty()
    }
    /// Forget transient button state. Seats and reservations survive a pause.
    pub fn reset(&mut self) {
        for slot in self.slots.values_mut() {
            slot.adapter.reset();
        }
    }
    pub fn detach(&mut self, queue: &mut ActionQueue) {
        for slot in self.slots.values_mut() {
            slot.adapter.detach(queue);
        }
    }
    fn note(&mut self, kind: &str, index: usize) {
        let Some(slot) = self.slots.get(&index) else { return };
        if self.changes.len() >= 32 {
            self.changes.pop_front();
        }
        self.changes.push_back(json!({"kind":kind,"index":slot.index,"id":slot.name,"seat":slot.seat}));
    }
    fn seat(suffixes: &[String], slot: &mut Slot, seat: Option<usize>) {
        slot.seat = seat;
        slot.adapter.suffix = seat.map_or_else(String::new, |s| suffixes[s].clone());
        slot.adapter.reset();
    }
    fn taken(&self, seat: usize) -> bool {
        self.slots.values().any(|s| s.seat == Some(seat))
    }
    /// Controllers fill the seats beside the keyboard first, then share seat 0.
    fn claim(&mut self, index: usize) -> bool {
        let name = self.slots[&index].name.clone();
        let open: Vec<usize> = (1..self.seats()).chain([0]).filter(|i| !self.taken(*i)).collect();
        let seat = open
            .iter()
            .find(|i| self.reserved.get(i) == Some(&name))
            .or_else(|| open.iter().find(|i| !self.reserved.contains_key(i)))
            .or(open.first())
            .copied();
        let Some(seat) = seat else { return false };
        self.reserved.remove(&seat);
        let suffixes = self.suffixes.clone();
        Self::seat(&suffixes, self.slots.get_mut(&index).unwrap(), Some(seat));
        self.note("join", index);
        true
    }
    pub fn drop_pad(&mut self, index: usize, queue: &mut ActionQueue) -> bool {
        if !self.slots.contains_key(&index) {
            return false;
        }
        self.note("disconnect", index);
        let mut slot = self.slots.remove(&index).unwrap();
        slot.adapter.detach(queue);
        // Cancel any pending or active rumble on the disconnected controller
        // without disturbing other connected seats.
        let had_pending = self.pulses.iter().any(|p| p.index == index);
        self.pulses.retain(|p| p.index != index);
        let had_active = self.active_rumble.remove(&index).is_some();
        if had_pending || had_active {
            self.cancelled_count += 1;
        }
        if !self.cancelled.contains(&index) {
            self.cancelled.push(index);
        }
        if let (Some(seat), true) = (slot.seat, self.seats() > 1) {
            self.reserved.insert(seat, slot.name);
        }
        true
    }
    /// Poll every controller. Returns the analog levels, each axis taking the
    /// largest deflection, and the indices of controllers that went away.
    pub fn poll(
        &mut self,
        list: &[Pad],
        controls: &Value,
        bindings: &[Binding],
        menu: bool,
        queue: &mut ActionQueue,
        mut route: impl FnMut(&'static str),
    ) -> (BTreeMap<String, f64>, Vec<usize>) {
        let mut analog: BTreeMap<String, f64> = BTreeMap::new();
        let mut present = HashSet::new();
        let trigger = controls["trigger"]
            .as_f64()
            .filter(|v| v.is_finite())
            .unwrap_or(0.5)
            .clamp(0., 1.);
        for pad in list {
            if !present.insert(pad.index) {
                continue;
            }
            if self.slots.get(&pad.index).is_some_and(|s| s.name != pad.id) {
                self.drop_pad(pad.index, queue);
            }
            if !self.slots.contains_key(&pad.index) {
                // The first controller keeps the historical source names.
                let source = if pad.index == 0 { "pad".to_string() } else { format!("pad{}.", pad.index) };
                self.slots.insert(pad.index, Slot { index: pad.index, name: pad.id.clone(), seat: None, armed: false, adapter: PadAdapter::new(&source, ""), rumble: pad.rumble });
                self.note("connect", pad.index);
                if self.seats() == 1 {
                    let suffixes = self.suffixes.clone();
                    Self::seat(&suffixes, self.slots.get_mut(&pad.index).unwrap(), Some(0));
                } else {
                    // A returning controller resumes its own seat without a press.
                    let mine = self.reserved.iter().find(|(seat, name)| **name == pad.id && !self.taken(**seat)).map(|(seat, _)| *seat);
                    if let Some(seat) = mine {
                        self.reserved.remove(&seat);
                        let suffixes = self.suffixes.clone();
                        Self::seat(&suffixes, self.slots.get_mut(&pad.index).unwrap(), Some(seat));
                        self.note("rejoin", pad.index);
                    }
                }
            }
            let slot = self.slots.get_mut(&pad.index).unwrap();
            slot.rumble = pad.rumble;
            if slot.seat.is_none() {
                // Wait for a release, so a button held while plugging in cannot join.
                let held = pad.buttons.iter().any(|b| *b > 0. && *b >= trigger);
                if !held {
                    slot.armed = true;
                } else if slot.armed {
                    slot.armed = false;
                    self.claim(pad.index);
                }
                if self.slots[&pad.index].seat.is_none() {
                    continue;
                }
            }
            let slot = self.slots.get_mut(&pad.index).unwrap();
            let sample = slot.adapter.poll(Some(pad), controls, bindings, menu, queue, &mut route);
            for (k, v) in sample {
                let level = analog.entry(k).or_insert(0.);
                if v.abs() > level.abs() {
                    *level = v;
                }
            }
        }
        let gone: Vec<usize> = self.slots.keys().copied().filter(|i| !present.contains(i)).collect();
        for index in &gone {
            self.drop_pad(*index, queue);
        }
        (analog, gone)
    }
    /// Advance active rumble timers by `dt_ms` and retire expired pulses.
    pub fn advance_rumble(&mut self, dt_ms: f64) {
        if !dt_ms.is_finite() || dt_ms <= 0. {
            return;
        }
        self.active_rumble.retain(|_, active| {
            active.elapsed_ms += dt_ms;
            !active.is_finished()
        });
    }
    #[cfg(test)]
    pub fn active_rumble(&self, index: usize) -> Option<&ActiveRumble> {
        self.active_rumble.get(&index)
    }
    #[cfg(test)]
    pub fn capability(&self) -> &RumbleCapability {
        &self.capability
    }
    /// Reach the controllers of one seat, or all of them. A controller that
    /// was never touched stays still when every pad shares the single seat.
    pub fn rumble(&mut self, seat: Option<usize>, strong: f64, weak: f64, ticks: f64) -> u32 {
        let ms = rumble_duration_ms(ticks);
        let strong = clamp_motor(strong);
        let weak = clamp_motor(weak);
        let single = self.seats() == 1;
        let mut reached = 0;
        let targets: Vec<(usize, bool)> = self
            .slots
            .values()
            .filter(|slot| {
                !(slot.seat.is_none()
                    || (seat.is_some() && slot.seat != seat)
                    || (single && !slot.adapter.used))
            })
            .map(|slot| (slot.index, slot.rumble))
            .collect();
        for (index, has_rumble) in targets {
            if has_rumble {
                self.pulses.push(Pulse { index, strong, weak, ms });
                if strong == 0. && weak == 0. {
                    if self.active_rumble.remove(&index).is_some() {
                        self.cancelled_count += 1;
                    }
                    if !self.cancelled.contains(&index) {
                        self.cancelled.push(index);
                    }
                } else {
                    self.active_rumble.insert(index, ActiveRumble::new(index, strong, weak, ms));
                    self.cancelled.retain(|i| *i != index);
                }
                reached += 1;
                self.played += 1;
            } else {
                self.unsupported += 1;
            }
        }
        reached
    }
    pub fn stop(&mut self) {
        self.pulses.clear();
        self.active_rumble.clear();
        self.cancelled.clear();
        self.stopped = true;
        self.stop_count += 1;
    }
    pub fn take_rumble(&mut self) -> RumbleBatch {
        RumbleBatch {
            pulses: std::mem::take(&mut self.pulses),
            cancelled: std::mem::take(&mut self.cancelled),
            stop: std::mem::take(&mut self.stopped),
        }
    }
    pub fn inspect(&self) -> Value {
        let active: Vec<Value> = self
            .active_rumble
            .values()
            .map(|a| {
                let (strong, weak) = a.effective_levels();
                json!({
                    "index": a.index,
                    "strong": strong,
                    "weak": weak,
                    "durationMs": a.duration_ms,
                    "remainingMs": round3(a.remaining_ms()),
                })
            })
            .collect();
        json!({
            "seats": self.seats(),
            "played": self.played,
            "unsupported": self.unsupported,
            "changes": self.changes,
            "reserved": self.reserved.iter().map(|(k,v)|(k.to_string(),json!(v))).collect::<Map<String,Value>>(),
            "pads": self.slots.values().map(|s|json!({"index":s.index,"id":s.name,"seat":s.seat,"used":s.adapter.used,"rumble":s.rumble})).collect::<Vec<_>>(),
            "rumble": {
                "capability": self.capability.to_json(),
                "active": active,
                "cancelled": self.cancelled_count,
                "stops": self.stop_count,
            }
        })
    }
}

/// `haptic` events are cues for the present moment only. A replay, a seek, a
/// restore or a late batch must never shake a controller.
pub struct Haptics {
    pub enabled: bool,
    seen: VecDeque<String>,
    delivered: u32,
    late: u32,
    muted: u32,
    invalid: u32,
    last: Value,
}
impl Default for Haptics {
    fn default() -> Self {
        Self { enabled: true, seen: VecDeque::new(), delivered: 0, late: 0, muted: 0, invalid: 0, last: Value::Null }
    }
}
impl Haptics {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, ..Self::default() }
    }
    pub fn events(&mut self, hub: &mut PadHub, events: &[Value], tick: u64, live: bool, all: bool) {
        for (i, e) in events.iter().enumerate() {
            if e["kind"] != "haptic" {
                continue;
            }
            let detail = match &e["detail"] {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let id = e["id"].as_str().map_or_else(|| format!("{}/{i}/{detail}", e["tick"]), String::from);
            if self.seen.contains(&id) {
                continue;
            }
            if self.seen.len() >= 256 {
                self.seen.pop_front();
            }
            self.seen.push_back(id);
            if all || !live || !self.enabled {
                self.muted += 1;
                continue;
            }
            let at = e["tick"].as_f64().unwrap_or(f64::NAN);
            if !(tick as f64 - at <= 12.) {
                self.late += 1;
                continue;
            }
            let cue = match &e["detail"] {
                Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
                other => other.clone(),
            };
            let seat_opt = cue.get("seat");
            let valid_seat = seat_opt
                .is_none_or(|s| s.as_u64().is_some_and(|n| (n as usize) < LOCAL_SEATS));
            let valid_hand = cue
                .get("hand")
                .is_none_or(|h| matches!(h.as_str(), Some("left" | "right" | "both")));
            if !cue.is_object()
                || !cue["ticks"].as_f64().is_some_and(f64::is_finite)
                || !valid_seat
                || !valid_hand
            {
                self.invalid += 1;
                continue;
            }
            self.delivered += 1;
            let number = |k: &str| cue[k].as_f64().unwrap_or(0.);
            let reached = hub.rumble(
                seat_opt.and_then(Value::as_u64).map(|s| s as usize),
                number("strong"),
                number("weak"),
                number("ticks"),
            );
            let mut last = json!({"tick":e["tick"]});
            if let (Some(last), Some(cue)) = (last.as_object_mut(), cue.as_object()) {
                last.extend(cue.clone());
                last.insert("reached".into(), json!(reached));
            }
            self.last = last;
        }
    }
    pub fn stop(&mut self, hub: &mut PadHub) {
        hub.stop();
    }
    pub fn inspect(&self) -> Value {
        json!({"enabled":self.enabled,"delivered":self.delivered,"late":self.late,"muted":self.muted,"invalid":self.invalid,"last":self.last})
    }
}

/// The page's `KeyboardEvent.code` for a physical key. The names match the
/// variants winit already uses, apart from the platform key.
pub fn code(key: winit::keyboard::PhysicalKey) -> Option<String> {
    let winit::keyboard::PhysicalKey::Code(code) = key else {
        return None;
    };
    let name = format!("{code:?}");
    Some(match name.as_str() {
        "SuperLeft" => "MetaLeft".into(),
        "SuperRight" => "MetaRight".into(),
        _ => name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(id: &str, sign: f64, action: bool) -> Binding {
        Binding {
            id: id.into(),
            reference: format!("{id}{}", if sign < 0. { '-' } else { '+' }),
            sign,
            action,
            keys: vec![],
            button: None,
            mouse: None,
        }
    }
    #[test]
    fn a_tap_survives_until_a_tick_takes_it() {
        let mut q = ActionQueue::default();
        let fire = binding("fire", 1., true);
        q.set("keySpace", &fire, true);
        q.set("keySpace", &fire, false);
        assert_eq!(q.sample(BTreeMap::new())["fire"], 1.0);
        q.commit();
        assert!(q.sample(BTreeMap::new()).is_empty());
        q.commit();
        assert!(q.sample(BTreeMap::new()).is_empty());
    }
    #[test]
    fn an_axis_reverses_without_a_neutral_tick() {
        let mut q = ActionQueue::default();
        let (left, right) = (binding("moveX", -1., false), binding("moveX", 1., false));
        q.set("keyKeyA", &left, true);
        assert_eq!(q.sample(BTreeMap::new())["moveX"], -1.0);
        q.commit();
        q.set("keyKeyA", &left, false);
        q.set("keyKeyD", &right, true);
        assert_eq!(q.sample(BTreeMap::new())["moveX"], 1.0);
    }
    #[test]
    fn opposed_keys_cancel_and_levels_round_like_the_page() {
        let mut q = ActionQueue::default();
        q.set("a", &binding("moveX", -1., false), true);
        q.set("d", &binding("moveX", 1., false), true);
        let analog = BTreeMap::from([("lookX".to_string(), -0.0005), ("lookY".to_string(), 0.33349)]);
        let levels = q.sample(analog);
        assert!(!levels.contains_key("lookX"));
        assert_eq!(levels["lookY"], 0.333);
        // The first press is still queued, then the cancelled level follows.
        assert_eq!(levels["moveX"], -1.0);
        q.commit();
        assert!(!q.sample(BTreeMap::new()).contains_key("moveX"));
    }
    // The page's tests/unit/pads.test.mjs, against the same hub.
    struct Rig {
        hub: PadHub,
        queue: ActionQueue,
        menu: Vec<&'static str>,
    }
    fn rig(suffixes: Value) -> Rig {
        let mut r = Rig { hub: PadHub::default(), queue: ActionQueue::default(), menu: vec![] };
        r.hub.configure(&suffixes, &mut r.queue);
        r
    }
    fn fire() -> Binding {
        Binding { button: Some(0), ..binding("fire", 1., true) }
    }
    fn pad(index: usize, id: Option<&str>, held: bool, x: f64, rumble: bool) -> Pad {
        let mut p = Pad { index, id: id.map_or_else(|| format!("pad-{index}"), String::from), rumble, ..Pad::default() };
        p.buttons[0] = if held { 1. } else { 0. };
        p.axes[0] = x;
        p
    }
    fn idle(index: usize) -> Pad {
        pad(index, None, false, 0., true)
    }
    fn held(index: usize) -> Pad {
        pad(index, None, true, 0., true)
    }
    impl Rig {
        // Each sample is consumed by one committed tick, as in the player loop.
        fn poll(&mut self, list: &[Pad], modal: bool) -> Value {
            let map = json!({"move":true,"look":true,"moveDeadzone":0.2,"lookDeadzone":0.2,"trigger":0.45});
            let menu = &mut self.menu;
            let (analog, _) = self.hub.poll(list, &map, &[fire()], modal, &mut self.queue, |k| menu.push(k));
            let levels = self.queue.sample(analog);
            self.queue.commit();
            Value::Object(levels)
        }
        fn seats(&self) -> Value {
            Value::Object(self.hub.inspect()["pads"].as_array().unwrap().iter().map(|p| (p["id"].as_str().unwrap().to_string(), p["seat"].clone())).collect())
        }
    }
    #[test]
    fn every_controller_drives_a_single_seat() {
        let mut r = rig(Value::Null);
        // A button held while connecting must be released first.
        assert_eq!(r.poll(&[pad(0, None, true, 1., true)], false), json!({}));
        assert_eq!(r.poll(&[idle(0)], false), json!({}));
        assert_eq!(r.poll(&[pad(0, None, true, 1., true)], false), json!({"fire":1.0,"moveX":1.0}));
        // A second controller arrives mid-game, with its own neutral gate.
        assert_eq!(r.poll(&[held(0), pad(1, None, true, -1., true)], false), json!({"fire":1.0}));
        assert_eq!(r.poll(&[held(0), idle(1)], false), json!({"fire":1.0}));
        // Handing over within one poll keeps both edges: a release tick, then a press.
        assert_eq!(r.poll(&[idle(0), pad(1, None, true, -1., true)], false), json!({"moveX":-1.0}));
        assert_eq!(r.poll(&[idle(0), pad(1, None, true, -1., true)], false), json!({"fire":1.0,"moveX":-1.0}));
        assert!(r.queue.source("pad1.0").is_some());
        // Pull the active one. Only its input is released.
        assert_eq!(r.poll(&[idle(0)], false), json!({}));
        assert!(r.queue.source("pad1.0").is_none());
        let kinds: Vec<Value> = r.hub.inspect()["changes"].as_array().unwrap().iter().map(|c| c["kind"].clone()).collect();
        assert_eq!(kinds, [json!("connect"), json!("connect"), json!("disconnect")]);
        assert!(r.hub.connected());
        r.poll(&[], false);
        assert!(!r.hub.connected());
        // A different controller on the same index starts from neutral.
        r.poll(&[idle(0)], false);
        assert_eq!(r.poll(&[held(0)], false), json!({"fire":1.0}));
        assert_eq!(r.poll(&[pad(0, Some("other"), true, 1., true)], false), json!({}));
        r.poll(&[pad(0, Some("other"), false, 0., true)], false);
        assert_eq!(r.poll(&[pad(0, Some("other"), true, 1., true)], false), json!({"fire":1.0,"moveX":1.0}));
    }
    #[test]
    fn controllers_claim_local_seats_and_keep_them_across_a_replug() {
        let mut r = rig(json!(["", "P2", "P3"]));
        // Nothing joins while idle, and a press made during connection is ignored.
        assert_eq!(r.poll(&[idle(0), held(1)], false), json!({}));
        assert_eq!(r.seats(), json!({"pad-0":null,"pad-1":null}));
        r.poll(&[held(0), idle(1)], false);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":null}));
        // The joining press itself is not an action.
        assert_eq!(r.poll(&[held(0), idle(1)], false), json!({}));
        r.poll(&[idle(0), held(1)], false);
        r.poll(&[idle(0), idle(1)], false);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":2}));
        assert_eq!(r.poll(&[pad(0, None, true, 1., true), pad(1, None, false, -1., true)], false), json!({"fireP2":1.0,"moveXP2":1.0,"moveXP3":-1.0}));
        // The third controller shares the keyboard's seat. A fourth has none.
        r.poll(&[idle(0), idle(1), idle(2), idle(3)], false);
        r.poll(&[idle(0), idle(1), held(2), idle(3)], false);
        r.poll(&[idle(0), idle(1), idle(2), held(3)], false);
        r.poll(&[idle(0), idle(1), idle(2), idle(3)], false);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":2,"pad-2":0,"pad-3":null}));
        assert_eq!(r.poll(&[idle(0), idle(1), held(2), held(3)], false), json!({"fire":1.0}));
        // Unplug seat 2's controller. Its seat is held for it and its input clears.
        assert_eq!(r.poll(&[held(0), idle(2), idle(3)], false), json!({"fireP2":1.0}));
        assert_eq!(r.hub.inspect()["reserved"], json!({"2":"pad-1"}));
        // It returns on another index and resumes without pressing to join.
        r.poll(&[idle(0), pad(4, Some("pad-1"), false, 0., true), idle(2), idle(3)], false);
        assert_eq!(r.seats()["pad-1"], json!(2));
        assert_eq!(r.poll(&[idle(0), pad(4, Some("pad-1"), true, 0., true), idle(2), idle(3)], false), json!({"fireP3":1.0}));
        // With the owner gone, a waiting controller may take the reserved seat.
        r.poll(&[idle(0), idle(2), idle(3)], false);
        r.poll(&[idle(0), idle(2), held(3)], false);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-2":0,"pad-3":2}));
        // Menus hear every seated controller and no gameplay action leaks.
        r.poll(&[idle(0), idle(2), idle(3)], true);
        assert_eq!(r.poll(&[held(0), idle(2), held(3)], true), json!({}));
        assert_eq!(r.menu, ["Accept", "Accept"]);
        // A pause forgets held buttons, never the seats.
        r.hub.reset();
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-2":0,"pad-3":2}));
    }
    #[test]
    fn rumble_reaches_the_requested_seat_and_only_live_cues_play() {
        let mut r = rig(json!(["", "P2"]));
        let c = |held| pad(2, None, held, 0., false);
        r.poll(&[idle(0), idle(1), c(false)], false);
        r.poll(&[held(0), idle(1), c(false)], false);
        r.poll(&[idle(0), held(1), c(false)], false);
        r.poll(&[idle(0), idle(1), c(false)], false);
        let seats: Vec<Value> = r.hub.inspect()["pads"].as_array().unwrap().iter().map(|p| json!([p["seat"], p["rumble"]])).collect();
        assert_eq!(seats, [json!([1, true]), json!([0, true]), json!([null, false])]);
        let mut haptics = Haptics::default();
        let cue = |tick: u64, detail: Value| json!({"tick":tick,"kind":"haptic","detail":detail.to_string()});
        haptics.events(&mut r.hub, &[cue(10, json!({"seat":1,"strong":0.5,"weak":0.25,"ticks":30})), json!({"tick":10,"kind":"audio","detail":"{}"})], 10, true, false);
        assert_eq!(std::mem::take(&mut r.hub.pulses), [Pulse { index: 0, strong: 0.5, weak: 0.25, ms: 500 }]);
        // The same batch delivered again, as after a repeated state message.
        haptics.events(&mut r.hub, &[cue(10, json!({"seat":1,"strong":0.5,"weak":0.25,"ticks":30}))], 10, true, false);
        assert!(r.hub.pulses.is_empty());
        haptics.events(&mut r.hub, &[cue(11, json!({"strong":2,"weak":-1,"ticks":9000}))], 11, true, false);
        assert_eq!(std::mem::take(&mut r.hub.pulses), [Pulse { index: 0, strong: 1., weak: 0., ms: 5000 }, Pulse { index: 1, strong: 1., weak: 0., ms: 5000 }]);
        // Replays, seeks, old ticks, a disabled preference and bad payloads stay silent.
        haptics.events(&mut r.hub, &[cue(12, json!({"strong":1,"ticks":1}))], 12, false, false);
        haptics.events(&mut r.hub, &[cue(13, json!({"strong":1,"ticks":1}))], 13, true, true);
        haptics.events(&mut r.hub, &[cue(14, json!({"strong":1,"ticks":1}))], 40, true, false);
        haptics.events(&mut r.hub, &[cue(41, json!({"seat":9,"strong":1,"ticks":1})), json!({"tick":41,"kind":"haptic","detail":"{"})], 41, true, false);
        haptics.enabled = false;
        haptics.events(&mut r.hub, &[cue(42, json!({"strong":1,"ticks":1}))], 42, true, false);
        assert!(r.hub.pulses.is_empty());
        assert_eq!(haptics.inspect(), json!({"enabled":false,"delivered":2,"late":1,"muted":3,"invalid":2,"last":{"tick":11,"strong":2,"weak":-1,"ticks":9000,"reached":2}}));
        r.hub.stop();
        assert!(r.hub.stopped);
        // One shared seat: an untouched controller on the table does not shake.
        let mut solo = rig(Value::Null);
        solo.poll(&[idle(0), idle(1)], false);
        solo.poll(&[held(0), idle(1)], false);
        assert_eq!(solo.hub.rumble(None, 1., 0., 6.), 1);
        assert_eq!(solo.hub.pulses.len(), 1);
        assert_eq!(solo.hub.rumble(Some(1), 1., 0., 6.), 0);
        // A seated controller without a motor is counted, not shaken.
        let mut bare = rig(Value::Null);
        bare.poll(&[pad(0, None, false, 0., false)], false);
        bare.poll(&[pad(0, None, true, 0., false)], false);
        assert_eq!(bare.hub.rumble(None, 1., 1., 6.), 0);
        assert_eq!(bare.hub.inspect()["unsupported"], json!(1));
    }
    #[test]
    fn a_controller_must_pass_through_neutral() {
        let mut pads = PadAdapter::default();
        let mut q = ActionQueue::default();
        let controls = json!({"move":true,"look":true,"trigger":0.5,"moveDeadzone":0.17,"lookDeadzone":0.17});
        let jump = Binding { button: Some(0), ..binding("jump", 1., true) };
        let mut pad = Pad { id: "0-pad".into(), ..Pad::default() };
        pad.buttons[0] = 1.;
        pad.axes[0] = 1.;
        let analog = pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        assert!(!analog.contains_key("moveX") && q.sample(BTreeMap::new()).is_empty());
        pad.buttons[0] = 0.;
        pad.axes[0] = 0.;
        pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        pad.buttons[0] = 1.;
        pad.axes = [0.6, -0.8, 0., 0.];
        let analog = pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        assert!((analog["moveX"] - 0.6).abs() < 1e-9 && (analog["moveY"] - 0.8).abs() < 1e-9);
        assert_eq!(q.sample(BTreeMap::new())["jump"], 1.0);
        let mut keys = vec![];
        pad.buttons[0] = 0.;
        pads.poll(Some(&pad), &controls, &[jump.clone()], true, &mut q, |k| keys.push(k));
        pad.buttons[12] = 1.;
        pads.poll(Some(&pad), &controls, &[jump], true, &mut q, |k| keys.push(k));
        assert_eq!(keys, ["DPadUp"]);
    }

    #[test]
    fn rumble_scheduling_clamping_decay_and_replacement() {
        // Duration & motor clamping match web/input.mjs including NaN and infinities.
        assert_eq!(rumble_duration_ms(1.), 17);
        assert_eq!(rumble_duration_ms(0.), 17);
        assert_eq!(rumble_duration_ms(-10.), 17);
        assert_eq!(rumble_duration_ms(f64::NAN), 17);
        assert_eq!(rumble_duration_ms(f64::NEG_INFINITY), 17);
        assert_eq!(rumble_duration_ms(300.), 5000);
        assert_eq!(rumble_duration_ms(9000.), 5000);
        assert_eq!(rumble_duration_ms(f64::INFINITY), 5000);
        assert_eq!(clamp_motor(f64::NAN), 0.);
        assert_eq!(clamp_motor(f64::INFINITY), 0.);
        assert_eq!(clamp_motor(-0.5), 0.);
        assert_eq!(clamp_motor(1.75), 1.);

        let mut r = rig(Value::Null);
        r.poll(&[idle(0)], false);
        r.poll(&[held(0)], false);

        // Schedule a 30-tick (500 ms) pulse -> decay tail is 60 ms.
        assert_eq!(r.hub.rumble(None, 0.8, 0.4, 30.), 1);
        let active = r.hub.active_rumble(0).expect("active rumble");
        assert_eq!(active.duration_ms, 500);
        assert_eq!(active.decay_ms, 60);
        assert_eq!(active.effective_levels(), (0.8, 0.4));

        // Advance into the plateau (before tail decay).
        r.hub.advance_rumble(400.);
        let active = r.hub.active_rumble(0).unwrap();
        assert_eq!(active.remaining_ms(), 100.);
        assert_eq!(active.effective_levels(), (0.8, 0.4));

        // Advance halfway through the 60 ms decay tail (30 ms remaining -> 50% scale).
        r.hub.advance_rumble(70.);
        let active = r.hub.active_rumble(0).unwrap();
        assert_eq!(active.remaining_ms(), 30.);
        assert_eq!(active.effective_levels(), (0.4, 0.2));

        // Advance past expiry -> cleanly retired.
        r.hub.advance_rumble(35.);
        assert!(r.hub.active_rumble(0).is_none());

        // Overlapping pulse replaces previous state; zero-magnitude pulse cancels active rumble.
        assert_eq!(r.hub.rumble(None, 1.0, 0.5, 60.), 1);
        assert_eq!(r.hub.active_rumble(0).unwrap().duration_ms, 1000);
        assert_eq!(r.hub.rumble(None, 0.2, 0.1, 12.), 1);
        assert_eq!(r.hub.active_rumble(0).unwrap().duration_ms, 200);
        assert_eq!(r.hub.rumble(None, 0.0, 0.0, 6.), 1);
        assert!(r.hub.active_rumble(0).is_none());
        let batch = r.hub.take_rumble();
        assert_eq!(batch.cancelled, vec![0]);
        assert!(!batch.stop);
    }

    #[test]
    fn disconnect_cancels_only_the_unplugged_controllers_rumble() {
        let mut r = rig(json!(["", "P2"]));
        // Seat pad 0 -> seat 1 (P2), pad 1 -> seat 0 (P1).
        r.poll(&[idle(0), idle(1)], false);
        r.poll(&[held(0), idle(1)], false);
        r.poll(&[idle(0), held(1)], false);
        r.poll(&[idle(0), idle(1)], false);

        // Both pads receive rumble cues.
        assert_eq!(r.hub.rumble(None, 0.9, 0.5, 60.), 2);
        assert!(r.hub.active_rumble(0).is_some());
        assert!(r.hub.active_rumble(1).is_some());

        // Pad 0 disconnects while both have queued & active rumble.
        r.poll(&[idle(1)], false);
        assert!(r.hub.active_rumble(0).is_none());
        assert!(r.hub.active_rumble(1).is_some());
        let batch = r.hub.take_rumble();
        // Pad 0's pending pulse was stripped and pad 0 is flagged cancelled; pad 1 remains intact.
        assert_eq!(batch.cancelled, vec![0]);
        assert_eq!(batch.pulses.len(), 1);
        assert_eq!(batch.pulses[0].index, 1);
        assert_eq!(r.hub.inspect()["rumble"]["cancelled"], json!(1));

        // Hot-swapping a different controller onto index 1 cancels the old pad's rumble.
        assert_eq!(r.hub.rumble(Some(0), 0.7, 0.3, 60.), 1);
        r.poll(&[pad(1, Some("new-hardware"), false, 0., true)], false);
        assert!(r.hub.active_rumble(1).is_none());
        let batch = r.hub.take_rumble();
        assert_eq!(batch.cancelled, vec![1]);
        assert!(batch.pulses.is_empty());
    }

    #[test]
    fn pause_suppression_stop_and_haptics_hand_seat_parity() {
        let mut r = rig(json!(["", "P2"]));
        r.poll(&[idle(0)], false);
        r.poll(&[held(0)], false);
        r.poll(&[idle(0)], false);

        let mut haptics = Haptics::default();
        let cue = |tick: u64, detail: Value| json!({"tick": tick, "kind": "haptic", "detail": detail.to_string()});

        // Valid hand values match web/input.mjs; invalid hand or null/negative seat are rejected.
        haptics.events(
            &mut r.hub,
            &[
                cue(10, json!({"seat": 1, "hand": "both", "strong": 0.6, "ticks": 30})),
                cue(10, json!({"seat": 1, "hand": "center", "strong": 0.6, "ticks": 30})),
                cue(10, json!({"seat": null, "strong": 0.6, "ticks": 30})),
                cue(10, json!({"seat": -1, "strong": 0.6, "ticks": 30})),
            ],
            10,
            true,
            false,
        );
        assert_eq!(haptics.inspect()["delivered"], json!(1));
        assert_eq!(haptics.inspect()["invalid"], json!(3));
        assert!(r.hub.active_rumble(0).is_some());

        // Pausing stops active and queued rumble, and suppresses live cues while paused (live = false).
        let stops_before = r.hub.inspect()["rumble"]["stops"].as_u64().unwrap();
        haptics.stop(&mut r.hub);
        assert!(r.hub.active_rumble(0).is_none());
        let batch = r.hub.take_rumble();
        assert!(batch.stop);
        assert!(batch.pulses.is_empty());
        assert_eq!(r.hub.inspect()["rumble"]["stops"], json!(stops_before + 1));

        haptics.events(
            &mut r.hub,
            &[cue(11, json!({"seat": 1, "strong": 1.0, "ticks": 12}))],
            11,
            false,
            false,
        );
        assert_eq!(haptics.inspect()["muted"], json!(1));
        assert!(r.hub.pulses.is_empty());
        assert!(r.hub.active_rumble(0).is_none());

        // Capability diagnostics report platform/backend cleanly.
        let cap = r.hub.capability();
        assert!(!cap.platform.is_empty());
        assert!(!cap.backend.is_empty());
        #[cfg(target_os = "macos")]
        {
            assert_eq!(cap.platform, "macos");
            assert!(!cap.driver_supported);
            assert!(cap.reason.is_some());
        }
    }

    #[test]
    fn input_queue_and_pad_adapter_edge_case_parity() {
        // round3 avoids -0.0 and NaN; radial guards invalid deadzones and non-finite sticks.
        assert_eq!(round3(f64::NAN), 0.);
        assert_eq!(round3(f64::INFINITY), 0.);
        assert!(round3(-0.0004).is_sign_positive() && round3(-0.0004) == 0.);
        assert_eq!(radial(0.5, 0.5, f64::NAN), (0., 0.));
        assert_eq!(radial(1.0, 1.0, 1.0), (0., 0.));
        assert_eq!(radial(f64::NAN, 0.5, 0.2), (0., 0.));
        assert_eq!(radial(0.5, 0.0, 0.0), (0.5, 0.0));

        // ActionQueue caps queued edges at 24 and increments dropped by 2 like web/input.mjs.
        let mut q = ActionQueue::default();
        let tap = binding("fire", 1., true);
        for i in 0..30 {
            q.set("keySpace", &tap, i % 2 == 0);
        }
        assert!(q.dropped >= 2 && q.dropped % 2 == 0);

        // Non-finite sign does not poison another valid source on the same axis.
        let mut q2 = ActionQueue::default();
        q2.set("good", &binding("moveX", 1., false), true);
        q2.set("bad", &binding("moveX", f64::NAN, false), true);
        assert_eq!(q2.sample(BTreeMap::new())["moveX"], 1.0);

        // Two controllers with the exact same hardware name at different indices
        // are treated as distinct devices by PadAdapter (matching web/input.mjs).
        let mut adapter = PadAdapter::default();
        let mut aq = ActionQueue::default();
        let controls = json!({"move": true, "look": 0, "trigger": 0.5, "moveDeadzone": 0.2});
        let fire_b = fire();
        let mut p0 = Pad { index: 0, id: "Xbox Wireless Controller".into(), ..Pad::default() };
        let mut p1 = Pad { index: 1, id: "Xbox Wireless Controller".into(), ..Pad::default() };
        adapter.poll(Some(&p0), &controls, &[fire_b.clone()], false, &mut aq, |_| {});
        p0.buttons[0] = 1.;
        adapter.poll(Some(&p0), &controls, &[fire_b.clone()], false, &mut aq, |_| {});
        assert_eq!(aq.sample(BTreeMap::new())["fire"], 1.0);
        aq.commit();
        // Switch to index 1 with the SAME name while button 0 is already held -> must neutral-gate!
        p1.buttons[0] = 1.;
        p1.axes = [0.8, 0., 0.9, 0.9];
        let analog = adapter.poll(Some(&p1), &controls, &[fire_b.clone()], false, &mut aq, |_| {});
        assert!(!analog.contains_key("moveX"));
        assert!(!analog.contains_key("lookX")); // look: 0 is falsy
        assert!(aq.sample(BTreeMap::new()).is_empty());
    }
}
