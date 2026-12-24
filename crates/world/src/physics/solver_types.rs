//! Shared data structures and mass-independent Soft Step (`TGS_Soft`) math
//! used by both `contact_solver` and `joint_solver`.
use super::*;
use glam::DMat3 as Mat;

/// Resting contact skin tolerance in metres (matches `solver::MARGIN`).
pub(super) const MARGIN: f64 = 0.00025;
/// Penetration slop below which no positional push-out bias is applied.
pub(super) const SLOP: f64 = 0.00005;
/// Minimum closing speed (m/s) required to trigger restitution bounce.
pub(super) const BOUNCE_SPEED: f64 = 0.5;
/// Allowed joint rest error (metres or radians) before waking a sleeping pair.
pub(super) const JOINT_REST: f64 = 0.0005;
/// Small band past a joint limit within which a loaded stop may rest.
pub(super) const LIMIT_SLOP: f64 = 0.00002;
/// Default Box3D soft-joint frequency (Hz) for rigid joint rows.
pub(super) const RIGID_JOINT_HERTZ: f64 = 1200.0;
/// Default Box3D soft-joint damping ratio for rigid joint rows.
/// Critically damped (`zeta = 1.0`) keeps implicit Euler L-stable with tight
/// centripetal tracking (`bias_rate * h ~ 0.94`) and sub-micrometre
/// static sag (`1.7e-7 m` under 1g).
pub(super) const RIGID_JOINT_DAMPING: f64 = 1.0;

/// Two local indices into a slice of [`SolverBody`]s (typically within one island).
pub(super) type LocalPair = (u32, u32);

/// Mass-independent soft constraint coefficients (Erin Catto / Ross Nordby
/// `TGS_Soft` formulation from Box2D v3 & Box3D).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Softness {
    /// Drives positional error recovery: `bias = bias_rate * error` (units: 1/s).
    pub bias_rate: f64,
    /// Scales effective mass `m_eff` to introduce compliance (0..=1).
    pub mass_scale: f64,
    /// Scales accumulated impulse for spring damping (0..=1).
    pub impulse_scale: f64,
}

impl Softness {
    /// Perfectly rigid, bias-free constraint (used for speculative contacts and
    /// post-position velocity relaxation passes).
    pub const RIGID: Self = Self {
        bias_rate: 0.0,
        mass_scale: 1.0,
        impulse_scale: 0.0,
    };

    /// Compute Box3D mass-independent soft constraint coefficients for natural
    /// frequency `hertz` (Hz), dimensionless `damping_ratio` (`zeta`), and
    /// substep duration `h` (seconds).
    ///
    /// If `hertz <= 0.0` or `h <= 0.0`, returns [`Self::RIGID`].
    pub fn new(hertz: f64, damping_ratio: f64, h: f64) -> Self {
        if hertz <= 0.0 || h <= 0.0 {
            return Self::RIGID;
        }
        let zeta = damping_ratio.max(0.0);
        let omega = std::f64::consts::TAU * hertz;
        let a1 = 2.0 * zeta + h * omega;
        let a2 = h * omega * a1;
        let a3 = 1.0 / (1.0 + a2);
        Self {
            bias_rate: omega / a1,
            mass_scale: a2 * a3,
            impulse_scale: a3,
        }
    }

    /// Softness for contacts, applying Box3D's 2x stiffness boost when either
    /// body is immovable (static/kinematic) to reduce ground sinking, and
    /// capping frequency relative to the substep rate.
    pub fn for_contact(hertz: f64, damping_ratio: f64, h: f64, has_static: bool) -> Self {
        let inv_h = if h > 0.0 { 1.0 / h } else { 240.0 };
        let effective_hertz = if has_static {
            (2.0 * hertz).min(0.25 * inv_h)
        } else {
            hertz.min(0.25 * inv_h)
        };
        Self::new(effective_hertz, damping_ratio, h)
    }

    /// Effective rigid-joint natural frequency (Hz) for substep `h`.
    pub fn rigid_joint_hertz(h: f64) -> f64 {
        let inv_h = if h > 0.0 { 1.0 / h } else { 240.0 };
        RIGID_JOINT_HERTZ.min(5.0 * inv_h)
    }

    /// Softness for rigid joint rows and limits (stiff, well-damped).
    pub fn for_rigid_joint(h: f64) -> Self {
        Self::new(Self::rigid_joint_hertz(h), RIGID_JOINT_DAMPING, h)
    }
}

/// Cache-friendly moving state of one rigid body during a Soft Step solve.
///
/// Both `contact_solver` and `joint_solver` read and mutate only `SolverBody`
/// values inside an island (or graph-colored pass), keeping inner loops tight
/// and independent of the outer `Snapshot` map.
#[derive(Clone, Copy, Debug)]
pub(super) struct SolverBody {
    /// Linear velocity in world axes (m/s).
    pub v: V,
    /// Angular velocity in world axes (rad/s).
    pub w: V,
    /// Accumulated CoM displacement since the start of the tick (`p - p0`).
    pub dp: V,
    /// CoM position at the start of the tick.
    pub p0: V,
    /// Current orientation quaternion (unit XYZW).
    pub q: Q,
    /// Orientation quaternion at the start of the tick.
    #[allow(dead_code)]
    pub q0: Q,
    /// Inverse mass (`0.0` for static or kinematic bodies).
    pub mass_inv: f64,
    /// Current world-space inverse inertia tensor (`Mat::ZERO` if locked or immovable).
    pub inv_inertia: Mat,
    /// Local center of mass offset from the transform origin.
    pub com: V,
    /// Active 2D plane if this world is planar, else `None`.
    pub plane: Option<Plane>,
    /// Local "up" vector (world `+Y`, or frame up when riding a `Body.frame`).
    pub up: V,
    /// Global body index in the tick's `Rigid` array.
    pub global: u32,
    /// Whether this body is dynamic (`mass_inv > 0.0`).
    pub dynamic: bool,
    /// Whether this body started the solve asleep.
    pub sleeping: bool,
    /// Set to `true` whenever a non-negligible solver impulse acts on this body.
    pub woken: bool,
}

impl SolverBody {
    /// Current center-of-mass world position.
    #[inline]
    pub fn com_pos(&self) -> V {
        self.p0 + self.dp
    }

    /// Current transform origin in world space (`pose.translation`).
    #[inline]
    pub fn origin(&self) -> V {
        if self.com == V::ZERO {
            self.com_pos()
        } else {
            self.com_pos() - self.q * self.com
        }
    }

    /// Apply a linear and angular impulse to this body if it is dynamic.
    #[allow(dead_code)]
    #[inline]
    pub fn apply_impulse(&mut self, linear: V, angular: V) {
        if !self.dynamic {
            return;
        }
        self.v += linear * self.mass_inv;
        self.w += self.inv_inertia * angular;
        self.woken = true;
    }

    /// Apply a pre-multiplied scalar impulse along linear axis `n` and
    /// precomputed `inv_inertia * ra` vector `ia`.
    #[inline]
    pub fn apply_axis_impulse(&mut self, n: V, ia: V, j: f64, sign: f64) {
        if !self.dynamic || j.abs() < 1e-14 {
            return;
        }
        let s = j * sign;
        self.v += n * (s * self.mass_inv);
        self.w += ia * s;
        self.woken = true;
    }
}

/// Borrow two distinct [`SolverBody`] slots mutably.
#[inline]
pub(super) fn pair_mut(bodies: &mut [SolverBody], (i, j): LocalPair) -> (&mut SolverBody, &mut SolverBody) {
    let [a, b] = bodies
        .get_disjoint_mut([i as usize, j as usize])
        .expect("distinct validated solver body indices");
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn softness_coefficients_match_box3d_formulas() {
        let h = 1.0 / 240.0;
        let s = Softness::new(30.0, 10.0, h);
        // Verified analytical values at 30 Hz, zeta=10, h=1/240:
        // omega = 188.49556, a1 = 20.7854, a2 = 16.3248, a3 = 0.05772
        assert!((s.bias_rate - 9.06865).abs() < 1e-3, "bias_rate={}", s.bias_rate);
        assert!((s.mass_scale - 0.94228).abs() < 1e-3, "mass_scale={}", s.mass_scale);
        assert!((s.impulse_scale - 0.05772).abs() < 1e-3, "impulse_scale={}", s.impulse_scale);
        assert!(((s.mass_scale + s.impulse_scale) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn softness_static_boost_doubles_hertz_up_to_nyquist_cap() {
        let h = 1.0 / 240.0;
        let dyn_soft = Softness::for_contact(30.0, 10.0, h, false);
        let static_soft = Softness::for_contact(30.0, 10.0, h, true);
        assert!(static_soft.bias_rate > dyn_soft.bias_rate);
        assert!(static_soft.mass_scale > dyn_soft.mass_scale);
        assert!(static_soft.impulse_scale < dyn_soft.impulse_scale);
        assert_eq!(Softness::new(0.0, 1.0, h), Softness::RIGID);
    }
}
