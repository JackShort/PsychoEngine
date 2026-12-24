//! The native desktop player: a window, an event loop and device adapters
//! around the same sealed build, simulation and renderer the browser runs.
// Opening a game on Windows must not open a console. See console.rs.
#![windows_subsystem = "windows"]
mod audio;
mod awake;
mod backdrop;
mod bundle;
mod clipboard;
mod closing;
mod console;
mod crash;
mod display;
mod frame_time;
// The icon grid is for the macOS Dock.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod icon;
mod input;
mod levels;
mod pacing;
mod platform;
mod preview_worker;
mod relief;
mod route;
mod runtime;
mod storage;
mod system;
mod video;
mod window_mode;
use bundle::{Bundle, Res};
use input::{Pad, RumbleBatch};
use platform::{Mods, Options, Platform};
use runtime::PROFILES;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Instant,
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

const USAGE: &str = "Usage: psychoengine-player [content] [options]

  content              A native export's content folder, or a web export.
                       Defaults to the content beside this executable.
  --data DIR           Keep saves and preferences in DIR.
  --profile NAME       auto, mobile, compact, standard, high or ultra. auto
                       (default) suits the graphics card. A --script run
                       defaults to the project's tier, or standard.
  --graphics-memory N  Size the memory pools as if the card had N MiB.
  --output MODE        auto (default), sdr or hdr. auto presents HDR where
                       the display has it. A --script run defaults to sdr.
  --size WxH           Window size in logical pixels. Default 1280x720.
  --window-mode MODE   windowed, borderless or fullscreen. Restores the last
                       settled selection when omitted. F11 or Alt+Enter toggles.
  --audio MODE         device (default) or null.
  --audio-dump FILE    No device. Write the mix as a WAV when the player exits.
  --script FILE        Play scripted input, captures and inspections, then exit.
  --route FILE         No window. Play a recorded route and write --report.
  --report FILE        Where --route writes its JSON report.
  --crash-test KIND    Fail on purpose once the game runs, to see the report:
                       panic, fault, overflow or device.
  --preview-worker DIR No window. Run a warm headless preview worker in DIR.
  --version            Print the engine version.";

struct Cli {
    content: Option<PathBuf>,
    data: Option<PathBuf>,
    profile: Option<String>,
    graphics_memory: Option<u32>,
    output: Option<String>,
    window_mode: Option<String>,
    size: (f64, f64),
    audio: audio::Mode,
    script: Option<PathBuf>,
    route: Option<PathBuf>,
    report: Option<PathBuf>,
    crash_test: Option<crash::Trial>,
    preview_worker: Option<PathBuf>,
}
fn arguments() -> Res<Option<Cli>> {
    let mut cli = Cli { content: None, data: None, profile: None, graphics_memory: None, output: None, window_mode: None, size: (1280., 720.), audio: audio::Mode::Device, script: None, route: None, report: None, crash_test: None, preview_worker: None };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => {
                console::say(std::io::stdout(), USAGE);
                return Ok(None);
            }
            "--version" => {
                console::say(std::io::stdout(), env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--data" => cli.data = Some(value()?.into()),
            "--profile" => cli.profile = Some(value()?).filter(|p| p == "auto" || PROFILES.contains(&p.as_str())).ok_or("--profile is auto, mobile, compact, standard, high or ultra")?.into(),
            "--graphics-memory" => cli.graphics_memory = Some(value()?.parse().ok().filter(|v| (64..=1 << 20).contains(v)).ok_or("--graphics-memory is a number of MiB, 64 or more")?),
            "--output" => cli.output = Some(value()?).filter(|m| matches!(m.as_str(), "auto" | "sdr" | "hdr")).ok_or("--output is auto, sdr or hdr")?.into(),
            "--window-mode" => {
                let mode = value()?;
                if !matches!(mode.as_str(), "windowed" | "borderless" | "fullscreen") {
                    return Err("--window-mode is windowed, borderless or fullscreen".into());
                }
                cli.window_mode = Some(mode);
            }
            "--size" => {
                let text = value()?;
                let size = text.split_once('x').and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)));
                cli.size = size.filter(|(w, h)| (64. ..=8192.).contains(w) && (48. ..=8192.).contains(h)).ok_or("--size is WIDTHxHEIGHT")?;
            }
            "--audio" => {
                cli.audio = match value()?.as_str() {
                    "device" => audio::Mode::Device,
                    "null" => audio::Mode::Null,
                    _ => return Err("--audio is device or null".into()),
                }
            }
            "--audio-dump" => cli.audio = audio::Mode::Dump(value()?.into()),
            "--script" => cli.script = Some(value()?.into()),
            "--route" => cli.route = Some(value()?.into()),
            "--report" => cli.report = Some(value()?.into()),
            "--crash-test" => cli.crash_test = Some(crash::Trial::parse(&value()?).ok_or("--crash-test is panic, fault, overflow or device")?),
            "--preview-worker" => cli.preview_worker = Some(value()?.into()),
            other if other.starts_with('-') => return Err(format!("Unknown option {other}\n\n{USAGE}")),
            _ if cli.content.is_none() => cli.content = Some(arg.into()),
            _ => return Err(format!("Unexpected argument {arg}\n\n{USAGE}")),
        }
    }
    Ok(Some(cli))
}

fn open_shell(bundle: Bundle, window: Arc<Window>, options: Options) -> Res<Box<Platform>> {
    if !bundle.has("interface.pui") {
        return Err("This game needs an engine interface to run in the desktop player. Its page shell exists only in the browser.".into());
    }
    let title = window.clone();
    let progress = move |amount: f64, caption: &str| title.set_title(&format!("{caption} · {:.0}%", amount * 100.));
    let mut shell = Platform::open(bundle, window.clone(), options, progress)?;
    shell.show_title();
    Ok(Box::new(shell))
}

fn finish_shell(shell: &mut Platform) {
    shell.finish();
    if let Err(e) = shell.output.finish() {
        render::journal::say(&e.to_string());
    }
}

/// How many frames in a row a view must miss nothing to count as streamed in.
/// Requests come back from the graphics card a few frames late, and streamed
/// cells are asked for on every eighth frame.
const STREAMED_FRAMES: u32 = 16;

/// Scripted input for tests. Each step waits, then acts through the same
/// entry points the window's own events use.
struct Script {
    steps: Vec<Value>,
    next: usize,
    base: PathBuf,
    since: Instant,
    frames: u64,
    /// Frames in a row for which nothing streamed was missing.
    streamed: u32,
    release: Vec<String>,
    modifiers: render::input::Modifiers,
    capture: Option<PathBuf>,
    deadline: Instant,
}
impl Script {
    fn load(path: &Path) -> Res<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let steps = match serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())? {
            Value::Array(steps) => steps,
            _ => return Err("A script is a JSON array of steps".into()),
        };
        let base = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        Ok(Self { steps, next: 0, base, since: Instant::now(), frames: 0, streamed: 0, release: vec![], modifiers: Default::default(), capture: None, deadline: Instant::now() + std::time::Duration::from_secs(180) })
    }
}

struct Live {
    /// Where the icon came from: `game` or `default`.
    icon: &'static str,
    window: Arc<Window>,
    shell: Box<Platform>,
    pads: Option<gilrs::Gilrs>,
    /// Rumble effects still playing, keyed by controller index with end time.
    /// gilrs stops an effect when its handle is dropped.
    effects: Vec<(usize, gilrs::ff::Effect, Instant)>,
    mods: Mods,
    touches: input::Touches<DeviceId>,
    at: [f64; 2],
    held: Vec<i64>,
    dragging_window: bool,
    composing: bool,
    occluded: bool,
    /// When to ask whether the window opened covered, unless an event says so
    /// first. macOS calls every new window covered until events have run.
    ask_covered: Option<Instant>,
}
impl Live {
    fn occlude(&mut self, occluded: bool) {
        self.ask_covered = None;
        if self.occluded != occluded {
            self.occluded = occluded;
            self.shell.runtime.times.restart();
            self.shell.visible(!occluded);
        }
    }
}
struct Host {
    cli: Cli,
    live: Option<Live>,
    script: Option<Script>,
    origin: Instant,
    /// The latest time for the next pass of the redraw loop. Controllers are
    /// read and sound is mixed there, more often than the menu draws.
    pass: Instant,
    failure: Option<String>,
    awake: awake::Awake,
    sleep: system::Sleep,
    /// The game has ended in order. Only the event loop still runs.
    closed: bool,
}

fn button(b: MouseButton) -> i64 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Back => 3,
        MouseButton::Forward => 4,
        MouseButton::Other(n) => n as i64,
    }
}
/// Every connected controller in the browser's standard layout.
fn pads(pads: &mut gilrs::Gilrs) -> Vec<Pad> {
    while pads.next_event().is_some() {}
    pads.gamepads().filter(|(_, g)| g.is_connected()).map(|(id, g)| pad(usize::from(id), &g)).collect()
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
    }
}
/// Play rumble on the real controllers. Both motors run for the duration;
/// a controller without force feedback was already counted as unsupported.
/// Per-pad cancellations (on disconnect or zero-level stop) drop only that
/// controller's active effect, and a new pulse replaces any prior effect on
/// the same controller.
fn rumble(
    pads: &mut gilrs::Gilrs,
    effects: &mut Vec<(usize, gilrs::ff::Effect, Instant)>,
    batch: RumbleBatch,
) {
    use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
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
            scheduling: Replay {
                after: Ticks::from_ms(0),
                play_for: duration,
                with_delay: Ticks::from_ms(0),
            },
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
            Ok(effect) => effects.push((
                pulse.index,
                effect,
                now + std::time::Duration::from_millis(pulse.ms as u64 + 50),
            )),
            Err(e) => render::journal::say(&format!("rumble: {e}")),
        }
    }
}
fn png(path: &Path, image: &render::Image8) -> Res<()> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().and_then(|mut w| w.write_image_data(&image.rgba)).map_err(|e| e.to_string())
}

/// Whether nobody can see any of the window. Winit reports only changes, so a
/// window that opens behind another one needs this. `None` where the system
/// has no answer.
#[cfg(target_os = "macos")]
fn covered(window: &Window) -> Option<bool> {
    use objc2_app_kit::{NSView, NSWindowOcclusionState};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
    // SAFETY: winit's view lives as long as the window, and its handle is only
    // given out on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    Some(!view.window()?.occlusionState().contains(NSWindowOcclusionState::Visible))
}
#[cfg(not(target_os = "macos"))]
fn covered(_: &Window) -> Option<bool> {
    None
}

impl Host {
    fn fail(&mut self, event_loop: &ActiveEventLoop, reason: String) {
        self.awake.set(true);
        if let Some(live) = &mut self.live {
            live.shell.failed(&reason);
        }
        self.finish();
        self.failure = Some(reason);
        event_loop.exit();
    }
    /// Write what the player still waits for and let go of the devices.
    fn finish(&mut self) {
        if let Some(live) = self.live.as_mut().filter(|_| !self.closed) {
            live.effects.clear();
            finish_shell(&mut live.shell);
        }
        self.closed = true;
    }
    /// The player or the game closes the game.
    fn close(&mut self, event_loop: &ActiveEventLoop) {
        // A hidden game may be napping. Save and exit at full speed.
        self.awake.set(true);
        if let Some(live) = &self.live {
            // The end of the program can take a moment. The window should not stay.
            live.window.set_visible(false);
        }
        crash::closing();
        self.finish();
        closing::leave();
        event_loop.exit();
    }
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Res<Live> {
        let folder = bundle::locate(self.cli.content.as_deref())?;
        let bundle = Bundle::open(&folder)?;
        let mut attributes = Window::default_attributes().with_title("Loading").with_inner_size(LogicalSize::new(self.cli.size.0, self.cli.size.1));
        if self.script.is_some() {
            // Automated runs own their input, never the desktop's focus or
            // stacking order. The same ordinary window can be covered or moved.
            attributes = attributes.with_active(false);
        }
        let icon = icon::choose(&bundle);
        attributes = icon.attributes(attributes);
        let window = Arc::new(backdrop::open(event_loop, attributes, self.script.is_some()).map_err(|e| e.to_string())?);
        system::listen(&window);
        icon.show();
        let options = Options {
            data: self.cli.data.clone(),
            audio: self.cli.audio.clone(),
            profile: self.cli.profile.clone(),
            graphics_memory: self.cli.graphics_memory,
            output: self.cli.output.clone(),
            window_mode: self.cli.window_mode.clone(),
            scripted: self.cli.script.is_some(),
            icon: icon.image(),
        };
        let data = storage::data_dir(bundle.manifest["project"].as_str().unwrap_or("game"), self.cli.data.as_deref());
        let build = bundle.build().to_string();
        crash::game(&folder, &data, &bundle.manifest);
        let shell = open_shell(bundle, window.clone(), options).inspect_err(|reason| {
            let _ = storage::last_error(&data, reason, &build);
        })?;
        Ok(Live { icon: icon.source, window, shell, pads: gilrs::Gilrs::new().ok(), effects: vec![], mods: Mods::default(), touches: Default::default(), at: [0.; 2], held: vec![], dragging_window: false, composing: false, occluded: false, ask_covered: self.script.is_none().then(|| Instant::now() + std::time::Duration::from_millis(500)) })
    }
    /// Returns false when the script has finished and the player should exit.
    fn script(&mut self, presented: bool) -> Res<bool> {
        let (Some(script), Some(live)) = (&mut self.script, &mut self.live) else {
            return Ok(true);
        };
        if presented {
            script.frames += 1;
            if script.steps.get(script.next).is_some_and(|step| step["wait"]["streamed"] == true) {
                script.streamed = if live.shell.runtime.streaming() { 0 } else { script.streamed + 1 };
            }
            if let Some(path) = script.capture.take() {
                let view = live.shell.runtime.view.as_mut().ok_or("no renderer")?;
                view.pump();
                match view.take_capture()? {
                    Some(image) => {
                        png(&path, &image)?;
                        // An extended frame clips at white in the PNG. Its
                        // highlights go beside it.
                        if !image.extended.is_empty() {
                            let mut report = render::highlights(&image.extended);
                            report["output"] = view.output_report();
                            let side = path.with_extension("hdr.json");
                            std::fs::write(&side, report.to_string()).map_err(|e| format!("{}: {e}", side.display()))?;
                        }
                    }
                    None => script.capture = Some(path),
                }
            }
        }
        for code in std::mem::take(&mut script.release) {
            if let Some(m) = render::input::Modifiers::code(&code) {
                script.modifiers = script.modifiers.without(m);
            }
            live.shell.key(&code, false, false, Mods::default(), None);
        }
        if script.capture.is_some() {
            return Ok(true);
        }
        if Instant::now() > script.deadline {
            return Err(format!("script step {} timed out: {}", script.next, script.steps.get(script.next).unwrap_or(&Value::Null)));
        }
        while let Some(step) = script.steps.get(script.next).cloned() {
            let wait = &step["wait"];
            let (phase, tick) = (live.shell.phase.clone(), live.shell.tick);
            // An interface node by ID, where it is drawn in logical pixels.
            let node = |live: &mut Live, id: &str| {
                let nodes = live.shell.inspect()["ui"]["semantics"].take();
                let b = &nodes.as_array()?.iter().find(|n| n["id"] == id && n["disabled"] != true)?["bounds"];
                Some((b["x"].as_f64()? + b["width"].as_f64()? / 2., b["y"].as_f64()? + b["height"].as_f64()? / 2.))
            };
            let ready = wait["frames"].as_u64().is_none_or(|n| script.frames >= n)
                && wait["windowMode"].as_str().is_none_or(|wanted| live.shell.display.settled_at(wanted))
                && wait["node"].as_str().is_none_or(|id| node(live, id).is_some())
                && wait["ms"].as_f64().is_none_or(|ms| script.since.elapsed().as_secs_f64() * 1000. >= ms)
                && (wait["streamed"] != true || script.streamed >= STREAMED_FRAMES)
                && wait["phase"].as_str().is_none_or(|p| p == phase)
                && wait["tick"].as_u64().is_none_or(|t| tick as u64 >= t);
            if !ready {
                return Ok(true);
            }
            eprintln!("script {} at tick {tick} in {phase}: {step}", script.next);
            script.next += 1;
            script.since = Instant::now();
            let within = script.steps.get(script.next).and_then(|next| next["within"].as_u64()).unwrap_or(120);
            script.deadline = script.since + std::time::Duration::from_secs(within);
            script.frames = 0;
            script.streamed = 0;
            let file = |v: &Value| v.as_str().map(|name| script.base.join(name));
            // A held physical modifier affects later steps, just as it
            // does in the window. Explicit flags still work for one step.
            if let Some(m) = step["key"].as_str().or(step["tap"].as_str()).and_then(render::input::Modifiers::code) {
                script.modifiers = if step["down"] == false { script.modifiers.without(m) } else { script.modifiers.union(m) };
            }
            let held = |code| render::input::Modifiers::code(code).is_some_and(|m| script.modifiers.contains(m));
            let mods = Mods {
                shift: step["shift"] == true || held("Shift"),
                control: step["control"] == true || held("Control"),
                alt: step["alt"] == true || held("Alt"),
                meta: step["meta"] == true || held("Meta"),
            };
            if let Some(code) = step["key"].as_str() {
                live.shell.key(code, step["down"] != false, step["repeat"] == true, mods, step["typed"].as_str());
            }
            if let Some(code) = step["tap"].as_str() {
                live.shell.key(code, true, false, mods, step["typed"].as_str());
                script.release.push(code.into());
            }
            if let Some(kind) = step["pointer"].as_str() {
                let (x, y) = (step["x"].as_f64().unwrap_or(0.), step["y"].as_f64().unwrap_or(0.));
                live.shell.pointer(kind, x, y, step["button"].as_i64().unwrap_or(0), step["device"].as_str().unwrap_or("mouse"), 1, mods);
            }
            if let Some([x, y]) = step["click"].as_array().map(|a| [a[0].as_f64().unwrap_or(0.), a[1].as_f64().unwrap_or(0.)]) {
                for kind in ["pointermove", "pointerdown", "pointerup"] {
                    live.shell.pointer(kind, x, y, 0, "mouse", 1, mods);
                }
            }
            if let Some(id) = step["press"].as_str() {
                let (x, y) = node(live, id).ok_or_else(|| format!("no interface node {id}"))?;
                for kind in ["pointermove", "pointerdown", "pointerup"] {
                    live.shell.pointer(kind, x, y, 0, "mouse", 1, mods);
                }
            }
            if let Some(delta) = step["wheel"].as_f64() {
                live.shell.wheel(step["x"].as_f64().unwrap_or(0.), step["y"].as_f64().unwrap_or(0.), delta, mods);
            }
            if let Some(motion) = step["motion"].as_array() {
                live.shell.motion(motion[0].as_f64().unwrap_or(0.), motion[1].as_f64().unwrap_or(0.));
            }
            // `pad` is one scripted controller, or null for none. `pads` is a
            // list, each with an optional index, id and rumble motor.
            if step.get("pad").is_some() || step.get("pads").is_some() {
                let scripted = |state: &Value, i: usize| {
                    let list = |key: &str, n: usize| (0..n).map(|k| state[key][k].as_f64().unwrap_or(0.)).collect::<Vec<_>>();
                    Pad {
                        index: state["index"].as_u64().map_or(i, |x| x as usize),
                        id: state["id"].as_str().unwrap_or("script").into(),
                        buttons: list("buttons", 16),
                        axes: list("axes", 4).try_into().unwrap_or([0.; 4]),
                        rumble: state["rumble"] == true,
                    }
                };
                let list: Vec<Pad> = match (step.get("pad"), step["pads"].as_array()) {
                    (_, Some(list)) => list.iter().enumerate().map(|(i, s)| scripted(s, i)).collect(),
                    (Some(state), None) if state.is_object() => vec![scripted(state, 0)],
                    _ => vec![],
                };
                live.pads = None;
                live.effects.clear();
                live.shell.set_pads(list);
            }
            if let Some(focused) = step["focus"].as_bool() {
                if !focused {
                    script.modifiers = Default::default();
                }
                live.shell.focus(focused);
            }
            if let Some(visible) = step["visible"].as_bool() {
                if !visible {
                    script.modifiers = Default::default();
                }
                live.shell.runtime.times.restart();
                live.shell.visible(visible);
            }
            // A platform command as the page would send it, such as a camera.
            if let Some(command) = step.get("command") {
                live.shell.command(command);
            }
            if step["sleep"] == true {
                live.shell.slept();
            }
            // The window's close button.
            if step["close"] == true {
                live.shell.close_requested(true);
            }
            if let Some(path) = file(&step["swap"]) {
                let options = runtime::LiveSwapOptions {
                    pose_mode: step["poseMode"].as_str().unwrap_or("preserve").into(),
                    keep_collider: step["keepCollider"] == true,
                    expected_tick: step["expectedTick"].as_u64().map(|t| t as u32),
                    params: step["params"].as_object().cloned(),
                    preview_params: step["preview"] == true,
                    clear_preview: step["clearPreview"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect(),
                };
                live.shell.live_swap(&path, options)?;
            }
            if step["loseDevice"] == true {
                live.shell.runtime.lose_device();
            }
            if step["loseAudio"] == true {
                live.shell.output.lose_device();
            }
            if step["rollback"] == true {
                live.shell.rollback_live_swap()?;
            }
            if step["redo"] == true {
                live.shell.redo_live_swap()?;
            }
            if let Some(path) = file(&step["import"]) {
                live.shell.import(&path);
            }
            if let Some(path) = file(&step["inspect"]) {
                let mut state = live.shell.inspect();
                state["icon"] = json!(live.icon);
                let report = serde_json::to_vec_pretty(&state).map_err(|e| e.to_string())?;
                std::fs::write(&path, report).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            if let Some(path) = file(&step["record"]) {
                // The inputs so far and the digest they led to, taken between
                // the same two ticks. A headless run of the recording must
                // arrive at this digest.
                let game = &live.shell.runtime.game;
                let report = json!({"tick":game.tick(),"digest":game.digest(),"recording":runtime::parse(&game.save())});
                std::fs::write(&path, report.to_string()).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            if let Some(path) = file(&step["capture"]) {
                live.shell.runtime.view.as_mut().ok_or("no renderer")?.request_capture();
                script.capture = Some(path);
                return Ok(true);
            }
            if step["exit"] == true {
                return Ok(false);
            }
            if step.get("wait").is_none() && step.as_object().is_some_and(|s| s.is_empty()) {
                continue;
            }
        }
        Ok(script.next < script.steps.len())
    }
}
impl ApplicationHandler for Host {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.live.is_some() || self.failure.is_some() {
            return;
        }
        match self.open(event_loop) {
            Ok(live) => self.live = Some(live),
            Err(reason) => self.fail(event_loop, reason),
        }
    }
    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if self.script.is_some() {
            return;
        }
        if let (DeviceEvent::MouseMotion { delta }, Some(live)) = (event, &mut self.live) {
            live.shell.motion(delta.0, delta.1);
        }
    }
    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(live) = self.live.as_mut().filter(|_| !self.closed) else {
            return;
        };
        let scale = live.window.scale_factor();
        let mods = live.mods;
        // A scripted run owns its input. The desktop it happens to run on
        // must not pause it or move its pointer.
        let scripted = self.script.is_some();
        match event {
            WindowEvent::KeyboardInput { .. }
            | WindowEvent::ModifiersChanged(_)
            | WindowEvent::Ime(_)
            | WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::Touch(_)
            | WindowEvent::DroppedFile(_)
            | WindowEvent::Focused(_)
            | WindowEvent::Occluded(_)
                if scripted => {}
            WindowEvent::CloseRequested => {
                live.shell.close_requested(!system::ending());
                // The end of the session waits for nothing after this event.
                if live.shell.closes() {
                    self.close(event_loop);
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                live.mods = Mods { shift: s.shift_key(), control: s.control_key(), alt: s.alt_key(), meta: s.super_key() };
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                if let Some(code) = input::code(event.physical_key) {
                    let down = event.state == ElementState::Pressed;
                    // While an input method composes, its events carry the text.
                    if !(down && live.composing) {
                        live.shell.key(&code, down, event.repeat, mods, event.text.as_deref());
                    }
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Preedit(text, _) => {
                    live.composing = !text.is_empty();
                    live.shell.compose("composition", &text);
                }
                Ime::Commit(text) => {
                    live.composing = false;
                    live.shell.compose("compositionend", &text);
                }
                _ => live.composing = false,
            },
            WindowEvent::CursorMoved { position, .. } => {
                live.at = [position.x / scale, position.y / scale];
                live.shell.pointer("pointermove", live.at[0], live.at[1], live.held.first().copied().unwrap_or(-1), "mouse", 1, mods);
            }
            WindowEvent::MouseInput { state, button: b, .. } => {
                let b = button(b);
                let down = state == ElementState::Pressed;
                // Ask the OS while its original press is current. AppKit
                // can consume the release during the modal drag operation.
                if b == 0 && std::mem::take(&mut live.dragging_window) && !down {
                    return;
                }
                if down && b == 0 && mods.alt && !mods.control && !mods.meta
                    && live.held.is_empty() && live.shell.display.can_drag() && !live.shell.listening()
                    && matches!(live.shell.phase.as_str(), "menu" | "paused" | "result")
                    && live.window.drag_window().is_ok()
                {
                    live.dragging_window = true;
                    return;
                }
                live.held.retain(|h| *h != b);
                if down {
                    live.held.push(b);
                }
                live.shell.pointer(if down { "pointerdown" } else { "pointerup" }, live.at[0], live.at[1], b, "mouse", 1, mods);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // The page's wheel delta is in pixels, down positive.
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y as f64 * 100.,
                    MouseScrollDelta::PixelDelta(p) => -p.y / scale,
                };
                live.shell.wheel(live.at[0], live.at[1], delta, mods);
            }
            WindowEvent::Touch(touch) => {
                let kind = match touch.phase {
                    TouchPhase::Started => "pointerdown",
                    TouchPhase::Moved => "pointermove",
                    TouchPhase::Ended => "pointerup",
                    TouchPhase::Cancelled => "pointercancel",
                };
                let lifted = matches!(touch.phase, TouchPhase::Ended | TouchPhase::Cancelled);
                let contact = live.touches.contact(touch.device_id, touch.id, lifted);
                live.shell.pointer(kind, touch.location.x / scale, touch.location.y / scale, 0, "touch", contact, mods);
            }
            WindowEvent::DroppedFile(path) => live.shell.import(&path),
            WindowEvent::Focused(focused) => {
                if !focused {
                    live.mods = Mods::default();
                }
                live.held.clear();
                live.dragging_window = false;
                live.shell.focus(focused);
                // An exclusive window stays above every other one. Without
                // this, Alt+Tab would reach a program hidden behind the game.
                if cfg!(windows) && !focused && live.shell.display.settled_at("fullscreen") {
                    live.window.set_minimized(true);
                }
            }
            WindowEvent::Occluded(occluded) => live.occlude(occluded),
            // Windows sends no occlusion event. A minimized window has no
            // area there, and a scripted run keeps the size it had.
            WindowEvent::Resized(size) if cfg!(windows) && (size.width == 0 || size.height == 0) => {
                if !scripted {
                    live.occlude(true);
                }
            }
            WindowEvent::Resized(_) if cfg!(windows) && live.occluded => {
                live.occlude(false);
                live.shell.resized();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => live.shell.resized(),
            WindowEvent::RedrawRequested => {
                let begin = Instant::now();
                live.shell.runtime.times.callback(begin);
                if let Some(gilrs) = &mut live.pads {
                    let list = pads(gilrs);
                    live.shell.set_pads(list);
                }
                let time = begin.duration_since(self.origin).as_secs_f64() * 1000.;
                let presented = match live.shell.frame(time) {
                    Ok(presented) => presented,
                    Err(reason) => return self.fail(event_loop, reason),
                };
                if let Some(trial) = self.cli.crash_test.filter(|_| presented && !live.shell.runtime.loading()) {
                    // A game that has a new device loses that one too.
                    trial.run(|| live.shell.runtime.lose_device());
                }
                let batch = live.shell.input.hub.take_rumble();
                if let Some(gilrs) = &mut live.pads {
                    rumble(gilrs, &mut live.effects, batch);
                }
                let from = self.script.is_some().then(Instant::now);
                let next = self.script(presented);
                if let (Some(from), Some(live)) = (from, &mut self.live) {
                    live.shell.runtime.times.script(from, Instant::now());
                }
                match next {
                    Ok(true) => {}
                    Ok(false) => {
                        self.finish();
                        event_loop.exit();
                    }
                    Err(reason) => self.fail(event_loop, reason),
                }
                if let Some(live) = &mut self.live {
                    live.shell.runtime.times.returned(Instant::now());
                }
            }
            _ => {}
        }
    }
    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {
        if let Some(live) = &mut self.live {
            live.shell.runtime.times.woke(Instant::now());
        }
    }
    /// The last event. On macOS it is the only one before Command+Q or a sign-out ends the program.
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.finish();
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.closed {
            return;
        }
        if self.live.as_ref().is_some_and(|live| live.shell.closes()) {
            return self.close(event_loop);
        }
        let slept = self.sleep.noticed();
        if let Some(live) = &mut self.live {
            if slept {
                live.shell.runtime.times.restart();
                live.effects.clear();
                live.shell.slept();
            }
            system::watched(live.shell.watched());
            // Nobody watches a scripted run. It counts, for tests, and leaves the display alone.
            if live.shell.touches() && self.script.is_none() {
                awake::touch();
            }
            if live.ask_covered.take_if(|at| Instant::now() >= *at).is_some() && covered(&live.window) == Some(true) {
                live.occlude(true);
            }
            let loading = live.shell.runtime.loading();
            if live.shell.runtime.opening() || live.occluded && loading {
                // Leave this core to the shader compiler between frames.
                std::thread::sleep(std::time::Duration::from_millis(4));
            } else if live.occluded {
                // Nothing presents while hidden. Do not spin.
                std::thread::sleep(std::time::Duration::from_millis(50));
            } else if cfg!(windows) {
                // Windows delivers a requested redraw at once, where macOS
                // waits for the display. Sleep until a frame is due.
                let due = self.origin + std::time::Duration::from_secs_f64((live.shell.wake() / 1000.).clamp(0., 1e6));
                let wake = due.min(self.pass);
                if wake > Instant::now() {
                    event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
                    live.shell.runtime.times.idle(Instant::now());
                    return;
                }
                event_loop.set_control_flow(ControlFlow::Poll);
                self.pass = Instant::now() + std::time::Duration::from_millis(8);
            }
            self.awake.set(awake::needed(self.script.is_some(), live.occluded, loading));
            live.window.request_redraw();
            live.shell.runtime.times.idle(Instant::now());
        }
    }
}

fn run() -> Res<()> {
    register_plugins();
    let Some(cli) = arguments()? else {
        return Ok(());
    };
    if let Some(dir) = &cli.preview_worker {
        return preview_worker::run(dir);
    }
    if let Some(route) = &cli.route {
        let report = cli.report.as_deref().ok_or("--route needs --report")?;
        if cli.crash_test == Some(crash::Trial::Device) {
            return Err("--crash-test device needs a window, and --route opens none".into());
        }
        return route::play(cli.content.as_deref(), route, report, cli.data.as_deref(), cli.crash_test);
    }
    let script = cli.script.as_deref().map(Script::load).transpose()?;
    let mut builder = EventLoop::builder();
    #[cfg(target_os = "macos")]
    if script.is_some() {
        // Winit otherwise activates the whole application even when the
        // window explicitly requests an inactive launch.
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_activate_ignoring_other_apps(false);
    }
    let event_loop = builder.build().map_err(|e| e.to_string())?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut awake = awake::Awake::default();
    awake.set(true);
    let mut host = Host { cli, live: None, script, origin: Instant::now(), pass: Instant::now(), failure: None, awake, sleep: system::Sleep::new(), closed: false };
    event_loop.run_app(&mut host).map_err(|e| e.to_string())?;
    let failure = host.failure.take();
    // Close the window before main shows the reason and waits for a click.
    drop(host);
    failure.map_or(Ok(()), Err)
}
/// Register all statically compiled first-party plugins (`SimPlugin` and `RenderPlugin`)
/// for the native desktop player target.
fn register_plugins() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_ui::register_all();
}

fn main() -> ExitCode {
    // Launch stages count from here.
    render::timestamp();
    register_plugins();
    let preview_worker = std::env::args_os().any(|a| a == "--preview-worker");
    if !preview_worker {
        console::open();
        crash::open();
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            let said = crash::ended(&reason);
            console::say(std::io::stderr(), &said);
            if !preview_worker {
                console::show(&said);
            }
            ExitCode::FAILURE
        }
    }
}
