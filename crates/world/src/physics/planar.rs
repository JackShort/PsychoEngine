//! Planar worlds share the rigid body lifecycle with 3D worlds. Only
//! positions and rotations meaningful on the selected plane enter the
//! contact, controller and inertia calculations. The hidden coordinate is
//! retained on the entity for sprite ordering and survives a checkpoint.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Plane {
    Xy,
    Xz,
}

impl Plane {
    pub(super) fn normal(self) -> V {
        match self {
            Self::Xy => V::Z,
            Self::Xz => V::Y,
        }
    }
    pub(super) fn upright(self) -> V {
        match self {
            Self::Xy => V::Y,
            Self::Xz => -V::Z,
        }
    }
    pub(crate) fn project(self, p: V) -> V {
        match self {
            Self::Xy => dvec3(p.x, p.y, 0.),
            Self::Xz => dvec3(p.x, 0., p.z),
        }
    }
    pub(super) fn depth(self) -> usize {
        match self {
            Self::Xy => 2,
            Self::Xz => 1,
        }
    }
    pub(super) fn linear(self, v: [f32; 3]) -> Result<()> {
        if v[self.depth()] != 0. {
            return Err(format!(
                "linear motion must stay on the {:?} physics plane",
                self
            ));
        }
        Ok(())
    }
    pub(super) fn angular(self, v: [f32; 3]) -> Result<()> {
        if self.project(vec(v)) != V::ZERO {
            return Err(format!(
                "rotation must use the normal to the {:?} physics plane",
                self
            ));
        }
        Ok(())
    }
    pub(super) fn rotation(self, r: [f32; 4]) -> Result<()> {
        self.angular([r[0], r[1], r[2]])
    }
    pub(super) fn body(self, b: &Body, r: [f32; 4]) -> Result<()> {
        if b.buoyancy != 0. || b.shape.solid() || matches!(b.shape, Shape::Mesh { .. }) {
            return Err(
                "planar physics supports circles, rectangles and capsules without buoyancy".into(),
            );
        }
        self.linear(b.center_of_mass)?;
        self.linear(b.velocity)?;
        self.angular(b.angular_velocity)?;
        self.rotation(r)
    }
    pub(super) fn entry(self, e: &Entry) -> Result<()> {
        self.body(&e.body, e.pose.rotation)?;
        self.linear(e.pose.velocity)?;
        self.angular(e.pose.angular_velocity)?;
        self.linear(e.force)?;
        self.angular(e.torque)?;
        if let Some((_, r)) = e.target {
            self.rotation(r)?;
        }
        if let Some(request) = &e.controller {
            self.linear(request.displacement)?;
        }
        if let Some(m) = &e.pose.movement {
            self.linear(m.displacement)?;
            self.linear(m.normal)?;
            for h in &m.hits {
                self.linear(h.normal)?;
            }
        }
        if !e.wheels.is_empty()
            || !e.pose.wheels.is_empty()
            || self == Self::Xz && e.pose.grounded
            || e.pose.support.as_deref() == Some(GROUND_ID)
        {
            return Err("invalid ground or wheels in planar checkpoint".into());
        }
        Ok(())
    }
    pub(super) fn joint(self, j: &Joint) -> Result<()> {
        self.linear(j.anchor_a)?;
        self.linear(j.anchor_b)?;
        match j.kind {
            JointKind::Fixed { rotation } => self.rotation(rotation),
            JointKind::Hinge { axis_a, axis_b, .. } => {
                self.angular(axis_a)?;
                self.angular(axis_b)?;
                if vec(axis_a).dot(vec(axis_b)) < 0. {
                    return Err("planar hinge axes must point in the same direction".into());
                }
                Ok(())
            }
            JointKind::Slider { axis_b, rotation, .. } => {
                self.linear(axis_b)?;
                self.rotation(rotation)
            }
            JointKind::ConeTwist { .. } => {
                Err("a cone-twist joint requires 3D physics. Use a hinge with limits".into())
            }
            _ => Ok(()),
        }
    }
    pub(super) fn action(self, a: &BodyAction) -> Result<()> {
        use BodyAction::*;
        match a {
            Velocity(v) | Force(v) | Impulse(v) => self.linear(*v),
            ForceAt { force, .. } => self.linear(*force),
            ImpulseAt { impulse, .. } => self.linear(*impulse),
            AngularVelocity(w) | AngularImpulse(w) | Torque(w) => self.angular(*w),
            Rotation(r) | KinematicTarget { rotation: r, .. } | Teleport { rotation: r, .. } => {
                self.rotation(*r)
            }
            MoveAndSlide(m) => self.linear(m.displacement),
            Wheel(_) => Err("wheel suspension requires 3D physics".into()),
            MassProperties(_) | Frame(_) | CollisionFilter { .. } | Enabled(_) | Wake => Ok(()),
        }
    }
    /// Polar moment about the normal for uniform areal density.
    /// A stadium is a rectangle and two translated semicircles.
    pub(super) fn moment(self, b: &Body) -> f64 {
        if b.inertia.is_some() { return b.axis_moments()[self.depth()] }
        let m = f64::from(b.mass);
        match b.shape {
            Shape::Sphere { radius } => m * f64::from(radius).powi(2) * 0.5,
            Shape::Box { half_extents } => {
                m * self.project(vec(half_extents)).length_squared() / 3.
            }
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let r = f64::from(radius);
                let h = f64::from(half_height);
                let pi = std::f64::consts::PI;
                let caps = m * pi * r / (pi * r + 4. * h);
                let bar = (m - caps) * (r * r + h * h) / 3.;
                bar + caps * (0.5 * r * r + h * h + 8. * r * h / (3. * pi))
            }
            Shape::Mesh { .. }
            | Shape::Convex { .. }
            | Shape::Compound { .. }
            | Shape::Cylinder { .. }
            | Shape::Cone { .. } => unreachable!("validated planar shape"),
        }
    }
}

#[cfg(test)]
mod tests;
