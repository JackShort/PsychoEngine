//! Typed, frame-indexed film data. A timeline is source data, with the same
//! branch, transaction, merge and revert semantics as other route records.
use super::*;
#[path = "retime.rs"]
mod retime;
use glam::{DQuat, DVec4};
use std::collections::{BTreeMap, BTreeSet};

fn one() -> f64 {
    1.
}
fn rate() -> [u32; 2] {
    [24, 1]
}
fn sensor() -> f64 {
    36.
}
fn shutter() -> f64 {
    180.
}
fn f_stop() -> f64 {
    4.
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Sequence {
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default = "rate")]
    pub fps: [u32; 2],
    #[serde(default = "sensor", alias = "sensorWidthMm")]
    pub sensor_mm: f64,
    #[serde(default = "framing::crop")]
    pub crop: [f64; 4],
    #[serde(default)]
    pub aspect: Option<[u32; 2]>,
    #[serde(default = "shutter", alias = "shutterAngle")]
    pub shutter: f64,
    #[serde(default = "f_stop")]
    pub aperture: f64,
    #[serde(default)]
    pub start_tick: f64,
    pub shots: Vec<Shot>,
    #[serde(default)]
    pub bindings: BTreeMap<String, framing::Binding>,
    #[serde(default)]
    pub cues: Vec<Cue>,
    #[serde(default)]
    pub audio: Value,
    #[serde(default)]
    pub markers: Vec<Marker>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Marker {
    pub frame: u32,
    pub label: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Cue {
    pub frame: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_samples: Option<u32>,
    pub cue: String,
    #[serde(default = "one")]
    pub gain: f64,
    #[serde(default = "one")]
    pub pitch: f64,
    #[serde(default)]
    pub bus: Option<String>,
    #[serde(default)]
    pub at: Option<[f32; 3]>,
    #[serde(default)]
    pub caption: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Shot {
    pub id: String,
    pub range: [u32; 2],
    #[serde(default)]
    pub camera: Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub grade: Option<world::grading::Grade>,
    #[serde(default)]
    pub follow: Option<String>,
    #[serde(default)]
    pub look_at: Option<String>,
    #[serde(default)]
    pub focus_on: Option<String>,
    #[serde(default)]
    pub focus_from: Option<String>,
    #[serde(default)]
    pub damping_frames: u32,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub stabilization: Option<stabilize::Control>,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub start_tick: Option<f64>,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(skip)]
    rates: std::sync::OnceLock<retime::Map>,
    #[serde(default)]
    pub mute_events: bool,
    #[serde(default)]
    pub dissolve: u32,
    #[serde(default)]
    pub tracks: BTreeMap<String, Track>,
    #[serde(default)]
    pub actors: BTreeMap<String, Actor>,
    #[serde(default, skip_serializing_if="BTreeMap::is_empty")]
    pub lights: BTreeMap<String, lights::Fixture>,
    #[serde(default, skip_serializing_if="BTreeMap::is_empty")]
    pub params: BTreeMap<String, Track>,
    #[serde(default)]
    pub framing: Option<framing::Fit>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Actor {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<acting::PoseTrack>,
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default)]
    pub tracks: BTreeMap<String, Track>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Track {
    Constant(Number),
    Animated(Curve),
}
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Number {
    Scalar(f64),
    Pair([f64; 2]),
    Vector([f64; 3]),
    Rotation([f64; 4]),
}
impl Number {
    fn dim(&self) -> u8 {
        match self {
            Self::Scalar(_) => 1,
            Self::Pair(_) => 2,
            Self::Vector(_) => 3,
            Self::Rotation(_) => 4,
        }
    }
    fn unpack(self) -> DVec4 {
        match self {
            Self::Scalar(x) => DVec4::splat(x),
            Self::Pair([x, y]) => DVec4::new(x, y, 0., 0.),
            Self::Vector([x, y, z]) => DVec4::new(x, y, z, 0.),
            Self::Rotation(r) => DVec4::from_array(r),
        }
    }
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
enum Mode {
    #[serde(alias = "step")]
    Hold,
    #[default]
    Linear,
    Cubic,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Curve {
    #[serde(default)]
    interpolation: Mode,
    keys: Vec<Key>,
    #[serde(default)]
    additive: Vec<Layer>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Layer {
    weight: f64,
    #[serde(default)]
    interpolation: Mode,
    keys: Vec<Key>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Key {
    frame: u32,
    value: Number,
    #[serde(default)]
    interpolation: Option<Mode>,
    #[serde(default)]
    in_tangent: Option<Number>,
    #[serde(default)]
    out_tangent: Option<Number>,
}
fn quat(v: DVec4) -> DQuat {
    DQuat::from_array(v.to_array()).normalize()
}
fn evaluate(keys: &[Key], default: Mode, t: f64, is_rotation: bool) -> DVec4 {
    let end = keys.partition_point(|k| k.frame as f64 <= t);
    if end == 0 {
        return keys[0].value.unpack();
    }
    let a = &keys[end - 1];
    let v = a.value.unpack();
    let mode = a.interpolation.unwrap_or(default);
    if end == keys.len() || mode == Mode::Hold {
        return v;
    }
    let b = &keys[end];
    let w = b.value.unpack();
    let length = (b.frame - a.frame) as f64;
    let u = (t - a.frame as f64) / length;
    let ease = u * u * (3. - 2. * u);
    if is_rotation && a.value.dim() == 4 {
        let rotation = quat(v).slerp(quat(w), if mode == Mode::Cubic { ease } else { u });
        return DVec4::from_array(rotation.to_array());
    }
    if mode == Mode::Linear {
        return v.lerp(w, u);
    }
    let out = a.out_tangent.map_or(DVec4::ZERO, Number::unpack);
    let input = b.in_tangent.map_or(DVec4::ZERO, Number::unpack);
    v.lerp(w, ease) + length * (out * u * (u - 1.).powi(2) + input * u * u * (u - 1.))
}
impl Track {
    pub fn value(&self, t: f64) -> DVec4 {
        self.sample_value(t, true)
    }
    pub fn param_value(&self, t: f64) -> DVec4 {
        self.sample_value(t, false)
    }
    fn sample_value(&self, t: f64, is_rotation: bool) -> DVec4 {
        let Self::Animated(curve) = self else {
            let Self::Constant(n) = self else {
                unreachable!()
            };
            return n.unpack();
        };
        let mut v = evaluate(&curve.keys, curve.interpolation, t, is_rotation);
        for layer in &curve.additive {
            let add = evaluate(&layer.keys, layer.interpolation, t, is_rotation);
            if is_rotation && curve.keys[0].value.dim() == 4 {
                let q = quat(v) * DQuat::IDENTITY.slerp(quat(add), layer.weight);
                v = DVec4::from_array(q.normalize().to_array())
            } else {
                v += add * layer.weight;
            }
        }
        v
    }
    pub(super) fn validate(&self, range: [u32; 2], dim: u8) -> Result<()> {
        self.validate_inner(range, dim, dim == 4)
    }
    pub(super) fn validate_param(&self, range: [u32; 2], dim: u8) -> Result<()> {
        self.validate_inner(range, dim, false)
    }
    fn validate_inner(&self, range: [u32; 2], dim: u8, is_rotation: bool) -> Result<()> {
        let check = |n: Number, tangent: bool| -> Result<()> {
            ensure!(n.dim() == dim, "expected {dim} numeric components");
            ensure!(
                n.unpack().abs().max_element() <= 1e6,
                "value outside numeric budget"
            );
            if is_rotation {
                ensure!(
                    !tangent,
                    "rotation uses shortest-arc interpolation without tangent vectors"
                );
                ensure!(
                    (n.unpack().length() - 1.).abs() < 0.001,
                    "expected a unit quaternion"
                );
            }
            Ok(())
        };
        let keys = |keys: &[Key]| -> Result<()> {
            ensure!((1..=4096).contains(&keys.len()), "expected 1–4096 keys");
            let mut prev = None;
            for k in keys {
                ensure!(
                    (range[0]..=range[1]).contains(&k.frame),
                    "key at frame {} lies outside shot",
                    k.frame
                );
                ensure!(
                    prev.is_none_or(|p| p < k.frame),
                    "keys must be unique and ordered at frame {}",
                    k.frame
                );
                check(k.value, false)?;
                for n in [k.in_tangent, k.out_tangent].into_iter().flatten() {
                    check(n, true)?;
                }
                prev = Some(k.frame);
            }
            Ok(())
        };
        match self {
            Self::Constant(n) => check(*n, false)?,
            Self::Animated(c) => {
                keys(&c.keys)?;
                ensure!(c.additive.len() <= 8, "at most eight additive layers");
                for layer in &c.additive {
                    ensure!(
                        (0.0..=1.).contains(&layer.weight),
                        "layer weight must be 0–1"
                    );
                    keys(&layer.keys)?;
                }
            }
        }
        Ok(())
    }
}
pub(super) const BUSES: [&str; 6] = ["master", "music", "ambient", "effects", "dialogue", "ui"];
impl Shot {
    pub fn number(&self, key: &str, t: f64, default: f64) -> f64 {
        self.tracks.get(key).map_or(default, |c| c.value(t).x)
    }
    pub fn vector(&self, key: &str, t: f64, default: glam::DVec3) -> glam::DVec3 {
        self.tracks
            .get(key)
            .map_or(default, |c| c.value(t).truncate())
    }
    pub fn binds(&self) -> impl Iterator<Item = &String> {
        [
            &self.follow,
            &self.look_at,
            &self.focus_on,
            &self.focus_from,
        ]
        .into_iter()
        .filter_map(Option::as_ref)
        .chain(self.framing.iter().flat_map(|f| f.subjects.iter()))
        .chain(self.lights.values().flat_map(lights::Fixture::binds))
    }
    fn rates(&self) -> Option<&retime::Map> {
        self.tracks
            .get("speed")
            .map(|v| self.rates.get_or_init(|| retime::Map::build(v, self.range)))
    }
    fn origin(&self, seq: &Sequence) -> f64 {
        self.start_tick
            .unwrap_or_else(|| seq.start_tick + seq.ticks(self.range[0] as f64))
    }
    pub fn time(&self, seq: &Sequence, frame: f64) -> f64 {
        let distance = if let Some(r) = self.rates() {
            seq.ticks(r.at(frame))
        } else {
            seq.ticks(frame - self.range[0] as f64) * self.speed
        };
        self.origin(seq) + distance
    }
    pub fn take_bounds(&self, seq: &Sequence) -> [f64; 2] {
        if let Some(r) = self.rates() {
            return r.distance.map(|f| self.origin(seq) + seq.ticks(f));
        }
        self.range.map(|f| self.time(seq, f as f64))
    }
    pub fn history_keys(&self) -> Vec<f64> {
        self.rates().map_or_else(|| self.range.map(f64::from).to_vec(), retime::Map::monotone_keys)
    }
    pub fn event_time(&self, seq: &Sequence, tick: f64) -> f64 {
        let at = self.origin(seq);
        if let Some(r) = self.rates() {
            return seq.ticks(r.invert((tick - at) / seq.ticks(1.)));
        }
        seq.ticks(self.range[0] as f64) + (tick - at) / self.speed
    }
    pub fn validate(&self, seq: &Sequence, p: &Project) -> Result<()> {
        ensure!(world::valid_id(&self.id), "invalid shot ID");
        if let Some(g)=self.grade {g.validate().map_err(anyhow::Error::msg)?;}
        ensure!(self.range[0] < self.range[1], "empty frame range");
        if let Some(id) = &self.camera {
            if id == "game" {
                ensure!(
                    p.game.play.is_some(),
                    "game camera only applies to scripted worlds"
                )
            } else {
                ensure!(
                    p.by_id(id).is_some_and(|e| e.components.camera.is_some()),
                    "unknown camera {id}"
                )
            }
        }
        if let Some(fit) = &self.framing {
            fit.check(seq)?;
        }
        for id in self.binds() {
            ensure!(world::valid_id(id), "invalid binding {id}");
        }
        ensure!(
            self.camera.is_some() || self.tracks.contains_key("eye"),
            "provide an eye track or camera"
        );
        ensure!(
            self.camera.is_some()
                || self.look_at.is_some()
                || self.tracks.contains_key("target")
                || self.tracks.contains_key("rotation"),
            "provide a target, lookAt binding, rotation or camera"
        );
        ensure!(
            !self.tracks.contains_key("rotation")
                || !self.tracks.contains_key("target") && self.look_at.is_none(),
            "rotation and look-at would both control orientation"
        );
        ensure!(
            self.focus_on.is_none() || !self.tracks.contains_key("focusMeters"),
            "focusOn and focusMeters would both control focus"
        );
        ensure!(
            self.focus_from.is_some() == self.tracks.contains_key("focusMix"),
            "a focus rack needs focusFrom and a focusMix curve"
        );
        ensure!(
            self.focus_on.is_some()
                || self.focus_from.is_none() && !self.tracks.contains_key("focusOffset"),
            "focus tracks require focusOn"
        );
        ensure!(
            self.damping_frames <= 24,
            "dampingFrames may average 0–24 frames on either side of a tracking sample"
        );
        for (k, v) in &self.tracks {
            let dim = match k.as_str() {
                "eye" | "target" | "sun" | "focusOffset" | "grade.gain" | "grade.lift" | "grade.whiteBalance" => 3,
                "grade.stops" | "grade.saturation" | "grade.contrast" | "grade.gamma"
                | "grade.bloom" | "grade.bloomThreshold" | "grade.vignette" | "grade.grain" | "grade.sharpen" => 1,
                "rotation" => 4,
                "focalMm" | "roll" | "aperture" | "focusMeters" | "focusMix" | "exposure"
                | "nearMeters" | "farMeters"
                | "fog" | "wind" | "strength" | "rain" | "clearance" | "shutter" | "speed" => 1,
                _ if k.strip_prefix("gain.").is_some_and(|n| BUSES.contains(&n)) => 1,
                _ => bail!("unknown track {k}"),
            };
            v.validate(self.range, dim)
                .with_context(|| format!("track {k}"))?;
        }
        let [lo, hi] = if let Some(r) = self.rates() {
            ensure!(self.speed == 1., "choose a constant speed or tracks.speed");
            r.speed
        } else {
            [self.speed; 2]
        };
        ensure!(
            lo >= -8.000000001 && hi <= 8.000000001,
            "playback speed must remain between -8 and 8 including cubic overshoot"
        );
        ensure!(
            lo > 0. || self.mute_events,
            "specify muteEvents=true for holds or reverse"
        );
        for tick in self.take_bounds(seq) {
            ensure!(
                (0.0..=world::MAX_TICKS as f64).contains(&tick),
                "invalid take time {tick}"
            );
        }
        if let Some(control) = &self.stabilization { control.check(self)?; }
        lights::check(self,p)?;
        ensure!(self.params.len() <= world::params::MAX_PARAMS, "too many parameter tracks");
        if !self.params.is_empty() {
            let specs = p
                .game
                .host()
                .map(|h| &h.params)
                .context("parameter tracks require a scripted host")?;
            for (name, track) in &self.params {
                let spec = specs
                    .get(name)
                    .with_context(|| format!("unknown runtime parameter {name}"))?;
                ensure!(
                    spec.allows(world::ParamSource::Sequence),
                    "sequence writer not allowed for parameter {name}"
                );
                track
                    .validate_param(self.range, spec.kind.dim())
                    .with_context(|| format!("param {name}"))?;
            }
        }
        ensure!(self.actors.len() <= 128, "too many actor layers");
        for (id, actor) in &self.actors {
            let target = p.by_id(id).with_context(|| format!("unknown actor {id}"))?;
            ensure!(
                p.game.host().is_some()
                    && (target.components.driver.is_some() || target.components.body.is_some()),
                "presentation overrides need a Driver or Body on {id}"
            );
            if let Some(pose) = &actor.pose {
                pose.validate(self.range).with_context(|| format!("actor {id}.pose"))?;
            }
            if let Some(clip) = &actor.clip {
                ensure!(
                    !clip.is_empty() && clip.len() <= 160,
                    "invalid clip on {id}"
                );
            }
            for (k, v) in &actor.tracks {
                let dim = match k.as_str() {
                    "translation" | "scale" | "tint" => 3,
                    "rotation" => 4,
                    "seconds" | "emission" | "opacity" => 1,
                    _ => bail!("unknown actor track {id}.{k}"),
                };
                v.validate(self.range, dim)
                    .with_context(|| format!("actor {id}.{k}"))?;
            }
        }
        Ok(())
    }
}
impl Sequence {
    pub fn ticks(&self, frames: f64) -> f64 {
        frames * self.fps[1] as f64 * world::HZ as f64 / self.fps[0] as f64
    }
    pub fn sample(&self, i: u32) -> u64 {
        u64::from(i) * 48000 * u64::from(self.fps[1]) / u64::from(self.fps[0])
    }
    pub fn end(&self) -> u32 {
        self.shots.last().map_or(0, |s| s.range[1])
    }
    pub fn take_end(&self) -> u32 {
        self.shots
            .iter()
            .flat_map(|s| s.take_bounds(self).map(|t| t.ceil() as u32))
            .max()
            .unwrap_or(0)
    }
    pub fn views(&self, frame: u32) -> Vec<(&Shot, f64)> {
        let mut v = self
            .shots
            .iter()
            .filter(|s| (s.range[0]..s.range[1]).contains(&frame))
            .map(|s| (s, 1.))
            .collect::<Vec<_>>();
        if v.len() == 2 {
            let b = v[1].0;
            let w = ((frame - b.range[0]) as f64 + 0.5) / b.dissolve as f64;
            v[0].1 = 1. - w;
            v[1].1 = w;
        }
        v
    }
    pub fn validate(&self, p: &Project) -> Result<()> {
        ensure!(self.version == 1, "expected sequence version 1");
        let [n, d] = self.fps;
        ensure!(
            d > 0 && d <= 100_000 && n >= d && n <= 120 * d,
            "fps is a rational pair from 1 to 120 fps"
        );
        ensure!(
            (1..=256).contains(&self.shots.len()),
            "expected 1–256 shots"
        );
        ensure!(
            framing::rect(self.crop),
            "crop must be normalized [left,top,right,bottom]"
        );
        if let Some([w, h]) = self.aspect {
            ensure!(
                (1..=10000).contains(&w) && (1..=10000).contains(&h),
                "invalid aspect ratio"
            );
        }
        ensure!(
            (4.0..=120.).contains(&self.sensor_mm),
            "sensorMm outside 4–120 mm"
        );
        ensure!(
            (0.0..=360.).contains(&self.shutter),
            "shutter outside 0–360 degrees"
        );
        ensure!(
            (0.5..=128.).contains(&self.aperture),
            "aperture outside f/0.5 to f/128"
        );
        ensure!(self.bindings.len() <= 128, "too many subject bindings");
        for (id, binding) in &self.bindings {
            binding.check(id)?;
        }
        let mut ids = BTreeSet::new();
        let mut end = 0;
        for (i, shot) in self.shots.iter().enumerate() {
            ensure!(ids.insert(&shot.id), "repeated shot {}", shot.id);
            let [start, next] = shot.range;
            ensure!(
                start.checked_add(shot.dissolve) == Some(end)
                    && next > end
                    && (i == 0 || start > self.shots[i - 1].range[0])
                    && (i < 2 || start >= self.shots[i - 2].range[1]),
                "shot {} must cover frame {end} without gaps or undeclared overlap",
                shot.id
            );
            shot.validate(self, p)
                .with_context(|| format!("shot {}", shot.id))?;
            end = next;
        }
        ensure!(
            self.end() <= 72_000 && self.sample(self.end()) <= 48000 * 600,
            "sequence exceeds 600 seconds"
        );
        ensure!(
            self.take_end() <= p.game.tick_limit,
            "take exceeds this project's tick limit"
        );
        ensure!(
            self.audio.is_null() || self.audio.is_object(),
            "audio must be an object"
        );
        ensure!(
            self.cues.len() <= 4096 && self.markers.len() <= 4096,
            "too many cues or markers"
        );
        for cue in &self.cues {
            ensure!(
                cue.frame < end
                    && world::valid_id(&cue.cue)
                    && (0.0..=3.).contains(&cue.gain)
                    && (0.22..=4.).contains(&cue.pitch),
                "invalid cue {} at {}",
                cue.cue,
                cue.frame
            );
            ensure!(
                u64::from(cue.offset_samples.unwrap_or(0))
                    < self.sample(cue.frame + 1) - self.sample(cue.frame),
                "offsetSamples must be inside cue frame {}",
                cue.frame
            );
            if let Some(bus) = &cue.bus {
                ensure!(BUSES[1..].contains(&bus.as_str()), "unknown bus {bus}");
            }
        }
        for marker in &self.markers {
            ensure!(
                marker.frame < end && marker.label.len() <= 500,
                "invalid marker at {}",
                marker.frame
            );
        }
        Ok(())
    }
}
fn name(id: &str) -> Result<String> {
    let key = format!("film.{}", crate::error::id(id)?);
    ensure!(world::valid_id(&key), "sequence ID is too long");
    Ok(key)
}
fn read<'a>(p: &'a Project, id: &str) -> Result<&'a Value> {
    let row = p
        .routes
        .get(&name(id)?)
        .with_context(|| format!("unknown sequence {id}"))?;
    ensure!(row["kind"] == "film", "route is not a film sequence");
    Ok(&row["timeline"])
}
pub(super) fn parse(p: &Project, a: &Value) -> Result<Sequence> {
    let src = match a.opt("sequence") {
        Some(id) => read(p, id)?,
        None => &a["sequence"],
    };
    ensure!(
        serde_json::to_vec(src)?.len() <= 1_048_576,
        "timeline exceeds 1 MiB"
    );
    let mut sequence: Sequence = serde_json::from_value(src.clone()).context("invalid sequence")?;
    if let Some(fps) = a.get("fps") {
        sequence.fps = serde_json::from_value(fps.clone())?;
    }
    sequence.validate(p)?;
    Ok(sequence)
}
pub(super) fn edit(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    let id = a.text("sequence")?;
    let key = name(id)?;
    if op == "sequence.read" {
        let rev = a.opt("revision").unwrap_or(&s.head);
        let p = store::read(&db.sql, rev)?;
        return Ok(json!({"sequence":id,"revision":rev,"timeline":read(&p,id)?}));
    }
    db.edit(s,op,a,|p|{
        if op=="sequence.create"{ensure!(!p.routes.contains_key(&key),"sequence {id} already exists");}
        else{read(p,id)?;}
        let src=if let Some(replace)=a.get("timeline"){
            ensure!(a.get("keys").is_none()&&a.get("track").is_none()&&a.get("shot").is_none(),"choose a track edit or a replacement timeline");
            replace.clone()
        }else{
            let mut v=read(p,id)?.clone();
            let shot=a.text("shot")?;
            let item=v["shots"].as_array_mut().context("missing shots")?.iter_mut().find(|x|x["id"]==shot).context("unknown shot")?;
            let track=a.text("track")?.trim_start_matches("camera.");
            item["tracks"][track]=json!({"keys":a["keys"],"interpolation":a.opt("interpolation").unwrap_or("linear")});
            v
        };
        let seq=parse(p,&json!({"sequence":src}))?;
        p.routes.insert(key.clone(),json!({"kind":"film","id":key,"timeline":src}));
        Ok(json!({"sequence":id,"shots":seq.shots.len(),"frames":seq.end(),"digest":world::fingerprint(&seq)}))
    })
}
