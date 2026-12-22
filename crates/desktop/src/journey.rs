//! A reduced native counterpart of `web/journey.mjs` for single-character
//! levels without an engine interface. The page draws its menu, goal, bag
//! and dialogue as HTML. Here the window title carries that text and every
//! action still travels through the same recorded commands. Its sounds are
//! the page's own footsteps, chimes and clicks.
use crate::audio::pulse::{EFFECTS, MUSIC, Pulses};
use crate::bundle::{Bundle, Res};
use crate::input::Pad;
use crate::platform::{Mods, Options, truthy};
use crate::runtime::{Event, FrameArgs, Runtime, Size};
use crate::storage::Store;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};
use winit::window::Window;
use crate::display::{self, Display};

#[derive(Clone, Copy)]
struct Orbit {
    x: f64,
    z: f64,
    yaw: f64,
    pitch: f64,
    lift: f64,
    r: f64,
}
struct Drag {
    x: f64,
    y: f64,
    yaw: f64,
    pitch: f64,
    moved: bool,
}
pub struct Journey {
    pub runtime: Runtime,
    window: Arc<Window>,
    pub display: Display,
    store: Store,
    game: Value,
    hud: Value,
    simulation: String,
    pub mode: &'static str,
    keys: HashSet<String>,
    pressed: HashSet<usize>,
    pub pad: Option<Pad>,
    last_direction: String,
    last_receipt: String,
    dialogue: String,
    operation: u64,
    goal: Orbit,
    current: Orbit,
    terrain: Vec<f32>,
    intro: Option<Value>,
    cut: bool,
    stamp: f64,
    sequence: u32,
    drag: Option<Drag>,
    status: String,
    status_until: f64,
    title: String,
    saved: Option<String>,
    hidden: bool,
    pub tick: u32,
    errors: Vec<String>,
    pub sound: Pulses,
}
fn ease(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * (1. - (-t).exp())
}
impl Journey {
    pub fn open(bundle: Bundle, window: Arc<Window>, options: Options, mut progress: impl FnMut(f64, &str)) -> Res<Self> {
        let id = bundle.manifest["project"].as_str().unwrap_or("game").to_string();
        let store = Store::new(&crate::storage::data_dir(&id, options.data.as_deref()));
        let output = options.output_mode(&store);
        let quality = options.quality(&store);
        let size = measure(&window, quality.compact());
        let (runtime, world) = Runtime::start(bundle, window.clone(), quality, size, &output, options.scripted, &mut progress)?;
        let position = &world.initial["journey"]["position"];
        let start = Orbit { x: position[0].as_f64().unwrap_or(0.), z: position[1].as_f64().unwrap_or(0.), yaw: 0., pitch: 0.5, lift: 1.13, r: 9.7 };
        // The page starts muted until a click because a browser asks for a
        // gesture first. A desktop program plays at once. M toggles it.
        let sound = Pulses::open(options.audio.clone(), store.get("journey.sound").as_deref() != Some("off"));
        let saved = store.get(&format!("journey.{}", world.game["id"].as_str().unwrap_or(&id))).filter(|s| serde_json::from_str::<Value>(s).is_ok_and(|v| v["simulation"] == world.simulation.as_str()));
        Ok(Self {
            terrain: runtime.game.terrain(),
            runtime,
            display: Display::new(window.clone(), &store, options.window_mode.as_deref(), !options.scripted || options.data.is_some()),
            window,
            store,
            hud: world.initial,
            simulation: world.simulation,
            mode: "menu",
            keys: HashSet::new(),
            pressed: HashSet::new(),
            pad: None,
            last_direction: String::new(),
            last_receipt: String::new(),
            dialogue: String::new(),
            operation: 0,
            goal: start,
            current: start,
            intro: world.cameras.into_iter().next().map(|c| c.1),
            cut: true,
            stamp: 0.,
            sequence: 0,
            drag: None,
            status: String::new(),
            status_until: 0.,
            title: String::new(),
            saved,
            hidden: false,
            tick: 0,
            errors: vec![],
            sound,
            game: world.game,
        })
    }
    fn ground(&self, x: f64, z: f64) -> f64 {
        if self.terrain.len() < 257 * 257 {
            return 0.;
        }
        let (a, b) = ((x * 2. + 128.).clamp(0., 255.999), (z * 2. + 128.).clamp(0., 255.999));
        let (xx, zz) = (a.floor(), b.floor());
        let (o, u, v) = (zz as usize * 257 + xx as usize, a - xx, b - zz);
        let h = |i: usize| self.terrain[i] as f64;
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        mix(mix(h(o), h(o + 1), u), mix(h(o + 257), h(o + 258), u), v)
    }
    fn journey(&self) -> &Value {
        &self.hud["journey"]
    }
    fn flash(&mut self, text: impl Into<String>) {
        self.status = text.into();
        self.status_until = self.runtime.now() + 2700.;
    }
    fn begin(&mut self) {
        self.keys.clear();
        self.last_direction.clear();
        self.last_receipt.clear();
        self.dialogue.clear();
        self.cut = true;
        let seed = self.game["seed"].as_u64().unwrap_or(0) as u32;
        match self.runtime.reset(seed, 0) {
            Ok(()) => self.entered(),
            Err(reason) => self.flash(reason),
        }
    }
    fn entered(&mut self) {
        self.drain();
        let p = self.journey()["position"].clone();
        self.goal.x = p[0].as_f64().unwrap_or(self.goal.x);
        self.goal.z = p[1].as_f64().unwrap_or(self.goal.z);
        self.current = self.goal;
        self.cut = true;
        self.play();
    }
    fn play(&mut self) {
        self.sound.rebase();
        self.mode = "playing";
        self.stamp = 0.;
        self.dialogue.clear();
        self.sync();
    }
    fn pause(&mut self) {
        if self.mode == "playing" {
            self.stop_walking();
            self.mode = "paused";
        }
    }
    fn command(&mut self, action: &str, data: Value) {
        if self.mode != "playing" || truthy(&self.hud["outcome"]) {
            return;
        }
        self.operation += 1;
        let id = format!("cmd-{}-{}", self.tick, self.operation);
        let mut command = json!({"id":id,"seat":0,"action":action});
        if let (Some(command), Some(data)) = (command.as_object_mut(), data.as_object()) {
            command.extend(data.clone());
        }
        if let Err(reason) = self.runtime.order(&command) {
            self.flash(if reason.is_empty() { "Action unavailable".into() } else { reason });
        }
    }
    fn use_prompt(&mut self) {
        match self.journey()["prompt"]["id"].clone() {
            Value::Null => self.flash("Move closer to interact"),
            entity => self.command("use", json!({"entity":entity})),
        }
    }
    fn stop_walking(&mut self) {
        self.keys.clear();
        if !self.last_direction.is_empty() {
            self.command("hold", json!({}));
            self.last_direction.clear();
        }
    }
    fn sync(&mut self) {
        if self.mode != "playing" {
            return;
        }
        let receipt = &self.hud["receipt"];
        if let Some(id) = receipt["id"].as_str().filter(|id| *id != self.last_receipt) {
            self.last_receipt = id.into();
            if receipt["accepted"] != true {
                let reason = receipt["reason"].as_str().unwrap_or_default();
                let text = match reason {
                    "invalid_goal" => "That ground is out of reach".to_string(),
                    "needs_item" => "Missing an item".into(),
                    "in_dialogue" => "Choose a reply first".into(),
                    "already_used" => "Already complete".into(),
                    other => other.replace('_', " "),
                };
                self.flash(text);
            }
        }
        let j = self.journey();
        let key = if truthy(&j["dialogue"]) { j["actor"]["dialogue"].to_string() } else { String::new() };
        if key != self.dialogue {
            self.dialogue = key;
            self.keys.clear();
            self.last_direction.clear();
        }
        if truthy(&self.hud["outcome"]) {
            self.mode = "result";
        }
    }
    /// The page's cover, goal line, bag and dialogue, as one line of text.
    fn caption(&mut self) -> String {
        let delay = self.runtime.delay();
        let name = self.game["name"].as_str().unwrap_or("PsychoEngine");
        if let Some(delay) = delay {
            return format!("{name} — {delay}");
        }
        let j = self.journey();
        let line = match self.mode {
            "menu" => format!("Enter to start{}", if self.saved.is_some() { " · F9 to resume" } else { "" }),
            "paused" => "Paused · Esc to resume".into(),
            "result" => {
                let done = self.hud["outcome"]["winner"] == 0;
                format!("{} · Enter to play again", if done { j["goal"]["message"].as_str().unwrap_or("Journey complete") } else { "Time is up" })
            }
            _ if !self.dialogue.is_empty() => {
                let node = &j["dialogue"]["node"];
                let choices: Vec<String> = node["choices"].as_array().into_iter().flatten().enumerate().map(|(i, c)| format!("[{}] {}", i + 1, c["label"].as_str().unwrap_or_default())).collect();
                format!("{}: {}  {}", j["dialogue"]["name"].as_str().unwrap_or_default(), node["text"].as_str().unwrap_or_default(), choices.join("  "))
            }
            _ => {
                let required: Vec<&Value> = j["goal"]["requires"].as_array().into_iter().flatten().collect();
                let completed = |id: &Value| j["actor"]["completed"].as_array().is_some_and(|c| c.contains(id));
                let complete = required.iter().filter(|id| completed(id)).count();
                let next = j["choices"].as_array().into_iter().flatten().find(|c| required.contains(&&c["entity"]) && !truthy(&c["completed"]) && c["reason"] != "prerequisite").filter(|_| complete < required.len());
                let target = next.unwrap_or(&j["goal"]);
                let mut line = format!("{} · {} m", target["name"].as_str().unwrap_or_default(), (target["distanceCm"].as_f64().unwrap_or(0.) / 100.).ceil());
                if !required.is_empty() {
                    line += &format!(" · {complete} / {} stops", required.len());
                }
                if let Some(prompt) = j["prompt"]["prompt"].as_str() {
                    line += &format!(" · E: {prompt}");
                }
                line
            }
        };
        if self.runtime.now() < self.status_until { format!("{name} — {} — {line}", self.status) } else { format!("{name} — {line}") }
    }

    pub fn key(&mut self, code: &str, down: bool, repeat: bool, mods: Mods, typed: Option<&str>) {
        if !down {
            self.keys.remove(code);
            return;
        }
        if self.runtime.opening() {
            return;
        }
        if display::shortcut(code, mods) {
            if !repeat {
                self.display.toggle();
            }
            return;
        }
        if mods.control || mods.alt || mods.meta {
            return;
        }
        match (code, self.mode) {
            ("KeyM", _) if !repeat => {
                let on = !self.sound.on;
                self.sound.set(on);
                self.sound.ui("pick");
                let _ = self.store.set("journey.sound", if on { "on" } else { "off" });
                return self.flash(if on { "Sound on" } else { "Sound off" });
            }
            ("Escape", "paused") => return self.play(),
            ("Escape", _) if !self.dialogue.is_empty() => return self.command("cancel", json!({})),
            ("Escape", _) => return self.pause(),
            ("Enter" | "Space", "menu" | "result") if !repeat => return self.begin(),
            ("F9", "menu" | "paused") => {
                if let Some(saved) = self.saved.clone() {
                    match self.runtime.restore(&saved, false, None) {
                        Ok(_) => self.entered(),
                        Err(reason) => self.flash(format!("This save could not be restored. {reason}")),
                    }
                }
                return;
            }
            _ => {}
        }
        if self.mode != "playing" || repeat {
            return;
        }
        if !self.dialogue.is_empty() {
            if let Some(n) = typed.and_then(|t| t.parse::<usize>().ok()).filter(|n| (1..=8).contains(n)) {
                if n <= self.journey()["dialogue"]["node"]["choices"].as_array().map_or(0, Vec::len) {
                    self.command("choose", json!({"target":n-1}));
                }
            }
            return;
        }
        match code {
            "KeyE" => self.use_prompt(),
            "Space" => self.command("dash", json!({})),
            "F5" => {
                let record = self.runtime.checkpoint().record;
                let key = format!("journey.{}", self.game["id"].as_str().unwrap_or("game"));
                let kept = self.store.set(&key, &record).is_ok();
                self.saved = Some(record);
                self.flash(if kept { "Journey saved" } else { "Storage unavailable. Save kept for this run." });
            }
            _ => {
                self.keys.insert(code.into());
            }
        }
    }
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64) {
        match kind {
            "pointerdown" if self.mode == "playing" && self.dialogue.is_empty() => {
                self.drag = Some(Drag { x, y, yaw: self.goal.yaw, pitch: self.goal.pitch, moved: false });
            }
            "pointerdown" if matches!(self.mode, "menu" | "result") && !self.runtime.opening() => self.begin(),
            "pointermove" => {
                if let Some(drag) = &mut self.drag {
                    let (dx, dy) = (x - drag.x, y - drag.y);
                    drag.moved |= dx.hypot(dy) > 5.;
                    if drag.moved {
                        self.goal.yaw = drag.yaw - dx * 0.007;
                        self.goal.pitch = (drag.pitch + dy * 0.006).clamp(0.13, 1.38);
                    }
                }
            }
            "pointerup" | "pointercancel" => self.drag = None,
            _ => {}
        }
    }
    pub fn wheel(&mut self, delta: f64) {
        self.goal.r = (self.goal.r * (delta * 0.002).exp()).clamp(3., 24.);
    }
    pub fn focus(&mut self, focused: bool) {
        if !focused {
            self.stop_walking();
            self.drag = None;
        }
    }
    pub fn visible(&mut self, visible: bool) {
        self.stamp = 0.;
        self.hidden = !visible;
        if visible {
            self.sound.output.resume();
        } else {
            self.pause();
            self.sound.output.suspend();
        }
    }
    pub fn resized(&mut self) {
        self.cut = true;
    }
    fn direction(&mut self, dt: f64) {
        let held = |keys: &HashSet<String>, ids: &[&str]| ids.iter().any(|k| keys.contains(*k)) as i32 as f64;
        let mut x = held(&self.keys, &["KeyD", "ArrowRight"]) - held(&self.keys, &["KeyA", "ArrowLeft"]);
        let mut z = held(&self.keys, &["KeyS", "ArrowDown"]) - held(&self.keys, &["KeyW", "ArrowUp"]);
        let mut turn = held(&self.keys, &["KeyX"]) - held(&self.keys, &["KeyZ"]);
        if let Some(pad) = self.pad.clone() {
            let stick = |i: usize| if pad.axes[i].abs() > 0.2 { pad.axes[i] } else { 0. };
            x += stick(0);
            z += stick(1);
            turn += stick(2);
            for i in [0usize, 1, 2, 9] {
                if pad.buttons[i] < 0.5 {
                    self.pressed.remove(&i);
                    continue;
                }
                if !self.pressed.insert(i) {
                    continue;
                }
                match i {
                    9 => self.pause(),
                    1 => self.command("cancel", json!({})),
                    2 => self.command("dash", json!({})),
                    _ if !self.dialogue.is_empty() => self.command("choose", json!({"target":0})),
                    _ => self.use_prompt(),
                }
            }
        }
        if !self.dialogue.is_empty() || self.mode != "playing" {
            return;
        }
        self.goal.yaw += turn * dt * 1.88;
        if x != 0. || z != 0. {
            let (s, c) = self.goal.yaw.sin_cos();
            let round = |v: f64| (v * 20. + 0.5).floor() as i64 * 50;
            let facing = [round(x * c + z * s), round(z * c - x * s)];
            let key = format!("{}/{}", facing[0], facing[1]);
            if key != self.last_direction {
                self.command("walk", json!({"facing":facing}));
                self.last_direction = key;
            }
        } else if !self.last_direction.is_empty() {
            self.stop_walking();
        }
    }
    fn shot(&mut self, dt: f64) -> Value {
        let (aspect, portrait) = {
            let s = self.window.inner_size();
            (s.width as f64 / s.height.max(1) as f64, s.height as f64 > s.width as f64 * 1.14)
        };
        let _ = aspect;
        if let (true, Some(intro)) = (self.mode == "menu", &self.intro) {
            let mut shot = json!({"eye":intro["eye"],"target":intro["target"],"fov":intro["fov"]});
            if portrait {
                shot["target"][0] = self.journey()["position"][0].clone();
                shot["fov"] = json!((intro["fov"].as_f64().unwrap_or(45.) * 1.42).min(80.));
            }
            return shot;
        }
        let p = &self.hud["journey"]["position"];
        if let (Some(x), Some(z)) = (p[0].as_f64(), p[1].as_f64()) {
            self.goal.x = x;
            self.goal.z = z;
        }
        let t = dt.min(0.14) * 11.;
        let (g, c) = (self.goal, &mut self.current);
        c.x = ease(c.x, g.x, t);
        c.z = ease(c.z, g.z, t);
        c.pitch = ease(c.pitch, g.pitch, t);
        c.lift = ease(c.lift, g.lift, t);
        c.r = ease(c.r, g.r, t);
        c.yaw = ease(c.yaw, c.yaw + (g.yaw - c.yaw).sin().atan2((g.yaw - c.yaw).cos()), t);
        let c = self.current;
        let range = c.r * c.pitch.cos();
        let target = [c.x, self.ground(c.x, c.z) + c.lift.max(0.12), c.z];
        let mut eye = [c.x + range * c.yaw.sin(), target[1] + c.r * c.pitch.sin(), c.z + range * c.yaw.cos()];
        eye[1] = eye[1].max(self.ground(eye[0], eye[2]) + 0.67);
        json!({"eye":eye,"target":target,"fov":FOV,"focus":0})
    }
    fn drain(&mut self) {
        for event in self.runtime.take_events() {
            match event {
                Event::State { hud, events, all, .. } => {
                    if !all && self.mode == "playing" {
                        self.play_events(&events, &self.hud["journey"]["actor"]["walked"].clone(), &hud["journey"]["actor"]["walked"]);
                    }
                    self.hud = hud;
                    self.sync();
                }
                Event::Notice { text, reason } => {
                    self.errors.push(if reason.is_empty() { text.clone() } else { reason });
                    self.flash(text);
                }
                _ => {}
            }
        }
    }
    /// `playEvents` of the page: a click for each dialogue line, a rush for
    /// a dash, chimes for a completed stop or journey, and a footstep each
    /// 74 cm walked.
    fn play_events(&mut self, events: &[Value], before: &Value, after: &Value) {
        let s = &mut self.sound;
        for e in events {
            match e["kind"].as_str().unwrap_or_default() {
                "dialogue.line" => s.ui("pick"),
                "ability.started" => s.pulse(EFFECTS, "noise", 376., 0.44, 0.33, 0., 0., 0.13, 376.),
                kind @ ("interaction.completed" | "match.ended") => {
                    let notes: &[f64] = if kind == "match.ended" { &[293.66, 440., 587.33, 739.99, 880.] } else { &[440., 659.25, 880.] };
                    for (i, &hz) in notes.iter().enumerate() {
                        s.pulse(MUSIC, "sine", hz, 2., 0.145, 0., 0.13 * i as f64, 0.011, hz);
                        s.pulse(MUSIC, "triangle", hz / 2., 2.2, 0.047, 0., 0.13 * i as f64, 0.036, hz / 2.);
                    }
                }
                _ => {}
            }
        }
        let steps = |v: &Value| (v.as_f64().unwrap_or(0.) / 74.).floor();
        let step = steps(after);
        if step > steps(before) {
            let pan = if step as i64 % 2 == 1 { 0.12 } else { -0.12 };
            let hz = 403. + (step as i64 % 5) as f64 * 27.;
            s.pulse(EFFECTS, "noise", hz, 0.155, 0.18, pan, 0., 0.009, hz);
            s.pulse(EFFECTS, "sine", 106., 0.114, 0.087, pan, 0., 0.004, 62.);
        }
    }
    pub fn frame(&mut self, time: f64) -> Res<bool> {
        if self.display.update() {
            self.resized();
        }
        self.sound.output.pump();
        if self.hidden {
            if let Err(reason) = self.runtime.load_unseen()
                && !self.runtime.recover(&reason)
            {
                return Err(reason);
            }
            return Ok(false);
        }
        let dt = if self.stamp != 0. { (time - self.stamp) / 1000. } else { 0. };
        if self.stamp != 0. && dt < if self.mode != "playing" || self.runtime.compact { 0.027 } else { 0.013 } {
            return Ok(false);
        }
        self.stamp = time;
        if self.mode == "playing" {
            self.direction(dt);
        }
        let camera = self.shot(if dt > 0. { dt } else { 0.016 });
        self.sequence += 1;
        let playing = self.mode == "playing";
        let args = FrameArgs {
            elapsed: dt.min(0.2),
            speed: if playing { 1. } else { 0. },
            cut: self.cut,
            rebuild: self.cut,
            time: time / 1000.,
            sequence: self.sequence,
            menu: self.mode == "menu",
            defer_detail: false,
            interface: None,
            stop_at_tick: None,
            input: None,
            pulse: None,
            selected: vec![],
            camera: Some(camera),
            reduced_motion: false,
            target_ms: 1000. / if playing && !self.runtime.compact { 60. } else { 30. },
        };
        self.cut = false;
        let size = measure(&self.window, self.runtime.compact);
        let out = match self.runtime.frame(size, args) {
            Ok(out) => out,
            Err(reason) if self.runtime.recover(&reason) => {
                self.cut = true;
                self.stamp = 0.;
                self.flash("Restoring graphics");
                return Ok(false);
            }
            Err(reason) => return Err(reason),
        };
        self.drain();
        if let Some(out) = &out {
            self.tick = out.tick;
        }
        let title = self.caption();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        Ok(out.is_some())
    }
    pub fn failed(&mut self, _reason: &str) {}
    pub fn inspect(&mut self) -> Value {
        json!({"game":self.game["id"],"build":self.runtime.bundle.build(),"shell":"journey","phase":self.mode,"tick":self.tick,"hud":self.hud,
            "errors":self.errors,"title":self.title,"simulation":self.simulation,"camera":{"yaw":self.current.yaw,"pitch":self.current.pitch,"r":self.current.r},
            "display":self.display.inspect(&self.window),"metrics":{"occludedFrames":self.runtime.occluded_frames(),"frames":self.sequence,"frameTime":self.runtime.times.report()},"audio":self.sound.inspect(),"digest":self.runtime.game.digest()})
    }
}
const FOV: f64 = 49.;
fn measure(window: &Window, compact: bool) -> Size {
    let physical = window.inner_size();
    let factor = window.scale_factor().max(0.25);
    let (width, height) = (physical.width.max(64), physical.height.max(48));
    let (w, h) = (width as f64 / factor, height as f64 / factor);
    let scale = factor.min(if compact { 1280. } else { 1920. } / w).min(1080. / h);
    Size {
        width,
        height,
        resolve_width: ((w * scale).round() as u32).max(64),
        resolve_height: ((h * scale).round() as u32).max(48),
        scale: if compact { 0.8 } else { 0.94 },
        anti_aliasing: "tsr",
    }
}
