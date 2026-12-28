//! What plays and when: the `Mixer` of `web/audio.mjs`. The simulation
//! timestamps cues, the device clock plays them, and seeking resets both.
use super::desk::{Desk, Knob};
use super::engine::{BUSES, Clip, Envelope, Generator, Placement, Source, Voice, Wave};
use super::graphs::{self, Graphs};
use super::ticks::{SOON, Ticks};
use super::streamed::{Encoded, Playhead, stream_info};
use super::tables::{self, Layer};
#[cfg(not(target_arch="wasm32"))]
use crate::bundle::{Bundle, Pin};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, mpsc::Receiver},
};

pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { lo.max(0f64.min(hi)) }
}
fn unit(v: Option<f64>) -> f64 {
    clamp(v.unwrap_or(0.), 0., 1.)
}
/// Metres a sound may be away from where the level opened.
pub const REACH: f64 = world::audio::REACH as f64;
/// Sound events count from where a streamed level opened, while its frame moves
/// on. This is a camera of the current frame there, as `heard` in `web/audio.mjs`.
/// `carried` marks a cut that comes from such a move alone. With `cut` the listener
/// jumps in any case, as in the first tick.
pub fn heard(camera: &Value, frame: &Value) -> Value {
    let mut camera = camera.clone();
    let Some(offset) = vector(&frame["offset"]).filter(|_| vector(&camera["eye"]).is_some()) else {
        return camera;
    };
    for key in ["eye", "target"] {
        if let Some(at) = vector(&camera[key]) {
            camera[key] = json!([0, 1, 2].map(|i| at[i] + offset[i]))
        }
    }
    camera["cut"] = json!(frame["cut"] == true || camera["cut"] == true && frame["carried"] != true);
    camera
}
pub fn vector(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array().filter(|a| a.len() == 3)?;
    let mut out = [0.; 3];
    for (o, x) in out.iter_mut().zip(a) {
        *o = x.as_f64().filter(|x| x.is_finite())?;
    }
    Some(out)
}
/// A cue named by a bare string is a preset.
pub fn options(v: &Value) -> Value {
    match v {
        Value::String(s) => json!({"preset":s}),
        Value::Object(_) => v.clone(),
        _ => json!({}),
    }
}
pub fn bus_index(name: &Value) -> Option<usize> {
    BUSES.iter().position(|b| name == *b)
}
pub fn source_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=96).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

pub struct Placed {
    pub pan: f64,
    pub gain: f64,
    pub hz: f64,
}
/// Pan, distance gain and low-pass for a point heard from the camera.
pub fn spatial(at: Option<[f64; 3]>, camera: Option<&Value>, range: f64) -> Placed {
    let flat = Placed { pan: 0., gain: 1., hz: 20000. };
    let (Some(at), Some(camera)) = (at, camera) else {
        return flat;
    };
    let (Some(eye), Some(target)) = (vector(&camera["eye"]), vector(&camera["target"])) else {
        return flat;
    };
    let d: [f64; 3] = std::array::from_fn(|i| at[i] - eye[i]);
    // Match the renderer's look basis, including vertical cameras and roll.
    let norm = |v: [f64; 3]| {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        let length = if length == 0. { 1. } else { length };
        [v[0] / length, v[1] / length, v[2] / length]
    };
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let forward = norm(std::array::from_fn(|i| target[i] - eye[i]));
    let pole = vector(&camera["up"]).unwrap_or(if forward[1].abs() > 0.99995 { [0., 0., -1.] } else { [0., 1., 0.] });
    let right = norm(cross(forward, pole));
    let up = cross(right, forward);
    let distance = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let dot = |v: [f64; 3]| (d[0] * v[0] + d[1] * v[1] + d[2] * v[2]) / distance.max(0.001);
    let angle = camera["roll"].as_f64().unwrap_or(0.);
    let pan = clamp(dot(right) * angle.cos() + dot(up) * angle.sin(), -0.97, 0.97);
    let behind = clamp(-dot(forward), 0., 1.);
    let gain = 1. / (1. + (distance / range.max(0.1)).powi(2));
    Placed {
        pan,
        gain: gain * (1. - 0.14 * behind),
        hz: 1300. + 17400. * gain.sqrt() * (1. - 0.78 * behind),
    }
}

/// Project budgets are u64 even when the mixer has a 32-bit address space.
/// A larger allowance still permits every representable read. Zero stays zero.
pub(super) fn addressable_limit(bytes: u64) -> usize {
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// What the build's cue, music and ambient files may still use.
struct Allowance {
    files: usize,
    file: usize,
    seconds: f64,
    decoded: usize,
    stream_file: usize,
    streams: usize,
}
impl Allowance {
    /// The largest PCM file, and the largest stream, that still fits.
    fn pcm(&self) -> usize {
        self.file.min(self.decoded)
    }
    fn stream(&self) -> usize {
        self.stream_file.min(self.streams)
    }
}

const STOPPED: &str = "The sound mixer stopped after a fault";
fn over_budget(reason: String) -> String {
    format!("Audio budget exceeded: {reason} (raise the audio limits in game.budgets.assets)")
}

/// The cooker accepts little-endian PCM16 RIFF. Keep its original frame
/// count and rate so a loop boundary never loses a frame.
pub fn decode_pcm(bytes: &[u8], remaining: usize, seconds: f64) -> Result<Clip, String> {
    if bytes.len() < 12 {
        return Err("Invalid PCM size or budget".into());
    }
    let u16 = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
    let u32 = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
    let end = u32(4).checked_add(8).ok_or("Invalid RIFF size")?;
    if &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" || end > bytes.len() {
        return Err("Expected RIFF/WAVE".into());
    }
    let (mut format, mut data) = (None, None);
    let mut p = 12;
    while p + 8 <= end {
        let (tag, n) = (&bytes[p..p + 4], u32(p + 4));
        p += 8;
        if n > end - p {
            return Err("Truncated WAV chunk".into());
        }
        if tag == b"fmt " {
            if format.is_some() || n < 16 || u16(p) != 1 || u16(p + 14) != 16 {
                return Err("Expected a single PCM16 format".into());
            }
            let (channels, rate) = (u16(p + 2), u32(p + 4));
            if !(1..=2).contains(&channels) || u16(p + 12) != 2 * channels || !(8000..=96000).contains(&rate) {
                return Err("Invalid PCM format".into());
            }
            format = Some((channels, rate));
        } else if tag == b"data" {
            if data.is_some() {
                return Err("Multiple PCM data chunks".into());
            }
            data = Some((p, n));
        }
        p += n + (n & 1);
    }
    let (Some((channels, rate)), Some((start, size))) = (format, data) else {
        return Err("Invalid PCM format".into());
    };
    let frames = size / (2 * channels);
    if size % (2 * channels) != 0 || frames < 1 {
        return Err("Invalid PCM frame count".into());
    }
    if frames as f64 / rate as f64 > seconds {
        return Err(over_budget(format!("{} seconds, limit {seconds}", frames as f64 / rate as f64)));
    }
    if size * 2 > remaining {
        return Err(over_budget(format!("{} decoded bytes, {remaining} left", size * 2)));
    }
    Ok(Clip {
        channels,
        rate: rate as f64,
        frames,
        data: bytes[start..start + size]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.)
            .collect(),
    })
}

/// A build overlay replaces authored audio unless the base carries events,
/// voice limits or graphs. File cues always survive.
pub fn audio_config(base: &Value, overlay: &Value) -> Value {
    if overlay.is_null() {
        return base.clone();
    }
    let merged = |key: &str| {
        let mut m = base[key].as_object().cloned().unwrap_or_default();
        m.extend(overlay[key].as_object().cloned().unwrap_or_default());
        Value::Object(m)
    };
    if base["soundEvents"].is_null() && base["voiceLimits"].is_null() && base["graphs"].as_object().is_none_or(Map::is_empty) {
        let files: Map<String, Value> = base["cues"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, def)| def["file"].is_string())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut out = overlay.clone();
        if !files.is_empty() {
            let mut cues = files;
            cues.extend(overlay["cues"].as_object().cloned().unwrap_or_default());
            out["cues"] = Value::Object(cues);
        }
        return out;
    }
    let mut out = base.as_object().cloned().unwrap_or_default();
    out.extend(overlay.as_object().cloned().unwrap_or_default());
    out.insert("cues".into(), merged("cues"));
    out.insert("graphs".into(), merged("graphs"));
    Value::Object(out)
}

/// Sealed audio files, read and verified off the main thread.
#[derive(Clone)]
pub struct Library {
    read: Arc<dyn Fn(&str, usize) -> Result<Vec<u8>, String> + Send + Sync>,
    /// What the export checked its cue, music and ambient files against,
    /// resolved from `game.budgets.assets`.
    limits: Value,
}
impl Library {
    #[cfg(not(target_arch="wasm32"))]
    pub fn new(bundle: &Bundle) -> Self {
        let pins: BTreeMap<String, Pin> = bundle.manifest["files"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, _)| name.starts_with("audio/"))
            .filter_map(|(name, _)| Some((name.clone(), bundle.pin(name)?.clone())))
            .collect();
        let reader = bundle.reader();
        let read = move |name: &str, limit: usize| {
            let pin = pins.get(name).filter(|p| p.bytes > 0).ok_or("Missing audio")?;
            if pin.bytes > limit as u64 {
                return Err(over_budget(format!("{} bytes, limit {limit}", pin.bytes)));
            }
            reader.read(name, pin)
        };
        Self { read: Arc::new(read), limits: bundle.manifest["audioLimits"].clone() }
    }
    /// The browser has already fetched and verified the requested files through the export manifest.
    pub fn resident(files: BTreeMap<String, Vec<u8>>, limits: Value) -> Self {
        Self { read: Arc::new(move |name, limit| {
            let data = files.get(name).filter(|b| !b.is_empty()).ok_or("Missing audio")?;
            if data.len() > limit {
                return Err(over_budget(format!("{} bytes, limit {limit}", data.len())));
            }
            Ok(data.clone())
        }), limits }
    }
    /// A limit the export does not state does not apply.
    fn allowance(&self) -> Allowance {
        let limit = |key: &str| self.limits[key].as_u64().map_or(usize::MAX, addressable_limit);
        Allowance {
            files: limit("files"),
            file: limit("fileBytes"),
            seconds: self.limits["seconds"].as_f64().filter(|&s| s >= 0.).unwrap_or(f64::INFINITY),
            decoded: limit("decodedBytes"),
            stream_file: limit("streamFileBytes"),
            streams: limit("streamBytes"),
        }
    }
    /// Bound sealed I/O before the codec is known. The loader then charges
    /// either its PCM or its stream allowance.
    pub fn sample_within(&self, id: &str, limit: usize) -> Result<Vec<u8>, String> {
        if !source_id(id) {
            return Err("Invalid audio asset identity".into());
        }
        let name = format!("audio/{id}.wav");
        (self.read)(&name, limit)
    }
}

/// A continuous sound the game has going, whether or not it can be heard.
pub struct Sustained {
    pub cue: String,
    pub instance: String,
    pub event: Value,
    pub tick: i64,
    /// Where it was last placed, and at which tick.
    at: Option<[f64; 3]>,
    since: i64,
    pub velocity: Option<[f64; 3]>,
    pub obstruction: Option<Value>,
}
impl Sustained {
    pub fn travel(&self, tick: i64) -> Option<[f64; 3]> {
        let v = self.velocity.unwrap_or_default();
        let seconds = (tick - self.since) as f64 / 60.;
        self.at.map(|at| std::array::from_fn(|i| (at[i] + v[i] * seconds).clamp(-REACH, REACH)))
    }
}

/// What the host keeps about one engine voice.
pub struct Meta {
    pub id: u64,
    pub name: String,
    pub bus: usize,
    pub level: f64,
    pub priority: f64,
    pub at: Option<[f64; 3]>,
    pub range: f64,
    pub looping: bool,
    pub score: bool,
    pub graph: Option<String>,
    pub until: f64,
    pub ending: bool,
    pub cursor: Option<Value>,
    pub start: f64,
    pub offset: f64,
    pub pitch: f64,
    pub order: i64,
    pub drift: f64,
    pub duck: bool,
    pub key: Option<String>,
}
impl Meta {
    pub fn new(id: u64, name: &str, bus: usize, level: f64) -> Self {
        Self {
            id,
            name: name.into(),
            bus,
            level,
            priority: 0.,
            at: None,
            range: 20.,
            looping: false,
            score: false,
            graph: None,
            until: f64::INFINITY,
            ending: false,
            cursor: None,
            start: 0.,
            offset: 0.,
            pitch: 1.,
            order: 0,
            drift: 0.,
            duck: false,
            key: None,
        }
    }
}

#[derive(Clone)]
pub struct Prefs(pub Value);
impl Prefs {
    pub fn sound(&self) -> bool {
        self.0["sound"] != false
    }
    fn level(&self, key: &str, default: f64) -> f64 {
        clamp(self.0[key].as_f64().unwrap_or(default), 0., 1.)
    }
}

/// File cues, tracked voices and looping beds accept the same recordings.
#[derive(Clone)]
pub enum Decoded {
    Clip(Arc<Clip>),
    Stream(Arc<Encoded>),
}
impl Decoded {
    fn load(bytes: &[u8], left: &mut Allowance) -> Result<Self, String> {
        let stream = stream_info(bytes)?;
        let limit = if stream.is_some() { left.stream() } else { left.pcm() };
        if bytes.len() > limit {
            return Err(over_budget(format!("{} bytes, limit {limit}", bytes.len())));
        }
        match stream {
            Some(stream) if stream.window > left.decoded => {
                Err(over_budget(format!("{} decoded bytes, {} left", stream.window, left.decoded)))
            }
            Some(stream) => {
                left.decoded -= stream.window;
                left.streams -= bytes.len();
                Ok(Self::Stream(Arc::new(stream)))
            }
            None => {
                let clip = decode_pcm(bytes, left.decoded, left.seconds)?;
                left.decoded -= clip.frames * clip.channels * 4;
                Ok(Self::Clip(Arc::new(clip)))
            }
        }
    }
    fn duration(&self) -> f64 {
        match self {
            Self::Clip(c) => c.duration(),
            Self::Stream(s) => s.frames as f64 / s.rate,
        }
    }
    fn generator(&self, offset: f64, pitch: f64, looping: bool) -> Generator {
        match self {
            Self::Clip(clip) => Generator::Clip { clip: clip.clone(), position: offset * clip.rate, pitch, looping },
            Self::Stream(stream) => {
                Generator::Stream { playhead: Playhead::new(stream.clone()), position: offset * stream.rate, pitch, looping }
            }
        }
    }
}

#[path = "audition_route.rs"]
mod audition_route;
pub(super) use audition_route::AuditionRoute;

pub struct Mixer {
    pub(super) route: Option<AuditionRoute>,
    /// The way to the mix. Away while a call changes it.
    desk: Option<Desk>,
    pub config: Value,
    pub prefs: Prefs,
    files: HashMap<String, Decoded>,
    loading: Option<Receiver<(String, Result<Decoded, String>)>>,
    pub errors: Vec<String>,
    pub active: Vec<Meta>,
    instances: BTreeMap<String, u64>,
    parked: BTreeMap<String, Value>,
    counters: Counters,
    offline: Option<Offline>,
    budget: (usize, usize),
    history: VecDeque<Value>,
    phase: String,
    pub tick: u32,
    tension: f64,
    seen: VecDeque<String>,
    last_cue: HashMap<String, i64>,
    ambient: Vec<Value>,
    music: Value,
    waiting: Vec<(Option<String>, Value, f64)>,
    /// The game starts a continuous sound once and expects it to last. These
    /// are the ones it has going, oldest first, and its parameters.
    sustained: Vec<Sustained>,
    parameters: BTreeMap<String, (Value, i64)>,
    /// The stream has missed some of that.
    lagging: bool,
    /// The phase a pause will return to.
    paused_from: Option<String>,
    pub graphs: Option<Graphs>,
    graph_load: Option<Receiver<Result<graphs::Prepared, String>>>,
    graph_failure: Option<String>,
    wants_graphs: bool,
    /// The sound config for a probe beside the game, once, when the
    /// graphs are ready and the bank places sounds in 3D.
    occlusion: Option<String>,
    pub running: bool,
    /// False while the device is paused, like a suspended audio context.
    pub live: bool,
    beds: Vec<(u64, f64, f64)>,
    score: Option<String>,
    step: f64,
    beat: u64,
    next: f64,
    pub camera: Option<Value>,
    /// What a cutscene does with the buses and, last, with all of them.
    gains: [f64; BUSES.len() + 1],
    /// When a tick is heard while no graphs keep that clock.
    ticks: Ticks,
    /// New captions, as text or by language, and how many milliseconds each stays. An empty one takes the last away.
    pub captions: Vec<(Value, f64)>,
    /// The named sound that the last caption came with.
    captioned: Option<String>,
    next_id: u64,
    library: Library,
}
/// How closely a mix that renders ahead of time kept to its events.
#[derive(Default)]
struct Offline {
    /// The tick that plays at `sample`.
    tick: i64,
    sample: i64,
    started: u64,
    late: u64,
    drift: u64,
}
#[derive(Default)]
pub struct Counters {
    pub scheduled: u64,
    pub dropped: u64,
    events: u64,
    late: u64,
    duplicates: u64,
    parkings: u64,
    promotions: u64,
    stolen: u64,
    realignments: u64,
}

impl Mixer {
    pub fn new(config: Value, prefs: Value, desk: Desk, library: Library, budgets: &Value) -> Self {
        let max_voices = world::audio::MAX_VOICES as f64;
        let limit = |key: &str, default: f64| {
            clamp(config["voiceLimits"][key].as_f64().unwrap_or(default), 1., max_voices) as usize
        };
        let ambient = match &config["ambient"] {
            Value::Array(list) => list.iter().map(options).collect(),
            other => vec![options(other)],
        };
        let wants_graphs = config["graphs"].as_object().is_some_and(|g| !g.is_empty());
        let mut this = Self {
            route: None,
            budget: (limit("tracked", 32.), limit("active", 44.)),
            music: options(&config["music"]),
            ambient,
            desk: Some(desk),
            prefs: Prefs(prefs),
            files: HashMap::new(),
            loading: None,
            errors: vec![],
            active: vec![],
            instances: BTreeMap::new(),
            parked: BTreeMap::new(),
            counters: Counters::default(),
            offline: None,
            history: VecDeque::new(),
            phase: "menu".into(),
            tick: 0,
            tension: 0.,
            seen: VecDeque::new(),
            last_cue: HashMap::new(),
            waiting: vec![],
            sustained: vec![],
            parameters: BTreeMap::new(),
            lagging: false,
            paused_from: None,
            graphs: None,
            graph_load: None,
            graph_failure: None,
            wants_graphs,
            occlusion: None,
            running: false,
            live: true,
            beds: vec![],
            score: None,
            step: 0.,
            beat: 0,
            next: 0.,
            camera: None,
            gains: [1.; BUSES.len() + 1],
            ticks: Ticks::default(),
            captions: vec![],
            captioned: None,
            next_id: 1,
            library,
            config,
        };
        if wants_graphs {
            let rate = this.desk.as_ref().map_or(48000., |d| d.rate);
            this.graph_load = Some(graphs::load(this.config.clone(), budgets, this.library.clone(), rate));
        }
        this.settings();
        this
    }
    pub fn error(&mut self, message: impl Into<String>) {
        if self.errors.len() < 16 {
            self.errors.push(message.into());
        }
    }
    pub(super) fn active_limit(&self) -> usize {
        self.budget.1
    }
    pub(super) fn wait_limit(&self) -> usize {
        self.budget.1.saturating_mul(4).max(128)
    }
    pub(super) fn seen_limit(&self) -> usize {
        self.budget.1.saturating_mul(16).max(768)
    }
    /// Decode every referenced file once, off the main thread.
    pub fn preload(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let mut ids: Vec<String> = vec![];
        let cues = self.config["cues"].as_object().into_iter().flatten().map(|(_, v)| options(v));
        for def in std::iter::once(self.music.clone()).chain(self.ambient.iter().cloned()).chain(cues) {
            if let Some(id) = def["file"].as_str().filter(|id| source_id(id) && !ids.iter().any(|i| i == id)) {
                ids.push(id.into());
            }
        }
        let library = self.library.clone();
        let mut left = library.allowance();
        if ids.len() > left.files {
            self.error(over_budget(format!("{} files past the limit of {}", ids.len() - left.files, left.files)));
            ids.truncate(left.files);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.loading = Some(rx);
        super::prepare(move || {
            for id in ids {
                let decoded = library
                    .sample_within(&id, left.pcm().max(left.stream()))
                    .and_then(|bytes| Decoded::load(&bytes, &mut left));
                if tx.send((id, decoded)).is_err() {
                    break;
                }
            }
        });
    }
    /// Take finished decodes and a finished graph bank. Called every frame.
    fn collect(&mut self, e: &mut Desk) {
        let mut restart = false;
        if let Some(rx) = &self.loading {
            let done: Vec<_> = rx.try_iter().collect();
            for (id, decoded) in done {
                match decoded {
                    Ok(decoded) => {
                        restart |= self.running && (self.music["file"] == id.as_str() || self.ambient.iter().any(|a| a["file"] == id.as_str()));
                        self.files.insert(id, decoded);
                    }
                    Err(reason) => self.error(format!("{id} · {reason}")),
                }
            }
        }
        if let Some(result) = self.graph_load.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.graph_load = None;
            match result {
                Ok(prepared) => {
                    let mut graphs = Graphs::new(prepared, e);
                    self.occlusion = graphs.occlusion.clone();
                    if self.running {
                        graphs.start_loops(self, e, e.now() + 0.009);
                        self.tension = -1.;
                    }
                    self.graphs = Some(graphs);
                    let waiting = std::mem::take(&mut self.waiting);
                    // Sounds missed while nothing was audible join with those that waited.
                    let joins = self.running && self.lagging;
                    if joins {
                        self.rejoin(e);
                    }
                    for (id, event, t) in &waiting {
                        if joins && id.as_deref().is_none_or(|id| self.sustains(id)) {
                            continue;
                        }
                        self.graph_play(e, id.as_deref(), event, *t, true);
                    }
                    if let Some(graphs) = self.graphs.as_mut().filter(|_| !waiting.is_empty()) {
                        graphs.settle(e);
                    }
                }
                Err(reason) => {
                    self.error(reason.clone());
                    self.graph_failure = Some(reason);
                    self.counters.dropped += self.waiting.len() as u64;
                    self.waiting.clear();
                }
            }
        }
        if restart {
            self.start_loops(e);
        }
        // A voice lives in the engine until its last source has ended.
        self.active.retain(|m| e.sounds(m.id));
        let active = &self.active;
        self.instances.retain(|_, id| active.iter().any(|m| m.id == *id));
    }
    fn with<T>(&mut self, f: impl FnOnce(&mut Self, &mut Desk) -> T) -> T {
        self.at_desk(|m, e| {
            m.collect(e);
            f(m, e)
        })
    }
    /// What `f` changes is heard at once, and nothing waits meanwhile.
    fn at_desk<T>(&mut self, f: impl FnOnce(&mut Self, &mut Desk) -> T) -> T {
        let mut e = self.desk.take().expect("the mixer is at its desk already");
        e.look();
        let out = f(self, &mut e);
        e.send();
        if e.stopped() && !self.errors.iter().any(|e| e == STOPPED) {
            self.errors.push(STOPPED.into());
        }
        self.desk = Some(e);
        out
    }
    fn usable(&self) -> bool {
        self.prefs.sound() && self.live
    }
    pub fn playing(&self) -> bool {
        self.phase == "playing" || self.phase == "replay"
    }
    pub fn settings(&mut self) {
        self.with(|m, e| {
            m.levels(e);
            if !m.prefs.sound() {
                m.stop(e, false);
            } else if m.playing() && m.live && !m.running {
                m.start_loops(e);
            }
        })
    }
    /// What the player has set, and on top of that what a cutscene does with the mix.
    fn levels(&self, e: &mut Desk) {
        let t = e.frame;
        let all = if self.prefs.sound() { self.prefs.level("volume", 0.76) * self.gains[BUSES.len()] } else { 0. };
        e.approach(Knob::Master, all as f32, t, 0.022);
        for (i, name) in BUSES.iter().enumerate() {
            e.approach(Knob::Bus(i), (self.prefs.level(name, 1.) * self.gains[i]) as f32, t, 0.04);
        }
    }
    /// Take over the gains of the picture. Says whether they have changed.
    fn mix(&mut self, gains: &Value) -> bool {
        let gain = |name: &str| clamp(gains[name].as_f64().unwrap_or(1.), 0., 4.);
        let new = std::array::from_fn(|i| gain(BUSES.get(i).copied().unwrap_or("master")));
        std::mem::replace(&mut self.gains, new) != new
    }
    pub fn scene(&mut self, phase: &str, tick: u32) {
        self.with(|m, e| {
            // Continuous sounds last through a pause, never into another run.
            let hold = phase == "paused" && (m.playing() || m.paused_from.is_some());
            let from = m.paused_from.take().unwrap_or_else(|| m.phase.clone());
            m.paused_from = hold.then_some(from);
            m.phase = phase.into();
            m.tick = tick;
            if !hold && (phase == "menu" || phase == "result" || tick == 0) {
                m.sustained.clear();
                m.parameters.clear();
                m.lagging = false;
            }
            if phase == "menu" || tick == 0 {
                m.seen.clear();
                m.last_cue.clear();
                if m.mix(&Value::Null) {
                    m.levels(e);
                }
            }
            m.stop(e, phase == "result");
            if m.playing() && m.usable() {
                m.start_loops(e);
            }
        })
    }
    /// The window went away. Silence everything and let the clock stop.
    pub fn suspend(&mut self) {
        self.with(|m, e| m.stop(e, false));
        self.live = false;
    }
    /// The player is back. Loops resume from the simulation clock.
    pub fn resume(&mut self) {
        self.live = true;
        self.with(|m, e| {
            if !m.running && m.playing() && m.prefs.sound() {
                m.start_loops(e);
            }
        })
    }
    fn meta(&mut self, id: u64) -> Option<&mut Meta> {
        self.active.iter_mut().find(|m| m.id == id)
    }
    fn stop(&mut self, e: &mut Desk, keep_tail: bool) {
        // Its sounds end now, not after what is already mixed.
        if std::mem::take(&mut self.running) {
            e.cut();
        }
        for id in std::mem::take(&mut self.instances).into_values() {
            self.stop_cursor(e, id);
        }
        self.parked.clear();
        self.ticks.reset();
        if let Some(g) = &mut self.graphs {
            g.reset(e);
        }
        self.waiting.clear();
        self.lagging |= !(self.sustained.is_empty() && self.parameters.is_empty());
        if !keep_tail {
            let t = e.frame;
            e.cancel(Knob::Duck, t);
            e.approach(Knob::Duck, 1., t, 0.09);
        }
        let ids: Vec<u64> = self
            .active
            .iter()
            .filter(|v| (BUSES[v.bus] != "ui" || v.graph.is_some()) && (!keep_tail || v.looping || v.score))
            .map(|v| v.id)
            .collect();
        for id in ids {
            self.release(e, id, 0.);
        }
    }
    pub fn release(&mut self, e: &mut Desk, id: u64, at: f64) {
        let Some(meta) = self.meta(id).filter(|m| !m.ending) else {
            return;
        };
        meta.ending = true;
        e.release(id, e.at(at));
    }
    fn locate(&self, e: &mut Desk, id: u64, smooth: f32) {
        let Some(meta) = self.active.iter().find(|m| m.id == id) else {
            return;
        };
        let p = spatial(meta.at, self.camera.as_ref(), meta.range);
        let (t, rate) = (e.frame, e.rate);
        e.approach(Knob::Gain(id), (meta.level * p.gain) as f32, t, smooth);
        e.approach(Knob::Pan(id), p.pan as f32, t, smooth);
        e.approach(Knob::Cutoff(id), p.hz.min(rate * 0.48) as f32, t, smooth);
    }
    /// Open a voice on a bus, stealing a quieter one when the mix is full.
    pub fn voice(&mut self, e: &mut Desk, mut meta: Meta) -> Option<u64> {
        let limit = self.budget.1;
        if self.active.len() >= limit {
            if self.active.len() >= limit + 8 {
                self.counters.dropped += 1;
                return None;
            }
            let live: Vec<&Meta> = self.active.iter().filter(|v| !v.ending).collect();
            if live.len() >= limit {
                let victim = live
                    .iter()
                    .filter(|v| v.priority < meta.priority)
                    .min_by(|a, b| a.priority.total_cmp(&b.priority))
                    .map(|v| v.id);
                let Some(victim) = victim else {
                    self.counters.dropped += 1;
                    return None;
                };
                self.release(e, victim, 0.);
                self.counters.stolen += 1;
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        meta.id = id;
        let placed = spatial(meta.at, self.camera.as_ref(), meta.range);
        e.start(Voice {
            id,
            bus: meta.bus,
            gain: super::dsp::Param::new(0.),
            placement: meta.at.map(|_| Placement::new(placed.pan as f32, placed.hz.min(e.rate * 0.48) as f32)),
            sources: vec![],
        });
        let smooth = if meta.looping { 0.19 } else { 0.001 };
        let initial = (meta.level * placed.gain) as f32;
        self.active.push(meta);
        if self.offline.is_some() {
            // A film cue begins at its authored level, irrespective of where
            // within the current device block the first sample falls.
            e.set(Knob::Gain(id), initial, e.frame);
        } else {
            self.locate(e, id, smooth);
        }
        Some(id)
    }
    /// One synthesized layer of a preset, a custom cue or a score step.
    fn layer(&self, e: &mut Desk, id: u64, a: &Layer, time: f64, pitch: f64) {
        let t = time + clamp(a.start, 0., 5.);
        let length = clamp(a.duration, 0.018, 300.);
        let limit = (e.rate * 0.48).min(16400.);
        let hz = clamp(a.hz * pitch, 19., limit);
        let end = clamp(a.end * pitch, 19., limit);
        let attack = clamp(a.attack, 0.001, length * 0.88);
        let generator = if a.wave == "noise" {
            let offset = (self.counters.scheduled as f64 * 0.193 + hz * 0.013) % e.noise_seconds();
            Generator::Noise {
                position: (offset * e.rate) as usize,
                filter: Default::default(),
                q: clamp(a.q, 0.12, 12.) as f32,
            }
        } else {
            Generator::Tone { wave: Wave::named(a.wave), phase: 0. }
        };
        let mut source = Source::new(generator, e.at(t));
        source.hz = (hz as f32, end as f32);
        source.sweep = length * 0.81;
        source.envelope = Some(Envelope { attack, peak: clamp(a.gain, 0., 1.) as f32, decay: (length - attack) / 5.7 });
        source.pan = clamp(a.pan, -1., 1.) as f32;
        source.stop = Some(e.at(t + length + 0.024));
        e.add(id, source);
    }
    pub fn file(&self, e: &mut Desk, id: u64, file: &Decoded, time: f64, pitch: f64, looping: bool) {
        // Looping beds join the simulation clock. One-shots start at frame zero.
        let elapsed = self.tick as f64 / 60. * pitch;
        let offset = match file {
            _ if !looping => 0.,
            Decoded::Clip(c) => elapsed % c.duration(),
            Decoded::Stream(s) => ((elapsed * s.rate).floor() % s.frames as f64) / s.rate,
        };
        let mut source = Source::new(file.generator(offset, pitch, looping), e.at(time));
        source.follows = looping;
        e.add(id, source);
    }
    fn texture(&self, e: &mut Desk, id: u64, parts: &[tables::Bed], t: f64) {
        for (i, &(kind, hz, level, pan, speed, depth)) in parts.iter().enumerate() {
            let generator = if kind == "noise" {
                let offset = (0.53 * i as f64 + self.tick as f64 / 60.) % e.noise_seconds();
                Generator::Noise { position: (offset * e.rate) as usize, filter: Default::default(), q: 0.841 }
            } else {
                Generator::Tone { wave: Wave::named(kind), phase: 0. }
            };
            let mut source = Source::new(generator, e.at(t));
            source.hz = (hz as f32, hz as f32);
            source.level = level as f32;
            source.wobble = Some((speed as f32, depth as f32));
            source.pan = pan as f32;
            e.add(id, source);
        }
    }
    pub fn duck(e: &mut Desk, level: f64, t: f64, back: f64) {
        let at = e.at(t);
        e.cancel(Knob::Duck, at);
        e.approach(Knob::Duck, level as f32, at, 0.036);
        if back.is_finite() {
            let at = e.at(back);
            e.approach(Knob::Duck, 1., at, 0.285);
        }
    }
    fn remember(&mut self, row: Value) {
        if let (Some(o), Some(began), Some(tick)) = (&mut self.offline, row["clockSample"].as_f64(), row["tick"].as_i64()) {
            let asked = o.sample + (tick - o.tick) * 800 + row["offsetSamples"].as_i64().unwrap_or(0);
            let error = began as i64 - asked;
            o.started += 1;
            o.late += u64::from(error > 1);
            o.drift = o.drift.max(error.unsigned_abs());
        }
        if self.history.len() >= 48 {
            self.history.pop_front();
        }
        self.history.push_back(row);
    }
    fn definition(&self, cue: &str) -> Value {
        match self.graphs.as_ref().and_then(|g| g.binding(cue)) {
            Some(binding) => binding.clone(),
            None => options(&self.config["cues"][cue]),
        }
    }
    fn priority(def: &Value, bus: usize) -> f64 {
        clamp(def["priority"].as_f64().unwrap_or(match BUSES[bus] { "dialogue" => 3., "ui" => 2., _ => 1. }), 0., 5.)
    }
    /// A named voice follows the last authoritative game snapshot.
    /// Rewinding, muting and correction do not issue gameplay events.
    fn cursor_voice(&mut self, e: &mut Desk, row: &Value, t: f64) -> Option<u64> {
        if row["playing"] != true || !self.usable() {
            return None;
        }
        let cue = row["cue"].as_str()?;
        let def = self.definition(cue);
        let graph = def["graph"].as_str().map(String::from);
        let clip = match &graph {
            Some(g) => Decoded::Clip(self.graphs.as_ref()?.clip(g)?),
            None => self.files.get(def["file"].as_str()?)?.clone(),
        };
        let rate = row["rate"].as_f64()?;
        let offset = (row["sourceSample"].as_f64()? + row["sourceFraction"].as_f64().unwrap_or(0.)) / row["sourceRate"].as_f64()?;
        if !(offset >= 0. && offset < clip.duration() && rate > 0.) {
            return None;
        }
        let bus = bus_index(&row["bus"]).or(bus_index(&def["bus"])).unwrap_or(2);
        let priority = Self::priority(&def, bus);
        if graph.is_some() && !Graphs::reserve(self, e, priority, t, cue) {
            return None;
        }
        let scale = if graph.is_some() { self.graphs.as_ref().map_or(1., |g| g.bus_gain(bus)) } else { 1. };
        let gain = clamp(row["gain"].as_f64().unwrap_or(1.) * def["gain"].as_f64().unwrap_or(1.), 0., 3.) * scale;
        let looping = row["loop"] == true;
        let end = if looping { f64::INFINITY } else { t + (clip.duration() - offset) / rate };
        let at = vector(&row["at"]);
        let mut meta = Meta::new(0, cue, bus, gain);
        meta.at = at;
        meta.range = clamp(def["range"].as_f64().unwrap_or(20.), 0.1, 1_000_000.);
        meta.priority = priority;
        meta.graph = graph.clone();
        meta.until = end;
        meta.cursor = Some(row.clone());
        meta.start = t;
        meta.offset = offset;
        meta.pitch = rate;
        meta.order = self.counters.scheduled as i64;
        let id = self.voice(e, meta)?;
        if at.is_none() {
            e.cancel(Knob::Gain(id), 0);
            e.set(Knob::Gain(id), gain as f32, e.frame.max((t * e.rate).round() as u64));
        }
        let mut source = Source::new(clip.generator(offset, rate, looping), e.at(t));
        source.follows = true;
        e.add(id, source);
        if BUSES[bus] == "dialogue" || def["duck"] == true {
            if let Some(m) = self.meta(id) {
                m.duck = true;
            }
            let level = if graph.is_some() { self.graphs.as_ref().map_or(0.34, |g| g.duck()) } else { 0.34 };
            Self::duck(e, level, t, end);
        }
        self.counters.scheduled += 1;
        self.remember(json!({"cue":cue,"bus":BUSES[bus],"time":t,"tick":row["tick"],"gain":gain,"pitch":rate,"file":def["file"],"graph":graph,
            "instance":row["instance"],"generation":row["generation"],"revision":row["revision"],
            "sourceSample":row["sourceSample"],"sourceFraction":row["sourceFraction"],"duration":if end.is_finite(){json!(end-t)}else{Value::Null}}));
        Some(id)
    }
    fn stop_cursor(&mut self, e: &mut Desk, id: u64) {
        let now = e.frame;
        if self.meta(id).is_some_and(|m| m.duck) {
            e.cancel(Knob::Duck, now);
            e.approach(Knob::Duck, 1., now, 0.09);
        }
        // A seek replaces the old voice with no overlap or one-shot tail.
        e.remove(id);
        self.active.retain(|m| m.id != id);
    }
    fn sync_cursors(&mut self, e: &mut Desk, rows: Option<&Map<String, Value>>, now: f64) {
        // A virtual voice keeps advancing in the same source clock as an
        // audible one. Re-enter the mix at that exact position when a slot opens.
        let previous = std::mem::take(&mut self.parked);
        let empty = Map::new();
        let table = rows.unwrap_or(&empty);
        let rank = |m: &Self, id: &str| {
            let r = &table[id];
            let def = m.definition(r["cue"].as_str().unwrap_or_default());
            let bus = bus_index(&r["bus"]).or(bus_index(&def["bus"])).unwrap_or(2);
            Self::priority(&def, bus)
        };
        let mut ordered: Vec<(&String, f64)> = table
            .iter()
            .filter(|(id, r)| r["playing"] == true && r["instance"] == id.as_str())
            .map(|(id, _)| (id, rank(self, id)))
            .collect();
        ordered.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        let admitted = self.budget.0.min(self.budget.1).min(ordered.len());
        for (id, priority) in &ordered[admitted..] {
            let r = &table[*id];
            self.parked.insert((*id).clone(), json!({"id":id,"cue":r["cue"],"generation":r["generation"],"priority":priority,"sourceSample":r["sourceSample"],"tick":r["tick"]}));
            if previous.get(*id).map(|p| &p["generation"]) != Some(&r["generation"]) {
                self.counters.parkings += 1;
            }
        }
        for (key, id) in self.instances.clone() {
            let b = table.get(&key);
            let keep = (|| {
                let b = b?;
                let v = self.active.iter().find(|m| m.id == id)?;
                let a = v.cursor.as_ref()?;
                let same = ["generation", "revision", "cue", "rate", "loop", "bus", "gain", "at"].iter().all(|k| a[*k] == b[*k]);
                if self.parked.contains_key(&key) || b["playing"] != true || v.ending || !same || a["tick"].as_f64()? > b["tick"].as_f64()? {
                    return None;
                }
                let source_rate = b["sourceRate"].as_f64()?;
                let duration = b["frames"].as_f64()? / source_rate;
                let target = (b["sourceSample"].as_f64()? + b["sourceFraction"].as_f64().unwrap_or(0.)) / source_rate;
                let delta = v.offset + (now - v.start).max(0.) * v.pitch - target;
                let looping = b["loop"] == true;
                let wrap = |x: f64| if looping { x - duration * (x / duration).round() } else { x };
                let drift = wrap(delta) / v.pitch;
                let moved = wrap(v.offset + (b["tick"].as_f64()? - a["tick"].as_f64()?) / 60. * v.pitch - target);
                Some((drift, moved.abs() * source_rate < 0.5 && drift.abs() < 1. / 30.))
            })();
            match keep {
                Some((drift, true)) => {
                    if let Some(m) = self.meta(id) {
                        m.drift = drift;
                    }
                    continue;
                }
                Some((_, false)) => self.counters.realignments += 1,
                None => {}
            }
            self.stop_cursor(e, id);
            self.instances.remove(&key);
        }
        for (id, _) in &ordered[..admitted] {
            let row = &table[*id];
            if !self.instances.contains_key(*id) {
                if let Some(voice) = self.cursor_voice(e, row, now) {
                    if previous.get(*id).map(|p| &p["generation"]) == Some(&row["generation"]) {
                        self.counters.promotions += 1;
                    }
                    self.instances.insert((*id).clone(), voice);
                }
            }
        }
    }
    fn graph_play(&mut self, e: &mut Desk, id: Option<&str>, event: &Value, when: f64, startup: bool) {
        if id.is_none() {
            if let Some(route) = &mut self.route {
                route.push(None, event, when);
            }
        }
        let Some(mut graphs) = self.graphs.take() else {
            return;
        };
        if startup && id.is_some_and(|id| !graphs.is_live(id)) && e.now() > when + 0.2 {
            graphs.drop_cue(self, id.unwrap_or_default(), "startupLate", event["tick"].as_u64().unwrap_or(self.tick as u64), true, None);
        } else {
            let age = if self.offline.is_some() { event["sourceElapsed"].as_u64() } else { None };
            graphs.play(self, e, id, event, when, age);
        }
        self.graphs = Some(graphs);
    }
    fn sustains(&self, id: &str) -> bool {
        let graph = match self.config["cues"].get(id) {
            Some(def) => def["graph"].as_str().unwrap_or_default(),
            None => id,
        };
        self.config["graphs"][graph]["continuous"] == true
    }
    /// Follow one start, stop, move or parameter of the game's continuous sounds.
    fn track(&mut self, cue: Option<&str>, event: &Value) {
        let tick = event["tick"].as_i64().unwrap_or(self.tick as i64);
        let (at, velocity) = (vector(&event["at"]), vector(&event["velocity"]));
        if let Some(cue) = cue {
            let instance = event["instance"].as_str().unwrap_or(cue).to_string();
            self.sustained.retain(|s| s.instance != instance);
            if self.sustained.len() >= world::audio::MAX_VOICES {
                self.sustained.remove(0);
            }
            self.sustained.push(Sustained { cue: cue.into(), instance, event: event.clone(), tick, at, since: tick, velocity, obstruction: None });
        } else if let Some(id) = event["stop"].as_str() {
            self.sustained.retain(|s| s.instance != id);
        } else if let Some(name) = event["parameter"].as_str() {
            if self.config["parameters"].get(name).is_some() {
                self.parameters.insert(name.into(), (event["value"].clone(), tick));
            }
        } else if let Some(s) = self.sustained.iter_mut().find(|s| s.at.is_some() && event["move"] == s.instance.as_str()) {
            s.at = at.or(s.travel(tick));
            s.velocity = velocity;
            s.since = tick;
        }
        self.lagging |= !self.usable() || (self.graphs.is_none() && self.waiting.len() >= self.wait_limit());
    }
    /// Bring the stream up to date with what it missed. Each sound joins where
    /// the game has it now. One-shot cues that were missed stay missed.
    fn rejoin(&mut self, e: &mut Desk) {
        if !self.lagging {
            return;
        }
        let Some(mut graphs) = self.graphs.take() else {
            return;
        };
        self.lagging = false;
        let (sounds, parameters) = (std::mem::take(&mut self.sustained), std::mem::take(&mut self.parameters));
        graphs.rejoin(self, e, &sounds, &parameters);
        (self.sustained, self.parameters, self.graphs) = (sounds, parameters, Some(graphs));
    }
    /// Show the caption of a cue, if it has one. `sound` is its name if it can be stopped.
    fn caption(&mut self, def: &Value, sound: Option<&str>) {
        let caption = &def["caption"];
        if caption.is_object() || caption.as_str().is_some_and(|text| !text.is_empty()) {
            self.captions.push((caption.clone(), def["captionMs"].as_f64().unwrap_or(2000.)));
            self.captioned = sound.map(str::to_owned);
        }
    }
    /// Play a cue by name from the UI or from a simulation event.
    pub fn play(&mut self, id: &str, event: &Value) {
        self.with(|m, e| m.play_at(e, id, event, 0.))
    }
    fn play_at(&mut self, e: &mut Desk, id: &str, event: &Value, when: f64) {
        let def = options(match self.config["cues"].get(id) {
            Some(def) => def,
            None => &Value::Null,
        });
        let def = if self.config["cues"].get(id).is_some() { def } else { json!({"preset":id}) };
        self.caption(&def, None);
        if let Some(route) = &mut self.route {
            if route.cue == id {
                route.push(Some(id), event, when);
                return;
            }
        }
        if self.wants_graphs && self.sustains(id) {
            self.track(Some(id), event);
        }
        if !self.usable() {
            return;
        }
        if self.wants_graphs && (def["graph"].is_string() || self.config["graphs"].get(id).is_some()) {
            if self.graphs.is_some() {
                self.graph_play(e, Some(id), event, when, false);
            } else if self.graph_failure.is_some() || self.waiting.len() >= self.wait_limit() {
                self.counters.dropped += 1;
            } else {
                self.waiting.push((Some(id.into()), event.clone(), if when > 0. { when } else { e.now() }));
            }
            return;
        }
        let preset = def["preset"].as_str().unwrap_or(id);
        let layers: Vec<Layer> = match def["layers"].as_array() {
            Some(list) => list.iter().filter(|a| a.is_object()).take(64).map(custom_layer).collect(),
            None => tables::preset(preset).unwrap_or_default().into_iter().take(64).collect(),
        };
        let clip = def["file"].as_str().and_then(|f| self.files.get(f)).cloned();
        if layers.is_empty() && clip.is_none() {
            self.counters.dropped += 1;
            return;
        }
        let bus = bus_index(&event["bus"]).or(bus_index(&def["bus"])).unwrap_or(2);
        let gain = clamp(event["gain"].as_f64().unwrap_or(1.) * def["gain"].as_f64().unwrap_or(1.), 0., 3.);
        let priority = match event["priority"].as_f64() {
            Some(p) => clamp(p, 0., 5.),
            None => Self::priority(&def, bus),
        };
        let offset = match &event["offsetSamples"] {
            Value::Null => 0,
            v => match v.as_u64().filter(|o| *o < 800) {
                Some(o) => o,
                None => {
                    self.counters.dropped += 1;
                    return;
                }
            },
        };
        // Graph and file layers share a simulation epoch.
        let now = e.now();
        let requested = when + offset as f64 / 48000.;
        let mut t = if self.offline.is_some() { requested } else { (now + 0.002).max(requested) };
        if let (Some(_), Some(tick)) = (event["clockTick"].as_u64(), event["tick"].as_i64()) {
            if let Some(g) = &mut self.graphs {
                t = g.time(e, event, when);
            } else if let Some(start) = self.ticks.time(tick, e.soon(), true) {
                t = ((now + 0.002).max(start + offset as f64 / 48000.) * 48000.).round() / 48000.;
            }
        }
        let mut meta = Meta::new(0, id, bus, gain);
        meta.at = vector(&event["at"]);
        meta.range = clamp(event["range"].as_f64().or(def["range"].as_f64()).unwrap_or(20.), 0.1, 1_000_000.);
        meta.priority = priority;
        let Some(voice) = self.voice(e, meta) else {
            return;
        };
        let pitch = clamp(event["pitch"].as_f64().unwrap_or(1.) * def["pitch"].as_f64().unwrap_or(1.), 0.22, 4.);
        match &clip {
            Some(clip) => self.file(e, voice, clip, t, pitch, false),
            None => layers.iter().for_each(|a| self.layer(e, voice, a, t, pitch)),
        }
        if BUSES[bus] == "dialogue" || def["duck"] == true {
            Self::duck(e, 0.34, t, t + clip.as_ref().map_or(0.69, |c| c.duration() / pitch));
        }
        self.counters.scheduled += 1;
        let tick = event["tick"].as_u64().unwrap_or(self.tick as u64);
        let pan = spatial(vector(&event["at"]), self.camera.as_ref(), 20.).pan;
        self.remember(json!({"cue":id,"bus":BUSES[bus],"time":t,"tick":tick,"gain":gain,"pitch":pitch,"priority":priority,
            "offsetSamples":offset,"clockSample":(t*48000.).round(),"eventSample":tick*800+offset,"pan":pan,
            "file":if clip.is_some(){def["file"].clone()}else{Value::Null}}));
    }
    /// The game went to `tick` by a load, a seek or a new run, and `events`
    /// is all that happened before. Nothing of it sounds again, and what the
    /// game does from here is new, even where it has been before. Continuous
    /// sounds join where the game now has them.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn jump(&mut self, events: &[Value], tick: u32, acoustics: &Value) {
        self.with(|m, e| m.go(e, events, tick, acoustics))
    }
    fn go(&mut self, e: &mut Desk, events: &[Value], tick: u32, acoustics: &Value) {
        let m = self;
        {
            let tracked = !(m.sustained.is_empty() && m.parameters.is_empty());
            e.cut();
            m.tick = tick;
            m.seen.clear();
            m.last_cue.clear();
            m.ticks.reset();
            if let Some(g) = &mut m.graphs {
                g.ticks.reset();
                g.forget();
            }
            m.sustained.clear();
            m.parameters.clear();
            m.route(e, events, tick, acoustics, true);
            let at = e.now() + SOON;
            m.acoustics(e, acoustics, at);
            m.lagging = tracked || !(m.sustained.is_empty() && m.parameters.is_empty());
            if m.running {
                m.rejoin(e);
            }
        }
    }
    /// Route one batch of simulation events to cues at their own ticks.
    /// `acoustics` is what a probe beside the game measured with these
    /// events. A sound that starts here takes its row along, so a wall
    /// muffles it from its first sample.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn events(&mut self, events: &[Value], tick: u32, acoustics: &Value) {
        self.with(|m, e| m.happen(e, events, tick, acoustics))
    }
    fn happen(&mut self, e: &mut Desk, events: &[Value], tick: u32, acoustics: &Value) {
        self.route(e, events, tick, acoustics, false);
        let at = e.now() + SOON;
        self.acoustics(e, acoustics, at);
    }
    /// The game's state at `tick` and what happened since the last one, or
    /// all that ever happened after a jump. It reaches the mix as one, so
    /// a sound never meets the listener of an earlier state.
    pub fn state(&mut self, tick: u32, state: &Value, events: &[Value], all: bool, acoustics: &Value) {
        self.with(|m, e| {
            if all {
                m.go(e, events, tick, acoustics);
            }
            m.follow(e, tick, state);
            if !all {
                m.happen(e, events, tick, acoustics);
            }
        })
    }
    /// Events that are `past` only set what goes on.
    fn route(&mut self, e: &mut Desk, events: &[Value], tick: u32, acoustics: &Value, past: bool) {
        let now = e.now();
        let tick = tick as i64;
        if !past && self.live {
            let oldest = events.iter().filter_map(|ev| ev["tick"].as_i64()).min();
            self.graphs.as_mut().map_or(&mut self.ticks, |g| &mut g.ticks).batch(tick, oldest, e.soon());
        }
        if let (Some(g), true) = (&mut self.graphs, self.running && self.prefs.sound()) {
            g.place(e, acoustics, None);
        }
        for (i, ev) in events.iter().enumerate() {
            let kind = ev["kind"].as_str().unwrap_or_default();
            let mapping = self.config["events"].get(kind).cloned();
            if kind != "audio" && mapping.is_none() {
                continue;
            }
            let event_tick = ev["tick"].as_i64().unwrap_or(tick);
            if !past {
                self.counters.events += 1;
                let id = match ev["id"].as_str() {
                    Some(id) => id.to_string(),
                    None => format!("{event_tick}/{i}/{kind}/{}", match &ev["detail"] { Value::String(s) => s.clone(), other => other.to_string() }),
                };
                if self.seen.contains(&id) {
                    self.counters.duplicates += 1;
                    continue;
                }
                if self.seen.len() >= self.seen_limit() {
                    self.seen.pop_front();
                }
                self.seen.push_back(id);
            }
            let data = match (&mapping, &ev["detail"]) {
                (Some(mapping), _) if kind != "audio" => mapping.clone(),
                (_, Value::String(text)) => match serde_json::from_str::<Value>(text) {
                    Ok(v) => v,
                    Err(_) => {
                        self.counters.dropped += 1;
                        continue;
                    }
                },
                (_, other) => other.clone(),
            };
            if let Some(min) = mapping.as_ref().and_then(|m| m["minTicks"].as_f64()) {
                let last = self.last_cue.get(kind).copied();
                if last.is_some_and(|last| event_tick >= last && ((event_tick - last) as f64) < min) {
                    continue;
                }
                self.last_cue.insert(kind.into(), event_tick);
            }
            let truthy = |v: &Value| !(v.is_null() || *v == false || *v == 0 || *v == "");
            if truthy(&data["parameter"]) || truthy(&data["stop"]) || truthy(&data["move"]) {
                if !self.wants_graphs {
                    continue;
                }
                let mut control = data.clone();
                control["tick"] = json!(event_tick);
                control["clockTick"] = json!(tick);
                self.track(None, &control);
                if past || !self.usable() {
                    continue;
                }
                if self.graphs.is_some() {
                    self.graph_play(e, None, &control, now, false);
                } else if self.graph_failure.is_some() || self.waiting.len() >= self.wait_limit() {
                    self.counters.dropped += 1;
                } else {
                    self.waiting.push((None, control, now));
                }
                continue;
            }
            let Some(cue) = data["cue"].as_str().filter(|c| source_id(c)) else {
                self.counters.dropped += 1;
                continue;
            };
            if past && (truthy(&data["cursor"]) || !self.wants_graphs || !self.sustains(cue)) {
                continue;
            }
            if truthy(&data["cursor"]) {
                let def = &self.config["cues"][cue];
                let sound = data["cursor"]["instance"].as_str();
                if data["action"] == "play" {
                    let def = def.clone();
                    self.caption(&def, sound);
                } else if data["action"] == "stop" && sound.is_some() && self.captioned.as_deref() == sound {
                    // Nobody says it any more.
                    self.captioned = None;
                    self.captions.push((json!(""), 0.));
                }
                continue;
            }
            let delta = (event_tick - tick) as f64 / 60.;
            if !past && delta < -0.2 && (self.usable() || !self.sustains(cue)) {
                self.counters.late += 1;
                if let Some(mut g) = self.graphs.take() {
                    g.late(self, cue, event_tick.max(0) as u64);
                    self.graphs = Some(g);
                }
                continue;
            }
            let mut event = data.clone();
            event["tick"] = json!(event_tick);
            event["clockTick"] = json!(tick);
            // The name a probe beside the game gave this positional sound.
            match ev.get("voice").filter(|v| !v.is_null()) {
                Some(voice) => event["voice"] = voice.clone(),
                None => {
                    event.as_object_mut().map(|o| o.remove("voice"));
                }
            }
            let cue = cue.to_string();
            if past {
                self.track(Some(&cue), &event);
                continue;
            }
            let name = event["voice"].as_str().or(event["instance"].as_str()).unwrap_or(&cue);
            let measured = acoustics.as_array().into_iter().flatten().find(|row| row["voice"] == name);
            let obstruction = measured.map_or(Value::Null, |row| row["obstruction"].clone());
            event["obstruction"] = obstruction;
            self.play_at(e, &cue, &event, now + clamp(0.026 + delta, 0.003, 0.26));
        }
    }
    fn start_loops(&mut self, e: &mut Desk) {
        let ids: Vec<u64> = self.active.iter().filter(|v| (v.looping && v.cursor.is_none()) || v.score).map(|v| v.id).collect();
        for id in ids {
            self.release(e, id, 0.);
        }
        let t = e.now() + 0.009;
        self.running = true;
        self.beds.clear();
        if let Some(mut g) = self.graphs.take() {
            g.start_loops(self, e, t);
            self.graphs = Some(g);
        }
        self.tension = -1.;
        let beds: Vec<(Value, bool)> = self.ambient.iter().map(|a| (a.clone(), false)).chain([(self.music.clone(), true)]).collect();
        for (a, music) in beds {
            let clip = a["file"].as_str().and_then(|f| self.files.get(f)).cloned();
            let texture = if music { None } else { a["preset"].as_str().and_then(tables::texture) };
            if clip.is_none() && texture.is_none() {
                continue;
            }
            let level = clamp(a["gain"].as_f64().unwrap_or(1.), 0., 2.);
            let name = a["file"].as_str().or(a["preset"].as_str()).unwrap_or_default();
            let mut meta = Meta::new(0, name, if music { 0 } else { 1 }, level);
            meta.priority = 5.;
            meta.looping = true;
            let Some(id) = self.voice(e, meta) else {
                continue;
            };
            let pitch = clamp(a["pitch"].as_f64().unwrap_or(1.), 0.4, 2.);
            match (&clip, texture) {
                (Some(clip), _) => self.file(e, id, clip, t, pitch, true),
                (None, Some(parts)) => self.texture(e, id, parts, t),
                _ => {}
            }
            let rise = clamp(a["rise"].as_f64().unwrap_or(if a["preset"] == "crowd" { 1.6 } else { 0.38 }), -1., 3.);
            self.beds.push((id, level, rise));
        }
        let style = self.music["preset"].as_str().filter(|p| tables::score(p).is_some());
        let has_file = self.music["file"].as_str().is_some_and(|f| self.files.contains_key(f));
        self.score = if has_file { None } else { style.map(String::from) };
        if let Some(style) = &self.score {
            let bpm = self.music["bpm"].as_f64().unwrap_or(tables::score(style).map_or(100., |s| s.bpm));
            self.step = 30. / clamp(bpm, 10., 600.);
            let seconds = self.tick as f64 / 60.;
            self.beat = (seconds / self.step).ceil() as u64;
            self.next = t + self.beat as f64 * self.step - seconds;
        }
        self.rejoin(e);
    }
    pub fn add_bed(&mut self, id: u64, level: f64, rise: f64) {
        self.beds.push((id, level, rise));
    }
    /// Follow the latest published state: listener, tension, named voices
    /// and the next steps of a built-in score.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn update(&mut self, tick: u32, state: &Value) {
        self.with(|m, e| m.follow(e, tick, state))
    }
    fn follow(&mut self, e: &mut Desk, tick: u32, state: &Value) {
        let m = self;
        {
            m.tick = tick;
            m.camera = match &state["camera"] {
                Value::Null => None,
                camera => Some(heard(camera, &state["soundFrame"])),
            };
            if m.mix(&state["camera"]["gains"]) {
                m.levels(e);
            }
            let tension = unit(state["tension"].as_f64());
            if !m.running || !m.live {
                return;
            }
            let t = e.now();
            let rows = state["soundCursors"].as_object();
            if rows.is_some() || !m.instances.is_empty() || !m.parked.is_empty() {
                m.sync_cursors(e, rows, t);
            }
            if m.tension != tension {
                for &(id, level, rise) in &m.beds {
                    e.approach(Knob::Gain(id), (level * (1. + tension * rise)) as f32, e.frame, 0.31);
                }
                m.tension = tension;
            }
            if let Some(g) = &mut m.graphs {
                g.listener(e, m.camera.as_ref(), t);
            }
            let placed: Vec<u64> = m.active.iter().filter(|v| v.at.is_some() && !v.ending).map(|v| v.id).collect();
            for id in placed {
                m.locate(e, id, 0.038);
            }
            let Some(style) = m.score.clone() else {
                return;
            };
            if m.next < t - 0.11 {
                m.next = t + 0.011;
                m.counters.late += 1;
            }
            while m.next < t + 0.16 {
                let transpose = clamp(m.music["transpose"].as_f64().unwrap_or(0.), -24., 24.);
                let layers = tables::score_step(&style, m.beat, tension, transpose);
                if !layers.is_empty() {
                    let mut meta = Meta::new(0, &style, 0, clamp(m.music["gain"].as_f64().unwrap_or(1.), 0., 2.));
                    meta.score = true;
                    if let Some(id) = m.voice(e, meta) {
                        let at = (t + 0.003).max(m.next);
                        layers.iter().for_each(|layer| m.layer(e, id, layer, at, 1.));
                    }
                }
                m.beat += 1;
                m.next += m.step;
            }
        }
    }
    /// The config to open an `Occlusion` with, handed out once.
    pub fn take_occlusion(&mut self) -> Option<String> {
        self.occlusion.take()
    }
    /// What that probe measured since the last update, heard from `at` on.
    fn acoustics(&mut self, e: &mut Desk, rows: &Value, at: f64) {
        for row in rows.as_array().into_iter().flatten() {
            if let Some(s) = self.sustained.iter_mut().find(|s| row["voice"] == s.event["voice"].as_str().unwrap_or(&s.instance)) {
                s.obstruction = Some(row["obstruction"].clone());
            }
        }
        if let (true, Some(g)) = (self.running && self.prefs.sound(), &self.graphs) {
            g.obstruct(e, rows, at);
        }
    }
    pub fn counters(&mut self) -> &mut Counters {
        &mut self.counters
    }
    pub fn log(&mut self, row: Value) {
        self.remember(row);
    }
    /// Block until all preloaded audio files and compiled sound graphs finish loading.
    pub fn wait_ready(&mut self) -> Result<(), String> {
        self.at_desk(|m, e| m.ready(e, true))
    }
    pub(super) fn finish_loading(&mut self) -> Result<(), String> {
        self.at_desk(|m, e| m.ready(e, false))
    }
    fn ready(&mut self, e: &mut Desk, offline: bool) -> Result<(), String> {
        if let Some(rx) = self.loading.take() {
            for (id, decoded) in rx {
                match decoded {
                    Ok(decoded) => {
                        self.files.insert(id, decoded);
                    }
                    Err(reason) => self.error(format!("{id} · {reason}")),
                }
            }
        }
        if let Some(rx) = self.graph_load.take() {
            match rx.recv() {
                Ok(Ok(prepared)) => {
                    let mut graphs = Graphs::new(prepared, e);
                    if offline { graphs.set_offline(e); }
                    self.occlusion = graphs.occlusion.clone();
                    self.graphs = Some(graphs);
                }
                Ok(Err(reason)) => {
                    self.error(reason.clone());
                    self.graph_failure = Some(reason);
                }
                Err(_) => {
                    let reason = "Audio graph loader closed unexpectedly".to_string();
                    self.error(reason.clone());
                    self.graph_failure = Some(reason);
                }
            }
        }
        // Live playback keeps every admitted source. A master render must
        // account for every expected source, including budget rejections.
        if !self.errors.is_empty() && (offline || self.graph_failure.is_some() || self.files.is_empty()) {
            return Err(format!("missing audio: {}", self.errors.join(", ")));
        }
        Ok(())
    }
    /// Initialize deterministic offline rendering at `start_sample` (typically the guard of the offline mix).
    pub fn offline_start(&mut self, tick: u32, start_sample: u64) {
        self.at_desk(|m, e| m.start_offline(e, tick, start_sample));
    }
    fn start_offline(&mut self, e: &mut Desk, tick: u32, start_sample: u64) {
        e.offline();
        e.cancel(Knob::Master, 0);
        e.set(Knob::Master, 0.82, 0);
        for bus in 0..BUSES.len() {
            e.cancel(Knob::Bus(bus), 0);
            e.set(Knob::Bus(bus), 1.0, 0);
        }
        self.phase = "playing".into();
        self.tick = tick;
        self.offline = Some(Offline { tick: tick.into(), sample: start_sample as i64, ..Default::default() });
        self.live = true;
        self.seen.clear();
        self.last_cue.clear();
        self.sustained.clear();
        self.parameters.clear();
        self.lagging = false;
        let t = start_sample as f64 / 48000.;
        self.running = true;
        self.beds.clear();
        if let Some(mut g) = self.graphs.take() {
            g.set_offline(e);
            g.start_loops(self, e, t);
            self.graphs = Some(g);
        }
        self.tension = -1.;
        let beds: Vec<(Value, bool)> = self
            .ambient
            .iter()
            .map(|a| (a.clone(), false))
            .chain([(self.music.clone(), true)])
            .collect();
        for (a, music) in beds {
            let clip = a["file"].as_str().and_then(|f| self.files.get(f)).cloned();
            let texture = if music { None } else { a["preset"].as_str().and_then(tables::texture) };
            if clip.is_none() && texture.is_none() {
                continue;
            }
            let level = clamp(a["gain"].as_f64().unwrap_or(1.), 0., 2.);
            let name = a["file"].as_str().or(a["preset"].as_str()).unwrap_or_default();
            let mut meta = Meta::new(0, name, if music { 0 } else { 1 }, level);
            meta.priority = 5.;
            meta.looping = true;
            let Some(id) = self.voice(e, meta) else {
                continue;
            };
            e.cancel(Knob::Gain(id), 0);
            e.set(Knob::Gain(id), level as f32, start_sample);
            let pitch = clamp(a["pitch"].as_f64().unwrap_or(1.), 0.4, 2.);
            match (&clip, texture) {
                (Some(clip), _) => self.file(e, id, clip, t, pitch, true),
                (None, Some(parts)) => self.texture(e, id, parts, t),
                _ => {}
            }
            let rise = clamp(
                a["rise"].as_f64().unwrap_or(if a["preset"] == "crowd" { 1.6 } else { 0.38 }),
                -1.,
                3.,
            );
            self.beds.push((id, level, rise));
        }
        let style = self.music["preset"].as_str().filter(|p| tables::score(p).is_some());
        let has_file = self.music["file"].as_str().is_some_and(|f| self.files.contains_key(f));
        self.score = if has_file { None } else { style.map(String::from) };
        if let Some(style) = &self.score {
            let bpm = self.music["bpm"].as_f64().unwrap_or(tables::score(style).map_or(100., |s| s.bpm));
            self.step = 30. / clamp(bpm, 10., 600.);
            let seconds = self.tick as f64 / 60.;
            self.beat = (seconds / self.step).ceil() as u64;
            self.next = t + self.beat as f64 * self.step - seconds;
        }
    }
    /// Advance offline audio state by one 60 Hz simulation tick at exact 48 kHz sample `sample`.
    /// Requires `sample >= engine.frame` (maintained by the guard window of the offline mix).
    #[allow(clippy::too_many_arguments)]
    pub fn offline_tick(
        &mut self,
        tick: u32,
        sample: u64,
        camera: &Value,
        tension: f64,
        sound_cursors: Option<&Map<String, Value>>,
        events: &[Value],
        acoustics: &Value,
        cut: bool,
    ) {
        self.at_desk(|m, e| m.tick_offline(e, tick, sample, camera, tension, sound_cursors, events, acoustics, cut));
    }
    #[allow(clippy::too_many_arguments)]
    fn tick_offline(
        &mut self,
        e: &mut Desk,
        tick: u32,
        sample: u64,
        camera: &Value,
        tension: f64,
        sound_cursors: Option<&Map<String, Value>>,
        events: &[Value],
        acoustics: &Value,
        cut: bool,
    ) {
        // Retire finished voices before scheduling new ones.
        self.active.retain(|m| e.sounds(m.id));
        let active = &self.active;
        self.instances.retain(|_, id| active.iter().any(|m| m.id == *id));

        self.tick = tick;
        let t = sample as f64 / 48000.;
        let mut cam = camera.clone();
        if cut && let Some(o) = cam.as_object_mut() {
            o.insert("cut".into(), json!(true));
        }
        self.camera = Some(cam);
        let first = self.tension < 0.;
        if self.mix(&camera["gains"]) {
            for i in 0..=BUSES.len() {
                let (knob, level) = if i < BUSES.len() { (Knob::Bus(i), 1.) } else { (Knob::Master, 0.82) };
                let level = (level * self.gains[i]) as f32;
                if first {
                    e.set(knob, level, sample);
                } else {
                    e.approach(knob, level, sample, 0.03);
                }
            }
        }
        let tension = clamp(tension, 0., 1.);

        if sound_cursors.is_some() || !self.instances.is_empty() || !self.parked.is_empty() {
            self.sync_cursors(e, sound_cursors, t);
        }
        if self.tension != tension {
            for &(id, level, rise) in &self.beds {
                let target = (level * (1. + tension * rise)) as f32;
                // The first tick has no past to swell from.
                if self.tension < 0. {
                    e.set(Knob::Gain(id), target, sample);
                } else {
                    e.approach(Knob::Gain(id), target, sample, 0.31);
                }
            }
            self.tension = tension;
        }
        if let Some(g) = &mut self.graphs {
            g.place(e, acoustics, Some(sample));
            g.listener_offline(e, self.camera.as_ref(), sample);
        }
        let placed: Vec<u64> = self
            .active
            .iter()
            .filter(|v| v.at.is_some() && !v.ending)
            .map(|v| v.id)
            .collect();
        for id in placed {
            let Some(meta) = self.active.iter().find(|m| m.id == id) else {
                continue;
            };
            let p = spatial(meta.at, self.camera.as_ref(), meta.range);
            let hz = p.hz.min(e.rate * 0.48);
            for (knob, value) in [(Knob::Gain(id), meta.level * p.gain), (Knob::Pan(id), p.pan), (Knob::Cutoff(id), hz)] {
                if cut {
                    e.set(knob, value as f32, sample);
                } else {
                    e.approach(knob, value as f32, sample, 0.024);
                }
            }
        }
        if let Some(style) = self.score.clone() {
            let window_end = (sample + 800) as f64 / 48000.;
            while self.next < window_end {
                let transpose = clamp(self.music["transpose"].as_f64().unwrap_or(0.), -24., 24.);
                let layers = tables::score_step(&style, self.beat, tension, transpose);
                if !layers.is_empty() {
                    let mut meta = Meta::new(
                        0,
                        &style,
                        0,
                        clamp(self.music["gain"].as_f64().unwrap_or(1.), 0., 2.),
                    );
                    meta.score = true;
                    if let Some(id) = self.voice(e, meta) {
                        let at = self.next.max(t);
                        layers.iter().for_each(|layer| self.layer(e, id, layer, at, 1.));
                    }
                }
                self.beat += 1;
                self.next += self.step;
            }
        }
        // Route this tick's events directly at exact sample time `t + offsetSamples/48000`.
        let tick_i = tick as i64;
        for (i, ev) in events.iter().enumerate() {
            let kind = ev["kind"].as_str().unwrap_or_default();
            let mapping = self.config["events"].get(kind).cloned();
            if kind != "audio" && mapping.is_none() {
                continue;
            }
            self.counters.events += 1;
            let event_tick = ev["tick"].as_i64().unwrap_or(tick_i);
            let id = match ev["id"].as_str() {
                Some(id) => id.to_string(),
                None => format!(
                    "{event_tick}/{i}/{kind}/{}",
                    match &ev["detail"] {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    }
                ),
            };
            if self.seen.contains(&id) {
                self.counters.duplicates += 1;
                continue;
            }
            if self.seen.len() >= self.seen_limit() {
                self.seen.pop_front();
            }
            self.seen.push_back(id);
            let data = match (&mapping, &ev["detail"]) {
                (Some(mapping), _) if kind != "audio" => mapping.clone(),
                (_, Value::String(text)) => match serde_json::from_str::<Value>(text) {
                    Ok(v) => v,
                    Err(_) => {
                        self.counters.dropped += 1;
                        continue;
                    }
                },
                (_, other) => other.clone(),
            };
            if let Some(min) = mapping.as_ref().and_then(|m| m["minTicks"].as_f64()) {
                let last = self.last_cue.get(kind).copied();
                if last.is_some_and(|last| event_tick >= last && ((event_tick - last) as f64) < min) {
                    continue;
                }
                self.last_cue.insert(kind.into(), event_tick);
            }
            let truthy = |v: &Value| !(v.is_null() || *v == false || *v == 0 || *v == "");
            if truthy(&data["parameter"]) || truthy(&data["stop"]) || truthy(&data["move"]) {
                if !self.wants_graphs {
                    continue;
                }
                let mut control = data.clone();
                control["tick"] = json!(event_tick);
                self.track(None, &control);
                if let Some(mut g) = self.graphs.take() {
                    g.play_offline(self, e, None, &control, t);
                    self.graphs = Some(g);
                }
                continue;
            }
            if truthy(&data["cursor"]) {
                continue;
            }
            let Some(cue) = data["cue"].as_str().filter(|c| source_id(c)) else {
                self.counters.dropped += 1;
                continue;
            };
            let mut event = data.clone();
            event["tick"] = json!(event_tick);
            if let Some(o) = event.as_object_mut() {
                o.remove("clockTick");
            }
            match ev.get("voice").filter(|v| !v.is_null()) {
                Some(voice) => event["voice"] = voice.clone(),
                None => {
                    event.as_object_mut().map(|o| o.remove("voice"));
                }
            }
            let cue = cue.to_string();
            let name = event["voice"]
                .as_str()
                .or(event["instance"].as_str())
                .unwrap_or(&cue);
            let measured = acoustics
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| row["voice"] == name);
            event["obstruction"] = measured.map_or(Value::Null, |row| row["obstruction"].clone());
            self.play_at(e, &cue, &event, t);
        }
        self.acoustics(e, acoustics, t);
    }
    /// Edited frames can start anywhere within a simulation tick.
    pub(super) fn film_clock(&mut self, tick: u32, at: u64) {
        if let Some(o) = &mut self.offline {
            o.tick = tick.into();
            o.sample = at as i64;
        }
    }
    pub(super) fn film_cursor(&mut self, row: &Value, at: u64) -> Option<u64> {
        self.at_desk(|m, e| m.cursor_voice(e, row, at as f64 / 48000.))
    }
    pub(super) fn film_levels(&mut self, at: u64, levels: impl Fn(usize) -> (f32, Option<(u64, f32)>)) {
        self.at_desk(|_, e| {
            for i in 0..=BUSES.len() {
                let knob = if i == BUSES.len() { Knob::Master } else { Knob::Bus(i) };
                let (start, ramp) = levels(i);
                e.set(knob, start, at);
                if let Some((end, gain)) = ramp {
                    e.turn(knob, at, super::desk::Turn::Line(gain, end));
                }
            }
        })
    }
    /// How far the mix is, in seconds.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn clock(&mut self) -> f64 {
        self.at_desk(|_, e| e.now())
    }
    /// The game hangs while it is at its desk.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn hold(&mut self, time: std::time::Duration) {
        self.with(|_, _| std::thread::sleep(time));
    }
    /// What an offline mix did with its events. The timing is null when no
    /// sound started, and `continuous` when the game has no sound stream.
    pub fn offline_summary(&mut self) -> Value {
        self.at_desk(|_, _| ());
        let mut files: Vec<&String> = self.files.keys().collect();
        files.sort();
        let timed = self.offline.as_ref().filter(|o| o.started > 0);
        let e = self.desk.as_ref();
        json!({"events":self.counters.events,"cues":self.counters.scheduled,"dropped":self.counters.dropped,
            "duplicates":self.counters.duplicates,"stolen":self.counters.stolen,"beats":self.beat,"files":files,
            "late":timed.map(|o| o.late),"maxDriftSamples":timed.map(|o| o.drift),
            "continuous":self.graphs.as_ref().zip(e).and_then(|(g, e)| g.continuous(e))})
    }
    pub fn inspect(&mut self, output: &str) -> Value {
        self.with(|m, e| {
            e.ask();
            let (report, health) = (&e.report, e.health());
            let active: Vec<Value> = m
                .active
                .iter()
                .map(|v| {
                    let voice = report.voices.iter().find(|x| x.id == v.id);
                    json!({"name":v.name,"bus":BUSES[v.bus],"gain":voice.map(|x|x.gain),"pan":voice.and_then(|x|x.pan),"layers":voice.map_or(0,|x|x.layers)})
                })
                .collect();
            let (mut files, mut streams, mut ids) = (vec![], vec![], vec![]);
            let (mut decoded_bytes, mut stream_bytes, mut window_bytes) = (0_u64, 0_u64, 0_u64);
            let mut rates = std::collections::BTreeSet::new();
            for (id, recording) in &m.files {
                match recording {
                    Decoded::Clip(c) => {
                        decoded_bytes += (c.channels * c.frames * 4) as u64;
                        rates.insert(c.rate as u32);
                        ids.push(id);
                        files.push(json!({"id":id,"channels":c.channels,"frames":c.frames,"rate":c.rate,"bytes":c.channels*c.frames*4}));
                    }
                    Decoded::Stream(s) => {
                        stream_bytes += s.asset.encoded_len() as u64;
                        window_bytes += s.window as u64;
                        streams.push(json!({"id":id,"codec":s.asset.info.codec.as_str(),"channels":s.channels,
                        "frames":s.frames,"rate":s.rate,"encodedBytes":s.asset.encoded_len(),"windowBytes":s.window}));
                    }
                }
            }
            let state = if output != "running" { output } else if m.live { "running" } else { "suspended" };
            let mut snapshot = json!({"state":state,"running":m.running,"events":m.counters.events,"scheduled":m.counters.scheduled,"dropped":m.counters.dropped,
                "duplicates":m.counters.duplicates,"late":m.counters.late,"time":e.now(),"beat":m.beat,"score":m.score,"peak":report.peak,"loudest":report.loudest,
                "callbacks":report.callbacks,"reduction":report.reduction,"gaps":health.gaps,"aheadFrames":health.ahead,"tickWaitMs":m.graphs.as_ref().map_or(&m.ticks,|g|&g.ticks).wait(e.now()).map(|s|(s*1000.).round()),"longestMixMs":health.longest,"waitingBatches":health.waiting,"lateVoices":report.late,
                "buses":BUSES.iter().enumerate().map(|(i,b)|(b.to_string(),json!(report.buses[i]))).collect::<Map<String,Value>>(),
                "master":report.master,"active":active,"files":ids,"decodedFiles":files,"streams":streams,
                "sustained":m.sustained.iter().map(|s| &s.instance).collect::<Vec<_>>(),
                "voiceLimits":{"tracked":m.budget.0,"active":m.budget.1},"virtual":m.parked.values().collect::<Vec<_>>(),
                "virtualizations":m.counters.parkings,"promotions":m.counters.promotions,"stolen":m.counters.stolen,"realignments":m.counters.realignments,
                "instances":m.instances.iter().filter_map(|(id,v)|{let v=m.active.iter().find(|x|x.id==*v)?;let c=v.cursor.as_ref()?;
                    Some(json!({"id":id,"cue":v.name,"generation":c["generation"],"revision":c["revision"],"startTick":c["tick"],"driftSeconds":v.drift}))}).collect::<Vec<_>>(),
                "graphs":match (&m.graphs, m.wants_graphs) {
                    (Some(g), _) => g.inspect(e, &m.active),
                    (None, true) => json!({"ready":false,"waiting":m.waiting.len(),"error":m.graph_failure}),
                    _ => Value::Null,
                },
                "decodePolicy":"source","outputRate":e.rate,"history":m.history,"errors":m.errors});
            snapshot["decodedRate"] = json!(rates.first().filter(|_| rates.len() == 1));
            snapshot["decodedRates"] = json!(rates);
            snapshot["decodedBytes"] = decoded_bytes.into();
            snapshot["streamBytes"] = stream_bytes.into();
            snapshot["windowBytes"] = window_bytes.into();
            snapshot
        })
    }
}

fn custom_layer(a: &Value) -> Layer {
    let n = |key: &str, default: f64| a[key].as_f64().unwrap_or(default);
    let hz = n("hz", 440.);
    Layer {
        wave: match a["wave"].as_str() {
            Some("noise") => "noise",
            Some("triangle") => "triangle",
            Some("sawtooth") => "sawtooth",
            Some("square") => "square",
            _ => "sine",
        },
        hz,
        end: n("end", hz),
        duration: n("duration", 0.2),
        gain: n("gain", 0.13),
        start: n("start", 0.),
        attack: n("attack", 0.005),
        pan: n("pan", 0.),
        q: n("q", 1.),
    }
}

#[cfg(all(test,not(target_arch="wasm32")))]
mod tests {
    use super::super::{desk, engine::Engine};
    use super::*;
    use world::audio::codec;

    #[test]
    fn audio_limits_never_wrap_on_narrow_targets() {
        assert_eq!(addressable_limit(0), 0);
        assert_eq!(addressable_limit(10_362_435), 10_362_435);
        for bytes in [1_u64 << 32, (1_u64 << 32) + 1, 1_u64 << 40, u64::MAX] {
            assert_eq!(addressable_limit(bytes) as u64, bytes.min(usize::MAX as u64));
        }
    }

    // A real, seekable two-frame FLAC. Positive samples before the block
    // boundary, negative samples in a short final block for cursor tests.
    fn flac() -> Vec<u8> {
        let mut bytes = b"fLaC\x00\x00\x00\x22".to_vec();
        bytes.extend([8, 0, 8, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend(((48000u64 << 44) | (15 << 36) | 2560).to_be_bytes());
        bytes.extend([0; 16]);
        bytes.extend([0x83, 0, 0, 36]);
        let mut data = Vec::<u8>::new();
        for (i, count, value) in [(0u8, 2048u16, 8192i16), (1, 512, -8192)] {
            bytes.extend((u64::from(i) * 2048).to_be_bytes());
            bytes.extend((data.len() as u64).to_be_bytes());
            bytes.extend(count.to_be_bytes());
            let mut frame = vec![0xff, 0xf8, 0x70, 8, i];
            frame.extend((count - 1).to_be_bytes());
            frame.push(codec::crc8(&frame));
            frame.push(2); // verbatim 16-bit mono
            for _ in 0..count {
                frame.extend(value.to_be_bytes());
            }
            frame.extend(codec::crc16(&frame).to_be_bytes());
            data.extend(frame);
        }
        bytes.extend(data);
        bytes
    }

    #[test]
    fn cooked_cues_validate_and_charge_both_budgets() {
        let mut bytes = flac();
        // The PCM limits do not apply to a stream.
        let mut left =
            Allowance { files: 1, file: 0, seconds: 0., decoded: 2560 * 4, stream_file: usize::MAX, streams: bytes.len() - 1 };
        let refused = |left: &mut Allowance| Decoded::load(&bytes, left).err().unwrap().contains("game.budgets.assets");
        assert!(refused(&mut left));
        left.streams += 1;
        left.stream_file = bytes.len() - 1;
        assert!(refused(&mut left));
        left.stream_file += 1;
        left.decoded -= 1;
        assert!(refused(&mut left));
        left.decoded += 1;
        let Decoded::Stream(s) = Decoded::load(&bytes, &mut left).unwrap() else { panic!("expected a stream") };
        assert_eq!((left.decoded, left.streams), (0, 0));
        let mut reader = Playhead::new(s);
        for i in [2047, 2048, 2047, 2048, 2559, 0] {
            assert_eq!(reader.at(i), [if i < 2048 { 0.25 } else { -0.25 }; 2]);
        }
        *bytes.last_mut().unwrap() ^= 1;
        assert!(stream_info(&bytes).is_err());
    }

    #[test]
    fn a_sealed_mixed_stream_bank_plays_graphs_one_shots_and_cursors() {
        use std::{
            fs,
            time::{Duration, Instant, SystemTime},
        };

        // Both recordings fit on their own, but together exceed the web profile's PCM cap.
        const PCM_FILE: usize = 8 * 1024 * 1024;
        let blocks = (PCM_FILE / 1024 - 1) as u32;
        let mut ima = b"RIFF".to_vec();
        ima.extend((52 + blocks * 1024).to_le_bytes());
        ima.extend(b"WAVEfmt \x14\0\0\0\x11\0\x01\0");
        ima.extend(48000u32.to_le_bytes());
        ima.extend((48000u32 * 1024 / 2041).to_le_bytes());
        ima.extend(b"\0\x04\x04\0\x02\0\xf9\x07fact\x04\0\0\0");
        ima.extend((blocks * 2041).to_le_bytes());
        ima.extend(b"data");
        ima.extend((blocks * 1024).to_le_bytes());
        ima.resize(codec::ADPCM_HEADER + blocks as usize * 1024, 0);
        ima[codec::ADPCM_HEADER + 1] = 32;
        let lossless = flac();
        assert!(ima.len() < PCM_FILE && ima.len() + lossless.len() > PCM_FILE);

        let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("pe-audio-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join("audio")).unwrap();
        let mut manifest = json!({"schema":1,"build":"audio-test","files":{}});
        for (id, bytes) in [("long", &ima), ("short", &lossless)] {
            let name = format!("audio/{id}.wav");
            fs::write(dir.join(&name), bytes).unwrap();
            manifest["files"][name] = json!({"bytes":bytes.len(),"sha256":crate::bundle::hex(bytes)});
        }
        fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());
        let config = json!({"graphs":{
            "hit":{"duration":0.01,"gain":1,"fade":0,"nodes":[{"id":"read","type":"sample","file":"short"}]},
            "rain":{"continuous":true,"gain":1,"fade":0,"nodes":[{"id":"read","type":"sample","file":"long","loop":true}]}
        },"cues":{"steps":{"file":"short"}}});
        let (desk, mut booth) = desk::open(Engine::new(48000., 0.));
        let mut mixer = Mixer::new(config, Value::Null, desk, library.clone(), &Value::Null);
        mixer.preload();
        mixer.scene("playing", 1);
        let start = Instant::now();
        while mixer.graphs.is_none() || !mixer.files.contains_key("short") {
            mixer.update(1, &Value::Null);
            assert!(mixer.errors.is_empty(), "{:?}", mixer.errors);
            assert!(start.elapsed() < Duration::from_secs(10), "audio loader timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        let info = mixer.inspect("null");
        let files = &info["graphs"]["samples"]["files"];
        assert_eq!(files["short"]["codec"], "flac");
        assert_eq!(files["long"]["codec"], "ima-adpcm");
        assert_eq!(info["streams"][0]["codec"], "flac");
        let mut out = vec![0.; 8192];
        for cue in ["hit", "steps"] {
            mixer.play(cue, &Value::Null);
            booth.render(&mut out, 2);
            assert!(out.iter().any(|&s| s > 0.001), "{cue} was silent");
            assert!(booth.engine.voices.is_empty(), "{cue} looped");
        }
        mixer.update(
            2,
            &json!({"soundCursors":{"walk":{"playing":true,"instance":"walk","cue":"steps",
            "sourceRate":48000,"sourceSample":2048,"frames":2560,"rate":1,"tick":2}}}),
        );
        booth.render(&mut out, 2);
        assert!(out.iter().any(|&s| s < -0.001) && out.iter().all(|&s| s <= 0.), "seek missed the short final block");
        assert!(booth.engine.voices.is_empty());

        let mut changed = lossless;
        changed[0] ^= 1;
        fs::write(dir.join("audio/short.wav"), changed).unwrap();
        assert!(library.sample_within("short", usize::MAX).unwrap_err().contains("Content has changed"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_listener_stays_where_the_level_opened() {
        let lens = json!({"eye":[4.,2.,-3.],"target":[4.,2.,-9.],"fov":55,"cut":true});
        assert_eq!(heard(&lens, &Value::Null), lens);
        let moved = heard(&lens, &json!({"offset":[512,0,-256],"carried":true}));
        assert_eq!(moved, json!({"eye":[516.,2.,-259.],"target":[516.,2.,-265.],"fov":55,"cut":false}));
        assert_eq!(heard(&lens, &json!({"offset":[512,0,-256],"carried":false}))["cut"], true);
        let glide = json!({"eye":[4.,2.,-3.],"target":[4.,2.,-9.],"fov":55});
        assert_eq!(heard(&glide, &json!({"offset":[0,0,0],"carried":false}))["cut"], false);
        assert_eq!(heard(&glide, &json!({"offset":[0,0,0],"carried":false,"cut":true})), json!({"eye":[4.,2.,-3.],"target":[4.,2.,-9.],"fov":55,"cut":true}));
    }

    #[test]
    fn a_wall_muffles_a_sound_from_its_first_sample() {
        use std::time::{Duration, Instant};
        let nodes = json!([{"id":"n","type":"noise","seed":3}]);
        let config = json!({"graphs":{
            "hiss":{"duration":0.05,"gain":0.15,"fade":0,"nodes":nodes},
            "hum":{"continuous":true,"gain":0.15,"fade":0.5,"nodes":nodes}
        },"graphMix":{"spatial":{"occlusion":{"default":{"transmission":0.1,"lowpass":800}}}}});
        let dir = std::env::temp_dir().join(format!("pe-audio-wall-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"schema":1,"build":"wall-test","files":{}}"#).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());
        let (desk, booth) = desk::open(Engine::new(48000., 0.));
        let mut mixer = Mixer::new(config, Value::Null, desk, library, &Value::Null);
        mixer.preload();
        mixer.scene("playing", 1);
        let start = Instant::now();
        while mixer.graphs.is_none() {
            mixer.update(1, &Value::Null);
            assert!(mixer.errors.is_empty(), "{:?}", mixer.errors);
            assert!(start.elapsed() < Duration::from_secs(10), "audio loader timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        let booth = std::cell::RefCell::new(booth);
        let render = |frames: usize| {
            let mut out = vec![0.; frames * 2];
            booth.borrow_mut().render(&mut out, 2);
            out.iter().map(|x| f64::from(x * x)).sum::<f64>()
        };
        // The first batch starts 15 ms ahead. Once 11 of them have passed, the
        // same tick is 4 ms ahead, sooner than a later row could arrive.
        let play = |mixer: &mut Mixer, id: &str, detail: Value, row: Value| {
            let events = [json!({"id":id,"kind":"audio","tick":1,"voice":id,"detail":detail})];
            mixer.events(&events, 1, &json!([{"voice":id,"obstruction":row}]));
        };
        let hiss = json!({"cue":"hiss","at":[0,0,-3]});
        let mut heard = vec![];
        for obstruction in [json!([1, 20000, 0, 20000]), json!([0.1, 800, 0, 20000])] {
            for lead in [15, 4] {
                mixer.scene("menu", 0);
                mixer.scene("playing", 1);
                render(48000);
                play(&mut mixer, "far", json!({"cue":"hiss","at":[0,0,-3],"gain":0}), Value::Null);
                render((15 - lead) * 48);
                play(&mut mixer, "near", hiss.clone(), obstruction.clone());
                heard.push(render(9600));
            }
        }
        assert!(heard[0] > 0. && heard[0] > 10. * heard[2] && heard[1] > 10. * heard[3], "{heard:?}");

        // A sustained sound comes back muffled when the game goes on.
        mixer.scene("menu", 0);
        mixer.scene("playing", 1);
        let hum = json!({"cue":"hum","instance":"wind","at":[0,0,-3]});
        play(&mut mixer, "near", hum, json!([0.1, 800, 0, 20000]));
        let heard = || {
            let state: Value = serde_json::from_str(&booth.borrow().engine.stream.as_ref().unwrap().inspect()).unwrap();
            let row = |v: &Value| (v["voice"].as_str().unwrap_or_default().to_string(), (v["obstruction"][0].as_f64().unwrap() * 1000.).round() as u32);
            state["active"].as_array().unwrap().iter().map(row).collect::<Vec<_>>()
        };
        render(4800);
        assert_eq!(heard(), [("near".to_string(), 100)]);
        render(24000);
        let steady = render(4800);
        mixer.scene("paused", 1);
        render(48000);
        mixer.scene("playing", 1);
        render(2400);
        let again = render(4800);
        assert!(steady > 0. && again > 0. && again < 1.5 * steady, "{again} after the pause, {steady} before");
        assert_eq!(heard(), [("near".to_string(), 100)]);
        // Stopped and started again in the open, the release keeps its wall.
        let stop = json!({"id":"stop","kind":"audio","tick":1,"detail":{"stop":"wind"}});
        mixer.events(&[stop], 1, &Value::Null);
        play(&mut mixer, "next", json!({"cue":"hum","instance":"wind","at":[4,0,0]}), json!([1, 20000, 0, 20000]));
        render(4800);
        assert_eq!(heard(), [("near".to_string(), 100), ("next".to_string(), 1000)]);
        render(48000);
        assert_eq!(heard(), [("next".to_string(), 1000)]);

        // The game goes from tick 200 back to 100. Its past makes no sound,
        // the wind blows as it did then, and a hiss at 105 is new again. The
        // hiss at 95 has another place in the whole list than when it came.
        let event = |tick: u32, detail: Value| json!({"kind":"audio","tick":tick,"detail":detail});
        let past = [
            event(20, json!({"cue":"hum","instance":"wind","at":[0,0,-3]})),
            event(50, json!({"cue":"hum","instance":"rain","at":[0,0,-3]})),
            event(60, json!({"stop":"rain"})),
            event(95, hiss.clone()),
        ];
        for phase in ["playing", "paused", "menu"] {
            mixer.scene("menu", 0);
            mixer.scene("playing", 1);
            mixer.events(&[past[3].clone()], 95, &Value::Null);
            mixer.events(&[event(105, hiss.clone())], 105, &Value::Null);
            mixer.events(&[event(150, json!({"stop":"wind"})), event(150, json!({"cue":"hum","instance":"snow"}))], 200, &Value::Null);
            render(48000);
            mixer.scene(phase, if phase == "menu" { 0 } else { 200 });
            render(48000);
            mixer.jump(&past, 100, &Value::Null);
            mixer.scene("playing", 100);
            render(24000);
            assert_eq!(mixer.inspect("null")["sustained"], json!(["wind"]), "from {phase}");
            assert_eq!(heard().len(), 1, "from {phase}");
            mixer.jump(&past[3..], 100, &Value::Null);
            render(48000);
            assert_eq!(render(4800), 0., "a sound of the past came back from {phase}");
            mixer.events(&[event(105, hiss.clone())], 105, &Value::Null);
            assert!(render(9600) > 0., "the hiss at 105 stayed silent from {phase}");
            mixer.events(&[event(105, hiss.clone())], 105, &Value::Null);
            assert_eq!(render(9600), 0., "the hiss at 105 sounded twice from {phase}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_source_to_the_right_pans_right_and_fades_with_distance() {
        let camera = json!({"eye":[0,0,0],"target":[0,0,-1]});
        let near = spatial(Some([1., 0., -1.]), Some(&camera), 20.);
        let far = spatial(Some([40., 0., -40.]), Some(&camera), 20.);
        assert!(near.pan > 0.6 && far.gain < near.gain && far.hz < near.hz);
        let behind = spatial(Some([0., 0., 5.]), Some(&camera), 20.);
        let ahead = spatial(Some([0., 0., -5.]), Some(&camera), 20.);
        assert!(behind.gain < ahead.gain && behind.hz < ahead.hz && behind.pan.abs() < 1e-9);
        assert_eq!(spatial(None, Some(&camera), 20.).gain, 1.);
    }
    #[test]
    fn pcm16_keeps_its_frames_and_rate() {
        let mut wav = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x22\x56\0\0\x88\x58\x01\0\x04\0\x10\0data\x08\0\0\0".to_vec();
        wav.extend_from_slice(&[0, 0x40, 0, 0xC0, 0xFF, 0x7F, 0, 0x80]);
        let clip = decode_pcm(&wav, 1 << 20, 180.).unwrap();
        assert_eq!((clip.channels, clip.rate, clip.frames), (2, 22050., 2));
        assert_eq!(clip.data, [0.5, -0.5, 32767. / 32768., -1.]);
        assert!(decode_pcm(&wav[..40], 1 << 20, 180.).is_err());
    }
    #[test]
    fn an_overlay_keeps_authored_file_cues() {
        let base = json!({"cues":{"hit":{"file":"hit"},"beep":"beep"},"music":{"preset":"pulse"}});
        let merged = audio_config(&base, &json!({"cues":{"tap":"click"},"music":{"file":"song"}}));
        assert_eq!(merged, json!({"cues":{"hit":{"file":"hit"},"tap":"click"},"music":{"file":"song"}}));
        assert_eq!(audio_config(&base, &Value::Null), base);
    }

    #[test]
    fn voice_limits_keep_defaults_and_scale_up_to_max_voices() {
        let dir = std::env::temp_dir().join(format!("pe-audio-voices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"schema":1,"build":"voices-test","files":{}}"#).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());
        let make = |config: Value| {
            let (desk, booth) = desk::open(Engine::new(48000., 0.));
            (Mixer::new(config, Value::Null, desk, library.clone(), &Value::Null), booth)
        };
        // Omitted voiceLimits retain the original 32/44 defaults.
        let (mut default_mixer, _) = make(json!({}));
        assert_eq!(default_mixer.inspect("null")["voiceLimits"], json!({"tracked": 32, "active": 44}));

        // Configured voiceLimits above 32/44 are honored and admit >44 simultaneous voices.
        let (mut wide_mixer, _wide) = make(json!({"voiceLimits": {"tracked": 128, "active": 256}}));
        assert_eq!(wide_mixer.inspect("null")["voiceLimits"], json!({"tracked": 128, "active": 256}));
        {
            for i in 0..100 {
                let mut meta = Meta::new(0, &format!("v{i}"), 2, 0.5);
                meta.priority = 1.;
                assert!(wide_mixer.at_desk(|m, e| m.voice(e, meta)).is_some(), "voice {i} should be admitted");
            }
            assert_eq!(wide_mixer.active.len(), 100);
            assert_eq!(wide_mixer.counters.stolen, 0);
            assert_eq!(wide_mixer.counters.dropped, 0);
        }

        // Upper clamp matches world::audio::MAX_VOICES (4096) and lower clamp stays at 1.
        let (mut maxed, _) = make(json!({"voiceLimits": {"tracked": 99_999, "active": 99_999}}));
        assert_eq!(
            maxed.inspect("null")["voiceLimits"],
            json!({"tracked": world::audio::MAX_VOICES, "active": world::audio::MAX_VOICES})
        );
        let (mut floored, _) = make(json!({"voiceLimits": {"tracked": 0, "active": -5}}));
        assert_eq!(floored.inspect("null")["voiceLimits"], json!({"tracked": 1, "active": 1}));

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ambient_beds_are_not_capped_at_four() {
        let dir = std::env::temp_dir().join(format!("pe-audio-ambient-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"schema":1,"build":"ambient-test","files":{}}"#).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());
        let config = json!({
            "ambient": [
                {"preset": "wind", "gain": 0.4},
                {"preset": "rain", "gain": 0.4},
                {"preset": "hum", "gain": 0.3},
                {"preset": "crowd", "gain": 0.3},
                {"preset": "wind", "gain": 0.25},
                {"preset": "rain", "gain": 0.25},
                {"preset": "hum", "gain": 0.2},
                {"preset": "crowd", "gain": 0.2}
            ]
        });
        let (desk, mut booth) = desk::open(Engine::new(48000., 0.));
        let mut mixer = Mixer::new(config, Value::Null, desk, library, &Value::Null);
        assert_eq!(mixer.ambient.len(), 8);
        mixer.scene("playing", 1);
        assert_eq!(mixer.beds.len(), 8, "all 8 ambient beds must start without a 4-bed cap");
        assert_eq!(mixer.active.len(), 8);
        // A cutscene turns them down. What it doesn't name stays, and without it all is as before.
        let mut heard = |mixer: &mut Mixer, gains: Value| {
            mixer.update(1, &json!({"camera": {"eye": [0, 0, 0], "target": [0, 0, -1], "gains": gains}}));
            let mut out = vec![0.; 48000 * 2];
            booth.render(&mut out, 2);
            booth.render(&mut out, 2);
            out.iter().map(|x| f64::from(x * x)).sum::<f64>().sqrt()
        };
        let whole = heard(&mut mixer, Value::Null);
        for (gains, wanted) in [(json!({"ambient": 0.25}), 0.25), (json!({"music": 0.}), 1.), (json!({"ambient": 0.5, "master": 0.5}), 0.25), (Value::Null, 1.)] {
            let share = heard(&mut mixer, gains.clone()) / whole;
            assert!((share / wanted - 1.).abs() < 0.2, "{gains}: {share} of the sound");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mixer_scales_waiting_seen_and_relaxes_synth_limits() {
        let dir = std::env::temp_dir().join(format!("pe-audio-scale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"schema":1,"build":"scale-test","files":{}}"#).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());

        let layers: Vec<Value> = (0..24)
            .map(|i| json!({"wave": "sine", "hz": 220.0 + i as f64 * 10.0, "duration": 120.0, "gain": 0.05}))
            .collect();
        let config = json!({
            "voiceLimits": {"tracked": 128, "active": 256},
            "music": {"preset": "pulse", "bpm": 480},
            "cues": {
                "pad": {"layers": layers, "range": 500_000.0}
            }
        });
        let (desk, mut booth) = desk::open(Engine::new(48000., 0.));
        let mut mixer = Mixer::new(config, Value::Null, desk, library.clone(), &Value::Null);
        assert_eq!(mixer.wait_limit(), 1024);
        assert_eq!(mixer.seen_limit(), 4096);

        // Low-budget mixer keeps floor of 128 waiting / 768 seen.
        let small = Mixer::new(
            json!({"voiceLimits": {"active": 8}}),
            Value::Null,
            desk::open(Engine::new(48000., 0.)).0,
            library,
            &Value::Null,
        );
        assert_eq!(small.wait_limit(), 128);
        assert_eq!(small.seen_limit(), 768);

        // Relaxed BPM (480) is honored without clamping to 190.
        mixer.scene("playing", 1);
        assert!((mixer.step - 30.0 / 480.0).abs() < 1e-9, "step={}", mixer.step);

        // 24 synth layers, 120s duration, and 500km audible range are honored.
        mixer.play("pad", &json!({"at": [0, 0, -10]}));
        let meta = mixer.active.iter().find(|m| m.name == "pad").expect("pad voice");
        assert_eq!(meta.range, 500_000.0);
        booth.render(&mut [0.; 2], 2);
        let e = &booth.engine;
        let voice = e.voices.iter().find(|v| v.id == meta.id).expect("engine voice");
        assert_eq!(voice.sources.len(), 24);
        let stop = voice.sources[0].stop.expect("source stop frame");
        let dur_s = (stop - voice.sources[0].start) as f64 / e.rate;
        assert!(dur_s > 119.0, "120s duration should not clamp to 12s, got {dur_s}s");

        std::fs::remove_dir_all(dir).unwrap();
    }
}
