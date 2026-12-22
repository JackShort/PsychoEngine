//! Interactive presentation-only XPBD cloth and Verlet/FTL hair-strand groom simulation.
//!
//! All solvers in this module are strictly presentation-side and completely decoupled from
//! PsychoEngine's deterministic 60 Hz gameplay simulation (`world::Run`). Both CPU reference
//! solvers (`XpbdClothSim`, `HairStrandGroomSim`) and the WebGPU compute runner (`GpuXpbdRunner`
//! executing `shaders/sim_xpbd.wgsl`) share identical constraints, colliders, and bounds.
#![allow(dead_code)]
use crate::gpu;
use art::cloth::{
    ClothCollider, ClothParams, ClothTopology, ConstraintBatch, DihedralBendConstraint,
    DistanceConstraint,
};
use art::*;
use bytemuck::{Pod, Zeroable};
use wgpu::{self as w, Buffer, BufferUsages as Usage, Device, Queue};

pub const XPBD_WGSL: &str = include_str!("shaders/sim_xpbd.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct XpbdParamsGpu {
    pub gravity_dt: [f32; 4],
    pub wind_drag: [f32; 4],
    pub damping_fric: [f32; 4],
    pub counts: [u32; 4],
    pub strand_cfg: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct SimNodeGpu {
    pub pos_inv_mass: [f32; 4],
    pub prev_pos_t: [f32; 4],
    pub vel_contact: [f32; 4],
    pub pin_rest: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct DistanceConstraintGpu {
    pub a: u32,
    pub b: u32,
    pub rest_length: f32,
    pub compliance: f32,
    pub lambda: f32,
    pub flags: u32,
    pub pad0: u32,
    pub pad1: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct ColliderGpu {
    pub a_radius: [f32; 4],
    pub b_margin: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct StrandDescGpu {
    pub first_node: u32,
    pub node_count: u32,
    pub seed: u32,
    pub stiffness: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct BendConstraintGpu {
    pub p0: u32,
    pub p1: u32,
    pub p2: u32,
    pub p3: u32,
    pub rest_angle: f32,
    pub compliance: f32,
    pub lambda: f32,
    pub flags: u32,
}

/// Recorded strain-based cloth tear event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TearEvent {
    pub constraint_index: usize,
    pub edge: (u32, u32),
    pub strain_ratio: f32,
    pub position: Vec3,
}

/// Interactive presentation XPBD cloth solver: distance stretch constraints,
/// isometric dihedral bending, triangle-normal aerodynamic wind drag (`dot(n, v_rel) * n`),
/// sphere/capsule body colliders with Coulomb friction, pinned anchors, and opt-in
/// strain-based cloth tearing (`max_stretch_ratio`).
pub struct XpbdClothSim {
    pub positions: Vec<Vec3>,
    pub prev_positions: Vec<Vec3>,
    pub velocities: Vec<Vec3>,
    pub rest_positions: Vec<Vec3>,
    pub pin_targets: Vec<Vec3>,
    pub inv_masses: Vec<f32>,
    pub normals: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub triangle_active: Vec<bool>,
    pub distance_constraints: Vec<DistanceConstraint>,
    pub distance_batches: Vec<ConstraintBatch>,
    pub bend_constraints: Vec<DihedralBendConstraint>,
    pub bend_batches: Vec<ConstraintBatch>,
    pub colliders: Vec<ClothCollider>,
    pub params: ClothParams,
    pub tears: Vec<TearEvent>,
    pub time: f32,
}

impl XpbdClothSim {
    pub fn new(topology: ClothTopology, params: ClothParams) -> Self {
        let n = topology.positions.len();
        let tri_count = topology.triangles.len();
        let mut sim = Self {
            prev_positions: topology.positions.clone(),
            velocities: vec![Vec3::ZERO; n],
            rest_positions: topology.positions.clone(),
            pin_targets: topology.positions.clone(),
            positions: topology.positions,
            inv_masses: topology.inv_masses,
            normals: vec![Vec3::NEG_Z; n],
            triangles: topology.triangles,
            triangle_active: vec![true; tri_count],
            distance_constraints: topology.distance_constraints,
            distance_batches: topology.distance_batches,
            bend_constraints: topology.bend_constraints,
            bend_batches: topology.bend_batches,
            colliders: Vec::new(),
            params,
            tears: Vec::new(),
            time: 0.0,
        };
        sim.recompute_normals();
        sim
    }

    /// Move all pinned attachment anchors by a rigid socket world transform.
    pub fn set_root_transform(&mut self, root: Mat4) {
        for i in 0..self.positions.len() {
            if self.inv_masses[i] == 0.0 {
                let target = root.transform_point3(self.rest_positions[i]);
                self.pin_targets[i] = target;
            }
        }
    }

    /// Explicitly pin or move a single attachment vertex.
    pub fn set_pin_target(&mut self, vertex: usize, world_pos: Vec3) {
        if vertex < self.positions.len() {
            self.inv_masses[vertex] = 0.0;
            self.pin_targets[vertex] = world_pos;
            self.positions[vertex] = world_pos;
            self.prev_positions[vertex] = world_pos;
            self.velocities[vertex] = Vec3::ZERO;
        }
    }

    /// Reset all cloth vertices cleanly to their transformed rest pose (zero velocity).
    pub fn reset(&mut self, root: Mat4) {
        for i in 0..self.positions.len() {
            let p = root.transform_point3(self.rest_positions[i]);
            self.positions[i] = p;
            self.prev_positions[i] = p;
            self.pin_targets[i] = p;
            self.velocities[i] = Vec3::ZERO;
        }
        self.time = 0.0;
        self.recompute_normals();
    }

    /// Advance the presentation cloth simulation by `dt` seconds (clamped to `[0, 0.05]`).
    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 || self.positions.is_empty() {
            return;
        }
        let substeps = self.params.substeps.clamp(1, 16);
        let iterations = self.params.iterations.clamp(1, 16);
        let sub_dt = dt / substeps as f32;
        let inv_dt2 = 1.0 / (sub_dt * sub_dt).max(1e-10);
        let n_verts = self.positions.len();
        let mut aero_forces = vec![Vec3::ZERO; n_verts];
        let mut dist_lambdas = vec![0.0f32; self.distance_constraints.len()];
        let mut bend_lambdas = vec![0.0f32; self.bend_constraints.len()];

        for _ in 0..substeps {
            self.time += sub_dt;
            aero_forces.fill(Vec3::ZERO);

            // 1. Triangle-normal aerodynamic wind drag: F = c_drag * A * dot(n, v_rel) * n.
            if self.params.drag_coeff > 0.0 || self.params.lift_coeff > 0.0 {
                let gust = 1.0 + 0.2 * (self.time * 4.3).sin();
                let wind = self.params.wind * gust;
                for (ti, &[i0, i1, i2]) in self.triangles.iter().enumerate() {
                    if !self.triangle_active[ti] {
                        continue;
                    }
                    let (a, b, c) = (i0 as usize, i1 as usize, i2 as usize);
                    let p0 = self.positions[a];
                    let p1 = self.positions[b];
                    let p2 = self.positions[c];
                    let cross = (p1 - p0).cross(p2 - p0);
                    let dbl_area = cross.length();
                    if dbl_area < 1e-7 {
                        continue;
                    }
                    let normal = cross / dbl_area;
                    let area = 0.5 * dbl_area;
                    let v_tri = (self.velocities[a] + self.velocities[b] + self.velocities[c])
                        * (1.0 / 3.0);
                    let v_rel = wind - v_tri;
                    let vn = normal.dot(v_rel);
                    let drag_f = normal * (self.params.drag_coeff * area * vn * (1.0 + vn.abs()));
                    let vt = v_rel - normal * vn;
                    let lift_f = vt * (self.params.lift_coeff * area);
                    let per_v = (drag_f + lift_f) * (1.0 / 3.0);
                    aero_forces[a] += per_v;
                    aero_forces[b] += per_v;
                    aero_forces[c] += per_v;
                }
            }

            // 2. Symplectic prediction.
            let damp = (-self.params.damping.max(0.0) * sub_dt).exp();
            for i in 0..n_verts {
                let w = self.inv_masses[i];
                if w <= 0.0 {
                    let target = self.pin_targets[i];
                    self.prev_positions[i] = target;
                    self.positions[i] = target;
                    self.velocities[i] = Vec3::ZERO;
                    continue;
                }
                let acc = self.params.gravity + aero_forces[i] * w;
                let v = ((self.velocities[i] + acc * sub_dt) * damp).clamp_length_max(40.0);
                self.prev_positions[i] = self.positions[i];
                self.positions[i] += v * sub_dt;
                self.velocities[i] = v;
            }

            // 3. XPBD constraint projection iterations.
            dist_lambdas.fill(0.0);
            bend_lambdas.fill(0.0);
            for _ in 0..iterations {
                for (ci, c) in self.distance_constraints.iter().enumerate() {
                    if c.torn {
                        continue;
                    }
                    let (a, b) = (c.a as usize, c.b as usize);
                    let wa = self.inv_masses[a];
                    let wb = self.inv_masses[b];
                    let w_sum = wa + wb;
                    if w_sum <= 1e-12 {
                        continue;
                    }
                    let delta = self.positions[b] - self.positions[a];
                    let d = delta.length();
                    if d <= 1e-7 {
                        continue;
                    }
                    let alpha = c.compliance * inv_dt2;
                    let dlambda = (-(d - c.rest_length) - alpha * dist_lambdas[ci])
                        / (w_sum + alpha);
                    dist_lambdas[ci] += dlambda;
                    let corr = (delta / d) * dlambda;
                    if wa > 0.0 {
                        self.positions[a] -= corr * wa;
                    }
                    if wb > 0.0 {
                        self.positions[b] += corr * wb;
                    }
                }

                for (bi, bc) in self.bend_constraints.iter().enumerate() {
                    if !bc.active {
                        continue;
                    }
                    let (i0, i1, i2, i3) =
                        (bc.p0 as usize, bc.p1 as usize, bc.p2 as usize, bc.p3 as usize);
                    let (w0, w1, w2, w3) = (
                        self.inv_masses[i0],
                        self.inv_masses[i1],
                        self.inv_masses[i2],
                        self.inv_masses[i3],
                    );
                    if w0 + w1 + w2 + w3 <= 1e-12 {
                        continue;
                    }
                    let e = self.positions[i1] - self.positions[i0];
                    let a = self.positions[i2] - self.positions[i0];
                    let b = self.positions[i3] - self.positions[i0];
                    let m1 = e.cross(a);
                    let m2 = b.cross(e);
                    let l1 = m1.length();
                    let l2 = m2.length();
                    if l1 < 1e-6 || l2 < 1e-6 {
                        continue;
                    }
                    let u1 = m1 / l1;
                    let u2 = m2 / l2;
                    let d = u1.dot(u2).clamp(-0.99999, 0.99999);
                    let sin_t = (1.0 - d * d).max(0.0).sqrt();
                    if sin_t < 1e-4 {
                        continue;
                    }
                    let q2 = (u2 - u1 * d).cross(e) / l1;
                    let q3 = e.cross(u1 - u2 * d) / l2;
                    let q1 = a.cross(u2 - u1 * d) / l1 + (u1 - u2 * d).cross(b) / l2;
                    let q0 = -(q1 + q2 + q3);
                    let grad_sum = w0 * q0.length_squared()
                        + w1 * q1.length_squared()
                        + w2 * q2.length_squared()
                        + w3 * q3.length_squared();
                    let alpha = bc.compliance * inv_dt2;
                    let denom = grad_sum + alpha * sin_t * sin_t;
                    if denom <= 1e-12 {
                        continue;
                    }
                    let c_val = d.acos() - bc.rest_angle;
                    let factor = ((c_val + alpha * bend_lambdas[bi]) * sin_t) / denom;
                    bend_lambdas[bi] -= factor * sin_t;
                    if w0 > 0.0 {
                        self.positions[i0] += q0 * (w0 * factor);
                    }
                    if w1 > 0.0 {
                        self.positions[i1] += q1 * (w1 * factor);
                    }
                    if w2 > 0.0 {
                        self.positions[i2] += q2 * (w2 * factor);
                    }
                    if w3 > 0.0 {
                        self.positions[i3] += q3 * (w3 * factor);
                    }
                }
            }

            // 4. Collider push-out with Coulomb friction and velocity derivation.
            let friction = self.params.friction.clamp(0.0, 1.0);
            let thickness = self.params.thickness.max(0.0);
            for i in 0..n_verts {
                if self.inv_masses[i] <= 0.0 {
                    continue;
                }
                let mut pos = self.positions[i];
                let mut prev = self.prev_positions[i];
                for &col in &self.colliders {
                    if let Some((pushed, normal, depth)) = col.push_out(pos, thickness) {
                        pos = pushed;
                        let disp = pos - prev;
                        let disp_n = normal * disp.dot(normal);
                        let disp_t = disp - disp_n;
                        let t_len = disp_t.length();
                        let damp_t = if t_len > 1e-6 {
                            (1.0 - (friction * (0.5 + depth / t_len.max(1e-4))).min(1.0)).max(0.0)
                        } else {
                            0.0
                        };
                        prev = pos - (disp_n + disp_t * damp_t);
                    }
                }
                self.positions[i] = pos;
                self.prev_positions[i] = prev;
                self.velocities[i] = ((pos - prev) / sub_dt).clamp_length_max(40.0);
            }

            // 5. Opt-in strain-based cloth tearing (splits overstretched edges & crossing triangles cleanly).
            if let Some(max_ratio) = self.params.max_stretch_ratio
                && max_ratio > 1.0
            {
                self.evaluate_tearing(max_ratio);
            }
        }
        self.recompute_normals();
    }

    fn evaluate_tearing(&mut self, max_stretch_ratio: f32) {
        let mut newly_torn: Vec<(u32, u32)> = Vec::new();
        for (ci, c) in self.distance_constraints.iter_mut().enumerate() {
            if c.torn || c.rest_length <= 1e-6 {
                continue;
            }
            let (a, b) = (c.a as usize, c.b as usize);
            if self.inv_masses[a] == 0.0 && self.inv_masses[b] == 0.0 {
                continue;
            }
            let dist = self.positions[a].distance(self.positions[b]);
            let ratio = dist / c.rest_length;
            if ratio > max_stretch_ratio {
                c.torn = true;
                newly_torn.push((c.a, c.b));
                self.tears.push(TearEvent {
                    constraint_index: ci,
                    edge: (c.a, c.b),
                    strain_ratio: ratio,
                    position: 0.5 * (self.positions[a] + self.positions[b]),
                });
            }
        }
        if newly_torn.is_empty() {
            return;
        }
        // Disable dihedral bend constraints and render triangles spanning any torn edge.
        for &(ta, tb) in &newly_torn {
            for bc in &mut self.bend_constraints {
                if !bc.active {
                    continue;
                }
                let verts = [bc.p0, bc.p1, bc.p2, bc.p3];
                if verts.contains(&ta) && verts.contains(&tb) {
                    bc.active = false;
                }
            }
            for (ti, tri) in self.triangles.iter().enumerate() {
                if self.triangle_active[ti] && tri.contains(&ta) && tri.contains(&tb) {
                    self.triangle_active[ti] = false;
                }
            }
        }
    }

    pub fn recompute_normals(&mut self) {
        self.normals.fill(Vec3::ZERO);
        for (ti, &[i0, i1, i2]) in self.triangles.iter().enumerate() {
            if !self.triangle_active[ti] {
                continue;
            }
            let (a, b, c) = (i0 as usize, i1 as usize, i2 as usize);
            let n = (self.positions[b] - self.positions[a])
                .cross(self.positions[c] - self.positions[a]);
            self.normals[a] += n;
            self.normals[b] += n;
            self.normals[c] += n;
        }
        for n in &mut self.normals {
            *n = n.normalize_or(Vec3::NEG_Z);
        }
    }

    pub fn max_edge_strain(&self) -> f32 {
        self.distance_constraints
            .iter()
            .filter(|c| !c.torn && c.rest_length > 1e-6)
            .map(|c| {
                (self.positions[c.a as usize].distance(self.positions[c.b as usize]) / c.rest_length
                    - 1.0)
                    .abs()
            })
            .fold(0.0f32, f32::max)
    }

    pub fn torn_edge_count(&self) -> usize {
        self.distance_constraints.iter().filter(|c| c.torn).count()
    }
}

/// Guide-strand geometry input for `HairStrandGroomSim` (consumes Wave 1C's `.abc`
/// guide polylines or `art::visual::groom::CardGroomMetadata::guide_roots`).
#[derive(Debug, Clone)]
pub struct GuideStrandInput {
    pub rest_local_points: Vec<Vec3>,
    pub stiffness: f32,
    pub seed: u32,
}

impl GuideStrandInput {
    /// Construct guide chains from cooked `art::visual::groom::CardGroomMetadata`.
    pub fn from_card_metadata(
        meta: &art::visual::groom::CardGroomMetadata,
        segments: usize,
        stiffness: f32,
    ) -> Vec<Self> {
        let segs = segments.clamp(2, 24);
        meta.guide_roots
            .iter()
            .enumerate()
            .map(|(idx, root)| {
                let origin = Vec3::from_array(root.position);
                let dir = Vec3::from_array(root.direction).normalize_or(Vec3::NEG_Y);
                let len = root.length.max(0.02);
                let pts = (0..=segs)
                    .map(|k| origin + dir * (len * (k as f32 / segs as f32)))
                    .collect();
                Self {
                    rest_local_points: pts,
                    stiffness,
                    seed: (idx as u32).wrapping_mul(747_796_405) ^ root.card_index,
                }
            })
            .collect()
    }
}

/// Skinning weights mapping a render hair-card or grown-strand ribbon vertex
/// onto up to 4 simulated guide strands for smooth presentation interpolation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HairRenderBinding {
    pub guides: [u32; 4],
    pub t: [f32; 4],
    pub weights: [f32; 4],
    pub rest_local_offset: Vec3,
}

/// Presentation-only hair simulation parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairSimParams {
    pub gravity: Vec3,
    pub wind: Vec3,
    pub drag_coeff: f32,
    pub damping: f32,
    pub friction: f32,
    pub thickness: f32,
    pub ftl_damping: f32,
    /// Blend factor `[0, 1]` controlling world-space head-velocity inertia (1.0 = full world inertia).
    pub inertia: f32,
    /// Clamp sudden head-root jumps larger than this distance (e.g. teleport/cut) in metres.
    pub max_head_step: f32,
    pub substeps: u32,
}

impl Default for HairSimParams {
    fn default() -> Self {
        Self {
            gravity: vec3(0.0, -9.81, 0.0),
            wind: Vec3::ZERO,
            drag_coeff: 0.4,
            damping: 3.2,
            friction: 0.3,
            thickness: 0.005,
            ftl_damping: 0.6,
            inertia: 0.85,
            max_head_step: 1.5,
            substeps: 3,
        }
    }
}

struct StrandRange {
    first: usize,
    count: usize,
    stiffness: f32,
    seed: u32,
}

/// Real-time Follow-the-Leader / XPBD Verlet guide-strand hair groom solver with
/// head-bone root attachment, head-velocity inertia, skull/neck/shoulder capsule
/// collision push-out, wind flutter, and smooth guide-to-render vertex skinning.
pub struct HairStrandGroomSim {
    strands: Vec<StrandRange>,
    pub positions: Vec<Vec3>,
    pub prev_positions: Vec<Vec3>,
    pub velocities: Vec<Vec3>,
    pub rest_local: Vec<Vec3>,
    pub rest_segment_lengths: Vec<f32>,
    pub param_t: Vec<f32>,
    pub local_colliders: Vec<ClothCollider>,
    pub world_colliders: Vec<ClothCollider>,
    pub head_transform: Mat4,
    prev_head_transform: Mat4,
    pub params: HairSimParams,
    pub time: f32,
}

impl HairStrandGroomSim {
    pub fn new(
        guides: &[GuideStrandInput],
        local_colliders: Vec<ClothCollider>,
        head_transform: Mat4,
        params: HairSimParams,
    ) -> Self {
        let mut strands = Vec::with_capacity(guides.len());
        let mut positions = Vec::new();
        let mut rest_local = Vec::new();
        let mut rest_segment_lengths = Vec::new();
        let mut param_t = Vec::new();

        for g in guides {
            if g.rest_local_points.len() < 2 {
                continue;
            }
            let first = positions.len();
            let count = g.rest_local_points.len();
            let denom = (count - 1) as f32;
            for (k, &lp) in g.rest_local_points.iter().enumerate() {
                let wp = head_transform.transform_point3(lp);
                positions.push(wp);
                rest_local.push(lp);
                param_t.push(k as f32 / denom);
                let seg_len = if k == 0 {
                    0.0
                } else {
                    g.rest_local_points[k]
                        .distance(g.rest_local_points[k - 1])
                        .max(1e-4)
                };
                rest_segment_lengths.push(seg_len);
            }
            strands.push(StrandRange {
                first,
                count,
                stiffness: g.stiffness.clamp(0.0, 1.0),
                seed: g.seed,
            });
        }
        let n = positions.len();
        let world_colliders = local_colliders
            .iter()
            .map(|c| c.transform(head_transform))
            .collect();
        Self {
            strands,
            prev_positions: positions.clone(),
            velocities: vec![Vec3::ZERO; n],
            positions,
            rest_local,
            rest_segment_lengths,
            param_t,
            local_colliders,
            world_colliders,
            head_transform,
            prev_head_transform: head_transform,
            params,
            time: 0.0,
        }
    }

    pub fn strand_count(&self) -> usize {
        self.strands.len()
    }

    pub fn strand_positions(&self, strand_idx: usize) -> &[Vec3] {
        let r = &self.strands[strand_idx];
        &self.positions[r.first..r.first + r.count]
    }

    /// Snap all strands cleanly to the posed rest shape (e.g. on camera cut or respawn).
    pub fn reset_to_pose(&mut self, head_transform: Mat4) {
        self.head_transform = head_transform;
        self.prev_head_transform = head_transform;
        self.world_colliders = self
            .local_colliders
            .iter()
            .map(|c| c.transform(head_transform))
            .collect();
        for i in 0..self.positions.len() {
            let p = head_transform.transform_point3(self.rest_local[i]);
            self.positions[i] = p;
            self.prev_positions[i] = p;
            self.velocities[i] = Vec3::ZERO;
        }
        self.time = 0.0;
    }

    /// Advance guide-strand simulation for the current `head_transform` and frame `dt`.
    pub fn step(&mut self, head_transform: Mat4, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 || self.strands.is_empty() {
            return;
        }
        let prev_origin = self.prev_head_transform.w_axis.truncate();
        let next_origin = head_transform.w_axis.truncate();
        if prev_origin.distance(next_origin) > self.params.max_head_step {
            self.reset_to_pose(head_transform);
            return;
        }

        // Apply partial local-frame carry `(1 - inertia)` so hair responds to head motion
        // with tunable inertia lag without overstretching during rapid sprints.
        let carry = (1.0 - self.params.inertia.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        if carry > 1e-5 {
            let delta_xform = head_transform * self.prev_head_transform.inverse();
            for s in &self.strands {
                for i in (s.first + 1)..(s.first + s.count) {
                    let carried = delta_xform.transform_point3(self.positions[i]);
                    self.positions[i] = self.positions[i].lerp(carried, carry);
                    let prev_carried = delta_xform.transform_point3(self.prev_positions[i]);
                    self.prev_positions[i] = self.prev_positions[i].lerp(prev_carried, carry);
                }
            }
        }

        self.head_transform = head_transform;
        self.prev_head_transform = head_transform;
        self.world_colliders = self
            .local_colliders
            .iter()
            .map(|c| c.transform(head_transform))
            .collect();

        let substeps = self.params.substeps.clamp(1, 12);
        let sub_dt = dt / substeps as f32;
        let damp = (-self.params.damping.max(0.0) * sub_dt).exp();
        let ftl_damp = self.params.ftl_damping.clamp(0.0, 0.95);
        let thickness = self.params.thickness.max(0.0);
        let friction = self.params.friction.clamp(0.0, 1.0);

        for _ in 0..substeps {
            self.time += sub_dt;
            for s in &self.strands {
                // 1. Lock root strictly to head bone transform.
                let root_world = head_transform.transform_point3(self.rest_local[s.first]);
                self.positions[s.first] = root_world;
                self.prev_positions[s.first] = root_world;
                self.velocities[s.first] = Vec3::ZERO;

                let phase = (s.seed & 0xFFFF) as f32 * 0.013;
                // 2. Verlet prediction with gravity + spatially varying wind flutter.
                for i in (s.first + 1)..(s.first + s.count) {
                    let pos = self.positions[i];
                    let t = self.param_t[i];
                    let flutter = 1.0
                        + 0.35 * (self.time * 5.2 + phase + t * 4.0).sin()
                        + 0.15 * (self.time * 9.1 - phase * 1.7 + pos.x * 3.0).cos();
                    let wind_local = self.params.wind * flutter;
                    let v_rel = wind_local - self.velocities[i];
                    let wind_acc =
                        v_rel * (self.params.drag_coeff * (0.45 + 0.15 * v_rel.length()));
                    let vel = ((self.velocities[i] + (self.params.gravity + wind_acc) * sub_dt)
                        * damp)
                        .clamp_length_max(35.0);
                    self.prev_positions[i] = pos;
                    self.positions[i] = pos + vel * sub_dt;
                    self.velocities[i] = vel;
                }

                // 3. Follow-the-Leader + XPBD chain solves with rest-shape compliance & colliders.
                for _ in 0..2 {
                    for k in 1..s.count {
                        let ia = s.first + k - 1;
                        let ib = s.first + k;
                        let t = self.param_t[ib];
                        let shape_w = (s.stiffness * (1.0 - t) * (1.0 - t)).clamp(0.0, 0.45);
                        if shape_w > 1e-5 {
                            let target = head_transform.transform_point3(self.rest_local[ib]);
                            self.positions[ib] = self.positions[ib].lerp(target, shape_w);
                        }
                        let rest_len = self.rest_segment_lengths[ib];
                        let seg = self.positions[ib] - self.positions[ia];
                        let len = seg.length();
                        if len > 1e-6 {
                            let dir = seg / len;
                            let err = len - rest_len;
                            if k == 1 {
                                self.positions[ib] = self.positions[ia] + dir * rest_len;
                            } else {
                                let pull_b = dir * (err * 0.88);
                                let pull_a = dir * (err * 0.12);
                                self.positions[ib] -= pull_b;
                                self.positions[ia] += pull_a;
                                self.prev_positions[ia] += pull_a * ftl_damp;
                            }
                        }
                        for &col in &self.world_colliders {
                            if let Some((pushed, normal, depth)) =
                                col.push_out(self.positions[ib], thickness)
                            {
                                self.positions[ib] = pushed;
                                let disp = self.positions[ib] - self.prev_positions[ib];
                                let dn = normal * disp.dot(normal);
                                let dt_v = disp - dn;
                                let tl = dt_v.length();
                                let df = if tl > 1e-6 {
                                    (1.0 - (friction * (0.5 + depth / tl.max(1e-4))).min(1.0))
                                        .max(0.0)
                                } else {
                                    0.0
                                };
                                self.prev_positions[ib] = self.positions[ib] - (dn + dt_v * df);
                            }
                        }
                    }
                }

                // 4. Finalize node velocities.
                for i in (s.first + 1)..(s.first + s.count) {
                    self.velocities[i] =
                        ((self.positions[i] - self.prev_positions[i]) / sub_dt).clamp_length_max(35.0);
                }
            }
        }
    }

    /// Evaluate a guide strand's world position and rest-to-live displacement at `t in [0, 1]`.
    pub fn sample_guide_displacement(&self, strand_idx: usize, t: f32) -> Vec3 {
        let s = &self.strands[strand_idx];
        let segs = (s.count - 1) as f32;
        let scaled = t.clamp(0.0, 1.0) * segs;
        let lo = (scaled.floor() as usize).min(s.count - 2);
        let frac = scaled - lo as f32;
        let live_p = self.positions[s.first + lo].lerp(self.positions[s.first + lo + 1], frac);
        let rest_p = self
            .head_transform
            .transform_point3(self.rest_local[s.first + lo].lerp(self.rest_local[s.first + lo + 1], frac));
        live_p - rest_p
    }

    /// Bind arbitrary render hair-card or ribbon local-space vertices to up to `k` nearest guide strands.
    pub fn bind_render_vertices(&self, local_vertices: &[Vec3], k_nearest: usize) -> Vec<HairRenderBinding> {
        let k = k_nearest.clamp(1, 4);
        if self.strands.is_empty() {
            return vec![HairRenderBinding::default(); local_vertices.len()];
        }
        local_vertices
            .iter()
            .map(|&p| {
                let mut best: Vec<(f32, u32, f32)> = Vec::with_capacity(self.strands.len());
                for (si, s) in self.strands.iter().enumerate() {
                    let seg_count = s.count - 1;
                    let mut min_d2 = f32::MAX;
                    let mut best_t = 0.0f32;
                    for seg in 0..seg_count {
                        let a = self.rest_local[s.first + seg];
                        let b = self.rest_local[s.first + seg + 1];
                        let ab = b - a;
                        let l2 = ab.length_squared();
                        let u = if l2 > 1e-12 {
                            ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let proj = a + ab * u;
                        let d2 = p.distance_squared(proj);
                        if d2 < min_d2 {
                            min_d2 = d2;
                            best_t = (seg as f32 + u) / seg_count as f32;
                        }
                    }
                    best.push((min_d2, si as u32, best_t));
                }
                best.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                best.truncate(k);
                let mut bnd = HairRenderBinding {
                    rest_local_offset: p,
                    ..Default::default()
                };
                let mut sum_w = 0.0f32;
                for (slot, &(d2, si, t)) in best.iter().enumerate() {
                    let w = 1.0 / (d2.sqrt() + 1e-3);
                    bnd.guides[slot] = si;
                    bnd.t[slot] = t;
                    bnd.weights[slot] = w;
                    sum_w += w;
                }
                if sum_w > 0.0 {
                    for w in &mut bnd.weights {
                        *w /= sum_w;
                    }
                } else {
                    bnd.weights[0] = 1.0;
                }
                bnd
            })
            .collect()
    }

    /// Smoothly skin render hair-card/ribbon vertices from the live simulated guide strands.
    pub fn skin_render_vertices(&self, bindings: &[HairRenderBinding], out_world: &mut [Vec3]) {
        for (dst, b) in out_world.iter_mut().zip(bindings) {
            let base = self.head_transform.transform_point3(b.rest_local_offset);
            let mut disp = Vec3::ZERO;
            for slot in 0..4 {
                let w = b.weights[slot];
                if w > 0.0 && (b.guides[slot] as usize) < self.strands.len() {
                    disp += self.sample_guide_displacement(b.guides[slot] as usize, b.t[slot]) * w;
                }
            }
            *dst = base + disp;
        }
    }

    pub fn max_segment_error(&self) -> f32 {
        let mut worst = 0.0f32;
        for s in &self.strands {
            for k in 1..s.count {
                let ia = s.first + k - 1;
                let ib = s.first + k;
                let rest = self.rest_segment_lengths[ib];
                let d = self.positions[ia].distance(self.positions[ib]);
                worst = worst.max((d - rest).abs() / rest.max(1e-5));
            }
        }
        worst
    }
}

/// Real WebGPU compute runner executing `shaders/sim_xpbd.wgsl` for interactive
/// XPBD cloth meshes and hair-strand guide chains.
pub struct GpuXpbdRunner {
    layout: w::BindGroupLayout,
    predict: w::ComputePipeline,
    solve_distance: w::ComputePipeline,
    solve_bend: w::ComputePipeline,
    solve_hair: w::ComputePipeline,
    finalize: w::ComputePipeline,
}

pub struct GpuXpbdBuffers {
    pub params: Buffer,
    pub nodes: Buffer,
    pub dist_constraints: Buffer,
    pub colliders: Buffer,
    pub strands: Buffer,
    pub bend_constraints: Buffer,
    pub bind_group: w::BindGroup,
    pub node_count: u32,
    pub collider_count: u32,
    pub strand_count: u32,
    pub dist_batches: Vec<ConstraintBatch>,
    pub bend_batches: Vec<ConstraintBatch>,
}

impl GpuXpbdRunner {
    pub fn new(d: &Device) -> Self {
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("sim_xpbd compute"),
            source: w::ShaderSource::Wgsl(XPBD_WGSL.into()),
        });
        let storage = |binding: u32, read_only: bool| w::BindGroupLayoutEntry {
            binding,
            visibility: w::ShaderStages::COMPUTE,
            ty: w::BindingType::Buffer {
                ty: w::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("sim_xpbd layout"),
            entries: &[
                w::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: w::ShaderStages::COMPUTE,
                    ty: w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1, false),
                storage(2, false),
                storage(3, true),
                storage(4, true),
                storage(5, false),
            ],
        });
        let pl = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("sim_xpbd pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |entry: &str| {
            d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            layout,
            predict: make("xpbd_predict"),
            solve_distance: make("xpbd_solve_distance"),
            solve_bend: make("xpbd_solve_bend"),
            solve_hair: make("xpbd_solve_hair_chains"),
            finalize: make("xpbd_collide_and_finalize"),
        }
    }

    fn create_buffers(
        &self,
        d: &Device,
        nodes: &[SimNodeGpu],
        dists: &[DistanceConstraintGpu],
        bends: &[BendConstraintGpu],
        colliders: &[ColliderGpu],
        strands: &[StrandDescGpu],
        dist_batches: Vec<ConstraintBatch>,
        bend_batches: Vec<ConstraintBatch>,
    ) -> GpuXpbdBuffers {
        let params_buf = gpu::empty(
            d,
            "xpbd params",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<XpbdParamsGpu>(),
        );
        fn upload_or_zero<T: Pod>(d: &Device, label: &str, usage: Usage, slice: &[T]) -> Buffer {
            if slice.is_empty() {
                let z = [T::zeroed()];
                gpu::upload(d, label, usage, &z)
            } else {
                gpu::upload(d, label, usage, slice)
            }
        }
        let nodes_buf = upload_or_zero(
            d,
            "xpbd nodes",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            nodes,
        );
        let dist_buf = upload_or_zero(
            d,
            "xpbd distance constraints",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            dists,
        );
        let col_buf = upload_or_zero(d, "xpbd colliders", Usage::STORAGE | Usage::COPY_DST, colliders);
        let strand_buf = upload_or_zero(d, "xpbd strands", Usage::STORAGE | Usage::COPY_DST, strands);
        let bend_buf = upload_or_zero(
            d,
            "xpbd bend constraints",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            bends,
        );
        let bind_group = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("xpbd bind group"),
            layout: &self.layout,
            entries: &[
                gpu::buf(0, &params_buf),
                gpu::buf(1, &nodes_buf),
                gpu::buf(2, &dist_buf),
                gpu::buf(3, &col_buf),
                gpu::buf(4, &strand_buf),
                gpu::buf(5, &bend_buf),
            ],
        });
        GpuXpbdBuffers {
            params: params_buf,
            nodes: nodes_buf,
            dist_constraints: dist_buf,
            colliders: col_buf,
            strands: strand_buf,
            bend_constraints: bend_buf,
            bind_group,
            node_count: nodes.len() as u32,
            collider_count: colliders.len() as u32,
            strand_count: strands.len() as u32,
            dist_batches,
            bend_batches,
        }
    }

    pub fn upload_cloth(&self, d: &Device, sim: &XpbdClothSim) -> GpuXpbdBuffers {
        let nodes: Vec<SimNodeGpu> = (0..sim.positions.len())
            .map(|i| SimNodeGpu {
                pos_inv_mass: [
                    sim.positions[i].x,
                    sim.positions[i].y,
                    sim.positions[i].z,
                    sim.inv_masses[i],
                ],
                prev_pos_t: [
                    sim.prev_positions[i].x,
                    sim.prev_positions[i].y,
                    sim.prev_positions[i].z,
                    (i as f32) * 0.13,
                ],
                vel_contact: [
                    sim.velocities[i].x,
                    sim.velocities[i].y,
                    sim.velocities[i].z,
                    0.0,
                ],
                pin_rest: [
                    sim.pin_targets[i].x,
                    sim.pin_targets[i].y,
                    sim.pin_targets[i].z,
                    0.0,
                ],
            })
            .collect();
        let dists: Vec<DistanceConstraintGpu> = sim
            .distance_constraints
            .iter()
            .map(|c| DistanceConstraintGpu {
                a: c.a,
                b: c.b,
                rest_length: c.rest_length,
                compliance: c.compliance,
                lambda: 0.0,
                flags: u32::from(c.torn),
                pad0: 0,
                pad1: 0,
            })
            .collect();
        let bends: Vec<BendConstraintGpu> = sim
            .bend_constraints
            .iter()
            .map(|b| BendConstraintGpu {
                p0: b.p0,
                p1: b.p1,
                p2: b.p2,
                p3: b.p3,
                rest_angle: b.rest_angle,
                compliance: b.compliance,
                lambda: 0.0,
                flags: u32::from(b.active),
            })
            .collect();
        let cols: Vec<ColliderGpu> = sim
            .colliders
            .iter()
            .map(|c| {
                let (a, b, r) = c.endpoints_radius();
                ColliderGpu {
                    a_radius: [a.x, a.y, a.z, r],
                    b_margin: [b.x, b.y, b.z, 0.0],
                }
            })
            .collect();
        self.create_buffers(
            d,
            &nodes,
            &dists,
            &bends,
            &cols,
            &[],
            sim.distance_batches.clone(),
            sim.bend_batches.clone(),
        )
    }

    pub fn upload_hair(&self, d: &Device, sim: &HairStrandGroomSim) -> GpuXpbdBuffers {
        let mut nodes = Vec::with_capacity(sim.positions.len());
        let mut strands = Vec::with_capacity(sim.strands.len());
        for s in &sim.strands {
            strands.push(StrandDescGpu {
                first_node: s.first as u32,
                node_count: s.count as u32,
                seed: s.seed,
                stiffness: s.stiffness,
            });
            for k in 0..s.count {
                let i = s.first + k;
                let rest_w = sim.head_transform.transform_point3(sim.rest_local[i]);
                nodes.push(SimNodeGpu {
                    pos_inv_mass: [
                        sim.positions[i].x,
                        sim.positions[i].y,
                        sim.positions[i].z,
                        if k == 0 { 0.0 } else { 1.0 },
                    ],
                    prev_pos_t: [
                        sim.prev_positions[i].x,
                        sim.prev_positions[i].y,
                        sim.prev_positions[i].z,
                        sim.param_t[i],
                    ],
                    vel_contact: [
                        sim.velocities[i].x,
                        sim.velocities[i].y,
                        sim.velocities[i].z,
                        0.0,
                    ],
                    pin_rest: [
                        rest_w.x,
                        rest_w.y,
                        rest_w.z,
                        sim.rest_segment_lengths[i],
                    ],
                });
            }
        }
        let cols: Vec<ColliderGpu> = sim
            .world_colliders
            .iter()
            .map(|c| {
                let (a, b, r) = c.endpoints_radius();
                ColliderGpu {
                    a_radius: [a.x, a.y, a.z, r],
                    b_margin: [b.x, b.y, b.z, 0.0],
                }
            })
            .collect();
        self.create_buffers(d, &nodes, &[], &[], &cols, &strands, vec![], vec![])
    }

    /// Execute one cloth frame (`substeps` × graph-colored distance + bend + collider passes) on GPU.
    pub fn step_cloth(
        &self,
        d: &Device,
        q: &Queue,
        bufs: &GpuXpbdBuffers,
        params: &ClothParams,
        dt: f32,
        time: f32,
    ) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 || bufs.node_count == 0 {
            return;
        }
        let substeps = params.substeps.clamp(1, 16);
        let iters = params.iterations.clamp(1, 16);
        let sub_dt = dt / substeps as f32;
        let tear = params.max_stretch_ratio.unwrap_or(0.0);
        let base_params = |start: u32, end: u32, t_now: f32, reset_lambda: bool| XpbdParamsGpu {
            gravity_dt: [params.gravity.x, params.gravity.y, params.gravity.z, sub_dt],
            wind_drag: [
                params.wind.x,
                params.wind.y,
                params.wind.z,
                params.drag_coeff,
            ],
            damping_fric: [params.damping, params.friction, tear, t_now],
            counts: [bufs.node_count, start, end, bufs.collider_count],
            strand_cfg: [
                0,
                params.thickness.to_bits(),
                0.0f32.to_bits(),
                u32::from(reset_lambda),
            ],
        };

        for s in 0..substeps {
            let t_now = time + sub_dt * (s + 1) as f32;
            let p = base_params(0, 0, t_now, false);
            q.write_buffer(&bufs.params, 0, bytemuck::bytes_of(&p));
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            gpu::dispatch(
                &mut enc,
                "xpbd predict",
                &self.predict,
                &bufs.bind_group,
                bufs.node_count.div_ceil(64),
                1,
                None,
            );
            q.submit([enc.finish()]);

            for iter in 0..iters {
                let first_iter = iter == 0;
                for b in &bufs.dist_batches {
                    let bp = base_params(
                        b.start as u32,
                        (b.start + b.count) as u32,
                        t_now,
                        first_iter,
                    );
                    q.write_buffer(&bufs.params, 0, bytemuck::bytes_of(&bp));
                    let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                    gpu::dispatch(
                        &mut enc,
                        "xpbd solve distance",
                        &self.solve_distance,
                        &bufs.bind_group,
                        (b.count as u32).div_ceil(64),
                        1,
                        None,
                    );
                    q.submit([enc.finish()]);
                }
                for b in &bufs.bend_batches {
                    let bp = base_params(
                        b.start as u32,
                        (b.start + b.count) as u32,
                        t_now,
                        first_iter,
                    );
                    q.write_buffer(&bufs.params, 0, bytemuck::bytes_of(&bp));
                    let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                    gpu::dispatch(
                        &mut enc,
                        "xpbd solve bend",
                        &self.solve_bend,
                        &bufs.bind_group,
                        (b.count as u32).div_ceil(64),
                        1,
                        None,
                    );
                    q.submit([enc.finish()]);
                }
            }

            let fp = base_params(0, 0, t_now, false);
            q.write_buffer(&bufs.params, 0, bytemuck::bytes_of(&fp));
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            gpu::dispatch(
                &mut enc,
                "xpbd collide finalize",
                &self.finalize,
                &bufs.bind_group,
                bufs.node_count.div_ceil(64),
                1,
                None,
            );
            q.submit([enc.finish()]);
        }
    }

    /// Execute one hair-strand guide frame (`substeps` × predict + FTL chain + collider finalize) on GPU.
    pub fn step_hair(
        &self,
        d: &Device,
        q: &Queue,
        bufs: &GpuXpbdBuffers,
        params: &HairSimParams,
        dt: f32,
        time: f32,
    ) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 || bufs.strand_count == 0 {
            return;
        }
        let substeps = params.substeps.clamp(1, 12);
        let sub_dt = dt / substeps as f32;
        for s in 0..substeps {
            let t_now = time + sub_dt * (s + 1) as f32;
            let p = XpbdParamsGpu {
                gravity_dt: [params.gravity.x, params.gravity.y, params.gravity.z, sub_dt],
                wind_drag: [
                    params.wind.x,
                    params.wind.y,
                    params.wind.z,
                    params.drag_coeff,
                ],
                damping_fric: [params.damping, params.friction, 0.0, t_now],
                counts: [bufs.node_count, 0, 0, bufs.collider_count],
                strand_cfg: [
                    bufs.strand_count,
                    params.thickness.to_bits(),
                    params.ftl_damping.to_bits(),
                    1,
                ],
            };
            q.write_buffer(&bufs.params, 0, bytemuck::bytes_of(&p));
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            gpu::dispatch(
                &mut enc,
                "hair xpbd predict",
                &self.predict,
                &bufs.bind_group,
                bufs.node_count.div_ceil(64),
                1,
                None,
            );
            gpu::dispatch(
                &mut enc,
                "hair xpbd chains",
                &self.solve_hair,
                &bufs.bind_group,
                bufs.strand_count.div_ceil(64),
                1,
                None,
            );
            gpu::dispatch(
                &mut enc,
                "hair xpbd finalize",
                &self.finalize,
                &bufs.bind_group,
                bufs.node_count.div_ceil(64),
                1,
                None,
            );
            q.submit([enc.finish()]);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use art::cloth::Pattern;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    fn wait<F: std::future::Future>(d: Option<&Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    fn gpu() -> Option<(Device, Queue)> {
        let instance = w::Instance::default();
        let adapter = wait(
            None,
            instance.request_adapter(&w::RequestAdapterOptions {
                power_preference: w::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            }),
        )
        .ok()?;
        wait(
            None,
            adapter.request_device(&w::DeviceDescriptor {
                label: Some("gpu_sim xpbd test device"),
                ..Default::default()
            }),
        )
        .ok()
    }

    fn read_buf<T: Pod>(d: &Device, q: &Queue, src: &Buffer, count: usize) -> Vec<T> {
        let bytes = (count * std::mem::size_of::<T>()) as u64;
        let staging = gpu::empty(
            d,
            "xpbd test readback",
            Usage::COPY_DST | Usage::MAP_READ,
            bytes as usize,
        );
        let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        q.submit([enc.finish()]);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        staging.map_async(w::MapMode::Read, .., move |r| {
            *slot.lock().unwrap() = Some(r);
        });
        wait(
            Some(d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap().to_vec();
        staging.unmap();
        bytemuck::cast_slice(&data).to_vec()
    }

    fn flat_panel(cols: usize, rows: usize, width: f32, length: f32, params: &ClothParams) -> ClothTopology {
        let pat = Pattern {
            width,
            hem: width,
            length,
            wrap: 0.0,
            trail: 0.0,
            pleats: 0.0,
            depth: 0.0,
        };
        ClothTopology::from_pattern(pat, cols, rows, params)
    }

    #[test]
    fn xpbd_cloth_convergence_wind_capsule_collision_and_tearing() {
        // 1. Convergence & wind drag response on a hanging panel.
        let mut params = ClothParams {
            stretch_compliance: 1.0e-6,
            bend_compliance: 1.0e-3,
            wind: vec3(0.0, 0.0, -8.0),
            drag_coeff: 0.8,
            substeps: 6,
            iterations: 6,
            ..Default::default()
        };
        let topo = flat_panel(6, 6, 0.6, 0.8, &params);
        let mut sim = XpbdClothSim::new(topo, params);
        let pin_count = 7;
        let initial_pins = sim.positions[..pin_count].to_vec();
        for _ in 0..60 {
            sim.step(1.0 / 60.0);
        }
        assert!(sim.positions.iter().all(|p| p.is_finite()));
        assert_eq!(&sim.positions[..pin_count], initial_pins.as_slice(), "pinned top row must remain fixed");
        // Wind along -Z must billow the lower hem in -Z.
        let hem_z: f32 = sim.positions[sim.positions.len() - pin_count..]
            .iter()
            .map(|p| p.z)
            .sum::<f32>()
            / pin_count as f32;
        assert!(hem_z < -0.10, "expected wind along -Z to billow hem, got hem_z={hem_z}");
        assert!(
            sim.max_edge_strain() < 0.08,
            "expected tight XPBD stretch convergence, got {:.4}",
            sim.max_edge_strain()
        );

        // 2. Capsule body-collider non-penetration with Coulomb friction.
        params.wind = Vec3::ZERO;
        let topo_col = flat_panel(8, 8, 0.8, 0.9, &params);
        let mut sim_col = XpbdClothSim::new(topo_col, params);
        let capsule = ClothCollider::Capsule {
            a: vec3(0.0, -0.35, 0.08),
            b: vec3(0.0, -0.65, 0.08),
            radius: 0.22,
        };
        sim_col.colliders.push(capsule);
        for _ in 0..90 {
            sim_col.step(1.0 / 60.0);
        }
        for (idx, &p) in sim_col.positions.iter().enumerate() {
            assert!(p.is_finite(), "vertex {idx} became non-finite");
            if sim_col.inv_masses[idx] > 0.0 {
                let (spine, r) = capsule.closest_spine_point(p);
                let dist = p.distance(spine);
                assert!(
                    dist >= r - 1e-3,
                    "cloth vertex {idx} penetrated capsule: dist={dist} < r={r}"
                );
            }
        }

        // 3. Opt-in strain-based tearing cleanly splits overstretched edges without NaNs or explosion.
        let tear_params = ClothParams {
            gravity: Vec3::ZERO,
            stretch_compliance: 1.0e-5,
            substeps: 4,
            iterations: 4,
            max_stretch_ratio: Some(1.30),
            ..Default::default()
        };
        let topo_tear = flat_panel(4, 4, 0.4, 0.4, &tear_params);
        let mut sim_tear = XpbdClothSim::new(topo_tear, tear_params);
        // Pin bottom row too and pull it violently downward past the 1.30 tear threshold!
        let cols = 5;
        let last_row = sim_tear.positions.len() - cols;
        for c in 0..cols {
            let idx = last_row + c;
            let p = sim_tear.positions[idx];
            sim_tear.set_pin_target(idx, p - vec3(0.0, 0.8, 0.0));
        }
        for _ in 0..30 {
            sim_tear.step(1.0 / 60.0);
        }
        assert!(sim_tear.torn_edge_count() > 0, "expected edges to tear past max_stretch_ratio=1.30");
        assert!(!sim_tear.tears.is_empty());
        assert!(
            sim_tear.triangle_active.iter().any(|&a| !a),
            "triangles across torn seam should deactivate cleanly"
        );
        assert!(
            sim_tear
                .positions
                .iter()
                .all(|p| p.is_finite() && p.abs().max_element() < 20.0),
            "tearing must never produce NaNs or exploding vertices"
        );
    }

    #[test]
    fn hair_strand_root_lock_inertia_skull_collision_and_card_skinning() {
        let mut guides = Vec::new();
        for s in 0..8 {
            let angle = (s as f32 / 8.0) * TAU;
            let root = vec3(angle.cos() * 0.09, 0.12, angle.sin() * 0.09);
            let dir = vec3(angle.cos() * 0.15, -1.0, angle.sin() * 0.15).normalize();
            let pts: Vec<Vec3> = (0..=6).map(|k| root + dir * (0.045 * k as f32)).collect();
            guides.push(GuideStrandInput {
                rest_local_points: pts,
                stiffness: 0.15,
                seed: s as u32 + 1,
            });
        }
        let skull = ClothCollider::Sphere {
            center: vec3(0.0, 0.02, 0.0),
            radius: 0.11,
        };
        let neck_shoulders = ClothCollider::Capsule {
            a: vec3(-0.18, -0.14, 0.0),
            b: vec3(0.18, -0.14, 0.0),
            radius: 0.08,
        };
        let params = HairSimParams {
            wind: vec3(2.5, 0.0, 0.0),
            inertia: 0.9,
            ..Default::default()
        };
        let mut head = Mat4::from_translation(vec3(0.0, 1.65, 0.0));
        let mut hair = HairStrandGroomSim::new(&guides, vec![skull, neck_shoulders], head, params);

        // Bind synthetic hair-card render vertices to the guide strands.
        let card_verts: Vec<Vec3> = (0..16)
            .map(|i| vec3(0.095, 0.12 - (i as f32) * 0.015, 0.02))
            .collect();
        let bindings = hair.bind_render_vertices(&card_verts, 4);
        assert_eq!(bindings.len(), card_verts.len());

        // Move and turn the head smoothly over 45 frames.
        for frame in 1..=45 {
            let t = frame as f32 / 60.0;
            head = Mat4::from_translation(vec3(t * 0.6, 1.65, 0.0))
                * Mat4::from_rotation_y(t * 1.4);
            hair.step(head, 1.0 / 60.0);
        }

        // 1. Every root stays locked strictly to the rotated/translated head bone.
        for (si, g) in guides.iter().enumerate() {
            let expected_root = head.transform_point3(g.rest_local_points[0]);
            let live_root = hair.strand_positions(si)[0];
            assert!(
                live_root.distance(expected_root) < 1e-5,
                "strand {si} root drifted from head bone: {live_root} vs {expected_root}"
            );
        }

        // 2. Non-root nodes preserve rest segment lengths and never penetrate skull/shoulders.
        assert!(
            hair.max_segment_error() < 0.03,
            "hair segment error too high: {}",
            hair.max_segment_error()
        );
        for (si, s) in hair.strands.iter().enumerate() {
            for k in 1..s.count {
                let p = hair.positions[s.first + k];
                assert!(p.is_finite());
                for &wc in &hair.world_colliders {
                    let (spine, r) = wc.closest_spine_point(p);
                    assert!(
                        p.distance(spine) >= r - 1e-3,
                        "strand {si} node {k} penetrated collider: dist={} < r={r}",
                        p.distance(spine)
                    );
                }
            }
        }

        // 3. Inertia + wind produce non-trivial tip motion reflected into skinned render cards.
        let mut skinned = vec![Vec3::ZERO; card_verts.len()];
        hair.skin_render_vertices(&bindings, &mut skinned);
        let root_base = head.transform_point3(card_verts[0]);
        let tip_base = head.transform_point3(*card_verts.last().unwrap());
        assert!(skinned[0].distance(root_base) < 0.03, "root card vertex should stay anchored");
        assert!(
            skinned.last().unwrap().distance(tip_base) > 0.01,
            "tip card vertex should deform smoothly with simulated guide strands"
        );
    }

    #[test]
    fn gpu_sim_xpbd_cloth_and_hair_match_invariants() {
        let Some((d, q)) = gpu() else {
            eprintln!("[gpu_sim::tests] skipping GPU test: no adapter available");
            return;
        };
        let runner = GpuXpbdRunner::new(&d);

        // 1. GPU XPBD Cloth: pinned top row, gravity, wind, rest-length preservation, capsule collider.
        let cloth_params = ClothParams {
            stretch_compliance: 1.0e-5,
            bend_compliance: 2.0e-3,
            wind: vec3(0.0, 0.0, -3.5),
            drag_coeff: 0.4,
            substeps: 6,
            iterations: 6,
            ..Default::default()
        };
        let topo = flat_panel(6, 5, 0.6, 0.75, &cloth_params);
        let mut cpu_cloth = XpbdClothSim::new(topo, cloth_params);
        let capsule = ClothCollider::Capsule {
            a: vec3(0.0, -0.32, 0.12),
            b: vec3(0.0, -0.62, 0.12),
            radius: 0.16,
        };
        cpu_cloth.colliders.push(capsule);
        let cloth_bufs = runner.upload_cloth(&d, &cpu_cloth);
        for frame in 0..45 {
            cpu_cloth.step(1.0 / 60.0);
            runner.step_cloth(&d, &q, &cloth_bufs, &cloth_params, 1.0 / 60.0, frame as f32 / 60.0);
        }
        let gpu_nodes: Vec<SimNodeGpu> = read_buf(&d, &q, &cloth_bufs.nodes, cloth_bufs.node_count as usize);
        let pin_count = 7usize;
        for i in 0..pin_count {
            let gp = Vec3::from_slice(&gpu_nodes[i].pos_inv_mass[..3]);
            assert!(
                gp.distance(cpu_cloth.pin_targets[i]) < 1e-5,
                "GPU cloth pinned vertex {i} drifted"
            );
        }
        let mut contacted = 0usize;
        for (idx, n) in gpu_nodes.iter().enumerate() {
            let gp = Vec3::from_slice(&n.pos_inv_mass[..3]);
            assert!(gp.is_finite(), "GPU cloth node {idx} non-finite");
            if n.pos_inv_mass[3] > 0.0 {
                let (spine, r) = capsule.closest_spine_point(gp);
                let dist = gp.distance(spine);
                assert!(
                    dist >= r - 1e-3,
                    "GPU cloth node {idx} penetrated capsule: {dist} < {r}"
                );
                if dist <= r + 0.05 {
                    contacted += 1;
                }
            }
        }
        assert!(contacted > 0, "expected cloth to drape against capsule collider");
        let mut max_gpu_strain = 0.0f32;
        for c in &cpu_cloth.distance_constraints {
            let pa = Vec3::from_slice(&gpu_nodes[c.a as usize].pos_inv_mass[..3]);
            let pb = Vec3::from_slice(&gpu_nodes[c.b as usize].pos_inv_mass[..3]);
            max_gpu_strain = max_gpu_strain.max((pa.distance(pb) / c.rest_length - 1.0).abs());
        }
        assert!(
            max_gpu_strain < 0.06,
            "GPU cloth distance constraints did not preserve rest lengths: max_strain={max_gpu_strain}"
        );
        // Verify CPU and GPU lower-hem center heights stay in close agreement.
        let hem_start = gpu_nodes.len() - pin_count;
        let gpu_hem_y: f32 = gpu_nodes[hem_start..]
            .iter()
            .map(|n| n.pos_inv_mass[1])
            .sum::<f32>()
            / pin_count as f32;
        let cpu_hem_y: f32 = cpu_cloth.positions[hem_start..]
            .iter()
            .map(|p| p.y)
            .sum::<f32>()
            / pin_count as f32;
        assert!(
            (gpu_hem_y - cpu_hem_y).abs() < 0.15,
            "CPU ({cpu_hem_y}) and GPU ({gpu_hem_y}) cloth hem heights diverged"
        );

        // 2. GPU XPBD Hair-Strand Guide Chains: root lock, segment rest lengths, skull non-penetration.
        let mut guides = Vec::new();
        for s in 0..6 {
            let a = (s as f32 / 6.0) * TAU;
            let root = vec3(a.cos() * 0.1, 0.14, a.sin() * 0.1);
            let dir = vec3(a.cos() * 0.1, -1.0, a.sin() * 0.1).normalize();
            guides.push(GuideStrandInput {
                rest_local_points: (0..=5).map(|k| root + dir * (0.05 * k as f32)).collect(),
                stiffness: 0.12,
                seed: s as u32 + 10,
            });
        }
        let skull = ClothCollider::Sphere {
            center: vec3(0.0, 0.0, 0.0),
            radius: 0.12,
        };
        let hair_params = HairSimParams {
            wind: vec3(2.0, 0.0, 0.0),
            ..Default::default()
        };
        let head = Mat4::from_translation(vec3(0.0, 1.7, 0.0));
        let cpu_hair = HairStrandGroomSim::new(&guides, vec![skull], head, hair_params);
        let hair_bufs = runner.upload_hair(&d, &cpu_hair);
        for frame in 0..40 {
            runner.step_hair(&d, &q, &hair_bufs, &hair_params, 1.0 / 60.0, frame as f32 / 60.0);
        }
        let gpu_hair: Vec<SimNodeGpu> = read_buf(&d, &q, &hair_bufs.nodes, hair_bufs.node_count as usize);
        let world_skull = skull.transform(head);
        for (si, s) in cpu_hair.strands.iter().enumerate() {
            let root_gpu = Vec3::from_slice(&gpu_hair[s.first].pos_inv_mass[..3]);
            let root_expected = head.transform_point3(guides[si].rest_local_points[0]);
            assert!(
                root_gpu.distance(root_expected) < 1e-5,
                "GPU hair strand {si} root drifted"
            );
            for k in 1..s.count {
                let pa = Vec3::from_slice(&gpu_hair[s.first + k - 1].pos_inv_mass[..3]);
                let pb = Vec3::from_slice(&gpu_hair[s.first + k].pos_inv_mass[..3]);
                assert!(pb.is_finite());
                let rest = cpu_hair.rest_segment_lengths[s.first + k];
                let err = (pa.distance(pb) - rest).abs() / rest;
                assert!(err < 0.05, "GPU hair strand {si} seg {k} stretched by {err}");
                let (spine, r) = world_skull.closest_spine_point(pb);
                assert!(
                    pb.distance(spine) >= r - 1e-3,
                    "GPU hair strand {si} node {k} penetrated skull: {} < {r}",
                    pb.distance(spine)
                );
            }
        }

        // 3. GPU XPBD Cloth Tearing: edges exceeding max_stretch_ratio tear cleanly without NaNs.
        let tear_params = ClothParams {
            gravity: Vec3::ZERO,
            stretch_compliance: 1.0e-5,
            substeps: 4,
            iterations: 4,
            max_stretch_ratio: Some(1.30),
            ..Default::default()
        };
        let topo_tear = flat_panel(4, 4, 0.4, 0.4, &tear_params);
        let mut cpu_tear = XpbdClothSim::new(topo_tear, tear_params);
        let cols = 5usize;
        let last_row = cpu_tear.positions.len() - cols;
        for c in 0..cols {
            let idx = last_row + c;
            let p = cpu_tear.positions[idx];
            cpu_tear.set_pin_target(idx, p - vec3(0.0, 0.7, 0.0));
        }
        let tear_bufs = runner.upload_cloth(&d, &cpu_tear);
        for frame in 0..10 {
            runner.step_cloth(&d, &q, &tear_bufs, &tear_params, 1.0 / 60.0, frame as f32 / 60.0);
        }
        let gpu_dists: Vec<DistanceConstraintGpu> =
            read_buf(&d, &q, &tear_bufs.dist_constraints, cpu_tear.distance_constraints.len());
        let gpu_tear_nodes: Vec<SimNodeGpu> =
            read_buf(&d, &q, &tear_bufs.nodes, tear_bufs.node_count as usize);
        let torn_gpu = gpu_dists.iter().filter(|c| (c.flags & 1) != 0).count();
        assert!(torn_gpu > 0, "expected GPU XPBD distance constraints to tear past 1.30 ratio");
        assert!(
            gpu_tear_nodes
                .iter()
                .all(|n| n.pos_inv_mass[..3].iter().all(|v| v.is_finite() && v.abs() < 20.0)),
            "GPU cloth tearing must remain finite and bounded"
        );
    }
}
