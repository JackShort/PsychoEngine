//! The pose side of a ragdoll. Physics owns bodies and constraints and is
//! not referenced here. This module takes world-space bone transforms from
//! whoever simulates them, blends them over the animated pose, and blends
//! back out through a get-up state. The supplied pose is part of the saved
//! animation state, so seek, restore and replay need no physics history.
use super::*;

#[cfg(test)]
#[path = "ragdoll/tests.rs"]
mod tests;

pub const MAX_BONES: usize = 1024;
pub const MAX_REGIONS: usize = 128;

/// Canonical camelCase ragdoll region names matching `physics::ragdoll::Region`.
pub const REGIONS: [&str; 10] = [
    "pelvis", "spine", "chest", "head", "upperArm", "forearm", "hand", "thigh", "shin", "foot",
];

pub fn valid_region(name: &str) -> bool {
    REGIONS.contains(&name)
}

/// Classify a bone name by common naming conventions when no physics link
/// supplies an explicit region mapping.
pub fn guess_region(name: &str) -> Option<&'static str> {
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
        "head"
    } else if has(&["forearm", "lowerarm", "elbow"]) {
        "forearm"
    } else if has(&["arm"]) {
        "upperArm"
    } else if has(&["hand", "wrist"]) {
        "hand"
    } else if has(&["upleg", "thigh", "upperleg"]) {
        "thigh"
    } else if has(&["shin", "calf", "lowerleg", "knee", "leg"]) {
        "shin"
    } else if has(&["foot", "ankle"]) {
        "foot"
    } else if has(&["hips", "pelvis"]) {
        "pelvis"
    } else if has(&["chest"]) {
        "chest"
    } else if has(&["spine", "torso", "abdomen", "waist"]) {
        "spine"
    } else {
        return None;
    })
}

fn is_zero(x: &f32) -> bool {
    *x == 0.
}
fn is_one(x: &f32) -> bool {
    *x == 1.
}
fn canon(x: f32) -> f32 {
    if x == 0. { 0. } else { x }
}

/// Spring motor response for active / powered ragdoll joints, independent of limb size.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DriveParams {
    /// Natural frequency in Hz (0..=30). Zero leaves the limb limp.
    pub frequency: f32,
    /// Damping ratio (0..=100). 1 is critically damped.
    pub damping_ratio: f32,
    /// Maximum angular acceleration in rad/s² (0..=1e6). Zero is unbounded.
    #[serde(skip_serializing_if = "is_zero")]
    pub max_acceleration: f32,
}

impl DriveParams {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=30.).contains(&self.frequency)
            || !(0.0..=100.).contains(&self.damping_ratio)
            || !(0.0..=1.0e6).contains(&self.max_acceleration)
        {
            return Err(
                "ragdoll drive requires frequency 0..30 Hz, dampingRatio 0..100 and maxAcceleration 0..1000000"
                    .into(),
            );
        }
        Ok(())
    }
    pub fn normalize(&mut self) {
        self.frequency = canon(self.frequency);
        self.damping_ratio = canon(self.damping_ratio);
        self.max_acceleration = canon(self.max_acceleration);
    }
}

/// Flat declarative motor profile with optional per-region and per-bone overrides.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DriveProfile {
    /// Base natural frequency in Hz (0..=30).
    pub frequency: f32,
    /// Base damping ratio (0..=100).
    pub damping_ratio: f32,
    /// Base maximum angular acceleration in rad/s² (0..=1e6).
    #[serde(skip_serializing_if = "is_zero")]
    pub max_acceleration: f32,
    /// Per-region motor overrides (e.g. "upperArm", "chest").
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<String, DriveParams>,
    /// Per-bone / node motor overrides (highest precedence).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bones: BTreeMap<String, DriveParams>,
}

impl DriveProfile {
    pub fn validate(&self) -> Result<()> {
        DriveParams {
            frequency: self.frequency,
            damping_ratio: self.damping_ratio,
            max_acceleration: self.max_acceleration,
        }
        .validate()?;
        if self.regions.len() > MAX_REGIONS || self.bones.len() > MAX_BONES {
            return Err(format!(
                "ragdoll drive allows at most {MAX_REGIONS} region overrides and {MAX_BONES} bone overrides"
            ));
        }
        for (region, params) in &self.regions {
            if !valid_region(region) {
                return Err(format!("ragdoll drive names unknown region {region}"));
            }
            params.validate()?;
        }
        for (bone, params) in &self.bones {
            if !valid_name(bone) {
                return Err(format!("ragdoll drive names invalid bone {bone}"));
            }
            params.validate()?;
        }
        Ok(())
    }
    pub fn normalize(&mut self) {
        self.frequency = canon(self.frequency);
        self.damping_ratio = canon(self.damping_ratio);
        self.max_acceleration = canon(self.max_acceleration);
        for d in self.regions.values_mut() {
            d.normalize();
        }
        for d in self.bones.values_mut() {
            d.normalize();
        }
    }
    pub fn is_active(&self) -> bool {
        self.frequency > 0.
            || self.regions.values().any(|d| d.frequency > 0.)
            || self.bones.values().any(|d| d.frequency > 0.)
    }
    pub fn resolve(&self, node: &str, region: Option<&str>) -> DriveParams {
        if let Some(&d) = self.bones.get(node) {
            return d;
        }
        if let Some(d) = region.and_then(|r| self.regions.get(r).copied()) {
            return d;
        }
        DriveParams {
            frequency: self.frequency,
            damping_ratio: self.damping_ratio,
            max_acceleration: self.max_acceleration,
        }
    }
}

/// Per-bone and per-region physics blend multipliers (0..=1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BlendWeights {
    /// Default physics weight for unlisted bones (0..=1, default 1).
    #[serde(skip_serializing_if = "is_one")]
    pub default: f32,
    /// Per-region physics blend weights (0..=1).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub regions: BTreeMap<String, f32>,
    /// Per-bone / node physics blend weights (0..=1, highest precedence).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bones: BTreeMap<String, f32>,
}

impl Default for BlendWeights {
    fn default() -> Self {
        Self {
            default: 1.,
            regions: BTreeMap::new(),
            bones: BTreeMap::new(),
        }
    }
}

impl BlendWeights {
    pub fn is_default(&self) -> bool {
        self.default == 1. && self.regions.is_empty() && self.bones.is_empty()
    }
    pub fn validate(&self) -> Result<()> {
        if !unit(self.default) {
            return Err("ragdoll weights.default must be in 0..1".into());
        }
        if self.regions.len() > MAX_REGIONS || self.bones.len() > MAX_BONES {
            return Err(format!(
                "ragdoll weights allow at most {MAX_REGIONS} regions and {MAX_BONES} bones"
            ));
        }
        for (region, &w) in &self.regions {
            if !valid_region(region) || !unit(w) {
                return Err(format!(
                    "ragdoll weights.regions.{region} needs a valid region name and weight 0..1"
                ));
            }
        }
        for (bone, &w) in &self.bones {
            if !valid_name(bone) || !unit(w) {
                return Err(format!(
                    "ragdoll weights.bones.{bone} needs a valid node name and weight 0..1"
                ));
            }
        }
        Ok(())
    }
    pub fn normalize(&mut self) {
        self.default = canon(self.default);
        for w in self.regions.values_mut() {
            *w = canon(*w);
        }
        for w in self.bones.values_mut() {
            *w = canon(*w);
        }
    }
    pub fn for_bone(&self, node: &str, region: Option<&str>) -> f32 {
        self.bones
            .get(node)
            .copied()
            .or_else(|| region.and_then(|r| self.regions.get(r).copied()))
            .unwrap_or(self.default)
            .clamp(0., 1.)
    }
    fn subframe(&mut self, old: &Self, t: f32) {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let next = self.clone();
        self.default = mix(old.default, next.default);
        for (region, w) in &mut self.regions {
            let from = old.regions.get(region).copied().unwrap_or(old.default);
            *w = mix(from, *w);
        }
        for (region, &from) in &old.regions {
            if !self.regions.contains_key(region) {
                self.regions.insert(region.clone(), mix(from, next.default));
            }
        }
        for (bone, w) in &mut self.bones {
            let from = old.for_bone(bone, guess_region(bone));
            *w = mix(from, *w);
        }
        for (bone, &from) in &old.bones {
            if !self.bones.contains_key(bone) {
                let to = next.for_bone(bone, guess_region(bone));
                self.bones.insert(bone.clone(), mix(from, to));
            }
        }
    }
}

/// Deterministic physics contact impulse trigger that enters ragdoll automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ImpactTrigger {
    /// Minimum contact impulse in N·s (0.001..=1e6) required to trigger ragdoll.
    pub impulse: f32,
    /// Optional region filter (e.g. ["chest", "head"]). Empty accepts any region.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<String>,
    /// Optional bone/node name filter. Empty accepts any bone when `regions` is also empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<String>,
    /// Blend-in seconds on impact (0..=10, default 0).
    #[serde(skip_serializing_if = "is_zero")]
    pub blend_in: f32,
    /// Optional drive profile activated on impact (e.g. powered hit reaction).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive: Option<DriveProfile>,
    /// Optional per-bone / per-region physics blend weights activated on impact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weights: Option<BlendWeights>,
    /// Share of the contact impulse transferred onto the hit ragdoll body (0..=2, default 1).
    #[serde(skip_serializing_if = "is_one")]
    pub impulse_scale: f32,
}

impl Default for ImpactTrigger {
    fn default() -> Self {
        Self {
            impulse: 0.,
            regions: vec![],
            bones: vec![],
            blend_in: 0.,
            drive: None,
            weights: None,
            impulse_scale: 1.,
        }
    }
}

impl ImpactTrigger {
    pub fn validate(&self) -> Result<()> {
        if !(0.001..=1.0e6).contains(&self.impulse)
            || !(0.0..=10.).contains(&self.blend_in)
            || !(0.0..=2.).contains(&self.impulse_scale)
            || self.regions.len() > MAX_REGIONS
            || self.bones.len() > MAX_BONES
            || self.regions.iter().any(|r| !valid_region(r))
            || self.bones.iter().any(|b| !valid_name(b))
        {
            return Err(
                "ragdoll impactTrigger requires impulse 0.001..1000000, blendIn 0..10, impulseScale 0..2, valid regions and bone names"
                    .into(),
            );
        }
        if let Some(d) = &self.drive {
            d.validate()?;
        }
        if let Some(w) = &self.weights {
            w.validate()?;
        }
        Ok(())
    }
    pub fn normalize(&mut self) {
        self.impulse = canon(self.impulse);
        self.blend_in = canon(self.blend_in);
        self.impulse_scale = canon(self.impulse_scale);
        if let Some(d) = &mut self.drive {
            d.normalize();
        }
        if let Some(w) = &mut self.weights {
            w.normalize();
        }
    }
    pub fn matches(&self, node: Option<&str>, region: Option<&str>) -> bool {
        if self.regions.is_empty() && self.bones.is_empty() {
            return true;
        }
        let region_hit = region.is_some_and(|r| self.regions.iter().any(|want| want == r));
        let bone_hit = node.is_some_and(|n| self.bones.iter().any(|want| want == n));
        region_hit || bone_hit
    }
}

/// Deterministic record of the contact that triggered a ragdoll.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImpactRecord {
    pub tick: u32,
    pub impulse: f32,
    pub other: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Entity-level declarative ragdoll defaults (`components.Ragdoll`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive: Option<DriveProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weights: Option<BlendWeights>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impact_trigger: Option<ImpactTrigger>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend_in: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend_out: Option<f32>,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if let Some(d) = &self.drive {
            d.validate()?;
        }
        if let Some(w) = &self.weights {
            w.validate()?;
        }
        if let Some(t) = &self.impact_trigger {
            t.validate()?;
        }
        for value in [self.blend_in, self.blend_out].into_iter().flatten() {
            if !(0.0..=10.).contains(&value) {
                return Err("Ragdoll blendIn and blendOut take 0 to 10 seconds".into());
            }
        }
        Ok(())
    }
}

fn deserialize_patch<'de, T, D>(deserializer: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// World-space transform of one simulated bone on one tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    /// A rig node by unique name, or by `#index`.
    pub node: String,
    /// World rotation of the node's own frame, as a unit XYZW quaternion.
    pub rotation: [f32; 4],
    /// World position of the node's origin in metres. Leave it out to keep
    /// the animated offset from the parent, which preserves bone lengths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<[f32; 3]>,
}

/// The one interface a physics simulation implements to drive ragdolls.
/// Call [`supply`] with it once per tick after bodies have moved.
pub trait PoseSource {
    /// Write this tick's bones for `actor` into `out` and return true.
    /// Return false to leave the actor's last supplied pose in place.
    fn bones(&self, actor: &str, out: &mut Vec<Bone>) -> bool;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// Armed with an `impactTrigger`, waiting for a qualifying collision.
    Armed,
    /// Physics drives the bones. The weight eases in over `blendIn`.
    #[default]
    Simulated,
    /// The last physics pose is frozen and eases out over `blendOut`.
    Recovering,
}

/// How to leave a ragdoll: which state to play, chosen by how the body lies.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GetUp {
    /// A supplied bone that tells which way the body faces, usually the pelvis.
    pub node: String,
    /// The bone's local axis that points out of the chest.
    #[serde(default = "forward")]
    pub axis: [f32; 3],
    /// The bone's local axis that runs along the spine toward the head.
    #[serde(default = "upward")]
    pub spine: [f32; 3],
    /// Graph state to enter when the chest faces the sky.
    #[serde(default)]
    pub up: Option<String>,
    /// Graph state to enter when the chest faces the ground.
    #[serde(default)]
    pub down: Option<String>,
}
fn forward() -> [f32; 3] {
    [0., 0., 1.]
}
fn upward() -> [f32; 3] {
    [0., 1., 0.]
}

/// Where the body came to rest, for gameplay to move the actor's root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recovery {
    pub face_up: bool,
    /// The get-up state entered on the graph, when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// World position of the reference bone, when it carried one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    /// World XZ direction from hips to head along the ground.
    pub heading: [f32; 2],
}

/// What gameplay sends under `animation.ragdoll`.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// `true` starts or continues the ragdoll. `false` starts the recovery.
    pub active: Option<bool>,
    /// This tick's pose, when gameplay supplies it instead of a `PoseSource`.
    pub bones: Option<Vec<Bone>>,
    pub blend_in: Option<f32>,
    pub blend_out: Option<f32>,
    pub get_up: Option<GetUp>,
    /// Motor spring drive profile for active ragdolls (`null` or 0 Hz goes limp).
    #[serde(default, deserialize_with = "deserialize_patch")]
    pub drive: Option<Option<DriveProfile>>,
    /// Per-bone and per-region physics blend weights (0..=1).
    pub weights: Option<BlendWeights>,
    /// Declarative contact impulse trigger (`null` disarms).
    #[serde(default, deserialize_with = "deserialize_patch")]
    pub impact_trigger: Option<Option<ImpactTrigger>>,
    /// `false` drops the ragdoll at once with no blend.
    pub enabled: Option<bool>,
}

/// Saved with the actor. `weight` is the share of the physics pose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Ragdoll {
    pub phase: Phase,
    pub weight: f32,
    /// Seconds since the current phase began.
    pub elapsed: f32,
    pub blend_in: f32,
    pub blend_out: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<Bone>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery: Option<Recovery>,
    /// Active motor spring profile (omitted when limp).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive: Option<DriveProfile>,
    /// Per-bone / per-region blend weights (omitted when uniformly 1.0).
    #[serde(skip_serializing_if = "BlendWeights::is_default")]
    pub weights: BlendWeights,
    /// Declarative contact impulse trigger, if armed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impact_trigger: Option<ImpactTrigger>,
    /// Last contact impact that entered ragdoll automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impact: Option<ImpactRecord>,
    /// Explicit node -> region map populated by physics links when present.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub node_regions: BTreeMap<String, String>,
}
impl Default for Ragdoll {
    fn default() -> Self {
        Self {
            phase: Phase::Simulated,
            weight: 1.,
            elapsed: 0.,
            blend_in: 0.,
            blend_out: 0.4,
            bones: vec![],
            recovery: None,
            drive: None,
            weights: BlendWeights::default(),
            impact_trigger: None,
            impact: None,
            node_regions: BTreeMap::new(),
        }
    }
}

fn smooth(elapsed: f32, duration: f32) -> f32 {
    if duration <= 0. {
        return 1.;
    }
    let t = (elapsed / duration).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Normalize and bound a supplied pose before it enters saved state.
pub fn check(bones: &mut [Bone]) -> Result<()> {
    if bones.len() > MAX_BONES {
        return Err(format!("a ragdoll pose takes at most {MAX_BONES} bones"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for bone in bones.iter_mut() {
        let q = Quat::from_array(bone.rotation);
        if !valid_name(&bone.node)
            || !q.is_finite()
            || !(0.98..=1.02).contains(&q.length_squared())
            || bone.translation.as_ref().is_some_and(|p| !valid_point(p))
        {
            return Err(format!(
                "ragdoll bone {} needs a node name, a unit xyzw rotation and an optional world position within ±100000",
                bone.node
            ));
        }
        if !seen.insert(bone.node.as_str()) {
            return Err(format!("ragdoll bone {} is listed twice", bone.node));
        }
        // A unit rotation is stored as supplied, bit for bit.
        if (q.length_squared() - 1.).abs() > 1e-6 {
            bone.rotation = q.normalize().to_array();
        }
    }
    Ok(())
}

impl Ragdoll {
    /// Create an armed ragdoll slot from entity-level `components.Ragdoll` defaults.
    pub fn from_config(config: &Config) -> Option<Self> {
        if config.impact_trigger.is_none()
            && config.drive.is_none()
            && config.weights.as_ref().is_none_or(BlendWeights::is_default)
            && config.blend_in.is_none()
            && config.blend_out.is_none()
        {
            return None;
        }
        let mut r = Self {
            phase: Phase::Armed,
            weight: 0.,
            elapsed: 0.,
            blend_in: config.blend_in.unwrap_or(0.),
            blend_out: config.blend_out.unwrap_or(0.4),
            drive: config.drive.clone().filter(DriveProfile::is_active),
            weights: config.weights.clone().unwrap_or_default(),
            impact_trigger: config.impact_trigger.clone(),
            ..Default::default()
        };
        if let Some(d) = &mut r.drive {
            d.normalize();
        }
        r.weights.normalize();
        if let Some(t) = &mut r.impact_trigger {
            t.normalize();
        }
        Some(r)
    }

    /// Resolve per-bone physics blend multiplier (0..=1) for `node`.
    pub fn bone_weight(&self, node: &str) -> f32 {
        if self.weights.is_default() {
            return 1.;
        }
        let region = self
            .node_regions
            .get(node)
            .map(String::as_str)
            .or_else(|| guess_region(node));
        self.weights.for_bone(node, region)
    }

    /// Enter ragdoll automatically from a qualifying deterministic physics impact.
    pub fn trigger_impact(&mut self, trigger: &ImpactTrigger, record: ImpactRecord) {
        self.phase = Phase::Simulated;
        self.elapsed = 0.;
        self.blend_in = trigger.blend_in;
        self.recovery = None;
        if let Some(mut drive) = trigger.drive.clone() {
            drive.normalize();
            self.drive = drive.is_active().then_some(drive);
        }
        if let Some(mut weights) = trigger.weights.clone() {
            weights.normalize();
            self.weights = weights;
        }
        self.impact = Some(record);
        self.weight = self.eased();
    }

    fn eased(&self) -> f32 {
        match self.phase {
            Phase::Armed => 0.,
            Phase::Simulated => smooth(self.elapsed, self.blend_in),
            Phase::Recovering => 1. - smooth(self.elapsed, self.blend_out),
        }
    }

    /// One fixed tick. Returns false on the tick after the recovery
    /// reached zero (unless an `impactTrigger` stays armed), so the last
    /// subframes still ease toward it.
    pub(super) fn step(&mut self) -> bool {
        if self.phase == Phase::Armed {
            self.weight = 0.;
            return true;
        }
        let done = self.phase == Phase::Recovering && self.weight <= 0.;
        if done {
            if self.impact_trigger.is_some() {
                self.phase = Phase::Armed;
                self.elapsed = 0.;
                self.weight = 0.;
                self.bones.clear();
                self.recovery = None;
                self.impact = None;
                return true;
            }
            return false;
        }
        self.elapsed = advance(self.elapsed, 1.);
        self.weight = self.eased();
        true
    }

    fn release(&mut self, plan: Option<&GetUp>) -> Result<()> {
        let mut recovery = Recovery {
            face_up: true,
            state: None,
            position: None,
            heading: [0., 1.],
        };
        if let Some(plan) = plan {
            let axis = Vec3::from_array(plan.axis);
            let spine = Vec3::from_array(plan.spine);
            if !valid_name(&plan.node)
                || !valid_point(&plan.axis)
                || !valid_point(&plan.spine)
                || axis.length_squared() < 1e-12
                || spine.length_squared() < 1e-12
                || [&plan.up, &plan.down]
                    .into_iter()
                    .flatten()
                    .any(|s| !crate::valid_id(s))
            {
                return Err(
                    "ragdoll.getUp needs a node, nonzero axis and spine vectors and state IDs".into(),
                );
            }
            let bone = self
                .bones
                .iter()
                .find(|b| b.node == plan.node)
                .ok_or_else(|| format!("ragdoll.getUp.node {} is not a supplied bone", plan.node))?;
            let q = Quat::from_array(bone.rotation);
            recovery.face_up = (q * axis).y >= 0.;
            recovery.state = if recovery.face_up { &plan.up } else { &plan.down }.clone();
            recovery.position = bone.translation;
            let along = q * spine;
            let flat = glam::Vec2::new(along.x, along.z);
            if flat.length_squared() > 1e-10 {
                recovery.heading = flat.normalize().to_array();
            }
        }
        self.phase = Phase::Recovering;
        self.elapsed = 0.;
        self.weight = self.eased();
        self.recovery = Some(recovery);
        Ok(())
    }
}

impl Request {
    /// The graph slot receives the get-up state, so the state machine and
    /// the blend back to animation start on the same tick.
    pub(super) fn apply(
        self,
        slot: &mut Option<Box<Ragdoll>>,
        graph: &mut Option<Box<graph::Machine>>,
    ) -> Result<()> {
        if self.enabled == Some(false) {
            *slot = None;
            return Ok(());
        }
        // Validate additive fields up front so an error never mutates state.
        let mut next_drive = match self.drive {
            Some(Some(mut d)) => {
                d.validate()?;
                d.normalize();
                Some(d.is_active().then_some(d))
            }
            Some(None) => Some(None),
            None => None,
        };
        let mut next_weights = match self.weights {
            Some(mut w) => {
                w.validate()?;
                w.normalize();
                Some(w)
            }
            None => None,
        };
        let mut next_trigger = match self.impact_trigger {
            Some(Some(mut t)) => {
                t.validate()?;
                t.normalize();
                Some(Some(t))
            }
            Some(None) => Some(None),
            None => None,
        };
        for value in [self.blend_in, self.blend_out].into_iter().flatten() {
            if !(0.0..=10.).contains(&value) {
                return Err("ragdoll blendIn and blendOut take 0 to 10 seconds".into());
            }
        }
        if self.active == Some(true) {
            let restart = slot
                .as_ref()
                .is_none_or(|r| r.phase != Phase::Simulated);
            if restart {
                let old = slot.take();
                let mut fresh = Ragdoll::default();
                if let Some(prev) = old {
                    // A hit during get-up starts from the frozen pose and preserves config.
                    fresh.bones = prev.bones;
                    if prev.phase == Phase::Armed {
                        fresh.blend_in = prev.blend_in;
                        fresh.blend_out = prev.blend_out;
                    }
                    fresh.drive = prev.drive;
                    fresh.weights = prev.weights;
                    fresh.impact_trigger = prev.impact_trigger;
                    fresh.node_regions = prev.node_regions;
                }
                *slot = Some(Box::new(fresh));
            }
        } else if slot.is_none() && matches!(next_trigger, Some(Some(_))) {
            *slot = Some(Box::new(Ragdoll {
                phase: Phase::Armed,
                weight: 0.,
                ..Default::default()
            }));
        }
        let Some(ragdoll) = slot.as_deref_mut() else {
            // A script may keep sending `active:false` after the recovery.
            if self.bones.is_some() && self.active.is_none() {
                return Err("start the ragdoll with animation.ragdoll.active:true".into());
            }
            return Ok(());
        };
        if let Some(seconds) = self.blend_in {
            ragdoll.blend_in = seconds;
        }
        if let Some(seconds) = self.blend_out {
            ragdoll.blend_out = seconds;
        }
        if let Some(drive) = next_drive.take() {
            ragdoll.drive = drive;
        }
        if let Some(weights) = next_weights.take() {
            ragdoll.weights = weights;
        }
        if let Some(trigger) = next_trigger.take() {
            ragdoll.impact_trigger = trigger;
        }
        if let Some(mut bones) = self.bones
            && ragdoll.phase == Phase::Simulated
        {
            check(&mut bones)?;
            ragdoll.bones = bones;
        }
        if self.active == Some(false) && ragdoll.phase == Phase::Simulated {
            ragdoll.release(self.get_up.as_ref())?;
            let state = ragdoll.recovery.as_ref().and_then(|r| r.state.clone());
            if let (Some(state), Some(machine)) = (state, graph.as_deref_mut()) {
                machine.enter = Some(graph::Enter {
                    state,
                    blend: 0.,
                    offset: 0.,
                    ..Default::default()
                });
            }
        } else if ragdoll.phase == Phase::Armed
            && ragdoll.impact_trigger.is_none()
            && ragdoll.drive.is_none()
            && ragdoll.weights.is_default()
        {
            *slot = None;
            return Ok(());
        } else {
            ragdoll.weight = ragdoll.eased();
        }
        Ok(())
    }
}

impl Ragdoll {
    /// Recover the pose between two ticks: bones move along the shortest
    /// path from their previous transforms and the weight follows.
    pub(super) fn subframe(&mut self, old: Option<&Self>, t: f32) {
        let before = old.map_or(0., |o| o.weight);
        self.weight = before + (self.weight - before) * t;
        let Some(old) = old else { return };
        if !self.weights.is_default() || !old.weights.is_default() {
            self.weights.subframe(&old.weights, t);
        }
        for bone in &mut self.bones {
            let Some(last) = old.bones.iter().find(|b| b.node == bone.node) else {
                continue;
            };
            bone.rotation = Quat::from_array(last.rotation)
                .slerp(Quat::from_array(bone.rotation), t)
                .normalize()
                .to_array();
            if let (Some(a), Some(b)) = (last.translation, bone.translation.as_mut()) {
                *b = Vec3::from_array(a).lerp(Vec3::from_array(*b), t).to_array();
            }
        }
    }
}

/// Hand this tick's simulated bones to every actor whose ragdoll is live.
/// Frozen actors and recovering ragdolls keep the pose they have. Returns
/// the number of actors updated.
pub fn supply(
    poses: &mut BTreeMap<String, Presentation>,
    source: &dyn PoseSource,
    locks: &crate::Locks,
) -> Result<usize> {
    let mut updated = 0;
    let mut bones = vec![];
    for (id, pose) in poses {
        let Some(ragdoll) = pose
            .animation
            .as_mut()
            .and_then(|a| a.ragdoll.as_deref_mut())
            .filter(|r| r.phase == Phase::Simulated)
        else {
            continue;
        };
        if locks.actors.contains(id) || locks.has("animation") {
            continue;
        }
        bones.clear();
        if source.bones(id, &mut bones) {
            check(&mut bones).map_err(|e| format!("actors.{id}: {e}"))?;
            ragdoll.bones.clone_from(&bones);
            updated += 1;
        }
    }
    Ok(updated)
}

/// World-space bones of an evaluated pose, in the form [`PoseSource`]
/// returns them. Physics seeds its bodies from this on the tick a ragdoll
/// starts, so the first simulated pose is the animated one. Returns how
/// many names matched no single node.
pub fn capture<'a>(
    rig: &crate::visual::evaluator::Rig,
    pose: &crate::visual::evaluator::Pose,
    model: glam::Mat4,
    nodes: impl IntoIterator<Item = &'a str>,
    out: &mut Vec<Bone>,
) -> usize {
    let mut unresolved = 0;
    out.clear();
    for name in nodes {
        let Some(world) = rig.node_index(name).and_then(|i| pose.world.get(i)) else {
            unresolved += 1;
            continue;
        };
        let (_, rotation, translation) = (model * *world).to_scale_rotation_translation();
        out.push(Bone {
            node: name.to_string(),
            rotation: rotation.normalize().to_array(),
            translation: Some(translation.to_array()),
        });
    }
    unresolved
}
