//! The engine's own sound graphs, as `web/audio-graphs.mjs` plays them:
//! finite graphs are rendered once into clips off the main thread, and
//! continuous graphs run in one Rust sound bank with the mix.
use super::ticks::{SOON, Ticks};
use super::desk::{Desk, Knob, Turn};
use super::dsp::Convolver;
use super::engine::{BUSES, Clip, Engine, SOURCE_RATE, Stream};
use super::mixer::{Decoded, Library, Meta, Mixer, REACH, Sustained, addressable_limit, bus_index, clamp, spatial, vector};
use crate::audio::SoundBank;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, mpsc::Receiver},

};

const PER_TICK: u64 = 800;

#[cfg(not(target_arch="wasm32"))]
fn audio_time() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() * 1000.
}
#[cfg(target_arch="wasm32")]
fn audio_time() -> f64 { crate::timestamp() }

/// Everything the loader thread hands to the mixer.
pub struct Prepared {
    plan: Value,
    clips: Vec<(String, Arc<Clip>, Value)>,
    zone: Option<Convolver>,
    stream: Option<SoundBank>,
    /// The sound config, for a probe beside the game when the stream places sounds in 3D.
    config: String,
    milliseconds: f64,
}

fn parse(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}
/// The codec is known only after reading the file. Pool both budgets for
/// I/O, respecting the largest permitted single file. The bank accounts
/// for decoded and streaming data separately once it recognizes the codec.
fn sample_read_limits(limits: &Value) -> (usize, usize) {
    let limit = |key: &str| addressable_limit(limits[key].as_u64().unwrap_or(0));
    let bytes = limit("bytes");
    let streams = limit("streamBytes");
    let largest = bytes.min(limit("fileBytes")).max(streams.min(limit("streamFileBytes")));
    (bytes.saturating_add(streams), largest)
}

fn synthesize(config: &Value, budgets: &Value, library: &Library, rate: f64) -> Result<Prepared, String> {
    let start = audio_time();
    let text = config.to_string();
    let mut bank = SoundBank::new(&text).map_err(super::fault)?;
    if !budgets.is_null() {
        bank.limit_samples(&budgets.to_string()).map_err(super::fault)?;
    }
    let mut plan = parse(&bank.inspect())?;
    if plan["rate"].as_f64() != Some(SOURCE_RATE) || plan["samplesPerTick"].as_u64() != Some(PER_TICK) {
        return Err("Incompatible audio clock".into());
    }
    // Resolve only identities requested by the validated Rust plan. The
    // same verified recordings feed the clips and the continuous stream.
    let mut files = vec![];
    if plan["samples"].is_object() {
        let (mut remaining, largest) = sample_read_limits(&plan["samples"]["limits"]);
        let streaming: HashSet<String> = config["graphs"]
            .as_object()
            .into_iter()
            .flat_map(|g| g.values())
            .filter(|g| g["continuous"] == true)
            .flat_map(|g| g["nodes"].as_array().cloned().unwrap_or_default())
            .filter(|n| n["type"] == "sample")
            .filter_map(|n| n["file"].as_str().map(String::from))
            .collect();
        let ids: Vec<String> = plan["samples"]["files"].as_object().map(|f| f.keys().cloned().collect()).unwrap_or_default();
        for id in ids {
            let bytes = library.sample_within(&id, remaining.min(largest))?;
            remaining -= bytes.len();
            bank.bind_sample(&id, &bytes).map_err(super::fault)?;
            if streaming.contains(&id) {
                files.push((id, bytes));
            }
        }
        plan["samples"] = parse(&bank.inspect())?["samples"].take();
    }
    let mut clips = vec![];
    let mut continuous = false;
    for graph in plan["graphs"].as_array().cloned().unwrap_or_default() {
        let id = graph["id"].as_str().unwrap_or_default();
        if graph["continuous"] == true {
            continuous = true;
            continue;
        }
        let pcm = bank.clip(id).map_err(super::fault)?;
        let info = parse(&bank.clip_info(id).map_err(super::fault)?)?;
        let frames = info["frames"].as_u64().unwrap_or(0) as usize;
        if pcm.len() != frames * 2 || graph["frames"].as_u64() != Some(frames as u64) || frames == 0 {
            return Err(format!("Incomplete graph {id}"));
        }
        clips.push((id.to_string(), Arc::new(Clip { channels: 2, rate: SOURCE_RATE, frames, data: pcm }), info));
    }
    let wanted = plan["impulseBytes"].as_u64().unwrap_or(0) as usize;
    let impulse = (wanted > 0).then(|| bank.impulse());
    if impulse.as_ref().map_or(0, |i| i.len() * 4) != wanted {
        return Err("Incomplete room response".into());
    }
    let zone = impulse.map(|i| Engine::zone(rate, &i));
    // Under graphMix.spatial the stream also plays positional clips, so it
    // exists without a continuous graph and takes the clips baked here.
    let spatial = !plan["graphMix"]["spatial"].is_null();
    let stream = if continuous || spatial {
        let mut bank = SoundBank::new(&text).map_err(super::fault)?;
        for (id, bytes) in &files {
            bank.bind_sample(id, bytes).map_err(super::fault)?;
        }
        if spatial {
            for (id, clip, _) in &clips {
                bank.bind_clip(id, &clip.data).map_err(super::fault)?;
            }
        }
        Some(bank)
    } else {
        None
    };
    Ok(Prepared { plan, clips, zone, stream, config: text, milliseconds: audio_time() - start })
}
/// Compile the graph bank once, off the main and output threads.
pub fn load(config: Value, budgets: &Value, library: Library, rate: f64) -> Receiver<Result<Prepared, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let budgets = budgets.clone();
    super::prepare(move || {
        let _ = tx.send(synthesize(&config, &budgets, &library, rate));
    });
    rx
}

fn whole(v: &Value) -> Option<u64> {
    v.as_f64().filter(|x| *x >= 0. && x.fract() == 0. && *x <= 9007199254740991.).map(|x| x as u64)
}
fn in_range(v: &Value, lo: f64, hi: f64) -> bool {
    v.is_null() || v.as_f64().is_some_and(|x| x.is_finite() && x >= lo && x <= hi)
}
fn measured(obstruction: &Value) -> bool {
    obstruction.as_array().is_some_and(|o| o.len() == 4)
}
fn valid_trigger(e: &Value) -> bool {
    (e["offsetSamples"].is_null() || whole(&e["offsetSamples"]).is_some_and(|o| o < PER_TICK))
        && (e["at"].is_null() || e["at"].as_array().is_some_and(|a| a.len() == 3 && a.iter().all(|v| v.as_f64().is_some_and(|v| v.is_finite() && v.abs() <= REACH))))
        && (e["bus"].is_null() || bus_index(&e["bus"]).is_some())
        && (e["id"].is_null() || e["id"].as_str().is_some_and(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(|c| c.is_control())))
        && (e["velocity"].is_null() || e["velocity"].as_array().is_some_and(|a| a.len() == 3 && a.iter().all(|v| v.as_f64().is_some_and(|v| v.is_finite() && v.abs() <= 10_000.))))
        && in_range(&e["gain"], 0., 3.)
        && in_range(&e["pitch"], 0.22, 4.)
        && in_range(&e["range"], 0.1, 1_000_000.)
        && (e["priority"].is_null() || whole(&e["priority"]).is_some_and(|p| p <= 5))
}

pub struct Graphs {
    plan: Value,
    clips: HashMap<String, (Arc<Clip>, Value)>,
    live: HashSet<String>,
    /// How far ahead of the device clock a listener update is stamped.
    lead: u64,
    room: bool,
    milliseconds: f64,
    scheduled: u64,
    dropped: u64,
    drops: VecDeque<Value>,
    recent: VecDeque<Value>,
    pub ticks: Ticks,
    ids: VecDeque<String>,
    last_send: Option<f64>,
    zone: Option<String>,
    /// The last report on the zones tied to an entity: the strongest at the
    /// listener, and all of them for the stream.
    tied: Value,
    rooms: Value,
    /// The sample of the stream's last listener.
    heard: u64,
    /// When each stream voice starts, to time the obstruction measured for
    /// it, and whether it has a name of its own or goes by its instance.
    starts: VecDeque<(String, f64, bool)>,
    /// The sound config when the stream places sounds in 3D or a zone is
    /// tied to an entity.
    pub occlusion: Option<String>,
}
impl Graphs {
    pub fn new(prepared: Prepared, e: &mut Desk) -> Self {
        let Prepared { plan, clips, zone, stream, config, milliseconds } = prepared;
        let live = plan["graphs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|g| g["continuous"] == true)
            .filter_map(|g| g["id"].as_str().map(String::from))
            .collect();
        let room = zone.is_some();
        e.install(stream.map(|bank| Stream::new(bank, e.rate, !plan["graphMix"]["spatial"].is_null())), zone);
        let tied = plan["graphMix"]["zones"].as_array().is_some_and(|zones| zones.iter().any(|z| !z["entity"].is_null()));
        Self {
            plan,
            clips: clips.into_iter().map(|(id, clip, info)| (id, (clip, info))).collect(),
            live,
            // As far as the first sound of the same batch.
            lead: (SOON * SOURCE_RATE).ceil() as u64,
            room,
            milliseconds,
            scheduled: 0,
            dropped: 0,
            drops: VecDeque::new(),
            recent: VecDeque::new(),
            ticks: Ticks::default(),
            ids: VecDeque::new(),
            last_send: None,
            zone: None,
            tied: Value::Null,
            rooms: Value::Null,
            heard: 0,
            starts: VecDeque::new(),
            occlusion: (e.wide() || tied).then_some(config),
        }
    }
    /// Switch to deterministic offline sample-accurate timing (zero real-time lead)
    /// and raise the stream queue capacity for long offline mixes.
    pub fn set_offline(&mut self, e: &mut Desk) {
        self.lead = 0;
        e.offline();
    }
    /// Schedule a listener update at an exact 48 kHz sample in offline mode.
    pub fn listener_offline(&mut self, e: &mut Desk, camera: Option<&Value>, sample: u64) {
        let time = sample as f64 / SOURCE_RATE;
        let eye = camera.and_then(|c| vector(&c["eye"]));
        let cut = camera.is_some_and(|c| c["cut"] == true);
        if let (Some(camera), Some(_), true) = (camera, eye, e.has_stream())
            && !camera["target"].is_null()
        {
            let mut listener = json!({
                "eye": camera["eye"],
                "target": camera["target"],
                "roll": camera["roll"].as_f64().unwrap_or(0.),
                "cut": cut,
            });
            if !camera["up"].is_null() {
                listener["up"] = camera["up"].clone();
            }
            e.row(json!({"sample": sample, "listener": listener}));
        }
        if !self.room {
            return;
        }
        let (send, id) = self.zone_send(eye);
        let frame = e.at(time);
        if cut {
            e.set(Knob::Zone, send as f32, frame);
        } else if self.last_send != Some(send) {
            // As in a film, the send is there by the tick that needs it.
            e.turn(Knob::Zone, e.frame, Turn::Line(send as f32, frame));
        }
        self.last_send = Some(send);
        self.zone = id;
    }
    /// Schedule a cue or control event at an exact offline time without real-time lookahead clamping.
    pub fn play_offline(&mut self, m: &mut Mixer, e: &mut Desk, cue: Option<&str>, event: &Value, when: f64) {
        let mut clean = event.clone();
        if let Some(o) = clean.as_object_mut() {
            o.remove("clockTick");
        }
        self.play(m, e, cue, &clean, when, event["sourceElapsed"].as_u64());
    }
    fn policy(&self) -> &Value {
        &self.plan["graphMix"]
    }
    pub fn binding(&self, cue: &str) -> Option<&Value> {
        self.plan["bindings"].get(cue)
    }
    pub fn clip(&self, graph: &str) -> Option<Arc<Clip>> {
        self.clips.get(graph).map(|c| c.0.clone())
    }
    pub fn bus_gain(&self, bus: usize) -> f64 {
        let gains = &self.policy()["gains"];
        gains["master"].as_f64().unwrap_or(1.) * gains[BUSES[bus]].as_f64().unwrap_or(1.)
    }
    pub fn duck(&self) -> f64 {
        self.policy()["duck"].as_f64().unwrap_or(0.34)
    }
    /// Whether a cue is bound to a continuous graph.
    pub fn is_live(&self, cue: &str) -> bool {
        self.binding(cue).and_then(|b| b["graph"].as_str()).is_some_and(|g| self.live.contains(g))
    }
    pub fn reset(&mut self, e: &mut Desk) {
        e.reset_stream();
        self.ticks.reset();
        self.forget();
        self.starts.clear();
    }
    /// The game may send an event it has sent before.
    pub fn forget(&mut self) {
        self.ids.clear();
    }
    /// Commands queued before the bank was ready keep their separation:
    /// move the whole group so its earliest lands just ahead of the device.
    pub fn settle(&mut self, e: &mut Desk) {
        let soon = ((e.now() + 0.012) * SOURCE_RATE).round() as u64;
        e.shift_rows(soon);
    }
    pub fn late(&mut self, m: &mut Mixer, cue: &str, tick: u64) {
        if self.binding(cue).is_some() {
            self.drop_cue(m, cue, "late", tick, false, None);
        }
    }
    pub fn drop_cue(&mut self, m: &mut Mixer, cue: &str, reason: &str, tick: u64, count: bool, by: Option<&str>) {
        self.dropped += 1;
        if count {
            m.counters().dropped += 1;
        }
        if self.drops.len() >= 32 {
            self.drops.pop_front();
        }
        self.drops.push_back(json!({"cue":cue,"tick":tick,"reason":reason,"by":by}));
    }
    /// Graph and file cues share this clock. Commands from one simulation
    /// batch retain their original sub-frame separation.
    pub fn time(&mut self, e: &Desk, event: &Value, when: f64) -> f64 {
        let mut t = when;
        if let (Some(clock), Some(tick)) = (whole(&event["clockTick"]), whole(&event["tick"])) {
            if self.ticks.tick() != Some(clock as i64) {
                self.ticks.batch(clock as i64, Some(tick as i64), e.soon());
            }
            t = self.ticks.time(tick as i64, e.soon(), !event["cue"].is_null()).unwrap_or(when);
        }
        let shifted = t + event["offsetSamples"].as_f64().unwrap_or(0.) / SOURCE_RATE;
        let onset = if self.lead == 0 { shifted } else { (e.now() + 0.002).max(shifted) };
        (onset * SOURCE_RATE).round() / SOURCE_RATE
    }
    fn reserve_with(&mut self, m: &mut Mixer, e: &mut Desk, priority: f64, t: f64, cue: &str) -> bool {
        let limit = self.policy()["voices"].as_u64().map_or(usize::MAX, addressable_limit);
        let active: Vec<&Meta> = m.active.iter().filter(|v| v.graph.is_some() && !v.ending && v.until > t).collect();
        if active.len() < limit {
            return true;
        }
        let victim = active
            .iter()
            .filter(|v| v.priority < priority)
            .min_by(|a, b| a.priority.total_cmp(&b.priority).then(a.order.cmp(&b.order)))
            .map(|v| (v.id, v.name.clone()));
        let Some((id, name)) = victim else {
            return false;
        };
        if let Some(v) = m.active.iter_mut().find(|v| v.id == id) {
            v.until = t;
        }
        m.release(e, id, t);
        let tick = m.tick as u64;
        self.drop_cue(m, &name, "stolen", tick, true, Some(cue));
        true
    }
    /// Make room for one more graph voice, stealing a lower priority.
    pub fn reserve(m: &mut Mixer, e: &mut Desk, priority: f64, t: f64, cue: &str) -> bool {
        let Some(mut graphs) = m.graphs.take() else {
            return true;
        };
        let free = graphs.reserve_with(m, e, priority, t, cue);
        m.graphs = Some(graphs);
        free
    }
    fn submit(&self, e: &mut Desk, cue: Option<&str>, event: &Value, time: f64, elapsed: Option<u64>) {
        let mut row = Map::new();
        row.insert("sample".into(), json!((time * SOURCE_RATE).round() as u64));
        row.insert("cue".into(), json!(cue));
        // velocity, spatial and move are read by the Rust stream under graphMix.spatial.
        for key in ["instance", "gain", "pitch", "priority", "bus", "at", "range", "parameter", "value", "stop", "velocity", "spatial", "move", "voice"] {
            if let Some(v) = event.get(key) {
                row.insert(key.into(), v.clone());
            }
        }
        if let Some(elapsed) = elapsed {
            row.insert("elapsed".into(), json!(elapsed));
        }
        // What a probe measured before the start is heard from its first sample.
        let obstruction = cue.filter(|_| measured(&event["obstruction"])).map(|cue| {
            match event["voice"].as_str() {
                Some(voice) => json!({"sample":row["sample"],"voice":voice,"obstruction":event["obstruction"]}),
                None => json!({"sample":row["sample"],"instance":event["instance"].as_str().unwrap_or(cue),"obstruction":event["obstruction"]}),
            }
        });
        e.row(Value::Object(row));
        if let Some(obstruction) = obstruction {
            e.row(obstruction);
        }
    }
    /// Start the stream again from what the game has going, each sound as far
    /// in as it has reached by now. One from a later tick belongs to a
    /// timeline the game has left.
    pub fn rejoin(&mut self, m: &mut Mixer, e: &mut Desk, sounds: &[Sustained], parameters: &BTreeMap<String, (Value, i64)>) {
        let (tick, now) = (m.tick as i64, e.now());
        if !e.has_stream() {
            return;
        }
        let wide = e.wide();
        e.reset_stream();
        if wide && !self.rooms.is_null() {
            e.row(json!({"sample":(now * SOURCE_RATE).round() as u64 + self.lead,"rooms":self.rooms}));
        }
        self.starts.clear();
        let since = |from: i64, offset: i64| ((tick - from) * PER_TICK as i64 - offset).max(0) as u64;
        for (name, (value, set)) in parameters.iter().filter(|(_, (_, set))| *set <= tick) {
            let event = json!({"parameter":name,"value":value,"tick":tick,"clockTick":tick});
            self.play(m, e, None, &event, now, Some(since(*set, 0)));
        }
        for s in sounds.iter().filter(|s| s.tick <= tick) {
            let mut event = s.event.clone();
            let offset = event["offsetSamples"].as_i64().unwrap_or(0);
            if let Some(o) = event.as_object_mut() {
                o.remove("id");
                o.remove("offsetSamples");
                o.insert("instance".into(), json!(s.instance));
                o.insert("tick".into(), json!(tick));
                o.insert("clockTick".into(), json!(tick));
                if let Some(obstruction) = &s.obstruction {
                    o.insert("obstruction".into(), obstruction.clone());
                }
                if let (true, Some(at)) = (wide, s.travel(tick)) {
                    o.insert("at".into(), json!(at));
                    o.insert("velocity".into(), json!(s.velocity.unwrap_or_default()));
                }
            }
            self.play(m, e, Some(&s.cue), &event, now, Some(since(s.tick, offset)));
        }
    }
    /// `elapsed` source samples of a continuous sound or parameter change
    /// have already passed. Only `rejoin` starts one part way through.
    pub fn play(&mut self, m: &mut Mixer, e: &mut Desk, cue: Option<&str>, event: &Value, when: f64, elapsed: Option<u64>) {
        let tick = event["tick"].as_u64().unwrap_or(m.tick as u64);
        let Some(cue) = cue else {
            if e.has_stream() {
                let t = self.time(e, event, when);
                self.submit(e, None, event, t, elapsed);
            }
            return;
        };
        let Some(def) = self.binding(cue).cloned() else {
            return self.drop_cue(m, cue, "unknownGraph", tick, true, None);
        };
        if !valid_trigger(event) {
            return self.drop_cue(m, cue, "invalidEvent", tick, true, None);
        }
        let key = event["id"].as_str().map(String::from);
        if let Some(key) = &key {
            if self.ids.contains(key) {
                return self.drop_cue(m, cue, "duplicate", tick, true, None);
            }
            if self.ids.len() >= m.seen_limit() {
                self.ids.pop_front();
            }
            self.ids.push_back(key.clone());
        }
        let graph = def["graph"].as_str().unwrap_or_default().to_string();
        let offset = event["offsetSamples"].as_u64().unwrap_or(0);
        let source = self.clips.get(&graph).cloned();
        // Under graphMix.spatial a clip with a position plays in the stream,
        // through the same 3D renderer as the offline mixer. When the stream
        // has failed it keeps the stereo panner below.
        let placed = source.is_some() && !event["at"].is_null() && e.wide() && !e.stream_failed();
        if placed || (e.has_stream() && self.live.contains(&graph)) {
            let t = self.time(e, event, when);
            // Each placed clip is its own stream voice, named by the probe
            // beside the game when occlusion is on.
            let instance = if placed { event["voice"].as_str() } else { Some(event["instance"].as_str().unwrap_or(cue)) }.map(String::from);
            let renamed;
            let sent = if placed {
                let mut copy = event.clone();
                if let Some(o) = copy.as_object_mut() {
                    o.remove("instance");
                }
                if let Some(name) = &instance {
                    copy["instance"] = json!(name);
                }
                renamed = copy;
                &renamed
            } else {
                event
            };
            self.submit(e, Some(cue), sent, t, elapsed.filter(|_| !placed));
            let named = event["voice"].as_str();
            if let Some(name) = named.or(instance.as_deref()) {
                let starts_limit = m.active_limit().max(4096);
                if self.starts.len() >= starts_limit {
                    self.starts.pop_front();
                }
                self.starts.retain(|(k, ..)| k != name);
                self.starts.push_back((name.into(), t, named.is_some()));
            }
            self.scheduled += 1;
            m.counters().scheduled += 1;
            let bus = if bus_index(&event["bus"]).is_some() { &event["bus"] } else { &def["bus"] };
            let mut row = json!({"cue":cue,"bus":bus,"instance":if placed{json!(instance)}else{event["instance"].clone()},
                "time":t,"tick":tick,"graph":graph,"continuous":!placed,"offsetSamples":offset,"clockSample":(t*SOURCE_RATE).round()});
            if let (true, Some((clip, _))) = (placed, &source) {
                let duration = clip.duration() / clamp(event["pitch"].as_f64().unwrap_or(1.) * def["pitch"].as_f64().unwrap_or(1.), 0.22, 4.);
                row["placed"] = json!(true);
                row["duration"] = json!(duration);
                if *bus == "dialogue" || def["duck"] == true {
                    Mixer::duck(e, self.duck(), t, t + duration);
                }
            }
            m.log(row);
            return;
        }
        let Some((clip, info)) = source else {
            return self.drop_cue(m, cue, "unavailable", tick, true, None);
        };
        let bus = bus_index(&event["bus"]).or(bus_index(&def["bus"])).unwrap_or(2);
        let number = |key: &str, default: f64| event[key].as_f64().unwrap_or(default);
        let gain = clamp(number("gain", 1.) * def["gain"].as_f64().unwrap_or(1.), 0., 3.) * self.bus_gain(bus);
        let pitch = clamp(number("pitch", 1.) * def["pitch"].as_f64().unwrap_or(1.), 0.22, 4.);
        let priority = clamp(number("priority", def["priority"].as_f64().unwrap_or(1.)), 0., 5.);
        let range = clamp(number("range", def["range"].as_f64().unwrap_or(20.)), 0.1, 1_000_000.);
        let t = self.time(e, event, when);
        if !self.reserve_with(m, e, priority, t, cue) {
            return self.drop_cue(m, cue, "voiceLimit", tick, true, None);
        }
        let duration = clip.duration() / pitch;
        let at = vector(&event["at"]);
        let mut meta = Meta::new(0, cue, bus, gain);
        meta.at = at;
        meta.range = range;
        meta.priority = priority;
        meta.graph = Some(graph.clone());
        meta.until = t + duration;
        meta.key = key.clone();
        meta.start = t;
        meta.pitch = pitch;
        meta.order = self.scheduled as i64;
        let Some(id) = m.voice(e, meta) else {
            return self.drop_cue(m, cue, "mixerLimit", tick, false, None);
        };
        if at.is_none() {
            let frame = e.at(t);
            e.cancel(Knob::Gain(id), 0);
            e.set(Knob::Gain(id), gain as f32, frame);
        }
        m.file(e, id, &Decoded::Clip(clip), t, pitch, false);
        if BUSES[bus] == "dialogue" || def["duck"] == true {
            Mixer::duck(e, self.duck(), t, t + duration);
        }
        self.scheduled += 1;
        m.counters().scheduled += 1;
        let location = spatial(at, m.camera.as_ref(), range);
        let row = json!({"cue":cue,"bus":BUSES[bus],"time":t,"tick":tick,"gain":gain,"pitch":pitch,"pan":location.pan,"file":null,"graph":graph,
            "id":key,"priority":priority,"range":range,"attenuation":location.gain,"cutoff":location.hz,
            "duration":duration,"offsetSamples":offset,"clockSample":(t*SOURCE_RATE).round(),
            "eventSample":tick*PER_TICK+offset,"sourcePeak":info["levels"]["peak"],"sourceClipped":info["levels"]["clipped"]});
        m.log(row.clone());
        if self.recent.len() >= 32 {
            self.recent.pop_front();
        }
        self.recent.push_back(row);
    }
    /// Rows a SoundProbe measured beside the game: {voice, obstruction}. A
    /// voice that has not started yet takes its first row as it starts, so
    /// it never opens clear and then closes.
    pub fn obstruct(&self, e: &mut Desk, rows: &Value, at: f64) {
        let (Some(rows), true) = (rows.as_array(), e.has_stream()) else {
            return;
        };
        for row in rows {
            let (Some(voice), Some(obstruction)) = (row["voice"].as_str(), Some(&row["obstruction"]).filter(|o| measured(o))) else {
                continue;
            };
            let (start, named) = self.starts.iter().find(|(k, ..)| k == voice).map_or((0., true), |s| (s.1, s.2));
            let target = if named { "voice" } else { "instance" };
            e.row(json!({"sample":(at.max(start)*SOURCE_RATE).round() as u64,target:voice,"obstruction":obstruction}));
        }
    }
    pub fn start_loops(&mut self, m: &mut Mixer, e: &mut Desk, t: f64) {
        for bed in self.plan["loops"].as_array().cloned().unwrap_or_default() {
            let (name, b) = (bed["name"].as_str().unwrap_or_default(), &bed["binding"]);
            let Some(clip) = b["graph"].as_str().and_then(|g| self.clip(g)) else {
                continue;
            };
            let bus = bus_index(&b["bus"]).unwrap_or(1);
            let level = b["gain"].as_f64().unwrap_or(1.).min(2.) * self.bus_gain(bus);
            let pitch = clamp(b["pitch"].as_f64().unwrap_or(1.), 0.4, 2.);
            let mut meta = Meta::new(0, name, bus, level);
            meta.priority = 5.;
            meta.looping = true;
            meta.graph = b["graph"].as_str().map(String::from);
            meta.start = t;
            meta.pitch = pitch;
            meta.order = -1;
            let Some(id) = m.voice(e, meta) else {
                let tick = m.tick as u64;
                self.drop_cue(m, name, "mixerLimit", tick, false, None);
                continue;
            };
            m.file(e, id, &Decoded::Clip(clip), t, pitch, true);
            m.add_bed(id, level, bed["rise"].as_f64().unwrap_or(0.));
        }
    }
    /// The strongest zone at the listener and its send. Zones tied to an
    /// entity were measured beside the game.
    fn zone_send(&self, eye: Option<[f64; 3]>) -> (f64, Option<String>) {
        let mut send = self.tied["send"].as_f64().unwrap_or(0.);
        let mut id = self.tied["zone"].as_str().map(String::from);
        if let Some(eye) = eye {
            for z in self.policy()["zones"].as_array().into_iter().flatten().filter(|z| z["entity"].is_null()) {
                let (Some(center), Some(half)) = (vector(&z["center"]), vector(&z["halfExtents"])) else {
                    continue;
                };
                let d = (0..3).map(|i| ((center[i] - eye[i]).abs() - half[i]).max(0.).powi(2)).sum::<f64>().sqrt();
                let (level, fade) = (z["send"].as_f64().unwrap_or(0.), z["fade"].as_f64().unwrap_or(0.));
                let level = if d == 0. { level } else if d >= fade { 0. } else { level * (1. - d / fade) };
                if level > send {
                    send = level;
                    id = z["id"].as_str().map(String::from);
                }
            }
        }
        (send, id)
    }
    /// Where a SoundProbe found the zones tied to an entity, `{rooms, room}`.
    /// The stream hears it with the listener of the same tick, so a frame
    /// shift moves both at once.
    pub fn place(&mut self, e: &mut Desk, rows: &Value, sample: Option<u64>) {
        let Some(row) = rows.as_array().into_iter().flatten().find(|r| r["rooms"].is_array()) else {
            return;
        };
        self.tied = row["room"].clone();
        self.rooms = row["rooms"].clone();
        if e.wide() {
            e.row(json!({"sample":sample.unwrap_or(self.heard),"rooms":row["rooms"],"cut":row["cut"] == true}));
        }
    }
    /// Move the stream's listener and the send into the zone room.
    pub fn listener(&mut self, e: &mut Desk, camera: Option<&Value>, time: f64) {
        let eye = camera.and_then(|c| vector(&c["eye"]));
        let cut = camera.is_some_and(|c| c["cut"] == true);
        if let (Some(camera), Some(_), true) = (camera, eye, e.has_stream()) {
            if !camera["target"].is_null() {
                let at = (e.now() * SOURCE_RATE).round() as u64 + self.lead;
                let mut listener = json!({"eye":camera["eye"],"target":camera["target"],"roll":camera["roll"].as_f64().unwrap_or(0.),"cut":cut});
                if !camera["up"].is_null() {
                    listener["up"] = camera["up"].clone();
                }
                let sample = at.max((time * SOURCE_RATE).round() as u64);
                self.heard = sample;
                e.row(json!({"sample":sample,"listener":listener}));
            }
        }
        if !self.room {
            return;
        }
        let (send, id) = self.zone_send(eye);
        let frame = e.at(time);
        if cut {
            e.set(Knob::Zone, send as f32, frame);
        } else if self.last_send != Some(send) {
            e.approach(Knob::Zone, send as f32, frame, 0.035);
        }
        self.last_send = Some(send);
        self.zone = id;
    }
    /// State of the stream that plays continuous and placed sounds.
    pub fn continuous(&self, e: &Desk) -> Option<Value> {
        e.has_stream().then_some(())?;
        // Nothing is known of a stream before its first frames.
        let Some(s) = &e.report.stream else { return Some(json!({"ready":true})) };
        Some(match &s.error {
            Some(error) => json!({"ready":false,"error":error}),
            None => json!({"ready":true,"state":parse(&s.state).unwrap_or_default(),"deviceRate":e.rate,"late":s.late,"listenerLeadSamples":self.lead,"cursor":s.cursor}),
        })
    }
    pub fn inspect(&self, e: &Desk, active: &[Meta]) -> Value {
        let voices: Vec<Value> = active
            .iter()
            .filter(|v| v.graph.is_some())
            .map(|v| {
                let voice = e.report.voices.iter().find(|x| x.id == v.id);
                json!({"id":v.key,"cue":v.name,"graph":v.graph,"bus":BUSES[v.bus],"priority":v.priority,"start":v.start,
                    "end":if v.looping||!v.until.is_finite(){Value::Null}else{json!(v.until)},"looping":v.looping,"pitch":v.pitch,
                    "gain":voice.map(|x|x.gain),"pan":voice.and_then(|x|x.pan).unwrap_or(0.),"at":v.at,"ending":v.ending})
            })
            .collect();
        let continuous = self.continuous(e);
        json!({"ready":true,"rate":SOURCE_RATE,"channels":2,"bytes":self.plan["bytes"],"renderMs":self.milliseconds,
            "scheduled":self.scheduled,"dropped":self.dropped,"rebases":self.ticks.grown,
            "limits":self.plan["limits"],"routing":self.policy(),"history":self.recent,"drops":self.drops,
            "continuous":continuous,"samples":self.plan["samples"],
            "clips":self.clips.iter().map(|(id,(_,info))|{let mut row=info.clone();row["id"]=json!(id);row}).collect::<Vec<_>>(),
            "reverb":if self.room{json!({"zone":self.zone,"send":e.report.zone,"target":self.last_send,"impulseBytes":self.plan["impulseBytes"]})}else{Value::Null},
            "active":voices,"meters":{"master":{"peak":e.report.loudest,"clipped":e.report.clipped}},
            "scope":"peak after device limiting","physicalOutput":"unmeasured"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_stream_budgets_preserve_read_caps_and_explicit_zero() {
        let mut limits = json!({"bytes": 10, "fileBytes": 8, "streamBytes": 1_u64 << 40, "streamFileBytes": 25_000_000});
        let (total, largest) = sample_read_limits(&limits);
        assert_eq!(total, addressable_limit((1_u64 << 40) + 10));
        assert_eq!(largest, 25_000_000);
        limits["bytes"] = json!(u64::MAX);
        assert_eq!(sample_read_limits(&limits), (usize::MAX, 25_000_000));
        limits["streamFileBytes"] = json!(0);
        assert_eq!(sample_read_limits(&limits), (usize::MAX, 8));
        limits["bytes"] = json!(0);
        limits["streamBytes"] = json!(0);
        assert_eq!(sample_read_limits(&limits), (0, 0));
    }

    #[test]
    fn valid_trigger_accepts_relaxed_doppler_velocity_and_audible_range() {
        assert!(valid_trigger(&json!({"velocity": [5000.0, -2500.0, 10000.0], "range": 500_000.0})));
        assert!(valid_trigger(&json!({"range": 1_000_000.0})));
        assert!(!valid_trigger(&json!({"velocity": [10_001.0, 0.0, 0.0]})));
        assert!(!valid_trigger(&json!({"range": 1_000_001.0})));
    }
}
