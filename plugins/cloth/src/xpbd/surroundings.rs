//! What a cloth meets in the world: the solid bodies near it and the ground below.
//!
//! The list comes from the physics world at the moment that is drawn. The compute shader and the
//! solver on the processor get the same one, in the same order: nearest first, then by ID and
//! part. Every form is a capsule or the space behind planes, in the frame of its body.
use super::{ClothCollider, ColliderGpu};
use ::render::gpu_sim::Surroundings;
use art::*;
use bytemuck::Zeroable;
use glam::{IVec2, ivec2};
use std::cell::OnceCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use world::physics::{Body, Pose, QueryFilter, QueryIndex, Shape};

/// Bodies and parts of bodies that one cloth can meet at a time.
pub(super) const MAX_SOLIDS: usize = 16;
/// Points along each side of the piece of ground below a cloth.
const SIDE: usize = 24;
const GROUND_ROWS: usize = 1 + SIDE * SIDE / 16;
/// Rows of the collider buffer that each cloth keeps for the world.
pub(super) const WORLD_ROWS: usize = GROUND_ROWS + 95;
/// Flat sides that stand for a round one.
const ROUND: usize = 16;
/// A solid that holds the pins this deep inside surrounds the cloth, like the hull of a car around
/// its driver. The cloth doesn't meet it.
const AROUND: f32 = 0.1;
/// How far below the ground a point may start and still come up, in metres.
const SUNK: f32 = 0.25;
/// The most that a point moves out in a substep if it was inside before it, in metres.
const EASE: f32 = 0.02;
/// How far inside a surface a point still counts as lying on it.
const ON: f32 = 5e-4;
/// Heights are looked up again after this many ticks, because games can change the ground.
const STALE: u32 = 60;
/// Where there is no ground.
const NONE: f32 = -1e9;

/// Stands in `a_back.w` of a collider's first row. Authored colliders have 0 there.
const KIND_CAPSULE: f32 = 1.;
const KIND_PLANES: f32 = 2.;
const KIND_GROUND: f32 = 3.;

enum Form {
    /// Along the local Y axis.
    Capsule { half: f32, radius: f32 },
    /// Unit normals and distances from the local origin.
    Planes(Vec<Vec4>),
}

/// One convex part of a body.
struct Solid {
    /// What it was made from. A body with another shape needs a new one.
    shape: Shape,
    form: Form,
    mid: Vec3,
    reach: f32,
}

fn planes(corners: &[Vec3], mut sides: Vec<Vec4>, shape: &Shape) -> Solid {
    let mid = corners.iter().sum::<Vec3>() / corners.len().max(1) as f32;
    let reach = corners.iter().map(|c| c.distance(mid)).fold(0., f32::max);
    // Triangles of one face share their plane.
    let mut kept: Vec<Vec4> = vec![];
    for s in sides.drain(..) {
        if s.is_finite() && !kept.iter().any(|k| k.truncate().dot(s.truncate()) > 0.9999 && (k.w - s.w).abs() < 1e-3) {
            kept.push(s);
        }
    }
    Solid { shape: shape.clone(), form: Form::Planes(kept), mid, reach }
}

/// A cylinder or a cone, `top` times as wide at its end as at its base.
fn turned(shape: &Shape, radius: f32, half: f32, center: [f32; 3], axis: [f32; 3], top: f32) -> Solid {
    let (center, axis) = (Vec3::from(center), Vec3::from(axis).normalize_or(Vec3::Y));
    let x = axis.any_orthonormal_vector();
    let y = axis.cross(x);
    let mut corners = vec![];
    let mut sides = vec![(-axis).extend(half - center.dot(axis))];
    if top > 0. {
        sides.push(axis.extend(half + center.dot(axis)));
    }
    for k in 0..ROUND {
        let at = |k: f32| {
            let (s, c) = (k / ROUND as f32 * std::f32::consts::TAU).sin_cos();
            x * c + y * s
        };
        // The flat sides cross the round one, half of them outside it and half inside.
        let wide = radius * (1. + 1. / (std::f32::consts::PI / ROUND as f32).cos()) * 0.5;
        let out = at(k as f32);
        let slope = radius * (1. - top) / (2. * half);
        let normal = (out + axis * slope).normalize();
        sides.push(normal.extend(normal.dot(center - axis * half + out * wide * (std::f32::consts::PI / ROUND as f32).cos())));
        let rim = at(k as f32 + 0.5);
        corners.extend([center - axis * half + rim * wide, center + axis * half + rim * wide * top]);
    }
    planes(&corners, sides, shape)
}

impl Solid {
    /// None for a mesh, which counts as ground.
    fn new(shape: &Shape) -> Option<Self> {
        Some(match shape {
            Shape::Sphere { radius } => {
                Self { shape: shape.clone(), form: Form::Capsule { half: 0., radius: *radius }, mid: Vec3::ZERO, reach: *radius }
            }
            Shape::Capsule { radius, half_height } => Self {
                shape: shape.clone(),
                form: Form::Capsule { half: *half_height, radius: *radius },
                mid: Vec3::ZERO,
                reach: half_height + radius,
            },
            Shape::Box { half_extents } => {
                let h = Vec3::from(*half_extents);
                let corners: Vec<Vec3> = (0..8).map(|k| h * vec3([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2])).collect();
                let sides = [Vec3::X, Vec3::Y, Vec3::Z].into_iter().flat_map(|a| [a.extend(h.dot(a)), (-a).extend(h.dot(a))]).collect();
                planes(&corners, sides, shape)
            }
            Shape::Cylinder { radius, half_height, center, axis } => turned(shape, *radius, *half_height, *center, *axis, 1.),
            Shape::Cone { radius, half_height, center, axis } => turned(shape, *radius, *half_height, *center, *axis, 0.),
            Shape::Convex { vertices, triangles } => {
                let corners: Vec<Vec3> = vertices.iter().map(|v| Vec3::from(*v)).collect();
                let side = |t: &[u16; 3]| {
                    let [a, b, c] = t.map(|i| corners[i as usize]);
                    let n = (b - a).cross(c - a).try_normalize()?;
                    Some(n.extend(n.dot(a)))
                };
                let sides = triangles.iter().filter_map(side).collect();
                planes(&corners, sides, shape)
            }
            Shape::Compound { .. } | Shape::Mesh { .. } => return None,
        })
    }

    fn rows(&self) -> usize {
        match &self.form {
            Form::Capsule { .. } => 1,
            Form::Planes(p) => p.len().div_ceil(4),
        }
    }

    /// How deep a point in the body's frame lies inside.
    fn depth(&self, p: Vec3) -> f32 {
        match &self.form {
            Form::Capsule { half, radius } => radius - p.distance(vec3(0., p.y.clamp(-half, *half), 0.)),
            Form::Planes(sides) => sides.iter().map(|s| s.w - s.truncate().dot(p)).fold(f32::MAX, f32::min),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    at: Vec3,
    turn: Quat,
}
impl Place {
    /// `share` of the way to `other`, as the shader does it.
    fn toward(self, other: Self, share: f32) -> Self {
        let (a, b) = (Vec4::from(self.turn), Vec4::from(other.turn));
        Self { at: self.at + (other.at - self.at) * share, turn: Quat::from_vec4((a + (b - a) * share).normalize()) }
    }
    fn out(self, p: Vec3) -> Vec3 {
        self.at + self.turn * p
    }
    fn into(self, p: Vec3) -> Vec3 {
        self.turn.conjugate() * (p - self.at)
    }
}

#[derive(Clone)]
struct Near {
    id: Arc<str>,
    part: usize,
    solid: Arc<Solid>,
    now: Place,
    before: Place,
}

/// Heights below a cloth, on a grid that stands still in the world.
struct Ground {
    /// What the heights depend on.
    key: u64,
    /// The first point, in steps of `spacing`.
    cell: IVec2,
    from: Vec2,
    spacing: f32,
    heights: [f32; SIDE * SIDE],
}
impl Ground {
    /// The height and the normal at a point.
    fn at(&self, p: Vec3) -> Option<(f32, Vec3)> {
        let g = (vec2(p.x, p.z) - self.from) / self.spacing;
        let cell = g.floor();
        if cell.min_element() < 0. || cell.max_element() > (SIDE - 2) as f32 {
            return None;
        }
        let (i, f) = (cell.y as usize * SIDE + cell.x as usize, g - cell);
        let [a, b, c, d] = [i, i + 1, i + SIDE, i + SIDE + 1].map(|k| self.heights[k]);
        if a.min(b).min(c.min(d)) <= NONE {
            return None;
        }
        let (low, high) = (a + (b - a) * f.x, c + (d - c) * f.x);
        let slope = vec2((b - a) + ((d - c) - (b - a)) * f.y, high - low) / self.spacing;
        Some((low + (high - low) * f.y, vec3(-slope.x, 1., -slope.y).normalize()))
    }
}

/// What a point of cloth meets.
pub(super) struct Meeting {
    pub pos: Vec3,
    pub normal: Vec3,
    pub depth: f32,
    /// How far the surface itself has moved there in the substep.
    pub carried: Vec3,
}

/// The surroundings of one cloth.
#[derive(Clone, Default)]
pub(super) struct Around {
    solids: Vec<Near>,
    ground: Option<Arc<Ground>>,
}

impl Around {
    pub fn is_empty(&self) -> bool {
        self.solids.is_empty() && self.ground.is_none()
    }

    #[cfg(test)]
    pub fn ids(&self) -> Vec<String> {
        self.solids.iter().map(|s| s.id.to_string()).collect()
    }

    /// Go on from what was around a frame ago, or start here at once.
    pub fn follow(&mut self, mut next: Self, at_once: bool) {
        for n in next.solids.iter_mut().filter(|_| !at_once) {
            if let Some(old) = self.solids.iter().find(|o| o.part == n.part && o.id == n.id) {
                n.before = old.now;
                // The shorter way round.
                if n.before.turn.dot(n.now.turn) < 0. {
                    n.before.turn = -n.before.turn;
                }
            }
        }
        *self = next;
    }

    /// Take it along with the origin of a streamed world.
    pub fn shift(&mut self, by: Vec3) {
        for s in &mut self.solids {
            s.now.at += by;
            s.before.at += by;
        }
        // The next frame looks the ground up in the new frame.
        self.ground = None;
    }

    /// Where a point ends that a substep moved from `start` to `pos`, once for each thing it
    /// meets. `back` is how much of the frame is still to come after the substep, which takes
    /// `step` of it.
    pub fn meet(&self, mut pos: Vec3, start: Vec3, back: f32, step: f32, thickness: f32, mut met: impl FnMut(Meeting)) -> Vec3 {
        if let Some(m) = self.ground.as_deref().and_then(|g| meet_ground(g, pos, start, thickness)) {
            pos = m.pos;
            met(m);
        }
        for s in &self.solids {
            let (now, was) = (s.now.toward(s.before, back), s.now.toward(s.before, back + step));
            let hit = match &s.solid.form {
                Form::Capsule { half, radius } => meet_capsule(*half, radius + thickness, now.into(pos)),
                Form::Planes(sides) => meet_planes(sides, thickness, now.into(pos), was.into(start)),
            };
            if let Some((p, normal, depth)) = hit {
                pos = now.out(p);
                met(Meeting { pos, normal: now.turn * normal, depth, carried: pos - was.out(p) });
            }
        }
        pos
    }

    /// The rows for the shader. The first row of each thing says how many follow it.
    pub fn rows(&self, out: &mut Vec<ColliderGpu>) {
        if let Some(g) = &self.ground {
            out.push(ColliderGpu {
                a_radius: [g.from.x, 0., g.from.y, (GROUND_ROWS - 1) as f32],
                b_margin: [g.spacing, SIDE as f32, 0., 0.],
                a_back: [0., 0., 0., KIND_GROUND],
                b_back: [0.; 4],
            });
            out.extend_from_slice(bytemuck::cast_slice(&g.heights));
        }
        for s in &self.solids {
            let kind = if matches!(s.solid.form, Form::Capsule { .. }) { KIND_CAPSULE } else { KIND_PLANES };
            out.push(ColliderGpu {
                a_radius: s.now.at.extend(s.solid.rows() as f32).to_array(),
                b_margin: s.now.turn.to_array(),
                a_back: (s.before.at - s.now.at).extend(kind).to_array(),
                b_back: s.before.turn.to_array(),
            });
            match &s.solid.form {
                Form::Capsule { half, radius } => out.push(ColliderGpu { a_radius: [*half, *radius, 0., 0.], ..ColliderGpu::zeroed() }),
                // An unused place is a plane that everything is behind.
                Form::Planes(sides) => out.extend(sides.chunks(4).map(|four| {
                    let [a_radius, b_margin, a_back, b_back] = std::array::from_fn(|k| four.get(k).map_or([0., 0., 0., 1e9], |s| s.to_array()));
                    ColliderGpu { a_radius, b_margin, a_back, b_back }
                })),
            }
        }
    }
}

fn meet_capsule(half: f32, radius: f32, p: Vec3) -> Option<(Vec3, Vec3, f32)> {
    let end = vec3(0., half, 0.);
    ClothCollider::Capsule { a: -end, b: end, radius }.push_out(p, 0.)
}

/// `p` is where a point has come to and `q` where it was, both in the frame of the body at that
/// moment. The way between them says where it came in, so that it can't pass through a thin board.
fn meet_planes(sides: &[Vec4], thickness: f32, p: Vec3, q: Vec3) -> Option<(Vec3, Vec3, f32)> {
    let (mut enter, mut leave) = (-1f32, 2f32);
    let (mut nearest, mut out) = (-1e9f32, false);
    let (mut by, mut by_nearest) = (Vec4::ZERO, Vec4::ZERO);
    let mut inside = true;
    for s in sides {
        let end = s.truncate().dot(p) - s.w - thickness;
        let start = s.truncate().dot(q) - s.w - thickness;
        inside &= end < 0.;
        if start >= -ON {
            if end >= 0. {
                return None;
            }
            out = true;
            let t = start.max(0.) / (start - end).max(1e-9);
            if t > enter {
                (enter, by) = (t, s.truncate().extend(-end));
            }
        } else {
            if end > 0. {
                leave = leave.min(start / (start - end));
            }
            if start > nearest {
                (nearest, by_nearest) = (start, s.truncate().extend(-end));
            }
        }
    }
    if out {
        return (enter <= leave).then(|| (p + by.truncate() * by.w, by.truncate(), by.w));
    }
    inside.then(|| {
        let depth = by_nearest.w.min(EASE);
        (p + by_nearest.truncate() * depth, by_nearest.truncate(), depth)
    })
}

fn meet_ground(g: &Ground, pos: Vec3, start: Vec3, thickness: f32) -> Option<Meeting> {
    let (height, normal) = g.at(pos)?;
    let depth = thickness - (pos.y - height) * normal.y;
    if depth <= 0. || start.y < height - SUNK {
        return None;
    }
    Some(Meeting { pos: pos + normal * depth, normal, depth, carried: Vec3::ZERO })
}

/// What a cloth can reach, in the frame of its root.
#[derive(Clone, Copy)]
pub(super) struct Reach {
    /// The middle of the points that hold it.
    pins: Vec3,
    radius: f32,
}
impl Reach {
    pub fn new(rest: &[Vec3], inv_masses: &[f32]) -> Self {
        let held = |&i: &usize| inv_masses[i] == 0.;
        let pinned: Vec<Vec3> = (0..rest.len()).filter(held).map(|i| rest[i]).collect();
        let from = if pinned.is_empty() { rest } else { &pinned };
        let pins = from.iter().sum::<Vec3>() / from.len().max(1) as f32;
        // Pleats let a cloth hang lower than it does at rest.
        Self { pins, radius: 1.25 * rest.iter().map(|p| p.distance(pins)).fold(0., f32::max) }
    }
}

/// The physics world of one frame, for all its cloths.
pub(super) struct Gather<'w, 'a> {
    world: &'w Surroundings<'a>,
    index: OnceCell<Option<QueryIndex<'a>>>,
}
impl<'w, 'a> Gather<'w, 'a> {
    pub fn new(world: &'w Surroundings<'a>) -> Self {
        Self { world, index: OnceCell::new() }
    }

    fn index(&self) -> Option<&QueryIndex<'a>> {
        let build = || {
            let physics = &self.world.state.play.as_ref()?.physics;
            // The bodies of a flat game have no depth for a cloth to meet.
            (!physics.is_empty() && physics.config().plane.is_none()).then(|| physics.query_index())
        };
        self.index.get_or_init(build).as_ref()
    }

    /// The solids and the ground around a cloth that hangs from `root`. `last` spares looking up
    /// what has not changed.
    pub fn around(&self, root_index: usize, root: Mat4, reach: Reach, last: &Around) -> Around {
        let scale = root.determinant().abs().cbrt();
        let (pins, radius) = (root.transform_point3(reach.pins), reach.radius * scale);
        if !(pins.is_finite() && radius > 0. && radius < 1000.) {
            return Around::default();
        }
        let owners = (self.world.owners)(root_index);
        let mut found: Vec<(f32, Near)> = vec![];
        let mut meshes = DefaultHasher::new();
        let mut floors: Vec<String> = vec![];
        if let Some(index) = self.index() {
            index.within((pins - radius).to_array(), (pins + radius).to_array(), &QueryFilter::default(), |id, body, pose| {
                if owners.contains(&Some(id)) {
                    return;
                }
                if let Shape::Mesh { .. } = body.shape {
                    floors.push(id.into());
                    return;
                }
                self.parts(id, body, pose, pins, radius, last, &mut found);
            });
            floors.sort_unstable();
            for id in &floors {
                id.hash(&mut meshes);
                if let Some(pose) = self.world.state.play.as_ref().and_then(|p| p.physics.pose(id)) {
                    pose.translation.map(f32::to_bits).hash(&mut meshes);
                    pose.rotation.map(f32::to_bits).hash(&mut meshes);
                }
            }
        }
        found.sort_by(|(a, x), (b, y)| a.total_cmp(b).then_with(|| x.id.cmp(&y.id)).then(x.part.cmp(&y.part)));
        let mut room = WORLD_ROWS - GROUND_ROWS;
        let mut solids: Vec<Near> = vec![];
        for (_, near) in found {
            let rows = 1 + near.solid.rows();
            if solids.len() < MAX_SOLIDS && rows <= room {
                room -= rows;
                solids.push(near);
            }
        }
        for s in &mut solids {
            s.now = self.place(&s.id, s.now);
            s.before = s.now;
        }
        Around { solids, ground: self.ground(pins, radius, &floors, meshes.finish(), last) }
    }

    #[allow(clippy::too_many_arguments)]
    fn parts(&self, id: &str, body: &Body, pose: &Pose, pins: Vec3, radius: f32, last: &Around, found: &mut Vec<(f32, Near)>) {
        let now = Place { at: pose.translation.into(), turn: Quat::from_array(pose.rotation) };
        let parts = match &body.shape {
            Shape::Compound { parts } => parts.as_slice(),
            one => std::slice::from_ref(one),
        };
        for (part, shape) in parts.iter().enumerate() {
            let kept = last.solids.iter().find(|n| n.part == part && *n.id == *id && n.solid.shape == *shape);
            let Some(solid) = kept.map(|n| n.solid.clone()).or_else(|| Solid::new(shape).map(Arc::new)) else { continue };
            let gap = now.out(solid.mid).distance(pins) - solid.reach;
            if gap < radius && solid.depth(now.into(pins)) < AROUND {
                found.push((gap, Near { id: id.into(), part, solid, now, before: now }));
            }
        }
    }

    /// Where the picture shows a body that physics has at `now`.
    fn place(&self, id: &str, now: Place) -> Place {
        let alpha = self.world.alpha.clamp(0., 1.);
        let Some(play) = self.world.state.play.as_ref().filter(|_| alpha < 1.) else { return now };
        if let Some((pose, old)) = play.poses.get(id).zip(play.previous.get(id)) {
            // As `Presentation::sample` blends the actor, to which the body is fixed.
            let (a, b) = (Vec3::from(old.translation), Vec3::from(pose.translation));
            let (p, q) = (Quat::from_array(old.rotation), Quat::from_array(pose.rotation));
            let turn = p.slerp(q, alpha) * q.conjugate();
            return Place { at: a.lerp(b, alpha) + turn * (now.at - b), turn: (turn * now.turn).normalize() };
        }
        let Some(pose) = play.physics.pose(id) else { return now };
        let back = (alpha - 1.) / world::HZ as f32;
        let turn = Quat::from_scaled_axis(Vec3::from(pose.angular_velocity) * back);
        Place { at: now.at + Vec3::from(pose.velocity) * back, turn: (turn * now.turn).normalize() }
    }

    fn ground(&self, pins: Vec3, radius: f32, floors: &[String], meshes: u64, last: &Around) -> Option<Arc<Ground>> {
        let terrain = self.world.terrain.filter(|t| t.has_ground());
        if terrain.is_none() && floors.is_empty() {
            return None;
        }
        let spacing = 2. * radius / (SIDE - 3) as f32;
        let cell = ((vec2(pins.x, pins.z) - radius) / spacing).floor().as_ivec2();
        // A column of faces has the undersides too. What is above the pins is no floor to the cloth.
        let top = ((pins.y + 0.25) / 0.25).ceil() * 0.25;
        let mut key = DefaultHasher::new();
        (spacing.to_bits(), meshes, self.world.state.tick / STALE).hash(&mut key);
        if !floors.is_empty() {
            top.to_bits().hash(&mut key);
        }
        let key = key.finish();
        let old = last.ground.as_ref().filter(|g| g.key == key);
        if let Some(old) = old.filter(|g| g.cell == cell) {
            return Some(old.clone());
        }
        let filter = QueryFilter { terrain: false, ..Default::default() };
        let from = cell.as_vec2() * spacing;
        let heights = std::array::from_fn(|i| {
            // A cloth that moves on takes most of its ground along.
            let at = ivec2((i % SIDE) as i32, (i / SIDE) as i32);
            if let Some(old) = old {
                let there = at + cell - old.cell;
                if there.min_element() >= 0 && there.max_element() < SIDE as i32 {
                    return old.heights[there.y as usize * SIDE + there.x as usize];
                }
            }
            let (x, z) = (from.x + (i % SIDE) as f32 * spacing, from.y + (i / SIDE) as f32 * spacing);
            let mut height = terrain.filter(|t| !t.hole(x, z)).and_then(|t| t.ground(x, z)).unwrap_or(NONE);
            if let Some(index) = self.index().filter(|_| !floors.is_empty()) {
                index.vertical_faces(x, z, &filter, |id, at, normal| {
                    if normal[1] > 0.2 && at[1] <= top && floors.binary_search_by(|f| f.as_str().cmp(id)).is_ok() {
                        height = height.max(at[1]);
                    }
                });
            }
            height
        });
        Some(Arc::new(Ground { key, cell, from, spacing, heights }))
    }
}

/// Nothing around, for tests.
#[cfg(test)]
pub(super) fn nothing<'a>() -> Surroundings<'a> {
    static STATE: std::sync::LazyLock<world::State> =
        std::sync::LazyLock::new(|| world::State { tick: 0, limit: 0, seed: 0, player: 0, result: None, play: None, orders: 0 });
    Surroundings { state: &STATE, alpha: 1., terrain: None, owners: &|_| [None; 2], bones: &|_, _, _, _| None }
}
