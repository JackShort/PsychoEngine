//! Portable real-time and headless evaluator for PsychoEngine v1 film sequences.
//! Shares the same shot, track, Hermite interpolation, speed-ramp and parameter
//! model as offline film so one authored sequence evaluates identically across
//! browser playback, headless simulation, and offline rendering.
use crate::{ParamSource, ParamSpec, ParamValue, Project, Result, Run, TriggerSpec};
use glam::{DQuat, DVec3, DVec4};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub mod aim;
pub mod framing;
pub mod lights;
pub mod pose;
pub mod steady;

/// The volumes that a shot can turn down with a track `gain.` and the name.
pub const BUSES: [&str; 6] = ["master", "music", "ambient", "effects", "dialogue", "ui"];
/// The most that such a track can give. One leaves the mix of the game as it is.
pub const MAX_GAIN: f64 = 3.;

fn one() -> f64 {
    1.
}
fn rate() -> [u32; 2] {
    [24, 1]
}
fn sensor() -> f64 {
    36.
}
fn default_crop() -> [f64; 4] {
    [0., 0., 1., 1.]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sequence {
    pub version: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default = "rate")]
    pub fps: [u32; 2],
    #[serde(default = "sensor", alias = "sensorWidthMm")]
    pub sensor_mm: f64,
    #[serde(default = "default_crop")]
    pub crop: [f64; 4],
    #[serde(default)]
    pub aspect: Option<[u32; 2]>,
    #[serde(default)]
    pub start_tick: f64,
    pub shots: Vec<Shot>,
    /// Names for points on entities.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub bindings: BTreeMap<String, aim::Binding>,
    #[serde(default)]
    pub cues: Vec<Cue>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub triggers: Vec<SequenceTrigger>,
    /// Lines to read while the frames show, in order and one at a time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<Subtitle>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Subtitle {
    /// The first frame that shows it and the first that doesn't.
    pub range: [u32; 2],
    pub text: crate::caption::Caption,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub frame: u32,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cue {
    pub frame: u32,
    #[serde(default)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceTrigger {
    pub frame: u32,
    pub name: String,
    #[serde(default)]
    pub detail: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shot {
    pub id: String,
    pub range: [u32; 2],
    #[serde(default)]
    pub camera: Option<String>,
    /// With these, `eye` and `target` count from an entity or a binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_from: Option<String>,
    #[serde(default)]
    pub damping_frames: u32,
    /// `eye` and `target` turn with the thing that they count from.
    #[serde(default)]
    pub local: bool,
    /// Two things that the camera keeps in the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framing: Option<framing::Fit>,
    /// What is up in the picture when the camera looks straight down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stabilization: Option<steady::Control>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<crate::grading::Grade>,
    #[serde(default)]
    pub start_tick: Option<f64>,
    #[serde(default = "one")]
    pub speed: f64,
    #[serde(default)]
    pub mute_events: bool,
    #[serde(default)]
    pub dissolve: u32,
    #[serde(default)]
    pub tracks: BTreeMap<String, Track>,
    #[serde(default)]
    pub actors: BTreeMap<String, Actor>,
    #[serde(default)]
    pub params: BTreeMap<String, Track>,
    /// Lights that only this shot has, and lamps of the scene that it dims.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lights: BTreeMap<String, lights::Fixture>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    /// Bends bones and shapes on top of the clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<pose::PoseTrack<Track>>,
    #[serde(default)]
    pub clip: Option<String>,
    #[serde(default)]
    pub tracks: BTreeMap<String, Track>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Track {
    Constant(Number),
    Animated(Curve),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Number {
    Scalar(f64),
    Pair([f64; 2]),
    Vector([f64; 3]),
    Rotation([f64; 4]),
}

impl Number {
    pub fn dim(self) -> u8 {
        match self {
            Self::Scalar(_) => 1,
            Self::Pair(_) => 2,
            Self::Vector(_) => 3,
            Self::Rotation(_) => 4,
        }
    }
    pub fn unpack(self) -> DVec4 {
        match self {
            Self::Scalar(x) => DVec4::splat(x),
            Self::Pair([x, y]) => DVec4::new(x, y, 0., 0.),
            Self::Vector([x, y, z]) => DVec4::new(x, y, z, 0.),
            Self::Rotation(r) => DVec4::from_array(r),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[serde(alias = "step")]
    Hold,
    #[default]
    Linear,
    Cubic,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Curve {
    #[serde(default)]
    pub interpolation: Mode,
    pub keys: Vec<Key>,
    #[serde(default)]
    pub additive: Vec<Layer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    pub weight: f64,
    #[serde(default)]
    pub interpolation: Mode,
    pub keys: Vec<Key>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Key {
    pub frame: u32,
    pub value: Number,
    #[serde(default)]
    pub interpolation: Option<Mode>,
    #[serde(default)]
    pub in_tangent: Option<Number>,
    #[serde(default)]
    pub out_tangent: Option<Number>,
}

fn quat(v: DVec4) -> DQuat {
    DQuat::from_array(v.to_array()).normalize()
}

fn eval_keys(keys: &[Key], default: Mode, t: f64, is_rotation: bool) -> DVec4 {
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
        let mut v = eval_keys(&curve.keys, curve.interpolation, t, is_rotation);
        for layer in &curve.additive {
            let add = eval_keys(&layer.keys, layer.interpolation, t, is_rotation);
            if is_rotation && curve.keys[0].value.dim() == 4 {
                let q = quat(v) * DQuat::IDENTITY.slerp(quat(add), layer.weight);
                v = DVec4::from_array(q.normalize().to_array());
            } else {
                v += add * layer.weight;
            }
        }
        v
    }
    fn validate(&self, range: [u32; 2], dim: u8, is_rotation: bool) -> Result<()> {
        let check = |n: Number, tangent: bool| -> Result<()> {
            if n.dim() != dim {
                return Err(format!("expected {dim} numeric components"));
            }
            if !n.unpack().is_finite() || n.unpack().abs().max_element() > 1e6 {
                return Err("value outside numeric budget".into());
            }
            if is_rotation {
                if tangent {
                    return Err("rotation uses shortest-arc interpolation without tangents".into());
                }
                if (n.unpack().length() - 1.).abs() >= 0.001 {
                    return Err("expected a unit quaternion".into());
                }
            }
            Ok(())
        };
        let check_keys = |keys: &[Key]| -> Result<()> {
            if !(1..=262_144).contains(&keys.len()) {
                return Err("expected 1–262144 keys".into());
            }
            let mut prev = None;
            for k in keys {
                if !(range[0]..=range[1]).contains(&k.frame) {
                    return Err(format!("key at frame {} lies outside shot", k.frame));
                }
                if prev.is_some_and(|p| p >= k.frame) {
                    return Err(format!("keys must be strictly ordered at frame {}", k.frame));
                }
                check(k.value, false)?;
                for n in [k.in_tangent, k.out_tangent].into_iter().flatten() {
                    check(n, true)?;
                }
                prev = Some(k.frame);
            }
            Ok(())
        };
        match self {
            Self::Constant(n) => check(*n, false),
            Self::Animated(c) => {
                check_keys(&c.keys)?;
                if c.additive.len() > 64 {
                    return Err("at most 64 additive layers".into());
                }
                for layer in &c.additive {
                    if !(0.0..=1.0).contains(&layer.weight) {
                        return Err("layer weight must be 0–1".into());
                    }
                    check_keys(&layer.keys)?;
                }
                Ok(())
            }
        }
    }
}

/// Integrate `tracks.speed` continuously using exact 2-point Gauss-Legendre quadrature
/// per frame interval (exact for cubic Hermite speed curves).
fn integrate_speed(track: &Track, start_frame: f64, target_frame: f64) -> f64 {
    if (target_frame - start_frame).abs() < 1e-12 {
        return 0.0;
    }
    let sign = if target_frame >= start_frame { 1.0 } else { -1.0 };
    let lo = start_frame.min(target_frame);
    let hi = start_frame.max(target_frame);
    let steps = ((hi - lo).ceil() as usize).max(1).min(4096);
    let h = (hi - lo) / steps as f64;
    let g = 0.5 / 3.0_f64.sqrt();
    let mut sum = 0.0;
    for i in 0..steps {
        let mid = lo + (i as f64 + 0.5) * h;
        let a = track.value(mid - g * h).x;
        let b = track.value(mid + g * h).x;
        sum += 0.5 * (a + b) * h;
    }
    sum * sign
}

impl Shot {
    pub fn number(&self, key: &str, t: f64, default: f64) -> f64 {
        self.tracks.get(key).map_or(default, |c| c.value(t).x)
    }
    pub fn vector(&self, key: &str, t: f64, default: DVec3) -> DVec3 {
        self.tracks
            .get(key)
            .map_or(default, |c| c.value(t).truncate())
    }
    /// How loud the parts of the mix are, on top of `base`, if anybody has a say in it.
    pub(crate) fn gains(&self, t: f64, base: Option<crate::audio::Gains>) -> Option<crate::audio::Gains> {
        if !self.tracks.keys().any(|k| k.starts_with("gain.")) {
            return base;
        }
        let mut g = base.unwrap_or_default();
        for (key, v) in [
            ("gain.master", &mut g.master),
            ("gain.music", &mut g.music),
            ("gain.ambient", &mut g.ambient),
            ("gain.effects", &mut g.effects),
            ("gain.dialogue", &mut g.dialogue),
            ("gain.ui", &mut g.ui),
        ] {
            if let Some(track) = self.tracks.get(key) {
                *v = (*v * track.value(t).x.clamp(0., MAX_GAIN) as f32).min(4.);
            }
        }
        Some(g)
    }
    /// Where the camera of a frame stands before framing moves it. The same steps as in offline film.
    /// `None` if a thing that it follows or looks at isn't there.
    fn stand(&self, t: f64, base: &crate::Lens, scene: (&Sequence, &aim::Mounts, &aim::Sight)) -> Option<aim::Stand> {
        let (seq, _, see) = scene;
        let place = |v: [f32; 3]| glam::Vec3::from_array(v).as_dvec3();
        let mark = |of: fn(&aim::Trail) -> Option<&aim::Mark>| see.trail.and_then(of);
        let mut eye = self.point(scene, (&self.follow, mark(|t| t.follow.as_ref())), ("eye", place(base.eye)), t)?;
        let mut target = self.point(scene, (&self.look_at, mark(|t| t.look_at.as_ref())), ("target", place(base.target)), t)?;
        let mut fov = f64::from(base.fov);
        let clearance = self.number("clearance", t, 0.0).clamp(0.0, 20.0);
        if clearance > 0.0
            && let Some(ground) = see.ground.filter(|g| g.has_ground())
        {
            let [x, _, z] = eye.as_vec3().to_array();
            if !ground.hole(x, z) {
                eye.y = eye.y.max(f64::from(ground.height(x, z)) + clearance);
            }
        }
        if let Some(track) = self.tracks.get("rotation") {
            target = eye + quat(track.value(t)) * DVec3::NEG_Z;
        }
        if self.tracks.contains_key("focalMm") {
            let focal = self.number("focalMm", t, 35.0).clamp(4.0, 400.0);
            let [sensor_height, crop_h] = seq.sensor();
            // The arc tangent that is behind glam gives the same bits on every platform.
            let half = glam::DVec2::new(crop_h * focal, 0.5 * sensor_height).to_angle();
            fov = (2.0 * half).to_degrees();
        } else if self.tracks.contains_key("fov") {
            fov = self.number("fov", t, fov);
        }
        let clip = |key: &str, own: Option<f32>, none: f32| self.number(key, t, f64::from(own.unwrap_or(none)));
        let mut stand = aim::Stand {
            eye,
            target,
            fov,
            half: glam::DVec2::from_angle((0.5 * fov.clamp(5.0, 155.0)).to_radians()),
            roll: self.number("roll", t, f64::from(base.roll)),
            up: base.up.map(place),
            planes: [
                clip("nearMeters", base.near_meters, crate::DEFAULT_NEAR_METERS),
                clip("farMeters", base.far_meters, crate::DEFAULT_FAR_METERS),
            ],
        };
        if self.stabilization.is_some()
            && let Some(ahead) = stand.ahead()
        {
            stand.up = self.upright(ahead, see.trail);
        }
        Some(stand)
    }
    /// The camera of a frame: the tracks over `base`, which holds what no track sets.
    pub(crate) fn lens(&self, seq: &Sequence, t: f64, base: &crate::Lens, mounts: &aim::Mounts, see: &aim::Sight) -> Option<crate::Lens> {
        let scene = (seq, mounts, see);
        let mut stand = self.stand(t, base, scene)?;
        self.fit(&mut stand, scene);
        let clip = |key: &str, own: Option<f32>, at: f64| if self.tracks.contains_key(key) { Some(at as f32) } else { own };
        Some(crate::Lens {
            eye: stand.eye.as_vec3().to_array(),
            target: stand.target.as_vec3().to_array(),
            fov: stand.fov.clamp(5.0, 155.0) as f32,
            roll: stand.roll as f32,
            up: stand.up.map(|up| up.as_vec3().to_array()),
            gains: self.gains(t, base.gains),
            cut: false,
            focus: self.number("focusMeters", t, f64::from(base.focus)).max(0.0) as f32,
            near_meters: clip("nearMeters", base.near_meters, stand.planes[0]),
            far_meters: clip("farMeters", base.far_meters, stand.planes[1]),
            grade: self.grade(t, base.grade.unwrap_or(see.grade)).or(base.grade),
            film_lights: base.film_lights.iter().cloned().chain(self.lit(t, scene)).take(lights::MAX_CUES).collect(),
            ..base.clone()
        })
    }
    pub fn origin(&self, seq: &Sequence) -> f64 {
        self.start_tick
            .unwrap_or_else(|| seq.start_tick + seq.ticks(self.range[0] as f64))
    }
    pub fn take_tick(&self, seq: &Sequence, frame: f64) -> f64 {
        let distance = if let Some(track) = self.tracks.get("speed") {
            seq.ticks(integrate_speed(track, self.range[0] as f64, frame))
        } else {
            seq.ticks(frame - self.range[0] as f64) * self.speed
        };
        (self.origin(seq) + distance).max(0.0)
    }
}

impl Sequence {
    /// How much wider than high the picture is taken to be.
    fn wide(&self) -> f64 {
        self.aspect.map_or(16.0 / 9.0, |[w, h]| w as f64 / h as f64)
    }
    /// The height of the sensor in millimetres, and the part of it that is used.
    fn sensor(&self) -> [f64; 2] {
        [self.sensor_mm * (self.crop[2] - self.crop[0]) / self.wide(), (self.crop[3] - self.crop[1]).max(0.01)]
    }
    /// The focal length in millimetres of a lens with this cosine and sine of half its angle.
    fn focal(&self, half: glam::DVec2) -> f64 {
        let [height, used] = self.sensor();
        0.5 * height * half.x / (used * half.y)
    }
    pub fn fps_f64(&self) -> f64 {
        self.fps[0] as f64 / self.fps[1] as f64
    }
    pub fn ticks(&self, frames: f64) -> f64 {
        frames * self.fps[1] as f64 * crate::HZ as f64 / self.fps[0] as f64
    }
    pub fn end_frame(&self) -> u32 {
        self.shots.last().map_or(0, |s| s.range[1])
    }
    pub fn duration_seconds(&self) -> f64 {
        self.end_frame() as f64 / self.fps_f64()
    }
    pub fn frame_from_seconds(&self, seconds: f64) -> f64 {
        (seconds * self.fps_f64()).clamp(0.0, self.end_frame() as f64)
    }
    pub fn seconds_from_frame(&self, frame: f64) -> f64 {
        frame / self.fps_f64()
    }
    /// The line of a frame.
    pub fn subtitle(&self, frame: f64) -> Option<&crate::caption::Caption> {
        let next = self.subtitles.partition_point(|s| f64::from(s.range[0]) <= frame);
        let line = &self.subtitles[next.checked_sub(1)?];
        (frame < f64::from(line.range[1])).then_some(&line.text)
    }
    fn check_subtitles(&self) -> Result<()> {
        let mut free = 0;
        for line in &self.subtitles {
            let [from, to] = line.range;
            let wrong = |why: &str| Err(format!("subtitle at frame {from}: {why}"));
            if from < free {
                return wrong("it starts before the one in front of it has ended");
            }
            if to <= from || to > self.end_frame() {
                return wrong("its range needs a frame at least, and ends with the sequence at the latest");
            }
            line.text.validate().or_else(|e| wrong(&e))?;
            free = to;
        }
        Ok(())
    }
    pub fn validate(&self, project: &Project) -> Result<()> {
        if self.version != 1 {
            return Err("expected sequence version 1".into());
        }
        let [n, d] = self.fps;
        if d == 0 || d > 100_000 || n < d || n > 120 * d {
            return Err("fps is a rational pair from 1 to 120 fps".into());
        }
        if !(1..=4096).contains(&self.shots.len()) {
            return Err("expected 1–4096 shots".into());
        }
        if !(4.0..=120.0).contains(&self.sensor_mm) {
            return Err("sensorMm outside 4–120 mm".into());
        }
        self.check_bindings()?;
        self.check_subtitles()?;
        let param_specs = project.game.play.as_ref().map(|h| &h.params);
        let trig_specs = project.game.play.as_ref().map(|h| &h.triggers);
        let mut ids = BTreeSet::new();
        let mut end = 0u32;
        for (i, shot) in self.shots.iter().enumerate() {
            if !crate::valid_id(&shot.id) || !ids.insert(&shot.id) {
                return Err(format!("invalid or repeated shot {}", shot.id));
            }
            let [start, next] = shot.range;
            if start.checked_add(shot.dissolve) != Some(end)
                || next <= end
                || (i > 0 && start <= self.shots[i - 1].range[0])
                || (i >= 2 && start < self.shots[i - 2].range[1])
            {
                return Err(format!(
                    "shot {} must cover frame {end} without gaps or undeclared overlap",
                    shot.id
                ));
            }
            if !(-8.0000001..=8.0000001).contains(&shot.speed) {
                return Err(format!("shot {} speed outside -8..8", shot.id));
            }
            if shot.speed <= 0.0 && !shot.mute_events && !shot.tracks.contains_key("speed") {
                return Err(format!("shot {} requires muteEvents=true for hold or reverse", shot.id));
            }
            shot.check_binds().and_then(|()| shot.check_steady()).and_then(|()| shot.check_lights()).map_err(|e| format!("shot {}: {e}", shot.id))?;
            if !shot.params.is_empty() {
                let specs = param_specs.ok_or("parameter tracks require a scripted host")?;
                for (name, track) in &shot.params {
                    let spec = specs
                        .get(name)
                        .ok_or_else(|| format!("unknown runtime parameter {name}"))?;
                    if !spec.allows(ParamSource::Sequence) {
                        return Err(format!("sequence writer not allowed for parameter {name}"));
                    }
                    track
                        .validate(shot.range, spec.kind.dim(), false)
                        .map_err(|e| format!("shot {} param {name}: {e}", shot.id))?;
                }
            }
            for (k, track) in &shot.tracks {
                let (dim, is_rot) = match k.as_str() {
                    "eye" | "target" | "sun" | "focusOffset" | "grade.gain" | "grade.lift"
                    | "grade.whiteBalance" => (3, false),
                    "rotation" => (4, true),
                    _ => (1, false),
                };
                track
                    .validate(shot.range, dim, is_rot)
                    .map_err(|e| format!("shot {} track {k}: {e}", shot.id))?;
            }
            for (id, actor) in &shot.actors {
                if let Some(pose) = &actor.pose {
                    pose.validate(shot.range).map_err(|e| format!("shot {} actor {id}.pose: {e}", shot.id))?;
                }
                for (k, track) in &actor.tracks {
                    let (dim, is_rot) = match k.as_str() {
                        "translation" | "scale" | "tint" => (3, false),
                        "rotation" => (4, true),
                        _ => (1, false),
                    };
                    track
                        .validate(shot.range, dim, is_rot)
                        .map_err(|e| format!("shot {} actor {id}.{k}: {e}", shot.id))?;
                }
            }
            end = next;
        }
        if self.cues.len() > 65_536 || self.markers.len() > 65_536 || self.triggers.len() > 65_536 {
            return Err("too many cues, markers or triggers".into());
        }
        for trig in &self.triggers {
            if trig.frame >= end {
                return Err(format!("trigger {} at frame {} outside sequence", trig.name, trig.frame));
            }
            let specs = trig_specs.ok_or("sequence triggers require a scripted host")?;
            let spec = specs
                .get(&trig.name)
                .ok_or_else(|| format!("unknown runtime trigger {}", trig.name))?;
            if !spec.allows(ParamSource::Sequence) {
                return Err(format!("sequence writer not allowed for trigger {}", trig.name));
            }
        }
        Ok(())
    }

    pub fn active_views(&self, frame: f64) -> Vec<(&Shot, f64)> {
        let clamped = frame.clamp(0.0, (self.end_frame() as f64 - 1e-6).max(0.0));
        let mut views = self
            .shots
            .iter()
            .filter(|s| clamped >= s.range[0] as f64 && clamped < s.range[1] as f64)
            .map(|s| (s, 1.0))
            .collect::<Vec<_>>();
        if views.is_empty()
            && let Some(last) = self.shots.last()
        {
            views.push((last, 1.0));
        }
        if views.len() == 2 {
            let b = views[1].0;
            let w = ((clamped - b.range[0] as f64) / b.dissolve.max(1) as f64).clamp(0.0, 1.0);
            views[0].1 = 1.0 - w;
            views[1].1 = w;
        }
        views
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceSample {
    pub frame: f64,
    pub seconds: f64,
    pub shot: String,
    pub take_tick: f64,
    pub tick: u32,
    pub alpha: f32,
    pub camera: crate::Lens,
    pub lighting: Value,
    pub params: BTreeMap<String, ParamValue>,
    pub actors: BTreeMap<String, Value>,
    pub cues: Vec<Cue>,
    pub markers: Vec<Marker>,
    pub triggers: Vec<SequenceTrigger>,
}

impl SequenceSample {
    pub fn to_json(&self) -> Value {
        let params: serde_json::Map<String, Value> = self
            .params
            .iter()
            .map(|(k, v)| (k.clone(), v.to_json()))
            .collect();
        json!({
            "frame": self.frame,
            "seconds": self.seconds,
            "shot": self.shot,
            "takeTick": self.take_tick,
            "tick": self.tick,
            "alpha": self.alpha,
            "camera": self.camera,
            "lighting": self.lighting,
            "params": params,
            "actors": self.actors,
            "cues": self.cues,
            "markers": self.markers,
            "triggers": self.triggers,
        })
    }
}

/// Keep the direction and number of boundaries traversed before wrapping.
/// A sample contains each authored row at most once, even for a step spanning
/// many revolutions. Stable sorting preserves author order at equal frames.
struct SequenceCrossings {
    from: f64,
    to: f64,
    turns: i32,
}

impl SequenceCrossings {
    fn crossed(&self, frame: u32) -> bool {
        let x = f64::from(frame);
        match self.turns {
            0 if self.to > self.from => x > self.from && x <= self.to,
            0 => x >= self.to && x < self.from,
            1 => x > self.from || x <= self.to,
            -1 => x < self.from || x >= self.to,
            _ => true,
        }
    }

    fn collect<T: Clone>(&self, items: &[T], frame: impl Fn(&T) -> u32) -> Vec<T> {
        let mut rows: Vec<_> = items.iter().filter(|item| self.crossed(frame(item))).cloned().collect();
        if self.turns > 0 {
            rows.sort_by_key(|item| (f64::from(frame(item)) <= self.from, frame(item)));
        } else if self.turns < 0 {
            rows.sort_by_key(|item| (f64::from(frame(item)) >= self.from, std::cmp::Reverse(frame(item))));
        }
        rows
    }
}

#[derive(Clone, Debug)]
pub struct SequencePlayer {
    pub sequence: Sequence,
    pub frame: f64,
    pub playing: bool,
    pub rate: f64,
    pub looping: bool,
    pub last_sample: Option<SequenceSample>,
}

impl SequencePlayer {
    pub fn load(project: &Project, sequence: Sequence) -> Result<Self> {
        sequence.validate(project)?;
        Ok(Self {
            sequence,
            frame: 0.0,
            playing: false,
            rate: 1.0,
            looping: false,
            last_sample: None,
        })
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn pause(&mut self) {
        self.playing = false;
    }

    pub fn set_speed(&mut self, rate: f64) -> Result<()> {
        if !rate.is_finite() || !(-8.0..=8.0).contains(&rate) {
            return Err("sequence speed must be between -8 and 8".into());
        }
        self.rate = rate;
        Ok(())
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    /// Evaluate the sequence at `frame` without advancing playback state.
    pub fn evaluate(&self, project: &Project, run: &Run, frame: f64) -> Result<SequenceSample> {
        let end = self.sequence.end_frame() as f64;
        let t = frame.clamp(0.0, end);
        let views = self.sequence.active_views(t);
        let (shot, _) = views
            .iter()
            .copied()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("empty sequence")?;
        let take_tick = shot.take_tick(&self.sequence, t);
        let tick = take_tick.floor() as u32;
        let alpha = (take_tick - f64::from(tick)).clamp(0.0, 1.0) as f32;

        let shift = glam::Vec3::from_array(run.frame_shift());
        let mut base = crate::cutscene::blank();
        if let Some(cam_id) = shot.camera.as_deref() {
            if cam_id == "game"
                && let Some(play) = &run.state.play
            {
                let lens = play.camera_across(alpha, run.origin_moved().as_ref());
                base = crate::Lens { cut: false, focus: 0., grade: None, optics: None, arm: None, ..lens };
            } else if let Some(ent) = project.by_id(cam_id)
                && let Some(cam) = &ent.components.camera
            {
                base = crate::Lens {
                    eye: (glam::Vec3::from_array(project.position(ent)) + shift).to_array(),
                    target: (glam::Vec3::from_array(cam.target) + shift).to_array(),
                    fov: cam.fov,
                    near_meters: cam.near_meters,
                    far_meters: cam.far_meters,
                    viewmodel_fov: cam.viewmodel_fov,
                    viewmodel_near_meters: cam.viewmodel_near_meters,
                    viewmodel: cam.viewmodel,
                    ..base
                };
            }
        }
        let mounts = aim::Mounts::new(project, &self.sequence, &|id| run.state.presentation(id, alpha).is_some());
        let see = aim::Sight {
            pose: &|id| {
                let mut p = run.state.presentation(id, alpha)?;
                if let Some(layer) = shot.actors.get(id) {
                    if let Some(tr) = layer.tracks.get("scale") {
                        let v = tr.value(t);
                        p.scale = [v.x as f32, v.y as f32, v.z as f32];
                    }
                    if let Some(tr) = layer.tracks.get("translation") {
                        let v = tr.value(t);
                        p.translation = [v.x as f32, v.y as f32, v.z as f32];
                    }
                    if let Some(tr) = layer.tracks.get("rotation") {
                        p.rotation = quat(tr.value(t)).as_quat().to_array();
                    }
                }
                Some(aim::matrix(p.scale, p.rotation, p.translation))
            },
            bone: &|id, node| run.state.play.as_ref()?.bone(run.nav.stage.as_ref()?, run.state.tick, id, node),
            shift,
            ground: Some(project.game.terrain()),
            grade: project.game.environment.grade.unwrap_or_default(),
            trail: None,
        };
        // Without the thing that it follows the picture stays the game's.
        let game = || run.state.play.as_ref().map(|play| play.camera_across(alpha, run.origin_moved().as_ref()));
        let camera = shot.lens(&self.sequence, t, &base, &mounts, &see).or_else(game).unwrap_or(base);
        camera.validate()?;

        let env = &project.game.environment;
        let sun = shot.vector("sun", t, glam::Vec3::from_array(env.sun).as_dvec3());
        let lighting = json!({
            "sun": if sun.length() > 1e-4 { sun.normalize().to_array() } else { env.sun.map(f64::from) },
            "strength": shot.number("strength", t, f64::from(env.sun_strength)),
            "rain": shot.number("rain", t, f64::from(env.rain)),
            "wind": shot.number("wind", t, f64::from(env.wind)),
            "fog": shot.number("fog", t, f64::from(env.fog)),
            "exposure": shot.number("exposure", t, f64::from(env.exposure)),
        });

        let mut params = BTreeMap::new();
        if let Some(host) = project.game.play.as_ref() {
            for (name, track) in &shot.params {
                if let Some(spec) = host.params.get(name) {
                    let val = ParamValue::from_dvec4(spec.kind, track.param_value(t));
                    let parsed = spec.parse_value(name, &val.to_json())?;
                    params.insert(name.clone(), parsed);
                }
            }
        }

        let mut actors = BTreeMap::new();
        for (id, layer) in &shot.actors {
            let mut obj = serde_json::Map::new();
            if let Some(clip) = &layer.clip {
                obj.insert("clip".into(), json!(clip));
            }
            for (k, track) in &layer.tracks {
                let v = track.value(t);
                let j = match k.as_str() {
                    "translation" | "scale" | "tint" => json!([v.x, v.y, v.z]),
                    "rotation" => json!(quat(v).to_array()),
                    _ => json!(v.x),
                };
                obj.insert(k.clone(), j);
            }
            actors.insert(id.clone(), Value::Object(obj));
        }

        Ok(SequenceSample {
            frame: t,
            seconds: self.sequence.seconds_from_frame(t),
            shot: shot.id.clone(),
            take_tick,
            tick,
            alpha,
            camera,
            lighting,
            params,
            actors,
            cues: Vec::new(),
            markers: Vec::new(),
            triggers: Vec::new(),
        })
    }

    fn sync_run(&self, run: &mut Run, sample: &SequenceSample) -> Result<()> {
        let target_tick = sample.take_tick.ceil() as u32;
        if target_tick == run.state.tick {
            return Ok(());
        }
        if target_tick < run.state.tick {
            run.seek(target_tick)?;
        } else if target_tick <= run.horizon {
            run.seek(target_tick)?;
        } else {
            let limit = run.state.limit;
            let clamped = target_tick.min(limit);
            if clamped > run.state.tick {
                run.advance(clamped - run.state.tick)?;
            }
        }
        Ok(())
    }

    /// Seek to an exact sequence time in seconds without firing intermediate cues.
    pub fn seek_seconds(&mut self, project: &Project, run: &mut Run, seconds: f64) -> Result<SequenceSample> {
        let frame = self.sequence.frame_from_seconds(seconds);
        self.seek_frame(project, run, frame)
    }

    /// Seek to an exact fractional frame without firing intermediate cues.
    pub fn seek_frame(&mut self, project: &Project, run: &mut Run, frame: f64) -> Result<SequenceSample> {
        if !frame.is_finite() {
            return Err("sequence seek frame must be finite".into());
        }
        self.frame = frame.clamp(0.0, self.sequence.end_frame() as f64);
        let pre = self.evaluate(project, run, self.frame)?;
        self.sync_run(run, &pre)?;
        let sample = self.evaluate(project, run, self.frame)?;
        self.last_sample = Some(sample.clone());
        Ok(sample)
    }

    /// Advance the sequence by `dt_seconds`, firing cues/markers/triggers crossed
    /// in `(prev, next]` (forward) or `[next, prev)` (reverse unless `muteEvents`).
    pub fn step(&mut self, project: &Project, run: &mut Run, dt_seconds: f64) -> Result<SequenceSample> {
        if !dt_seconds.is_finite() || dt_seconds < 0.0 || dt_seconds > 10.0 {
            return Err("sequence dt must be between 0 and 10 seconds".into());
        }
        let end = self.sequence.end_frame() as f64;
        let mut prev = self.frame;
        let mut turns = 0;
        if self.playing && dt_seconds > 0.0 && self.rate != 0.0 && end > 0.0 {
            // An explicit seek to the end and a seek to zero are the same
            // starting instant on a loop. Do not refire the event at zero.
            if self.looping && prev == end {
                prev = 0.0;
            }
            let mut next = prev + dt_seconds * self.sequence.fps_f64() * self.rate;
            if self.looping {
                turns = (next / end).floor() as i32;
                next = next.rem_euclid(end);
            } else if next >= end {
                next = end;
                self.playing = false;
            } else if next <= 0.0 {
                next = 0.0;
                self.playing = false;
            }
            self.frame = next;
        }
        let pre = self.evaluate(project, run, self.frame)?;
        self.sync_run(run, &pre)?;
        let mut sample = self.evaluate(project, run, self.frame)?;

        if turns != 0 || (self.frame - prev).abs() > 1e-12 {
            let reverse = turns < 0 || (turns == 0 && self.frame < prev);
            let muted = reverse && self.sequence.active_views(self.frame).first().is_some_and(|(s, _)| s.mute_events);
            if !muted {
                let span = SequenceCrossings { from: prev, to: self.frame, turns };
                sample.cues = span.collect(&self.sequence.cues, |c| c.frame);
                sample.markers = span.collect(&self.sequence.markers, |m| m.frame);
                sample.triggers = span.collect(&self.sequence.triggers, |t| t.frame);
            }
        }
        self.last_sample = Some(sample.clone());
        Ok(sample)
    }

    pub fn active_params(&self) -> Option<&BTreeMap<String, ParamValue>> {
        self.last_sample
            .as_ref()
            .filter(|s| !s.params.is_empty())
            .map(|s| &s.params)
    }

    pub fn status(&self) -> Value {
        json!({
            "loaded": true,
            "title": self.sequence.title,
            "playing": self.playing,
            "frame": self.frame,
            "seconds": self.sequence.seconds_from_frame(self.frame),
            "durationFrames": self.sequence.end_frame(),
            "durationSeconds": self.sequence.duration_seconds(),
            "fps": self.sequence.fps,
            "rate": self.rate,
            "looping": self.looping,
            "subtitle": self.sequence.subtitle(self.frame),
            "sample": self.last_sample.as_ref().map(SequenceSample::to_json),
        })
    }
}

pub fn param_specs_from(project: &Project) -> Option<&BTreeMap<String, ParamSpec>> {
    project.game.play.as_ref().map(|h| &h.params)
}
pub fn trigger_specs_from(project: &Project) -> Option<&BTreeMap<String, TriggerSpec>> {
    project.game.play.as_ref().map(|h| &h.triggers)
}

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use super::*;
    use crate::{Play, Terrain, cook_rules, fixtures};

    fn test_world() -> (Project, Run) {
        let mut p = fixtures::example();
        let mut play = Play::default();
        play.params.insert(
            "fuse.progress".into(),
            serde_json::from_value(json!({"type":"number","default":0.0,"min":0.0,"max":1.0,"slot":0})).unwrap(),
        );
        play.triggers.insert(
            "explosion".into(),
            serde_json::from_value(json!({"description":"Detonate","slot":0})).unwrap(),
        );
        p.game.play = Some(play);
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
                {"id":"mover","name":"Actor","components":{"Driver":{"data":{"rate":1}}}}
            ]
        }))
        .unwrap();
        let src = "return {step(f){return {state:{t:f.tick}}}}";
        p.scripts.insert(p.game.rules.clone(), src.into());
        let run = Run::new(&p, &cook_rules(src).unwrap(), 17, 0).unwrap();
        (p, run)
    }

    #[test]
    fn realtime_sequence_loop_crosses_the_seam_once_in_playback_order() {
        let (project, mut run) = test_world();
        let seq = serde_json::from_value(json!({
            "version":1, "fps":[10,1], "shots":[{"id":"walk","range":[0,10],"camera":"game"}],
            "markers":[{"frame":0,"label":"A"},{"frame":1,"label":"B"},{"frame":4,"label":"C"},{"frame":9,"label":"D"}],
            "cues":[{"frame":0,"cue":"one"},{"frame":9,"cue":"nine"},{"frame":0,"cue":"two"}],
            "triggers":[{"frame":1,"name":"explosion"},{"frame":9,"name":"explosion"}]
        })).unwrap();
        let mut player = SequencePlayer::load(&project, seq).unwrap();
        player.set_looping(true);
        player.play();
        for (start, rate, dt, stop, markers, cues, triggers) in [
            (8.5, 1., 0.3, 1.5, "DAB", "nine,one,two", vec![9, 1]),
            (1.5, -1., 0.3, 8.5, "BAD", "one,two,nine", vec![1, 9]),
            (0., 1., 1., 0., "BCDA", "nine,one,two", vec![1, 9]),
            (0., -1., 1., 0., "DCBA", "nine,one,two", vec![9, 1]),
            (1., 1., 2., 1., "CDAB", "nine,one,two", vec![9, 1]),
            (9., 1., 0.1, 0., "A", "one,two", vec![]),
            (0., -1., 0.1, 9., "D", "nine", vec![9]),
            (10., 1., 0.1, 1., "B", "", vec![1]),
            (4., 0., 1., 4., "", "", vec![]),
        ] {
            player.seek_frame(&project, &mut run, start).unwrap();
            player.set_speed(rate).unwrap();
            let sample = player.step(&project, &mut run, dt).unwrap();
            assert_eq!(player.frame, stop);
            assert_eq!(sample.markers.iter().map(|m| m.label.as_str()).collect::<String>(), markers);
            assert_eq!(sample.cues.iter().map(|c| c.cue.as_str()).collect::<Vec<_>>().join(","), cues);
            assert_eq!(sample.triggers.iter().map(|t| t.frame).collect::<Vec<_>>(), triggers);
        }
        player.sequence.shots[0].mute_events = true;
        player.set_speed(-1.).unwrap();
        player.seek_frame(&project, &mut run, 1.5).unwrap();
        let muted = player.step(&project, &mut run, 0.3).unwrap();
        assert!(muted.cues.is_empty() && muted.markers.is_empty() && muted.triggers.is_empty());
    }

    #[test]
    fn realtime_sequence_hold_seek_reverse_and_cue_crossings() {
        let (project, mut run) = test_world();
        run.advance(10).unwrap();
        let seq: Sequence = serde_json::from_value(json!({
            "version": 1,
            "title": "Bunker Freeze",
            "fps": [24, 1],
            "sensorMm": 36,
            "aspect": [16, 9],
            "shots": [{
                "id": "freeze_pan",
                "range": [0, 24],
                "startTick": 5,
                "speed": 0,
                "muteEvents": true,
                "tracks": {
                    "eye": {"interpolation":"linear","keys":[{"frame":0,"value":[0,2,6]},{"frame":24,"value":[6,2,6]}]},
                    "target": [0, 1, 0],
                    "focalMm": 35
                },
                "params": {
                    "fuse.progress": {"interpolation":"linear","keys":[{"frame":0,"value":0.0},{"frame":24,"value":1.0}]}
                }
            }],
            "cues": [{"frame": 12, "cue": "spark"}],
            "markers": [{"frame": 12, "label": "halfway"}],
            "triggers": [{"frame": 12, "name": "explosion", "detail": {"stage": 1}}]
        }))
        .unwrap();

        let mut player = SequencePlayer::load(&project, seq).unwrap();
        // Hold world at tick 5 while camera and fuse.progress move cleanly
        let s0 = player.seek_frame(&project, &mut run, 0.0).unwrap();
        assert_eq!(run.state.tick, 5);
        assert_eq!(s0.camera.eye[0], 0.0);
        let digest_at_5 = run.state.digest();

        // Seek to non-keyframe 12.5 from below (0 -> 12.5)
        let from_below = player.seek_frame(&project, &mut run, 12.5).unwrap();
        assert_eq!(run.state.tick, 5);
        assert_eq!(run.state.digest(), digest_at_5);
        assert!((from_below.camera.eye[0] - 3.125).abs() < 1e-4);
        assert_eq!(from_below.params["fuse.progress"], ParamValue::Number(12.5 / 24.0));
        assert!(from_below.cues.is_empty()); // seeking never fires intermediate cues

        // Seek to end (24) then back down to 12.5 (from above) -> identical result
        player.seek_frame(&project, &mut run, 24.0).unwrap();
        let from_above = player.seek_frame(&project, &mut run, 12.5).unwrap();
        assert_eq!(from_above.camera, from_below.camera);
        assert_eq!(from_above.params, from_below.params);
        assert_eq!(run.state.digest(), digest_at_5);

        // Restart and step across frame 12 twice -> crosses cue/trigger exactly once each run
        let mut total_cues = 0usize;
        let mut total_triggers = 0usize;
        for _ in 0..2 {
            player.seek_frame(&project, &mut run, 0.0).unwrap();
            player.play();
            for _ in 0..24 {
                let s = player.step(&project, &mut run, 1.0 / 24.0).unwrap();
                total_cues += s.cues.len();
                total_triggers += s.triggers.len();
            }
            // Extra step while paused at end does not double-fire
            let end_step = player.step(&project, &mut run, 1.0 / 24.0).unwrap();
            assert!(end_step.cues.is_empty());
            assert!(end_step.triggers.is_empty());
        }
        assert_eq!(total_cues, 2);
        assert_eq!(total_triggers, 2);
    }

    #[test]
    fn sequence_follow_and_look_at_honor_shot_actor_overrides() {
        let (project, mut run) = test_world();
        let seq: Sequence = serde_json::from_value(json!({
            "version": 1,
            "fps": [24, 1],
            "shots": [{
                "id": "track_mover",
                "range": [0, 24],
                "camera": "camera",
                "take": { "mode": "hold", "at": 0 },
                "follow": "mover",
                "lookAt": "mover",
                "tracks": {
                    "eye": {
                        "keys": [
                            { "frame": 0, "value": [0.0, 2.0, 6.0] }
                        ]
                    }
                },
                "actors": {
                    "mover": {
                        "tracks": {
                            "translation": {
                                "keys": [
                                    { "frame": 0, "value": [0.0, 1.0, 0.0] },
                                    { "frame": 24, "value": [12.0, 1.0, 0.0] }
                                ]
                            }
                        }
                    }
                }
            }]
        }))
        .unwrap();

        let mut player = SequencePlayer::load(&project, seq).unwrap();
        let mid = player.seek_frame(&project, &mut run, 12.0).unwrap();
        assert!((mid.camera.target[0] - 6.0).abs() < 1e-3, "expected target.x near 6.0, got {:?}", mid.camera.target);
        assert!((mid.camera.eye[0] - 6.0).abs() < 1e-3, "expected eye.x near 6.0, got {:?}", mid.camera.eye);
    }
}
