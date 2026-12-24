//! 4-wide Structure-of-Arrays (SoA) contact constraint batches for
//! graph-colored parallel solving.
//!
//! Packs up to 4 body-disjoint 1-point [`ContactConstraint`]s into contiguous
//! 32-byte-aligned `[f64; 4]` arrays ([`WideContact1`]) for tight L1/L2 cache
//! locality and clean LLVM auto-vectorization while maintaining **100%
//! bit-exact determinism** across x86_64, Apple Silicon ARM64, and
//! `wasm32-unknown-unknown`.
//!
//! # Determinism Guarantee
//! No architecture-specific `std::arch` intrinsics or FMA contractions are
//! used. Every lane executes the exact IEEE-754 operation sequence of scalar
//! [`ContactConstraint`] (matching `glam`'s `scalar-math` + `libm` reduction
//! order) with zero cross-lane reductions.
#![allow(dead_code)]

use super::contact_solver::ContactConstraint;
use super::solver_types::*;
use super::*;
use crate::parallel::{SyncMutPtr, par_for_each_mut_chunks, par_ranges};
use glam::DMat3 as Mat;

/// Number of contact lanes packed into a single SoA block.
pub(super) const WIDE_LANES: usize = 4;

/// Effective contact-patch radius ratio (fraction of contact lever arm) for
/// single-point torsional (drilling) friction about the contact normal.
/// Matches `contact_solver::TWIST_FRICTION_RATIO`.
const TWIST_FRICTION_RATIO: f64 = 0.08;

/// Effective rolling-resistance lever ratio (fraction of contact lever arm)
/// for single-point 3D curved contacts.
/// Matches `contact_solver::ROLL_FRICTION_RATIO`.
const ROLL_FRICTION_RATIO: f64 = 0.04;

/// Minimum number of [`WideContact1`] blocks in a color before fanning out to
/// worker threads.
const WIDE_PARALLEL_THRESHOLD: usize = 8;
/// Minimum chunk of [`WideContact1`] blocks claimed per parallel work unit.
const WIDE_MIN_CHUNK: usize = 4;
/// Minimum number of multi-point contacts in a color before fanning out to
/// worker threads.
const MULTI_PARALLEL_THRESHOLD: usize = 16;
/// Minimum chunk of multi-point contacts claimed per parallel work unit.
const MULTI_MIN_CHUNK: usize = 4;

/// Exact `glam::DVec3::dot` left-associative IEEE-754 reduction order.
#[inline(always)]
fn dot3(ax: f64, ay: f64, az: f64, bx: f64, by: f64, bz: f64) -> f64 {
    (ax * bx) + (ay * by) + (az * bz)
}

/// Exact `glam::DVec3::cross` IEEE-754 component formulas.
#[inline(always)]
fn cross3(ax: f64, ay: f64, az: f64, bx: f64, by: f64, bz: f64) -> (f64, f64, f64) {
    (
        ay * bz - by * az,
        az * bx - bz * ax,
        ax * by - bx * ay,
    )
}

/// Exact `glam::DQuat::mul_vec3` (`scalar-math`) IEEE-754 operation order.
#[inline(always)]
fn quat_mul_vec3(
    qx: f64,
    qy: f64,
    qz: f64,
    qw: f64,
    vx: f64,
    vy: f64,
    vz: f64,
) -> (f64, f64, f64) {
    let b2 = dot3(qx, qy, qz, qx, qy, qz);
    let s0 = qw * qw - b2;
    let s1 = dot3(vx, vy, vz, qx, qy, qz) * 2.0;
    let s2 = qw * 2.0;
    let (cx, cy, cz) = cross3(qx, qy, qz, vx, vy, vz);
    (
        (vx * s0 + qx * s1) + cx * s2,
        (vy * s0 + qy * s1) + cy * s2,
        (vz * s0 + qz * s1) + cz * s2,
    )
}

/// Exact `glam::DMat3::mul_vec3` (`scalar-math`) IEEE-754 operation order
/// using unpacked column-major matrix elements.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn mat3_mul_vec3_cols(
    xx: f64,
    xy: f64,
    xz: f64,
    yx: f64,
    yy: f64,
    yz: f64,
    zx: f64,
    zy: f64,
    zz: f64,
    vx: f64,
    vy: f64,
    vz: f64,
) -> (f64, f64, f64) {
    (
        (xx * vx + yx * vy) + zx * vz,
        (xy * vx + yy * vy) + zy * vz,
        (xz * vx + yz * vy) + zz * vz,
    )
}

/// Exact `glam::DMat3::mul_vec3` on a `Mat` reference.
#[inline(always)]
fn mat3_mul_vec3(m: &Mat, vx: f64, vy: f64, vz: f64) -> (f64, f64, f64) {
    mat3_mul_vec3_cols(
        m.x_axis.x, m.x_axis.y, m.x_axis.z, m.y_axis.x, m.y_axis.y, m.y_axis.z, m.z_axis.x,
        m.z_axis.y, m.z_axis.z, vx, vy, vz,
    )
}

/// Branchless 4-wide SoA equivalent of [`SolverBody::apply_axis_impulse`].
///
/// Preserves `-0.0` bit-for-bit on inactive lanes and lanes where
/// `!dynamic[k] || j[k].abs() < 1e-14`.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn apply_axis_impulse_4(
    vx: &mut [f64; WIDE_LANES],
    vy: &mut [f64; WIDE_LANES],
    vz: &mut [f64; WIDE_LANES],
    wx: &mut [f64; WIDE_LANES],
    wy: &mut [f64; WIDE_LANES],
    wz: &mut [f64; WIDE_LANES],
    woken: &mut [bool; WIDE_LANES],
    mass_inv: &[f64; WIDE_LANES],
    dynamic: &[bool; WIDE_LANES],
    nx: &[f64; WIDE_LANES],
    ny: &[f64; WIDE_LANES],
    nz: &[f64; WIDE_LANES],
    ix: &[f64; WIDE_LANES],
    iy: &[f64; WIDE_LANES],
    iz: &[f64; WIDE_LANES],
    j: &[f64; WIDE_LANES],
    sign: f64,
) {
    for k in 0..WIDE_LANES {
        let active = dynamic[k] && j[k].abs() >= 1e-14;
        let s = j[k] * sign;
        let sm = s * mass_inv[k];
        let nvx = vx[k] + nx[k] * sm;
        let nvy = vy[k] + ny[k] * sm;
        let nvz = vz[k] + nz[k] * sm;
        let nwx = wx[k] + ix[k] * s;
        let nwy = wy[k] + iy[k] * s;
        let nwz = wz[k] + iz[k] * s;
        vx[k] = if active { nvx } else { vx[k] };
        vy[k] = if active { nvy } else { vy[k] };
        vz[k] = if active { nvz } else { vz[k] };
        wx[k] = if active { nwx } else { wx[k] };
        wy[k] = if active { nwy } else { wy[k] };
        wz[k] = if active { nwz } else { wz[k] };
        woken[k] |= active;
    }
}

/// 4-wide Structure-of-Arrays (SoA) block of independent 1-point
/// [`ContactConstraint`]s.
///
/// Active lanes occupy `0..lane_count as usize` (`1..=4`). Unused tail lanes
/// are padded with `pair = (0, 0)`, `contact_index = u32::MAX`, and
/// `normal_mass = 0.0`, and never read or write body `0`.
///
/// All active dynamic body indices in a block must be strictly disjoint.
/// Multiple lanes (and multiple blocks across threads) may safely share static
/// or kinematic (non-dynamic) bodies, which are strictly read-only during
/// constraint solves.
#[repr(align(32))]
#[derive(Clone, Debug)]
pub(super) struct WideContact1 {
    // Contact basis (unit normal `n`, orthonormal tangents `t`, `u`)
    pub nx: [f64; WIDE_LANES],
    pub ny: [f64; WIDE_LANES],
    pub nz: [f64; WIDE_LANES],
    pub tx: [f64; WIDE_LANES],
    pub ty: [f64; WIDE_LANES],
    pub tz: [f64; WIDE_LANES],
    pub ux: [f64; WIDE_LANES],
    pub uy: [f64; WIDE_LANES],
    pub uz: [f64; WIDE_LANES],

    // Local CoM lever arms
    pub local_ra_x: [f64; WIDE_LANES],
    pub local_ra_y: [f64; WIDE_LANES],
    pub local_ra_z: [f64; WIDE_LANES],
    pub local_rb_x: [f64; WIDE_LANES],
    pub local_rb_y: [f64; WIDE_LANES],
    pub local_rb_z: [f64; WIDE_LANES],

    // Base world CoM lever arms at tick start (`p0`)
    pub ra0_x: [f64; WIDE_LANES],
    pub ra0_y: [f64; WIDE_LANES],
    pub ra0_z: [f64; WIDE_LANES],
    pub rb0_x: [f64; WIDE_LANES],
    pub rb0_y: [f64; WIDE_LANES],
    pub rb0_z: [f64; WIDE_LANES],

    // Normal Jacobians and pre-multiplied inverse-inertia axes
    pub ra_n_x: [f64; WIDE_LANES],
    pub ra_n_y: [f64; WIDE_LANES],
    pub ra_n_z: [f64; WIDE_LANES],
    pub rb_n_x: [f64; WIDE_LANES],
    pub rb_n_y: [f64; WIDE_LANES],
    pub rb_n_z: [f64; WIDE_LANES],
    pub ia_n_x: [f64; WIDE_LANES],
    pub ia_n_y: [f64; WIDE_LANES],
    pub ia_n_z: [f64; WIDE_LANES],
    pub ib_n_x: [f64; WIDE_LANES],
    pub ib_n_y: [f64; WIDE_LANES],
    pub ib_n_z: [f64; WIDE_LANES],

    // First tangent (`t`) Jacobians and pre-multiplied inverse-inertia axes
    pub ra_t_x: [f64; WIDE_LANES],
    pub ra_t_y: [f64; WIDE_LANES],
    pub ra_t_z: [f64; WIDE_LANES],
    pub rb_t_x: [f64; WIDE_LANES],
    pub rb_t_y: [f64; WIDE_LANES],
    pub rb_t_z: [f64; WIDE_LANES],
    pub ia_t_x: [f64; WIDE_LANES],
    pub ia_t_y: [f64; WIDE_LANES],
    pub ia_t_z: [f64; WIDE_LANES],
    pub ib_t_x: [f64; WIDE_LANES],
    pub ib_t_y: [f64; WIDE_LANES],
    pub ib_t_z: [f64; WIDE_LANES],

    // Second tangent (`u`) Jacobians and pre-multiplied inverse-inertia axes
    pub ra_u_x: [f64; WIDE_LANES],
    pub ra_u_y: [f64; WIDE_LANES],
    pub ra_u_z: [f64; WIDE_LANES],
    pub rb_u_x: [f64; WIDE_LANES],
    pub rb_u_y: [f64; WIDE_LANES],
    pub rb_u_z: [f64; WIDE_LANES],
    pub ia_u_x: [f64; WIDE_LANES],
    pub ia_u_y: [f64; WIDE_LANES],
    pub ia_u_z: [f64; WIDE_LANES],
    pub ib_u_x: [f64; WIDE_LANES],
    pub ib_u_y: [f64; WIDE_LANES],
    pub ib_u_z: [f64; WIDE_LANES],

    // Effective masses
    pub normal_mass: [f64; WIDE_LANES],
    pub t_inv_aa: [f64; WIDE_LANES],
    pub t_inv_ab: [f64; WIDE_LANES],
    pub t_inv_bb: [f64; WIDE_LANES],

    // Constraint & material parameters
    pub base_sep: [f64; WIDE_LANES],
    pub slop: [f64; WIDE_LANES],
    pub friction: [f64; WIDE_LANES],
    pub restitution: [f64; WIDE_LANES],
    pub bias_rate: [f64; WIDE_LANES],
    pub mass_scale: [f64; WIDE_LANES],
    pub impulse_scale: [f64; WIDE_LANES],
    pub contact_speed: [f64; WIDE_LANES],

    // Accumulated impulses & per-tick contact state
    pub normal_impulse: [f64; WIDE_LANES],
    pub tangent_0: [f64; WIDE_LANES],
    pub tangent_1: [f64; WIDE_LANES],
    pub twist_impulse: [f64; WIDE_LANES],
    pub roll_0: [f64; WIDE_LANES],
    pub roll_1: [f64; WIDE_LANES],
    pub accumulated_event_impulse: [f64; WIDE_LANES],
    pub initial_vn: [f64; WIDE_LANES],

    // Lane metadata (kept after `[f64; 4]` fields for 32-byte alignment)
    pub pair: [LocalPair; WIDE_LANES],
    pub contact_index: [u32; WIDE_LANES],
    pub bounced: [bool; WIDE_LANES],
    pub touched: [bool; WIDE_LANES],
    pub lane_count: u8,
    pub active_mask: u8,
}

/// Alias matching the design specification terminology.
pub(super) type WideContactBlock = WideContact1;

impl Default for WideContact1 {
    fn default() -> Self {
        Self {
            nx: [0.0; WIDE_LANES],
            ny: [0.0; WIDE_LANES],
            nz: [0.0; WIDE_LANES],
            tx: [0.0; WIDE_LANES],
            ty: [0.0; WIDE_LANES],
            tz: [0.0; WIDE_LANES],
            ux: [0.0; WIDE_LANES],
            uy: [0.0; WIDE_LANES],
            uz: [0.0; WIDE_LANES],
            local_ra_x: [0.0; WIDE_LANES],
            local_ra_y: [0.0; WIDE_LANES],
            local_ra_z: [0.0; WIDE_LANES],
            local_rb_x: [0.0; WIDE_LANES],
            local_rb_y: [0.0; WIDE_LANES],
            local_rb_z: [0.0; WIDE_LANES],
            ra0_x: [0.0; WIDE_LANES],
            ra0_y: [0.0; WIDE_LANES],
            ra0_z: [0.0; WIDE_LANES],
            rb0_x: [0.0; WIDE_LANES],
            rb0_y: [0.0; WIDE_LANES],
            rb0_z: [0.0; WIDE_LANES],
            ra_n_x: [0.0; WIDE_LANES],
            ra_n_y: [0.0; WIDE_LANES],
            ra_n_z: [0.0; WIDE_LANES],
            rb_n_x: [0.0; WIDE_LANES],
            rb_n_y: [0.0; WIDE_LANES],
            rb_n_z: [0.0; WIDE_LANES],
            ia_n_x: [0.0; WIDE_LANES],
            ia_n_y: [0.0; WIDE_LANES],
            ia_n_z: [0.0; WIDE_LANES],
            ib_n_x: [0.0; WIDE_LANES],
            ib_n_y: [0.0; WIDE_LANES],
            ib_n_z: [0.0; WIDE_LANES],
            ra_t_x: [0.0; WIDE_LANES],
            ra_t_y: [0.0; WIDE_LANES],
            ra_t_z: [0.0; WIDE_LANES],
            rb_t_x: [0.0; WIDE_LANES],
            rb_t_y: [0.0; WIDE_LANES],
            rb_t_z: [0.0; WIDE_LANES],
            ia_t_x: [0.0; WIDE_LANES],
            ia_t_y: [0.0; WIDE_LANES],
            ia_t_z: [0.0; WIDE_LANES],
            ib_t_x: [0.0; WIDE_LANES],
            ib_t_y: [0.0; WIDE_LANES],
            ib_t_z: [0.0; WIDE_LANES],
            ra_u_x: [0.0; WIDE_LANES],
            ra_u_y: [0.0; WIDE_LANES],
            ra_u_z: [0.0; WIDE_LANES],
            rb_u_x: [0.0; WIDE_LANES],
            rb_u_y: [0.0; WIDE_LANES],
            rb_u_z: [0.0; WIDE_LANES],
            ia_u_x: [0.0; WIDE_LANES],
            ia_u_y: [0.0; WIDE_LANES],
            ia_u_z: [0.0; WIDE_LANES],
            ib_u_x: [0.0; WIDE_LANES],
            ib_u_y: [0.0; WIDE_LANES],
            ib_u_z: [0.0; WIDE_LANES],
            normal_mass: [0.0; WIDE_LANES],
            t_inv_aa: [0.0; WIDE_LANES],
            t_inv_ab: [0.0; WIDE_LANES],
            t_inv_bb: [0.0; WIDE_LANES],
            base_sep: [0.0; WIDE_LANES],
            slop: [0.0; WIDE_LANES],
            friction: [0.0; WIDE_LANES],
            restitution: [0.0; WIDE_LANES],
            bias_rate: [0.0; WIDE_LANES],
            mass_scale: [0.0; WIDE_LANES],
            impulse_scale: [0.0; WIDE_LANES],
            contact_speed: [0.0; WIDE_LANES],
            normal_impulse: [0.0; WIDE_LANES],
            tangent_0: [0.0; WIDE_LANES],
            tangent_1: [0.0; WIDE_LANES],
            twist_impulse: [0.0; WIDE_LANES],
            roll_0: [0.0; WIDE_LANES],
            roll_1: [0.0; WIDE_LANES],
            accumulated_event_impulse: [0.0; WIDE_LANES],
            initial_vn: [0.0; WIDE_LANES],
            pair: [(0, 0); WIDE_LANES],
            contact_index: [u32::MAX; WIDE_LANES],
            bounced: [false; WIDE_LANES],
            touched: [false; WIDE_LANES],
            lane_count: 0,
            active_mask: 0,
        }
    }
}

impl WideContact1 {
    /// Pack `1..=4` single-point [`ContactConstraint`]s (addressed by
    /// `slot_indices`) into a contiguous 4-wide SoA block.
    ///
    /// Unused tail lanes are padded with `pair = (0, 0)`,
    /// `contact_index = u32::MAX`, and `normal_mass = 0.0`.
    pub(super) fn from_contacts(slot_indices: &[u32], contacts: &[ContactConstraint]) -> Self {
        debug_assert!(!slot_indices.is_empty() && slot_indices.len() <= WIDE_LANES);
        let mut block = Self::default();
        let lanes = slot_indices.len().min(WIDE_LANES);
        block.lane_count = lanes as u8;
        block.active_mask = ((1u16 << lanes) - 1) as u8;

        for (k, &idx) in slot_indices.iter().take(lanes).enumerate() {
            let c = &contacts[idx as usize];
            debug_assert_eq!(c.count, 1, "WideContact1 only accepts 1-point contacts");
            let cp = &c.points[0];

            block.pair[k] = c.pair;
            block.contact_index[k] = idx;

            block.nx[k] = cp.n.x;
            block.ny[k] = cp.n.y;
            block.nz[k] = cp.n.z;
            block.tx[k] = cp.t.x;
            block.ty[k] = cp.t.y;
            block.tz[k] = cp.t.z;
            block.ux[k] = cp.u.x;
            block.uy[k] = cp.u.y;
            block.uz[k] = cp.u.z;

            block.local_ra_x[k] = cp.local_ra.x;
            block.local_ra_y[k] = cp.local_ra.y;
            block.local_ra_z[k] = cp.local_ra.z;
            block.local_rb_x[k] = cp.local_rb.x;
            block.local_rb_y[k] = cp.local_rb.y;
            block.local_rb_z[k] = cp.local_rb.z;

            block.ra0_x[k] = cp.ra0.x;
            block.ra0_y[k] = cp.ra0.y;
            block.ra0_z[k] = cp.ra0.z;
            block.rb0_x[k] = cp.rb0.x;
            block.rb0_y[k] = cp.rb0.y;
            block.rb0_z[k] = cp.rb0.z;

            block.ra_n_x[k] = cp.ra_n.x;
            block.ra_n_y[k] = cp.ra_n.y;
            block.ra_n_z[k] = cp.ra_n.z;
            block.rb_n_x[k] = cp.rb_n.x;
            block.rb_n_y[k] = cp.rb_n.y;
            block.rb_n_z[k] = cp.rb_n.z;
            block.ia_n_x[k] = cp.ia_n.x;
            block.ia_n_y[k] = cp.ia_n.y;
            block.ia_n_z[k] = cp.ia_n.z;
            block.ib_n_x[k] = cp.ib_n.x;
            block.ib_n_y[k] = cp.ib_n.y;
            block.ib_n_z[k] = cp.ib_n.z;

            block.ra_t_x[k] = cp.ra_t.x;
            block.ra_t_y[k] = cp.ra_t.y;
            block.ra_t_z[k] = cp.ra_t.z;
            block.rb_t_x[k] = cp.rb_t.x;
            block.rb_t_y[k] = cp.rb_t.y;
            block.rb_t_z[k] = cp.rb_t.z;
            block.ia_t_x[k] = cp.ia_t.x;
            block.ia_t_y[k] = cp.ia_t.y;
            block.ia_t_z[k] = cp.ia_t.z;
            block.ib_t_x[k] = cp.ib_t.x;
            block.ib_t_y[k] = cp.ib_t.y;
            block.ib_t_z[k] = cp.ib_t.z;

            block.ra_u_x[k] = cp.ra_u.x;
            block.ra_u_y[k] = cp.ra_u.y;
            block.ra_u_z[k] = cp.ra_u.z;
            block.rb_u_x[k] = cp.rb_u.x;
            block.rb_u_y[k] = cp.rb_u.y;
            block.rb_u_z[k] = cp.rb_u.z;
            block.ia_u_x[k] = cp.ia_u.x;
            block.ia_u_y[k] = cp.ia_u.y;
            block.ia_u_z[k] = cp.ia_u.z;
            block.ib_u_x[k] = cp.ib_u.x;
            block.ib_u_y[k] = cp.ib_u.y;
            block.ib_u_z[k] = cp.ib_u.z;

            block.normal_mass[k] = cp.normal_mass;
            block.t_inv_aa[k] = cp.tangent_inv[0];
            block.t_inv_ab[k] = cp.tangent_inv[1];
            block.t_inv_bb[k] = cp.tangent_inv[2];

            block.base_sep[k] = cp.base_sep;
            block.slop[k] = c.slop;
            block.friction[k] = c.friction;
            block.restitution[k] = c.restitution;
            block.bias_rate[k] = c.softness.bias_rate;
            block.mass_scale[k] = c.softness.mass_scale;
            block.impulse_scale[k] = c.softness.impulse_scale;
            block.contact_speed[k] = c.contact_speed;

            block.normal_impulse[k] = cp.normal_impulse;
            block.tangent_0[k] = cp.tangent_impulse[0];
            block.tangent_1[k] = cp.tangent_impulse[1];
            block.twist_impulse[k] = cp.twist_impulse;
            block.roll_0[k] = cp.roll_impulse[0];
            block.roll_1[k] = cp.roll_impulse[1];
            block.accumulated_event_impulse[k] = cp.accumulated_event_impulse;
            block.initial_vn[k] = cp.initial_vn;
            block.bounced[k] = cp.bounced;
            block.touched[k] = cp.touched;
        }
        block
    }

    /// Write solved impulses, flags, and refreshed Jacobians for all active
    /// lanes back into their original [`ContactConstraint`] slots.
    pub(super) fn unpack_back(&self, contacts: &mut [ContactConstraint]) {
        let lanes = (self.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let idx = self.contact_index[k] as usize;
            let cp = &mut contacts[idx].points[0];

            cp.normal_impulse = self.normal_impulse[k];
            cp.tangent_impulse = [self.tangent_0[k], self.tangent_1[k]];
            cp.twist_impulse = self.twist_impulse[k];
            cp.roll_impulse = [self.roll_0[k], self.roll_1[k]];
            cp.accumulated_event_impulse = self.accumulated_event_impulse[k];
            cp.bounced = self.bounced[k];
            cp.touched = self.touched[k];

            // Propagate refreshed Jacobians so post-solve `check_supports`
            // evaluates `normal_speed` with the exact final-orientation lever arms.
            cp.ra_n = dvec3(self.ra_n_x[k], self.ra_n_y[k], self.ra_n_z[k]);
            cp.rb_n = dvec3(self.rb_n_x[k], self.rb_n_y[k], self.rb_n_z[k]);
            cp.ia_n = dvec3(self.ia_n_x[k], self.ia_n_y[k], self.ia_n_z[k]);
            cp.ib_n = dvec3(self.ib_n_x[k], self.ib_n_y[k], self.ib_n_z[k]);
            cp.normal_mass = self.normal_mass[k];

            cp.ra_t = dvec3(self.ra_t_x[k], self.ra_t_y[k], self.ra_t_z[k]);
            cp.rb_t = dvec3(self.rb_t_x[k], self.rb_t_y[k], self.rb_t_z[k]);
            cp.ia_t = dvec3(self.ia_t_x[k], self.ia_t_y[k], self.ia_t_z[k]);
            cp.ib_t = dvec3(self.ib_t_x[k], self.ib_t_y[k], self.ib_t_z[k]);

            cp.ra_u = dvec3(self.ra_u_x[k], self.ra_u_y[k], self.ra_u_z[k]);
            cp.rb_u = dvec3(self.rb_u_x[k], self.rb_u_y[k], self.rb_u_z[k]);
            cp.ia_u = dvec3(self.ia_u_x[k], self.ia_u_y[k], self.ia_u_z[k]);
            cp.ib_u = dvec3(self.ib_u_x[k], self.ib_u_y[k], self.ib_u_z[k]);

            cp.tangent_inv = [self.t_inv_aa[k], self.t_inv_ab[k], self.t_inv_bb[k]];
        }
    }
}

/// Gathered velocity/mass state of the 4 `(a, b)` body pairs for warm-start
/// and restitution kernels.
struct GatheredVel {
    va_x: [f64; WIDE_LANES],
    va_y: [f64; WIDE_LANES],
    va_z: [f64; WIDE_LANES],
    wa_x: [f64; WIDE_LANES],
    wa_y: [f64; WIDE_LANES],
    wa_z: [f64; WIDE_LANES],
    ma: [f64; WIDE_LANES],
    a_dyn: [bool; WIDE_LANES],
    a_sleep: [bool; WIDE_LANES],
    a_woken: [bool; WIDE_LANES],

    vb_x: [f64; WIDE_LANES],
    vb_y: [f64; WIDE_LANES],
    vb_z: [f64; WIDE_LANES],
    wb_x: [f64; WIDE_LANES],
    wb_y: [f64; WIDE_LANES],
    wb_z: [f64; WIDE_LANES],
    mb: [f64; WIDE_LANES],
    b_dyn: [bool; WIDE_LANES],
    b_sleep: [bool; WIDE_LANES],
    b_woken: [bool; WIDE_LANES],
}

impl Default for GatheredVel {
    fn default() -> Self {
        Self {
            va_x: [0.0; WIDE_LANES],
            va_y: [0.0; WIDE_LANES],
            va_z: [0.0; WIDE_LANES],
            wa_x: [0.0; WIDE_LANES],
            wa_y: [0.0; WIDE_LANES],
            wa_z: [0.0; WIDE_LANES],
            ma: [0.0; WIDE_LANES],
            a_dyn: [false; WIDE_LANES],
            a_sleep: [false; WIDE_LANES],
            a_woken: [false; WIDE_LANES],
            vb_x: [0.0; WIDE_LANES],
            vb_y: [0.0; WIDE_LANES],
            vb_z: [0.0; WIDE_LANES],
            wb_x: [0.0; WIDE_LANES],
            wb_y: [0.0; WIDE_LANES],
            wb_z: [0.0; WIDE_LANES],
            mb: [0.0; WIDE_LANES],
            b_dyn: [false; WIDE_LANES],
            b_sleep: [false; WIDE_LANES],
            b_woken: [false; WIDE_LANES],
        }
    }
}

impl GatheredVel {
    #[inline(always)]
    fn load_lane(&mut self, k: usize, a: &SolverBody, b: &SolverBody) {
        self.va_x[k] = a.v.x;
        self.va_y[k] = a.v.y;
        self.va_z[k] = a.v.z;
        self.wa_x[k] = a.w.x;
        self.wa_y[k] = a.w.y;
        self.wa_z[k] = a.w.z;
        self.ma[k] = a.mass_inv;
        self.a_dyn[k] = a.dynamic;
        self.a_sleep[k] = a.sleeping;
        self.a_woken[k] = a.woken;

        self.vb_x[k] = b.v.x;
        self.vb_y[k] = b.v.y;
        self.vb_z[k] = b.v.z;
        self.wb_x[k] = b.w.x;
        self.wb_y[k] = b.w.y;
        self.wb_z[k] = b.w.z;
        self.mb[k] = b.mass_inv;
        self.b_dyn[k] = b.dynamic;
        self.b_sleep[k] = b.sleeping;
        self.b_woken[k] = b.woken;
    }

    #[inline(always)]
    fn gather_slice(block: &WideContact1, bodies: &[SolverBody]) -> Self {
        let mut g = Self::default();
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            g.load_lane(k, &bodies[ai as usize], &bodies[bi as usize]);
        }
        g
    }

    /// # Safety
    /// Every active lane index in `block.pair[..lane_count]` must lie inside
    /// the slice backing `bodies`, and no concurrent thread may mutate any
    /// body read here.
    #[inline(always)]
    unsafe fn gather_ptr(block: &WideContact1, bodies: &SyncMutPtr<SolverBody>) -> Self {
        let mut g = Self::default();
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            // SAFETY: Caller upholds bounds and disjointness of dynamic bodies;
            // non-dynamic bodies are read-only across all threads.
            let (a, b) = unsafe { (&*bodies.add(ai as usize), &*bodies.add(bi as usize)) };
            g.load_lane(k, a, b);
        }
        g
    }

    #[inline(always)]
    fn scatter_slice(&self, block: &WideContact1, bodies: &mut [SolverBody]) {
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            if self.a_dyn[k] {
                let a = &mut bodies[ai as usize];
                a.v = dvec3(self.va_x[k], self.va_y[k], self.va_z[k]);
                a.w = dvec3(self.wa_x[k], self.wa_y[k], self.wa_z[k]);
                a.woken = self.a_woken[k];
            }
            if self.b_dyn[k] {
                let b = &mut bodies[bi as usize];
                b.v = dvec3(self.vb_x[k], self.vb_y[k], self.vb_z[k]);
                b.w = dvec3(self.wb_x[k], self.wb_y[k], self.wb_z[k]);
                b.woken = self.b_woken[k];
            }
        }
    }

    /// # Safety
    /// Every active dynamic body index in `block.pair[..lane_count]` must be
    /// strictly disjoint from all other lanes in this block and from all other
    /// concurrently executing blocks. Non-dynamic bodies are never written.
    #[inline(always)]
    unsafe fn scatter_ptr(&self, block: &WideContact1, bodies: &SyncMutPtr<SolverBody>) {
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            if self.a_dyn[k] {
                // SAFETY: Dynamic body `ai` is uniquely owned by this lane.
                let a = unsafe { &mut *bodies.add(ai as usize) };
                a.v = dvec3(self.va_x[k], self.va_y[k], self.va_z[k]);
                a.w = dvec3(self.wa_x[k], self.wa_y[k], self.wa_z[k]);
                a.woken = self.a_woken[k];
            }
            if self.b_dyn[k] {
                // SAFETY: Dynamic body `bi` is uniquely owned by this lane.
                let b = unsafe { &mut *bodies.add(bi as usize) };
                b.v = dvec3(self.vb_x[k], self.vb_y[k], self.vb_z[k]);
                b.w = dvec3(self.wb_x[k], self.wb_y[k], self.wb_z[k]);
                b.woken = self.b_woken[k];
            }
        }
    }
}

/// Extended gathered state for the full 3-pass `TGS_Soft` contact solve.
struct GatheredSolve {
    vel: GatheredVel,
    dpa_x: [f64; WIDE_LANES],
    dpa_y: [f64; WIDE_LANES],
    dpa_z: [f64; WIDE_LANES],
    qa_x: [f64; WIDE_LANES],
    qa_y: [f64; WIDE_LANES],
    qa_z: [f64; WIDE_LANES],
    qa_w: [f64; WIDE_LANES],

    dpb_x: [f64; WIDE_LANES],
    dpb_y: [f64; WIDE_LANES],
    dpb_z: [f64; WIDE_LANES],
    qb_x: [f64; WIDE_LANES],
    qb_y: [f64; WIDE_LANES],
    qb_z: [f64; WIDE_LANES],
    qb_w: [f64; WIDE_LANES],

    planar: [bool; WIDE_LANES],
}

impl Default for GatheredSolve {
    fn default() -> Self {
        Self {
            vel: GatheredVel::default(),
            dpa_x: [0.0; WIDE_LANES],
            dpa_y: [0.0; WIDE_LANES],
            dpa_z: [0.0; WIDE_LANES],
            qa_x: [0.0; WIDE_LANES],
            qa_y: [0.0; WIDE_LANES],
            qa_z: [0.0; WIDE_LANES],
            qa_w: [1.0; WIDE_LANES],
            dpb_x: [0.0; WIDE_LANES],
            dpb_y: [0.0; WIDE_LANES],
            dpb_z: [0.0; WIDE_LANES],
            qb_x: [0.0; WIDE_LANES],
            qb_y: [0.0; WIDE_LANES],
            qb_z: [0.0; WIDE_LANES],
            qb_w: [1.0; WIDE_LANES],
            planar: [false; WIDE_LANES],
        }
    }
}

impl GatheredSolve {
    #[inline(always)]
    fn load_lane(&mut self, k: usize, a: &SolverBody, b: &SolverBody) {
        self.vel.load_lane(k, a, b);
        self.dpa_x[k] = a.dp.x;
        self.dpa_y[k] = a.dp.y;
        self.dpa_z[k] = a.dp.z;
        self.qa_x[k] = a.q.x;
        self.qa_y[k] = a.q.y;
        self.qa_z[k] = a.q.z;
        self.qa_w[k] = a.q.w;

        self.dpb_x[k] = b.dp.x;
        self.dpb_y[k] = b.dp.y;
        self.dpb_z[k] = b.dp.z;
        self.qb_x[k] = b.q.x;
        self.qb_y[k] = b.q.y;
        self.qb_z[k] = b.q.z;
        self.qb_w[k] = b.q.w;

        self.planar[k] = a.plane.is_some() || b.plane.is_some();
    }

    #[inline(always)]
    fn gather_slice(block: &WideContact1, bodies: &[SolverBody]) -> Self {
        let mut g = Self::default();
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            g.load_lane(k, &bodies[ai as usize], &bodies[bi as usize]);
        }
        g
    }

    /// # Safety
    /// Same bounds and disjointness requirements as [`GatheredVel::gather_ptr`].
    #[inline(always)]
    unsafe fn gather_ptr(block: &WideContact1, bodies: &SyncMutPtr<SolverBody>) -> Self {
        let mut g = Self::default();
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            // SAFETY: Caller guarantees bounds and disjoint dynamic bodies.
            let (a, b) = unsafe { (&*bodies.add(ai as usize), &*bodies.add(bi as usize)) };
            g.load_lane(k, a, b);
        }
        g
    }
}

#[cfg(debug_assertions)]
fn debug_assert_block_disjoint(block: &WideContact1, bodies: &[SolverBody]) {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let mut dyn_ids = [u32::MAX; WIDE_LANES * 2];
    let mut n = 0usize;
    for k in 0..lanes {
        let (ai, bi) = block.pair[k];
        debug_assert_ne!(ai, bi, "contact pair must reference two distinct bodies");
        if bodies[ai as usize].dynamic {
            dyn_ids[n] = ai;
            n += 1;
        }
        if bodies[bi as usize].dynamic {
            dyn_ids[n] = bi;
            n += 1;
        }
    }
    for i in 0..n {
        for j in (i + 1)..n {
            debug_assert_ne!(
                dyn_ids[i], dyn_ids[j],
                "WideContact1 lanes share dynamic body {}",
                dyn_ids[i]
            );
        }
    }
}

#[cfg(debug_assertions)]
fn debug_assert_color_disjoint(
    batch: &WideColorBatch,
    contacts: &[ContactConstraint],
    bodies: &[SolverBody],
) {
    let mut dyn_ids = Vec::with_capacity((batch.blocks.len() * WIDE_LANES + batch.multi.len()) * 2);
    for block in &batch.blocks {
        let lanes = (block.lane_count as usize).min(WIDE_LANES);
        for k in 0..lanes {
            let (ai, bi) = block.pair[k];
            debug_assert_ne!(ai, bi, "contact pair must reference two distinct bodies");
            if bodies[ai as usize].dynamic {
                dyn_ids.push(ai);
            }
            if bodies[bi as usize].dynamic {
                dyn_ids.push(bi);
            }
        }
    }
    let mut multi_sorted = Vec::with_capacity(batch.multi.len());
    for &idx in &batch.multi {
        multi_sorted.push(idx);
        let (ai, bi) = contacts[idx as usize].pair;
        debug_assert_ne!(ai, bi, "contact pair must reference two distinct bodies");
        if bodies[ai as usize].dynamic {
            dyn_ids.push(ai);
        }
        if bodies[bi as usize].dynamic {
            dyn_ids.push(bi);
        }
    }
    dyn_ids.sort_unstable();
    for w in dyn_ids.windows(2) {
        debug_assert_ne!(
            w[0], w[1],
            "parallel WideColorBatch has conflicting dynamic body {}",
            w[0]
        );
    }
    multi_sorted.sort_unstable();
    for w in multi_sorted.windows(2) {
        debug_assert_ne!(
            w[0], w[1],
            "parallel WideColorBatch has duplicate multi contact index {}",
            w[0]
        );
    }
}

/// Core 4-wide SoA warm-start kernel (pure element-wise IEEE-754 arithmetic).
#[inline]
fn warm_start_lanes(block: &mut WideContact1, g: &mut GatheredVel, warm_scale: f64) {
    let scale = warm_scale.max(0.0);
    let mut jn = [0.0; WIDE_LANES];
    let mut jt0 = [0.0; WIDE_LANES];
    let mut jt1 = [0.0; WIDE_LANES];

    for k in 0..WIDE_LANES {
        let any_dyn = g.a_dyn[k] || g.b_dyn[k];
        let still_a = if g.a_dyn[k] {
            g.a_sleep[k] && !g.a_woken[k]
        } else {
            g.va_x[k] == 0.0
                && g.va_y[k] == 0.0
                && g.va_z[k] == 0.0
                && g.wa_x[k] == 0.0
                && g.wa_y[k] == 0.0
                && g.wa_z[k] == 0.0
        };
        let still_b = if g.b_dyn[k] {
            g.b_sleep[k] && !g.b_woken[k]
        } else {
            g.vb_x[k] == 0.0
                && g.vb_y[k] == 0.0
                && g.vb_z[k] == 0.0
                && g.wb_x[k] == 0.0
                && g.wb_y[k] == 0.0
                && g.wb_z[k] == 0.0
        };
        let pair_dormant = still_a && still_b;
        let zero_out = scale == 0.0 || pair_dormant || block.bounced[k];

        let next_jn = if zero_out {
            0.0
        } else {
            block.normal_impulse[k] * scale
        };
        let next_jt0 = if zero_out {
            0.0
        } else {
            block.tangent_0[k] * scale
        };
        let next_jt1 = if zero_out {
            0.0
        } else {
            block.tangent_1[k] * scale
        };

        block.twist_impulse[k] = if any_dyn { 0.0 } else { block.twist_impulse[k] };
        block.roll_0[k] = if any_dyn { 0.0 } else { block.roll_0[k] };
        block.roll_1[k] = if any_dyn { 0.0 } else { block.roll_1[k] };
        block.normal_impulse[k] = if any_dyn {
            next_jn
        } else {
            block.normal_impulse[k]
        };
        block.tangent_0[k] = if any_dyn {
            next_jt0
        } else {
            block.tangent_0[k]
        };
        block.tangent_1[k] = if any_dyn {
            next_jt1
        } else {
            block.tangent_1[k]
        };

        let apply = any_dyn && !zero_out;
        jn[k] = if apply { next_jn } else { 0.0 };
        jt0[k] = if apply { next_jt0 } else { 0.0 };
        jt1[k] = if apply { next_jt1 } else { 0.0 };
    }

    // Apply normal, first tangent, and second tangent impulses in exact scalar order.
    apply_axis_impulse_4(
        &mut g.va_x,
        &mut g.va_y,
        &mut g.va_z,
        &mut g.wa_x,
        &mut g.wa_y,
        &mut g.wa_z,
        &mut g.a_woken,
        &g.ma,
        &g.a_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ia_n_x,
        &block.ia_n_y,
        &block.ia_n_z,
        &jn,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vb_x,
        &mut g.vb_y,
        &mut g.vb_z,
        &mut g.wb_x,
        &mut g.wb_y,
        &mut g.wb_z,
        &mut g.b_woken,
        &g.mb,
        &g.b_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ib_n_x,
        &block.ib_n_y,
        &block.ib_n_z,
        &jn,
        -1.0,
    );

    apply_axis_impulse_4(
        &mut g.va_x,
        &mut g.va_y,
        &mut g.va_z,
        &mut g.wa_x,
        &mut g.wa_y,
        &mut g.wa_z,
        &mut g.a_woken,
        &g.ma,
        &g.a_dyn,
        &block.tx,
        &block.ty,
        &block.tz,
        &block.ia_t_x,
        &block.ia_t_y,
        &block.ia_t_z,
        &jt0,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vb_x,
        &mut g.vb_y,
        &mut g.vb_z,
        &mut g.wb_x,
        &mut g.wb_y,
        &mut g.wb_z,
        &mut g.b_woken,
        &g.mb,
        &g.b_dyn,
        &block.tx,
        &block.ty,
        &block.tz,
        &block.ib_t_x,
        &block.ib_t_y,
        &block.ib_t_z,
        &jt0,
        -1.0,
    );

    apply_axis_impulse_4(
        &mut g.va_x,
        &mut g.va_y,
        &mut g.va_z,
        &mut g.wa_x,
        &mut g.wa_y,
        &mut g.wa_z,
        &mut g.a_woken,
        &g.ma,
        &g.a_dyn,
        &block.ux,
        &block.uy,
        &block.uz,
        &block.ia_u_x,
        &block.ia_u_y,
        &block.ia_u_z,
        &jt1,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vb_x,
        &mut g.vb_y,
        &mut g.vb_z,
        &mut g.wb_x,
        &mut g.wb_y,
        &mut g.wb_z,
        &mut g.b_woken,
        &g.mb,
        &g.b_dyn,
        &block.ux,
        &block.uy,
        &block.uz,
        &block.ib_u_x,
        &block.ib_u_y,
        &block.ib_u_z,
        &jt1,
        -1.0,
    );
}

/// Core 4-wide SoA `TGS_Soft` contact iteration kernel:
/// - Pass 1: normal row (soft spring-damper or speculative closing barrier)
/// - Pass 2: coupled 2D Coulomb disk friction in `(t, u)`
/// - Pass 3: 3D single-point torsional (drilling) friction and rolling
///   resistance (using lazy `load_inertias` callback so inertia tensors are
///   only touched when at least one lane enters Pass 3).
#[inline]
fn solve_lanes(
    block: &mut WideContact1,
    g: &mut GatheredSolve,
    inv_h: f64,
    use_bias: bool,
    load_inertias: impl FnOnce(&[bool; WIDE_LANES]) -> ([Mat; WIDE_LANES], [Mat; WIDE_LANES]),
) {
    let mut pair_active = [false; WIDE_LANES];
    let mut any_active = false;
    for k in 0..WIDE_LANES {
        let any_dyn = g.vel.a_dyn[k] || g.vel.b_dyn[k];
        let still_a = if g.vel.a_dyn[k] {
            g.vel.a_sleep[k] && !g.vel.a_woken[k]
        } else {
            g.vel.va_x[k] == 0.0
                && g.vel.va_y[k] == 0.0
                && g.vel.va_z[k] == 0.0
                && g.vel.wa_x[k] == 0.0
                && g.vel.wa_y[k] == 0.0
                && g.vel.wa_z[k] == 0.0
        };
        let still_b = if g.vel.b_dyn[k] {
            g.vel.b_sleep[k] && !g.vel.b_woken[k]
        } else {
            g.vel.vb_x[k] == 0.0
                && g.vel.vb_y[k] == 0.0
                && g.vel.vb_z[k] == 0.0
                && g.vel.wb_x[k] == 0.0
                && g.vel.wb_y[k] == 0.0
                && g.vel.wb_z[k] == 0.0
        };
        let active = any_dyn && !(still_a && still_b);
        pair_active[k] = active;
        any_active |= active;
    }
    if !any_active {
        return;
    }

    // Current rotated world lever arms `ra = q_a * local_ra`, `rb = q_b * local_rb`.
    let mut ra_x = [0.0; WIDE_LANES];
    let mut ra_y = [0.0; WIDE_LANES];
    let mut ra_z = [0.0; WIDE_LANES];
    let mut rb_x = [0.0; WIDE_LANES];
    let mut rb_y = [0.0; WIDE_LANES];
    let mut rb_z = [0.0; WIDE_LANES];
    for k in 0..WIDE_LANES {
        let (ax, ay, az) = quat_mul_vec3(
            g.qa_x[k],
            g.qa_y[k],
            g.qa_z[k],
            g.qa_w[k],
            block.local_ra_x[k],
            block.local_ra_y[k],
            block.local_ra_z[k],
        );
        let (bx, by, bz) = quat_mul_vec3(
            g.qb_x[k],
            g.qb_y[k],
            g.qb_z[k],
            g.qb_w[k],
            block.local_rb_x[k],
            block.local_rb_y[k],
            block.local_rb_z[k],
        );
        ra_x[k] = ax;
        ra_y[k] = ay;
        ra_z[k] = az;
        rb_x[k] = bx;
        rb_y[k] = by;
        rb_z[k] = bz;
    }

    // Pass 1: Normal constraint row (branchless 4-wide SoA).
    let mut applied_n = [0.0; WIDE_LANES];
    for k in 0..WIDE_LANES {
        let run_n = pair_active[k] && block.normal_mass[k] > 0.0;
        let dx = (g.dpa_x[k] + ra_x[k] - block.ra0_x[k]) - (g.dpb_x[k] + rb_x[k] - block.rb0_x[k]);
        let dy = (g.dpa_y[k] + ra_y[k] - block.ra0_y[k]) - (g.dpb_y[k] + rb_y[k] - block.rb0_y[k]);
        let dz = (g.dpa_z[k] + ra_z[k] - block.ra0_z[k]) - (g.dpb_z[k] + rb_z[k] - block.rb0_z[k]);
        let sep = block.base_sep[k] + dot3(block.nx[k], block.ny[k], block.nz[k], dx, dy, dz);
        let eff_sep = if sep < 0.0 {
            (sep + block.slop[k]).min(0.0)
        } else {
            sep
        };
        let vn = dot3(
            block.nx[k],
            block.ny[k],
            block.nz[k],
            g.vel.va_x[k] - g.vel.vb_x[k],
            g.vel.va_y[k] - g.vel.vb_y[k],
            g.vel.va_z[k] - g.vel.vb_z[k],
        ) + dot3(
            block.ra_n_x[k],
            block.ra_n_y[k],
            block.ra_n_z[k],
            g.vel.wa_x[k],
            g.vel.wa_y[k],
            g.vel.wa_z[k],
        ) - dot3(
            block.rb_n_x[k],
            block.rb_n_y[k],
            block.rb_n_z[k],
            g.vel.wb_x[k],
            g.vel.wb_y[k],
            g.vel.wb_z[k],
        );

        let old_jn = block.normal_impulse[k];
        let skip_spec = eff_sep > 0.0 && !use_bias && old_jn <= 0.0;
        let do_n = run_n && !skip_spec;

        let delta = if eff_sep > 0.0 {
            if use_bias {
                -block.normal_mass[k] * (vn + eff_sep * inv_h)
            } else {
                -block.normal_mass[k] * vn
            }
        } else if use_bias {
            let bias = (-block.bias_rate[k] * eff_sep).min(block.contact_speed[k]);
            block.mass_scale[k] * block.normal_mass[k] * (bias - vn)
                - block.impulse_scale[k] * old_jn
        } else {
            block.normal_mass[k] * (-vn)
        };

        let next = (old_jn + delta).max(0.0);
        applied_n[k] = if do_n { next - old_jn } else { 0.0 };
        block.normal_impulse[k] = if do_n { next } else { old_jn };
        block.touched[k] |= do_n && (next > 0.0 || sep <= MARGIN);
    }

    apply_axis_impulse_4(
        &mut g.vel.va_x,
        &mut g.vel.va_y,
        &mut g.vel.va_z,
        &mut g.vel.wa_x,
        &mut g.vel.wa_y,
        &mut g.vel.wa_z,
        &mut g.vel.a_woken,
        &g.vel.ma,
        &g.vel.a_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ia_n_x,
        &block.ia_n_y,
        &block.ia_n_z,
        &applied_n,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vel.vb_x,
        &mut g.vel.vb_y,
        &mut g.vel.vb_z,
        &mut g.vel.wb_x,
        &mut g.vel.wb_y,
        &mut g.vel.wb_z,
        &mut g.vel.b_woken,
        &g.vel.mb,
        &g.vel.b_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ib_n_x,
        &block.ib_n_y,
        &block.ib_n_z,
        &applied_n,
        -1.0,
    );

    // Early out when every active lane is frictionless.
    let any_mu = (pair_active[0] && block.friction[0] > 0.0)
        || (pair_active[1] && block.friction[1] > 0.0)
        || (pair_active[2] && block.friction[2] > 0.0)
        || (pair_active[3] && block.friction[3] > 0.0);
    if !any_mu {
        return;
    }

    // Pass 2: Coupled 2D Coulomb disk friction in `(t, u)` (branchless 4-wide SoA).
    let mut dt_j = [0.0; WIDE_LANES];
    let mut du_j = [0.0; WIDE_LANES];
    for k in 0..WIDE_LANES {
        let run_f = pair_active[k] && block.friction[k] > 0.0 && block.normal_mass[k] > 0.0;
        let jn = block.normal_impulse[k];
        let old_t = block.tangent_0[k];
        let old_u = block.tangent_1[k];
        let aa = block.t_inv_aa[k];
        let ab = block.t_inv_ab[k];
        let bb = block.t_inv_bb[k];
        let dvx = g.vel.va_x[k] - g.vel.vb_x[k];
        let dvy = g.vel.va_y[k] - g.vel.vb_y[k];
        let dvz = g.vel.va_z[k] - g.vel.vb_z[k];

        let vt = dot3(block.tx[k], block.ty[k], block.tz[k], dvx, dvy, dvz)
            + dot3(
                block.ra_t_x[k],
                block.ra_t_y[k],
                block.ra_t_z[k],
                g.vel.wa_x[k],
                g.vel.wa_y[k],
                g.vel.wa_z[k],
            )
            - dot3(
                block.rb_t_x[k],
                block.rb_t_y[k],
                block.rb_t_z[k],
                g.vel.wb_x[k],
                g.vel.wb_y[k],
                g.vel.wb_z[k],
            );
        let has_u = bb != 0.0 || ab != 0.0;
        let vu_raw = dot3(block.ux[k], block.uy[k], block.uz[k], dvx, dvy, dvz)
            + dot3(
                block.ra_u_x[k],
                block.ra_u_y[k],
                block.ra_u_z[k],
                g.vel.wa_x[k],
                g.vel.wa_y[k],
                g.vel.wa_z[k],
            )
            - dot3(
                block.rb_u_x[k],
                block.rb_u_y[k],
                block.rb_u_z[k],
                g.vel.wb_x[k],
                g.vel.wb_y[k],
                g.vel.wb_z[k],
            );
        let vu = if has_u { vu_raw } else { 0.0 };

        let cand_t = old_t - aa * vt - ab * vu;
        let cand_u = if has_u {
            old_u - ab * vt - bb * vu
        } else {
            0.0
        };

        let active_pos = run_f && jn > 0.0;
        let active_clear = run_f && jn <= 0.0 && (old_t != 0.0 || old_u != 0.0);

        let limit = jn * block.friction[k];
        let norm_sq = cand_t * cand_t + cand_u * cand_u;
        let clamped = active_pos && norm_sq > limit * limit;
        let safe_norm_sq = if clamped { norm_sq } else { 1.0 };
        let scale = if clamped {
            limit / safe_norm_sq.sqrt()
        } else {
            1.0
        };
        let next_t = if clamped { cand_t * scale } else { cand_t };
        let next_u = if clamped { cand_u * scale } else { cand_u };

        dt_j[k] = if active_pos {
            next_t - old_t
        } else if active_clear {
            -old_t
        } else {
            0.0
        };
        du_j[k] = if active_pos {
            next_u - old_u
        } else if active_clear {
            -old_u
        } else {
            0.0
        };
        block.tangent_0[k] = if active_pos {
            next_t
        } else if active_clear {
            0.0
        } else {
            old_t
        };
        block.tangent_1[k] = if active_pos {
            next_u
        } else if active_clear {
            0.0
        } else {
            old_u
        };
    }

    // Apply `t` impulse before `u` impulse to match scalar operation order.
    apply_axis_impulse_4(
        &mut g.vel.va_x,
        &mut g.vel.va_y,
        &mut g.vel.va_z,
        &mut g.vel.wa_x,
        &mut g.vel.wa_y,
        &mut g.vel.wa_z,
        &mut g.vel.a_woken,
        &g.vel.ma,
        &g.vel.a_dyn,
        &block.tx,
        &block.ty,
        &block.tz,
        &block.ia_t_x,
        &block.ia_t_y,
        &block.ia_t_z,
        &dt_j,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vel.vb_x,
        &mut g.vel.vb_y,
        &mut g.vel.vb_z,
        &mut g.vel.wb_x,
        &mut g.vel.wb_y,
        &mut g.vel.wb_z,
        &mut g.vel.b_woken,
        &g.vel.mb,
        &g.vel.b_dyn,
        &block.tx,
        &block.ty,
        &block.tz,
        &block.ib_t_x,
        &block.ib_t_y,
        &block.ib_t_z,
        &dt_j,
        -1.0,
    );
    apply_axis_impulse_4(
        &mut g.vel.va_x,
        &mut g.vel.va_y,
        &mut g.vel.va_z,
        &mut g.vel.wa_x,
        &mut g.vel.wa_y,
        &mut g.vel.wa_z,
        &mut g.vel.a_woken,
        &g.vel.ma,
        &g.vel.a_dyn,
        &block.ux,
        &block.uy,
        &block.uz,
        &block.ia_u_x,
        &block.ia_u_y,
        &block.ia_u_z,
        &du_j,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vel.vb_x,
        &mut g.vel.vb_y,
        &mut g.vel.vb_z,
        &mut g.vel.wb_x,
        &mut g.vel.wb_y,
        &mut g.vel.wb_z,
        &mut g.vel.b_woken,
        &g.vel.mb,
        &g.vel.b_dyn,
        &block.ux,
        &block.uy,
        &block.uz,
        &block.ib_u_x,
        &block.ib_u_y,
        &block.ib_u_z,
        &du_j,
        -1.0,
    );

    // Pass 3: Torsional (drilling) friction and rolling resistance for 3D
    // single-point contacts (exact parity with `contact_solver.rs`).
    let mut pass3_mask = [false; WIDE_LANES];
    let mut any_pass3 = false;
    for k in 0..WIDE_LANES {
        let p3 = pair_active[k]
            && block.friction[k] > 0.0
            && !g.planar[k]
            && block.normal_impulse[k] > 0.0;
        pass3_mask[k] = p3;
        any_pass3 |= p3;
    }
    if !any_pass3 {
        return;
    }

    let (raw_ia, raw_ib) = load_inertias(&pass3_mask);
    for k in 0..WIDE_LANES {
        if !pass3_mask[k] || (raw_ia[k] == Mat::ZERO && raw_ib[k] == Mat::ZERO) {
            continue;
        }
        let ra_len = dot3(ra_x[k], ra_y[k], ra_z[k], ra_x[k], ra_y[k], ra_z[k]).sqrt();
        let rb_len = dot3(rb_x[k], rb_y[k], rb_z[k], rb_x[k], rb_y[k], rb_z[k]).sqrt();
        let arm = if g.vel.a_dyn[k] && g.vel.b_dyn[k] {
            ra_len.min(rb_len)
        } else if g.vel.a_dyn[k] {
            ra_len
        } else {
            rb_len
        }
        .min(1.0);
        if arm <= 1e-6 {
            continue;
        }

        let ia = if g.vel.a_dyn[k] {
            raw_ia[k]
        } else {
            Mat::ZERO
        };
        let ib = if g.vel.b_dyn[k] {
            raw_ib[k]
        } else {
            Mat::ZERO
        };
        let i_sum = ia + ib;
        let base_torque = block.friction[k] * block.normal_impulse[k] * arm;

        // Twist (drilling) friction about the contact normal `n`.
        let (nx, ny, nz) = (block.nx[k], block.ny[k], block.nz[k]);
        let (isn_x, isn_y, isn_z) = mat3_mul_vec3(&i_sum, nx, ny, nz);
        let k_n = dot3(nx, ny, nz, isn_x, isn_y, isn_z);
        if k_n > 1e-14 {
            let wn = dot3(
                nx,
                ny,
                nz,
                g.vel.wa_x[k] - g.vel.wb_x[k],
                g.vel.wa_y[k] - g.vel.wb_y[k],
                g.vel.wa_z[k] - g.vel.wb_z[k],
            );
            let limit_twist = TWIST_FRICTION_RATIO * base_torque;
            let next = (block.twist_impulse[k] - wn / k_n).clamp(-limit_twist, limit_twist);
            let dj = next - block.twist_impulse[k];
            block.twist_impulse[k] = next;
            if dj.abs() >= 1e-14 {
                if g.vel.a_dyn[k] {
                    let (ax, ay, az) = mat3_mul_vec3(&ia, nx, ny, nz);
                    g.vel.wa_x[k] += ax * dj;
                    g.vel.wa_y[k] += ay * dj;
                    g.vel.wa_z[k] += az * dj;
                    g.vel.a_woken[k] = true;
                }
                if g.vel.b_dyn[k] {
                    let (bx, by, bz) = mat3_mul_vec3(&ib, nx, ny, nz);
                    g.vel.wb_x[k] -= bx * dj;
                    g.vel.wb_y[k] -= by * dj;
                    g.vel.wb_z[k] -= bz * dj;
                    g.vel.b_woken[k] = true;
                }
            }
        }

        // Rolling resistance about `(t, u)` perpendicular to `n`.
        let (tx, ty, tz) = (block.tx[k], block.ty[k], block.tz[k]);
        let (ux, uy, uz) = (block.ux[k], block.uy[k], block.uz[k]);
        let (it_x, it_y, it_z) = mat3_mul_vec3(&i_sum, tx, ty, tz);
        let (iu_x, iu_y, iu_z) = mat3_mul_vec3(&i_sum, ux, uy, uz);
        let k_tt = dot3(tx, ty, tz, it_x, it_y, it_z);
        let k_uu = dot3(ux, uy, uz, iu_x, iu_y, iu_z);
        let k_tu = dot3(tx, ty, tz, iu_x, iu_y, iu_z);
        let det = k_tt * k_uu - k_tu * k_tu;
        let (aa, ab, bb) = if det > 1e-24 {
            (k_uu / det, -k_tu / det, k_tt / det)
        } else {
            (
                if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 },
                0.0,
                if k_uu > 1e-14 { 1.0 / k_uu } else { 0.0 },
            )
        };
        let dwx = g.vel.wa_x[k] - g.vel.wb_x[k];
        let dwy = g.vel.wa_y[k] - g.vel.wb_y[k];
        let dwz = g.vel.wa_z[k] - g.vel.wb_z[k];
        let wt = dot3(tx, ty, tz, dwx, dwy, dwz);
        let wu = dot3(ux, uy, uz, dwx, dwy, dwz);
        let mut next_rt = block.roll_0[k] - (aa * wt + ab * wu);
        let mut next_ru = block.roll_1[k] - (ab * wt + bb * wu);
        let limit_roll = ROLL_FRICTION_RATIO * base_torque;
        let norm_sq = next_rt * next_rt + next_ru * next_ru;
        if norm_sq > limit_roll * limit_roll {
            let scale = limit_roll / norm_sq.sqrt();
            next_rt *= scale;
            next_ru *= scale;
        }
        let dt_r = next_rt - block.roll_0[k];
        let du_r = next_ru - block.roll_1[k];
        block.roll_0[k] = next_rt;
        block.roll_1[k] = next_ru;
        let ang_x = tx * dt_r + ux * du_r;
        let ang_y = ty * dt_r + uy * du_r;
        let ang_z = tz * dt_r + uz * du_r;
        if dot3(ang_x, ang_y, ang_z, ang_x, ang_y, ang_z) >= 1e-28 {
            if g.vel.a_dyn[k] {
                let (ax, ay, az) = mat3_mul_vec3(&ia, ang_x, ang_y, ang_z);
                g.vel.wa_x[k] += ax;
                g.vel.wa_y[k] += ay;
                g.vel.wa_z[k] += az;
                g.vel.a_woken[k] = true;
            }
            if g.vel.b_dyn[k] {
                let (bx, by, bz) = mat3_mul_vec3(&ib, ang_x, ang_y, ang_z);
                g.vel.wb_x[k] -= bx;
                g.vel.wb_y[k] -= by;
                g.vel.wb_z[k] -= bz;
                g.vel.b_woken[k] = true;
            }
        }
    }
}

/// Returns `true` if at least one active lane in `block` may trigger
/// post-relaxation restitution.
#[inline(always)]
fn has_restitution_candidate(block: &WideContact1) -> bool {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    for k in 0..lanes {
        if block.restitution[k] > 0.0
            && !block.bounced[k]
            && block.initial_vn[k] < -BOUNCE_SPEED
            && block.normal_impulse[k] > 0.0
            && block.normal_mass[k] > 0.0
        {
            return true;
        }
    }
    false
}

/// Core 4-wide SoA post-relaxation restitution kernel.
#[inline]
fn apply_restitution_lanes(block: &mut WideContact1, g: &mut GatheredVel) {
    let mut delta_arr = [0.0; WIDE_LANES];
    for k in 0..WIDE_LANES {
        let eligible = block.restitution[k] > 0.0
            && (g.a_dyn[k] || g.b_dyn[k])
            && !block.bounced[k]
            && block.initial_vn[k] < -BOUNCE_SPEED
            && block.normal_impulse[k] > 0.0
            && block.normal_mass[k] > 0.0;

        let vn = dot3(
            block.nx[k],
            block.ny[k],
            block.nz[k],
            g.va_x[k] - g.vb_x[k],
            g.va_y[k] - g.vb_y[k],
            g.va_z[k] - g.vb_z[k],
        ) + dot3(
            block.ra_n_x[k],
            block.ra_n_y[k],
            block.ra_n_z[k],
            g.wa_x[k],
            g.wa_y[k],
            g.wa_z[k],
        ) - dot3(
            block.rb_n_x[k],
            block.rb_n_y[k],
            block.rb_n_z[k],
            g.wb_x[k],
            g.wb_y[k],
            g.wb_z[k],
        );
        let target = -block.restitution[k] * block.initial_vn[k];
        let cand_delta = block.normal_mass[k] * (target - vn);
        let apply = eligible && vn < target && cand_delta > 0.0;

        delta_arr[k] = if apply { cand_delta } else { 0.0 };
        block.normal_impulse[k] = if apply {
            block.normal_impulse[k] + cand_delta
        } else {
            block.normal_impulse[k]
        };
        block.bounced[k] |= eligible;
    }

    apply_axis_impulse_4(
        &mut g.va_x,
        &mut g.va_y,
        &mut g.va_z,
        &mut g.wa_x,
        &mut g.wa_y,
        &mut g.wa_z,
        &mut g.a_woken,
        &g.ma,
        &g.a_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ia_n_x,
        &block.ia_n_y,
        &block.ia_n_z,
        &delta_arr,
        1.0,
    );
    apply_axis_impulse_4(
        &mut g.vb_x,
        &mut g.vb_y,
        &mut g.vb_z,
        &mut g.wb_x,
        &mut g.wb_y,
        &mut g.wb_z,
        &mut g.b_woken,
        &g.mb,
        &g.b_dyn,
        &block.nx,
        &block.ny,
        &block.nz,
        &block.ib_n_x,
        &block.ib_n_y,
        &block.ib_n_z,
        &delta_arr,
        -1.0,
    );
}

/// Core 4-wide SoA Jacobian refresh helper for active lanes matching `mask`.
#[inline]
fn refresh_jacobians_masked(
    block: &mut WideContact1,
    bodies: &[SolverBody],
    mask: [bool; WIDE_LANES],
) {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let mut qa_x = [0.0; WIDE_LANES];
    let mut qa_y = [0.0; WIDE_LANES];
    let mut qa_z = [0.0; WIDE_LANES];
    let mut qa_w = [1.0; WIDE_LANES];
    let mut qb_x = [0.0; WIDE_LANES];
    let mut qb_y = [0.0; WIDE_LANES];
    let mut qb_z = [0.0; WIDE_LANES];
    let mut qb_w = [1.0; WIDE_LANES];
    let mut m_sum = [0.0; WIDE_LANES];
    let mut planar = [false; WIDE_LANES];

    // Unpacked column-major inverse inertia matrices for contiguous 4-wide math.
    let mut ia_xx = [0.0; WIDE_LANES];
    let mut ia_xy = [0.0; WIDE_LANES];
    let mut ia_xz = [0.0; WIDE_LANES];
    let mut ia_yx = [0.0; WIDE_LANES];
    let mut ia_yy = [0.0; WIDE_LANES];
    let mut ia_yz = [0.0; WIDE_LANES];
    let mut ia_zx = [0.0; WIDE_LANES];
    let mut ia_zy = [0.0; WIDE_LANES];
    let mut ia_zz = [0.0; WIDE_LANES];

    let mut ib_xx = [0.0; WIDE_LANES];
    let mut ib_xy = [0.0; WIDE_LANES];
    let mut ib_xz = [0.0; WIDE_LANES];
    let mut ib_yx = [0.0; WIDE_LANES];
    let mut ib_yy = [0.0; WIDE_LANES];
    let mut ib_yz = [0.0; WIDE_LANES];
    let mut ib_zx = [0.0; WIDE_LANES];
    let mut ib_zy = [0.0; WIDE_LANES];
    let mut ib_zz = [0.0; WIDE_LANES];

    for k in 0..lanes {
        if !mask[k] {
            continue;
        }
        let (ai, bi) = block.pair[k];
        let a = &bodies[ai as usize];
        let b = &bodies[bi as usize];
        qa_x[k] = a.q.x;
        qa_y[k] = a.q.y;
        qa_z[k] = a.q.z;
        qa_w[k] = a.q.w;
        qb_x[k] = b.q.x;
        qb_y[k] = b.q.y;
        qb_z[k] = b.q.z;
        qb_w[k] = b.q.w;
        let ma = if a.dynamic { a.mass_inv } else { 0.0 };
        let mb = if b.dynamic { b.mass_inv } else { 0.0 };
        m_sum[k] = ma + mb;
        planar[k] = a.plane.is_some() || b.plane.is_some();

        if a.dynamic {
            let ia = a.inv_inertia;
            ia_xx[k] = ia.x_axis.x;
            ia_xy[k] = ia.x_axis.y;
            ia_xz[k] = ia.x_axis.z;
            ia_yx[k] = ia.y_axis.x;
            ia_yy[k] = ia.y_axis.y;
            ia_yz[k] = ia.y_axis.z;
            ia_zx[k] = ia.z_axis.x;
            ia_zy[k] = ia.z_axis.y;
            ia_zz[k] = ia.z_axis.z;
        }
        if b.dynamic {
            let ib = b.inv_inertia;
            ib_xx[k] = ib.x_axis.x;
            ib_xy[k] = ib.x_axis.y;
            ib_xz[k] = ib.x_axis.z;
            ib_yx[k] = ib.y_axis.x;
            ib_yy[k] = ib.y_axis.y;
            ib_yz[k] = ib.y_axis.z;
            ib_zx[k] = ib.z_axis.x;
            ib_zy[k] = ib.z_axis.y;
            ib_zz[k] = ib.z_axis.z;
        }
    }

    for k in 0..WIDE_LANES {
        let do_k = mask[k];
        let (ra_x, ra_y, ra_z) = quat_mul_vec3(
            qa_x[k],
            qa_y[k],
            qa_z[k],
            qa_w[k],
            block.local_ra_x[k],
            block.local_ra_y[k],
            block.local_ra_z[k],
        );
        let (rb_x, rb_y, rb_z) = quat_mul_vec3(
            qb_x[k],
            qb_y[k],
            qb_z[k],
            qb_w[k],
            block.local_rb_x[k],
            block.local_rb_y[k],
            block.local_rb_z[k],
        );

        // Normal axis
        let (nx, ny, nz) = (block.nx[k], block.ny[k], block.nz[k]);
        let (ran_x, ran_y, ran_z) = cross3(ra_x, ra_y, ra_z, nx, ny, nz);
        let (rbn_x, rbn_y, rbn_z) = cross3(rb_x, rb_y, rb_z, nx, ny, nz);
        let (ian_x, ian_y, ian_z) = mat3_mul_vec3_cols(
            ia_xx[k], ia_xy[k], ia_xz[k], ia_yx[k], ia_yy[k], ia_yz[k], ia_zx[k], ia_zy[k],
            ia_zz[k], ran_x, ran_y, ran_z,
        );
        let (ibn_x, ibn_y, ibn_z) = mat3_mul_vec3_cols(
            ib_xx[k], ib_xy[k], ib_xz[k], ib_yx[k], ib_yy[k], ib_yz[k], ib_zx[k], ib_zy[k],
            ib_zz[k], rbn_x, rbn_y, rbn_z,
        );
        let k_n = m_sum[k] * dot3(nx, ny, nz, nx, ny, nz)
            + dot3(ran_x, ran_y, ran_z, ian_x, ian_y, ian_z)
            + dot3(rbn_x, rbn_y, rbn_z, ibn_x, ibn_y, ibn_z);
        let nm = if k_n > 1e-14 { 1.0 / k_n } else { 0.0 };

        // First tangent axis (`t`)
        let (tx, ty, tz) = (block.tx[k], block.ty[k], block.tz[k]);
        let (rat_x, rat_y, rat_z) = cross3(ra_x, ra_y, ra_z, tx, ty, tz);
        let (rbt_x, rbt_y, rbt_z) = cross3(rb_x, rb_y, rb_z, tx, ty, tz);
        let (iat_x, iat_y, iat_z) = mat3_mul_vec3_cols(
            ia_xx[k], ia_xy[k], ia_xz[k], ia_yx[k], ia_yy[k], ia_yz[k], ia_zx[k], ia_zy[k],
            ia_zz[k], rat_x, rat_y, rat_z,
        );
        let (ibt_x, ibt_y, ibt_z) = mat3_mul_vec3_cols(
            ib_xx[k], ib_xy[k], ib_xz[k], ib_yx[k], ib_yy[k], ib_yz[k], ib_zx[k], ib_zy[k],
            ib_zz[k], rbt_x, rbt_y, rbt_z,
        );
        let k_tt = m_sum[k] * dot3(tx, ty, tz, tx, ty, tz)
            + dot3(rat_x, rat_y, rat_z, iat_x, iat_y, iat_z)
            + dot3(rbt_x, rbt_y, rbt_z, ibt_x, ibt_y, ibt_z);

        // Second tangent axis (`u`)
        let (ux, uy, uz) = (block.ux[k], block.uy[k], block.uz[k]);
        let (rau_x, rau_y, rau_z) = cross3(ra_x, ra_y, ra_z, ux, uy, uz);
        let (rbu_x, rbu_y, rbu_z) = cross3(rb_x, rb_y, rb_z, ux, uy, uz);
        let (iau_x, iau_y, iau_z) = mat3_mul_vec3_cols(
            ia_xx[k], ia_xy[k], ia_xz[k], ia_yx[k], ia_yy[k], ia_yz[k], ia_zx[k], ia_zy[k],
            ia_zz[k], rau_x, rau_y, rau_z,
        );
        let (ibu_x, ibu_y, ibu_z) = mat3_mul_vec3_cols(
            ib_xx[k], ib_xy[k], ib_xz[k], ib_yx[k], ib_yy[k], ib_yz[k], ib_zx[k], ib_zy[k],
            ib_zz[k], rbu_x, rbu_y, rbu_z,
        );
        let k_uu = m_sum[k] * dot3(ux, uy, uz, ux, uy, uz)
            + dot3(rau_x, rau_y, rau_z, iau_x, iau_y, iau_z)
            + dot3(rbu_x, rbu_y, rbu_z, ibu_x, ibu_y, ibu_z);
        let k_tu = dot3(rat_x, rat_y, rat_z, iau_x, iau_y, iau_z)
            + dot3(rbt_x, rbt_y, rbt_z, ibu_x, ibu_y, ibu_z);

        let is_planar = planar[k];
        let (t_aa, t_ab, t_bb) = if is_planar {
            (if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 }, 0.0, 0.0)
        } else {
            let det = k_tt * k_uu - k_tu * k_tu;
            if det > 1e-24 {
                (k_uu / det, -k_tu / det, k_tt / det)
            } else {
                (
                    if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 },
                    0.0,
                    if k_uu > 1e-14 { 1.0 / k_uu } else { 0.0 },
                )
            }
        };

        if do_k {
            block.ra_n_x[k] = ran_x;
            block.ra_n_y[k] = ran_y;
            block.ra_n_z[k] = ran_z;
            block.rb_n_x[k] = rbn_x;
            block.rb_n_y[k] = rbn_y;
            block.rb_n_z[k] = rbn_z;
            block.ia_n_x[k] = ian_x;
            block.ia_n_y[k] = ian_y;
            block.ia_n_z[k] = ian_z;
            block.ib_n_x[k] = ibn_x;
            block.ib_n_y[k] = ibn_y;
            block.ib_n_z[k] = ibn_z;
            block.normal_mass[k] = nm;

            block.ra_t_x[k] = rat_x;
            block.ra_t_y[k] = rat_y;
            block.ra_t_z[k] = rat_z;
            block.rb_t_x[k] = rbt_x;
            block.rb_t_y[k] = rbt_y;
            block.rb_t_z[k] = rbt_z;
            block.ia_t_x[k] = iat_x;
            block.ia_t_y[k] = iat_y;
            block.ia_t_z[k] = iat_z;
            block.ib_t_x[k] = ibt_x;
            block.ib_t_y[k] = ibt_y;
            block.ib_t_z[k] = ibt_z;

            if is_planar {
                block.ra_u_x[k] = 0.0;
                block.ra_u_y[k] = 0.0;
                block.ra_u_z[k] = 0.0;
                block.rb_u_x[k] = 0.0;
                block.rb_u_y[k] = 0.0;
                block.rb_u_z[k] = 0.0;
                block.ia_u_x[k] = 0.0;
                block.ia_u_y[k] = 0.0;
                block.ia_u_z[k] = 0.0;
                block.ib_u_x[k] = 0.0;
                block.ib_u_y[k] = 0.0;
                block.ib_u_z[k] = 0.0;
            } else {
                block.ra_u_x[k] = rau_x;
                block.ra_u_y[k] = rau_y;
                block.ra_u_z[k] = rau_z;
                block.rb_u_x[k] = rbu_x;
                block.rb_u_y[k] = rbu_y;
                block.rb_u_z[k] = rbu_z;
                block.ia_u_x[k] = iau_x;
                block.ia_u_y[k] = iau_y;
                block.ia_u_z[k] = iau_z;
                block.ib_u_x[k] = ibu_x;
                block.ib_u_y[k] = ibu_y;
                block.ib_u_z[k] = ibu_z;
            }

            block.t_inv_aa[k] = t_aa;
            block.t_inv_ab[k] = t_ab;
            block.t_inv_bb[k] = t_bb;
        }
    }
}

/// Apply scaled warm-start impulses for one [`WideContact1`] block against a
/// mutable [`SolverBody`] slice.
pub(super) fn warm_start_block(
    block: &mut WideContact1,
    bodies: &mut [SolverBody],
    warm_scale: f64,
) {
    #[cfg(debug_assertions)]
    debug_assert_block_disjoint(block, bodies);
    let mut g = GatheredVel::gather_slice(block, bodies);
    warm_start_lanes(block, &mut g, warm_scale);
    g.scatter_slice(block, bodies);
}

/// Apply scaled warm-start impulses for one [`WideContact1`] block through a
/// disjoint [`SyncMutPtr<SolverBody>`] pointer (for parallel graph-color passes).
///
/// # Safety
/// - Every active lane index in `block.pair[..block.lane_count]` must be in
///   bounds of the [`SolverBody`] slice backing `bodies`.
/// - All active dynamic body indices in `block` must be strictly disjoint from
///   every other active lane in `block` and from every concurrently executing
///   block or multi-point contact in the same parallel pass.
/// - Non-dynamic bodies referenced by `block` must not be mutated concurrently.
pub(super) unsafe fn warm_start_block_unchecked(
    block: &mut WideContact1,
    bodies: &SyncMutPtr<SolverBody>,
    warm_scale: f64,
) {
    // SAFETY: Caller guarantees bounds and disjoint dynamic bodies.
    let mut g = unsafe { GatheredVel::gather_ptr(block, bodies) };
    warm_start_lanes(block, &mut g, warm_scale);
    // SAFETY: Writes only to dynamic bodies owned exclusively by this block.
    unsafe { g.scatter_ptr(block, bodies) };
}

/// Execute one Box3D `TGS_Soft` contact iteration for a [`WideContact1`] block
/// against a mutable [`SolverBody`] slice.
pub(super) fn solve_block(
    block: &mut WideContact1,
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
) {
    #[cfg(debug_assertions)]
    debug_assert_block_disjoint(block, bodies);
    let mut g = GatheredSolve::gather_slice(block, bodies);
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let pairs = block.pair;
    solve_lanes(block, &mut g, inv_h, use_bias, |mask| {
        let mut ia = [Mat::ZERO; WIDE_LANES];
        let mut ib = [Mat::ZERO; WIDE_LANES];
        for k in 0..lanes {
            if mask[k] {
                let (ai, bi) = pairs[k];
                ia[k] = bodies[ai as usize].inv_inertia;
                ib[k] = bodies[bi as usize].inv_inertia;
            }
        }
        (ia, ib)
    });
    g.vel.scatter_slice(block, bodies);
}

/// Execute one Box3D `TGS_Soft` contact iteration for a [`WideContact1`] block
/// through a disjoint [`SyncMutPtr<SolverBody>`] pointer (for parallel
/// graph-color passes).
///
/// # Safety
/// - Every active lane index in `block.pair[..block.lane_count]` must be in
///   bounds of the [`SolverBody`] slice backing `bodies`.
/// - All active dynamic body indices in `block` must be strictly disjoint from
///   every other active lane in `block` and from every concurrently executing
///   block or multi-point contact in the same parallel pass.
/// - Non-dynamic bodies referenced by `block` must not be mutated concurrently.
pub(super) unsafe fn solve_block_unchecked(
    block: &mut WideContact1,
    bodies: &SyncMutPtr<SolverBody>,
    inv_h: f64,
    use_bias: bool,
) {
    // SAFETY: Caller guarantees bounds and disjoint dynamic bodies.
    let mut g = unsafe { GatheredSolve::gather_ptr(block, bodies) };
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let pairs = block.pair;
    solve_lanes(block, &mut g, inv_h, use_bias, |mask| {
        let mut ia = [Mat::ZERO; WIDE_LANES];
        let mut ib = [Mat::ZERO; WIDE_LANES];
        for k in 0..lanes {
            if mask[k] {
                let (ai, bi) = pairs[k];
                // SAFETY: Pure read of `inv_inertia` on disjoint dynamic or
                // read-only non-dynamic bodies within bounds.
                ia[k] = unsafe { (*bodies.add(ai as usize)).inv_inertia };
                ib[k] = unsafe { (*bodies.add(bi as usize)).inv_inertia };
            }
        }
        (ia, ib)
    });
    // SAFETY: Writes only to dynamic bodies owned exclusively by this block.
    unsafe { g.vel.scatter_ptr(block, bodies) };
}

/// Apply post-relaxation restitution for one [`WideContact1`] block against a
/// mutable [`SolverBody`] slice.
pub(super) fn apply_restitution_block(block: &mut WideContact1, bodies: &mut [SolverBody]) {
    if !has_restitution_candidate(block) {
        return;
    }
    #[cfg(debug_assertions)]
    debug_assert_block_disjoint(block, bodies);
    let mut g = GatheredVel::gather_slice(block, bodies);
    apply_restitution_lanes(block, &mut g);
    g.scatter_slice(block, bodies);
}

/// Apply post-relaxation restitution for one [`WideContact1`] block through a
/// disjoint [`SyncMutPtr<SolverBody>`] pointer.
///
/// # Safety
/// Same bounds and disjoint dynamic-body invariants as [`solve_block_unchecked`].
pub(super) unsafe fn apply_restitution_block_unchecked(
    block: &mut WideContact1,
    bodies: &SyncMutPtr<SolverBody>,
) {
    if !has_restitution_candidate(block) {
        return;
    }
    // SAFETY: Caller guarantees bounds and disjoint dynamic bodies.
    let mut g = unsafe { GatheredVel::gather_ptr(block, bodies) };
    apply_restitution_lanes(block, &mut g);
    // SAFETY: Writes only to dynamic bodies owned exclusively by this block.
    unsafe { g.scatter_ptr(block, bodies) };
}

/// Recompute normal and coupled 2x2 tangent Jacobians / effective masses for
/// all active lanes of `block` from current body orientations and world
/// inverse inertia tensors.
pub(super) fn refresh_jacobians_block(block: &mut WideContact1, bodies: &[SolverBody]) {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let mut mask = [false; WIDE_LANES];
    for m in mask.iter_mut().take(lanes) {
        *m = true;
    }
    refresh_jacobians_masked(block, bodies, mask);
}

/// Recompute Jacobians only for active lanes where at least one body has
/// non-zero angular velocity (`a.w != V::ZERO || b.w != V::ZERO`), matching
/// the post-drift relaxation refresh in `constraints.rs`.
pub(super) fn refresh_rotating_jacobians_block(block: &mut WideContact1, bodies: &[SolverBody]) {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    let mut mask = [false; WIDE_LANES];
    let mut any = false;
    for k in 0..lanes {
        let (ai, bi) = block.pair[k];
        if bodies[ai as usize].w != V::ZERO || bodies[bi as usize].w != V::ZERO {
            mask[k] = true;
            any = true;
        }
    }
    if any {
        refresh_jacobians_masked(block, bodies, mask);
    }
}

/// Accumulate this substep's solved normal impulses into per-tick event totals
/// for all lanes of `block`.
#[inline]
pub(super) fn record_substep_impulse_block(block: &mut WideContact1) {
    for k in 0..WIDE_LANES {
        block.accumulated_event_impulse[k] += block.normal_impulse[k];
    }
}

/// Run a scalar [`ContactConstraint`] method on a conflict-free body pair via
/// a local 2-body stack buffer so shared read-only static/kinematic bodies
/// never get aliased `&mut SolverBody` references across parallel threads.
///
/// # Safety
/// - `c.pair.0` and `c.pair.1` must be distinct and in bounds of `bodies`.
/// - Any dynamic body in `c.pair` must be uniquely owned by this call during
///   the parallel pass; non-dynamic bodies must not be mutated concurrently.
#[inline]
unsafe fn with_disjoint_contact_pair(
    c: &mut ContactConstraint,
    bodies: &SyncMutPtr<SolverBody>,
    f: impl FnOnce(&mut ContactConstraint, &mut [SolverBody]),
) {
    let orig_pair @ (ai, bi) = c.pair;
    // SAFETY: Shared read of distinct in-bounds slots; non-dynamic bodies are read-only.
    let mut local_bodies = unsafe { [*bodies.add(ai as usize), *bodies.add(bi as usize)] };
    c.pair = (0, 1);
    f(c, &mut local_bodies);
    c.pair = orig_pair;
    if local_bodies[0].dynamic {
        // SAFETY: Dynamic body `ai` is exclusively owned by this contact in the color.
        unsafe { *bodies.add(ai as usize) = local_bodies[0] };
    }
    if local_bodies[1].dynamic {
        // SAFETY: Dynamic body `bi` is exclusively owned by this contact in the color.
        unsafe { *bodies.add(bi as usize) = local_bodies[1] };
    }
}

/// Reusable per-graph-color contact batch.
///
/// Packs all single-point (`count == 1`) contacts of a conflict-free graph
/// color into contiguous 4-wide [`WideContact1`] SoA blocks, while retaining
/// multi-point (`2..=4`) contact indices in `multi` for direct scalar
/// `ContactConstraint` solving (also parallelizable within the color).
#[derive(Clone, Debug, Default)]
pub(super) struct WideColorBatch {
    /// Packed 4-wide SoA blocks for single-point contacts in this color.
    pub blocks: Vec<WideContact1>,
    /// Indices into the island's `contacts` slice for multi-point (`2..=4`)
    /// contacts in this color.
    pub multi: Vec<u32>,
}

/// Alias matching the design specification terminology.
pub(super) type WideContactBatch = WideColorBatch;

impl WideColorBatch {
    /// Construct an empty reusable color batch.
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Clear packed blocks and multi-point indices while retaining heap capacity.
    pub(super) fn clear(&mut self) {
        self.blocks.clear();
        self.multi.clear();
    }

    /// Returns `true` when this color contains neither wide blocks nor multi-point contacts.
    pub(super) fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.multi.is_empty()
    }

    /// Total number of active single-point contacts packed across `self.blocks`.
    pub(super) fn wide_contact_count(&self) -> usize {
        self.blocks.iter().map(|b| b.lane_count as usize).sum()
    }

    /// Total number of contacts (1-point wide + multi-point) in this color.
    pub(super) fn total_contact_count(&self) -> usize {
        self.wide_contact_count() + self.multi.len()
    }

    /// Pack a conflict-free color's contact indices into `self.blocks` (4-wide
    /// SoA blocks for `count == 1`) and `self.multi` (`count > 1`), reusing
    /// existing `Vec` allocations.
    pub(super) fn pack(&mut self, indices: &[u32], contacts: &[ContactConstraint]) {
        self.blocks.clear();
        self.multi.clear();

        let mut pending = [0u32; WIDE_LANES];
        let mut pending_len = 0usize;

        for &idx in indices {
            let count = contacts[idx as usize].count;
            if count == 1 {
                pending[pending_len] = idx;
                pending_len += 1;
                if pending_len == WIDE_LANES {
                    self.blocks
                        .push(WideContact1::from_contacts(&pending, contacts));
                    pending_len = 0;
                }
            } else if count > 1 {
                self.multi.push(idx);
            }
        }
        if pending_len > 0 {
            self.blocks
                .push(WideContact1::from_contacts(&pending[..pending_len], contacts));
        }
    }

    /// Write updated impulses, flags, and refreshed Jacobians from all packed
    /// [`WideContact1`] blocks back into their original [`ContactConstraint`]s.
    pub(super) fn unpack_back(&self, contacts: &mut [ContactConstraint]) {
        for block in &self.blocks {
            block.unpack_back(contacts);
        }
    }

    // ---------------------------------------------------------------------
    // Safe serial color operations (blocks + multi)
    // ---------------------------------------------------------------------

    /// Warm-start all packed 1-point blocks in this color serially.
    pub(super) fn warm_start_blocks(&mut self, bodies: &mut [SolverBody], warm_scale: f64) {
        for block in &mut self.blocks {
            warm_start_block(block, bodies, warm_scale);
        }
    }

    /// Warm-start all 1-point blocks and multi-point contacts in this color serially.
    pub(super) fn warm_start(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        warm_scale: f64,
    ) {
        self.warm_start_blocks(bodies, warm_scale);
        for &idx in &self.multi {
            contacts[idx as usize].warm_start(bodies, warm_scale);
        }
    }

    /// Solve one `TGS_Soft` iteration over all packed 1-point blocks serially.
    pub(super) fn solve_blocks(
        &mut self,
        bodies: &mut [SolverBody],
        inv_h: f64,
        use_bias: bool,
    ) {
        for block in &mut self.blocks {
            solve_block(block, bodies, inv_h, use_bias);
        }
    }

    /// Solve one `TGS_Soft` iteration over all 1-point blocks and multi-point
    /// contacts in this color serially.
    pub(super) fn solve(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        inv_h: f64,
        use_bias: bool,
    ) {
        self.solve_blocks(bodies, inv_h, use_bias);
        for &idx in &self.multi {
            contacts[idx as usize].solve(bodies, inv_h, use_bias);
        }
    }

    /// Apply post-relaxation restitution to all packed 1-point blocks serially.
    pub(super) fn apply_restitution_blocks(&mut self, bodies: &mut [SolverBody]) {
        for block in &mut self.blocks {
            apply_restitution_block(block, bodies);
        }
    }

    /// Apply post-relaxation restitution to all contacts in this color serially.
    pub(super) fn apply_restitution(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
    ) {
        self.apply_restitution_blocks(bodies);
        for &idx in &self.multi {
            contacts[idx as usize].apply_restitution(bodies);
        }
    }

    /// Refresh Jacobians for all packed 1-point blocks serially.
    pub(super) fn refresh_jacobians_blocks(&mut self, bodies: &[SolverBody]) {
        for block in &mut self.blocks {
            refresh_jacobians_block(block, bodies);
        }
    }

    /// Refresh Jacobians for all contacts in this color serially.
    pub(super) fn refresh_jacobians(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &[SolverBody],
    ) {
        self.refresh_jacobians_blocks(bodies);
        for &idx in &self.multi {
            let c = &mut contacts[idx as usize];
            let (ai, bi) = (c.pair.0 as usize, c.pair.1 as usize);
            c.refresh_jacobians(&bodies[ai], &bodies[bi]);
        }
    }

    /// Refresh Jacobians only for rotating pairs across packed 1-point blocks serially.
    pub(super) fn refresh_rotating_jacobians_blocks(&mut self, bodies: &[SolverBody]) {
        for block in &mut self.blocks {
            refresh_rotating_jacobians_block(block, bodies);
        }
    }

    /// Refresh Jacobians only for rotating pairs across all contacts in this color serially.
    pub(super) fn refresh_rotating_jacobians(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &[SolverBody],
    ) {
        self.refresh_rotating_jacobians_blocks(bodies);
        for &idx in &self.multi {
            let c = &mut contacts[idx as usize];
            let a = &bodies[c.pair.0 as usize];
            let b = &bodies[c.pair.1 as usize];
            if a.w != V::ZERO || b.w != V::ZERO {
                c.refresh_jacobians(a, b);
            }
        }
    }

    /// Accumulate substep normal impulses across all packed 1-point blocks.
    pub(super) fn record_substep_impulse_blocks(&mut self) {
        for block in &mut self.blocks {
            record_substep_impulse_block(block);
        }
    }

    /// Accumulate substep normal impulses across all contacts in this color.
    pub(super) fn record_substep_impulse(&mut self, contacts: &mut [ContactConstraint]) {
        self.record_substep_impulse_blocks();
        for &idx in &self.multi {
            contacts[idx as usize].record_substep_impulse();
        }
    }

    // ---------------------------------------------------------------------
    // Parallel conflict-free graph-color operations
    // ---------------------------------------------------------------------

    /// Refresh Jacobians across packed 1-point blocks in parallel (safe:
    /// `bodies` is immutable and blocks are disjoint mutable chunks).
    pub(super) fn refresh_jacobians_blocks_parallel(&mut self, bodies: &[SolverBody]) {
        par_for_each_mut_chunks(
            &mut self.blocks,
            WIDE_PARALLEL_THRESHOLD,
            WIDE_MIN_CHUNK,
            |_, chunk| {
                for block in chunk {
                    refresh_jacobians_block(block, bodies);
                }
            },
        );
    }

    /// Refresh Jacobians for rotating pairs across packed 1-point blocks in parallel.
    pub(super) fn refresh_rotating_jacobians_blocks_parallel(&mut self, bodies: &[SolverBody]) {
        par_for_each_mut_chunks(
            &mut self.blocks,
            WIDE_PARALLEL_THRESHOLD,
            WIDE_MIN_CHUNK,
            |_, chunk| {
                for block in chunk {
                    refresh_rotating_jacobians_block(block, bodies);
                }
            },
        );
    }

    /// Warm-start all packed 1-point blocks in this conflict-free color in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` must be strictly
    /// disjoint and within bounds of `bodies`.
    pub(super) unsafe fn warm_start_blocks_parallel(
        &mut self,
        bodies: &mut [SolverBody],
        warm_scale: f64,
    ) {
        let body_ptr = SyncMutPtr::new(bodies);
        par_for_each_mut_chunks(
            &mut self.blocks,
            WIDE_PARALLEL_THRESHOLD,
            WIDE_MIN_CHUNK,
            |_, chunk| {
                for block in chunk {
                    // SAFETY: Caller guarantees conflict-free dynamic body indices.
                    unsafe { warm_start_block_unchecked(block, &body_ptr, warm_scale) };
                }
            },
        );
    }

    /// Warm-start all 1-point blocks and multi-point contacts in this
    /// conflict-free color in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` and `self.multi`
    /// must be strictly disjoint and within bounds of `bodies`, and `self.multi`
    /// must contain unique in-bounds indices into `contacts`.
    pub(super) unsafe fn warm_start_parallel(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        warm_scale: f64,
    ) {
        #[cfg(debug_assertions)]
        debug_assert_color_disjoint(self, contacts, bodies);

        // SAFETY: Disjoint dynamic body invariant upheld by caller.
        unsafe { self.warm_start_blocks_parallel(bodies, warm_scale) };

        if !self.multi.is_empty() {
            let body_ptr = SyncMutPtr::new(bodies);
            let contact_ptr = SyncMutPtr::new(contacts);
            let multi = &self.multi;
            par_ranges(
                multi.len(),
                MULTI_PARALLEL_THRESHOLD,
                MULTI_MIN_CHUNK,
                |range| {
                    for &idx in &multi[range] {
                        // SAFETY: Unique contact index and disjoint dynamic bodies.
                        let c = unsafe { &mut *contact_ptr.add(idx as usize) };
                        unsafe {
                            with_disjoint_contact_pair(c, &body_ptr, |c, pair_bodies| {
                                c.warm_start(pair_bodies, warm_scale);
                            });
                        }
                    }
                },
            );
        }
    }

    /// Solve one `TGS_Soft` iteration across all packed 1-point blocks in this
    /// conflict-free color in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` must be strictly
    /// disjoint and within bounds of `bodies`.
    pub(super) unsafe fn solve_blocks_parallel(
        &mut self,
        bodies: &mut [SolverBody],
        inv_h: f64,
        use_bias: bool,
    ) {
        let body_ptr = SyncMutPtr::new(bodies);
        par_for_each_mut_chunks(
            &mut self.blocks,
            WIDE_PARALLEL_THRESHOLD,
            WIDE_MIN_CHUNK,
            |_, chunk| {
                for block in chunk {
                    // SAFETY: Caller guarantees conflict-free dynamic body indices.
                    unsafe { solve_block_unchecked(block, &body_ptr, inv_h, use_bias) };
                }
            },
        );
    }

    /// Solve one `TGS_Soft` iteration across all 1-point blocks and multi-point
    /// contacts in this conflict-free color in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` and `self.multi`
    /// must be strictly disjoint and within bounds of `bodies`, and `self.multi`
    /// must contain unique in-bounds indices into `contacts`.
    pub(super) unsafe fn solve_parallel(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        inv_h: f64,
        use_bias: bool,
    ) {
        #[cfg(debug_assertions)]
        debug_assert_color_disjoint(self, contacts, bodies);

        // SAFETY: Disjoint dynamic body invariant upheld by caller.
        unsafe { self.solve_blocks_parallel(bodies, inv_h, use_bias) };

        if !self.multi.is_empty() {
            let body_ptr = SyncMutPtr::new(bodies);
            let contact_ptr = SyncMutPtr::new(contacts);
            let multi = &self.multi;
            par_ranges(
                multi.len(),
                MULTI_PARALLEL_THRESHOLD,
                MULTI_MIN_CHUNK,
                |range| {
                    for &idx in &multi[range] {
                        // SAFETY: Unique contact index and disjoint dynamic bodies.
                        let c = unsafe { &mut *contact_ptr.add(idx as usize) };
                        unsafe {
                            with_disjoint_contact_pair(c, &body_ptr, |c, pair_bodies| {
                                c.solve(pair_bodies, inv_h, use_bias);
                            });
                        }
                    }
                },
            );
        }
    }

    /// Apply post-relaxation restitution across packed 1-point blocks in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` must be strictly
    /// disjoint and within bounds of `bodies`.
    pub(super) unsafe fn apply_restitution_blocks_parallel(&mut self, bodies: &mut [SolverBody]) {
        let body_ptr = SyncMutPtr::new(bodies);
        par_for_each_mut_chunks(
            &mut self.blocks,
            WIDE_PARALLEL_THRESHOLD,
            WIDE_MIN_CHUNK,
            |_, chunk| {
                for block in chunk {
                    // SAFETY: Caller guarantees conflict-free dynamic body indices.
                    unsafe { apply_restitution_block_unchecked(block, &body_ptr) };
                }
            },
        );
    }

    /// Apply post-relaxation restitution across all 1-point blocks and
    /// multi-point contacts in this conflict-free color in parallel.
    ///
    /// # Safety
    /// All active dynamic body indices across `self.blocks` and `self.multi`
    /// must be strictly disjoint and within bounds of `bodies`, and `self.multi`
    /// must contain unique in-bounds indices into `contacts`.
    pub(super) unsafe fn apply_restitution_parallel(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
    ) {
        #[cfg(debug_assertions)]
        debug_assert_color_disjoint(self, contacts, bodies);

        // SAFETY: Disjoint dynamic body invariant upheld by caller.
        unsafe { self.apply_restitution_blocks_parallel(bodies) };

        if !self.multi.is_empty() {
            let body_ptr = SyncMutPtr::new(bodies);
            let contact_ptr = SyncMutPtr::new(contacts);
            let multi = &self.multi;
            par_ranges(
                multi.len(),
                MULTI_PARALLEL_THRESHOLD,
                MULTI_MIN_CHUNK,
                |range| {
                    for &idx in &multi[range] {
                        // SAFETY: Unique contact index and disjoint dynamic bodies.
                        let c = unsafe { &mut *contact_ptr.add(idx as usize) };
                        unsafe {
                            with_disjoint_contact_pair(c, &body_ptr, |c, pair_bodies| {
                                c.apply_restitution(pair_bodies);
                            });
                        }
                    }
                },
            );
        }
    }

    /// Refresh Jacobians across all 1-point blocks and multi-point contacts in
    /// this color in parallel.
    ///
    /// # Safety
    /// `self.multi` must contain unique in-bounds indices into `contacts`, and
    /// all body indices must be in bounds of `bodies`.
    pub(super) unsafe fn refresh_jacobians_parallel(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &[SolverBody],
    ) {
        self.refresh_jacobians_blocks_parallel(bodies);

        if !self.multi.is_empty() {
            let contact_ptr = SyncMutPtr::new(contacts);
            let multi = &self.multi;
            par_ranges(
                multi.len(),
                MULTI_PARALLEL_THRESHOLD,
                MULTI_MIN_CHUNK,
                |range| {
                    for &idx in &multi[range] {
                        // SAFETY: Each `idx` in `multi` is unique and in bounds.
                        let c = unsafe { &mut *contact_ptr.add(idx as usize) };
                        let (ai, bi) = (c.pair.0 as usize, c.pair.1 as usize);
                        c.refresh_jacobians(&bodies[ai], &bodies[bi]);
                    }
                },
            );
        }
    }

    /// Refresh Jacobians for rotating pairs across all 1-point blocks and
    /// multi-point contacts in this color in parallel.
    ///
    /// # Safety
    /// `self.multi` must contain unique in-bounds indices into `contacts`, and
    /// all body indices must be in bounds of `bodies`.
    pub(super) unsafe fn refresh_rotating_jacobians_parallel(
        &mut self,
        contacts: &mut [ContactConstraint],
        bodies: &[SolverBody],
    ) {
        self.refresh_rotating_jacobians_blocks_parallel(bodies);

        if !self.multi.is_empty() {
            let contact_ptr = SyncMutPtr::new(contacts);
            let multi = &self.multi;
            par_ranges(
                multi.len(),
                MULTI_PARALLEL_THRESHOLD,
                MULTI_MIN_CHUNK,
                |range| {
                    for &idx in &multi[range] {
                        // SAFETY: Each `idx` in `multi` is unique and in bounds.
                        let c = unsafe { &mut *contact_ptr.add(idx as usize) };
                        let a = &bodies[c.pair.0 as usize];
                        let b = &bodies[c.pair.1 as usize];
                        if a.w != V::ZERO || b.w != V::ZERO {
                            c.refresh_jacobians(a, b);
                        }
                    }
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parallel::with_threads;
    use crate::physics::geometry::{Contact, Feature};

    /// Deterministic xorshift64* PRNG for repeatable diverse test scenarios.
    struct Rng(u64);

    impl Rng {
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn f64_unit(&mut self) -> f64 {
            // 53-bit uniform in [0, 1)
            ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
        }

        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.f64_unit()
        }

        fn unit_vec(&mut self) -> V {
            loop {
                let v = dvec3(
                    self.range(-1.0, 1.0),
                    self.range(-1.0, 1.0),
                    self.range(-1.0, 1.0),
                );
                let l2 = v.length_squared();
                if l2 > 0.05 {
                    return v / l2.sqrt();
                }
            }
        }

        fn quat(&mut self) -> Q {
            let axis = self.unit_vec();
            let angle = self.range(-std::f64::consts::PI, std::f64::consts::PI);
            Q::from_axis_angle(axis, angle).normalize()
        }
    }

    fn world_inv_inertia(q: Q, local_inv: V, plane: Option<Plane>) -> Mat {
        if local_inv == V::ZERO {
            Mat::ZERO
        } else if plane.is_some() {
            Mat::from_diagonal(local_inv)
        } else {
            let r = Mat::from_quat(q);
            r * Mat::from_diagonal(local_inv) * r.transpose()
        }
    }

    fn make_dynamic_body(
        global: u32,
        pos: V,
        q: Q,
        v: V,
        w: V,
        mass: f64,
        local_inv_inertia: V,
        com: V,
        plane: Option<Plane>,
        sleeping: bool,
    ) -> (SolverBody, V) {
        let inv_inertia = world_inv_inertia(q, local_inv_inertia, plane);
        let sb = SolverBody {
            v,
            w,
            dp: V::ZERO,
            p0: pos,
            q,
            q0: q,
            mass_inv: 1.0 / mass,
            inv_inertia,
            com,
            plane,
            up: V::Y,
            global,
            dynamic: true,
            sleeping,
            woken: false,
        };
        (sb, local_inv_inertia)
    }

    fn make_static_body(
        global: u32,
        pos: V,
        q: Q,
        v: V,
        w: V,
        plane: Option<Plane>,
    ) -> (SolverBody, V) {
        let sb = SolverBody {
            v,
            w,
            dp: V::ZERO,
            p0: pos,
            q,
            q0: q,
            mass_inv: 0.0,
            inv_inertia: Mat::ZERO,
            com: V::ZERO,
            plane,
            up: V::Y,
            global,
            dynamic: false,
            sleeping: false,
            woken: false,
        };
        (sb, V::ZERO)
    }

    fn assert_vec_bits_eq(actual: V, expected: V, ctx: &str) {
        assert_eq!(
            [actual.x.to_bits(), actual.y.to_bits(), actual.z.to_bits()],
            [
                expected.x.to_bits(),
                expected.y.to_bits(),
                expected.z.to_bits()
            ],
            "{ctx}: actual={actual:?} expected={expected:?}"
        );
    }

    fn assert_body_bits_eq(actual: &SolverBody, expected: &SolverBody, idx: usize) {
        assert_vec_bits_eq(actual.v, expected.v, &format!("body[{idx}].v"));
        assert_vec_bits_eq(actual.w, expected.w, &format!("body[{idx}].w"));
        assert_vec_bits_eq(actual.dp, expected.dp, &format!("body[{idx}].dp"));
        assert_eq!(
            [
                actual.q.x.to_bits(),
                actual.q.y.to_bits(),
                actual.q.z.to_bits(),
                actual.q.w.to_bits(),
            ],
            [
                expected.q.x.to_bits(),
                expected.q.y.to_bits(),
                expected.q.z.to_bits(),
                expected.q.w.to_bits(),
            ],
            "body[{idx}].q diverged"
        );
        assert_eq!(
            actual.woken, expected.woken,
            "body[{idx}].woken diverged"
        );
    }

    fn assert_contact_bits_eq(
        actual: &ContactConstraint,
        expected: &ContactConstraint,
        idx: usize,
    ) {
        assert_eq!(actual.count, expected.count, "contact[{idx}].count");
        for p in 0..expected.count {
            let a = &actual.points[p];
            let e = &expected.points[p];
            assert_eq!(
                a.normal_impulse.to_bits(),
                e.normal_impulse.to_bits(),
                "contact[{idx}].pt[{p}].normal_impulse: {} vs {}",
                a.normal_impulse,
                e.normal_impulse
            );
            assert_eq!(
                [
                    a.tangent_impulse[0].to_bits(),
                    a.tangent_impulse[1].to_bits()
                ],
                [
                    e.tangent_impulse[0].to_bits(),
                    e.tangent_impulse[1].to_bits()
                ],
                "contact[{idx}].pt[{p}].tangent_impulse: {:?} vs {:?}",
                a.tangent_impulse,
                e.tangent_impulse
            );
            assert_eq!(
                a.twist_impulse.to_bits(),
                e.twist_impulse.to_bits(),
                "contact[{idx}].pt[{p}].twist_impulse: {} vs {}",
                a.twist_impulse,
                e.twist_impulse
            );
            assert_eq!(
                [a.roll_impulse[0].to_bits(), a.roll_impulse[1].to_bits()],
                [e.roll_impulse[0].to_bits(), e.roll_impulse[1].to_bits()],
                "contact[{idx}].pt[{p}].roll_impulse: {:?} vs {:?}",
                a.roll_impulse,
                e.roll_impulse
            );
            assert_eq!(
                a.accumulated_event_impulse.to_bits(),
                e.accumulated_event_impulse.to_bits(),
                "contact[{idx}].pt[{p}].accumulated_event_impulse: {} vs {}",
                a.accumulated_event_impulse,
                e.accumulated_event_impulse
            );
            assert_eq!(a.bounced, e.bounced, "contact[{idx}].pt[{p}].bounced");
            assert_eq!(a.touched, e.touched, "contact[{idx}].pt[{p}].touched");
            assert_vec_bits_eq(a.ra_n, e.ra_n, &format!("contact[{idx}].pt[{p}].ra_n"));
            assert_vec_bits_eq(a.rb_n, e.rb_n, &format!("contact[{idx}].pt[{p}].rb_n"));
            assert_vec_bits_eq(a.ia_n, e.ia_n, &format!("contact[{idx}].pt[{p}].ia_n"));
            assert_vec_bits_eq(a.ib_n, e.ib_n, &format!("contact[{idx}].pt[{p}].ib_n"));
            assert_eq!(
                a.normal_mass.to_bits(),
                e.normal_mass.to_bits(),
                "contact[{idx}].pt[{p}].normal_mass"
            );
            assert_vec_bits_eq(a.ra_t, e.ra_t, &format!("contact[{idx}].pt[{p}].ra_t"));
            assert_vec_bits_eq(a.rb_t, e.rb_t, &format!("contact[{idx}].pt[{p}].rb_t"));
            assert_vec_bits_eq(a.ia_t, e.ia_t, &format!("contact[{idx}].pt[{p}].ia_t"));
            assert_vec_bits_eq(a.ib_t, e.ib_t, &format!("contact[{idx}].pt[{p}].ib_t"));
            assert_vec_bits_eq(a.ra_u, e.ra_u, &format!("contact[{idx}].pt[{p}].ra_u"));
            assert_vec_bits_eq(a.rb_u, e.rb_u, &format!("contact[{idx}].pt[{p}].rb_u"));
            assert_vec_bits_eq(a.ia_u, e.ia_u, &format!("contact[{idx}].pt[{p}].ia_u"));
            assert_vec_bits_eq(a.ib_u, e.ib_u, &format!("contact[{idx}].pt[{p}].ib_u"));
            assert_eq!(
                [
                    a.tangent_inv[0].to_bits(),
                    a.tangent_inv[1].to_bits(),
                    a.tangent_inv[2].to_bits(),
                ],
                [
                    e.tangent_inv[0].to_bits(),
                    e.tangent_inv[1].to_bits(),
                    e.tangent_inv[2].to_bits(),
                ],
                "contact[{idx}].pt[{p}].tangent_inv"
            );
        }
    }

    /// Build a rich conflict-free scenario with `count` diverse 1-point
    /// contacts (every dynamic body appears in at most one contact; static
    /// floor is intentionally shared across multiple contacts to verify
    /// read-only static body sharing).
    fn build_diverse_1pt_scene(
        count: usize,
        reserve_canary_body_zero: bool,
        seed: u64,
    ) -> (Vec<SolverBody>, Vec<V>, Vec<ContactConstraint>) {
        let mut rng = Rng(seed);
        let mut bodies: Vec<SolverBody> = Vec::new();
        let mut local_invs: Vec<V> = Vec::new();
        let mut contacts: Vec<ContactConstraint> = Vec::new();
        let h = 1.0 / 240.0;

        if reserve_canary_body_zero {
            let (mut sb, li) = make_dynamic_body(
                0,
                dvec3(12.34, -56.78, 90.12),
                Q::from_axis_angle(dvec3(1.0, 2.0, 3.0).normalize(), 0.77),
                dvec3(-0.0, 4.25, -9.5),
                dvec3(1.5, -0.0, 2.75),
                3.5,
                dvec3(0.4, 0.7, 0.9),
                dvec3(0.1, -0.05, 0.02),
                None,
                false,
            );
            sb.woken = false;
            bodies.push(sb);
            local_invs.push(li);
        }

        // Shared static floor body (referenced by many contacts simultaneously).
        let floor_idx = bodies.len() as u32;
        let (floor_sb, floor_li) =
            make_static_body(floor_idx, dvec3(0.0, -0.5, 0.0), Q::IDENTITY, V::ZERO, V::ZERO, None);
        bodies.push(floor_sb);
        local_invs.push(floor_li);

        // Shared planar XY static floor.
        let floor_xy_idx = bodies.len() as u32;
        let (floor_xy_sb, floor_xy_li) = make_static_body(
            floor_xy_idx,
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            V::ZERO,
            V::ZERO,
            Some(Plane::Xy),
        );
        bodies.push(floor_xy_sb);
        local_invs.push(floor_xy_li);

        for i in 0..count {
            let kind = i % 16;
            let plane = match kind {
                8 | 9 => Some(Plane::Xy),
                10 => Some(Plane::Xz),
                _ => None,
            };

            let (pair, n, p, gap, friction, restitution, seed_jn, seed_jt, preset_bounced) =
                match kind {
                    // 0: Deeply penetrating dynamic-dynamic with off-center CoM & high spin
                    0 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 1.0, 0.0),
                            rng.quat(),
                            dvec3(rng.range(-2.0, 2.0), -3.5, rng.range(-2.0, 2.0)),
                            dvec3(rng.range(-5.0, 5.0), rng.range(-5.0, 5.0), rng.range(-5.0, 5.0)),
                            2.5,
                            dvec3(1.2, 0.8, 1.5),
                            dvec3(0.15, -0.08, 0.06),
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_dynamic_body(
                            bi,
                            dvec3(0.0, 0.0, 0.0),
                            rng.quat(),
                            dvec3(rng.range(-1.5, 1.5), 1.2, rng.range(-1.5, 1.5)),
                            dvec3(rng.range(-4.0, 4.0), rng.range(-4.0, 4.0), rng.range(-4.0, 4.0)),
                            1.8,
                            dvec3(0.9, 1.4, 1.1),
                            dvec3(-0.1, 0.07, -0.04),
                            None,
                            false,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (ai, bi),
                            rng.unit_vec(),
                            dvec3(0.1, 0.5, -0.05),
                            -0.012,
                            0.85,
                            0.0,
                            0.6,
                            [0.2, -0.15],
                            false,
                        )
                    }
                    // 1: Resting on shared static floor (within slop) with twist + roll
                    1 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            rng.quat(),
                            dvec3(0.8, -0.05, -0.6),
                            dvec3(1.5, 3.2, -2.1),
                            1.0,
                            dvec3(2.5, 2.5, 2.5),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            dvec3(0.0, 0.0, 0.0),
                            -0.00002,
                            0.9,
                            0.0,
                            0.04,
                            [0.01, -0.015],
                            false,
                        )
                    }
                    // 2: Speculative contact catching a fast approaching sphere
                    2 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.515, 0.0),
                            Q::IDENTITY,
                            dvec3(0.5, -12.0, -0.3),
                            dvec3(0.2, 0.4, -0.5),
                            1.5,
                            dvec3(1.8, 1.8, 1.8),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            dvec3(0.0, 0.0075, 0.0),
                            0.015,
                            0.6,
                            0.0,
                            0.0,
                            [0.0, 0.0],
                            false,
                        )
                    }
                    // 3: Speculative near-miss (gap > 0, gentle closing, never reaches surface)
                    3 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.518, 0.0),
                            Q::IDENTITY,
                            dvec3(0.1, -0.05, 0.0),
                            V::ZERO,
                            1.0,
                            dvec3(2.0, 2.0, 2.0),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            dvec3(0.0, 0.009, 0.0),
                            0.018,
                            0.5,
                            0.0,
                            0.0,
                            [0.0, 0.0],
                            false,
                        )
                    }
                    // 4: Zero-friction bouncing sphere (triggers restitution)
                    4 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            Q::IDENTITY,
                            dvec3(1.0, -8.5, -0.5),
                            dvec3(0.3, -0.4, 0.5),
                            2.0,
                            dvec3(1.5, 1.5, 1.5),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            dvec3(0.0, 0.0, 0.0),
                            -0.002,
                            0.0,
                            0.75,
                            0.0,
                            [0.0, 0.0],
                            false,
                        )
                    }
                    // 5: High-friction + high-restitution dynamic-dynamic oblique collision
                    5 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.5, 0.5, 0.0),
                            rng.quat(),
                            dvec3(-4.0, -3.0, 1.5),
                            dvec3(2.0, -1.5, 3.0),
                            3.0,
                            dvec3(0.7, 1.1, 0.9),
                            dvec3(0.05, 0.05, -0.05),
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_dynamic_body(
                            bi,
                            dvec3(-0.5, 0.2, 0.1),
                            rng.quat(),
                            dvec3(3.0, 2.0, -1.0),
                            dvec3(-1.0, 2.5, -2.0),
                            1.2,
                            dvec3(1.6, 1.3, 1.9),
                            dvec3(-0.04, 0.06, 0.03),
                            None,
                            false,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (ai, bi),
                            dvec3(1.0, 0.3, -0.1).normalize(),
                            dvec3(0.0, 0.35, 0.05),
                            -0.005,
                            1.4,
                            0.9,
                            0.25,
                            [-0.1, 0.18],
                            false,
                        )
                    }
                    // 6: Reversed pair (static first, dynamic second)
                    6 => {
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_dynamic_body(
                            bi,
                            dvec3(0.0, 0.5, 0.0),
                            rng.quat(),
                            dvec3(-1.2, -2.4, 0.9),
                            dvec3(0.8, -2.0, 1.1),
                            1.4,
                            dvec3(2.0, 1.5, 1.0),
                            dvec3(0.0, -0.1, 0.05),
                            None,
                            false,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (floor_idx, bi),
                            -V::Y,
                            dvec3(0.0, 0.0, 0.0),
                            -0.003,
                            0.7,
                            0.4,
                            0.15,
                            [0.08, -0.04],
                            false,
                        )
                    }
                    // 7: Liftoff with lingering warm-start normal + tangent impulses
                    7 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            Q::IDENTITY,
                            dvec3(0.2, 6.0, -0.3),
                            dvec3(0.1, -0.2, 0.15),
                            1.0,
                            dvec3(2.5, 2.5, 2.5),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            V::ZERO,
                            0.0,
                            0.8,
                            0.0,
                            1.2,
                            [0.45, -0.35],
                            false,
                        )
                    }
                    // 8: Planar XY dynamic vs static floor
                    8 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            Q::from_rotation_z(0.35),
                            dvec3(2.5, -3.0, 0.0),
                            dvec3(0.0, 0.0, 4.0),
                            2.0,
                            dvec3(0.0, 0.0, 1.8),
                            dvec3(0.1, 0.05, 0.0),
                            plane,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_xy_idx),
                            V::Y,
                            dvec3(0.1, 0.0, 0.0),
                            -0.004,
                            0.65,
                            0.5,
                            0.3,
                            [0.12, 0.0],
                            false,
                        )
                    }
                    // 9: Planar XY dynamic vs dynamic
                    9 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.4, 0.4, 0.0),
                            Q::from_rotation_z(-0.2),
                            dvec3(-2.0, -1.5, 0.0),
                            dvec3(0.0, 0.0, -2.5),
                            1.5,
                            dvec3(0.0, 0.0, 2.2),
                            V::ZERO,
                            plane,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_dynamic_body(
                            bi,
                            dvec3(-0.4, -0.2, 0.0),
                            Q::from_rotation_z(0.5),
                            dvec3(1.5, 1.0, 0.0),
                            dvec3(0.0, 0.0, 1.8),
                            2.5,
                            dvec3(0.0, 0.0, 1.1),
                            V::ZERO,
                            plane,
                            false,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (ai, bi),
                            dvec3(0.8, 0.6, 0.0).normalize(),
                            dvec3(0.0, 0.1, 0.0),
                            -0.006,
                            0.75,
                            0.3,
                            0.2,
                            [-0.08, 0.0],
                            false,
                        )
                    }
                    // 10: Planar XZ dynamic vs dynamic
                    10 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.5, 0.0, 0.2),
                            Q::from_rotation_y(0.4),
                            dvec3(-1.8, 0.0, 0.9),
                            dvec3(0.0, 3.1, 0.0),
                            1.2,
                            dvec3(0.0, 1.7, 0.0),
                            V::ZERO,
                            plane,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_dynamic_body(
                            bi,
                            dvec3(-0.5, 0.0, -0.2),
                            Q::from_rotation_y(-0.3),
                            dvec3(1.2, 0.0, -1.4),
                            dvec3(0.0, -2.0, 0.0),
                            1.9,
                            dvec3(0.0, 1.3, 0.0),
                            V::ZERO,
                            plane,
                            false,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (ai, bi),
                            dvec3(0.9, 0.0, 0.4).normalize(),
                            V::ZERO,
                            -0.002,
                            0.55,
                            0.6,
                            0.1,
                            [0.04, 0.0],
                            false,
                        )
                    }
                    // 11: Rotation-locked dynamic body (`inv_inertia == Mat::ZERO`)
                    11 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            Q::IDENTITY,
                            dvec3(3.0, -2.0, -1.5),
                            V::ZERO,
                            2.0,
                            V::ZERO,
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            V::ZERO,
                            -0.008,
                            0.6,
                            0.0,
                            0.2,
                            [0.05, -0.05],
                            false,
                        )
                    }
                    // 12: Moving kinematic partner vs dynamic body
                    12 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            rng.quat(),
                            dvec3(0.0, -0.5, 0.0),
                            dvec3(0.5, -0.3, 0.2),
                            1.0,
                            dvec3(2.0, 2.0, 2.0),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        let bi = bodies.len() as u32;
                        let (b, lb) = make_static_body(
                            bi,
                            dvec3(0.0, -0.5, 0.0),
                            Q::IDENTITY,
                            dvec3(2.5, 0.4, -1.0),
                            dvec3(0.0, 1.5, 0.0),
                            None,
                        );
                        bodies.push(b);
                        local_invs.push(lb);
                        (
                            (ai, bi),
                            V::Y,
                            V::ZERO,
                            -0.001,
                            0.8,
                            0.2,
                            0.1,
                            [0.05, -0.02],
                            false,
                        )
                    }
                    // 13: Sleeping dynamic body resting on static floor (dormant pair)
                    13 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            Q::IDENTITY,
                            V::ZERO,
                            V::ZERO,
                            1.0,
                            dvec3(2.5, 2.5, 2.5),
                            V::ZERO,
                            None,
                            true,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            V::ZERO,
                            0.0,
                            0.6,
                            0.0,
                            0.08,
                            [0.02, -0.01],
                            false,
                        )
                    }
                    // 14: Already-bounced contact (tests `bounced` flag in warm_start & restitution)
                    14 => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5, 0.0),
                            rng.quat(),
                            dvec3(1.0, -3.0, 0.5),
                            dvec3(-0.7, 1.3, 0.9),
                            1.6,
                            dvec3(1.4, 1.6, 1.2),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            V::ZERO,
                            -0.003,
                            0.5,
                            0.8,
                            0.3,
                            [0.1, 0.05],
                            true,
                        )
                    }
                    // 15: Speculative contact right inside `MARGIN` (`0 < gap <= MARGIN`)
                    _ => {
                        let ai = bodies.len() as u32;
                        let (a, la) = make_dynamic_body(
                            ai,
                            dvec3(0.0, 0.5 + 0.5 * MARGIN, 0.0),
                            rng.quat(),
                            dvec3(0.4, 0.02, -0.2),
                            dvec3(0.1, -0.1, 0.2),
                            1.3,
                            dvec3(2.1, 1.9, 2.3),
                            V::ZERO,
                            None,
                            false,
                        );
                        bodies.push(a);
                        local_invs.push(la);
                        (
                            (ai, floor_idx),
                            V::Y,
                            dvec3(0.0, 0.25 * MARGIN, 0.0),
                            0.5 * MARGIN,
                            0.7,
                            0.0,
                            0.0,
                            [0.0, 0.0],
                            false,
                        )
                    }
                };

            let c_arr = [Contact { p, n, gap }];
            let f_arr = [Feature::NONE];
            let mut cc = ContactConstraint::prepare_contacts(
                pair,
                (pair.0 as usize, pair.1 as usize),
                i as u32,
                &bodies[pair.0 as usize],
                &bodies[pair.1 as usize],
                &c_arr,
                &f_arr,
                friction,
                restitution,
                50.0,
                10.0,
                3.0,
                SLOP,
                h,
                None,
            );
            cc.points[0].normal_impulse = seed_jn;
            cc.points[0].tangent_impulse = seed_jt;
            cc.points[0].bounced = preset_bounced;
            contacts.push(cc);
        }

        (bodies, local_invs, contacts)
    }

    fn integrate_substep(bodies: &mut [SolverBody], local_invs: &[V], h: f64) {
        for (b, &loc_inv) in bodies.iter_mut().zip(local_invs.iter()) {
            if b.dynamic && !b.sleeping {
                b.dp += b.v * h;
                if b.w != V::ZERO {
                    b.q = (Q::from_scaled_axis(b.w * h) * b.q).normalize();
                    b.inv_inertia = world_inv_inertia(b.q, loc_inv, b.plane);
                }
            } else if !b.dynamic && (b.v != V::ZERO || b.w != V::ZERO) {
                b.dp += b.v * h;
                if b.w != V::ZERO {
                    b.q = (Q::from_scaled_axis(b.w * h) * b.q).normalize();
                }
            }
        }
    }

    fn run_scalar_substeps(
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        local_invs: &[V],
        h: f64,
    ) {
        let inv_h = 1.0 / h;
        for s in 0..2 {
            if s > 0 {
                for c in contacts.iter_mut() {
                    let (ai, bi) = (c.pair.0 as usize, c.pair.1 as usize);
                    c.refresh_jacobians(&bodies[ai], &bodies[bi]);
                }
            }
            let warm_scale = if s == 0 { 1.0 } else { 0.95 };
            for c in contacts.iter_mut() {
                c.warm_start(bodies, warm_scale);
            }
            for _ in 0..3 {
                for c in contacts.iter_mut() {
                    c.solve(bodies, inv_h, true);
                }
            }
            integrate_substep(bodies, local_invs, h);
            if s == 0 {
                for c in contacts.iter_mut() {
                    let (ai, bi) = (c.pair.0 as usize, c.pair.1 as usize);
                    c.refresh_jacobians(&bodies[ai], &bodies[bi]);
                }
            } else {
                for c in contacts.iter_mut() {
                    let a = &bodies[c.pair.0 as usize];
                    let b = &bodies[c.pair.1 as usize];
                    if a.w != V::ZERO || b.w != V::ZERO {
                        c.refresh_jacobians(a, b);
                    }
                }
            }
            for c in contacts.iter_mut() {
                c.solve(bodies, inv_h, false);
            }
            for c in contacts.iter_mut() {
                c.apply_restitution(bodies);
            }
            for c in contacts.iter_mut() {
                c.record_substep_impulse();
            }
        }
    }

    fn run_wide_substeps(
        batch: &mut WideColorBatch,
        contacts: &mut [ContactConstraint],
        bodies: &mut [SolverBody],
        local_invs: &[V],
        h: f64,
        parallel: bool,
    ) {
        let inv_h = 1.0 / h;
        for s in 0..2 {
            if s > 0 {
                if parallel {
                    // SAFETY: Test constructs strictly conflict-free colors.
                    unsafe { batch.refresh_jacobians_parallel(contacts, bodies) };
                } else {
                    batch.refresh_jacobians(contacts, bodies);
                }
            }
            let warm_scale = if s == 0 { 1.0 } else { 0.95 };
            if parallel {
                // SAFETY: Test constructs strictly conflict-free colors.
                unsafe { batch.warm_start_parallel(contacts, bodies, warm_scale) };
            } else {
                batch.warm_start(contacts, bodies, warm_scale);
            }
            for _ in 0..3 {
                if parallel {
                    // SAFETY: Test constructs strictly conflict-free colors.
                    unsafe { batch.solve_parallel(contacts, bodies, inv_h, true) };
                } else {
                    batch.solve(contacts, bodies, inv_h, true);
                }
            }
            integrate_substep(bodies, local_invs, h);
            if s == 0 {
                if parallel {
                    // SAFETY: Test constructs strictly conflict-free colors.
                    unsafe { batch.refresh_jacobians_parallel(contacts, bodies) };
                } else {
                    batch.refresh_jacobians(contacts, bodies);
                }
            } else if parallel {
                // SAFETY: Test constructs strictly conflict-free colors.
                unsafe { batch.refresh_rotating_jacobians_parallel(contacts, bodies) };
            } else {
                batch.refresh_rotating_jacobians(contacts, bodies);
            }
            if parallel {
                // SAFETY: Test constructs strictly conflict-free colors.
                unsafe { batch.solve_parallel(contacts, bodies, inv_h, false) };
                unsafe { batch.apply_restitution_parallel(contacts, bodies) };
            } else {
                batch.solve(contacts, bodies, inv_h, false);
                batch.apply_restitution(contacts, bodies);
            }
            batch.record_substep_impulse(contacts);
        }
        batch.unpack_back(contacts);
    }

    #[test]
    fn wide_contact1_matches_scalar_contact_constraint_bit_for_bit() {
        let h = 1.0 / 240.0;
        let (bodies_init, local_invs, contacts_init) = build_diverse_1pt_scene(64, false, 0xCAFE_BABE_1234_5678);
        assert_eq!(contacts_init.len(), 64);

        // 1. Scalar reference solve
        let mut scalar_bodies = bodies_init.clone();
        let mut scalar_contacts = contacts_init.clone();
        run_scalar_substeps(&mut scalar_contacts, &mut scalar_bodies, &local_invs, h);

        // 2. WideColorBatch serial solve
        let mut wide_bodies = bodies_init;
        let mut wide_contacts = contacts_init;
        let indices: Vec<u32> = (0..wide_contacts.len() as u32).collect();
        let mut batch = WideColorBatch::new();
        batch.pack(&indices, &wide_contacts);
        assert_eq!(batch.blocks.len(), 16);
        assert!(batch.multi.is_empty());
        assert_eq!(batch.wide_contact_count(), 64);

        run_wide_substeps(&mut batch, &mut wide_contacts, &mut wide_bodies, &local_invs, h, false);

        for (i, (w, s)) in wide_bodies.iter().zip(scalar_bodies.iter()).enumerate() {
            assert_body_bits_eq(w, s, i);
        }
        for (i, (w, s)) in wide_contacts.iter().zip(scalar_contacts.iter()).enumerate() {
            assert_contact_bits_eq(w, s, i);
            assert_eq!(w.any_touched(), s.any_touched(), "contact[{i}].any_touched");
            assert_eq!(
                w.total_event_impulse().to_bits(),
                s.total_event_impulse().to_bits(),
                "contact[{i}].total_event_impulse"
            );
            let w_deep = w.deepest_touched(&wide_bodies);
            let s_deep = s.deepest_touched(&scalar_bodies);
            assert_eq!(w_deep.is_some(), s_deep.is_some(), "contact[{i}].deepest_touched");
            if let (Some(wd), Some(sd)) = (w_deep, s_deep) {
                assert_vec_bits_eq(wd.p, sd.p, &format!("contact[{i}].deepest.p"));
                assert_vec_bits_eq(wd.n, sd.n, &format!("contact[{i}].deepest.n"));
                assert_eq!(wd.gap.to_bits(), sd.gap.to_bits(), "contact[{i}].deepest.gap");
            }
            let (ai, bi) = (w.pair.0 as usize, w.pair.1 as usize);
            let w_exp = w.export_manifold("a", "b", &wide_bodies[ai], &wide_bodies[bi]);
            let s_exp = s.export_manifold("a", "b", &scalar_bodies[ai], &scalar_bodies[bi]);
            assert_eq!(w_exp, s_exp, "contact[{i}].export_manifold");

            let mut w_sup = Vec::new();
            let mut s_sup = Vec::new();
            w.check_supports(&wide_bodies, |who, by, n| w_sup.push((who, by, n)));
            s.check_supports(&scalar_bodies, |who, by, n| s_sup.push((who, by, n)));
            assert_eq!(w_sup.len(), s_sup.len(), "contact[{i}].check_supports len");
            for (ws, ss) in w_sup.iter().zip(s_sup.iter()) {
                assert_eq!(ws.0, ss.0);
                assert_eq!(ws.1, ss.1);
                assert_vec_bits_eq(ws.2, ss.2, &format!("contact[{i}].support.n"));
            }
        }
    }

    #[test]
    fn partial_tail_block_1_2_3_lanes_are_exact() {
        let h = 1.0 / 240.0;

        for lane_count in [1usize, 2, 3] {
            let (bodies_init, local_invs, contacts_init) =
                build_diverse_1pt_scene(lane_count, true, 0xDEAD_BEEF_0000 + lane_count as u64);
            let canary_before = bodies_init[0];

            // Scalar baseline
            let mut scalar_bodies = bodies_init.clone();
            let mut scalar_contacts = contacts_init.clone();
            run_scalar_substeps(&mut scalar_contacts, &mut scalar_bodies, &local_invs, h);

            // Wide serial + parallel check
            for parallel in [false, true] {
                let mut wide_bodies = bodies_init.clone();
                let mut wide_contacts = contacts_init.clone();
                let indices: Vec<u32> = (0..lane_count as u32).collect();
                let mut batch = WideColorBatch::new();
                batch.pack(&indices, &wide_contacts);

                assert_eq!(batch.blocks.len(), 1);
                let blk = &batch.blocks[0];
                assert_eq!(blk.lane_count as usize, lane_count);
                assert_eq!(blk.active_mask, (1u8 << lane_count) - 1);
                for tail in lane_count..WIDE_LANES {
                    assert_eq!(blk.pair[tail], (0, 0));
                    assert_eq!(blk.contact_index[tail], u32::MAX);
                    assert_eq!(blk.normal_mass[tail].to_bits(), 0.0f64.to_bits());
                }

                with_threads(4, || {
                    run_wide_substeps(
                        &mut batch,
                        &mut wide_contacts,
                        &mut wide_bodies,
                        &local_invs,
                        h,
                        parallel,
                    );
                });

                // Canary body 0 must never be touched by any contact solver pass
                // (its velocity, angular velocity, and woken flag stay bit-identical,
                // including `-0.0` sign bits!).
                assert_vec_bits_eq(
                    wide_bodies[0].v,
                    canary_before.v,
                    "canary body[0].v must be untouched",
                );
                assert_vec_bits_eq(
                    wide_bodies[0].w,
                    canary_before.w,
                    "canary body[0].w must be untouched",
                );
                assert!(!wide_bodies[0].woken, "canary body[0].woken must stay false");

                for (i, (w, s)) in wide_bodies.iter().zip(scalar_bodies.iter()).enumerate() {
                    assert_body_bits_eq(w, s, i);
                }
                for (i, (w, s)) in wide_contacts.iter().zip(scalar_contacts.iter()).enumerate() {
                    assert_contact_bits_eq(w, s, i);
                }
            }

            // Also verify direct solver-only calls (without integration) leave
            // every single field of canary body 0 bit-for-bit untouched.
            let mut solo_bodies = bodies_init;
            let mut solo_contacts = contacts_init;
            let indices: Vec<u32> = (0..lane_count as u32).collect();
            let mut solo_batch = WideColorBatch::new();
            solo_batch.pack(&indices, &solo_contacts);
            let inv_h = 1.0 / h;
            solo_batch.warm_start(&mut solo_contacts, &mut solo_bodies, 1.0);
            solo_batch.solve(&mut solo_contacts, &mut solo_bodies, inv_h, true);
            solo_batch.refresh_jacobians(&mut solo_contacts, &solo_bodies);
            solo_batch.solve(&mut solo_contacts, &mut solo_bodies, inv_h, false);
            solo_batch.apply_restitution(&mut solo_contacts, &mut solo_bodies);
            solo_batch.record_substep_impulse(&mut solo_contacts);
            solo_batch.unpack_back(&mut solo_contacts);
            assert_body_bits_eq(&solo_bodies[0], &canary_before, 0);
        }
    }

    #[test]
    fn wide_batch_parallel_matches_serial_bit_for_bit() {
        let h = 1.0 / 240.0;

        // Test 1: 256 pure 1-point contacts (64 full blocks) AND 259 contacts
        // (64 full blocks + 3-lane tail block where body 0 is actively solved in
        // block 0 concurrently with the tail block's dummy `(0, 0)` lanes!).
        for count in [256usize, 259] {
            let (bodies_init, local_invs, contacts_init) =
                build_diverse_1pt_scene(count, false, 0x1337_C0DE_0000 + count as u64);

            let mut scalar_bodies = bodies_init.clone();
            let mut scalar_contacts = contacts_init.clone();
            run_scalar_substeps(&mut scalar_contacts, &mut scalar_bodies, &local_invs, h);

            let indices: Vec<u32> = (0..contacts_init.len() as u32).collect();
            for threads in [1usize, 2, 4, 8] {
                let mut wide_bodies = bodies_init.clone();
                let mut wide_contacts = contacts_init.clone();
                let mut batch = WideColorBatch::new();
                batch.pack(&indices, &wide_contacts);
                assert_eq!(batch.blocks.len(), count.div_ceil(WIDE_LANES));
                assert!(batch.multi.is_empty());

                with_threads(threads, || {
                    run_wide_substeps(
                        &mut batch,
                        &mut wide_contacts,
                        &mut wide_bodies,
                        &local_invs,
                        h,
                        true,
                    );
                });

                for (i, (w, s)) in wide_bodies.iter().zip(scalar_bodies.iter()).enumerate() {
                    assert_body_bits_eq(w, s, i);
                }
                for (i, (w, s)) in wide_contacts.iter().zip(scalar_contacts.iter()).enumerate() {
                    assert_contact_bits_eq(w, s, i);
                }
            }
        }

        // Test 2: Mixed color with 225 1-point contacts + 31 multi-point (2-pt & 4-pt)
        // contacts = 256 total contacts sharing static floor across threads.
        let (mut bodies_init, mut local_invs, mut contacts_init) =
            build_diverse_1pt_scene(225, false, 0xFACE_FEED_2026);
        let floor_idx = 0u32;
        for m in 0..31usize {
            let ai = bodies_init.len() as u32;
            let (a, la) = make_dynamic_body(
                ai,
                dvec3(0.0, 0.5, 0.0),
                Q::from_axis_angle(dvec3(0.1, 1.0, -0.2).normalize(), 0.1 * m as f64),
                dvec3(0.5 - 0.1 * (m % 5) as f64, -3.5, -0.3 + 0.05 * (m % 3) as f64),
                dvec3(0.4, -0.6, 0.3),
                2.0,
                dvec3(1.5, 1.2, 1.5),
                V::ZERO,
                None,
                false,
            );
            bodies_init.push(a);
            local_invs.push(la);

            let (cs, fs): (Vec<Contact>, Vec<Feature>) = if m % 2 == 0 {
                // 2-point contact (triggers Box2D 2x2 block LCP)
                (
                    vec![
                        Contact {
                            p: dvec3(-0.4, 0.0, 0.0),
                            n: V::Y,
                            gap: -0.003,
                        },
                        Contact {
                            p: dvec3(0.4, 0.0, 0.0),
                            n: V::Y,
                            gap: -0.002,
                        },
                    ],
                    vec![Feature::NONE, Feature::NONE],
                )
            } else {
                // 4-point box face manifold
                (
                    vec![
                        Contact {
                            p: dvec3(-0.4, 0.0, -0.4),
                            n: V::Y,
                            gap: -0.004,
                        },
                        Contact {
                            p: dvec3(0.4, 0.0, -0.4),
                            n: V::Y,
                            gap: -0.003,
                        },
                        Contact {
                            p: dvec3(0.4, 0.0, 0.4),
                            n: V::Y,
                            gap: -0.002,
                        },
                        Contact {
                            p: dvec3(-0.4, 0.0, 0.4),
                            n: V::Y,
                            gap: -0.005,
                        },
                    ],
                    vec![Feature::NONE; 4],
                )
            };
            let mut cc = ContactConstraint::prepare_contacts(
                (ai, floor_idx),
                (ai as usize, floor_idx as usize),
                contacts_init.len() as u32,
                &bodies_init[ai as usize],
                &bodies_init[floor_idx as usize],
                &cs,
                &fs,
                0.7,
                if m % 3 == 0 { 0.5 } else { 0.0 },
                50.0,
                10.0,
                3.0,
                SLOP,
                h,
                None,
            );
            cc.points[0].normal_impulse = 0.2;
            cc.points[0].tangent_impulse = [0.05, -0.04];
            contacts_init.push(cc);
        }
        assert_eq!(contacts_init.len(), 256);

        let mut scalar_bodies = bodies_init.clone();
        let mut scalar_contacts = contacts_init.clone();
        run_scalar_substeps(&mut scalar_contacts, &mut scalar_bodies, &local_invs, h);

        let indices: Vec<u32> = (0..contacts_init.len() as u32).collect();
        for threads in [1usize, 2, 4, 8] {
            let mut wide_bodies = bodies_init.clone();
            let mut wide_contacts = contacts_init.clone();
            let mut batch = WideColorBatch::new();
            batch.pack(&indices, &wide_contacts);
            assert_eq!(batch.blocks.len(), 225usize.div_ceil(WIDE_LANES));
            assert_eq!(batch.multi.len(), 31);
            assert_eq!(batch.total_contact_count(), 256);

            with_threads(threads, || {
                run_wide_substeps(
                    &mut batch,
                    &mut wide_contacts,
                    &mut wide_bodies,
                    &local_invs,
                    h,
                    true,
                );
            });

            for (i, (w, s)) in wide_bodies.iter().zip(scalar_bodies.iter()).enumerate() {
                assert_body_bits_eq(w, s, i);
            }
            for (i, (w, s)) in wide_contacts.iter().zip(scalar_contacts.iter()).enumerate() {
                assert_contact_bits_eq(w, s, i);
            }
        }
    }

    #[test]
    fn wide_batch_pack_reuses_capacity_and_handles_edge_cases() {
        let h = 1.0 / 240.0;
        let inv_h = 1.0 / h;
        let (mut bodies_init, _, mut contacts_init) =
            build_diverse_1pt_scene(13, false, 0x9999_AAAA);

        // Add edge-case contacts:
        // (a) static-static pair (must be untouched)
        let s0 = bodies_init.len() as u32;
        bodies_init.push(make_static_body(s0, V::ZERO, Q::IDENTITY, V::ZERO, V::ZERO, None).0);
        let s1 = bodies_init.len() as u32;
        bodies_init.push(make_static_body(s1, V::Y, Q::IDENTITY, V::ZERO, V::ZERO, None).0);
        let mut c_ss = ContactConstraint::prepare_contacts(
            (s0, s1),
            (s0 as usize, s1 as usize),
            contacts_init.len() as u32,
            &bodies_init[s0 as usize],
            &bodies_init[s1 as usize],
            &[Contact {
                p: V::ZERO,
                n: V::Y,
                gap: -0.01,
            }],
            &[Feature::NONE],
            0.5,
            0.5,
            50.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        c_ss.points[0].normal_impulse = 0.5;
        c_ss.points[0].twist_impulse = 0.1;
        contacts_init.push(c_ss);

        // (b) dynamic body with `-0.0` components & zero warm_scale
        let d0 = bodies_init.len() as u32;
        bodies_init.push(
            make_dynamic_body(
                d0,
                dvec3(0.0, 0.5, 0.0),
                Q::IDENTITY,
                dvec3(-0.0, -0.0, -0.0),
                dvec3(-0.0, -0.0, -0.0),
                1.0,
                dvec3(2.0, 2.0, 2.0),
                V::ZERO,
                None,
                false,
            )
            .0,
        );
        let c_neg0 = ContactConstraint::prepare_contacts(
            (d0, s0),
            (d0 as usize, s0 as usize),
            contacts_init.len() as u32,
            &bodies_init[d0 as usize],
            &bodies_init[s0 as usize],
            &[Contact {
                p: V::ZERO,
                n: V::Y,
                gap: 0.05, // speculative, zero closing -> no impulse -> `-0.0` preserved!
            }],
            &[Feature::NONE],
            0.5,
            0.0,
            50.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        contacts_init.push(c_neg0);

        // (c) uniaxial inertia (`det == 0` in Pass 3 rolling resistance and tangent_inv)
        let d1 = bodies_init.len() as u32;
        bodies_init.push(
            make_dynamic_body(
                d1,
                dvec3(0.0, 0.5, 0.0),
                Q::IDENTITY,
                dvec3(1.5, -2.0, -1.0),
                dvec3(2.0, 3.0, -1.5),
                1.5,
                dvec3(0.0, 0.0, 2.5), // uniaxial Z inertia only
                V::ZERO,
                None,
                false,
            )
            .0,
        );
        let c_uniaxial = ContactConstraint::prepare_contacts(
            (d1, s0),
            (d1 as usize, s0 as usize),
            contacts_init.len() as u32,
            &bodies_init[d1 as usize],
            &bodies_init[s0 as usize],
            &[Contact {
                p: V::ZERO,
                n: V::Y,
                gap: -0.004,
            }],
            &[Feature::NONE],
            0.8,
            0.0,
            50.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        contacts_init.push(c_uniaxial);

        // (d) contact right at CoM (`arm <= 1e-6`, skips Pass 3)
        let d2 = bodies_init.len() as u32;
        bodies_init.push(
            make_dynamic_body(
                d2,
                V::ZERO,
                Q::IDENTITY,
                dvec3(0.5, -1.5, 0.2),
                dvec3(1.0, 2.0, 3.0),
                1.0,
                dvec3(1.0, 1.0, 1.0),
                V::ZERO,
                None,
                false,
            )
            .0,
        );
        let c_zero_arm = ContactConstraint::prepare_contacts(
            (d2, s0),
            (d2 as usize, s0 as usize),
            contacts_init.len() as u32,
            &bodies_init[d2 as usize],
            &bodies_init[s0 as usize],
            &[Contact {
                p: V::ZERO,
                n: V::Y,
                gap: 0.0,
            }],
            &[Feature::NONE],
            0.7,
            0.0,
            50.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        contacts_init.push(c_zero_arm);

        // (e) speculative contact with existing `normal_impulse > 0` entering `!use_bias`
        let d3 = bodies_init.len() as u32;
        bodies_init.push(
            make_dynamic_body(
                d3,
                dvec3(0.0, 0.51, 0.0),
                Q::IDENTITY,
                dvec3(0.3, -1.0, -0.2),
                dvec3(0.4, -0.5, 0.6),
                1.2,
                dvec3(1.8, 1.8, 1.8),
                V::ZERO,
                None,
                false,
            )
            .0,
        );
        let mut c_spec_relax = ContactConstraint::prepare_contacts(
            (d3, s0),
            (d3 as usize, s0 as usize),
            contacts_init.len() as u32,
            &bodies_init[d3 as usize],
            &bodies_init[s0 as usize],
            &[Contact {
                p: dvec3(0.0, 0.005, 0.0),
                n: V::Y,
                gap: 0.01,
            }],
            &[Feature::NONE],
            0.6,
            0.0,
            50.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        c_spec_relax.points[0].normal_impulse = 0.4;
        c_spec_relax.points[0].tangent_impulse = [0.1, -0.08];
        contacts_init.push(c_spec_relax);

        let indices: Vec<u32> = (0..contacts_init.len() as u32).collect();
        let mut batch = WideColorBatch::new();
        batch.pack(&indices, &contacts_init);
        let cap_blocks = batch.blocks.capacity();
        let cap_multi = batch.multi.capacity();

        // Repacking same-or-smaller slice must not reallocate.
        batch.pack(&indices[..10], &contacts_init);
        assert_eq!(batch.blocks.capacity(), cap_blocks);
        assert_eq!(batch.multi.capacity(), cap_multi);
        batch.pack(&indices, &contacts_init);
        assert_eq!(batch.blocks.capacity(), cap_blocks);

        // Verify `warm_scale == 0.0` + `solve(false)` + `solve(true)` + `-0.0` preservation
        // matches scalar bit-for-bit.
        let mut s_bodies = bodies_init.clone();
        let mut s_contacts = contacts_init.clone();
        for c in &mut s_contacts {
            c.solve(&mut s_bodies, inv_h, false);
            c.warm_start(&mut s_bodies, 0.0);
            c.solve(&mut s_bodies, inv_h, true);
            c.solve(&mut s_bodies, inv_h, false);
            c.apply_restitution(&mut s_bodies);
            c.record_substep_impulse();
        }

        let mut w_bodies = bodies_init;
        let mut w_contacts = contacts_init;
        batch.solve(&mut w_contacts, &mut w_bodies, inv_h, false);
        batch.warm_start(&mut w_contacts, &mut w_bodies, 0.0);
        batch.solve(&mut w_contacts, &mut w_bodies, inv_h, true);
        batch.solve(&mut w_contacts, &mut w_bodies, inv_h, false);
        batch.apply_restitution(&mut w_contacts, &mut w_bodies);
        batch.record_substep_impulse(&mut w_contacts);
        batch.unpack_back(&mut w_contacts);

        for (i, (w, s)) in w_bodies.iter().zip(s_bodies.iter()).enumerate() {
            assert_body_bits_eq(w, s, i);
        }
        for (i, (w, s)) in w_contacts.iter().zip(s_contacts.iter()).enumerate() {
            assert_contact_bits_eq(w, s, i);
        }
        // Explicitly verify `-0.0` sign bit survived on body `d0`!
        assert_eq!(w_bodies[d0 as usize].v.x.to_bits(), (-0.0f64).to_bits());
        assert_eq!(w_bodies[d0 as usize].w.z.to_bits(), (-0.0f64).to_bits());
    }
}
