//! Joint coordinates. The solver and the tools that author limits measure a
//! hinge angle, a cone's swing and its twist with the same functions.
use super::*;

/// B's orientation in A's local frame at zero angle or twist. It carries
/// axis B onto axis A by the shortest arc.
pub(super) fn rest_arc(axis_a: [f32; 3], axis_b: [f32; 3]) -> Q {
    Q::from_rotation_arc(vec(axis_b).normalize(), vec(axis_a).normalize())
}

fn angle(cos: f64, sin: f64) -> f64 {
    // glam is built with scalar-math and libm on native and Wasm.
    glam::DVec2::new(cos, sin).to_angle()
}

/// The shorter signed difference between two angles.
pub(super) fn wrap(x: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    x - TAU * ((x + PI) / TAU).floor()
}

pub(super) struct Frames {
    /// World hinge or twist axes of A and B.
    pub aa: V,
    pub ab: V,
    // World reference directions perpendicular to each axis. They coincide
    // at zero angle.
    pa: V,
    pb: V,
}

impl Frames {
    pub fn new(qa: Q, qb: Q, axis_a: [f32; 3], axis_b: [f32; 3]) -> Self {
        let local = vec(axis_a).normalize();
        let reference = local.any_orthonormal_vector();
        Self {
            aa: qa * local,
            ab: (qb * vec(axis_b)).normalize(),
            pa: qa * reference,
            pb: qb * (rest_arc(axis_a, axis_b).conjugate() * reference),
        }
    }
    /// Rotation of A relative to B about A's axis, in (−π, π].
    pub fn hinge(&self) -> f64 {
        angle(self.pb.dot(self.pa), self.pb.cross(self.pa).dot(self.aa))
    }
    pub fn cone(&self) -> Cone {
        let cross = self.ab.cross(self.aa);
        let sin = cross.length();
        let cos = self.aa.dot(self.ab);
        // Remove the swing first. The remainder turns about A's axis.
        let carried = Q::from_rotation_arc(self.ab, self.aa) * self.pb;
        Cone {
            swing: angle(cos, sin),
            swing_axis: (sin > 1e-9).then(|| cross / sin),
            twist: angle(carried.dot(self.pa), carried.cross(self.pa).dot(self.aa)),
            twist_axis: (self.aa + self.ab) / (1. + cos).max(0.1),
        }
    }
}

pub(super) struct Cone {
    /// Angle between the two axes, 0 to π.
    pub swing: f64,
    /// Relative spin about this unit axis opens the swing. None when aligned.
    pub swing_axis: Option<V>,
    pub twist: f64,
    /// Relative angular velocity dotted with this vector is the twist rate.
    pub twist_axis: V,
}

/// Where a joint currently sits. Angles are radians and lengths metres.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JointReading {
    /// Distance between the two anchors.
    pub separation: f32,
    #[serde(skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travel: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swing: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist: Option<f32>,
}

impl Default for JointReading {
    fn default() -> Self {
        Self {
            separation: 0.,
            enabled: true,
            angle: None,
            travel: None,
            swing: None,
            twist: None,
        }
    }
}

impl Physics {
    pub fn joint_index(&self, id: &str) -> Option<usize> {
        self.0.config.joints.iter().position(|j| j.id.as_deref() == Some(id))
    }
    /// Measure a joint from the committed poses with the solver's own
    /// coordinates.
    pub fn joint_reading(&self, index: usize) -> Option<JointReading> {
        let joint = self.0.config.joints.get(index)?;
        let (a, b) = (self.0.bodies.get(&joint.a)?, self.0.bodies.get(&joint.b)?);
        let (qa, qb) = (quat(a.pose.rotation), quat(b.pose.rotation));
        let delta = vec(a.pose.translation) + qa * vec(joint.anchor_a)
            - vec(b.pose.translation)
            - qb * vec(joint.anchor_b);
        let mut reading = JointReading {
            separation: delta.length() as f32,
            enabled: joint.enabled,
            ..Default::default()
        };
        match joint.kind {
            JointKind::Hinge { axis_a, axis_b, .. } => {
                reading.angle = Some(Frames::new(qa, qb, axis_a, axis_b).hinge() as f32);
            }
            JointKind::Slider { axis_b, .. } => {
                reading.travel = Some(delta.dot((qb * vec(axis_b)).normalize()) as f32);
            }
            JointKind::ConeTwist { axis_a, axis_b, .. } => {
                let cone = Frames::new(qa, qb, axis_a, axis_b).cone();
                reading.swing = Some(cone.swing as f32);
                reading.twist = Some(cone.twist as f32);
            }
            _ => {}
        }
        Some(reading)
    }
    /// Readings of every named joint, for the gameplay frame.
    pub fn named_joints(&self) -> BTreeMap<&str, JointReading> {
        let joints = self.0.config.joints.iter().enumerate();
        joints
            .filter_map(|(i, j)| Some((j.id.as_deref()?, self.joint_reading(i)?)))
            .collect()
    }
    fn check_joint(&self, joint: &Joint) -> Result<()> {
        joint.validate()?;
        if let Some(plane) = self.0.config.plane {
            plane.joint(joint)?;
        }
        let end = |id: &str| self.body(id).ok_or_else(|| format!("Unknown joint body {id}"));
        if end(&joint.a)?.kind != BodyKind::Dynamic && end(&joint.b)?.kind != BodyKind::Dynamic {
            return Err("At least one end of a joint must be dynamic".into());
        }
        Ok(())
    }
    fn rouse(&mut self, joint: usize) {
        let Snapshot { config, bodies, .. } = self.0.touch_joint(joint);
        let Joint { a, b, .. } = &config.joints[joint];
        for id in [a, b] {
            if let Some(entry) = bodies.get_mut(id) {
                entry.quiet = 0;
                entry.lift = None;
                entry.pose.sleeping = false;
            }
        }
    }
    /// Connect two existing bodies. The joint takes effect at the next step.
    pub fn add_joint(&mut self, joint: Joint) -> Result<usize> {
        self.check_joint(&joint)?;
        let joints = &self.0.config.joints;
        if joints.len() >= MAX_JOINTS {
            return Err(format!("At most {MAX_JOINTS} joints"));
        }
        if joint.id.is_some() && joints.iter().any(|j| j.id == joint.id) {
            return Err(format!("Duplicate joint id {}", joint.id.as_deref().unwrap_or("")));
        }
        let mut config = PhysicsConfig {
            joints: vec![joint],
            ..Default::default()
        };
        checkpoint::config(&mut config);
        self.0.config.joints.extend(config.joints);
        if !self.0.joint_impulses.is_empty() {
            self.0.joint_impulses.push([0.; 6]);
        }
        let index = self.0.config.joints.len() - 1;
        self.rouse(index);
        Ok(index)
    }
    /// Remove a joint by index, waking both endpoints and preserving remaining impulses.
    pub fn remove_joint(&mut self, index: usize) -> Result<Joint> {
        let old = self
            .0
            .config
            .joints
            .get(index)
            .ok_or_else(|| format!("Unknown joint {index}"))?;
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!(
                "joint {index}: immutable cell collision owned by {owner}"
            ));
        }
        let removed = self.0.config.joints.remove(index);
        if index < self.0.joint_impulses.len() {
            self.0.joint_impulses.remove(index);
        }
        for id in [&removed.a, &removed.b] {
            if let Some(entry) = self.0.bodies.get_mut(id) {
                entry.quiet = 0;
                entry.lift = None;
                entry.pose.sleeping = false;
            }
        }
        Ok(removed)
    }
    /// Remove a named joint by ID.
    pub fn remove_joint_by_id(&mut self, id: &str) -> Result<Joint> {
        let index = self
            .joint_index(id)
            .ok_or_else(|| format!("Unknown joint {id}"))?;
        self.remove_joint(index)
    }
    /// Suspend or re-enable a joint without removing it or disabling its endpoints.
    pub fn set_joint_enabled(&mut self, index: usize, enabled: bool) -> Result<()> {
        let old = self
            .0
            .config
            .joints
            .get(index)
            .ok_or_else(|| format!("Unknown joint {index}"))?;
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!(
                "joint {index}: immutable cell collision owned by {owner}"
            ));
        }
        if old.enabled == enabled {
            return Ok(());
        }
        // Enabling/disabling changes group connectivity and contact exclusions.
        self.0.config.joints[index].enabled = enabled;
        if let Some(stored) = self.0.joint_impulses.get_mut(index) {
            *stored = [0.; 6];
        }
        self.rouse(index);
        Ok(())
    }
    /// Update a joint's local attachment anchors on bodies A and B.
    pub fn set_joint_anchors(
        &mut self,
        index: usize,
        anchor_a: [f32; 3],
        anchor_b: [f32; 3],
    ) -> Result<()> {
        let old = self
            .0
            .config
            .joints
            .get(index)
            .ok_or_else(|| format!("Unknown joint {index}"))?;
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!(
                "joint {index}: immutable cell collision owned by {owner}"
            ));
        }
        let mut config = PhysicsConfig {
            joints: vec![Joint {
                anchor_a,
                anchor_b,
                ..old.clone()
            }],
            ..Default::default()
        };
        self.check_joint(&config.joints[0])?;
        checkpoint::config(&mut config);
        let next = config.joints.remove(0);
        if self.0.config.joints[index] == next {
            return Ok(());
        }
        let state = self.0.touch_joint(index);
        state.config.joints[index] = next;
        if let Some(stored) = state.joint_impulses.get_mut(index) {
            *stored = [0.; 6];
        }
        self.rouse(index);
        Ok(())
    }
    /// Update optional break force (N) and break torque (N·m) thresholds on a joint.
    pub fn set_joint_break(
        &mut self,
        index: usize,
        break_force: Option<f32>,
        break_torque: Option<f32>,
    ) -> Result<()> {
        let old = self
            .0
            .config
            .joints
            .get(index)
            .ok_or_else(|| format!("Unknown joint {index}"))?;
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!(
                "joint {index}: immutable cell collision owned by {owner}"
            ));
        }
        let mut config = PhysicsConfig {
            joints: vec![Joint {
                break_force,
                break_torque,
                ..old.clone()
            }],
            ..Default::default()
        };
        self.check_joint(&config.joints[0])?;
        checkpoint::config(&mut config);
        let next = config.joints.remove(0);
        if self.0.config.joints[index] == next {
            return Ok(());
        }
        let state = self.0.touch_joint(index);
        state.config.joints[index] = next;
        self.rouse(index);
        Ok(())
    }
    /// Replace a joint's kind while keeping its bodies and anchors: a motor
    /// speed, limits, a spring or its target. The remembered load survives
    /// unless the kind itself changes.
    pub fn retune(&mut self, index: usize, kind: JointKind) -> Result<()> {
        self.retune_all(vec![(index, kind)])
    }
    /// Replace the kinds of several joints, or of none if one of them is invalid.
    pub(super) fn retune_all(&mut self, kinds: Vec<(usize, JointKind)>) -> Result<()> {
        let tuned = kinds.into_iter().map(|(index, kind)| self.tuned(index, kind).map(|joint| (index, joint)));
        for (index, joint) in tuned.collect::<Result<Vec<_>>>()? {
            if self.0.config.joints[index] == joint {
                continue;
            }
            let state = self.0.touch_joint(index);
            let old = std::mem::replace(&mut state.config.joints[index], joint);
            let same = std::mem::discriminant(&old.kind) == std::mem::discriminant(&state.config.joints[index].kind);
            if !same && let Some(stored) = state.joint_impulses.get_mut(index) {
                *stored = [0.; 6];
            }
            self.rouse(index);
        }
        Ok(())
    }
    /// A joint with another kind.
    fn tuned(&self, index: usize, kind: JointKind) -> Result<Joint> {
        let old = self.0.config.joints.get(index).ok_or_else(|| format!("Unknown joint {index}"))?;
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!("joint {index}: immutable cell collision owned by {owner}"));
        }
        let mut config = PhysicsConfig {
            joints: vec![Joint { kind, ..old.clone() }],
            ..Default::default()
        };
        self.check_joint(&config.joints[0])?;
        checkpoint::config(&mut config);
        Ok(config.joints.remove(0))
    }
    /// Apply a gameplay joint command for named joint `id`:
    /// - `null` removes the named joint.
    /// - An object with `a` and `b` when `id` does not exist creates a new named joint.
    /// - Otherwise tunes an existing joint's properties (`enabled`, `anchorA`, `anchorB`,
    ///   `contacts`, `breakForce`, `breakTorque`, `kind`) and/or merges fields into its `kind`.
    pub fn apply_joint_edit(&mut self, id: &str, edit: &serde_json::Value) -> Result<()> {
        if edit.is_null() {
            self.remove_joint_by_id(id)?;
            return Ok(());
        }
        if self.joint_index(id).is_none()
            && let Some(obj) = edit.as_object()
            && obj.contains_key("a")
            && obj.contains_key("b")
        {
            let mut spec = obj.clone();
            if let Some(existing) = spec.get("id")
                && existing.as_str() != Some(id)
            {
                return Err(format!("Joint spec id does not match key {id}"));
            }
            spec.insert("id".into(), serde_json::Value::String(id.into()));
            let joint: Joint =
                serde_json::from_value(serde_json::Value::Object(spec)).map_err(|e| e.to_string())?;
            self.add_joint(joint)?;
            return Ok(());
        }
        self.tune(id, edit)
    }
    /// Merge fields into a named joint's properties or `kind`, as gameplay scripts do:
    /// `{"motorSpeed": 2}`, `{"spring": {"stiffness": 40, "damping": 4}}`,
    /// or `{"enabled": false, "anchorA": [0, 0.2, 0], "breakForce": 800}`.
    pub fn tune(&mut self, id: &str, patch: &serde_json::Value) -> Result<()> {
        let index = self.joint_index(id).ok_or_else(|| format!("Unknown joint {id}"))?;
        let old = self.0.config.joints[index].clone();
        if let Some(owner) = self.cell_owner(&old.a).or_else(|| self.cell_owner(&old.b)) {
            return Err(format!("joint {index}: immutable cell collision owned by {owner}"));
        }
        let Some(edits) = patch.as_object() else {
            return Err("A joint change is an object of joint or kind fields".into());
        };
        let mut next = old.clone();
        let mut explicit_kind: Option<JointKind> = None;
        let mut kind_edits = serde_json::Map::new();
        for (key, value) in edits {
            match key.as_str() {
                "enabled" => {
                    next.enabled = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                }
                "contacts" => {
                    next.contacts = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                }
                "anchorA" => {
                    next.anchor_a = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                }
                "anchorB" => {
                    next.anchor_b = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                }
                "breakForce" => {
                    next.break_force = if value.is_null() {
                        None
                    } else {
                        Some(serde_json::from_value(value.clone()).map_err(|e| e.to_string())?)
                    };
                }
                "breakTorque" => {
                    next.break_torque = if value.is_null() {
                        None
                    } else {
                        Some(serde_json::from_value(value.clone()).map_err(|e| e.to_string())?)
                    };
                }
                "kind" => {
                    explicit_kind = Some(serde_json::from_value(value.clone()).map_err(|e| e.to_string())?);
                }
                _ => {
                    kind_edits.insert(key.clone(), value.clone());
                }
            }
        }
        if explicit_kind.is_some() && !kind_edits.is_empty() {
            return Err("Specify either `kind` or individual kind fields, not both".into());
        }
        if let Some(kind) = explicit_kind {
            next.kind = kind;
        } else if !kind_edits.is_empty() {
            let mut kind = serde_json::to_value(&next.kind).map_err(|e| e.to_string())?;
            let fields = kind
                .as_object_mut()
                .ok_or("A joint change is an object of kind fields")?;
            for (key, value) in kind_edits {
                if value.is_null() {
                    fields.remove(&key);
                } else {
                    fields.insert(key, value);
                }
            }
            next.kind = serde_json::from_value(kind).map_err(|e| e.to_string())?;
        }
        let mut config = PhysicsConfig {
            joints: vec![next],
            ..Default::default()
        };
        self.check_joint(&config.joints[0])?;
        checkpoint::config(&mut config);
        let next = config.joints.remove(0);
        if self.0.config.joints[index] == next {
            return Ok(());
        }
        let connectivity_changed = old.enabled != next.enabled || old.contacts != next.contacts;
        let reset_impulse = std::mem::discriminant(&old.kind) != std::mem::discriminant(&next.kind)
            || old.anchor_a != next.anchor_a
            || old.anchor_b != next.anchor_b
            || old.enabled != next.enabled;
        if connectivity_changed {
            self.0.config.joints[index] = next;
            if reset_impulse && let Some(stored) = self.0.joint_impulses.get_mut(index) {
                *stored = [0.; 6];
            }
        } else {
            let state = self.0.touch_joint(index);
            state.config.joints[index] = next;
            if reset_impulse && let Some(stored) = state.joint_impulses.get_mut(index) {
                *stored = [0.; 6];
            }
        }
        self.rouse(index);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(axis: V, angle: f64) -> Q {
        Q::from_axis_angle(axis.normalize(), angle)
    }

    #[test]
    fn hinge_angle_follows_a_about_the_axis_from_any_rest_frame() {
        let axis_a = [0., 0.6, 0.8];
        let axis_b = [1., 0., 0.];
        let qb = turn(dvec3(0.3, -1., 0.2), 0.9);
        let rest = qb * rest_arc(axis_a, axis_b).conjugate();
        for k in -15..=15 {
            let x = f64::from(k) * 0.2;
            let qa = turn(rest * vec(axis_a), x) * rest;
            let got = Frames::new(qa, qb, axis_a, axis_b).hinge();
            assert!((got - x).abs() < 1e-12, "{got} != {x}");
        }
    }

    #[test]
    fn swing_and_twist_rates_match_their_solver_axes() {
        let axis_a = [0., 1., 0.];
        let axis_b = [0., 0.6, 0.8];
        let qb = turn(dvec3(1., 2., -0.5), 0.4);
        let rest = qb * rest_arc(axis_a, axis_b).conjugate();
        let h = 1e-6;
        for (lean, twist) in [(0.3, 0.), (0.9, 0.7), (1.8, -1.1), (2.6, 0.4), (0.05, 2.5)] {
            let up = rest * vec(axis_a);
            let side = rest * V::X;
            let qa = turn(side, lean) * turn(up, twist) * rest;
            let f = Frames::new(qa, qb, axis_a, axis_b);
            let cone = f.cone();
            assert!((cone.swing - lean).abs() < 1e-9, "swing {} != {lean}", cone.swing);
            assert!((cone.twist - twist).abs() < 1e-9, "twist {} != {twist}", cone.twist);
            for spin in [dvec3(0.7, -0.2, 0.4), dvec3(-0.3, 0.9, 0.1), dvec3(0.1, 0.2, -1.)] {
                // Spin A by a small world rotation and B by half of it the
                // other way. Only the relative angular velocity matters.
                let moved = Frames::new(
                    Q::from_scaled_axis(spin * h) * qa,
                    Q::from_scaled_axis(spin * (-0.5 * h)) * qb,
                    axis_a,
                    axis_b,
                )
                .cone();
                let relative = spin * 1.5;
                let swing_rate = (moved.swing - cone.swing) / h;
                let twist_rate = wrap(moved.twist - cone.twist) / h;
                let n = cone.swing_axis.unwrap();
                assert!((swing_rate - relative.dot(n)).abs() < 1e-4, "swing rate at {lean}");
                assert!(
                    (twist_rate - relative.dot(cone.twist_axis)).abs() < 1e-4,
                    "twist rate {twist_rate} != {} at {lean}",
                    relative.dot(cone.twist_axis)
                );
            }
        }
    }
}
