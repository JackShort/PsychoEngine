//! The native counterpart of `web/platform.mjs`: device adapters only. The
//! portable engine tree owns focus, hit testing, layout, typography,
//! animation, semantic actions and all visible game UI.
use crate::audio::{
    self, Output,
    mixer::{Library, Mixer, Prefs, audio_config},
};
use crate::bundle::{Bundle, Res};
use crate::display::{self, Display};
use crate::input::{ActionQueue, Binding, Haptics, Pad, PadHub, round3};
use crate::pacing::{Cadence, Memory, Resolution};
use crate::runtime::{Event, FrameArgs, FrameOut, LiveSwapOptions, Runtime, Size};
use crate::storage::{Saves, Store};
use crate::video::Video;
use serde_json::{Map, Value, json};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};
use winit::window::{CursorGrabMode, Window};

pub fn truthy(v: &Value) -> bool {
    !(v.is_null() || *v == false || *v == 0 || *v == "")
}
fn sample<T>(list: &mut VecDeque<T>, value: T, limit: usize) {
    list.push_back(value);
    if list.len() > limit {
        list.pop_front();
    }
}

#[derive(Clone, Copy, Default)]
pub struct Mods {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

/// What the page asks of pointer lock, on a window.
pub struct Cursor {
    // Scripted input owns a virtual pointer. A real grab on macOS can
    // disconnect the desktop cursor from the mouse even without focus.
    window: Option<Arc<Window>>,
    mode: String,
    pub active: bool,
    pub locked: bool,
    error: Option<String>,
    attempts: u32,
}
impl Cursor {
    fn new(window: Option<Arc<Window>>) -> Self {
        Self { window, mode: "visible".into(), active: false, locked: false, error: None, attempts: 0 }
    }
    fn read(&self) -> Value {
        let actual = if self.locked { "captured" } else if self.active && self.mode != "visible" { "hidden" } else { "visible" };
        json!({"mode":self.mode,"actual":actual,"supported":true,"simulated":self.window.is_none(),"locked":self.locked,"pending":false,"error":self.error,"attempts":self.attempts})
    }
    fn unlock(&mut self) {
        if self.locked {
            if let Some(window) = &self.window {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
            }
            self.locked = false;
        }
    }
    fn set(&mut self, mode: &str) -> bool {
        if !["visible", "hidden", "captured"].contains(&mode) {
            return false;
        }
        if mode != self.mode {
            if self.mode == "captured" {
                self.unlock();
            }
            self.mode = mode.into();
            self.error = None;
            self.sync(self.active);
        }
        true
    }
    pub fn release(&mut self) {
        self.unlock();
        if let (Some(window), true) = (&self.window, self.active) {
            window.set_cursor_visible(true);
        }
        self.active = false;
    }
    fn sync(&mut self, active: bool) {
        if !active {
            if self.active {
                self.release();
            }
            return;
        }
        self.active = true;
        if let Some(window) = &self.window {
            window.set_cursor_visible(self.mode == "visible");
        }
        if self.mode != "captured" || self.locked || self.error.is_some() {
            return;
        }
        self.attempts += 1;
        let Some(window) = &self.window else {
            self.locked = true;
            return;
        };
        // Not every desktop can hold the pointer still. Keeping it inside
        // the window still gives relative motion.
        let held = window.set_cursor_grab(CursorGrabMode::Locked).or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined));
        match held {
            Ok(()) => self.locked = true,
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

#[test]
fn scripted_capture_tracks_focus_without_grabbing_the_desktop() {
    let mut cursor = Cursor::new(None);
    assert!(cursor.set("captured"));
    assert_eq!(cursor.read()["simulated"], true);
    assert_eq!(cursor.read()["actual"], "visible");
    cursor.sync(true);
    cursor.sync(true);
    assert!(cursor.locked);
    assert_eq!(cursor.read()["actual"], "captured");
    assert_eq!(cursor.attempts, 1);
    cursor.sync(false);
    assert!(!cursor.locked && !cursor.active);
    assert_eq!(cursor.read()["actual"], "visible");
    cursor.sync(true);
    assert!(cursor.locked);
    assert_eq!(cursor.attempts, 2);
    cursor.release();
    assert_eq!(cursor.read()["actual"], "visible");
}

#[test]
fn scripted_cursor_changes_mode_during_play_without_a_window() {
    let mut cursor = Cursor::new(None);
    cursor.sync(true);
    assert!(cursor.set("captured"));
    assert!(cursor.locked);
    assert!(cursor.set("hidden"));
    assert!(!cursor.locked);
    assert_eq!(cursor.read()["actual"], "hidden");
    assert!(cursor.set("visible"));
    assert_eq!(cursor.read()["actual"], "visible");
    assert_eq!(cursor.attempts, 1);
}

enum Op {
    Reset { id: &'static str, seed: u32, seat: u8 },
    Save(String),
    Restore { mode: &'static str, item: Value, external: bool },
    Seek(u32),
    Rebind { reset: bool, remap: Option<Map<String, Value>>, reference: Option<String>, key: Option<Value>, loading: bool },
    Order(Value),
}
struct Sent {
    tick: u32,
    phase: String,
    events: Vec<Value>,
    pulse: Option<Map<String, Value>>,
    values: Map<String, Value>,
    movement: Option<[f64; 2]>,
    ms: f64,
}

/// Captured pointer displacement, in sensitivity-adjusted device counts.
/// The native frame is synchronous. Until a tick commits, repeated samples
/// must include the same pending motion plus any newly arrived events.
#[derive(Default)]
struct LookDelta {
    pending: [f64; 2],
    remainder: [f64; 2],
}
impl LookDelta {
    fn add(&mut self, dx: f64, dy: f64, controls: &Value) {
        let scale = controls["sensitivity"].as_f64().unwrap_or(1.);
        let y = if controls["invertY"] == true { dy } else { -dy };
        for (pending, delta) in self.pending.iter_mut().zip([dx, y]) {
            let sum = *pending + delta * scale;
            if sum.is_finite() {
                *pending = sum;
            }
        }
    }
    fn counts(&self, i: usize) -> f64 {
        // A half-count rounds away from zero, leaving the opposite half.
        // Don't round it again until this axis actually moves.
        if self.pending[i] == 0. { 0. } else { (self.pending[i] + self.remainder[i]).round() }
    }
    fn sample(&self, pulse: &mut Option<Map<String, Value>>) {
        for (i, name) in ["lookDX", "lookDY"].into_iter().enumerate() {
            let counts = self.counts(i);
            if counts != 0. {
                pulse.get_or_insert_with(Map::new).insert(name.into(), json!(counts.clamp(-1000., 1000.) / 1000.));
            }
        }
    }
    fn commit(&mut self) {
        for i in 0..2 {
            // Retire all whole counts, even when the wire value saturated.
            self.remainder[i] = (self.pending[i] + self.remainder[i]) - self.counts(i);
        }
        self.pending = [0.; 2];
    }
}

pub struct View {
    pub size: Size,
    logical: [f64; 2],
    ratio: f64,
}

pub struct Options {
    pub data: Option<PathBuf>,
    pub audio: audio::Mode,
    pub profile: Option<String>,
    /// `--output`: auto, sdr or hdr.
    pub output: Option<String>,
    pub window_mode: Option<String>,
    /// A `--script` run, whose captures must not depend on the display.
    pub scripted: bool,
}
impl Options {
    /// The display output to request: the flag, else SDR for a scripted
    /// run, else the stored preference, else HDR wherever the display has it.
    pub fn output_mode(&self, store: &Store) -> String {
        let valid = |m: &String| matches!(m.as_str(), "auto" | "sdr" | "hdr");
        if let Some(mode) = self.output.clone().filter(valid) {
            return mode;
        }
        if self.scripted {
            return "sdr".into();
        }
        store.get("game.renderer.output").filter(valid).unwrap_or_else(|| "auto".into())
    }
}

pub struct Platform {
    pub runtime: Runtime,
    window: Arc<Window>,
    pub display: Display,
    store: Store,
    data: PathBuf,
    build: String,
    profile: &'static str,
    video: Video,
    resolution: Resolution,
    cadence: Cadence,
    game: Value,
    hud: Value,
    presentation: Value,
    controls: Value,
    axes: Vec<Binding>,
    cameras: Map<String, Value>,
    base_camera: Option<Value>,
    menu_camera: Option<Value>,
    camera: Option<Value>,
    follows_default: bool,
    camera_arm: Option<Value>,
    pub phase: String,
    previous_mode: String,
    replay_until: u32,
    last_saved: Value,
    slot_available: bool,
    saves: Saves,
    persistence: Value,
    recoveries: VecDeque<Value>,
    pub mixer: Mixer,
    pub output: Output,
    prefs: Value,
    previous: f64,
    cut: bool,
    caption: String,
    caption_until: f64,
    pending: Map<String, Value>,
    pending_count: u32,
    speed: f64,
    aim: [f64; 2],
    look_delta: LookDelta,
    selection: Vec<u32>,
    next_id: u64,
    settings: Map<String, Value>,
    feedback: Value,
    semantics: Value,
    presented: VecDeque<Value>,
    intervals: VecDeque<f64>,
    events: Vec<Value>,
    telemetry: Value,
    last_input: Map<String, Value>,
    errors: VecDeque<String>,
    level_metrics: VecDeque<Value>,
    input: ActionQueue,
    /// Every connected controller, as the window host last read them.
    pub pads: Vec<Pad>,
    pub hub: PadHub,
    haptics: Haptics,
    binding_state: Map<String, Value>,
    focused: bool,
    hidden: bool,
    action_trace: VecDeque<Value>,
    device_trace: VecDeque<Value>,
    sent_controls: String,
    pub cursor: Cursor,
    cursor_default: String,
    cursor_preference: Option<String>,
    released_at: f64,
    pub tick: u32,
    sequence: u32,
    ready: bool,
    last_editor: String,
    composing: bool,
    last_display: f64,
    started: bool,
    first_menu_at: Option<f64>,
    view: View,
    ops: Vec<Op>,
    last_pointer: Option<[f64; 2]>,
    /// The last press: time, position, button and how many in a row.
    press: (f64, [f64; 2], i64, u8),
    import: Option<bool>,
    frame_metrics: Value,
    last_swap: Value,
}

fn measure(window: &Window, compact: bool, video: &Video, resolution: &mut Resolution) -> View {
    let physical = window.inner_size();
    let factor = window.scale_factor().max(0.25);
    let (width, height) = (physical.width.max(64), physical.height.max(48));
    let (w, h) = ((width as f64 / factor).max(64.), (height as f64 / factor).max(48.));
    // The surface is the window's own pixels. Only the scene is capped.
    let size = video.size([width, height], [w, h], factor, compact, resolution.scale);
    resolution.set_resolve_size(size.resolve_width, size.resolve_height);
    View {
        size,
        logical: [w, h],
        ratio: width as f64 / w,
    }
}

impl Platform {
    pub fn open(bundle: Bundle, window: Arc<Window>, options: Options, mut progress: impl FnMut(f64, &str)) -> Res<Self> {
        let build = bundle.build().to_string();
        let id = bundle.manifest["project"].as_str().unwrap_or("game").to_string();
        let data = crate::storage::data_dir(&id, options.data.as_deref());
        let store = Store::new(&data);
        let haptics = store.get("game.input.haptics").as_deref() != Some("off");
        let output = options.output_mode(&store);
        let preferred = options.profile.or_else(|| store.get("game.renderer.profile"));
        let logical_width = window.inner_size().width as f64 / window.scale_factor();
        let cores = std::thread::available_parallelism().map_or(8, |n| n.get());
        let compact = match preferred.as_deref() {
            Some("compact") => true,
            Some("standard") => false,
            _ => logical_width < 740. || cores <= 4,
        };
        let remember = !options.scripted || options.data.is_some();
        let video = Video::new(remember.then_some(&store));
        let mut resolution = Resolution::new(compact, video.scale());
        let cadence = Cadence::new(compact, store.get("game.renderer.cadence").and_then(|v| v.parse().ok()));
        let view = measure(&window, compact, &video, &mut resolution);
        let library = Library::new(&bundle);
        let size = Size { ..view.size };
        let (mut runtime, world) = Runtime::start(bundle, window.clone(), compact, size, &output, options.scripted, &mut progress)?;
        let loading = runtime.startup.as_ref().is_some_and(|s| s.waiting());
        let game = world.game;
        let presentation = if world.presentation.is_object() { world.presentation } else { json!({}) };
        let mut binding_state = Map::new();
        binding_state.insert("mode".into(), json!("default"));
        let mut controls = world.mapping.unwrap_or_else(|| json!({}));
        let game_id = game["id"].as_str().unwrap_or(&id).to_string();
        if let Some(stored) = store.get(&format!("game.{game_id}.bindings-v1")) {
            match serde_json::from_str::<Map<String, Value>>(&stored).map_err(|e| e.to_string()).and_then(|remap| runtime.rebind(false, Some(&remap), None, None).map(|m| (m, remap))) {
                Ok((mapping, remap)) => {
                    controls = mapping;
                    binding_state.insert("mode".into(), json!("persistent"));
                    binding_state.insert("remap".into(), Value::Object(remap));
                }
                Err(_) => {
                    binding_state.insert("error".into(), json!("Saved controls could not be read"));
                }
            }
        }
        let cameras: Map<String, Value> = world.cameras.into_iter().collect();
        let menu_camera = presentation["openingCamera"].as_str().and_then(|id| cameras.get(id)).or_else(|| cameras.values().next()).cloned();
        let base_camera = presentation["camera"].as_str().and_then(|id| cameras.get(id)).cloned();
        let saves = Saves::new(&game_id, &build, &world.simulation, store.clone());
        let stored = saves.open("local");
        let persistence = match &stored {
            Some(s) => json!({"mode":"persistent","slot":"local","tick":s["tick"],"generation":s["generation"],"recovered":truthy(&s["recovered"]),"legacy":truthy(&s["legacy"])}),
            None => json!({"mode":"none"}),
        };
        let prefs = json!({"sound":true,"volume":0.76,"ambient":0.78,"music":0.55,"effects":0.94,"ui":0.7,"dialogue":1,"captions":true});
        let config = audio_config(&game["play"]["audio"], &presentation["audio"]);
        let reverb = audio::mixer::clamp(config["reverb"].as_f64().unwrap_or(0.19), 0., 1.) as f32;
        let output = Output::open(options.audio, reverb);
        let mixer = Mixer::new(config, prefs.clone(), output.engine.clone(), library, &game["play"]["plugins"], &game["budgets"]);
        let cursor_default = controls["cursor"].as_str().unwrap_or("visible").to_string();
        let cursor_preference = store.get(&format!("game.{game_id}.cursor-v1"));
        let mut cursor = Cursor::new((!options.scripted).then(|| window.clone()));
        if !cursor.set(cursor_preference.as_deref().unwrap_or(&cursor_default)) {
            cursor.set(&cursor_default);
        }
        let settings = json!({"locale":"","theme":"","scale":1,"textScale":1,"variables":{},"reducedMotion":false});
        let axes = Binding::list(&controls);
        let mut hub = PadHub::default();
        hub.configure(&controls["players"], &mut ActionQueue::default());
        Ok(Self {
            runtime,
            display: Display::new(window.clone(), &store, options.window_mode.as_deref(), remember),
            store,
            data,
            build,
            profile: if compact { "compact" } else { "standard" },
            video,
            resolution,
            cadence,
            hud: world.initial,
            presentation,
            controls,
            axes,
            camera: base_camera.clone(),
            base_camera,
            menu_camera,
            cameras,
            follows_default: true,
            camera_arm: None,
            phase: if loading { "loading" } else { "menu" }.into(),
            previous_mode: "playing".into(),
            replay_until: 0,
            last_saved: stored.as_ref().map_or(Value::Null, |s| s["tick"].clone()),
            slot_available: stored.is_some(),
            saves,
            persistence,
            recoveries: VecDeque::new(),
            mixer,
            output,
            prefs,
            previous: 0.,
            cut: true,
            caption: String::new(),
            caption_until: 0.,
            pending: Map::new(),
            pending_count: 0,
            speed: 1.,
            aim: [0.; 2],
            look_delta: LookDelta::default(),
            selection: vec![],
            next_id: 1,
            settings: settings.as_object().cloned().unwrap_or_default(),
            feedback: json!({}),
            semantics: json!([]),
            presented: VecDeque::new(),
            intervals: VecDeque::new(),
            events: vec![],
            telemetry: json!({}),
            last_input: Map::new(),
            errors: VecDeque::new(),
            level_metrics: VecDeque::new(),
            input: ActionQueue::default(),
            pads: vec![],
            hub,
            haptics: Haptics::new(haptics),
            binding_state,
            focused: true,
            hidden: false,
            action_trace: VecDeque::new(),
            device_trace: VecDeque::new(),
            sent_controls: String::new(),
            cursor,
            cursor_default,
            cursor_preference,
            released_at: f64::NEG_INFINITY,
            tick: 0,
            sequence: 0,
            ready: true,
            last_editor: String::new(),
            composing: false,
            last_display: 0.,
            started: false,
            first_menu_at: None,
            view,
            ops: vec![],
            last_pointer: None,
            press: (-1e9, [0.; 2], -1, 0),
            import: None,
            frame_metrics: Value::Null,
            last_swap: Value::Null,
            game,
            window,
        })
    }
    fn game_id(&self) -> &str {
        self.game["id"].as_str().unwrap_or("game")
    }
    fn storage_key(&self, name: &str) -> String {
        format!("game.{}.{name}", self.game_id())
    }
    fn now(&self) -> f64 {
        self.runtime.now()
    }
    fn current_frame(&self) -> u64 {
        self.presented.back().and_then(|p| p["frame"].as_u64()).unwrap_or(0)
    }
    fn reset_presentation(&mut self, frame: Option<u32>) {
        let frame = frame.unwrap_or(self.current_frame() as u32);
        self.resolution.reset(frame);
        self.cadence.reset(frame);
    }
    fn device(&mut self, mut event: Value) {
        event["frame"] = json!(self.current_frame());
        event["tick"] = json!(self.tick);
        event["phase"] = json!(self.phase);
        event["focus"] = self.feedback["focus"].clone();
        sample(&mut self.device_trace, event, 64);
    }
    fn note(&mut self, reason: impl Into<String>) {
        sample(&mut self.errors, reason.into(), 24);
    }
    fn in_game(&self) -> bool {
        self.ready && self.phase == "playing" && !self.display.pending() && self.focused && !self.hidden && !truthy(&self.feedback["modal"]) && !truthy(&self.feedback["editing"]) && !self.binding_state.get("listening").is_some_and(truthy)
    }
    fn cursor_sync(&mut self) {
        let active = self.in_game();
        self.cursor.sync(active);
    }
    fn press(&mut self, source: &str, binding: &Binding, down: bool) {
        if let Some(value) = self.input.set(source, binding, down) {
            self.device(json!({"source":source,"kind":if down{"down"}else{"up"},"binding":binding.reference,"action":binding.id,"value":value,"owner":"game"}));
        }
    }
    /// Drop device state and one-shot actions, but keep the interface's queued
    /// records. A run boundary clears `pending` first.
    fn reset_input(&mut self) {
        self.input.clear();
        self.aim = [0.; 2];
        self.look_delta = LookDelta::default();
        self.pending.retain(|name, _| name == "uiEvents");
        self.pending_count = self.pending.get("uiEvents").and_then(Value::as_array).map_or(0, |list| list.len() as u32);
        self.hub.reset();
        self.sent_controls.clear();
    }
    fn bind(&mut self, mapping: Value) {
        self.axes = Binding::list(&mapping);
        self.hub.configure(&mapping["players"], &mut self.input);
        self.controls = mapping;
        self.reset_input();
    }
    fn route(&mut self, mut event: Value) {
        if !self.ready || self.phase == "loading" {
            return;
        }
        let moving = event["type"] == "pointermove";
        if self.events.len() >= 100 {
            if moving {
                return;
            }
            self.events.remove(0);
        }
        if moving && self.events.last().is_some_and(|last| last["type"] == "pointermove" && last["id"] == event["id"]) {
            self.events.pop();
        }
        if event.get("source").is_none() {
            event["source"] = json!("device");
        }
        self.events.push(event);
    }
    fn change(&mut self, next: &str) {
        if self.phase == next {
            return;
        }
        if next != "playing" {
            self.cursor.release();
            self.haptics.stop(&mut self.hub);
        }
        self.reset_presentation(None);
        self.binding_state.remove("listening");
        if next == "paused" {
            self.previous_mode = self.phase.clone();
        }
        self.phase = next.into();
        self.mixer.scene(next, self.tick);
        // Start already discarded the previous run's input. Preserve only
        // records sent after start or by a paused menu, never device state.
        if next != "playing" {
            self.pending.clear();
        }
        self.reset_input();
        self.cut = true;
        self.previous = 0.;
    }
    fn measure(&mut self) {
        self.view = measure(&self.window, self.profile == "compact", &self.video, &mut self.resolution);
    }
    fn viewport(&self) -> Value {
        let mut viewport = self.settings.clone();
        viewport.insert("size".into(), json!(self.view.logical));
        viewport.insert("pixelRatio".into(), json!(self.view.ratio.max(0.25)));
        viewport.insert("safeArea".into(), json!([0, 0, 0, 0]));
        Value::Object(viewport)
    }
    /// The export folder for recordings. The page downloads them instead.
    fn download(&mut self, slot: &str) {
        let result = self.saves.recording(slot).and_then(|data| {
            let ticks = serde_json::from_str::<Value>(&data).map_err(|e| e.to_string())?["ticks"].as_u64().unwrap_or(0);
            let folder = self.data.join("recordings");
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let path = folder.join(format!("{}-{ticks}.recording.json", self.game_id()));
            std::fs::write(&path, data).map_err(|e| e.to_string())?;
            Ok(path)
        });
        match result {
            Ok(path) => self.persistence["exported"] = json!(path.display().to_string()),
            Err(e) => self.persistence["error"] = json!(e),
        }
    }
    fn restore(&mut self, item: Option<Value>, mode: &'static str, external: bool) {
        let Some(item) = item else {
            return;
        };
        // An active surface must relinquish ownership before the world is replaced.
        if mode != "load" || self.cursor.active {
            self.cursor.release();
        }
        self.persistence["error"] = Value::Null;
        self.ops.push(Op::Restore { mode, item, external });
    }
    /// A recording dropped on the window stands in for the page's file picker.
    pub fn import(&mut self, path: &std::path::Path) {
        if self.phase == "loading" {
            return;
        }
        let replay = self.import.take().unwrap_or(false);
        let result = std::fs::metadata(path)
            .map_err(|e| e.to_string())
            .and_then(|m| if m.len() > 16 * 1024 * 1024 { Err("Recording must be under 16 MiB.".into()) } else { Ok(()) })
            .and_then(|_| std::fs::read_to_string(path).map_err(|e| e.to_string()))
            .and_then(|text| self.saves.import_recording(&text));
        match result {
            Ok(item) => self.restore(Some(item), if replay { "replay" } else { "load" }, true),
            Err(e) => self.persistence["error"] = json!(e),
        }
    }
    pub fn command(&mut self, c: &Value) {
        if self.phase == "loading" {
            return;
        }
        let name = c["name"].as_str().unwrap_or_default();
        match c["kind"].as_str() {
            Some("input") => {
                self.pending.insert(name.into(), c["value"].clone());
                self.pending_count += 1;
                return;
            }
            Some("event") => {
                let list = self.pending.entry("uiEvents").or_insert_with(|| json!([]));
                if let Some(list) = list.as_array_mut() {
                    list.push(c["event"].clone());
                }
                self.pending_count += 1;
                return;
            }
            Some("platform") => {}
            _ => return,
        }
        let empty = json!({});
        let d = if c["data"].is_object() { &c["data"] } else { &empty };
        let slot = d["slot"].as_str().filter(|s| !s.is_empty()).unwrap_or("local").to_string();
        match name {
            "start" | "restart" => {
                let mode = self.cursor_preference.clone().unwrap_or_else(|| self.cursor_default.clone());
                self.cursor.set(&mode);
                self.pending.clear();
                self.reset_input();
                self.events.clear();
                let named = d["camera"].as_str().filter(|id| !id.is_empty());
                self.camera = match named {
                    Some(id) => self.cameras.get(id).cloned(),
                    None => self.base_camera.clone(),
                };
                self.follows_default = named.is_none() || self.camera.is_none();
                self.selection.clear();
                self.speed = 1.;
                self.next_id = 1;
                let seed = d["seed"].as_u64().or(self.game["seed"].as_u64()).unwrap_or(0) as u32;
                let seat = d["seat"].as_u64().unwrap_or(if name == "restart" { self.hud["seat"].as_u64().unwrap_or(0) } else { 0 }) as u8;
                self.ops.push(Op::Reset { id: "start", seed, seat });
            }
            "pause" => {
                if self.phase == "playing" || self.phase == "replay" {
                    self.change("paused");
                }
            }
            "resume" => {
                if self.phase == "paused" {
                    let replay = self.previous_mode == "replay" && self.tick < self.replay_until;
                    self.change(if replay { "replay" } else { "playing" });
                }
            }
            "menu" => {
                let seed = self.game["seed"].as_u64().unwrap_or(0) as u32;
                self.ops.push(Op::Reset { id: "menu", seed, seat: 0 });
            }
            "speed" => {
                let rate = d["rate"].as_f64().filter(|r| *r != 0. && r.is_finite()).unwrap_or(1.);
                self.speed = rate.clamp(0.1, 2.);
            }
            "audio" => {
                if let (Some(prefs), Some(d)) = (self.prefs.as_object_mut(), d.as_object()) {
                    prefs.extend(d.clone());
                }
                self.mixer.prefs = Prefs(self.prefs.clone());
                self.mixer.settings();
            }
            "windowMode" => {
                self.display.request(d["mode"].as_str().unwrap_or_default());
                self.cursor_sync();
            }
            "frameLimit" => {
                if self.cadence.configure(&d["hz"], self.current_frame() as u32) {
                    let _ = self.store.set("game.renderer.cadence", &text(&d["hz"]));
                } else {
                    self.note("Expected frame limit auto, 30, 40, 60, 90 or 120");
                }
            }
            "output" => {
                let mode = d["mode"].as_str().unwrap_or_default();
                if !matches!(mode, "auto" | "sdr" | "hdr") {
                    self.note("Expected output auto, sdr or hdr");
                } else if let Err(e) = self.runtime.set_output(mode) {
                    self.note(&e);
                } else {
                    let _ = self.store.set("game.renderer.output", mode);
                    self.cut = true;
                }
            }
            "resolution" => {
                if self.resolution.configure(&d["scale"], self.current_frame() as u32) {
                    self.view.size.scale = self.resolution.scale;
                    if let Err(error) = self.video.save_scale(&text(&d["scale"])) {
                        self.note(error);
                    }
                }
            }
            "outputResolution" | "antiAliasing" => {
                if self.runtime.planar {
                    self.note("Spatial video settings unavailable");
                    return;
                }
                let mode = d["mode"].as_str().unwrap_or_default();
                let result = if name == "outputResolution" {
                    self.video.output(mode, self.view.size)
                } else {
                    self.video.anti_aliasing(mode)
                };
                if let Err(error) = result {
                    self.note(error);
                }
                self.resized();
            }
            "haptics" => {
                self.haptics.enabled = d["enabled"] != false;
                if !self.haptics.enabled {
                    self.hub.stop();
                }
                let _ = self.store.set("game.input.haptics", if self.haptics.enabled { "on" } else { "off" });
            }
            "cursor" => {
                let wanted = d["mode"].as_str().unwrap_or_default();
                let mode = if wanted == "default" { self.cursor_default.clone() } else { wanted.to_string() };
                let leaving = self.cursor.locked && mode != "captured";
                if !self.cursor.set(&mode) {
                    self.note("Expected visible, hidden, captured or default cursor");
                    return;
                }
                if leaving {
                    self.reset_input();
                }
                if d["persist"] == true {
                    self.cursor_preference = (wanted != "default").then_some(mode);
                    let key = self.storage_key("cursor-v1");
                    match &self.cursor_preference {
                        Some(mode) => {
                            let _ = self.store.set(&key, mode);
                        }
                        None => self.store.remove(&key),
                    }
                }
            }
            "settings" => {
                if let Some(d) = d.as_object() {
                    self.settings.extend(d.clone());
                }
                self.measure();
            }
            "sound" => {
                if let Some(cue) = d["cue"].as_str() {
                    self.mixer.play(cue, d);
                }
            }
            "save" => self.ops.push(Op::Save(slot)),
            "load" => self.restore(self.saves.open(&slot), "load", false),
            "replay" => self.restore(self.saves.open(&slot), "replay", false),
            "exportRecording" => self.download(&slot),
            "importRecording" => {
                self.import = Some(d["replay"] == true);
                self.note("Drop a recording file on the window to import it");
            }
            "seek" => {
                if let Some(tick) = d["tick"].as_u64() {
                    self.ops.push(Op::Seek(tick as u32));
                }
            }
            "rebind" => {
                let reference = d["ref"].as_str().map(String::from);
                if truthy(&d["listen"]) && reference.as_ref().is_some_and(|r| self.axes.iter().any(|b| &b.reference == r)) {
                    self.binding_state.insert("listening".into(), d["ref"].clone());
                    self.binding_state.insert("error".into(), Value::Null);
                    return;
                }
                self.binding_state.remove("listening");
                let remap = d["remap"].as_object().cloned();
                if truthy(&d["reset"]) || remap.is_some() || (reference.is_some() && d.get("key").is_some()) {
                    self.ops.push(Op::Rebind { reset: truthy(&d["reset"]), remap, reference, key: d.get("key").cloned(), loading: false });
                } else {
                    self.binding_state.insert("error".into(), json!("Expected a binding reference and key"));
                }
            }
            "axis" => {
                let Some(name) = d["name"].as_str().filter(|n| audio::mixer::source_id(n)) else {
                    return;
                };
                let level = d["value"].as_f64().filter(|v| v.is_finite()).unwrap_or(0.).clamp(-1., 1.);
                let id = format!("ui{name}");
                if let Some(previous) = self.input.source(&id).cloned().filter(|p| p.sign != level) {
                    self.press(&id, &previous, false);
                }
                if level != 0. {
                    let binding = Binding {
                        id: name.into(),
                        reference: String::new(),
                        sign: level,
                        action: self.axes.iter().any(|k| k.id == name && k.action),
                        keys: vec![],
                        button: None,
                        mouse: None,
                    };
                    self.press(&id, &binding, true);
                }
            }
            "camera" => {
                let lens = match d["id"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => self.cameras.get(id).cloned(),
                    None => d.get("lens").filter(|l| l.is_object()).cloned(),
                };
                if let Some(lens) = lens {
                    let point = |v: &Value| audio::mixer::vector(v);
                    let clip_opt = |key: &str| match lens.get(key) {
                        None | Some(Value::Null) => Ok(None),
                        Some(v) => v.as_f64().map(|n| Some(n as f32)).ok_or(()),
                    };
                    let clip_ok = match (clip_opt("nearMeters"), clip_opt("farMeters")) {
                        (Ok(n), Ok(f)) => world::validate_clip_planes(n, f).is_ok(),
                        _ => false,
                    };
                    let valid = clip_ok
                        && match (point(&lens["eye"]), point(&lens["target"]), lens["fov"].as_f64()) {
                            (Some(eye), Some(target), Some(fov)) => {
                                (0..3).map(|i| (target[i] - eye[i]).powi(2)).sum::<f64>().sqrt() >= 1e-4 && (5. ..=155.).contains(&fov)
                            }
                            _ => false,
                        };
                    if !valid {
                        self.note("Invalid camera lens");
                        return;
                    }
                    let mut camera = json!({"eye":lens["eye"],"target":lens["target"],"fov":lens["fov"],
                        "focus":lens.get("focus").cloned().unwrap_or(json!(0)),"roll":lens.get("roll").cloned().unwrap_or(json!(0))});
                    for key in ["grade", "optics", "arm", "nearMeters", "farMeters", "viewmodelFov", "viewmodelNearMeters", "viewmodel"] {
                        if let Some(v) = lens.get(key).filter(|v| key != "arm" || truthy(v)) {
                            camera[key] = v.clone();
                        }
                    }
                    self.camera = Some(camera);
                    self.follows_default = false;
                } else {
                    self.camera = self.base_camera.clone();
                    self.follows_default = true;
                }
                self.cut = truthy(&d["cut"]);
            }
            "select" => {
                self.selection = d["ids"].as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).take(256).collect();
            }
            "order" => {
                if self.phase == "playing" {
                    let id = self.next_id;
                    self.next_id += 1;
                    let mut order = json!({"seat":self.hud["seat"],"id":format!("action-{id}")});
                    if let (Some(order), Some(d)) = (order.as_object_mut(), d.as_object()) {
                        order.extend(d.clone());
                    }
                    self.ops.push(Op::Order(order));
                }
            }
            // Copy and cut raised by the interface, which names the text.
            "clipboard" => crate::clipboard::write(d["text"].as_str().unwrap_or_default()),
            other => self.note(format!("Unknown platform command {other}")),
        }
    }
    fn entered(&mut self, id: &str) {
        self.sent_controls.clear();
        self.action_trace.clear();
        self.device_trace.clear();
        self.tick = self.hud["tick"].as_u64().unwrap_or(0) as u32;
        self.previous = 0.;
        self.cut = true;
        self.change(match id {
            "menu" => "menu",
            "replay" => "replay",
            _ => "playing",
        });
    }
    /// Requests the page posts to its worker. They run between frames.
    fn run(&mut self, op: Op) {
        match op {
            Op::Reset { id, seed, seat } => match self.runtime.reset(seed, seat) {
                Ok(()) => {
                    self.drain();
                    self.entered(id);
                }
                Err(reason) => self.note(reason),
            },
            Op::Save(slot) => {
                let s = self.runtime.checkpoint();
                let data = json!({"id":slot,"tick":s.tick,"record":s.record,"hud":s.hud,"interface":s.interface,
                    "selection":self.selection,"camera":self.camera,"nextId":self.next_id});
                match self.saves.commit(&slot, &data) {
                    Ok(status) => {
                        if slot == "local" {
                            self.slot_available = true;
                            self.last_saved = json!(s.tick);
                            self.persistence = status;
                        }
                    }
                    Err(e) => self.persistence["error"] = json!(e),
                }
            }
            Op::Restore { mode, item, external } => {
                let load = mode == "load";
                let interface = item["interface"].as_str().filter(|_| load && item["build"] == self.build.as_str());
                let record = item["record"].as_str().unwrap_or_default();
                match self.runtime.restore(record, mode == "replay", interface) {
                    Ok(until) => {
                        self.drain();
                        let continued = external.then(|| {
                            let inputs = serde_json::from_str::<Value>(record).unwrap_or_default();
                            inputs["inputs"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|i| i["id"].as_str()?.strip_prefix("action-")?.parse::<u64>().ok())
                                .fold(1, |n, i| n.max(i + 1))
                        });
                        self.replay_until = until;
                        self.camera = item.get("camera").filter(|c| load && c.is_object()).cloned().or_else(|| self.base_camera.clone());
                        self.follows_default = !(load && item["camera"].is_object());
                        self.selection = if load { item["selection"].as_array().into_iter().flatten().filter_map(|x| x.as_u64().map(|x| x as u32)).collect() } else { vec![] };
                        self.next_id = item["nextId"].as_u64().filter(|n| *n > 0).or(continued).unwrap_or(self.next_id);
                        self.speed = 1.;
                        self.pending.clear();
                        self.reset_input();
                        self.entered(mode);
                    }
                    Err(reason) => {
                        self.previous = 0.;
                        self.persistence["error"] = json!(reason);
                    }
                }
            }
            Op::Seek(tick) => {
                if let Err(reason) = self.runtime.seek(tick) {
                    self.note(reason);
                }
            }
            Op::Rebind { reset, remap, reference, key, loading } => match self.runtime.rebind(reset, remap.as_ref(), reference.as_deref(), key.as_ref()) {
                Ok(mapping) => {
                    let remap = Value::Object(self.runtime.remap.clone());
                    self.bind(mapping);
                    self.cursor_default = self.controls["cursor"].as_str().unwrap_or("visible").to_string();
                    let mode = self.cursor_preference.clone().unwrap_or_else(|| self.cursor_default.clone());
                    if !self.cursor.set(&mode) {
                        let fallback = self.cursor_default.clone();
                        self.cursor.set(&fallback);
                    }
                    let saved = loading || self.store.set(&self.storage_key("bindings-v1"), &remap.to_string()).is_ok();
                    self.binding_state = Map::new();
                    self.binding_state.insert("mode".into(), json!(if saved { "persistent" } else { "memory" }));
                    self.binding_state.insert("remap".into(), remap);
                }
                Err(reason) => {
                    self.binding_state.insert("error".into(), json!(reason));
                }
            },
            Op::Order(command) => {
                if let Err(reason) = self.runtime.order(&command) {
                    self.note(reason);
                }
            }
        }
    }
    fn poll_devices(&mut self) -> Map<String, Value> {
        // Every connected controller is polled. An unfocused window sees none,
        // which releases whatever they held.
        let list = if self.focused { std::mem::take(&mut self.pads) } else { vec![] };
        let menu = self.phase != "playing" || truthy(&self.feedback["modal"]) || truthy(&self.feedback["editing"]);
        let mut routed = vec![];
        let (mut analog, _) = self.hub.poll(&list, &self.controls, &self.axes, menu, &mut self.input, |key| routed.push(key));
        if self.focused {
            self.pads = list;
        }
        for key in routed {
            self.route(json!({"type":"gamepad","key":key}));
        }
        if !self.cursor.locked && (self.aim[0] != 0. || self.aim[1] != 0.) {
            analog.insert("lookX".into(), self.aim[0]);
            analog.insert("lookY".into(), self.aim[1]);
        }
        if menu || !self.focused { Map::new() } else { self.input.sample(analog) }
    }

    // Device entry points. The window and the test script both arrive here.

    pub fn key(&mut self, code: &str, down: bool, repeat: bool, mods: Mods, typed: Option<&str>) {
        if !down {
            if let Some(mapped) = self.axes.iter().find(|b| b.keys.iter().any(|k| k == code)).cloned() {
                self.press(&format!("key{code}"), &mapped, false);
            }
            return;
        }
        if self.composing || !self.ready {
            return;
        }
        let editing = truthy(&self.feedback["editing"]);
        let listening = self.binding_state.get("listening").filter(|v| truthy(v)).cloned();
        if !editing && listening.is_none() && display::shortcut(code, mods)
            && !self.axes.iter().any(|binding| binding.keys.iter().any(|key| key == code))
        {
            if !repeat && self.phase != "loading" {
                self.display.toggle();
                self.cursor_sync();
            }
            return;
        }
        if editing && !self.last_editor.is_empty() && listening.is_none() {
            let chord = mods.meta || mods.control;
            let select = chord && !mods.alt && code == "KeyA";
            let movement = ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown", "Backspace", "Delete"].contains(&code);
            // Control+Enter submits a multi-line field. Plain Enter breaks the line.
            let submit = chord && code == "Enter";
            // The interface names the copied text in a `clipboard` command.
            // A paste reads the system clipboard here, as the page's paste
            // event does.
            if chord && !mods.alt && matches!(code, "KeyC" | "KeyX") {
                self.route(json!({"type":"key","key":code,"node":self.last_editor,"shift":mods.shift,"control":mods.control,"meta":mods.meta}));
                return;
            }
            if chord && !mods.alt && code == "KeyV" {
                if let Some(text) = crate::clipboard::read().filter(|t| !t.is_empty()) {
                    self.route(json!({"type":"paste","text":text,"node":self.last_editor}));
                }
                return;
            }
            if select || movement || submit {
                // Rust reads `control` as "by word", or "whole document" with
                // Home and End. Option is the word key on a Mac, and Command with
                // an arrow goes to the end of the line or of the text.
                let (key, control) = match code {
                    "ArrowLeft" if mods.meta => ("Home", false),
                    "ArrowRight" if mods.meta => ("End", false),
                    "ArrowUp" if mods.meta => ("Home", true),
                    "ArrowDown" if mods.meta => ("End", true),
                    other => (other, mods.control || mods.alt || mods.meta),
                };
                self.route(json!({"type":"key","key":key,"node":self.last_editor,"shift":mods.shift,"control":control}));
                return;
            }
        }
        // Alt with Up or Down opens and closes a focused select.
        let popup = mods.alt && !mods.meta && !mods.control && !editing && matches!(code, "ArrowDown" | "ArrowUp");
        if (mods.meta || mods.control || mods.alt) && !popup {
            return;
        }
        if code == "Escape" && self.cursor.locked {
            self.events.clear();
            self.released_at = self.now();
            self.change("paused");
            return;
        }
        if code == "Escape" && self.now() - self.released_at < 150. {
            return;
        }
        if let Some(reference) = listening {
            if repeat {
                return;
            }
            self.binding_state.remove("listening");
            if code != "Escape" {
                let key = if code == "Backspace" { Value::Null } else { json!(code) };
                self.ops.push(Op::Rebind { reset: false, remap: None, reference: reference.as_str().map(String::from), key: Some(key), loading: false });
            }
            return;
        }
        if editing {
            // The page's hidden text area turns printable keys into text.
            if let Some(typed) = typed.filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
                if !self.last_editor.is_empty() {
                    self.route(json!({"type":"text","text":typed,"node":self.last_editor}));
                }
                return;
            }
        }
        if repeat {
            return;
        }
        let mapped = self.axes.iter().find(|b| b.keys.iter().any(|k| k == code)).cloned();
        match mapped {
            Some(mapped) if self.phase == "playing" && !truthy(&self.feedback["modal"]) && !editing => self.press(&format!("key{code}"), &mapped, true),
            _ => {
                // The typed character lets a select or list find an entry by
                // name on any keyboard layout.
                let mut key = json!({"type":"key","key":code,"shift":mods.shift});
                if mods.alt {
                    key["alt"] = json!(true);
                }
                if let Some(text) = typed.filter(|t| !editing && t.chars().count() == 1 && *t != " " && !t.chars().any(char::is_control)) {
                    key["text"] = json!(text);
                }
                self.route(key)
            }
        }
    }
    /// Input method composition: `composition` while it changes and
    /// `compositionend` with the committed text.
    pub fn compose(&mut self, kind: &str, text: &str) {
        if self.last_editor.is_empty() {
            return;
        }
        match kind {
            "composition" => {
                self.composing = !text.is_empty();
                self.route(json!({"type":"composition","text":text,"node":self.last_editor}));
            }
            _ if self.composing => {
                self.composing = false;
                self.route(json!({"type":"compositionend","text":text,"node":self.last_editor}));
            }
            _ => self.route(json!({"type":"text","text":text,"node":self.last_editor})),
        }
    }
    fn look(&mut self, dx: f64, dy: f64, touch: bool) {
        let factor = if touch { 0.059 } else { 0.034 } * self.controls["sensitivity"].as_f64().unwrap_or(1.);
        let limit = if self.cursor.locked { 4. } else { 1. };
        let invert = if truthy(&self.controls["invertY"]) { 1. } else { -1. };
        self.aim[0] = (self.aim[0] + dx * factor).clamp(-limit, limit);
        self.aim[1] = (self.aim[1] + dy * factor * invert).clamp(-limit, limit);
    }
    /// Relative mouse motion from the device, used while the pointer is held.
    pub fn motion(&mut self, dx: f64, dy: f64) {
        if self.cursor.locked && self.in_game() && truthy(&self.controls["look"]) {
            if self.controls["lookDelta"] == true {
                self.look_delta.add(dx, dy, &self.controls);
            } else {
                self.look(dx, dy, false);
            }
        }
    }
    /// `kind` is a page pointer event name. Positions are in logical pixels.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64, button: i64, device: &str, id: i64, mods: Mods) {
        if device == "mouse" && self.cursor.locked {
            // Never route the frozen screen position into the UI under it.
            if matches!(kind, "pointerdown" | "pointerup") && self.in_game() {
                if let Some(b) = self.axes.iter().find(|b| b.mouse == Some(button as u32)).cloned() {
                    self.press(&format!("mouse{button}"), &b, kind == "pointerdown");
                }
            }
            return;
        }
        if kind == "pointermove" {
            if let (Some([px, py]), true) = (self.last_pointer, self.in_game() && truthy(&self.controls["look"])) {
                self.look(x - px, y - py, device == "touch");
            }
        }
        self.last_pointer = (!matches!(kind, "pointerup" | "pointercancel") || device == "mouse").then_some([x, y]);
        if kind == "pointercancel" {
            self.reset_input();
        }
        let mut event = json!({"type":kind,"x":x,"y":y,"button":button,"device":device,"id":id,"shift":mods.shift,"control":mods.control||mods.meta});
        if kind == "pointerdown" {
            // Second and third presses in place select a word and a line.
            let (t, [px, py], last, count) = self.press;
            let now = self.now();
            let again = now - t < 450. && last == button && (x - px).hypot(y - py) < 6.;
            self.press = (now, [x, y], button, if again { count % 3 + 1 } else { 1 });
            event["clicks"] = json!(self.press.3);
        }
        self.route(event);
    }
    pub fn wheel(&mut self, x: f64, y: f64, delta: f64) {
        self.route(json!({"type":"wheel","x":x,"y":y,"delta":delta}));
    }
    pub fn focus(&mut self, focused: bool) {
        if focused {
            self.focused = true;
            return;
        }
        self.composing = false;
        if self.phase == "playing" && self.cursor.locked {
            self.change("paused");
        }
        self.cursor.release();
        self.hub.stop();
        self.focused = false;
        self.binding_state.remove("listening");
        self.device(json!({"kind":"blur","owner":"platform"}));
        self.reset_input();
        self.last_pointer = None;
        self.route(json!({"type":"cancel"}));
    }
    /// The window is minimized or fully covered, or has come back.
    pub fn visible(&mut self, visible: bool) {
        self.previous = 0.;
        self.hidden = !visible;
        if visible {
            self.output.resume();
            self.mixer.resume();
        } else {
            self.cursor.release();
            self.hub.stop();
            if self.phase == "playing" || self.phase == "replay" {
                self.change("paused");
            }
            self.mixer.suspend();
            self.output.suspend();
        }
    }
    pub fn resized(&mut self) {
        self.reset_presentation(None);
        self.measure();
    }
    /// The controllers the window host reads. One that is gone releases
    /// only what it held.
    pub fn set_pads(&mut self, list: Vec<Pad>) {
        for added in list.iter().map(|p| p.index).filter(|i| !self.pads.iter().any(|p| p.index == *i)).collect::<Vec<_>>() {
            self.device(json!({"kind":"connect","source":"pad","owner":"platform","index":added}));
        }
        for gone in self.pads.iter().map(|p| p.index).filter(|i| !list.iter().any(|p| p.index == *i)).collect::<Vec<_>>() {
            self.device(json!({"kind":"disconnect","source":"pad","owner":"platform","index":gone}));
            self.hub.drop_pad(gone, &mut self.input);
        }
        self.pads = list;
    }

    /// Apply a live swap from a replacement build folder on disk (native
    /// `content/` or web export `app-<build>/`), preserving the running tick
    /// and rolling back atomically if any step fails.
    pub fn live_swap(&mut self, folder: &std::path::Path, options: LiveSwapOptions) -> Res<Value> {
        let located = crate::bundle::locate(Some(folder))?;
        let target = Bundle::open(&located)?;
        let receipt = self.runtime.live_swap(target, options)?;
        self.sync_after_swap(&receipt);
        Ok(receipt)
    }

    /// Roll back the most recent desktop live swap to its prior build.
    pub fn rollback_live_swap(&mut self) -> Res<Value> {
        let receipt = self.runtime.rollback_live_swap()?;
        self.sync_after_swap(&receipt);
        Ok(receipt)
    }

    fn sync_after_swap(&mut self, receipt: &Value) {
        self.build = self.runtime.bundle.build().to_string();
        self.game = self.runtime.source["game"].clone();
        if self.runtime.bundle.manifest["presentation"].is_object() {
            self.presentation = self.runtime.bundle.manifest["presentation"].clone();
        }
        self.last_swap = receipt.clone();
        self.cut = true;
        self.drain();
    }

    fn feedback_received(&mut self, packet: Option<Value>, list: &[Value]) {
        let Some(packet) = packet.filter(|p| p.is_object()) else {
            return;
        };
        let prior = self.feedback["focus"].clone();
        if truthy(&packet["modal"]) && !truthy(&self.feedback["modal"]) {
            self.hub.stop();
        }
        if (truthy(&packet["modal"]) && !truthy(&self.feedback["modal"])) || (truthy(&packet["editing"]) && !truthy(&self.feedback["editing"])) {
            self.reset_input();
        }
        for reason in packet["errors"].as_array().into_iter().flatten() {
            self.note(text(reason));
        }
        let consumed = |i: usize| truthy(&packet["input"][i]);
        for (i, e) in list.iter().enumerate() {
            if e["type"] == "pointermove" || e["type"] == "composition" {
                continue;
            }
            let source = if truthy(&e["device"]) { &e["device"] } else { &e["source"] };
            self.device(json!({"source":source,"kind":e["type"],"key":e["key"],"button":e["button"],"pointer":e["id"],
                "focus":prior,"nextFocus":packet["focus"],"consumed":consumed(i),"owner":if consumed(i){"interface"}else{"unclaimed"}}));
        }
        if packet["semantics"].is_array() {
            self.semantics = packet["semantics"].clone();
        }
        let target = self.semantics.as_array().into_iter().flatten().find(|n| n["id"] == packet["focus"] && !packet["focus"].is_null());
        let editor = match target {
            Some(target) if truthy(&packet["editing"]) => text(&target["id"]),
            _ => String::new(),
        };
        if editor != self.last_editor {
            self.composing = false;
            self.window.set_ime_allowed(!editor.is_empty());
            self.last_editor = editor;
        }
        if self.phase == "playing" && !truthy(&packet["modal"]) {
            for (i, event) in list.iter().enumerate() {
                let down = event["type"] == "pointerdown";
                if !down && event["type"] != "pointerup" {
                    continue;
                }
                let Some(b) = self.axes.iter().find(|b| event["button"].as_u64().is_some_and(|n| b.mouse == Some(n as u32))).cloned() else {
                    continue;
                };
                let key = if event["device"] == "mouse" { format!("mouse{}", event["button"]) } else { format!("point{}-{}", event["id"], event["button"]) };
                if !down || !consumed(i) {
                    self.press(&key, &b, down);
                }
            }
        }
        let commands = packet["commands"].as_array().cloned().unwrap_or_default();
        self.feedback = packet;
        for c in &commands {
            self.command(c);
        }
        self.cursor_sync();
    }
    /// Messages the page's worker posts while it steps and draws.
    fn drain(&mut self) {
        for event in self.runtime.take_events() {
            match event {
                Event::State { hud, events, all, listener, acoustics } => {
                    self.hud = hud;
                    if all {
                        self.camera_arm = None;
                    }
                    let tick = self.hud["tick"].as_u64().unwrap_or(0) as u32;
                    let mut state = if self.hud["play"].is_object() { self.hud["play"].clone() } else { json!({}) };
                    if let Some(listener) = listener {
                        state["camera"] = listener;
                    }
                    self.mixer.update(tick, &state);
                    self.mixer.events(&events, tick);
                    let live = self.phase == "playing" && self.focused && !self.hidden && !truthy(&self.feedback["modal"]);
                    self.haptics.events(&mut self.hub, &events, tick as u64, live, all);
                    if let Some(rows) = acoustics {
                        self.mixer.acoustics(&rows);
                    }
                    // Sound plays without occlusion if the probe cannot start.
                    if let Some(config) = self.mixer.take_occlusion() {
                        self.runtime.occlusion = audio::occlusion::Occlusion::open(&config);
                    }
                }
                Event::Notice { text, reason } => self.note(if reason.is_empty() { text } else { reason }),
                Event::Level(metrics) => sample(&mut self.level_metrics, metrics, 48),
                Event::LevelCameras(list) => {
                    self.cameras = list
                        .into_iter()
                        .filter_map(|mut lens| {
                            let id = lens.as_object_mut()?.remove("id")?.as_str()?.to_string();
                            Some((id, lens))
                        })
                        .collect();
                    self.base_camera = self.presentation["camera"].as_str().and_then(|id| self.cameras.get(id)).cloned();
                    if self.follows_default || self.camera.is_none() {
                        self.camera = self.base_camera.clone();
                        self.follows_default = true;
                    }
                    self.cut = true;
                }
                Event::Statistics { gpu, report, level, tick } => {
                    let frame = report["frame"].as_u64().unwrap_or(0) as u32;
                    if self.phase == "playing" || self.phase == "replay" {
                        self.cadence.feedback(frame, &gpu);
                        let spatial = report["mode"] != "planar";
                        let timestamps = report["device"]["timestampsAvailable"] != false;
                        if self.resolution.update(frame, Memory::read(&report), &gpu, spatial, timestamps, self.cadence.selected).is_some() {
                            self.view.size.scale = self.resolution.scale;
                        }
                    }
                    self.telemetry = json!({"level":level,"renderer":if report["mode"]=="planar"{"planar"}else{"spatial"},"interface":report["interface"],
                        // The pass timings since the last report, what geometry drew and CPU times, for measurement scripts.
                        "gpu":gpu,"geometry":report["geometry"],"cpu":match &self.runtime.view{Some(crate::runtime::View::Spatial(r))=>json!(r.cpu()),_=>Value::Null},
                        "internal":report["internal"],"upscaling":report["shading"]["upscaling"],"jitter":report["jitter"],"profile":report["profile"],"memory":report["memoryEstimate"],"device":report["device"],"frame":frame,"tick":tick,
                        "closeUps":{"subsurface":report["shading"]["subsurface"],"strands":report["shading"]["strands"]},"virtualTexture":report["virtualTexture"],
                        "meshTracing":report["shading"]["meshTracing"],"gpu":gpu,"output":report["output"]});
                }
            }
        }
        for (caption, ms) in std::mem::take(&mut self.mixer.captions) {
            self.caption = caption;
            self.caption_until = self.now() + if ms > 0. { ms } else { 2000. };
        }
    }
    /// One display callback. Draws when the pacing policy says a frame is due.
    pub fn frame(&mut self, time: f64) -> Res<bool> {
        if self.display.update() {
            self.last_pointer = None;
            self.cut = true;
            self.resized();
            self.cursor_sync();
        }
        let scan = time - self.last_display;
        self.last_display = time;
        self.cadence.callback(scan);
        self.output.pump();
        for op in std::mem::take(&mut self.ops) {
            self.run(op);
        }
        if !self.ready || self.hidden {
            return Ok(false);
        }
        let active = self.phase == "playing" || self.phase == "replay";
        if !self.cadence.due(time, active, !self.events.is_empty()) {
            return Ok(false);
        }
        let ms = if self.previous != 0. { time - self.previous } else { 0. };
        if self.previous != 0. && active {
            sample(&mut self.intervals, ms, 180);
        }
        self.previous = time;
        self.hub.advance_rumble(ms);
        let values = self.poll_devices();
        let ui = std::mem::take(&mut self.events);
        self.last_input = values.clone();
        // Look deltas are displacements. Apply each to one simulation step
        // and only retire it when that step commits.
        let playing = self.phase == "playing";
        let mut pulse = (self.pending_count > 0 && playing).then(|| self.pending.clone());
        let mut movement = None;
        let captured = self.cursor.locked && self.in_game();
        if captured {
            self.look_delta.sample(&mut pulse);
        } else {
            self.look_delta = LookDelta::default();
        }
        if captured && (self.aim[0] != 0. || self.aim[1] != 0.) {
            let moved = self.aim.map(|x| x.clamp(-1., 1.));
            let pulse = pulse.get_or_insert_with(Map::new);
            for (i, name) in ["lookX", "lookY"].into_iter().enumerate() {
                if moved[i] != 0. {
                    let held = values.get(name).and_then(Value::as_f64).unwrap_or(0.);
                    pulse.insert(name.into(), json!(round3((held + moved[i]).clamp(-1., 1.))));
                }
            }
            movement = Some(moved);
        } else {
            self.aim = [0.; 2];
        }
        self.sequence += 1;
        // Do not advertise a menu to scripts or accept its input until an
        // actual menu frame has been presented, even if a surface skips one.
        let loading = self.runtime.startup.as_ref().filter(|s| s.waiting());
        let phase = if self.phase == "loading" && loading.is_none() { "menu".to_owned() } else { self.phase.clone() };
        let sent = Sent { tick: self.tick, phase, events: ui, pulse, values, movement, ms };
        let mut input = self.controls.as_object().cloned().unwrap_or_default();
        input.extend(self.binding_state.clone());
        let menu = self.phase == "menu" || self.phase == "loading";
        let mut model = json!({"phase":sent.phase,"input":if playing{Value::Null}else{Value::Object(input)},"title":self.game["name"],"description":self.game["description"],
            "selected":self.selection,"teams":self.game["armies"],"cameras":self.cameras,"view":self.camera,"cursor":self.cursor.read(),
            "display":{"profile":self.profile,"resolution":self.resolution.mode(),"scale":self.view.size.scale,"frameLimit":self.cadence.mode(),"targetHz":self.cadence.selected,
                "output":{"requested":self.runtime.output,"mode":self.telemetry["output"]["mode"].as_str().unwrap_or("sdr")}},
            "settings":self.prefs,"caption":if self.now()<self.caption_until{self.caption.as_str()}else{""},"hasSave":self.slot_available,"lastSaved":self.last_saved,
            "persistence":self.persistence,"touch":false});
        if let (Some(display), Value::Object(fields)) = (model["display"].as_object_mut(), self.display.model()) {
            display.extend(fields);
        }
        if !self.runtime.planar {
            self.video.describe(&mut model["display"], self.view.size);
        }
        if let Some(startup) = loading {
            model["loading"] = startup.progress();
        }
        let args = FrameArgs {
            elapsed: if active { (ms * 0.001).min(0.2) } else { 0. },
            speed: if active { self.speed } else { 0. },
            cut: self.cut,
            rebuild: self.cut,
            time: time * 0.001,
            sequence: self.sequence,
            menu,
            // Optional priority textures can stream under the loading screen.
            // Other detail still waits until the opening controls are usable.
            defer_detail: !self.started,
            interface: Some(json!({"model":model,"viewport":self.viewport(),"timeMs":time,"events":sent.events})),
            stop_at_tick: (self.phase == "replay").then_some(self.replay_until),
            input: playing.then(|| sent.values.clone()),
            pulse: sent.pulse.clone(),
            selected: self.selection.clone(),
            camera: if menu { self.menu_camera.clone() } else { self.camera.clone() },
            reduced_motion: self.settings.get("reducedMotion").is_some_and(truthy),
            target_ms: 1000. / if active { self.cadence.selected } else { 30. },
        };
        let size = Size { ..self.view.size };
        let before = self.runtime.game.tick();
        let out = match self.runtime.frame(size, args) {
            Ok(out) => out,
            Err(reason) => {
                let tick = self.tick;
                sample(&mut self.recoveries, json!({"event":"lost","tick":tick,"frame":self.sequence}), 8);
                self.cursor.release();
                // The lost frame's tick may have committed and delivered its records.
                if self.runtime.game.tick() > tick {
                    self.pending.clear();
                }
                self.reset_input();
                if !self.runtime.recover(&reason) {
                    return Err(reason);
                }
                sample(&mut self.recoveries, json!({"event":"recovered","tick":tick,"frame":self.sequence}), 8);
                self.reset_presentation(Some(0));
                self.cut = true;
                self.previous = 0.;
                return Ok(false);
            }
        };
        // Simulation can advance even when the surface skips presentation.
        // In that case self.tick still describes an older displayed frame.
        if playing && self.runtime.game.tick() > before {
            self.look_delta.commit();
        }
        self.cut = false;
        self.drain();
        let Some(out) = out else {
            return Ok(false);
        };
        self.presented_frame(out, sent, time);
        Ok(true)
    }
    fn presented_frame(&mut self, out: FrameOut, sent: Sent, time: f64) {
        let FrameOut { tick, frame, alpha, interface, camera_arm, views, .. } = out;
        self.camera_arm = camera_arm;
        let arrival = self.now();
        self.tick = tick;
        let active = self.phase == "playing" || self.phase == "replay";
        if sent.phase == self.phase && active {
            self.resolution.present(frame, sent.ms, self.cadence.refresh);
        }
        if tick > sent.tick && sent.phase == "playing" {
            let signature = Value::Object(sent.values.clone()).to_string();
            if sent.pulse.is_some() || signature != self.sent_controls {
                sample(&mut self.action_trace, json!({"tick":sent.tick+1,"frame":frame,"levels":sent.values,"pulse":sent.pulse}), 64);
                self.sent_controls = if sent.pulse.is_some() { String::new() } else { signature };
            }
            self.input.commit();
            if let Some(moved) = sent.movement {
                self.aim[0] -= moved[0];
                self.aim[1] -= moved[1];
            }
            if sent.pulse.is_some() {
                self.pending.clear();
                self.pending_count = 0;
            }
        }
        let waiting = interface.as_ref().is_some_and(|i| truthy(&i["autofocusPending"]));
        if self.phase == "loading" && sent.phase == "menu" {
            self.phase = "menu".into();
        }
        if sent.phase == self.phase {
            self.feedback_received(interface, &sent.events);
        }
        if truthy(&self.hud["outcome"]) && (self.phase == "playing" || self.phase == "replay") {
            self.change("result");
        }
        if self.phase == "replay" && tick >= self.replay_until {
            self.change("paused");
        }
        if !self.started && sent.phase != "loading" {
            let first = *self.first_menu_at.get_or_insert(arrival);
            if !waiting || sent.phase != "menu" || arrival - first >= 1500. {
                self.started = true;
                self.mixer.preload();
            }
        }
        self.frame_metrics = json!({"ms":sent.ms,"time":time});
        let mut presented = json!({"frame":frame,"sequence":self.sequence,"tick":tick,"alpha":alpha});
        if let Some(views) = views {
            presented["views"] = views;
        }
        sample(&mut self.presented, presented, 120);
    }
    /// Keep what can be kept before the process ends on a fault.
    pub fn failed(&mut self, reason: &str) {
        self.cursor.release();
        self.hub.stop();
        self.ready = false;
        self.phase = "failure".into();
        let s = self.runtime.checkpoint();
        let data = json!({"id":"recovery","tick":s.tick,"record":s.record,"hud":s.hud,"interface":s.interface,"selection":self.selection,"camera":self.camera,"nextId":self.next_id});
        let _ = self.saves.commit("recovery", &data);
        let _ = std::fs::create_dir_all(&self.data);
        let _ = std::fs::write(self.data.join("last-error.txt"), format!("{reason}\nBuild {}\n", self.build));
    }
    pub fn title(&self) -> String {
        self.game["name"].as_str().unwrap_or("PsychoEngine").to_string()
    }
    pub fn inspect(&mut self) -> Value {
        let mut frames: Vec<f64> = self.intervals.iter().copied().collect();
        frames.sort_by(f64::total_cmp);
        let pct = |p: f64| frames.get((p * frames.len() as f64) as usize).copied().unwrap_or(0.);
        let menu = self.phase == "menu" || self.phase == "loading";
        let camera = if menu {
            self.menu_camera.clone()
        } else {
            self.camera_arm.as_ref().map(|a| a["resolved"].clone()).filter(|v| !v.is_null()).or_else(|| self.camera.clone()).or_else(|| Some(self.hud["play"]["camera"].clone()))
        };
        let mut input = self.controls.as_object().cloned().unwrap_or_default();
        input.extend(self.binding_state.clone());
        input.extend(json!({"cursor":self.cursor.read(),"padConnected":self.hub.connected(),"pads":self.hub.inspect(),"haptics":self.haptics.inspect(),"trace":self.action_trace,"devices":self.device_trace,
            "levels":self.last_input,"dropped":self.input.dropped,"active":self.phase=="playing"}).as_object().cloned().unwrap_or_default());
        let output = self.output.state.clone();
        let mut report = json!({"game":self.game["id"],"build":self.build,"phase":if self.started{self.phase.as_str()}else{"loading"},"tick":self.tick,"hud":self.hud,
            "display":self.display.inspect(&self.window),"errors":self.errors,"failure":null,"persistence":self.persistence,
            "metrics":{"occludedFrames":self.runtime.occluded_frames(),"resolution":self.resolution.report(),"cadence":self.cadence.report(),"graphics":self.telemetry,"recoveries":self.recoveries,"levels":self.level_metrics,
                "frameMs":{"p50":pct(0.5),"p95":pct(0.95),"count":frames.len()},"frames":self.sequence,"presented":self.presented.back(),"frameTime":self.runtime.times.report()},
            "camera":camera,"cameraArm":if menu{Value::Null}else{json!(self.camera_arm)},
            "ui":{"backend":"wgpu","focus":self.feedback["focus"],"stack":self.feedback["stack"],"digest":self.feedback["digest"],"semantics":self.semantics},
            "audio":self.mixer.inspect(&output),"input":input,"liveSwap":self.last_swap,"digest":self.runtime.game.digest()});
        if !self.runtime.planar {
            self.video.describe(&mut report["display"], self.view.size);
            report["display"]["resolution"] = self.resolution.mode();
            report["display"]["scale"] = json!(self.view.size.scale);
        }
        if let Some(startup) = &self.runtime.startup {
            report["startup"] = startup.report();
        }
        // Everything before the material wait, whose clock starts at the first frame.
        report["startup"]["launch"] = self.runtime.launch();
        report
    }
}
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pulse(delta: &LookDelta) -> Value {
        let mut out = None;
        delta.sample(&mut out);
        out.map(Value::Object).unwrap_or(Value::Null)
    }

    #[test]
    fn look_delta_coalesces_before_clamping_and_retries_until_commit() {
        let mut delta = LookDelta::default();
        let controls = json!({"sensitivity":2.});
        delta.add(700., -800., &controls);
        assert_eq!(pulse(&delta), json!({"lookDX":1., "lookDY":1.}));
        // No tick committed. A reversal cancels even the excess counts.
        delta.add(-480., 840., &controls);
        let expected = json!({"lookDX":0.44, "lookDY":-0.08});
        assert_eq!(pulse(&delta), expected);
        assert_eq!(pulse(&delta), expected);
        let mut other = Some(Map::from_iter([("lookX".into(), json!(-1)), ("fire".into(), json!(1))]));
        delta.sample(&mut other);
        assert_eq!(Value::Object(other.unwrap()), json!({"lookX":-1,"fire":1,"lookDX":0.44,"lookDY":-0.08}));
        delta.commit();
        assert_eq!(pulse(&delta), Value::Null);
    }

    #[test]
    fn look_delta_saturation_has_no_tail() {
        let mut delta = LookDelta::default();
        let controls = json!({"invertY":true});
        delta.add(-2800., 1800., &controls);
        assert_eq!(pulse(&delta), json!({"lookDX":-1., "lookDY":1.}));
        delta.commit();
        assert_eq!(pulse(&delta), Value::Null);
        delta.add(1., -1., &controls);
        assert_eq!(pulse(&delta), json!({"lookDX":0.001,"lookDY":-0.001}));
    }

    #[test]
    fn look_delta_keeps_subcounts_without_replaying_half_counts() {
        let mut delta = LookDelta::default();
        let controls = json!({"sensitivity":0.25});
        delta.add(1., 1., &controls);
        assert_eq!(pulse(&delta), Value::Null);
        delta.commit();
        delta.add(1., 1., &controls);
        assert_eq!(pulse(&delta), json!({"lookDX":0.001,"lookDY":-0.001}));
        delta.commit();
        assert_eq!(pulse(&delta), Value::Null);
        delta.commit();
        delta.add(20., 4., &controls);
        delta.add(-20., 0., &controls);
        assert_eq!(pulse(&delta), json!({"lookDY":-0.001}));
        delta.commit();
        delta.add(2., 0., &controls);
        assert_eq!(pulse(&delta), Value::Null);
    }
}
