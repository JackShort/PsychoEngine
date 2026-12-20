//! Level streaming for scripted games, ported from `web/levels.mjs`. Disk
//! and GPU timing are observations only. A level becomes active at exactly
//! one recorded tick, and the simulation is held rather than advanced when
//! the next level is not resident yet.
use crate::bundle::{Bundle, Pin, Reader, Res};
use crate::runtime::{Event, View, parse};
use player::{Game, PreparedLevel, Renderer};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::mpsc::{Receiver, Sender, channel},
};

pub struct LevelBundle {
    pub id: String,
    pub prefix: String,
    pub raw: String,
    pub scenery: Value,
    pub base: Vec<u8>,
    pub materials: Option<Vec<u8>>,
    pub sky: Option<Vec<u8>>,
}
pub enum Tick {
    Held,
    Advanced,
    Loaded(Option<LevelBundle>),
}

#[derive(Default)]
struct Job {
    from: String,
    to: String,
    at: Option<u64>,
    start: f64,
    attempt: u32,
    /// The request in flight. A late answer to an older one is ignored.
    request: Option<u64>,
    ready: Option<LevelBundle>,
    failed: bool,
    retry_at: Option<f64>,
    wait: Option<f64>,
    prepared: Option<PreparedLevel>,
    reused: bool,
    bytes: Option<u64>,
}

const FOUNDATION: [&str; 4] = [
    "scenery.json",
    "scenery/foundation.mesh",
    "materials/coarse.mat",
    "world.sky",
];

fn folder(prefix: &str) -> bool {
    prefix.len() == 28
        && prefix.starts_with("levels/")
        && prefix.ends_with('/')
        && prefix[7..27]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Clone)]
struct Store {
    reader: Reader,
    pins: BTreeMap<String, Pin>,
    scenes: Map<String, Value>,
    initial: String,
    /// A streamed world has one shell for every cell. Cells arrive separately.
    stream: bool,
}
/// A cell name the streamed shell can stand for, as `web/levels.mjs` checks.
fn cell_name(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id.len() <= 96
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
impl Store {
    fn fetch(&self, id: &str) -> Res<LevelBundle> {
        let shell = self.stream && !self.scenes.contains_key(id) && cell_name(id);
        let prefix = if shell { Some("") } else { self.scenes.get(id).and_then(Value::as_str) };
        let Some(prefix) = prefix.filter(|p| shell || id == self.initial || folder(p)) else {
            return Err(format!("Unknown level {id}"));
        };
        let get = |name: &str, optional: bool| -> Res<Option<Vec<u8>>> {
            let key = format!("{prefix}{name}");
            match self.pins.get(&key) {
                Some(pin) => self.reader.read(&key, pin).map(Some),
                None if optional => Ok(None),
                None => Err(format!("Missing file in this build • {key}")),
            }
        };
        let meta = get(FOUNDATION[0], false)?.unwrap_or_default();
        let base = get(FOUNDATION[1], false)?.unwrap_or_default();
        let materials = get(FOUNDATION[2], true)?;
        let sky = get(FOUNDATION[3], true)?;
        let raw = String::from_utf8(meta).map_err(|_| "Invalid level scenery".to_string())?;
        let scenery: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid level scenery: {e}"))?;
        Ok(LevelBundle {
            id: id.into(),
            prefix: prefix.into(),
            raw,
            scenery,
            base,
            materials,
            sky,
        })
    }
}

pub struct Levels {
    pub index: Value,
    store: Store,
    warm: Option<Job>,
    job: Option<Job>,
    requests: u64,
    tx: Sender<(u64, Res<LevelBundle>)>,
    rx: Receiver<(u64, Res<LevelBundle>)>,
}

fn status(game: &Game) -> Value {
    parse(&game.level_status())
}
fn prepare(view: Option<&mut View>, game: &Game, bundle: &LevelBundle) -> Res<PreparedLevel> {
    let Some(renderer) = view.and_then(View::spatial) else {
        return Err("Levels require the spatial renderer".into());
    };
    renderer.prepare_level_now(
        game,
        bundle.id.clone(),
        bundle.raw.clone(),
        bundle.base.clone(),
        bundle.materials.clone().unwrap_or_default(),
        bundle.sky.clone().unwrap_or_default(),
    )
}
fn lost(reason: &str) -> bool {
    reason.contains("device_lost") || reason.contains("Device was lost")
}

impl Levels {
    pub fn new(index: Value, bundle: &Bundle) -> Res<Self> {
        let scenes = index["scenes"].as_object().cloned().unwrap_or_default();
        let initial = index["initial"].as_str().unwrap_or_default().to_string();
        let folders: Vec<&str> = scenes.values().filter_map(Value::as_str).collect();
        let mut unique = folders.clone();
        unique.sort_unstable();
        unique.dedup();
        if index["version"] != 1
            || scenes.is_empty()
            || scenes.len() > 32
            || folders.len() != scenes.len()
            || scenes.get(&initial).and_then(Value::as_str) != Some("")
            || unique.len() != folders.len()
            || folders.iter().any(|f| !f.is_empty() && !folder(f))
        {
            return Err("Invalid level index".into());
        }
        let mut pins = BTreeMap::new();
        for prefix in &folders {
            for name in FOUNDATION {
                let key = format!("{prefix}{name}");
                if let Some(pin) = bundle.pin(&key) {
                    pins.insert(key, pin.clone());
                }
            }
        }
        let (tx, rx) = channel();
        let stream = !index["stream"].is_null();
        Ok(Self {
            index,
            store: Store {
                reader: bundle.reader(),
                pins,
                scenes,
                initial,
                stream,
            },
            warm: None,
            job: None,
            requests: 0,
            tx,
            rx,
        })
    }
    /// A streamed world, whose cells all share the opening shell.
    pub fn streamed(&self) -> bool {
        self.store.stream
    }
    fn report(events: &mut Vec<Event>, job: &Job, phase: &str, reason: Option<&str>, now: f64) {
        let mut line = json!({"phase":phase,"reason":reason,"from":job.from,"to":job.to,"at":job.at,
            "attempt":job.attempt,"elapsedMs":now-job.start,"waitMs":job.wait.map_or(0.,|w|now-w)});
        if let Some(bytes) = job.bytes {
            line["bytes"] = json!(bytes);
            line["reused"] = json!(job.reused);
        }
        events.push(Event::Level(line));
    }
    fn evict(&mut self, events: &mut Vec<Event>, now: f64) {
        if let Some(hint) = self.warm.take() {
            if hint.request.is_some() {
                Self::report(events, &hint, "evicted", None, now);
            }
        }
    }
    fn discard(&mut self, events: &mut Vec<Event>, now: f64) {
        self.evict(events, now);
        self.job = None;
    }
    /// Start reading on another thread. The answer is collected by `settle`.
    fn begin(&mut self, mut job: Job, speculative: bool, events: &mut Vec<Event>, now: f64) -> Job {
        self.requests += 1;
        let request = self.requests;
        job.retry_at = None;
        job.request = Some(request);
        job.attempt += 1;
        Self::report(events, &job, if speculative { "prefetching" } else { "loading" }, None, now);
        let (store, tx, to) = (self.store.clone(), self.tx.clone(), job.to.clone());
        std::thread::spawn(move || {
            let _ = tx.send((request, store.fetch(&to)));
        });
        job
    }
    fn retry(job: &mut Job, error: &str, events: &mut Vec<Event>, now: f64) {
        job.ready = None;
        job.request = None;
        job.retry_at = Some(now + (1000. * job.attempt as f64).min(8000.));
        Self::report(events, job, "retrying", Some(error), now);
        if job.attempt == 1 {
            events.push(Event::Notice {
                text: "Waiting for the next level. Retrying…".into(),
                reason: error.into(),
            });
        }
    }
    fn settle(&mut self, events: &mut Vec<Event>, now: f64) {
        while let Ok((request, result)) = self.rx.try_recv() {
            if let Some(hint) = self.warm.as_mut().filter(|j| j.request == Some(request)) {
                match result {
                    Ok(bundle) => {
                        hint.ready = Some(bundle);
                        Self::report(events, hint, "prefetched", None, now);
                    }
                    Err(e) => {
                        hint.failed = true;
                        Self::report(events, hint, "prefetchFailed", Some(&e), now);
                    }
                }
            } else if let Some(job) = self.job.as_mut().filter(|j| j.request == Some(request)) {
                match result {
                    Ok(bundle) => {
                        job.ready = Some(bundle);
                        Self::report(events, job, "resident", None, now);
                    }
                    Err(e) => Self::retry(job, &e, events, now),
                }
            }
        }
    }
    fn prefetch(&mut self, game: &mut Game, status: &Value, events: &mut Vec<Event>, now: f64) {
        let here = status["id"].as_str().unwrap_or_default();
        let Some(to) = status["cell"]["warm"]
            .as_str()
            .filter(|to| *to != here && self.store.scenes.contains_key(*to))
        else {
            self.evict(events, now);
            return;
        };
        if self.warm.as_ref().is_some_and(|w| w.to == to && w.from == here) {
            return;
        }
        self.evict(events, now);
        let mut hint = Job {
            from: here.into(),
            to: to.into(),
            start: now,
            ..Job::default()
        };
        let cap = self.index["cells"]["maxBytes"].as_u64();
        let pkg = &self.index["cells"]["packages"][to];
        let prefix = self.store.scenes[to].as_str().unwrap_or_default();
        // Price the precise set that a fetch will request. An absent or stale
        // estimate disables speculation and leaves activation checks intact.
        let required: Vec<String> = FOUNDATION
            .iter()
            .enumerate()
            .map(|(i, name)| (i, format!("{prefix}{name}")))
            .filter(|(i, name)| *i < 2 || self.store.pins.contains_key(name))
            .map(|(_, name)| name)
            .collect();
        let lengths: Vec<Option<u64>> = required
            .iter()
            .map(|key| self.store.pins.get(key).map(|p| p.bytes).filter(|n| *n > 0))
            .collect();
        let measured = lengths.iter().all(Option::is_some);
        let total: u64 = lengths.iter().flatten().sum();
        hint.bytes = Some(if measured { total } else { 0 });
        let listed = pkg["foundation"].as_array();
        let priced = cap.is_some_and(|c| (1024..=64 * 1024 * 1024).contains(&c) && total <= c)
            && listed.is_some_and(|l| {
                l.len() == required.len() && required.iter().all(|r| l.iter().any(|v| v == r))
            })
            && measured
            && pkg["foundationBytes"].as_u64() == Some(total);
        if !priced {
            Self::report(events, &hint, "prefetchSkipped", Some("unverified or over budget"), now);
            self.warm = Some(hint);
            return;
        }
        let hint = self.begin(hint, true, events, now);
        self.warm = Some(hint);
        game.prepare_level();
    }
    fn observe(&mut self, game: &mut Game, status: &Value, events: &mut Vec<Event>, now: f64) {
        if game.ended() {
            self.discard(events, now);
            return;
        }
        let p = &status["pending"];
        if p.is_null() {
            if self.job.is_some() {
                self.discard(events, now);
            }
            self.prefetch(game, status, events, now);
            return;
        }
        let (at, to) = (p["at"].as_u64(), p["to"].as_str().unwrap_or_default());
        if self.job.as_ref().is_some_and(|j| j.at == at && j.to == to) {
            return;
        }
        let here = status["id"].as_str().unwrap_or_default();
        if self
            .warm
            .as_ref()
            .is_some_and(|h| h.request.is_some() && !h.failed && h.to == to && h.from == here)
        {
            // Promote an in-flight request without starting a second read.
            let mut hint = self.warm.take().expect("hint");
            self.discard(events, now);
            hint.at = at;
            hint.reused = true;
            Self::report(events, &hint, if hint.ready.is_some() { "resident" } else { "loading" }, None, now);
            self.job = Some(hint);
            return;
        }
        self.discard(events, now);
        let mut job = Job {
            from: here.into(),
            to: to.into(),
            at,
            start: now,
            ..Job::default()
        };
        if job.to != job.from {
            job = self.begin(job, false, events, now);
        }
        self.job = Some(job);
        game.prepare_level();
    }
    /// One fixed step. `advance` applies the controls and steps the game.
    pub fn tick(
        &mut self,
        game: &mut Game,
        mut view: Option<&mut View>,
        input: Option<&Map<String, Value>>,
        now: f64,
        events: &mut Vec<Event>,
        advance: impl FnOnce(&mut Game) -> Res<()>,
    ) -> Res<Tick> {
        self.settle(events, now);
        let before = status(game);
        self.observe(game, &before, events, now);
        let next = game.tick() as u64 + 1;
        let due = self.job.as_ref().is_some_and(|j| j.at == Some(next));
        let cancel = match (input, self.index["cancelInput"].as_str()) {
            (None, _) => before["cancelling"] == true,
            (Some(input), Some(key)) => {
                (input.get(key).and_then(Value::as_f64).unwrap_or(0.) * 1000. + 0.5).floor() > 0.
            }
            (Some(_), None) => false,
        };
        if let Some(job) = self.job.take() {
            let retry = job.retry_at.is_some_and(|t| t <= now) && !(due && cancel);
            self.job = Some(if retry { self.begin(job, false, events, now) } else { job });
        }
        if let Some(job) = self.job.as_mut().filter(|j| due && !cancel && j.to != j.from) {
            let Some(ready) = &job.ready else {
                if job.wait.is_none() {
                    job.wait = Some(now);
                    Self::report(events, job, "waiting", None, now);
                }
                return Ok(Tick::Held);
            };
            match prepare(view.as_deref_mut(), game, ready) {
                Ok(prepared) => job.prepared = Some(prepared),
                Err(reason) if lost(&reason) => return Err(reason),
                Err(reason) => {
                    job.wait.get_or_insert(now);
                    Self::retry(job, &reason, events, now);
                    return Ok(Tick::Held);
                }
            }
        }
        let outcome = (|| -> Res<Tick> {
            advance(game)?;
            let after = status(game);
            let changed = before["serial"] != after["serial"];
            let mut loaded = None;
            if changed {
                let Some(mut job) = self.job.take().filter(|j| due && after["id"] == j.to.as_str())
                else {
                    return Err("Level boundary mismatch".into());
                };
                if let Some(prepared) = job.prepared.take() {
                    let Some(renderer) = view.as_deref_mut().and_then(View::spatial) else {
                        return Err("Levels require the spatial renderer".into());
                    };
                    renderer.commit_level(game, prepared)?;
                }
                loaded = Some(job.ready.take());
                Self::report(events, &job, "loaded", None, now);
                self.discard(events, now);
            } else if self.job.is_some() && (due || after["pending"].is_null()) {
                let job = self.job.as_ref().expect("job");
                let last = &after["last"];
                Self::report(events, job, last["status"].as_str().unwrap_or("cancelled"), last["reason"].as_str(), now);
                self.discard(events, now);
            }
            self.observe(game, &after, events, now);
            Ok(loaded.map_or(Tick::Advanced, Tick::Loaded))
        })();
        if outcome.is_err() {
            self.discard(events, now);
        }
        outcome
    }
    /// Replay on a private cursor and stage the level it lands in. The
    /// caller replaces its game only when this succeeds.
    pub fn navigate(
        &mut self,
        game: &Game,
        mut view: Option<&mut View>,
        mutate: impl FnOnce(&mut Game) -> Res<()>,
        before_commit: Option<&mut dyn FnMut(&mut View) -> Res<()>>,
        now: f64,
        events: &mut Vec<Event>,
    ) -> Res<(Game, Option<LevelBundle>)> {
        let mut next = game.navigation_copy()?;
        let from = status(game)["id"].as_str().unwrap_or_default().to_string();
        let mut job = None;
        let result = (|| -> Res<(Value, Option<LevelBundle>)> {
            mutate(&mut next)?;
            let landed = status(&next);
            let to = landed["id"].as_str().unwrap_or_default();
            let mut bundle = None;
            let mut staged = None;
            if to != from {
                let entry = job.insert(Job {
                    from: from.clone(),
                    to: to.into(),
                    at: Some(next.tick() as u64),
                    start: now,
                    attempt: 1,
                    wait: Some(now),
                    ..Job::default()
                });
                Self::report(events, entry, "restoring", None, now);
                let fetched = self.store.fetch(to)?;
                staged = Some(prepare(view.as_deref_mut(), &next, &fetched)?);
                bundle = Some(fetched);
            }
            if let (Some(check), Some(view)) = (before_commit, view.as_deref_mut()) {
                check(view)?;
            }
            if let Some(staged) = staged {
                let Some(renderer) = view.as_deref_mut().and_then(View::spatial) else {
                    return Err("Levels require the spatial renderer".into());
                };
                renderer.commit_level(&next, staged)?;
            }
            Ok((landed, bundle))
        })();
        match result {
            Ok((landed, bundle)) => {
                self.discard(events, now);
                if let Some(job) = &job {
                    Self::report(events, job, "restored", None, now);
                }
                self.observe(&mut next, &landed, events, now);
                Ok((next, bundle))
            }
            Err(error) => {
                if let Some(job) = &job {
                    Self::report(events, job, "rollback", Some(&error), now);
                }
                Err(error)
            }
        }
    }
}

/// Catalogue pages and cell packages of a streamed world, ported from
/// `CellFeed` in `web/levels.mjs`. The player asks the renderer what it would
/// draw, reads a few digest-checked files at a time on other threads and
/// installs them between frames. Arrival order only changes what is drawn.
pub struct CellFeed {
    limit: usize,
    every: u64,
    pub frame: u64,
    flight: BTreeSet<String>,
    ready: VecDeque<Vec<u8>>,
    failed: BTreeMap<String, u32>,
    bytes: u64,
    installed: u64,
    stats: Option<Value>,
    tx: Sender<(String, Res<Vec<u8>>)>,
    rx: Receiver<(String, Res<Vec<u8>>)>,
}
impl Default for CellFeed {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            limit: 4,
            every: 8,
            frame: 0,
            flight: BTreeSet::new(),
            ready: VecDeque::new(),
            failed: BTreeMap::new(),
            bytes: 0,
            installed: 0,
            stats: None,
            tx,
            rx,
        }
    }
}
impl CellFeed {
    fn collect(&mut self) {
        while let Ok((key, result)) = self.rx.try_recv() {
            self.flight.remove(&key);
            match result {
                Ok(bytes) => {
                    self.bytes += bytes.len() as u64;
                    self.ready.push_back(bytes);
                }
                Err(_) => *self.failed.entry(key).or_default() += 1,
            }
        }
    }
    /// Install what arrived, then every few frames request what is missing.
    pub fn tick(&mut self, bundle: &Bundle, renderer: &mut Renderer, game: &Game) {
        self.collect();
        while let Some(bytes) = self.ready.pop_front() {
            let text = String::from_utf8(bytes).map_err(|_| "invalid text".to_string());
            match text.and_then(|t| renderer.cell_data(&t)) {
                Ok(()) => self.installed += 1,
                Err(_) => {
                    self.failed.insert("decode".into(), 1);
                }
            }
        }
        let frame = self.frame;
        self.frame += 1;
        if frame % self.every != 0 {
            return;
        }
        let want = parse(&renderer.cell_wants(game));
        if want.is_null() {
            return;
        }
        let names = |key: &str| -> Vec<String> {
            want[key].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
        };
        let keys = [names("cells"), names("pages")].concat();
        self.stats = Some(want);
        for key in keys {
            if self.flight.len() >= self.limit {
                break;
            }
            if self.flight.contains(&key) || self.failed.get(&key).is_some_and(|n| *n >= 3) {
                continue;
            }
            let Ok((reader, name, pin)) = bundle.job(&key) else { continue };
            self.flight.insert(key);
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let result = reader.read(&name, &pin);
                let _ = tx.send((name, result));
            });
        }
    }
    pub fn report(&self) -> Value {
        let mut out = json!({"phase":"cells","inFlight":self.flight.len(),"installed":self.installed,
            "bytes":self.bytes,"failed":self.failed.len()});
        if let (Some(Value::Object(stats)), Value::Object(out)) = (&self.stats, &mut out) {
            out.extend(stats.clone());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    /// A folder holding one foundation and a manifest that pins it.
    fn content(name: &str) -> (std::path::PathBuf, Bundle) {
        let dir = std::env::temp_dir().join(format!("pe-desktop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("scenery")).unwrap();
        let mut files = Map::new();
        for (file, data) in [("scenery.json", &b"{}"[..]), ("scenery/foundation.mesh", &b"mesh"[..])] {
            std::fs::write(dir.join(file), data).unwrap();
            let sha: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
            files.insert(file.into(), json!({"bytes":data.len(),"sha256":sha}));
        }
        let manifest = json!({"schema":1,"build":"b","files":files});
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let bundle = Bundle::open(&dir).unwrap();
        (dir, bundle)
    }
    #[test]
    fn every_cell_of_a_streamed_world_maps_to_the_shell() {
        let (dir, bundle) = content("stream-shell");
        let index = json!({"version":1,"initial":"start","scenes":{"start":""},"stream":{"cells":4096}});
        let levels = Levels::new(index.clone(), &bundle).unwrap();
        assert!(levels.streamed());
        for id in ["start", "c12_0_-3", "harbour"] {
            let shell = levels.store.fetch(id).unwrap();
            assert_eq!((shell.prefix.as_str(), shell.base.as_slice()), ("", &b"mesh"[..]), "{id}");
        }
        for id in ["", "../start", "-c1", &"c".repeat(97)] {
            assert!(levels.store.fetch(id).is_err(), "{id}");
        }
        // Without streaming, only listed scenes exist.
        let mut plain = index;
        plain.as_object_mut().unwrap().remove("stream");
        let levels = Levels::new(plain, &bundle).unwrap();
        assert!(!levels.streamed() && levels.store.fetch("c12_0_-3").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
