//! Discrete, deterministic segmentation. A projection follows connected,
//! consistently wound faces within a normal cone. Positive-area collisions
//! in the projected plane split folds and self-overlapping charts.
use super::*;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Copy)]
struct Plane {
    origin: Vec3,
    u: Vec3,
    v: Vec3,
}
impl Plane {
    fn new(origin: Vec3, n: Vec3, box_mode: bool) -> Self {
        let n = if box_mode {
            let i = n.abs().max_element();
            if n.x.abs() == i {
                Vec3::X * n.x.signum()
            } else if n.y.abs() == i {
                Vec3::Y * n.y.signum()
            } else {
                Vec3::Z * n.z.signum()
            }
        } else {
            n
        };
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);
        Self { origin, u, v }
    }
    fn project(self, p: Vec3) -> Vec2 {
        let q = p - self.origin;
        Vec2::new(q.dot(self.u), q.dot(self.v))
    }
    fn rotate(self, x: Vec2) -> Self {
        Self {
            u: self.u * x.x + self.v * x.y,
            v: self.v * x.x - self.u * x.y,
            origin: self.origin,
        }
    }
}

pub(super) struct Chart {
    pub part: usize,
    pub faces: Vec<usize>,
    plane: Plane,
    lo: Vec2,
    pub size: Vec2,
    pub area: f64,
    pub projected: f64,
    pub density: f32,
    pub rescue: bool,
}
impl Chart {
    pub fn local(&self, q: Vec3) -> Vec2 {
        (self.plane.project(q) - self.lo) * self.density
    }
    fn align(&mut self, g: &Part) {
        let points = self
            .faces
            .iter()
            .flat_map(|&f| g.faces[f].points(g))
            .map(|q| self.plane.project(q))
            .collect::<Vec<_>>();
        let mut best = f32::INFINITY;
        let mut direction = Vec2::X;
        // Minimise the packed rectangle without a sample-dependent random
        // rotation. For small charts include every polygon edge as a candidate.
        let mut try_axis = |axis: Vec2| {
            if axis.length_squared() < 0.9 {
                return;
            }
            let mut lo = Vec2::splat(f32::MAX);
            let mut hi = -lo;
            for p in &points {
                let q = Vec2::new(p.dot(axis), axis.perp_dot(*p));
                lo = lo.min(q);
                hi = hi.max(q);
            }
            let size = hi - lo;
            let area = size.x * size.y;
            if area < best * (1. - 1e-5) {
                best = area;
                direction = axis;
            }
        };
        try_axis(Vec2::X);
        if points.len() <= 24 {
            for t in points.chunks_exact(3) {
                for k in 0..3 {
                    try_axis((t[(k + 1) % 3] - t[k]).normalize_or_zero());
                }
            }
        } else {
            for i in 1..18 {
                try_axis(Vec2::from_angle(i as f32 * art::FRAC_PI_2 / 18.));
            }
        }
        self.plane = self.plane.rotate(direction);
        let mut lo = Vec2::splat(f32::MAX);
        let mut hi = -lo;
        for &f in &self.faces {
            for q in g.faces[f].points(g) {
                let uv = self.plane.project(q);
                lo = lo.min(uv);
                hi = hi.max(uv);
            }
        }
        self.lo = lo;
        self.size = hi - lo;
    }
}
struct Face {
    corners: [u32; 3],
    neighbors: [usize; 3],
    n: Vec3,
    area: f32,
    rescue: bool,
}
impl Face {
    fn points(&self, g: &Part) -> [Vec3; 3] {
        self.corners.map(|i| g.points[i as usize])
    }
}
pub(super) struct Part {
    pub points: Vec<Vec3>,
    faces: Vec<Face>,
}
impl Part {
    pub fn points(&self, index: usize) -> [Vec3; 3] {
        self.faces[index].points(self)
    }
    pub fn new(p: &RawPiece, xf: Mat4, pose: &Pose) -> Result<Self> {
        let meta = Piece {
            node: p.node,
            skin: p.skin,
            ..Default::default()
        };
        let points = p
            .vertices
            .iter()
            .enumerate()
            .map(|(i, v)| model_point(xf, &meta, pose, v, p.position(i, pose)))
            .collect::<Vec<_>>();
        let mut ids = HashMap::new();
        let corners = points
            .iter()
            .map(|point| {
                let key = point
                    .to_array()
                    .map(|x| if x == 0. { 0 } else { x.to_bits() });
                let id = ids.len() as u32;
                *ids.entry(key).or_insert(id)
            })
            .collect::<Vec<_>>();
        let mut faces = Vec::with_capacity(p.indices.len() / 3);
        let mut edges = HashMap::new();
        for (i, t) in p.indices.chunks_exact(3).enumerate() {
            let indices = [t[0], t[1], t[2]];
            let [a, b, c] = indices.map(|i| points[i as usize]);
            let n = (b - a).cross(c - a);
            let area = n.length() * 0.5;
            ensure!(
                area.is_finite() && area > 1e-16,
                "degenerate face in bind pose. Run topology repair or increase fitted dimensions"
            );
            faces.push(Face {
                corners: indices,
                neighbors: [usize::MAX; 3],
                n: n.normalize(),
                area,
                rescue: false,
            });
            for k in 0..3 {
                let a = corners[t[k] as usize];
                let b = corners[t[(k + 1) % 3] as usize];
                let item = edges
                    .entry([a.min(b), a.max(b)])
                    .or_insert([(usize::MAX, 0, false); 2]);
                let current = (i, k, a < b);
                if item[0].0 == usize::MAX {
                    item[0] = current;
                } else if item[1].0 == usize::MAX {
                    item[1] = current;
                } else {
                    item[1].2 = item[0].2;
                }
            }
        }
        for [(a, ka, dir), (b, kb, other)] in edges.into_values() {
            if b != usize::MAX && dir != other {
                faces[a].neighbors[ka] = b;
                faces[b].neighbors[kb] = a;
            }
        }
        Ok(Self { points, faces })
    }
    pub fn collect(&self, part: usize, opts: &Options, charts: &mut Vec<Chart>) -> Result<()> {
        let mut ranking = (0..self.faces.len()).collect::<Vec<_>>();
        ranking.sort_unstable_by(|&i, &j| {
            self.faces[j]
                .area
                .total_cmp(&self.faces[i].area)
                .then(i.cmp(&j))
        });
        let step = (self.faces.iter().map(|v| v.area as f64).sum::<f64>() / self.faces.len() as f64)
            .sqrt() as f32;
        let mut owner = vec![usize::MAX; self.faces.len()];
        let mut tried = owner.clone();
        let slope = opts.max_angle.to_radians().cos();
        let box_mode = opts.mode == "box";
        for start in ranking {
            if owner[start] != usize::MAX {
                continue;
            }
            ensure!(
                charts.len() < MAX_CHARTS,
                "too many disconnected charts. Repair topology or simplify before UV unwrapping"
            );
            let id = charts.len();
            let seed = &self.faces[start];
            let plane = Plane::new(seed.points(self)[0], seed.n, box_mode);
            let normal = plane.u.cross(plane.v);
            let mut chart = Chart {
                part,
                faces: vec![],
                plane,
                lo: Vec2::ZERO,
                size: Vec2::ZERO,
                area: 0.,
                projected: 0.,
                density: 1.,
                rescue: seed.rescue,
            };
            if seed.rescue {
                chart.faces.push(start);
                chart.area = seed.area as f64;
                owner[start] = id;
                charts.push(chart);
                continue;
            }
            let mut queue = VecDeque::from([start]);
            tried[start] = id;
            let mut obstacles = OverlapGrid::new(step);
            while let Some(i) = queue.pop_front() {
                let face = &self.faces[i];
                if face.rescue {
                    continue;
                }
                if i != start && (normal.dot(face.n) < slope || seed.n.dot(face.n) < slope) {
                    continue;
                }
                if box_mode && i != start {
                    let other = Plane::new(Vec3::ZERO, face.n, true);
                    if normal.dot(other.u.cross(other.v)) < 0.95 {
                        continue;
                    }
                }
                let tri = face.points(self).map(|p| plane.project(p));
                let area = (tri[1] - tri[0]).perp_dot(tri[2] - tri[0]) * 0.5;
                if area <= 0. || !obstacles.accept(tri) {
                    continue;
                }
                owner[i] = id;
                chart.faces.push(i);
                chart.area += face.area as f64;
                chart.projected += area as f64;
                for j in face.neighbors {
                    if j != usize::MAX && owner[j] == usize::MAX && tried[j] != id {
                        tried[j] = id;
                        queue.push_back(j);
                    }
                }
            }
            if chart.faces.is_empty() {
                chart.rescue = true;
                chart.faces.push(start);
                chart.area = seed.area as f64;
                owner[start] = id;
            } else {
                chart.align(self);
            }
            charts.push(chart);
        }
        Ok(())
    }
}

/// A sparse broad phase keeps flat, highly tessellated meshes near-linear.
/// Limit the work for one unusually broad candidate by starting a new chart.
struct OverlapGrid {
    cells: HashMap<[i32; 2], Vec<usize>>,
    objects: Vec<([Vec2; 3], usize)>,
    wide: Vec<usize>,
    stamp: usize,
    inverse: f32,
}
impl OverlapGrid {
    fn new(step: f32) -> Self {
        Self {
            cells: HashMap::new(),
            objects: vec![],
            wide: vec![],
            stamp: 0,
            inverse: 0.5 / step.max(1e-12),
        }
    }
    fn accept(&mut self, tri: [Vec2; 3]) -> bool {
        let [a, b, c] = tri;
        let lo = (a.min(b).min(c) * self.inverse).floor().as_ivec2();
        let hi = (a.max(b).max(c) * self.inverse).floor().as_ivec2();
        let broad = (i64::from(hi.x) - i64::from(lo.x) + 1)
            .saturating_mul(i64::from(hi.y) - i64::from(lo.y) + 1)
            > 128;
        self.stamp += 1;
        let count = self.objects.len();
        let mut tests = 0;
        let mut collision = |i: usize| {
            let (other, stamp) = &mut self.objects[i];
            if *stamp == self.stamp {
                return false;
            }
            *stamp = self.stamp;
            tests += 1;
            tests > 2048 || intersect(tri, *other)
        };
        if broad {
            if (0..count).any(&mut collision) {
                return false;
            }
        } else {
            if self.wide.iter().copied().any(&mut collision) {
                return false;
            }
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    if let Some(ids) = self.cells.get(&[x, y]) {
                        if ids.iter().copied().any(&mut collision) {
                            return false;
                        }
                    }
                }
            }
        }
        let id = self.objects.len();
        self.objects.push((tri, 0));
        if broad {
            self.wide.push(id);
        } else {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    self.cells.entry([x, y]).or_default().push(id);
                }
            }
        }
        true
    }
}

pub fn intersect(a: [Vec2; 3], b: [Vec2; 3]) -> bool {
    // Strict interior test. A shared edge or corner is legal. f64 predicates
    // keep a reversed common edge exact for coordinates supplied as f32.
    fn separated(a: [Vec2; 3], b: [Vec2; 3]) -> bool {
        let [p, q, r] = a;
        let sign = (q.as_dvec2() - p.as_dvec2())
            .perp_dot(r.as_dvec2() - p.as_dvec2())
            .signum();
        (0..3).any(|k| {
            let start = a[k].as_dvec2();
            let e = a[(k + 1) % 3].as_dvec2() - start;
            b.iter()
                .all(|v| e.perp_dot(v.as_dvec2() - start) * sign <= 0.)
        })
    }
    !separated(a, b) && !separated(b, a)
}

/// Large coordinates plus very thin triangles can change orientation when
/// rounded to packed f32 UVs. Isolate those faces in a reserved one-texel
/// chart. Repeat the test after packing because the global density can shift.
pub(super) fn unstable(parts: &mut [Part], charts: &[Chart], layout: &pack::Layout) -> usize {
    let mut marked = 0;
    for (i, c) in charts.iter().enumerate() {
        if c.rescue {
            continue;
        }
        let p = &mut parts[c.part];
        let step = (c.projected / c.faces.len() as f64).sqrt() as f32 * layout.scale * c.density;
        let mut occupied = OverlapGrid::new(step);
        for &f in &c.faces {
            let tri = layout.texels(i, c, p.points(f));
            let [a, b, d] = tri.map(|q| q.as_dvec2());
            let area = (b - a).perp_dot(d - a);
            let length = (b - a).length().max((d - a).length()).max((d - b).length());
            if area <= length * 0.00012 || !occupied.accept(tri) {
                p.faces[f].rescue = true;
                marked += 1;
            }
        }
    }
    marked
}
