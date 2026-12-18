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
    if x > PI {
        x - TAU
    } else if x < -PI {
        x + TAU
    } else {
        x
    }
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
