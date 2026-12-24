//! Box3D Soft Step (`TGS_Soft`) joint constraint solver for all 7 joint kinds.
//!
//! Replaces the legacy split-impulse + `JOINT_SWEEPS = 3` solver with mass-independent
//! soft constraints (`Softness::for_rigid_joint`) per substep:
//! - Zero split-impulse position accumulators (`linear_bias` / `angular_bias` eliminated).
//! - Fresh anchor geometry, Jacobians, and joint coordinates rebuilt every substep.
//! - Per-substep warm-starting of rigid and engaged-limit rows from `[push, twist]`
//!   world impulses, yielding exact steady-state equilibrium (`delta == 0`) on every substep.
//! - Four row modes (`Rigid`, `Limit`, `Motor`, `Spring`) with bias-free post-position
//!   relaxation (`use_bias = false`) that skips motors and springs.

use super::joint_gradient::Gradient;
use super::joint_tree::{self, JointTree};
use super::joints::{self, Frames};
use super::motion::rotation_delta;
use super::solver_types::*;
use super::*;

/// Maximum linear error-recovery velocity (m/s) applied by rigid/limit bias rows.
pub(super) const MAX_LINEAR_BIAS: f64 = 10.0;
/// Maximum angular error-recovery speed (rad/s) applied by rigid/limit bias rows.
pub(super) const MAX_ANGULAR_BIAS: f64 = 20.0;

/// Distance from the centre of a body, in metres, at which its turning counts
/// as a change of speed.
const SETTLED_ARM: f64 = 0.2;

/// Most passes over the joints of an island in one substep, there and back.
#[derive(Clone, Copy, Debug)]
pub(super) struct JointPasses {
    /// Before the bodies move.
    pub bias: usize,
    /// After they have moved.
    pub relax: usize,
    /// Passes end early after one on whose way back no joint changed a velocity by
    /// more than this, in m/s.
    pub settled: f64,
}

impl JointPasses {
    pub fn new(iterations: u8) -> Self {
        #[cfg(test)]
        if let Some(fixed) = tests::PASSES.get() {
            return fixed;
        }
        let iterations = usize::from(iterations);
        Self {
            bias: 4 * iterations,
            relax: 3 * iterations,
            settled: 1.0e-4,
        }
    }

    /// Whether passes may end after one with this largest change, as returned
    /// by [`solve_rows_dir`].
    pub fn settled(&self, change: f64) -> bool {
        change <= self.settled * self.settled
    }
}

/// Joints that have not settled after this many passes are solved exactly where
/// they form trees. Most machines and ragdolls settle earlier, and then passes
/// cost less.
const PASSES_BEFORE_TREES: usize = 4;
/// Groups in which more than one joint in this many closes a loop, such as nets,
/// are solved by [`Gradient`]. Trees are too small a part of them.
const JOINTS_PER_LOOP: usize = 4;

/// Constraint mode of a single 1-DOF [`JointRow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowKind {
    /// Equality positional or angular constraint. Uses [`Softness::for_rigid_joint`]
    /// with clamped bias speed during `use_bias = true` and [`Softness::RIGID`]
    /// during `use_bias = false` relaxation. Warm-started from `[push, twist]`.
    Rigid,
    /// One-sided stop (`Rope`, `Hinge.limits`, `Slider.limits`, `ConeTwist.swing`,
    /// `ConeTwist.twist`). Acts as a rigid speculative stop when `slack > 0.0`
    /// (relaxing only if engaged during bias), and as a soft stop with [`LIMIT_SLOP`]
    /// when `slack <= 0.0`. Engaged stops warm-start from `[push, twist]`.
    Limit,
    /// Velocity motor (`Hinge`, `Slider`) with impulse budget clamped over both the
    /// substep and the tick. Solved during `use_bias = true` only (skipped in relax).
    Motor,
    /// Explicit user [`Spring`] integrated with exact implicit Euler over substep `h`.
    /// Solved during `use_bias = true` only (skipped in relax).
    Spring,
}

/// Per-joint state carried across all substeps of one tick.
#[derive(Clone, Copy, Debug)]
pub(super) struct JointState {
    /// Local indices `(a, b)` into the island's [`SolverBody`] slice.
    pub pair: LocalPair,
    /// Index into `PhysicsConfig::joints` / `Snapshot::joint_impulses`.
    pub joint_index: u32,
    /// Remembered world impulses `[push, twist]` for `Rigid` and `Limit` rows.
    /// Seeded from `Snapshot::joint_impulses[joint_index]` at tick start and
    /// written back at tick end.
    pub impulses: [V; 2],
    /// Cumulative motor impulse spent across substeps of the current tick.
    pub motor_used: f64,
    /// Peak substep `[push, twist]` impulse magnitudes observed across all substeps
    /// of the current tick, used to evaluate `break_force` and `break_torque` even
    /// for single-tick impact impulses that settle before the final substep.
    pub peak_push: f64,
    pub peak_twist: f64,
    /// Whether this joint emitted active rows on the current substep.
    /// `false` for dormant sleeping pairs and immovable (`!a.dynamic && !b.dynamic`)
    /// pairs, in which case `impulses` is preserved untouched.
    pub active: bool,
}

impl JointState {
    /// Construct tick state from a serialized `[f32; 6]` snapshot impulse entry.
    #[allow(dead_code)]
    pub fn new(pair: LocalPair, joint_index: u32, stored: [f32; 6]) -> Self {
        let [x, y, z, u, v, w] = stored;
        Self {
            pair,
            joint_index,
            impulses: [vec([x, y, z]), vec([u, v, w])],
            motor_used: 0.0,
            peak_push: 0.0,
            peak_twist: 0.0,
            active: false,
        }
    }

    /// Construct tick state directly from `[push, twist]` double-precision vectors.
    pub fn from_impulses(pair: LocalPair, joint_index: u32, impulses: [V; 2]) -> Self {
        Self {
            pair,
            joint_index,
            impulses,
            motor_used: 0.0,
            peak_push: 0.0,
            peak_twist: 0.0,
            active: false,
        }
    }

    /// Pack `[push, twist]` back into the `[f32; 6]` snapshot representation.
    #[allow(dead_code)]
    pub fn to_stored(&self) -> [f32; 6] {
        let [x, y, z] = arr(self.impulses[0]);
        let [u, v, w] = arr(self.impulses[1]);
        [x, y, z, u, v, w]
    }
}

/// Precomputed 1-DOF Jacobian and effective mass between two [`SolverBody`]s.
#[derive(Clone, Copy, Debug)]
pub(super) struct JointAxis {
    /// Linear direction (or `V::ZERO` for purely angular constraints).
    pub n: V,
    /// Angular Jacobian on body A (`u × n` for linear, axis vector for angular).
    pub ra: V,
    /// Angular Jacobian on body B (`v × n` for linear, axis vector for angular).
    pub rb: V,
    /// Precomputed `a.inv_inertia * ra` (`V::ZERO` when A is immovable).
    pub ia: V,
    /// Precomputed `b.inv_inertia * rb` (`V::ZERO` when B is immovable).
    pub ib: V,
    /// Inverse effective mass `J M^-1 J^T`.
    pub inv_mass: f64,
    /// Effective mass `1 / inv_mass`, or `0.0` when `inv_mass < 1e-14`.
    pub eff_mass: f64,
}

impl JointAxis {
    #[inline]
    pub fn new(a: &SolverBody, b: &SolverBody, n: V, ra: V, rb: V) -> Self {
        let ma = if a.dynamic { a.mass_inv } else { 0.0 };
        let mb = if b.dynamic { b.mass_inv } else { 0.0 };
        let ia = if a.dynamic { a.inv_inertia * ra } else { V::ZERO };
        let ib = if b.dynamic { b.inv_inertia * rb } else { V::ZERO };
        let inv_mass = (ma + mb) * n.length_squared() + ra.dot(ia) + rb.dot(ib);
        let eff_mass = if inv_mass >= 1e-14 { 1.0 / inv_mass } else { 0.0 };
        Self {
            n,
            ra,
            rb,
            ia,
            ib,
            inv_mass,
            eff_mass,
        }
    }

    #[inline]
    pub fn linear(a: &SolverBody, b: &SolverBody, u: V, v: V, n: V) -> Self {
        Self::new(a, b, n, u.cross(n), v.cross(n))
    }

    #[inline]
    pub fn angular(a: &SolverBody, b: &SolverBody, n: V) -> Self {
        Self::new(a, b, V::ZERO, n, n)
    }

    #[inline]
    pub fn is_angular(&self) -> bool {
        self.n == V::ZERO
    }

    #[inline]
    pub fn speed(&self, a: &SolverBody, b: &SolverBody) -> f64 {
        self.n.dot(a.v - b.v) + self.ra.dot(a.w) - self.rb.dot(b.w)
    }

    #[inline]
    pub fn apply(&self, a: &mut SolverBody, b: &mut SolverBody, j: f64) {
        if j.abs() < 1e-14 {
            return;
        }
        a.apply_axis_impulse(self.n, self.ia, j, 1.0);
        b.apply_axis_impulse(self.n, self.ib, j, -1.0);
    }
}

/// One 1-DOF joint constraint row built for a single substep.
#[derive(Clone, Copy, Debug)]
pub(super) struct JointRow {
    pub pair: LocalPair,
    pub joint_index: u32,
    pub kind: RowKind,
    pub axis: JointAxis,
    /// Softness used during `use_bias = true` (`Softness::for_rigid_joint(h)`
    /// for `Rigid` and engaged `Limit` rows; `Softness::RIGID` otherwise).
    pub softness: Softness,
    /// Precomputed bias/target velocity for `use_bias = true` (unused for
    /// speculative `Limit` rows, which compute `-limit_sign * slack * inv_h`).
    pub bias: f64,
    /// Signed remaining slack for `Limit` rows (`> 0.0` speculative, `<= 0.0` engaged).
    pub slack: f64,
    /// Direction in which a `Limit` pushes the coordinate (`+1.0` lower, `-1.0` upper).
    pub limit_sign: f64,
    /// Implicit Euler compliance `1 / (h * (c + h * k))` for `Spring` rows, else `0.0`.
    pub gamma: f64,
    /// Lower impulse clamp bound.
    pub min: f64,
    /// Upper impulse clamp bound.
    pub max: f64,
    /// Accumulated scalar impulse for this substep.
    pub impulse: f64,
    /// Raw positional/angular violation magnitude (metres or radians) used to
    /// test sleeping dormancy against [`JOINT_REST`].
    rest_error: f64,
}

impl JointRow {
    #[inline]
    fn rigid(
        pair: LocalPair,
        joint_index: u32,
        axis: JointAxis,
        error: f64,
        softness: Softness,
    ) -> Self {
        let max_bias = if axis.is_angular() {
            MAX_ANGULAR_BIAS
        } else {
            MAX_LINEAR_BIAS
        };
        let bias = (softness.bias_rate * error).clamp(-max_bias, max_bias);
        Self {
            pair,
            joint_index,
            kind: RowKind::Rigid,
            axis,
            softness,
            bias,
            slack: 0.0,
            limit_sign: 0.0,
            gamma: 0.0,
            min: f64::NEG_INFINITY,
            max: f64::INFINITY,
            impulse: 0.0,
            rest_error: error.abs(),
        }
    }

    #[inline]
    fn limit(
        pair: LocalPair,
        joint_index: u32,
        axis: JointAxis,
        slack: f64,
        sign: f64,
        softness: Softness,
    ) -> Self {
        let (min, max) = if sign > 0.0 {
            (0.0, f64::INFINITY)
        } else {
            (f64::NEG_INFINITY, 0.0)
        };
        let (row_softness, bias, rest_error) = if slack > 0.0 {
            // Speculative stop: allowed velocity is computed from `slack * inv_h` in `solve_rows`.
            (Softness::RIGID, 0.0, 0.0)
        } else {
            let pen = (-slack - LIMIT_SLOP).max(0.0);
            let max_bias = if axis.is_angular() {
                MAX_ANGULAR_BIAS
            } else {
                MAX_LINEAR_BIAS
            };
            let b = (sign * softness.bias_rate * pen).clamp(-max_bias, max_bias);
            (softness, b, pen)
        };
        Self {
            pair,
            joint_index,
            kind: RowKind::Limit,
            axis,
            softness: row_softness,
            bias,
            slack,
            limit_sign: sign,
            gamma: 0.0,
            min,
            max,
            impulse: 0.0,
            rest_error,
        }
    }

    #[inline]
    fn motor(
        pair: LocalPair,
        joint_index: u32,
        axis: JointAxis,
        target_speed: f64,
        max_force: f64,
        h: f64,
        dt: f64,
        motor_used: f64,
    ) -> Self {
        let max_sub = max_force * h;
        let max_tick = max_force * dt;
        let rem_min = (-max_tick - motor_used).min(0.0);
        let rem_max = (max_tick - motor_used).max(0.0);
        let min = (-max_sub).max(rem_min);
        let max = max_sub.min(rem_max);
        Self {
            pair,
            joint_index,
            kind: RowKind::Motor,
            axis,
            softness: Softness::RIGID,
            bias: target_speed,
            slack: 0.0,
            limit_sign: 0.0,
            gamma: 0.0,
            min,
            max,
            impulse: 0.0,
            rest_error: 0.0,
        }
    }

    /// Implicit Euler spring/damper over substep `h`. `error` must grow at the
    /// axis speed (`d(error)/dt = vn`).
    #[inline]
    fn spring(
        pair: LocalPair,
        joint_index: u32,
        axis: JointAxis,
        error: f64,
        s: Spring,
        h: f64,
    ) -> Option<Self> {
        let k = f64::from(s.stiffness);
        let c = f64::from(s.damping);
        let scale = c + h * k;
        if h <= 0.0 || scale <= 1e-14 {
            return None;
        }
        let gamma = 1.0 / (h * scale);
        let target = -error * k / scale;
        let (min, max) = if s.max_force > 0.0 {
            let cap = f64::from(s.max_force) * h;
            (-cap, cap)
        } else {
            (f64::NEG_INFINITY, f64::INFINITY)
        };
        Some(Self {
            pair,
            joint_index,
            kind: RowKind::Spring,
            axis,
            softness: Softness::RIGID,
            bias: target,
            slack: 0.0,
            limit_sign: 0.0,
            gamma,
            min,
            max,
            impulse: 0.0,
            rest_error: 0.0,
        })
    }

    #[inline]
    fn wakes_sleeper(&self) -> bool {
        match self.kind {
            RowKind::Rigid | RowKind::Limit => self.rest_error > JOINT_REST,
            RowKind::Motor => self.bias != 0.0,
            RowKind::Spring => false,
        }
    }

    /// The same row with its bodies at other places.
    pub fn between(mut self, pair: LocalPair) -> Self {
        self.pair = pair;
        self
    }

    /// Whether the row acts on its bodies and none of its bounds holds it.
    #[inline]
    pub fn pushes(&self, use_bias: bool) -> bool {
        self.axis.eff_mass > 0.0
            && match self.kind {
                RowKind::Rigid => true,
                RowKind::Limit => self.impulse != 0.0,
                RowKind::Motor | RowKind::Spring => {
                    use_bias && self.min < self.impulse && self.impulse < self.max
                }
            }
    }

    /// The speed that the row aims for before the bodies move.
    #[inline]
    pub fn target(&self, inv_h: f64) -> f64 {
        if self.kind == RowKind::Limit && self.slack > 0.0 {
            -self.limit_sign * self.slack * inv_h
        } else {
            self.bias
        }
    }

    /// Whether the row is a stop that does not push and that its bodies, at this
    /// speed towards or away from it, do not reach. Most stops are.
    #[inline]
    fn is_idle(&self, speed: f64, inv_h: f64, use_bias: bool) -> bool {
        let target = if use_bias { self.target(inv_h) } else { 0. };
        self.kind == RowKind::Limit && self.impulse == 0. && (target - speed) * self.limit_sign <= 0.
    }

    #[inline]
    fn can_warm_start(&self) -> bool {
        match self.kind {
            RowKind::Rigid => true,
            RowKind::Limit => self.slack <= 0.0,
            RowKind::Motor | RowKind::Spring => false,
        }
    }
}

/// Reusable per-island / per-thread row buffer avoiding per-substep allocations.
#[derive(Clone, Debug, Default)]
pub(super) struct JointWorkspace {
    pub rows: Vec<JointRow>,
    tree: JointTree,
    /// Whether the passes took long since this island came here.
    stubborn: bool,
    /// Whether too many joints close loops, once that is known.
    tangled: Option<bool>,
    /// Used while they are.
    pub gradient: Gradient,
    /// Whether the pass that runs is a guess for `gradient`.
    guided: bool,
}

impl JointWorkspace {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.rows.capacity() * size_of::<JointRow>() + self.tree.bytes() + self.gradient.bytes()
    }

    /// Make ready for another island.
    pub fn clear(&mut self) {
        self.rows.clear();
        self.stubborn = false;
        self.tangled = None;
    }

    /// Rebuild rows for every joint state in `states` for the current substep.
    #[allow(dead_code)]
    pub fn build_substep(
        &mut self,
        joints: &[Joint],
        states: &mut [JointState],
        bodies: &[SolverBody],
        h: f64,
        dt: f64,
        is_first_substep: bool,
    ) {
        self.build_substep_with(|idx| &joints[idx as usize], states, bodies, h, dt, is_first_substep);
    }

    pub fn build_substep_with<'a>(
        &mut self,
        joint_at: impl Fn(u32) -> &'a Joint,
        states: &mut [JointState],
        bodies: &[SolverBody],
        h: f64,
        dt: f64,
        is_first_substep: bool,
    ) {
        self.begin(bodies);
        for state in states.iter_mut() {
            let joint = joint_at(state.joint_index);
            let a = &bodies[state.pair.0 as usize];
            let b = &bodies[state.pair.1 as usize];
            build_substep_rows(joint, state, a, b, h, dt, is_first_substep, &mut self.rows);
        }
    }

    /// Forget the rows of the last substep. New ones see the bodies as they are.
    pub fn begin(&mut self, bodies: &[SolverBody]) {
        self.rows.clear();
        self.tree.restart(bodies);
        self.gradient.restart();
    }

    /// Apply warm-start impulses for all built rows.
    pub fn warm_start(&self, bodies: &mut [SolverBody]) {
        warm_start_rows(&self.rows, bodies);
    }

    /// Run one Gauss–Seidel solve pass (`use_bias = true` before position
    /// integration, `use_bias = false` for post-position velocity relaxation).
    #[allow(dead_code)]
    pub fn solve(&mut self, bodies: &mut [SolverBody], inv_h: f64, use_bias: bool) {
        solve_rows(&mut self.rows, bodies, inv_h, use_bias);
    }

    /// The way there of a pass before the bodies move. `joints_only` tells that
    /// no contact is solved before the way back.
    pub fn solve_there(&mut self, bodies: &mut [SolverBody], inv_h: f64, joints_only: bool) {
        self.guided = joints_only && self.tangled(bodies);
        if self.guided {
            self.gradient.before(joints(&self.rows), bodies, inv_h, true);
        } else {
            self.gradient.interrupt();
        }
        solve_rows_dir::<false>(&mut self.rows, bodies, inv_h, true, true);
    }

    /// Contacts change the speeds now, with no way there before them.
    pub fn forget(&mut self) {
        self.guided = false;
        self.gradient.interrupt();
    }

    /// Run one pass over all rows in one direction.
    pub fn solve_dir(&mut self, bodies: &mut [SolverBody], inv_h: f64, use_bias: bool, forward: bool) {
        solve_rows_dir::<false>(&mut self.rows, bodies, inv_h, use_bias, forward);
    }

    /// The way back of pass number `pass` before the bodies move. Returns its
    /// largest change, or zero if nothing is left to do for these joints.
    /// `alone` tells that no contact touches their bodies.
    pub fn solve_back(
        &mut self,
        bodies: &mut [SolverBody],
        inv_h: f64,
        pass: usize,
        passes: &JointPasses,
        alone: bool,
    ) -> f64 {
        if self.guided {
            solve_rows_dir::<false>(&mut self.rows, bodies, inv_h, true, false);
            return self.gradient.after(&mut [&mut self.rows], bodies, false);
        }
        let change = solve_rows_dir::<true>(&mut self.rows, bodies, inv_h, true, false);
        if !passes.settled(change) && self.solve_trees(bodies, inv_h, true, pass, alone) {
            return 0.0;
        }
        change
    }

    /// Passes `first` to the last but one over the joints alone, before the bodies
    /// move. Returns whether the joints settled.
    pub fn settle(&mut self, bodies: &mut [SolverBody], inv_h: f64, first: usize, passes: &JointPasses) -> bool {
        (first..passes.bias - 1).any(|pass| {
            if self.tangled(bodies) {
                self.solve_there(bodies, inv_h, true);
                return passes.settled(self.solve_back(bodies, inv_h, pass, passes, true));
            }
            // After an exact solve the way there mostly shows that nothing is left.
            passes.settled(solve_rows_dir::<true>(&mut self.rows, bodies, inv_h, true, true))
                || passes.settled(solve_rows_dir::<true>(&mut self.rows, bodies, inv_h, true, false))
                || self.solve_trees(bodies, inv_h, true, pass, true)
        })
    }

    /// Relax the joints after the bodies have moved.
    pub fn relax(
        &mut self,
        bodies: &mut [SolverBody],
        inv_h: f64,
        passes: &JointPasses,
        alone: bool,
    ) {
        self.gradient.interrupt();
        let guided = self.tangled(bodies);
        for pass in 0..passes.relax {
            let settled = if guided {
                self.gradient.before(joints(&self.rows), bodies, inv_h, false);
                solve_rows_dir::<false>(&mut self.rows, bodies, inv_h, false, false);
                solve_rows_dir::<false>(&mut self.rows, bodies, inv_h, false, true);
                passes.settled(self.gradient.after(&mut [&mut self.rows], bodies, false))
            } else {
                passes.settled(solve_rows_dir::<true>(&mut self.rows, bodies, inv_h, false, false))
                    || passes.settled(solve_rows_dir::<true>(&mut self.rows, bodies, inv_h, false, true))
                    || self.solve_trees(bodies, inv_h, false, pass, alone)
            };
            if settled {
                break;
            }
        }
    }

    /// Whether too many joints close loops for the exact solve of trees.
    fn tangled(&mut self, bodies: &[SolverBody]) -> bool {
        *self.tangled.get_or_insert_with(|| {
            let pairs: Vec<_> = joints(&self.rows).map(|(pair, _)| pair).collect();
            joint_tree::loops(&pairs, bodies) * JOINTS_PER_LOOP > pairs.len()
        })
    }

    /// Solve the joints that form trees exactly if the passes take long.
    /// Returns whether that left nothing to do.
    pub fn solve_trees(
        &mut self,
        bodies: &mut [SolverBody],
        inv_h: f64,
        bias: bool,
        pass: usize,
        alone: bool,
    ) -> bool {
        self.stubborn |= pass + 1 >= PASSES_BEFORE_TREES;
        if !self.stubborn {
            return false;
        }
        !self.tangled(bodies) && self.tree.solve(&mut self.rows, bodies, inv_h, bias) && alone
    }

    /// Commit solved substep impulses back into every active [`JointState`].
    pub fn commit_impulses(&self, states: &mut [JointState]) {
        commit_all_substep_impulses(&self.rows, states);
    }
}

/// The rows of each joint, with its bodies.
fn joints(rows: &[JointRow]) -> impl Iterator<Item = (LocalPair, &[JointRow])> + Clone {
    rows.chunk_by(|a, b| a.joint_index == b.joint_index).map(|rows| (rows[0].pair, rows))
}

/// Returns `true` if `joint` between dormant bodies `(a, b)` exceeds
/// [`JOINT_REST`] or has an active motor and must wake its island.
pub(super) fn wakes_dormant(
    joint: &Joint,
    a: &SolverBody,
    b: &SolverBody,
    h: f64,
    dt: f64,
    rows: &mut Vec<JointRow>,
) -> bool {
    rows.clear();
    let mut dummy = JointState::from_impulses((0, 1), 0, [V::ZERO; 2]);
    build_substep_rows(joint, &mut dummy, a, b, h, dt, true, rows);
    let active = dummy.active;
    rows.clear();
    active
}

#[inline]
fn still(body: &SolverBody) -> bool {
    (body.sleeping && !body.woken) || (!body.dynamic && body.v == V::ZERO && body.w == V::ZERO)
}

/// Emit limit row(s) keeping `value` inside `[low, high]`.
/// When `turns` is true, `value` is wrapped to the turn nearest the range midpoint
/// and a full-turn range (`>= 2π`) emits no rows. When `low == high`, emits one
/// bidirectional [`RowKind::Rigid`] row.
fn push_limit_rows(
    pair: LocalPair,
    joint_index: u32,
    axis: JointAxis,
    value: f64,
    [low, high]: [f32; 2],
    turns: bool,
    softness: Softness,
    rows: &mut Vec<JointRow>,
) {
    let (low, high) = (f64::from(low), f64::from(high));
    if turns && high - low >= std::f64::consts::TAU {
        return;
    }
    let middle = 0.5 * (low + high);
    let value = if turns {
        middle + joints::wrap(value - middle)
    } else {
        value
    };
    if low == high {
        rows.push(JointRow::rigid(pair, joint_index, axis, low - value, softness));
        return;
    }
    rows.push(JointRow::limit(pair, joint_index, axis, value - low, 1.0, softness));
    rows.push(JointRow::limit(pair, joint_index, axis, high - value, -1.0, softness));
}

/// Build fresh substep constraint rows for one joint from the current body poses,
/// apply sleeping dormancy checks, and seed warm-start impulses from `state.impulses`.
///
/// Row ordering within a joint places driving constraints (`Motor`, `Spring`) before
/// hard stops (`Limit`) and structural constraints (`Rigid`), so a single bias pass
/// per substep catches motor/spring loads against stops and preserves exact
/// parallel-axis pin closure before position integration.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_substep_rows(
    joint: &Joint,
    state: &mut JointState,
    a: &SolverBody,
    b: &SolverBody,
    h: f64,
    dt: f64,
    is_first_substep: bool,
    rows: &mut Vec<JointRow>,
) {
    if is_first_substep {
        state.motor_used = 0.0;
    }
    // Immovable / locked pairs (e.g. locked actor joined to static or moving kinematic)
    // emit no rows and keep `state.impulses` untouched for the entire tick.
    if !a.dynamic && !b.dynamic {
        state.active = false;
        return;
    }

    let safe_h = h.max(0.0);
    let safe_dt = dt.max(safe_h);
    let softness = Softness::for_rigid_joint(safe_h);
    let pair = state.pair;
    let joint_index = state.joint_index;
    let first = rows.len();

    let plane = a.plane.or(b.plane);
    let mut u = a.q * (vec(joint.anchor_a) - a.com);
    let mut v = b.q * (vec(joint.anchor_b) - b.com);
    let mut delta = (a.com_pos() + u) - (b.com_pos() + v);
    if let Some(p) = plane {
        u = p.project(u);
        v = p.project(v);
        delta = p.project(delta);
    }

    let linear = |n| JointAxis::linear(a, b, u, v, n);
    let angular = |n| JointAxis::angular(a, b, n);
    let xyz = [V::X, V::Y, V::Z];

    let push_pin = |rows: &mut Vec<JointRow>| {
        for n in xyz {
            if plane.is_some_and(|p| p.normal().dot(n).abs() > 0.5) {
                continue;
            }
            rows.push(JointRow::rigid(pair, joint_index, linear(n), -delta.dot(n), softness));
        }
    };

    match joint.kind {
        JointKind::Ball => {
            push_pin(rows);
        }
        JointKind::Distance {
            distance,
            spring: Some(s),
        } => {
            let n = delta.try_normalize().unwrap_or(V::X);
            let stretch = delta.length() - f64::from(distance);
            if let Some(row) = JointRow::spring(pair, joint_index, linear(n), stretch, s, safe_h) {
                rows.push(row);
            }
        }
        JointKind::Distance {
            distance,
            spring: None,
        } => {
            if distance > 0.0 {
                let d = delta.length();
                let n = delta.try_normalize().unwrap_or(V::X);
                let error = f64::from(distance) - d;
                rows.push(JointRow::rigid(pair, joint_index, linear(n), error, softness));
            } else {
                push_pin(rows);
            }
        }
        JointKind::Rope { length } => {
            if length > 0.0 {
                let d = delta.length();
                let n = delta.try_normalize().unwrap_or(V::X);
                let slack = f64::from(length) - d;
                rows.push(JointRow::limit(
                    pair,
                    joint_index,
                    linear(n),
                    slack,
                    -1.0,
                    softness,
                ));
            } else {
                push_pin(rows);
            }
        }
        JointKind::Fixed { rotation } => {
            push_pin(rows);
            // Rest orientation stores B in A's local frame.
            let target = rotation_delta(a.q * quat(rotation), b.q);
            for n in xyz {
                if plane.is_some_and(|p| p.normal().dot(n).abs() < 0.5) {
                    continue;
                }
                rows.push(JointRow::rigid(pair, joint_index, angular(n), target.dot(n), softness));
            }
        }
        JointKind::Hinge {
            axis_a,
            axis_b,
            motor_speed,
            max_torque,
            limits,
            spring: soft,
        } => {
            let aa = (a.q * vec(axis_a)).normalize();
            let ab = (b.q * vec(axis_b)).normalize();
            let turned = (limits.is_some() || soft.is_some())
                .then(|| Frames::new(a.q, b.q, axis_a, axis_b).hinge());

            // 1. Pin anchor block first so subsequent angular motor/spring/limit/alignment
            //    rows couple through the exact Schur-complement pinned inertia (`I_pin`).
            push_pin(rows);
            // 2. Driving motor / spring about hinge axis.
            if max_torque > 0.0 {
                rows.push(JointRow::motor(
                    pair,
                    joint_index,
                    angular(aa),
                    f64::from(motor_speed),
                    f64::from(max_torque),
                    safe_h,
                    safe_dt,
                    state.motor_used,
                ));
            }
            if let (Some(s), Some(turned)) = (soft, turned) {
                let error = joints::wrap(turned - f64::from(s.rest));
                if let Some(row) = JointRow::spring(pair, joint_index, angular(aa), error, s, safe_h)
                {
                    rows.push(row);
                }
            }
            // 3. Angular limits about hinge axis.
            if let (Some(range), Some(turned)) = (limits, turned) {
                push_limit_rows(pair, joint_index, angular(aa), turned, range, true, softness, rows);
            }
            // 4. Two perpendicular axis-alignment rows (omitted in planar mode where
            //    both axes are already constrained to `plane.normal()`).
            if plane.is_none() {
                let t = aa.any_orthonormal_vector();
                let cross = aa.cross(ab);
                let angle = glam::DVec2::new(aa.dot(ab), cross.length()).to_angle();
                let target = cross.try_normalize().unwrap_or(t) * angle;
                for n in [t, aa.cross(t)] {
                    rows.push(JointRow::rigid(
                        pair,
                        joint_index,
                        angular(n),
                        target.dot(n),
                        softness,
                    ));
                }
            }
        }
        JointKind::Slider {
            axis_b,
            rotation,
            limits,
            motor_speed,
            max_force,
            spring: soft,
        } => {
            let mut axis = (b.q * vec(axis_b)).normalize();
            if let Some(p) = plane {
                axis = p.project(axis).try_normalize().unwrap_or(V::X);
            }
            // Evaluate B's velocity at A's anchor (`v + delta`). Because the rail
            // turns with B, these rows match the exact time derivatives of the offsets.
            let rail = |n| JointAxis::linear(a, b, u, v + delta, n);
            let travel = delta.dot(axis);

            // 1. Driving motor / spring along the rail axis.
            if max_force > 0.0 {
                rows.push(JointRow::motor(
                    pair,
                    joint_index,
                    rail(axis),
                    f64::from(motor_speed),
                    f64::from(max_force),
                    safe_h,
                    safe_dt,
                    state.motor_used,
                ));
            }
            if let Some(s) = soft
                && let Some(row) = JointRow::spring(
                    pair,
                    joint_index,
                    rail(axis),
                    travel - f64::from(s.rest),
                    s,
                    safe_h,
                )
            {
                rows.push(row);
            }
            // 2. Travel limits along the rail axis.
            if let Some(range) = limits {
                push_limit_rows(pair, joint_index, rail(axis), travel, range, false, softness, rows);
            }
            // 3. Perpendicular rail constraints (2 in 3D, 1 in planar mode).
            let t = plane.map_or_else(
                || axis.any_orthonormal_vector(),
                |p| p.normal().cross(axis).try_normalize().unwrap_or(V::X),
            );
            for n in [t, axis.cross(t)] {
                if plane.is_some_and(|p| p.normal().dot(n).abs() > 0.5) {
                    continue;
                }
                rows.push(JointRow::rigid(pair, joint_index, rail(n), -delta.dot(n), softness));
            }
            // 4. Angular orientation lock (3 in 3D, 1 in planar mode).
            let target = rotation_delta(a.q * quat(rotation), b.q);
            for n in xyz {
                if plane.is_some_and(|p| p.normal().dot(n).abs() < 0.5) {
                    continue;
                }
                rows.push(JointRow::rigid(pair, joint_index, angular(n), target.dot(n), softness));
            }
        }
        JointKind::ConeTwist {
            axis_a,
            axis_b,
            swing,
            twist,
            spring: soft,
            target,
        } => {
            let cone = Frames::new(a.q, b.q, axis_a, axis_b).cone();
            // 1. Ball-socket pin block first so swing/twist stops & spring couple
            //    through the exact Schur-complement socket inertia.
            push_pin(rows);
            // 2. 3-axis angular spring toward `target` (or aligned rest arc).
            if let Some(s) = soft {
                let rest = target.map_or_else(|| joints::rest_arc(axis_a, axis_b), quat);
                let error = rotation_delta(a.q * rest, b.q);
                for n in xyz {
                    if let Some(row) =
                        JointRow::spring(pair, joint_index, angular(n), -error.dot(n), s, safe_h)
                    {
                        rows.push(row);
                    }
                }
            }
            // 3. Swing cone stop and twist angle limits.
            if let Some(n) = cone.swing_axis.filter(|_| swing < std::f32::consts::PI) {
                let slack = f64::from(swing) - cone.swing;
                rows.push(JointRow::limit(
                    pair,
                    joint_index,
                    angular(n),
                    slack,
                    -1.0,
                    softness,
                ));
            }
            if let Some(range) = twist {
                let axis = angular(cone.twist_axis);
                push_limit_rows(pair, joint_index, axis, cone.twist, range, true, softness, rows);
            }
        }
    }

    // Sleeping dormancy check: if both ends are still and no row violates
    // `JOINT_REST` (and no motor has a non-zero target speed), drop the rows
    // and preserve `state.impulses` untouched until the pair wakes.
    if still(a) && still(b) {
        let needs_wake = rows[first..].iter().any(JointRow::wakes_sleeper);
        if !needs_wake {
            rows.truncate(first);
            state.active = false;
            return;
        }
    }

    state.active = true;

    // Seed rigid and engaged-limit rows by orthogonal projection of `[push, twist]`.
    let [push, twist] = state.impulses;
    for row in &mut rows[first..] {
        if !row.can_warm_start() {
            continue;
        }
        let (axis_vec, stored) = if row.axis.is_angular() {
            (row.axis.ra, twist)
        } else {
            (row.axis.n, push)
        };
        let scale = axis_vec.length_squared();
        if scale == 0.0 {
            continue;
        }
        row.impulse = (stored.dot(axis_vec) / scale).clamp(row.min, row.max);
    }
}

/// Apply seeded warm-start impulses to the solver bodies before the substep's
/// bias solve pass.
pub(super) fn warm_start_rows(rows: &[JointRow], bodies: &mut [SolverBody]) {
    for row in rows {
        if row.impulse == 0.0 {
            continue;
        }
        let (a, b) = pair_mut(bodies, row.pair);
        row.axis.apply(a, b, row.impulse);
    }
}

/// Execute one Projected Gauss–Seidel solve pass over `rows`.
///
/// - `use_bias = true`: forward sweep across joint groups running `TGS_Soft` bias
///   recovery for `Rigid` and engaged `Limit` rows (solving 2-DOF and 3-DOF rigid
///   pin/rail/orientation blocks simultaneously via exact 2×2 / 3×3 inversion),
///   speculative velocity clamping for `slack > 0` `Limit` rows, velocity targets
///   for `Motor` rows, and exact implicit Euler for `Spring` rows.
/// - `use_bias = false`: reverse (Symmetric Gauss–Seidel) sweep across joint groups
///   performing bias-free velocity relaxation (`bias = 0, mass_scale = 1,
///   impulse_scale = 0`) for `Rigid` rows, engaged `Limit` rows, and speculative
///   `Limit` rows that engaged (`impulse != 0.0`). Skips `Motor` and `Spring` rows.
#[allow(dead_code)]
pub(super) fn solve_rows(
    rows: &mut [JointRow],
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
) {
    solve_rows_dir::<false>(rows, bodies, inv_h, use_bias, use_bias);
}

/// Solve every joint once. If `MEASURE`, return the largest change of a body's
/// velocity by one joint, squared, otherwise zero.
pub(super) fn solve_rows_dir<const MEASURE: bool>(
    rows: &mut [JointRow],
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
    forward: bool,
) -> f64 {
    let mut change = 0f64;
    if forward {
        for group in rows.chunk_by_mut(|x, y| x.joint_index == y.joint_index) {
            change = change.max(solve_group::<MEASURE>(group, bodies, inv_h, use_bias));
        }
    } else {
        for group in rows.chunk_by_mut(|x, y| x.joint_index == y.joint_index).rev() {
            change = change.max(solve_group::<MEASURE>(group, bodies, inv_h, use_bias));
        }
    }
    change
}

#[inline]
fn solve_group<const MEASURE: bool>(
    group: &mut [JointRow],
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
) -> f64 {
    if !MEASURE {
        solve_joint_group(group, bodies, inv_h, use_bias);
        return 0.;
    }
    let (i, j) = (group[0].pair.0 as usize, group[0].pair.1 as usize);
    let [av, aw, bv, bw] = [bodies[i].v, bodies[i].w, bodies[j].v, bodies[j].w];
    solve_joint_group(group, bodies, inv_h, use_bias);
    let (a, b) = (&bodies[i], &bodies[j]);
    size(a.v - av, a.w - aw).max(size(b.v - bv, b.w - bw))
}

/// How much a change of the velocity and spin of a body counts, squared.
#[inline]
pub(super) fn size(push: V, turn: V) -> f64 {
    push.length_squared().max(SETTLED_ARM * SETTLED_ARM * turn.length_squared())
}

#[inline]
fn same_rigid_block(a: &JointRow, b: &JointRow) -> bool {
    a.kind == RowKind::Rigid
        && b.kind == RowKind::Rigid
        && a.pair == b.pair
        && a.axis.is_angular() == b.axis.is_angular()
        && a.min.is_infinite()
        && a.max.is_infinite()
        && b.min.is_infinite()
        && b.max.is_infinite()
}

/// Cached inverse effective mass of a joint's leading linear pin block (`2×2`
/// planar or `3×3` 3D), enabling exact Schur-complement parallel-axis coupling
/// for subsequent angular rows (limits, motors, springs, alignment, orientation)
/// in a single Gauss–Seidel pass without multi-sweep hacks.
#[derive(Clone, Copy)]
struct PinCoupling {
    k_inv: glam::DMat3,
    dim: usize,
    ms_p: f64,
}

impl PinCoupling {
    #[inline]
    fn coupling_vec(&self, pin: &[JointRow], ang: &JointAxis) -> V {
        let c0 = pin[0].axis.ra.dot(ang.ia) + pin[0].axis.rb.dot(ang.ib);
        let c1 = pin[1].axis.ra.dot(ang.ia) + pin[1].axis.rb.dot(ang.ib);
        let c2 = if self.dim == 3 {
            pin[2].axis.ra.dot(ang.ia) + pin[2].axis.rb.dot(ang.ib)
        } else {
            0.0
        };
        dvec3(c0, c1, c2)
    }

    #[inline]
    fn pin_reaction(&self, c: V) -> V {
        let mut p = self.k_inv * c;
        if self.dim == 2 {
            p.z = 0.0;
        }
        p
    }

    #[inline]
    fn apply_pin_reaction(
        &self,
        pin: &mut [JointRow],
        a: &mut SolverBody,
        b: &mut SolverBody,
        react: V,
    ) {
        let vals = [react.x, react.y, react.z];
        for (row, &dj) in pin.iter_mut().take(self.dim).zip(&vals) {
            row.impulse += dj;
            row.axis.apply(a, b, dj);
        }
    }
}

/// Exact simultaneous 3×3 solve for a 3-DOF unbounded rigid block (e.g. Ball/Hinge/
/// Fixed/ConeTwist pin, Fixed/Slider 3-axis angular lock). Returns `Some(k_inv)`
/// on success, or `None` if the effective mass matrix is singular/degenerate.
#[inline]
fn solve_rigid_block_3(
    r0: &mut JointRow,
    r1: &mut JointRow,
    r2: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    use_bias: bool,
) -> Option<glam::DMat3> {
    let ma_mb = (if a.dynamic { a.mass_inv } else { 0.0 })
        + (if b.dynamic { b.mass_inv } else { 0.0 });
    let k00 = r0.axis.inv_mass;
    let k11 = r1.axis.inv_mass;
    let k22 = r2.axis.inv_mass;
    let k01 = ma_mb * r0.axis.n.dot(r1.axis.n)
        + r0.axis.ra.dot(r1.axis.ia)
        + r0.axis.rb.dot(r1.axis.ib);
    let k02 = ma_mb * r0.axis.n.dot(r2.axis.n)
        + r0.axis.ra.dot(r2.axis.ia)
        + r0.axis.rb.dot(r2.axis.ib);
    let k12 = ma_mb * r1.axis.n.dot(r2.axis.n)
        + r1.axis.ra.dot(r2.axis.ia)
        + r1.axis.rb.dot(r2.axis.ib);

    let k = glam::DMat3::from_cols(
        dvec3(k00, k01, k02),
        dvec3(k01, k11, k12),
        dvec3(k02, k12, k22),
    );
    let det = k.determinant();
    if det <= 1e-24 || det <= 1e-12 * (k00 * k11 * k22) {
        return None;
    }

    let k_inv = k.inverse();
    let v0 = r0.axis.speed(a, b);
    let v1 = r1.axis.speed(a, b);
    let v2 = r2.axis.speed(a, b);
    let rhs = if use_bias {
        dvec3(r0.bias - v0, r1.bias - v1, r2.bias - v2)
    } else {
        dvec3(-v0, -v1, -v2)
    };
    let solved = k_inv * rhs;
    let delta = if use_bias {
        let ms = r0.softness.mass_scale;
        let is = r0.softness.impulse_scale;
        dvec3(
            ms * solved.x - is * r0.impulse,
            ms * solved.y - is * r1.impulse,
            ms * solved.z - is * r2.impulse,
        )
    } else {
        solved
    };

    r0.impulse += delta.x;
    r1.impulse += delta.y;
    r2.impulse += delta.z;
    r0.axis.apply(a, b, delta.x);
    r1.axis.apply(a, b, delta.y);
    r2.axis.apply(a, b, delta.z);
    Some(k_inv)
}

/// Exact simultaneous 2×2 solve for a 2-DOF unbounded rigid block (e.g. Hinge
/// axis alignment, Slider perpendicular rail, planar 2D pin). Returns the padded
/// inverse matrix on success, or `None` if degenerate.
#[inline]
fn solve_rigid_block_2(
    r0: &mut JointRow,
    r1: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    use_bias: bool,
) -> Option<glam::DMat3> {
    let ma_mb = (if a.dynamic { a.mass_inv } else { 0.0 })
        + (if b.dynamic { b.mass_inv } else { 0.0 });
    let k00 = r0.axis.inv_mass;
    let k11 = r1.axis.inv_mass;
    let k01 = ma_mb * r0.axis.n.dot(r1.axis.n)
        + r0.axis.ra.dot(r1.axis.ia)
        + r0.axis.rb.dot(r1.axis.ib);
    let det = k00 * k11 - k01 * k01;
    if det <= 1e-24 || det <= 1e-12 * (k00 * k11) {
        return None;
    }
    let inv_det = 1.0 / det;
    let i00 = k11 * inv_det;
    let i01 = -k01 * inv_det;
    let i11 = k00 * inv_det;

    let v0 = r0.axis.speed(a, b);
    let v1 = r1.axis.speed(a, b);
    let (rhs0, rhs1) = if use_bias {
        (r0.bias - v0, r1.bias - v1)
    } else {
        (-v0, -v1)
    };
    let s0 = i00 * rhs0 + i01 * rhs1;
    let s1 = i01 * rhs0 + i11 * rhs1;
    let (d0, d1) = if use_bias {
        let ms = r0.softness.mass_scale;
        let is = r0.softness.impulse_scale;
        (ms * s0 - is * r0.impulse, ms * s1 - is * r1.impulse)
    } else {
        (s0, s1)
    };

    r0.impulse += d0;
    r1.impulse += d1;
    r0.axis.apply(a, b, d0);
    r1.axis.apply(a, b, d1);
    Some(glam::DMat3::from_cols(
        dvec3(i00, i01, 0.0),
        dvec3(i01, i11, 0.0),
        V::ZERO,
    ))
}

/// Coupled 3×3 angular block solve using Schur complement against `pin`
/// (exact 6×6 Weld/Fixed joint solve in one step).
#[inline]
fn solve_coupled_angular_block_3(
    pin: &mut [JointRow],
    coupling: PinCoupling,
    r0: &mut JointRow,
    r1: &mut JointRow,
    r2: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    use_bias: bool,
) -> bool {
    let c0 = coupling.coupling_vec(pin, &r0.axis);
    let c1 = coupling.coupling_vec(pin, &r1.axis);
    let c2 = coupling.coupling_vec(pin, &r2.axis);
    let p0 = coupling.pin_reaction(c0);
    let p1 = coupling.pin_reaction(c1);
    let p2 = coupling.pin_reaction(c2);
    let ms_p = coupling.ms_p;

    let k00 = r0.axis.inv_mass - ms_p * c0.dot(p0);
    let k11 = r1.axis.inv_mass - ms_p * c1.dot(p1);
    let k22 = r2.axis.inv_mass - ms_p * c2.dot(p2);
    let k01 = r0.axis.ra.dot(r1.axis.ia) + r0.axis.rb.dot(r1.axis.ib) - ms_p * c0.dot(p1);
    let k02 = r0.axis.ra.dot(r2.axis.ia) + r0.axis.rb.dot(r2.axis.ib) - ms_p * c0.dot(p2);
    let k12 = r1.axis.ra.dot(r2.axis.ia) + r1.axis.rb.dot(r2.axis.ib) - ms_p * c1.dot(p2);

    let k = glam::DMat3::from_cols(
        dvec3(k00, k01, k02),
        dvec3(k01, k11, k12),
        dvec3(k02, k12, k22),
    );
    let det = k.determinant();
    if k00 <= 1e-14 || k11 <= 1e-14 || k22 <= 1e-14 || det <= 1e-24 || det <= 1e-12 * (k00 * k11 * k22) {
        return false;
    }

    let v0 = r0.axis.speed(a, b);
    let v1 = r1.axis.speed(a, b);
    let v2 = r2.axis.speed(a, b);
    let rhs = if use_bias {
        dvec3(r0.bias - v0, r1.bias - v1, r2.bias - v2)
    } else {
        dvec3(-v0, -v1, -v2)
    };
    let solved = k.inverse() * rhs;
    let delta = if use_bias {
        let ms = r0.softness.mass_scale;
        let is = r0.softness.impulse_scale;
        dvec3(
            ms * solved.x - is * r0.impulse,
            ms * solved.y - is * r1.impulse,
            ms * solved.z - is * r2.impulse,
        )
    } else {
        solved
    };

    r0.impulse += delta.x;
    r1.impulse += delta.y;
    r2.impulse += delta.z;
    r0.axis.apply(a, b, delta.x);
    r1.axis.apply(a, b, delta.y);
    r2.axis.apply(a, b, delta.z);
    let react = -ms_p * (p0 * delta.x + p1 * delta.y + p2 * delta.z);
    coupling.apply_pin_reaction(pin, a, b, react);
    true
}

/// Coupled 2×2 angular block solve using Schur complement against `pin`
/// (exact Hinge axis alignment coupled to the pin).
#[inline]
fn solve_coupled_angular_block_2(
    pin: &mut [JointRow],
    coupling: PinCoupling,
    r0: &mut JointRow,
    r1: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    use_bias: bool,
) -> bool {
    let c0 = coupling.coupling_vec(pin, &r0.axis);
    let c1 = coupling.coupling_vec(pin, &r1.axis);
    let p0 = coupling.pin_reaction(c0);
    let p1 = coupling.pin_reaction(c1);
    let ms_p = coupling.ms_p;

    let k00 = r0.axis.inv_mass - ms_p * c0.dot(p0);
    let k11 = r1.axis.inv_mass - ms_p * c1.dot(p1);
    let k01 = r0.axis.ra.dot(r1.axis.ia) + r0.axis.rb.dot(r1.axis.ib) - ms_p * c0.dot(p1);
    let det = k00 * k11 - k01 * k01;
    if k00 <= 1e-14 || k11 <= 1e-14 || det <= 1e-24 || det <= 1e-12 * (k00 * k11) {
        return false;
    }

    let inv_det = 1.0 / det;
    let v0 = r0.axis.speed(a, b);
    let v1 = r1.axis.speed(a, b);
    let (rhs0, rhs1) = if use_bias {
        (r0.bias - v0, r1.bias - v1)
    } else {
        (-v0, -v1)
    };
    let s0 = (k11 * rhs0 - k01 * rhs1) * inv_det;
    let s1 = (-k01 * rhs0 + k00 * rhs1) * inv_det;
    let (d0, d1) = if use_bias {
        let ms = r0.softness.mass_scale;
        let is = r0.softness.impulse_scale;
        (ms * s0 - is * r0.impulse, ms * s1 - is * r1.impulse)
    } else {
        (s0, s1)
    };

    r0.impulse += d0;
    r1.impulse += d1;
    r0.axis.apply(a, b, d0);
    r1.axis.apply(a, b, d1);
    let react = -ms_p * (p0 * d0 + p1 * d1);
    coupling.apply_pin_reaction(pin, a, b, react);
    true
}

/// Solve a single angular row (`Limit`, `Motor`, `Spring`, or `Rigid`) using
/// the Schur-complement pinned inertia against `pin`, applying both the angular
/// impulse and the exact compensating pin reaction simultaneously.
#[inline]
fn solve_coupled_angular_row(
    pin: &mut [JointRow],
    coupling: PinCoupling,
    row: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    inv_h: f64,
    use_bias: bool,
) {
    if row.axis.eff_mass == 0.0 {
        return;
    }
    if matches!(row.kind, RowKind::Motor | RowKind::Spring) && !use_bias {
        return;
    }
    if row.kind == RowKind::Limit && row.slack > 0.0 && !use_bias && row.impulse == 0.0 {
        return;
    }

    let vn = row.axis.speed(a, b);
    if row.is_idle(vn, inv_h, use_bias) {
        return;
    }

    let c = coupling.coupling_vec(pin, &row.axis);
    let p = coupling.pin_reaction(c);
    let ms_p = coupling.ms_p;
    let s_eff = row.axis.inv_mass - ms_p * c.dot(p);
    let (eff_inv_mass, use_pin_react) = if s_eff > 1e-14 {
        (s_eff, true)
    } else {
        (row.axis.inv_mass, false)
    };
    let eff_mass = 1.0 / eff_inv_mass;

    let delta = match row.kind {
        RowKind::Rigid => {
            if use_bias {
                row.softness.mass_scale * eff_mass * (row.bias - vn)
                    - row.softness.impulse_scale * row.impulse
            } else {
                -eff_mass * vn
            }
        }
        RowKind::Limit => {
            if row.slack > 0.0 {
                let bias = if use_bias {
                    -row.limit_sign * row.slack * inv_h
                } else {
                    0.0
                };
                eff_mass * (bias - vn)
            } else if use_bias {
                row.softness.mass_scale * eff_mass * (row.bias - vn)
                    - row.softness.impulse_scale * row.impulse
            } else {
                -eff_mass * vn
            }
        }
        RowKind::Motor => eff_mass * (row.bias - vn),
        RowKind::Spring => (row.bias - vn - row.gamma * row.impulse) / (eff_inv_mass + row.gamma),
    };

    let next = (row.impulse + delta).clamp(row.min, row.max);
    let applied = next - row.impulse;
    row.impulse = next;
    row.axis.apply(a, b, applied);
    if use_pin_react && applied.abs() >= 1e-14 {
        coupling.apply_pin_reaction(pin, a, b, -ms_p * p * applied);
    }
}

#[inline]
fn solve_scalar_row_pair(
    row: &mut JointRow,
    a: &mut SolverBody,
    b: &mut SolverBody,
    inv_h: f64,
    use_bias: bool,
) {
    if row.axis.eff_mass == 0.0 {
        return;
    }
    match row.kind {
        RowKind::Rigid => {
            let vn = row.axis.speed(a, b);
            let delta = if use_bias {
                row.softness.mass_scale * row.axis.eff_mass * (row.bias - vn)
                    - row.softness.impulse_scale * row.impulse
            } else {
                -row.axis.eff_mass * vn
            };
            let next = (row.impulse + delta).clamp(row.min, row.max);
            let applied = next - row.impulse;
            row.impulse = next;
            row.axis.apply(a, b, applied);
        }
        RowKind::Limit => {
            if row.slack > 0.0 {
                if !use_bias && row.impulse == 0.0 {
                    return;
                }
                let vn = row.axis.speed(a, b);
                let bias = if use_bias {
                    -row.limit_sign * row.slack * inv_h
                } else {
                    0.0
                };
                let delta = row.axis.eff_mass * (bias - vn);
                let next = (row.impulse + delta).clamp(row.min, row.max);
                let applied = next - row.impulse;
                row.impulse = next;
                row.axis.apply(a, b, applied);
            } else {
                let vn = row.axis.speed(a, b);
                let delta = if use_bias {
                    row.softness.mass_scale * row.axis.eff_mass * (row.bias - vn)
                        - row.softness.impulse_scale * row.impulse
                } else {
                    -row.axis.eff_mass * vn
                };
                let next = (row.impulse + delta).clamp(row.min, row.max);
                let applied = next - row.impulse;
                row.impulse = next;
                row.axis.apply(a, b, applied);
            }
        }
        RowKind::Motor => {
            if !use_bias {
                return;
            }
            let vn = row.axis.speed(a, b);
            let delta = row.axis.eff_mass * (row.bias - vn);
            let next = (row.impulse + delta).clamp(row.min, row.max);
            let applied = next - row.impulse;
            row.impulse = next;
            row.axis.apply(a, b, applied);
        }
        RowKind::Spring => {
            if !use_bias {
                return;
            }
            let vn = row.axis.speed(a, b);
            let delta =
                (row.bias - vn - row.gamma * row.impulse) / (row.axis.inv_mass + row.gamma);
            let next = (row.impulse + delta).clamp(row.min, row.max);
            let applied = next - row.impulse;
            row.impulse = next;
            row.axis.apply(a, b, applied);
        }
    }
}

#[inline]
fn solve_scalar_row(row: &mut JointRow, bodies: &mut [SolverBody], inv_h: f64, use_bias: bool) {
    if row.axis.eff_mass == 0.0 {
        return;
    }
    let (a, b) = pair_mut(bodies, row.pair);
    solve_scalar_row_pair(row, a, b, inv_h, use_bias);
}

fn solve_joint_group(
    group: &mut [JointRow],
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
) {
    // Fast path for joints that lead with a 2-DOF or 3-DOF linear pin block
    // followed by angular rows (`Fixed`, `Hinge`, `ConeTwist`): solve the pin
    // block once and couple all trailing angular rows via its Schur complement.
    let leading_pin_dim = if group.len() > 3
        && !group[0].axis.is_angular()
        && same_rigid_block(&group[0], &group[1])
        && same_rigid_block(&group[0], &group[2])
    {
        3
    } else if group.len() > 2
        && !group[0].axis.is_angular()
        && same_rigid_block(&group[0], &group[1])
    {
        2
    } else {
        0
    };

    if leading_pin_dim > 0 {
        let pair = group[0].pair;
        let ms_p = if use_bias {
            group[0].softness.mass_scale
        } else {
            1.0
        };
        let (pin, rest) = group.split_at_mut(leading_pin_dim);
        let (a, b) = pair_mut(bodies, pair);
        let k_inv = if leading_pin_dim == 3 {
            let [p0, p1, p2] = pin else { unreachable!() };
            solve_rigid_block_3(p0, p1, p2, a, b, use_bias)
        } else {
            let [p0, p1] = pin else { unreachable!() };
            solve_rigid_block_2(p0, p1, a, b, use_bias)
        };
        if let Some(k_inv) = k_inv {
            let coupling = PinCoupling {
                k_inv,
                dim: leading_pin_dim,
                ms_p,
            };
            let mut i = 0;
            while i < rest.len() {
                if i + 3 <= rest.len()
                    && rest[i].axis.is_angular()
                    && same_rigid_block(&rest[i], &rest[i + 1])
                    && same_rigid_block(&rest[i], &rest[i + 2])
                {
                    let [r0, r1, r2] = &mut rest[i..i + 3] else {
                        unreachable!()
                    };
                    if solve_coupled_angular_block_3(pin, coupling, r0, r1, r2, a, b, use_bias) {
                        i += 3;
                        continue;
                    }
                } else if i + 2 <= rest.len()
                    && rest[i].axis.is_angular()
                    && same_rigid_block(&rest[i], &rest[i + 1])
                {
                    let [r0, r1] = &mut rest[i..i + 2] else {
                        unreachable!()
                    };
                    if solve_coupled_angular_block_2(pin, coupling, r0, r1, a, b, use_bias) {
                        i += 2;
                        continue;
                    }
                }
                if rest[i].axis.is_angular() {
                    solve_coupled_angular_row(pin, coupling, &mut rest[i], a, b, inv_h, use_bias);
                } else {
                    solve_scalar_row_pair(&mut rest[i], a, b, inv_h, use_bias);
                }
                i += 1;
            }
            return;
        }
    }

    let mut i = 0;
    while i < group.len() {
        if i + 3 <= group.len()
            && same_rigid_block(&group[i], &group[i + 1])
            && same_rigid_block(&group[i], &group[i + 2])
        {
            let pair = group[i].pair;
            let (a, b) = pair_mut(bodies, pair);
            let [r0, r1, r2] = &mut group[i..i + 3] else {
                unreachable!()
            };
            if solve_rigid_block_3(r0, r1, r2, a, b, use_bias).is_some() {
                i += 3;
                continue;
            }
        } else if i + 2 <= group.len() && same_rigid_block(&group[i], &group[i + 1]) {
            let pair = group[i].pair;
            let (a, b) = pair_mut(bodies, pair);
            let [r0, r1] = &mut group[i..i + 2] else {
                unreachable!()
            };
            if solve_rigid_block_2(r0, r1, a, b, use_bias).is_some() {
                i += 2;
                continue;
            }
        }
        solve_scalar_row(&mut group[i], bodies, inv_h, use_bias);
        i += 1;
    }
}

/// Extract solved rigid/limit `[push, twist]` world impulses and accumulate
/// spent motor impulse back into `state` at the end of a substep.
///
/// Safe to pass either this joint's sub-slice or the full island row slice;
/// rows with a different `joint_index` are ignored. Inactive (dormant or
/// immovable) joint states retain their previous `impulses` untouched.
pub(super) fn commit_substep_impulses(rows: &[JointRow], state: &mut JointState) {
    if !state.active {
        return;
    }
    let mut push = V::ZERO;
    let mut twist = V::ZERO;
    for row in rows {
        if row.joint_index != state.joint_index {
            continue;
        }
        match row.kind {
            RowKind::Rigid | RowKind::Limit => {
                if row.axis.is_angular() {
                    twist += row.axis.ra * row.impulse;
                } else {
                    push += row.axis.n * row.impulse;
                }
            }
            RowKind::Motor => {
                state.motor_used += row.impulse;
            }
            RowKind::Spring => {}
        }
    }
    state.impulses = [push, twist];
    state.peak_push = state.peak_push.max(push.length());
    state.peak_twist = state.peak_twist.max(twist.length());
}

/// Linear-time batch commit across an ordered slice of [`JointState`]s whose
/// rows were appended contiguously into `rows` by [`build_substep_rows`].
pub(super) fn commit_all_substep_impulses(rows: &[JointRow], states: &mut [JointState]) {
    let mut cursor = 0usize;
    for state in states.iter_mut() {
        if !state.active {
            continue;
        }
        let start = cursor;
        while cursor < rows.len() && rows[cursor].joint_index == state.joint_index {
            cursor += 1;
        }
        commit_substep_impulses(&rows[start..cursor], state);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        /// Passes that the worlds stepped by this thread take instead of their own.
        pub static PASSES: std::cell::Cell<Option<JointPasses>> = const { std::cell::Cell::new(None) };
    }
    use glam::DMat3 as Mat;
    use std::f64::consts::{FRAC_PI_2, PI};

    const DT: f64 = 1.0 / 60.0;
    const SUBSTEPS: usize = 4;
    const H: f64 = DT / SUBSTEPS as f64;
    const GRAVITY: V = dvec3(0.0, -9.81, 0.0);

    #[derive(Clone, Copy)]
    struct SimBody {
        solver: SolverBody,
        local_moments: V,
    }

    impl SimBody {
        fn dynamic(
            global: u32,
            pos: V,
            q: Q,
            mass: f64,
            local_moments: V,
            plane: Option<Plane>,
        ) -> Self {
            let mut body = Self {
                solver: SolverBody {
                    v: V::ZERO,
                    w: V::ZERO,
                    dp: V::ZERO,
                    p0: plane.map_or(pos, |p| p.project(pos)),
                    q: q.normalize(),
                    q0: q.normalize(),
                    mass_inv: 1.0 / mass,
                    inv_inertia: Mat::ZERO,
                    com: V::ZERO,
                    plane,
                    up: plane.map_or(V::Y, Plane::upright),
                    global,
                    dynamic: true,
                    sleeping: false,
                    woken: false,
                },
                local_moments,
            };
            body.refresh_inertia();
            body
        }

        fn static_body(global: u32, pos: V, q: Q, plane: Option<Plane>) -> Self {
            Self {
                solver: SolverBody {
                    v: V::ZERO,
                    w: V::ZERO,
                    dp: V::ZERO,
                    p0: plane.map_or(pos, |p| p.project(pos)),
                    q: q.normalize(),
                    q0: q.normalize(),
                    mass_inv: 0.0,
                    inv_inertia: Mat::ZERO,
                    com: V::ZERO,
                    plane,
                    up: plane.map_or(V::Y, Plane::upright),
                    global,
                    dynamic: false,
                    sleeping: false,
                    woken: false,
                },
                local_moments: V::ZERO,
            }
        }

        fn kinematic(
            global: u32,
            pos: V,
            q: Q,
            v: V,
            w: V,
            plane: Option<Plane>,
        ) -> Self {
            let mut s = Self::static_body(global, pos, q, plane);
            s.solver.v = plane.map_or(v, |p| p.project(v));
            s.solver.w = w;
            s
        }

        fn refresh_inertia(&mut self) {
            if !self.solver.dynamic || self.local_moments == V::ZERO {
                self.solver.inv_inertia = Mat::ZERO;
                return;
            }
            if let Some(plane) = self.solver.plane {
                let m = self.local_moments.to_array()[plane.depth()];
                self.solver.inv_inertia = Mat::from_diagonal(plane.normal() / m);
                return;
            }
            let r = Mat::from_quat(self.solver.q);
            self.solver.inv_inertia =
                r * Mat::from_diagonal(self.local_moments.recip()) * r.transpose();
        }
    }

    fn sphere_moments(mass: f64, r: f64) -> V {
        V::splat(0.4 * mass * r * r)
    }

    fn box_moments(mass: f64, hx: f64, hy: f64, hz: f64) -> V {
        dvec3(hy * hy + hz * hz, hx * hx + hz * hz, hx * hx + hy * hy) * (mass / 3.0)
    }

    fn capsule_moments(mass: f64, r: f64, h: f64) -> V {
        let caps = mass * (2.0 * r) / (3.0 * h + 2.0 * r);
        let cyl = mass - caps;
        let x = cyl * (r * r / 4.0 + h * h / 3.0)
            + caps * (0.4 * r * r + 0.75 * h * r + h * h);
        let y = (0.5 * cyl + 0.4 * caps) * r * r;
        dvec3(x, y, x)
    }

    fn make_joint(
        a: &str,
        b: &str,
        anchor_a: [f32; 3],
        anchor_b: [f32; 3],
        kind: JointKind,
    ) -> Joint {
        Joint {
            id: None,
            a: a.to_owned(),
            b: b.to_owned(),
            anchor_a,
            anchor_b,
            kind,
            contacts: false,
            ..Joint::default()
        }
    }

    /// Minimal standalone Box3D `TGS_Soft` substep harness (1 bias + 1 relax per substep).
    struct Harness {
        bodies: Vec<SolverBody>,
        moments: Vec<V>,
        joints: Vec<Joint>,
        states: Vec<JointState>,
        workspace: JointWorkspace,
        gravity: V,
        substeps: usize,
    }

    impl Harness {
        fn new(sim_bodies: Vec<SimBody>, joints: Vec<Joint>, pairs: Vec<LocalPair>, gravity: V) -> Self {
            let moments = sim_bodies.iter().map(|b| b.local_moments).collect();
            let bodies = sim_bodies.into_iter().map(|b| b.solver).collect();
            let states = pairs
                .into_iter()
                .enumerate()
                .map(|(i, pair)| JointState::new(pair, i as u32, [0.0; 6]))
                .collect();
            Self {
                bodies,
                moments,
                joints,
                states,
                workspace: JointWorkspace::new(),
                gravity,
                substeps: SUBSTEPS,
            }
        }

        fn step_tick(&mut self) {
            let h = DT / self.substeps as f64;
            let inv_h = 1.0 / h;
            for b in &mut self.bodies {
                b.p0 = b.com_pos();
                b.dp = V::ZERO;
                b.q0 = b.q;
            }
            for s in 0..self.substeps {
                // 1. Integrate gravity / external acceleration on awake dynamic bodies.
                for b in &mut self.bodies {
                    if b.dynamic && (!b.sleeping || b.woken) {
                        b.v += self.gravity * h;
                    }
                }
                // 2. Build fresh substep joint rows and warm-start.
                self.workspace.build_substep(
                    &self.joints,
                    &mut self.states,
                    &self.bodies,
                    h,
                    DT,
                    s == 0,
                );
                self.workspace.warm_start(&mut self.bodies);
                // 3. Bias solve (symmetric Gauss–Seidel sweeps matching `constraints.rs`).
                for _ in 0..16 {
                    self.workspace.solve_dir(&mut self.bodies, inv_h, true, true);
                    self.workspace.solve_dir(&mut self.bodies, inv_h, true, false);
                }
                // 4. Integrate positions & orientations (including moving kinematics).
                for (b, &local_m) in self.bodies.iter_mut().zip(&self.moments) {
                    if !b.dynamic {
                        if b.v != V::ZERO || b.w != V::ZERO {
                            b.dp += b.v * h;
                            if b.w != V::ZERO {
                                b.q = (Q::from_scaled_axis(b.w * h) * b.q).normalize();
                            }
                        }
                        continue;
                    }
                    if b.sleeping && !b.woken {
                        continue;
                    }
                    b.dp += b.v * h;
                    if b.w != V::ZERO {
                        if local_m != V::ZERO && b.plane.is_none() {
                            let (q_next, w_next) = motion::rotate(b.q, b.w, local_m, h);
                            b.q = q_next;
                            b.w = w_next;
                        } else {
                            b.q = (Q::from_scaled_axis(b.w * h) * b.q).normalize();
                        }
                    }
                    // Refresh world inverse inertia after orientation update.
                    if local_m != V::ZERO {
                        if let Some(plane) = b.plane {
                            let m = local_m.to_array()[plane.depth()];
                            b.inv_inertia = Mat::from_diagonal(plane.normal() / m);
                        } else {
                            let r = Mat::from_quat(b.q);
                            b.inv_inertia =
                                r * Mat::from_diagonal(local_m.recip()) * r.transpose();
                        }
                    }
                }
                // 5. Bias-free velocity relaxation (symmetric pass matching `constraints.rs`).
                for _ in 0..12 {
                    self.workspace.solve_dir(&mut self.bodies, inv_h, false, false);
                    self.workspace.solve_dir(&mut self.bodies, inv_h, false, true);
                }
                // 6. Commit solved substep impulses into JointState.
                self.workspace.commit_impulses(&mut self.states);
            }
        }

        fn anchor_gap(&self, joint_idx: usize) -> f64 {
            let j = &self.joints[joint_idx];
            let (ia, ib) = self.states[joint_idx].pair;
            let a = &self.bodies[ia as usize];
            let b = &self.bodies[ib as usize];
            let wa = a.origin() + a.q * vec(j.anchor_a);
            let wb = b.origin() + b.q * vec(j.anchor_b);
            wa.distance(wb)
        }
    }

    #[test]
    fn hanging_mass_reaches_exact_tgs_soft_equilibrium_with_zero_delta() {
        let mass = 10.0;
        let g = 9.81;
        let hertz = Softness::rigid_joint_hertz(H);
        let omega = std::f64::consts::TAU * hertz;
        let eq_sag = g / (omega * omega);
        let eq_impulse = mass * g * H;

        // Part 1: verify exact analytical steady state produces delta == 0 on a substep.
        let bob = SimBody::dynamic(
            0,
            dvec3(0.0, -eq_sag, 0.0),
            Q::IDENTITY,
            mass,
            sphere_moments(mass, 0.2),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint("bob", "pin", [0.0; 3], [0.0; 3], JointKind::Ball);
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.states[0].impulses = [dvec3(0.0, eq_impulse, 0.0), V::ZERO];

        // Manual single substep check.
        h.bodies[0].v += GRAVITY * H;
        h.workspace
            .build_substep(&h.joints, &mut h.states, &h.bodies, H, DT, true);
        h.workspace.warm_start(&mut h.bodies);
        assert!(h.bodies[0].v.length() < 1e-12, "warm start cancels gravity kick");
        let before_imp: Vec<f64> = h.workspace.rows.iter().map(|r| r.impulse).collect();
        h.workspace.solve(&mut h.bodies, 1.0 / H, true);
        for (row, &prev) in h.workspace.rows.iter().zip(&before_imp) {
            assert!(
                (row.impulse - prev).abs() < 1e-12,
                "expected exact zero delta at steady state, got {}",
                row.impulse - prev
            );
        }
        assert!(h.bodies[0].v.length() < 1e-12);
        h.workspace.solve(&mut h.bodies, 1.0 / H, false);
        assert!(h.bodies[0].v.length() < 1e-12);

        // Part 2: drop from y = 0 with zero stored impulse and converge to -g / omega^2.
        let bob = SimBody::dynamic(0, V::ZERO, Q::IDENTITY, mass, sphere_moments(mass, 0.2), None);
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint("bob", "pin", [0.0; 3], [0.0; 3], JointKind::Ball);
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        for _ in 0..120 {
            h.step_tick();
        }
        let y = h.bodies[0].com_pos().y;
        assert!(
            (y + eq_sag).abs() < 1e-6,
            "expected equilibrium y = -{eq_sag:.8}, got {y:.8}"
        );
        assert!(h.bodies[0].v.length() < 1e-5, "residual velocity {:?}", h.bodies[0].v);
        assert!(
            (h.states[0].impulses[0].y - eq_impulse).abs() < 1e-5,
            "stored impulse {} != {eq_impulse}",
            h.states[0].impulses[0].y
        );
    }

    #[test]
    fn heavy_32_link_pendulum_chain_stays_tightly_closed() {
        const LINKS: usize = 32;
        const HALF_SPAN: f64 = 0.15;
        const ANCHOR_Y: f64 = 16.0;

        let horiz = Q::from_rotation_z(FRAC_PI_2);
        let mut bodies = Vec::with_capacity(LINKS + 1);
        bodies.push(SimBody::static_body(0, dvec3(0.0, ANCHOR_Y, 0.0), Q::IDENTITY, None));
        let mut joints = Vec::with_capacity(LINKS);
        let mut pairs = Vec::with_capacity(LINKS);

        for i in 0..LINKS {
            let mass = if i + 1 == LINKS { 10.0 } else { 1.0 };
            let x = HALF_SPAN + i as f64 * (2.0 * HALF_SPAN);
            bodies.push(SimBody::dynamic(
                (i + 1) as u32,
                dvec3(x, ANCHOR_Y, 0.0),
                horiz,
                mass,
                capsule_moments(mass, 0.05, 0.1),
                None,
            ));
            let anchor_b = if i == 0 {
                [0.0; 3]
            } else {
                [0.0, -(HALF_SPAN as f32), 0.0]
            };
            joints.push(make_joint(
                &format!("link_{i:02}"),
                &format!("parent_{i:02}"),
                [0.0, HALF_SPAN as f32, 0.0],
                anchor_b,
                JointKind::Ball,
            ));
            pairs.push(((i + 1) as u32, i as u32));
        }

        let mut h = Harness::new(bodies, joints, pairs, GRAVITY);
        for i in 0..LINKS {
            assert!(h.anchor_gap(i) < 1e-6);
        }

        let mut max_gap = 0.0_f64;
        let mut peak_tick = 0usize;
        let mut worst_joint = 0usize;
        for tick in 1..=240 {
            h.step_tick();
            for i in 0..LINKS {
                let g = h.anchor_gap(i);
                assert!(g.is_finite(), "non-finite gap at tick {tick}, joint {i}");
                if g > max_gap {
                    max_gap = g;
                    peak_tick = tick;
                    worst_joint = i;
                }
            }
        }
        println!(
            "32-link heavy chain (4 substeps, 1 bias + 1 relax): max_gap = {max_gap:.5} m (tick {peak_tick}, joint {worst_joint})"
        );
        assert!(
            max_gap < 0.03,
            "32-link heavy chain max gap {max_gap:.5} m exceeded 0.03 m (tick {peak_tick}, joint {worst_joint})"
        );
    }

    #[test]
    fn ball_distance_rope_and_fixed_joints_behave_faithfully() {
        // 1. Offset Ball pendulum.
        let bar = SimBody::dynamic(
            0,
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            1.0,
            box_moments(1.0, 0.1, 0.5, 0.1),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint("bar", "pin", [0.0, 0.5, 0.0], [0.0; 3], JointKind::Ball);
        let mut h = Harness::new(vec![bar, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.bodies[0].v.x = 0.5;
        h.bodies[0].w.z = 0.5 / h.moments[0].z * 0.5;
        for _ in 0..180 {
            h.step_tick();
            assert!(h.anchor_gap(0) < 0.001, "ball gap {}", h.anchor_gap(0));
        }

        // 2. Rigid Distance rod (length 1.0 m).
        let bob = SimBody::dynamic(
            0,
            dvec3(0.0, -1.0, 0.0),
            Q::IDENTITY,
            1.0,
            sphere_moments(1.0, 0.2),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Distance {
                distance: 1.0,
                spring: None,
            },
        );
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.bodies[0].v.x = 2.0;
        for _ in 0..180 {
            h.step_tick();
            let d = h.bodies[0].com_pos().length();
            assert!((d - 1.0).abs() < 0.002, "distance rod length {d}");
        }

        // 3. Zero-length Distance falls back to 3-DOF pin.
        let bob = SimBody::dynamic(
            0,
            dvec3(0.0, 0.0, 0.0),
            Q::IDENTITY,
            1.0,
            sphere_moments(1.0, 0.2),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Distance {
                distance: 0.0,
                spring: None,
            },
        );
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.step_tick();
        assert_eq!(h.workspace.rows.len(), 3);
        for _ in 0..60 {
            h.step_tick();
            assert!(h.anchor_gap(0) < 0.0005);
        }

        // 4. Rope: starts slack at 0.5 m, drops under gravity, caught speculatively at 1.0 m.
        let bob = SimBody::dynamic(
            0,
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            1.0,
            sphere_moments(1.0, 0.2),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Rope { length: 1.0 },
        );
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.bodies[0].v = dvec3(1.0, -4.0, 0.0);
        let mut max_d = 0.0_f64;
        for _ in 0..180 {
            h.step_tick();
            max_d = max_d.max(h.bodies[0].com_pos().length());
        }
        assert!(max_d <= 1.002, "rope overstretched to {max_d}");
        assert!(h.bodies[0].com_pos().length() > 0.99);

        // 5. Fixed joint recovers large initial offset & rotation smoothly via clamped bias.
        let target_rot = Q::from_rotation_y(1.0);
        let bob = SimBody::dynamic(
            0,
            dvec3(0.0, -1.0, 0.0),
            Q::IDENTITY,
            1.0,
            sphere_moments(1.0, 0.2),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Fixed {
                rotation: target_rot.to_array().map(|x| x as f32),
            },
        );
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], V::ZERO);
        for _ in 0..60 {
            h.step_tick();
        }
        assert!(h.anchor_gap(0) < 1e-4, "fixed gap {}", h.anchor_gap(0));
        let rot_err = rotation_delta(h.bodies[0].q * target_rot, Q::IDENTITY).length();
        assert!(rot_err < 1e-4, "fixed rot_err {rot_err}");
    }

    #[test]
    fn hinge_limits_motor_budget_and_spring() {
        // 1. Exact motor torque budget over 1 tick (matches tests.rs motor_torque_budget).
        let bob = SimBody::dynamic(
            0,
            V::ZERO,
            Q::IDENTITY,
            1.0,
            sphere_moments(1.0, 0.2), // I = 0.016
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 12.0,
                max_torque: 0.16,
                limits: None,
                spring: None,
            },
        );
        let mut h = Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY);
        h.step_tick();
        let expected_w = 0.16 / 0.016 / 60.0;
        assert!(
            (h.bodies[0].w.y - expected_w).abs() < 1e-5,
            "motor w.y {} != {expected_w}",
            h.bodies[0].w.y
        );
        assert!((h.states[0].motor_used - f64::from(0.16_f32) * DT).abs() < 1e-12);

        // 2. Spun bar stops cleanly on upper hinge limit without overshoot.
        let bar = SimBody::dynamic(
            0,
            dvec3(0.5, 0.0, 0.0),
            Q::IDENTITY,
            1.0,
            box_moments(1.0, 0.5, 0.05, 0.05),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bar",
            "pin",
            [-0.5, 0.0, 0.0],
            [0.0; 3],
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 0.0,
                max_torque: 0.0,
                limits: Some([-0.5, 1.0]),
                spring: None,
            },
        );
        let mut h = Harness::new(vec![bar, pin], vec![joint], vec![(0, 1)], V::ZERO);
        h.bodies[0].w.y = 4.0;
        let mut max_angle = f64::MIN;
        for _ in 0..180 {
            h.step_tick();
            let a = Frames::new(h.bodies[0].q, h.bodies[1].q, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0])
                .hinge();
            max_angle = max_angle.max(a);
            assert!(h.anchor_gap(0) < 0.001, "hinge pin gap {}", h.anchor_gap(0));
        }
        assert!(max_angle < 1.002, "hinge overshot to {max_angle}");
        let final_a = Frames::new(h.bodies[0].q, h.bodies[1].q, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0])
            .hinge();
        assert!((final_a - 1.0).abs() < 0.002, "final angle {final_a}");
        assert!(h.bodies[0].w.y.abs() < 0.002, "residual spin {}", h.bodies[0].w.y);

        // 3. Torsion spring turns offset bar to rest angle 0.8 rad; capped torque obeys parallel-axis inertia.
        let make_spring_hinge = |max_force: f32| {
            let bar = SimBody::dynamic(
                0,
                dvec3(0.5, 0.0, 0.0),
                Q::IDENTITY,
                1.0,
                box_moments(1.0, 0.5, 0.05, 0.05),
                None,
            );
            let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
            let joint = make_joint(
                "bar",
                "pin",
                [-0.5, 0.0, 0.0],
                [0.0; 3],
                JointKind::Hinge {
                    axis_a: [0.0, 1.0, 0.0],
                    axis_b: [0.0, 1.0, 0.0],
                    motor_speed: 0.0,
                    max_torque: 0.0,
                    limits: None,
                    spring: Some(Spring {
                        stiffness: 20.0,
                        damping: 2.0,
                        rest: 0.8,
                        max_force,
                    }),
                },
            );
            Harness::new(vec![bar, pin], vec![joint], vec![(0, 1)], V::ZERO)
        };
        let mut free_spring = make_spring_hinge(0.0);
        for _ in 0..360 {
            free_spring.step_tick();
        }
        let angle = Frames::new(
            free_spring.bodies[0].q,
            free_spring.bodies[1].q,
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .hinge();
        assert!((angle - 0.8).abs() < 0.002, "spring angle {angle}");

        let mut capped = make_spring_hinge(0.5);
        for _ in 0..30 {
            capped.step_tick();
        }
        let i_pin = box_moments(1.0, 0.5, 0.05, 0.05).y + 0.25;
        let expected_w = 0.5 * (30.0 * DT) / i_pin;
        assert!(
            (capped.bodies[0].w.y - expected_w).abs() < 0.003,
            "capped spring w.y {} != {expected_w}",
            capped.bodies[0].w.y
        );

        // 4. Locked equal hinge limit (low == high) holds angle rigidly.
        let bar = SimBody::dynamic(
            0,
            dvec3(0.5, 0.0, 0.0),
            Q::IDENTITY,
            1.0,
            box_moments(1.0, 0.5, 0.05, 0.05),
            None,
        );
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "bar",
            "pin",
            [-0.5, 0.0, 0.0],
            [0.0; 3],
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 0.0,
                max_torque: 0.0,
                limits: Some([0.0, 0.0]),
                spring: None,
            },
        );
        let mut locked = Harness::new(vec![bar, pin], vec![joint], vec![(0, 1)], GRAVITY);
        for _ in 0..60 {
            locked.step_tick();
            let a = Frames::new(
                locked.bodies[0].q,
                locked.bodies[1].q,
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            )
            .hinge();
            assert!(a.abs() < 0.002, "equal-limit hinge drifted to {a}");
        }
    }

    #[test]
    fn slider_rail_limits_motor_spring_and_turning_rail() {
        let make_slider = |limits, motor_speed, max_force, spring| {
            let car = SimBody::dynamic(
                0,
                V::ZERO,
                Q::IDENTITY,
                10.0,
                box_moments(10.0, 0.3, 0.1, 0.3),
                None,
            );
            let rail = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
            let joint = make_joint(
                "car",
                "rail",
                [0.0; 3],
                [0.0; 3],
                JointKind::Slider {
                    axis_b: [0.0, 1.0, 0.0],
                    rotation: IDENTITY,
                    limits,
                    motor_speed,
                    max_force,
                    spring,
                },
            );
            Harness::new(vec![car, rail], vec![joint], vec![(0, 1)], GRAVITY)
        };

        // 1. Falls to lower stop -1.5 while kicked sideways and twisted.
        let mut h = make_slider(Some([-1.5, 0.5]), 0.0, 0.0, None);
        h.bodies[0].v = dvec3(3.0, 0.0, 1.2);
        h.bodies[0].w = dvec3(2.0, 1.5, -2.5);
        for _ in 0..240 {
            h.step_tick();
            let p = h.bodies[0].com_pos();
            assert!(p.x.abs() < 0.002 && p.z.abs() < 0.002, "left rail: {p:?}");
            assert!(
                rotation_delta(Q::IDENTITY, h.bodies[0].q).length() < 0.002,
                "slider rotated"
            );
            assert!(p.y > -1.502, "overshot lower stop to {}", p.y);
        }
        assert!(
            (h.bodies[0].com_pos().y + 1.5).abs() < 0.0005,
            "resting y {}",
            h.bodies[0].com_pos().y
        );

        // 2. Strong motor lifts at 0.75 m/s then holds upper stop 0.5 m with zero creep.
        let mut h = make_slider(Some([-1.5, 0.5]), 0.75, 150.0, None);
        for _ in 0..30 {
            h.step_tick();
        }
        assert!((h.bodies[0].v.y - 0.75).abs() < 0.002, "motor v.y {}", h.bodies[0].v.y);
        for _ in 0..90 {
            h.step_tick();
        }
        assert!(
            (h.bodies[0].com_pos().y - 0.5).abs() < 0.0005,
            "upper stop y {}",
            h.bodies[0].com_pos().y
        );

        // 3. Weak motor (50 N < 98.1 N weight) falls at exact -(9.81 - 5.0) * t.
        let mut h = make_slider(Some([-1.5, 0.5]), 0.75, 50.0, None);
        for _ in 0..20 {
            h.step_tick();
        }
        let expected_v = -(9.81 - 5.0) * (20.0 * DT);
        assert!(
            (h.bodies[0].v.y - expected_v).abs() < 0.002,
            "weak motor v.y {} != {expected_v}",
            h.bodies[0].v.y
        );

        // 4. Slider suspension spring settles at exact rest - m g / k.
        let mut h = make_slider(
            None,
            0.0,
            0.0,
            Some(Spring {
                stiffness: 2000.0,
                damping: 150.0,
                rest: 0.2,
                max_force: 0.0,
            }),
        );
        for _ in 0..360 {
            h.step_tick();
        }
        let expected_y = 0.2 - 10.0 * 9.81 / 2000.0;
        assert!(
            (h.bodies[0].com_pos().y - expected_y).abs() < 0.0005,
            "slider spring y {} != {expected_y}",
            h.bodies[0].com_pos().y
        );

        // 5. Turning kinematic rail verifies `v + delta` lever Jacobian stays locked on rail.
        let car = SimBody::dynamic(
            0,
            dvec3(0.0, 0.8, 0.0),
            Q::IDENTITY,
            2.0,
            box_moments(2.0, 0.2, 0.2, 0.2),
            None,
        );
        let rail = SimBody::kinematic(1, V::ZERO, Q::IDENTITY, V::ZERO, dvec3(0.0, 0.0, 1.5), None);
        let joint = make_joint(
            "car",
            "rail",
            [0.0; 3],
            [0.0; 3],
            JointKind::Slider {
                axis_b: [0.0, 1.0, 0.0],
                rotation: IDENTITY,
                limits: Some([0.2, 1.2]),
                motor_speed: 0.0,
                max_force: 0.0,
                spring: None,
            },
        );
        let mut h = Harness::new(vec![car, rail], vec![joint], vec![(0, 1)], V::ZERO);
        for _ in 0..90 {
            h.step_tick();
            let axis = (h.bodies[1].q * V::Y).normalize();
            let delta = h.bodies[0].com_pos() - h.bodies[1].com_pos();
            let off_rail = (delta - axis * delta.dot(axis)).length();
            assert!(off_rail < 0.002, "turning rail off-axis error {off_rail}");
        }
    }

    #[test]
    fn cone_twist_swing_twist_limits_and_spring() {
        // 1. Swing stop (0.6 rad) and twist limits ([-0.4, 0.9]) under lateral kick + spin.
        let limb = SimBody::dynamic(
            0,
            dvec3(0.0, -0.4, 0.0),
            Q::IDENTITY,
            1.0,
            capsule_moments(1.0, 0.08, 0.32),
            None,
        );
        let socket = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "limb",
            "socket",
            [0.0, 0.4, 0.0],
            [0.0; 3],
            JointKind::ConeTwist {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                swing: 0.6,
                twist: Some([-0.4, 0.9]),
                spring: None,
                target: None,
            },
        );
        let mut h = Harness::new(vec![limb, socket], vec![joint], vec![(0, 1)], GRAVITY);
        h.bodies[0].v = dvec3(2.5, 0.0, 1.5);
        h.bodies[0].w = dvec3(0.0, 12.0, 0.0);
        let (mut widest, mut low, mut high) = (0.0_f64, f64::MAX, f64::MIN);
        for _ in 0..240 {
            h.step_tick();
            let c = Frames::new(h.bodies[0].q, h.bodies[1].q, [0.0, 1.0, 0.0], [0.0, 1.0, 0.0])
                .cone();
            widest = widest.max(c.swing);
            low = low.min(c.twist);
            high = high.max(c.twist);
            assert!(h.anchor_gap(0) < 0.001, "cone pin gap {}", h.anchor_gap(0));
        }
        assert!(widest < 0.605, "swing exceeded cone: {widest}");
        assert!(widest > 0.58, "swing never engaged cone: {widest}");
        assert!(low > -0.405 && high < 0.905, "twist left range: {low}..{high}");
        assert!(high > 0.88, "twist never reached upper stop: {high}");

        // 2. 3-axis angular spring drives limb to target pose.
        let target = (Q::from_rotation_x(0.5) * Q::from_rotation_y(-0.3)).normalize();
        let limb = SimBody::dynamic(
            0,
            dvec3(0.0, -0.4, 0.0),
            Q::IDENTITY,
            1.0,
            capsule_moments(1.0, 0.08, 0.32),
            None,
        );
        let socket = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "limb",
            "socket",
            [0.0, 0.4, 0.0],
            [0.0; 3],
            JointKind::ConeTwist {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                swing: 1.2,
                twist: Some([-1.0, 1.0]),
                spring: Some(Spring {
                    stiffness: 60.0,
                    damping: 6.0,
                    ..Default::default()
                }),
                target: Some(target.to_array().map(|x| x as f32)),
            },
        );
        let mut h = Harness::new(vec![limb, socket], vec![joint], vec![(0, 1)], V::ZERO);
        for _ in 0..360 {
            h.step_tick();
        }
        let err = rotation_delta(h.bodies[0].q * target, Q::IDENTITY).length();
        assert!(err < 0.002, "cone spring error {err} rad");
        assert!(h.anchor_gap(0) < 0.001);
    }

    #[test]
    fn implicit_spring_exact_deflection_and_extreme_stiffness() {
        let make_hang = |stiffness: f32, damping: f32| {
            let bob = SimBody::dynamic(
                0,
                dvec3(0.0, -1.0, 0.0),
                Q::IDENTITY,
                2.0,
                sphere_moments(2.0, 0.1),
                None,
            );
            let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
            let joint = make_joint(
                "bob",
                "pin",
                [0.0; 3],
                [0.0; 3],
                JointKind::Distance {
                    distance: 1.0,
                    spring: Some(Spring {
                        stiffness,
                        damping,
                        ..Default::default()
                    }),
                },
            );
            Harness::new(vec![bob, pin], vec![joint], vec![(0, 1)], GRAVITY)
        };

        // 2 kg on 400 N/m spring settles at exact -1 - m g / k (relax pass skips spring!).
        let mut h = make_hang(400.0, 30.0);
        for _ in 0..480 {
            h.step_tick();
        }
        let expected_y = -1.0 - 2.0 * 9.81 / 400.0;
        assert!(
            (h.bodies[0].com_pos().y - expected_y).abs() < 0.0002,
            "spring deflection y {} != {expected_y}",
            h.bodies[0].com_pos().y
        );

        // Extreme stiffness (k = 1e6 and k = 5e7) with zero damping stays bounded and contracts.
        for k in [1.0e6_f32, 5.0e7_f32] {
            let mut stiff = make_hang(k, 0.0);
            stiff.bodies[0].v.y = -3.0;
            for _ in 0..300 {
                stiff.step_tick();
                let y = stiff.bodies[0].com_pos().y;
                let vy = stiff.bodies[0].v.y;
                assert!(y.is_finite() && vy.is_finite());
                assert!((y + 1.0).abs() < 0.03, "k={k}: stretched to {y}");
                assert!(vy.abs() < 3.1, "k={k}: speed blew up to {vy}");
            }
        }
    }

    #[test]
    fn sleeping_dormancy_respects_joint_rest_and_wakes_on_violation_or_motor() {
        let mut bob = SimBody::dynamic(
            0,
            dvec3(0.0, -0.0002, 0.0), // within JOINT_REST = 0.0005
            Q::IDENTITY,
            2.0,
            sphere_moments(2.0, 0.1),
            None,
        );
        bob.solver.sleeping = true;
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint("bob", "pin", [0.0; 3], [0.0; 3], JointKind::Ball);
        let stored = [dvec3(0.0, 0.08, 0.0), dvec3(0.01, -0.02, 0.03)];
        let mut state = JointState::from_impulses((0, 1), 0, stored);
        let mut ws = JointWorkspace::new();
        let mut bodies = vec![bob.solver, pin.solver];

        // Quiet sleeping pair within JOINT_REST stays dormant and preserves impulses.
        build_substep_rows(&joint, &mut state, &bodies[0], &bodies[1], H, DT, true, &mut ws.rows);
        assert!(!state.active, "quiet sleeping pair should stay dormant");
        assert!(ws.rows.is_empty());
        assert!(!bodies[0].woken);
        commit_substep_impulses(&ws.rows, &mut state);
        assert_eq!(state.impulses, stored, "dormant pair must preserve remembered impulses");

        // Spring at static deflection does not wake a sleeping pair.
        let spring_joint = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Distance {
                distance: 1.0,
                spring: Some(Spring {
                    stiffness: 400.0,
                    damping: 30.0,
                    ..Default::default()
                }),
            },
        );
        build_substep_rows(
            &spring_joint,
            &mut state,
            &bodies[0],
            &bodies[1],
            H,
            DT,
            true,
            &mut ws.rows,
        );
        assert!(!state.active, "resting spring must not wake sleeper");
        assert!(ws.rows.is_empty());

        // Zero-speed brake motor does not wake sleeper, non-zero motor DOES wake sleeper.
        let brake_hinge = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 0.0,
                max_torque: 5.0,
                limits: None,
                spring: None,
            },
        );
        build_substep_rows(
            &brake_hinge,
            &mut state,
            &bodies[0],
            &bodies[1],
            H,
            DT,
            true,
            &mut ws.rows,
        );
        assert!(!state.active, "zero-speed motor must not wake sleeper");

        let driven_hinge = make_joint(
            "bob",
            "pin",
            [0.0; 3],
            [0.0; 3],
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 2.0,
                max_torque: 5.0,
                limits: None,
                spring: None,
            },
        );
        build_substep_rows(
            &driven_hinge,
            &mut state,
            &bodies[0],
            &bodies[1],
            H,
            DT,
            true,
            &mut ws.rows,
        );
        assert!(state.active, "non-zero motor must wake sleeper");
        assert!(!ws.rows.is_empty());

        // Teleporting static/kinematic partner beyond JOINT_REST wakes sleeper.
        ws.clear();
        bodies[1].p0.x = 0.2;
        build_substep_rows(&joint, &mut state, &bodies[0], &bodies[1], H, DT, true, &mut ws.rows);
        assert!(state.active, "displaced partner beyond JOINT_REST must wake sleeper");
        warm_start_rows(&ws.rows, &mut bodies);
        solve_rows(&mut ws.rows, &mut bodies, 1.0 / H, true);
        assert!(bodies[0].woken);
        assert!(bodies[0].v.x > 0.0);
    }

    #[test]
    fn locked_immovable_pair_preserves_impulses_without_panicking() {
        // Locked actor (`dynamic = false`) paired with moving kinematic (`dynamic = false`,
        // `v != 0`, `w != 0`) across all 7 joint kinds.
        let locked_a = SimBody::static_body(0, dvec3(0.3, -0.5, 0.1), Q::IDENTITY, None);
        let moving_b = SimBody::kinematic(
            1,
            V::ZERO,
            Q::IDENTITY,
            dvec3(0.0, 0.2, 0.0),
            dvec3(0.0, 0.5, 0.0),
            None,
        );
        let kinds = [
            JointKind::Ball,
            JointKind::Distance {
                distance: 1.0,
                spring: None,
            },
            JointKind::Rope { length: 0.5 },
            JointKind::Fixed { rotation: IDENTITY },
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 2.0,
                max_torque: 10.0,
                limits: Some([-0.5, 0.5]),
                spring: None,
            },
            JointKind::Slider {
                axis_b: [0.0, 1.0, 0.0],
                rotation: IDENTITY,
                limits: Some([-0.3, 0.3]),
                motor_speed: 1.0,
                max_force: 10.0,
                spring: None,
            },
            JointKind::ConeTwist {
                axis_a: [1.0, 0.0, 0.0],
                axis_b: [1.0, 0.0, 0.0],
                swing: 0.4,
                twist: Some([-0.2, 0.2]),
                spring: None,
                target: None,
            },
        ];

        let saved = [dvec3(1.25, 3.5, -0.75), dvec3(-0.4, 0.8, 0.2)];
        let mut ws = JointWorkspace::new();
        for (idx, kind) in kinds.into_iter().enumerate() {
            let joint = make_joint("a", "b", [0.1, 0.0, 0.0], [0.0; 3], kind);
            let mut bodies = vec![locked_a.solver, moving_b.solver];
            let mut state = JointState::from_impulses((0, 1), idx as u32, saved);
            ws.clear();
            build_substep_rows(&joint, &mut state, &bodies[0], &bodies[1], H, DT, true, &mut ws.rows);
            assert!(!state.active, "immovable pair must remain inactive");
            assert!(ws.rows.is_empty());
            warm_start_rows(&ws.rows, &mut bodies);
            solve_rows(&mut ws.rows, &mut bodies, 1.0 / H, true);
            solve_rows(&mut ws.rows, &mut bodies, 1.0 / H, false);
            commit_substep_impulses(&ws.rows, &mut state);
            assert_eq!(state.impulses, saved, "immovable pair must keep saved load");
            assert_eq!(bodies[0].v, V::ZERO);
            assert_eq!(bodies[0].w, V::ZERO);
            assert!(!bodies[0].woken && !bodies[1].woken);
        }
    }

    #[test]
    fn planar_mode_xy_and_xz_keeps_motion_strictly_in_plane() {
        for plane in [Plane::Xy, Plane::Xz] {
            let n = plane.normal();
            let grav = plane.project(dvec3(0.0, -9.81, -4.0));
            let axis_n = [n.x as f32, n.y as f32, n.z as f32];
            let (in_plane_offset, rail_axis) = match plane {
                Plane::Xy => (dvec3(0.5, 0.0, 0.0), [0.0, 1.0, 0.0]),
                Plane::Xz => (dvec3(0.5, 0.0, 0.0), [0.0, 0.0, 1.0]),
            };
            let kinds = [
                JointKind::Ball,
                JointKind::Distance {
                    distance: 0.5,
                    spring: None,
                },
                JointKind::Rope { length: 0.6 },
                JointKind::Fixed { rotation: IDENTITY },
                JointKind::Hinge {
                    axis_a: axis_n,
                    axis_b: axis_n,
                    motor_speed: 2.0,
                    max_torque: 5.0,
                    limits: Some([-0.8, 0.8]),
                    spring: Some(Spring {
                        stiffness: 10.0,
                        damping: 1.0,
                        rest: 0.2,
                        max_force: 0.0,
                    }),
                },
                JointKind::Slider {
                    axis_b: rail_axis,
                    rotation: IDENTITY,
                    limits: Some([-0.5, 0.5]),
                    motor_speed: 0.5,
                    max_force: 20.0,
                    spring: None,
                },
            ];

            for kind in kinds {
                let a = SimBody::dynamic(
                    0,
                    in_plane_offset,
                    Q::IDENTITY,
                    2.0,
                    box_moments(2.0, 0.3, 0.3, 0.3),
                    Some(plane),
                );
                let b = SimBody::static_body(1, V::ZERO, Q::IDENTITY, Some(plane));
                let joint = make_joint("a", "b", [-0.5, 0.0, 0.0], [0.0; 3], kind);
                let mut h = Harness::new(vec![a, b], vec![joint], vec![(0, 1)], grav);
                h.bodies[0].v = plane.project(dvec3(1.5, -1.0, 1.2));
                h.bodies[0].w = n * 2.0;
                for _ in 0..90 {
                    h.step_tick();
                    let pos = h.bodies[0].com_pos();
                    let v = h.bodies[0].v;
                    let w = h.bodies[0].w;
                    assert!(
                        pos.dot(n).abs() < 1e-12,
                        "{plane:?}: out-of-plane pos {}",
                        pos.dot(n)
                    );
                    assert!(v.dot(n).abs() < 1e-12, "{plane:?}: out-of-plane v {}", v.dot(n));
                    assert!(
                        plane.project(w).length() < 1e-12,
                        "{plane:?}: in-plane spin {w:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn cone_twist_handles_antiparallel_axes_without_nan() {
        let limb = SimBody::dynamic(
            0,
            dvec3(0.0, 0.4, 0.0),
            Q::from_rotation_x(PI),
            1.0,
            capsule_moments(1.0, 0.08, 0.32),
            None,
        );
        let socket = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint(
            "limb",
            "socket",
            [0.0, 0.4, 0.0],
            [0.0; 3],
            JointKind::ConeTwist {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                swing: 0.8,
                twist: Some([-0.5, 0.5]),
                spring: None,
                target: None,
            },
        );
        let mut h = Harness::new(vec![limb, socket], vec![joint], vec![(0, 1)], GRAVITY);
        for _ in 0..30 {
            h.step_tick();
            assert!(h.bodies[0].com_pos().is_finite());
            assert!(h.bodies[0].v.is_finite());
            assert!(h.bodies[0].w.is_finite());
            assert!(h.bodies[0].q.is_finite());
        }
    }

    #[test]
    fn loaded_hinge_stop_with_hanging_chain_holds_and_records_expected_load() {
        // Mirrors joint_tests::a_loaded_stop_holds_then_sleeps_and_wakes_with_its_group:
        // 1 kg lever on lower Hinge stop at 0 rad + two 5 kg links hanging below = 11 kg total.
        let pin = SimBody::static_body(0, V::ZERO, Q::IDENTITY, None);
        let lever = SimBody::dynamic(
            1,
            dvec3(0.5, 0.0, 0.0),
            Q::IDENTITY,
            1.0,
            box_moments(1.0, 0.5, 0.05, 0.05),
            None,
        );
        let upper = SimBody::dynamic(
            2,
            dvec3(1.0, -0.25, 0.0),
            Q::IDENTITY,
            5.0,
            capsule_moments(5.0, 0.05, 0.2),
            None,
        );
        let lower = SimBody::dynamic(
            3,
            dvec3(1.0, -0.75, 0.0),
            Q::IDENTITY,
            5.0,
            capsule_moments(5.0, 0.05, 0.2),
            None,
        );
        let joints = vec![
            make_joint(
                "lever",
                "pin",
                [-0.5, 0.0, 0.0],
                [0.0; 3],
                JointKind::Hinge {
                    axis_a: [0.0, 0.0, 1.0],
                    axis_b: [0.0, 0.0, 1.0],
                    motor_speed: 0.0,
                    max_torque: 0.0,
                    limits: Some([0.0, 1.0]),
                    spring: None,
                },
            ),
            make_joint("upper", "lever", [0.0, 0.25, 0.0], [0.5, 0.0, 0.0], JointKind::Ball),
            make_joint("lower", "upper", [0.0, 0.25, 0.0], [0.0, -0.25, 0.0], JointKind::Ball),
        ];
        let mut h = Harness::new(
            vec![pin, lever, upper, lower],
            joints,
            vec![(1, 0), (2, 1), (3, 2)],
            GRAVITY,
        );
        let mut max_angle_err = 0.0_f64;
        for tick in 1..=240 {
            h.step_tick();
            let angle = Frames::new(
                h.bodies[1].q,
                h.bodies[0].q,
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
            )
            .hinge();
            max_angle_err = max_angle_err.max(angle.abs());
            assert!(angle.abs() < 0.01, "stop gave way to {angle} at tick {tick}");
            for j in 0..3 {
                assert!(
                    h.anchor_gap(j) < 0.005,
                    "joint {j} gap {} at tick {tick}",
                    h.anchor_gap(j)
                );
            }
        }
        // After transient warm-start ramp-up, steady-state angle & gaps stay tight
        // and the pin carries the full 11 kg over substep H = 1/240 s.
        let final_angle = Frames::new(
            h.bodies[1].q,
            h.bodies[0].q,
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        )
        .hinge();
        println!(
            "11 kg loaded hinge stop: peak_angle = {max_angle_err:.5} rad, steady_angle = {final_angle:.5} rad, pin_load_y = {:.5} (expected {:.5})",
            h.states[0].impulses[0].y,
            11.0 * 9.81 * H
        );
        let expected_load = 11.0 * 9.81 * H;
        let hertz = Softness::rigid_joint_hertz(H);
        let omega = std::f64::consts::TAU * hertz;
        let soft = Softness::for_rigid_joint(H);
        let i_cm = box_moments(1.0, 0.5, 0.05, 0.05).z;
        let i_pin = i_cm + 0.25;
        let s_eff = 1.0 / i_cm - soft.mass_scale * (1.0 / i_cm - 1.0 / i_pin);
        let tau = (10.0 * 1.0 + 1.0 * 0.5) * 9.81;
        let expected_angle = -(LIMIT_SLOP + tau * s_eff / (omega * omega));
        assert!(
            (final_angle - expected_angle).abs() < 1e-4,
            "steady-state angle {final_angle:.6} != analytical {expected_angle:.6}"
        );
        // All three joints match their exact 60 Hz TGS_Soft steady-state equilibria:
        // gap_j = K_yy_j * F_j / omega^2.
        let k0_yy = 1.0 + 0.25 / i_cm;
        let k1_yy = 1.0 / 5.0 + 1.0 + 0.25 / i_cm;
        let k2_yy = 1.0 / 5.0 + 1.0 / 5.0;
        let expected_gaps = [
            k0_yy * (11.0 * 9.81) / (omega * omega),
            k1_yy * (10.0 * 9.81) / (omega * omega),
            k2_yy * (5.0 * 9.81) / (omega * omega),
        ];
        for (j, expected_gap) in expected_gaps.into_iter().enumerate() {
            assert!(
                (h.anchor_gap(j) - expected_gap).abs() < 1e-4,
                "steady-state joint {j} gap {:.6} != analytical {:.6}",
                h.anchor_gap(j),
                expected_gap
            );
        }
        let stored = h.states[0].to_stored();
        assert!(
            (f64::from(stored[1]) - expected_load).abs() < 1e-3,
            "pin load {} != {expected_load} (peak angle err {max_angle_err:.5})",
            stored[1]
        );
    }

    #[test]
    fn nonzero_com_and_dynamic_to_dynamic_conserve_momentum() {
        // 1. Non-zero center-of-mass offset keeps world anchor pinned cleanly.
        let mut body_a = SimBody::dynamic(
            0,
            dvec3(0.2, -0.6, 0.05),
            Q::IDENTITY,
            2.0,
            box_moments(2.0, 0.2, 0.4, 0.2),
            None,
        );
        body_a.solver.com = dvec3(0.2, -0.1, 0.05); // origin at (0, -0.5, 0), anchor_a=[0, 0.5, 0] -> world (0,0,0)
        let pin = SimBody::static_body(1, V::ZERO, Q::IDENTITY, None);
        let joint = make_joint("a", "pin", [0.0, 0.5, 0.0], [0.0; 3], JointKind::Ball);
        let mut h = Harness::new(vec![body_a, pin], vec![joint], vec![(0, 1)], GRAVITY);
        assert!(h.anchor_gap(0) < 1e-12);
        h.bodies[0].v.x = 1.5;
        for _ in 0..120 {
            h.step_tick();
            assert!(h.anchor_gap(0) < 0.001, "non-zero CoM gap {}", h.anchor_gap(0));
        }

        // 2. Dynamic-to-dynamic joints in zero gravity conserve total linear momentum
        //    and total angular momentum about the origin to machine precision.
        let kinds = [
            JointKind::Fixed { rotation: IDENTITY },
            JointKind::Hinge {
                axis_a: [0.0, 1.0, 0.0],
                axis_b: [0.0, 1.0, 0.0],
                motor_speed: 3.0,
                max_torque: 10.0,
                limits: Some([-0.5, 0.5]),
                spring: None,
            },
            JointKind::Slider {
                axis_b: [1.0, 0.0, 0.0],
                rotation: IDENTITY,
                limits: Some([-0.4, 0.4]),
                motor_speed: 1.0,
                max_force: 15.0,
                spring: None,
            },
            JointKind::ConeTwist {
                axis_a: [1.0, 0.0, 0.0],
                axis_b: [1.0, 0.0, 0.0],
                swing: 0.5,
                twist: Some([-0.3, 0.3]),
                spring: Some(Spring {
                    stiffness: 25.0,
                    damping: 3.0,
                    ..Default::default()
                }),
                target: None,
            },
        ];

        for kind in kinds {
            let mut a = SimBody::dynamic(
                0,
                dvec3(-0.5, 0.0, 0.0),
                Q::IDENTITY,
                2.0,
                box_moments(2.0, 0.4, 0.15, 0.15),
                None,
            );
            let mut b = SimBody::dynamic(
                1,
                dvec3(0.5, 0.0, 0.0),
                Q::IDENTITY,
                3.0,
                box_moments(3.0, 0.4, 0.2, 0.15),
                None,
            );
            a.solver.v = dvec3(0.8, 0.4, -0.3);
            a.solver.w = dvec3(0.5, 2.5, -1.0);
            b.solver.v = dvec3(-0.5, -0.2, 0.4);
            b.solver.w = dvec3(-0.4, -1.2, 0.8);

            let lin_mom = |bodies: &[SolverBody]| -> V {
                bodies[0].v * 2.0 + bodies[1].v * 3.0
            };
            let ang_mom = |bodies: &[SolverBody], moments: &[V]| -> V {
                let mut total = V::ZERO;
                for (k, mass) in [(0, 2.0), (1, 3.0)] {
                    let bd = &bodies[k];
                    let r = Mat::from_quat(bd.q);
                    let inertia_world = r * Mat::from_diagonal(moments[k]) * r.transpose();
                    total += bd.com_pos().cross(bd.v * mass) + inertia_world * bd.w;
                }
                total
            };

            let joint = make_joint("a", "b", [0.5, 0.0, 0.0], [-0.5, 0.0, 0.0], kind);
            let mut h = Harness::new(vec![a, b], vec![joint], vec![(0, 1)], V::ZERO);
            let p_init = lin_mom(&h.bodies);
            let l_init = ang_mom(&h.bodies, &h.moments);

            // When anchors coincide (`delta == 0`), a single solver pass conserves
            // both linear AND angular momentum to machine precision.
            h.workspace
                .build_substep(&h.joints, &mut h.states, &h.bodies, H, DT, true);
            h.workspace.solve(&mut h.bodies, 1.0 / H, true);
            h.workspace.solve(&mut h.bodies, 1.0 / H, false);
            assert!(
                (lin_mom(&h.bodies) - p_init).length() < 1e-12,
                "single-pass linear momentum drift {:?}",
                lin_mom(&h.bodies) - p_init
            );
            assert!(
                (ang_mom(&h.bodies, &h.moments) - l_init).length() < 1e-12,
                "single-pass angular momentum drift {:?}",
                ang_mom(&h.bodies, &h.moments) - l_init
            );

            // Over 90 ticks of vigorous tumbling, linear momentum remains exact and
            // angular momentum stays tightly bounded (only tiny `delta × F` soft couple).
            for _ in 0..90 {
                h.step_tick();
            }
            let p_final = lin_mom(&h.bodies);
            let l_final = ang_mom(&h.bodies, &h.moments);
            assert!(
                (p_final - p_init).length() < 1e-11,
                "linear momentum drift {:?}",
                p_final - p_init
            );
            assert!(
                (l_final - l_init).length() < 0.01,
                "angular momentum drift {:?}",
                l_final - l_init
            );
        }
    }
}
