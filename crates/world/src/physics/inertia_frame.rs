//! A body's inertia basis maps principal coordinates into the local body
//! frame. The shape, attachment transform and centre of mass all stay in
//! the body frame. World-space kernels only rotate the inertia tensor.
use super::*;

/// Preserve identity-free snapshots and a unique sign for q and -q.
/// Called after validation. A tolerance below two f32 ulps keeps a
/// serialized and reloaded quaternion from walking between roundings.
pub(super) fn canonical(value: Option<[f32; 4]>) -> Option<[f32; 4]> {
    let mut q = value?;
    if (Q::from_array(q.map(f64::from)).length_squared() - 1.).abs() > 2e-7 {
        q = unit(q);
    }
    if q.iter().rev().find(|v| **v != 0.).is_some_and(|v| *v < 0.) {
        q = q.map(|x| -x)
    }
    q = q.map(zero);
    (q != IDENTITY).then_some(q)
}

impl Body {
    pub(super) fn derived_frame(&self) -> (V, Option<[f32; 4]>) {
        convex::prepare(&self.shape)
            .ok()
            .flatten()
            .map_or((V::ZERO, None), |h| h.frame(self.mass, self.center_of_mass))
    }
    /// Effective unit XYZW principal-to-body rotation. A filled convex
    /// may derive a rotated basis from its volume distribution.
    pub fn principal_orientation(&self) -> [f32; 4] {
        if self.inertia.is_none() && matches!(self.shape, Shape::Convex { .. } | Shape::Compound { .. }) {
            return self.derived_frame().1.unwrap_or(IDENTITY);
        }
        self.inertia_orientation.map_or(IDENTITY, unit)
    }
    pub(super) fn axis_moments(&self) -> V {
        diagonal(motion::inertia(self), self.inertia_orientation)
    }
}
impl SharedBody {
    #[inline]
    pub(super) fn principal_rotation(&self, world_body: Q) -> Q {
        match self.orientation() {
            Some(q) => world_body * quat(q),
            None => world_body,
        }
    }
}

/// Diagonal of the tensor in body axes, including its projection
/// about the normal of a planar world. These generally differ from
/// principal moments when the principal axes are rotated.
fn diagonal(moments: V, orientation: Option<[f32; 4]>) -> V {
    let Some(q) = orientation else {
        return moments;
    };
    let frame = quat(q);
    let x = frame * V::X;
    let y = frame * V::Y;
    let z = frame * V::Z;
    x * x * moments.x + y * y * moments.y + z * z * moments.z
}

impl SharedBody {
    /// The Euler step advances principal axes. Undo only the basis
    /// change before publishing the physical body orientation.
    pub(super) fn drift_rotation(&self, q: Q, w: V, moments: V, dt: f64) -> (Q, V) {
        if let Some(frame) = self.orientation() {
            if moments.max_element() != moments.min_element() {
                let local = quat(frame);
                let (world, spin) = motion::rotate(q * local, w, moments, dt);
                return ((world * local.conjugate()).normalize(), spin);
            }
        }
        motion::rotate(q, w, moments, dt)
    }
}

impl Physics {
    pub fn principal_orientation(&self, id: &str) -> Option<[f32; 4]> {
        Some(
            self.0
                .bodies
                .get(id)?
                .body
                .orientation()
                .map_or(IDENTITY, unit),
        )
    }
    /// Legacy axis-aligned mass records expose the diagonal in body axes.
    /// A tilted principal basis needs the complete mass-frame API to
    /// reconstruct the off-diagonal entries.
    pub fn axis_inertia(&self, id: &str) -> Option<[f32; 3]> {
        let body = &self.0.bodies.get(id)?.body;
        if body.orientation().is_some() {
            Some(arr(diagonal(body.moments(), body.orientation())))
        } else {
            self.principal_inertia(id)
        }
    }
}
