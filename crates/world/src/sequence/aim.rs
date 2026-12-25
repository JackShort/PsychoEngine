//! What a shot follows, looks at and focuses on, and how its camera moves with it.
//! Names mean the same as in offline film. A name is that of an entity, or of one of the
//! `bindings` of the sequence. An entity without a pose of its own rides on the nearest one above
//! it that has one. All of this gives the same bits on every platform, as it is part of the state.
use super::{
    Sequence, Shot,
    framing::{self, Bounds, Problem},
    steady,
};
use crate::{Lens, Project, Result, grading::Grade, terrain::Terrain, valid_id};
use glam::{DMat4, DQuat, DVec2, DVec3, Mat4, Quat, Vec3};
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
    /// The point of the box around the entity that `offset` counts from: `root`, `center` or `top`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
    /// The box itself, if it isn't the one around what the entity shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[f64; 3]>,
}
/// A point in the model of an entity: a bone, or a role or socket that the prepared model names.
/// Only offline film knows the parts inside a visual.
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
    /// The name of the bone that it stands for, or `#` and its number.
    fn bone(&self, p: &Project) -> Option<String> {
        let rig = self.rig.as_ref()?;
        if let Some(socket) = &rig.socket {
            return Some(format!("socket.{socket}"));
        }
        let Some(role) = &rig.role else { return rig.node.clone() };
        let asset = p.by_id(&self.entity)?.components.visual.as_ref()?.asset.as_ref()?;
        let place = p.assets.get(asset)?.settings["character"]["skeleton"]["roles"][role.as_str()].as_u64();
        // Without the role nothing is found, and the check says so.
        Some(place.map_or(format!("role {role}"), |i| format!("#{i}")))
    }
    fn check(&self) -> std::result::Result<(), &'static str> {
        let far = |v: &f64| v.is_nan() || v.abs() > 1000.;
        if !valid_id(&self.entity) || self.offset.iter().chain(self.center.iter().flatten()).any(far) {
            return Err("it needs a name, an entity, and an offset and a center within 1000 m");
        }
        if self.size.iter().flatten().any(|v| !(0.001..=2000.).contains(v)) {
            return Err("its size is 0.001 to 2000 m each way");
        }
        if self.socket.as_ref().is_some_and(|s| !framing::known_socket(s)) {
            return Err("its socket is root, center or top. Name a socket of the model as rig: {socket: \"grip\"}");
        }
        let Some(rig) = &self.rig else { return Ok(()) };
        if self.socket.is_some() {
            return Err("it takes either rig or socket");
        }
        let names = [&rig.node, &rig.role, &rig.socket];
        if names.iter().filter(|n| n.is_some()).count() != 1 || names.into_iter().flatten().any(|n| n.is_empty() || n.len() > 256) {
            return Err("its rig needs exactly one of node, role and socket");
        }
        Ok(())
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
pub struct Mounts {
    places: BTreeMap<String, Mount>,
    /// By the names that the shots use, as two bindings of an entity can have boxes of their own.
    boxes: BTreeMap<String, Bounds>,
    bones: BTreeMap<String, String>,
}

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

/// What the camera of a shot keeps from tick to tick: where it takes the things to be that it
/// follows with `dampingFrames`, its horizon, and how far it goes to keep its subjects in the picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Trail {
    /// The place of its shot in the list.
    pub shot: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<[f32; 3]>,
}
/// The view of the last tick, and what was to the right of it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Horizon {
    pub forward: [f32; 3],
    pub right: [f32; 3],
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
        let unit = |v: &[f32; 3]| (0.9..=1.1).contains(&Vec3::from_array(*v).length_squared());
        let sound = self.follow.iter().chain(&self.look_at).all(Mark::sound)
            && self.horizon.iter().all(|h| unit(&h.forward) && unit(&h.right))
            && self.fit.iter().flatten().all(|v| v.abs() <= 1001.);
        if sound { Ok(()) } else { Err("invalid trail of a sequence".into()) }
    }
    /// All places in it, for a world that moves its origin.
    pub(crate) fn places(&mut self) -> impl Iterator<Item = &mut [f32; 3]> {
        self.follow.iter_mut().chain(&mut self.look_at).flat_map(|m| [&mut m.at, &mut m.seen])
    }
}

impl Mounts {
    /// `posed` says which entities have a pose while the game runs.
    pub fn new(p: &Project, seq: &Sequence, posed: &dyn Fn(&str) -> bool) -> Self {
        let mut all = Self::default();
        for name in seq.shots.iter().flat_map(Shot::binds) {
            let bound = seq.bindings.get(name);
            let id = bound.map_or(name, |b| &b.entity);
            if !all.places.contains_key(id)
                && let Some(mount) = Mount::new(p, id, posed)
            {
                all.places.insert(id.clone(), mount);
            }
            if all.bones.contains_key(name) || all.boxes.contains_key(name) {
                continue;
            }
            if let Some(bone) = bound.and_then(|b| b.bone(p)) {
                all.bones.insert(name.clone(), bone);
            }
            if bound.is_some_and(|b| b.socket.as_ref().is_some_and(|s| s != "root")) || seq.shots.iter().any(|s| s.frames(name)) {
                let bounds = bound.map_or_else(|| Bounds::of(p, id, None, None), |b| b.bounds(p));
                all.boxes.insert(name.clone(), bounds);
            }
        }
        all
    }
    pub fn has(&self, entity: &str) -> bool {
        self.places.contains_key(entity)
    }
    /// The bone that a binding stands for.
    pub fn bone(&self, name: &str) -> Option<&str> {
        self.bones.get(name).map(String::as_str)
    }
    /// Whether the thing has a size, so that it can be kept in the picture.
    pub fn sized(&self, name: &str) -> bool {
        self.boxes.get(name).is_some_and(Bounds::measured)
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
        let m = match mounts.bone(name) {
            Some(bone) => (see.bone)(id, bone)?,
            None => mounts.body(id, see)?,
        };
        let mut offset = bound.map_or(DVec3::ZERO, |b| DVec3::from_array(b.offset));
        if let Some(b) = bound.filter(|b| b.socket.is_some())
            && let Some(bounds) = mounts.boxes.get(name)
        {
            offset += bounds.socket(b.socket.as_deref());
        }
        let turn = m.to_scale_rotation_translation().1.as_dquat().normalize();
        let at = m.transform_point3(offset.as_vec3()).as_dvec3();
        (at.is_finite() && turn.is_finite()).then_some(Spot { at, turn })
    }
    pub(super) fn check_bindings(&self) -> Result<()> {
        for (name, b) in &self.bindings {
            if !valid_id(name) {
                return Err(format!("binding {name}: it needs a valid name"));
            }
            b.check().map_err(|e| format!("binding {name}: {e}"))?;
            let inner = b.rig.as_ref().and_then(|r| r.part.as_ref()).filter(|p| *p != "Visual");
            if let Some(part) = inner
                && self.shots.iter().flat_map(Shot::binds).any(|id| id == name)
            {
                return Err(format!(
                    "binding {name}: only a film finds the bones of the part {part}. Make the part an entity of its own, and bind to that"
                ));
            }
        }
        Ok(())
    }
}

impl Shot {
    /// Everything that the shot names, from entities and bindings.
    pub fn binds(&self) -> impl Iterator<Item = &String> {
        let camera = [&self.follow, &self.look_at, &self.focus_on, &self.focus_from].into_iter().flatten();
        camera.chain(self.framing.iter().flat_map(|f| &f.subjects)).chain(self.lights.values().flat_map(super::lights::Fixture::binds))
    }
    /// Whether it keeps this thing in the picture.
    fn frames(&self, name: &str) -> bool {
        self.framing.as_ref().is_some_and(|f| f.subjects.iter().any(|s| s == name))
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
            return self.framing.as_ref().map_or(Ok(()), |f| f.check().map_err(|e| format!("framing: {e}")));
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
    /// Whether its camera depends on the ticks before.
    pub(crate) fn trails(&self) -> bool {
        self.damping_frames > 0 || self.transports().is_some() || self.framing.as_ref().is_some_and(|f| f.damping_frames > 0)
    }
    /// The trail at frame `t`, `step` frames after the old one. A film smooths over the frames before
    /// and after. A game knows only those before, so its camera falls behind by 0.4 of these frames
    /// and one. What framing smooths goes over the frames before in a film too.
    pub(crate) fn trail(
        &self,
        (place, t): (usize, f64),
        old: Option<&Trail>,
        step: f64,
        base: &Lens,
        (seq, mounts, see): (&Sequence, &Mounts, &Sight),
    ) -> Option<Trail> {
        if !self.trails() {
            return None;
        }
        let share = |behind: f64| step / (behind + step);
        let old = old.filter(|t| t.shot == place);
        let mut now = Trail { shot: place, follow: None, look_at: None, horizon: None, fit: None };
        if self.damping_frames > 0 {
            let mark = |name: &Option<String>, old: Option<&Mark>| {
                let spot = seq.spot(mounts, name.as_ref()?, see)?;
                Some(Mark::after(old, spot, share(0.4 * f64::from(self.damping_frames + 1))))
            };
            now.follow = mark(&self.follow, old.and_then(|t| t.follow.as_ref()));
            now.look_at = mark(&self.look_at, old.and_then(|t| t.look_at.as_ref()));
        }
        let stand = |trail: &Trail| self.stand(t, base, (seq, mounts, &Sight { trail: Some(trail), ..*see }));
        if let Some(control) = self.transports()
            && let Some(ahead) = stand(&now).and_then(|s| s.ahead())
        {
            let last = old.and_then(|t| t.horizon.as_ref());
            let right = last.and_then(|h| h.right(ahead)).or_else(|| control.seed(ahead).ok());
            now.horizon = right.map(|right| Horizon { forward: ahead.as_vec3().to_array(), right: right.as_vec3().to_array() });
        }
        if let Some(fit) = self.framing.as_ref().filter(|f| f.damping_frames > 0)
            && let Some(s) = stand(&now)
            && let Some((problem, _)) = self.problem(fit, &s, (seq, mounts, see))
        {
            let new = problem.adjust(fit, seq.focal(s.half), DVec3::ZERO).delta;
            let last = old.and_then(|t| t.fit).map_or(new, |d| Vec3::from_array(d).as_dvec3());
            now.fit = Some(last.lerp(new, share(f64::from(fit.damping_frames) / 3.)).as_vec3().to_array());
        }
        (now.follow.is_some() || now.look_at.is_some() || now.horizon.is_some() || now.fit.is_some()).then_some(now)
    }
    /// The up axis that the shot gives its camera, if it says something about it.
    pub(super) fn upright(&self, ahead: DVec3, trail: Option<&Trail>) -> Option<DVec3> {
        let control = self.stabilization.as_ref()?;
        let carried = self.transports().and(trail).and_then(|t| t.horizon.as_ref()).and_then(|h| h.right(ahead));
        // A view along the axis itself has no horizon of its own.
        Some(carried.or_else(|| control.seed(ahead).ok())?.cross(ahead))
    }
    /// What framing has to solve here, with the axes of the camera. `None` if a subject isn't there.
    fn problem(&self, fit: &framing::Fit, s: &Stand, (seq, mounts, see): (&Sequence, &Mounts, &Sight)) -> Option<(Problem, [DVec3; 3])> {
        let ahead = s.ahead()?;
        let side = ahead.cross(s.up.unwrap_or_else(|| steady::pole(ahead)));
        let side = if side.length_squared() > 1e-10 { side } else { ahead.cross(steady::pole(ahead)) }.normalize();
        let (bank, up) = (DVec2::from_angle(s.roll), side.cross(ahead));
        let (right, up) = (side * bank.x + up * bank.y, up * bank.x - side * bank.y);
        let mut points = [DVec3::ZERO; 16];
        for (name, row) in fit.subjects.iter().zip(points.chunks_mut(8)) {
            let bounds = mounts.boxes.get(name).filter(|b| b.measured())?;
            let m: DMat4 = mounts.body(seq.bindings.get(name).map_or(name, |b| &b.entity), see)?.as_dmat4();
            for (out, corner) in row.iter_mut().zip(bounds.points()) {
                let p = m.transform_point3(corner) - s.eye;
                *out = DVec3::new(right.dot(p), -up.dot(p), ahead.dot(p));
            }
        }
        let tall = 0.5 * s.half.x / s.half.y;
        let problem = Problem {
            points,
            scale: DVec2::new(tall / seq.wide(), tall),
            center: DVec2::splat(0.5),
            near: s.planes[0],
            far: s.planes[1],
            limit: fit.limits(),
            safe: fit.safe,
        };
        Some((problem, [right, up, ahead]))
    }
    /// Go where both subjects are in the picture, or as near to that as the shot allows.
    pub(super) fn fit(&self, s: &mut Stand, scene: (&Sequence, &Mounts, &Sight)) {
        let Some(fit) = &self.framing else { return };
        let Some((problem, [right, up, ahead])) = self.problem(fit, s, scene) else { return };
        let focal = scene.0.focal(s.half);
        // Damping is an objective, never permission to leave the safe area.
        let wish = scene.2.trail.and_then(|t| t.fit).map_or(DVec3::ZERO, |d| Vec3::from_array(d).as_dvec3());
        let new = problem.adjust(fit, focal, wish);
        let change = right * new.delta.x - up * new.delta.y - ahead * new.delta.z;
        s.eye += change;
        s.target += change;
        if new.focal != focal {
            s.half = DVec2::new(new.focal * s.half.x, focal * s.half.y).normalize();
            s.fov = (2. * s.half.to_angle()).to_degrees();
        }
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
/// Where the camera of a frame stands, before framing moves it.
pub(super) struct Stand {
    pub eye: DVec3,
    pub target: DVec3,
    /// In degrees, with the cosine and sine of its half. The tangent of the standard library isn't
    /// the same on every platform.
    pub fov: f64,
    pub half: DVec2,
    pub roll: f64,
    pub up: Option<DVec3>,
    pub planes: [f64; 2],
}
impl Stand {
    pub fn ahead(&self) -> Option<DVec3> {
        (self.target - self.eye).try_normalize()
    }
}
impl Horizon {
    /// What is to the right of a view that has turned here since.
    fn right(&self, ahead: DVec3) -> Option<DVec3> {
        let [from, right] = [self.forward, self.right].map(|v| Vec3::from_array(v).as_dvec3().normalize());
        steady::carry(from, right, ahead).ok()
    }
}
impl Mounts {
    /// Where an entity is and how it is turned and scaled.
    fn body(&self, id: &str, see: &Sight) -> Option<Mat4> {
        Some(match self.places.get(id) {
            Some(Mount { on: Some(on), local }) => (see.pose)(on)? * *local,
            Some(Mount { on: None, local }) => Mat4::from_translation(see.shift) * *local,
            // It came while the game ran.
            None => (see.pose)(id)?,
        })
    }
}

/// The nearest focus that a lens of this angle takes, in metres.
pub(crate) fn nearest_focus(fov: f32, sensor_height_mm: f32) -> f64 {
    // Unlike the tangent of the standard library, these are the same bits on every platform.
    let half = DVec2::from_angle(0.5 * f64::from(fov).to_radians());
    let focal = 0.0005 * f64::from(sensor_height_mm) * half.x / half.y;
    (focal + 0.002).max(0.05)
}
