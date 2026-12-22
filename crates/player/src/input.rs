//! Input rules shared by the web and desktop players, so each is written once.
//! The browser page runs them in its own small instance of this module (see
//! `page`), and the desktop player calls them directly. Reading devices and
//! holding the pointer stay in each player.
//!
//! Device state belongs to the player. The simulation receives only named
//! actions and levels. Each frame a player polls its controllers, takes a
//! `sample` for the next tick, and calls `commit` once a tick has used it.
mod haptics;
mod look;
mod menu;
mod pads;
#[cfg(target_arch = "wasm32")]
mod page;
mod queue;
pub use haptics::{Cue, Haptics};
pub use look::Motion;
pub use menu::MenuQueue;
pub use pads::{LOCAL_SEATS, Pad, PadHub, Pulse, RumbleBatch, radial};
pub use queue::{ActionQueue, Binding, Change, Levels};
use look::{Aim, LookDelta};
use serde_json::{Map, Value};

/// Where the two players differ on purpose, or have so far. Every other rule
/// in this module is the same for both.
#[derive(Clone, Copy, Debug)]
pub struct Host {
    pub order: Order,
    /// Whether a new list of local seats also stops running rumble.
    pub seat_change_stops_rumble: bool,
}
impl Host {
    pub const WEB: Host = Host { order: Order::Arrival, seat_change_stops_rumble: false };
    pub const DESKTOP: Host = Host { order: Order::Index, seat_change_stops_rumble: true };
}
/// The order in which controllers, their reserved seats, the buttons they
/// release and the sampled levels are listed. It decides which reserved seat
/// one of two controllers with the same name returns to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// First come, first listed.
    Arrival,
    /// By index, seat, button or name.
    Index,
}

fn clamp(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}
/// `Math.round`: halves go toward positive infinity.
fn round(v: f64) -> f64 {
    let floor = v.floor();
    if v - floor >= 0.5 { floor + 1. } else { floor }
}
/// Levels reach the simulation in thousandths, without a negative zero.
pub fn round3(v: f64) -> f64 {
    let r = round(v * 1000.) / 1000.;
    if r.is_finite() && r != 0. { r } else { 0. }
}

/// The game's checked controls, as `Game::bindings` resolves them.
#[derive(Clone, Debug)]
pub struct Controls {
    pub bindings: Vec<Binding>,
    pub movement: bool,
    pub look: bool,
    pub look_delta: bool,
    pub move_deadzone: f64,
    pub look_deadzone: f64,
    pub trigger: f64,
    pub sensitivity: f64,
    pub invert_y: bool,
}
impl Default for Controls {
    fn default() -> Self {
        Self::read(&Value::Null)
    }
}
impl Controls {
    pub fn read(mapping: &Value) -> Self {
        let number = |name: &str, default: f64| mapping[name].as_f64().unwrap_or(default);
        Self {
            bindings: Binding::list(mapping),
            movement: mapping["move"] == true,
            look: mapping["look"] == true,
            look_delta: mapping["lookDelta"] == true,
            move_deadzone: number("moveDeadzone", 0.17),
            look_deadzone: number("lookDeadzone", 0.17),
            trigger: number("trigger", 0.5).clamp(0., 1.),
            sensitivity: number("sensitivity", 1.),
            invert_y: mapping["invertY"] == true,
        }
    }
}

/// What the player is doing when it takes a sample.
#[derive(Clone, Copy, Default)]
pub struct Moment {
    pub playing: bool,
    /// The interface has the controls: any phase but play, a modal or an editor.
    pub menu: bool,
    pub focused: bool,
    /// The game holds the pointer.
    pub locked: bool,
    /// The game holds the pointer and is in play.
    pub captured: bool,
}
/// Input to offer with one frame.
#[derive(Debug, Default, PartialEq)]
pub struct Sample {
    /// Held levels, for every tick the frame runs.
    pub values: Map<String, Value>,
    /// One-shot actions, records and displacements, for its first tick only.
    pub pulse: Option<Map<String, Value>>,
}

/// Every input rule for one player.
pub struct PlayerInput {
    order: Order,
    pub controls: Controls,
    pub queue: ActionQueue,
    pub hub: PadHub,
    pub haptics: Haptics,
    pub menu: MenuQueue,
    aim: Aim,
    look_delta: LookDelta,
    levels: Levels,
    pulsed: bool,
}
impl PlayerInput {
    pub fn new(host: Host) -> Self {
        Self {
            order: host.order,
            controls: Controls::default(),
            queue: ActionQueue::default(),
            hub: PadHub::new(host),
            haptics: Haptics::default(),
            menu: MenuQueue::default(),
            aim: Aim::default(),
            look_delta: LookDelta::default(),
            levels: Levels::default(),
            pulsed: false,
        }
    }
    /// Take the game's controls, at the start and after every rebind.
    pub fn bind(&mut self, mapping: &Value) {
        self.controls = Controls::read(mapping);
        self.hub.configure(&mapping["players"], &mut self.queue);
        self.reset();
    }
    /// Drop device state and one-shot actions, but keep the interface's
    /// queued records. A run boundary clears `menu` first.
    pub fn reset(&mut self) {
        self.queue.clear();
        self.aim = Aim::default();
        self.look_delta = LookDelta::default();
        self.menu.reset();
        self.hub.reset();
    }

    /// Whether the game uses this key.
    pub fn bound(&self, code: &str) -> bool {
        self.keyed(code).is_some()
    }
    fn keyed(&self, code: &str) -> Option<&Binding> {
        self.controls.bindings.iter().find(|b| b.keys.iter().any(|k| k == code))
    }
    pub fn key(&mut self, code: &str, down: bool) {
        if let Some(binding) = self.keyed(code).cloned() {
            self.queue.set(&format!("key{code}"), &binding, down);
        }
    }
    /// A mouse button, or the same button of another pointer named by its id.
    pub fn button(&mut self, button: i64, pointer: Option<&str>, down: bool) {
        let bound = |b: &&Binding| b.mouse.is_some_and(|m| i64::from(m) == button);
        if let Some(binding) = self.controls.bindings.iter().find(bound).cloned() {
            let source = pointer.map_or_else(|| format!("mouse{button}"), |id| format!("point{id}-{button}"));
            self.queue.set(&source, &binding, down);
        }
    }
    /// The interface holds an axis or action at a level until it changes it.
    pub fn axis(&mut self, name: &str, level: f64) {
        let source = format!("ui{name}");
        if let Some(previous) = self.queue.source(&source).filter(|p| p.sign != level).cloned() {
            self.queue.set(&source, &previous, false);
        }
        if level != 0. {
            let action = self.controls.bindings.iter().any(|b| b.id == name && b.action);
            self.queue.set(&source, &Binding { id: name.into(), sign: level, action, ..Binding::default() }, true);
        }
    }
    pub fn look(&mut self, dx: f64, dy: f64, motion: Motion, locked: bool) {
        if motion == Motion::Captured && self.controls.look_delta {
            self.look_delta.add(dx, dy, &self.controls);
        } else {
            self.aim.add(dx, dy, motion == Motion::Touch, locked, &self.controls);
        }
    }

    /// Read the controllers. Returns the keys they send to the interface.
    pub fn poll(&mut self, pads: &[Pad], menu: bool) -> Vec<&'static str> {
        let mut routes = vec![];
        self.levels = Levels::default();
        self.hub.poll(pads, &self.controls, menu, &mut self.queue, &mut self.levels, &mut routes);
        routes
    }
    /// The analog levels from the last poll. A player raises them for devices
    /// that only it can read, before it takes a sample.
    pub fn levels(&mut self) -> &mut Levels {
        &mut self.levels
    }
    /// Input for the next frame. Transitions, records and displacements repeat
    /// in every sample until a tick commits them.
    pub fn sample(&mut self, now: Moment) -> Sample {
        let mut levels = std::mem::take(&mut self.levels);
        if !now.locked && self.aim.moved() {
            levels.set("lookX", self.aim.level[0]);
            levels.set("lookY", self.aim.level[1]);
        }
        let values = if now.menu || !now.focused { Map::new() } else { self.queue.sample(levels, self.order) };
        let mut pulse = self.menu.offer().filter(|_| now.playing).cloned();
        if now.captured {
            self.look_delta.sample(&mut pulse);
        } else {
            self.look_delta = LookDelta::default();
        }
        if now.captured && self.aim.moved() {
            self.aim.sample(&values, &mut pulse);
        } else {
            self.aim = Aim::default();
        }
        self.pulsed = pulse.is_some();
        Sample { values, pulse }
    }
    /// A tick used the last sample's transitions, rate and menu choices.
    pub fn commit(&mut self) {
        self.queue.commit();
        self.aim.commit();
        if std::mem::take(&mut self.pulsed) {
            self.menu.clear();
        }
    }
    /// A tick used the last sample's captured displacement.
    pub fn commit_look(&mut self) {
        self.look_delta.commit();
    }

    /// Play the rumble cues among a tick's events.
    pub fn rumble(&mut self, events: &[Value], tick: u32, live: bool, all: bool) {
        for cue in self.haptics.accept(events, f64::from(tick), live, all) {
            let reached = self.hub.rumble(cue.seat, cue.strong, cue.weak, cue.ticks);
            self.haptics.reached(reached);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(super) fn binding(id: &str, sign: f64, action: bool) -> Binding {
        Binding { id: id.into(), reference: format!("{id}{}", if sign < 0. { '-' } else { '+' }), sign, action, ..Binding::default() }
    }
    pub(super) fn levels(list: &[(&str, f64)]) -> Levels {
        list.iter().copied().collect()
    }
    const PLAY: Moment = Moment { playing: true, menu: false, focused: true, locked: false, captured: false };
    const HELD: Moment = Moment { locked: true, captured: true, ..PLAY };

    struct Rig {
        input: PlayerInput,
        keys: Vec<&'static str>,
    }
    fn rig(host: Host, players: Value) -> Rig {
        let mut input = PlayerInput::new(host);
        input.bind(&json!({"bindings":[{"id":"fire","sign":1,"ref":"fire+","keys":["Space"],"button":0,"mouse":0,"action":true},{"id":"crouch","sign":1,"ref":"crouch+","keys":["KeyC"],"button":3,"action":true}],
            "move":true,"look":true,"moveDeadzone":0.2,"lookDeadzone":0.2,"trigger":0.45,"sensitivity":1,"players":players}));
        Rig { input, keys: vec![] }
    }
    fn pad(index: usize, held: bool, x: f64) -> Pad {
        let mut buttons = vec![0.; 16];
        buttons[0] = f64::from(held);
        Pad { index, id: format!("pad-{index}"), buttons, axes: [x, 0., 0., 0.], rumble: true }
    }
    fn named(id: &str, pad: Pad) -> Pad {
        Pad { id: id.into(), ..pad }
    }
    fn idle(index: usize) -> Pad {
        pad(index, false, 0.)
    }
    fn held(index: usize) -> Pad {
        pad(index, true, 0.)
    }
    impl Rig {
        /// Each sample is consumed by one committed tick, as in the player loop.
        fn poll(&mut self, pads: &[Pad]) -> Value {
            self.moment(pads, PLAY)
        }
        fn moment(&mut self, pads: &[Pad], now: Moment) -> Value {
            self.keys.extend(self.input.poll(pads, now.menu));
            let values = self.input.sample(now).values;
            self.input.commit();
            Value::Object(values)
        }
        fn seats(&self) -> Value {
            let report = self.input.hub.inspect();
            report["pads"].as_array().unwrap().iter().map(|p| (p["id"].as_str().unwrap().to_string(), p["seat"].clone())).collect::<Map<_, _>>().into()
        }
        fn trace(&mut self) -> Vec<(String, bool)> {
            self.input.queue.take_changes().into_iter().map(|c| (c.source, c.down)).collect()
        }
    }

    #[test]
    fn every_controller_drives_a_single_seat() {
        for host in [Host::WEB, Host::DESKTOP] {
            let mut r = rig(host, Value::Null);
            // A button held while connecting must be released first.
            assert_eq!(r.poll(&[pad(0, true, 1.)]), json!({}));
            assert_eq!(r.poll(&[idle(0)]), json!({}));
            assert_eq!(r.poll(&[pad(0, true, 1.)]), json!({"fire":1.,"moveX":1.}));
            // A second controller arrives mid-game, with its own neutral gate.
            assert_eq!(r.poll(&[held(0), pad(1, true, -1.)]), json!({"fire":1.}));
            assert_eq!(r.poll(&[held(0), idle(1)]), json!({"fire":1.}));
            // Handing over within one poll keeps both edges: a release tick, then a press.
            assert_eq!(r.poll(&[idle(0), pad(1, true, -1.)]), json!({"moveX":-1.}));
            assert_eq!(r.poll(&[idle(0), pad(1, true, -1.)]), json!({"fire":1.,"moveX":-1.}));
            // Pull the active one. Only its input is released.
            assert_eq!(r.poll(&[idle(0)]), json!({}));
            let trace = [("pad0", true), ("pad0", false), ("pad1.0", true), ("pad1.0", false)];
            assert_eq!(r.trace(), trace.map(|(s, down)| (s.to_string(), down)));
            let report = r.input.hub.inspect();
            let kinds: Vec<&Value> = report["changes"].as_array().unwrap().iter().map(|c| &c["kind"]).collect();
            assert_eq!(kinds, ["connect", "connect", "disconnect"]);
            r.poll(&[]);
            assert!(!r.input.hub.connected());
            // A different controller on the same index starts from neutral.
            r.poll(&[idle(0)]);
            assert_eq!(r.poll(&[held(0)]), json!({"fire":1.}));
            assert_eq!(r.poll(&[named("other", pad(0, true, 1.))]), json!({}));
            r.poll(&[named("other", idle(0))]);
            assert_eq!(r.poll(&[named("other", pad(0, true, 1.))]), json!({"fire":1.,"moveX":1.}));
        }
    }
    #[test]
    fn controllers_claim_local_seats_and_keep_them_across_a_replug() {
        let mut r = rig(Host::WEB, json!(["", "P2", "P3"]));
        // Nothing joins while idle, and a press made during connection is ignored.
        assert_eq!(r.poll(&[idle(0), held(1)]), json!({}));
        assert_eq!(r.seats(), json!({"pad-0":null,"pad-1":null}));
        r.poll(&[held(0), idle(1)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":null}));
        // The joining press itself is not an action.
        assert_eq!(r.poll(&[held(0), idle(1)]), json!({}));
        r.poll(&[idle(0), held(1)]);
        r.poll(&[idle(0), idle(1)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":2}));
        assert_eq!(r.poll(&[pad(0, true, 1.), pad(1, false, -1.)]), json!({"moveXP2":1.,"moveXP3":-1.,"fireP2":1.}));
        // The third controller shares the keyboard's seat. A fourth has none.
        r.poll(&[idle(0), idle(1), idle(2), idle(3)]);
        r.poll(&[idle(0), idle(1), held(2), idle(3)]);
        r.poll(&[idle(0), idle(1), idle(2), held(3)]);
        r.poll(&[idle(0), idle(1), idle(2), idle(3)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":2,"pad-2":0,"pad-3":null}));
        assert_eq!(r.poll(&[idle(0), idle(1), held(2), held(3)]), json!({"fire":1.}));
        // Unplug seat 2's controller. Its seat is held for it and its input clears.
        assert_eq!(r.poll(&[held(0), idle(2), idle(3)]), json!({"fireP2":1.}));
        assert_eq!(r.input.hub.inspect()["reserved"], json!({"2":"pad-1"}));
        // It returns on another index and resumes without pressing to join.
        let back = |held| named("pad-1", pad(4, held, 0.));
        r.poll(&[idle(0), back(false), idle(2), idle(3)]);
        assert_eq!(r.seats()["pad-1"], 2);
        assert_eq!(r.poll(&[idle(0), back(true), idle(2), idle(3)]), json!({"fireP3":1.}));
        // With the owner gone, a waiting controller may take the reserved seat.
        r.poll(&[idle(0), idle(2), idle(3)]);
        r.poll(&[idle(0), idle(2), held(3)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-2":0,"pad-3":2}));
        // Menus hear every seated controller and no gameplay action leaks.
        let menu = Moment { menu: true, ..PLAY };
        r.moment(&[idle(0), idle(2), idle(3)], menu);
        assert_eq!(r.moment(&[held(0), idle(2), held(3)], menu), json!({}));
        assert_eq!(r.keys, ["Accept", "Accept"]);
        // A pause forgets held buttons, never the seats.
        r.input.reset();
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-2":0,"pad-3":2}));
    }
    /// The two players' recorded differences. See `Host`.
    #[test]
    fn hosts_differ_only_in_order_and_seat_changes() {
        for (host, seat, released, stop) in [(Host::WEB, 2, ["pad3", "pad0"], false), (Host::DESKTOP, 1, ["pad0", "pad3"], true)] {
            // Two controllers with one name leave from seat 2 and then seat 1.
            let mut r = rig(host, json!(["", "P2", "P3"]));
            let twin = |i: usize, down| named("twin", pad(i, down, 0.));
            r.poll(&[twin(0, false), twin(1, false)]);
            r.poll(&[twin(0, true), twin(1, false)]);
            r.poll(&[twin(0, false), twin(1, true)]);
            r.poll(&[twin(0, false)]);
            r.poll(&[]);
            r.poll(&[twin(0, false)]);
            assert_eq!(r.seats(), json!({"twin":seat}));
            // Unplugging releases buttons in the order they were pressed, or by index.
            let mut r = rig(host, Value::Null);
            let both = |fire: f64, crouch: f64| {
                let mut p = idle(0);
                (p.buttons[0], p.buttons[3]) = (fire, crouch);
                p
            };
            r.poll(&[both(0., 0.)]);
            r.poll(&[both(0., 1.)]);
            r.poll(&[both(1., 1.)]);
            r.trace();
            r.input.hub.drop_pad(0, &mut r.input.queue);
            assert_eq!(r.trace(), released.map(|s| (s.to_string(), false)));
            r.input.hub.take_rumble();
            r.input.bind(&json!({"players":["","P2"]}));
            assert_eq!(r.input.hub.take_rumble().stop, stop);
        }
    }
    #[test]
    fn controllers_pass_through_neutral_and_switch_menus() {
        let mut r = rig(Host::DESKTOP, Value::Null);
        let stick = |held, axes| Pad { axes, ..pad(0, held, 0.) };
        r.poll(&[stick(true, [1., 0., 0., 0.])]);
        r.poll(&[idle(0)]);
        // The dead zone is removed and the rest stretched to the full range.
        assert_eq!(r.poll(&[stick(true, [0.6, -0.8, 0.12, 0.04])]), json!({"fire":1.,"moveX":0.6,"moveY":0.8}));
        assert_eq!(radial(0.5, 0., 0.), (0.5, 0.));
        for (x, y, deadzone) in [(1., 1., 1.), (0.5, 0.5, f64::NAN), (f64::NAN, 0.5, 0.2)] {
            assert_eq!(radial(x, y, deadzone), (0., 0.));
        }
        let menu = Moment { menu: true, ..PLAY };
        r.moment(&[idle(0)], menu);
        let mut up = idle(0);
        up.buttons[12] = 1.;
        r.moment(&[up], menu);
        // Start pauses in play and accepts in a menu.
        let mut start = idle(0);
        start.buttons[9] = 0.45;
        r.moment(&[start.clone()], menu);
        r.poll(&[idle(0)]);
        r.poll(&[start]);
        assert_eq!(r.keys, ["DPadUp", "Accept", "Back"]);
        // Buttons past the standard sixteen can be bound too.
        r.input.controls.bindings[0].button = Some(17);
        let mut extra = idle(0);
        extra.buttons.resize(18, 0.);
        r.poll(&[extra.clone()]);
        extra.buttons[17] = 1.;
        assert_eq!(r.poll(&[extra]), json!({"fire":1.}));
    }
    #[test]
    fn a_key_and_a_controller_hold_one_action_separately() {
        let mut r = rig(Host::WEB, Value::Null);
        let menu = Moment { menu: true, ..PLAY };
        r.poll(&[pad(0, true, 1.)]);
        // Half the dead zone still counts as neutral.
        r.poll(&[pad(0, false, 0.1)]);
        assert_eq!(r.poll(&[pad(0, true, 1.)]), json!({"moveX":1.,"fire":1.}));
        r.input.key("Space", true);
        assert_eq!(r.poll(&[]), json!({"fire":1.}));
        let trace = [("pad0", true), ("keySpace", true), ("pad0", false)];
        assert_eq!(r.trace(), trace.map(|(s, down)| (s.to_string(), down)));
        r.input.key("Space", false);
        // Held while it reconnects, so it waits for a release.
        assert_eq!(r.poll(&[held(0)]), json!({}));
        assert_eq!(r.poll(&[idle(0)]), json!({}));
        assert_eq!(r.poll(&[held(0)]), json!({"fire":1.}));
        // A press that opened a menu is not also a choice in it.
        assert_eq!(r.moment(&[held(0)], menu), json!({}));
        assert!(r.keys.is_empty());
        r.moment(&[idle(0)], menu);
        r.moment(&[held(0)], menu);
        assert_eq!(r.keys, ["Accept"]);
        assert_eq!(r.poll(&[pad(0, true, 1.)]), json!({}));
        assert_eq!(r.input.queue.dropped, 0);
    }
    #[test]
    fn keys_pointers_and_the_interface_hold_actions_by_source() {
        let mut r = rig(Host::WEB, Value::Null);
        assert!(r.input.bound("Space") && !r.input.bound("KeyZ"));
        r.input.key("KeyZ", true);
        r.input.key("Space", true);
        r.input.button(0, None, true);
        r.input.button(0, Some("7"), true);
        r.input.button(-1, None, true);
        r.input.button(1, None, true);
        r.input.axis("zoom", 0.5);
        r.input.axis("zoom", 0.5);
        assert_eq!(r.poll(&[]), json!({"fire":1.,"zoom":0.5}));
        r.input.axis("zoom", -0.25);
        r.input.axis("fire", 0.);
        assert_eq!(r.poll(&[]), json!({"fire":1.,"zoom":-0.25}));
        r.input.axis("zoom", 0.);
        let trace = r.trace();
        let sources: Vec<&str> = trace.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(sources, ["keySpace", "mouse0", "point7-0", "uizoom", "uizoom", "uizoom", "uizoom"]);
        r.input.reset();
        assert_eq!(r.poll(&[]), json!({}));
    }
    #[test]
    fn a_sample_repeats_until_its_tick_commits() {
        let mut r = rig(Host::WEB, Value::Null);
        let input = &mut r.input;
        input.menu.event(json!({"kind":"go"}));
        input.key("Space", true);
        input.key("Space", false);
        input.look(50., 0., Motion::Captured, true);
        let first = input.sample(HELD);
        assert_eq!(first.values, json!({"fire":1.}).as_object().unwrap().clone());
        assert_eq!(first.pulse, json!({"uiEvents":[{"kind":"go"}],"lookX":1.}).as_object().cloned());
        assert_eq!(input.sample(HELD), first);
        input.commit();
        let next = input.sample(HELD);
        assert_eq!((next.values, next.pulse.unwrap()), (Map::new(), Map::from_iter([("lookX".into(), json!(0.7))])));
        // A reset while the frame is in flight leaves nothing for its commit to take.
        input.reset();
        input.commit();
        assert_eq!(input.sample(HELD), Sample::default());
        // Letting go of the pointer drops what was left of the turn.
        input.look(50., 0., Motion::Captured, true);
        assert_eq!(input.sample(Moment { locked: true, ..PLAY }), Sample::default());
        assert_eq!(input.sample(HELD), Sample::default());
        // A free pointer turns the held look axes for one frame.
        input.look(10., 0., Motion::Pointer, false);
        assert_eq!(input.sample(PLAY).values, json!({"lookX":0.34}).as_object().unwrap().clone());
        assert_eq!(input.sample(PLAY).values, Map::new());
    }
    #[test]
    fn captured_displacement_leaves_the_look_axes_alone() {
        let mut r = rig(Host::WEB, Value::Null);
        let input = &mut r.input;
        input.controls.look_delta = true;
        input.look(50., -20., Motion::Captured, true);
        assert_eq!(input.sample(HELD).pulse, json!({"lookDX":0.05,"lookDY":0.02}).as_object().cloned());
        // The two commits are separate, since a tick can run without being shown.
        input.commit();
        assert_eq!(input.sample(HELD).pulse, json!({"lookDX":0.05,"lookDY":0.02}).as_object().cloned());
        input.commit_look();
        assert_eq!(input.sample(HELD).pulse, None);
        // A finger still turns as a rate while the mouse is held.
        input.look(10., 0., Motion::Touch, true);
        assert_eq!(input.sample(HELD).pulse, json!({"lookX":0.59}).as_object().cloned());
    }
    #[test]
    fn rumble_reaches_the_requested_seat_and_only_live_cues_play() {
        let mut r = rig(Host::DESKTOP, json!(["", "P2"]));
        r.input.hub.take_rumble();
        let bare = Pad { rumble: false, ..idle(2) };
        r.poll(&[idle(0), idle(1), bare.clone()]);
        r.poll(&[held(0), idle(1), bare.clone()]);
        r.poll(&[idle(0), held(1), bare.clone()]);
        r.poll(&[idle(0), idle(1), bare]);
        let cue = |tick: u32, detail: Value| json!({"tick":tick,"kind":"haptic","detail":detail.to_string()});
        let pulse = |index, strong, weak, ms| Pulse { index, strong, weak, ms };
        let first = [cue(10, json!({"seat":1,"strong":0.5,"weak":0.25,"ticks":30})), json!({"tick":10,"kind":"audio","detail":"{}"})];
        r.input.rumble(&first, 10, true, false);
        assert_eq!(r.input.hub.take_rumble().pulses, [pulse(0, 0.5, 0.25, 500)]);
        // The same batch delivered again, as after a repeated state message.
        r.input.rumble(&first, 10, true, false);
        r.input.rumble(&[cue(11, json!({"strong":2,"weak":-1,"ticks":9000}))], 11, true, false);
        assert_eq!(r.input.hub.take_rumble().pulses, [pulse(0, 1., 0., 5000), pulse(1, 1., 0., 5000)]);
        // Replays, seeks, old ticks, a disabled preference and bad payloads stay silent.
        let plain = |tick| [cue(tick, json!({"strong":1,"ticks":1}))];
        r.input.rumble(&plain(12), 12, false, false);
        r.input.rumble(&plain(13), 13, true, true);
        r.input.rumble(&plain(14), 40, true, false);
        let bad = [json!({"seat":9,"ticks":1}), json!({"seat":null,"ticks":1}), json!({"seat":-1,"ticks":1}), json!({"hand":"center","ticks":1}), json!({"strong":1}), Value::Null];
        r.input.rumble(&bad.map(|detail| cue(41, detail)), 41, true, false);
        r.input.rumble(&[json!({"tick":41,"kind":"haptic","detail":"{"})], 41, true, false);
        r.input.haptics.enabled = false;
        r.input.rumble(&plain(42), 42, true, false);
        assert_eq!(r.input.hub.take_rumble(), RumbleBatch::default());
        let last = json!({"tick":11,"strong":2,"weak":-1,"ticks":9000,"reached":2});
        assert_eq!(r.input.haptics.inspect(), json!({"enabled":false,"delivered":2,"late":1,"muted":3,"invalid":7,"last":last}));
        // One shared seat: an untouched controller on the table does not shake.
        let mut solo = rig(Host::DESKTOP, Value::Null);
        solo.poll(&[idle(0), idle(1)]);
        solo.poll(&[held(0), idle(1)]);
        assert_eq!(solo.input.hub.rumble(None, 1., 0., 6.), 1);
        assert_eq!(solo.input.hub.rumble(Some(1), 1., 0., 6.), 0);
        // A controller without a motor is counted, not shaken.
        solo.poll(&[Pad { rumble: false, ..held(0) }]);
        assert_eq!(solo.input.hub.rumble(None, 1., 1., 6.), 0);
        assert_eq!(solo.input.hub.inspect()["unsupported"], 1);
    }
    #[test]
    fn rumble_is_clamped_fades_and_is_replaced_or_cancelled() {
        for (ticks, ms) in [(1., 17), (0., 17), (-10., 17), (f64::NAN, 17), (f64::NEG_INFINITY, 17), (300., 5000), (9000., 5000), (f64::INFINITY, 5000)] {
            assert_eq!(Pulse::new(0, 1.75, f64::NAN, ticks), Pulse { index: 0, strong: 1., weak: 0., ms });
        }
        let mut r = rig(Host::DESKTOP, json!(["", "P2"]));
        r.poll(&[idle(0), idle(1)]);
        r.poll(&[held(0), held(1)]);
        r.poll(&[idle(0), idle(1)]);
        let hub = &mut r.input.hub;
        hub.take_rumble();
        let active = |hub: &PadHub| hub.inspect_rumble()["active"].as_array().unwrap().iter().map(|a| json!([a["index"], a["strong"], a["weak"], a["remainingMs"]])).collect::<Vec<_>>();
        assert_eq!(hub.rumble(Some(1), 0.8, 0.4, 30.), 1);
        hub.advance_rumble(400.);
        assert_eq!(active(hub), [json!([0, 0.8, 0.4, 100.])]);
        // Halfway through the 60 ms tail.
        hub.advance_rumble(70.);
        assert_eq!(active(hub), [json!([0, 0.4, 0.2, 30.])]);
        hub.advance_rumble(35.);
        assert!(active(hub).is_empty());
        // A new effect replaces the last one, and a zero level cancels it.
        hub.rumble(None, 1., 0.5, 60.);
        hub.rumble(Some(1), 0.2, 0.1, 12.);
        assert_eq!(active(hub), [json!([0, 0.2, 0.1, 200.]), json!([1, 1., 0.5, 1000.])]);
        hub.rumble(Some(1), 0., 0., 6.);
        assert_eq!(hub.take_rumble().cancelled, [0]);
        // Unplugging cancels only that controller, waiting effects included.
        hub.rumble(None, 0.9, 0.5, 60.);
        hub.drop_pad(0, &mut r.input.queue);
        let batch = hub.take_rumble();
        assert_eq!((batch.cancelled, batch.pulses.len(), batch.pulses[0].index), (vec![0], 1, 1));
        assert_eq!(hub.inspect_rumble()["cancelled"], 2);
        hub.stop();
        assert_eq!(hub.take_rumble(), RumbleBatch { stop: true, ..RumbleBatch::default() });
        assert!(active(hub).is_empty());
    }
}
