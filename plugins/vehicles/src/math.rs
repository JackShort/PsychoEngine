//! Body-frame helpers. Metres, seconds, radians, Y up, -Z ahead, +X right.
use crate::psy::Body;
pub type V = [f32; 3];
pub type Q = [f32; 4];

#[inline(always)]
pub fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline(always)]
pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline(always)]
pub fn mul(a: V, k: f32) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}
#[inline(always)]
pub fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline(always)]
pub fn cross([x, y, z]: V, [a, b, c]: V) -> V {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
#[inline(always)]
pub fn sqrt(x: f32) -> f32 {
    if x < 1e-16 {
        return 0.;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc00000);
    for _ in 0..3 {
        y = 0.5 * (y + x / y);
    }
    y
}
#[inline(always)]
pub fn norm(v: V) -> f32 {
    sqrt(dot(v, v))
}
#[inline(always)]
pub fn unit(v: V) -> V {
    mul(v, 1. / norm(v).max(1e-6))
}
#[inline(always)]
pub fn reject(v: V, n: V) -> V {
    sub(v, mul(n, dot(v, n)))
}
pub fn approach(x: f32, goal: f32, step: f32) -> f32 {
    x + (goal - x).clamp(-step, step)
}
pub fn sin_cos(a: f32) -> (f32, f32) {
    let x = -a * a;
    (
        a * (1. + x * (1. / 6. + x * (1. / 120. + x * (1. / 5040. + x / 362880.)))),
        1. + x * (1. / 2. + x * (1. / 24. + x * (1. / 720. + x * (1. / 40320. + x / 3628800.)))),
    )
}
/// Signed angle in [-pi/2,pi/2] with a nonnegative second argument.
pub fn angle(y: f32, x: f32) -> f32 {
    let r = y.abs();
    let a = x.min(r) / x.max(r).max(1e-10);
    let b = a * a;
    let d = a * (0.999866 + b * (-0.3302995 + b * (0.180141 + b * (-0.085133 + b * 0.0208351))));
    let t = if r > x {
        core::f32::consts::FRAC_PI_2 - d
    } else {
        d
    };
    if y < 0. { -t } else { t }
}

#[derive(Default, Clone, Copy)]
pub struct Axes(pub [V; 3]);
impl Axes {
    pub fn of([x, y, z, w]: Q) -> Self {
        Self([
            [
                1. - 2. * (y * y + z * z),
                2. * (x * y + z * w),
                2. * (x * z - y * w),
            ],
            [
                2. * (x * y - z * w),
                1. - 2. * (x * x + z * z),
                2. * (y * z + x * w),
            ],
            [
                2. * (x * z + y * w),
                2. * (y * z - x * w),
                1. - 2. * (x * x + y * y),
            ],
        ])
    }
    #[inline(always)]
    pub fn world(&self, v: V) -> V {
        add(
            add(mul(self.0[0], v[0]), mul(self.0[1], v[1])),
            mul(self.0[2], v[2]),
        )
    }
    #[inline(always)]
    pub fn local(&self, v: V) -> V {
        [dot(self.0[0], v), dot(self.0[1], v), dot(self.0[2], v)]
    }
}

/// A velocity prediction for solving tire impulses. The host alone integrates
/// final body poses. Static and kinematic supports have zero inverse inertia.
#[derive(Default, Clone, Copy)]
pub struct Motion {
    pub inv_mass: f32,
    inv_inertia: V,
    pub axes: Axes,
    inertial: Axes,
    pub x: V,
    pub v: V,
    pub w: V,
}
impl Motion {
    pub fn new(b: &Body, active: bool) -> Self {
        if b.kind == crate::psy::DYNAMIC {
            if let Some(frame) = crate::psy::mass_frame(b.id) {
                return Self::at_frame(b, active, &frame);
            }
        }
        Self::at_frame(
            b,
            active,
            &crate::psy::MassFrame {
                mass: b.mass,
                inertia: b.inertia,
                center_of_mass: [0.; 3],
                inertia_orientation: [0., 0., 0., 1.],
                flags: 0,
            },
        )
    }
    pub fn at_frame(b: &Body, active: bool, frame: &crate::psy::MassFrame) -> Self {
        let axes = Axes::of(b.rotation);
        let inertial = if !active || frame.inertia_orientation == [0., 0., 0., 1.] {
            axes
        } else {
            Axes(Axes::of(frame.inertia_orientation).0.map(|v| axes.world(v)))
        };
        Self {
            inv_mass: if active { 1. / frame.mass } else { 0. },
            inv_inertia: if active {
                frame.inertia.map(|i| 1. / i.max(1e-7))
            } else {
                [0.; 3]
            },
            axes,
            inertial,
            x: crate::mass::world(b, frame.center_of_mass),
            v: b.velocity,
            w: b.angular_velocity,
        }
    }
    #[inline(always)]
    pub fn at(&self, p: V) -> V {
        add(self.v, cross(self.w, sub(p, self.x)))
    }
    #[inline(always)]
    pub fn angular(&self, torque: V) -> V {
        let a = self.inertial.local(torque);
        self.inertial.world([
            a[0] * self.inv_inertia[0],
            a[1] * self.inv_inertia[1],
            a[2] * self.inv_inertia[2],
        ])
    }
    pub fn impulse(&mut self, j: V, p: V) {
        self.v = add(self.v, mul(j, self.inv_mass));
        self.w = add(self.w, self.angular(cross(sub(p, self.x), j)));
    }
    #[inline(always)]
    pub fn inverse(&self, p: V, a: V, b: V) -> f32 {
        let r = sub(p, self.x);
        self.inv_mass * dot(a, b) + dot(cross(r, a), self.angular(cross(r, b)))
    }
}
