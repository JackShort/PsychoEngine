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
    /// Guess from common naming schemes: Mixamo, Blender, Unreal, Biped.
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
}

/// Most linked ragdolls in one world.
pub const MAX_LINKS: usize = 256;

impl Link {
    pub fn validate(&self) -> Result<()> {
        let fail = || Err(format!(
            "ragdolls.{}: expected 1–{} parts with valid unique body IDs other than the actor, unique nodes of 1–128 bytes, rest poses within ±100 km, offsets within ±1000 m and unit quaternions",
            self.actor,
            crate::visual::ragdoll::MAX_BONES
        ));
        if !valid_id(&self.actor) || !(1..=crate::visual::ragdoll::MAX_BONES).contains(&self.parts.len()) {
            return fail();
        }
        let (mut bodies, mut nodes) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for p in &self.parts {
            if !valid_id(&p.body)
                || p.body == self.actor
                || !(1..=128).contains(&p.node.len())
                || !bodies.insert(p.body.as_str())
                || !nodes.insert(p.node.as_str())
                || check_transform(p.translation, p.rotation).is_err()
                || !bounded(p.offset, 1000.)
                || !valid_rotation(p.node_rotation)
            {
                return fail();
            }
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
                    // straight limb, whatever bend the rest pose has.
                    let axis = limb.dir.cross(bend).try_normalize().unwrap_or(forward.cross(up));
                    let (axis_a, axis_b) = (local(rotation, axis), local(qp, axis));
                    let rest = Frames::new(rotation, qp, axis_a, axis_b).hinge();
                    // Through glam's portable libm, which gives one answer on
                    // every platform. The standard library calls the
                    // platform's own, which need not agree in the last bit.
                    let bent = glam::DVec2::new(limb.dir.dot(s.dir), limb.dir.cross(s.dir).dot(axis)).to_angle();
                    let straight = (rest - bent) as f32;
                    let rest = rest as f32;
                    JointKind::Hinge {
                        axis_a,
                        axis_b,
                        motor_speed: 0.,
                        max_torque: 0.,
                        limits: Some([(straight + low).min(rest), (straight + high).max(rest)]),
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
        let parts = self.parts.iter().map(|p| LinkPart {
            body: p.id.clone(),
            node: p.name.clone(),
            translation: p.translation,
            rotation: p.rotation,
            offset: p.offset,
            node_rotation: p.joint_rotation,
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
        if let Some((_, d)) = target
            && (!(0.0..=30.).contains(&d.frequency)
                || !(0.0..=100.).contains(&d.damping_ratio)
                || !(0.0..=1.0e6).contains(&d.max_acceleration))
        {
            return Err("Expected drive frequency 0–30 Hz, dampingRatio 0–100 and maxAcceleration 0–1000000".into());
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
                Some((pose, d)) if d.frequency > 0. => {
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
                }
                _ => (limp, None),
            };
            let quiet = soft.stiffness + soft.damping <= 0.;
            let kind = match staged.config().joints[index].kind {
                JointKind::Hinge { axis_a, axis_b, motor_speed, max_torque, limits, .. } => {
                    // Rest and the default rest of an undriven hinge: its
                    // own authored rest angle, kept in the assembled joint.
                    let authored = match self.joints[joint].kind {
                        JointKind::Hinge { spring: Some(s), .. } => s.rest,
                        _ => 0.,
                    };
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
            };
            staged.retune(index, kind)?;
        }
        *w = staged;
        Ok(())
    }
}
