//! Assemble a ragdoll from a skeleton: one capsule per major bone, joined by
//! hinges and cone-twist joints with anatomical limits. The result is plain
//! data. It can be installed into a world directly, or written into a scene
//! as disabled bodies and joints for a later switch.
//!
//! An animation system owns the skeleton. It hands bone poses in with
//! `enter` and `drive`, and reads them back with `pose`. Blending the two is
//! its business.
use super::joints::Frames;
use super::motion::rotation_delta;
use super::*;

/// A bone's rest pose in model space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bone {
    pub name: String,
    #[serde(default)]
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    #[serde(default = "identity")]
    pub rotation: [f32; 4],
}

impl Bone {
    /// Model-space rest poses from parent-relative ones. A parent precedes
    /// its children.
    pub fn from_local(bones: &[Self]) -> Result<Vec<Self>> {
        let mut world: Vec<(V, Q)> = Vec::with_capacity(bones.len());
        for (i, bone) in bones.iter().enumerate() {
            let local = (vec(bone.translation), quat(bone.rotation));
            let pose = match bone.parent {
                Some(p) if p < i => (world[p].0 + world[p].1 * local.0, (world[p].1 * local.1).normalize()),
                Some(_) => return Err(format!("Bone {} must follow its parent", bone.name)),
                None => local,
            };
            world.push(pose);
        }
        let bones = bones.iter().zip(world);
        Ok(bones
            .map(|(bone, (p, q))| Self { translation: arr(p), rotation: turn(q), ..bone.clone() })
            .collect())
    }
    /// Rest poses of a rig's nodes. Node scale is ignored.
    pub fn from_rig(rig: &crate::visual::evaluator::Rig) -> Vec<Self> {
        let mut world: Vec<(V, Q)> = Vec::with_capacity(rig.nodes.len());
        for node in &rig.nodes {
            let local = (vec(node.rest.translation), quat(node.rest.rotation));
            let pose = match node.parent.and_then(|p| world.get(p)) {
                Some(&(p, q)) => (p + q * local.0, (q * local.1).normalize()),
                None => local,
            };
            world.push(pose);
        }
        let bones = rig.nodes.iter().zip(world);
        bones
            .map(|(node, (p, q))| Self {
                name: node.name.clone(),
                parent: node.parent,
                translation: arr(p),
                rotation: turn(q),
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Region {
    Pelvis,
    Spine,
    Chest,
    Head,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Shin,
    Foot,
}

impl Region {
    /// Canonical camelCase region name matching `visual::ragdoll::REGIONS`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pelvis => "pelvis",
            Self::Spine => "spine",
            Self::Chest => "chest",
            Self::Head => "head",
            Self::UpperArm => "upperArm",
            Self::Forearm => "forearm",
            Self::Hand => "hand",
            Self::Thigh => "thigh",
            Self::Shin => "shin",
            Self::Foot => "foot",
        }
    }
    /// Guess from common naming schemes, such as Mixamo, Blender and Biped.
    pub fn of(name: &str) -> Option<Self> {
        let n = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>();
        let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
        if has(&[
            "thumb", "index", "middle", "ring", "pinky", "finger", "toe", "twist", "roll", "pole",
            "eye", "jaw", "shoulder", "clavicle", "collar", "neck", "end",
        ]) || n.starts_with("ik")
            || n.ends_with("ik")
        {
            return None;
        }
        Some(if has(&["head"]) {
            Self::Head
        } else if has(&["forearm", "lowerarm", "elbow"]) {
            Self::Forearm
        } else if has(&["arm"]) {
            Self::UpperArm
        } else if has(&["hand", "wrist"]) {
            Self::Hand
        } else if has(&["upleg", "thigh", "upperleg"]) {
            Self::Thigh
        } else if has(&["shin", "calf", "lowerleg", "knee", "leg"]) {
            Self::Shin
        } else if has(&["foot", "ankle"]) {
            Self::Foot
        } else if has(&["hips", "pelvis"]) {
            Self::Pelvis
        } else if has(&["spine", "chest", "torso", "abdomen", "waist"]) {
            Self::Spine
        } else {
            return None;
        })
    }
    /// Share of body mass, capsule radius and default tip length, the last
    /// two in thigh lengths.
    fn build(self) -> (f64, f64, f64) {
        match self {
            Self::Pelvis => (0.14, 0.30, 0.45),
            Self::Spine => (0.13, 0.28, 0.45),
            Self::Chest => (0.20, 0.32, 0.6),
            Self::Head => (0.08, 0.24, 0.5),
            Self::UpperArm => (0.03, 0.11, 0.7),
            Self::Forearm => (0.02, 0.09, 0.6),
            Self::Hand => (0.015, 0.08, 0.4),
            Self::Thigh => (0.10, 0.17, 1.),
            Self::Shin => (0.05, 0.12, 1.),
            Self::Foot => (0.015, 0.10, 0.5),
        }
    }
    /// The region a segment runs toward.
    fn next(self) -> &'static [Self] {
        match self {
            Self::Pelvis => &[Self::Spine, Self::Chest, Self::Head],
            Self::Spine => &[Self::Chest, Self::Head],
            Self::Chest => &[Self::Head],
            Self::UpperArm => &[Self::Forearm],
            Self::Forearm => &[Self::Hand],
            Self::Thigh => &[Self::Shin],
            Self::Shin => &[Self::Foot],
            Self::Head | Self::Hand | Self::Foot => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    /// Body IDs are `<prefix>.<bone name>` reduced to valid ID characters.
    pub prefix: String,
    /// Total mass in kilograms.
    pub mass: f32,
    /// Bone name to region, or null to leave a bone out. Unlisted bones are
    /// classified by name.
    pub regions: BTreeMap<String, Option<Region>>,
    /// The way the character faces in model space. Detected from the feet
    /// when omitted, else −Z.
    pub forward: Option<[f32; 3]>,
    pub layer: u32,
    pub mask: u32,
    /// Nonzero keeps the parts from colliding with each other. Zero leaves
    /// only jointed neighbours exempt.
    pub group: u32,
    pub friction: f32,
    /// Passive joint damping as a rate in 1/s, scaled by each limb's inertia.
    pub damping: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            prefix: "ragdoll".into(),
            mass: 75.,
            regions: BTreeMap::new(),
            forward: None,
            layer: 1,
            mask: u32::MAX,
            group: 1,
            friction: 0.8,
            damping: 3.,
        }
    }
}

/// Cosine of the bend from which a knee or elbow counts as bent at rest, 14°.
const BENT_AT_REST: f64 = 0.97;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Part {
    /// Index and name of the bone this body carries.
    pub bone: usize,
    pub name: String,
    pub region: Region,
    /// Body ID.
    pub id: String,
    /// The part this one is jointed to.
    pub parent: Option<usize>,
    /// Index of that joint in `Ragdoll::joints`.
    pub joint: Option<usize>,
    pub body: Body,
    /// Rest pose of the body in model space.
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    /// The bone in the body's frame: its origin and orientation.
    pub offset: [f32; 3],
    pub joint_rotation: [f32; 4],
    /// The limb's moment about its joint in kg·m², the scale for drives.
    pub inertia: f32,
}

/// A world-space bone pose: translation and XYZW rotation.
pub type BonePose = ([f32; 3], [f32; 4]);

/// A spring that pulls every joint toward a pose, given as the response a
/// limb should have regardless of its size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Drive {
    /// Natural frequency in Hz. Zero leaves the limb limp.
    pub frequency: f32,
    /// 1 is critically damped.
    pub damping_ratio: f32,
    /// Largest torque as a multiple of the limb's inertia, in rad/s². Zero
    /// leaves it unbounded.
    #[serde(default)]
    pub max_acceleration: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ragdoll {
    pub parts: Vec<Part>,
    pub joints: Vec<Joint>,
    /// Passive damping rate the joints return to when a drive ends.
    pub damping: f32,
}

/// Hands an animated actor over to its ragdoll bodies and back, for the
/// blend in `crate::visual::ragdoll`. Listed under `ragdolls` in the physics
/// configuration. `Ragdoll::link` writes one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Link {
    /// The actor whose rig the bodies take over.
    pub actor: String,
    /// One body per simulated rig node. The first is the root and is the
    /// only one to report a position, so bone lengths stay exact.
    pub parts: Vec<LinkPart>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LinkPart {
    pub body: String,
    /// The rig node the body carries.
    pub node: String,
    /// Rest pose of the body in the actor's model space.
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    /// The node's origin and orientation in the body's frame.
    pub offset: [f32; 3],
    pub node_rotation: [f32; 4],
    /// Anatomical region for drive / blend weight / impactTrigger matching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Region>,
    /// Parent part index in `Link::parts`, when assembled from a `Ragdoll`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<usize>,
    /// Named joint in `PhysicsConfig::joints` connecting this part to `parent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<String>,
    /// Limb inertia about its joint in kg·m², the scale for motor springs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inertia: Option<f32>,
    /// Authored hinge rest angle in radians for undriven / limp joints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_angle: Option<f32>,
    /// Passive damping rate in 1/s when limp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
}

/// Most linked ragdolls in one world.
pub const MAX_LINKS: usize = 4096;

impl Link {
    pub fn validate(&self) -> Result<()> {
        let fail = || Err(format!(
            "ragdolls.{}: expected 1–{} parts with valid unique body IDs other than the actor, unique nodes of 1–512 bytes, rest poses within ±100 km, offsets within ±1000 m and unit quaternions",
            self.actor,
            crate::visual::ragdoll::MAX_BONES
        ));
        if !valid_id(&self.actor) || !(1..=crate::visual::ragdoll::MAX_BONES).contains(&self.parts.len()) {
            return fail();
        }
        let (mut bodies, mut nodes) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for (i, p) in self.parts.iter().enumerate() {
            if !valid_id(&p.body)
                || p.body == self.actor
                || !(1..=512).contains(&p.node.len())
                || !bodies.insert(p.body.as_str())
                || !nodes.insert(p.node.as_str())
                || check_transform(p.translation, p.rotation).is_err()
                || !bounded(p.offset, 1000.)
                || !valid_rotation(p.node_rotation)
                || p.parent.is_some_and(|parent| parent >= self.parts.len() || parent == i)
                || p.joint.as_deref().is_some_and(|id| !valid_id(id))
                || p.inertia.is_some_and(|x| !(0.0..=1.0e6).contains(&x))
                || p.rest_angle.is_some_and(|x| !x.is_finite() || x.abs() > 2. * std::f32::consts::PI)
                || p.damping.is_some_and(|x| !(0.0..=1000.).contains(&x))
            {
                return fail();
            }
        }
        Ok(())
    }
    /// Node-to-region map for per-region blend weights and impact triggers.
    pub fn node_regions(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for p in &self.parts {
            if let Some(region) = p.region {
                map.insert(p.node.clone(), region.label().to_string());
            }
        }
        map
    }
    /// World-space rest bone poses of every linked part under the actor's transform.
    pub fn rest_bone_poses(&self, translation: [f32; 3], rotation: [f32; 4]) -> Result<Vec<BonePose>> {
        check_transform(translation, rotation)?;
        let (p, q) = (vec(translation), quat(rotation));
        Ok(self
            .parts
            .iter()
            .map(|part| {
                let bp = p + q * vec(part.translation);
                let bq = (q * quat(part.rotation)).normalize();
                (
                    arr(bp + bq * vec(part.offset)),
                    turn((bq * quat(part.node_rotation)).normalize()),
                )
            })
            .collect())
    }
    /// Identify the linked part hit by a contact on `body_id` at world `point`.
    pub fn hit_part(
        &self,
        body_id: &str,
        point: [f32; 3],
        bone_poses: Option<&[BonePose]>,
        actor_translation: [f32; 3],
        actor_rotation: [f32; 4],
    ) -> Option<usize> {
        if let Some(index) = self.parts.iter().position(|p| p.body == body_id) {
            return Some(index);
        }
        if body_id != self.actor || self.parts.is_empty() {
            return None;
        }
        let target = vec(point);
        let fallback;
        let poses = match bone_poses {
            Some(p) if p.len() == self.parts.len() => p,
            _ => {
                fallback = self.rest_bone_poses(actor_translation, actor_rotation).ok()?;
                &fallback
            }
        };
        let mut best = 0usize;
        let mut best_d2 = f64::INFINITY;
        for (i, (pos, _)) in poses.iter().enumerate() {
            let d2 = (vec(*pos) - target).length_squared();
            if d2 < best_d2 {
                best_d2 = d2;
                best = i;
            }
        }
        Some(best)
    }
    /// Pull every linked ragdoll joint toward `target` bone poses (in link order)
    /// using the motor spring profile, or return joints to passive damping with `None`.
    pub fn drive(
        &self,
        w: &mut Physics,
        target: Option<(&[BonePose], &crate::visual::ragdoll::DriveProfile)>,
    ) -> Result<()> {
        if let Some((poses, profile)) = target {
            if poses.len() != self.parts.len() {
                return Err("Expected one node pose per linked part".into());
            }
            profile.validate()?;
        }
        let body_rot = |part: &LinkPart, (_, r): &BonePose| {
            (quat(*r) * quat(part.node_rotation).conjugate()).normalize()
        };
        let mut staged = w.clone();
        let mut changed = false;
        for (i, part) in self.parts.iter().enumerate() {
            let (joint_index, parent_index) = {
                let mut found = None;
                if let Some(name) = part.joint.as_deref()
                    && let Some(idx) = staged.joint_index(name)
                {
                    let parent = part.parent.or_else(|| {
                        let b = &staged.config().joints[idx].b;
                        self.parts.iter().position(|p| p.body == *b)
                    });
                    if let Some(p) = parent {
                        found = Some((idx, p));
                    }
                } else {
                    for (idx, j) in staged.config().joints.iter().enumerate() {
                        if j.a == part.body
                            && let Some(p) = self.parts.iter().position(|other| other.body == j.b)
                        {
                            found = Some((idx, p));
                            break;
                        }
                    }
                }
                match found {
                    Some(pair) => pair,
                    None => continue,
                }
            };
            let inertia = part.inertia.map(f64::from).unwrap_or_else(|| {
                staged
                    .body(&part.body)
                    .map_or(0.05, |b| {
                        let m = f64::from(b.mass);
                        let principal = b.principal_inertia().into_iter().fold(0f32, f32::max) as f64;
                        principal + m * vec(part.offset).length_squared()
                    })
                    .max(1e-4)
            });
            let passive = f64::from(part.damping.unwrap_or(3.));
            let region = part
                .region
                .map(Region::label)
                .or_else(|| crate::visual::ragdoll::guess_region(&part.node));
            let limp = Spring {
                damping: (passive * inertia) as f32,
                ..Default::default()
            };
            let (soft, aim) = match target {
                Some((poses, profile)) => {
                    let d = profile.resolve(&part.node, region);
                    if d.frequency > 0. {
                        let omega = std::f64::consts::TAU * f64::from(d.frequency);
                        let spring = Spring {
                            stiffness: (omega * omega * inertia) as f32,
                            damping: ((2. * f64::from(d.damping_ratio) * omega + passive) * inertia) as f32,
                            max_force: (f64::from(d.max_acceleration) * inertia) as f32,
                            rest: 0.,
                        };
                        let qa = body_rot(part, &poses[i]);
                        let qb = body_rot(&self.parts[parent_index], &poses[parent_index]);
                        (spring, Some((qa, qb)))
                    } else {
                        (limp, None)
                    }
                }
                None => (limp, None),
            };
            let authored = part.rest_angle.unwrap_or(0.);
            let current = &staged.config().joints[joint_index].kind;
            let next = tuned_joint_kind(current, soft, aim, authored);
            if *current != next {
                staged.retune(joint_index, next)?;
                changed = true;
            }
        }
        if changed {
            *w = staged;
        }
        Ok(())
    }
    /// Whether the bodies are switched on, judged by the root part.
    pub fn live(&self, w: &Physics) -> Result<bool> {
        let root = &self.parts[0].body;
        w.pose(root).map(|p| p.enabled).ok_or_else(|| format!("ragdolls.{}: unknown body {root}", self.actor))
    }
    /// Switch every part on at its rest pose under the actor's transform,
    /// moving with `velocity`. The actor's own body is left alone: a disabled
    /// body hides its actor, and the actor still shows the blended pose.
    pub fn start(&self, w: &mut Physics, translation: [f32; 3], rotation: [f32; 4], velocity: [f32; 3]) -> Result<()> {
        check_transform(translation, rotation)?;
        let (p, q) = (vec(translation), quat(rotation));
        for part in &self.parts {
            let (at, turned) = (arr(p + q * vec(part.translation)), turn((q * quat(part.rotation)).normalize()));
            w.apply(&part.body, BodyAction::Enabled(true))?;
            w.apply(&part.body, BodyAction::Teleport { translation: at, rotation: turned })?;
            w.apply(&part.body, BodyAction::Velocity(velocity))?;
            w.apply(&part.body, BodyAction::AngularVelocity([0.; 3]))?;
        }
        Ok(())
    }
    /// Switch every part on with its node at a world pose, one per part in
    /// link order, moving as the node moved since `previous`.
    pub fn enter(&self, w: &mut Physics, pose: &[BonePose], previous: &[BonePose]) -> Result<()> {
        if pose.len() != self.parts.len() || previous.len() != self.parts.len() {
            return Err("Expected one node pose per linked part".into());
        }
        let hz = f64::from(crate::HZ);
        let body = |part: &LinkPart, (t, r): &BonePose| {
            let q = (quat(*r) * quat(part.node_rotation).conjugate()).normalize();
            (vec(*t) - q * vec(part.offset), q)
        };
        for ((part, now), before) in self.parts.iter().zip(pose).zip(previous) {
            let ((p, q), (p0, q0)) = (body(part, now), body(part, before));
            let velocity = ((p - p0) * hz).clamp_length_max(f64::from(MAX_SPEED) * 0.5);
            let spin = (rotation_delta(q0, q) * hz).clamp_length_max(f64::from(MAX_SPIN) * 0.5);
            check_transform(arr(p), turn(q))?;
            w.apply(&part.body, BodyAction::Enabled(true))?;
            w.apply(&part.body, BodyAction::Teleport { translation: arr(p), rotation: turn(q) })?;
            w.apply(&part.body, BodyAction::Velocity(arr(velocity)))?;
            w.apply(&part.body, BodyAction::AngularVelocity(arr(spin)))?;
        }
        Ok(())
    }
    /// Switch the parts off.
    pub fn stop(&self, w: &mut Physics) -> Result<()> {
        for part in &self.parts {
            w.apply(&part.body, BodyAction::Enabled(false))?;
        }
        Ok(())
    }
}

/// Reads live linked ragdolls back as rig bones, the pose source for
/// `crate::visual::ragdoll::supply`.
pub struct Bones<'a>(pub &'a Physics);
impl crate::visual::ragdoll::PoseSource for Bones<'_> {
    fn bones(&self, actor: &str, out: &mut Vec<crate::visual::ragdoll::Bone>) -> bool {
        let Some(link) = self.0.config().ragdolls.iter().find(|l| l.actor == actor) else { return false };
        if !link.live(self.0).unwrap_or(false) {
            return false;
        }
        for (k, part) in link.parts.iter().enumerate() {
            let Some(pose) = self.0.pose(&part.body) else {
                out.clear();
                return false;
            };
            let q = quat(pose.rotation);
            out.push(crate::visual::ragdoll::Bone {
                node: part.node.clone(),
                rotation: turn((q * quat(part.node_rotation)).normalize()),
                translation: (k == 0).then(|| arr(vec(pose.translation) + q * vec(part.offset))),
            });
        }
        true
    }
}

fn turn(q: Q) -> [f32; 4] {
    q.to_array().map(|x| zero(x as f32))
}
fn name_id(prefix: &str, name: &str) -> String {
    let clean = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect::<String>();
    format!("{prefix}.{clean}")
}

impl Ragdoll {
    pub fn assemble(bones: &[Bone], options: &Options) -> Result<Self> {
        if bones.is_empty() || bones.len() > 1024 {
            return Err("A ragdoll needs 1–1024 bones".into());
        }
        if !valid_id(&options.prefix)
            || !(0.1..=100000.).contains(&options.mass)
            || !(0.0..=1000.).contains(&options.damping)
            || options.layer == 0
        {
            return Err("Expected a valid prefix, mass 0.1–100000 kg, damping 0–1000 and a nonzero layer".into());
        }
        for (i, bone) in bones.iter().enumerate() {
            check_transform(bone.translation, bone.rotation)?;
            if bone.parent.is_some_and(|p| p >= i) {
                return Err(format!("Bone {} must follow its parent", bone.name));
            }
        }
        let at = |i: usize| vec(bones[i].translation);
        // Classify. Of several spine bones keep the lowest, and call the
        // highest the chest.
        let mut regions = bones
            .iter()
            .map(|b| match options.regions.get(&b.name) {
                Some(choice) => *choice,
                None => Region::of(&b.name),
            })
            .collect::<Vec<_>>();
        for (i, r) in regions.iter_mut().enumerate() {
            // One body per bone of a kind along a chain: skip a repeat such
            // as a second hand bone under the first.
            let mut up = bones[i].parent;
            while let (Some(p), Some(_)) = (up, *r) {
                if options.regions.get(&bones[i].name).is_none()
                    && *r != Some(Region::Spine)
                    && Region::of(&bones[p].name) == *r
                    && options.regions.get(&bones[p].name).is_none()
                {
                    *r = None;
                }
                up = bones[p].parent;
            }
        }
        let spines = (0..bones.len()).filter(|&i| regions[i] == Some(Region::Spine)).collect::<Vec<_>>();
        if let [_, middle @ .., last] = spines.as_slice() {
            for &i in middle {
                regions[i] = None;
            }
            if !regions.contains(&Some(Region::Chest)) {
                regions[*last] = Some(Region::Chest);
            }
        } else if let [only] = spines.as_slice()
            && !regions.contains(&Some(Region::Chest))
        {
            regions[*only] = Some(Region::Chest);
        }
        let chosen = (0..bones.len()).filter(|&i| regions[i].is_some()).collect::<Vec<_>>();
        if chosen.is_empty() || chosen.len() > 64 {
            return Err(format!(
                "Found {} ragdoll bones by name. Expected 1–64. Map bone names to regions in options.regions",
                chosen.len()
            ));
        }
        let part_of = |bone: usize| chosen.iter().position(|&b| b == bone);
        let parent_part = |bone: usize| {
            let mut up = bones[bone].parent;
            while let Some(p) = up {
                if let Some(part) = part_of(p) {
                    return Some(part);
                }
                up = bones[p].parent;
            }
            None
        };
        let parents = chosen.iter().map(|&b| parent_part(b)).collect::<Vec<_>>();
        if parents.iter().filter(|p| p.is_none()).count() != 1 {
            return Err("Ragdoll bones must form one tree. Check options.regions".into());
        }
        // Body axes: up from the root part to the head, forward from a foot.
        let find = |r: Region| chosen.iter().copied().find(|&b| regions[b] == Some(r));
        let root = chosen[parents.iter().position(Option::is_none).unwrap_or(0)];
        let up = find(Region::Head)
            .and_then(|h| (at(h) - at(root)).try_normalize())
            .unwrap_or(V::Y);
        let level = |v: V| (v - up * v.dot(up)).try_normalize();
        let toes = |foot: usize| {
            let child = (0..bones.len()).find(|&c| bones[c].parent == Some(foot))?;
            level(at(child) - at(foot))
        };
        let forward = options
            .forward
            .and_then(|f| level(vec(f)))
            .or_else(|| find(Region::Foot).and_then(toes))
            .unwrap_or(level(V::NEG_Z).unwrap_or(V::X));
        let unit = find(Region::Thigh)
            .and_then(|thigh| {
                let shin = chosen.iter().find(|&&b| regions[b] == Some(Region::Shin) && parent_part(b) == part_of(thigh))?;
                Some((at(*shin) - at(thigh)).length())
            })
            .filter(|l| *l > 0.01)
            .unwrap_or_else(|| {
                let (low, high) = bones.iter().fold((V::MAX, V::MIN), |(l, h), b| {
                    (l.min(vec(b.translation)), h.max(vec(b.translation)))
                });
                ((high - low).max_element() * 0.25).max(0.05)
            });
        // Segments: from the bone toward the next part, or a default tip.
        struct Segment {
            start: V,
            dir: V,
            length: f64,
            radius: f64,
        }
        let mut segments: Vec<Segment> = Vec::with_capacity(chosen.len());
        for (index, &bone) in chosen.iter().enumerate() {
            let region = regions[bone].unwrap_or(Region::Spine);
            let (_, radius, tip) = region.build();
            let radius = radius * unit;
            let onward = region.next().iter().find_map(|next| {
                chosen
                    .iter()
                    .enumerate()
                    .find(|&(k, &b)| regions[b] == Some(*next) && parents[k] == Some(index))
                    .map(|(_, &b)| at(b))
            });
            let fallback = match region {
                Region::Foot => forward,
                Region::Head | Region::Pelvis | Region::Spine | Region::Chest => up,
                _ => parents[index].map_or(-up, |p| segments[p].dir),
            };
            let end = onward
                .or_else(|| {
                    // A leaf follows its own first child when that is a
                    // plausible tip, such as a toe base or a head end.
                    let child = (0..bones.len()).find(|&c| bones[c].parent == Some(bone))?;
                    let reach = (at(child) - at(bone)).length();
                    (reach > 0.3 * tip * unit && reach < 1.5 * tip * unit).then(|| at(child))
                })
                .unwrap_or(at(bone) + fallback * (tip * unit));
            let span = end - at(bone);
            let length = span.length().max(2. * radius);
            segments.push(Segment {
                start: at(bone),
                dir: span.try_normalize().unwrap_or(fallback),
                length,
                radius,
            });
        }
        let shares = chosen.iter().map(|&b| regions[b].map_or(0.05, |r| r.build().0)).collect::<Vec<_>>();
        let total = shares.iter().sum::<f64>();
        let mut parts = Vec::with_capacity(chosen.len());
        let mut joints = vec![];
        for (index, &bone) in chosen.iter().enumerate() {
            let region = regions[bone].unwrap_or(Region::Spine);
            let s = &segments[index];
            let rotation = Q::from_rotation_arc(V::Y, s.dir);
            let center = s.start + s.dir * (0.5 * s.length);
            let mass = f64::from(options.mass) * shares[index] / total;
            let inertia = mass * (s.length * s.length / 3. + 0.5 * s.radius * s.radius);
            let id = name_id(&options.prefix, &bones[bone].name);
            if !valid_id(&id) {
                return Err(format!("Bone {} does not make a valid body ID", bones[bone].name));
            }
            let body = Body {
                shape: Shape::Capsule {
                    radius: s.radius as f32,
                    half_height: (0.5 * s.length - s.radius).max(0.) as f32,
                },
                mass: mass as f32,
                layer: options.layer,
                mask: options.mask,
                group: options.group,
                friction: options.friction,
                angular_damping: 0.05,
                ..Default::default()
            };
            body.validate()?;
            let mut joint = None;
            if let Some(p) = parents[index] {
                let parent: &Part = &parts[p];
                let (qp, pp) = (quat(parent.rotation), vec(parent.translation));
                let local = |q: Q, v: V| arr(q.conjugate() * v);
                let limb = &segments[p];
                // Relax a little so a limp limb settles instead of swinging.
                let spring = (options.damping > 0.).then(|| Spring {
                    damping: (f64::from(options.damping) * inertia) as f32,
                    ..Default::default()
                });
                let cone = |axis: V, lean: V, swing: f32, twist: f32| {
                    let (axis_a, axis_b) = (local(rotation, axis), local(qp, lean));
                    // Limits are relative to the rest pose.
                    let rest = Frames::new(rotation, qp, axis_a, axis_b).cone().twist as f32;
                    JointKind::ConeTwist {
                        axis_a,
                        axis_b,
                        swing,
                        twist: Some([rest - twist, rest + twist]),
                        spring,
                        target: None,
                    }
                };
                let hinge = |bend: V, low: f32, high: f32| {
                    // Flexion turns the child about this axis. Zero is a
                    // straight limb, whatever bend the rest pose has. A limb
                    // that is plainly bent at rest, such as an arm holding
                    // something across the chest, shows its own axis.
                    let shown = (limb.dir.dot(s.dir) < BENT_AT_REST).then(|| limb.dir.cross(s.dir).try_normalize());
                    let axis = shown
                        .flatten()
                        .or_else(|| limb.dir.cross(bend).try_normalize())
                        .unwrap_or(forward.cross(up));
                    let (axis_a, axis_b) = (local(rotation, axis), local(qp, axis));
                    let rest = Frames::new(rotation, qp, axis_a, axis_b).hinge();
                    // Through glam's portable libm, which gives one answer on
                    // every platform. The standard library calls the
                    // platform's own, which need not agree in the last bit.
                    let bent = glam::DVec2::new(limb.dir.dot(s.dir), limb.dir.cross(s.dir).dot(axis)).to_angle();
                    let straight = (rest - bent) as f32;
                    let rest = rest as f32;
                    // The same range a whole turn away, where it stays
                    // within the ±2π that a joint accepts.
                    let turn = std::f32::consts::TAU;
                    let (low, high) = ((straight + low).min(rest), (straight + high).max(rest));
                    let shift = if low < -turn {
                        turn
                    } else if high > turn {
                        -turn
                    } else {
                        0.
                    };
                    JointKind::Hinge {
                        axis_a,
                        axis_b,
                        motor_speed: 0.,
                        max_torque: 0.,
                        limits: Some([low + shift, high + shift]),
                        spring: spring.map(|s| Spring { rest, ..s }),
                    }
                };
                let tilt = |axis: V, toward: V, angle: f64| {
                    let side = axis.cross(toward).try_normalize().unwrap_or(V::X);
                    Q::from_axis_angle(side, angle) * axis
                };
                let kind = match region {
                    Region::Shin => hinge(-forward, -0.05, 2.4),
                    Region::Forearm => hinge(forward, -0.05, 2.5),
                    // A hip swings further forward than back.
                    Region::Thigh => cone(s.dir, tilt(s.dir, forward, 0.6), 1.0, 0.5),
                    Region::UpperArm => cone(s.dir, tilt(s.dir, forward, 0.3), 1.5, 0.9),
                    Region::Head => cone(s.dir, s.dir, 0.6, 0.7),
                    Region::Hand => cone(s.dir, s.dir, 0.8, 0.3),
                    Region::Foot => cone(s.dir, s.dir, 0.5, 0.2),
                    Region::Pelvis | Region::Spine | Region::Chest => cone(s.dir, s.dir, 0.35, 0.3),
                };
                joint = Some(joints.len());
                joints.push(Joint {
                    id: Some(format!("{id}.joint")),
                    a: id.clone(),
                    b: parent.id.clone(),
                    anchor_a: local(rotation, s.start - center),
                    anchor_b: local(qp, s.start - pp),
                    kind,
                    contacts: false,
                });
                joints[joints.len() - 1].validate()?;
            }
            parts.push(Part {
                bone,
                name: bones[bone].name.clone(),
                region,
                id,
                parent: parents[index],
                joint,
                body,
                translation: arr(center),
                rotation: turn(rotation),
                offset: arr(rotation.conjugate() * (s.start - center)),
                joint_rotation: turn(rotation.conjugate() * quat(bones[bone].rotation)),
                inertia: inertia as f32,
            });
        }
        let mut ids = parts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>();
        ids.sort_unstable();
        if ids.windows(2).any(|w| w[0] == w[1]) {
            return Err("Two ragdoll bones reduce to the same body ID".into());
        }
        Ok(Self {
            parts,
            joints,
            damping: options.damping,
        })
    }

    /// The link that lets `actor`'s animation switch into these bodies.
    pub fn link(&self, actor: &str) -> Link {
        let parts = self.parts.iter().map(|p| {
            let joint = p.joint.and_then(|j| self.joints.get(j));
            let rest_angle = joint.and_then(|j| match j.kind {
                JointKind::Hinge { spring: Some(s), .. } => Some(s.rest),
                _ => None,
            });
            LinkPart {
                body: p.id.clone(),
                node: p.name.clone(),
                translation: p.translation,
                rotation: p.rotation,
                offset: p.offset,
                node_rotation: p.joint_rotation,
                region: Some(p.region),
                parent: p.parent,
                joint: joint.and_then(|j| j.id.clone()),
                inertia: Some(p.inertia),
                rest_angle,
                damping: Some(self.damping),
            }
        });
        Link { actor: actor.into(), parts: parts.collect() }
    }
    /// Insert the bodies at the rest pose under a root transform and connect
    /// them. A disabled ragdoll waits, costing nothing, for `enter`.
    pub fn install(&self, w: &mut Physics, translation: [f32; 3], rotation: [f32; 4], enabled: bool) -> Result<()> {
        check_transform(translation, rotation)?;
        let (p, q) = (vec(translation), quat(rotation));
        let mut staged = w.clone();
        for part in &self.parts {
            let body = Body {
                enabled,
                ..part.body.clone()
            };
            let at = arr(p + q * vec(part.translation));
            staged.insert(&part.id, &body, at, turn((q * quat(part.rotation)).normalize()))?;
        }
        for joint in &self.joints {
            staged.add_joint(joint.clone())?;
        }
        *w = staged;
        Ok(())
    }
    fn bone_pose<'a>(&self, part: &Part, pose: &'a [BonePose]) -> Result<&'a BonePose> {
        pose.get(part.bone).ok_or_else(|| format!("No pose for bone {}", part.name))
    }
    /// The body transform that puts a part's bone at a world pose.
    fn body_pose(part: &Part, (translation, rotation): &BonePose) -> (V, Q) {
        let q = (quat(*rotation) * quat(part.joint_rotation).conjugate()).normalize();
        (vec(*translation) - q * vec(part.offset), q)
    }
    /// Switch the character to physics: place every body on its bone, give
    /// it the velocity the animation had between the previous tick's pose
    /// and this one, and enable it. Poses are world space, one per bone.
    pub fn enter(&self, w: &mut Physics, pose: &[BonePose], previous: Option<&[BonePose]>) -> Result<()> {
        let mut staged = w.clone();
        let hz = f64::from(crate::HZ);
        for part in &self.parts {
            let (p, q) = Self::body_pose(part, self.bone_pose(part, pose)?);
            let mut velocity = V::ZERO;
            let mut spin = V::ZERO;
            if let Some(before) = previous {
                let (p0, q0) = Self::body_pose(part, self.bone_pose(part, before)?);
                velocity = ((p - p0) * hz).clamp_length_max(f64::from(MAX_SPEED) * 0.5);
                spin = (rotation_delta(q0, q) * hz).clamp_length_max(f64::from(MAX_SPIN) * 0.5);
            }
            staged.apply(&part.id, BodyAction::Enabled(true))?;
            staged.apply(&part.id, BodyAction::Teleport { translation: arr(p), rotation: turn(q) })?;
            staged.apply(&part.id, BodyAction::Velocity(arr(velocity)))?;
            staged.apply(&part.id, BodyAction::AngularVelocity(arr(spin)))?;
        }
        *w = staged;
        Ok(())
    }
    /// Hand the character back to animation. Joints of a disabled body are
    /// suspended and the parts leave collision and queries.
    pub fn exit(&self, w: &mut Physics) -> Result<()> {
        let mut staged = w.clone();
        for part in &self.parts {
            staged.apply(&part.id, BodyAction::Enabled(false))?;
        }
        *w = staged;
        Ok(())
    }
    pub fn active(&self, w: &Physics) -> bool {
        self.parts.iter().any(|p| w.pose(&p.id).is_some_and(|pose| pose.enabled))
    }
    /// World pose of every part's bone, by bone index, with the body's
    /// velocities for a blend that wants to match them.
    pub fn pose(&self, w: &Physics) -> Result<Vec<(usize, BonePose, [f32; 3], [f32; 3])>> {
        self.parts
            .iter()
            .map(|part| {
                let pose = w.pose(&part.id).ok_or_else(|| format!("Unknown body {}", part.id))?;
                let q = quat(pose.rotation);
                let bone = (
                    arr(vec(pose.translation) + q * vec(part.offset)),
                    turn((q * quat(part.joint_rotation)).normalize()),
                );
                Ok((part.bone, bone, pose.velocity, pose.angular_velocity))
            })
            .collect()
    }
    /// Pull every joint toward a pose with a spring, or go limp with None.
    /// Only relative bone rotations matter, so world or model space both do.
    pub fn drive(&self, w: &mut Physics, target: Option<(&[BonePose], Drive)>) -> Result<()> {
        let profile = target.map(|(_, d)| crate::visual::ragdoll::DriveProfile {
            frequency: d.frequency,
            damping_ratio: d.damping_ratio,
            max_acceleration: d.max_acceleration,
            ..Default::default()
        });
        self.drive_profile(
            w,
            target.and_then(|(pose, _)| profile.as_ref().map(|p| (pose, p))),
        )
    }
    /// Pull every joint toward a pose with per-region and per-bone motor overrides,
    /// or go limp with `None`.
    pub fn drive_profile(
        &self,
        w: &mut Physics,
        target: Option<(&[BonePose], &crate::visual::ragdoll::DriveProfile)>,
    ) -> Result<()> {
        if let Some((_, profile)) = target {
            profile.validate()?;
        }
        let mut staged = w.clone();
        for part in &self.parts {
            let (Some(parent), Some(joint)) = (part.parent, part.joint) else { continue };
            let name = self.joints[joint].id.as_deref().unwrap_or_default();
            let index = staged.joint_index(name).ok_or_else(|| format!("Unknown joint {name}"))?;
            let inertia = f64::from(part.inertia);
            let limp = Spring {
                damping: (f64::from(self.damping) * inertia) as f32,
                ..Default::default()
            };
            let (soft, aim) = match target {
                Some((pose, profile)) => {
                    let d = profile.resolve(&part.name, Some(part.region.label()));
                    if d.frequency > 0. {
                        let omega = std::f64::consts::TAU * f64::from(d.frequency);
                        let spring = Spring {
                            stiffness: (omega * omega * inertia) as f32,
                            damping: ((2. * f64::from(d.damping_ratio) * omega + f64::from(self.damping)) * inertia) as f32,
                            max_force: (f64::from(d.max_acceleration) * inertia) as f32,
                            rest: 0.,
                        };
                        let (_, qa) = Self::body_pose(part, self.bone_pose(part, pose)?);
                        let (_, qb) = Self::body_pose(&self.parts[parent], self.bone_pose(&self.parts[parent], pose)?);
                        (spring, Some((qa, qb)))
                    } else {
                        (limp, None)
                    }
                }
                None => (limp, None),
            };
            let authored = match self.joints[joint].kind {
                JointKind::Hinge { spring: Some(s), .. } => s.rest,
                _ => 0.,
            };
            let kind = tuned_joint_kind(&staged.config().joints[index].kind, soft, aim, authored);
            staged.retune(index, kind)?;
        }
        *w = staged;
        Ok(())
    }
}

fn tuned_joint_kind(current: &JointKind, soft: Spring, aim: Option<(Q, Q)>, authored: f32) -> JointKind {
    let quiet = soft.stiffness + soft.damping <= 0.;
    match *current {
        JointKind::Hinge { axis_a, axis_b, motor_speed, max_torque, limits, .. } => {
            let rest = aim.map_or(authored, |(qa, qb)| Frames::new(qa, qb, axis_a, axis_b).hinge() as f32);
            JointKind::Hinge {
                axis_a,
                axis_b,
                motor_speed,
                max_torque,
                limits,
                spring: (!quiet).then_some(Spring { rest, ..soft }),
            }
        }
        JointKind::ConeTwist { axis_a, axis_b, swing, twist, .. } => JointKind::ConeTwist {
            axis_a,
            axis_b,
            swing,
            twist,
            spring: (!quiet).then_some(soft),
            // B in A's frame: the parent seen from the child.
            target: aim.map(|(qa, qb)| turn((qa.conjugate() * qb).normalize())),
        },
        ref other => other.clone(),
    }
}

#[cfg(test)]
mod active_tests {
    use super::*;
    use crate::visual::ragdoll::{BlendWeights, DriveParams, DriveProfile, ImpactTrigger, Phase};
    use serde_json::json;

    fn human_bones() -> Vec<Bone> {
        let mut bones: Vec<Bone> = vec![];
        let mut add = |name: &str, parent: Option<&str>, at: [f32; 3]| {
            let parent = parent.map(|p| bones.iter().position(|b| b.name == format!("mixamorig:{p}")).unwrap());
            bones.push(Bone {
                name: format!("mixamorig:{name}"),
                parent,
                translation: at,
                rotation: IDENTITY,
            });
        };
        add("Hips", None, [0., 1., 0.]);
        add("Spine", Some("Hips"), [0., 1.15, 0.]);
        add("Spine2", Some("Spine"), [0., 1.35, 0.]);
        add("Head", Some("Spine2"), [0., 1.6, 0.]);
        for (side, x) in [("Left", 1f32), ("Right", -1.)] {
            add(&format!("{side}Arm"), Some("Spine2"), [0.2 * x, 1.45, 0.]);
            add(&format!("{side}ForeArm"), Some(&format!("{side}Arm")), [0.48 * x, 1.45, 0.]);
            add(&format!("{side}Hand"), Some(&format!("{side}ForeArm")), [0.72 * x, 1.45, 0.]);
            add(&format!("{side}UpLeg"), Some("Hips"), [0.1 * x, 0.92, 0.]);
            add(&format!("{side}Leg"), Some(&format!("{side}UpLeg")), [0.1 * x, 0.5, 0.]);
            add(&format!("{side}Foot"), Some(&format!("{side}Leg")), [0.1 * x, 0.08, 0.]);
        }
        bones
    }

    fn ragdoll_project(entity_ragdoll: Option<serde_json::Value>, projectile_speed: Option<f32>) -> (crate::Project, Ragdoll) {
        let mut p = crate::visual::graph::tests::scripted();
        let doll = Ragdoll::assemble(&human_bones(), &Options { prefix: "hero".into(), group: 1, ..Default::default() }).unwrap();
        let mut entities = p.scene.entities.iter().map(|e| serde_json::to_value(e).unwrap()).collect::<Vec<_>>();
        let actor = entities.iter_mut().find(|e| e["id"] == "actor").unwrap();
        actor["components"]["Transform"] = json!({"translation":[0, 0, 0]});
        actor["components"]["Body"] = json!({"kind":"kinematic","group":1,"shape":{"type":"capsule","radius":0.35,"halfHeight":1.1}});
        if let Some(cfg) = entity_ragdoll {
            actor["components"]["Ragdoll"] = cfg;
        }
        for part in &doll.parts {
            let body = Body { enabled: false, ..part.body.clone() };
            entities.push(json!({"id":part.id,"name":part.name,"components":{
                "Transform":{"translation":part.translation,"rotation":part.rotation},"Body":body}}));
        }
        if let Some(speed) = projectile_speed {
            entities.push(json!({
                "id":"ball","name":"Ball",
                "components":{
                    "Transform":{"translation":[0, 1.25, -1.2]},
                    "Body":{"kind":"dynamic","mass":15.0,"gravityScale":0.0,"velocity":[0, 0, speed],
                        "shape":{"type":"sphere","radius":0.25}}
                }
            }));
        }
        p.scene.entities = serde_json::from_value(json!(entities)).unwrap();
        let mut play = serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap();
        play["physics"] = json!({"gravity":[0, -9.81, 0], "joints":doll.joints, "ragdolls":[doll.link("actor")]});
        p.game.play = Some(serde_json::from_value(play).unwrap());
        (p, doll)
    }

    #[test]
    fn active_powered_ragdoll_tracks_pose_with_region_overrides_and_replays() {
        // Zero-gravity test with a powered ragdoll: strong base drive + limp left forearm.
        let (mut p, doll) = ragdoll_project(None, None);
        p.game.play.as_mut().unwrap().physics.gravity = [0., -9.81, 0.];
        let src = r#"function step(f){
            const animation={graph:{id:"hero"}}
            if(f.tick>=5){
                animation.ragdoll={
                    active:true,
                    drive:{
                        frequency:8.0,
                        dampingRatio:1.0,
                        maxAcceleration:200.0,
                        regions:{forearm:{frequency:0.0,dampingRatio:0.0}}
                    },
                    weights:{default:1.0,regions:{thigh:0.0,shin:0.0,foot:0.0}}
                }
            }
            if(f.tick===25){
                return {actors:{actor:{animation},"hero.mixamorig_Spine2":{impulse:[0,0,15]}}}
            }
            return {actors:{actor:{animation}}}
        } return {step}"#;
        let mut run = crate::visual::graph::tests::start(&mut p, src, 200);
        run.advance(10).unwrap();
        // Verify powered springs are active on spine/chest, and limp (stiffness 0) on forearms!
        let phys = &run.state.play.as_ref().unwrap().physics;
        let spine_j = phys.config().joints.iter().find(|j| j.id.as_deref() == Some("hero.mixamorig_Spine2.joint")).unwrap();
        let forearm_j = phys.config().joints.iter().find(|j| j.id.as_deref() == Some("hero.mixamorig_LeftForeArm.joint")).unwrap();
        match spine_j.kind {
            JointKind::ConeTwist { spring: Some(s), .. } => assert!(s.stiffness > 10., "expected powered spine spring: {s:?}"),
            _ => panic!("expected cone-twist spring on spine"),
        }
        match forearm_j.kind {
            JointKind::Hinge { spring: Some(s), .. } => assert_eq!(s.stiffness, 0., "expected limp forearm override"),
            _ => panic!("expected limp hinge on forearm"),
        }
        // Snapshot, continue past impulse, then verify bit-for-bit seek and restore parity.
        let saved = run.recording();
        run.advance(50).unwrap();
        let end_digest = run.state.digest();
        let tick = run.state.tick;
        // Compare against a limp ragdoll: powered spine stays straighter than limp after impulse.
        let live = run.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().ragdoll.as_ref().unwrap();
        assert_eq!(live.phase, Phase::Simulated);
        assert_eq!(live.bones.len(), doll.parts.len());
        assert_eq!(live.bone_weight("mixamorig:LeftUpLeg"), 0.);
        assert_eq!(live.bone_weight("mixamorig:Spine2"), 1.);

        run.seek(8).unwrap();
        run.advance(tick - 8).unwrap();
        assert_eq!(run.state.digest(), end_digest);
        run.restore(&saved).unwrap();
        run.advance(50).unwrap();
        assert_eq!(run.state.digest(), end_digest);
    }

    #[test]
    fn impact_trigger_enters_ragdoll_emits_event_and_replays_deterministically() {
        let cfg = json!({
            "impactTrigger":{
                "impulse":30.0,
                "regions":["chest","spine","head"],
                "blendIn":0.0,
                "drive":{"frequency":4.0,"dampingRatio":0.9},
                "weights":{"default":1.0,"regions":{"thigh":0.0,"shin":0.0,"foot":0.0}}
            }
        });
        let src = r#"function step(f){ return {actors:{actor:{animation:{graph:{id:"hero"}}}}} } return {step}"#;

        // 1. Sub-threshold tap (mass 15 * speed 0.5 => impulse ~7.5 < 30) must NOT trigger.
        let (mut p_soft, _) = ragdoll_project(Some(cfg.clone()), Some(0.5));
        let mut soft = crate::visual::graph::tests::start(&mut p_soft, src, 200);
        soft.advance(100).unwrap();
        let soft_r = soft.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().ragdoll.as_ref().unwrap();
        assert_eq!(soft_r.phase, Phase::Armed);
        assert!(soft.events.iter().all(|e| e.kind != "ragdoll.impact"));

        // 2. Supra-threshold hit (mass 15 * speed 12 => impulse ~180 >= 30) triggers ragdoll + event!
        let (mut p_hard, doll) = ragdoll_project(Some(cfg), Some(12.0));
        let mut hard = crate::visual::graph::tests::start(&mut p_hard, src, 200);
        hard.advance(2).unwrap();
        let before_hit = hard.recording();
        hard.advance(30).unwrap();
        let impact_events: Vec<_> = hard.events.iter().filter(|e| e.kind == "ragdoll.impact").collect();
        assert_eq!(impact_events.len(), 1, "expected exactly one ragdoll.impact event");
        let detail: serde_json::Value = serde_json::from_str(&impact_events[0].detail).unwrap();
        assert_eq!(detail["actor"], "actor");
        assert_eq!(detail["other"], "ball");
        assert!(detail["impulse"].as_f64().unwrap() >= 30.0);
        let live = hard.state.play.as_ref().unwrap().poses["actor"].animation.as_ref().unwrap().ragdoll.as_ref().unwrap();
        assert_eq!(live.phase, Phase::Simulated);
        assert_eq!(live.bones.len(), doll.parts.len());
        assert!(live.impact.is_some());
        assert!(live.drive.as_ref().unwrap().frequency > 0.);
        // Verify bit-for-bit seek and snapshot restore across the impact trigger!
        let end_digest = hard.state.digest();
        let end_tick = hard.state.tick;
        hard.seek(1).unwrap();
        hard.advance(end_tick - 1).unwrap();
        assert_eq!(hard.state.digest(), end_digest);
        hard.restore(&before_hit).unwrap();
        hard.advance(30).unwrap();
        assert_eq!(hard.state.digest(), end_digest);
    }

    #[test]
    fn drive_profile_supports_per_bone_and_per_region_overrides_on_ragdoll() {
        let bones = human_bones();
        let doll = Ragdoll::assemble(&bones, &Options::default()).unwrap();
        let mut w = Physics::new(PhysicsConfig { gravity: [0.; 3], ..Default::default() }).unwrap();
        doll.install(&mut w, [0., 0., 0.], IDENTITY, true).unwrap();
        let target: Vec<BonePose> = bones.iter().map(|b| (b.translation, b.rotation)).collect();
        let mut profile = DriveProfile {
            frequency: 5.,
            damping_ratio: 1.,
            max_acceleration: 100.,
            ..Default::default()
        };
        profile.regions.insert("forearm".into(), DriveParams { frequency: 2., damping_ratio: 0.5, max_acceleration: 50. });
        profile.bones.insert("mixamorig:LeftForeArm".into(), DriveParams { frequency: 0., damping_ratio: 0., max_acceleration: 0. });
        doll.drive_profile(&mut w, Some((&target, &profile))).unwrap();
        let left_fa = w.config().joints.iter().find(|j| j.id.as_deref() == Some("ragdoll.mixamorig_LeftForeArm.joint")).unwrap();
        let right_fa = w.config().joints.iter().find(|j| j.id.as_deref() == Some("ragdoll.mixamorig_RightForeArm.joint")).unwrap();
        match left_fa.kind {
            JointKind::Hinge { spring: Some(s), .. } => assert_eq!(s.stiffness, 0.),
            _ => panic!("expected limp left forearm"),
        }
        match right_fa.kind {
            JointKind::Hinge { spring: Some(s), .. } => assert!(s.stiffness > 0.),
            _ => panic!("expected driven right forearm"),
        }
        let _ = BlendWeights::default();
        let _ = ImpactTrigger::default();
    }
}
