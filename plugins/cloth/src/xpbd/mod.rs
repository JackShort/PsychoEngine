//! Interactive presentation-only XPBD cloth and Verlet/FTL hair-strand groom simulation.
//!
//! All solvers in this module are strictly presentation-side and completely decoupled from
//! PsychoEngine's deterministic 60 Hz gameplay simulation (`world::Run`). Both CPU reference
//! solvers (`XpbdClothSim`, `HairStrandGroomSim`) and the WebGPU compute runner (`GpuXpbdRunner`
//! executing `shaders/sim_xpbd.wgsl`) share identical constraints, colliders, and bounds.
pub mod cloth_wrap;
mod limbs;
mod stand_in;
mod surroundings;
use cloth_wrap::When;
use ::render::gpu;
pub use ::render::gpu_sim::{
    FilmMotion, Held, HeldSimHandle, MAX_SIM_DT, PartDiscovery, PieceStreamDesc,
    PresentationSimHandle, PresentationSimHost, SheetBox, SimPieceKey, SimPrograms, Surroundings,
};
use art::cloth::{
    ClothCollider, ClothParams, ClothTopology, ConstraintBatch, DihedralBendConstraint,
    DistanceConstraint,
};
use art::*;
use bytemuck::{Pod, Zeroable};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use wgpu::{self as w, Buffer, BufferUsages as Usage, CommandEncoder, Device, Queue};

pub const XPBD_WGSL: &str = world::wgsl!("../../shaders/sim_xpbd.wgsl");

/// Maximum guide strands extracted automatically per hair-strand groom piece.
const MAX_LIVE_GUIDES: usize = 4096;
/// Maximum colliders bound per live cloth or groom instance.
const MAX_LIVE_COLLIDERS: usize = 64;
/// Maximum vertex span (relative to piece `base_vertex`) admitted into a live delta bank.
const MAX_PIECE_VERTEX_SPAN: u32 = 1_048_576;
/// Maximum total delta-bank bytes reserved for presentation simulation in `Visuals::deltas`
/// (clamped at runtime to `device.limits().max_storage_buffer_binding_size`).
const MAX_SIM_DELTA_BYTES: usize = 256 * 1024 * 1024;
/// Vertices of a fine cloth mesh to bind per frame, about 3 ms in a browser.
const FITTED_PER_FRAME: usize = 1024;
/// Bytes per vertex in `deformation.wgsl` `Sample::Frame` stream banks (`[pos: vec4f, norm: vec4f]`).
const STREAM_VERTEX_BYTES: u32 = 32;
/// Horizontal wind direction matching `model_wind` in `main.wgsl`.
const SCENE_WIND_DIR: Vec3 = vec3(0.9325048, 0.0, 0.3611576);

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
    pub a_back: [f32; 4],
    pub b_back: [f32; 4],
}

impl ColliderGpu {
    fn new(now: ClothCollider, before: ClothCollider) -> Self {
        let (a, b, radius) = now.endpoints_radius();
        let (c, d, _) = before.endpoints_radius();
        Self {
            a_radius: a.extend(radius).to_array(),
            b_margin: b.extend(0.).to_array(),
            a_back: (c - a).extend(0.).to_array(),
            b_back: (d - b).extend(0.).to_array(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
pub struct StrandDescGpu {
    pub first_node: u32,
    pub node_count: u32,
    pub pad: u32,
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

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
struct PoseSyncParamsGpu {
    root_x: [f32; 4],
    root_y: [f32; 4],
    root_z: [f32; 4],
    carry_x: [f32; 4],
    carry_y: [f32; 4],
    carry_z: [f32; 4],
    shift: [f32; 4],
    cfg: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
struct EmitParamsGpu {
    counts: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Debug)]
struct HairBindGpu {
    guides: [u32; 4],
    t: [f32; 4],
    weights: [f32; 4],
    meta: [u32; 4],
}

/// The wind on cloth at a time. The shader gets it from here, because each kernel would round it
/// another way, and the bending of a flat cloth turns that into millimetres.
fn cloth_wind(params: &ClothParams, time: f32) -> Vec3 {
    params.wind * (1.0 + 0.2 * (time * 4.3).sin())
}

/// The gusts in hair run over the ground. This is how much later they come, in seconds within one
/// gust, because the origin of the world has moved: with it they go on where they were.
fn gust_lag(origin: Vec3) -> f32 {
    let phase = f64::from(origin.x) * 2.3 + f64::from(origin.z) * 1.9;
    ((phase % std::f64::consts::TAU) / 4.7) as f32
}

/// Substeps for a frame of `dt` seconds. The setting counts them for 1/60 s, so that a
/// substep, and with it how stiff the cloth is, lasts about as long at any frame rate.
fn cloth_substeps(params: &ClothParams, dt: f32) -> u32 {
    ((params.substeps.clamp(1, 16) as f32 * dt * 60.).round() as u32).max(1)
}

/// Solver iterations for a cloth that takes so many `pixels` across. A flag that hangs in the
/// wind is off by 3 % of its length with half of them, and by 9 % with a quarter: two pixels at most.
fn cloth_iterations(params: &ClothParams, pixels: f32) -> u32 {
    let all = params.iterations.clamp(1, 16);
    ((all as f32 * pixels / 80.).ceil() as u32).clamp(1, all)
}

/// The same for hair, and how many of the setting's substeps one of them stands for.
fn hair_substeps(params: &HairSimParams, dt: f32) -> (u32, f32) {
    let asked = params.substeps.clamp(1, 12) as f32 * dt * 60.;
    let substeps = (asked.round() as u32).max(1);
    (substeps, asked / substeps as f32)
}

/// The head moves once in every 1/60 s of a longer frame, as it would at 60 frames per second:
/// how many of those moves are left when `left` substeps are, and how many there are.
fn head_moves(dt: f32, left: u32, substeps: u32) -> [u32; 2] {
    let moves = ((dt * 60.).round() as u32).max(1);
    [left * moves / substeps, moves]
}

/// Recorded strain-based cloth tear event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TearEvent {
    #[cfg(test)]
    pub constraint_index: usize,
    #[cfg(test)]
    pub edge: (u32, u32),
    #[cfg(test)]
    pub strain_ratio: f32,
    #[cfg(test)]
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
    /// Where `colliders` were a frame ago. Missing ones have not moved.
    colliders_before: Vec<ClothCollider>,
    /// The bodies and the ground near it.
    around: surroundings::Around,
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
            colliders_before: Vec::new(),
            around: Default::default(),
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

    /// Move the colliders over the next frame, or put them there at once.
    fn set_colliders(&mut self, now: Vec<ClothCollider>, at_once: bool) {
        self.colliders_before = std::mem::replace(&mut self.colliders, now);
        // A limb that was nowhere comes from no direction.
        for (before, now) in self.colliders_before.iter_mut().zip(&self.colliders) {
            if matches!(before, ClothCollider::Sphere { radius, .. } if *radius == 0.) {
                *before = *now;
            }
        }
        if at_once {
            self.colliders_before.clear();
        }
    }

    fn collider_before(&self, i: usize) -> ClothCollider {
        self.colliders_before.get(i).copied().unwrap_or(self.colliders[i])
    }

    /// Explicitly pin or move a single attachment vertex.
    #[cfg(test)]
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

    fn hold(&self) -> HeldCloth {
        let torn = (!self.tears.is_empty()).then(|| {
            Box::new(Torn {
                edges: self.distance_constraints.iter().map(|c| c.torn).collect(),
                bends: self.bend_constraints.iter().map(|c| c.active).collect(),
                triangles: self.triangle_active.clone(),
                tears: self.tears.clone(),
            })
        });
        HeldCloth {
            points: [&self.positions, &self.prev_positions, &self.velocities].map(|v| v.clone()),
            colliders: self.colliders.clone(),
            around: self.around.clone(),
            time: self.time,
            torn,
        }
    }

    /// Take all of it along with the origin of a streamed world.
    fn shift(&mut self, by: Vec3) {
        let to = Mat4::from_translation(by);
        for p in self.positions.iter_mut().chain(&mut self.prev_positions).chain(&mut self.pin_targets) {
            *p += by;
        }
        for c in self.colliders.iter_mut().chain(&mut self.colliders_before) {
            *c = c.transform(to);
        }
        self.around.shift(by);
    }

    fn resume(&mut self, held: &HeldCloth) {
        self.mend(held.torn.as_deref());
        let [positions, prev, velocities] = &held.points;
        self.positions.clone_from(positions);
        self.prev_positions.clone_from(prev);
        self.velocities.clone_from(velocities);
        self.colliders.clone_from(&held.colliders);
        self.around.clone_from(&held.around);
        self.time = held.time;
        self.recompute_normals();
    }

    /// Take over the tears of another moment, or have none.
    fn mend(&mut self, torn: Option<&Torn>) {
        if torn.is_none() && self.tears.is_empty() {
            return;
        }
        for (i, c) in self.distance_constraints.iter_mut().enumerate() {
            c.torn = torn.is_some_and(|t| t.edges[i]);
        }
        for (i, c) in self.bend_constraints.iter_mut().enumerate() {
            c.active = torn.is_none_or(|t| t.bends[i]);
        }
        for (i, active) in self.triangle_active.iter_mut().enumerate() {
            *active = torn.is_none_or(|t| t.triangles[i]);
        }
        self.tears = torn.map_or_else(Vec::new, |t| t.tears.clone());
    }

    /// Advance the presentation cloth simulation by `dt` seconds (clamped to `[0, 0.05]`).
    pub fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        if dt <= 0.0 || self.positions.is_empty() {
            return;
        }
        let substeps = cloth_substeps(&self.params, dt);
        let iterations = self.params.iterations.clamp(1, 16);
        let sub_dt = dt / substeps as f32;
        let inv_dt2 = 1.0 / (sub_dt * sub_dt).max(1e-10);
        let n_verts = self.positions.len();
        let mut aero_forces = vec![Vec3::ZERO; n_verts];
        let mut dist_lambdas = vec![0.0f32; self.distance_constraints.len()];
        let mut bend_lambdas = vec![0.0f32; self.bend_constraints.len()];

        for left in (1..=substeps).rev() {
            self.time += sub_dt;
            aero_forces.fill(Vec3::ZERO);

            // 1. Triangle-normal aerodynamic wind drag: F = c_drag * A * dot(n, v_rel) * n.
            if self.params.drag_coeff > 0.0 || self.params.lift_coeff > 0.0 {
                let wind = cloth_wind(&self.params, self.time);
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
                    // Held points cross the frame's distance evenly.
                    let step = (self.pin_targets[i] - self.positions[i]) / left as f32;
                    self.prev_positions[i] = self.positions[i];
                    self.positions[i] += step;
                    self.velocities[i] = (step / sub_dt).clamp_length_max(40.0);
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
                    let len = e.length();
                    let axis = e / len;
                    // Signed angle and its falling gradient. Both stay exact
                    // for a flat pair, where the sine of the angle is 0.
                    let angle = axis.dot(u1.cross(u2)).atan2(u1.dot(u2));
                    let g1 = u1 / l1;
                    let g2 = u2 / l2;
                    let q2 = g1 * len;
                    let q3 = g2 * len;
                    let q1 = -(g1 * a.dot(axis) + g2 * b.dot(axis));
                    let q0 = -(q1 + q2 + q3);
                    let grad_sum = w0 * q0.length_squared()
                        + w1 * q1.length_squared()
                        + w2 * q2.length_squared()
                        + w3 * q3.length_squared();
                    let alpha = bc.compliance * inv_dt2;
                    let denom = grad_sum + alpha;
                    if denom <= 1e-12 {
                        continue;
                    }
                    let c_val = angle - bc.rest_angle;
                    let factor = (c_val + alpha * bend_lambdas[bi]) / denom;
                    bend_lambdas[bi] -= factor;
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
            let back = (left - 1) as f32 / substeps as f32;
            let colliders: Vec<ClothCollider> = (0..self.colliders.len())
                .map(|i| self.colliders[i].back(self.collider_before(i), back))
                .collect();
            for i in 0..n_verts {
                if self.inv_masses[i] <= 0.0 {
                    continue;
                }
                let start = self.prev_positions[i];
                let mut pos = self.positions[i];
                let mut prev = start;
                // `carried` is how far the surface has moved along with the point.
                let rub = |pos: Vec3, prev: Vec3, normal: Vec3, depth: f32, carried: Vec3| {
                    let disp = pos - prev;
                    let disp_n = normal * disp.dot(normal);
                    let along = carried - normal * carried.dot(normal);
                    let disp_t = disp - disp_n - along;
                    let t_len = disp_t.length();
                    let damp_t = if t_len > 1e-6 {
                        (1.0 - (friction * (0.5 + depth / t_len.max(1e-4))).min(1.0)).max(0.0)
                    } else {
                        0.0
                    };
                    pos - (disp_n + along + disp_t * damp_t)
                };
                for &col in &colliders {
                    if let Some((pushed, normal, depth)) = col.push_out(pos, thickness) {
                        pos = pushed;
                        prev = rub(pos, prev, normal, depth, Vec3::ZERO);
                    }
                }
                if !self.around.is_empty() {
                    let step = 1.0 / substeps as f32;
                    pos = self.around.meet(pos, start, back, step, thickness, |m| prev = rub(m.pos, prev, m.normal, m.depth, m.carried));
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
                    #[cfg(test)]
                    constraint_index: ci,
                    #[cfg(test)]
                    edge: (c.a, c.b),
                    #[cfg(test)]
                    strain_ratio: ratio,
                    #[cfg(test)]
                    position: 0.5 * (self.positions[a] + self.positions[b]),
                });
                let _ = (ci, ratio);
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

    #[cfg(test)]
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
}

impl GuideStrandInput {
    /// Construct guide chains from cooked `art::visual::groom::CardGroomMetadata`.
    pub fn from_card_metadata(
        meta: &art::visual::groom::CardGroomMetadata,
        segments: usize,
        stiffness: f32,
    ) -> Vec<Self> {
        let segs = segments.clamp(2, 256);
        meta.guide_roots
            .iter()
            .map(|root| {
                let origin = Vec3::from_array(root.position);
                let dir = Vec3::from_array(root.direction).normalize_or(Vec3::NEG_Y);
                let len = root.length.max(0.02);
                let pts = (0..=segs)
                    .map(|k| origin + dir * (len * (k as f32 / segs as f32)))
                    .collect();
                Self {
                    rest_local_points: pts,
                    stiffness,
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
    /// What `gust_lag` gives for the origin of the world.
    lag: f32,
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
            lag: 0.0,
        }
    }

    pub fn strand_count(&self) -> usize {
        self.strands.len()
    }

    #[cfg(test)]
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

    fn hold(&self) -> HeldHair {
        HeldHair {
            points: [&self.positions, &self.prev_positions, &self.velocities].map(|v| v.clone()),
            head: self.prev_head_transform,
            time: self.time,
        }
    }

    /// Take all of it along with the origin of a streamed world.
    fn shift(&mut self, by: Vec3) {
        let to = Mat4::from_translation(by);
        for p in self.positions.iter_mut().chain(&mut self.prev_positions) {
            *p += by;
        }
        self.head_transform = to * self.head_transform;
        self.prev_head_transform = to * self.prev_head_transform;
    }

    fn resume(&mut self, held: &HeldHair) {
        let [positions, prev, velocities] = &held.points;
        self.positions.clone_from(positions);
        self.prev_positions.clone_from(prev);
        self.velocities.clone_from(velocities);
        self.head_transform = held.head;
        self.prev_head_transform = held.head;
        self.time = held.time;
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

        let before = std::mem::replace(&mut self.prev_head_transform, head_transform);
        self.head_transform = head_transform;

        let (substeps, share) = hair_substeps(&self.params, dt);
        let sub_dt = dt / substeps as f32;
        let damp = (-self.params.damping.max(0.0) * sub_dt).exp();
        let ftl_damp = self.params.ftl_damping.clamp(0.0, 0.95);
        let thickness = self.params.thickness.max(0.0);
        let friction = self.params.friction.clamp(0.0, 1.0);

        for left in (0..substeps).rev() {
            self.time += sub_dt;
            let [ahead, moves] = head_moves(dt, left, substeps);
            let back = ahead as f32 / moves as f32;
            self.world_colliders.clear();
            self.world_colliders.extend(
                self.local_colliders
                    .iter()
                    .map(|c| c.transform(head_transform).back(c.transform(before), back)),
            );
            for s in &self.strands {
                // 1. Lock root strictly to head bone transform.
                let root = self.rest_local[s.first];
                let root_target = head_transform.transform_point3(root);
                let lag = (before.transform_point3(root) - root_target) * back;
                let root_world = root_target + lag;
                self.positions[s.first] = root_world;
                self.prev_positions[s.first] = root_world;
                self.velocities[s.first] = Vec3::ZERO;

                // 2. Verlet prediction with gravity + spatially varying wind flutter.
                for i in (s.first + 1)..(s.first + s.count) {
                    let pos = self.positions[i];
                    let t = self.param_t[i];
                    let flutter = 1.0
                        + 0.28 * ((self.time - self.lag) * 4.7 + pos.x * 2.3 + pos.z * 1.9 + t * TAU).sin();
                    let wind_local = self.params.wind * flutter;
                    let v_rel = wind_local - self.velocities[i];
                    let wind_acc =
                        v_rel * (self.params.drag_coeff * (0.45 + 0.15 * v_rel.length()));
                    let vel = ((self.velocities[i] + (self.params.gravity + wind_acc) * sub_dt)
                        * damp)
                        .clamp_length_max(40.0);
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
                        let shape_w = (s.stiffness * (1.0 - t) * (1.0 - t)).clamp(0.0, 0.5);
                        let shape_w = 1.0 - (1.0 - shape_w).powf(share);
                        if shape_w > 1e-5 {
                            let target = head_transform.transform_point3(self.rest_local[ib]) + lag;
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
                        ((self.positions[i] - self.prev_positions[i]) / sub_dt).clamp_length_max(40.0);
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
        let k = k_nearest.clamp(1, 4).min(self.strands.len());
        if self.strands.is_empty() {
            return vec![HairRenderBinding::default(); local_vertices.len()];
        }
        let rest = |s: &StrandRange| &self.rest_local[s.first..s.first + s.count];
        let boxes: Vec<(Vec3, Vec3)> = self
            .strands
            .iter()
            .map(|s| rest(s).iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), &p| (lo.min(p), hi.max(p))))
            .collect();
        // Rounding moves a distance by far less than this share of the coordinates.
        let slack = 1e-5 * boxes.iter().fold(0.0f32, |m, (lo, hi)| m.max(lo.abs().max(hi.abs()).max_element()));
        // Squared distance to one strand, and where on it that is.
        let nearest = |p: Vec3, s: &StrandRange| {
            let seg_count = s.count - 1;
            let mut min_d2 = f32::MAX;
            let mut best_t = 0.0f32;
            for (seg, ends) in rest(s).windows(2).enumerate() {
                let (a, ab) = (ends[0], ends[1] - ends[0]);
                let l2 = ab.length_squared();
                let u = if l2 > 1e-12 {
                    ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let d2 = p.distance_squared(a + ab * u);
                if d2 < min_d2 {
                    min_d2 = d2;
                    best_t = (seg as f32 + u) / seg_count as f32;
                }
            }
            (min_d2, best_t)
        };
        // Neighbours in the mesh mostly share their guides, so those of the last
        // vertex bound how far away the guides of this one can be.
        let mut last = [0u32; 4];
        for (slot, si) in last.iter_mut().enumerate().take(k) {
            *si = slot as u32;
        }
        local_vertices
            .iter()
            .map(|&p| {
                let bound = last[..k].iter().fold(0.0f32, |m, &si| m.max(nearest(p, &self.strands[si as usize]).0));
                let reach = bound.sqrt() * (1.0 + 1e-5) + slack + 1e-5 * p.abs().max_element();
                let mut best = [(f32::MAX, 0u32, 0.0f32); 4];
                let mut found = 0;
                for (si, (s, (lo, hi))) in self.strands.iter().zip(&boxes).enumerate() {
                    if p.distance_squared(p.clamp(*lo, *hi)) > reach * reach {
                        continue;
                    }
                    let (d2, t) = nearest(p, s);
                    // Of two guides at the same distance the first one stays ahead.
                    let at = best[..found].iter().position(|b| d2 < b.0).unwrap_or(found);
                    if at < k {
                        found = (found + 1).min(k);
                        best.copy_within(at..found - 1, at + 1);
                        best[at] = (d2, si as u32, t);
                    }
                }
                let mut bnd = HairRenderBinding {
                    rest_local_offset: p,
                    ..Default::default()
                };
                let mut sum_w = 0.0f32;
                for (slot, &(d2, si, t)) in best[..found].iter().enumerate() {
                    let w = 1.0 / (d2.sqrt() + 1e-3);
                    bnd.guides[slot] = si;
                    bnd.t[slot] = t;
                    bnd.weights[slot] = w;
                    sum_w += w;
                    last[slot] = si;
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

    #[cfg(test)]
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

/// Cloths of up to so many triangles share a dispatch, with a workgroup for each. Larger ones have
/// a dispatch for every batch. On an Apple GPU the two take the same time for one cloth at about
/// 4,000. On an NVIDIA GPU (RTX 4090 Laptop) that is at about 1,600 on Direct3D 12 and lower on
/// Vulkan, but eight together still gain at 6,400 on both, and each saves 1 to 2 ms of processor
/// time.
const SMALL_CLOTH_TRIANGLES: usize = 3200;

/// Real WebGPU compute runner executing `shaders/sim_xpbd.wgsl` for interactive
/// XPBD cloth meshes and hair-strand guide chains.
pub struct GpuXpbdRunner {
    layout: w::BindGroupLayout,
    live_layout: w::BindGroupLayout,
    uniform_align: u32,
    predict: w::ComputePipeline,
    cloth_air: w::ComputePipeline,
    predict_cloth: w::ComputePipeline,
    solve_distance: w::ComputePipeline,
    solve_bend: w::ComputePipeline,
    small_cloths: w::ComputePipeline,
    crew_layout: w::BindGroupLayout,
    solve_hair: w::ComputePipeline,
    finalize: w::ComputePipeline,
    sync_pose: w::ComputePipeline,
    emit_hair: w::ComputePipeline,
    wrapper: cloth_wrap::Pipelines,
}

/// The renderer keeps them from one level to the next.
struct Programs(Arc<GpuXpbdRunner>);

impl SimPrograms for Programs {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// One of a group that several threads may compile.
fn pipeline(d: &Device, module: &w::ShaderModule, entry: &'static str, layout: &w::PipelineLayout) -> w::ComputePipeline {
    let layout = layout.clone();
    gpu::compute(d, module, entry.into(), move |d, module| {
        d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    })
}

pub struct GpuXpbdBuffers {
    pub params: Buffer,
    pub nodes: Buffer,
    /// Where they begin in the buffer, in bytes.
    pub nodes_at: u64,
    pub dist_constraints: Buffer,
    pub colliders: Buffer,
    /// Strands of hair, or the fans of cloth.
    pub strands: Buffer,
    pub bend_constraints: Buffer,
    pub bind_group: w::BindGroup,
    pub node_count: u32,
    pub collider_count: u32,
    pub collider_capacity: u32,
    pub strand_count: u32,
    pub dist_batches: Vec<ConstraintBatch>,
    pub bend_batches: Vec<ConstraintBatch>,
}

impl GpuXpbdBuffers {
    pub fn node_range(&self) -> w::BindingResource<'_> {
        w::BindingResource::Buffer(w::BufferBinding {
            buffer: &self.nodes,
            offset: self.nodes_at,
            size: NonZeroU64::new(u64::from(self.node_count) * size_of::<SimNodeGpu>() as u64),
        })
    }

    pub fn gpu_bytes(&self) -> usize {
        [
            &self.params,
            &self.nodes,
            &self.dist_constraints,
            &self.colliders,
            &self.strands,
            &self.bend_constraints,
        ]
        .into_iter()
        .map(|b| b.size() as usize)
        .sum()
    }
}

struct GpuLiveAttachment {
    bufs: GpuXpbdBuffers,
    pose_sync: Buffer,
    rest_local: Buffer,
    emit_params: Buffer,
    emit_aux: Buffer,
    live_bind_group: w::BindGroup,
    render_vertex_count: u32,
    /// For a small cloth. Then `bufs` has only what `sync_pose` and `cloth_wrap` read.
    seat: Option<Seat>,
    /// What the crew's dispatch does with this cloth next.
    entry: SmallClothGpu,
    bytes: usize,
}

/// What the kernels read of a cloth's settings, for substeps of `sub_dt` seconds.
fn cloth_entry(params: &ClothParams, sub_dt: f32) -> XpbdParamsGpu {
    let tear = params.max_stretch_ratio.unwrap_or(0.);
    XpbdParamsGpu {
        gravity_dt: params.gravity.extend(sub_dt).to_array(),
        wind_drag: [0., 0., 0., params.drag_coeff],
        damping_fric: [params.damping, params.friction, tear, 0.],
        counts: [0; 4],
        strand_cfg: [0, params.thickness.to_bits(), params.lift_coeff.to_bits(), 0],
    }
}

/// `SmallCloth` in the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SmallClothGpu {
    params: XpbdParamsGpu,
    winds: [[f32; 4]; 32],
}

/// Small cloths that were attached together. They share their buffers, so that one dispatch solves
/// them all, each in its own workgroup.
struct Crew {
    entries: Buffer,
    bind_group: w::BindGroup,
    count: usize,
}

/// Bytes of the buffers that hold a cloth's nodes, distance constraints and bend constraints.
fn table_bytes(sim: &XpbdClothSim) -> [usize; 3] {
    [
        sim.positions.len().next_multiple_of(256 / size_of::<SimNodeGpu>()) * size_of::<SimNodeGpu>(),
        sim.distance_constraints.len() * size_of::<DistanceConstraintGpu>(),
        sim.bend_constraints.len() * size_of::<BendConstraintGpu>(),
    ]
}

/// How many of the small cloths each crew takes, in their order, so that no shared buffer
/// outgrows what a shader can bind and no dispatch has too many workgroups.
fn crew_sizes(tables: &[[usize; 3]], most_bytes: usize, most: usize) -> Vec<usize> {
    let mut crews = vec![];
    let (mut count, mut sum) = (0, [0; 3]);
    for own in tables {
        let with = [0, 1, 2].map(|i| sum[i] + own[i]);
        if count > 0 && (count == most || with.iter().any(|&b| b > most_bytes)) {
            crews.push(count);
            (count, sum) = (0, [0; 3]);
        }
        count += 1;
        sum = [0, 1, 2].map(|i| sum[i] + own[i]);
    }
    crews.extend((count > 0).then_some(count));
    crews
}

/// The place of a small cloth in its crew.
#[derive(Clone, Copy)]
struct Seat {
    crew: usize,
    slot: usize,
    table: u32,
    collider_first: u32,
}

/// Fills up to the next offset at which a buffer may be bound. Returns the index there.
fn align_bindable<T: Pod>(v: &mut Vec<T>) -> usize {
    v.resize(v.len().next_multiple_of(256 / size_of::<T>()), T::zeroed());
    v.len()
}

#[derive(Clone, Copy)]
struct PreparedGpuDispatch {
    substeps: u32,
    iterations: u32,
    is_hair: bool,
}

fn affine_rows(m: Mat4) -> ([f32; 4], [f32; 4], [f32; 4]) {
    (
        m.row(0).to_array(),
        m.row(1).to_array(),
        m.row(2).to_array(),
    )
}

fn upload_or_zero<T: Pod>(d: &Device, label: &str, usage: Usage, slice: &[T]) -> Buffer {
    if slice.is_empty() {
        let z = [T::zeroed()];
        gpu::upload(d, label, usage, &z)
    } else {
        gpu::upload(d, label, usage, slice)
    }
}

/// One pass for a whole simulation. A pass for each of its few hundred small
/// dispatches took several milliseconds of processor time.
fn simulation_pass(enc: &mut w::CommandEncoder) -> w::ComputePass<'_> {
    enc.begin_compute_pass(&w::ComputePassDescriptor { label: Some("presentation simulation"), timestamp_writes: None })
}

fn dispatch_dyn(pass: &mut w::ComputePass, pipe: &w::ComputePipeline, bg: &w::BindGroup, dynamic_offset: u32, groups_x: u32) {
    if groups_x == 0 {
        return;
    }
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, bg, &[dynamic_offset]);
    pass.dispatch_workgroups(groups_x, 1, 1);
}

fn dispatch_live(pass: &mut w::ComputePass, pipe: &w::ComputePipeline, bg0: &w::BindGroup, bg1: &w::BindGroup, groups_x: u32) {
    if groups_x == 0 {
        return;
    }
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, bg0, &[0]);
    pass.set_bind_group(1, bg1, &[]);
    pass.dispatch_workgroups(groups_x, 1, 1);
}

impl GpuXpbdRunner {
    pub fn new(d: &Device) -> Self {
        let module = gpu::module(d, "sim_xpbd compute", XPBD_WGSL.into());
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
        let uniform = |binding: u32, has_dynamic_offset: bool, min_size: Option<usize>| {
            w::BindGroupLayoutEntry {
                binding,
                visibility: w::ShaderStages::COMPUTE,
                ty: w::BindingType::Buffer {
                    ty: w::BufferBindingType::Uniform,
                    has_dynamic_offset,
                    min_binding_size: min_size.and_then(|s| NonZeroU64::new(s as u64)),
                },
                count: None,
            }
        };
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("sim_xpbd layout"),
            entries: &[
                uniform(0, true, Some(std::mem::size_of::<XpbdParamsGpu>())),
                storage(1, false),
                storage(2, false),
                storage(3, true),
                storage(4, true),
                storage(5, false),
            ],
        });
        let crew_layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("sim_xpbd small cloths layout"),
            entries: &[
                storage(0, true),
                storage(1, false),
                storage(2, false),
                storage(3, true),
                storage(4, true),
                storage(5, false),
            ],
        });
        let crew_pl = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("sim_xpbd small cloths pipeline layout"),
            bind_group_layouts: &[Some(&crew_layout)],
            immediate_size: 0,
        });
        let live_layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("sim_xpbd live wiring layout"),
            entries: &[
                uniform(0, false, None),
                storage(1, true),
                uniform(2, false, None),
                storage(3, false),
                storage(4, true),
            ],
        });
        let pl = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("sim_xpbd pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let live_pl = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("sim_xpbd live pipeline layout"),
            bind_group_layouts: &[Some(&layout), Some(&live_layout)],
            immediate_size: 0,
        });
        let make = |entry, layout: &w::PipelineLayout| pipeline(d, &module, entry, layout);
        let uniform_align = d.limits().min_uniform_buffer_offset_alignment.max(256);
        Self {
            layout,
            live_layout,
            uniform_align,
            predict: make("xpbd_predict", &pl),
            cloth_air: make("xpbd_cloth_air", &pl),
            predict_cloth: make("xpbd_predict_cloth", &pl),
            solve_distance: make("xpbd_solve_distance", &pl),
            solve_bend: make("xpbd_solve_bend", &pl),
            small_cloths: make("xpbd_small_cloths", &crew_pl),
            crew_layout,
            solve_hair: make("xpbd_solve_hair_chains", &pl),
            finalize: make("xpbd_collide_and_finalize", &pl),
            sync_pose: make("xpbd_sync_pose", &live_pl),
            emit_hair: make("xpbd_emit_hair_deltas", &live_pl),
            wrapper: cloth_wrap::Pipelines::new(d),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_buffers(
        &self,
        d: &Device,
        nodes: &[SimNodeGpu],
        dists: &[DistanceConstraintGpu],
        bends: &[BendConstraintGpu],
        colliders: &[ColliderGpu],
        strand_buf: Buffer,
        strand_count: usize,
        dist_batches: Vec<ConstraintBatch>,
        bend_batches: Vec<ConstraintBatch>,
        param_slots: u32,
        min_colliders: usize,
    ) -> GpuXpbdBuffers {
        let param_size = std::mem::size_of::<XpbdParamsGpu>();
        let params_bytes = if param_slots <= 1 {
            param_size
        } else {
            (param_slots as usize) * (self.uniform_align as usize)
        };
        let params_buf = gpu::empty(d, "xpbd params", Usage::UNIFORM | Usage::COPY_DST, params_bytes);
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
        let collider_cap = colliders.len().max(min_colliders).max(1);
        let mut col_init = vec![ColliderGpu::zeroed(); collider_cap];
        col_init[..colliders.len()].copy_from_slice(colliders);
        let col_buf = gpu::upload(
            d,
            "xpbd colliders",
            Usage::STORAGE | Usage::COPY_DST,
            &col_init,
        );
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
                w::BindGroupEntry {
                    binding: 0,
                    resource: w::BindingResource::Buffer(w::BufferBinding {
                        buffer: &params_buf,
                        offset: 0,
                        size: NonZeroU64::new(param_size as u64),
                    }),
                },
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
            nodes_at: 0,
            dist_constraints: dist_buf,
            colliders: col_buf,
            strands: strand_buf,
            bend_constraints: bend_buf,
            bind_group,
            node_count: nodes.len() as u32,
            collider_count: colliders.len() as u32,
            collider_capacity: collider_cap as u32,
            strand_count: strand_count as u32,
            dist_batches,
            bend_batches,
        }
    }

    /// The nodes, distance constraints and bend constraints of a cloth.
    fn cloth_tables(
        sim: &XpbdClothSim,
    ) -> (Vec<SimNodeGpu>, Vec<DistanceConstraintGpu>, Vec<BendConstraintGpu>) {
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
        (nodes, dists, bends)
    }

    fn upload_cloth_sized(
        &self,
        d: &Device,
        sim: &XpbdClothSim,
        param_slots: u32,
        min_colliders: usize,
    ) -> GpuXpbdBuffers {
        let (nodes, dists, bends) = Self::cloth_tables(sim);
        let cols: Vec<ColliderGpu> = sim.colliders.iter().map(|&c| ColliderGpu::new(c, c)).collect();
        let fans = cloth_wrap::fans(sim.positions.len(), &sim.triangles);
        self.create_buffers(
            d,
            &nodes,
            &dists,
            &bends,
            &cols,
            gpu::upload(d, "xpbd cloth fans", Usage::STORAGE, &fans),
            0,
            sim.distance_batches.clone(),
            sim.bend_batches.clone(),
            param_slots,
            min_colliders,
        )
    }

    fn upload_hair_sized(
        &self,
        d: &Device,
        sim: &HairStrandGroomSim,
        param_slots: u32,
        min_colliders: usize,
    ) -> GpuXpbdBuffers {
        let mut nodes = Vec::with_capacity(sim.positions.len());
        let mut strands = Vec::with_capacity(sim.strands.len());
        for s in &sim.strands {
            strands.push(StrandDescGpu {
                first_node: s.first as u32,
                node_count: s.count as u32,
                pad: 0,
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
        let cols: Vec<ColliderGpu> =
            sim.world_colliders.iter().map(|&c| ColliderGpu::new(c, c)).collect();
        self.create_buffers(
            d,
            &nodes,
            &[],
            &[],
            &cols,
            upload_or_zero(d, "xpbd strands", Usage::STORAGE | Usage::COPY_DST, &strands),
            strands.len(),
            vec![],
            vec![],
            param_slots,
            min_colliders,
        )
    }

    #[cfg(test)]
    pub fn upload_cloth(&self, d: &Device, sim: &XpbdClothSim) -> GpuXpbdBuffers {
        let slots = Self::cloth_slots(sim, cloth_substeps(&sim.params, MAX_SIM_DT));
        self.upload_cloth_sized(d, sim, slots, 1)
    }

    #[cfg(test)]
    pub fn upload_hair(&self, d: &Device, sim: &HairStrandGroomSim) -> GpuXpbdBuffers {
        self.upload_hair_sized(d, sim, 1, 1)
    }

    fn build_live_bind_group(
        &self,
        d: &Device,
        pose_sync: &Buffer,
        rest_local: &Buffer,
        emit_params: &Buffer,
        deltas: &Buffer,
        emit_aux: &Buffer,
    ) -> w::BindGroup {
        d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("sim_xpbd live bind group"),
            layout: &self.live_layout,
            entries: &[
                gpu::buf(0, pose_sync),
                gpu::buf(1, rest_local),
                gpu::buf(2, emit_params),
                gpu::buf(3, deltas),
                gpu::buf(4, emit_aux),
            ],
        })
    }

    fn attach_cloth(
        &self,
        d: &Device,
        sim: &XpbdClothSim,
        deltas: &Buffer,
    ) -> GpuLiveAttachment {
        let max_param_slots = Self::cloth_slots(sim, cloth_substeps(&sim.params, MAX_SIM_DT));
        let bufs = self.upload_cloth_sized(d, sim, max_param_slots, sim.colliders.len() + surroundings::WORLD_ROWS);
        self.wire_cloth(d, sim, bufs, deltas)
    }

    /// Attaches cloths of up to `SMALL_CLOTH_TRIANGLES`, which one dispatch then solves together.
    /// `crew` is their number among the crews.
    fn attach_crew(
        &self,
        d: &Device,
        crew: usize,
        sims: &[&XpbdClothSim],
        deltas: &Buffer,
    ) -> (Crew, Vec<GpuLiveAttachment>) {
        let (mut nodes, mut dists, mut bends) = (vec![], vec![], vec![]);
        let (mut fans, mut seats) = (vec![], vec![]);
        let mut collider_total = 0usize;
        for (slot, sim) in sims.iter().enumerate() {
            let first = align_bindable(&mut nodes) as u32;
            let (own_nodes, mut own_dists, mut own_bends) = Self::cloth_tables(sim);
            for c in &mut own_dists {
                (c.a, c.b) = (c.a + first, c.b + first);
            }
            for c in &mut own_bends {
                (c.p0, c.p1, c.p2, c.p3) = (c.p0 + first, c.p1 + first, c.p2 + first, c.p3 + first);
            }
            // The fans begin with places in this list, which now lie further back.
            let fan = fans.len() as u32;
            let own_fans = cloth_wrap::fans(sim.positions.len(), &sim.triangles);
            fans.extend(own_fans.iter().enumerate().map(|(i, v)| v + if i <= sim.positions.len() { fan } else { first }));
            let table = fans.len() as u32;
            let collider_first = collider_total as u32;
            let collider_cap = sim.colliders.len() + surroundings::WORLD_ROWS;
            collider_total += collider_cap;
            fans.extend([sim.distance_batches.len() as u32, sim.bend_batches.len() as u32]);
            fans.extend([first, fan, collider_first]);
            for (batches, before) in [(&sim.distance_batches, dists.len()), (&sim.bend_batches, bends.len())] {
                fans.extend(batches.iter().flat_map(|b| [b.start, b.start + b.count]).map(|i| (before + i) as u32));
            }
            nodes.extend(own_nodes);
            dists.extend(own_dists);
            bends.extend(own_bends);
            seats.push((
                Seat { crew, slot, table, collider_first },
                u64::from(first) * size_of::<SimNodeGpu>() as u64,
                collider_cap as u32,
            ));
        }
        let rw = Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC;
        let nodes = upload_or_zero(d, "small cloth nodes", rw, &nodes);
        let dists = upload_or_zero(d, "small cloth distance constraints", rw, &dists);
        let bends = upload_or_zero(d, "small cloth bend constraints", rw, &bends);
        let fans = gpu::upload(d, "small cloth fans", Usage::STORAGE, &fans);
        let empty = |label, bytes| gpu::empty(d, label, Usage::STORAGE | Usage::COPY_DST, bytes);
        let entries = empty("small cloth entries", sims.len() * size_of::<SmallClothGpu>());
        let colliders = empty("small cloth colliders", collider_total.max(1) * size_of::<ColliderGpu>());
        // The passes of a single cloth do not read these.
        let params = gpu::empty(d, "small cloth params", Usage::UNIFORM, size_of::<XpbdParamsGpu>());
        let bind = |layout, first: &Buffer, nodes: w::BindingResource| {
            d.create_bind_group(&w::BindGroupDescriptor {
                label: Some("small cloth bind group"),
                layout,
                entries: &[
                    gpu::buf(0, first),
                    w::BindGroupEntry { binding: 1, resource: nodes },
                    gpu::buf(2, &dists),
                    gpu::buf(3, &colliders),
                    gpu::buf(4, &fans),
                    gpu::buf(5, &bends),
                ],
            })
        };
        let bind_group = bind(&self.crew_layout, &entries, nodes.as_entire_binding());
        let bytes = [&nodes, &dists, &bends, &fans, &entries, &colliders, &params].map(|b| b.size() as usize);
        let share = bytes.iter().sum::<usize>() / sims.len();
        let attached = sims.iter().zip(seats).map(|(sim, (seat, nodes_at, collider_capacity))| {
            let node_count = sim.positions.len() as u32;
            let mut bufs = GpuXpbdBuffers {
                params: params.clone(),
                nodes: nodes.clone(),
                nodes_at,
                dist_constraints: dists.clone(),
                colliders: colliders.clone(),
                strands: fans.clone(),
                bend_constraints: bends.clone(),
                bind_group: bind_group.clone(),
                node_count,
                collider_count: 0,
                collider_capacity,
                strand_count: 0,
                dist_batches: vec![],
                bend_batches: vec![],
            };
            bufs.bind_group = bind(&self.layout, &params, bufs.node_range());
            let mut att = self.wire_cloth(d, sim, bufs, deltas);
            att.bytes = att.bytes - att.bufs.gpu_bytes() + share;
            att.seat = Some(seat);
            att
        });
        let attached = attached.collect();
        (Crew { entries, bind_group, count: sims.len() }, attached)
    }

    /// Writes what the next dispatch does with each cloth of the crew. `prepared` has the slot and
    /// the entry of those that move. The others rest.
    fn write_crew(q: &Queue, crew: &Crew, prepared: impl Iterator<Item = (usize, SmallClothGpu)>) {
        let mut entries = vec![SmallClothGpu::zeroed(); crew.count];
        for (slot, entry) in prepared {
            entries[slot] = entry;
        }
        q.write_buffer(&crew.entries, 0, bytemuck::cast_slice(&entries));
    }

    fn encode_crew(&self, pass: &mut w::ComputePass, crew: &Crew) {
        pass.set_pipeline(&self.small_cloths);
        pass.set_bind_group(0, &crew.bind_group, &[]);
        pass.dispatch_workgroups(crew.count as u32, 1, 1);
    }

    fn wire_cloth(
        &self,
        d: &Device,
        sim: &XpbdClothSim,
        bufs: GpuXpbdBuffers,
        deltas: &Buffer,
    ) -> GpuLiveAttachment {
        let rest_vec: Vec<[f32; 4]> = sim
            .rest_positions
            .iter()
            .map(|p| [p.x, p.y, p.z, 1.0])
            .collect();
        let pose_sync = gpu::empty(
            d,
            "xpbd cloth pose sync",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<PoseSyncParamsGpu>(),
        );
        let rest_local = upload_or_zero(d, "xpbd cloth rest", Usage::STORAGE, &rest_vec);
        let emit_params = gpu::empty(
            d,
            "xpbd cloth emit params",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<EmitParamsGpu>(),
        );
        // The layout is shared with hair. `cloth_wrap` moves the vertices of cloth.
        let emit_aux = upload_or_zero::<HairBindGpu>(d, "xpbd cloth emit meta", Usage::STORAGE, &[]);
        let live_bind_group = self.build_live_bind_group(
            d,
            &pose_sync,
            &rest_local,
            &emit_params,
            deltas,
            &emit_aux,
        );
        let bytes = bufs.gpu_bytes()
            + [&pose_sync, &rest_local, &emit_params, &emit_aux]
                .into_iter()
                .map(|b| b.size() as usize)
                .sum::<usize>();
        GpuLiveAttachment {
            bufs,
            pose_sync,
            rest_local,
            emit_params,
            emit_aux,
            live_bind_group,
            render_vertex_count: 0,
            seat: None,
            entry: SmallClothGpu::zeroed(),
            bytes,
        }
    }

    fn attach_hair(
        &self,
        d: &Device,
        sim: &HairStrandGroomSim,
        hair_binds: &[HairBindGpu],
        deltas: &Buffer,
    ) -> GpuLiveAttachment {
        let max_param_slots = hair_substeps(&sim.params, MAX_SIM_DT).0;
        let bufs = self.upload_hair_sized(d, sim, max_param_slots, 1);
        let rest_vec: Vec<[f32; 4]> = sim
            .rest_local
            .iter()
            .map(|p| [p.x, p.y, p.z, 1.0])
            .collect();
        let pose_sync = gpu::empty(
            d,
            "xpbd hair pose sync",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<PoseSyncParamsGpu>(),
        );
        let rest_local = upload_or_zero(d, "xpbd hair rest", Usage::STORAGE, &rest_vec);
        let emit_params = gpu::empty(
            d,
            "xpbd hair emit params",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<EmitParamsGpu>(),
        );
        let emit_aux = upload_or_zero(d, "xpbd hair binds", Usage::STORAGE, hair_binds);
        let live_bind_group = self.build_live_bind_group(
            d,
            &pose_sync,
            &rest_local,
            &emit_params,
            deltas,
            &emit_aux,
        );
        let bytes = bufs.gpu_bytes()
            + [&pose_sync, &rest_local, &emit_params, &emit_aux]
                .into_iter()
                .map(|b| b.size() as usize)
                .sum::<usize>();
        GpuLiveAttachment {
            bufs,
            pose_sync,
            rest_local,
            emit_params,
            emit_aux,
            live_bind_group,
            render_vertex_count: hair_binds.len() as u32,
            seat: None,
            entry: SmallClothGpu::zeroed(),
            bytes,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_live_cloth(
        &self,
        q: &Queue,
        att: &mut GpuLiveAttachment,
        root_world: Mat4,
        sim: &XpbdClothSim,
        shift: Vec3,
        dt: f32,
        reset: bool,
        pixels: f32,
    ) -> PreparedGpuDispatch {
        let (rx, ry, rz) = affine_rows(root_world);
        let (cx, cy, cz) = affine_rows(Mat4::IDENTITY);
        let pose = PoseSyncParamsGpu {
            root_x: rx,
            root_y: ry,
            root_z: rz,
            carry_x: cx,
            carry_y: cy,
            carry_z: cz,
            shift: shift.extend(0.).to_array(),
            cfg: [att.bufs.node_count, u32::from(reset), 0.0f32.to_bits(), 0],
        };
        q.write_buffer(&att.pose_sync, 0, bytemuck::bytes_of(&pose));

        let mut cols: Vec<ColliderGpu> = (0..sim.colliders.len())
            .map(|i| ColliderGpu::new(sim.colliders[i], sim.collider_before(i)))
            .collect();
        sim.around.rows(&mut cols);
        debug_assert!(cols.len() <= att.bufs.collider_capacity as usize);
        if !cols.is_empty() {
            let collider_first = att.seat.map_or(0, |s| s.collider_first as usize);
            let at = collider_first * size_of::<ColliderGpu>();
            q.write_buffer(&att.bufs.colliders, at as u64, bytemuck::cast_slice(&cols));
        }
        att.bufs.collider_count = cols.len() as u32;

        let dt = if reset { 0.0 } else { dt.clamp(0.0, MAX_SIM_DT) };
        let Some(seat) = att.seat else {
            return self.prepare_cloth(q, &att.bufs, &sim.params, dt, sim.time, pixels);
        };
        let substeps = if dt > 0. { cloth_substeps(&sim.params, dt).min(32) } else { 0 };
        let sub_dt = dt / substeps.max(1) as f32;
        let mut params = cloth_entry(&sim.params, sub_dt);
        params.counts = [att.bufs.node_count, seat.table, substeps, att.bufs.collider_count];
        params.strand_cfg[0] = cloth_iterations(&sim.params, pixels);
        let wind = |s| cloth_wind(&sim.params, sim.time + sub_dt * (s + 1) as f32);
        let winds = std::array::from_fn(|s| wind(s).extend(0.).to_array());
        att.entry = SmallClothGpu { params, winds };
        // The crew's dispatch does the substeps.
        PreparedGpuDispatch { substeps: 0, iterations: 0, is_hair: false }
    }

    /// Uniform slots that a cloth frame of `substeps` needs.
    fn cloth_slots(sim: &XpbdClothSim, substeps: u32) -> u32 {
        let batches = (sim.distance_batches.len() + sim.bend_batches.len()) as u32;
        substeps * (2 + sim.params.iterations.clamp(1, 16) * batches)
    }

    /// Write the uniform slots of `cloth_passes`.
    fn prepare_cloth(
        &self,
        q: &Queue,
        bufs: &GpuXpbdBuffers,
        params: &ClothParams,
        dt: f32,
        time: f32,
        pixels: f32,
    ) -> PreparedGpuDispatch {
        if dt <= 0.0 || bufs.node_count == 0 {
            return PreparedGpuDispatch {
                substeps: 0,
                iterations: 0,
                is_hair: false,
            };
        }
        let substeps = cloth_substeps(params, dt);
        let iterations = cloth_iterations(params, pixels);
        let sub_dt = dt / substeps as f32;
        let align = self.uniform_align as usize;
        let mut ring = Vec::with_capacity(bufs.params.size() as usize);
        let entry = cloth_entry(params, sub_dt);
        let mut push_param = |start: u32, end: u32, t_now: f32, reset_lambda: bool| {
            let mut p = entry;
            p.wind_drag = cloth_wind(params, t_now).extend(params.drag_coeff).to_array();
            p.counts = [bufs.node_count, start, end, bufs.collider_count];
            p.strand_cfg[3] = u32::from(reset_lambda);
            ring.extend_from_slice(bytemuck::bytes_of(&p));
            ring.resize(ring.len().next_multiple_of(align), 0u8);
        };
        for s in 0..substeps {
            let t_now = time + sub_dt * (s + 1) as f32;
            push_param(substeps - s, substeps, t_now, false);
            for iter in 0..iterations {
                for b in bufs.dist_batches.iter().chain(&bufs.bend_batches) {
                    push_param(b.start as u32, (b.start + b.count) as u32, t_now, iter == 0);
                }
            }
            push_param(substeps - s, substeps, t_now, false);
        }
        q.write_buffer(&bufs.params, 0, &ring);
        PreparedGpuDispatch {
            substeps,
            iterations,
            is_hair: false,
        }
    }

    /// The dispatches of the substeps that `prepare_cloth` wrote, each with its uniform offset
    /// and its workgroups. Returns how many there were.
    fn cloth_passes(
        &self,
        bufs: &GpuXpbdBuffers,
        prep: PreparedGpuDispatch,
        mut dispatch: impl FnMut(&w::ComputePipeline, u32, u32),
    ) -> u64 {
        let nodes = bufs.node_count.div_ceil(64);
        let mut dispatches = 0u64;
        let mut slot = 0u32;
        for _ in 0..prep.substeps {
            let mut run = |pipe, groups, next: bool| {
                dispatch(pipe, slot * self.uniform_align, groups);
                slot += u32::from(next);
                dispatches += 1;
            };
            run(&self.cloth_air, nodes, false);
            run(&self.predict_cloth, nodes, true);
            for _ in 0..prep.iterations {
                for b in &bufs.dist_batches {
                    run(&self.solve_distance, (b.count as u32).div_ceil(64), true);
                }
                for b in &bufs.bend_batches {
                    run(&self.solve_bend, (b.count as u32).div_ceil(64), true);
                }
            }
            run(&self.finalize, nodes, true);
        }
        dispatches
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_live_hair(
        &self,
        q: &Queue,
        att: &mut GpuLiveAttachment,
        head_world: Mat4,
        prev_head_world: Mat4,
        shift: Vec3,
        local_colliders: &[ClothCollider],
        params: &HairSimParams,
        dt: f32,
        time: f32,
        reset: bool,
        out_word_offset: u32,
    ) -> PreparedGpuDispatch {
        let head_jump = prev_head_world
            .w_axis
            .truncate()
            .distance(head_world.w_axis.truncate());
        let reset = reset || head_jump > params.max_head_step;
        let carry = if reset {
            0.0
        } else {
            (1.0 - params.inertia.clamp(0.0, 1.0)).clamp(0.0, 1.0)
        };
        let carry_mat = if carry > 1e-5 && prev_head_world.determinant().abs() > 1e-8 {
            head_world * prev_head_world.inverse()
        } else {
            Mat4::IDENTITY
        };
        let (rx, ry, rz) = affine_rows(head_world);
        let (cx, cy, cz) = affine_rows(carry_mat);
        let pose = PoseSyncParamsGpu {
            root_x: rx,
            root_y: ry,
            root_z: rz,
            carry_x: cx,
            carry_y: cy,
            carry_z: cz,
            shift: shift.extend(0.).to_array(),
            cfg: [
                att.bufs.node_count,
                u32::from(reset),
                carry.to_bits(),
                1,
            ],
        };
        q.write_buffer(&att.pose_sync, 0, bytemuck::bytes_of(&pose));

        let col_count = local_colliders.len().min(att.bufs.collider_capacity as usize);
        if col_count > 0 {
            let before = if reset { head_world } else { prev_head_world };
            let cols: Vec<ColliderGpu> = local_colliders
                .iter()
                .take(col_count)
                .map(|src| ColliderGpu::new(src.transform(head_world), src.transform(before)))
                .collect();
            q.write_buffer(
                &att.bufs.colliders,
                0,
                bytemuck::cast_slice(&cols),
            );
        }
        att.bufs.collider_count = col_count as u32;

        let emit = EmitParamsGpu {
            counts: [att.render_vertex_count, out_word_offset, 1, att.bufs.strand_count],
        };
        q.write_buffer(&att.emit_params, 0, bytemuck::bytes_of(&emit));

        let dt = if reset { 0.0 } else { dt.clamp(0.0, MAX_SIM_DT) };
        if dt <= 0.0 || att.bufs.strand_count == 0 {
            return PreparedGpuDispatch {
                substeps: 0,
                iterations: 0,
                is_hair: true,
            };
        }
        let (substeps, share) = hair_substeps(params, dt);
        let sub_dt = dt / substeps as f32;
        let align = self.uniform_align as usize;
        let mut ring = vec![0u8; substeps as usize * align];
        for s in 0..substeps {
            let t_now = time + sub_dt * (s + 1) as f32;
            let [ahead, moves] = head_moves(dt, substeps - 1 - s, substeps);
            let p = XpbdParamsGpu {
                gravity_dt: [params.gravity.x, params.gravity.y, params.gravity.z, sub_dt],
                wind_drag: [
                    params.wind.x,
                    params.wind.y,
                    params.wind.z,
                    params.drag_coeff,
                ],
                damping_fric: [params.damping, params.friction, share, t_now],
                counts: [att.bufs.node_count, ahead + 1, moves, att.bufs.collider_count],
                strand_cfg: [
                    att.bufs.strand_count,
                    params.thickness.to_bits(),
                    params.ftl_damping.to_bits(),
                    1,
                ],
            };
            let off = s as usize * align;
            ring[off..off + std::mem::size_of::<XpbdParamsGpu>()]
                .copy_from_slice(bytemuck::bytes_of(&p));
        }
        q.write_buffer(&att.bufs.params, 0, &ring);
        PreparedGpuDispatch {
            substeps,
            iterations: 0,
            is_hair: true,
        }
    }

    fn encode_live(
        &self,
        pass: &mut w::ComputePass,
        att: &GpuLiveAttachment,
        prep: PreparedGpuDispatch,
    ) -> u64 {
        let mut dispatches = 0u64;
        // 1. Always sync posed rest targets (and snap on reset / apply inertia carry).
        let node_groups = att.bufs.node_count.div_ceil(64);
        dispatch_live(
            pass,
            &self.sync_pose,
            &att.bufs.bind_group,
            &att.live_bind_group,
            node_groups,
        );
        dispatches += u64::from(node_groups > 0);

        // 2. Advance XPBD / FTL physics substeps inside the single frame encoder.
        let align = self.uniform_align;
        let mut slot = 0u32;
        if prep.is_hair {
            let strand_groups = att.bufs.strand_count.div_ceil(64);
            for _ in 0..prep.substeps {
                let off = slot * align;
                slot += 1;
                dispatch_dyn(
                    pass,
                    &self.predict,
                    &att.bufs.bind_group,
                    off,
                    node_groups,
                );
                dispatch_dyn(
                    pass,
                    &self.solve_hair,
                    &att.bufs.bind_group,
                    off,
                    strand_groups,
                );
                dispatch_dyn(
                    pass,
                    &self.finalize,
                    &att.bufs.bind_group,
                    off,
                    node_groups,
                );
                dispatches += 3;
            }
            let vert_groups = att.render_vertex_count.div_ceil(64);
            dispatch_live(
                pass,
                &self.emit_hair,
                &att.bufs.bind_group,
                &att.live_bind_group,
                vert_groups,
            );
            dispatches += u64::from(vert_groups > 0);
        } else {
            dispatches += self.cloth_passes(&att.bufs, prep, |pipe, offset, groups| {
                dispatch_dyn(pass, pipe, &att.bufs.bind_group, offset, groups);
            });
        }
        dispatches
    }

    /// Execute one cloth frame (`substeps` × graph-colored distance + bend + collider passes) on GPU.
    #[cfg(test)]
    pub fn step_cloth(
        &self,
        d: &Device,
        q: &Queue,
        bufs: &GpuXpbdBuffers,
        params: &ClothParams,
        dt: f32,
        time: f32,
    ) {
        let prep = self.prepare_cloth(q, bufs, params, dt, time, f32::MAX);
        self.cloth_passes(bufs, prep, |pipe, offset, groups| {
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            dispatch_dyn(&mut simulation_pass(&mut enc), pipe, &bufs.bind_group, offset, groups);
            q.submit([enc.finish()]);
        });
    }

    /// Execute one hair-strand guide frame (`substeps` × predict + FTL chain + collider finalize) on GPU.
    #[cfg(test)]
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
        let (substeps, share) = hair_substeps(params, dt);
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
                damping_fric: [params.damping, params.friction, share, t_now],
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
            dispatch_dyn(
                &mut simulation_pass(&mut enc),
                &self.predict,
                &bufs.bind_group,
                0,
                bufs.node_count.div_ceil(64),
            );
            dispatch_dyn(
                &mut simulation_pass(&mut enc),
                &self.solve_hair,
                &bufs.bind_group,
                0,
                bufs.strand_count.div_ceil(64),
            );
            dispatch_dyn(
                &mut simulation_pass(&mut enc),
                &self.finalize,
                &bufs.bind_group,
                0,
                bufs.node_count.div_ceil(64),
            );
            q.submit([enc.finish()]);
        }
    }
}

#[derive(Clone, Copy)]
enum EntryRef {
    Cloth(usize),
    /// The fine mesh that this cloth moves.
    Fine(usize),
    Groom(usize),
}

/// A collider that touches nothing.
const NOWHERE: ClothCollider = ClothCollider::Sphere { center: vec3(0., -1e6, 0.), radius: 0. };

struct ClothEntry {
    /// The model's name, for messages.
    model: Arc<str>,
    sim: XpbdClothSim,
    stand_in: stand_in::StandIn,
    base_wind: Vec3,
    local_colliders: Vec<ClothCollider>,
    /// Behind the local colliders in the lists of the simulation.
    limbs: Vec<limbs::Limb>,
    reach: surroundings::Reach,
    root_index: usize,
    coarse: cloth_wrap::Surface,
    fine: Option<cloth_wrap::Surface>,
    travel: f32,
    dominant_bone: Option<(usize, usize)>,
    initialized: bool,
    submitted: bool,
    /// How wide it is in the picture.
    pixels: f32,
    last_active_epoch: u32,
    pending_root: Mat4,
    last_root: Mat4,
    pending_reset: bool,
    gpu: Option<GpuLiveAttachment>,
    gpu_prepared: Option<PreparedGpuDispatch>,
}

/// Metres a cloth's root may move across a camera cut before the cloth starts again from rest.
/// The default of the hair's `max_head_step`.
const MAX_CUT_STEP: f32 = 1.5;

struct GroomEntry {
    /// The model's name, for messages.
    model: Arc<str>,
    sim: HairStrandGroomSim,
    base_wind: Vec3,
    bindings: Vec<HairRenderBinding>,
    /// Target slot (`vertex_index - base_vertex`) aligned 1:1 with `bindings`.
    target_slots: Vec<u32>,
    hair_binds_gpu: Vec<HairBindGpu>,
    base_vertex: u32,
    vertex_span: u32,
    bank_offset_bytes: u32,
    bank_bytes: u32,
    travel: f32,
    dominant_bone: Option<(usize, usize)>,
    initialized: bool,
    submitted: bool,
    last_active_epoch: u32,
    pending_head: Mat4,
    prev_head: Mat4,
    pending_reset: bool,
    now_offset_bytes: u32,
    gpu: Option<GpuLiveAttachment>,
    gpu_prepared: Option<PreparedGpuDispatch>,
}

/// Pre-reserved delta-bank slot for a cooked `Tress::Strands` detail piece whose
/// fine vertices stream in later via `Visuals::install`.
struct PendingDetailGroom {
    model: Arc<str>,
    key: SimPieceKey,
    model_slot: usize,
    params: HairSimParams,
    local_colliders: Vec<ClothCollider>,
    reserved_vertex_span: u32,
    bank_offset_bytes: u32,
    bank_bytes: u32,
}

fn asset_cloth_setting<'a>(project: &'a world::Project, source: &str) -> Option<&'a Value> {
    let settings = &project.assets.get(source)?.settings;
    let val = settings.get("liveCloth").or_else(|| settings.get("cloth"))?;
    match val {
        Value::Bool(true) | Value::Object(_) => Some(val),
        _ => None,
    }
}

fn asset_cloth_disabled(project: &world::Project, source: &str) -> bool {
    project.assets.get(source).is_some_and(|a| {
        a.settings.get("liveCloth") == Some(&Value::Bool(false))
            || a.settings.get("cloth") == Some(&Value::Bool(false))
    })
}

fn asset_groom_setting<'a>(project: &'a world::Project, source: &str) -> Option<&'a Value> {
    let settings = &project.assets.get(source)?.settings;
    let val = settings
        .get("liveGroom")
        .or_else(|| settings.get("groomSim"))?;
    match val {
        Value::Bool(true) | Value::Object(_) => Some(val),
        _ => None,
    }
}

fn json_vec3(v: &Value) -> Option<Vec3> {
    let arr = v.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    let out = vec3(x, y, z);
    out.is_finite().then_some(out)
}

fn parse_colliders(v: &Value) -> Vec<ClothCollider> {
    let Some(list) = v.get("colliders").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        if out.len() >= MAX_LIVE_COLLIDERS {
            break;
        }
        let Some(r) = item
            .get("radius")
            .and_then(Value::as_f64)
            .map(|x| x as f32)
            .filter(|r| r.is_finite() && *r > 1e-4)
        else {
            continue;
        };
        if let (Some(a), Some(b)) = (
            item.get("a").and_then(json_vec3),
            item.get("b").and_then(json_vec3),
        ) {
            out.push(ClothCollider::Capsule { a, b, radius: r });
        } else if let Some(center) = item.get("center").and_then(json_vec3) {
            out.push(ClothCollider::Sphere { center, radius: r });
        }
    }
    out
}

fn parse_cloth_config(val: &Value) -> (ClothParams, Vec<ClothCollider>) {
    let mut params = ClothParams::default();
    if let Some(obj) = val.as_object() {
        let f = |k: &str| obj.get(k).and_then(Value::as_f64).map(|x| x as f32);
        if let Some(v) = obj.get("gravity").and_then(json_vec3) {
            params.gravity = v;
        }
        if let Some(v) = obj.get("wind").and_then(json_vec3) {
            params.wind = v;
        }
        if let Some(v) = f("drag").or_else(|| f("dragCoeff")) {
            params.drag_coeff = v.clamp(0.0, 8.0);
        }
        if let Some(v) = f("lift").or_else(|| f("liftCoeff")) {
            params.lift_coeff = v.clamp(0.0, 4.0);
        }
        if let Some(v) = f("damping") {
            params.damping = v.clamp(0.0, 20.0);
        }
        if let Some(v) = f("stretchCompliance") {
            params.stretch_compliance = v.max(0.0);
        }
        if let Some(v) = f("shearCompliance") {
            params.shear_compliance = v.max(0.0);
        }
        if let Some(v) = f("bendCompliance") {
            params.bend_compliance = v.max(0.0);
        }
        if let Some(v) = f("friction") {
            params.friction = v.clamp(0.0, 1.0);
        }
        if let Some(v) = f("thickness") {
            params.thickness = v.clamp(0.0, 0.25);
        }
        if let Some(v) = obj.get("substeps").and_then(Value::as_u64) {
            params.substeps = (v as u32).clamp(1, 16);
        }
        if let Some(v) = obj.get("iterations").and_then(Value::as_u64) {
            params.iterations = (v as u32).clamp(1, 16);
        }
        if let Some(v) = f("maxStretchRatio").filter(|&r| r > 1.0 && r < 10.0) {
            params.max_stretch_ratio = Some(v);
        }
    }
    (params, parse_colliders(val))
}

fn parse_groom_config(val: &Value) -> (HairSimParams, Vec<ClothCollider>) {
    let mut params = HairSimParams::default();
    if let Some(obj) = val.as_object() {
        let f = |k: &str| obj.get(k).and_then(Value::as_f64).map(|x| x as f32);
        if let Some(v) = obj.get("gravity").and_then(json_vec3) {
            params.gravity = v;
        }
        if let Some(v) = obj.get("wind").and_then(json_vec3) {
            params.wind = v;
        }
        if let Some(v) = f("drag").or_else(|| f("dragCoeff")) {
            params.drag_coeff = v.clamp(0.0, 8.0);
        }
        if let Some(v) = f("damping") {
            params.damping = v.clamp(0.0, 20.0);
        }
        if let Some(v) = f("friction") {
            params.friction = v.clamp(0.0, 1.0);
        }
        if let Some(v) = f("thickness") {
            params.thickness = v.clamp(0.0, 0.25);
        }
        if let Some(v) = f("ftlDamping") {
            params.ftl_damping = v.clamp(0.0, 0.95);
        }
        if let Some(v) = f("inertia") {
            params.inertia = v.clamp(0.0, 1.0);
        }
        if let Some(v) = f("maxHeadStep") {
            params.max_head_step = v.clamp(0.05, 20.0);
        }
        if let Some(v) = obj.get("substeps").and_then(Value::as_u64) {
            params.substeps = (v as u32).clamp(1, 12);
        }
    }
    (params, parse_colliders(val))
}

/// What keeps a piece still that its settings want to move, in the words of the report.
fn still_because(piece: &art::visual::Piece, clustered: bool, viewmodel: bool) -> Option<&'static str> {
    if viewmodel {
        Some("first-person view")
    } else if clustered {
        Some("clusters")
    } else if piece.morph.is_some() {
        Some("blend shapes")
    } else if piece.count < 24 {
        Some("too few triangles")
    } else {
        None
    }
}

/// Why a piece that may move could not be made to.
fn unusable_because(indices: &[u32]) -> &'static str {
    let ends = indices.iter().min().zip(indices.iter().max());
    if ends.is_some_and(|(lo, hi)| hi - lo >= MAX_PIECE_VERTEX_SPAN) { "too many vertices" } else { "no usable surface" }
}

fn is_auto_cloth_piece(
    project: &world::Project,
    model: &art::visual::Model,
    part_shading: Option<world::shading::Shading>,
    piece: &art::visual::Piece,
    clustered: bool,
    viewmodel: bool,
) -> Option<(ClothParams, Vec<ClothCollider>)> {
    if still_because(piece, clustered, viewmodel).is_some() {
        return None;
    }
    if asset_cloth_disabled(project, &model.source) {
        return None;
    }
    if let Some(cfg) = asset_cloth_setting(project, &model.source) {
        return Some(parse_cloth_config(cfg));
    }
    let is_fabric = part_shading
        .or(piece.material.shading)
        .is_some_and(|s| s.family == world::shading::Family::Fabric);
    if is_fabric
        && piece
            .material_name
            .as_deref()
            .is_some_and(crate::schema::is_cloth_name)
    {
        return Some((ClothParams::default(), Vec::new()));
    }
    None
}

fn is_auto_groom_piece(
    piece: &art::visual::Piece,
    clustered: bool,
    viewmodel: bool,
) -> bool {
    !viewmodel && !clustered && piece.tress == Some(art::visual::Tress::Strands)
}

fn detect_dominant_bone(
    vertices: &[art::visual::ModelVertex],
    unique_verts: &[u32],
    skin: Option<usize>,
) -> Option<(usize, usize)> {
    let skin_idx = skin?;
    let mut totals: BTreeMap<u16, u64> = BTreeMap::new();
    for &vi in unique_verts {
        let v = &vertices[vi as usize];
        for (&j, &w) in v.joints.iter().zip(&v.weights) {
            if w > 0 {
                *totals.entry(j).or_insert(0) += u64::from(w);
            }
        }
    }
    totals
        .into_iter()
        .max_by_key(|&(_, weight)| weight)
        .map(|(bone, _)| (skin_idx, bone as usize))
}

struct ExtractedCloth {
    sim: XpbdClothSim,
    wrap: Arc<cloth_wrap::Wrap>,
    /// Vertices of the piece, without the unused ones between them.
    unique: Vec<u32>,
    travel: f32,
}

fn build_cloth_from_piece(
    vertices: &[art::visual::ModelVertex],
    indices: &[u32],
    params: ClothParams,
    local_colliders: &[ClothCollider],
    pinned_override: Option<&[bool]>,
) -> Option<ExtractedCloth> {
    if indices.len() < 6 || indices.len() % 3 != 0 {
        return None;
    }
    let mut unique_set = BTreeSet::new();
    for &i in indices {
        if (i as usize) >= vertices.len() {
            return None;
        }
        unique_set.insert(i);
    }
    if unique_set.len() < 4 {
        return None;
    }
    let unique: Vec<u32> = unique_set.into_iter().collect();
    let base_vertex = *unique.first()?;
    let max_vertex = *unique.last()?;
    let vertex_span = max_vertex.checked_sub(base_vertex)?.checked_add(1)?;
    if vertex_span > MAX_PIECE_VERTEX_SPAN {
        return None;
    }

    // Weld coincident UV-seam vertices (0.1 mm quantization) so cloth panels stay manifold.
    let mut weld_map: BTreeMap<(i64, i64, i64), u32> = BTreeMap::new();
    let mut node_positions: Vec<Vec3> = Vec::new();
    let mut node_uvs: Vec<[f32; 2]> = Vec::new();
    let mut vert_to_node: BTreeMap<u32, u32> = BTreeMap::new();
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(-f32::MAX);
    for &vi in &unique {
        let v = &vertices[vi as usize];
        let p = Vec3::from_array(v.pos);
        lo = lo.min(p);
        hi = hi.max(p);
        let qk = (
            (p.x * 1e4).round() as i64,
            (p.y * 1e4).round() as i64,
            (p.z * 1e4).round() as i64,
        );
        let node = *weld_map.entry(qk).or_insert_with(|| {
            let id = node_positions.len() as u32;
            node_positions.push(p);
            node_uvs.push(v.uv);
            id
        });
        vert_to_node.insert(vi, node);
    }
    let n_nodes = node_positions.len();
    if n_nodes < 4 {
        return None;
    }

    let mut triangles: Vec<[u32; 3]> = Vec::with_capacity(indices.len() / 3);
    for tri in indices.chunks_exact(3) {
        let a = vert_to_node[&tri[0]];
        let b = vert_to_node[&tri[1]];
        let c = vert_to_node[&tri[2]];
        if a != b && b != c && c != a {
            triangles.push([a, b, c]);
        }
    }
    if triangles.is_empty() {
        return None;
    }

    let pinned: Vec<bool> = if let Some(mask) = pinned_override {
        if mask.len() == n_nodes {
            mask.to_vec()
        } else {
            let mut out = vec![false; n_nodes];
            for (&vi, &node) in &vert_to_node {
                let slot = (vi - base_vertex) as usize;
                if mask.get(slot).copied().unwrap_or(false) {
                    out[node as usize] = true;
                }
            }
            out
        }
    } else {
        auto_pin_cloth(&node_positions, &node_uvs, lo, hi)
    };

    let mut topo = ClothTopology::from_mesh(node_positions, triangles.clone(), &pinned, &params);
    topo.uvs = node_uvs;
    let mut sim = XpbdClothSim::new(topo, params);
    sim.colliders = local_colliders.to_vec();

    let mut used = vec![false; vertex_span as usize];
    unique.iter().for_each(|v| used[(v - base_vertex) as usize] = true);
    let piece = &vertices[base_vertex as usize..=max_vertex as usize];
    let held = |i: usize| sim.inv_masses[i] == 0.0;
    let wrap = cloth_wrap::Wrap::bind(&sim.rest_positions, &sim.triangles, &held, piece, &used)?;

    let radius = (hi - lo).length() * 0.5;
    let travel = (radius * 4.0).clamp(2.0, 24.0);
    Some(ExtractedCloth {
        sim,
        wrap: Arc::new(wrap),
        unique,
        travel,
    })
}

fn auto_pin_cloth(positions: &[Vec3], uvs: &[[f32; 2]], lo: Vec3, hi: Vec3) -> Vec<bool> {
    let n = positions.len();
    let mut pinned = vec![false; n];
    let (mut v_min, mut v_max) = (f32::MAX, f32::MIN);
    for uv in uvs {
        v_min = v_min.min(uv[1]);
        v_max = v_max.max(uv[1]);
    }
    let v_span = v_max - v_min;
    if v_span > 1e-3 {
        let eps = v_span * 0.02;
        let (mut lo_y, mut lo_n) = (0.0f32, 0u32);
        let (mut hi_y, mut hi_n) = (0.0f32, 0u32);
        for (p, uv) in positions.iter().zip(uvs) {
            if uv[1] <= v_min + eps {
                lo_y += p.y;
                lo_n += 1;
            }
            if uv[1] >= v_max - eps {
                hi_y += p.y;
                hi_n += 1;
            }
        }
        let pin_lo = if lo_n > 0 && hi_n > 0 {
            (lo_y / lo_n as f32) >= (hi_y / hi_n as f32)
        } else {
            true
        };
        for (i, uv) in uvs.iter().enumerate() {
            if pin_lo {
                pinned[i] = uv[1] <= v_min + eps;
            } else {
                pinned[i] = uv[1] >= v_max - eps;
            }
        }
    }
    let count = pinned.iter().filter(|&&b| b).count();
    if count == 0 || count == n {
        pinned.fill(false);
        let y_span = hi.y - lo.y;
        if y_span > 1e-3 {
            let cutoff = hi.y - y_span * 0.02;
            for (i, p) in positions.iter().enumerate() {
                pinned[i] = p.y >= cutoff;
            }
        } else {
            let x_span = (hi.x - lo.x).max(1e-3);
            let cutoff = lo.x + x_span * 0.02;
            for (i, p) in positions.iter().enumerate() {
                pinned[i] = p.x <= cutoff;
            }
        }
    }
    let count = pinned.iter().filter(|&&b| b).count();
    if count == 0 {
        pinned[0] = true;
    } else if count == n {
        pinned[n - 1] = false;
    }
    pinned
}

fn extract_guides_from_strand_mesh(
    vertices: &[art::visual::ModelVertex],
    indices: &[u32],
    unique: &[u32],
    max_guides: usize,
) -> Vec<GuideStrandInput> {
    let n = unique.len();
    if n < 4 {
        return Vec::new();
    }
    let mut global_to_local: BTreeMap<u32, usize> = BTreeMap::new();
    for (li, &gi) in unique.iter().enumerate() {
        global_to_local.insert(gi, li);
    }

    // Disjoint-set union over triangles isolates individual strand ribbons / cards.
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn unite(parent: &mut [usize], a: usize, b: usize) {
        let ra = find(parent, a);
        let rb = find(parent, b);
        if ra != rb {
            parent[rb] = ra;
        }
    }
    for tri in indices.chunks_exact(3) {
        let a = global_to_local[&tri[0]];
        let b = global_to_local[&tri[1]];
        let c = global_to_local[&tri[2]];
        unite(&mut parent, a, b);
        unite(&mut parent, b, c);
    }
    let mut comps: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for (li, &gi) in unique.iter().enumerate() {
        let r = find(&mut parent, li);
        comps.entry(r).or_default().push(gi);
    }
    let mut valid_comps: Vec<Vec<u32>> = comps.into_values().filter(|c| c.len() >= 4).collect();
    if valid_comps.is_empty() {
        let meta = art::visual::groom::inspect_cards(vertices, indices, &art::visual::groom::Spec::default());
        return GuideStrandInput::from_card_metadata(&meta, 5, 0.16);
    }

    let max_guides = max_guides.max(1);
    let total_comps = valid_comps.len();
    let mut guides = Vec::with_capacity(total_comps.min(max_guides));
    for (ci, comp) in valid_comps.drain(..).enumerate() {
        let picked = guides.len();
        if picked >= max_guides
            || (ci as u64) * (max_guides as u64) < (picked as u64) * (total_comps as u64)
        {
            continue;
        }
        let (mut v_min, mut v_max) = (f32::MAX, f32::MIN);
        for &gi in &comp {
            let v = vertices[gi as usize].uv[1];
            v_min = v_min.min(v);
            v_max = v_max.max(v);
        }
        let use_uv = (v_max - v_min) > 1e-3;
        let mut samples: Vec<(f32, Vec3)> = comp
            .iter()
            .map(|&gi| {
                let vert = &vertices[gi as usize];
                let p = Vec3::from_array(vert.pos);
                let key = if use_uv {
                    (vert.uv[1] - v_min) / (v_max - v_min)
                } else {
                    -p.y
                };
                (key, p)
            })
            .collect();
        samples.sort_by(|a, b| a.0.total_cmp(&b.0));
        if !use_uv {
            let lo_k = samples.first().map_or(0.0, |s| s.0);
            let hi_k = samples.last().map_or(1.0, |s| s.0);
            let span = (hi_k - lo_k).max(1e-4);
            for s in &mut samples {
                s.0 = (s.0 - lo_k) / span;
            }
        }
        let segs = (comp.len() / 2).clamp(2, 64);
        let mut sums = vec![Vec3::ZERO; segs + 1];
        let mut counts = vec![0u32; segs + 1];
        for &(t, p) in &samples {
            let bin = ((t.clamp(0.0, 1.0) * segs as f32).round() as usize).min(segs);
            sums[bin] += p;
            counts[bin] += 1;
        }
        let mut pts = Vec::with_capacity(segs + 1);
        for (sum, count) in sums.into_iter().zip(counts) {
            if count > 0 {
                let p = sum / count as f32;
                if pts
                    .last()
                    .is_none_or(|prev: &Vec3| prev.distance_squared(p) > 1e-8)
                {
                    pts.push(p);
                }
            }
        }
        if pts.len() < 2 {
            let a = samples[0].1;
            let b = samples[samples.len() - 1].1;
            if a.distance(b) > 1e-4 {
                pts = (0..=4).map(|k| a.lerp(b, k as f32 * 0.25)).collect();
            } else {
                continue;
            }
        }
        guides.push(GuideStrandInput {
            rest_local_points: pts,
            stiffness: 0.16,
        });
    }
    if guides.is_empty() {
        let meta = art::visual::groom::inspect_cards(vertices, indices, &art::visual::groom::Spec::default());
        return GuideStrandInput::from_card_metadata(&meta, 5, 0.16);
    }
    guides
}

fn infer_safe_skull_collider(guides: &[GuideStrandInput]) -> Option<ClothCollider> {
    if guides.len() < 4 {
        return None;
    }
    let mut sum = Vec3::ZERO;
    for g in guides {
        sum += g.rest_local_points[0];
    }
    let center = (sum / guides.len() as f32) - vec3(0.0, 0.06, 0.0);
    let mut min_d = f32::MAX;
    let mut max_d = 0.0f32;
    for g in guides {
        let d = g.rest_local_points[0].distance(center);
        min_d = min_d.min(d);
        max_d = max_d.max(d);
    }
    if min_d >= 0.05 && max_d <= 0.35 && (max_d / min_d) <= 2.5 {
        Some(ClothCollider::Sphere {
            center,
            radius: min_d * 0.82,
        })
    } else {
        None
    }
}

struct ExtractedGroom {
    sim: HairStrandGroomSim,
    bindings: Vec<HairRenderBinding>,
    target_slots: Vec<u32>,
    hair_binds_gpu: Vec<HairBindGpu>,
    base_vertex: u32,
    vertex_span: u32,
    travel: f32,
}

fn build_groom_from_piece(
    vertices: &[art::visual::ModelVertex],
    indices: &[u32],
    guides_override: Option<Vec<GuideStrandInput>>,
    params: HairSimParams,
    mut local_colliders: Vec<ClothCollider>,
) -> Option<ExtractedGroom> {
    if indices.len() < 6 || indices.len() % 3 != 0 {
        return None;
    }
    let mut unique_set = BTreeSet::new();
    for &i in indices {
        if (i as usize) >= vertices.len() {
            return None;
        }
        unique_set.insert(i);
    }
    if unique_set.len() < 4 {
        return None;
    }
    let unique: Vec<u32> = unique_set.into_iter().collect();
    let base_vertex = *unique.first()?;
    let max_vertex = *unique.last()?;
    let vertex_span = max_vertex.checked_sub(base_vertex)?.checked_add(1)?;
    if vertex_span > MAX_PIECE_VERTEX_SPAN {
        return None;
    }

    let guides = match guides_override {
        Some(g) if !g.is_empty() => g,
        _ => extract_guides_from_strand_mesh(vertices, indices, &unique, MAX_LIVE_GUIDES),
    };
    if guides.is_empty() {
        return None;
    }
    if local_colliders.is_empty() {
        if let Some(skull) = infer_safe_skull_collider(&guides) {
            local_colliders.push(skull);
        }
    }

    let mut local_positions = Vec::with_capacity(unique.len());
    let mut target_slots = Vec::with_capacity(unique.len());
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(-f32::MAX);
    for &vi in &unique {
        let p = Vec3::from_array(vertices[vi as usize].pos);
        lo = lo.min(p);
        hi = hi.max(p);
        local_positions.push(p);
        target_slots.push(vi - base_vertex);
    }

    let sim = HairStrandGroomSim::new(&guides, local_colliders, Mat4::IDENTITY, params);
    if sim.strand_count() == 0 {
        return None;
    }
    let bindings = sim.bind_render_vertices(&local_positions, 4);
    let hair_binds_gpu: Vec<HairBindGpu> = bindings
        .iter()
        .zip(&target_slots)
        .map(|(b, &slot)| HairBindGpu {
            guides: b.guides,
            t: b.t,
            weights: b.weights,
            meta: [slot, 0, 0, 0],
        })
        .collect();
    let radius = (hi - lo).length() * 0.5;
    let travel = (radius * 3.5).clamp(1.5, 16.0);
    Some(ExtractedGroom {
        sim,
        bindings,
        target_slots,
        hair_binds_gpu,
        base_vertex,
        vertex_span,
        travel,
    })
}

/// A fine cloth mesh that has arrived and is being bound to its simulation.
struct FineFitting {
    model: usize,
    piece: usize,
    base_vertex: u32,
    fitting: cloth_wrap::Fitting,
}

/// What a cloth carries from one tick to the next.
struct HeldCloth {
    /// Positions, previous positions and velocities.
    points: [Vec<Vec3>; 3],
    colliders: Vec<ClothCollider>,
    around: surroundings::Around,
    time: f32,
    torn: Option<Box<Torn>>,
}
struct Torn {
    edges: Vec<bool>,
    bends: Vec<bool>,
    triangles: Vec<bool>,
    tears: Vec<TearEvent>,
}
/// What the hair of one piece carries from one tick to the next.
struct HeldHair {
    points: [Vec<Vec3>; 3],
    head: Mat4,
    time: f32,
}
/// Plugin-owned snapshot of all live cloth and hair of a scene at one tick of a film.
#[derive(Default)]
pub struct HeldData {
    /// How far the origin of the world had moved.
    origin: Vec3,
    cloth: Vec<Option<HeldCloth>>,
    hair: Vec<Option<HeldHair>>,
}

impl HeldSimHandle for HeldData {
    fn bytes(&self) -> usize {
        let count = |p: &[Vec<Vec3>; 3]| p.iter().map(Vec::len).sum::<usize>();
        let points = self.cloth.iter().flatten().map(|c| count(&c.points)).sum::<usize>()
            + self.hair.iter().flatten().map(|h| count(&h.points)).sum::<usize>();
        points * std::mem::size_of::<Vec3>()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Live presentation-only XPBD cloth & hair-strand groom simulation manager wired
/// into `Visuals` and `Renderer::draw` via `ClothPresentationSimHost`.
///
/// Completely decoupled from deterministic 60 Hz gameplay simulation (`world::Run`).
/// Zero allocations, zero shader linking, and zero GPU dispatches on scenes with
/// no eligible cloth or hair-strand groom pieces.
#[derive(Default)]
pub struct PresentationSim {
    film: Option<FilmMotion>,
    cloth: Vec<ClothEntry>,
    grooms: Vec<GroomEntry>,
    pending_detail_grooms: Vec<PendingDetailGroom>,
    lookup: BTreeMap<SimPieceKey, EntryRef>,
    runner: Option<Arc<GpuXpbdRunner>>,
    crews: Vec<Crew>,
    /// Places kept for fine cloth meshes that have not arrived.
    reserved_fine: Vec<cloth_wrap::Reserved>,
    /// Fine cloth meshes without room, which stay at rest.
    stiff_fine: usize,
    /// Roots whose limbs push a cloth.
    wearers: BTreeSet<usize>,
    /// How many pieces of a model stay still although they were to move: (model, what, why).
    stiff: BTreeMap<(Arc<str>, &'static str, &'static str), usize>,
    /// Bytes that all live cloth and hair may take in `Visuals::deltas`.
    bank_limit: usize,
    fitting: Vec<FineFitting>,
    /// How far the origin of a streamed world has moved since the level opened, and since the last
    /// step on the graphics card. Cloth and hair hold places in the world.
    origin: Vec3,
    shift: Vec3,
    epoch: u32,
    active_draws: usize,
    delta_bank_bytes: usize,
    /// Runtime `device.limits().max_storage_buffer_binding_size` (clamps `MAX_SIM_DELTA_BYTES`).
    device_storage_limit: Option<usize>,
    gpu_buffer_bytes: usize,
    gpu_dispatches: AtomicU64,
    cpu_scratch: Vec<[f32; 4]>,
    hair_world_scratch: Vec<Vec3>,
}

/// What a film goes on from, and where the origin of the world was then.
fn film_held_cloth(film: &FilmMotion, i: usize) -> Option<(&HeldCloth, Vec3)> {
    let held = film.from.as_ref()?.downcast_ref::<HeldData>()?;
    Some((held.cloth.get(i)?.as_ref()?, held.origin))
}

fn film_held_hair(film: &FilmMotion, i: usize) -> Option<(&HeldHair, Vec3)> {
    let held = film.from.as_ref()?.downcast_ref::<HeldData>()?;
    Some((held.hair.get(i)?.as_ref()?, held.origin))
}

impl PresentationSim {
    /// Static eligibility check used during `Renderer::assemble` so forward shaders
    /// link `deformation.wgsl` only when a scene has live cloth or hair-strand grooms.
    pub fn has_eligible_models(catalog: &art::visual::Catalog, project: &world::Project) -> bool {
        if catalog.models.is_empty() {
            return false;
        }
        let clustered: BTreeSet<(usize, usize)> = catalog
            .hierarchy
            .iter()
            .map(|g| (g.slot as usize, g.piece as usize))
            .collect();
        let mut slots = catalog.slots.iter();
        fn check_node(
            v: &world::Visual,
            project: &world::Project,
            catalog: &art::visual::Catalog,
            clustered: &BTreeSet<(usize, usize)>,
            slots: &mut std::slice::Iter<'_, u32>,
            viewmodel: bool,
        ) -> bool {
            let vm = viewmodel || v.viewmodel;
            if v.kind != "group" {
                let Some(&slot) = slots.next() else {
                    return false;
                };
                if let Some(model) = catalog.models.get(slot as usize) {
                    for (pi, piece) in model.pieces.iter().enumerate() {
                        let is_c = clustered.contains(&(slot as usize, pi));
                        if is_auto_groom_piece(piece, is_c, vm)
                            || is_auto_cloth_piece(project, model, v.shading, piece, is_c, vm)
                                .is_some()
                        {
                            return true;
                        }
                    }
                }
            }
            v.parts
                .iter()
                .any(|child| check_node(child, project, catalog, clustered, slots, vm))
        }
        for e in &project.scene.entities {
            if let Some(v) = &e.components.visual
                && check_node(v, project, catalog, &clustered, &mut slots, false)
            {
                return true;
            }
        }
        false
    }

    /// Discover eligible live cloth and hair-strand groom pieces from the loaded catalog & base stream.
    pub fn discover(
        project: &world::Project,
        catalog: &art::visual::Catalog,
        manifest_pages: &[art::scene::Page],
        parts: &[PartDiscovery],
        stream: &art::visual::Stream,
    ) -> Self {
        let mut sim = Self::default();
        if parts.is_empty() || catalog.models.is_empty() {
            return sim;
        }
        let clustered: BTreeSet<(usize, usize)> = catalog
            .hierarchy
            .iter()
            .map(|g| (g.slot as usize, g.piece as usize))
            .collect();
        // Models whose settings ask for motion: what keeps some of their pieces still.
        let mut still = BTreeMap::new();
        // Cloths that limbs may push, with the part that each belongs to.
        let mut worn = vec![];

        for part in parts {
            let Some(model) = catalog.models.get(part.model_slot) else {
                continue;
            };
            let name = || Arc::<str>::from(model.source.as_str());
            for (piece_idx, piece) in model.pieces.iter().enumerate() {
                let is_c = clustered.contains(&(part.model_slot, piece_idx));
                let first = piece.first as usize;
                let end = first.saturating_add(piece.count as usize).min(stream.indices.len());
                let piece_indices = &stream.indices[first..end];
                let strands = piece.tress == Some(art::visual::Tress::Strands);
                let asked = || if strands {
                    asset_groom_setting(project, &model.source).is_some()
                } else {
                    asset_cloth_setting(project, &model.source).is_some() && !asset_cloth_disabled(project, &model.source)
                };
                if let Some(why) = still_because(piece, is_c, part.viewmodel) && asked() {
                    *still.entry((name(), if strands { "hair" } else { "cloth" }, why)).or_insert(0) += 1;
                }

                // 1. Hair-strand groom discovery (`Tress::Strands`).
                if is_auto_groom_piece(piece, is_c, part.viewmodel) {
                    let (hair_params, hair_cols) = asset_groom_setting(project, &model.source)
                        .map(parse_groom_config)
                        .unwrap_or_default();
                    let base_key = SimPieceKey {
                        root_index: part.root_index,
                        part_index: part.part_index,
                        piece_index: piece_idx,
                        high_lod: false,
                    };
                    if let Some(ext) = build_groom_from_piece(
                        &stream.vertices,
                        piece_indices,
                        None,
                        hair_params,
                        hair_cols.clone(),
                    ) {
                        let unique: Vec<u32> = ext
                            .target_slots
                            .iter()
                            .map(|&s| ext.base_vertex + s)
                            .collect();
                        let dominant_bone = detect_dominant_bone(&stream.vertices, &unique, piece.skin);
                        sim.push_groom_entry(name(), base_key, ext, hair_params.wind, dominant_bone);
                    }
                    // Reserve a detail-LOD groom slot when strands arrive via a detail page.
                    if let Some(detail) = &model.detail {
                        let detail_v = if model.detail_vertex_count > 0 {
                            model.detail_vertex_count
                        } else {
                            manifest_pages
                                .iter()
                                .find(|p| p.id == detail.page)
                                .map_or(0, |p| p.visual_vertices)
                        };
                        if detail_v > MAX_PIECE_VERTEX_SPAN {
                            sim.stays_stiff(&name(), "fine hair", "too many vertices");
                        } else if detail_v >= 4 {
                            sim.pending_detail_grooms.push(PendingDetailGroom {
                                model: name(),
                                key: SimPieceKey {
                                    root_index: part.root_index,
                                    part_index: part.part_index,
                                    piece_index: piece_idx,
                                    high_lod: true,
                                },
                                model_slot: part.model_slot,
                                params: hair_params,
                                local_colliders: hair_cols,
                                reserved_vertex_span: detail_v,
                                bank_offset_bytes: 0,
                                bank_bytes: detail_v * STREAM_VERTEX_BYTES,
                            });
                        }
                    }
                    continue;
                }

                // 2. Cloth-tagged `Family::Fabric` / asset-opted cloth discovery.
                if let Some((cloth_params, cloth_cols)) = is_auto_cloth_piece(
                    project,
                    model,
                    part.part_shading,
                    piece,
                    is_c,
                    part.viewmodel,
                ) {
                    let Some(ext) = build_cloth_from_piece(&stream.vertices, piece_indices, cloth_params, &cloth_cols, None)
                    else {
                        sim.stays_stiff(&name(), "cloth", unusable_because(piece_indices));
                        continue;
                    };
                    let dominant_bone = detect_dominant_bone(&stream.vertices, &ext.unique, piece.skin);
                    let key = SimPieceKey {
                        root_index: part.root_index,
                        part_index: part.part_index,
                        piece_index: piece_idx,
                        high_lod: false,
                    };
                    let cloth = sim.push_cloth_entry(name(), key, ext, cloth_params.wind, cloth_cols, dominant_bone);
                    let wants = |v: &Value| v.get("limbs").and_then(Value::as_bool) != Some(false);
                    if asset_cloth_setting(project, &model.source).is_none_or(wants) {
                        worn.push((cloth, part));
                    }
                    // The fine mesh arrives later and needs its place now.
                    if let Some(detail) = &model.detail
                        && let Some(&[_, corners]) = detail.ranges.get(piece_idx)
                        && corners > 0
                    {
                        let all = if model.detail_vertex_count > 0 {
                            model.detail_vertex_count
                        } else {
                            manifest_pages.iter().find(|p| p.id == detail.page).map_or(corners, |p| p.visual_vertices)
                        };
                        sim.reserved_fine.push(cloth_wrap::Reserved {
                            model: part.model_slot,
                            piece: piece_idx,
                            cloth,
                            vertices: all.min(corners),
                            offset: 0,
                        });
                    }
                }
            }
        }
        sim.find_limbs(&worn, project, catalog, &clustered, parts, stream);
        // A model that moves in part is as its author made it: a cape with stiff buckles.
        still.retain(|(name, what, _), _| match *what {
            "hair" => sim.grooms.iter().all(|e| e.model != *name),
            _ => sim.cloth.iter().all(|e| e.model != *name),
        });
        for (key, pieces) in still {
            *sim.stiff.entry(key).or_insert(0) += pieces;
        }
        sim
    }

    /// Fit capsules to the skin of whoever wears each cloth: the other pieces of its root, and of
    /// all that the same actor moves.
    fn find_limbs(
        &mut self,
        worn: &[(usize, &PartDiscovery)],
        project: &world::Project,
        catalog: &art::visual::Catalog,
        clustered: &BTreeSet<(usize, usize)>,
        parts: &[PartDiscovery],
        stream: &art::visual::Stream,
    ) {
        if worn.is_empty() {
            return;
        }
        // Skinned models by the root and by who moves them, each looked up once.
        let wearers: Vec<_> = worn.iter().map(|(_, own)| limbs::wearer(project, own.id)).collect();
        let wanted: BTreeSet<&str> = wearers.iter().copied().flatten().collect();
        let mut by_root: BTreeMap<usize, Vec<usize>> = worn.iter().map(|(_, own)| (own.root_index, vec![])).collect();
        let mut by_wearer: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, part) in parts.iter().enumerate() {
            if part.viewmodel || catalog.models.get(part.model_slot).is_none_or(|m| m.rig.skins.is_empty()) {
                continue;
            }
            if let Some(root) = by_root.get_mut(&part.root_index) {
                root.push(i);
            }
            let above = limbs::wearer(project, part.id).filter(|w| *w != part.id);
            for id in above.into_iter().chain([part.id]).filter_map(|id| wanted.get(id)) {
                by_wearer.entry(id).or_default().push(i);
            }
        }
        let mut fitted: BTreeMap<usize, Vec<limbs::Shape>> = BTreeMap::new();
        for (&(cloth, own), wearer) in worn.iter().zip(wearers) {
            let entry = &mut self.cloth[cloth];
            let same = wearer.and_then(|w| by_wearer.get(w)).into_iter().flatten();
            let near: BTreeSet<usize> = by_root[&own.root_index].iter().chain(same).copied().collect();
            for part in near.into_iter().map(|i| &parts[i]) {
                let model = &catalog.models[part.model_slot];
                let shapes = fitted.entry(part.model_slot).or_insert_with(|| {
                    let still = |&(i, piece): &(usize, &art::visual::Piece)| {
                        let clustered = clustered.contains(&(part.model_slot, i));
                        piece.tress.is_none() && is_auto_cloth_piece(project, model, part.part_shading, piece, clustered, false).is_none()
                    };
                    limbs::fit(&stream.vertices, &stream.indices, model.pieces.iter().enumerate().filter(still).map(|(_, p)| p))
                });
                // Two skins of one root share their pose at bind.
                let to = (part.root_index == own.root_index && entry.dominant_bone.is_some()).then(|| own.local.inverse() * part.local);
                entry.limbs.extend(shapes.iter().filter_map(|shape| {
                    let mut shape = *shape;
                    if let Some(to) = to {
                        let sim = &entry.sim;
                        let free = (0..sim.rest_positions.len()).filter(|&i| sim.inv_masses[i] > 0.).map(|i| sim.rest_positions[i]);
                        let fits = limbs::beneath(shape.capsule.transform(to), free, sim.params.thickness)?;
                        shape.capsule = fits.transform(to.inverse());
                    }
                    Some(limbs::Limb { root: part.root_index, part: part.part_index, shape })
                }));
            }
            limbs::keep_largest(&mut entry.limbs);
            // The buffers take their size from this list.
            entry.sim.colliders.extend(entry.limbs.iter().map(|l| l.shape.capsule));
            self.wearers.extend(entry.limbs.iter().map(|l| l.root));
        }
    }

    fn stays_stiff(&mut self, model: &Arc<str>, what: &'static str, why: &'static str) {
        *self.stiff.entry((model.clone(), what, why)).or_insert(0) += 1;
    }

    fn push_cloth_entry(
        &mut self,
        model: Arc<str>,
        key: SimPieceKey,
        ext: ExtractedCloth,
        base_wind: Vec3,
        local_colliders: Vec<ClothCollider>,
        dominant_bone: Option<(usize, usize)>,
    ) -> usize {
        let idx = self.cloth.len();
        self.cloth.push(ClothEntry {
            model,
            stand_in: stand_in::StandIn::new(&ext.sim.rest_positions, &ext.sim.triangles, &ext.sim.inv_masses),
            reach: surroundings::Reach::new(&ext.sim.rest_positions, &ext.sim.inv_masses),
            root_index: key.root_index,
            sim: ext.sim,
            base_wind,
            local_colliders,
            limbs: vec![],
            coarse: cloth_wrap::Surface::new(ext.wrap, ext.unique[0], 0),
            fine: None,
            travel: ext.travel,
            dominant_bone,
            initialized: false,
            submitted: false,
            pixels: f32::MAX,
            last_active_epoch: 0,
            pending_root: Mat4::IDENTITY,
            last_root: Mat4::IDENTITY,
            pending_reset: true,
            gpu: None,
            gpu_prepared: None,
        });
        self.lookup.insert(key, EntryRef::Cloth(idx));
        idx
    }

    fn push_groom_entry(
        &mut self,
        model: Arc<str>,
        key: SimPieceKey,
        ext: ExtractedGroom,
        base_wind: Vec3,
        dominant_bone: Option<(usize, usize)>,
    ) -> usize {
        let idx = self.grooms.len();
        let bank_bytes = ext.vertex_span * STREAM_VERTEX_BYTES;
        self.grooms.push(GroomEntry {
            model,
            sim: ext.sim,
            base_wind,
            bindings: ext.bindings,
            target_slots: ext.target_slots,
            hair_binds_gpu: ext.hair_binds_gpu,
            base_vertex: ext.base_vertex,
            vertex_span: ext.vertex_span,
            bank_offset_bytes: 0,
            bank_bytes,
            travel: ext.travel,
            dominant_bone,
            initialized: false,
            submitted: false,
            last_active_epoch: 0,
            pending_head: Mat4::IDENTITY,
            prev_head: Mat4::IDENTITY,
            pending_reset: true,
            now_offset_bytes: 0,
            gpu: None,
            gpu_prepared: None,
        });
        self.lookup.insert(key, EntryRef::Groom(idx));
        idx
    }

    /// Explicitly register a live XPBD cloth simulation on a placed non-clustered piece.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn register_cloth(
        &mut self,
        key: SimPieceKey,
        vertices: &[art::visual::ModelVertex],
        indices: &[u32],
        params: ClothParams,
        local_colliders: Vec<ClothCollider>,
        pinned: Option<&[bool]>,
        dominant_bone: Option<(usize, usize)>,
    ) -> Result<usize, String> {
        if self.lookup.contains_key(&key) {
            return Err("presentation sim already registered for piece".into());
        }
        let ext = build_cloth_from_piece(vertices, indices, params, &local_colliders, pinned)
            .ok_or("piece geometry is ineligible for XPBD cloth simulation")?;
        Ok(self.push_cloth_entry("".into(), key, ext, params.wind, local_colliders, dominant_bone))
    }

    /// Explicitly register a live Verlet/FTL hair-strand groom simulation on a placed piece.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn register_groom(
        &mut self,
        key: SimPieceKey,
        vertices: &[art::visual::ModelVertex],
        indices: &[u32],
        guides: Option<Vec<GuideStrandInput>>,
        params: HairSimParams,
        local_colliders: Vec<ClothCollider>,
        dominant_bone: Option<(usize, usize)>,
    ) -> Result<usize, String> {
        if self.lookup.contains_key(&key) {
            return Err("presentation sim already registered for piece".into());
        }
        let ext = build_groom_from_piece(vertices, indices, guides, params, local_colliders)
            .ok_or("piece geometry is ineligible for hair-strand groom simulation")?;
        Ok(self.push_groom_entry("".into(), key, ext, params.wind, dominant_bone))
    }

    pub fn is_empty(&self) -> bool {
        self.cloth.is_empty() && self.grooms.is_empty() && self.pending_detail_grooms.is_empty()
    }

    pub fn header_rows(&self) -> usize {
        2 * (self.cloth.len() + self.grooms.len() + self.pending_detail_grooms.len())
    }

    fn record_device_limits(&mut self, d: &Device) {
        let limits = d.limits();
        let hw = u64::from(limits.max_storage_buffer_binding_size)
            .min(limits.max_buffer_size)
            .min(usize::MAX as u64) as usize;
        self.device_storage_limit = Some(hw);
    }

    /// Reserve ping-pong delta banks inside `Visuals::deltas` after all descriptor rows
    /// and plugin deformation buffers. Allocates 0 bytes when no live sims exist.
    /// What does not fit stays still and is named in the report.
    pub fn reserve_banks(&mut self, rows_capacity: &mut usize) -> Result<(), String> {
        self.leave_out_what_does_not_fit(*rows_capacity);
        self.reserve_banks_budget(rows_capacity)
    }

    fn bank_budget(&self, descriptor_rows: usize) -> usize {
        let room = self.device_storage_limit.map_or(usize::MAX, |hw| hw.saturating_sub(descriptor_rows.saturating_mul(16)));
        MAX_SIM_DELTA_BYTES.min(room)
    }

    /// Cloth and hair that find no room leave the simulation, and the level runs with them at
    /// rest. The first placed keep their room. Only for a level that is being made.
    fn leave_out_what_does_not_fit(&mut self, descriptor_rows: usize) {
        if self.is_empty() {
            return;
        }
        let budget = self.bank_budget(descriptor_rows);
        self.bank_limit = budget;
        let most = self.device_storage_limit.unwrap_or(usize::MAX);
        let mut taken = 0;
        // `own`: the largest buffer that the piece needs for itself.
        let mut fits = |bank: u32, own: usize| {
            let all = taken + 2 * bank as usize;
            let fits = all <= budget && own <= most;
            if fits {
                taken = all;
            }
            fits
        };
        let cloth: Vec<bool> = self.cloth.iter().map(|e| fits(e.coarse.bank(), table_bytes(&e.sim).into_iter().max().unwrap_or(0))).collect();
        let grooms: Vec<bool> = self.grooms.iter().map(|e| fits(e.bank_bytes, size_of_val(&*e.hair_binds_gpu))).collect();
        let fine: Vec<bool> = self.pending_detail_grooms.iter().map(|e| fits(e.bank_bytes, 0)).collect();
        if cloth.iter().chain(&grooms).chain(&fine).all(|&fits| fits) {
            return;
        }
        // Where an entry stands once those before it have gone.
        let places = |kept: &[bool]| -> Vec<Option<usize>> {
            let mut next = 0..;
            kept.iter().map(|&k| if k { next.next() } else { None }).collect()
        };
        let (cloth_at, groom_at) = (places(&cloth), places(&grooms));
        let mut gone: Vec<(Arc<str>, &'static str)> = vec![];
        for (entry, _) in self.cloth.iter().zip(&cloth).filter(|(_, fits)| !**fits) {
            gone.push((entry.model.clone(), "cloth"));
        }
        for (entry, _) in self.grooms.iter().zip(&grooms).filter(|(_, fits)| !**fits) {
            gone.push((entry.model.clone(), "hair"));
        }
        for (entry, _) in self.pending_detail_grooms.iter().zip(&fine).filter(|(_, fits)| !**fits) {
            gone.push((entry.model.clone(), "fine hair"));
        }
        for (model, what) in gone {
            self.stays_stiff(&model, what, "memory");
        }
        let mut kept = cloth.into_iter();
        self.cloth.retain(|_| kept.next() == Some(true));
        let mut kept = grooms.into_iter();
        self.grooms.retain(|_| kept.next() == Some(true));
        let mut kept = fine.into_iter();
        self.pending_detail_grooms.retain(|_| kept.next() == Some(true));
        self.lookup = std::mem::take(&mut self.lookup)
            .into_iter()
            .filter_map(|(key, at)| {
                let at = match at {
                    EntryRef::Cloth(i) => EntryRef::Cloth(cloth_at[i]?),
                    EntryRef::Fine(i) => EntryRef::Fine(cloth_at[i]?),
                    EntryRef::Groom(i) => EntryRef::Groom(groom_at[i]?),
                };
                Some((key, at))
            })
            .collect();
        self.reserved_fine.retain_mut(|r| {
            let at = cloth_at[r.cloth];
            r.cloth = at.unwrap_or_default();
            at.is_some()
        });
    }

    /// Reserve ping-pong delta banks clamped to a runtime storage-buffer binding limit
    /// (e.g., `device.limits().max_storage_buffer_binding_size`).
    pub fn reserve_banks_with_limit(
        &mut self,
        rows_capacity: &mut usize,
        max_storage_binding_bytes: usize,
    ) -> Result<(), String> {
        self.device_storage_limit = Some(max_storage_binding_bytes);
        self.reserve_banks(rows_capacity)
    }

    fn reserve_banks_budget(&mut self, rows_capacity: &mut usize) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        if *rows_capacity > 0x007f_ffff {
            return Err("too many morph or presentation-sim descriptors".into());
        }
        let start_bytes = (*rows_capacity as u32)
            .checked_mul(16)
            .ok_or("presentation-sim descriptor offset overflow")?;
        let budget = self.bank_budget(*rows_capacity);
        let mut at = start_bytes;
        let mut total_bank_bytes = 0usize;
        let mut alloc = |bank_bytes: u32| -> Result<u32, String> {
            let pair = bank_bytes
                .checked_mul(2)
                .ok_or("presentation-sim bank overflow")?;
            let total = total_bank_bytes
                .checked_add(pair as usize)
                .ok_or("presentation-sim bank size overflow")?;
            if total > budget {
                return Err(format!(
                    "presentation-sim delta banks ({:.1} MiB) exceed {:.1} MiB budget",
                    total as f64 / (1024.0 * 1024.0),
                    budget as f64 / (1024.0 * 1024.0),
                ));
            }
            let off = at;
            at = at.checked_add(pair).ok_or("presentation-sim offset overflow")?;
            total_bank_bytes = total;
            Ok(off)
        };
        for entry in &mut self.cloth {
            entry.coarse.offset = alloc(entry.coarse.bank())?;
        }
        for entry in &mut self.grooms {
            entry.bank_offset_bytes = alloc(entry.bank_bytes)?;
        }
        for pending in &mut self.pending_detail_grooms {
            pending.bank_offset_bytes = alloc(pending.bank_bytes)?;
        }
        // A fine mesh without room stays at rest. The rest of the game runs.
        for entry in &mut self.cloth {
            if let Some(fine) = &mut entry.fine {
                fine.offset = alloc(fine.bank())?;
            }
        }
        let before = self.reserved_fine.len();
        let (cloth, stiff) = (&self.cloth, &mut self.stiff);
        self.reserved_fine.retain_mut(|r| match alloc(r.vertices.saturating_mul(STREAM_VERTEX_BYTES)) {
            Ok(offset) => {
                r.offset = offset;
                true
            }
            Err(_) => {
                *stiff.entry((cloth[r.cloth].model.clone(), "fine cloth", "memory")).or_insert(0) += 1;
                false
            }
        });
        self.stiff_fine += before - self.reserved_fine.len();
        self.delta_bank_bytes = total_bank_bytes;
        *rows_capacity = (at as usize).div_ceil(16);
        Ok(())
    }

    /// Re-pack all presentation-sim ping-pong banks starting at `descriptor_rows * 16`
    /// (used when dynamically registering a cloth/groom after `Visuals::new`).
    pub fn repack_banks(
        &mut self,
        descriptor_rows: usize,
        rows_capacity: &mut usize,
    ) -> Result<(), String> {
        *rows_capacity = descriptor_rows;
        for entry in &mut self.cloth {
            entry.initialized = false;
        }
        for entry in &mut self.grooms {
            entry.initialized = false;
        }
        self.reserve_banks_budget(rows_capacity)
    }

    /// Use the pipelines of another level, or of the renderer.
    fn share_programs(&mut self, programs: &dyn SimPrograms) {
        if let Some(Programs(runner)) = programs.as_any().downcast_ref() {
            self.runner.get_or_insert_with(|| runner.clone());
        }
    }

    /// Lazily compile `GpuXpbdRunner` and upload GPU buffers for all active entries.
    /// Does nothing (0 bytes, 0 pipelines) when no entries exist.
    pub fn attach_gpu(&mut self, d: &Device, deltas: &Buffer) {
        self.record_device_limits(d);
        if self.cloth.is_empty() && self.grooms.is_empty() {
            return;
        }
        let runner = self.runner.get_or_insert_with(|| {
            // Somebody waits for these, so every core helps.
            #[cfg(not(target_arch = "wasm32"))]
            let made = ::render::pipeline_batch::together(d, || GpuXpbdRunner::new(d));
            #[cfg(target_arch = "wasm32")]
            let made = GpuXpbdRunner::new(d);
            Arc::new(made)
        });
        let (small, large): (Vec<_>, Vec<_>) = (self.cloth.iter_mut())
            .filter(|e| e.gpu.is_none())
            .partition(|e| e.sim.triangles.len() <= SMALL_CLOTH_TRIANGLES);
        for entry in large {
            entry.gpu = Some(runner.attach_cloth(d, &entry.sim, deltas));
            self.gpu_buffer_bytes += entry.gpu.as_ref().map_or(0, |a| a.bytes);
        }
        let sizes: Vec<_> = small.iter().map(|e| table_bytes(&e.sim)).collect();
        let workgroups = d.limits().max_compute_workgroups_per_dimension as usize;
        let mut small = small.into_iter();
        for count in crew_sizes(&sizes, self.device_storage_limit.unwrap_or(usize::MAX), workgroups) {
            let members: Vec<_> = small.by_ref().take(count).collect();
            let sims: Vec<_> = members.iter().map(|e| &e.sim).collect();
            let (crew, attached) = runner.attach_crew(d, self.crews.len(), &sims, deltas);
            self.crews.push(crew);
            for (entry, att) in members.into_iter().zip(attached) {
                self.gpu_buffer_bytes += att.bytes;
                entry.gpu = Some(att);
            }
        }
        for entry in &mut self.cloth {
            if let Some(att) = &entry.gpu {
                for surface in std::iter::once(&mut entry.coarse).chain(&mut entry.fine) {
                    self.gpu_buffer_bytes += surface.attach(&runner.wrapper, d, att.bufs.node_range(), deltas);
                }
            }
        }
        for entry in &mut self.grooms {
            if entry.gpu.is_none() {
                let att = runner.attach_hair(d, &entry.sim, &entry.hair_binds_gpu, deltas);
                self.gpu_buffer_bytes += att.bytes;
                entry.gpu = Some(att);
            }
        }
    }

    /// Rebind `@group(1)` `out_deltas` after a dynamic `Visuals::deltas` reallocation.
    pub fn rebind_deltas(&mut self, d: &Device, deltas: &Buffer) {
        self.record_device_limits(d);
        let Some(runner) = &self.runner else {
            return;
        };
        for entry in &mut self.cloth {
            // `attach_gpu` binds the meshes to the new buffer.
            self.gpu_buffer_bytes -= entry.coarse.detach() + entry.fine.as_mut().map_or(0, |f| f.detach());
            if let Some(att) = &mut entry.gpu {
                att.live_bind_group = runner.build_live_bind_group(
                    d,
                    &att.pose_sync,
                    &att.rest_local,
                    &att.emit_params,
                    deltas,
                    &att.emit_aux,
                );
            }
        }
        for entry in &mut self.grooms {
            if let Some(att) = &mut entry.gpu {
                att.live_bind_group = runner.build_live_bind_group(
                    d,
                    &att.pose_sync,
                    &att.rest_local,
                    &att.emit_params,
                    deltas,
                    &att.emit_aux,
                );
            }
        }
    }

    /// Activate pre-reserved detail-LOD `Tress::Strands` grooms once a model's detail
    /// page arrives in `Visuals::install`. Returns added GPU buffer bytes.
    pub fn on_detail_installed(
        &mut self,
        model_slot: usize,
        catalog: &art::visual::Catalog,
        detail_stream: &art::visual::Stream,
        detail_base: u32,
        device: &Device,
        deltas: &Buffer,
    ) -> usize {
        self.record_device_limits(device);
        if self.pending_detail_grooms.is_empty() && self.reserved_fine.is_empty() {
            return 0;
        }
        let Some(model) = catalog.models.get(model_slot) else {
            return 0;
        };
        let Some(detail) = &model.detail else {
            return 0;
        };
        let bytes_before = self.gpu_buffer_bytes;
        let mut remaining = Vec::new();
        let pending = std::mem::take(&mut self.pending_detail_grooms);
        for item in pending {
            if item.model_slot != model_slot {
                remaining.push(item);
                continue;
            }
            let Some(&[first, count]) = detail.ranges.get(item.key.piece_index) else {
                continue;
            };
            let end = (first as usize)
                .saturating_add(count as usize)
                .min(detail_stream.indices.len());
            let piece_indices = &detail_stream.indices[first as usize..end];
            let Some(mut ext) = build_groom_from_piece(
                &detail_stream.vertices,
                piece_indices,
                None,
                item.params,
                item.local_colliders,
            ) else {
                continue;
            };
            if ext.vertex_span > item.reserved_vertex_span {
                continue;
            }
            let local_unique: Vec<u32> = ext
                .target_slots
                .iter()
                .map(|&s| ext.base_vertex + s)
                .collect();
            let piece_skin = model
                .pieces
                .get(item.key.piece_index)
                .and_then(|p| p.skin);
            let dominant_bone =
                detect_dominant_bone(&detail_stream.vertices, &local_unique, piece_skin);
            // Rebase `base_vertex` into global `Visuals::vertices` coordinates.
            ext.base_vertex += detail_base;
            let idx = self.push_groom_entry(item.model, item.key, ext, item.params.wind, dominant_bone);
            // Reuse the pre-reserved bank slot in place (tight bank_bytes <= item.bank_bytes).
            self.grooms[idx].bank_offset_bytes = item.bank_offset_bytes;
        }
        self.pending_detail_grooms = remaining;
        self.bind_fine(model_slot, &detail.ranges, detail_stream, detail_base);
        self.attach_gpu(device, deltas);
        self.gpu_buffer_bytes.saturating_sub(bytes_before)
    }

    /// Start to bind the arrived fine cloth pieces of a model to their simulations.
    fn bind_fine(&mut self, model: usize, ranges: &[[u32; 2]], stream: &art::visual::Stream, detail_base: u32) {
        // Every placement of a model has the same meshes.
        let mut pieces: Vec<(usize, usize, u32)> =
            self.reserved_fine.iter().filter(|r| r.model == model).map(|r| (r.piece, r.cloth, r.vertices)).collect();
        pieces.sort_unstable();
        pieces.dedup_by_key(|p| p.0);
        for (piece, cloth, room) in pieces {
            let sim = &self.cloth[cloth].sim;
            let start = || {
                let &[first, count] = ranges.get(piece)?;
                let indices = stream.indices.get(first as usize..first as usize + count as usize)?;
                let (lo, hi) = (*indices.iter().min()?, *indices.iter().max()?);
                let vertices = stream.vertices.get(lo as usize..=hi as usize)?;
                if vertices.len() > room as usize {
                    return None;
                }
                let mut used = vec![false; vertices.len()];
                indices.iter().for_each(|&i| used[(i - lo) as usize] = true);
                let pinned = |i: usize| sim.inv_masses[i] == 0.;
                let fitting = cloth_wrap::Fitting::new(&sim.rest_positions, &sim.triangles, &pinned, vertices, &used)?;
                Some(FineFitting { model, piece, base_vertex: detail_base + lo, fitting })
            };
            match start() {
                Some(fitting) => self.fitting.push(fitting),
                None => {
                    let name = self.cloth[cloth].model.clone();
                    self.stays_stiff(&name, "fine cloth", "no usable surface");
                    let before = self.reserved_fine.len();
                    self.reserved_fine.retain(|r| (r.model, r.piece) != (model, piece));
                    self.stiff_fine += before - self.reserved_fine.len();
                }
            }
        }
    }

    /// True while a fine cloth mesh of the model cannot move yet. The coarse
    /// mesh stays in use until then.
    pub fn is_fitting(&self, model: usize) -> bool {
        self.fitting.iter().any(|f| f.model == model)
    }

    /// Continue to bind fine meshes, a part per frame, or all of them for a
    /// film. Returns added GPU buffer bytes.
    pub fn fit_fine(&mut self, device: &Device, deltas: &Buffer, offline: bool) -> usize {
        self.record_device_limits(device);
        let bytes_before = self.gpu_buffer_bytes;
        while let Some(f) = self.fitting.first_mut() {
            if !offline && !f.fitting.advance(FITTED_PER_FRAME) {
                break;
            }
            let f = self.fitting.remove(0);
            let wrap = Arc::new(f.fitting.finish());
            let (here, rest) = std::mem::take(&mut self.reserved_fine)
                .into_iter()
                .partition::<Vec<_>, _>(|r| (r.model, r.piece) == (f.model, f.piece));
            self.reserved_fine = rest;
            for r in here {
                self.cloth[r.cloth].fine = Some(cloth_wrap::Surface::new(wrap.clone(), f.base_vertex, r.offset));
                let coarse = self.lookup.iter().find(|(_, e)| matches!(e, EntryRef::Cloth(i) if *i == r.cloth)).map(|(k, _)| *k);
                if let Some(key) = coarse {
                    self.lookup.insert(SimPieceKey { high_lod: true, ..key }, EntryRef::Fine(r.cloth));
                }
            }
            self.attach_gpu(device, deltas);
            if !offline {
                break;
            }
        }
        self.gpu_buffer_bytes.saturating_sub(bytes_before)
    }

    pub fn has_piece(&self, key: SimPieceKey) -> bool {
        self.lookup.contains_key(&key)
    }

    pub fn piece_dominant_bone(&self, key: SimPieceKey) -> Option<(usize, usize)> {
        match *self.lookup.get(&key)? {
            EntryRef::Cloth(i) | EntryRef::Fine(i) => self.cloth[i].dominant_bone,
            EntryRef::Groom(i) => self.grooms[i].dominant_bone,
        }
    }

    pub fn piece_travel(&self, key: SimPieceKey) -> f32 {
        match self.lookup.get(&key).copied() {
            Some(EntryRef::Cloth(i) | EntryRef::Fine(i)) => self.cloth[i].travel,
            Some(EntryRef::Groom(i)) => self.grooms[i].travel,
            None => 0.0,
        }
    }

    pub fn piece_box(&self, key: SimPieceKey, sim_root: Mat4) -> Option<SheetBox> {
        let (EntryRef::Cloth(i) | EntryRef::Fine(i)) = *self.lookup.get(&key)? else {
            return None;
        };
        let e = &self.cloth[i];
        Some(match &self.film {
            Some(film) => match film_held_cloth(film, i) {
                Some((held, from)) => {
                    let by = self.origin - from;
                    e.stand_in.of(sim_root, &held.points[0].iter().map(|p| *p + by).collect::<Vec<_>>())
                }
                None => e.stand_in.at_rest(sim_root),
            },
            // One that was not drawn starts from rest.
            None if !e.initialized || self.epoch.wrapping_sub(e.last_active_epoch) > 1 => e.stand_in.at_rest(sim_root),
            None => e.stand_in.shown(sim_root),
        })
    }

    pub fn begin_frame(&mut self) {
        // The steps between two pictures belong to neither.
        if !self.advancing() {
            self.epoch = self.epoch.wrapping_add(1).max(1);
        }
        self.active_draws = 0;
        for entry in &mut self.cloth {
            entry.coarse.begin_frame();
            if let Some(fine) = &mut entry.fine {
                fine.begin_frame();
            }
            entry.submitted = false;
            entry.pixels = f32::MAX;
            entry.gpu_prepared = None;
        }
        for entry in &mut self.grooms {
            entry.submitted = false;
            entry.gpu_prepared = None;
        }
    }

    pub fn set_film(&mut self, film: Option<FilmMotion>) {
        self.film = film;
    }

    /// Before the pieces of a draw. See `FrameView::origin`.
    pub fn set_origin(&mut self, origin: Vec3) {
        let by = origin - std::mem::replace(&mut self.origin, origin);
        if by == Vec3::ZERO {
            return;
        }
        self.shift += by;
        let to = Mat4::from_translation(by);
        for e in &mut self.cloth {
            e.pending_root = to * e.pending_root;
            e.stand_in.shift(by);
            e.sim.shift(by);
        }
        for e in &mut self.grooms {
            e.prev_head = to * e.prev_head;
            e.sim.shift(by);
        }
    }

    /// Whether this draw only advances the pieces.
    pub fn advancing(&self) -> bool {
        self.film.as_ref().is_some_and(|f| f.advance)
    }

    pub fn needs_pose(&self, root_index: usize) -> bool {
        self.moves_root(root_index) || self.wearers.contains(&root_index)
    }

    pub fn moves_root(&self, root_index: usize) -> bool {
        let at = |root_index| SimPieceKey { root_index, part_index: 0, piece_index: 0, high_lod: false };
        self.lookup.range(at(root_index)..at(root_index + 1)).next().is_some()
    }

    /// The pieces advanced by this draw.
    pub fn hold(&self) -> Held {
        Held::new(HeldData {
            origin: self.origin,
            cloth: self.cloth.iter().map(|e| e.submitted.then(|| e.sim.hold())).collect(),
            hair: self.grooms.iter().map(|e| e.submitted.then(|| e.sim.hold())).collect(),
        })
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    pub fn active_draws(&self) -> usize {
        self.active_draws
    }

    fn parity(&self) -> u32 {
        self.epoch & 1
    }

    /// Register a visible/shadow-casting piece for this frame and return its checked
    /// stream descriptor offsets for `Visuals::deltas`. `cut` drops the picture's history. The
    /// piece moves on through it, unless its actor jumped in the same frame.
    pub fn appear(&mut self, key: SimPieceKey, pixels: f32) {
        if let Some(EntryRef::Cloth(i) | EntryRef::Fine(i)) = self.lookup.get(&key) {
            self.cloth[*i].pixels = pixels;
        }
    }
    pub fn submit_piece(
        &mut self,
        key: SimPieceKey,
        sim_root: Mat4,
        reset: bool,
        cut: bool,
        allow_strands: bool,
    ) -> Option<PieceStreamDesc> {
        let eref = *self.lookup.get(&key)?;
        let parity = self.parity();
        let epoch = self.epoch;
        let shown = !self.advancing();
        match eref {
            EntryRef::Cloth(i) | EntryRef::Fine(i) => {
                let e = &mut self.cloth[i];
                let jump = e.pending_root.w_axis.distance(sim_root.w_axis);
                let effective_reset = match &self.film {
                    Some(film) => film_held_cloth(film, i).is_none(),
                    None => reset
                        || !e.initialized
                        || e.last_active_epoch.wrapping_add(1) != epoch
                        || cut && jump > MAX_CUT_STEP,
                };
                e.last_root = e.pending_root;
                e.pending_root = sim_root;
                e.pending_reset = effective_reset;
                e.submitted = true;
                self.active_draws += 1;
                if !shown {
                    return Some(PieceStreamDesc::default());
                }
                e.last_active_epoch = epoch;
                let surface = match (&mut e.fine, eref) {
                    (Some(fine), EntryRef::Fine(_)) => fine,
                    _ => &mut e.coarse,
                };
                let (now_bytes, old_bytes) = surface.submit(epoch, effective_reset || cut);
                Some(PieceStreamDesc {
                    base_vertex: surface.base_vertex,
                    now_word: now_bytes / 4,
                    old_word: old_bytes / 4,
                    travel: e.travel,
                })
            }
            EntryRef::Groom(i) => {
                if !allow_strands {
                    return None;
                }
                let e = &mut self.grooms[i];
                let absent = !e.initialized || e.last_active_epoch.wrapping_add(1) != epoch;
                let effective_reset = match &self.film {
                    Some(film) => film_held_hair(film, i).is_none(),
                    None => reset || absent,
                };
                let now_bytes = e.bank_offset_bytes + parity * e.bank_bytes;
                let old_bytes = if effective_reset || cut || absent {
                    now_bytes
                } else {
                    e.bank_offset_bytes + (1 - parity) * e.bank_bytes
                };
                e.pending_head = sim_root;
                e.pending_reset = effective_reset;
                e.submitted = true;
                self.active_draws += 1;
                if !shown {
                    return Some(PieceStreamDesc::default());
                }
                e.last_active_epoch = epoch;
                e.now_offset_bytes = now_bytes;
                Some(PieceStreamDesc {
                    base_vertex: e.base_vertex,
                    now_word: now_bytes / 4,
                    old_word: old_bytes / 4,
                    travel: e.travel,
                })
            }
        }
    }

    /// Step CPU-path entries (offline deterministic film, tearing-enabled cloth, or headless)
    /// and upload uniform/pose data for GPU-path entries before `encode()`.
    pub fn prepare_and_upload(
        &mut self,
        q: &Queue,
        deltas: &Buffer,
        weather_wind: f32,
        dt: f32,
        offline: bool,
        around: &Surroundings<'_>,
    ) {
        let shift = std::mem::take(&mut self.shift);
        if self.active_draws == 0 {
            return;
        }
        let gather = surroundings::Gather::new(around);
        let dt = dt.clamp(0.0, MAX_SIM_DT);
        let scene_wind = SCENE_WIND_DIR * (weather_wind * 4.0);
        let runner = self.runner.as_deref();
        let film = self.film.as_ref();
        let shown = film.is_none_or(|f| !f.advance);
        let origin = self.origin;

        for (i, entry) in self.cloth.iter_mut().enumerate() {
            if !entry.submitted {
                continue;
            }
            let eff_wind = entry.base_wind + scene_wind;
            entry.sim.params.wind = eff_wind;
            // What a film goes on from has limbs too.
            let held = film.and_then(|f| film_held_cloth(f, i));
            let mut world_cols: Vec<ClothCollider> = entry
                .local_colliders
                .iter()
                .map(|c| c.transform(entry.pending_root))
                .collect();
            for limb in &entry.limbs {
                let now = (around.bones)(limb.root, limb.part, limb.shape.skin, limb.shape.joint);
                let now = now.filter(Mat4::is_finite).map(|bone| limb.shape.at(bone));
                // Those of a hidden wearer stay where they were.
                let last = || held.map_or(&entry.sim.colliders, |h| &h.0.colliders).get(world_cols.len()).copied();
                let last = || last().filter(|_| entry.initialized || held.is_some());
                world_cols.push(now.or_else(last).unwrap_or(NOWHERE));
            }
            let use_gpu = !offline
                && entry.sim.params.max_stretch_ratio.is_none()
                && runner.is_some()
                && entry.gpu.is_some();
            if use_gpu {
                let r = runner.unwrap();
                let att = entry.gpu.as_mut().unwrap();
                let near = gather.around(entry.root_index, entry.pending_root, entry.reach, &entry.sim.around);
                entry.sim.around.follow(near, entry.pending_reset);
                if entry.pending_reset {
                    entry.stand_in.reset(entry.pending_root);
                } else {
                    entry.stand_in.step(entry.pending_root, &entry.sim.params, &world_cols, &entry.sim.around, entry.sim.time, dt);
                }
                entry.sim.set_colliders(world_cols, entry.pending_reset);
                let prep = r.prepare_live_cloth(
                    q,
                    att,
                    entry.pending_root,
                    &entry.sim,
                    shift,
                    dt,
                    entry.pending_reset,
                    entry.pixels,
                );
                if !entry.pending_reset {
                    entry.sim.time += dt;
                } else {
                    entry.sim.time = 0.0;
                }
                entry.gpu_prepared = Some(prep);
                for surface in std::iter::once(&entry.coarse).chain(&entry.fine) {
                    surface.upload(&r.wrapper, q, entry.pending_root, entry.last_root);
                }
            } else {
                for surface in std::iter::once(&entry.coarse).chain(&entry.fine).filter(|_| shown) {
                    surface.write(q, deltas, When::Before, &entry.sim, entry.last_root, &mut self.cpu_scratch);
                }
                // What moves from here is the tick before, not the last picture.
                if let Some((held, from)) = held {
                    entry.sim.resume(held);
                    entry.sim.shift(origin - from);
                }
                entry.sim.set_colliders(world_cols, entry.pending_reset);
                let near = gather.around(entry.root_index, entry.pending_root, entry.reach, &entry.sim.around);
                entry.sim.around.follow(near, entry.pending_reset);
                if entry.pending_reset {
                    if let Some(film) = film {
                        entry.sim.mend(None);
                        entry.sim.reset(entry.pending_root);
                        entry.sim.time = film.clock;
                    } else {
                        entry.sim.reset(entry.pending_root);
                    }
                } else {
                    entry.sim.set_root_transform(entry.pending_root);
                    entry.sim.step(dt);
                }
                if film.is_none() {
                    entry.stand_in.follow(entry.pending_root, &entry.sim.positions);
                }
                for surface in std::iter::once(&entry.coarse).chain(&entry.fine).filter(|_| shown) {
                    surface.write(q, deltas, When::Now, &entry.sim, entry.pending_root, &mut self.cpu_scratch);
                }
                entry.gpu_prepared = None;
            }
            entry.initialized = true;
        }

        for (i, crew) in self.crews.iter().enumerate() {
            let prepared = self.cloth.iter().filter(|e| e.gpu_prepared.is_some());
            let prepared = prepared.filter_map(|e| e.gpu.as_ref()).filter_map(|a| Some((a.seat?, a.entry)));
            GpuXpbdRunner::write_crew(q, crew, prepared.filter(|(s, _)| s.crew == i).map(|(s, e)| (s.slot, e)));
        }

        for (i, entry) in self.grooms.iter_mut().enumerate() {
            if !entry.submitted {
                continue;
            }
            let eff_wind = entry.base_wind + scene_wind;
            entry.sim.params.wind = eff_wind;
            entry.sim.lag = gust_lag(origin);
            let use_gpu = !offline && runner.is_some() && entry.gpu.is_some();
            if use_gpu {
                let r = runner.unwrap();
                let att = entry.gpu.as_mut().unwrap();
                let prev_head = if entry.pending_reset || !entry.initialized {
                    entry.pending_head
                } else {
                    entry.prev_head
                };
                let prep = r.prepare_live_hair(
                    q,
                    att,
                    entry.pending_head,
                    prev_head,
                    shift,
                    &entry.sim.local_colliders,
                    &entry.sim.params,
                    dt,
                    entry.sim.time - entry.sim.lag,
                    entry.pending_reset,
                    entry.now_offset_bytes / 4,
                );
                if !entry.pending_reset {
                    entry.sim.time += dt;
                } else {
                    entry.sim.time = 0.0;
                }
                entry.gpu_prepared = Some(prep);
            } else {
                if let Some((held, from)) = film.and_then(|f| film_held_hair(f, i)) {
                    entry.sim.resume(held);
                    entry.sim.shift(origin - from);
                }
                if entry.pending_reset {
                    entry.sim.reset_to_pose(entry.pending_head);
                    if let Some(film) = film {
                        entry.sim.time = film.clock;
                    }
                } else {
                    entry.sim.step(entry.pending_head, dt);
                }
                if !shown {
                    continue;
                }
                self.hair_world_scratch.resize(entry.bindings.len(), Vec3::ZERO);
                entry
                    .sim
                    .skin_render_vertices(&entry.bindings, &mut self.hair_world_scratch);
                let vec4_count = entry.vertex_span as usize * 2;
                self.cpu_scratch.clear();
                self.cpu_scratch.resize(vec4_count, [0.0; 4]);
                for ((&slot, b), &live_w) in entry
                    .target_slots
                    .iter()
                    .zip(&entry.bindings)
                    .zip(&self.hair_world_scratch)
                {
                    let rest_w = entry.pending_head.transform_point3(b.rest_local_offset);
                    let disp = live_w - rest_w;
                    let base = slot as usize * 2;
                    self.cpu_scratch[base] = [disp.x, disp.y, disp.z, 1.0];
                    self.cpu_scratch[base + 1] = [0.0; 4];
                }
                q.write_buffer(
                    deltas,
                    u64::from(entry.now_offset_bytes),
                    bytemuck::cast_slice(&self.cpu_scratch),
                );
                entry.gpu_prepared = None;
            }
            entry.prev_head = entry.pending_head;
            entry.initialized = true;
        }
    }

    pub fn has_pending_gpu(&self) -> bool {
        self.runner.is_some()
            && (self.cloth.iter().any(|e| e.gpu_prepared.is_some())
                || self.grooms.iter().any(|e| e.gpu_prepared.is_some()))
    }

    /// Encode all pending GPU XPBD cloth & hair-strand compute passes into the frame's
    /// `CommandEncoder` (before shadow cascades, depth prepass, and forward shading).
    pub fn encode(&self, enc: &mut w::CommandEncoder) {
        let Some(runner) = &self.runner else {
            return;
        };
        let mut total_dispatches = 0u64;
        let pass = &mut simulation_pass(enc);
        let show = |pass: &mut w::ComputePass, entry: &ClothEntry, when| {
            let surfaces = std::iter::once(&entry.coarse).chain(&entry.fine);
            surfaces.map(|s| s.encode(&runner.wrapper, pass, when)).sum::<u64>()
        };
        let moving = || self.cloth.iter().filter_map(|e| Some((e, e.gpu.as_ref()?, e.gpu_prepared?)));
        for (entry, att, prep) in moving() {
            total_dispatches += show(pass, entry, When::Before);
            total_dispatches += runner.encode_live(pass, att, prep);
        }
        for (i, crew) in self.crews.iter().enumerate() {
            if moving().any(|(_, att, _)| att.seat.is_some_and(|s| s.crew == i)) {
                runner.encode_crew(pass, crew);
                total_dispatches += 1;
            }
        }
        for (entry, ..) in moving() {
            total_dispatches += show(pass, entry, When::Now);
        }
        for entry in &self.grooms {
            if let (Some(att), Some(prep)) = (&entry.gpu, entry.gpu_prepared) {
                total_dispatches += runner.encode_live(pass, att, prep);
            }
        }
        if total_dispatches > 0 {
            self.gpu_dispatches
                .fetch_add(total_dispatches, Ordering::Relaxed);
        }
    }

    pub fn gpu_bytes(&self) -> usize {
        self.gpu_buffer_bytes
    }

    pub fn total_bytes(&self) -> usize {
        self.gpu_buffer_bytes + self.delta_bank_bytes
    }

    pub fn empty_report() -> Value {
        ::render::gpu_sim::PresentationSim::empty_report()
    }

    pub fn report(&self) -> Value {
        let active_cloth = self.cloth.iter().filter(|e| e.submitted).count();
        let active_grooms = self.grooms.iter().filter(|e| e.submitted).count();
        let fine_verts: usize = self.cloth.iter().filter_map(|e| e.fine.as_ref()).map(|f| f.vertices()).sum();
        let cloth_verts = fine_verts + self.cloth.iter().map(|e| e.coarse.vertices()).sum::<usize>();
        let groom_verts: usize = self
            .grooms
            .iter()
            .filter(|e| e.submitted)
            .map(|e| e.bindings.len())
            .sum();
        let tears: usize = self
            .cloth
            .iter()
            .map(|e| e.sim.torn_edge_count())
            .sum();
        json!({
            "activeCloth": active_cloth,
            "activeGrooms": active_grooms,
            "vertices": cloth_verts + groom_verts,
            "fineVertices": fine_verts,
            "stiffFine": self.stiff_fine,
            "limbs": self.cloth.iter().map(|e| e.limbs.len()).sum::<usize>(),
            "stiff": self.stiff.iter().map(|((model, what, why), pieces)| json!({"model": &**model, "what": what, "why": why, "pieces": pieces})).collect::<Vec<_>>(),
            "limit": self.bank_limit,
            "tears": tears,
            "bytes": self.total_bytes(),
            "gpuDispatches": self.gpu_dispatches.load(Ordering::Relaxed),
        })
    }

    pub fn cloth_count(&self) -> usize {
        self.cloth.len()
    }

    pub fn groom_count(&self) -> usize {
        self.grooms.len()
    }

    pub fn entry_now_bank_range(&self, key: SimPieceKey) -> Option<(u32, u32)> {
        match *self.lookup.get(&key)? {
            EntryRef::Cloth(i) => Some(self.cloth[i].coarse.now_range()),
            EntryRef::Fine(i) => self.cloth[i].fine.as_ref().map(|f| f.now_range()),
            EntryRef::Groom(i) => {
                let e = &self.grooms[i];
                Some((e.now_offset_bytes, e.bank_bytes))
            }
        }
    }
}

impl PresentationSimHandle for PresentationSim {
    fn is_empty(&self) -> bool {
        PresentationSim::is_empty(self)
    }

    fn header_rows(&self) -> usize {
        PresentationSim::header_rows(self)
    }

    fn reserve_banks(&mut self, rows_capacity: &mut usize, room: usize) -> Result<(), String> {
        PresentationSim::reserve_banks_with_limit(self, rows_capacity, room)
    }

    fn repack_banks(
        &mut self,
        descriptor_rows: usize,
        rows_capacity: &mut usize,
    ) -> Result<(), String> {
        PresentationSim::repack_banks(self, descriptor_rows, rows_capacity)
    }

    fn share_programs(&mut self, programs: &dyn SimPrograms) {
        PresentationSim::share_programs(self, programs);
    }

    fn programs(&self) -> Option<Arc<dyn SimPrograms>> {
        Some(Arc::new(Programs(self.runner.clone()?)))
    }

    fn attach_gpu(&mut self, device: &Device, deltas: &Buffer) {
        PresentationSim::attach_gpu(self, device, deltas);
    }

    fn rebind_deltas(&mut self, device: &Device, deltas: &Buffer) {
        PresentationSim::rebind_deltas(self, device, deltas);
    }

    fn on_detail_installed(
        &mut self,
        model_slot: usize,
        catalog: &art::visual::Catalog,
        detail_stream: &art::visual::Stream,
        detail_base: u32,
        device: &Device,
        deltas: &Buffer,
    ) -> usize {
        PresentationSim::on_detail_installed(
            self,
            model_slot,
            catalog,
            detail_stream,
            detail_base,
            device,
            deltas,
        )
    }

    fn is_fitting(&self, model: usize) -> bool {
        PresentationSim::is_fitting(self, model)
    }

    fn fit_fine(&mut self, device: &Device, deltas: &Buffer, offline: bool) -> usize {
        PresentationSim::fit_fine(self, device, deltas, offline)
    }

    fn has_piece(&self, key: SimPieceKey) -> bool {
        PresentationSim::has_piece(self, key)
    }

    fn piece_dominant_bone(&self, key: SimPieceKey) -> Option<(usize, usize)> {
        PresentationSim::piece_dominant_bone(self, key)
    }

    fn piece_travel(&self, key: SimPieceKey) -> f32 {
        PresentationSim::piece_travel(self, key)
    }

    fn piece_box(&self, key: SimPieceKey, sim_root: Mat4) -> Option<SheetBox> {
        PresentationSim::piece_box(self, key, sim_root)
    }

    fn begin_frame(&mut self) {
        PresentationSim::begin_frame(self);
    }

    fn set_film(&mut self, film: Option<FilmMotion>) {
        PresentationSim::set_film(self, film);
    }

    fn set_origin(&mut self, origin: Vec3) {
        PresentationSim::set_origin(self, origin);
    }

    fn advancing(&self) -> bool {
        PresentationSim::advancing(self)
    }

    fn moves_root(&self, root_index: usize) -> bool {
        PresentationSim::moves_root(self, root_index)
    }

    fn needs_pose(&self, root_index: usize) -> bool {
        PresentationSim::needs_pose(self, root_index)
    }

    fn hold(&self) -> Held {
        PresentationSim::hold(self)
    }

    fn epoch(&self) -> u32 {
        PresentationSim::epoch(self)
    }

    fn active_draws(&self) -> usize {
        PresentationSim::active_draws(self)
    }

    fn appear(&mut self, key: SimPieceKey, pixels: f32) {
        PresentationSim::appear(self, key, pixels);
    }
    fn submit_piece(
        &mut self,
        key: SimPieceKey,
        sim_root: Mat4,
        reset: bool,
        cut: bool,
        allow_strands: bool,
    ) -> Option<PieceStreamDesc> {
        PresentationSim::submit_piece(self, key, sim_root, reset, cut, allow_strands)
    }

    fn prepare_and_upload(
        &mut self,
        queue: &Queue,
        deltas: &Buffer,
        weather_wind: f32,
        dt: f32,
        offline: bool,
        around: &Surroundings<'_>,
    ) {
        PresentationSim::prepare_and_upload(self, queue, deltas, weather_wind, dt, offline, around);
    }

    fn has_pending_gpu(&self) -> bool {
        PresentationSim::has_pending_gpu(self)
    }

    fn encode(&self, encoder: &mut CommandEncoder) {
        PresentationSim::encode(self, encoder);
    }

    fn gpu_bytes(&self) -> usize {
        PresentationSim::gpu_bytes(self)
    }

    fn total_bytes(&self) -> usize {
        PresentationSim::total_bytes(self)
    }

    fn report(&self) -> Value {
        PresentationSim::report(self)
    }

    fn cloth_count(&self) -> usize {
        PresentationSim::cloth_count(self)
    }

    fn groom_count(&self) -> usize {
        PresentationSim::groom_count(self)
    }

    fn entry_now_bank_range(&self, key: SimPieceKey) -> Option<(u32, u32)> {
        PresentationSim::entry_now_bank_range(self, key)
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Compiled-in XPBD cloth & hair-strand groom simulation host registered with `render::gpu_sim`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClothPresentationSimHost;

impl PresentationSimHost for ClothPresentationSimHost {
    fn has_eligible_models(
        &self,
        catalog: &art::visual::Catalog,
        project: &world::Project,
    ) -> bool {
        PresentationSim::has_eligible_models(catalog, project)
    }

    fn discover(
        &self,
        project: &world::Project,
        catalog: &art::visual::Catalog,
        manifest_pages: &[art::scene::Page],
        parts: &[PartDiscovery],
        stream: &art::visual::Stream,
    ) -> Box<dyn PresentationSimHandle> {
        Box::new(PresentationSim::discover(
            project,
            catalog,
            manifest_pages,
            parts,
            stream,
        ))
    }

    fn compile(&self, device: &Device) -> Arc<dyn SimPrograms> {
        Arc::new(Programs(Arc::new(GpuXpbdRunner::new(device))))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod cloth_wrap_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod limits_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod surroundings_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests {
    use super::*;
    use art::cloth::Pattern;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;

    #[test]
    fn small_cloth_takes_fewer_iterations() {
        let params = ClothParams { iterations: 12, ..Default::default() };
        // All of them from 80 pixels on, and in films, which ask for every detail.
        let counts = [f32::MAX, 300., 80., 40., 20., 3., 0.].map(|px| cloth_iterations(&params, px));
        assert_eq!(counts, [12, 12, 12, 6, 3, 1, 1]);
    }

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    pub(crate) fn wait<F: std::future::Future>(d: Option<&Device>, f: F) -> F::Output {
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

    /// Leaves a test out for want of a graphics card. The test runner hides what a passing test prints, so
    /// this writes past it. `PSYCHOENGINE_TESTS_NEED_GPU=1` makes the missing card a failure.
    fn without_gpu(why: impl std::fmt::Display) {
        let need = std::env::var("PSYCHOENGINE_TESTS_NEED_GPU").is_ok_and(|v| v == "1");
        assert!(!need, "no graphics card for this test, and PSYCHOENGINE_TESTS_NEED_GPU=1 asks for one: {why}");
        let thread = std::thread::current();
        let test = thread.name().unwrap_or("test");
        let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{test}: skipped without a graphics card: {why}\n").as_bytes());
    }

    /// The graphics card, for each test that needs one. A machine without a fit one skips the test and
    /// says so. A card that is fit and does not open is a fault.
    ///
    /// Windows takes Vulkan. `WGPU_BACKEND=dx12` tests Direct3D 12, with the compiler of the player
    /// where `scripts/with-env` finds it in `target/native`. The compiler in Windows refuses
    /// `xpbd_small_cloths`.
    pub(crate) fn gpu() -> Option<(Device, Queue)> {
        gpu_within(w::Limits::default())
    }

    /// The same with other limits, none above the defaults.
    pub(super) fn gpu_within(required_limits: w::Limits) -> Option<(Device, Queue)> {
        card_turn::take();
        let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
        let options = w::RequestAdapterOptions { power_preference: w::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = match wait(None, instance.request_adapter(&options)) {
            Ok(adapter) => adapter,
            Err(e) => {
                without_gpu(e);
                return None;
            }
        };
        let info = adapter.get_info();
        if !w::Limits::default().check_limits(&adapter.limits()) {
            without_gpu(format!("{} on {} has too low limits", info.name, info.backend));
            return None;
        }
        let desc = w::DeviceDescriptor { label: Some("cloth test device"), required_limits, ..Default::default() };
        let opened = wait(None, render::broken_off::request_device(&adapter, &desc));
        Some(opened.unwrap_or_else(|e| panic!("{} did not open on {}: {e}", info.name, info.backend)))
    }

    pub(super) fn read_buf<T: Pod>(d: &Device, q: &Queue, src: &Buffer, count: usize) -> Vec<T> {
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

        // A flat sheet that hangs in still air stays flat and comes to rest, also with the
        // coarsest steps.
        for steps in [1, 4] {
            let params = ClothParams { substeps: steps, iterations: steps, ..Default::default() };
            let mut sheet = XpbdClothSim::new(flat_panel(8, 8, 0.5, 0.6, &params), params);
            let mut before = sheet.positions.clone();
            for _ in 0..180 {
                before.clone_from(&sheet.positions);
                sheet.step(1.0 / 60.0);
            }
            let depth = sheet.positions.iter().map(|p| p.z.abs()).fold(0.0, f32::max);
            let moved = sheet.positions.iter().zip(&before).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
            assert!(depth < 1e-4 && moved < 1e-3, "{steps} steps: {depth} m out of plane, {moved} m in a frame");
        }

        // What stands in for a cloth in bounce light goes where the cloth goes, and
        // then keeps still while the gusts only sway it.
        for wind in [0.0, 2.0, 4.0, 8.0] {
            let params = ClothParams { wind: vec3(0.0, 0.0, wind), ..Default::default() };
            let mut sim = XpbdClothSim::new(flat_panel(12, 12, 2.0, 2.0, &params), params);
            let mut stand_in = stand_in::StandIn::new(&sim.rest_positions, &sim.triangles, &sim.inv_masses);
            let root = Mat4::IDENTITY;
            stand_in.reset(root);
            let mut settled = None;
            for frame in 0..420 {
                stand_in.step(root, &sim.params, &[], &sim.around, sim.time, 1.0 / 60.0);
                sim.step(1.0 / 60.0);
                let now = stand_in.shown(root);
                let off = now.moved(&stand_in.of(root, &sim.positions));
                assert!(frame < 90 || off < if frame < 180 { 1.0 } else { 0.5 }, "wind {wind}, frame {frame}: {off} m off");
                if frame >= 180 {
                    let changes = settled.get_or_insert((now, 0));
                    if changes.0 != now {
                        *changes = (now, changes.1 + 1);
                    }
                }
            }
            assert!(settled.unwrap().1 <= 3, "wind {wind} moves it {} times in 4 s", settled.unwrap().1);
        }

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

    /// The guides of each vertex by trying them all.
    fn all_guides(sim: &HairStrandGroomSim, local_vertices: &[Vec3], k_nearest: usize) -> Vec<HairRenderBinding> {
        let k = k_nearest.clamp(1, 4);
        if sim.strands.is_empty() {
            return vec![HairRenderBinding::default(); local_vertices.len()];
        }
        local_vertices
            .iter()
            .map(|&p| {
                let mut best: Vec<(f32, u32, f32)> = Vec::with_capacity(sim.strands.len());
                for (si, s) in sim.strands.iter().enumerate() {
                    let seg_count = s.count - 1;
                    let mut min_d2 = f32::MAX;
                    let mut best_t = 0.0f32;
                    for seg in 0..seg_count {
                        let a = sim.rest_local[s.first + seg];
                        let b = sim.rest_local[s.first + seg + 1];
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

    #[test]
    fn vertices_find_the_same_guides_as_a_search_of_them_all() {
        let mut seed = 7u32;
        let mut random = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        for (guides, offset) in [(64, Vec3::ZERO), (64, vec3(40.0, -7.0, 900.0)), (3, Vec3::ZERO), (1, Vec3::ZERO)] {
            let mut strands: Vec<GuideStrandInput> = (0..guides)
                .map(|_| {
                    let root = offset + vec3(random() - 0.5, random() * 0.2, random() - 0.5) * 0.3;
                    let lean = vec3(random() - 0.5, -1.5, random() - 0.5) * 0.05;
                    GuideStrandInput {
                        rest_local_points: (0..=6).map(|k| root + lean * k as f32).collect(),
                        stiffness: 0.16,
                    }
                })
                .collect();
            // Two guides in one place are equally near.
            if guides > 3 {
                strands[9] = strands[4].clone();
            }
            let sim = HairStrandGroomSim::new(&strands, Vec::new(), Mat4::IDENTITY, HairSimParams::default());
            let vertices: Vec<Vec3> = (0..8400)
                .map(|v| {
                    let strand = &strands[(v / 14 * 5) % strands.len()].rest_local_points;
                    let beside = vec3(random(), random(), random()) * if v % 97 == 0 { 2.0 } else { 0.02 };
                    strand[v / 2 % 7] + if v % 11 == 0 { Vec3::ZERO } else { beside }
                })
                .collect();
            for k in [1, 4] {
                let found = sim.bind_render_vertices(&vertices, k);
                let all = all_guides(&sim, &vertices, k);
                assert!(found == all, "{guides} guides at {offset}, {k} each");
            }
        }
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
        let Some((d, q)) = gpu() else { return };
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
        // Both solvers follow the same path.
        for (n, p) in gpu_nodes.iter().zip(&cpu_cloth.positions) {
            let gap = Vec3::from_slice(&n.pos_inv_mass[..3]).distance(*p);
            assert!(gap < 1e-4, "CPU and GPU cloth are {gap} m apart");
        }

        // A sheet pulled along by a straight edge at 3 m/s trails at the angle where its weight
        // balances drag and damping, on both solvers and at any frame rate.
        let params = ClothParams::default();
        let grid = |x: u32, y: u32| x + y * 4;
        let points = (0..36).map(|i| vec3((i % 4) as f32 * 0.12, (i / 4) as f32 * -0.12, 0.)).collect();
        let faces = (0..24).flat_map(|i| {
            let (x, y) = (i % 3, i / 3);
            let [a, b, c, d] = [grid(x, y), grid(x + 1, y), grid(x, y + 1), grid(x + 1, y + 1)];
            [[a, b, d], [a, d, c]]
        });
        let pins: Vec<bool> = (0..36).map(|i| i < 4).collect();
        let topo = ClothTopology::from_mesh(points, faces.collect(), &pins, &params);
        let balance = |angle: f32| {
            let air = 3. * angle.cos();
            let drag = params.drag_coeff * air * (1. + air) / 0.25;
            drag + params.damping * air - 9.81 * angle.sin()
        };
        let expected = (0..900).map(|i| i as f32 * 0.1).find(|a| balance(a.to_radians()) < 0.).unwrap();
        let deltas = gpu::empty(&d, "deltas", Usage::STORAGE, 256);
        for fps in [30., 60., 144.] {
            let mut cpu = XpbdClothSim::new(topo.clone(), params);
            let mut live = runner.attach_cloth(&d, &cpu, &deltas);
            for frame in 1..=(2. * fps) as usize {
                let root = Mat4::from_translation(vec3(0., 0., frame as f32 / fps * 3.));
                let prep = runner.prepare_live_cloth(&q, &mut live, root, &cpu, Vec3::ZERO, 1. / fps, false, f32::MAX);
                let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                runner.encode_live(&mut simulation_pass(&mut enc), &live, prep);
                q.submit([enc.finish()]);
                cpu.set_root_transform(root);
                cpu.step(1. / fps);
            }
            let nodes: Vec<SimNodeGpu> = read_buf(&d, &q, &live.bufs.nodes, 36);
            for (solver, hang) in [
                ("CPU", cpu.positions[32] - cpu.positions[0]),
                ("GPU", Vec3::from_slice(&nodes[32].pos_inv_mass) - Vec3::from_slice(&nodes[0].pos_inv_mass)),
            ] {
                let angle = (-hang.z).atan2(-hang.y).to_degrees();
                assert!((angle - expected).abs() < 1., "{solver} at {fps} fps: {angle}, not {expected}");
            }
        }

        // 2. GPU XPBD Hair-Strand Guide Chains: root lock, segment rest lengths, skull non-penetration.
        let mut guides = Vec::new();
        for s in 0..6 {
            let a = (s as f32 / 6.0) * TAU;
            let root = vec3(a.cos() * 0.1, 0.14, a.sin() * 0.1);
            let dir = vec3(a.cos() * 0.1, -1.0, a.sin() * 0.1).normalize();
            guides.push(GuideStrandInput {
                rest_local_points: (0..=5).map(|k| root + dir * (0.05 * k as f32)).collect(),
                stiffness: 0.12,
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

        // A strand on a swinging head in wind hangs the same at any frame rate, on both solvers.
        let strand = [GuideStrandInput {
            rest_local_points: (0..=8).map(|k| vec3(0., -0.05 * k as f32, 0.)).collect(),
            stiffness: 0.12,
        }];
        let params = HairSimParams { wind: vec3(0., 0., 4.), ..Default::default() };
        let swing = |fps: usize, live: bool| -> Vec<f32> {
            let head = |frame: usize| {
                let turn = frame as f32 / fps as f32 * TAU * 1.5;
                Mat4::from_translation(vec3(0., 0., 0.12 * turn.sin()))
            };
            let mut sim = HairStrandGroomSim::new(&strand, vec![], head(0), params);
            let deltas = gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST, 256);
            let mut att = runner.attach_hair(&d, &sim, &[], &deltas);
            let (dt, mut angles) = (1. / fps as f32, vec![]);
            for frame in 1..=2 * fps {
                if live {
                    let (now, before, time) = (head(frame), head(frame - 1), (frame - 1) as f32 * dt);
                    let prep = runner.prepare_live_hair(&q, &mut att, now, before, Vec3::ZERO, &[], &params, dt, time, false, 0);
                    let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                    runner.encode_live(&mut simulation_pass(&mut enc), &att, prep);
                    q.submit([enc.finish()]);
                    let nodes: Vec<SimNodeGpu> = read_buf(&d, &q, &att.bufs.nodes, att.bufs.node_count as usize);
                    for (p, n) in sim.positions.iter_mut().zip(&nodes) {
                        *p = Vec3::from_slice(&n.pos_inv_mass[..3]);
                    }
                } else {
                    sim.step(head(frame), dt);
                }
                if frame > fps && frame % (fps / 30) == 0 {
                    let way = sim.positions[8] - sim.positions[0];
                    angles.push(way.z.atan2(-way.y).to_degrees());
                }
            }
            angles
        };
        let expected = swing(60, false);
        for (fps, live) in [(30, false), (120, false), (30, true), (60, true), (120, true)] {
            let off = swing(fps, live).iter().zip(&expected).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
            assert!(off < 2.5, "hair at {fps} frames per second (live: {live}) hangs {off} degrees off");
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

    fn build_cloth_panel_mesh(
        stream: &mut art::visual::Stream,
        cols: usize,
        rows: usize,
        width: f32,
        length: f32,
    ) -> art::visual::Piece {
        let first_idx = stream.indices.len();
        let v_base = stream.vertices.len() as u32;
        let pat = Pattern {
            width,
            hem: width * 1.15,
            length,
            wrap: 0.01,
            trail: 0.02,
            pleats: 1.5,
            depth: 0.01,
        };
        let w = cols + 1;
        for y in 0..=rows {
            for x in 0..=cols {
                let u = x as f32 / cols as f32;
                let v = y as f32 / rows as f32;
                let p = pat.point(u, v);
                stream
                    .vertices
                    .push(art::visual::ModelVertex::new(p, Vec3::NEG_Z, vec2(u, v)));
                if x > 0 && y > 0 {
                    let i = v_base + (y * w + x) as u32;
                    let s = w as u32;
                    stream.indices.extend([i - s - 1, i - s, i, i - s - 1, i, i - 1]);
                }
            }
        }
        art::visual::Piece::measure(stream, first_idx).unwrap()
    }

    fn build_strand_ribbon_mesh(
        stream: &mut art::visual::Stream,
        strand_count: usize,
        segs: usize,
    ) -> (u32, u32) {
        let first_idx = stream.indices.len() as u32;
        let half_w = 0.008f32;
        for s in 0..strand_count {
            let angle = (s as f32 / strand_count as f32) * TAU;
            let root = vec3(angle.cos() * 0.11, 0.14, angle.sin() * 0.11);
            let dir = vec3(angle.cos() * 0.12, -1.0, angle.sin() * 0.12).normalize();
            let side = vec3(-angle.sin(), 0.0, angle.cos());
            let base = stream.vertices.len() as u32;
            for k in 0..=segs {
                let t = k as f32 / segs as f32;
                let center = root + dir * (0.28 * t);
                for sign in [-1.0f32, 1.0] {
                    let mut v = art::visual::ModelVertex::new(
                        center + side * (sign * half_w),
                        vec3(angle.cos(), 0.2, angle.sin()).normalize(),
                        vec2(sign * half_w, t),
                    );
                    v.color[3] = ((s % 255) + 1) as u8;
                    stream.vertices.push(v);
                }
            }
            for k in 0..segs as u32 {
                let a = base + 2 * k;
                stream.indices.extend([a, a + 2, a + 1, a + 1, a + 2, a + 3]);
            }
        }
        let count = stream.indices.len() as u32 - first_idx;
        (first_idx, count)
    }

    fn perspective_reverse_z(fov: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        let f = (0.5 * fov).tan().recip();
        let inv = (far - near).recip();
        Mat4::from_cols(
            vec4(f / aspect, 0., 0., 0.),
            vec4(0., f, 0., 0.),
            vec4(0., 0., near * inv, -1.),
            vec4(0., 0., near * far * inv, 0.),
        )
    }

    pub(super) fn test_sight(origin: Vec3) -> ::render::rig::View {
        let eye = origin + vec3(0.0, -0.2, 1.8);
        let view = Mat4::look_at_rh(eye, origin + vec3(0.0, -0.2, 0.0), Vec3::Y);
        let proj = perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.05, 50.0);
        ::render::rig::View {
            eye,
            clip: proj * view,
            px: 900.0,
            compact: false,
        }
    }

    #[test]
    fn register_render_registers_presentation_sim_host() {
        crate::register_render();
        assert!(
            ::render::gpu_sim::host_registered(),
            "pe_cloth::register_render() must register ClothPresentationSimHost with render::gpu_sim"
        );
    }

    #[test]
    fn wgsl_sim_xpbd_and_cloth_wrap_validate_standalone() {
        use naga::valid::{Capabilities, ValidationFlags, Validator};

        for (name, src, expected_entries) in [
            (
                "sim_xpbd.wgsl",
                XPBD_WGSL,
                &[
                    "xpbd_predict",
                    "xpbd_cloth_air",
                    "xpbd_predict_cloth",
                    "xpbd_solve_distance",
                    "xpbd_solve_bend",
                    "xpbd_small_cloths",
                    "xpbd_solve_hair_chains",
                    "xpbd_collide_and_finalize",
                    "xpbd_sync_pose",
                    "xpbd_emit_hair_deltas",
                ][..],
            ),
            (
                "cloth_wrap.wgsl",
                cloth_wrap::WGSL,
                &["wrap_normals", "wrap_vertices"][..],
            ),
        ] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name}\n{}", e.emit_to_string(src)));
            Validator::new(ValidationFlags::all(), Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}\n{}\n{e:?}", e.emit_to_string(src)));
            let names: Vec<&str> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
            assert_eq!(names, expected_entries, "unexpected entry points for {name}");
        }
    }

    #[test]
    fn wgsl_sim_xpbd_and_cloth_wrap_fit_portable_binding_budget() {
        use naga::valid::{Capabilities, ValidationFlags, Validator};

        #[derive(Default, Debug)]
        struct Counts {
            sampled: usize,
            samplers: usize,
            storage: usize,
            storage_textures: usize,
            uniforms: usize,
            largest_uniform: u32,
        }

        for (name, src) in [("sim_xpbd", XPBD_WGSL), ("cloth_wrap", cloth_wrap::WGSL)] {
            let module = naga::front::wgsl::parse_str(src)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
            let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
                .validate(&module)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
            let mut layouter = naga::proc::Layouter::default();
            layouter.update(module.to_ctx()).unwrap();
            assert!(!module.entry_points.is_empty(), "{name} has no entry points");
            for (index, entry) in module.entry_points.iter().enumerate() {
                let reads = info.get_entry_point(index);
                let mut c = Counts::default();
                for (h, g) in module.global_variables.iter() {
                    if g.binding.is_none() || reads[h].is_empty() {
                        continue;
                    }
                    match (&module.types[g.ty].inner, g.space) {
                        (
                            naga::TypeInner::Image {
                                class: naga::ImageClass::Storage { .. },
                                ..
                            },
                            _,
                        ) => c.storage_textures += 1,
                        (naga::TypeInner::Image { .. }, _) => c.sampled += 1,
                        (naga::TypeInner::Sampler { .. }, _) => c.samplers += 1,
                        (_, naga::AddressSpace::Uniform) => {
                            c.uniforms += 1;
                            c.largest_uniform = c.largest_uniform.max(layouter[g.ty].size);
                        }
                        (_, naga::AddressSpace::Storage { .. }) => c.storage += 1,
                        _ => {}
                    }
                }
                let label = format!("{name}/{}:{:?}", entry.name, entry.stage);
                assert!(c.sampled <= 16, "{label}: {c:?}");
                assert!(c.samplers <= 16, "{label}: {c:?}");
                assert!(c.storage <= 8, "{label}: {c:?}");
                assert!(c.storage_textures <= 4, "{label}: {c:?}");
                assert!(c.uniforms <= 12, "{label}: {c:?}");
                assert!(c.largest_uniform <= 65536, "{label}: {c:?}");
                assert!(c.largest_uniform < 65536 * 3 / 4, "{label}: {c:?}");
            }
        }
    }

    #[test]
    fn live_visuals_cloth_and_groom_auto_discover_step_with_slab_reset_and_telemetry() {
        crate::register_render();
        let Some((d, q)) = gpu() else { return };

        // 1. Build a hero model with:
        //    - Piece 0: Family::Fabric cape WITH a Wave 3A Substrate Coat+Sheen slab
        //    - Piece 1: Tress::Strands hair groom whose fine ribbons arrive on detail page 32.
        let mut base_stream = art::visual::Stream::default();
        let mut cape = build_cloth_panel_mesh(&mut base_stream, 5, 4, 0.55, 0.70);
        let cape_slab = world::shading::Shading {
            family: world::shading::Family::Fabric,
            weight: 0.7,
            roughness: 0.55,
            coat: Some(world::shading::CoatSlab {
                weight: 0.85,
                roughness: 0.1,
                ior: 1.6,
                tint: None,
                normal_scale: Some(0.15),
            }),
            sheen: Some(world::shading::SheenSlab {
                weight: 0.6,
                roughness: 0.4,
                color: [0.95, 0.85, 0.65],
            }),
            ..Default::default()
        };
        cape.material.shading = Some(cape_slab);
        cape.material_name = Some("royal_cape".into());

        // Coarse stub for Tress::Strands (matches cooked hair pipeline).
        let stub_v = base_stream.vertices.len() as u32;
        base_stream
            .vertices
            .push(art::visual::ModelVertex::new(vec3(0.0, 0.14, 0.0), Vec3::Y, Vec2::ZERO));
        let stub_first = base_stream.indices.len() as u32;
        base_stream.indices.extend([stub_v, stub_v, stub_v]);
        let mut hair_piece = art::visual::Piece {
            first: stub_first,
            count: 3,
            min: [-0.2, -0.2, -0.2],
            max: [0.2, 0.2, 0.2],
            tress: Some(art::visual::Tress::Strands),
            ..Default::default()
        };
        hair_piece.material.shading = Some(world::shading::Shading {
            family: world::shading::Family::Hair,
            ..Default::default()
        });

        // Build detail stream for page 32 (cape + real multi-strand hair ribbons).
        let mut detail_stream = art::visual::Stream::default();
        let det_cape = build_cloth_panel_mesh(&mut detail_stream, 5, 4, 0.55, 0.70);
        let (det_hair_first, det_hair_count) = build_strand_ribbon_mesh(&mut detail_stream, 6, 5);
        let det_verts = detail_stream.vertices.len() as u32;
        let det_indices = detail_stream.indices.len() as u32;

        let mut manifest = art::scene::Manifest::default();
        manifest.pages.push(art::scene::Page {
            id: 0,
            visual_vertices: base_stream.vertices.len() as u32,
            visual_indices: base_stream.indices.len() as u32,
            ..Default::default()
        });
        manifest.pages.push(art::scene::Page {
            id: 32,
            visual_vertices: det_verts,
            visual_indices: det_indices,
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "hero".into(),
            strand_pixels: 8.0,
            detail: Some(art::visual::Detail {
                page: 32,
                threshold: 4.0,
                ranges: vec![[det_cape.first, det_cape.count], [det_hair_first, det_hair_count]],
            }),
            pieces: vec![cape, hair_piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(0);

        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.game.terrain = Some(world::Terrain::default());
        project.kits.clear();
        project.game.requirements.clear();
        project.assets.insert(
            "hero".into(),
            world::Asset {
                digest: "test".into(),
                format: "glb".into(),
                source: "hero.glb".into(),
                license: "CC0-1.0".into(),
                author: String::new(),
                distribute: true,
                bytes: 0,
                settings: json!({"liveCloth": {
                    "wind": [0, 0, -8.5], "drag": 0.65, "substeps": 4, "iterations": 4,
                    "colliders": [{"a": [0, -0.25, 0.14], "b": [0, -0.55, 0.14], "radius": 0.14}]
                }}),
            },
        );
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0, 0, 2]}, "Camera": {"target": [0, 0, 0], "fov": 60}}},
                {
                    "id": "hero",
                    "name": "Hero",
                    "components": {
                        "Transform": {"translation": [0, 0, 0]},
                        "Driver": {},
                        "Visual": {"kind": "model", "asset": "hero"}
                    }
                }
            ]
        }))
        .unwrap();
        let script = "return {step(){return {}}}";
        project.scripts.insert(project.game.rules.clone(), script.into());
        let mut run = world::Run::new(&project, &world::cook_rules(script).unwrap(), 7, 0).unwrap();

        assert!(
            PresentationSim::has_eligible_models(&manifest.visuals, &project),
            "hero with cloth-tagged cape and Tress::Strands must report eligible for presentation sim"
        );
        assert!(
            ::render::gpu_sim::PresentationSim::has_eligible_models(&manifest.visuals, &project),
            "registered ClothPresentationSimHost must report eligible for presentation sim"
        );

        let mut visuals = ::render::visual::Visuals::new(
            &d,
            &q,
            &project,
            &manifest,
            base_stream,
            0,
            &::render::tier::Tier::Standard.resolve(&project, 8192),
            None,
        )
        .unwrap()
        .expect("visuals created");
        assert!(visuals.uses_presentation_sim());

        // Install fine detail page 32 so Tress::Strands ribbon geometry activates in-place.
        let deltas_size_before_install = visuals.deltas.size();
        assert!(
            visuals
                .install(&q, 32, &manifest.visuals, detail_stream)
                .unwrap()
        );
        assert_eq!(
            visuals.deltas.size(),
            deltas_size_before_install,
            "pre-reserved detail groom bank must install without reallocating Visuals::deltas"
        );

        // The simulated coarse cape moves the fine one that has just arrived.
        let detail_base = manifest.pages[0].visual_vertices;
        let fine_cape_key = SimPieceKey {
            root_index: 0,
            part_index: 0,
            piece_index: 0,
            high_lod: true,
        };
        assert_eq!(visuals.presentation_sim_report()["stiffFine"], 0);
        let sim_bytes = |v: &::render::visual::Visuals| v.presentation_sim_report()["bytes"].as_u64().unwrap() as usize;
        let before = (visuals.bytes, sim_bytes(&visuals));

        let hair_key = SimPieceKey {
            root_index: 0,
            part_index: 0,
            piece_index: 1,
            high_lod: true,
        };

        // Drive live frames with wind + smooth actor translation.
        let state = &mut run.state;
        let view = test_sight(Vec3::ZERO);
        let sight = ::render::rig::Sight::new(std::slice::from_ref(&view));

        // Frame 0: reset = true -> snaps cleanly to rest pose; descriptor chains to Wave 3A SLAB_FLAG.
        visuals.allow_strands(true);
        visuals.set_wind(2.0, 0.0);
        visuals.set_presentation_sim(0.0, false, true);
        visuals.update_scene(&q, &manifest.visuals, state, sight, 1.0, true, false, 64);
        assert!(visuals.presentation_sim_bank_range(fine_cape_key).is_some());
        // The memory report counts the buffers of the fine cape.
        assert!(sim_bytes(&visuals) > before.1);
        assert_eq!(visuals.bytes - before.0, sim_bytes(&visuals) - before.1);
        assert!(visuals.has_gpu_presentation_sim());
        {
            let mut enc = d.create_command_encoder(&Default::default());
            visuals.encode_presentation_sim(&mut enc);
            q.submit([enc.finish()]);
        }

        // Verify Wave 3A SLAB_FLAG descriptor coexistence in Visuals::deltas!
        let desc_rows: Vec<[u32; 4]> = read_buf(&d, &q, &visuals.deltas, 16);
        let expected_slab = cape_slab.pack_slab();
        // Find the cloth stream descriptor whose inner morph (word 3) chains to SLAB_FLAG!
        let mut found_slab_chain = false;
        for row_idx in 0..desc_rows.len().saturating_sub(1) {
            let r = desc_rows[row_idx];
            if r[3] != 0 && r[0] == detail_base {
                let inner_head = ((r[3] >> 8) as usize).saturating_sub(1);
                if let Some(inner) = desc_rows.get(inner_head) {
                    if (inner[2] & 0x8000_0000) != 0 {
                        let slab_idx = ((inner[2] & 0x7fff_ffff) as usize).saturating_sub(1);
                        if desc_rows.get(slab_idx) == Some(&expected_slab) {
                            // On reset, now_word == old_word!
                            assert_eq!(r[1], r[2], "reset frame must bind old_word == now_word");
                            found_slab_chain = true;
                        }
                    }
                }
            }
        }
        assert!(
            found_slab_chain,
            "cloth stream descriptor must chain cleanly to Wave 3A SLAB_FLAG row without collision: {desc_rows:?}"
        );

        // Frames 1..=20: step live with wind + smooth actor motion.
        let mut prev_cape_now = Vec::new();
        for frame in 1..=20 {
            state.tick = frame;
            let t = frame as f32 / 60.0;
            if let Some(play) = state.play.as_mut() {
                if let Some(pose) = play.poses.get_mut("hero") {
                    let prev_pose = pose.clone();
                    pose.translation = [0.35 * (t * 3.0).sin(), 0.0, 0.0];
                    play.previous.insert("hero".into(), prev_pose);
                }
            }
            visuals.set_wind(2.5, t);
            visuals.set_presentation_sim(1.0 / 60.0, false, false);
            visuals.update_scene(&q, &manifest.visuals, state, sight, 1.0, false, false, 64);
            let mut enc = d.create_command_encoder(&Default::default());
            visuals.encode_presentation_sim(&mut enc);
            q.submit([enc.finish()]);
            if frame == 19 {
                let (off, bytes) = visuals.presentation_sim_bank_range(fine_cape_key).unwrap();
                let all_words: Vec<f32> = read_buf(
                    &d,
                    &q,
                    &visuals.deltas,
                    (visuals.deltas.size() / 4) as usize,
                );
                let start = (off / 4) as usize;
                let count = (bytes / 4) as usize;
                prev_cape_now = all_words[start..start + count].to_vec();
            }
        }

        // Read back full deltas buffer after frame 20 and verify live cloth + hair motion & history.
        let deltas_f32: Vec<f32> = read_buf(
            &d,
            &q,
            &visuals.deltas,
            (visuals.deltas.size() / 4) as usize,
        );
        let deltas_u32: Vec<u32> = bytemuck::cast_slice(&deltas_f32).to_vec();

        // 1. Cloth bank has non-zero finite hem displacement, pinned top row stays locked,
        //    unit world normals written, and current bank differs from previous frame's bank!
        let (cape_off, cape_bytes) = visuals.presentation_sim_bank_range(fine_cape_key).unwrap();
        let cape_slice = &deltas_f32[(cape_off / 4) as usize..((cape_off + cape_bytes) / 4) as usize];
        let cape_verts = cape_slice.len() / 8;
        assert_eq!(cape_verts, 30);
        let mut pin_max_disp = 0.0f32;
        let mut hem_max_disp = 0.0f32;
        let mut valid_normals = 0usize;
        for i in 0..cape_verts {
            let base = i * 8;
            let disp = vec3(cape_slice[base], cape_slice[base + 1], cape_slice[base + 2]);
            let w = cape_slice[base + 3];
            assert!(disp.is_finite() && (w - 1.0).abs() < 1e-5, "cloth v{i} invalid: {disp:?} w={w}");
            if i < 6 {
                pin_max_disp = pin_max_disp.max(disp.length());
            } else if i >= cape_verts - 6 {
                hem_max_disp = hem_max_disp.max(disp.length());
            }
            let n = vec3(cape_slice[base + 4], cape_slice[base + 5], cape_slice[base + 6]);
            let nw = cape_slice[base + 7];
            if nw > 0.5 {
                assert!((n.length() - 1.0).abs() < 1e-3, "cloth normal not unit: {n:?}");
                valid_normals += 1;
            }
        }
        assert!(pin_max_disp < 1e-4, "pinned top cloth row drifted: {pin_max_disp}");
        assert!(hem_max_disp > 0.02, "expected wind to displace cloth hem > 2 cm, got {hem_max_disp}");
        assert!(valid_normals >= cape_verts / 2, "expected recomputed cloth normals");
        let motion_diff = cape_slice
            .iter()
            .zip(&prev_cape_now)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            motion_diff > 1e-4,
            "current and previous frame cloth banks must differ for motion vectors: diff={motion_diff}"
        );

        // Verify descriptor now_word != old_word on non-reset frame 20!
        let mut found_distinct_history = false;
        for row in deltas_u32[..64].chunks_exact(4) {
            if row[0] == detail_base && row[1] != row[2] && row[1] == cape_off / 4 {
                found_distinct_history = true;
            }
        }
        assert!(
            found_distinct_history,
            "non-reset frame must point now_word and old_word to distinct ping-pong banks"
        );

        // 2. Hair-strand groom bank has non-zero tip displacement, locked roots, and norm.w == 0!
        let (hair_off, hair_bytes) = visuals.presentation_sim_bank_range(hair_key).unwrap();
        let hair_slice = &deltas_f32[(hair_off / 4) as usize..((hair_off + hair_bytes) / 4) as usize];
        let hair_verts = hair_slice.len() / 8;
        assert_eq!(hair_verts, 6 * 6 * 2);
        let mut hair_max_disp = 0.0f32;
        for i in 0..hair_verts {
            let base = i * 8;
            let disp = vec3(hair_slice[base], hair_slice[base + 1], hair_slice[base + 2]);
            assert!(disp.is_finite(), "hair v{i} non-finite");
            assert_eq!(hair_slice[base + 7], 0.0, "hair must preserve authored ribbon normal");
            hair_max_disp = hair_max_disp.max(disp.length());
        }
        assert!(
            hair_max_disp > 0.005,
            "expected wind to move hair-strand groom tips > 5 mm, got {hair_max_disp}"
        );

        // 3. Telemetry report is accurate.
        let rep = visuals.presentation_sim_report();
        assert_eq!(rep["activeCloth"], 1);
        assert_eq!(rep["activeGrooms"], 1);
        assert_eq!(rep["vertices"], (cape_verts + hair_verts) as u64);
        assert_eq!(rep["tears"], 0);
        assert!(rep["bytes"].as_u64().unwrap() > 0);
        assert!(rep["gpuDispatches"].as_u64().unwrap() > 20);

        // 4. A reset of the picture (a resize, another quality, a camera cut) leaves both moving.
        // They start from rest again if the actor jumps with the cut, or if the game restarts.
        for (what, jump, restart, rests) in [
            ("picture reset", 0.0, false, false),
            ("cut to an actor elsewhere", 2.0, false, true),
            ("next frame", 0.0, false, false),
            ("restarted game", 0.0, true, true),
        ] {
            if let Some(pose) = state.play.as_mut().and_then(|p| p.poses.get_mut("hero")) {
                pose.translation[0] += jump;
            }
            for _ in 0..if what == "next frame" { 20 } else { 1 } {
                visuals.set_presentation_sim(1.0 / 60.0, false, restart);
                visuals.update_scene(&q, &manifest.visuals, state, sight, 1.0, what != "next frame", false, 64);
                let mut enc = d.create_command_encoder(&Default::default());
                visuals.encode_presentation_sim(&mut enc);
                q.submit([enc.finish()]);
            }
            let all: Vec<f32> = read_buf(&d, &q, &visuals.deltas, (visuals.deltas.size() / 4) as usize);
            for (key, least) in [(fine_cape_key, 0.02), (hair_key, 0.005)] {
                let (off, bytes) = visuals.presentation_sim_bank_range(key).unwrap();
                let bank = &all[(off / 4) as usize..((off + bytes) / 4) as usize];
                let most = bank.chunks(8).map(|v| vec3(v[0], v[1], v[2]).length()).fold(0.0f32, f32::max);
                assert!(if rests { most < 1e-4 } else { most > least }, "{what} {key:?}: {most}");
                // One bank for both, so the picture sees no motion across the cut.
                let row = bytemuck::cast_slice::<f32, u32>(&all).chunks_exact(4).take(16).find(|r| r[1] == off / 4);
                assert_eq!(row.unwrap()[1] == row.unwrap()[2], what != "next frame", "{what}");
            }
        }

        // 5. Offline deterministic film mode produces bit-identical displacements across repeated runs.
        let run_offline = |v: &mut ::render::visual::Visuals| -> Vec<f32> {
            v.set_wind(2.0, 0.0);
            v.set_presentation_sim(0.0, true, true);
            v.update_scene(&q, &manifest.visuals, state, sight, 1.0, true, false, 64);
            for k in 1..=5 {
                v.set_wind(2.0, k as f32 / 60.0);
                v.set_presentation_sim(1.0 / 60.0, true, false);
                v.update_scene(&q, &manifest.visuals, state, sight, 1.0, false, false, 64);
            }
            let (off, bytes) = v.presentation_sim_bank_range(fine_cape_key).unwrap();
            let buf: Vec<f32> = read_buf(&d, &q, &v.deltas, (v.deltas.size() / 4) as usize);
            buf[(off / 4) as usize..((off + bytes) / 4) as usize].to_vec()
        };
        let run_a = run_offline(&mut visuals);
        let run_b = run_offline(&mut visuals);
        assert_eq!(run_a, run_b, "offline film stepping must be bit-deterministic");
        assert!(
            run_a.iter().step_by(8).map(|x| x.abs()).fold(0.0f32, f32::max) > 1e-4,
            "offline deterministic run must produce non-zero cloth displacement"
        );

        // 6. A film steps from the state held for the tick before, so other draws in between
        // leave no trace. The way there touches neither the banks nor the form of the picture.
        let film = |v: &mut ::render::visual::Visuals, from: Option<&Arc<Held>>, tick: u32, share: f32, advance: bool| {
            v.set_film_motion(Some(FilmMotion { from: from.cloned(), clock: tick as f32 / 60., advance }), true, true);
            v.set_wind(2.0, 0.0);
            v.set_presentation_sim(share / 60.0, true, false);
            v.update_scene(&q, &manifest.visuals, state, sight, 1.0, true, false, 64);
        };
        let ranges = |v: &::render::visual::Visuals| [fine_cape_key, hair_key].map(|key| v.presentation_sim_bank_range(key).unwrap());
        let read = |v: &::render::visual::Visuals, ranges: [(u32, u32); 2]| {
            let all: Vec<f32> = read_buf(&d, &q, &v.deltas, (v.deltas.size() / 4) as usize);
            ranges.map(|(off, bytes)| all[(off / 4) as usize..((off + bytes) / 4) as usize].to_vec())
        };
        let banks = |v: &::render::visual::Visuals| read(v, ranges(v));
        let mut held: Option<Arc<Held>> = None;
        let mut early = None;
        for tick in 1..=30 {
            let shown = (tick == 9).then(|| (ranges(&visuals), banks(&visuals)));
            film(&mut visuals, held.as_ref(), tick, 1., true);
            if let Some((at, shown)) = shown {
                assert_eq!(shown, read(&visuals, at), "a step on the way must not reach the picture");
                early = held.clone();
            }
            held = Some(Arc::new(visuals.hold_presentation_sim()));
        }
        film(&mut visuals, held.as_ref(), 31, 0.5, false);
        let alone = banks(&visuals);
        film(&mut visuals, None, 1, 1., false);
        film(&mut visuals, early.as_ref(), 9, 0.25, false);
        assert_ne!(alone, banks(&visuals));
        film(&mut visuals, held.as_ref(), 31, 0.5, false);
        assert_eq!(alone, banks(&visuals), "a film draw must not depend on the draws before it");
        assert!(alone.iter().all(|b| b.chunks(8).any(|v| vec3(v[0], v[1], v[2]).length() > 0.005)));

        // The next picture of a clip compares with the last one, however many steps lie between.
        let descriptor = |v: &::render::visual::Visuals, now: u32| {
            let words: Vec<u32> = read_buf(&d, &q, &v.deltas, 64);
            words.chunks_exact(4).find(|r| r[1] == now / 4).unwrap()[2] * 4
        };
        for steps in 1..=3 {
            let (at, before) = (ranges(&visuals), banks(&visuals));
            for tick in 31..31 + steps {
                film(&mut visuals, held.as_ref(), tick, 1., true);
                held = Some(Arc::new(visuals.hold_presentation_sim()));
            }
            visuals.set_film_motion(Some(FilmMotion { from: held.clone(), clock: 0., advance: false }), true, false);
            visuals.set_presentation_sim(1.0 / 60.0, true, false);
            visuals.update_scene(&q, &manifest.visuals, state, sight, 1.0, false, false, 64);
            for ((now, _), (last, _)) in ranges(&visuals).into_iter().zip(at) {
                assert_ne!(now, last, "{steps} steps");
                assert_eq!(descriptor(&visuals, now), last, "{steps} steps");
            }
            assert_eq!(before, read(&visuals, at), "{steps} steps must leave the last picture alone");
        }

        // 7. The origin of a streamed world moves, and with it the actor and all that hangs on it.
        // Cloth and hair go on, in the gusts of the same place: live, off line, and in a film that
        // goes on from what it held before the move.
        let mut across = |v: &mut ::render::visual::Visuals, mode: &str, by: Vec3| {
            let film = mode == "film";
            let mut held: Option<Arc<Held>> = None;
            for tick in 0..=30 {
                let origin = if tick < 13 { Vec3::ZERO } else { by };
                let at = |tick: u32| (vec3(0.35 * (tick as f32 / 20.).sin(), 0., 0.) + origin).to_array();
                state.tick = tick;
                let play = state.play.as_mut().unwrap();
                play.previous.get_mut("hero").unwrap().translation = at(tick.saturating_sub(1));
                play.poses.get_mut("hero").unwrap().translation = at(tick);
                v.set_origin(origin);
                let motion = FilmMotion { from: held.take(), clock: tick as f32 / 60., advance: tick < 30 };
                v.set_film_motion(film.then_some(motion), film, film);
                v.set_wind(2.0, tick as f32 / 60.);
                v.set_presentation_sim(1.0 / 60.0, mode != "live", tick == 0);
                let view = test_sight(origin);
                let sight = ::render::rig::Sight::new(std::slice::from_ref(&view));
                v.update_scene(&q, &manifest.visuals, state, sight, 1.0, tick == 0, false, 64);
                let mut enc = d.create_command_encoder(&Default::default());
                v.encode_presentation_sim(&mut enc);
                q.submit([enc.finish()]);
                held = film.then(|| Arc::new(v.hold_presentation_sim()));
            }
            let by = v.proxies().iter().map(|p| [p.min, p.max].map(|c| Vec3::from_slice(&c) - by)).collect::<Vec<_>>();
            (banks(v), by)
        };
        for mode in ["live", "off line", "film"] {
            let (still, boxes) = across(&mut visuals, mode, Vec3::ZERO);
            let (moved, along) = across(&mut visuals, mode, vec3(-128., -64., 64.));
            // What stands in for them in bounce light is no larger than they are.
            assert!(!boxes.is_empty() && boxes.len() == along.len());
            for ([lo, hi], [lo2, hi2]) in boxes.iter().zip(&along) {
                assert!(lo.distance(*lo2).max(hi.distance(*hi2)) < 0.01, "{mode}: {lo} {hi} against {lo2} {hi2}");
                assert!((*hi - *lo).max_element() < 1.5, "{mode}: {lo} {hi}");
            }
            for (still, moved) in still.iter().zip(&moved) {
                let apart = still.iter().zip(moved).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                let most = still.chunks(8).map(|v| vec3(v[0], v[1], v[2]).length()).fold(0f32, f32::max);
                assert!(most > 0.005 && apart < 0.002, "{mode}: {apart} of {most}");
            }
        }
    }

    /// The renderer has the pipelines made while the level before is played, and keeps them.
    #[test]
    fn a_level_takes_over_the_pipelines_that_were_made_for_it() {
        crate::register_render();
        let Some((d, _q)) = gpu() else { return };
        let deltas = gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST, 1 << 16);
        let ahead = ::render::gpu_sim::PresentationSim::compile(&d).expect("a registered host");
        let Programs(made) = ahead.as_any().downcast_ref().unwrap();
        let level = |programs: Option<&dyn SimPrograms>| {
            let mut sim = PresentationSim::default();
            if let Some(programs) = programs {
                sim.share_programs(programs);
            }
            let params = ClothParams::default();
            let key = SimPieceKey { root_index: 0, part_index: 0, piece_index: 0, high_lod: false };
            let mut mesh = art::visual::Stream::default();
            build_cloth_panel_mesh(&mut mesh, 4, 4, 1., 1.);
            sim.register_cloth(key, &mesh.vertices, &mesh.indices, params, vec![], None, None).unwrap();
            sim.attach_gpu(&d, &deltas);
            assert!(sim.cloth[0].gpu.is_some());
            sim
        };
        let first = level(Some(&*ahead));
        assert!(Arc::ptr_eq(first.runner.as_ref().unwrap(), made));
        // The next one takes them from this one.
        let handed = PresentationSimHandle::programs(&first).unwrap();
        drop(first);
        assert!(Arc::ptr_eq(level(Some(&*handed)).runner.as_ref().unwrap(), made));
        // Nobody knew that this one was coming.
        assert!(!Arc::ptr_eq(level(None).runner.as_ref().unwrap(), made));
    }

    #[test]
    fn ordinary_scene_without_cloth_or_grooms_allocates_zero_live_sim_bytes() {
        crate::register_render();
        let Some((d, q)) = gpu() else { return };

        // Include BOTH a Standard triangle AND a static 4-vertex Family::Fabric quad ("body"),
        // matching substrate_tests.rs, to prove static fabric allocates 0 live-sim bytes.
        let mut stream = art::visual::Stream::default();
        for pos in [
            vec3(-1.0, -1.0, 0.0),
            vec3(1.0, -1.0, 0.0),
            vec3(1.0, 1.0, 0.0),
            vec3(-1.0, 1.0, 0.0),
        ] {
            stream
                .vertices
                .push(art::visual::ModelVertex::new(pos, Vec3::Z, Vec2::ZERO));
        }
        stream.indices.extend([0, 1, 2, 0, 2, 3]);
        let mut fabric_quad = art::visual::Piece::measure(&stream, 0).unwrap();
        fabric_quad.material.shading = Some(world::shading::Shading {
            family: world::shading::Family::Fabric,
            ..Default::default()
        });
        fabric_quad.material_name = Some("body".into());

        let mut manifest = art::scene::Manifest::default();
        manifest.pages.push(art::scene::Page {
            id: 0,
            visual_vertices: stream.vertices.len() as u32,
            visual_indices: stream.indices.len() as u32,
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "panel".into(),
            pieces: vec![fabric_quad],
            ..Default::default()
        });
        manifest.visuals.slots.push(0);

        let mut project = world::fixtures::example();
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [{
                "id": "panel",
                "name": "Panel",
                "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Visual": {"kind": "model", "asset": "panel"}
                }
            }, {
                "id": "camera",
                "name": "Camera",
                "components": {
                    "Transform": {"translation": [0, 2, 6]},
                    "Camera": {"target": [0, 0, 0], "fov": 50}
                }
            }]
        }))
        .unwrap();

        assert!(!PresentationSim::has_eligible_models(&manifest.visuals, &project));
        assert!(!::render::gpu_sim::PresentationSim::has_eligible_models(&manifest.visuals, &project));
        let mut visuals = ::render::visual::Visuals::new(
            &d,
            &q,
            &project,
            &manifest,
            stream,
            0,
            &::render::tier::Tier::Standard.resolve(&project, 8192),
            None,
        )
        .unwrap()
        .expect("visuals created");
        assert!(!visuals.uses_presentation_sim());
        assert!(!visuals.has_gpu_presentation_sim());

        let nav = world::Navigation::cook(&project);
        let state = world::State::start(&project, &nav, 1, 0).unwrap();
        let view = test_sight(Vec3::ZERO);
        let sight = ::render::rig::Sight::new(std::slice::from_ref(&view));
        visuals.set_wind(3.0, 0.5);
        visuals.set_presentation_sim(1.0 / 60.0, false, false);
        visuals.update_scene(&q, &manifest.visuals, &state, sight, 1.0, false, false, 64);

        assert!(!visuals.has_gpu_presentation_sim());
        assert_eq!(visuals.presentation_sim_report(), PresentationSim::empty_report());
        // `deltas` holds ONLY the 2 static slab reservation rows (32 B), 0 presentation-sim banks!
        assert_eq!(visuals.deltas.size(), 32);
    }

    #[test]
    fn explicit_register_cloth_tearing_updates_telemetry_without_nans() {
        crate::register_render();
        let Some((d, q)) = gpu() else { return };

        let mut stream = art::visual::Stream::default();
        let piece = build_cloth_panel_mesh(&mut stream, 4, 4, 0.4, 0.4);
        let verts_copy = stream.vertices.clone();
        let indices_copy = stream.indices.clone();

        let mut manifest = art::scene::Manifest::default();
        manifest.pages.push(art::scene::Page {
            id: 0,
            visual_vertices: stream.vertices.len() as u32,
            visual_indices: stream.indices.len() as u32,
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "plain_grid".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(0);

        let mut project = world::fixtures::example();
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [{
                "id": "grid",
                "name": "Grid",
                "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Visual": {"kind": "model", "asset": "plain_grid"}
                }
            }, {
                "id": "camera",
                "name": "Camera",
                "components": {
                    "Transform": {"translation": [0, 2, 6]},
                    "Camera": {"target": [0, 0, 0], "fov": 50}
                }
            }]
        }))
        .unwrap();

        let mut visuals = ::render::visual::Visuals::new(
            &d,
            &q,
            &project,
            &manifest,
            stream,
            0,
            &::render::tier::Tier::Standard.resolve(&project, 8192),
            None,
        )
        .unwrap()
        .expect("visuals created");
        assert!(!visuals.uses_presentation_sim());

        // Dynamically register tearing-enabled cloth with strong gravity to verify tear telemetry.
        let key = SimPieceKey {
            root_index: 0,
            part_index: 0,
            piece_index: 0,
            high_lod: false,
        };
        let (_cloth_idx, reallocated) = visuals
            .update_presentation_sim(&q, |sim| {
                sim.downcast_mut::<PresentationSim>()
                    .expect("cloth sim host")
                    .register_cloth(
                        key,
                        &verts_copy,
                        &indices_copy,
                        ClothParams {
                            gravity: vec3(0.0, -450.0, 0.0),
                            stretch_compliance: 0.02,
                            substeps: 2,
                            iterations: 1,
                            max_stretch_ratio: Some(1.15),
                            ..Default::default()
                        },
                        vec![],
                        None,
                        None,
                    )
            })
            .unwrap();
        assert!(reallocated);
        assert!(visuals.uses_presentation_sim());

        let nav = world::Navigation::cook(&project);
        let state = world::State::start(&project, &nav, 1, 0).unwrap();
        let view = test_sight(Vec3::ZERO);
        let sight = ::render::rig::Sight::new(std::slice::from_ref(&view));
        visuals.set_presentation_sim(0.0, false, true);
        visuals.update_scene(&q, &manifest.visuals, &state, sight, 1.0, true, false, 64);
        for _ in 0..15 {
            visuals.set_presentation_sim(1.0 / 60.0, false, false);
            visuals.update_scene(&q, &manifest.visuals, &state, sight, 1.0, false, false, 64);
        }
        let rep = visuals.presentation_sim_report();
        assert_eq!(rep["activeCloth"], 1);
        assert!(
            rep["tears"].as_u64().unwrap() > 0,
            "expected tearing cloth to record tear count in telemetry: {rep}"
        );
    }

    #[test]
    fn hair_groom_lifted_guides_colliders_and_vertex_span_step_without_truncation() {
        // 1. JSON collider parser admits up to 64 colliders without truncating at legacy 8.
        let collider_json: Vec<Value> = (0..70)
            .map(|i| {
                let a = (i as f32 / 70.0) * TAU;
                json!({
                    "a": [a.cos() * 0.08, -0.05, a.sin() * 0.08],
                    "b": [a.cos() * 0.08, -0.18, a.sin() * 0.08],
                    "radius": 0.03
                })
            })
            .collect();
        let (_, parsed_64) = parse_groom_config(&json!({"colliders": &collider_json[..64]}));
        assert_eq!(parsed_64.len(), 64, "all 64 colliders must parse cleanly");
        let (_, parsed_70) = parse_cloth_config(&json!({"colliders": collider_json}));
        assert_eq!(parsed_70.len(), MAX_LIVE_COLLIDERS);

        // 2. Hair groom with 128 guide strands (> 64) and 16 disjoint colliders (> 8)
        //    initializes and steps cleanly without truncation.
        let mut stream = art::visual::Stream::default();
        let (first, count) = build_strand_ribbon_mesh(&mut stream, 128, 5);
        let piece_indices = &stream.indices[first as usize..(first + count) as usize];
        let colliders: Vec<ClothCollider> = (0..16)
            .map(|i| {
                let ring = i / 8;
                let idx = i % 8;
                let a = ((idx as f32 + if ring == 1 { 0.5 } else { 0.0 }) / 8.0) * TAU;
                if ring == 0 {
                    ClothCollider::Capsule {
                        a: vec3(a.cos() * 0.085, 0.05, a.sin() * 0.085),
                        b: vec3(a.cos() * 0.085, 0.02, a.sin() * 0.085),
                        radius: 0.02,
                    }
                } else {
                    ClothCollider::Capsule {
                        a: vec3(a.cos() * 0.095, -0.05, a.sin() * 0.095),
                        b: vec3(a.cos() * 0.095, -0.10, a.sin() * 0.095),
                        radius: 0.02,
                    }
                }
            })
            .collect();
        let params = HairSimParams {
            wind: vec3(3.0, 0.0, 1.0),
            inertia: 0.85,
            ..Default::default()
        };
        let mut sim = PresentationSim::default();
        let key = SimPieceKey {
            root_index: 0,
            part_index: 0,
            piece_index: 0,
            high_lod: false,
        };
        sim.register_groom(key, &stream.vertices, piece_indices, None, params, colliders.clone(), None)
            .unwrap();
        assert_eq!(
            sim.grooms[0].sim.strand_count(),
            128,
            "all 128 guide strands must be extracted without 64-guide truncation"
        );
        assert_eq!(
            sim.grooms[0].sim.local_colliders.len(),
            16,
            "all 16 colliders must be preserved without 8-collider truncation"
        );

        let hair = &mut sim.grooms[0].sim;
        let mut head = Mat4::from_translation(vec3(0.0, 1.65, 0.0));
        hair.reset_to_pose(head);
        for frame in 1..=25 {
            let t = frame as f32 / 60.0;
            head = Mat4::from_translation(vec3(t * 0.3, 1.65, 0.0))
                * Mat4::from_rotation_y(t * 1.1);
            hair.step(head, 1.0 / 60.0);
        }
        assert_eq!(hair.world_colliders.len(), 16);
        let mut max_tip_disp = 0.0f32;
        for si in 0..128 {
            let pts = hair.strand_positions(si);
            let s = &hair.strands[si];
            let expected_root = head.transform_point3(hair.rest_local[s.first]);
            assert!(
                pts[0].distance(expected_root) < 1e-5,
                "guide {si} root drifted from head bone"
            );
            for (k, &p) in pts.iter().enumerate().skip(1) {
                assert!(p.is_finite(), "guide {si} node {k} non-finite");
                for &wc in &hair.world_colliders {
                    let (spine, r) = wc.closest_spine_point(p);
                    assert!(
                        p.distance(spine) >= r - 1e-3,
                        "guide {si} node {k} penetrated collider: {} < {r}",
                        p.distance(spine)
                    );
                }
            }
            max_tip_disp = max_tip_disp.max(hair.sample_guide_displacement(si, 1.0).length());
        }
        assert!(max_tip_disp > 0.005, "expected wind/inertia to move tips: {max_tip_disp}");

        // 3. Vertex spans > 65,536 (up to 1,048,576) are admitted into live delta banks.
        let mut span_stream = art::visual::Stream::default();
        let (f0, c0) = build_strand_ribbon_mesh(&mut span_stream, 2, 3);
        let pad_len = 70_000usize.saturating_sub(span_stream.vertices.len());
        span_stream.vertices.resize(
            span_stream.vertices.len() + pad_len,
            art::visual::ModelVertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO),
        );
        let (f1, c1) = build_strand_ribbon_mesh(&mut span_stream, 2, 3);
        let mut span_indices = span_stream.indices[f0 as usize..(f0 + c0) as usize].to_vec();
        span_indices.extend_from_slice(&span_stream.indices[f1 as usize..(f1 + c1) as usize]);
        let mut span_sim = PresentationSim::default();
        span_sim
            .register_groom(key, &span_stream.vertices, &span_indices, None, params, colliders, None)
            .unwrap();
        assert!(
            span_sim.grooms[0].vertex_span > 65_536,
            "expected vertex span > 65_536, got {}",
            span_sim.grooms[0].vertex_span
        );
        let mut rows = 4;
        span_sim.reserve_banks(&mut rows).unwrap();
        assert!(span_sim.delta_bank_bytes > 4 * 1024 * 1024);
    }

    #[test]
    fn gpu_hair_groom_128_guides_and_16_colliders_step_cleanly() {
        let Some((d, q)) = gpu() else { return };

        let mut stream = art::visual::Stream::default();
        let (hair_first, hair_count) = build_strand_ribbon_mesh(&mut stream, 128, 5);
        let hair_indices = stream.indices[hair_first as usize..(hair_first + hair_count) as usize].to_vec();
        let mut cloth_stream = art::visual::Stream::default();
        let _ = build_cloth_panel_mesh(&mut cloth_stream, 5, 5, 0.6, 0.7);

        let hair_colliders: Vec<ClothCollider> = (0..16)
            .map(|i| {
                let ring = i / 8;
                let idx = i % 8;
                let a = ((idx as f32 + if ring == 1 { 0.5 } else { 0.0 }) / 8.0) * TAU;
                let (rad, y) = if ring == 0 { (0.085, 0.04) } else { (0.095, -0.08) };
                ClothCollider::Sphere {
                    center: vec3(a.cos() * rad, y, a.sin() * rad),
                    radius: 0.022,
                }
            })
            .collect();
        let cloth_colliders: Vec<ClothCollider> = (0..16)
            .map(|i| {
                let row = i / 8;
                let col = i % 8;
                ClothCollider::Sphere {
                    center: vec3(-0.28 + 0.08 * col as f32, if row == 0 { -0.25 } else { -0.45 }, -0.05),
                    radius: 0.025,
                }
            })
            .collect();
        let hair_params = HairSimParams {
            wind: vec3(2.8, 0.0, 0.8),
            ..Default::default()
        };
        let cloth_params = ClothParams {
            wind: vec3(0.0, 0.0, -5.0),
            substeps: 4,
            iterations: 4,
            ..Default::default()
        };

        let hair_key = SimPieceKey { root_index: 0, part_index: 0, piece_index: 0, high_lod: false };
        let cloth_key = SimPieceKey { root_index: 1, part_index: 0, piece_index: 0, high_lod: false };

        let mut sim = PresentationSim::default();
        sim.register_groom(hair_key, &stream.vertices, &hair_indices, None, hair_params, hair_colliders.clone(), None)
            .unwrap();
        sim.register_cloth(cloth_key, &cloth_stream.vertices, &cloth_stream.indices, cloth_params, cloth_colliders.clone(), None, None)
            .unwrap();

        let mut rows = 8;
        sim.reserve_banks(&mut rows).unwrap();
        let deltas = gpu::empty(
            &d,
            "lifted caps deltas",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            rows * 16,
        );
        sim.attach_gpu(&d, &deltas);

        let hair_att = sim.grooms[0].gpu.as_ref().unwrap();
        assert_eq!(hair_att.bufs.strand_count, 128);
        assert_eq!(hair_att.bufs.collider_capacity, 16);
        let cloth_att = sim.cloth[0].gpu.as_ref().unwrap();
        assert_eq!(cloth_att.bufs.collider_capacity as usize, 16 + surroundings::WORLD_ROWS);

        let head = Mat4::from_translation(vec3(0.0, 1.65, 0.0));
        let cloth_root = Mat4::from_translation(vec3(1.0, 1.5, 0.0));
        for frame in 0..20 {
            let reset = frame == 0;
            sim.begin_frame();
            sim.submit_piece(hair_key, head, reset, reset, true).unwrap();
            sim.submit_piece(cloth_key, cloth_root, reset, reset, true).unwrap();
            sim.prepare_and_upload(&q, &deltas, 0.5, 1.0 / 60.0, false, &surroundings::nothing());
            let mut enc = d.create_command_encoder(&Default::default());
            sim.encode(&mut enc);
            q.submit([enc.finish()]);
        }

        let hair_att = sim.grooms[0].gpu.as_ref().unwrap();
        assert_eq!(hair_att.bufs.collider_count, 16);
        let hair_nodes: Vec<SimNodeGpu> = read_buf(&d, &q, &hair_att.bufs.nodes, hair_att.bufs.node_count as usize);
        let world_hair_cols: Vec<ClothCollider> = hair_colliders.iter().map(|c| c.transform(head)).collect();
        for (si, s) in sim.grooms[0].sim.strands.iter().enumerate() {
            let root = Vec3::from_slice(&hair_nodes[s.first].pos_inv_mass[..3]);
            let expected = head.transform_point3(sim.grooms[0].sim.rest_local[s.first]);
            assert!(root.distance(expected) < 1e-5, "GPU guide {si} root drifted");
            for k in 1..s.count {
                let p = Vec3::from_slice(&hair_nodes[s.first + k].pos_inv_mass[..3]);
                assert!(p.is_finite(), "GPU guide {si} node {k} non-finite");
                for &wc in &world_hair_cols {
                    let (spine, r) = wc.closest_spine_point(p);
                    assert!(
                        p.distance(spine) >= r - 1e-3,
                        "GPU guide {si} node {k} penetrated collider: {} < {r}",
                        p.distance(spine)
                    );
                }
            }
        }

        let cloth_att = sim.cloth[0].gpu.as_ref().unwrap();
        assert_eq!(cloth_att.bufs.collider_count, 16);
        let cloth_first = cloth_att.bufs.nodes_at as usize / size_of::<SimNodeGpu>();
        let cloth_all: Vec<SimNodeGpu> = read_buf(&d, &q, &cloth_att.bufs.nodes, cloth_first + cloth_att.bufs.node_count as usize);
        let world_cloth_cols: Vec<ClothCollider> = cloth_colliders.iter().map(|c| c.transform(cloth_root)).collect();
        for (ni, n) in cloth_all[cloth_first..].iter().enumerate() {
            let p = Vec3::from_slice(&n.pos_inv_mass[..3]);
            assert!(p.is_finite(), "GPU cloth node {ni} non-finite");
            if n.pos_inv_mass[3] > 0.0 {
                for &wc in &world_cloth_cols {
                    let (spine, r) = wc.closest_spine_point(p);
                    assert!(
                        p.distance(spine) >= r - 1e-3,
                        "GPU cloth node {ni} penetrated collider: {} < {r}",
                        p.distance(spine)
                    );
                }
            }
        }
        let (hair_off, hair_bytes) = sim.entry_now_bank_range(hair_key).unwrap();
        let (cloth_off, cloth_bytes) = sim.entry_now_bank_range(cloth_key).unwrap();
        let words: Vec<f32> = read_buf(&d, &q, &deltas, (deltas.size() / 4) as usize);
        let hair_bank = &words[(hair_off / 4) as usize..((hair_off + hair_bytes) / 4) as usize];
        let cloth_bank = &words[(cloth_off / 4) as usize..((cloth_off + cloth_bytes) / 4) as usize];
        let hair_disp = hair_bank.chunks_exact(8).map(|v| vec3(v[0], v[1], v[2]).length()).fold(0.0f32, f32::max);
        let cloth_disp = cloth_bank.chunks_exact(8).map(|v| vec3(v[0], v[1], v[2]).length()).fold(0.0f32, f32::max);
        assert!(hair_disp > 0.005 && hair_disp.is_finite(), "GPU 128-guide hair disp={hair_disp}");
        assert!(cloth_disp > 0.01 && cloth_disp.is_finite(), "GPU 16-collider cloth disp={cloth_disp}");
    }
}
