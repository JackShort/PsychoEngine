//! What a shot follows, looks at and focuses on, and how its camera moves with it.
//! Names mean the same as in offline film. A name is that of an entity, or of one of the
//! `bindings` of the sequence. An entity without a pose of its own rides on the nearest one above
//! it that has one. All of this gives the same bits on every platform, as it is part of the state.
use super::{Sequence, Shot};
use crate::{Project, Result, grading::Grade, terrain::Terrain, valid_id};
use glam::{DQuat, DVec2, DVec3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How many frames `dampingFrames` may count.
const MAX_DAMPING: u32 = 24;
/// Farther than this in one tick a thing jumps, and the camera with it.
const JUMP: f32 = 8.;

/// A name for a point on an entity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub entity: String,
    /// In metres along the axes of the entity, or of the bone.
    #[serde(default)]
    pub offset: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<Rig>,
    /// Only offline film knows others than `root`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
}
/// A point in the model of an entity. Only offline film knows others than `node`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
}
impl Binding {
    /// The bone that it stands for.
    pub fn bone(&self) -> Option<&str> {
        self.rig.as_ref().and_then(|r| r.node.as_deref())
    }
    fn film_only(&self) -> bool {
        self.socket.as_ref().is_some_and(|s| s != "root")
            || self.rig.as_ref().is_some_and(|r| r.node.is_none() || r.part.as_ref().is_some_and(|p| p != "Visual"))
    }
}

/// Where a named point is, and how its entity is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub at: DVec3,
    pub turn: DQuat,
}

/// How an entity gets its place.
#[derive(Clone, Debug)]
struct Mount {
    /// Whose pose it rides on. Without one the scene alone says where it is.
    on: Option<String>,
    local: Mat4,
}
/// The entities that a sequence names.
#[derive(Clone, Debug, Default)]
pub struct Mounts(BTreeMap<String, Mount>);

/// What a camera has to know of the world as it is now.
pub struct Sight<'a> {
    /// The pose of an entity that has one, from its own axes to the world.
    pub pose: &'a dyn Fn(&str) -> Option<Mat4>,
    /// The same for a bone of the model of an entity.
    pub bone: &'a dyn Fn(&str, &str) -> Option<Mat4>,
    /// How far the origin has moved since the level opened.
    pub shift: Vec3,
    pub ground: Option<&'a Terrain>,
    /// The grade of a picture that names none.
    pub grade: Grade,
    pub trail: Option<&'a Trail>,
}

/// Where a camera with `dampingFrames` takes the things to be that it follows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Trail {
    /// The place of its shot in the list.
    pub shot: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<Mark>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mark {
    pub at: [f32; 3],
    pub turn: [f32; 4],
    /// Where the thing really was in the last tick.
    pub seen: [f32; 3],
}

impl Mark {
    /// Go a share of the way to where the thing is now.
    fn after(old: Option<&Self>, now: Spot, share: f64) -> Self {
        let seen = now.at.as_vec3();
        let near = old.filter(|m| Vec3::from_array(m.seen).distance(seen) <= JUMP);
        let (at, turn) = near.map_or((now.at, now.turn), |m| {
            let spot = m.spot();
            (spot.at.lerp(now.at, share), spot.turn.slerp(now.turn, share).normalize())
        });
        Self { at: at.as_vec3().to_array(), turn: turn.as_quat().to_array(), seen: seen.to_array() }
    }
    fn spot(&self) -> Spot {
        Spot { at: Vec3::from_array(self.at).as_dvec3(), turn: Quat::from_array(self.turn).as_dquat().normalize() }
    }
    fn sound(&self) -> bool {
        let far = |v: &f32| !v.is_finite() || v.abs() > 200_000.;
        !self.at.iter().chain(&self.seen).any(far) && Quat::from_array(self.turn).length_squared() > 0.5
    }
}
impl Trail {
    pub fn validate(&self) -> Result<()> {
        if self.follow.iter().chain(&self.look_at).all(Mark::sound) { Ok(()) } else { Err("invalid trail of a sequence".into()) }
    }
    /// All places in it, for a world that moves its origin.
    pub(crate) fn places(&mut self) -> impl Iterator<Item = &mut [f32; 3]> {
        self.follow.iter_mut().chain(&mut self.look_at).flat_map(|m| [&mut m.at, &mut m.seen])
    }
}

impl Mounts {
    /// `posed` says which entities have a pose while the game runs.
    pub fn new(p: &Project, seq: &Sequence, posed: &dyn Fn(&str) -> bool) -> Self {
        let mut all = BTreeMap::new();
        for id in seq.shots.iter().flat_map(Shot::binds) {
            let id = seq.bindings.get(id).map_or(id, |b| &b.entity);
            if !all.contains_key(id)
                && let Some(mount) = Mount::new(p, id, posed)
            {
                all.insert(id.clone(), mount);
            }
        }
        Self(all)
    }
    pub fn has(&self, entity: &str) -> bool {
        self.0.contains_key(entity)
    }
}
impl Mount {
    fn new(p: &Project, id: &str, posed: &dyn Fn(&str) -> bool) -> Option<Self> {
        let mut e = p.by_id(id)?;
        let mut local = Mat4::IDENTITY;
        // No way up is longer than the scene, unless it is a loop.
        for _ in 0..=p.scene.entities.len() {
            if posed(&e.id) {
                return Some(Self { on: Some(e.id.clone()), local });
            }
            let parent = e.parent.as_ref().and_then(|id| p.by_id(id));
            let t = &e.components.transform;
            let mut at = Vec3::from_array(t.translation);
            if parent.is_none() {
                at.y += p.game.terrain().height(at.x, at.z);
            }
            local = matrix(t.scale, t.rotation, at.to_array()) * local;
            let Some(parent) = parent else { break };
            e = parent;
        }
        Some(Self { on: None, local })
    }
}
/// From the axes of a thing to the world.
pub fn matrix(scale: [f32; 3], turn: [f32; 4], at: [f32; 3]) -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::from_array(scale), Quat::from_array(turn).normalize(), Vec3::from_array(at))
}

impl Sequence {
    /// Where a named point is now, if its entity is there.
    pub fn spot(&self, mounts: &Mounts, name: &str, see: &Sight) -> Option<Spot> {
        let bound = self.bindings.get(name);
        let id = bound.map_or(name, |b| b.entity.as_str());
        let m = match (bound.and_then(Binding::bone), mounts.0.get(id)) {
            (Some(bone), _) => (see.bone)(id, bone)?,
            (None, Some(Mount { on: Some(on), local })) => (see.pose)(on)? * *local,
            (None, Some(Mount { on: None, local })) => Mat4::from_translation(see.shift) * *local,
            // It came while the game ran.
            (None, None) => (see.pose)(id)?,
        };
        let offset = bound.map_or(DVec3::ZERO, |b| DVec3::from_array(b.offset));
        let turn = m.to_scale_rotation_translation().1.as_dquat().normalize();
        let at = m.transform_point3(offset.as_vec3()).as_dvec3();
        (at.is_finite() && turn.is_finite()).then_some(Spot { at, turn })
    }
    pub(super) fn check_bindings(&self) -> Result<()> {
        for (name, b) in &self.bindings {
            if !valid_id(name) || !valid_id(&b.entity) || b.offset.iter().any(|v| v.is_nan() || v.abs() > 1000.) {
                return Err(format!("binding {name} needs a name, an entity and an offset within 1000 m"));
            }
            if b.film_only() && self.shots.iter().flat_map(Shot::binds).any(|id| id == name) {
                return Err(format!("binding {name}: only a film finds this. Give it an offset, or a bone of the model as rig: {{node: \"head\"}}"));
            }
        }
        Ok(())
    }
}

impl Shot {
    /// Everything that the shot names, from entities and bindings.
    pub fn binds(&self) -> impl Iterator<Item = &String> {
        let camera = [&self.follow, &self.look_at, &self.focus_on, &self.focus_from].into_iter().flatten();
        camera.chain(self.lights.values().flat_map(super::lights::Fixture::binds))
    }
    /// Whether its picture depends on where something is.
    pub fn bound(&self) -> bool {
        self.binds().next().is_some()
    }
    pub(super) fn check_binds(&self) -> Result<()> {
        let has = |key: &str| self.tracks.contains_key(key);
        let wrong = if self.binds().any(|id| !valid_id(id)) {
            "follow, lookAt, focusOn and focusFrom take the name of an entity or a binding"
        } else if self.look_at.is_some() && has("rotation") {
            "rotation and lookAt would both turn the camera"
        } else if self.focus_on.is_some() && has("focusMeters") {
            "focusOn and focusMeters would both set the focus"
        } else if self.focus_from.is_some() != has("focusMix") {
            "to move the focus, focusFrom needs a track for focusMix and the other way round"
        } else if self.focus_on.is_none() && (self.focus_from.is_some() || has("focusOffset")) {
            "focusFrom and focusOffset need focusOn"
        } else if self.damping_frames > MAX_DAMPING {
            "dampingFrames goes up to 24"
        } else {
            return Ok(());
        };
        Err(wrong.into())
    }
    /// A place that a track gives: in the world, or from the thing that `name` stands for.
    pub(super) fn point(
        &self,
        (seq, mounts, see): (&Sequence, &Mounts, &Sight),
        (name, mark): (&Option<String>, Option<&Mark>),
        (key, base): (&str, DVec3),
        t: f64,
    ) -> Option<DVec3> {
        let Some(name) = name else {
            return Some(self.tracks.get(key).map_or(base, |track| track.value(t).truncate() + see.shift.as_dvec3()));
        };
        let spot = mark.map(Mark::spot).or_else(|| seq.spot(mounts, name, see))?;
        let offset = self.vector(key, t, DVec3::ZERO);
        Some(spot.at + if self.local { spot.turn * offset } else { offset })
    }
    /// The trail one tick on, `step` frames later. A film smooths over the frames before and after.
    /// A game knows only those before, so its camera falls behind by 0.4 of these frames and one.
    pub(crate) fn trail(&self, place: usize, old: Option<&Trail>, step: f64, scene: (&Sequence, &Mounts, &Sight)) -> Option<Trail> {
        if self.damping_frames == 0 {
            return None;
        }
        let behind = 0.4 * f64::from(self.damping_frames + 1);
        let old = old.filter(|t| t.shot == place);
        let mark = |name: &Option<String>, old: Option<&Mark>| {
            let now = scene.0.spot(scene.1, name.as_ref()?, scene.2)?;
            Some(Mark::after(old, now, step / (behind + step)))
        };
        let follow = mark(&self.follow, old.and_then(|t| t.follow.as_ref()));
        let look_at = mark(&self.look_at, old.and_then(|t| t.look_at.as_ref()));
        (follow.is_some() || look_at.is_some()).then_some(Trail { shot: place, follow, look_at })
    }
    /// How far away the thing in focus is along the view, at least `least`.
    pub(crate) fn focus(&self, t: f64, lens: &crate::Lens, least: f64, (seq, mounts, see): (&Sequence, &Mounts, &Sight)) -> Option<f32> {
        let eye = Vec3::from_array(lens.eye).as_dvec3();
        let ahead = (Vec3::from_array(lens.target).as_dvec3() - eye).normalize_or(DVec3::NEG_Z);
        let depth = |at: DVec3| (at - eye).dot(ahead).clamp(least, 10_000.);
        let on = depth(seq.spot(mounts, self.focus_on.as_ref()?, see)?.at + self.vector("focusOffset", t, DVec3::ZERO));
        let u = self.number("focusMix", t, 1.).clamp(0., 1.);
        let from = self.focus_from.as_ref().filter(|_| u < 1.).and_then(|id| seq.spot(mounts, id, see));
        // The power of a lens goes with one over the distance.
        Some(from.map_or(on, |from| 1. / ((1. - u) / depth(from.at) + u / on)) as f32)
    }
    /// The grade of a frame, if the shot has a say in it.
    pub(super) fn grade(&self, t: f64, base: Grade) -> Option<Grade> {
        if self.grade.is_none() && !self.tracks.keys().any(|k| k.starts_with("grade.")) {
            return None;
        }
        let mut g = self.grade.unwrap_or(base);
        for (key, v) in [
            ("grade.stops", &mut g.stops),
            ("grade.contrast", &mut g.contrast),
            ("grade.saturation", &mut g.saturation),
            ("grade.gamma", &mut g.gamma),
            ("grade.vignette", &mut g.vignette),
            ("grade.bloom", &mut g.bloom),
            ("grade.bloomThreshold", &mut g.bloom_threshold),
            ("grade.sharpen", &mut g.sharpen),
            ("grade.grain", &mut g.grain),
        ] {
            *v = self.number(key, t, f64::from(*v)) as f32;
        }
        for (key, v) in [("grade.whiteBalance", &mut g.white_balance), ("grade.gain", &mut g.gain), ("grade.lift", &mut g.lift)] {
            *v = self.vector(key, t, Vec3::from_array(*v).as_dvec3()).as_vec3().to_array();
        }
        Some(g)
    }
}
/// The nearest focus that a lens of this angle takes, in metres.
pub(crate) fn nearest_focus(fov: f32, sensor_height_mm: f32) -> f64 {
    // Unlike the tangent of the standard library, these are the same bits on every platform.
    let half = DVec2::from_angle(0.5 * f64::from(fov).to_radians());
    let focal = 0.0005 * f64::from(sensor_height_mm) * half.x / half.y;
    (focal + 0.002).max(0.05)
}
