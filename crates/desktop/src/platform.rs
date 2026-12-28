//! The native counterpart of `web/platform.mjs`: device adapters only. The
//! portable engine tree owns focus, hit testing, layout, typography,
//! animation, semantic actions and all visible game UI.
use crate::audio::{
    self, Output,
    mixer::{Library, Mixer, Prefs, audio_config},
};
use crate::awake::Screen;
use crate::bundle::{Bundle, Res};
use crate::closing::{self, Closing};
use crate::display::{self, Display};
use crate::input::{Pad, RumbleCapability};
use crate::journal::Journal;
use crate::opening::Opening;
use crate::pacing::{Cadence, Memory, Resolution};
use crate::progress::{Keeper, Progress};
use crate::runtime::{Event, FrameArgs, FrameOut, LiveSwapOptions, PROFILES, Quality, Runtime, Size};
use crate::saving::{Job, Saving};
use crate::screen_reader::ScreenReader;
use crate::storage::{Recovery, Saves, Store, Taken, state_build};
use crate::video::Video;
use render::input::interaction;
use render::input::{Modifiers, Moment, Motion, Order, PlayerInput, Sample};
use serde_json::{Map, Value, json};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use winit::window::{CursorGrabMode, Window};
use world::elements::Elements;

/// The stored settings that need another renderer.
const QUALITY: &str = "game.renderer.profile";
const OUTPUT: &str = "game.renderer.output";

pub fn truthy(v: &Value) -> bool {
    !(v.is_null() || *v == false || *v == 0 || *v == "")
}
/// Let the mixer have what the game did, while the frame is still to be drawn.
fn hear(mixer: &mut Mixer, event: &Event) {
    let Event::State { hud, events, all, listener, acoustics, .. } = event else {
        return;
    };
    let mut state = if hud["play"].is_object() { hud["play"].clone() } else { json!({}) };
    if let Some(listener) = listener {
        state["camera"] = listener.clone();
    }
    let tick = hud["tick"].as_u64().unwrap_or(0) as u32;
    mixer.state(tick, &state, events, *all, acoustics.as_ref().unwrap_or(&Value::Null));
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
impl Mods {
    fn flags(self) -> Modifiers {
        Modifiers::flags(self.shift, self.control, self.alt, self.meta)
    }
    fn pointer(self, mut event: Value) -> Value {
        event["shift"] = json!(self.shift);
        event["control"] = json!(self.control || self.meta);
        event["ctrl"] = json!(self.control);
        event["alt"] = json!(self.alt);
        event["meta"] = json!(self.meta);
        event
    }
}

#[derive(Clone, Copy)]
struct Drag {
    id: i64,
    button: i64,
    at: [f64; 2],
    mods: Mods,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragLoss {
    Pause,
    Cancel,
}

fn temporary_capture(mode: &str, data: &Value) -> Result<Option<(i64, DragLoss)>, &'static str> {
    let button = data["untilRelease"].as_i64().filter(|b| (0..=4).contains(b));
    let valid = mode == "captured" && data["persist"] != true;
    if let Some(loss) = data.get("onLoss") {
        if let Some(b) = button.filter(|_| valid && loss == "cancelDrag") {
            return Ok(Some((b, DragLoss::Cancel)));
        }
        return Err("Expected onLoss cancelDrag with temporary mouse capture");
    }
    if data.get("untilRelease").is_none() {
        return Ok(None);
    }
    match button {
        Some(b) if valid => Ok(Some((b, DragLoss::Pause))),
        _ => Err("Expected temporary mouse capture with button 0 through 4"),
    }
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
    held: Option<Drag>,
    restore: Option<(String, DragLoss)>,
}
impl Cursor {
    fn new(window: Option<Arc<Window>>) -> Self {
        Self { window, mode: "visible".into(), active: false, locked: false, error: None, attempts: 0, held: None, restore: None }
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
    fn observe(&mut self, kind: &str, button: i64, id: i64, at: [f64; 2], mods: Mods) {
        if !self.locked {
            if kind == "pointerdown" {
                self.held = Some(Drag { button, id, at, mods });
            } else if let Some(held) = &mut self.held {
                if held.id == id {
                    if kind == "pointermove" {
                        held.at = at;
                    } else if matches!(kind, "pointerup" | "pointercancel") {
                        self.held = None;
                    }
                }
            }
        }
    }
    // A viewport can request an unbounded drag from UI feedback. A tap
    // released before that feedback arrives cannot start a grab.
    fn drag(&mut self, button: i64, loss: DragLoss) {
        if !self.active || self.mode == "captured" || !self.held.is_some_and(|held| held.button == button) {
            return;
        }
        let mode = self.mode.clone();
        self.set("captured");
        if self.locked {
            self.restore = Some((mode, loss));
        } else {
            self.set(&mode);
        }
    }
    // Focus loss cancels all contacts and releases held input. Only an
    // opted-in temporary lock can leave the simulation running.
    fn pause_on_blur(&self) -> bool {
        self.locked && !matches!(self.restore, Some((_, DragLoss::Cancel)))
    }
    fn drag_by(&mut self, dx: f64, dy: f64) -> Option<Drag> {
        self.restore.as_ref()?;
        let held = self.held.as_mut()?;
        held.at[0] += dx;
        held.at[1] += dy;
        Some(*held)
    }
    fn end_drag(&mut self, button: i64) -> Option<Drag> {
        let held = self.held.filter(|held| held.button == button)?;
        let (mode, _) = self.restore.take()?;
        self.held = None;
        self.set(&mode);
        Some(held)
    }
    fn set(&mut self, mode: &str) -> bool {
        if !["visible", "hidden", "captured"].contains(&mode) {
            return false;
        }
        self.restore = None;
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
        self.held = None;
        if let Some((mode, _)) = self.restore.take() {
            self.mode = mode;
        }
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
fn drag_loss_option_requires_a_temporary_capture() {
    assert_eq!(temporary_capture("captured", &json!({})), Ok(None));
    for button in 0..=4 {
        let mut data = json!({"untilRelease":button});
        assert_eq!(temporary_capture("captured", &data), Ok(Some((button, DragLoss::Pause))));
        data["onLoss"] = json!("cancelDrag");
        assert_eq!(temporary_capture("captured", &data), Ok(Some((button, DragLoss::Cancel))));
        assert!(temporary_capture("visible", &data).is_err());
    }
    for data in [
        json!({"onLoss":"cancelDrag"}),
        json!({"untilRelease":2,"onLoss":"cancelDrag","persist":true}),
        json!({"untilRelease":5,"onLoss":"cancelDrag"}),
        json!({"untilRelease":2.5,"onLoss":"cancelDrag"}),
        json!({"untilRelease":2,"onLoss":null}),
        json!({"untilRelease":2,"onLoss":"ignore"}),
    ] {
        assert!(temporary_capture("captured", &data).is_err());
    }
}

#[test]
fn drag_loss_is_scoped_to_the_current_button_capture() {
    let mut c = Cursor::new(None);
    c.set("hidden");
    c.sync(true);
    let press = |c: &mut Cursor| c.observe("pointerdown", 2, 7, [34., 18.], Mods::default());
    press(&mut c);
    c.drag(2, DragLoss::Cancel);
    assert!(c.locked && !c.pause_on_blur());
    c.release();
    assert!(c.held.is_none() && !c.locked && !c.active);
    assert!(c.end_drag(2).is_none());
    c.sync(true);
    assert_eq!(c.read()["actual"], "hidden");
    press(&mut c);
    c.drag(2, DragLoss::Pause);
    assert!(c.pause_on_blur());
    assert!(c.end_drag(2).is_some());
    press(&mut c);
    c.drag(2, DragLoss::Cancel);
    assert!(c.end_drag(2).is_some());
    c.set("captured");
    assert!(c.pause_on_blur());
    c.drag(2, DragLoss::Cancel);
    assert!(c.pause_on_blur());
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
fn viewport_drag_tracks_virtual_position_until_its_own_release() {
    let mut c = Cursor::new(None);
    c.sync(true);
    let press = |c: &mut Cursor| c.observe("pointerdown", 2, 7, [34., 18.], Mods::default());
    press(&mut c);
    c.observe("pointerup", 2, 7, [34., 18.], Mods::default());
    c.drag(2, DragLoss::Pause);
    assert!(!c.locked);
    c.set("hidden");
    press(&mut c);
    c.observe("pointermove", -1, 7, [40., 29.], Mods::default());
    c.drag(1, DragLoss::Pause);
    assert!(!c.locked);
    c.drag(2, DragLoss::Pause);
    assert!(c.locked);
    assert_eq!(c.drag_by(-700., 35.).unwrap().at, [-660., 64.]);
    assert!(c.end_drag(1).is_none());
    let end = c.end_drag(2).unwrap();
    assert_eq!(end.at, [-660., 64.]);
    assert_eq!(end.id, 7);
    assert_eq!(c.read()["actual"], "hidden");
    press(&mut c);
    c.drag(2, DragLoss::Pause);
    c.sync(false);
    c.sync(true);
    assert!(!c.locked);
    assert_eq!(c.read()["actual"], "hidden");
    c.set("captured");
    assert!(c.locked);
    assert!(c.drag_by(2., 1.).is_none());
    assert!(c.end_drag(2).is_none());
    assert!(c.locked);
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

// A window may ask for a fresh seed without exposing a clock to gameplay.
// Like numeric starts, only the resolved u32 enters the recording.
#[derive(Default)]
struct LaunchSeed(Option<u32>);

impl LaunchSeed {
    fn select(&mut self, requested: &Value, fallback: &Value) -> u32 {
        if requested == "session" {
            use std::hash::{BuildHasher, RandomState};
            *self.0.get_or_insert_with(|| (RandomState::new().hash_one(()) as u32).max(1))
        } else {
            requested.as_u64().or_else(|| fallback.as_u64()).unwrap_or(0) as u32
        }
    }
}

#[test]
fn session_seed_is_opt_in_stable_and_independent_of_numeric_starts() {
    let mut seed = LaunchSeed::default();
    assert_eq!(seed.select(&Value::Null, &json!(42)), 42);
    assert_eq!(seed.select(&json!(0), &json!(42)), 0);
    assert_eq!(seed.0, None);
    let initial = seed.select(&json!("session"), &json!(42));
    assert_ne!(initial, 0);
    assert_eq!(seed.select(&json!(u32::MAX), &json!(42)), u32::MAX);
    assert_eq!(seed.select(&json!("session"), &json!(1)), initial);
    assert_eq!(seed.select(&Value::Null, &json!(42)), 42);
}

enum Op {
    Reset { id: &'static str, seed: u32, seat: u8 },
    Save(String),
    Restore(Load),
    Seek(u32),
    Rebind { reset: bool, remap: Option<Map<String, Value>>, reference: Option<String>, key: Option<Value>, loading: bool },
}
/// A save on its way to being the game.
struct Load {
    /// The slot that the menu asked for. After an error `slot` can be another one.
    asked: String,
    slot: String,
    mode: &'static str,
    item: Value,
    external: bool,
    /// It is the one that an error left behind.
    recovery: Option<Taken>,
}
/// How long the window waits for a save to open before it says so. One with a state is there by then.
const AT_ONCE: Duration = Duration::from_millis(50);
struct Waiting {
    opening: Opening,
    load: Load,
    /// What was asked for after it, which is meant for the run that it brings.
    after: Vec<Op>,
}
/// Take the loads out of what was asked for, and the saves and seeks after them: those were meant
/// for the run that a load brings, and would write another one over the save.
fn without_loads(ops: &mut Vec<Op>) -> Vec<Load> {
    let mut loads = vec![];
    for op in std::mem::take(ops) {
        match op {
            Op::Restore(load) => loads.push(load),
            Op::Save(_) | Op::Seek(_) if !loads.is_empty() => {}
            op => ops.push(op),
        }
    }
    loads
}
/// The rows that the first scan of the saves fills in.
fn lock(rows: &Mutex<Vec<Value>>) -> MutexGuard<'_, Vec<Value>> {
    rows.lock().unwrap_or_else(|e| e.into_inner())
}
impl Op {
    /// Whether it leaves something on the disk.
    fn stored(&self) -> bool {
        matches!(self, Op::Save(_) | Op::Rebind { .. })
    }
}
struct Sent {
    phase: String,
    events: Vec<Value>,
    pulse: Option<Map<String, Value>>,
    values: Map<String, Value>,
    ms: f64,
    /// The frame showed that somebody wants to close the game.
    closing: bool,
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
    /// `--graphics-memory`: pretend the card has this many MiB.
    pub graphics_memory: Option<u32>,
    /// `--output`: auto, sdr or hdr.
    pub output: Option<String>,
    pub window_mode: Option<String>,
    /// `--size` was given, for a window whatever the game prefers.
    pub sized: bool,
    /// A `--script` run, whose captures must not depend on the display.
    pub scripted: bool,
    /// The game's icon as width, height and RGBA.
    pub icon: (u32, u32, Vec<u8>),
}
impl Options {
    /// The quality tier to ask the renderer for: the flag, else the stored
    /// preference, else the project's own tier or Standard for a scripted
    /// run, whose captures must not depend on the graphics card, else what
    /// suits the card.
    pub fn quality(&self, store: &Store) -> Quality {
        let known = |p: &String| p == "auto" || PROFILES.contains(&p.as_str());
        let named = self.profile.clone().or_else(|| store.get(QUALITY)).filter(known);
        Quality { tier: named.or((!self.scripted).then(|| "auto".into())), graphics_memory: self.graphics_memory }
    }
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
        store.get(OUTPUT).filter(valid).unwrap_or_else(|| "auto".into())
    }
}

pub struct Platform {
    /// The window's.
    title: String,
    /// Settings and their new values that wait for a renderer.
    chosen: Vec<(&'static str, String)>,
    pub runtime: Runtime,
    window: Arc<Window>,
    pub display: Display,
    closing: Closing,
    screen: Screen,
    store: Store,
    data: PathBuf,
    build: String,
    video: Video,
    resolution: Resolution,
    cadence: Cadence,
    game: Value,
    launch_seed: LaunchSeed,
    hud: Value,
    presentation: Value,
    controls: Value,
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
    /// What the last error left behind, until it is loaded.
    recovery: Option<Recovery>,
    /// The tick at which this run took up a recovery save.
    resumed: Option<u64>,
    /// A game was started or loaded.
    played: bool,
    /// Runs that keep nothing have none.
    journal: Option<Journal>,
    saving: Saving,
    /// What the player keeps from one run to the next.
    progress: Keeper,
    persistence: Value,
    recoveries: VecDeque<Value>,
    /// Saves that this version of the game cannot open, once a thread has read them.
    other_saves: Arc<Mutex<Vec<Value>>>,
    pub mixer: Mixer,
    pub output: Output,
    prefs: Value,
    previous: f64,
    last_tick_time_ms: Option<f64>,
    cut: bool,
    caption: Value,
    caption_until: f64,
    speed: f64,
    next_id: u64,
    settings: Map<String, Value>,
    feedback: Value,
    elements: Elements,
    reader: ScreenReader,
    presented: VecDeque<Value>,
    intervals: VecDeque<f64>,
    events: Vec<Value>,
    telemetry: Value,
    notices: crate::notices::Notices,
    last_input: Map<String, Value>,
    errors: VecDeque<String>,
    level_metrics: VecDeque<Value>,
    /// The input rules, shared with the web player.
    pub input: PlayerInput,
    /// Every connected controller, as the window host last read them.
    pub pads: Vec<Pad>,
    rumble: RumbleCapability,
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
    opening: Option<Waiting>,
    last_pointer: Option<[f64; 2]>,
    /// The last press: time, position, button and how many in a row.
    press: interaction::Presses,
    import: Option<bool>,
    frame_metrics: Value,
    last_swap: Value,
}

/// Take over the scene's size from automatic resolution.
fn follow(size: &mut Size, resolution: &Resolution) {
    size.scale = resolution.scale;
    [size.resolve_width, size.resolve_height] = resolution.resolve_size();
}

fn measure(window: &Window, compact: bool, video: &Video, resolution: &mut Resolution) -> View {
    let own = window.inner_size();
    let factor = window.scale_factor().max(0.25);
    let (w, h) = ((f64::from(own.width.max(64)) / factor).max(64.), (f64::from(own.height.max(48)) / factor).max(48.));
    let physical = crate::window_mode::drawn(window);
    let (width, height) = (physical.width.max(64), physical.height.max(48));
    let ratio = f64::from(width) / w;
    // The interface is drawn in all pixels of the surface. Only the scene is capped.
    let mut size = video.size([width, height], [w, h], ratio, compact, resolution.scale);
    resolution.set_resolve_size(size.resolve_width, size.resolve_height, video.picked_output());
    follow(&mut size, resolution);
    View {
        size,
        logical: [w, h],
        ratio,
    }
}

/// The figures of the lamps' shadow maps, without the list of every face.
fn lamp_shadows(report: &Value) -> Value {
    let mut figures = report.clone();
    if let Some(all) = figures.as_object_mut() {
        all.retain(|_, v| !v.is_array() && !v.is_object());
    }
    figures
}
impl Platform {
    pub fn open(bundle: Bundle, window: Arc<Window>, options: Options, mut progress: impl FnMut(f64, &str)) -> Res<Self> {
        let reader = ScreenReader::open(&window);
        let build = bundle.build().to_string();
        let id = bundle.manifest["project"].as_str().unwrap_or("game").to_string();
        let data = crate::storage::data_dir(&id, options.data.as_deref());
        let store = Store::new(&data);
        let haptics = store.get("game.input.haptics").as_deref() != Some("off");
        let output = options.output_mode(&store);
        let quality = options.quality(&store);
        let mut compact = quality.compact();
        let remember = !options.scripted || options.data.is_some();
        let video = Video::new(remember.then_some(&store));
        let mut resolution = Resolution::new(compact, video.scale());
        let limit = store.get("game.renderer.cadence").and_then(|v| v.parse().ok());
        let mut cadence = Cadence::new(compact, limit);
        let mut view = measure(&window, compact, &video, &mut resolution);
        let library = Library::new(&bundle);
        let size = Size { ..view.size };
        let (mut runtime, world) = Runtime::start(bundle, window.clone(), quality, size, &output, options.scripted, options.icon.clone(), &mut progress)?;
        // Only the open device tells what the graphics card is. `frame` looks
        // again when it opens later.
        if runtime.compact != compact {
            compact = runtime.compact;
            resolution = Resolution::new(compact, video.scale());
            cadence = Cadence::new(compact, limit);
            view = measure(&window, compact, &video, &mut resolution);
        }
        let loading = runtime.opening() || runtime.startup.as_ref().is_some_and(|s| s.waiting());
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
        let window_mode = presentation["window"]["mode"].as_str().map(String::from);
        let menu_camera = presentation["openingCamera"].as_str().and_then(|id| cameras.get(id)).or_else(|| cameras.values().next()).cloned();
        let base_camera = presentation["camera"].as_str().and_then(|id| cameras.get(id)).cloned();
        let mut saves = Saves::new(&game_id, &build, &world.simulation, store.clone());
        let journal = remember.then(|| Journal::new(saves.journal(), &build));
        if let Some(journal) = &journal {
            journal.take(&mut saves);
        }
        let progress = Keeper::new(Progress::new(&game_id, &build, store.clone()));
        let stored = saves.open("local").filter(|_| saves.openable("local").is_some_and(|item| item["from"].is_null()));
        let other_saves = Arc::new(Mutex::new(vec![]));
        if remember {
            // It reads the whole program once, which the first save or load should not wait for.
            let game_build = build.clone();
            std::thread::spawn(move || state_build(&game_build));
            let (saves, found) = (Saves::new(&game_id, &build, &world.simulation, store.clone()), other_saves.clone());
            std::thread::spawn(move || {
                let rows = saves.others();
                *lock(&found) = rows;
            });
        }
        let persistence = match &stored {
            Some(s) => json!({"mode":"persistent","slot":"local","tick":s["tick"],"generation":s["generation"],"recovered":truthy(&s["recovered"]),"legacy":truthy(&s["legacy"])}),
            None => json!({"mode":"none"}),
        };
        let prefs = json!({"sound":true,"volume":0.76,"ambient":0.78,"music":0.55,"effects":0.94,"ui":0.7,"dialogue":1,"captions":true});
        let config = audio_config(&game["play"]["audio"], &presentation["audio"]);
        let reverb = audio::mixer::clamp(config["reverb"].as_f64().unwrap_or(0.19), 0., 1.) as f32;
        let (output, desk) = Output::open(options.audio, reverb);
        let mixer = Mixer::new(config, prefs.clone(), desk, library, &game["budgets"]);
        let cursor_default = controls["cursor"].as_str().unwrap_or("visible").to_string();
        let cursor_preference = store.get(&format!("game.{game_id}.cursor-v1"));
        let mut cursor = Cursor::new((!options.scripted).then(|| window.clone()));
        if !cursor.set(cursor_preference.as_deref().unwrap_or(&cursor_default)) {
            cursor.set(&cursor_default);
        }
        let settings = json!({"locale":"","theme":"","scale":1,"textScale":1,"variables":{},"reducedMotion":false});
        let mut input = PlayerInput::new(Order::Index);
        input.haptics.enabled = haptics;
        input.bind(&controls);
        Ok(Self {
            runtime,
            display: Display::new(window.clone(), &store, options.window_mode.as_deref(), window_mode.as_deref().filter(|_| !options.sized), remember),
            closing: Closing::default(),
            screen: Screen::new(std::time::Instant::now()),
            store,
            data,
            build,
            video,
            resolution,
            cadence,
            hud: world.initial,
            presentation,
            controls,
            camera: base_camera.clone(),
            base_camera,
            menu_camera,
            cameras,
            follows_default: true,
            camera_arm: None,
            title: String::new(),
            chosen: vec![],
            phase: if loading { "loading" } else { "menu" }.into(),
            previous_mode: "playing".into(),
            replay_until: 0,
            last_saved: stored.as_ref().map_or(Value::Null, |s| s["tick"].clone()),
            slot_available: stored.is_some(),
            recovery: if remember { saves.recovery() } else { None },
            resumed: None,
            played: false,
            journal,
            saving: Saving::new(saves),
            progress,
            persistence,
            recoveries: VecDeque::new(),
            other_saves,
            mixer,
            output,
            prefs,
            previous: 0.,
            last_tick_time_ms: None,
            cut: true,
            caption: json!(""),
            caption_until: 0.,
            speed: 1.,
            next_id: 1,
            settings: settings.as_object().cloned().unwrap_or_default(),
            feedback: json!({}),
            elements: Elements::default(),
            reader,
            presented: VecDeque::new(),
            intervals: VecDeque::new(),
            events: vec![],
            telemetry: json!({}),
            notices: Default::default(),
            last_input: Map::new(),
            errors: VecDeque::new(),
            level_metrics: VecDeque::new(),
            input,
            pads: vec![],
            rumble: RumbleCapability::detect(),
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
            opening: None,
            last_pointer: None,
            press: interaction::Presses::default(),
            import: None,
            frame_metrics: Value::Null,
            last_swap: Value::Null,
            game,
            launch_seed: LaunchSeed::default(),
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
        self.ready && self.phase == "playing" && self.opening.is_none() && !self.display.pending() && self.focused && !self.hidden && !truthy(&self.feedback["modal"]) && !truthy(&self.feedback["editing"]) && !self.binding_state.get("listening").is_some_and(truthy)
    }
    fn cursor_sync(&mut self) {
        let active = self.in_game();
        self.cursor.sync(active);
    }
    /// Log what was just pressed or released, apart from controllers.
    fn trace(&mut self) {
        for c in self.input.queue.take_changes() {
            if !c.source.starts_with("pad") {
                self.device(json!({"source":c.source,"kind":if c.down{"down"}else{"up"},"binding":c.binding,"action":c.action,"value":c.value,"owner":"game"}));
            }
        }
    }
    /// Drop device state and one-shot actions, but keep the interface's queued
    /// records. A run boundary clears `input.menu` first.
    fn reset_input(&mut self) {
        self.input.reset();
        // A hidden window can publish status before it samples another frame.
        self.last_input.clear();
        self.sent_controls.clear();
    }
    fn bind(&mut self, mapping: Value) {
        self.input.bind(&mapping);
        self.controls = mapping;
        self.sent_controls.clear();
    }
    fn route(&mut self, mut event: Value) {
        if !self.ready || self.phase == "loading" {
            return;
        }
        let moving = event["type"] == "pointermove";
        let same = self.events.last().is_some_and(|last| last["type"] == "pointermove" && last["id"] == event["id"]);
        match interaction::queue_action(self.events.len(), moving, same) {
            interaction::QueueAction::Ignore => return,
            interaction::QueueAction::DiscardFirst => { self.events.remove(0); }
            interaction::QueueAction::ReplaceLast => { self.events.pop(); }
            interaction::QueueAction::Push => {}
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
            self.input.hub.stop();
        }
        self.reset_presentation(None);
        self.binding_state.remove("listening");
        if next == "paused" {
            self.previous_mode = self.phase.clone();
        }
        if self.phase == "playing" {
            self.note_played(true);
        }
        self.phase = next.into();
        if next == "result" && let Some(journal) = &mut self.journal {
            journal.end(&self.saving, None);
        }
        self.mixer.scene(next, self.tick);
        // Start already discarded the previous run's input. Preserve only
        // records sent after start or by a paused menu, never device state.
        if next != "playing" {
            self.input.menu.clear();
        }
        self.reset_input();
        self.cut = true;
        self.previous = 0.;
    }
    /// Change the quality tier or the display output. Both need another
    /// renderer, which opens while the window goes on.
    fn choose(&mut self, setting: &'static str, mode: &str) {
        let before = self.runtime.compact;
        self.chosen.retain(|c| c.0 != setting);
        self.chosen.push((setting, mode.to_string()));
        if setting == QUALITY { self.runtime.set_quality(mode) } else { self.runtime.set_output(mode) }
        self.settle_choice(before);
    }
    /// Store what was chosen once a renderer for it works. Otherwise tell why
    /// it does not.
    fn settle_choice(&mut self, before: bool) {
        self.follow_tier(before);
        let Some(result) = self.runtime.reopened.take() else { return };
        let chosen = std::mem::take(&mut self.chosen);
        match result {
            Ok(()) => chosen.iter().for_each(|(setting, mode)| {
                let _ = self.store.set(setting, mode);
            }),
            Err(reason) => self.note(&reason),
        }
        self.resized();
        self.cut = true;
        // The time the game stood still is not a slow frame.
        self.previous = 0.;
    }
    /// Size the frame and its rate for the tier in use, when `before` (whether
    /// it was a compact one) no longer holds.
    fn suit_tier(&mut self, before: bool) {
        if self.runtime.compact != before {
            self.resolution = Resolution::new(self.runtime.compact, self.video.scale());
            let limit = self.store.get("game.renderer.cadence").and_then(|v| v.parse().ok());
            self.cadence = Cadence::new(self.runtime.compact, limit);
        }
    }
    /// The same under the loading screen. The device can open there, or
    /// another graphics backend take over with another graphics card.
    fn follow_tier(&mut self, before: bool) {
        if self.runtime.compact != before {
            self.suit_tier(before);
            self.measure();
        }
    }
    fn measure(&mut self) {
        self.view = measure(&self.window, self.runtime.compact, &self.video, &mut self.resolution);
    }
    fn viewport(&self) -> Value {
        let mut viewport = self.settings.clone();
        viewport.insert("size".into(), json!(self.view.logical));
        viewport.insert("pixelRatio".into(), json!(self.view.ratio.max(0.25)));
        viewport.insert("safeArea".into(), json!([0, 0, 0, 0]));
        if self.reader.listening() {
            viewport.insert("screenReader".into(), json!(true));
        }
        Value::Object(viewport)
    }
    /// The export folder for recordings. The page downloads them instead.
    fn download(&mut self, slot: &str) {
        let result = self.saving.saves().recording(slot).and_then(|data| {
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
    fn restore(&mut self, asked: &str, slot: &str, item: Option<Value>, mode: &'static str, external: bool, recovery: Option<Taken>) {
        let Some(item) = item else {
            return;
        };
        // An active surface must relinquish ownership before the world is replaced.
        if mode != "load" || self.cursor.active {
            self.cursor.release();
        }
        self.persistence["error"] = Value::Null;
        self.ops.push(Op::Restore(Load { asked: asked.into(), slot: slot.into(), mode, item, external, recovery }));
    }
    /// A recording dropped on the window stands in for the page's file picker.
    pub fn import(&mut self, path: &std::path::Path) {
        if self.phase == "loading" {
            return;
        }
        let replay = self.import.take().unwrap_or(false);
        let result = std::fs::metadata(path)
            .map_err(|e| e.to_string())
            .and_then(|m| {
                if m.len() >= crate::storage::LIMIT as u64 {
                    Err("Recording must be under 512 MiB.".into())
                } else {
                    Ok(())
                }
            })
            .and_then(|_| std::fs::read_to_string(path).map_err(|e| e.to_string()))
            .and_then(|text| self.saving.saves().import_recording(&text));
        match result {
            Ok(item) => self.restore("", "", Some(item), if replay { "replay" } else { "load" }, true, None),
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
                self.input.menu.input(name, c["value"].clone());
                return;
            }
            Some("event") => {
                self.input.menu.event(c["event"].clone());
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
                self.input.menu.clear();
                self.reset_input();
                self.events.clear();
                let named = d["camera"].as_str().filter(|id| !id.is_empty());
                self.camera = match named {
                    Some(id) => self.cameras.get(id).cloned(),
                    None => self.base_camera.clone(),
                };
                self.follows_default = named.is_none() || self.camera.is_none();
                self.speed = 1.;
                self.next_id = 1;
                let seed = self.launch_seed.select(&d["seed"], &self.game["seed"]);
                let seat = d["seat"].as_u64().unwrap_or(if name == "restart" { self.hud["seat"].as_u64().unwrap_or(0) } else { 0 }) as u8;
                self.ops.push(Op::Reset { id: "start", seed, seat });
            }
            "pause" | "resume" => {
                if let Some(next) = interaction::transition(name, &self.phase, &self.previous_mode, self.tick < self.replay_until) {
                    self.change(next);
                }
            }
            "menu" => {
                let seed = self.game["seed"].as_u64().unwrap_or(0) as u32;
                self.ops.push(Op::Reset { id: "menu", seed, seat: 0 });
            }
            "quit" => self.closing.command(d),
            "speed" => {
                self.speed = interaction::speed(d["rate"].as_f64().unwrap_or_default());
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
                    self.note("Expected frame limit auto or 20–1000 Hz");
                }
            }
            "output" => {
                let mode = d["mode"].as_str().unwrap_or_default();
                if !matches!(mode, "auto" | "sdr" | "hdr") {
                    self.note("Expected output auto, sdr or hdr");
                } else {
                    self.choose(OUTPUT, mode);
                }
            }
            "quality" => {
                let mode = d["mode"].as_str().unwrap_or_default();
                if mode != "auto" && !PROFILES.contains(&mode) {
                    self.note("Expected quality auto, mobile, compact, standard, high or ultra");
                } else {
                    if d["keepOverrides"] != true {
                        self.video.reset_graphics();
                    }
                    self.choose(QUALITY, mode);
                }
            }
            "graphics" => {
                if self.runtime.planar {
                    self.note("Spatial graphics settings unavailable");
                    return;
                }
                if let Err(error) = self.video.set_graphics(d) {
                    self.note(error);
                }
            }
            "vsync" => {
                if self.runtime.planar {
                    self.note("Spatial video settings unavailable");
                    return;
                }
                let mode = d["mode"].as_str().unwrap_or_default();
                let supported = self.runtime.vsync_modes();
                match self.video.set_vsync(mode, &supported) {
                    Ok(_) => self.resized(),
                    Err(error) => self.note(error),
                }
            }
            "shadowCache" => {
                if self.runtime.planar {
                    self.note("Spatial video settings unavailable");
                    return;
                }
                if let Err(error) = self.video.set_shadow_cache(&d["mib"]) {
                    self.note(error);
                }
            }
            // For whoever looks into the speed of a game. `metrics.frameTime` has the result.
            "measureGpu" => {
                let on = d["on"].as_bool().unwrap_or(true);
                if !self.runtime.measure_gpu(on) && on {
                    self.note("This graphics card cannot time work between passes");
                }
            }
            // A test control: the pools follow as if the system had lowered
            // this program's budget. Null returns to the real card.
            "graphicsMemory" => self.runtime.pretend_memory(d["mib"].as_u64().map(|v| v.min(1 << 20) as u32)),
            "resolution" => {
                if self.resolution.configure(&d["scale"], self.current_frame() as u32) {
                    follow(&mut self.view.size, &self.resolution);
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
                self.input.haptics.enabled = d["enabled"] != false;
                if !self.input.haptics.enabled {
                    self.input.hub.stop();
                }
                let _ = self.store.set("game.input.haptics", if self.input.haptics.enabled { "on" } else { "off" });
            }
            "cursor" => {
                let wanted = d["mode"].as_str().unwrap_or_default();
                let mode = if wanted == "default" { self.cursor_default.clone() } else { wanted.to_string() };
                match temporary_capture(&mode, d) {
                    Ok(Some((button, loss))) => {
                        if self.in_game() {
                            self.cursor.drag(button, loss);
                        }
                        return;
                    }
                    Err(why) => {
                        self.note(why);
                        return;
                    }
                    Ok(None) => {}
                }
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
            // A second press while it opens. Another save takes its place.
            "load" | "replay" if self.opens(name, &slot) => {}
            "load" => {
                let continues = self.phase == "menu" && slot == "local";
                let kept = self.recovery.take_if(|r| slot == "recovery" || continues && r.continues);
                let taken = kept.as_ref().and_then(|_| self.saving.saves().recovery_taken());
                let item = kept.map(|r| {
                    let mut item = r.item;
                    item["resumes"] = json!(true);
                    item
                });
                match item {
                    Some(item) => self.restore(&slot, "recovery", Some(item), "load", false, taken),
                    None => {
                        let item = self.saving.saves().openable(&slot);
                        self.restore(&slot, &slot, item, "load", false, None);
                    }
                }
            }
            "replay" => {
                let item = self.saving.saves().openable(&slot);
                self.restore(&slot, &slot, item, "replay", false, None);
            }
            "cancelLoad" => drop(self.turn_back()),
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
                self.input.clear_capture();
                let reference = d["ref"].as_str().map(String::from);
                if truthy(&d["listen"]) && reference.as_ref().is_some_and(|r| self.input.controls.bindings.iter().any(|b| &b.reference == r)) {
                    self.reset_input();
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
                self.input.axis(name, level);
                self.trace();
            }
            "camera" => {
                let lens = match d["id"].as_str().filter(|id| !id.is_empty()) {
                    Some(id) => self.cameras.get(id).cloned(),
                    None => d.get("lens").filter(|l| l.is_object()).cloned(),
                };
                if let Some(lens) = lens {
                    let Some(camera) = interaction::presentation_lens(&lens) else {
                        self.note("Invalid camera lens");
                        return;
                    };
                    self.camera = Some(camera);
                    self.follows_default = false;
                } else {
                    self.camera = self.base_camera.clone();
                    self.follows_default = true;
                }
                self.cut = truthy(&d["cut"]);
            }
            // Copy and cut raised by the interface, which names the text.
            "clipboard" => crate::clipboard::write(d["text"].as_str().unwrap_or_default()),
            other => self.note(format!("Unknown platform command {other}")),
        }
    }
    fn entered(&mut self, id: &str) {
        self.played |= !matches!(id, "menu" | "replay");
        self.resumed = None;
        if let Some(journal) = &mut self.journal {
            journal.restart();
            if id == "menu" {
                journal.end(&self.saving, None);
            }
        }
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
    /// Tell the player of the saves that now lie on the disk.
    fn saved(&mut self) {
        for written in self.saving.written() {
            written.tell(&mut self.persistence);
            if written.status.is_ok() && written.slot == "local" {
                self.slot_available = true;
                self.last_saved = written.tick;
                if let (Some(_), Some(now)) = (&self.recovery, written.recovery) {
                    self.recovery = now;
                }
            }
        }
    }
    /// Pass on what the game wants stored, and give it a newer document if there is one.
    fn keep_progress(&mut self, now: bool) {
        // Taking it needs the game, and that would wait for the next tick.
        let waits = self.runtime.game.keeps_progress();
        let write = waits.then(|| self.runtime.game.take_progress()).flatten().and_then(|text| serde_json::from_str(&text).ok());
        let mut newer = match write {
            Some(write) => self.progress.take(write),
            None => self.progress.tick(),
        };
        if now {
            newer = self.progress.flush().or(newer);
        }
        self.hand_progress(newer);
    }
    fn hand_progress(&mut self, document: Option<Value>) {
        let Some(document) = document else { return };
        if let Err(reason) = self.runtime.game.offer_progress(&document.to_string()) {
            self.note(format!("Your progress could not be read. {reason}"));
        }
    }
    /// Another run begins or the game ends, so nobody waits for the save that is opening. What was
    /// asked for after it was meant for the run that never came.
    fn leave(&mut self) -> bool {
        let Some(Waiting { load, .. }) = self.opening.take() else { return false };
        self.not_taken(load)
    }
    /// It was no try to take up what an error left behind. Returns whether this was about that.
    fn not_taken(&mut self, load: Load) -> bool {
        let recovery = load.recovery.is_some();
        if let Some(taken) = load.recovery {
            let saves = self.saving.saves();
            saves.recovery_left(taken);
            let recovery = saves.recovery();
            drop(saves);
            self.recovery = recovery;
        }
        recovery
    }
    /// Whether this save is on its way already.
    fn opens(&self, mode: &str, slot: &str) -> bool {
        let asked = self.ops.iter().rev().find_map(|op| if let Op::Restore(load) = op { Some(load) } else { None });
        let load = asked.or(self.opening.as_ref().map(|waiting| &waiting.load));
        load.is_some_and(|load| load.mode == mode && !load.external && (load.asked == slot || load.slot == slot))
    }
    /// The player does not want the save that is opening. The game goes on as it stood. Returns
    /// whether that was what an error left behind.
    fn turn_back(&mut self) -> bool {
        let mut recovery = false;
        // One that was asked for in this frame has not begun.
        for load in without_loads(&mut self.ops) {
            recovery |= self.not_taken(load);
        }
        recovery |= self.leave();
        self.reset_input();
        self.previous = 0.;
        self.cursor_sync();
        recovery
    }
    /// Go on with the save that was opening, once it is there.
    fn opened(&mut self, wait: Duration) {
        let Some(result) = self.opening.as_ref().and_then(|waiting| waiting.opening.result(wait)) else { return };
        let Some(Waiting { load, after, .. }) = self.opening.take() else { return };
        match result.and_then(|run| self.take_over(&load, run)) {
            Ok(()) => after.into_iter().for_each(|op| self.run(op)),
            Err(reason) => self.not_opened(load, reason),
        }
    }
    fn take_over(&mut self, load: &Load, run: world::Run<world::Resting>) -> Res<()> {
        let Load { mode, item, external, .. } = load;
        let loads = *mode == "load";
        let interface = item["interface"].as_str().filter(|_| loads && item["build"] == self.build.as_str());
        self.replay_until = self.runtime.restore(run, *mode == "replay", interface)?;
        let document = self.progress.start(true, *external);
        self.hand_progress(document);
        self.drain();
        let continued = external.then(|| {
            let inputs = serde_json::from_str::<Value>(item["record"].as_str().unwrap_or_default()).unwrap_or_default();
            inputs["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i["id"].as_str()?.strip_prefix("action-")?.parse::<u64>().ok())
                .fold(1, |n, i| n.max(i + 1))
        });
        self.camera = item.get("camera").filter(|c| loads && c.is_object()).cloned().or_else(|| self.base_camera.clone());
        self.follows_default = !(loads && item["camera"].is_object());
        self.next_id = item["nextId"].as_u64().filter(|n| *n > 0).or(continued).unwrap_or(self.next_id);
        self.speed = 1.;
        self.input.menu.clear();
        self.reset_input();
        self.entered(mode);
        self.resumed = item["tick"].as_u64().filter(|_| item["resumes"] == true);
        Ok(())
    }
    fn not_opened(&mut self, load: Load, reason: String) {
        self.previous = 0.;
        if !reason.contains(world::OTHER_VERSION) {
            self.persistence["error"] = json!(reason);
        } else if load.external {
            self.persistence["error"] = json!("This recording is from another version of the game and does not fit this one.");
        } else {
            let mut saves = self.saving.saves();
            saves.refuse(&load.slot, &load.item);
            *lock(&self.other_saves) = saves.others();
            drop(saves);
            self.slot_available &= load.slot != "local";
        }
    }
    /// Requests the page posts to its worker. They run between frames.
    fn run(&mut self, op: Op) {
        if matches!(op, Op::Reset { .. } | Op::Restore(_)) {
            self.leave();
            self.keep_progress(true);
        }
        if let (Some(waiting), Op::Save(_) | Op::Seek(_)) = (&mut self.opening, &op) {
            waiting.after.push(op);
            return;
        }
        match op {
            Op::Reset { id, seed, seat } => match self.runtime.reset(seed, seat) {
                Ok(()) => {
                    let document = self.progress.start(false, false);
                    self.hand_progress(document);
                    self.drain();
                    self.entered(id);
                }
                Err(reason) => self.note(reason),
            },
            Op::Save(slot) => {
                let s = self.runtime.checkpoint(true);
                let mut data = json!({"id":slot,"tick":s.tick,"hud":s.hud,"interface":s.interface,"camera":self.camera,"nextId":self.next_id});
                data["record"] = Value::String(s.record);
                let build = self.build.clone();
                let state = s.kept.map(|kept| Box::new(move || kept.state(&state_build(&build))) as Box<_>);
                // It may be of another run than the recovery, or further on.
                let recovery = slot == "local" && self.recovery.is_some();
                self.saving.save(Job { slot, data, state, recovery });
            }
            Op::Restore(load) => {
                let record = load.item["record"].as_str().unwrap_or_default().to_string();
                let state = if load.external { vec![] } else { self.saving.saves().state(&load.slot, &load.item) };
                let build = self.build.clone();
                // Only a state asks for the build, and nothing should wait for that without one.
                let state = move || if state.is_empty() { Default::default() } else { (state, state_build(&build)) };
                match Opening::begin(&self.runtime.game, record, state) {
                    Ok(opening) => self.opening = Some(Waiting { opening, load, after: vec![] }),
                    Err(reason) => self.not_opened(load, reason),
                }
                self.opened(AT_ONCE);
            }
            Op::Seek(tick) => {
                if let Some(journal) = &mut self.journal {
                    journal.restart();
                }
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
        }
    }
    fn poll_devices(&mut self) -> Sample {
        // Every connected controller is polled. An unfocused window sees none,
        // which releases whatever they held.
        let list = if self.focused { std::mem::take(&mut self.pads) } else { vec![] };
        let menu = self.phase != "playing" || self.opening.is_some() || truthy(&self.feedback["modal"]) || truthy(&self.feedback["editing"]);
        let keys = self.input.poll(&list, menu);
        if self.focused {
            self.pads = list;
        }
        for key in keys {
            self.route(json!({"type":"gamepad","key":key}));
        }
        let playing = self.phase == "playing" && self.opening.is_none();
        let captured = self.cursor.locked && self.in_game();
        self.input.sample(Moment { playing, menu, focused: self.focused, locked: self.cursor.locked, captured })
    }

    // Device entry points. The window and the test script both arrive here.

    pub fn listening(&self) -> bool {
        self.binding_state.get("listening").is_some_and(truthy)
    }
    fn capture_key(&mut self, code: &str, down: bool, mods: Mods) {
        if let Some(code) = self.input.capture_key(code, down, mods.flags()) {
            let reference = self.binding_state.remove("listening").and_then(|r| r.as_str().map(String::from));
            if code != "Escape" {
                let key = if code == "Backspace" { Value::Null } else { json!(code) };
                self.ops.push(Op::Rebind { reset: false, remap: None, reference, key: Some(key), loading: false });
            }
        }
    }
    pub fn key(&mut self, code: &str, down: bool, repeat: bool, mods: Mods, typed: Option<&str>) {
        self.screen.used(std::time::Instant::now(), false);
        if !down {
            self.input.key(code, false);
            self.trace();
            if self.listening() {
                self.capture_key(code, false, mods);
            }
            return;
        }
        if self.composing || !self.ready {
            return;
        }
        let editing = truthy(&self.feedback["editing"]);
        if self.listening() {
            if !repeat {
                self.capture_key(code, true, mods);
            }
            return;
        }
        let held = self.input.modifiers(mods.flags());
        let bound = self.in_game() && self.input.bound_with(code, held);
        if !editing && display::shortcut(code, mods) && !bound {
            if !repeat && self.phase != "loading" {
                self.display.toggle();
                self.cursor_sync();
            }
            return;
        }
        if editing && !self.last_editor.is_empty() {
            let chord = mods.meta || mods.control;
            // The interface names the copied text in a `clipboard` command.
            // A paste reads the system clipboard here, as the page's paste
            // event does.
            if chord && !mods.alt && matches!(code, "KeyC" | "KeyX") {
                self.route(json!({"type":"key","key":code,"node":self.last_editor,"shift":mods.shift,"control":mods.control,
                    "ctrl":mods.control,"alt":mods.alt,"meta":mods.meta}));
                return;
            }
            if chord && !mods.alt && code == "KeyV" {
                if let Some(text) = crate::clipboard::read().filter(|t| !t.is_empty()) {
                    self.route(json!({"type":"paste","text":text,"node":self.last_editor}));
                }
                return;
            }
            if let Some((key, control)) = interaction::editor_key(code, mods.control, mods.alt, mods.meta) {
                self.route(json!({"type":"key","key":key,"node":self.last_editor,"shift":mods.shift,"control":control,
                    "ctrl":mods.control,"alt":mods.alt,"meta":mods.meta}));
                return;
            }
        }
        // Alt with Up or Down opens and closes a focused select.
        let popup = interaction::popup(code, mods.control, mods.alt, mods.meta, editing);
        if (mods.meta || mods.control || mods.alt) && !popup && !bound && Modifiers::code(code).is_none() {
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
        if bound {
            let phase = self.last_tick_time_ms.map(|t0| ((self.now() - t0) / (1000. / 60.)).clamp(0., 0.999));
            self.input.set_subtick(phase);
            self.input.key_with(code, true, held);
            self.input.set_subtick(None);
            self.trace();
            return;
        }
        // The typed character lets a select or list find an entry by name on
        // any keyboard layout.
        let mut key = json!({"type":"key","key":code,"shift":mods.shift,"control":mods.control,
            "ctrl":mods.control,"alt":mods.alt,"meta":mods.meta});
        if let Some(text) = typed.filter(|t| !editing && t.chars().count() == 1 && *t != " " && !t.chars().any(char::is_control)) {
            key["text"] = json!(text);
        }
        self.route(key);
    }
    /// Give screen readers what the last frame showed, and take what they want from this one.
    fn read_aloud(&mut self) {
        let scale = self.window.scale_factor().max(0.25);
        self.reader.show(&self.elements, self.feedback["focus"].as_str().unwrap_or_default(), scale, self.focused);
        for event in self.reader.asked() {
            self.screen.used(std::time::Instant::now(), false);
            self.route(event);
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
    /// Relative mouse motion from the device, used while the pointer is held.
    pub fn motion(&mut self, dx: f64, dy: f64) {
        if self.cursor.locked && self.in_game() {
            self.screen.used(std::time::Instant::now(), false);
            if let Some(d) = self.cursor.drag_by(dx, dy) {
                self.route(d.mods.pointer(json!({"type":"pointermove","device":"mouse","id":d.id,
                    "button":d.button,"x":d.at[0],"y":d.at[1]})));
            } else if self.input.controls.look {
                self.input.look(dx, dy, Motion::Captured, true);
            }
        }
    }
    /// Whether an interactive part of the game's interface is at this point.
    fn on_control(&self, x: f64, y: f64) -> bool {
        let inside = |b: [f32; 4]| {
            let [left, top, width, height] = b.map(f64::from);
            x >= left && y >= top && x < left + width && y < top + height
        };
        self.elements.iter().any(|n| n.interactive && !n.disabled && !n.outside && inside(n.bounds))
    }
    /// `kind` is a page pointer event name. Positions are in logical pixels.
    pub fn pointer(&mut self, kind: &str, x: f64, y: f64, button: i64, device: &str, id: i64, mods: Mods) {
        self.screen.used(std::time::Instant::now(), false);
        let held = self.input.modifiers(mods.flags());
        if self.listening() && kind == "pointerdown" && device == "mouse" && held.count() > 0 {
            self.capture_key(&format!("Mouse{button}"), true, mods);
            return;
        }
        if device == "mouse" {
            self.cursor.observe(kind, button, id, [x, y], mods);
            if kind == "pointerup" {
                if let Some(d) = self.cursor.end_drag(button) {
                    self.last_pointer = Some([x, y]);
                    self.route(mods.pointer(json!({"type":"pointerup","device":"mouse","id":d.id,
                        "button":d.button,"x":d.at[0],"y":d.at[1]})));
                    return;
                }
            }
        }
        if device == "mouse" && self.cursor.locked {
            // Never route the frozen screen position into the UI under it.
            if matches!(kind, "pointerdown" | "pointerup") && self.in_game() {
                if kind == "pointerdown" {
                    let phase = self.last_tick_time_ms.map(|t0| ((self.now() - t0) / (1000. / 60.)).clamp(0., 0.999));
                    self.input.set_subtick(phase);
                }
                self.input.button_with(button, None, kind == "pointerdown", held);
                self.input.set_subtick(None);
                self.trace();
            }
            return;
        }
        if device == "touch" {
            match kind {
                "pointerdown" => {
                    let control = self.on_control(x, y);
                    self.input.fingers.land(id, [x, y], control);
                }
                "pointermove" => {
                    let playing = self.in_game();
                    self.input.slide(id, [x, y], playing, self.cursor.locked);
                }
                _ => self.input.fingers.lift(id),
            }
        } else {
            if kind == "pointermove" {
                if let (Some([px, py]), true) = (self.last_pointer, self.in_game() && self.input.controls.look) {
                    self.input.look(x - px, y - py, Motion::Pointer, self.cursor.locked);
                }
            }
            self.last_pointer = (!matches!(kind, "pointerup" | "pointercancel") || device == "mouse").then_some([x, y]);
        }
        if kind == "pointercancel" {
            self.reset_input();
        }
        let mut event = mods.pointer(json!({"type":kind,"x":x,"y":y,"button":button,"device":device,"id":id}));
        if kind == "pointerdown" {
            event["modifiers"] = json!(held.bits());
            let now = self.now();
            event["clicks"] = json!(self.press.next(now, x, y, button));
        }
        self.route(event);
    }
    pub fn wheel(&mut self, x: f64, y: f64, delta: f64, mods: Mods) {
        self.route(mods.pointer(json!({"type":"wheel","x":x,"y":y,"delta":delta})));
    }
    pub fn focus(&mut self, focused: bool) {
        if focused {
            self.focused = true;
            return;
        }
        self.composing = false;
        if self.phase == "playing" && self.cursor.pause_on_blur() {
            self.change("paused");
        }
        self.cursor.release();
        self.input.hub.stop();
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
            self.input.hub.stop();
            self.binding_state.remove("listening");
            self.reset_input();
            if self.phase == "playing" || self.phase == "replay" {
                self.change("paused");
            }
            self.mixer.suspend();
            self.output.suspend();
            self.closing.hidden();
        }
    }
    /// The player wants to close the window. Without `ask` the game is not asked.
    pub fn close_requested(&mut self, ask: bool) {
        let answers = self.ready && !self.hidden && self.phase != "loading" && !self.runtime.reopening();
        self.closing.request(std::time::Instant::now(), ask && answers);
    }
    pub fn closes(&self) -> bool {
        self.closing.due(std::time::Instant::now())
    }
    /// The game ends in order. What was asked for before still happens as far as it reaches the disk.
    pub fn finish(&mut self) {
        self.cursor.release();
        self.input.hub.stop();
        let returned = self.turn_back();
        let ops = std::mem::take(&mut self.ops);
        let kept = ops.iter().rposition(Op::stored).map_or(0, |last| last + 1);
        if kept > 0 {
            closing::write(|| {
                for op in ops.into_iter().take(kept) {
                    // Another level waits for the renderer that is on its way. A save after it would hold this one.
                    if self.runtime.reopening() && !op.stored() {
                        break;
                    }
                    self.run(op);
                }
            });
        }
        closing::write(|| {
            self.keep_progress(true);
            drop(self.saving.saves());
        });
        if self.phase != "failure" {
            self.saving.saves().closed(self.played, returned);
            if let Some(journal) = &mut self.journal {
                journal.end(&self.saving, None);
            }
        }
        closing::write(|| self.saving.settle());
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
        let mut in_use = false;
        for gone in self.pads.iter().map(|p| p.index).filter(|i| !list.iter().any(|p| p.index == *i)).collect::<Vec<_>>() {
            self.device(json!({"kind":"disconnect","source":"pad","owner":"platform","index":gone}));
            in_use |= self.input.hub.drop_pad(gone, &mut self.input.queue);
        }
        // Its battery may be empty, and the game would go on without its player.
        if in_use && self.phase == "playing" {
            self.change("paused");
        }
        // Without the focus a controller plays another game.
        if self.focused && list.iter().any(held) {
            self.screen.used(std::time::Instant::now(), true);
        }
        self.pads = list;
    }
    /// Whether the player looks at the game, so that the display has to stay on.
    pub fn watched(&self) -> bool {
        self.focused && !self.hidden && self.screen.watched(std::time::Instant::now(), &self.phase)
    }
    /// Whether to tell the system again that somebody is there.
    pub fn touches(&mut self) -> bool {
        self.watched() && self.screen.due(std::time::Instant::now())
    }
    /// The player started the game again while it runs, and its window comes to the front.
    pub fn shown(&mut self) {
        self.device(json!({"kind":"front","owner":"platform"}));
    }
    /// The computer goes to sleep or has slept. The player comes back to a paused game.
    pub fn slept(&mut self) {
        // The time away is not a slow frame.
        self.previous = 0.;
        self.input.hub.stop();
        self.reset_input();
        self.device(json!({"kind":"sleep","owner":"platform"}));
        if self.phase == "playing" || self.phase == "replay" {
            self.change("paused");
        }
    }

    /// Apply a live swap from a replacement build folder on disk (native
    /// `content/` or web export `app-<build>/`), preserving the running tick
    /// and rolling back atomically if any step fails.
    pub fn live_swap(&mut self, folder: &std::path::Path, options: LiveSwapOptions) -> Res<Value> {
        let located = crate::bundle::locate(Some(folder))?;
        let target = Bundle::open(&located)?;
        self.leave();
        let receipt = self.runtime.live_swap(target, options)?;
        self.sync_after_swap(&receipt);
        Ok(receipt)
    }

    /// Roll back the most recent desktop live swap to its prior build.
    pub fn rollback_live_swap(&mut self) -> Res<Value> {
        self.leave();
        let receipt = self.runtime.rollback_live_swap()?;
        self.sync_after_swap(&receipt);
        Ok(receipt)
    }

    /// Apply the desktop live swap again that was rolled back last.
    pub fn redo_live_swap(&mut self) -> Res<Value> {
        self.leave();
        let receipt = self.runtime.redo_live_swap()?;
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

    fn feedback_received(&mut self, packet: Option<Value>, elements: Elements, list: &[Value]) {
        let Some(packet) = packet.filter(|p| p.is_object()) else {
            return;
        };
        let prior = self.feedback["focus"].clone();
        if truthy(&packet["modal"]) && !truthy(&self.feedback["modal"]) {
            self.input.hub.stop();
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
        self.elements = elements;
        let target = packet["focus"].as_str().and_then(|id| self.elements.iter().find(|n| n.id == id));
        let editor = match target {
            Some(target) if truthy(&packet["editing"]) => target.id.to_string(),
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
                let Some(button) = event["button"].as_i64() else { continue };
                if !down || (self.in_game() && !truthy(&packet["editing"]) && !consumed(i)) {
                    let pointer = (event["device"] != "mouse").then(|| event["id"].to_string());
                    let held = Modifiers::from_bits(event["modifiers"].as_u64().unwrap_or_default() as u16);
                    self.input.button_with(button, pointer.as_deref(), down, held);
                    self.trace();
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
            if matches!(event, Event::State { heard: false, .. }) {
                hear(&mut self.mixer, &event);
            }
            match event {
                Event::State { hud, events, all, .. } => {
                    self.hud = hud;
                    if all {
                        self.camera_arm = None;
                    }
                    let tick = self.hud["tick"].as_u64().unwrap_or(0) as u32;
                    let live = self.phase == "playing" && self.focused && !self.hidden && !truthy(&self.feedback["modal"]);
                    self.input.rumble(&events, tick, live, all);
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
                Event::Statistics { gpu, report, whole, level, tick } => {
                    let frame = report["frame"].as_u64().unwrap_or(0) as u32;
                    if self.phase == "playing" || self.phase == "replay" {
                        self.cadence.feedback(frame, &gpu);
                        let spatial = report["mode"] != "planar";
                        let timestamps = report["device"]["timestampsAvailable"] != false;
                        if self.resolution.update(frame, Memory::read(&report), &gpu, spatial, timestamps, self.cadence.selected).is_some() {
                            follow(&mut self.view.size, &self.resolution);
                        }
                    }
                    if whole || !self.telemetry["frame"].is_u64() {
                        self.telemetry = self.describe_graphics(&report, level, gpu, tick);
                    } else {
                        // `inspect` asks for the rest when somebody wants to know.
                        for (key, value) in [("level", json!(level)), ("gpu", json!(gpu)), ("tick", json!(tick)), ("frame", json!(frame))] {
                            self.telemetry[key] = value;
                        }
                        for key in ["output", "memoryPools", "notices"] {
                            self.telemetry[key] = report[key].clone();
                        }
                    }
                    self.notices.follow(&report).iter().for_each(|line| render::journal::say(line));
                }
            }
        }
        for (caption, ms) in std::mem::take(&mut self.mixer.captions) {
            self.caption = caption;
            self.caption_until = self.now() + if ms > 0. { ms } else { 2000. };
        }
    }
    /// Whether ticks go by. The game stands still while a save opens.
    fn runs(&self) -> bool {
        self.opening.is_none() && (self.phase == "playing" || self.phase == "replay")
    }
    /// The time of the next frame on the clock given to [`Self::frame`].
    pub fn wake(&self) -> f64 {
        let active = self.runs();
        if !self.ops.is_empty() || self.closing.waiting() || (!active && !self.events.is_empty()) {
            return 0.;
        }
        if self.ready { self.cadence.wake(active) } else { f64::INFINITY }
    }
    /// One display callback. Draws when the pacing policy says a frame is due.
    pub fn frame(&mut self, time: f64) -> Res<bool> {
        if self.display.update() {
            // Positions from before the change would turn the view.
            self.last_pointer = None;
            self.input.fingers = Default::default();
            self.cut = true;
            self.resized();
            self.cursor_sync();
        }
        let scan = time - self.last_display;
        self.last_display = time;
        // The redraw loop sleeps between frames on Windows, so its passes
        // say nothing about the display.
        #[cfg(windows)]
        match self.display.refresh_rate() {
            Some(hz) => self.cadence.display_rate(hz),
            None => self.cadence.callback(scan),
        }
        #[cfg(not(windows))]
        self.cadence.callback(scan);
        self.output.pump();
        // Another level or a saved game needs the renderer that is on its way.
        if !self.runtime.reopening() {
            if !self.ops.is_empty() {
                self.runtime.game.settle();
            }
            self.opened(Duration::ZERO);
            for op in std::mem::take(&mut self.ops) {
                self.run(op);
            }
        }
        self.saved();
        self.read_aloud();
        if self.ready && self.hidden {
            let before = self.runtime.game.begun();
            let compact = self.runtime.compact;
            if let Err(reason) = self.runtime.load_unseen() {
                self.recover(reason, before)?;
            }
            self.settle_choice(compact);
        }
        if !self.ready || self.hidden {
            return Ok(false);
        }
        let active = self.runs();
        if !self.cadence.due(time, active, !self.events.is_empty()) {
            return Ok(false);
        }
        let ms = if self.previous != 0. { time - self.previous } else { 0. };
        if self.previous != 0. && active {
            sample(&mut self.intervals, ms, 180);
        }
        self.previous = time;
        self.input.hub.advance_rumble(ms);
        let playing = active && self.phase == "playing";
        let Sample { values, pulse } = self.poll_devices();
        let ui = std::mem::take(&mut self.events);
        self.last_input = values.clone();
        self.sequence += 1;
        // Do not advertise a menu to scripts or accept its input until an
        // actual menu frame has been presented, even if a surface skips one.
        let shaders = self.runtime.compiling();
        let loading = self.runtime.startup.as_ref().filter(|s| s.waiting());
        let phase = if self.phase == "loading" && loading.is_none() { "menu".to_owned() } else { self.phase.clone() };
        let sent = Sent { phase, events: ui, pulse, values, ms, closing: self.closing.requested() };
        let mut input = self.controls.as_object().cloned().unwrap_or_default();
        input.extend(self.binding_state.clone());
        let menu = self.phase == "menu" || self.phase == "loading";
        let recovery = self.recovery.as_ref().filter(|_| self.phase == "menu");
        let continues = recovery.filter(|r| r.continues);
        let others = lock(&self.other_saves).clone();
        // Another version's save may fit. Only opening it shows that.
        let older = others.iter().find(|row| !self.slot_available && row["slot"] == "local" && row["refused"] == false).map(|row| row["tick"].clone());
        let opening = self.opening.as_ref().map(|Waiting { opening, load, .. }| {
            let [tick, ticks] = opening.progress();
            json!({"kind":load.mode,"slot":load.slot,"tick":tick,"ticks":ticks})
        });
        let mut model = json!({"phase":sent.phase,"input":if playing{Value::Null}else{Value::Object(input)},"title":self.game["name"],"description":self.game["description"],
            "cameras":self.cameras,"view":self.camera,"cursor":self.cursor.read(),"controller":self.input.hub.controller(),
            "display":{"profile":self.runtime.tier,"quality":self.runtime.quality.name(),"resolution":self.resolution.mode(),"scale":self.view.size.scale,"relief":self.resolution.relief(),"frameLimit":self.cadence.mode(),"targetHz":self.cadence.selected,
                "output":{"requested":self.runtime.output,"mode":self.telemetry["output"]["mode"].as_str().unwrap_or("sdr")}},
            "settings":self.prefs,"caption":if self.now()<self.caption_until{self.caption.clone()}else{json!("")},"hasSave":self.slot_available||continues.is_some()||older.is_some(),"lastSaved":continues.map_or_else(||older.unwrap_or_else(||self.last_saved.clone()),|r|json!(r.tick())),
            "recovery":recovery.map(|r|json!({"tick":r.tick(),"continues":r.continues})),"otherSaves":others,"persistence":self.persistence,"opening":opening,"progress":self.progress.progress.status,"touch":false,"quit":self.closing.model()});
        if let (Some(display), Value::Object(fields)) = (model["display"].as_object_mut(), self.display.model()) {
            display.extend(fields);
        }
        if !self.runtime.planar {
            self.video.describe(&mut model["display"], self.view.size);
            model["display"]["vsync"] = json!(self.runtime.vsync_mode());
            model["display"]["vsyncModes"] = json!(self.runtime.vsync_modes());
        }
        if let Some(startup) = loading {
            model["loading"] = startup.progress();
            if let Some(shaders) = shaders {
                model["loading"]["shaders"] = shaders;
            }
        }
        let compiled = self.video.compiled(self.resolution.shading().as_ref());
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
            look_preview: (playing && self.cursor.locked).then(|| self.input.controls.look_preview).flatten(),
            camera: if menu { self.menu_camera.clone() } else { self.camera.clone() },
            reduced_motion: self.settings.get("reducedMotion").is_some_and(truthy),
            shading: compiled.shading,
            cluster_error_scale: compiled.cluster_error_scale,
            shadow_cache_mib: self.video.shadow_cache(),
            target_ms: 1000. / if active { self.cadence.selected } else { 30. },
        };
        let size = Size { ..self.view.size };
        let before = self.runtime.game.begun();
        let compact = self.runtime.compact;
        let mixer = &mut self.mixer;
        let out = match self.runtime.frame(size, args, &mut |event| hear(mixer, event)) {
            Ok(out) => out,
            Err(reason) => {
                self.recover(reason, before)?;
                return Ok(false);
            }
        };
        self.settle_choice(compact);
        self.show_title();
        // Simulation can advance even when the surface skips presentation.
        // In that case self.tick still describes an older displayed frame.
        // The tick has used its input either way.
        if playing && self.runtime.game.begun() > before {
            let signature = Value::Object(sent.values.clone()).to_string();
            if sent.pulse.is_some() || signature != self.sent_controls {
                let shown = out.as_ref().map(|o| o.frame);
                sample(&mut self.action_trace, json!({"tick":before+1,"frame":shown,"levels":sent.values,"pulse":sent.pulse}), 64);
                self.sent_controls = if sent.pulse.is_some() { String::new() } else { signature };
            }
            self.input.commit();
            self.note_played(false);
        }
        self.cut = false;
        self.drain();
        self.keep_progress(false);
        let Some(out) = out else {
            return Ok(false);
        };
        self.presented_frame(out, sent, time);
        Ok(true)
    }
    /// Reconnect after a lost device. `before` is the tick the step began at.
    fn recover(&mut self, reason: String, before: u32) -> Res<()> {
        let tick = self.tick;
        sample(&mut self.recoveries, json!({"event":"lost","tick":tick,"frame":self.sequence}), 8);
        self.cursor.release();
        // The lost frame's tick may have committed and delivered its records.
        if self.runtime.game.begun() > before {
            self.input.menu.clear();
        }
        self.reset_input();
        let compact = self.runtime.compact;
        self.runtime.recover(reason)?;
        // Another backend can come with another graphics card.
        if self.runtime.compact != compact {
            self.suit_tier(compact);
            self.measure();
        }
        sample(&mut self.recoveries, json!({"event":"recovered","tick":tick,"frame":self.sequence}), 8);
        self.reset_presentation(Some(0));
        self.cut = true;
        self.previous = 0.;
        Ok(())
    }
    fn presented_frame(&mut self, out: FrameOut, sent: Sent, time: f64) {
        let FrameOut { tick, frame, alpha, interface, elements, camera_arm, views, .. } = out;
        self.camera_arm = camera_arm;
        let arrival = self.now();
        self.tick = tick;
        if sent.phase == self.phase && self.runs() {
            self.resolution.present(frame, sent.ms, self.cadence.refresh);
        }
        let waiting = interface.as_ref().is_some_and(|i| truthy(&i["autofocusPending"]));
        if self.phase == "loading" && sent.phase == "menu" {
            self.phase = "menu".into();
        }
        if sent.phase == self.phase {
            let answered = sent.closing && interface.is_some();
            self.feedback_received(interface, elements, &sent.events);
            if answered {
                self.closing.seen();
            }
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
        if sent.phase == "playing" {
            self.last_tick_time_ms = Some(time - alpha * (1000. / 60.));
        } else {
            self.last_tick_time_ms = None;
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
        self.input.hub.stop();
        self.ready = false;
        self.opening = None;
        self.phase = "failure".into();
        let _ = crate::storage::last_error(&self.data, reason, &self.build);
        // A failed launch has nothing to recover, and may follow a run that has.
        if self.presented.is_empty() {
            return;
        }
        let s = self.runtime.checkpoint(false);
        // Nothing was played, and an earlier error may have left something.
        if s.tick == 0 {
            return;
        }
        let data = json!({"id":"recovery","tick":s.tick,"record":s.record,"hud":s.hud,"interface":s.interface,"camera":self.camera,"nextId":self.next_id});
        let mut saves = self.saving.saves();
        let kept = saves.keep_recovery(&data, self.resumed);
        // The state that the journal has of this run spares most of the replay.
        let state = kept.as_ref().ok().and_then(|status| saves.state_file("recovery", status));
        drop(saves);
        if let Some(journal) = self.journal.as_mut().filter(|_| kept.is_ok_and(|s| s["mode"] == "persistent")) {
            journal.end(&self.saving, state);
        }
    }
    /// Keep what was played on disk, in case the program ends without a word.
    fn note_played(&mut self, now: bool) {
        if let Some(journal) = &mut self.journal {
            journal.keep(&self.saving, &self.runtime.game, self.next_id, self.camera.as_ref(), self.resumed, now);
        }
    }
    /// The game's name, and what holds up a launch that takes too long.
    pub fn show_title(&mut self) {
        let name = self.game["name"].as_str().unwrap_or("PsychoEngine");
        let title = self.runtime.delay().map_or_else(|| name.to_string(), |delay| format!("{name} — {delay}"));
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
    }
    /// The renderer's figures for measurement scripts: what geometry drew, CPU
    /// times, and the pass timings since the last [`Event::Statistics`].
    fn describe_graphics(&self, report: &Value, level: impl serde::Serialize, gpu: impl serde::Serialize, tick: u32) -> Value {
        json!({"level":level,"renderer":if report["mode"]=="planar"{"planar"}else{"spatial"},"interface":report["interface"],
            "geometry":report["geometry"],"cpu":match &self.runtime.view{Some(crate::runtime::View::Spatial(r))=>json!(r.cpu()),_=>Value::Null},
            "internal":report["internal"],"upscaling":report["shading"]["upscaling"],"shading":report["shading"],"jitter":report["jitter"],"profile":report["profile"],"memory":report["memoryEstimate"],"memoryPools":report["memoryPools"],"tier":report["tier"],"device":report["device"],"frame":report["frame"].as_u64().unwrap_or(0),"tick":tick,
            "lampShadows":lamp_shadows(&report["localShadows"]),
            "closeUps":{"subsurface":report["shading"]["subsurface"],"strands":report["shading"]["strands"]},"virtualTexture":report["virtualTexture"],
            "meshTracing":report["shading"]["meshTracing"],"visBuffer":report["shading"]["visBuffer"],"lighting":{"probes":report["lighting"]["probes"],"probesAwake":report["lighting"]["probesAwake"],"raysScheduled":report["lighting"]["raysScheduled"],"reflections":{"raysScheduled":report["lighting"]["reflections"]["raysScheduled"]}},"gpu":gpu,"output":report["output"],"notices":report["notices"]})
    }
    pub fn inspect(&mut self) -> Value {
        // A script saves and looks at once.
        drop(self.saving.saves());
        self.saved();
        // Whoever asks wants the picture on screen, not that of up to 31 frames ago.
        if self.telemetry["frame"].is_u64() && let Some(report) = self.runtime.graphics() {
            let tick = self.runtime.game.tick();
            self.telemetry = self.describe_graphics(&report, &self.telemetry["level"], &self.telemetry["gpu"], tick);
        }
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
        let mut pads = self.input.hub.inspect();
        pads["rumble"] = json!({"capability":self.rumble.to_json()});
        if let (Some(rumble), Value::Object(fields)) = (pads["rumble"].as_object_mut(), self.input.hub.inspect_rumble()) {
            rumble.extend(fields);
        }
        input.extend(json!({"cursor":self.cursor.read(),"fingers":self.input.fingers.inspect(),"padConnected":self.input.hub.connected(),"pads":pads,"haptics":self.input.haptics.inspect(),"trace":self.action_trace,"devices":self.device_trace,
            "levels":self.last_input,"dropped":self.input.queue.dropped,"active":self.phase=="playing"}).as_object().cloned().unwrap_or_default());
        let output = self.output.state.clone();
        let mut report = json!({"game":self.game["id"],"build":self.build,"phase":if self.started{self.phase.as_str()}else{"loading"},"tick":self.tick,"hud":self.hud,
            "display":self.display.inspect(&self.window),"errors":self.errors,"failure":null,"persistence":self.persistence,"progress":self.progress.progress.status,
            "metrics":{"occludedFrames":self.runtime.occluded_frames(),"resolution":self.resolution.report(),"cadence":self.cadence.report(),"graphics":self.telemetry,"recoveries":self.recoveries,"levels":self.level_metrics.iter().cloned().chain(self.runtime.cell_report()).collect::<Vec<_>>(),
                "frameMs":{"p50":pct(0.5),"p95":pct(0.95),"count":frames.len()},"frames":self.sequence,"presented":self.presented.back(),"frameTime":self.runtime.times.report()},
            "camera":camera,"cameraArm":if menu{Value::Null}else{json!(self.camera_arm)},
            "ui":{"backend":"wgpu","focus":self.feedback["focus"],"stack":self.feedback["stack"],"digest":self.feedback["digest"],"semantics":*self.elements},
            "audio":self.mixer.inspect(&output),"input":input,"liveSwap":self.last_swap,"digest":self.runtime.game.digest()});
        if !self.runtime.planar {
            self.video.describe(&mut report["display"], self.view.size);
            report["display"]["quality"] = json!(self.runtime.quality.name());
            report["display"]["profile"] = json!(self.runtime.tier);
            report["display"]["vsync"] = json!(self.runtime.vsync_mode());
            report["display"]["vsyncModes"] = json!(self.runtime.vsync_modes());
            report["display"]["resolution"] = self.resolution.mode();
            report["display"]["scale"] = json!(self.view.size.scale);
        }
        if let Some(startup) = &self.runtime.startup {
            report["startup"] = startup.report();
        }
        report["display"]["keptOn"] = json!({"now":self.watched(),"times":self.screen.count});
        // Everything before the material wait, whose clock starts at the first frame.
        report["startup"]["launch"] = self.runtime.launch();
        report
    }
}
/// Whether somebody holds a button or moves a stick further than a worn one rests.
fn held(pad: &Pad) -> bool {
    pad.buttons.iter().any(|level| *level > 0.5) || pad.axes.iter().any(|level| level.abs() > 0.3)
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

    #[test]
    fn pointer_modifiers_keep_command_and_control_distinct() {
        let command = Mods { shift: true, control: false, alt: true, meta: true };
        assert_eq!(command.pointer(json!({})),
            json!({"shift":true,"control":true,"ctrl":false,"alt":true,"meta":true}));
        let control = Mods { control: true, ..Mods::default() };
        assert_eq!(control.pointer(json!({})),
            json!({"shift":false,"control":true,"ctrl":true,"alt":false,"meta":false}));
        assert_ne!(command.flags(), control.flags());
    }

    #[test]
    fn a_save_meant_for_a_run_that_never_came_is_not_written() {
        let load = |slot: &str| Op::Restore(Load { asked: slot.into(), slot: slot.into(), mode: "load", item: Value::Null, external: false, recovery: None });
        let save = |slot: &str| Op::Save(slot.into());
        let key = || Op::Rebind { reset: true, remap: None, reference: None, key: None, loading: false };
        let mut ops = vec![save("camp"), load("local"), save("local"), key(), Op::Seek(4), load("last"), save("last")];
        let loads: Vec<_> = without_loads(&mut ops).into_iter().map(|load| load.slot).collect();
        assert_eq!(loads, ["local", "last"]);
        assert!(matches!(&ops[..], [Op::Save(slot), Op::Rebind { .. }] if slot == "camp"));
    }

    #[test]
    fn quality_comes_from_the_flag_then_the_player_then_the_card() {
        let data = std::env::temp_dir().join(format!("pe-desktop-quality-{}", std::process::id()));
        let store = Store::new(&data);
        let options = |profile: Option<&str>, scripted| Options {
            data: None,
            audio: audio::Mode::Null,
            profile: profile.map(Into::into),
            graphics_memory: None,
            output: None,
            window_mode: None,
            sized: false,
            scripted,
            icon: Default::default(),
        };
        let pick = |profile, scripted| options(profile, scripted).quality(&store).tier;
        assert_eq!(pick(None, false).as_deref(), Some("auto"));
        // Captures must not depend on the card, unless asked to.
        assert_eq!(pick(None, true), None);
        assert_eq!(pick(Some("auto"), true).as_deref(), Some("auto"));
        store.set(QUALITY, "high").unwrap();
        assert_eq!(pick(None, false).as_deref(), Some("high"));
        assert_eq!(pick(Some("compact"), false).as_deref(), Some("compact"));
        assert_eq!(pick(Some("auto"), false).as_deref(), Some("auto"));
        store.set(QUALITY, "nonsense").unwrap();
        assert_eq!(pick(None, false).as_deref(), Some("auto"));
        std::fs::remove_dir_all(&data).unwrap();
    }
}
