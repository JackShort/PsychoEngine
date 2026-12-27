//! Presentation-only low-latency previews that never mutate `world::State`,
//! digests, or recordings:
//! 1. High-refresh-rate mouse-look preview (`LookPreview`) rotating the rendered
//!    camera and viewmodel between 60 Hz simulation ticks.
//! 2. XR hand and held-object late-latching (`XrHandsPreview`) reprojecting
//!    hand-tracked or held actors to the freshest 90/120 Hz headset controller
//!    or wrist poses.
use art::*;
use serde::Deserialize;
use std::collections::BTreeMap;

fn default_max_pitch_deg() -> f32 {
    89.0
}
fn default_true() -> bool {
    true
}

/// Presentation-only yaw/pitch preview applied to the rendered camera and
/// viewmodel between 60 Hz ticks.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LookPreview {
    /// Yaw delta in radians (positive turns right, matching positive `lookDX`).
    #[serde(default)]
    pub yaw: f32,
    /// Pitch delta in radians (positive pitches up, matching positive `lookDY`).
    #[serde(default)]
    pub pitch: f32,
    /// Maximum absolute camera pitch in degrees after applying preview.
    #[serde(default = "default_max_pitch_deg")]
    pub max_pitch_deg: f32,
    /// Pivot first-person `viewmodel: true` parts around the camera eye by the
    /// same rotation so held equipment stays locked to the crosshair.
    #[serde(default = "default_true")]
    pub viewmodel: bool,
}

impl Default for LookPreview {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            max_pitch_deg: default_max_pitch_deg(),
            viewmodel: true,
        }
    }
}

impl LookPreview {
    /// Apply this presentation-only turn around `eye`, returning the rotated
    /// `(target, rotation_quat)` without modifying any simulation state.
    pub(crate) fn apply(&self, eye: [f32; 3], target: [f32; 3]) -> Result<([f32; 3], Quat), String> {
        let limit = std::f32::consts::TAU;
        if !self.yaw.is_finite()
            || !self.pitch.is_finite()
            || self.yaw.abs() > limit
            || self.pitch.abs() > limit
            || !self.max_pitch_deg.is_finite()
            || !(1.0..=89.9).contains(&self.max_pitch_deg)
        {
            return Err("lookPreview expects finite yaw/pitch within ±2π and maxPitchDeg in 1..89.9".into());
        }
        if self.yaw == 0.0 && self.pitch == 0.0 {
            return Ok((target, Quat::IDENTITY));
        }
        let origin = Vec3::from_array(eye);
        let offset = Vec3::from_array(target) - origin;
        let dist = offset.length();
        if !dist.is_finite() || dist <= 1e-5 {
            return Ok((target, Quat::IDENTITY));
        }
        let dir = offset / dist;
        let base_pitch = dir.y.clamp(-1.0, 1.0).asin();
        let max_pitch = self.max_pitch_deg.to_radians();
        let clamped_pitch = (base_pitch + self.pitch).clamp(-max_pitch, max_pitch);
        let delta_pitch = clamped_pitch - base_pitch;
        let right = dir.cross(Vec3::Y).normalize_or(Vec3::X);
        // Right-handed Y-up: turning right (+lookDX) is negative rotation around +Y;
        // pitching up (+lookDY) is positive rotation around camera right.
        let q = (Quat::from_rotation_y(-self.yaw) * Quat::from_axis_angle(right, delta_pitch)).normalize();
        let new_target = origin + q * offset;
        Ok((new_target.to_array(), q))
    }

    /// Rigid matrix pivoting world-space geometry around `eye` by `q`.
    pub(crate) fn pivot_matrix(eye: [f32; 3], q: Quat) -> Mat4 {
        if q == Quat::IDENTITY {
            return Mat4::IDENTITY;
        }
        let e = Vec3::from_array(eye);
        Mat4::from_translation(e) * Mat4::from_quat(q) * Mat4::from_translation(-e)
    }
}

/// Compute continuous look preview `[yaw_rad, pitch_rad]` across 60 Hz ticks so
/// inter-tick frames have zero stutter and zero wait/interpolation lag.
///
/// - `uncommitted`: mouse displacement not yet committed into any tick (`[lookDX, lookDY]`)
/// - `last_committed`: mouse displacement committed on the most recent tick
/// - `alpha`: current render interpolation factor in `[0, 1]`
/// - `cut`: true if the camera snapped on this frame (no `(1 - alpha)` carry-back)
#[allow(dead_code)]
pub(crate) fn continuous_look_preview(
    uncommitted: [f64; 2],
    last_committed: [f64; 2],
    alpha: f64,
    cut: bool,
    yaw_rad: f64,
    pitch_rad: f64,
) -> [f32; 2] {
    let carry_back = if cut { 0.0 } else { (1.0 - alpha.clamp(0.0, 1.0)).max(0.0) };
    let dx = uncommitted[0] + carry_back * last_committed[0];
    let dy = uncommitted[1] + carry_back * last_committed[1];
    let limit = f64::from(std::f32::consts::TAU);
    [
        (dx * yaw_rad).clamp(-limit, limit) as f32,
        (dy * pitch_rad).clamp(-limit, limit) as f32,
    ]
}

/// Fresh 6DoF rigid pose in the active WebXR reference space.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct XrPoseInput {
    pub position: [f32; 3],
    pub orientation: [f32; 4],
}

impl XrPoseInput {
    fn validate(&self) -> Result<(Vec3, Quat), String> {
        let q = Quat::from_array(self.orientation);
        if !self.position.iter().all(|v| v.is_finite() && v.abs() < 1000.0)
            || !self.orientation.iter().all(|v| v.is_finite())
            || (q.length_squared() - 1.0).abs() > 1e-2
        {
            return Err("xrHands pose requires finite position within 1 km and unit orientation".into());
        }
        Ok((Vec3::from_array(self.position), q.normalize()))
    }
}

/// Fresh per-frame WebXR controller / wrist poses for one hand.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct XrHandInput {
    #[serde(default)]
    pub grip: Option<XrPoseInput>,
    #[serde(default)]
    pub aim: Option<XrPoseInput>,
    #[serde(default)]
    pub wrist: Option<XrPoseInput>,
}

impl XrHandInput {
    fn pose(&self, space: XrHandSpace) -> Option<XrPoseInput> {
        match space {
            XrHandSpace::Grip => self.grip.or(self.wrist).or(self.aim),
            XrHandSpace::Aim => self.aim.or(self.grip).or(self.wrist),
            XrHandSpace::Wrist => self.wrist.or(self.grip).or(self.aim),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum XrHandSide {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum XrHandSpace {
    #[default]
    Grip,
    Aim,
    Wrist,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum XrLatchMode {
    /// Compute the rigid delta between the fresh headset hand pose and the last
    /// committed 60 Hz XR hand pose (`fresh * committed^-1`) and apply it to the
    /// actor's interpolated pose, preserving arbitrary grab offsets.
    #[default]
    Delta,
    /// Place the actor directly at `fresh_hand_world * (offset, rotation)`.
    Direct,
}

fn identity_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// One actor opted into presentation-side XR hand late-latching.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct XrHandActor {
    pub id: String,
    pub hand: XrHandSide,
    #[serde(default)]
    pub space: XrHandSpace,
    #[serde(default)]
    pub mode: XrLatchMode,
    /// Local position offset in hand space (used in `direct` mode).
    #[serde(default)]
    pub offset: [f32; 3],
    /// Local quaternion offset in hand space (used in `direct` mode).
    #[serde(default = "identity_quat")]
    pub rotation: [f32; 4],
}

/// Fresh per-frame XR hand poses and actor latch bindings supplied on a stereo
/// headset render frame.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct XrHandsPreview {
    #[serde(default)]
    pub left: Option<XrHandInput>,
    #[serde(default)]
    pub right: Option<XrHandInput>,
    #[serde(default)]
    pub actors: Vec<XrHandActor>,
    /// Auto-latch actors whose scene tags include `xr:left` / `xr:right` (or
    /// `xr:left:aim` / `xr:right:aim` / `xr:left:direct` / `xr:right:direct`).
    #[serde(default = "default_true")]
    pub auto_tags: bool,
}

/// Presentation-only transform override applied to an actor during rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ActorTransformOverride {
    /// Replace world translation and rotation directly.
    Direct { translation: Vec3, rotation: Quat },
    /// Apply rigid delta `p' = delta_t + delta_q * p`, `r' = delta_q * r`.
    Delta { delta_t: Vec3, delta_q: Quat },
}

impl ActorTransformOverride {
    pub(crate) fn apply(&self, pose: &mut world::Presentation) {
        match *self {
            Self::Direct { translation, rotation } => {
                pose.translation = translation.to_array();
                pose.rotation = rotation.normalize().to_array();
            }
            Self::Delta { delta_t, delta_q } => {
                let p = Vec3::from_array(pose.translation);
                let q = Quat::from_array(pose.rotation).normalize();
                pose.translation = (delta_t + delta_q * p).to_array();
                pose.rotation = (delta_q * q).normalize().to_array();
            }
        }
    }
}

/// Complete per-frame presentation-only overrides passed into the renderer's
/// visual/lamp/decal extraction without touching `world::State`.
#[derive(Clone, Debug, Default)]
pub(crate) struct PresentationPreview {
    pub viewmodel_mat: Option<Mat4>,
    pub actors: BTreeMap<String, ActorTransformOverride>,
}

impl PresentationPreview {
    pub(crate) fn is_empty(&self) -> bool {
        self.viewmodel_mat.is_none() && self.actors.is_empty()
    }

    /// A light or decal reads the actor pose. Mesh and bone transforms
    /// come from the visual pass, which has already sampled any fragments.
    pub(crate) fn lookup(&self, state: &world::State, id: &str, alpha: f32) -> Option<world::Presentation> {
        Some(self.over(id, state.root_presentation(id, alpha)?))
    }
    /// The pose of an actor, moved if the preview moves it.
    pub(crate) fn over(&self, id: &str, mut pose: world::Presentation) -> world::Presentation {
        if let Some(ov) = self.actors.get(id) {
            ov.apply(&mut pose);
        }
        pose
    }
}

fn committed_hand_world(
    rig: &crate::stereo::Rig,
    xr: &world::arcade::XrState,
    side: XrHandSide,
    space: XrHandSpace,
) -> Option<(Vec3, Quat)> {
    let ctrl = match side {
        XrHandSide::Left => xr.left.as_ref()?,
        XrHandSide::Right => xr.right.as_ref()?,
    };
    let pose = match space {
        XrHandSpace::Grip => ctrl.grip.or_else(|| ctrl.hand.map(|h| h.wrist)).or(ctrl.aim)?,
        XrHandSpace::Aim => ctrl.aim.or(ctrl.grip).or_else(|| ctrl.hand.map(|h| h.wrist))?,
        XrHandSpace::Wrist => ctrl.hand.map(|h| h.wrist).or(ctrl.grip).or(ctrl.aim)?,
    };
    let p = pose.position_f64().map(|v| v as f32);
    let q = pose.orientation_f64().map(|v| v as f32);
    Some((rig.point(p), rig.orientation(q)))
}

fn fresh_hand_world(
    rig: &crate::stereo::Rig,
    hands: &XrHandsPreview,
    side: XrHandSide,
    space: XrHandSpace,
) -> Result<Option<(Vec3, Quat)>, String> {
    let input = match side {
        XrHandSide::Left => hands.left.as_ref(),
        XrHandSide::Right => hands.right.as_ref(),
    };
    let Some(pose) = input.and_then(|h| h.pose(space)) else {
        return Ok(None);
    };
    let (p, q) = pose.validate()?;
    Ok(Some((rig.point(p.to_array()), rig.orientation(q.to_array()))))
}

fn parse_xr_tag(tag: &str) -> Option<(XrHandSide, XrHandSpace, XrLatchMode)> {
    let rest = tag.strip_prefix("xr:")?;
    let mut parts = rest.split(':');
    let side = match parts.next()? {
        "left" => XrHandSide::Left,
        "right" => XrHandSide::Right,
        _ => return None,
    };
    let mut space = XrHandSpace::Grip;
    let mut mode = XrLatchMode::Delta;
    for part in parts {
        match part {
            "grip" => space = XrHandSpace::Grip,
            "aim" => space = XrHandSpace::Aim,
            "wrist" => space = XrHandSpace::Wrist,
            "delta" => mode = XrLatchMode::Delta,
            "direct" => mode = XrLatchMode::Direct,
            _ => return None,
        }
    }
    Some((side, space, mode))
}

/// Resolve presentation-only XR hand / held-object overrides for the current
/// stereo frame. Returns an empty map when no fresh hands or matching actors
/// are active.
pub(crate) fn resolve_xr_hands(
    rig: &crate::stereo::Rig,
    project: &world::Project,
    state: &world::State,
    hands: &XrHandsPreview,
) -> Result<BTreeMap<String, ActorTransformOverride>, String> {
    if hands.left.is_none() && hands.right.is_none() {
        return Ok(BTreeMap::new());
    }
    let committed_xr = state.play.as_ref().and_then(|g| g.xr.as_ref());
    let mut out = BTreeMap::new();

    // 1. Auto-discovered tagged entities (lowest precedence; explicit `actors` overrides them).
    if hands.auto_tags {
        for entity in &project.scene.entities {
            for tag in &entity.tags {
                let Some((side, space, mode)) = parse_xr_tag(tag) else {
                    continue;
                };
                if let Some(ov) = compute_actor_override(
                    rig,
                    hands,
                    committed_xr,
                    side,
                    space,
                    mode,
                    [0.0; 3],
                    [0.0, 0.0, 0.0, 1.0],
                )? {
                    out.insert(entity.id.clone(), ov);
                }
                break;
            }
        }
    }

    // 2. Explicitly bound actors on the frame packet.
    if hands.actors.len() > 64 {
        return Err("xrHands.actors supports at most 64 actors".into());
    }
    for actor in &hands.actors {
        if !world::valid_id(&actor.id) {
            return Err(format!("invalid xrHands actor id {:?}", actor.id));
        }
        let rot = Quat::from_array(actor.rotation);
        if !actor.offset.iter().all(|v| v.is_finite() && v.abs() < 100.0)
            || !actor.rotation.iter().all(|v| v.is_finite())
            || (rot.length_squared() - 1.0).abs() > 1e-2
        {
            return Err("xrHands actor offset/rotation must be finite with unit quaternion".into());
        }
        if let Some(ov) = compute_actor_override(
            rig,
            hands,
            committed_xr,
            actor.hand,
            actor.space,
            actor.mode,
            actor.offset,
            actor.rotation,
        )? {
            out.insert(actor.id.clone(), ov);
        }
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn compute_actor_override(
    rig: &crate::stereo::Rig,
    hands: &XrHandsPreview,
    committed_xr: Option<&world::arcade::XrState>,
    side: XrHandSide,
    space: XrHandSpace,
    mode: XrLatchMode,
    offset: [f32; 3],
    rotation: [f32; 4],
) -> Result<Option<ActorTransformOverride>, String> {
    let Some((fresh_p, fresh_q)) = fresh_hand_world(rig, hands, side, space)? else {
        return Ok(None);
    };
    match mode {
        XrLatchMode::Direct => {
            let off_q = Quat::from_array(rotation).normalize();
            let translation = fresh_p + fresh_q * Vec3::from_array(offset);
            let final_q = (fresh_q * off_q).normalize();
            Ok(Some(ActorTransformOverride::Direct {
                translation,
                rotation: final_q,
            }))
        }
        XrLatchMode::Delta => {
            let Some((old_p, old_q)) = committed_xr.and_then(|xr| committed_hand_world(rig, xr, side, space)) else {
                // Before the first committed XR tick has arrived, avoid snapping
                // arbitrary delta-latched actors to the hand origin.
                return Ok(None);
            };
            // Rigid transform M = M_fresh * M_old^-1:
            //   delta_q = fresh_q * old_q^-1
            //   delta_t = fresh_p - delta_q * old_p
            let delta_q = (fresh_q * old_q.conjugate()).normalize();
            let delta_t = fresh_p - delta_q * old_p;
            Ok(Some(ActorTransformOverride::Delta { delta_t, delta_q }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_preview_turns_right_and_up_and_clamps_pitch() {
        let eye = [0.0, 1.7, 0.0];
        let target = [0.0, 1.7, -5.0];
        let p = LookPreview {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
            max_pitch_deg: 89.0,
            viewmodel: true,
        };
        let (nt, q) = p.apply(eye, target).unwrap();
        // Turning 90° right from -Z faces +X.
        assert!(Vec3::from_array(nt).abs_diff_eq(Vec3::new(5.0, 1.7, 0.0), 1e-4), "{nt:?}");
        // Pitching way past vertical must clamp to max_pitch_deg without flipping.
        let up = LookPreview { yaw: 0.0, pitch: 2.5, max_pitch_deg: 80.0, viewmodel: true };
        let (ut, _) = up.apply(eye, target).unwrap();
        let dir = (Vec3::from_array(ut) - Vec3::from_array(eye)).normalize();
        assert!((dir.y.asin().to_degrees() - 80.0).abs() < 1e-3, "pitch={}", dir.y.asin().to_degrees());
        assert!(dir.z < 0.0, "must not flip over zenith");
        // Pivot matrix rotates a viewmodel point rigidly around the camera eye.
        let vm = LookPreview::pivot_matrix(eye, q);
        let gun_in_front = Vec3::new(0.2, 1.5, -0.5);
        let rotated = vm.transform_point3(gun_in_front);
        let expected = Vec3::new(0.5, 1.5, 0.2);
        assert!(rotated.abs_diff_eq(expected, 1e-4), "rotated={rotated:?} expected={expected:?}");
    }

    #[test]
    fn continuous_look_preview_is_seamless_across_tick_boundaries() {
        // Tick N committed lookDX = 0.05 (yaw goes 0 -> 0.05 rad).
        // Linear camera interpolation shows alpha * 0.05.
        let committed = [0.05, 0.0];
        // Right after commit (alpha = 0.0): preview adds full 0.05 -> total 0.05.
        let p0 = continuous_look_preview([0.0, 0.0], committed, 0.0, false, 1.0, 1.0);
        assert!((0.0 + p0[0] - 0.05).abs() < 1e-6);
        // Halfway through tick (alpha = 0.5) with new mouse delta 0.02 -> interp 0.025 + preview 0.045 = 0.07.
        let p1 = continuous_look_preview([0.02, 0.0], committed, 0.5, false, 1.0, 1.0);
        assert!((0.025 + p1[0] - 0.07).abs() < 1e-6);
        // Next tick commits 0.03 (total yaw 0.08), alpha = 0.02 -> interp 0.0506 + preview 0.0294 = 0.08.
        let p2 = continuous_look_preview([0.0, 0.0], [0.03, 0.0], 0.02, false, 1.0, 1.0);
        assert!((0.05 + 0.02 * 0.03 + p2[0] - 0.08).abs() < 1e-6);
        // On a cut, carry-back is suppressed so only uncommitted applies.
        let pc = continuous_look_preview([0.01, 0.0], committed, 0.2, true, 1.0, 1.0);
        assert!((pc[0] - 0.01).abs() < 1e-6);
    }

    #[test]
    fn xr_delta_late_latch_preserves_arbitrary_held_object_offset() {
        let rig = crate::stereo::Rig::from_camera([2.0, 1.6, 4.0], [2.0, 1.6, -2.0], 1.6).unwrap();
        let old_hand_local: [f32; 3] = [0.25, 1.2, -0.35];
        let old_hand_rot = Quat::IDENTITY;
        let fresh_hand_local: [f32; 3] = [0.30, 1.25, -0.40];
        let fresh_hand_rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);

        let committed_xr = world::arcade::XrState {
            space: world::arcade::ReferenceSpace::LocalFloor,
            yaw_offset: 0,
            head: None,
            left: None,
            right: Some(world::arcade::XrController {
                grip: Some(world::arcade::XrPose {
                    position: old_hand_local.map(|v| (v * 10_000.0).round() as i32),
                    orientation: old_hand_rot.to_array().map(|v| (v * 10_000.0).round() as i16),
                }),
                ..Default::default()
            }),
        };
        let hands = XrHandsPreview {
            left: None,
            right: Some(XrHandInput {
                grip: Some(XrPoseInput {
                    position: fresh_hand_local,
                    orientation: fresh_hand_rot.to_array(),
                }),
                aim: None,
                wrist: None,
            }),
            actors: vec![XrHandActor {
                id: "sword".into(),
                hand: XrHandSide::Right,
                space: XrHandSpace::Grip,
                mode: XrLatchMode::Delta,
                offset: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
            }],
            auto_tags: false,
        };
        // Sword was held 0.4 m ahead of the hand grip in hand-local space at the committed tick.
        let local_grab_offset = Vec3::new(0.0, 0.05, -0.4);
        let old_hand_w = rig.point(old_hand_local);
        let old_hand_wq = rig.orientation(old_hand_rot.to_array());
        let mut sword = world::Presentation {
            translation: (old_hand_w + old_hand_wq * local_grab_offset).to_array(),
            rotation: old_hand_wq.to_array(),
            ..Default::default()
        };
        let ov = compute_actor_override(
            &rig,
            &hands,
            Some(&committed_xr),
            XrHandSide::Right,
            XrHandSpace::Grip,
            XrLatchMode::Delta,
            [0.0; 3],
            [0.0, 0.0, 0.0, 1.0],
        )
        .unwrap()
        .expect("delta override");
        ov.apply(&mut sword);

        let fresh_hand_w = rig.point(fresh_hand_local);
        let fresh_hand_wq = rig.orientation(fresh_hand_rot.to_array());
        let expected_pos = fresh_hand_w + fresh_hand_wq * local_grab_offset;
        assert!(Vec3::from_array(sword.translation).abs_diff_eq(expected_pos, 1e-4));
        assert!(Quat::from_array(sword.rotation).dot(fresh_hand_wq).abs() > 0.9999);
    }

    #[test]
    fn xr_auto_tags_and_direct_override_leave_world_state_unmodified() {
        let rig = crate::stereo::Rig::from_camera([0.0, 1.6, 0.0], [0.0, 1.6, -5.0], 1.6).unwrap();
        let mut p = world::fixtures::example();
        p.game.play = Some(world::Play::default());
        p.game.terrain = Some(world::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,1.6,0]},"Camera":{"target":[0,1.6,-5],"fov":60}}},
                {"id":"leftHand","name":"LeftHand","tags":["xr:left:direct"],"components":{"Transform":{"translation":[0,0,0]},"Driver":{}}},
                {"id":"torch","name":"Torch","tags":["xr:right"],"components":{"Transform":{"translation":[0.2,1.2,-0.5]},"Driver":{}}}
            ]
        })).unwrap();
        let src = "return {step(f){return {}}}";
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = world::Run::new(&p, &world::cook_rules(src).unwrap(), 1, 0).unwrap();
        run.control(serde_json::json!({
            "xr": {
                "space": "local-floor",
                "right": {
                    "grip": {"position": [0.2, 1.2, -0.4], "orientation": [0, 0, 0, 1]}
                }
            }
        })).unwrap();
        run.advance(1).unwrap();
        let before_digest = run.state.digest();

        let hands = XrHandsPreview {
            left: Some(XrHandInput {
                grip: Some(XrPoseInput { position: [-0.3, 1.3, -0.25], orientation: [0.0, 0.0, 0.0, 1.0] }),
                aim: None,
                wrist: None,
            }),
            right: Some(XrHandInput {
                grip: Some(XrPoseInput { position: [0.35, 1.25, -0.45], orientation: [0.0, 0.0, 0.0, 1.0] }),
                aim: None,
                wrist: None,
            }),
            actors: vec![],
            auto_tags: true,
        };
        let overrides = resolve_xr_hands(&rig, &p, &run.state, &hands).unwrap();
        let preview = PresentationPreview { viewmodel_mat: None, actors: overrides };

        let left_pose = preview.lookup(&run.state, "leftHand", 1.0).unwrap();
        assert!(Vec3::from_array(left_pose.translation).abs_diff_eq(Vec3::new(-0.3, 1.3, -0.25), 1e-4));

        // Torch started 0.1m ahead of right grip (z=-0.5 vs -0.4); delta shift (+0.15, +0.05, -0.05) moves it to (0.35, 1.25, -0.55).
        let torch_pose = preview.lookup(&run.state, "torch", 1.0).unwrap();
        assert!(Vec3::from_array(torch_pose.translation).abs_diff_eq(Vec3::new(0.35, 1.25, -0.55), 1e-4));

        // Authoritative simulation state and digest must remain untouched.
        assert_eq!(run.state.digest(), before_digest);
    }
}
