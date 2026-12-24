//! Compile an adaptive score and acoustic routing into an ordinary game
//! library and public graph definitions. Generated code is the fixed,
//! reviewed template in `runtime.psy`. No caller-provided code is evaluated.
use crate::{
    DSP_LIBRARY_JSON, RATE,
    cook::{Files, MAX_DOCUMENT_BYTES, Product, Reply, hash, parse},
    dsp, recipe,
    schema::{MAX_BARRIERS, MAX_EMITTERS, MAX_PORTALS, MAX_ROOMS, MAX_SECTIONS, MAX_STEMS},
    valid_cook_id, wav,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::Result;

pub const MAX_ARRANGEMENT_UNITS: usize = 65_536;
pub const MAX_DEPENDENCY_BYTES: usize = 256 * 1024 * 1024;

type Map<T> = BTreeMap<String, T>;
type Point = [f64; 3];

fn one() -> f32 {
    1.
}
fn yes() -> bool {
    true
}
fn meter() -> u32 {
    4
}
fn quantum() -> u32 {
    1
}
fn speed() -> f32 {
    343.
}
fn every() -> u32 {
    3
}
fn rays() -> u32 {
    5
}
fn all() -> u32 {
    u32::MAX
}
fn smooth() -> f32 {
    45.
}
fn max_ratio() -> f64 {
    1.5
}
fn shift_ms() -> f32 {
    24.
}
fn blend() -> f32 {
    220.
}
fn radius() -> f32 {
    0.32
}
fn reach() -> f32 {
    90.
}
fn loss() -> f32 {
    18.
}
fn corner() -> f32 {
    1250.
}
fn portal_loss() -> f32 {
    2.
}
fn portal_cutoff() -> f32 {
    14000.
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Source {
    Sample {
        file: String,
        #[serde(default)]
        start: usize,
        #[serde(default)]
        end: Option<usize>,
        #[serde(default)]
        beats: Option<u32>,
        #[serde(default)]
        fit_rate: bool,
    },
    Oscillator {
        hz: f32,
    },
    Patch {
        node: String,
        #[serde(default)]
        controls: Map<f32>,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Stem {
    source: Source,
    #[serde(default)]
    pan: f32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Music {
    bpm: f64,
    #[serde(default = "meter")]
    beats_per_bar: u32,
    #[serde(default = "quantum")]
    quantize_beats: u32,
    #[serde(default = "one")]
    fade_beats: f32,
    #[serde(default)]
    offset_samples: u32,
    initial: String,
    stems: Map<Stem>,
    sections: Map<Map<f32>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Emitter {
    source: Source,
    at: Point,
    room: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    pulse: bool,
    #[serde(default)]
    tail_ms: Option<f32>,
    #[serde(default = "radius")]
    radius: f32,
    #[serde(default = "reach")]
    range: f32,
    #[serde(default = "one")]
    reference: f32,
    #[serde(default = "one")]
    gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    doppler: Option<Doppler>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Doppler {
    #[serde(default = "max_ratio")]
    max_ratio: f64,
    #[serde(default = "shift_ms")]
    smooth_ms: f32,
}

const IR_PRESETS: &[&str] = &[
    "room",
    "chamber",
    "hall",
    "cathedral",
    "plate",
    "vault",
    "cavern",
];

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Room {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<f32>,
    send: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ir: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Portal {
    from: String,
    to: String,
    at: Point,
    #[serde(default = "yes")]
    open: bool,
    #[serde(default = "portal_loss")]
    loss_db: f32,
    #[serde(default = "portal_cutoff")]
    cutoff_hz: f32,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Material {
    #[serde(default = "loss")]
    loss_db: f32,
    #[serde(default = "corner")]
    cutoff_hz: f32,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            loss_db: loss(),
            cutoff_hz: corner(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Acoustics {
    rooms: Map<Room>,
    emitters: Map<Emitter>,
    #[serde(default)]
    portals: Map<Portal>,
    #[serde(default)]
    barriers: Map<Material>,
    #[serde(default)]
    unknown: Material,
    #[serde(default = "all")]
    mask: u32,
    #[serde(default = "yes")]
    terrain: bool,
    #[serde(default = "speed")]
    speed_mps: f32,
    #[serde(default = "rays")]
    rays: u32,
    #[serde(default = "every")]
    every_ticks: u32,
    #[serde(default = "smooth")]
    motion_ms: f32,
    #[serde(default = "blend")]
    room_ms: f32,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pin {
    sha256: String,
    sample_rate: usize,
    channels: usize,
    frames: usize,
    bytes: usize,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Arrangement {
    #[serde(default = "quantum")]
    version: u32,
    name: String,
    revision: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    parent_hash: Option<String>,
    #[serde(default)]
    music: Option<Music>,
    #[serde(default)]
    acoustics: Option<Acoustics>,
    #[serde(default)]
    samples: Map<Pin>,
}

fn require(ok: bool, msg: &str) -> Result<()> {
    if !ok {
        return Err(msg.into());
    }
    Ok(())
}

fn id(value: &str) -> Result<()> {
    let first = value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic);
    require(
        first
            && value.len() <= 32
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && !matches!(
                value,
                "constructor"
                    | "prototype"
                    | "toString"
                    | "hasOwnProperty"
                    | "valueOf"
                    | "toLocaleString"
                    | "isPrototypeOf"
                    | "propertyIsEnumerable"
            ),
        "use 1–32 letters, digits or underscores starting with a letter",
    )
}

fn count<T>(map: &Map<T>, min: usize, max: usize, kind: &str) -> Result<()> {
    if !(min..=max).contains(&map.len()) {
        return Err(format!("{kind} requires {min}..{max} entries"));
    }
    for key in map.keys() {
        id(key).map_err(|e| format!("{kind}.{key}: {e}"))?;
    }
    Ok(())
}

fn point(p: Point) -> Result<()> {
    require(
        p.iter().all(|v| v.abs() <= 100_000.),
        "world point outside ±100000 m",
    )
}

fn in_range(v: f32, lo: f32, hi: f32, label: &str) -> Result<()> {
    if !(lo..=hi).contains(&v) {
        return Err(format!("{label} outside {lo}..{hi}"));
    }
    Ok(())
}

#[derive(Default)]
struct Builder {
    graphs: Map<Value>,
    params: Map<Value>,
    pins: Map<Pin>,
    cost: usize,
    timings: Vec<Value>,
}

impl Builder {
    fn parameter(
        &mut self,
        name: &str,
        min: f32,
        max: f32,
        default: f32,
        ms: f32,
    ) -> Result<Value> {
        let value = json!({"default": default, "min": min, "max": max, "smoothMs": ms});
        require(
            self.params.insert(name.into(), value).is_none(),
            "parameter name collision",
        )?;
        Ok(json!({"parameter": name}))
    }

    fn source(
        &mut self,
        voice: &str,
        s: &Source,
        tempo: Option<u64>,
        files: &Files<'_>,
    ) -> Result<Value> {
        Ok(match s {
            Source::Oscillator { hz } => {
                in_range(*hz, 0.1, 20000., "oscillator hz")?;
                self.cost += 2;
                json!({"id": "raw", "type": "oscillator", "hz": hz})
            }
            Source::Patch { node, controls } => {
                self.cost += match node.as_str() {
                    "glass" => 5,
                    "reed" => 11,
                    "air" => 6,
                    _ => return Err("source patch requires glass, reed or air".into()),
                };
                let lib: Value = serde_json::from_str(DSP_LIBRARY_JSON).unwrap();
                for (name, value) in controls {
                    let c = &lib["nodes"][node]["controls"][name];
                    let lo = c["min"].as_f64().ok_or("unknown DSP control")? as f32;
                    let hi = c["max"].as_f64().ok_or("unknown DSP control")? as f32;
                    in_range(*value, lo, hi, name)?;
                }
                json!({"id": "raw", "type": "plugin", "node": node, "plugin": "audio", "controls": controls})
            }
            Source::Sample {
                file,
                start,
                end,
                beats,
                fit_rate,
            } => {
                require(
                    file != "recipe" && entity_id(file),
                    "invalid sample asset ID",
                )?;
                if !self.pins.contains_key(file) {
                    let data = files
                        .get(file)
                        .ok_or_else(|| format!("missing WAV input {file}"))?;
                    let meta = wav::Input::graph(data)?;
                    require(
                        !meta.float && meta.bits == 16 && meta.rate <= 96_000,
                        "sample readers require PCM16 at 8–96 kHz",
                    )?;
                    self.pins.insert(
                        file.clone(),
                        Pin {
                            sha256: hash(data),
                            sample_rate: meta.rate,
                            frames: meta.total_frames,
                            channels: meta.channels,
                            bytes: data.len(),
                        },
                    );
                }
                let pin = &self.pins[file];
                let end = end.unwrap_or(pin.frames);
                require(
                    end <= pin.frames && end.saturating_sub(*start) >= 4,
                    "invalid sample interval",
                )?;
                let frames = (end - start) as u64;
                let mut rate = 1.0f32;
                if let Some(bpm) = tempo {
                    let beats = beats.ok_or("music samples need a loop length in beats")?;
                    require((1..=256).contains(&beats), "beats outside 1..256")?;
                    let goal = u64::from(beats) * 60_000 * pin.sample_rate as u64;
                    if *fit_rate {
                        rate = (frames as f64 * bpm as f64 / goal as f64) as f32;
                        in_range(rate, 0.0625, 4., "fitted sample rate")?;
                    } else {
                        require(
                            frames * bpm == goal,
                            "sample loop is off tempo. Stretch it offline or opt in to fitRate to change its pitch",
                        )?;
                    }
                    let expected =
                        goal as f64 * RATE as f64 / (bpm as f64 * pin.sample_rate as f64);
                    let period =
                        frames as f64 * RATE as f64 / (f64::from(rate) * pin.sample_rate as f64);
                    self.timings.push(json!({"graph": voice, "file": file, "beats": beats,
                        "rate": rate, "targetFrames": expected, "readerFrames": period,
                        "roundingErrorFrames": period - expected, "semitones": 12. * libm::log2(f64::from(rate))}));
                } else {
                    require(
                        beats.is_none() && !*fit_rate,
                        "only music readers accept beats and fitRate",
                    )?;
                }
                self.cost += 6;
                json!({"id": "raw", "type": "sample", "file": file, "start": start, "end": end, "loop": true, "rate": rate})
            }
        })
    }
}

impl Doppler {
    /// A single shared ratio drives the reader or all frequency controls
    /// inside a patch. Confirm the *entire* reachable range before linking.
    fn link(
        &self,
        b: &mut Builder,
        voice: &str,
        source: &Source,
        raw: &mut Value,
    ) -> Result<Value> {
        require(
            (1.01..=2.).contains(&self.max_ratio),
            "doppler.maxRatio outside 1.01..2",
        )?;
        in_range(self.smooth_ms, 0., 1000., "doppler.smoothMs")?;
        // Keep the bounds on the same micro-ratio grid as the controller.
        let low = (1e6 / self.max_ratio).ceil() / 1e6;
        let high = (1e6 * self.max_ratio).floor() / 1e6;
        let id = format!("{voice}_rate");
        let rate = b.parameter(&id, low as f32, high as f32, 1., self.smooth_ms)?;
        let scaled = |label: &str, value: f32, min: f32, max: f32| -> Result<Value> {
            if value * (low as f32) < min || value * (high as f32) > max {
                return Err(format!(
                    "{voice}: doppler takes {label} outside {min}..{max} Hz. Reduce maxRatio or adjust the source"
                ));
            }
            Ok(json!({"parameter": id, "scale": value}))
        };
        match source {
            Source::Sample { .. } => raw["rate"] = rate,
            Source::Oscillator { hz } => raw["hz"] = scaled("hz", *hz, 0., 21600.)?,
            Source::Patch { node, controls } => {
                let lib: Value = serde_json::from_str(DSP_LIBRARY_JSON).unwrap();
                let keys: &[&str] = match node.as_str() {
                    "glass" => &["hz", "overtone", "depth"],
                    "reed" => &["hz", "vibrato", "depth", "cutoff"],
                    "air" => &["center"],
                    _ => return Err("unknown doppler patch".into()),
                };
                for &key in keys {
                    let c = &lib["nodes"][node]["controls"][key];
                    let number = |field: &str| c[field].as_f64().unwrap() as f32;
                    let value = controls
                        .get(key)
                        .copied()
                        .unwrap_or_else(|| number("default"));
                    raw["controls"][key] = scaled(key, value, number("min"), number("max"))?;
                }
            }
        }
        Ok(json!({"min": low, "max": high}))
    }
}

impl Music {
    fn compile(&self, ns: &str, b: &mut Builder, files: &Files<'_>) -> Result<Value> {
        count(&self.stems, 1, MAX_STEMS, "stems")?;
        count(&self.sections, 1, MAX_SECTIONS, "sections")?;
        require(
            self.sections.contains_key(&self.initial),
            "unknown initial score section",
        )?;
        let milli = (self.bpm * 1000.).round();
        require(
            (30_000.0..=300_000.0).contains(&milli) && (self.bpm * 1000. - milli).abs() < 1e-6,
            "music bpm must be 30..300 with up to three decimals",
        )?;
        require(
            (1..=16).contains(&self.beats_per_bar) && (1..=64).contains(&self.quantize_beats),
            "beatsPerBar must be 1..16 and quantizeBeats 1..64",
        )?;
        require(self.offset_samples < 800, "offsetSamples must be 0..799")?;
        let fade = (f64::from(self.fade_beats) * 60_000. / self.bpm) as f32;
        in_range(fade, 0., 10000., "fade time in milliseconds")?;
        for row in self.sections.values() {
            for (key, gain) in row {
                require(self.stems.contains_key(key), "unknown stem in section")?;
                in_range(*gain, 0., 2., "stem gain")?;
            }
        }
        let mut stems = vec![];
        for (key, spec) in &self.stems {
            in_range(spec.pan, -1., 1., "stem pan")?;
            let voice = format!("{ns}_m_{key}");
            let level = format!("{voice}_amp");
            let start = self.sections[&self.initial]
                .get(key)
                .copied()
                .unwrap_or_default();
            let gain = b.parameter(&level, 0., 2., start, fade)?;
            let raw = b.source(&voice, &spec.source, Some(milli as u64), files)?;
            let graph = json!({"continuous": true, "bus": "music", "fade": 0.005, "nodes": [raw,
                {"id": "out", "type": "gain", "input": "raw", "pan": spec.pan, "gain": gain}]});
            b.graphs.insert(voice.clone(), graph);
            b.cost += 1;
            stems.push(json!({"id": key, "voice": voice, "level": level}));
        }
        Ok(json!({
            "milliBpm": milli as u64,
            "meter": self.beats_per_bar,
            "quantum": self.quantize_beats,
            "fadeFrames": (fade * 48.).round() as u32,
            "offset": self.offset_samples,
            "initial": self.initial,
            "stems": stems,
            "sections": self.sections
        }))
    }
}

fn transmission(loss: f32, hz: f32) -> Result<Value> {
    in_range(loss, 0., 96., "lossDb")?;
    in_range(hz, 80., 20000., "cutoffHz")?;
    Ok(json!({"gain": dsp::gain(-loss), "cutoff": hz}))
}

fn entity_id(s: &str) -> bool {
    valid_cook_id(s)
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !matches!(
            s,
            "constructor" | "prototype" | "toString" | "valueOf" | "hasOwnProperty"
        )
}

/// Simple paths are an author-time bound. This prevents a dynamic portal
/// layout from unexpectedly exceeding the gameplay scene-query allowance.
type Routes = Map<Map<Vec<Vec<String>>>>;

fn paths(
    adj: &BTreeMap<&str, Vec<(&str, &str)>>,
    src: &str,
    room: &str,
    visited: &mut BTreeSet<String>,
    path: &mut Vec<String>,
    out: &mut Routes,
) -> Result<()> {
    if room != src {
        let list = out
            .entry(src.to_owned())
            .or_default()
            .entry(room.to_owned())
            .or_default();
        require(
            list.len() < 3,
            "more than three alternative paths between rooms",
        )?;
        list.push(path.clone());
    }
    if path.len() >= 4 {
        return Ok(());
    }
    if let Some(edges) = adj.get(room) {
        for &(key, other) in edges {
            if !visited.insert(other.to_owned()) {
                continue;
            }
            path.push(key.to_owned());
            paths(adj, src, other, visited, path, out)?;
            path.pop();
            visited.remove(other);
        }
    }
    Ok(())
}

impl Acoustics {
    fn compile(&self, ns: &str, b: &mut Builder, files: &Files<'_>) -> Result<(Value, usize)> {
        count(&self.rooms, 1, MAX_ROOMS, "rooms")?;
        count(&self.portals, 0, MAX_PORTALS, "portals")?;
        count(&self.emitters, 1, MAX_EMITTERS, "emitters")?;
        require(
            self.barriers.len() <= MAX_BARRIERS,
            "barrier material budget exceeded",
        )?;
        require(
            matches!(self.rays, 1 | 3 | 5) && (1..=60).contains(&self.every_ticks),
            "rays must be 1, 3 or 5 and everyTicks must be 1..60",
        )?;
        require(self.mask != 0, "mask cannot be empty")?;
        in_range(self.speed_mps, 50., 3000., "speedMps")?;
        in_range(self.motion_ms, 0., 1000., "motionMs")?;
        in_range(self.room_ms, 0., 10000., "roomMs")?;
        let mut rooms = Map::new();
        let mut portals = Map::new();
        let mut barriers = Map::new();
        let mut routes = Routes::new();
        let mut ir_set = BTreeSet::new();
        let mut has_algo = false;
        for room in self.rooms.values() {
            in_range(room.send, 0., 1., "room send")?;
            if let Some(ir) = &room.ir {
                require(
                    IR_PRESETS.contains(&ir.as_str()),
                    "room ir must be room, chamber, hall, cathedral, plate, vault or cavern",
                )?;
                if let Some(size) = room.size {
                    in_range(size, 0., 1., "room size")?;
                }
                ir_set.insert(ir.clone());
            } else {
                let size = room.size.ok_or("room requires size or ir")?;
                in_range(size, 0., 1., "room size")?;
                has_algo = true;
            }
        }
        let ir_presets: Vec<String> = ir_set.into_iter().collect();
        for (key, room) in &self.rooms {
            let mut entry = if room.ir.is_some() {
                json!({"tight": 0., "wide": 0.})
            } else {
                let size = room.size.unwrap_or(0.5);
                let (a, b) = libm::sincosf(size * std::f32::consts::FRAC_PI_2);
                json!({"tight": room.send * b.max(0.), "wide": room.send * a.max(0.)})
            };
            if !ir_presets.is_empty() {
                let weights: Vec<f32> = ir_presets
                    .iter()
                    .map(|p| {
                        if room.ir.as_deref() == Some(p.as_str()) {
                            room.send
                        } else {
                            0.
                        }
                    })
                    .collect();
                entry["ir"] = json!(weights);
            }
            rooms.insert(key.clone(), entry);
        }
        for (key, p) in &self.portals {
            require(
                p.from != p.to && rooms.contains_key(&p.from) && rooms.contains_key(&p.to),
                "portal needs two different declared rooms",
            )?;
            point(p.at)?;
            let t = transmission(p.loss_db, p.cutoff_hz)?;
            portals.insert(
                key.clone(),
                json!({"at": p.at, "open": p.open, "gain": t["gain"], "cutoff": t["cutoff"]}),
            );
        }
        let mut adj: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for (key, link) in &self.portals {
            adj.entry(link.from.as_str())
                .or_default()
                .push((key.as_str(), link.to.as_str()));
            adj.entry(link.to.as_str())
                .or_default()
                .push((key.as_str(), link.from.as_str()));
        }
        for key in self.rooms.keys() {
            let mut seen = BTreeSet::from([key.clone()]);
            paths(&adj, key, key, &mut seen, &mut vec![], &mut routes)?;
        }
        for (key, m) in &self.barriers {
            require(
                key == "@terrain" || entity_id(key),
                "barrier needs a valid physical object ID",
            )?;
            barriers.insert(key.clone(), transmission(m.loss_db, m.cutoff_hz)?);
        }
        let unknown = transmission(self.unknown.loss_db, self.unknown.cutoff_hz)?;

        let mut emitters = vec![];
        for (key, e) in &self.emitters {
            point(e.at)?;
            in_range(e.radius, 0., 50., "emitter radius")?;
            in_range(e.range, 0.1, 10000., "emitter range")?;
            in_range(e.reference, 0.05, e.range, "emitter reference distance")?;
            in_range(e.gain, 0., 2., "emitter gain")?;
            if let Some(body) = &e.body {
                require(entity_id(body), "invalid emitter body")?;
            }
            require(rooms.contains_key(&e.room), "unknown emitter room")?;
            require(
                !e.pulse || e.doppler.is_none(),
                "doppler needs a sustained source, pulse duration is fixed",
            )?;
            let voice = format!("{ns}_s_{key}");
            let mut raw = b.source(&voice, &e.source, None, files)?;
            let pulse = if e.pulse {
                let Source::Sample {
                    file, start, end, ..
                } = &e.source
                else {
                    return Err("a pulse emitter needs a WAV sample".into());
                };
                require(e.enabled, "a pulse uses trigger in place of enabled")?;
                let tail = e.tail_ms.unwrap_or(1200.);
                in_range(tail, 0., 10_000., "pulse tailMs")?;
                let pin = &b.pins[file];
                let length = (end.unwrap_or(pin.frames) - start) as u64;
                raw["loop"] = json!(false);
                let duration = (length * RATE as u64).div_ceil(pin.sample_rate as u64);
                Some(duration + (tail * 48.).round() as u64)
            } else {
                require(e.tail_ms.is_none(), "tailMs applies to a pulse only")?;
                None
            };
            let mut row = json!({
                "id": key, "voice": voice, "body": e.body, "room": e.room, "at": e.at,
                "enabled": e.enabled, "pulse": pulse, "range": e.range, "radius": e.radius,
                "gain": e.gain, "reference": e.reference
            });
            if let Some(doppler) = &e.doppler {
                row["doppler"] = doppler.link(b, &voice, &e.source, &mut raw)?;
            }
            let hz = b.parameter(
                &format!("{voice}_tone"),
                80.,
                20000.,
                20000.,
                self.motion_ms,
            )?;
            let gain = b.parameter(&format!("{voice}_amp"), 0., 2., 0., self.motion_ms)?;
            let pan = b.parameter(&format!("{voice}_pan"), -1., 1., 0., self.motion_ms)?;
            let graph = if ir_presets.is_empty() {
                let tight = b.parameter(&format!("{voice}_tight"), 0., 1., 0., self.room_ms)?;
                let wide = b.parameter(&format!("{voice}_wide"), 0., 1., 0., self.room_ms)?;
                b.cost += 23;
                json!({"continuous": true, "bus": "effects", "fade": 0.003, "nodes": [
                    raw,
                    {"id": "color", "type": "filter", "mode": "lowpass", "input": "raw", "hz": hz},
                    {"id": "main", "type": "gain", "input": "color", "gain": gain, "pan": pan},
                    {"id": "small", "type": "reverb", "input": "main", "mix": 1, "room": 0.22, "damping": 0.68},
                    {"id": "large", "type": "reverb", "input": "main", "mix": 1, "room": 0.88, "damping": 0.24},
                    {"id": "near", "type": "gain", "input": "small", "gain": tight},
                    {"id": "far", "type": "gain", "input": "large", "gain": wide},
                    {"id": "out", "type": "mix", "inputs": ["main", "near", "far"]}
                ]})
            } else {
                let mut nodes = vec![
                    raw,
                    json!({"id": "color", "type": "filter", "mode": "lowpass", "input": "raw", "hz": hz}),
                    json!({"id": "main", "type": "gain", "input": "color", "gain": gain, "pan": pan}),
                ];
                let mut mix_inputs = vec!["main".to_string()];
                b.cost += 4;
                if has_algo {
                    let tight = b.parameter(&format!("{voice}_tight"), 0., 1., 0., self.room_ms)?;
                    let wide = b.parameter(&format!("{voice}_wide"), 0., 1., 0., self.room_ms)?;
                    nodes.push(json!({"id": "small", "type": "reverb", "input": "main", "mix": 1, "room": 0.22, "damping": 0.68}));
                    nodes.push(json!({"id": "large", "type": "reverb", "input": "main", "mix": 1, "room": 0.88, "damping": 0.24}));
                    nodes.push(json!({"id": "near", "type": "gain", "input": "small", "gain": tight}));
                    nodes.push(json!({"id": "far", "type": "gain", "input": "large", "gain": wide}));
                    mix_inputs.push("near".into());
                    mix_inputs.push("far".into());
                    b.cost += 18;
                }
                for (k, preset) in ir_presets.iter().enumerate() {
                    let wet_param =
                        b.parameter(&format!("{voice}_ir_{k}"), 0., 1., 0., self.room_ms)?;
                    let conv_id = format!("conv_{k}");
                    let wet_id = format!("wet_{k}");
                    nodes.push(json!({"id": conv_id, "type": "reverb", "input": "main", "mix": 1, "ir": preset}));
                    nodes.push(json!({"id": wet_id, "type": "gain", "input": conv_id, "gain": wet_param}));
                    mix_inputs.push(wet_id);
                    b.cost += 13;
                }
                b.cost += mix_inputs.len().div_ceil(3);
                nodes.push(json!({"id": "out", "type": "mix", "inputs": mix_inputs}));
                json!({"continuous": true, "bus": "effects", "fade": 0.003, "nodes": nodes})
            };
            b.graphs.insert(voice.clone(), graph);
            emitters.push(row);
        }
        let max_hops = routes
            .values()
            .flat_map(|m| m.values())
            .flatten()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(3);
        let mut out = json!({
            "rooms": rooms, "portals": portals, "routes": routes, "emitters": emitters,
            "barriers": barriers, "unknown": unknown, "mask": self.mask, "terrain": self.terrain,
            "speed": self.speed_mps, "every": self.every_ticks, "rays": self.rays
        });
        if !ir_presets.is_empty() {
            out["irCount"] = json!(ir_presets.len());
            out["hasAlgo"] = json!(has_algo);
        }
        Ok((out, max_hops))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    revision: String,
    #[serde(default)]
    music: Option<Music>,
    #[serde(default)]
    acoustics: Option<Acoustics>,
}

fn arrangement(args: &Value, files: &Files<'_>) -> Result<Arrangement> {
    let Some(data) = files.get("recipe") else {
        return parse(args);
    };
    let mut doc: Arrangement = serde_json::from_slice(data).map_err(|e| e.to_string())?;
    if args.as_object().is_some_and(|o| o.is_empty()) {
        return Ok(doc);
    }
    let patch: Branch = parse(args)?;
    if patch.music.is_some() {
        doc.music = patch.music;
    }
    if patch.acoustics.is_some() {
        doc.acoustics = patch.acoustics;
    }
    doc.parent = Some(doc.revision);
    doc.revision = patch.revision;
    doc.parent_hash = Some(hash(data));
    Ok(doc)
}

pub fn arrange(args: &Value, files: &Files<'_>) -> Reply {
    let mut doc = arrangement(args, files)?;
    require(doc.version == 1, "expected arrangement version 1")?;
    id(&doc.name)?;
    require(
        valid_cook_id(&doc.revision),
        "invalid arrangement revision",
    )?;
    if let Some(parent) = &doc.parent {
        require(
            valid_cook_id(parent) && *parent != doc.revision,
            "expected distinct parent revision",
        )?;
    }
    if let Some(digest) = &doc.parent_hash {
        require(
            doc.parent.is_some() && recipe::digest(digest),
            "invalid parent digest",
        )?;
    }
    require(
        doc.music.is_some() || doc.acoustics.is_some(),
        "arrange requires music or acoustics",
    )?;
    let mut b = Builder::default();
    let music = doc
        .music
        .as_ref()
        .map(|m| m.compile(&doc.name, &mut b, files))
        .transpose()?;
    let compiled_acoustics = doc
        .acoustics
        .as_ref()
        .map(|a| a.compile(&doc.name, &mut b, files))
        .transpose()?;
    let max_hops = compiled_acoustics.as_ref().map_or(3, |(_, h)| *h);
    let acoustics = compiled_acoustics.map(|(v, _)| v);
    let dependency_bytes = b.pins.values().map(|p| p.bytes).sum::<usize>();
    require(
        dependency_bytes <= MAX_DEPENDENCY_BYTES,
        "graph sample inputs exceed 256 MiB",
    )?;
    let num_files = files.len() - usize::from(files.contains_key("recipe"));
    require(
        num_files == b.pins.len(),
        "unreferenced file in arrangement",
    )?;
    // A branch may retire a source or add a different asset. It cannot
    // silently replace the bytes behind a retained project asset ID.
    let branch = files.contains_key("recipe") && args.as_object().is_some_and(|o| !o.is_empty());
    for (id, pin) in &doc.samples {
        match b.pins.get(id) {
            Some(value) if value == pin => {}
            None if branch => {}
            _ => return Err(format!("changed or removed WAV pin {id}")),
        }
    }
    doc.samples = b.pins;
    require(
        b.cost <= MAX_ARRANGEMENT_UNITS,
        "arrangement exceeds continuous processor units budget",
    )?;
    let raw = serde_json::to_vec(&json!(doc)).map_err(|e| e.to_string())?;
    require(
        raw.len() <= MAX_DOCUMENT_BYTES,
        "arrangement document exceeds 16 MiB",
    )?;
    let digest = hash(&raw);
    let runtime = json!({"music": music, "acoustics": acoustics, "revision": digest});
    let code = format!("const C={}\n{}", runtime, include_str!("runtime.psy"));
    require(
        code.len() <= MAX_DOCUMENT_BYTES,
        "generated library exceeds 16 MiB",
    )?;
    let max_scene = doc
        .acoustics
        .as_ref()
        .map_or(0, |s| s.emitters.len() * ((max_hops + 1) * 3 + s.rays as usize));
    let voice_count = b.graphs.len();
    let audio = json!({"parameters": b.params, "graphs": b.graphs});
    let script = format!("{}_control", doc.name);
    let report = json!({
        "version": 1, "name": doc.name, "revision": doc.revision,
        "parent": doc.parent, "parentHash": doc.parent_hash, "recipeSha256": digest,
        "readers": b.timings, "samples": doc.samples,
        "budget": {
            "unitsPerSample": b.cost, "voices": voice_count, "libraryBytes": code.len(),
            "sampleBytes": dependency_bytes, "parameters": b.params.len(), "maxQueries": max_scene
        },
        "install": {"library": doc.name, "script": script, "source": code, "audio": audio}
    });
    Ok((
        report,
        vec![Product::new("source", "application/json", raw)],
    ))
}
