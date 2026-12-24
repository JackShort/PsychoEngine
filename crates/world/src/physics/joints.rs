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
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JointReading {
    /// Distance between the two anchors.
    pub separation: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub angle: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travel: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swing: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist: Option<f32>,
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
    /// Merge fields into a named joint's kind, as gameplay scripts do:
    /// `{"motorSpeed": 2}` or `{"spring": {"stiffness": 40, "damping": 4}}`.
    pub fn tune(&mut self, id: &str, patch: &serde_json::Value) -> Result<()> {
        let index = self.joint_index(id).ok_or_else(|| format!("Unknown joint {id}"))?;
        let mut kind = serde_json::to_value(&self.0.config.joints[index].kind).map_err(|e| e.to_string())?;
        let (Some(fields), Some(edits)) = (kind.as_object_mut(), patch.as_object()) else {
            return Err("A joint change is an object of kind fields".into());
        };
        for (key, value) in edits {
            if value.is_null() {
                fields.remove(key);
            } else {
                fields.insert(key.clone(), value.clone());
            }
        }
        let kind = serde_json::from_value(kind).map_err(|e| e.to_string())?;
        self.retune(index, kind)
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
