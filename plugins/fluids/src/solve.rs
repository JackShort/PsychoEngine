//! Native fluid region state, bounded `Vec` storage, world physics/terrain bridge,
//! per-tick preparation/injection/contact finishing, and GPU presentation packing.

use crate::detail::Detail;
use crate::math::{
    IDENTITY_Q, Q, Row, V, ZERO, active_window, add, cross, dot, hash, inv_quat, len, mul, pack,
    random, rot, sat, sqrt_f32, sub, unit,
};
use crate::project::Stencil as GasStencil;
use crate::radiation::{Emission, Thermal};
use crate::schema::{
    GPU_CELLS, GPU_FLOW_ROWS_PER_SLOT, GPU_PARCELS, LEGACY_GPU_CELLS, LEGACY_GPU_PARCELS,
    MaterialProps, SOLVER_FLIP2D, SOLVER_GAS2D, SOLVER_SHALLOW,
};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::Shape;
use world::plugin::services::{AtmosphereField, WaterField};
use world::plugin::shift_place;
use world::{Physics, Stage};

/// Per-cell coarse simulation state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cell {
    pub v: V,
    pub d: f32,
    pub h: f32,
    pub p: f32,
    pub bed: f32,
    pub solid: f32,
}

/// Per-parcel FLIP liquid state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parcel {
    pub x: V,
    pub m: f32,
    pub v: V,
    pub age: f32,
}

/// Dynamic GPU coarse presentation packet for one fluid slot (minimum 848 rows,
/// scaling dynamically up to `GPU_CELLS` = 16,384 cells and `GPU_PARCELS` = 16,384 parcels).
#[derive(Clone, Debug, PartialEq)]
pub struct GpuDisplaySlot {
    pub rows: Vec<Row>,
}

impl GpuDisplaySlot {
    /// Move the domain and, if there is one, the field. The rest is relative to the domain.
    pub fn shift(&mut self, delta: V) {
        if self.rows.len() > 1 {
            shift_place(&mut self.rows[1], delta);
        }
        if self.rows.len() > 12 && self.rows[12][3] != 0.0 {
            shift_place(&mut self.rows[10], delta);
        }
    }
}

impl Default for GpuDisplaySlot {
    fn default() -> Self {
        Self {
            rows: vec![[0.0; 4]; GPU_FLOW_ROWS_PER_SLOT],
        }
    }
}

/// Reusable per-tick scratch buffers (zero `static mut`, `Send + Sync` safe).
#[derive(Default)]
pub struct Work {
    pub prev: Vec<Cell>,
    pub delta: Vec<f32>,
    pub pressure: Vec<f32>,
    pub div: Vec<f32>,
    pub wall: Vec<V>,
    pub curl: Vec<V>,
    pub mass: Vec<f32>,
    pub prior: Vec<V>,
    pub(crate) stencil: Vec<GasStencil>,
}

impl Work {
    pub fn ensure_len(&mut self, n: usize) {
        if self.prev.len() < n {
            self.prev.resize(n, Cell::default());
            self.delta.resize(n, 0.0);
            self.pressure.resize(n, 0.0);
            self.div.resize(n, 0.0);
            self.wall.resize(n, ZERO);
            self.curl.resize(n, ZERO);
            self.mass.resize(n, 0.0);
            self.prior.resize(n, ZERO);
            self.stencil.resize(n, GasStencil::default());
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BodySnapshot {
    pub translation: V,
    pub rotation: Q,
    pub velocity: V,
    pub angular_velocity: V,
    pub shape_kind: u32, // 1=box, 2=sphere, 0=other
    pub dimensions: V,
}

/// Read-only view of live world physics, poses, terrain, and optional sibling services.
pub struct WorldAccess<'a> {
    pub stage: &'a Stage,
    pub physics: &'a Physics,
    pub poses: &'a BTreeMap<String, Presentation>,
    pub atmosphere: Option<&'a dyn AtmosphereField>,
    pub water: Option<&'a dyn WaterField>,
}

impl<'a> WorldAccess<'a> {
    pub fn pose_of(&self, target: &str) -> Option<(V, Q)> {
        if let Some(p) = self.physics.pose(target)
            && p.enabled
        {
            return Some((p.translation, p.rotation));
        }
        self.poses
            .get(target)
            .filter(|p| p.visible)
            .map(|p| (p.translation, p.rotation))
    }

    pub fn body_of(&self, target: &str) -> Option<BodySnapshot> {
        let p = self.physics.pose(target)?;
        if !p.enabled {
            return None;
        }
        let body = self.physics.body(target)?;
        let (shape_kind, dimensions) = match &body.shape {
            Shape::Box { half_extents } => (1, *half_extents),
            Shape::Sphere { radius } => (2, [*radius; 3]),
            _ => (0, ZERO),
        };
        Some(BodySnapshot {
            translation: p.translation,
            rotation: p.rotation,
            velocity: p.velocity,
            angular_velocity: p.angular_velocity,
            shape_kind,
            dimensions,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Geom {
    pub center: V,
    pub offset: V,
    pub half: V,
    pub q: Q,
    pub velocity: V,
    pub target: Option<String>,
    pub shape: u32,
    pub missing: bool,
}

impl Default for Geom {
    fn default() -> Self {
        Self {
            center: ZERO,
            offset: ZERO,
            half: [0.5; 3],
            q: IDENTITY_Q,
            velocity: ZERO,
            target: None,
            shape: 1,
            missing: false,
        }
    }
}

impl Geom {
    pub fn update(&mut self, motion: bool, dt: f32, world: Option<&WorldAccess<'_>>) {
        if let Some(target) = &self.target {
            self.missing = true;
            if let Some(w) = world
                && let Some((tr, rq)) = w.pose_of(target)
            {
                self.center = add(tr, rot(rq, self.offset));
                self.q = rq;
                self.missing = false;
                if motion {
                    self.velocity = if let Some(b) = w.body_of(target) {
                        add(
                            b.velocity,
                            cross(b.angular_velocity, sub(self.center, b.translation)),
                        )
                    } else {
                        ZERO
                    };
                }
            }
        } else if motion {
            self.center = add(self.center, mul(self.velocity, dt));
        }
    }

    pub fn hit(&self, world: V, ball: bool) -> bool {
        let delta = sub(world, self.center);
        if ball {
            return dot(delta, delta) <= self.half[0] * self.half[0];
        }
        let x = rot(inv_quat(self.q), delta);
        (0..3).all(|k| x[k].abs() <= self.half[k])
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    pub id: u32,
    pub geo: Geom,
    pub drain: bool,
    pub rate: f32,
    pub heat: f32,
    pub concentration: f32,
    pub seed: u32,
    pub start: u32,
    pub end: u32,
    pub ramp: u32,
    pub pulse: u32,
    pub duty: f32,
    pub supply: u32,
    pub requested: f64,
    pub admitted: f64,
    pub removed: f64,
    pub overflow: f64,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    pub id: u32,
    pub geo: Geom,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sensor {
    pub id: u32,
    pub geo: Geom,
    pub enter: f32,
    pub exit: f32,
    pub fraction: f32,
    pub active: bool,
    pub event: u32,
    pub stamp: u32,
    pub enters: u32,
    pub exits: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Field {
    pub id: u32,
    pub kind: u32,
    pub oper: u32,
    pub priority: u32,
    pub start: u32,
    pub end: u32,
    pub center: V,
    pub half: V,
    pub axis: V,
    pub vector: V,
    pub k: f32,
    pub fall: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Boundary {
    pub face: u32,
    pub height: f32,
    pub velocity: V,
    pub stamp: u32,
    pub provider: u32,
    pub wind: V,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ledger {
    pub initial: f64,
    pub reservoir: f64,
    pub requested: f64,
    pub admitted: f64,
    pub removed: f64,
    pub overflow: f64,
    pub escaped: f64,
    pub transfer_in: f64,
    pub transfer_out: f64,
    pub emitted: f64,
    pub returned: f64,
    pub contained: f64,
    pub displaced: f64,
    pub loss: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Diagnostics {
    pub active: u32,
    pub solids: u32,
    pub particles: u32,
    pub reseeded: u32,
    pub rejected: u32,
    pub clipped: u32,
    pub saturated: u32,
    pub residual: f32,
    pub divergence: f32,
    pub peak: f32,
    pub steps: u32,
    pub missing: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Domain {
    pub id: u32,
    pub solver: u32,
    pub mode: u32,
    pub material: u32,
    pub shape: [usize; 3],
    pub stride: [usize; 3],
    pub cells: usize,
    pub count: usize,
    pub size: V,
    pub dx: V,
    pub center: V,
    pub q: Q,
    pub frame: V,
    pub work: u32,
    pub iterations: u32,
    pub interval: u32,
    pub substeps: u32,
    pub max_steps: u32,
    pub limit: f32,
    pub seed: u32,
    pub open: u32,
    pub terrain: bool,
    pub slope: V,
    pub gravity: V,
    pub delay: u32,
    pub start: u32,
    pub time: u32,
    pub moved: u32,
    pub cache_tick: u32,
}

impl Default for Domain {
    fn default() -> Self {
        Self {
            id: 0,
            solver: 0,
            mode: 0,
            material: 0,
            shape: [0; 3],
            stride: [0; 3],
            cells: 0,
            count: 0,
            size: ZERO,
            dx: ZERO,
            center: ZERO,
            q: IDENTITY_Q,
            frame: ZERO,
            work: 0,
            iterations: 0,
            interval: 1,
            substeps: 1,
            max_steps: 1,
            limit: 8.0,
            seed: 0,
            open: 0,
            terrain: false,
            slope: ZERO,
            gravity: [0.0, -9.81, 0.0],
            delay: 0,
            start: 0,
            time: 0,
            moved: 0,
            cache_tick: 0,
        }
    }
}

impl Domain {
    #[inline]
    pub fn local(&self, p: V) -> V {
        add(
            rot(inv_quat(self.q), sub(p, self.center)),
            mul(self.size, 0.5),
        )
    }

    #[inline]
    pub fn world(&self, p: V) -> V {
        add(self.center, rot(self.q, sub(p, mul(self.size, 0.5))))
    }

    #[inline]
    pub fn base(&self) -> f32 {
        self.center[1] - 0.5 * self.size[1]
    }

    /// The ground as the bed at a local point, above the region's own floor.
    /// In a hole, and in a room below a landscape with holes, that floor is
    /// the bed.
    pub fn ground_bed(&self, t: &world::Terrain, p: V) -> Option<f32> {
        if !t.has_ground() {
            return None;
        }
        let wp = self.world(p);
        let bed = t.height(wp[0], wp[2]) - self.base();
        if t.under(self.center.into(), 0.25 * self.size[1]) {
            return Some(0.0);
        }
        Some(if t.hole(wp[0], wp[2]) { bed.min(0.0) } else { bed })
    }

    #[inline]
    pub fn area(&self) -> f32 {
        self.dx[0] * self.dx[2]
    }

    #[inline]
    pub fn dv(&self) -> f32 {
        self.area() * self.dx[1]
    }

    #[inline]
    pub fn planar(&self) -> bool {
        self.solver == SOLVER_GAS2D || self.solver == SOLVER_FLIP2D
    }

    #[inline]
    pub fn index(&self, p: V) -> usize {
        let mut n = 0usize;
        for k in 0..3 {
            let max_i = self.shape[k].saturating_sub(1);
            let idx = if p[k] <= 0.0 {
                0
            } else {
                ((p[k] / self.dx[k]) as usize).min(max_i)
            };
            n += idx * self.stride[k];
        }
        n
    }

    #[inline]
    pub fn coord(&self, i: usize, k: usize) -> usize {
        (i / self.stride[k]) % self.shape[k]
    }

    #[inline]
    pub fn point(&self, i: usize) -> V {
        [0, 1, 2].map(|k| (self.coord(i, k) as f32 + 0.5) * self.dx[k])
    }

    #[inline]
    pub fn inside(&self, p: V) -> bool {
        (0..3).all(|k| p[k] >= 0.0 && p[k] <= self.size[k])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transfer {
    pub event: u32,
    pub source: u32,
    pub destination: u32,
    pub stamp: u32,
    pub tick: u32,
    pub debited: f32,
    pub credited: f32,
    pub spill: f32,
    pub duplicates: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReleaseTerms {
    pub gate: u32,
    pub requested: f32,
    pub spill_allowed: bool,
}

/// One complete dynamically-sized fluid simulation region.
#[derive(Clone, Debug, Default)]
pub struct FluidRegion {
    pub domain: Domain,
    pub cells: Vec<Cell>,
    pub parcels: Vec<Parcel>,
    pub mat: MaterialProps,
    pub boundary: Boundary,
    pub ledger: Ledger,
    pub stats: Diagnostics,
    pub sources: Vec<Source>,
    pub colliders: Vec<Solid>,
    pub fields: Vec<Field>,
    pub sensors: Vec<Sensor>,
    pub thermal: Thermal,
    pub emission: Emission,
    pub detail: Detail,
    /// Strongest bed impact `[local_x, local_y, local_z, speed]` for GPU spray arcs.
    pub impact: Row,
    /// Held visual cache packet populated by `cacheFrame`.
    pub cached_display: Option<Box<GpuDisplaySlot>>,
}

impl FluidRegion {
    pub fn field(&self, local: V, velocity: V, t: u32) -> (V, f32, f32) {
        self.isolated(local, velocity, t, 0)
    }

    pub fn isolated(&self, local: V, velocity: V, t: u32, id: u32) -> (V, f32, f32) {
        if self.fields.is_empty() {
            return (ZERO, 0.0, 0.0);
        }
        let a = &self.domain;
        let p = a.world(local);
        let mut force = ZERO;
        let mut heat = 0.0;
        let mut density = 0.0;
        for b in &self.fields {
            if (id != 0 && b.id != id) || !active_window(t, b.start, b.end) {
                continue;
            }
            let x = sub(p, b.center);
            let mut r2 = 0.0;
            for k in 0..3 {
                let z = x[k] / b.half[k];
                r2 += z * z;
            }
            if r2 >= 1.0 {
                continue;
            }
            let gain = (1.0 - r2) / (1.0 + b.fall * r2);
            let k = b.k * gain;
            let effect = match b.kind {
                1 => mul(sub(b.vector, rot(a.q, velocity)), k),
                2 => mul(unit(x), k),
                3 => {
                    let swirl = cross(b.axis, x);
                    mul(swirl, k / len(swirl).max(0.05))
                }
                4 => {
                    let h = a.seed ^ b.id ^ hash(t / 6) ^ hash(a.index(local) as u32);
                    mul([random(h), random(h ^ 1441), random(h ^ 7483)], k)
                }
                5 => mul(b.vector, k),
                6 => mul(rot(a.q, velocity), -k),
                7 => {
                    heat = if b.oper == 2 { k } else { heat + k };
                    continue;
                }
                8 => {
                    density = if b.oper == 2 { k } else { density + k };
                    continue;
                }
                // Kind 9: custom angular acceleration mirrored in shaders/field.wgsl.
                _ => mul(cross(b.axis, x), k),
            };
            force = if b.oper == 2 {
                effect
            } else {
                add(force, effect)
            };
        }
        (rot(inv_quat(a.q), force), heat, density)
    }

    pub fn prepare(&mut self, w: &mut Work, t: u32, dt: f32, world: Option<&WorldAccess<'_>>) {
        let n = self.domain.cells;
        w.ensure_len(n);
        self.stats.solids = 0;
        self.stats.missing = 0;
        self.ledger.displaced = 0.0;
        let a = self.domain;
        for s in &mut self.colliders {
            s.geo.update(true, if t == a.start { 0.0 } else { dt }, world);
            self.stats.missing += u32::from(s.geo.missing);
        }
        let mut displaced = 0.0f32;
        for i in 0..n {
            let c = &mut self.cells[i];
            c.solid = 0.0;
            w.wall[i] = ZERO;
            if self.colliders.is_empty() {
                continue;
            }
            let mut p = a.world(a.point(i));
            for (j, b) in self.colliders.iter().enumerate() {
                if b.geo.missing {
                    continue;
                }
                if a.solver == SOLVER_SHALLOW {
                    p[1] = b.geo.center[1].min(a.base() + a.size[1]).max(a.base() + c.bed);
                }
                if !b.geo.hit(p, b.geo.shape == 2) {
                    continue;
                }
                c.solid = (j + 1) as f32;
                self.stats.solids += 1;
                w.wall[i] = rot(inv_quat(a.q), b.geo.velocity);
                if a.solver == SOLVER_SHALLOW {
                    displaced += c.d;
                }
                c.d = 0.0;
                c.h = 0.0;
                c.v = w.wall[i];
                break;
            }
        }
        if displaced > 0.0 {
            self.ledger.displaced = displaced as f64 * a.area() as f64;
            let open = n.saturating_sub(self.stats.solids as usize);
            if open > 0 {
                let share = displaced / open as f32;
                for c in &mut self.cells[..n] {
                    if c.solid == 0.0 {
                        c.d += share;
                    }
                }
            } else {
                self.ledger.escaped += self.ledger.displaced;
            }
        }
    }

    pub fn inject(&mut self, t: u32, dt: f32, world: Option<&WorldAccess<'_>>) {
        let a = self.domain;
        let book = &mut self.ledger;
        if a.solver >= SOLVER_FLIP2D {
            for parcel in &mut self.parcels[..a.count] {
                if parcel.m <= 0.0 {
                    continue;
                }
                parcel.age += a.interval as f32;
                if a.delay > 0 && parcel.age >= a.delay as f32 {
                    book.returned += parcel.m as f64;
                    book.reservoir += parcel.m as f64;
                    parcel.m = 0.0;
                }
            }
        }
        let mut indices = Vec::with_capacity(a.cells.min(64));
        for s in &mut self.sources {
            s.geo.update(false, dt, world);
            self.stats.missing += u32::from(s.geo.missing);
            s.active = false;
            if !active_window(t, s.start, s.end) || s.rate == 0.0 || s.geo.missing {
                continue;
            }
            let age = t.saturating_sub(s.start);
            if s.pulse != 0 && (age % s.pulse) as f32 >= s.pulse as f32 * s.duty {
                continue;
            }
            let ramp = if s.ramp == 0 {
                1.0
            } else {
                sat((age + 1) as f32 / s.ramp as f32)
            };
            let amount = s.rate * dt * ramp;
            s.active = true;
            s.requested += amount as f64;
            let p = a.local(s.geo.center);
            let velocity = rot(inv_quat(a.q), s.geo.velocity);
            let mut used = 0.0f32;
            if a.solver >= SOLVER_FLIP2D {
                if s.drain {
                    for parcel in &mut self.parcels[..a.count] {
                        if parcel.m <= 0.0 || !s.geo.hit(a.world(parcel.x), false) {
                            continue;
                        }
                        let removed = parcel.m.min(amount - used);
                        used += removed;
                        parcel.m -= removed;
                        if used >= amount {
                            break;
                        }
                    }
                    if a.delay != 0 {
                        let z = (amount - used).min(book.reservoir as f32);
                        book.reservoir = (book.reservoir - z as f64).max(0.0);
                        used += z;
                    }
                } else {
                    let mut x = p;
                    if s.geo.shape == 2 || s.geo.shape == 3 {
                        let h = hash(a.seed ^ s.id ^ s.seed ^ hash(t));
                        let offset = [0, 1, 2].map(|j| {
                            if j == 1 && s.geo.shape == 3 {
                                0.0
                            } else {
                                s.geo.half[j] * random(h ^ (17 * j as u32))
                            }
                        });
                        x = a.local(add(s.geo.center, rot(s.geo.q, offset)));
                    }
                    if a.planar() {
                        x[2] = 0.5 * a.size[2];
                    }
                    if a.inside(x) && self.cells[a.index(x)].solid == 0.0 {
                        if let Some(parcel) =
                            self.parcels[..a.count].iter_mut().find(|p| p.m <= 0.0)
                        {
                            used = if s.supply == 1 {
                                amount.min(book.reservoir as f32)
                            } else {
                                amount
                            };
                            *parcel = Parcel {
                                x,
                                m: used,
                                v: velocity,
                                age: 0.0,
                            };
                            if s.supply == 1 {
                                book.reservoir = (book.reservoir - used as f64).max(0.0);
                            }
                            book.emitted += used as f64;
                        } else {
                            self.stats.rejected += 1;
                        }
                    }
                }
            } else {
                let one = s.geo.shape == 1 || s.geo.shape == 4;
                let from = if one { a.index(p) } else { 0 };
                let to = if one {
                    from + usize::from(a.inside(p))
                } else {
                    a.cells
                };
                indices.clear();
                for i in from..to {
                    if self.cells[i].solid != 0.0 {
                        continue;
                    }
                    if !one {
                        let mut q = a.world(a.point(i));
                        if a.solver == SOLVER_SHALLOW || s.geo.shape == 3 {
                            q[1] = s.geo.center[1];
                        }
                        if !s.geo.hit(q, false) {
                            continue;
                        }
                    }
                    indices.push(i);
                }
                let unit_vol = if a.solver == SOLVER_SHALLOW {
                    a.area()
                } else {
                    a.dv()
                };
                let share = amount / indices.len().max(1) as f32;
                for &j in &indices {
                    let c = &mut self.cells[j];
                    let quantity = c.d * unit_vol;
                    if s.drain {
                        let take = share.min(quantity);
                        c.d = (c.d - take / unit_vol).max(0.0);
                        used += take;
                    } else {
                        let cap = if a.solver == SOLVER_SHALLOW {
                            a.size[1] - c.bed
                        } else {
                            1.0
                        };
                        let fill = share.min((cap - c.d).max(0.0) * unit_vol);
                        let blend = if a.solver == SOLVER_SHALLOW {
                            fill / (quantity + fill).max(1e-9)
                        } else {
                            sat(share / unit_vol)
                        };
                        let change = if a.solver == SOLVER_SHALLOW {
                            fill
                        } else {
                            fill * s.concentration
                        };
                        c.d = (c.d + change / unit_vol).min(cap);
                        c.v = add(c.v, mul(sub(velocity, c.v), blend));
                        c.h = sat(c.h + share / unit_vol * s.heat);
                        used += change;
                    }
                }
            }
            if s.drain {
                s.removed += used as f64;
                book.removed += used as f64;
            } else {
                let overflow = (amount - used).max(0.0) as f64;
                s.admitted += used as f64;
                s.overflow += overflow;
                book.overflow += overflow;
                book.requested += amount as f64;
                if s.supply == 0 {
                    book.admitted += used as f64;
                }
            }
        }
    }

    pub fn finish(&mut self, t: u32, seq: &mut u32, world: Option<&WorldAccess<'_>>) {
        let a = self.domain;
        let st = &mut self.stats;
        let b = &mut self.ledger;
        st.active = 0;
        st.particles = 0;
        st.peak = 0.0;
        let mut volume = b.reservoir;
        for c in &self.cells[..a.cells] {
            if c.solid != 0.0 {
                continue;
            }
            if c.d > 1e-6 {
                st.active += 1;
            }
            if a.solver == SOLVER_SHALLOW {
                volume += c.d as f64 * a.area() as f64;
            }
            st.peak = st.peak.max(dot(c.v, c.v));
        }
        st.peak = sqrt_f32(st.peak);
        for p in &self.parcels[..a.count] {
            if p.m > 0.0 {
                st.particles += 1;
                volume += p.m as f64;
            }
        }
        b.contained = volume;
        if a.solver >= SOLVER_SHALLOW {
            b.loss = b.initial + b.admitted + b.transfer_in
                - b.removed
                - b.escaped
                - b.transfer_out
                - volume;
        }
        for s in &mut self.sensors {
            s.geo.update(false, 0.0, world);
            if s.geo.missing {
                st.missing += 1;
                continue;
            }
            let mut count = 0u32;
            for j in 0..27 {
                let offset = [0, 1, 2]
                    .map(|k| s.geo.half[k] * ((j / [1, 3, 9][k]) % 3) as f32 - s.geo.half[k]);
                let wp = add(s.geo.center, rot(s.geo.q, offset));
                let local = a.local(wp);
                if !a.inside(local) {
                    continue;
                }
                let c = &self.cells[a.index(local)];
                if c.solid != 0.0 {
                    continue;
                }
                let wet = if a.solver == SOLVER_SHALLOW {
                    c.d > 1e-6 && local[1] >= c.bed && local[1] <= c.bed + c.d
                } else {
                    c.d > 0.0001 || local[1] <= b.reservoir as f32 / (a.size[0] * a.size[2])
                };
                count += u32::from(wet);
            }
            s.fraction = count as f32 / 27.0;
            if (!s.active && s.fraction >= s.enter) || (s.active && s.fraction <= s.exit) {
                *seq = seq.saturating_add(1);
                s.event = *seq;
                s.stamp = t;
                s.active = !s.active;
                if s.active {
                    s.enters += 1;
                } else {
                    s.exits += 1;
                }
            }
        }
        self.domain.time = t;
    }

    /// Pack this region into a dynamically sized coarse GPU `flow` slot packet.
    ///
    /// Regions with `<= GPU_CELLS` (16,384) cells and `<= GPU_PARCELS` (16,384) parcels
    /// pack 1:1 without loss; larger native grids downsample cleanly to fit `<= GPU_CELLS`
    /// and `<= GPU_PARCELS`. Row 15.y carries the per-slot parcel start offset (`656` for
    /// legacy small slots, `16 + 2 * gpu_cells` for expanded slots).
    pub fn pack_gpu_slot(&self, t: u32) -> GpuDisplaySlot {
        if let Some(cached) = &self.cached_display {
            return (**cached).clone();
        }
        let a = &self.domain;
        if a.id == 0 {
            return GpuDisplaySlot::default();
        }
        let m = &self.mat;

        // Compute GPU-packed grid dimensions (exact 1:1 up to GPU_CELLS = 16,384).
        let gpu_shape = fit_gpu_shape(a.shape);
        let gpu_cells = gpu_shape[0] * gpu_shape[1] * gpu_shape[2];
        let gpu_parcels = a.count.min(GPU_PARCELS);
        let parcel_off = if gpu_cells <= LEGACY_GPU_CELLS && gpu_parcels <= LEGACY_GPU_PARCELS {
            16 + 2 * LEGACY_GPU_CELLS
        } else {
            16 + 2 * gpu_cells
        };
        let total_rows = (parcel_off + 2 * gpu_parcels).max(GPU_FLOW_ROWS_PER_SLOT);
        let mut out = GpuDisplaySlot {
            rows: vec![[0.0; 4]; total_rows],
        };

        let h = &mut out.rows;
        h[0] = [a.id as f32, a.solver as f32, a.mode as f32, t as f32];
        h[1] = pack(a.center, a.material as f32);
        h[2] = pack(a.size, a.seed as f32);
        h[3] = pack(gpu_shape.map(|x| x as f32), gpu_parcels as f32);
        h[4] = a.q;
        h[5] = pack(m.tint, m.extinction);
        h[6] = pack(m.absorption, m.emission);
        h[7] = [m.ior, m.roughness, m.scattering, m.viscosity];
        h[8] = [
            self.ledger.reservoir as f32 / (a.size[0] * a.size[2]).max(1e-6),
            self.stats.particles.min(GPU_PARCELS as u32) as f32,
            a.delay as f32,
            a.time as f32,
        ];
        h[9] = pack(self.boundary.wind, self.boundary.stamp as f32);
        if let Some(f) = self
            .fields
            .iter()
            .find(|x| x.kind == 9 && active_window(a.time, x.start, x.end))
        {
            h[10] = pack(f.center, f.k);
            h[11] = pack(f.half, f.fall);
            h[12] = pack(f.axis, 1.0);
        } else {
            h[12] = [0.0; 4];
        }
        h[13] = pack(a.frame, self.stats.solids as f32);
        h[14] = self.impact;
        h[15] = [
            u32::from(self.detail.on()) as f32,
            parcel_off as f32,
            gpu_cells as f32,
            gpu_parcels as f32,
        ];

        if gpu_shape == a.shape {
            for (i, c) in self.cells.iter().take(gpu_cells.min(GPU_CELLS)).enumerate() {
                h[16 + 2 * i] = pack(c.v, c.d);
                h[17 + 2 * i] = [c.h, c.p, c.bed, c.solid];
            }
        } else {
            // Box-filter downsample from larger native grid into <= GPU_CELLS slots.
            for gz in 0..gpu_shape[2] {
                let z0 = gz * a.shape[2] / gpu_shape[2];
                let z1 = ((gz + 1) * a.shape[2] / gpu_shape[2]).max(z0 + 1);
                for gy in 0..gpu_shape[1] {
                    let y0 = gy * a.shape[1] / gpu_shape[1];
                    let y1 = ((gy + 1) * a.shape[1] / gpu_shape[1]).max(y0 + 1);
                    for gx in 0..gpu_shape[0] {
                        let x0 = gx * a.shape[0] / gpu_shape[0];
                        let x1 = ((gx + 1) * a.shape[0] / gpu_shape[0]).max(x0 + 1);
                        let mut acc = Cell::default();
                        let mut n = 0.0f32;
                        for z in z0..z1 {
                            for y in y0..y1 {
                                for x in x0..x1 {
                                    let idx = x * a.stride[0] + y * a.stride[1] + z * a.stride[2];
                                    let c = self.cells[idx];
                                    acc.v = add(acc.v, c.v);
                                    acc.d += c.d;
                                    acc.h += c.h;
                                    acc.p += c.p;
                                    acc.bed += c.bed;
                                    acc.solid += if c.solid != 0.0 { 1.0 } else { 0.0 };
                                    n += 1.0;
                                }
                            }
                        }
                        let inv = 1.0 / n.max(1.0);
                        let gi = gx + gpu_shape[0] * (gy + gpu_shape[1] * gz);
                        h[16 + 2 * gi] = pack(mul(acc.v, inv), acc.d * inv);
                        h[17 + 2 * gi] = [acc.h * inv, acc.p * inv, acc.bed * inv, acc.solid * inv];
                    }
                }
            }
        }

        if a.count <= GPU_PARCELS {
            for (i, p) in self.parcels.iter().take(gpu_parcels).enumerate() {
                h[parcel_off + 2 * i] = pack(p.x, p.m);
                h[parcel_off + 2 * i + 1] = pack(p.v, p.age);
            }
        } else {
            let active: Vec<&Parcel> = self.parcels[..a.count]
                .iter()
                .filter(|p| p.m > 0.0)
                .collect();
            if !active.is_empty() {
                let take = active.len().min(GPU_PARCELS);
                let total_m: f32 = active.iter().map(|p| p.m).sum();
                let mut kept_m = 0.0f32;
                let mut chosen = Vec::with_capacity(take);
                for slot in 0..take {
                    let src_idx = slot * active.len() / take;
                    let p = active[src_idx];
                    kept_m += p.m;
                    chosen.push(p);
                }
                let mass_scale = if kept_m > 1e-12 {
                    total_m / kept_m
                } else {
                    1.0
                };
                for (i, p) in chosen.into_iter().enumerate() {
                    h[parcel_off + 2 * i] = pack(p.x, p.m * mass_scale);
                    h[parcel_off + 2 * i + 1] = pack(p.v, p.age);
                }
            }
        }

        out
    }
}

fn fit_gpu_shape(mut shape: [usize; 3]) -> [usize; 3] {
    while shape[0] * shape[1] * shape[2] > GPU_CELLS {
        let mut best = 0;
        for k in 1..3 {
            if shape[k] > shape[best] {
                best = k;
            }
        }
        if shape[best] <= 1 {
            break;
        }
        shape[best] = shape[best].div_ceil(2).max(1);
    }
    shape
}
