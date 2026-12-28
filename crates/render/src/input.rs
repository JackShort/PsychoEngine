//! Input rules shared by the web and desktop players, so each is written once.
//! The browser page runs them in its own small instance of this module (see
//! `page`), and the desktop player calls them directly. Reading devices and
//! holding the pointer stay in each player.
//!
//! Device state belongs to the player. The simulation receives only named
//! actions and levels. Each frame a player polls its controllers, takes a
//! `sample` for the next tick, and calls `commit` once a tick has used it.
pub mod arcade;
mod family;
pub mod interaction;
pub mod pointer;
mod haptics;
mod keys;
mod look;
mod menu;
mod pads;
#[cfg(target_arch = "wasm32")]
mod page;
mod queue;
#[cfg(any(test, target_arch = "wasm32"))]
mod surface;
#[cfg(any(test, target_arch = "wasm32"))]
mod tracked;
pub use family::Family;
pub use haptics::{Cue, Haptics};
pub use world::controls::Modifiers;
pub use look::Motion;
pub use menu::MenuQueue;
pub use pads::{LOCAL_SEATS, Pad, PadHub, Pulse, RumbleBatch, radial};
pub use queue::{ActionQueue, Binding, Change, Levels};
use look::{Aim, Fingers, LookDelta};
use serde_json::{Map, Value};

/// The one rule on which the two players still differ: the order in which
/// controllers, the buttons they release and the sampled levels are listed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// First come, first listed, as the page does.
    Arrival,
    /// By index, seat, button or name, as the desktop player does.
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

/// Presentation-only look preview configuration resolved from `controls.lookPreview`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookPreviewConfig {
    pub yaw_rad: f64,
    pub pitch_rad: f64,
    pub max_pitch_deg: f64,
    pub viewmodel: bool,
}

/// The game's checked controls, as `Game::bindings` resolves them.
#[derive(Clone, Debug)]
pub struct Controls {
    pub bindings: Vec<Binding>,
    keys: keys::KeyMap,
    pub movement: bool,
    pub look: bool,
    pub look_delta: bool,
    pub look_preview: Option<LookPreviewConfig>,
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
        let bindings = Binding::list(mapping);
        let look_delta = mapping["lookDelta"] == true;
        let look_preview = if look_delta {
            match mapping.get("lookPreview") {
                Some(Value::Bool(true)) => Some(LookPreviewConfig {
                    yaw_rad: 1.0,
                    pitch_rad: 1.0,
                    max_pitch_deg: 89.0,
                    viewmodel: true,
                }),
                Some(Value::Object(obj)) => Some(LookPreviewConfig {
                    yaw_rad: obj.get("yawRad").and_then(Value::as_f64).unwrap_or(1.0).clamp(0., 10.),
                    pitch_rad: obj.get("pitchRad").and_then(Value::as_f64).unwrap_or(1.0).clamp(0., 10.),
                    max_pitch_deg: obj.get("maxPitchDeg").and_then(Value::as_f64).unwrap_or(89.0).clamp(1., 89.9),
                    viewmodel: obj.get("viewmodel").and_then(Value::as_bool).unwrap_or(true),
                }),
                _ => None,
            }
        } else {
            None
        };
        Self {
            keys: keys::KeyMap::new(&bindings),
            bindings,
            movement: mapping["move"] == true,
            look: mapping["look"] == true,
            look_delta,
            look_preview,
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
    pub fingers: Fingers,
    modifiers: Modifiers,
    capture: Modifiers,
    aim: Aim,
    look_delta: LookDelta,
    levels: Levels,
    pulsed: bool,
}
impl PlayerInput {
    pub fn new(order: Order) -> Self {
        Self {
            order,
            controls: Controls::default(),
            queue: ActionQueue::default(),
            hub: PadHub::new(order),
            haptics: Haptics::default(),
            menu: MenuQueue::default(),
            fingers: Fingers::default(),
            modifiers: Modifiers::default(),
            capture: Modifiers::default(),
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
        self.clear_queue();
        self.fingers = Fingers::default();
        self.aim = Aim::default();
        self.look_delta = LookDelta::default();
        self.menu.reset();
        self.hub.reset();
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
        // A free pointer moves when somebody knocks against the table.
        if motion != Motion::Pointer {
            self.hub.set_aside();
        }
        if motion == Motion::Captured && self.controls.look_delta {
            self.look_delta.add(dx, dy, &self.controls);
        } else {
            self.aim.add(dx, dy, motion == Motion::Touch, locked, &self.controls);
        }
    }
    /// A finger moved. It turns the view only while the game is in play.
    pub fn slide(&mut self, id: i64, at: [f64; 2], playing: bool, locked: bool) {
        if let Some([dx, dy]) = self.fingers.slide(id, at).filter(|_| playing && self.controls.look) {
            self.look(dx, dy, Motion::Touch, locked);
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
    /// Record the intra-tick fraction (`[0.0, 1.0]`) for subsequent discrete
    /// action presses, or `None` to leave them unstamped.
    pub fn set_subtick(&mut self, fraction: Option<f64>) {
        self.queue.set_subtick(fraction);
    }
    /// Input for the next frame. Transitions, records and displacements repeat
    /// in every sample until a tick commits them.
    pub fn sample(&mut self, now: Moment) -> Sample {
        let mut levels = std::mem::take(&mut self.levels);
        if !now.locked && self.aim.moved() {
            levels.set("lookX", self.aim.level[0]);
            levels.set("lookY", self.aim.level[1]);
        }
        let mut values = if now.menu || !now.focused { Map::new() } else { self.queue.sample(levels, self.order) };
        if self.hub.seats() > 1 && now.playing && !now.menu && now.focused {
            // A vote on skipping a sequence counts them. The run records them only for that.
            values.insert(world::network_view::VOTERS.into(), self.hub.taken_seats().into());
        }
        let mut pulse = self.menu.offer().filter(|_| now.playing).cloned();
        if now.playing && !now.menu && now.focused {
            let subtick = self.queue.sample_subtick();
            if !subtick.is_empty() {
                pulse.get_or_insert_with(Map::new).insert("subtick".into(), Value::Object(subtick));
            }
        }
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
    /// Presentation-only uncommitted look displacement `[lookDX, lookDY]` when
    /// `controls.lookPreview` is enabled and the pointer is captured.
    pub fn look_preview_delta(&self, captured: bool) -> [f64; 2] {
        if captured && self.controls.look_preview.is_some() {
            self.look_delta.preview()
        } else {
            [0., 0.]
        }
    }
    /// A tick used the last sample, whether or not its frame is shown.
    pub fn commit(&mut self) {
        self.queue.commit();
        self.aim.commit();
        self.look_delta.commit();
        if std::mem::take(&mut self.pulsed) {
            self.menu.clear();
        }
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
        voters: Value,
    }
    fn rig(order: Order, players: Value) -> Rig {
        let mut input = PlayerInput::new(order);
        input.bind(&json!({"bindings":[{"id":"fire","sign":1,"ref":"fire+","keys":["Space"],"button":0,"mouse":0,"action":true},{"id":"crouch","sign":1,"ref":"crouch+","keys":["KeyC"],"button":3,"action":true}],
            "move":true,"look":true,"moveDeadzone":0.2,"lookDeadzone":0.2,"trigger":0.45,"sensitivity":1,"players":players}));
        Rig { input, keys: vec![], voters: Value::Null }
    }
    fn pad(index: usize, held: bool, x: f64) -> Pad {
        let mut buttons = vec![0.; 16];
        buttons[0] = f64::from(held);
        Pad { index, id: format!("pad-{index}"), buttons, axes: [x, 0., 0., 0.], rumble: true, family: None }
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
            let mut values = self.input.sample(now).values;
            self.voters = values.remove("voters").unwrap_or_default();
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
    fn a_dropped_controller_was_in_use_or_not() {
        let mut r = rig(Order::Index, Value::Null);
        let drop = |r: &mut Rig, index| r.input.hub.drop_pad(index, &mut r.input.queue);
        r.poll(&[idle(0), idle(1)]);
        assert!(!drop(&mut r, 0), "it only lay there");
        r.poll(&[idle(0), idle(1)]);
        r.poll(&[held(0), idle(1)]);
        r.poll(&[idle(0), idle(1)]);
        assert!(!drop(&mut r, 1), "the other one is in use");
        // Also when another window has the focus, where no controller is read.
        r.input.poll(&[], false);
        assert!(drop(&mut r, 0) && !drop(&mut r, 0));
        // Its owner went on with the keyboard, or with the stick again.
        r.poll(&[idle(0)]);
        r.poll(&[held(0)]);
        r.input.key("KeyC", true);
        r.poll(&[held(0)]);
        assert!(!drop(&mut r, 0));
        r.poll(&[idle(0)]);
        r.poll(&[pad(0, false, 1.)]);
        r.input.look(3., 0., Motion::Pointer, false);
        assert!(drop(&mut r, 0));
        // With a seat of its own a controller always belongs to somebody.
        let mut r = rig(Order::Index, json!(["", "P2"]));
        r.poll(&[idle(0), idle(1)]);
        r.poll(&[idle(0), held(1)]);
        r.input.key("KeyC", true);
        assert!(!drop(&mut r, 0));
        // The poll can miss it before the browser says so.
        r.poll(&[]);
        assert!(drop(&mut r, 1) && !drop(&mut r, 1));
        // It returns to its seat without a press.
        r.poll(&[idle(1)]);
        assert!(drop(&mut r, 1));
    }
    #[test]
    fn the_names_shown_are_those_of_the_controller_used_last() {
        for order in [Order::Arrival, Order::Index] {
            let shown = |r: &Rig| r.input.hub.controller();
            let family = |r: &Rig| shown(r)["family"].clone();
            let [ps, xbox] = ["PlayStation 5 controller", "Xbox Controller"];
            let mut r = rig(order, Value::Null);
            assert_eq!(shown(&r), Value::Null);
            // One that nobody has touched counts while there is no other.
            r.poll(&[named(xbox, idle(0)), named(ps, idle(4))]);
            assert_eq!((family(&r), &shown(&r)["inUse"]), (json!("xbox"), &json!(false)));
            r.poll(&[named(xbox, idle(0)), named(ps, held(4))]);
            assert_eq!((family(&r), &shown(&r)["inUse"], &shown(&r)["buttons"][8]), (json!("playstation"), &json!(true), &json!("Create")));
            // A button that is only held does not take the names back.
            r.poll(&[named(xbox, held(0)), named(ps, held(4))]);
            r.poll(&[named(xbox, held(0)), named(ps, pad(4, true, 1.))]);
            assert_eq!(family(&r), "playstation");
            // The keyboard leaves the names, and says that it is in use.
            r.input.key("KeyC", true);
            assert_eq!((family(&r), &shown(&r)["inUse"]), (json!("playstation"), &json!(false)));
            // A window without the focus reads no controller.
            r.input.poll(&[], false);
            assert_eq!(family(&r), "playstation");
            r.poll(&[named(xbox, idle(0)), named(ps, idle(4))]);
            assert_eq!(family(&r), "playstation");
            // Pulled out, it leaves them to the one that is still there.
            r.input.hub.drop_pad(4, &mut r.input.queue);
            assert_eq!(family(&r), "xbox");
            r.input.hub.drop_pad(0, &mut r.input.queue);
            assert_eq!(shown(&r), Value::Null);
        }
    }
    #[test]
    fn each_seat_has_the_names_of_its_own_controller() {
        let mut r = rig(Order::Index, json!(["", "P2", "P3"]));
        let [ps, switch] = ["PlayStation 4 controller", "Switch Pro controller"];
        r.poll(&[named(ps, idle(4)), named(switch, idle(5))]);
        assert_eq!(r.input.hub.controller()["seats"], json!([null, null, null]));
        r.poll(&[named(ps, held(4)), named(switch, idle(5))]);
        r.poll(&[named(ps, idle(4)), named(switch, held(5))]);
        let shown = r.input.hub.controller();
        assert_eq!((&shown["family"], &shown["seats"][0]), (&json!("nintendo"), &Value::Null));
        assert_eq!((&shown["seats"][1]["family"], &shown["seats"][2]["buttons"][0]), (&json!("playstation"), &json!("B")));
        r.input.hub.drop_pad(4, &mut r.input.queue);
        assert_eq!(r.input.hub.controller()["seats"][1], Value::Null);
    }
    #[test]
    fn the_make_never_reaches_the_simulation() {
        let play = |id: &str| {
            let mut r = rig(Order::Index, Value::Null);
            let states = [idle(0), pad(0, true, 0.5), pad(0, true, -1.), idle(0)];
            let samples: Vec<Value> = states.into_iter().map(|p| r.poll(&[named(id, p)])).collect();
            (samples, r.trace(), r.input.poll(&[named(id, held(0))], true))
        };
        let xbox = play("Xbox Controller");
        for id in ["PlayStation 5 controller", "Switch Pro controller", "?"] {
            assert_eq!(play(id), xbox, "{id}");
        }
    }
    #[test]
    fn every_controller_drives_a_single_seat() {
        for order in [Order::Arrival, Order::Index] {
            let mut r = rig(order, Value::Null);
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
        let mut r = rig(Order::Arrival, json!(["", "P2", "P3"]));
        // Nothing joins while idle, and a press made during connection is ignored.
        assert_eq!(r.poll(&[idle(0), held(1)]), json!({}));
        assert_eq!((r.seats(), &r.voters), (json!({"pad-0":null,"pad-1":null}), &json!([0])));
        r.poll(&[held(0), idle(1)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":null}));
        // The joining press itself is not an action.
        assert_eq!(r.poll(&[held(0), idle(1)]), json!({}));
        r.poll(&[idle(0), held(1)]);
        r.poll(&[idle(0), idle(1)]);
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-1":2}));
        assert_eq!(r.poll(&[pad(0, true, 1.), pad(1, false, -1.)]), json!({"moveXP2":1.,"moveXP3":-1.,"fireP2":1.}));
        assert_eq!(r.voters, json!([0, 1, 2]));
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
        assert_eq!(r.voters, json!([0, 1]));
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
        assert_eq!((&r.keys[..], &r.voters), (&["Accept", "Accept"][..], &Value::Null));
        // A pause forgets held buttons, never the seats.
        r.input.reset();
        assert_eq!(r.seats(), json!({"pad-0":1,"pad-2":0,"pad-3":2}));
    }
    /// The two players' recorded difference. See `Order`.
    #[test]
    fn order_decides_releases_but_not_returning_seats() {
        for (order, released) in [(Order::Arrival, ["pad3", "pad0"]), (Order::Index, ["pad0", "pad3"])] {
            // Two controllers with one name leave from seat 2 and then seat 1.
            // The first to return gets the seat that was left first.
            let mut r = rig(order, json!(["", "P2", "P3"]));
            let twin = |i: usize, down| named("twin", pad(i, down, 0.));
            r.poll(&[twin(0, false), twin(1, false)]);
            r.poll(&[twin(0, true), twin(1, false)]);
            r.poll(&[twin(0, false), twin(1, true)]);
            r.poll(&[twin(0, false)]);
            r.poll(&[]);
            r.poll(&[twin(0, false)]);
            assert_eq!(r.seats(), json!({"twin":2}));
            // Unplugging releases buttons in the order they were pressed, or by index.
            let mut r = rig(order, Value::Null);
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
        }
    }
    #[test]
    fn a_new_list_of_seats_stops_rumble() {
        let mut r = rig(Order::Arrival, json!(["", "P2"]));
        assert!(r.input.hub.take_rumble().stop);
        r.input.bind(&json!({"players":["","P2"]}));
        assert!(!r.input.hub.take_rumble().stop);
        r.input.bind(&json!({}));
        assert!(r.input.hub.take_rumble().stop);
    }
    #[test]
    fn controllers_pass_through_neutral_and_switch_menus() {
        let mut r = rig(Order::Index, Value::Null);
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
        let mut r = rig(Order::Arrival, Value::Null);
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
        let mut r = rig(Order::Arrival, Value::Null);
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
        let mut r = rig(Order::Arrival, Value::Null);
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
        let mut r = rig(Order::Arrival, Value::Null);
        let input = &mut r.input;
        input.controls.look_delta = true;
        input.look(50., -20., Motion::Captured, true);
        assert_eq!(input.sample(HELD).pulse, json!({"lookDX":0.05,"lookDY":0.02}).as_object().cloned());
        input.commit();
        assert_eq!(input.sample(HELD).pulse, None);
        // A finger still turns as a rate while the mouse is held.
        input.look(10., 0., Motion::Touch, true);
        assert_eq!(input.sample(HELD).pulse, json!({"lookX":0.59}).as_object().cloned());
    }
    #[test]
    fn each_finger_turns_the_view_from_its_own_last_position() {
        let mut r = rig(Order::Index, Value::Null);
        let input = &mut r.input;
        input.fingers.land(1, [100., 100.], false);
        input.fingers.land(2, [400., 100.], false);
        input.fingers.land(3, [10., 10.], true);
        assert_eq!(input.fingers.inspect(), json!([{"control":false},{"control":false},{"control":true}]));
        input.slide(1, [103., 100.], true, false);
        input.slide(2, [402., 100.], true, false);
        // On a control, never landed, and outside play.
        input.slide(3, [90., 10.], true, false);
        input.slide(4, [90., 10.], true, false);
        input.slide(1, [110., 100.], false, false);
        assert_eq!(input.sample(PLAY).values, json!({"lookX":0.295}).as_object().unwrap().clone());
        // Moves outside play still count as the last position.
        input.slide(1, [111., 100.], true, false);
        assert_eq!(input.sample(PLAY).values, json!({"lookX":0.059}).as_object().unwrap().clone());
        input.fingers.lift(1);
        input.slide(1, [150., 100.], true, false);
        input.reset();
        input.slide(2, [450., 100.], true, false);
        assert_eq!(input.sample(PLAY).values, Map::new());
    }
    #[test]
    fn rumble_reaches_the_requested_seat_and_only_live_cues_play() {
        let mut r = rig(Order::Index, json!(["", "P2"]));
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
        let mut solo = rig(Order::Index, Value::Null);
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
        let mut r = rig(Order::Index, json!(["", "P2"]));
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
