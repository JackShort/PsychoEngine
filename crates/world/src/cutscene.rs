//! Sequences that a game starts itself, from `game.play.sequences`: which part of the film format a
//! running game can show, the check of a project, and what a sequence says at one of its frames.
//! How the world plays them is in `arcade/cutscene.rs`.
use crate::sequence::{
    Cue, MAX_GAIN, Marker, Sequence, SequenceTrigger, Shot, Track, aim,
    pose::{self, PoseTrack},
};
use crate::{
    Lens, ParamValue, Project, Result,
    climate::Weather,
    grading::{Grade, Optics},
    valid_id,
    visual::{evaluator::Rig, film},
};
use aim::{Mounts, Sight, Trail};
use glam::{DQuat, DVec3, DVec4, Vec3};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub const MAX_SEQUENCES: usize = 64;
/// A skip fires all triggers and markers that are left in one tick, so a sequence has no more than
/// a tick can carry. Those of the host and the script have a budget of their own.
pub const MAX_TRIGGERS: usize = crate::params::MAX_TRIGGERS_PER_TICK;
pub const MAX_MARKERS: usize = 64;
pub const MAX_CUES: usize = 1024;
pub const MAX_CUES_PER_FRAME: usize = 8;
pub const MAX_SHOTS: usize = 256;
/// One hour at normal speed.
pub const MAX_TICKS: f64 = 216_000.;

const LIGHT: [&str; 6] = ["sun", "strength", "fog", "rain", "wind", "exposure"];
const CAMERA: [&str; 14] = [
    "eye", "target", "rotation", "focalMm", "fov", "roll", "focusMeters", "focusMix", "focusOffset", "aperture", "shutter",
    "nearMeters", "farMeters", "clearance",
];
const GRADE: [&str; 12] = [
    "grade.stops", "grade.whiteBalance", "grade.contrast", "grade.saturation", "grade.lift", "grade.gain", "grade.gamma",
    "grade.vignette", "grade.bloom", "grade.bloomThreshold", "grade.sharpen", "grade.grain",
];
const GAIN: [&str; 6] = ["gain.master", "gain.music", "gain.ambient", "gain.effects", "gain.dialogue", "gain.ui"];
/// An aperture that blurs next to nothing, for a camera without one.
const PINHOLE: f32 = 128.;
const ACTOR: [&str; 7] = ["translation", "rotation", "scale", "tint", "emission", "opacity", "seconds"];

pub type Programs = BTreeMap<String, Arc<Program>>;

/// A sequence with what it needs of the scene.
#[derive(Clone, Debug)]
pub struct Program {
    pub sequence: Sequence,
    /// The frame from which each shot is on screen. A dissolve is a cut at its middle.
    cuts: Vec<f64>,
    /// The scene's cameras, in the frame that the level opened in.
    cameras: BTreeMap<String, Lens>,
    /// The things that shots follow, look at or focus on.
    mounts: Mounts,
    /// The models of the actors that shots pose.
    models: BTreeMap<String, Posed>,
}
/// The model of an actor that a shot poses.
#[derive(Clone, Debug)]
struct Posed {
    asset: String,
    /// The bones that have a role in it.
    roles: BTreeMap<String, usize>,
}
impl Posed {
    fn new(p: &Project, id: &str) -> Option<Self> {
        let asset = p.by_id(id)?.components.visual.as_ref()?.asset.clone()?;
        let roles = p.assets.get(&asset)?.settings["character"]["skeleton"]["roles"].as_object();
        let roles = roles.into_iter().flatten().filter_map(|(role, i)| Some((role.clone(), usize::try_from(i.as_u64()?).ok()?)));
        Some(Self { roles: roles.collect(), asset })
    }
    fn bone(&self, rig: &Rig, label: &str) -> Result<usize> {
        pose::bone(rig, label, |role| self.roles.get(role).copied())
    }
}

/// What a shot sets of one actor. A field without a track stays with the game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Write {
    pub translation: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub scale: Option<[f32; 3]>,
    pub tint: Option<[f32; 3]>,
    pub emission: Option<f32>,
    pub opacity: Option<f32>,
    pub clip: Option<String>,
    pub seconds: Option<f32>,
}

/// All that a sequence writes in a tick. Later writes replace earlier ones.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Writes {
    pub params: BTreeMap<String, ParamValue>,
    pub light: BTreeMap<String, DVec4>,
    pub actors: BTreeMap<String, Write>,
}

fn quat(v: DVec4) -> DQuat {
    DQuat::from_array(v.to_array()).normalize()
}
fn within(v: DVec4, lo: f64, hi: f64) -> [f32; 3] {
    v.truncate().clamp(DVec3::splat(lo), DVec3::splat(hi)).as_vec3().to_array()
}

impl Program {
    /// `posed` are the entities that have a pose while the game runs.
    fn new(p: &Project, raw: &Value, posed: &BTreeSet<String>) -> Result<Self> {
        let mut sequence: Sequence = serde_json::from_value(raw.clone()).map_err(|e| e.to_string())?;
        sequence.cues.sort_by_key(|c| c.frame);
        sequence.markers.sort_by_key(|m| m.frame);
        sequence.triggers.sort_by_key(|t| t.frame);
        let cuts = sequence.shots.iter().map(|s| f64::from(s.range[0]) + f64::from(s.dissolve) * 0.5).collect();
        let mut cameras = BTreeMap::new();
        for id in sequence.shots.iter().filter_map(|s| s.camera.as_deref()).filter(|id| *id != "game") {
            if let Some(e) = p.by_id(id)
                && let Some(c) = &e.components.camera
            {
                let lens = Lens {
                    eye: p.position(e),
                    target: c.target,
                    fov: c.fov.clamp(5., 155.),
                    near_meters: c.near_meters,
                    far_meters: c.far_meters,
                    viewmodel_fov: c.viewmodel_fov,
                    viewmodel_near_meters: c.viewmodel_near_meters,
                    viewmodel: c.viewmodel,
                    grade: c.grade,
                    optics: c.optics,
                    ..blank()
                };
                cameras.insert(id.to_string(), lens);
            }
        }
        let mounts = Mounts::new(p, &sequence, &|id| posed.contains(id));
        let bent = sequence.shots.iter().flat_map(|s| &s.actors).filter(|(_, a)| a.pose.is_some());
        let models = bent.filter_map(|(id, _)| Some((id.clone(), Posed::new(p, id)?))).collect();
        Ok(Self { sequence, cuts, cameras, mounts, models })
    }
    pub fn end(&self) -> f64 {
        f64::from(self.sequence.end_frame())
    }
    /// The frame after `ticks`. Worked out anew each time, so nothing adds up.
    pub fn frame(&self, ticks: u32, speed: f64) -> f64 {
        let [n, d] = self.sequence.fps.map(f64::from);
        f64::from(ticks) * n * speed / (d * f64::from(crate::HZ))
    }
    /// The place in the list of the shot on screen.
    pub fn shot(&self, frame: f64) -> usize {
        self.cuts.partition_point(|&cut| cut <= frame).saturating_sub(1)
    }
    /// The camera of a frame. `own` is the game's own camera.
    pub fn lens(&self, frame: f64, own: &Lens, see: &Sight) -> Lens {
        let place = self.shot(frame);
        let shot = &self.sequence.shots[place];
        let see = &Sight { trail: see.trail.filter(|t| t.shot == place), grade: own.grade.unwrap_or(see.grade), ..*see };
        // An actor of another level or a free slot of a pool isn't there either. The picture stays the
        // game's then, but the shot goes on to be heard.
        let gains = shot.gains(frame, own.gains);
        let Some(lens) = shot.lens(&self.sequence, frame, &self.base(shot, own, see), &self.mounts, see) else {
            return Lens { gains, ..own.clone() };
        };
        Lens { grade: lens.grade.or(own.grade), optics: self.optics(shot, frame, &lens, see), gains, ..lens }
    }
    /// What the tracks of a shot go over.
    fn base(&self, shot: &Shot, own: &Lens, see: &Sight) -> Lens {
        let aimed = shot.follow.is_some()
            || shot.look_at.is_some()
            || ["eye", "target", "rotation"].iter().any(|k| shot.tracks.contains_key(*k));
        match shot.camera.as_deref() {
            None => blank(),
            // A camera of another level isn't there.
            Some(id) => match self.cameras.get(id) {
                Some(lens) => {
                    let near = |p: [f32; 3]| (Vec3::from_array(p) + see.shift).to_array();
                    Lens { eye: near(lens.eye), target: near(lens.target), ..lens.clone() }
                }
                None => Lens { arm: own.arm.clone().filter(|_| !aimed), ..own.clone() },
            },
        }
    }
    /// Whether the picture of a frame depends on where something is.
    pub fn bound(&self, frame: f64) -> bool {
        self.sequence.shots[self.shot(frame)].bound()
    }
    /// Whether the camera of a frame depends on the ticks before.
    pub fn trails(&self, frame: f64) -> bool {
        self.sequence.shots[self.shot(frame)].trails()
    }
    /// What the camera of a frame keeps, one tick after `old`. `own` is the game's own camera.
    pub fn trail(&self, frame: f64, old: Option<&Trail>, speed: f64, own: &Lens, see: &Sight) -> Option<Trail> {
        let place = self.shot(frame);
        let shot = &self.sequence.shots[place];
        if !shot.trails() {
            return None;
        }
        shot.trail((place, frame), old, self.frame(1, speed), &self.base(shot, own, see), (&self.sequence, &self.mounts, see))
    }
    /// Depth of field and motion blur. The focus is at the target if nothing sets it.
    fn optics(&self, shot: &Shot, frame: f64, lens: &Lens, see: &Sight) -> Option<Optics> {
        let read = |key: &str| shot.tracks.get(key).map(|track| track.value(frame).x as f32);
        let (aperture, shutter, focus) = (read("aperture"), read("shutter"), read("focusMeters"));
        if lens.optics.is_none() && aperture.is_none() && shutter.is_none() {
            return None;
        }
        let s = &self.sequence;
        let aspect = s.aspect.map_or(16. / 9., |[w, h]| f64::from(w) / f64::from(h));
        let mut o = lens.optics.unwrap_or(Optics {
            focus_meters: Vec3::from_array(lens.eye).distance(Vec3::from_array(lens.target)),
            aperture: PINHOLE,
            sensor_height_mm: (s.sensor_mm * (s.crop[2] - s.crop[0]) / aspect) as f32,
            max_radius_px: 10.,
            blades: 0,
            shutter_angle: 0.,
        });
        let least = aim::nearest_focus(lens.fov, o.sensor_height_mm);
        let tracked = shot.focus(frame, lens, least, (s, &self.mounts, see));
        o.focus_meters = tracked.or(focus).unwrap_or(o.focus_meters);
        o.aperture = aperture.unwrap_or(o.aperture);
        o.shutter_angle = shutter.unwrap_or(o.shutter_angle);
        Some(o)
    }
    /// Where the camera stands at a frame.
    pub fn place(&self, frame: f64, own: &Lens, see: &Sight) -> [f32; 3] {
        self.lens(frame, own, see).eye
    }
    /// The frame of the next cut after this one, if one follows.
    pub fn next_cut(&self, frame: f64) -> Option<f64> {
        self.cuts.get(self.shot(frame) + 1).copied()
    }
    /// What shot `i` says at a frame.
    pub fn write(&self, i: usize, frame: f64, specs: &BTreeMap<String, crate::ParamSpec>, shift: [f32; 3], out: &mut Writes) {
        let shot = &self.sequence.shots[i];
        let [start, end] = shot.range.map(f64::from);
        let t = frame.clamp(start, end);
        for (name, track) in &shot.params {
            let Some(spec) = specs.get(name) else { continue };
            let value = ParamValue::from_dvec4(spec.kind, track.param_value(t));
            if let Ok(value) = spec.parse_value(name, &value.to_json()) {
                out.params.insert(name.clone(), value);
            }
        }
        for key in LIGHT {
            if let Some(track) = shot.tracks.get(key) {
                out.light.insert(key.into(), track.value(t));
            }
        }
        for (id, actor) in &shot.actors {
            let w = out.actors.entry(id.clone()).or_default();
            if let Some(clip) = &actor.clip {
                w.clip = Some(clip.clone());
                w.seconds = Some(self.sequence.seconds_from_frame(t - start).clamp(0., 1e6) as f32);
            }
            for (key, track) in &actor.tracks {
                let v = track.value(t);
                match key.as_str() {
                    "translation" => {
                        let at = DVec4::from((v.truncate() + Vec3::from_array(shift).as_dvec3(), 0.));
                        w.translation = Some(within(at, -100_000., 100_000.))
                    }
                    "rotation" => w.rotation = Some(quat(v).as_quat().normalize().to_array()),
                    "scale" => w.scale = Some(within(v, 0.0001, 1000.).map(|x| x.max(0.0001))),
                    "tint" => w.tint = Some(within(v, 0., 64.)),
                    "emission" => w.emission = Some(v.x.clamp(0., 1e4) as f32),
                    "opacity" => w.opacity = Some(v.x.clamp(0., 1.) as f32),
                    "seconds" => w.seconds = Some(v.x.clamp(0., 1e6) as f32),
                    _ => {}
                }
            }
        }
    }
    /// How the shot on screen at a frame poses its actors. `rig` has the bones of an actor's model.
    pub fn poses<'a>(&self, frame: f64, rig: impl Fn(&str) -> Option<&'a Rig>, shift: [f32; 3]) -> BTreeMap<String, film::Pose> {
        let shot = &self.sequence.shots[self.shot(frame)];
        let bent = shot.actors.iter().filter_map(|(id, actor)| Some((id, actor.pose.as_ref()?, self.models.get(id)?, rig(id)?)));
        let posed = bent.filter_map(|(id, track, model, rig)| {
            let mut pose = self.bend(shot, frame, (track, model, rig)).ok()?;
            pose.places().for_each(|at| *at = (Vec3::from_array(*at) + Vec3::from_array(shift)).to_array());
            let pose = pose.bounded();
            pose.validate().ok()?;
            Some((id.clone(), pose))
        });
        posed.collect()
    }
    fn bend(&self, shot: &Shot, frame: f64, (track, model, rig): (&PoseTrack<Track>, &Posed, &Rig)) -> Result<film::Pose> {
        let [start, end] = shot.range.map(f64::from);
        let t = frame.clamp(start, end);
        track.sample(&model.asset, |label| model.bone(rig, label), t, self.sequence.seconds_from_frame(t - start))
    }
    /// Whether the shot on screen at a frame sets this parameter.
    pub fn owns_param(&self, frame: f64, name: &str) -> bool {
        self.sequence.shots[self.shot(frame)].params.contains_key(name)
    }
    pub fn triggers(&self, after: f64, to: f64) -> &[SequenceTrigger] {
        crossed(&self.sequence.triggers, |v| v.frame, after, to)
    }
    pub fn markers(&self, after: f64, to: f64) -> &[Marker] {
        crossed(&self.sequence.markers, |v| v.frame, after, to)
    }
    pub fn cues(&self, after: f64, to: f64) -> &[Cue] {
        crossed(&self.sequence.cues, |v| v.frame, after, to)
    }
}
/// The rows of a sorted list whose frame is later than `after` and not later than `to`.
fn crossed<T>(rows: &[T], frame: impl Fn(&T) -> u32, after: f64, to: f64) -> &[T] {
    let until = |t: f64| rows.partition_point(|v| f64::from(frame(v)) <= t);
    let start = until(after);
    &rows[start..until(to).max(start)]
}
/// The camera of a shot that names none and has no track for something.
pub(crate) fn blank() -> Lens {
    Lens {
        eye: [0., 4., 7.],
        target: [0.; 3],
        fov: 49.,
        roll: 0.,
        up: None,
        cut: false,
        focus: 0.,
        near_meters: None,
        far_meters: None,
        viewmodel_fov: None,
        viewmodel_near_meters: None,
        viewmodel: None,
        grade: None,
        optics: None,
        arm: None,
        probe_target: None,
        film_lights: Vec::new(),
        gains: None,
    }
}
/// Two cameras between which the picture can go without a jump in its blur and its colours. `grade`
/// is that of a camera without one.
pub(crate) fn alike(mut a: Lens, b: &Lens, grade: Grade) -> Lens {
    a.optics = a.optics.or(b.optics.map(|o| Optics { aperture: PINHOLE, shutter_angle: 0., ..o }));
    a.grade = a.grade.or(b.grade.map(|_| grade));
    a
}
/// Set the parts of the weather that a sequence has tracks for.
pub(crate) fn shine(w: &mut Weather, light: &BTreeMap<String, DVec4>) {
    for (key, v) in light {
        match key.as_str() {
            "sun" => {
                if let Some(sun) = v.truncate().try_normalize() {
                    w.sun = sun.as_vec3().to_array()
                }
            }
            "strength" => w.sun_strength = v.x.clamp(0., 10.) as f32,
            "fog" => w.fog = v.x.clamp(0., 4.) as f32,
            "rain" => w.rain = v.x.clamp(0., 1.) as f32,
            "wind" => w.wind = v.x.clamp(-10., 10.) as f32,
            "exposure" => w.exposure = (v.x as f32).clamp(0.1, 4.),
            _ => {}
        }
    }
}

fn sources(p: &Project) -> Option<&BTreeMap<String, Value>> {
    p.game.play.as_ref().map(|play| &play.sequences).filter(|m| !m.is_empty())
}
/// The roles of bones that the sequences name. An export keeps these of its models.
pub fn roles(p: &Project) -> BTreeSet<String> {
    let all = || sources(p).into_iter().flat_map(BTreeMap::values);
    let bound = all().filter_map(|raw| raw["bindings"].as_object()).flat_map(|all| all.values());
    let bound = bound.filter_map(|b| Some(b["rig"]["role"].as_str()?.to_string()));
    let shots = all().filter_map(|raw| raw["shots"].as_array()).flatten();
    let actors = shots.filter_map(|shot| shot["actors"].as_object()).flat_map(|all| all.values());
    let poses = actors.filter_map(|a| PoseTrack::<Track>::deserialize(a.get("pose")?).ok());
    let bent = poses.flat_map(|pose| pose.bones().filter_map(|b| Some(b.strip_prefix("role:")?.to_string())).collect::<Vec<_>>());
    bound.chain(bent).collect()
}
/// The sequences of a checked project.
pub fn programs(p: &Project) -> Programs {
    let Some(all) = sources(p) else { return Programs::new() };
    let posed = crate::arcade::scene_graph_actor_ids(p);
    all.iter().filter_map(|(name, raw)| Some((name.clone(), Arc::new(Program::new(p, raw, &posed).ok()?)))).collect()
}

/// The first field that isn't in the list.
fn stray<'a>(v: &'a Value, known: &[&str]) -> Option<&'a str> {
    v.as_object()?.keys().map(String::as_str).find(|k| !known.contains(k))
}
fn check_fields(raw: &Value) -> Result<()> {
    let known = [
        "version", "title", "fps", "sensorMm", "sensorWidthMm", "crop", "aspect", "shots", "bindings", "cues", "markers",
        "triggers", "subtitles",
    ];
    match stray(raw, &known) {
        Some("startTick") => {
            return Err("startTick picks the time of a recorded take. A running game has none, so leave it out".into());
        }
        Some(k) => return Err(format!("a running game doesn't read the field {k}")),
        None => {}
    }
    for (name, v) in raw["bindings"].as_object().into_iter().flatten() {
        // `screen` is what a review of a film compares with. It moves nothing.
        let known = ["entity", "offset", "rig", "socket", "center", "size", "part", "screen"];
        if let Some(k) = stray(v, &known).or_else(|| stray(&v["rig"], &["node", "role", "socket", "part"])) {
            return Err(format!("binding {name}: a running game doesn't read the field {k}"));
        }
        if !v["part"].is_null() && v["part"] != "full" {
            return Err(format!("binding {name}: part is \"full\". Name the point with offset, socket or rig"));
        }
    }
    let rows = |key: &str| raw[key].as_array().into_iter().flatten();
    for shot in rows("shots") {
        let id = &shot["id"];
        let known = [
            "id", "range", "camera", "follow", "lookAt", "local", "dampingFrames", "focusOn", "focusFrom", "grade", "dissolve",
            "tracks", "actors", "params", "lights", "framing", "stabilization",
        ];
        match stray(shot, &known) {
            Some(k @ ("startTick" | "speed" | "muteEvents")) => {
                return Err(format!(
                    "shot {id}: {k} is for a recorded take. A running game goes on at its own pace, so leave it out"
                ));
            }
            Some(k) => return Err(format!("shot {id}: a running game doesn't read the field {k}")),
            None => {}
        }
        if let Some(k) = stray(&shot["tracks"], &[&CAMERA[..], &GRADE[..], &LIGHT[..], &GAIN[..]].concat()) {
            return Err(format!("shot {id}: a running game can't show the track {k}"));
        }
        for (actor, v) in shot["actors"].as_object().into_iter().flatten() {
            let part = v["pose"]["part"].as_str().unwrap_or(pose::PRIMARY);
            if part != pose::PRIMARY {
                return Err(format!(
                    "shot {id}, actor {actor}: only a film poses the part {part}. Make the part an entity of its own, and pose that"
                ));
            }
            if let Some(k) = stray(v, &["clip", "pose", "tracks"]).or_else(|| stray(&v["tracks"], &ACTOR)) {
                return Err(format!("shot {id}, actor {actor}: a running game doesn't read {k}"));
            }
        }
    }
    for cue in rows("cues") {
        if let Some(k) = stray(cue, &["frame", "cue", "gain", "pitch", "bus", "at"]) {
            return Err(format!("cue at frame {}: a running game doesn't read the field {k}", cue["frame"]));
        }
    }
    Ok(())
}
/// Frames that show whether the values between the keys are in range as well.
fn samples(shot: &Shot) -> Vec<f64> {
    let [start, end] = shot.range.map(f64::from);
    let mut at = (0..=32).map(|i| start + (end - start) * f64::from(i) / 32.).collect::<Vec<_>>();
    let tracks = shot.tracks.values().chain(shot.params.values()).chain(shot.lights.values().flat_map(|l| l.tracks.values()));
    for track in tracks {
        if let Track::Animated(curve) = track {
            at.extend(curve.keys.iter().take(4096).map(|k| f64::from(k.frame)))
        }
    }
    let poses = shot.actors.values().filter_map(|a| a.pose.as_ref());
    at.extend(poses.flat_map(|pose| pose.frames().take(4096)).map(f64::from));
    at.sort_by(f64::total_cmp);
    at.dedup();
    at
}
fn check(p: &Project, raw: &Value, actors: &BTreeSet<String>, whole: bool) -> Result<()> {
    check_fields(raw)?;
    let program = Program::new(p, raw, actors)?;
    let s = &program.sequence;
    s.validate(p)?;
    for (what, n, most) in [
        ("shots", s.shots.len(), MAX_SHOTS),
        ("triggers", s.triggers.len(), MAX_TRIGGERS),
        ("markers", s.markers.len(), MAX_MARKERS),
        ("cues", s.cues.len(), MAX_CUES),
        ("subtitles", s.subtitles.len(), MAX_CUES),
    ] {
        if n > most {
            let why = if matches!(what, "triggers" | "markers") { ", because a skip brings all of them in one tick" } else { "" };
            return Err(format!("{n} {what}, at most {most} are allowed in a sequence that a game plays{why}"));
        }
    }
    if s.ticks(program.end()) > MAX_TICKS {
        return Err("a sequence that a game plays lasts at most an hour".into());
    }
    if let Some(m) = s.markers.iter().find(|m| f64::from(m.frame) > program.end() || !valid_id(&m.label)) {
        return Err(format!("marker {:?} at frame {} needs a name as label and a frame of the sequence", m.label, m.frame));
    }
    if let Some(t) = s.triggers.iter().find(|t| t.detail.to_string().len() > 1024) {
        return Err(format!("trigger {} at frame {}: detail is over 1024 bytes", t.name, t.frame));
    }
    for c in &s.cues {
        let placed = c.at.is_none_or(|at| at.iter().all(|v| (-100_000.0..=100_000.).contains(v)));
        let bus = c.bus.as_ref().is_none_or(|b| serde_json::from_value::<crate::audio::Bus>(Value::String(b.clone())).is_ok());
        if f64::from(c.frame) > program.end()
            || !valid_id(&c.cue)
            || !(0.0..=3.).contains(&c.gain)
            || !(0.22..=4.).contains(&c.pitch)
            || !placed
            || !bus
        {
            return Err(format!(
                "cue {:?} at frame {} needs a cue name, a frame of the sequence, gain 0 to 3, pitch 0.22 to 4 and a known bus",
                c.cue, c.frame
            ));
        }
    }
    if s.cues.windows(MAX_CUES_PER_FRAME + 1).any(|w| w[0].frame == w[MAX_CUES_PER_FRAME].frame) {
        return Err(format!("at most {MAX_CUES_PER_FRAME} cues on one frame"));
    }
    let game = p.game.play.as_ref().ok_or("sequences need a scripted game")?;
    // Where things are while the game runs is not known here. So each stands far from the others,
    // and only what is wrong wherever they are counts.
    let names: BTreeSet<&str> = s.bindings.values().map(|b| b.entity.as_str()).chain(s.shots.iter().flat_map(Shot::binds).map(String::as_str)).collect();
    let apart = |id: &str| Some(glam::Mat4::from_translation(glam::vec3(200. * names.range(..id).count() as f32, 0., 0.)));
    let see = Sight { pose: &apart, bone: &|id, _| apart(id), shift: Vec3::ZERO, ground: None, grade: p.game.environment.grade.unwrap_or_default(), trail: None };
    let mut models = BTreeMap::new();
    for (i, shot) in s.shots.iter().enumerate() {
        let id = &shot.id;
        let has = |k: &str| shot.tracks.contains_key(k);
        match shot.camera.as_deref() {
            Some("game") => {}
            Some(cam) if program.cameras.contains_key(cam) || !whole && p.by_id(cam).is_none() => {}
            Some(cam) => return Err(format!("shot {id}: the scene has no camera {cam}")),
            None if has("eye") && (has("target") || has("rotation") || shot.look_at.is_some()) => {}
            None => {
                return Err(format!(
                    "shot {id} needs a camera of the scene, camera \"game\", or a track for eye with one for target or rotation or with lookAt"
                ));
            }
        }
        let lens = shot.camera.as_ref().and_then(|cam| program.cameras.get(cam));
        let blurs = has("aperture") || lens.is_some_and(|l| l.optics.is_some());
        let focus = if shot.focus_on.is_some() { "focusOn" } else { "focusMeters" };
        if (has("focusMeters") || shot.focus_on.is_some()) && !blurs && shot.camera.as_deref() != Some("game") {
            return Err(format!("shot {id}: {focus} needs a track for aperture, or a camera with optics"));
        }
        if has("aperture") && has("rotation") && !has("focusMeters") && shot.focus_on.is_none() {
            return Err(format!("shot {id}: aperture with rotation needs focusOn or a track for focusMeters"));
        }
        for name in shot.binds() {
            let entity = s.bindings.get(name).map_or(name, |b| &b.entity);
            if !program.mounts.has(entity) {
                if whole {
                    return Err(format!("shot {id}: the scene has no {entity}"));
                }
            } else if let Some(bone) = program.mounts.bone(name) {
                crate::physics::animated::find_bone(p, entity, bone, &mut models).map_err(|e| format!("binding {name}: {e}"))?;
            }
        }
        for name in shot.framing.iter().flat_map(|f| &f.subjects) {
            let entity = s.bindings.get(name).map_or(name, |b| &b.entity);
            if program.mounts.has(entity) && !program.mounts.sized(name) {
                return Err(format!("shot {id}: framing doesn't know how large {name} is. Give it a Visual, or a binding with a size"));
            }
        }
        for (actor, v) in &shot.actors {
            if !actors.contains(actor) && (whole || p.by_id(actor).is_some()) {
                return Err(format!("shot {id}: {actor} has no pose in the game. Give it a Driver, which can be empty"));
            }
            if v.clip.as_ref().is_some_and(|c| c.is_empty() || c.len() > 160) {
                return Err(format!("shot {id}, actor {actor}: invalid clip name"));
            }
            if let Some(track) = &v.pose
                && p.by_id(actor).is_some()
            {
                let fail = |e: String| format!("shot {id}, actor {actor}.pose: {e}");
                let bound = crate::physics::animated::find_model(p, actor, &mut models).map_err(fail)?;
                let model = program.models.get(actor).ok_or_else(|| fail("the model is missing".into()))?;
                track.resolve(&bound.rig, |label| model.bone(&bound.rig, label)).map_err(fail)?;
                for t in samples(shot) {
                    let pose = program.bend(shot, t, (track, model, &bound.rig)).map_err(fail)?;
                    pose.validate().map_err(|e| format!("shot {id}, actor {actor}.pose, frame {t}: {e}"))?;
                }
            }
        }
        for (name, light) in &shot.lights {
            let Some(source) = &light.source else { continue };
            let lamp = p.by_id(source).map(|e| e.components.light.is_some());
            if !lamp.unwrap_or(!whole) {
                return Err(format!("shot {id}, light {name}: the scene has no {source} with a Light"));
            }
        }
        for t in samples(shot) {
            for (name, light) in &shot.lights {
                light.check(t).map_err(|e| format!("shot {id}, light {name}, frame {t}: {e}"))?;
            }
            if program.shot(t) == i {
                let lens = program.lens(t, &blank(), &see);
                lens.validate().map_err(|e| format!("shot {id}, frame {t}: {e}"))?;
                // Where a camera looks that goes by something isn't known here.
                if let Some(control) = shot.stabilization.as_ref().filter(|_| shot.follow.is_none() && shot.look_at.is_none() && shot.camera.as_deref() != Some("game")) {
                    let ahead = Vec3::from_array(lens.target).as_dvec3() - Vec3::from_array(lens.eye).as_dvec3();
                    control.seed(ahead.normalize()).map_err(|e| format!("shot {id}, frame {t}: {e}"))?;
                }
            }
            for key in GAIN {
                let gain = shot.number(key, t, 1.);
                if !(0.0..=MAX_GAIN).contains(&gain) {
                    return Err(format!("shot {id}, frame {t}: {key} is {gain}, but goes from 0 to {MAX_GAIN}"));
                }
            }
            for (name, track) in &shot.params {
                let value = ParamValue::from_dvec4(game.params[name].kind, track.param_value(t));
                game.params[name].parse_value(name, &value.to_json()).map_err(|e| format!("shot {id}, frame {t}: {e}"))?;
            }
        }
    }
    Ok(())
}
/// Check the sequences of a project. One without any returns at once.
pub fn validate(p: &Project) -> Result<()> {
    let Some(all) = sources(p) else { return Ok(()) };
    if all.len() > MAX_SEQUENCES {
        return Err(format!("{} sequences, at most {MAX_SEQUENCES} are allowed", all.len()));
    }
    let actors = crate::arcade::scene_graph_actor_ids(p);
    // The cells of a streamed world bring entities that the project doesn't name.
    let levels = p.game.play.as_ref().and_then(|play| play.levels.as_ref());
    let whole = levels.and_then(|l| l.cells.as_ref()).is_none_or(|c| c.stream.is_none());
    for (name, raw) in all {
        if !valid_id(name) {
            return Err(format!("invalid sequence name {name:?}"));
        }
        check(p, raw, &actors, whole).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}
