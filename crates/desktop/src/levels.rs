//! Level streaming for scripted games, ported from `web/levels.mjs`. Disk
//! and GPU timing are observations only. A level becomes active at exactly
//! one recorded tick, and the simulation is held rather than advanced when
//! the next level is not resident yet.
use crate::bundle::{Bundle, Pin, Reader, Res};
use crate::runtime::{Event, View, parse};
use render::{Game, PreparedLevel};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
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
    /// The renderer kept what it had loaded, as this is another place in the
    /// same streamed world.
    pub kept: bool,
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
    /// What the level opens with and the renderer still compiles.
    pipelines: Option<u32>,
    reused: bool,
    bytes: Option<u64>,
}

/// A level waits at most this long, in ms, for the pipelines that it opens with.
const PIPELINES: f64 = 60_000.;
/// Maximum verified prefetch cell package budget (2 GiB).
const MAX_PREFETCH_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const FOUNDATION: [&str; 4] = [
    "scenery.json",
    "scenery/foundation.mesh",
    "materials/coarse.mat",
    "world.sky",
];
/// What the other files of a foundation begin with, one for each large model.
const PART: &str = "scenery/foundation-";

fn prefetch_budget_allows(cap: Option<u64>, total: u64) -> bool {
    cap.is_some_and(|c| (1024..=MAX_PREFETCH_BYTES).contains(&c) && total <= c)
}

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
        let raw = String::from_utf8(meta).map_err(|_| "Invalid level scenery".to_string())?;
        let scenery: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid level scenery: {e}"))?;
        let base = crate::bundle::foundation(&scenery, "", |name| Ok(get(name, false)?.unwrap_or_default()))?;
        let materials = get(FOUNDATION[2], true)?;
        let sky = get(FOUNDATION[3], true)?;
        Ok(LevelBundle {
            id: id.into(),
            prefix: prefix.into(),
            raw,
            scenery,
            base,
            materials,
            sky,
            kept: false,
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
    reason.contains("device_lost") || reason.contains("Device was lost") || reason.contains(render::GAVE_OUT)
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
            || scenes.len() > world::levels::MAX_SCENES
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
            let part = format!("{prefix}{PART}");
            pins.extend(bundle.files().iter().filter(|f| f.0.starts_with(&part)).map(|(key, pin)| (key.clone(), pin.clone())));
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
    /// Another renderer took over. The level on its way asks it for what it
    /// opens with.
    pub fn ask_again(&mut self) {
        if let Some(job) = &mut self.job {
            job.pipelines = None;
        }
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
            .chain(self.store.pins.keys().filter(|key| key.strip_prefix(prefix).is_some_and(|name| name.starts_with(PART))).cloned())
            .collect();
        let lengths: Vec<Option<u64>> = required
            .iter()
            .map(|key| self.store.pins.get(key).map(|p| p.bytes).filter(|n| *n > 0))
            .collect();
        let measured = lengths.iter().all(Option::is_some);
        let total: u64 = lengths.iter().flatten().sum();
        hint.bytes = Some(if measured { total } else { 0 });
        let listed = pkg["foundation"].as_array();
        let priced = prefetch_budget_allows(cap, total)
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
        if let Some(job) = self.job.as_mut().filter(|j| j.pipelines.is_none() && j.to != j.from)
            && let Some(ready) = &job.ready
            && let Some(renderer) = view.as_deref_mut().and_then(View::spatial)
        {
            job.pipelines = Some(renderer.level_pipelines(game, &ready.id, &ready.raw));
        }
        if let Some(job) = self.job.as_mut().filter(|j| due && !cancel && j.to != j.from) {
            let Some(ready) = &job.ready else {
                if job.wait.is_none() {
                    job.wait = Some(now);
                    Self::report(events, job, "waiting", None, now);
                }
                return Ok(Tick::Held);
            };
            // Its first frame would stop until they are compiled. The level
            // before it is still drawn while it waits here.
            let compiling = job.pipelines.is_some_and(|p| p != 0 && view.as_deref_mut().and_then(View::spatial).is_some_and(|r| r.compiling(p)));
            if compiling && job.wait.is_none_or(|since| now - since < PIPELINES) {
                if job.wait.is_none() {
                    job.wait = Some(now);
                    Self::report(events, job, "waiting", None, now);
                }
                return Ok(Tick::Held);
            }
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
                    let kept = renderer.commit_level(game, prepared)?;
                    if let Some(ready) = &mut job.ready {
                        ready.kept = kept;
                    }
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
                let kept = renderer.commit_level(&next, staged)?;
                if let Some(bundle) = &mut bundle {
                    bundle.kept = kept;
                }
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

    #[test]
    fn level_index_accepts_more_than_32_scenes_up_to_world_limit() {
        let (dir, bundle) = content("many-scenes");
        let mut scenes = Map::new();
        scenes.insert("start".into(), json!(""));
        for i in 1..64usize {
            scenes.insert(format!("scene_{i}"), json!(format!("levels/{i:020x}/")));
        }
        let index = json!({"version": 1, "initial": "start", "scenes": scenes});
        let levels = Levels::new(index, &bundle).expect("64 scenes must be accepted");
        assert_eq!(levels.store.scenes.len(), 64);

        let mut too_many = Map::new();
        too_many.insert("start".into(), json!(""));
        for i in 1..=world::levels::MAX_SCENES {
            too_many.insert(format!("scene_{i}"), json!(format!("levels/{i:020x}/")));
        }
        assert_eq!(too_many.len(), world::levels::MAX_SCENES + 1);
        let over = json!({"version": 1, "initial": "start", "scenes": too_many});
        assert!(Levels::new(over, &bundle).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn prefetch_budget_accepts_packages_up_to_2_gib() {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        assert!(prefetch_budget_allows(Some(64 * MIB), 64 * MIB));
        assert!(prefetch_budget_allows(Some(512 * MIB), 512 * MIB));
        assert!(prefetch_budget_allows(Some(GIB), 800 * MIB));
        assert!(prefetch_budget_allows(Some(2 * GIB), 2 * GIB));
        assert!(!prefetch_budget_allows(Some(2 * GIB), 2 * GIB + 1));
        assert!(!prefetch_budget_allows(Some(2 * GIB + 1), 64 * MIB));
        assert!(!prefetch_budget_allows(Some(1023), 512));
        assert!(!prefetch_budget_allows(None, 1024));
    }
}
