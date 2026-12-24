//! Motion matching is a fixed-tick decision. Only the compact sampled tracks
//! cross the package boundary. Candidate descriptors are rebuilt once per
//! asset and shared across actors. Art receives targets, never a physics handle.
use super::*;
use glam::{Mat4, Vec2, Vec3Swizzles};
use std::f32::consts::{PI, TAU};

#[path = "matching.rs"]
mod matching;
pub use matching::*;
#[path = "supports.rs"]
mod supports;
pub use supports::*;
#[cfg(test)]
#[path = "locomotion_tests.rs"]
mod tests;

pub const MOTION_HORIZONS: [f32; 3] = [0.2, 0.4, 0.7];
pub const MAX_MOTION_SAMPLES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Gait {
    Idle,
    Cycle,
    Start,
    Stop,
    Turn,
    Action,
}
impl Gait {
    pub fn loops(self) -> bool {
        matches!(self, Self::Idle | Self::Cycle)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Foot {
    pub root: String,
    pub joint: String,
    pub node: String,
    /// Explicit digital joint. Older tracks resolve the direct toe or ball
    /// child from the rig at presentation time.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub toe: Option<String>,
    /// Bind ankle to sole in the node's own axes (including unit conversion).
    pub sole: [f32; 3],
    pub up: [f32; 3],
    /// Knee bend direction in the fitted, upright character frame.
    pub forward: [f32; 3],
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GaitRig {
    pub pelvis: String,
    pub feet: Vec<Foot>,
    /// Each pose stores pelvis, sole points in feet order, then these landmarks.
    pub features: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GaitSample {
    /// X, Z and unwrapped heading. Millimetres and milliradians.
    pub path: [i32; 3],
    /// Points in the fitted model frame, millimetres.
    pub pose: Vec<[i16; 3]>,
    pub contacts: u8,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GaitTrack {
    pub kind: Gait,
    pub looping: bool,
    pub rig: GaitRig,
    /// How far each contact's elbow or knee follows this clip instead of the
    /// rig's fixed `forward`, 0 to 1 in feet order. Empty when none does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_joint: Vec<f32>,
    pub samples: Vec<GaitSample>,
}
pub(super) fn validate_tracks(tracks: &Motion) -> Result<()> {
    let mut rig = None;
    let mut total = 0;
    for (name, c) in tracks {
        let Some(track) = &c.locomotion else { continue };
        let r = &track.rig;
        let n = track.samples.len();
        let points = 1 + r.feet.len() + r.features.len();
        total += n;
        let mut names = std::collections::BTreeSet::new();
        names.insert(&r.pelvis);
        if total > MAX_MOTION_SAMPLES
            || n < 2
            || !(0.01..=1_800.).contains(&c.seconds)
            || (track.looping && matches!(track.kind, Gait::Start | Gait::Stop | Gait::Turn))
            || (n - 1) as f32 > c.seconds * 60. + 1.01
            || rig.is_some_and(|old| r != old)
            || !(1..=16).contains(&r.feet.len())
            || points > 64
            || !matches!(track.follow_joint.len(), l if l == 0 || l == r.feet.len())
            || track.follow_joint.iter().any(|&v| !unit(v))
            || !valid_name(&r.pelvis)
            || r.features
                .iter()
                .any(|s| !valid_name(s) || !names.insert(s))
            || r.feet.iter().any(|f| {
                !names.insert(&f.node)
                    || [&f.root, &f.joint, &f.node].iter().any(|s| !valid_name(s))
                    || f.toe.as_ref().is_some_and(|s|!valid_name(s)||s==&f.node)
                    || f.root == f.joint
                    || f.joint == f.node
                    || f.root == f.node
                    || !valid_point(&f.sole)
                    || !valid_point(&f.up)
                    || !valid_point(&f.forward)
                    || Vec3::from_array(f.up).length_squared() < 1e-15
                    || Vec3::from_array(f.forward).length_squared() < 1e-12
                    || !(0.0..=4.).contains(&f.height)
            })
            || track.samples.iter().any(|s| {
                s.pose.len() != points
                    || u32::from(s.contacts) >> r.feet.len() != 0
                    || s.path.iter().any(|x| x.unsigned_abs() > 100_000_000)
            })
            || track.samples[0].path != [0; 3]
        {
            return Err(format!(
                "invalid locomotion samples, common rig or budget for {name}"
            ));
        }
        rig = Some(r);
    }
    Ok(())
}

#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchMode {
    #[default]
    Match,
    Graph,
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LocomotionRequest {
    pub enabled: bool,
    pub mode: SearchMode,
    /// World velocity relative to the supporting body.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<[f32; 3]>,
    /// World facing XZ. Defaults to the actor's local +Z.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facing: Option<[f32; 2]>,
    /// World XZ offsets from this actor at MOTION_HORIZONS.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<[[f32; 2]; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Optional walkable support normal, in world axes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal: Option<[f32; 3]>,
    pub grounded: bool,
    pub plant: f32,
    /// Share of foot contact that holds the forefoot against the support.
    #[serde(skip_serializing_if="crate::visual::one")]
    pub toe_plant: f32,
    pub interval: u32,
    pub fade: f32,
    /// Transition mode for matching cuts: `"blend"` (default) or `"inertialize"`.
    #[serde(skip_serializing_if = "TransitionMode::is_default")]
    pub transition_mode: TransitionMode,
    pub min_rate: f32,
    pub max_rate: f32,
    pub step_height: f32,
    pub max_pin: f32,
    /// Limit on the horizontal part alone. On a slope the animated sole rises
    /// or sinks from its anchor without sliding.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_slide: Option<f32>,
    pub max_drop: f32,
    pub slope_limit: f32,
}
impl Default for LocomotionRequest {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: SearchMode::Match,
            velocity: None,
            facing: None,
            path: None,
            action: None,
            normal: None,
            grounded: true,
            plant: 1.,
            toe_plant: 1.,
            interval: 6,
            fade: 0.14,
            transition_mode: TransitionMode::Blend,
            min_rate: 0.65,
            max_rate: 1.45,
            step_height: 0.38,
            max_pin: 0.38,
            max_slide: None,
            max_drop: 0.16,
            slope_limit: 0.88,
        }
    }
}
impl LocomotionRequest {
    pub fn validate(&self) -> Result<()> {
        if self.velocity.is_some_and(|v| !valid_point(&v))
            || self.facing.is_some_and(|v| {
                v.iter().any(|x| x.abs() > 1e5 || !x.is_finite())
                    || Vec2::from_array(v).length_squared() < 1e-12
            })
            || self.path.is_some_and(|v| {
                v.into_iter()
                    .flatten()
                    .any(|x| !x.is_finite() || x.abs() > 1e5)
            })
            || self.action.as_ref().is_some_and(|name| !valid_name(name))
            || self
                .normal
                .is_some_and(|v| !valid_point(&v) || v[1] <= 0.001)
            || !unit(self.plant)
            || !unit(self.toe_plant)
            || !(1..=60).contains(&self.interval)
            || !(0.0..=2.).contains(&self.fade)
            || !(0.05..=5.).contains(&self.min_rate)
            || !(self.min_rate..=5.).contains(&self.max_rate)
            || !(0.01..=4.).contains(&self.step_height)
            || !(0.01..=4.).contains(&self.max_pin)
            || self.max_slide.is_some_and(|v| !(0.01..=4.).contains(&v))
            || !(0.0..=2.).contains(&self.max_drop)
            || !(0.0..=1.55).contains(&self.slope_limit)
        {
            return Err(
                "invalid locomotion request, trajectory, stride limits, fade or foot constraints"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Complete serializable state, including support-relative anchors. No hidden
/// framerate-dependent cursor in the player or renderer.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Locomotion {
    pub request: LocomotionRequest,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<Selection>,
    pub tick: u32,
    pub jumped: bool,
    pub looping: bool,
    pub previous_looping: bool,
    pub pelvis: String,
    pub forward: [f32; 3],
    pub scale: f32,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub feet: Vec<Plant>,
    pub velocity: [f32; 3],
}

fn xyz(p: [i16; 3]) -> Vec3 {
    Vec3::from_array(p.map(|x| x as f32 * 0.001))
}
fn heading(v: Vec2) -> f32 {
    Vec2::new(v.y, v.x).to_angle()
}
fn wrap(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}
fn rotate(v: Vec2, yaw: f32) -> Vec2 {
    let [c, s] = Vec2::from_angle(yaw).to_array();
    Vec2::new(c * v.x + s * v.y, c * v.y - s * v.x)
}
