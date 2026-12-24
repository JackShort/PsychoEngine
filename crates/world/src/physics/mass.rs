//! Mass properties belong to the simulated body. The public pose always
//! addresses the authored body origin. Its velocity belongs to the centre
//! of mass, in world coordinates. Moments are about that centre in the
//! body's principal frame, in kg m². The support shape is independent.
use super::*;
use motion::transform_tensor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keep {
    /// Preserve the instantaneous velocity field at every point of the body.
    #[default]
    Velocity,
    /// Preserve linear and total angular momentum about any fixed point.
    Momentum,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MassProperties {
    pub mass: Option<f32>,
    pub inertia: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inertia_orientation: Option<[f32; 4]>,
    pub center_of_mass: Option<[f32; 3]>,
    pub auto_inertia: bool,
    pub keep: Keep,
}

impl MassProperties {
    pub fn of(body: &Body) -> Self {
        Self {
            mass: Some(body.mass),
            inertia: body.inertia,
            inertia_orientation: body.inertia_orientation,
            center_of_mass: Some(body.center_of_mass),
            auto_inertia: body.inertia.is_none(),
            keep: Keep::Velocity,
        }
    }
    pub fn empty(&self) -> bool {
        self.mass.is_none()
            && self.inertia.is_none()
            && self.inertia_orientation.is_none()
            && self.center_of_mass.is_none()
            && !self.auto_inertia
    }
    pub fn validate(&self) -> Result<()> {
        if self.empty() || (self.inertia.is_some() && self.auto_inertia) {
            return Err("Expected mass, centerOfMass, inertia or autoInertia. Cannot specify both inertia and autoInertia".into());
        }
        if self.mass.is_some_and(|m| !(0.001..=1.0e6).contains(&m)) {
            return Err("Mass must be 0.001–1000000 kg".into());
        }
        if let Some(q) = self.inertia_orientation {
            if self.inertia.is_none() || !valid_rotation(q) {
                return Err("inertiaOrientation requires explicit inertia and a unit XYZW quaternion".into());
            }
        }
        if let Some(i) = self.inertia {
            let v = vec(i);
            let sum = v.element_sum();
            if i.iter().any(|x| !(1.0e-12..=1.0e13).contains(x))
                || 2. * v.max_element() > sum * (1. + 1.0e-7)
            {
                return Err("Expected positive local principal moments 1e-12–1e13 kg m² satisfying the triangle inequalities".into());
            }
        }
        if self.center_of_mass.is_some_and(|c| !bounded(c, 1000.)) {
            return Err("Expected local centerOfMass in metres within ±1000".into());
        }
        Ok(())
    }
}

pub(super) fn centered(v: &[f32; 3]) -> bool {
    *v == [0.; 3]
}
impl Entry {
    pub(super) fn center(&self) -> V {
        vec(self.pose.translation) + quat(self.pose.rotation) * vec(self.body.center_of_mass)
    }
}
impl Physics {
    pub fn center_of_mass(&self, id: &str) -> Option<[f32; 3]> {
        self.0.bodies.get(id).map(|e| arr(e.center()).map(zero))
    }
    pub fn principal_inertia(&self, id: &str) -> Option<[f32; 3]> {
        let body = &self.0.bodies.get(id)?.body;
        let mut values = arr(body.moments());
        // Automatic 2D shapes expose the plane's areal moment. Explicit
        // data always retains its three principal values and optional basis.
        if let Some(plane) = self.config().plane.filter(|_| body.inertia.is_none()) {
            values[plane.depth()] = plane.moment(body) as f32;
        }
        Some(values)
    }
}

pub(super) fn apply(e: &mut Entry, edit: MassProperties, plane: Option<Plane>) -> Result<()> {
    if e.body.kind != BodyKind::Dynamic {
        return Err("Changing mass properties requires a dynamic body".into());
    }
    edit.validate()?;
    let mut body = (*e.body).clone();
    if let Some(m) = edit.mass {
        body.mass = m
    }
    if let Some(c) = edit.center_of_mass {
        body.center_of_mass = c
    }
    if edit.auto_inertia || edit.inertia.is_some() {
        body.inertia = edit.inertia;
        body.inertia_orientation = edit.inertia_orientation;
    }
    if let Some(axis) = plane {
        axis.body(&body, e.pose.rotation)?
    }
    let new = SharedBody::new(body)?;
    if new == e.body {
        return Ok(());
    }
    let q = quat(e.pose.rotation);
    let shift = q * (vec(new.center_of_mass) - vec(e.body.center_of_mass));
    let v = vec(e.pose.velocity);
    let w = vec(e.pose.angular_velocity);
    let (v, w) = match edit.keep {
        Keep::Velocity => (v + w.cross(shift), w),
        Keep::Momentum => {
            let p = v * f64::from(e.body.mass);
            let spin = if let Some(ax) = plane {
                (w * ax.moment(&e.body) - shift.cross(p)) / ax.moment(&new)
            } else {
                let l = transform_tensor(e.body.principal_rotation(q), e.body.moments(), w)
                    - shift.cross(p);
                transform_tensor(new.principal_rotation(q), new.moments().recip(), l)
            };
            if new.lock_rotation && spin != V::ZERO {
                return Err("Cannot conserve angular momentum about the new center while rotation is locked".into());
            }
            (p / f64::from(new.mass), spin)
        }
    };
    // Forces already staged in this tick were applied in world space. Keep
    // the wrench at the origin as the reference centre changes.
    let torque = if new.lock_rotation {
        V::ZERO
    } else {
        vec(e.torque) - shift.cross(vec(e.force))
    };
    let velocity = arr(v).map(zero);
    let angular_velocity = arr(w).map(zero);
    let torque = arr(torque).map(zero);
    check_motion(&new, velocity, angular_velocity)?;
    if !bounded(torque, MAX_FORCE) {
        return Err("Torque about new center exceeds limit".into());
    }
    if let Some(ax) = plane {
        ax.linear(velocity)?;
        ax.angular(angular_velocity)?;
        ax.angular(torque)?;
    }
    e.body = new;
    e.pose.velocity = velocity;
    e.pose.angular_velocity = angular_velocity;
    e.torque = torque;
    e.quiet = 0;
    e.lift = None;
    e.pose.sleeping = false;
    Ok(())
}
