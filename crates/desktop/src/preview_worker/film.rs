//! The film worker (`--film-worker <WORK> <BUILD>`): draws path-traced film
//! frames without a window or a browser.
//!
//! One JSON request a line on standard input, one or more JSON lines back.
//! `start` opens a sealed build and attests its whole take. `plane` draws one
//! frame of one pass and leaves its linear pixels in `readback.bin` of the work
//! folder. The film runner in plugins/cinema sends the same requests to the
//! browser worker (tests/runtime/cinema-runtime.mjs) for films that are not
//! traced. Keep the two in step.
use super::{
    ProgressTracker,
    diagnose::wait_on,
    session::{self, Active, PreviewSession},
};
use crate::{bundle::Res, runtime::parse};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// Draws that load the tiles or models of one exposure, at most.
const TILE_ROUNDS: u32 = 256;
/// Ticks between two signs of life while a long take is replayed.
const VERIFIED_EVERY: u32 = 120;

pub fn run(work: &Path, build: &Path) -> Res<()> {
    let (work, build) = (work.to_owned(), build.to_owned());
    // Cooking the scene needs more stack than Windows gives a main thread.
    std::thread::Builder::new()
        .name("film-gpu".into())
        .stack_size(16 << 20)
        .spawn(move || serve(&work, build))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "the film worker stopped".to_string())?
}

fn emit(message: &Value) -> Res<()> {
    let mut out = std::io::stdout().lock();
    // A closed pipe is the only way to hear that the film runner is gone
    // while a frame is under way.
    writeln!(out, "{message}").and_then(|()| out.flush()).map_err(|e| format!("film runner closed: {e}"))
}

fn serve(work: &Path, build: PathBuf) -> Res<()> {
    let (mut film, mut opened) = (None, Value::Null);
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let message: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let answer = match (message["op"].as_str(), &mut film) {
            (Some("close"), _) => break,
            // What to draw, in which size. No reply: `start` brings the take.
            (Some("open"), None) if opened.is_null() => {
                opened = message;
                continue;
            }
            (Some("start"), None) if opened.is_object() => Film::start(&setup(&opened, message), work, &build).map(|(f, report)| {
                film = Some(f);
                report
            }),
            (Some("plane"), Some(film)) => film.plane(&message),
            _ => Err("unknown film operation".into()),
        };
        match answer.and_then(whole) {
            Ok(report) => emit(&json!({"ok": true, "report": report}))?,
            Err(error) => {
                emit(&json!({"ok": false, "error": error, "lost": lost(&error)}))?;
                return Err(error);
            }
        }
    }
    Ok(())
}
/// The settings that `open` brought, with the take that `start` brings.
fn setup(opened: &Value, start: Value) -> Value {
    let mut all = opened.clone();
    if let (Some(all), Value::Object(start)) = (all.as_object_mut(), start) {
        all.extend(start);
    }
    all
}
/// A worker that lost some of its work can't go on, because its scene may miss
/// something. A fresh one draws this frame again.
fn whole(report: Value) -> Res<Value> {
    if render::broken_off::total() == 0 { Ok(report) } else { Err(render::broken_off::WHY.into()) }
}
/// Whether the graphics card gave out, so that a fresh worker can go on.
fn lost(error: &str) -> bool {
    ["device_lost", "Device was lost", render::GAVE_OUT, render::broken_off::WHY].iter().any(|reason| error.contains(reason))
}

/// Tells the film runner about finished steps, at most once a second.
struct Steps {
    done: u64,
    told: Instant,
}
impl Steps {
    fn new() -> Self {
        Self { done: 0, told: Instant::now() }
    }
    fn finished(&mut self) -> Res<()> {
        self.done += 1;
        if self.told.elapsed() < Duration::from_secs(1) {
            return Ok(());
        }
        self.told = Instant::now();
        emit(&json!({"step": self.done}))
    }
}

/// How the operator holds back every film on this machine.
struct Limits {
    reserve_gib: u64,
    delay_ms: u64,
}
impl Limits {
    fn read() -> Res<Self> {
        let number = |name: &str, fallback: u64, most: u64| match std::env::var(name) {
            Ok(text) => text.parse().ok().filter(|&n| n <= most).ok_or(format!("invalid {name}")),
            Err(_) => Ok(fallback),
        };
        Ok(Self { reserve_gib: number("ENGINE_CINEMA_RESERVE_GIB", 1, 1 << 20)?, delay_ms: number("ENGINE_CINEMA_DELAY_MS", 0, 250)? })
    }
    fn require_space(&self, work: &Path, bytes: u64) -> Res<()> {
        let Some(free) = free_space(work) else { return Ok(()) };
        if u128::from(free) < (u128::from(self.reserve_gib) << 30) + u128::from(bytes) {
            return Err(format!(
                "film worker has {free} bytes free, needs {bytes} bytes above {} GiB reserve. Keep the committed frames and use film.resume once space is available",
                self.reserve_gib
            ));
        }
        Ok(())
    }
}
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends in a zero and the call fills `info` when it returns 0.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        info.assume_init()
    };
    Some(info.f_bavail as u64 * info.f_frsize as u64)
}
#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path ends in a zero, and the counts not asked for may be null.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}

struct Film {
    session: PreviewSession,
    work: PathBuf,
    limits: Limits,
    size: [u32; 2],
    tile_rows: u32,
    rays: Value,
    hashes: Vec<String>,
    /// The tick at which the level at hand was entered.
    since: u32,
    /// The stretch of simulated ticks that the next draws go on from.
    run: Option<[u32; 2]>,
    /// The same for plugins that simulate on the graphics card, such as fire
    /// and rough seas. They step by the same ticks, but a draw goes on from the
    /// last one.
    past: Option<[u32; 2]>,
    /// The ticks of each stretch that the film runner has sent.
    paths: HashMap<[u32; 2], Vec<Value>>,
    /// The samples whose models are loaded.
    models: Value,
    /// The samples whose tiles are loaded, and what that took.
    settled: Option<(Value, Value)>,
    /// What the passes of the last traced frame are for, with its report. Each
    /// is in the work folder until another frame is drawn.
    kept: Option<(Value, Value)>,
    steps: Steps,
    cancelled: AtomicBool,
    progress: ProgressTracker,
}
impl Film {
    fn start(message: &Value, work: &Path, build: &Path) -> Res<(Self, Value)> {
        let number = |key: &str| message[key].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or(format!("film setup without {key}"));
        let (width, height, shadows) = (number("width")?, number("height")?, number("shadows")?);
        let limits = Limits::read()?;
        let hashes: Vec<String> = serde_json::from_value(message["tickHashes"].clone()).map_err(|e| e.to_string())?;
        let mut film = Self {
            session: PreviewSession::new(),
            work: work.to_owned(),
            limits,
            size: [width, height],
            tile_rows: number("tileSize")?.clamp(1, 256),
            rays: message["rays"].clone(),
            hashes,
            since: 0,
            run: None,
            past: None,
            paths: HashMap::new(),
            models: Value::Null,
            settled: None,
            kept: None,
            steps: Steps::new(),
            cancelled: AtomicBool::new(false),
            progress: ProgressTracker::new(),
        };
        film.session.load_scene(
            &json!({"dir": build, "build": message["build"], "frames": 1}),
            false,
            width,
            height,
            &film.cancelled,
            &film.progress,
        )?;
        let Self { session, hashes, limits, .. } = &mut film;
        let active = session.active_mut().ok_or("the film's scene did not open")?;
        let pages = active.scenery["pages"].as_array().map_or(0, Vec::len);
        let materials = active.scenery["materials"].as_array().map_or(0, Vec::len);
        let Active { view, game, levels_index, .. } = active;
        let r = view.spatial_mut().ok_or("a film needs a scene with a perspective camera")?;
        r.film_start(shadows)?;
        let report = parse(&r.report());
        if report["internal"] != json!([width, height, width, height]) {
            return Err("requested resolution unavailable".into());
        }
        // Replay every tick, including those outside the shutter.
        let recording = &message["recording"];
        let ticks = recording["ticks"].as_u64().ok_or("recording without ticks")? as u32;
        if hashes.len() != ticks as usize + 1 {
            return Err("the recording and its states differ in length".into());
        }
        game.reset(recording["seed"].as_u64().ok_or("recording without seed")? as u32, recording["seat"].as_u64().unwrap_or(0) as u8)?;
        for command in message["inputText"].as_array().into_iter().flatten() {
            game.command(command.as_str().ok_or("invalid film command")?)?;
        }
        let mut cuts = vec![];
        for tick in 0..=ticks {
            if tick > 0 && game.advance(1)? != tick {
                return Err(format!("unexpected take end at {tick}"));
            }
            let digest = game.digest();
            if hashes[tick as usize] != digest {
                return Err(format!("state mismatch at tick {tick} between the engine and the native player. Build both from the same source"));
            }
            if levels_index.is_some() {
                let status = parse(&game.level_status());
                if cuts.last().is_none_or(|cut: &Value| cut["tick"] != status["entered"]) {
                    let cut = json!({"tick": tick, "level": status["id"]});
                    let expected = &message["levels"][cuts.len()];
                    if status["entered"] != tick || expected["tick"] != cut["tick"] || expected["level"] != cut["level"] {
                        return Err(format!("level mismatch at tick {tick}"));
                    }
                    cuts.push(cut);
                }
            }
            if tick > 0 && (tick % VERIFIED_EVERY == 0 || tick == ticks) {
                emit(&json!({"verifiedTick": tick, "digest": digest}))?;
            }
        }
        if levels_index.is_some() && cuts.len() != message["levels"].as_array().map_or(0, Vec::len) {
            return Err("incomplete replay levels".into());
        }
        if parse(&game.save())["integrity"] != recording["integrity"] {
            return Err("input ledger hash mismatch".into());
        }
        let mut out = json!({
            "device": report["device"], "player": env!("CARGO_PKG_VERSION"),
            "verifiedTicks": hashes.len(), "finalState": game.digest(), "width": width, "height": height,
            "geometryPages": pages, "materials": materials, "actors": active.scenery["actors"], "shadows": shadows, "sky": report["sky"],
            "gpuBytes": parse(&r.report())["memoryEstimate"],
            "reserveGiB": limits.reserve_gib, "sampleDelayMs": limits.delay_ms,
        });
        if levels_index.is_some() {
            out["levels"] = json!(cuts);
        }
        // The replay ended somewhere else than the scene that is loaded.
        active.current_level = active.opening_level.clone();
        Ok((film, out))
    }

    fn active(&mut self) -> &mut Active {
        self.session.active_mut().expect("a started film has a scene")
    }
    /// The renderer, once the film has started.
    fn renderer(&mut self) -> &mut render::Renderer {
        self.active().view.spatial_mut().expect("a film has a spatial renderer")
    }
    /// Wait until the graphics card has done everything so far.
    fn drain(&mut self) -> Res<()> {
        let r = self.renderer();
        wait_on(r, r.film_pixels(0, 1)).map(drop)
    }

    /// Take the game to a sample's tick, and the scene to its level. True when
    /// that was a cut to another level.
    fn seek(&mut self, sample: &Value) -> Res<bool> {
        let tick = sample["tick"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("film sample without a tick")?;
        let Self { session, hashes, since, cancelled, progress, .. } = self;
        let active = session.active_mut().ok_or("film not started")?;
        if active.game.tick() != tick && active.game.seek(tick)? != tick {
            return Err(format!("take unavailable at tick {tick}"));
        }
        if hashes.get(tick as usize) != Some(&active.game.digest()) {
            return Err(format!("seek mismatch at tick {tick}"));
        }
        if active.levels_index.is_none() {
            return Ok(false);
        }
        let status = parse(&active.game.level_status());
        let entered = sample["levelSince"].as_u64().filter(|&n| n <= u64::from(tick)).ok_or("film sample without a level")? as u32;
        if status["id"] != sample["level"] || status["entered"] != entered {
            return Err(format!("replay level mismatch at tick {tick}"));
        }
        if let Some(cells) = &mut active.cells
            && sample["camera"].is_object()
        {
            let eye: [f32; 3] = serde_json::from_value(sample["camera"]["eye"].clone()).map_err(|_| "missing streamed film camera")?;
            let r = active.view.spatial_mut().ok_or("a streamed film needs a perspective camera")?;
            let missing = cells.finish(&active.store.bundle, r, &active.game, eye, session::CELL_SETTLE_LIMIT, || Ok(()))?;
            if missing > 0 {
                return Err(format!("incomplete streamed film frame: {missing} cells are missing at tick {tick}"));
            }
        }
        if status["id"].as_str() == active.current_level.as_deref() && *since == entered {
            return Ok(false);
        }
        // The same level, entered again, starts afresh too.
        active.current_level = None;
        session::sync_active_level(active, cancelled, progress)?;
        *since = entered;
        Ok(true)
    }

    fn options(&self, sample: &Value, more: Value) -> String {
        let mut options = sample["camera"].as_object().cloned().unwrap_or_default();
        options.extend([("scale".to_string(), json!(1)), ("jitter".into(), json!(false)), ("gi".into(), json!(0)), ("rays".into(), self.rays.clone())]);
        options.extend(more.as_object().cloned().unwrap_or_default());
        Value::Object(options).to_string()
    }
    fn draw(&mut self, sample: &Value, more: Value) -> Res<()> {
        let options = self.options(sample, more);
        let active = self.active();
        let r = active.view.spatial_mut().expect("a film has a spatial renderer");
        if !r.draw(&active.game, &options)? {
            return Err(format!("GPU sample lost at tick {}", sample["tick"]));
        }
        r.pump();
        Ok(())
    }

    /// Cloth, hair, ribbons and droplets depend on where they have been, so
    /// take them from rest to the tick before each sample of `group`. False
    /// when the film runner has not sent the ticks on the way.
    fn simulate(&mut self, group: &[&Value], message: &Value, report: &mut Simulation) -> Res<bool> {
        self.seek(group[0])?;
        (self.run, self.past) = (None, None);
        let active = self.active();
        let r = active.view.spatial_mut().expect("a film has a spatial renderer");
        let simulates = r.film_simulates();
        // A picture for diagnosis shows no plugins.
        let keeps = message["debug"].as_u64().unwrap_or(0) == 0 && r.film_history(&active.game);
        // No tick is sent twice, so keep those that only a later pass needs.
        let mut whole = true;
        let leads = message["leads"].as_array().map_or(&[][..], Vec::as_slice);
        let named = |lead: &Value| serde_json::from_value::<[u32; 2]>(lead["run"].clone()).map_err(|_| "invalid film run".to_string());
        for lead in leads {
            let run = named(lead)?;
            let at = lead["first"].as_u64().and_then(|n| n.checked_sub(run[1].into())).ok_or("invalid film run")? as usize;
            let rows = lead["rows"].as_array().ok_or("invalid film run")?;
            let path = self.paths.entry(run).or_default();
            if path.len() < at {
                whole = false;
                continue;
            }
            if !rows.is_empty() {
                path.truncate(at);
                path.extend(rows.iter().cloned());
            }
        }
        if !simulates && !keeps {
            return Ok(true);
        }
        let lead = leads.iter().find(|l| l["shot"] == group[0]["shot"]).or(leads.first());
        let Some(lead) = lead.filter(|_| whole) else { return Ok(false) };
        let started = Instant::now();
        let run = named(lead)?;
        self.past = keeps.then_some(run);
        if !simulates {
            return Ok(true);
        }
        self.run = Some(run);
        let path = self.paths[&run].clone();
        let ticks = group.iter().filter_map(|s| s["tick"].as_u64()?.checked_sub(1));
        let goals: Vec<u32> = ticks.map(|t| t as u32).filter(|&t| t >= run[1]).collect::<BTreeSet<_>>().into_iter().collect();
        let starts = self.renderer().film_simulation_open(run[0], run[1], &goals, false)?;
        for (start, &goal) in starts.into_iter().zip(&goals) {
            for tick in (start + 1).max(0) as u32..=goal {
                let row = path.get((tick - run[1]) as usize).filter(|row| row["tick"] == tick).ok_or(format!("no way through tick {tick}"))?;
                self.seek(row)?;
                let options = self.on_the_way(row, "filmRun", run);
                let active = self.active();
                let r = active.view.spatial_mut().expect("a film has a spatial renderer");
                r.film_simulation_step(&active.game, &options, tick == goal)?;
                self.stepped(report)?;
            }
        }
        report.seconds += started.elapsed().as_secs_f64();
        Ok(true)
    }
    /// Bring the plugins to the tick before a draw, which steps the last one
    /// itself. The first draw of an exposure starts `afresh` and never goes on
    /// from another exposure.
    fn follow(&mut self, sample: &Value, afresh: bool, report: &mut Simulation) -> Res<()> {
        let Some(run) = self.past else { return Ok(()) };
        let started = Instant::now();
        let tick = sample["tick"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("film sample without a tick")?;
        let last = self.renderer().film_history_open(run[0], run[1], tick, afresh)?;
        for at in (last + 1).max(0) as u32..tick {
            let row = self.paths[&run].get((at - run[1]) as usize).filter(|row| row["tick"] == at).cloned().ok_or(format!("no way through tick {at}"))?;
            self.seek(&row)?;
            let options = self.on_the_way(&row, "filmHistory", run);
            let active = self.active();
            let r = active.view.spatial_mut().expect("a film has a spatial renderer");
            r.film_history_step(&active.game, &options, at + 1 == tick)?;
            self.stepped(report)?;
        }
        report.seconds += started.elapsed().as_secs_f64();
        Ok(())
    }
    /// The options of a draw that only takes one of the two simulations on.
    fn on_the_way(&self, row: &Value, name: &str, run: [u32; 2]) -> String {
        self.options(row, json!({"clearGi": true, "cut": true, "debug": 0, "audit": false, name: run}))
    }
    fn stepped(&mut self, report: &mut Simulation) -> Res<()> {
        report.ticks += 1;
        // Bound the backlog.
        if report.ticks.is_multiple_of(16) {
            self.drain()?;
            self.steps.finished()?;
        }
        Ok(())
    }

    /// Load the models around the camera of each sample, and those that
    /// pictures of distant models show. A draw that shades nothing finds out
    /// what is missing.
    fn load_models(&mut self, group: &[&Value]) -> Res<()> {
        let active = self.active();
        let key = moments(group);
        if !session::more_pages(&active.scenery, &active.loaded_pages) || self.models == key {
            return Ok(());
        }
        for sample in group {
            self.seek(sample)?;
            for _ in 0..TILE_ROUNDS {
                self.draw(sample, self.unshaded())?;
                let Active { view, store, scenery, level_prefix, loaded_pages, .. } = self.active();
                let r = view.spatial_mut().expect("a film has a spatial renderer");
                if session::serve_pages(r, store, scenery, level_prefix, loaded_pages)? == 0 {
                    break;
                }
                self.drain()?;
                self.steps.finished()?;
            }
            let active = self.active();
            let r = active.view.spatial_mut().expect("a film has a spatial renderer");
            if !r.cell_pages(&active.game)?.is_empty() {
                return Err(format!("The models around the camera at tick {} need more memory than the geometry budget allows", sample["tick"]));
            }
        }
        self.models = key;
        Ok(())
    }
    /// For a draw that only finds out what it would show.
    fn unshaded(&self) -> Value {
        json!({"filmRun": self.run, "tilesOnly": true, "clearGi": true, "cut": true, "debug": 0, "audit": false})
    }

    /// Load the texture tiles that the samples between two cuts want, and show
    /// those alone, so a picture does not depend on the frame before it.
    fn load_tiles(&mut self, group: &[&Value]) -> Res<Option<Value>> {
        self.seek(group[0])?;
        if session::virtual_status(self.renderer()).is_none() {
            return Ok(None);
        }
        let key = moments(group);
        if let Some((_, report)) = self.settled.as_ref().filter(|(k, _)| *k == key) {
            return Ok(Some(report.clone()));
        }
        self.settled = None;
        let start = Instant::now();
        let mut pages = 0;
        self.renderer().film_tiles_open();
        for (n, sample) in group.iter().enumerate() {
            self.seek(sample)?;
            self.draw(sample, self.unshaded())?;
            self.renderer().film_tiles(n == 0, n + 1 == group.len());
            if n % 8 == 7 {
                self.drain()?;
                self.steps.finished()?;
            }
        }
        for round in 0.. {
            // A readback queued last lets the requests land.
            self.drain()?;
            let active = self.active();
            let r = active.view.spatial_mut().expect("a film has a spatial renderer");
            let names = session::serve_tiles(r, &active.store, &active.level_prefix, &mut active.virtual_cache)?.unwrap_or_default();
            let staged = session::virtual_status(r).is_some_and(|v| v["staged"].as_u64() != Some(0));
            let waiting = !r.virtual_requests().is_empty();
            pages += names.len();
            self.steps.finished()?;
            if names.is_empty() && !staged && !waiting {
                break;
            }
            if names.is_empty() && !staged || round == TILE_ROUNDS {
                return Err(format!("unresolved texture tiles at tick {}", group[0]["tick"]));
            }
        }
        let r = self.renderer();
        r.film_tiles_show();
        let status = session::virtual_status(r).unwrap_or_default();
        let report = json!({"frames": group.len(), "pages": pages, "tiles": status["requestedTiles"], "blurredLayers": status["blurredLayers"],
            "settled": true, "seconds": start.elapsed().as_secs_f64()});
        self.settled = Some((key, report.clone()));
        Ok(Some(report))
    }

    /// Trace the frame that was just drawn: one moment of the shutter. The
    /// next draw of it shows the traced light, ready to be added to the exposure.
    fn trace(&mut self, sample: &Value, request: &Value, part: u64, views: f64) -> Res<Value> {
        let moments = request["moments"].as_u64().filter(|&n| n > 0).ok_or("a traced frame without moments")?;
        let mut options = request["options"].as_object().cloned().ok_or("a traced frame without settings")?;
        let share = part_of(&mut options, sample, moments, views)?;
        let active = self.active();
        let r = active.view.spatial_mut().expect("a film has a spatial renderer");
        let traced = (|| {
            wait_on(r, r.path_start(&active.game, &Value::Object(options).to_string()))?;
            let mut last = 0;
            loop {
                let mut report = whole(parse(&wait_on(r, r.path_step(400.))?))?;
                let rows = report["size"][1].as_u64().unwrap_or(1);
                let total = (moments as f64 * views).round() as u64 * share * rows;
                let done = (part * share + report["samples"].as_u64().unwrap_or(0)) * rows + report["row"].as_u64().unwrap_or(0);
                if done > last {
                    last = done;
                    emit(&json!({"traced": [done, total]}))?;
                }
                if !report["done"].is_null() {
                    report.as_object_mut().ok_or("no path tracing report")?.remove("row");
                    r.path_show()?;
                    return Ok(report);
                }
            }
        })();
        if traced.is_err() {
            r.path_stop();
        }
        traced
    }

    fn plane(&mut self, message: &Value) -> Res<Value> {
        let start = Instant::now();
        let [width, height] = self.size;
        let bytes = u64::from(width) * u64::from(height) * 16;
        self.limits.require_space(&self.work, bytes * 4)?;
        self.steps = Steps::new();
        let samples: Vec<&Value> = message["samples"].as_array().map(|v| v.iter().collect()).unwrap_or_default();
        let channel = message["channel"].as_str().unwrap_or_default();
        let motion = channel == "motion";
        let previous = Some(&message["previous"]).filter(|v| motion && v.is_object());
        let warmup = message["warmup"].as_u64().unwrap_or(0);
        let measure = message["measure"] == true;
        let trace = Some(&message["pathTrace"]).filter(|v| v.is_object());
        let views = trace.and_then(|t| t["views"].as_array());
        // The passes of a traced frame are read together, so each path is
        // followed and each scene gathered only once.
        let about = json!([samples, trace]);
        let own = views.is_some() || light(channel);
        if let Some((_, report)) = self.kept.as_ref().filter(|(k, _)| own && *k == about) {
            let mut out = report.clone();
            self.hand_over(channel, bytes)?;
            (out["draws"], out["seconds"]) = (json!(0), json!(start.elapsed().as_secs_f64()));
            return Ok(out);
        }
        self.kept = None;
        let lights: Vec<&str> = trace.iter().flat_map(|t| t["options"]["passes"].as_array().into_iter().flatten()).filter_map(Value::as_str).collect();
        let mut sums: Vec<Vec<f32>> = lights.iter().map(|_| vec![0.; bytes as usize / 4]).collect();
        let mut simulation = Simulation::default();
        let (mut weight, mut draws) = (0., 0u64);
        let (mut visits, mut tiles, mut traces) = (vec![], vec![], vec![]);
        let mut partial = BTreeMap::<String, Value>::new();
        for (n, &sample) in samples.iter().enumerate() {
            std::thread::sleep(Duration::from_millis(self.limits.delay_ms));
            let mut cold = sample["reset"] == true;
            if n == 0 || cold {
                let end = samples[n + 1..].iter().position(|s| s["reset"] == true).map_or(samples.len(), |i| n + 1 + i);
                let group = &samples[n..end];
                let poses: Vec<&Value> = group.iter().copied().chain(previous).collect();
                if !self.simulate(&poses, message, &mut simulation)? {
                    return Ok(json!({"lead": true}));
                }
                self.load_models(&poses)?;
                tiles.extend(self.load_tiles(group)?);
            }
            let mut show = |film: &mut Self, sample: &Value, reset: bool, audit: bool| -> Res<()> {
                film.follow(sample, reset, &mut simulation)?;
                let changed = film.seek(sample)?;
                let since = film.since;
                let active = film.active();
                if active.levels_index.is_some() {
                    if changed && !reset {
                        return Err("replay level crossed without a camera cut".into());
                    }
                    if visits.last().is_none_or(|v: &Value| v["levelSince"] != since) {
                        visits.push(json!({"level": active.current_level, "levelSince": since, "tick": sample["tick"]}));
                    }
                }
                draws += 1;
                film.draw(sample, json!({"filmRun": film.run, "filmHistory": film.past, "clearGi": reset, "cut": reset, "debug": message["debug"], "audit": audit}))
            };
            if let Some(previous) = previous {
                show(self, previous, true, false)?;
                cold = false;
            }
            if cold {
                for k in 0..warmup {
                    show(self, sample, k == 0, false)?;
                }
                cold = warmup == 0;
            }
            if let Some(views) = views {
                if cold {
                    show(self, sample, true, false)?;
                }
                self.renderer().path_arm();
                show(self, sample, false, false)?;
                self.view(views)?;
                weight += sample["weight"].as_f64().unwrap_or(1.);
                continue;
            }
            if let Some(trace) = trace {
                if cold {
                    show(self, sample, true, false)?;
                }
                self.renderer().path_arm();
                show(self, sample, false, false)?;
                let views = samples.len() as f64 / trace["moments"].as_f64().unwrap_or(1.);
                traces.push(self.trace(sample, trace, n as u64, views)?);
                // Once more, with the traced light in place of the shaded.
                show(self, sample, false, false)?;
            } else {
                show(self, sample, cold, measure && n + 1 == samples.len())?;
            }
            let share = sample["weight"].as_f64().ok_or("film sample without a weight")?;
            let r = self.renderer();
            if sample["camera"]["filmLights"].as_array().is_some_and(|v| !v.is_empty()) {
                for light in parse(&r.film_partial_lights()).as_array().into_iter().flatten() {
                    let row = partial
                        .entry(json!([sample["shot"], light]).to_string())
                        .or_insert_with(|| json!({"shot": sample["shot"], "light": light, "firstSample": n, "count": 0}));
                    row["count"] = json!(row["count"].as_u64().unwrap_or(0) + 1);
                }
            }
            r.film_sample(share as f32, n == 0, motion)?;
            for (name, sum) in lights.iter().zip(&mut sums) {
                let part = wait_on(r, r.path_pass(name))?;
                for (sum, v) in sum.iter_mut().zip(part.as_chunks::<4>().0) {
                    *sum += f32::from_le_bytes(*v) * share as f32;
                }
            }
            if trace.is_some() {
                r.path_stop();
            }
            weight += share;
            if n % 8 == 7 {
                self.drain()?;
                self.steps.finished()?;
            }
        }
        if samples.is_empty() || (weight - 1.).abs() > 0.00001 {
            return Err(format!("invalid shutter weights {weight}"));
        }
        let r = self.renderer();
        let mut report = parse(&r.report());
        if !partial.is_empty() {
            report["lighting"]["partialFixtureWarnings"] = partial.into_values().collect();
        }
        if report["geometry"]["visuals"]["missingClips"].as_u64().is_some_and(|n| n > 0) {
            return Err("unresolved animation clip".into());
        }
        if report["geometry"]["requested"].as_array().is_some_and(|v| !v.is_empty()) {
            return Err("unresolved geometry during capture".into());
        }
        let visibility = parse(&wait_on(r, r.gpu_visibility())?);
        if visibility["requestedMask"].as_u64().is_some_and(|n| n != 0) {
            return Err("unresolved fine geometry".into());
        }
        for (name, sum) in lights.iter().zip(sums) {
            let data: Vec<u8> = sum.into_iter().flat_map(f32::to_le_bytes).collect();
            private(&self.work.join(format!("pass-{name}.bin")))?.write_all(&data).map_err(|e| format!("cannot keep {name}: {e}"))?;
        }
        if own {
            self.hand_over(channel, bytes)?;
        } else {
            self.write(bytes)?;
        }
        let mut out = json!({
            "samples": samples.len(), "draws": draws, "seconds": start.elapsed().as_secs_f64(),
            "lighting": report["lighting"], "effects": report["effects"], "visibility": visibility, "gpuBytes": report["memoryEstimate"],
        });
        if self.active().levels_index.is_some() {
            out["visits"] = json!(visits);
        }
        if self.run.or(self.past).is_some() {
            out["simulation"] = json!({"ticks": simulation.ticks, "seconds": simulation.seconds});
        }
        if !tiles.is_empty() {
            out["virtualTiles"] = json!(tiles);
        }
        if !traces.is_empty() {
            out["pathTrace"] = trace_report(&traces);
        }
        if views.is_some() || !lights.is_empty() {
            self.kept = Some((about, out.clone()));
        }
        Ok(out)
    }

    /// Read what the surfaces hold in the middle of each pixel of the frame
    /// that was just drawn, and leave it in the work folder.
    fn view(&mut self, names: &[Value]) -> Res<()> {
        let work = self.work.clone();
        let active = self.active();
        let r = active.view.spatial_mut().expect("a film has a spatial renderer");
        let read = (|| {
            wait_on(r, r.path_start(&active.game, &json!({"samples": 1, "passes": names}).to_string()))?;
            for name in names.iter().filter_map(Value::as_str) {
                let data = wait_on(r, r.path_pass(name))?;
                private(&work.join(format!("pass-{name}.bin")))?.write_all(&data).map_err(|e| format!("cannot keep {name}: {e}"))?;
            }
            Ok(())
        })();
        r.path_stop();
        read
    }
    /// Put a kept pass where the film runner reads it.
    fn hand_over(&mut self, channel: &str, bytes: u64) -> Res<()> {
        let from = |name: &str| fs::read(self.work.join(format!("pass-{name}.bin"))).map_err(|e| format!("lost pass {name}: {e}"));
        let mut data = from(match channel {
            "objectId" | "materialId" | "depth" => "sight",
            "normal" => "normals",
            "roughness" | "metallic" | "ao" => "material",
            other => other,
        })?;
        if data.len() as u64 != bytes {
            return Err(format!("truncated pass {channel}: {} / {bytes}", data.len()));
        }
        for pixel in data.as_chunks_mut::<16>().0 {
            readable(channel, pixel);
        }
        private(&self.work.join("readback.bin"))?.write_all(&data).map_err(|e| format!("cannot write {channel}: {e}"))
    }

    /// Leave the finished exposure in the work folder.
    fn write(&mut self, bytes: u64) -> Res<()> {
        let path = self.work.join("readback.bin");
        let mut file = private(&path)?;
        let (height, step) = (self.size[1], self.tile_rows);
        let mut written = 0;
        for row in (0..height).step_by(step as usize) {
            let r = self.renderer();
            let data = wait_on(r, r.film_pixels(row, step.min(height - row)))?;
            file.write_all(&data).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            written += data.len() as u64;
            self.steps.finished()?;
        }
        if written != bytes {
            return Err(format!("truncated film data: {written} / {bytes}"));
        }
        Ok(())
    }
}

/// A new file that no other account can read.
fn private(path: &Path) -> Res<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}
/// Match `light` in plugins/cinema/src/clock.rs.
fn light(channel: &str) -> bool {
    matches!(channel, "direct" | "indirect" | "emission")
}
/// Turn a pixel of the path tracer's buffers into the four floats that the film
/// runner reads: a number first, or an ID in bytes from the lowest, over 255.
fn readable(channel: &str, pixel: &mut [u8; 16]) {
    let word = |i: usize| std::array::from_fn::<u8, 4, _>(|k| pixel[i * 4 + k]);
    let id = |word: [u8; 4]| [word[0], word[1], word[2]].map(|b| f32::from(b) / 255.);
    let first = |i: usize| [f32::from_le_bytes(word(i)), 0., 0.];
    let rgb = match channel {
        "objectId" => id(word(0)),
        "materialId" => id(word(1)),
        "depth" => first(2),
        "roughness" => first(0),
        "metallic" => first(1),
        "ao" => first(2),
        _ => return,
    };
    for (out, v) in pixel.as_chunks_mut::<4>().0.iter_mut().zip(rgb.into_iter().chain([1.])) {
        *out = v.to_le_bytes();
    }
}

/// What tells the samples of one exposure from those of another.
fn moments(group: &[&Value]) -> Value {
    json!(group.iter().map(|s| [&s["tick"], &s["camera"]]).collect::<Vec<_>>())
}

#[derive(Default)]
struct Simulation {
    ticks: u64,
    seconds: f64,
}

/// Turn a frame's settings into those of one of its moments: a share of the
/// samples, with numbers and a seed of their own. Returns the share.
fn part_of(options: &mut Map<String, Value>, sample: &Value, moments: u64, views: f64) -> Res<u64> {
    let whole = |v: &Value, name: &str| v.as_u64().ok_or(format!("a traced frame without {name}"));
    let share = whole(&options["samples"], "samples")?.div_ceil(moments);
    let seed = options.get("seed").and_then(Value::as_u64).unwrap_or(0) ^ whole(&sample["seed"], "a seed")?;
    options.insert("samples".into(), json!(share));
    options.insert("offset".into(), json!(whole(&sample["sample"], "sample numbers")? * share));
    options.insert("seed".into(), json!(seed as u32));
    // The noise of a mean of independent parts falls with their number.
    if let Some(noise) = options.get("noise").and_then(Value::as_f64) {
        options.insert("noise".into(), json!((noise * (moments as f64).sqrt()).min(0.999)));
    }
    if let Some(limit) = options.get("timeLimit").and_then(Value::as_f64) {
        options.insert("timeLimit".into(), json!(limit / (moments as f64 * views)));
    }
    if sample["lens"][0].as_f64().is_some_and(|radius| radius > 0.) {
        options.insert("lens".into(), sample["lens"].clone());
    }
    Ok(share)
}

/// What the moments of a frame took together.
fn trace_report(parts: &[Value]) -> Value {
    let sum = |key: &str| parts.iter().filter_map(|p| p[key].as_f64()).sum::<f64>();
    let count = |key: &str| parts.iter().filter_map(|p| p[key].as_u64()).sum::<u64>();
    let mut out = parts[0].clone();
    let mut gaps: Vec<&Value> = vec![];
    for gap in parts.iter().flat_map(|p| p["notTraced"].as_array().into_iter().flatten()) {
        if !gaps.iter().any(|g| g["feature"] == gap["feature"]) {
            gaps.push(gap);
        }
    }
    out["notTraced"] = json!(gaps);
    out["moments"] = json!(parts.len());
    out["samples"] = json!(count("samples"));
    out["wanted"] = json!(count("wanted"));
    out["noise"] = match parts.iter().map(|p| p["noise"].as_f64()).collect::<Option<Vec<_>>>() {
        Some(all) => json!(all.iter().map(|n| n * n).sum::<f64>().sqrt() / all.len() as f64),
        None => Value::Null,
    };
    for key in ["traceMs", "captureMs", "hierarchyMs", "denoiseMs"] {
        if parts.iter().any(|p| p[key].is_number()) {
            out[key] = json!(sum(key));
        }
    }
    out["detailLimit"] = json!(parts.iter().filter_map(|p| p["detailLimit"].as_f64()).fold(0., f64::max));
    if let Some(out) = out.as_object_mut() {
        out.remove("seed");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_moment_of_a_frame_gets_its_own_share() {
        let sample = json!({"seed": 0xffff_fff0u32, "sample": 3, "lens": [0.02, 4.5]});
        let mut options = json!({"samples": 100, "bounces": 4, "seed": 5, "noise": 0.1, "timeLimit": 32.0}).as_object().cloned().unwrap();
        assert_eq!(part_of(&mut options, &sample, 16, 2.), Ok(7));
        assert_eq!(Value::Object(options), json!({"samples": 7, "bounces": 4, "offset": 21, "seed": 0xffff_fff5u32, "noise": 0.4, "timeLimit": 1.0, "lens": [0.02, 4.5]}));
        // A closed pupil is no lens.
        let mut plain = json!({"samples": 8, "seed": 0}).as_object().cloned().unwrap();
        assert_eq!(part_of(&mut plain, &json!({"seed": 1, "sample": 0, "lens": [0, 4]}), 1, 1.), Ok(8));
        assert_eq!(Value::Object(plain), json!({"samples": 8, "offset": 0, "seed": 1}));
        assert!(part_of(&mut json!({"samples": 8}).as_object().cloned().unwrap(), &json!({}), 1, 1.).is_err());
    }

    #[test]
    fn a_frame_reports_its_moments_together() {
        let part = |noise: f64, gap: &str| json!({"samples": 4, "wanted": 8, "noise": noise, "seed": 1, "traceMs": 2.5, "detailLimit": noise, "notTraced": [{"feature": gap}]});
        let all = trace_report(&[part(0.3, "a"), part(0.4, "a"), part(0., "b")]);
        assert_eq!((&all["samples"], &all["wanted"], &all["moments"]), (&json!(12), &json!(24), &json!(3)));
        assert!((all["noise"].as_f64().unwrap() - 0.5 / 3.).abs() < 1e-12);
        assert_eq!(all["traceMs"], 7.5);
        assert!(all.get("denoiseMs").is_none());
        assert_eq!(all["detailLimit"], 0.4);
        assert_eq!(all["notTraced"], json!([{"feature": "a"}, {"feature": "b"}]));
        assert!(all.get("seed").is_none());
    }

    #[test]
    fn a_pass_leaves_as_the_runner_reads_it() {
        let mut sight = [0; 16];
        for (out, v) in sight.as_chunks_mut::<4>().0.iter_mut().zip([0x01_02_03u32, 65, 7.25f32.to_bits(), 0]) {
            *out = v.to_le_bytes();
        }
        let read = |channel: &str| {
            let mut pixel = sight;
            readable(channel, &mut pixel);
            let v: Vec<f32> = pixel.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            v
        };
        assert_eq!(read("objectId"), [3. / 255., 2. / 255., 1. / 255., 1.]);
        assert_eq!(read("materialId"), [65. / 255., 0., 0., 1.]);
        assert_eq!(read("depth"), [7.25, 0., 0., 1.]);
    }

    #[test]
    fn only_a_lost_card_asks_for_a_fresh_worker() {
        assert!(lost("device_lost: Unknown out of time"));
        assert!(lost(render::broken_off::WHY));
        assert!(!lost("unresolved animation clip"));
    }
}
