//! Shared narrow phase for dynamics, sensors and agent queries. A contact's
//! signed gap is positive when separated. Its normal points from b to a, its
//! point is halfway between the two witness points.
use super::solver_types::SLOP;
use super::*;

#[path = "planar/geometry.rs"]
mod flat;
#[path = "polygons.rs"]
mod polygons;
#[path = "solid.rs"]
mod solid;
#[path = "compound.rs"]
mod compound;
#[path = "support.rs"]
mod support;
pub(super) use solid::part_gap;
#[path = "surface.rs"]
pub(super) mod surface;
use polygons::{Obb, Poly};

const EPS: f64 = 1e-10;
pub(super) const CAST_EPS: f64 = 1e-7;

#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub min: V,
    pub max: V,
}

impl Bounds {
    fn point(p: V) -> Self {
        Self { min: p, max: p }
    }
    fn with(mut self, p: V) -> Self {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
        self
    }
    fn transform(self, q: Q, position: V) -> Self {
        let center = position + q * ((self.min + self.max) * 0.5);
        let half = (self.max - self.min) * 0.5;
        let extent =
            (q * V::X).abs() * half.x + (q * V::Y).abs() * half.y + (q * V::Z).abs() * half.z;
        Self {
            min: center - extent,
            max: center + extent,
        }
    }
    pub fn translated(self, d: V) -> Self {
        Self {
            min: self.min + d,
            max: self.max + d,
        }
    }
    pub fn union(self, other: Self) -> Self {
        self.with(other.min).with(other.max)
    }
    pub fn grow(self, pad: f64) -> Self {
        Self {
            min: self.min - V::splat(pad),
            max: self.max + V::splat(pad),
        }
    }
    pub fn contains(self, other: Self) -> bool {
        self.min.cmple(other.min).all() && self.max.cmpge(other.max).all()
    }
    pub fn intersects(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && self.max.cmpge(other.min).all()
    }
}

/// The same barycentric test for a single column and a patch of them.
struct FloorFace {
    a: V,
    u: V,
    v: V,
    n: V,
}

impl FloorFace {
    fn new([a, b, c]: [V; 3]) -> Option<Self> {
        let u = b - a;
        let v = c - a;
        let n = u.cross(v);
        (n.y.abs() >= 1e-14).then_some(Self { a, u, v, n })
    }

    fn sample(&self, at: V) -> Option<(V, V)> {
        let Self { a, u, v, n } = *self;
        let x = (at - a).cross(v).y / n.y;
        let y = u.cross(at - a).y / n.y;
        if x >= -EPS && y >= -EPS && x + y <= 1. + EPS {
            let point = a + u * x + v * y;
            Some((dvec3(at.x, point.y, at.z), (n * n.y.signum()).normalize()))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Collider<'a> {
    pub shape: &'a Shape,
    pub tree: Option<&'a mesh::MeshTree>,
    pub hull: Option<&'a convex::Hull>,
    pub p: V,
    pub q: Q,
}

impl<'a> Collider<'a> {
    pub fn from_entry(e: &'a Entry) -> Self {
        Self {
            shape: &e.body.shape,
            tree: e.body.tree(),
            hull: e.body.hull(),
            p: vec(e.pose.translation),
            q: quat(e.pose.rotation),
        }
    }
    pub fn bounds_in(self, plane: Option<Plane>) -> Bounds {
        match plane {
            Some(p) => flat::bounds(self, p),
            None => self.bounds(),
        }
    }
    pub fn bounds(self) -> Bounds {
        match self.shape {
            Shape::Compound { parts } => {
                let mut points=self.shape.indexed_parts().flat_map(|(v,_)|v).map(|&p|self.p+self.q*vec(p));
                let mut bounds=points.next().map(|first|points.fold(Bounds::point(first),Bounds::with));
                for f in parts.iter().filter_map(Shape::frustum) {
                    let (min,max)=f.placed(self.q,self.p).bounds();
                    let b=Bounds{min,max};
                    bounds=Some(bounds.map_or(b,|old|old.union(b)));
                }
                bounds.expect("validated compound parts")
            }
            Shape::Cylinder { .. } | Shape::Cone { .. } => {
                let (min, max) = self.frustum().bounds();
                Bounds { min, max }
            }
            Shape::Convex { vertices, .. } => {
                let transform = |v| self.p + self.q * vec(v);
                vertices[1..].iter().fold(Bounds::point(transform(vertices[0])), |b,&v| b.with(transform(v)))
            }
            Shape::Mesh { .. } => self
                .tree
                .expect("validated mesh index")
                .bounds()
                .transform(self.q, self.p),
            Shape::Sphere { radius } => Bounds::point(self.p).grow(f64::from(*radius)),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let v = self.q * V::Y * f64::from(*half_height);
                Bounds::point(self.p - v)
                    .with(self.p + v)
                    .grow(f64::from(*radius))
            }
            Shape::Box { half_extents } => {
                let h = vec(*half_extents);
                let extent = (self.q * V::X).abs() * h.x
                    + (self.q * V::Y).abs() * h.y
                    + (self.q * V::Z).abs() * h.z;
                Bounds {
                    min: self.p - extent,
                    max: self.p + extent,
                }
            }
        }
    }
    pub(super) fn angular_radius(self) -> f64 {
        match self.shape {
            Shape::Compound { parts } => parts.iter().filter_map(Shape::frustum).map(|f|f.radius())
                .fold(self.shape.indexed_parts().flat_map(|(v,_)|v)
                    .map(|&p|vec(p).length_squared()).fold(0.,f64::max).sqrt(),f64::max),
            Shape::Cylinder { .. } | Shape::Cone { .. } => {
                self.shape.frustum().expect("solid of revolution").radius()
            }
            Shape::Convex { vertices,.. } => vertices.iter().map(|&v|vec(v).length_squared()).fold(0.,f64::max).sqrt(),
            Shape::Box { half_extents } => vec(*half_extents).length(),
            Shape::Capsule { half_height, .. } => f64::from(*half_height),
            _ => 0.,
        }
    }
    /// Bound how far the extreme points can travel under the given rotation.
    /// Pure axial spin does not move the spine of a capsule.
    fn angular_travel(self, w: V) -> f64 {
        if w == V::ZERO {
            return 0.;
        }
        match self.shape {
            Shape::Compound { parts } => {
                let axis=self.q.conjugate()*w;
                parts.iter().filter_map(Shape::frustum).map(|f|f.turning(axis))
                    .fold(self.shape.indexed_parts().flat_map(|(v,_)|v)
                        .map(|&p|axis.cross(vec(p)).length_squared()).fold(0.,f64::max).sqrt(),f64::max)
            }
            Shape::Cylinder { .. } | Shape::Cone { .. } => self
                .shape
                .frustum()
                .expect("solid of revolution")
                .turning(self.q.conjugate() * w),
            Shape::Convex {vertices,..} => {
                let axis=self.q.conjugate()*w;
                vertices.iter().map(|&v|axis.cross(vec(v)).length_squared()).fold(0.,f64::max).sqrt()
            }
            Shape::Capsule { half_height, .. } => {
                f64::from(*half_height) * w.cross(self.q * V::Y).length()
            }
            Shape::Box { half_extents } => {
                let h = vec(*half_extents);
                let axis = self.q.conjugate() * w;
                let mut speed2 = 0f64;
                for y in [h.y, -h.y] {
                    for z in [h.z, -h.z] {
                        speed2 = speed2.max(axis.cross(dvec3(h.x, y, z)).length_squared());
                    }
                }
                speed2.sqrt()
            }
            _ => 0.,
        }
    }
    pub fn moved(self, d: V, w: V, t: f64) -> Self {
        let q = if w == V::ZERO {
            self.q
        } else {
            (Q::from_scaled_axis(w * t) * self.q).normalize()
        };
        Self {
            p: self.p + d * t,
            q,
            ..self
        }
    }
    pub fn swept_bounds(self, d: V, w: V) -> Bounds {
        let b = self.bounds();
        let swept = b.union(b.translated(d));
        if w == V::ZERO {
            swept
        } else if let (Shape::Mesh { .. }, Some(tree)) = (self.shape, self.tree) {
            // Only a kinematic mesh turns. No vertex moves further than this.
            swept.grow((w.length() * tree.radius).min(2. * tree.radius))
        } else {
            swept.grow(self.angular_travel(w).min(2. * self.angular_radius()))
        }
    }
    /// The world-space cylinder or cone of this collider.
    fn frustum(self) -> curved::Frustum {
        self.shape
            .frustum()
            .expect("solid of revolution")
            .placed(self.q, self.p)
    }
    fn primitive(self) -> Primitive<'a> {
        match self.shape {
            Shape::Sphere { radius } => Primitive::Round(Round {
                a: self.p,
                b: self.p,
                r: f64::from(*radius),
            }),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let h = self.q * V::Y * f64::from(*half_height);
                Primitive::Round(Round {
                    a: self.p - h,
                    b: self.p + h,
                    r: f64::from(*radius),
                })
            }
            Shape::Box { half_extents } => {
                Primitive::Poly(Poly::Box(Obb::new(self.p, self.q, vec(*half_extents))))
            }
            Shape::Convex { .. } => Primitive::Hull(self),
            Shape::Cylinder { .. } | Shape::Cone { .. } => Primitive::Curved(self.frustum()),
            Shape::Compound { .. } => unreachable!("sets are split into convex parts"),
            Shape::Mesh { .. } => unreachable!("meshes are split into triangles"),
        }
    }
    /// All distinct support surfaces under a vertical line can belong to
    /// one collision mesh or a stack of convex parts. Ordinary ray queries return only
    /// the closest hit per body, so use the same triangle BVH for baking.
    pub(super) fn vertical(self, bounds: Bounds, mut visit: impl FnMut(V, V)) {
        if matches!(self.shape, Shape::Compound { .. }) {
            return compound::vertical(self, bounds, visit);
        }
        let at = (bounds.min + bounds.max) * 0.5;
        self.triangles(bounds, |primitive| {
            if let Primitive::Poly(Poly::Tri(tri)) = primitive
                && let Some(face) = FloorFace::new(tri)
                && let Some((point, normal)) = face.sample(at)
            {
                visit(point, normal);
            }
        })
    }

    /// A patch of cloth sends many nearby columns through the same few
    /// leaves. Walk each leaf once per packet and place its triangles once.
    /// Keep both the local leaf test and the world triangle test for each
    /// column, including on rotated meshes and along shared edges.
    pub(super) fn mesh_columns(
        self,
        mut lines: impl Iterator<Item = (usize, Bounds)>,
        mut visit: impl FnMut(usize, V, V),
    ) {
        let Shape::Mesh { vertices, triangles } = self.shape else { return };
        let tree = self.tree.expect("validated mesh index");
        let inv = self.q.conjugate();
        let origin = -(inv * self.p);
        // Keep packets bounded even for a stack of thousands of coincident
        // faces. Finish unusually deep columns one by one without buffering.
        const MAX_HITS: usize = 256;
        let mut columns = Vec::with_capacity(32);
        let mut hits = Vec::with_capacity(32);
        loop {
            columns.clear();
            for (index, line) in lines.by_ref().take(32) {
                let local = line.transform(inv, origin).grow(CAST_EPS);
                columns.push((index, line, local, (line.min + line.max) * 0.5));
            }
            let Some(region) = columns.iter().map(|c| c.2).reduce(Bounds::union) else { return };
            tree.walk_leaves(
                |bounds| bounds.intersects(region) && columns.iter().any(|c| c.2.intersects(bounds)),
                |leaf, base, run| {
                    let mut mask = 0u32;
                    for (i, column) in columns.iter().enumerate() {
                        if column.2.intersects(leaf) {
                            mask |= 1 << i;
                        }
                    }
                    for &index in run {
                        if hits.len() >= MAX_HITS {
                            break;
                        }
                        let tri = triangles[base + index as usize]
                            .map(|i| self.p + self.q * vec(vertices[usize::from(i)]));
                        let bounds = Bounds::point(tri[0]).with(tri[1]).with(tri[2]);
                        let Some(face) = FloorFace::new(tri) else { continue };
                        let mut active = mask;
                        while active != 0 {
                            let (k, line, _, at) = columns[active.trailing_zeros() as usize];
                            active &= active - 1;
                            if bounds.intersects(line) && let Some((p, n)) = face.sample(at) {
                                hits.push((k, p, n));
                            }
                        }
                    }
                },
            );
            if hits.len() >= MAX_HITS {
                hits.clear();
                for &(k, line, ..) in &columns {
                    self.vertical(line, |p, n| visit(k, p, n));
                }
                continue;
            }
            // Stable, so all surfaces of each column keep their BVH order.
            hits.sort_by_key(|hit| hit.0);
            for (k, p, n) in hits.drain(..) {
                visit(k, p, n);
            }
        }
    }

    fn triangles(self, filter: Bounds, mut visit: impl FnMut(Primitive)) {
        self.triangles_indexed(filter, |_, tri| visit(tri));
    }
    fn triangles_indexed(self, filter: Bounds, mut visit: impl FnMut(usize, Primitive)) {
        self.visit_mesh_triangles(filter, |index, _, _, world| {
            visit(index, Primitive::Poly(Poly::Tri(world)));
        });
    }
    fn visit_mesh_triangles(
        self,
        filter: Bounds,
        mut visit: impl FnMut(usize, [u16; 3], [V; 3], [V; 3]),
    ) {
        if let Shape::Mesh {
            vertices,
            triangles,
        } = self.shape
        {
            let inv = self.q.conjugate();
            let local = filter.transform(inv, -(inv * self.p)).grow(CAST_EPS);
            let tree = self.tree.expect("validated mesh index");
            tree.visit(local, &mut |index| {
                let verts = triangles[index];
                let tri_local = verts.map(|i| vec(vertices[usize::from(i)]));
                let tri_world = tri_local.map(|v| self.p + self.q * v);
                if Bounds::point(tri_world[0])
                    .with(tri_world[1])
                    .with(tri_world[2])
                    .intersects(filter)
                {
                    visit(index, verts, tri_local, tri_world);
                }
            });
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Contact {
    pub p: V,
    pub n: V,
    pub gap: f64,
}
impl Contact {
    pub fn flipped(self) -> Self {
        Self { n: -self.n, ..self }
    }
    pub fn on_b(self) -> V {
        self.p - self.n * (0.5 * self.gap)
    }
}

/// Target sub-feature hit by a query (mesh triangle and/or compound part).
/// Uses `u32::MAX` as sentinel so `Feature` stays 8 bytes and `Copy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Feature {
    part_a: u32,
    triangle_a: u32,
    part: u32,
    triangle: u32,
}
impl Default for Feature {
    fn default() -> Self {
        Self::NONE
    }
}
impl Feature {
    pub const NONE: Self = Self {
        part_a: u32::MAX,
        triangle_a: u32::MAX,
        part: u32::MAX,
        triangle: u32::MAX,
    };
    pub fn with_triangle_a(mut self, index: usize) -> Self {
        self.triangle_a = index as u32;
        self
    }
    pub fn with_part_a(mut self, index: usize) -> Self {
        self.part_a = index as u32;
        self
    }
    pub fn with_triangle(mut self, index: usize) -> Self {
        self.triangle = index as u32;
        self
    }
    pub fn with_part(mut self, index: usize) -> Self {
        self.part = index as u32;
        self
    }
    pub fn triangle_a(self) -> Option<u32> {
        (self.triangle_a != u32::MAX).then_some(self.triangle_a)
    }
    pub fn part_a(self) -> Option<u32> {
        (self.part_a != u32::MAX).then_some(self.part_a)
    }
    pub fn triangle(self) -> Option<u32> {
        (self.triangle != u32::MAX).then_some(self.triangle)
    }
    pub fn part(self) -> Option<u32> {
        (self.part != u32::MAX).then_some(self.part)
    }
    /// Deterministically pack `(part, triangle, slot)` into a stable 64-bit
    /// warm-start feature key:
    /// - bits 40..64 (24 bits): compound part (`0` = none, `part + 1` = present)
    /// - bits  8..40 (32 bits): mesh triangle (`0` = none, `triangle + 1` = present)
    /// - bits  0..8  ( 8 bits): contact slot within the manifold (`0..=255`)
    #[allow(dead_code)]
    pub(super) fn key(self, slot: u8) -> u64 {
        let part = self
            .part()
            .map_or(0u64, |p| (u64::from(p) + 1).min(0x00FF_FFFF));
        let tri = self.triangle().map_or(0u64, |t| u64::from(t) + 1);
        (part << 40) | (tri << 8) | u64::from(slot)
    }
}

/// Keep non-redundant witnesses spanning the contact patch. In particular two
/// triangles sharing an edge must not apply the same constraint twice.
#[derive(Clone, Copy, Default)]
pub(super) struct Patch {
    data: [Contact; 4],
    features: [Feature; 4],
    count: usize,
}
impl Patch {
    pub fn contacts(&self) -> &[Contact] {
        &self.data[..self.count]
    }
    pub fn features(&self) -> &[Feature] {
        &self.features[..self.count]
    }
    pub fn deepest(&self) -> Option<Contact> {
        self.contacts()
            .iter()
            .copied()
            .min_by(|a, b| a.gap.total_cmp(&b.gap))
    }
    pub fn deepest_feature(&self) -> Option<(Contact, Feature)> {
        self.contacts()
            .iter()
            .copied()
            .zip(self.features().iter().copied())
            .min_by(|(a, _), (b, _)| a.gap.total_cmp(&b.gap))
    }
    fn add(&mut self, c: Contact) {
        self.add_feature(c, Feature::NONE);
    }
    /// Add the middle of a face whose corners may already fill the patch. Ground
    /// that bulges by more than `slack` under it carries the shape there, so the
    /// corner farthest from the ground makes room. Otherwise the corners do.
    pub(super) fn add_middle(&mut self, c: Contact, slack: f64) {
        if self.count < self.data.len() {
            return self.add(c);
        }
        if self.data.iter().map(|v| v.gap).sum::<f64>() * 0.25 - c.gap > slack {
            let far = (0..4)
                .max_by(|&a, &b| self.data[a].gap.total_cmp(&self.data[b].gap))
                .unwrap_or(0);
            self.data[far] = c;
            self.features[far] = Feature::NONE;
        }
    }
    pub(super) fn add_feature(&mut self, c: Contact, feature: Feature) {
        for (old, old_f) in self.data[..self.count]
            .iter_mut()
            .zip(&mut self.features[..self.count])
        {
            if old.p.distance_squared(c.p) < 1e-12 && old.n.dot(c.n) > 0.9999 {
                if c.gap < old.gap {
                    *old = c;
                    *old_f = feature;
                }
                return;
            }
        }
        if self.count < self.data.len() {
            self.data[self.count] = c;
            self.features[self.count] = feature;
            self.count += 1;
            return;
        }
        // Preserve the deepest constraint, then maximize patch coverage.
        let mut best = self.data;
        let mut best_features = self.features;
        let score = |pts: [Contact; 4]| {
            let p = pts.map(|c| c.p);
            let deepest = pts.iter().fold(f64::INFINITY, |d, c| d.min(c.gap));
            let area = (p[1] - p[0]).cross(p[3] - p[2]).length_squared()
                + (p[2] - p[0]).cross(p[3] - p[1]).length_squared()
                + (p[3] - p[0]).cross(p[2] - p[1]).length_squared();
            let spread = p
                .iter()
                .map(|&x| p.iter().map(|&y| x.distance_squared(y)).sum::<f64>())
                .sum::<f64>();
            (-deepest, area, spread)
        };
        let mut best_score = score(best);
        for i in 0..4 {
            let mut test = self.data;
            test[i] = c;
            let s = score(test);
            if s > best_score {
                best = test;
                best_features = self.features;
                best_features[i] = feature;
                best_score = s;
            }
        }
        self.data = best;
        self.features = best_features;
    }
}

#[derive(Clone, Copy)]
enum Primitive<'a> {
    Hull(Collider<'a>),
    Round(Round),
    Poly(Poly),
    Curved(curved::Frustum),
}

#[derive(Clone, Copy)]
struct Round {
    a: V,
    b: V,
    r: f64,
}

/// Closest pair of points on finite segments, including either or both
/// degenerating to a point. Parallel overlap is parameterized on segment a.
fn segments(a: V, b: V, c: V, d: V) -> (V, V) {
    let u = b - a;
    let v = d - c;
    let r = a - c;
    let uu = u.length_squared();
    let vv = v.length_squared();
    let uv = u.dot(v);
    let ur = u.dot(r);
    let vr = v.dot(r);
    if uu < EPS * EPS && vv < EPS * EPS {
        return (a, c);
    }
    if uu < EPS * EPS {
        return (a, c + v * (vr / vv).clamp(0., 1.));
    }
    if vv < EPS * EPS {
        return (a + u * (-ur / uu).clamp(0., 1.), c);
    }
    let det = uu * vv - uv * uv;
    let mut s = if det > 1e-14 * uu * vv {
        ((uv * vr - ur * vv) / det).clamp(0., 1.)
    } else {
        0.
    };
    let t = ((uv * s + vr) / vv).clamp(0., 1.);
    s = ((t * uv - ur) / uu).clamp(0., 1.);
    (a + u * s, c + v * t)
}

fn round_round(a: Round, b: Round) -> Contact {
    let (u, v) = segments(a.a, a.b, b.a, b.b);
    let d = u - v;
    let len = d.length();
    let n = if len > EPS {
        d / len
    } else {
        let axis = a.b - a.a;
        let edge = b.b - b.a;
        axis.cross(edge)
            .try_normalize()
            .or_else(|| {
                axis.try_normalize()
                    .or_else(|| edge.try_normalize())
                    .map(|x| x.any_orthonormal_vector())
            })
            .unwrap_or(V::X)
    };
    Contact {
        p: (u + v + n * (b.r - a.r)) * 0.5,
        n,
        gap: len - a.r - b.r,
    }
}

/// Exact distance from a segment to a local AABB. Between consecutive slab
/// crossings the squared distance is quadratic, so endpoints and its stationary
/// point suffice. This avoids an iteration-count dependent grazing test.
fn segment_box(a: V, b: V, h: V) -> (V, V) {
    let u = b - a;
    // Squared distance to a convex box is convex along the segment.
    // If already increasing at the first endpoint, that is the nearest
    // point. A sphere's zero-length spine needs no cuts or sort either.
    let clamped = a.clamp(-h, h);
    if a == b || a == clamped || u.dot(a - clamped) > EPS {
        return (a, clamped);
    }
    let mut cuts = [0.; 8];
    cuts[1] = 1.;
    let mut count = 2;
    for i in 0..3 {
        if u[i].abs() > EPS {
            for edge in [-h[i], h[i]] {
                let t = (edge - a[i]) / u[i];
                if t > 0. && t < 1. {
                    cuts[count] = t;
                    count += 1;
                }
            }
        }
    }
    cuts[..count].sort_unstable_by(f64::total_cmp);
    let mut best = (a, clamped);
    let mut d2 = best.0.distance_squared(best.1);
    for range in cuts[..count].windows(2) {
        let (lo, hi) = (range[0], range[1]);
        let mid = (lo + hi) * 0.5;
        let m = a + u * mid;
        let mut linear = 0.;
        let mut quadratic = 0.;
        for i in 0..3 {
            if m[i].abs() > h[i] {
                linear += u[i] * (a[i] - m[i].signum() * h[i]);
                quadratic += u[i] * u[i];
            }
        }
        let t = if quadratic > EPS * EPS {
            (-linear / quadratic).clamp(lo, hi)
        } else {
            mid
        };
        let p = a + u * t;
        let q = p.clamp(-h, h);
        let dist = p.distance_squared(q);
        if dist < d2 {
            d2 = dist;
            best = (p, q);
        }
    }
    best
}

fn round_box(round: Round, obb: Obb) -> Contact {
    let a = obb.local(round.a);
    let b = if round.a == round.b { a } else { obb.local(round.b) };
    let h = obb.half;
    let (u, v) = segment_box(a, b, h);
    let d = u - v;
    let len = d.length();
    let (n, gap, point) = if len > EPS {
        let n = d / len;
        (n, len - round.r, (u + v - n * round.r) * 0.5)
    } else {
        // The segment itself enters the box. The minimum translation axis is
        // a box face normal or the cross product of the segment and an edge.
        let delta = b - a;
        let mut axis = V::X;
        let mut gap = f64::NEG_INFINITY;
        for base in [V::X, V::Y, V::Z] {
            for n in [base, base.cross(delta)] {
                if n.length_squared() < EPS * EPS {
                    continue;
                }
                let n = n.normalize();
                let n = if n.dot(a + b) < 0. { -n } else { n };
                let separation = n.dot(a).min(n.dot(b)) - h.dot(n.abs()) - round.r;
                if separation > gap {
                    gap = separation;
                    axis = n;
                }
            }
        }
        // Translate out along the chosen axis to recover the face witness.
        let offset = axis * (-gap + CAST_EPS);
        let (u, v) = segment_box(a + offset, b + offset, h);
        (axis, gap, (u - offset + v - axis * round.r) * 0.5)
    };
    Contact {
        p: obb.world(point),
        n: obb.vector(n),
        gap,
    }
}

fn round_triangle_closest(round: Round, tri: [V; 3]) -> (V, V, f64, V, f64, f64) {
    let [a, b, c] = tri;
    let plane = (b - a).cross(c - a).normalize();
    let d0 = plane.dot(round.a - a);
    let d1 = plane.dot(round.b - a);
    let mut pair = (round.a, a);
    let mut d2 = f64::INFINITY;
    let edges = [(a, b), (b, c), (c, a)];
    let mut test = |p: V, q: V| {
        let dist = p.distance_squared(q);
        if dist < d2 {
            pair = (p, q);
            d2 = dist;
        }
    };
    for (p, q) in edges {
        let (u, v) = segments(round.a, round.b, p, q);
        test(u, v)
    }
    let inside = |v: V| {
        edges
            .iter()
            .all(|&(p, q)| (q - p).cross(v - p).dot(plane) >= -EPS)
    };
    for (u, d) in [(round.a, d0), (round.b, d1)] {
        let v = u - plane * d;
        if inside(v) {
            test(u, v);
        }
    }
    if d0 * d1 < 0. {
        let p = round.a + (round.b - round.a) * (d0 / (d0 - d1));
        if inside(p) {
            test(p, p);
        }
    }
    (pair.0, pair.1, d2, plane, d0, d1)
}

fn round_triangle(round: Round, tri: [V; 3]) -> Contact {
    let (u, q, d2, plane, d0, d1) = round_triangle_closest(round, tri);
    if d2 > EPS * EPS {
        let len = d2.sqrt();
        let n = (u - q) / len;
        Contact {
            n,
            gap: len - round.r,
            p: (u + q - n * round.r) * 0.5,
        }
    } else {
        let n = if d0 + d1 < 0. { -plane } else { plane };
        let gap = n.dot(round.a - tri[0]).min(n.dot(round.b - tri[0])) - round.r;
        Contact {
            n,
            p: q + n * (gap * 0.5),
            gap,
        }
    }
}

struct MeshFilter<'a> {
    tree: &'a mesh::MeshTree,
    p: V,
    q: Q,
    inv_q: Q,
}

impl<'a> MeshFilter<'a> {
    fn new(mesh: Collider<'a>) -> Self {
        Self {
            tree: mesh.tree.expect("validated mesh index"),
            p: mesh.p,
            q: mesh.q,
            inv_q: mesh.q.conjugate(),
        }
    }
    fn filter(
        &self,
        tri_idx: usize,
        tri_verts: [u16; 3],
        tri_local: [V; 3],
        q_world: V,
        n_world: V,
        ref_world: V,
    ) -> Option<V> {
        let q_local = self.inv_q * (q_world - self.p);
        let n_local = self.inv_q * n_world;
        let ref_local = self.inv_q * (ref_world - self.p);
        self.tree
            .filter_normal(tri_idx, tri_verts, tri_local, q_local, n_local, ref_local)
            .map(|n| (self.q * n).normalize())
    }
}

fn round_mesh_triangle(
    round: Round,
    tri_world: [V; 3],
    tri_idx: usize,
    tri_verts: [u16; 3],
    tri_local: [V; 3],
    mesh: &MeshFilter<'_>,
) -> Contact {
    let (u, q, d2, plane, d0, d1) = round_triangle_closest(round, tri_world);
    if d2 > EPS * EPS {
        let len = d2.sqrt();
        let n_raw = (u - q) / len;
        let gap = len - round.r;
        if let Some(n_filt) = mesh.filter(tri_idx, tri_verts, tri_local, q, n_raw, u) {
            // Place the filtered contact along `-n_filt` directly beneath `u` so
            // `r_a = p - u` stays parallel to `n_filt` (zero spurious rolling torque).
            Contact {
                n: n_filt,
                gap,
                p: u - n_filt * (round.r + 0.5 * gap),
            }
        } else {
            Contact {
                n: n_raw,
                gap,
                p: (u + q - n_raw * round.r) * 0.5,
            }
        }
    } else {
        let n_raw = if d0 + d1 < 0. { -plane } else { plane };
        let ref_pt = (round.a + round.b) * 0.5;
        let n = mesh
            .filter(tri_idx, tri_verts, tri_local, q, n_raw, ref_pt)
            .unwrap_or(n_raw);
        let gap = n.dot(round.a - q).min(n.dot(round.b - q)) - round.r;
        Contact {
            n,
            p: q + n * (gap * 0.5),
            gap,
        }
    }
}

fn primitive_min_projection(other: Primitive<'_>, dir: V) -> f64 {
    match other {
        Primitive::Round(r) => r.a.dot(dir).min(r.b.dot(dir)) - r.r,
        Primitive::Poly(Poly::Box(b)) => b.support(-dir).dot(dir),
        Primitive::Hull(c) => {
            let hull = c.hull.expect("validated convex");
            let local = c.q.conjugate() * dir;
            let min_local = hull
                .points
                .iter()
                .map(|p| p.dot(local))
                .fold(f64::INFINITY, f64::min);
            c.p.dot(dir) + min_local
        }
        Primitive::Curved(f) => f.support(-dir).dot(dir),
        Primitive::Poly(Poly::Tri(t)) => t[0].dot(dir).min(t[1].dot(dir)).min(t[2].dot(dir)),
    }
}

fn primitive_center(other: Primitive<'_>, collider: Collider<'_>) -> V {
    match other {
        Primitive::Hull(c) => c.p + c.q * c.hull.expect("validated convex").centroid(),
        Primitive::Curved(f) => f.c,
        _ => collider.p,
    }
}

#[allow(clippy::too_many_arguments)]
fn gather_mesh_pair(
    other_collider: Collider<'_>,
    other: Primitive<'_>,
    tri_world: [V; 3],
    tri_idx: usize,
    tri_verts: [u16; 3],
    tri_local: [V; 3],
    mesh: &MeshFilter<'_>,
    margin: f64,
    out: &mut Patch,
    flip: bool,
    feature: Feature,
) {
    let mut emit = |c: Contact| {
        out.add_feature(if flip { c.flipped() } else { c }, feature);
    };
    match other {
        Primitive::Round(r) => {
            let c = round_mesh_triangle(r, tri_world, tri_idx, tri_verts, tri_local, mesh);
            if c.gap > margin {
                return;
            }
            let mut add = |candidate: Contact| {
                if candidate.gap <= margin && candidate.n.dot(c.n) > 0.9999 {
                    emit(candidate);
                }
            };
            add(c);
            if r.a != r.b {
                for p in [r.a, r.b] {
                    add(round_mesh_triangle(
                        Round { a: p, b: p, ..r },
                        tri_world,
                        tri_idx,
                        tri_verts,
                        tri_local,
                        mesh,
                    ));
                }
            }
        }
        Primitive::Poly(Poly::Box(obb)) => {
            let ref_pt = other_collider.p;
            polygons::manifold_mesh(
                Poly::Box(obb),
                Poly::Tri(tri_world),
                margin,
                |q, n| mesh.filter(tri_idx, tri_verts, tri_local, q, n, ref_pt),
                emit,
            );
        }
        Primitive::Hull(_) | Primitive::Curved(_) => {
            let ref_pt = primitive_center(other, other_collider);
            let tri_prim = Primitive::Poly(Poly::Tri(tri_world));
            let mut batch = Vec::with_capacity(8);
            match other {
                Primitive::Hull(_) => {
                    solid::poly(
                        other,
                        tri_prim,
                        margin,
                        Some(&mut |c: Contact| {
                            if c.gap <= margin {
                                batch.push(c);
                            }
                        }),
                    );
                }
                Primitive::Curved(_) => {
                    support::manifold(other, tri_prim, margin, &mut |c: Contact| {
                        if c.gap <= margin {
                            batch.push(c);
                        }
                    });
                }
                _ => unreachable!(),
            }
            if batch.is_empty() {
                return;
            }
            let mut clamped = None;
            let mut min_gap = f64::INFINITY;
            for &c in &batch {
                min_gap = min_gap.min(c.gap);
                if clamped.is_none()
                    && let Some(n_filt) =
                        mesh.filter(tri_idx, tri_verts, tri_local, c.on_b(), c.n, ref_pt)
                {
                    clamped = Some(n_filt);
                }
            }
            let Some(n_filt) = clamped else {
                for c in batch {
                    emit(c);
                }
                return;
            };
            if min_gap > 0.0 {
                return;
            }
            let amin = primitive_min_projection(other, n_filt);
            let bmax = tri_world[0]
                .dot(n_filt)
                .max(tri_world[1].dot(n_filt))
                .max(tri_world[2].dot(n_filt));
            let sep = amin - bmax;
            if sep > margin {
                return;
            }
            let is_curved = matches!(other, Primitive::Curved(_));
            for c in batch {
                let q = c.on_b();
                let gap = if is_curved && c.n.dot(n_filt) > 0.7 {
                    c.gap.max(sep)
                } else {
                    sep
                };
                if gap <= margin {
                    emit(Contact {
                        p: q + n_filt * (0.5 * gap),
                        n: n_filt,
                        gap,
                    });
                }
            }
        }
        Primitive::Poly(Poly::Tri(_)) => {}
    }
}

fn round_poly(a: Round, b: Poly) -> Contact {
    match b {
        Poly::Box(obb) => round_box(a, obb),
        Poly::Tri(tri) => round_triangle(a, tri),
    }
}

fn separation(a: Primitive, b: Primitive) -> Contact {
    match (a, b) {
        (Primitive::Round(a), Primitive::Round(b)) => round_round(a, b),
        (Primitive::Round(a), Primitive::Poly(b)) => round_poly(a, b),
        (Primitive::Poly(a), Primitive::Round(b)) => round_poly(b, a).flipped(),
        (Primitive::Poly(a), Primitive::Poly(b)) => polygons::separate(a, b),
        (Primitive::Round(r), Primitive::Hull(c)) => solid::round(r,c),
        (Primitive::Hull(c), Primitive::Round(r)) => solid::round(r,c).flipped(),
        (Primitive::Curved(_), _) | (_, Primitive::Curved(_)) => support::separate(a, b),
        _ => solid::poly(a, b, 0.0, None),
    }
}

fn gather_pair(a: Primitive, b: Primitive, margin: f64, out: &mut Patch, flip: bool, feature: Feature) {
    if matches!((a,b), (Primitive::Hull(_), Primitive::Hull(_) | Primitive::Poly(_)) | (Primitive::Poly(_), Primitive::Hull(_))) {
        solid::poly(a, b, margin, Some(&mut |c: Contact| {
            if c.gap <= margin {
                out.add_feature(if flip { c.flipped() } else { c }, feature)
            }
        }));
        return;
    }
    if matches!(a, Primitive::Curved(_)) || matches!(b, Primitive::Curved(_)) {
        support::manifold(a, b, margin, &mut |c: Contact| {
            out.add_feature(if flip { c.flipped() } else { c }, feature)
        });
        return;
    }
    if let (Primitive::Poly(a), Primitive::Poly(b)) = (a, b) {
        polygons::manifold(a, b, margin, |c| {
            out.add_feature(if flip { c.flipped() } else { c }, feature)
        });
        return;
    }
    let c = separation(a, b);
    if c.gap > margin {
        return;
    }
    let mut add = |candidate: Contact| {
        if candidate.gap <= margin && candidate.n.dot(c.n) > 0.9999 {
            out.add_feature(if flip { candidate.flipped() } else { candidate }, feature);
        }
    };
    add(c);
    // A capsule lying parallel to a face or another capsule needs a second
    // witness to resist torque. Point contacts at either end are sufficient.
    if let Primitive::Round(r) = a
        && r.a != r.b
    {
        for p in [r.a, r.b] {
            add(separation(Primitive::Round(Round { a: p, b: p, ..r }), b));
        }
    }
    if let Primitive::Round(r) = b
        && r.a != r.b
    {
        for p in [r.a, r.b] {
            add(separation(a, Primitive::Round(Round { a: p, b: p, ..r })));
        }
    }
}

/// Signed separation of two convex colliders for narrow-phase tests.
#[cfg(test)]
pub(super) fn gap(a: Collider, b: Collider) -> Contact {
    separation(a.primitive(), b.primitive())
}

pub(super) fn contacts_in(a: Collider, b: Collider, margin: f64, plane: Option<Plane>) -> Patch {
    match plane {
        Some(p) => flat::contacts(a, b, p, margin),
        None => contacts(a, b, margin),
    }
}
pub(super) fn contacts(a: Collider, b: Collider, margin: f64) -> Patch {
    let mut patch = Patch::default();
    match (a.shape, b.shape) {
        (Shape::Compound { .. },_)|(_, Shape::Compound { .. }) => return compound::contacts(a,b,margin),
        (Shape::Mesh { .. }, Shape::Mesh { .. }) => {}
        (Shape::Mesh { .. }, _) => {
            let p = b.primitive();
            let filter = MeshFilter::new(a);
            a.visit_mesh_triangles(b.bounds().grow(margin), |index, verts, local, world| {
                gather_mesh_pair(
                    b,
                    p,
                    world,
                    index,
                    verts,
                    local,
                    &filter,
                    margin,
                    &mut patch,
                    true,
                    Feature::NONE.with_triangle_a(index),
                );
            });
        }
        (_, Shape::Mesh { .. }) => {
            let p = a.primitive();
            let filter = MeshFilter::new(b);
            b.visit_mesh_triangles(a.bounds().grow(margin), |index, verts, local, world| {
                gather_mesh_pair(
                    a,
                    p,
                    world,
                    index,
                    verts,
                    local,
                    &filter,
                    margin,
                    &mut patch,
                    false,
                    Feature::NONE.with_triangle(index),
                );
            });
        }
        _ => gather_pair(a.primitive(), b.primitive(), margin, &mut patch, false, Feature::NONE),
    }
    patch
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Cast {
    pub fraction: f64,
    pub contact: Contact,
    pub feature: Feature,
}

#[derive(Clone, Copy)]
pub(super) struct Motion<'a> {
    pub collider: Collider<'a>,
    pub travel: V,
    pub spin: V,
    /// Local offset of the rotation pivot from the collider origin.
    pub center: V,
}
impl<'a> Motion<'a> {
    pub fn still(collider: Collider<'a>) -> Self {
        Self {
            collider,
            travel: V::ZERO,
            spin: V::ZERO,
            center: V::ZERO,
        }
    }
    pub fn at(self, t: f64) -> Collider<'a> {
        let mut next=self.collider.moved(self.travel, self.spin, t);
        if self.center!=V::ZERO {next.p += self.collider.q*self.center-next.q*self.center;}
        next
    }
    fn pivot(self)->V {self.collider.p+self.collider.q*self.center}
    fn radius(self)->f64 {self.collider.angular_radius()+self.center.length()
    }
    pub fn bounds_in(self, plane: Option<Plane>) -> Bounds {
        match plane {
            Some(p) => flat::envelope(self, p),
            None => self.bounds(),
        }
    }
    /// The start box with the same allowance for spin as bounds(). After a
    /// shift of travel * t it holds the shape at every t in [0, 1].
    fn start_bounds(self) -> Bounds {
        let b = self.collider.bounds();
        if self.spin == V::ZERO {
            return b;
        }
        let turned = b.grow(
            self.collider
                .angular_travel(self.spin)
                .min(2. * self.collider.angular_radius()),
        );
        if self.center == V::ZERO {
            turned
        } else {
            turned.grow(self.spin.length().min(2.) * self.center.length())
        }
    }
    pub fn bounds(self) -> Bounds {
        let swept = self.collider.swept_bounds(self.travel, self.spin);
        if self.center == V::ZERO || self.spin == V::ZERO {
            swept
        } else {
            swept.grow(self.spin.length().min(2.) * self.center.length())
        }
    }
    fn angular_bound(self) -> f64 {
        let travel = self.collider.angular_travel(self.spin);
        if self.center == V::ZERO || self.spin == V::ZERO {
            travel
        } else {
            travel + self.spin.cross(self.collider.q * self.center).length()
        }
    }
    // Motion parallel to a separating plane cannot close its gap. In
    // particular a box turning about the normal cannot hit the plane.
    fn projected(self, angular: f64, n: V) -> f64 {
        if angular == 0. {
            return 0.;
        }
        angular.min(self.spin.cross(n).length() * self.radius())
    }
    /// Bound relative motion in a frame turning with this shape. A long bar's
    /// tip speed says little about the time to a contact near the hub. In the
    /// rotating frame the bar is fixed. Bound motion of the other centre by
    /// linear travel plus its current orbit speed, then add relative spin.
    fn orbit(self, other: Self, fraction: f64, triangle: Option<Primitive>) -> f64 {
        let center = self.pivot() + self.travel * fraction;
        let relative = (self.travel - other.travel).length();
        if let Some(Primitive::Poly(Poly::Tri(points))) = triangle {
            let speed = points
                .into_iter()
                .map(|p| self.spin.cross(p - center).length_squared())
                .fold(0., f64::max);
            return relative + speed.sqrt();
        }
        let offset = other.pivot() + other.travel * fraction - center;
        relative
            + self.spin.cross(offset).length()
            + (self.spin - other.spin).length() * other.radius()
    }
}

/// The normal of a ray that enters a box on an edge. Every face at the edge
/// is equally close there, but a ray cannot come in through one that it runs
/// along. Take the last face plane it passes on its way in instead.
fn entry_face(a: Motion, b: Motion, n: V) -> V {
    let (Shape::Sphere { radius: 0. }, Shape::Box { half_extents }) = (a.collider.shape, b.collider.shape) else {
        return n;
    };
    let relative = a.travel - b.travel;
    let least = EPS * relative.length();
    let local = b.collider.q.conjugate();
    if n.dot(relative) < -least && (local * n).abs().max_element() > 1. - EPS {
        return n;
    }
    let travel = local * relative;
    let start = local * (a.collider.p - b.collider.p);
    let half = vec(*half_extents);
    let mut last = f64::NEG_INFINITY;
    let mut face = n;
    for axis in [V::X, V::Y, V::Z] {
        let rate = travel.dot(axis);
        if rate.abs() <= least {
            continue;
        }
        let outward = -axis * rate.signum();
        let enter = (start.dot(outward) - half.dot(axis)) / rate.abs();
        if enter > last {
            last = enter;
            face = b.collider.q * outward;
        }
    }
    face
}

/// Conservative advancement on the separating axis, including a bound for
/// angular travel. No fixed number of discrete samples is used for convex casts.
fn cast_convex(a: Motion, b: Motion, triangle: Option<Primitive>, solved: bool) -> Option<Cast> {
    let relative = a.travel - b.travel;
    let spin_a = a.angular_bound();
    let spin_b = b.angular_bound();
    let mut fraction = 0.;
    let mut allowance = 0.;
    let faceted = |c: Collider| c.hull.is_some_and(|h| h.curve().is_none());
    let rotating_solid = (spin_a > 0. || spin_b > 0.)
        && (faceted(a.collider) || faceted(b.collider))
        && !matches!(a.collider.shape, Shape::Cylinder { .. } | Shape::Cone { .. })
        && !matches!(b.collider.shape, Shape::Cylinder { .. } | Shape::Cone { .. });
    // Only rotating polyhedra can require the extra grazing iterations.
    let iterations = if rotating_solid { 128 } else { 48 };
    for iteration in 0..iterations {
        let pa = a.at(fraction).primitive();
        let pb = triangle.unwrap_or_else(|| b.at(fraction).primitive());
        let mut c = separation(pa, pb);
        // After a grazing impact the free rotation of an asymmetric body
        // can leave a small positive gap even though the constant-spin
        // cast ended at contact. A recast of the same solved piece with
        // sub-slop normal travel is still a continuous contact. Sweep to
        // the solver's penetration tolerance in this case, so rotation
        // into a deeper hit on the same piece still stops the island.
        if iteration == 0 && solved && c.gap > CAST_EPS && c.gap <= SLOP {
            allowance = SLOP;
        }
        let remaining = c.gap + allowance;
        if remaining <= CAST_EPS {
            // A zero-radius ray can land exactly in the triangle plane. At
            // that point the winding alone cannot identify the incident side.
            if triangle.is_some() && fraction > 0. && c.n.dot(relative) > 0. {
                c.n = -c.n;
            }
            if fraction > 0. && spin_a == 0. && spin_b == 0. {
                c.n = entry_face(a, b, c.n);
            }
            return Some(Cast {
                contact: c,
                fraction,
                feature: Feature::NONE,
            });
        }
        let mut approach = -c.n.dot(relative) + a.projected(spin_a, c.n) + b.projected(spin_b, c.n);
        if spin_a > 0. {
            approach = approach.min(a.orbit(b, fraction, triangle));
        }
        if spin_b > 0. {
            approach = approach.min(b.orbit(a, fraction, None));
        }
        if approach < EPS {
            return None;
        }
        let mut step = remaining / approach;
        if rotating_solid && iteration >= 2 && step < 1. - fraction {
            step = solid::advance(a, b, fraction, c, step, [spin_a, spin_b]);
        }
        let next = fraction + step;
        if next > 1. + EPS {
            return None;
        }
        fraction = next.min(1.);
    }
    None
}

/// A cast against a mesh. A static mesh is fixed. A kinematic mesh that
/// only translates is fixed in its own frame, so the other body takes the
/// relative motion there and the hit point rides back with the mesh.
fn cast_mesh(a: Motion, b: Motion, flip: bool, accept: &impl Fn(Cast) -> bool) -> Option<Cast> {
    if b.spin != V::ZERO {
        return cast_turning_mesh(a, b, flip, accept);
    }
    if b.travel == V::ZERO {
        return cast_fixed_mesh(a, b, flip, accept);
    }
    let carry = b.travel;
    let lift = move |hit: Cast| Cast {
        contact: Contact {
            p: hit.contact.p + carry * hit.fraction,
            ..hit.contact
        },
        ..hit
    };
    let relative = Motion {
        travel: a.travel - carry,
        ..a
    };
    cast_fixed_mesh(relative, Motion::still(b.collider), flip, &|hit| accept(lift(hit))).map(lift)
}

fn better(hit: Cast, best: Option<Cast>) -> bool {
    best.is_none_or(|old| {
        hit.fraction < old.fraction
            || (hit.fraction == old.fraction && hit.contact.gap < old.contact.gap)
    })
}

/// A turning kinematic mesh. Each candidate triangle rides with the mesh
/// while the pair advances conservatively on its separation.
fn cast_turning_mesh(
    a: Motion,
    b: Motion,
    flip: bool,
    accept: &impl Fn(Cast) -> bool,
) -> Option<Cast> {
    let Shape::Mesh {
        vertices,
        triangles,
    } = b.collider.shape
    else {
        unreachable!("a mesh motion")
    };
    let tree = b.collider.tree.expect("validated mesh index");
    // Every point of the mesh stays this close to where it started.
    let radius = tree.radius + b.center.length();
    let reach = b.travel.length() + (b.spin.length() * radius).min(2. * radius);
    let filter = a.bounds().grow(reach + CAST_EPS);
    let inv = b.collider.q.conjugate();
    let local = filter
        .transform(inv, -(inv * b.collider.p))
        .grow(CAST_EPS);
    let mut best: Option<Cast> = None;
    tree.visit(local, &mut |index| {
        let corners = triangles[index].map(|i| vec(vertices[usize::from(i)]));
        let start = corners.map(|v| b.collider.p + b.collider.q * v);
        if !Bounds::point(start[0])
            .with(start[1])
            .with(start[2])
            .intersects(filter)
        {
            return;
        }
        if let Some(mut hit) = cast_carried(a, b, corners) {
            if flip {
                hit.contact = hit.contact.flipped();
            } else {
                hit.feature = hit.feature.with_triangle(index);
            }
            if accept(hit) && better(hit, best) {
                best = Some(hit);
            }
        }
    });
    best
}

/// Conservative advancement against one triangle given in the local frame
/// of a turning mesh. Three bounds on the closing speed hold: along the
/// current normal, in the frame turning with a and in the frame turning
/// with the mesh. The least of them sets each step.
fn cast_carried(a: Motion, b: Motion, corners: [V; 3]) -> Option<Cast> {
    let relative = a.travel - b.travel;
    let spin_a = a.angular_bound();
    let radius = corners
        .iter()
        .map(|&v| v.distance(b.center))
        .fold(0., f64::max);
    let turn = b.spin.length() * radius;
    let mut fraction = 0.;
    for _ in 0..128 {
        let m = b.at(fraction);
        let points = corners.map(|v| m.p + m.q * v);
        let mut c = separation(a.at(fraction).primitive(), Primitive::Poly(Poly::Tri(points)));
        if c.gap <= CAST_EPS {
            // A zero-radius ray can land exactly in the triangle plane.
            let pivot = b.pivot() + b.travel * fraction;
            let carried = b.travel + b.spin.cross(c.p - pivot);
            if fraction > 0. && c.n.dot(a.travel - carried) > 0. {
                c.n = -c.n;
            }
            return Some(Cast {
                contact: c,
                fraction,
                feature: Feature::NONE,
            });
        }
        let mut approach = -c.n.dot(relative) + a.projected(spin_a, c.n) + b.spin.cross(c.n).length() * radius;
        if spin_a > 0. {
            let center = a.pivot() + a.travel * fraction;
            let speed = points
                .into_iter()
                .map(|p| a.spin.cross(p - center).length_squared())
                .fold(0., f64::max)
                .sqrt();
            approach = approach.min(relative.length() + speed + turn);
        }
        approach = approach.min(b.orbit(a, fraction, None));
        if approach < EPS {
            return None;
        }
        let next = fraction + c.gap / approach;
        if next > 1. + EPS {
            return None;
        }
        fraction = next.min(1.);
    }
    None
}

/// The triangles tested are those contacts would find in the swept box
/// that also lie in a tree node the start box crosses on its way. Nodes
/// first reached after the best accepted hit are skipped. Leaf order is
/// kept, so the winner among equal hits does not depend on what is skipped.
fn cast_fixed_mesh(a: Motion, b: Motion, flip: bool, accept: &impl Fn(Cast) -> bool) -> Option<Cast> {
    walk_fixed_mesh(a, b, flip, false, accept)
}
/// Whether a body on its way touches another that stands still: whether `cast` finds anything. It
/// stops at the first triangle, where a cast goes on to the nearest.
pub(super) fn touches(a: Motion, b: Motion) -> bool {
    let simple = !matches!(a.collider.shape, Shape::Compound { .. } | Shape::Mesh { .. });
    if simple && matches!(b.collider.shape, Shape::Mesh { .. }) && b.spin == V::ZERO && b.travel == V::ZERO {
        return walk_fixed_mesh(a, b, false, true, &|_| true).is_some();
    }
    cast(a, b, |_| true).is_some()
}
fn walk_fixed_mesh(a: Motion, b: Motion, flip: bool, any: bool, accept: &impl Fn(Cast) -> bool) -> Option<Cast> {
    let Shape::Mesh {
        vertices,
        triangles,
    } = b.collider.shape
    else {
        unreachable!("a mesh motion")
    };
    let tree = b.collider.tree.expect("validated mesh index");
    let filter = a.bounds().grow(CAST_EPS);
    let inv = b.collider.q.conjugate();
    let origin = -(inv * b.collider.p);
    let local = filter.transform(inv, origin).grow(CAST_EPS);
    let start = a.start_bounds().transform(inv, origin);
    let travel = inv * a.travel;
    // Far above rounding at any accepted coordinate, and above CAST_EPS.
    let pad = 1e-6
        + 1e-12 * (start.min.abs().max_element() + start.max.abs().max_element() + travel.abs().max_element());
    let half = (start.max - start.min) * 0.5 + V::splat(pad);
    let center = (start.min + start.max) * 0.5;
    let ray = matches!(a.collider.shape, Shape::Sphere { radius: 0. })
        && a.spin == V::ZERO && a.travel.cmpne(V::ZERO).bitmask().count_ones() >= 2;
    let reached = std::cell::Cell::new(f64::INFINITY);
    let mut best: Option<Cast> = None;
    let mut test = |index: usize| {
        if any && best.is_some() {
            return;
        }
        let p = triangles[index].map(|i| b.collider.p + b.collider.q * vec(vertices[usize::from(i)]));
        let bounds = Bounds::point(p[0]).with(p[1]).with(p[2]);
        if !bounds.intersects(filter) {
            return;
        }
        if ray {
            // A leaf covers several triangles. A diagonal can cross the leaf
            // yet miss most of their boxes. Leave a margin above CAST_EPS.
            let span = (bounds.max - bounds.min).max_element().max(1.);
            let padded = bounds.grow(1e-5 * span);
            if mesh::slab(a.collider.p, a.travel, padded.min, padded.max).is_none() {
                // The face test admits edge products down to -EPS, i.e. a
                // barycentric weight down to -EPS / twice_area. Only cull
                // when that extension is well inside the margin. Very thin
                // or tiny faces take the original narrow path.
                let twice_area = (p[1] - p[0]).cross(p[2] - p[0]);
                let least = 0.01 * span * span;
                if twice_area.length_squared() >= least * least {
                    return;
                }
            }
        }
        #[cfg(test)]
        TESTED.with(|n| n.set(n.get() + 1));
        if let Some(mut hit) = cast_convex(a, b, Some(Primitive::Poly(Poly::Tri(p))), false) {
            if flip {
                hit.contact = hit.contact.flipped();
            } else {
                hit.feature = hit.feature.with_triangle(index);
            }
            if accept(hit) && better(hit, best) {
                best = Some(hit);
                reached.set(if any { f64::NEG_INFINITY } else { hit.fraction });
            }
        }
    };
    tree.walk(
        |node| {
            node.intersects(local)
                && mesh::slab(center, travel, node.min - half, node.max + half)
                    .is_some_and(|t| t <= reached.get())
        },
        &mut test,
    );
    best
}

#[cfg(test)]
thread_local! {
    /// Triangles a fixed-mesh cast passed to the narrow phase on this thread.
    pub(super) static TESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fixed-mesh cast as it was before the swept walk: every triangle in
/// the swept box, in leaf order. Tests compare the walk against it.
#[cfg(test)]
pub(super) fn cast_full_scan(a: Motion, b: Motion, accept: impl Fn(Cast) -> bool) -> Option<Cast> {
    let mut best: Option<Cast> = None;
    b.collider.triangles_indexed(a.bounds().grow(CAST_EPS), |index, triangle| {
        if let Some(mut hit) = cast_convex(a, b, Some(triangle), false) {
            hit.feature = hit.feature.with_triangle(index);
            if accept(hit) && better(hit, best) {
                best = Some(hit);
            }
        }
    });
    best
}

/// Filtering per triangle keeps a tangent floor hit from hiding a later wall
/// hit on the same mesh. Convex pairs have only one entry along a linear path.
pub(super) fn cast_in(
    a: Motion,
    b: Motion,
    plane: Option<Plane>,
    solved: Option<Feature>,
    accept: impl Fn(Cast) -> bool,
) -> Option<Cast> {
    match plane {
        Some(p) => flat::cast(a, b, p).filter(|h| accept(*h)),
        None => cast_solved(a, b, solved, accept),
    }
}
pub(super) fn cast(a: Motion, b: Motion, accept: impl Fn(Cast) -> bool) -> Option<Cast> {
    cast_solved(a, b, None, accept)
}
fn cast_solved(
    a: Motion,
    b: Motion,
    solved: Option<Feature>,
    accept: impl Fn(Cast) -> bool,
) -> Option<Cast> {
    if matches!(a.collider.shape, Shape::Compound { .. })
        || matches!(b.collider.shape, Shape::Compound { .. })
    {
        return compound::cast(a, b, solved, &accept);
    }
    cast_one(a, b, solved.is_some(), &accept)
}
fn cast_one(
    a: Motion,
    b: Motion,
    solved: bool,
    accept: &impl Fn(Cast) -> bool,
) -> Option<Cast> {
    match (a.collider.shape, b.collider.shape) {
        (Shape::Sphere { radius: 0. }, Shape::Convex { .. })
            if a.spin == V::ZERO && b.spin == V::ZERO => solid::ray(a, b).filter(|h| accept(*h)),
        (Shape::Sphere { radius: 0. }, Shape::Cylinder { .. } | Shape::Cone { .. })
            if a.spin == V::ZERO && b.spin == V::ZERO => ray_curved(a, b).filter(|h| accept(*h)),
        (Shape::Mesh { .. }, Shape::Mesh { .. }) => None,
        (Shape::Mesh { .. }, _) => cast_mesh(b, a, true, accept),
        (_, Shape::Mesh { .. }) => cast_mesh(a, b, false, accept),
        _ => cast_convex(a, b, None, solved).filter(|h| accept(*h)),
    }
}

/// A ray through a cylinder or cone has one interval, found in closed form.
fn ray_curved(a: Motion, b: Motion) -> Option<Cast> {
    let origin = a.collider.p;
    let (fraction, n, gap) = b.collider.frustum().ray(origin, a.travel - b.travel)?;
    Some(Cast {
        fraction,
        contact: Contact {
            n,
            gap,
            p: origin + a.travel * fraction - n * (0.5 * gap),
        },
        feature: Feature::NONE,
    })
}

/// Count narrow-phase candidates using the same world bounds, triangle BVH,
/// transform and triangle tests as a ray query. The compiler uses this for
/// deterministic collision-fit diagnostics with terrain and sensors disabled.
/// Mesh triangles are counted by the ray's bounding box, so for a long or
/// diagonal ray the count is an upper bound: the query itself walks only the
/// nodes along the ray and stops past its nearest hit.
#[cfg(feature = "compiler")]
impl Physics {
    pub fn ray_candidates(&self, start: V, end: V) -> (usize, usize) {
        let bounds = Bounds::point(start).with(end).grow(CAST_EPS);
        let mut bodies = 0;
        let mut count = 0;
        for e in self.0.bodies.values() {
            if !e.pose.enabled || e.body.sensor || e.body.layer == 0 || e.body.mask == 0 {
                continue;
            }
            let collider = Collider::from_entry(e);
            if !bounds.intersects(collider.bounds()) {
                continue;
            }
            bodies += 1;
            match collider.shape {
                Shape::Mesh { .. } => collider.triangles(bounds, |_| count += 1),
                Shape::Compound { .. } => {
                    count += collider.members().filter(|p| p.bounds().intersects(bounds)).count();
                }
                _ => count += 1,
            }
        }
        (bodies, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

    fn convex_box(h: [f32; 3]) -> (Shape, Box<convex::Hull>) {
        let [x, y, z] = h;
        let shape = Shape::Convex {
            vertices: vec![
                [-x, -y, -z],
                [x, -y, -z],
                [x, y, -z],
                [-x, y, -z],
                [-x, -y, z],
                [x, -y, z],
                [x, y, z],
                [-x, y, z],
            ],
            triangles: vec![
                [0, 2, 1],
                [0, 3, 2],
                [4, 5, 6],
                [4, 6, 7],
                [0, 1, 5],
                [0, 5, 4],
                [3, 7, 6],
                [3, 6, 2],
                [0, 4, 7],
                [0, 7, 3],
                [1, 2, 6],
                [1, 6, 5],
            ],
        };
        let hull = convex::prepare(&shape).unwrap().unwrap();
        (shape, hull)
    }

    fn hull_collider<'a>(shape: &'a Shape, hull: &'a convex::Hull, p: V, q: Q) -> Collider<'a> {
        Collider {
            shape,
            tree: None,
            hull: Some(hull),
            p,
            q,
        }
    }

    #[test]
    fn stacked_tilted_convex_hulls_produce_multipoint_face_manifold() {
        let (shape, hull) = convex_box([0.5; 3]);
        let tilt = 0.5_f64.to_radians();
        let top = hull_collider(
            &shape,
            &hull,
            dvec3(0.0, 1.0 - 0.002, 0.0),
            Q::from_rotation_x(tilt),
        );
        let bottom = hull_collider(&shape, &hull, V::ZERO, Q::from_rotation_z(tilt));

        // Direct solid::poly check with zero margin: still multi-point face manifold.
        let mut poly_contacts = Vec::new();
        solid::poly(
            top.primitive(),
            bottom.primitive(),
            0.0,
            Some(&mut |c| {
                if c.gap <= 0.0 {
                    poly_contacts.push(c);
                }
            }),
        );
        assert!(
            poly_contacts.len() >= 3,
            "expected multi-point face manifold from solid::poly, got {poly_contacts:?}"
        );
        for c in &poly_contacts {
            assert!(c.n.y > 0.99, "expected face normal near +Y, got {c:?}");
        }

        // With 2 cm speculative margin, all 4 corners of the face patch are produced.
        let patch = contacts(top, bottom, 0.02);
        assert_eq!(
            patch.contacts().len(),
            4,
            "expected 4-point speculative face manifold, got {:?}",
            patch.contacts()
        );
        for c in patch.contacts() {
            assert!(c.n.y > 0.99, "expected face normal near +Y, got {c:?}");
            assert!(c.gap <= 0.02 + 1e-12, "gap exceeds margin: {c:?}");
        }
    }

    #[test]
    fn convex_hull_speculative_contacts_respect_margin_above_one_centimeter() {
        let (shape, hull) = convex_box([0.5; 3]);

        // 1. Parallel faces separated by 0.018 m with margin = 0.02 m.
        let bottom = hull_collider(&shape, &hull, V::ZERO, Q::IDENTITY);
        let top = hull_collider(&shape, &hull, dvec3(0.0, 1.018, 0.0), Q::IDENTITY);
        let patch = contacts(top, bottom, 0.02);
        assert_eq!(
            patch.contacts().len(),
            4,
            "expected 4 speculative face contacts at 0.018 m gap, got {:?}",
            patch.contacts()
        );
        for c in patch.contacts() {
            assert!((c.gap - 0.018).abs() < 1e-9, "unexpected gap {c:?}");
            assert!(c.n.y > 0.999999, "unexpected normal {c:?}");
        }
        assert!(
            contacts(top, bottom, 0.015).contacts().is_empty(),
            "0.018 m separation should not emit contacts for 0.015 m margin"
        );

        // 2. Regression check for hardcoded 0.01 early-exit in solid::sat:
        //    X-face gap is 0.012 (> 0.01) while Y-face gap is 0.018 (<= 0.02).
        //    SAT must not early-exit on X-face; it must pick the widest axis (+Y, 0.018).
        let diag_within = hull_collider(&shape, &hull, dvec3(1.012, 1.018, 0.0), Q::IDENTITY);
        let diag_patch = contacts(diag_within, bottom, 0.02);
        assert!(
            !diag_patch.contacts().is_empty(),
            "expected speculative contact at 0.018 m separation"
        );
        for c in diag_patch.contacts() {
            assert!((c.gap - 0.018).abs() < 1e-9, "should pick 0.018 Y-axis, got {c:?}");
            assert!(c.n.y > 0.999999, "should pick +Y normal, got {c:?}");
        }

        //    X-face gap is 0.012 (> 0.01) while Y-face gap is 0.030 (> 0.02).
        //    SAT must find the 0.030 axis and emit zero contacts.
        let diag_outside = hull_collider(&shape, &hull, dvec3(1.012, 1.030, 0.0), Q::IDENTITY);
        assert!(
            contacts(diag_outside, bottom, 0.02).contacts().is_empty(),
            "hulls separated by 0.030 m on Y must not emit contacts for 0.02 m margin"
        );

        // 3. Skew edges separated by 0.018 m with margin = 0.02 m.
        let qa = Q::from_rotation_x(FRAC_PI_4);
        let qb = Q::from_rotation_z(FRAC_PI_2) * Q::from_rotation_x(FRAC_PI_4);
        let skew_a = hull_collider(&shape, &hull, dvec3(0.0, 0.0, -SQRT_2 * 0.5), qa);
        let skew_b = hull_collider(&shape, &hull, dvec3(0.0, 0.0, SQRT_2 * 0.5 + 0.018), qb);
        let skew_patch = contacts(skew_a, skew_b, 0.02);
        assert_eq!(skew_patch.contacts().len(), 1);
        let c = skew_patch.contacts()[0];
        assert!((c.gap - 0.018).abs() < 1e-9, "unexpected skew gap {c:?}");
        assert!(c.n.z < -0.999999, "unexpected skew normal {c:?}");

        // 4. Larger swept speculative margin (0.15 m) at 0.10 m separation.
        let far_top = hull_collider(&shape, &hull, dvec3(0.0, 1.10, 0.0), Q::IDENTITY);
        let far_patch = contacts(far_top, bottom, 0.15);
        assert_eq!(far_patch.contacts().len(), 4);
        for c in far_patch.contacts() {
            assert!((c.gap - 0.10).abs() < 1e-9, "unexpected swept gap {c:?}");
        }
    }

    #[test]
    fn convex_hull_genuine_skew_edge_contact_selects_edge_axis() {
        let qa = Q::from_rotation_x(FRAC_PI_4);
        let qb = Q::from_rotation_z(FRAC_PI_2) * Q::from_rotation_x(FRAC_PI_4);
        for (half, penetration) in [(0.5_f32, 0.005), (0.02_f32, 0.0005)] {
            let (shape, hull) = convex_box([half; 3]);
            let h = f64::from(half);
            let a = hull_collider(&shape, &hull, dvec3(0.0, 0.0, -SQRT_2 * h), qa);
            let b = hull_collider(
                &shape,
                &hull,
                dvec3(0.0, 0.0, SQRT_2 * h - penetration),
                qb,
            );
            let patch = contacts(a, b, 0.0);
            assert_eq!(patch.contacts().len(), 1, "half={half} patch={:?}", patch.contacts());
            let c = patch.contacts()[0];
            assert!((c.gap + penetration).abs() < 1e-9, "half={half} c={c:?}");
            assert!(c.n.z < -0.999999, "half={half} c={c:?}");
        }
    }

    fn mesh_collider<'a>(
        shape: &'a Shape,
        tree: &'a mesh::MeshTree,
        p: V,
        q: Q,
    ) -> Collider<'a> {
        Collider {
            shape,
            tree: Some(tree),
            hull: None,
            p,
            q,
        }
    }

    fn simple_collider(shape: &Shape, p: V, q: Q) -> Collider<'_> {
        Collider {
            shape,
            tree: None,
            hull: None,
            p,
            q,
        }
    }

    #[test]
    fn mesh_internal_edge_and_vertex_contacts_produce_exact_up_normals() {
        // 2x2 quad grid (8 triangles) centered at origin with a 4-triangle interior vertex
        // at (0, 0, 0) plus interior grid edges along x = 0 and z = 0.
        let shared_vertices = vec![
            [-2.0_f32, 0.0, -2.0], // 0
            [0.0, 0.0, -2.0],      // 1
            [2.0, 0.0, -2.0],      // 2
            [-2.0, 0.0, 0.0],      // 3
            [0.0, 0.0, 0.0],       // 4: interior flat vertex
            [2.0, 0.0, 0.0],       // 5
            [-2.0, 0.0, 2.0],      // 6
            [0.0, 0.0, 2.0],       // 7
            [2.0, 0.0, 2.0],       // 8
        ];
        let shared_triangles = vec![
            [0u16, 3, 4],
            [0, 4, 1],
            [1, 4, 5],
            [1, 5, 2],
            [3, 6, 7],
            [3, 7, 4],
            [4, 7, 8],
            [4, 8, 5],
        ];
        // Build an equivalent UV-seam-split mesh with zero shared vertex indices.
        let mut split_vertices = Vec::with_capacity(shared_triangles.len() * 3);
        let mut split_triangles = Vec::with_capacity(shared_triangles.len());
        for t in &shared_triangles {
            let base = split_vertices.len() as u16;
            for &vi in t {
                split_vertices.push(shared_vertices[usize::from(vi)]);
            }
            split_triangles.push([base, base + 1, base + 2]);
        }

        let meshes = [
            ("shared", Shape::Mesh { vertices: shared_vertices, triangles: shared_triangles }),
            ("split-uv", Shape::Mesh { vertices: split_vertices, triangles: split_triangles }),
        ];

        let sphere = Shape::Sphere { radius: 0.2 };
        let capsule = Shape::Capsule {
            radius: 0.15,
            half_height: 0.25,
        };
        let box_shape = Shape::Box {
            half_extents: [0.2, 0.2, 0.2],
        };
        let (convex_shape, convex_hull) = convex_box([0.2, 0.2, 0.2]);
        let cylinder = Shape::Cylinder {
            radius: 0.2,
            half_height: 0.2,
            center: [0.0; 3],
            axis: [0.0, 1.0, 0.0],
        };

        // Test positions:
        // - approaching/crossing an interior edge at x = 0, z = 0.8 (both penetrating and speculative)
        // - approaching/crossing the 4-triangle interior vertex at (0, 0, 0)
        // - box approaching seam before crossing (`x = -0.205`, `gap_x = +0.005`, `gap_y = -0.001`)
        // - box just past seam (`x = -0.1995`, `gap_x = -0.0005`, `gap_y = -0.001`)
        // - hovering box above seam (`x = -0.210`, `y = 0.205`, speculative!)
        let test_offsets = [
            (-0.01, -0.001, 0.8),
            (-0.002, -0.001, 0.8),
            (0.0, -0.001, 0.8),
            (-0.01, -0.001, -0.01),
            (0.0, -0.001, 0.0),
            (-0.205, -0.001, 0.8),
            (-0.1995, -0.001, 0.8),
            (-0.210, 0.005, 0.8),
            (-0.1995, -0.001, -0.1995),
        ];

        for (mesh_label, mesh_shape) in &meshes {
            let Shape::Mesh { vertices, triangles } = mesh_shape else {
                unreachable!()
            };
            let tree = mesh::MeshTree::new(vertices, triangles);
            let floor = mesh_collider(mesh_shape, &tree, V::ZERO, Q::IDENTITY);

            for &(x, dy, z) in &test_offsets {
                let cases: [(&str, Collider<'_>); 5] = [
                    ("sphere", simple_collider(&sphere, dvec3(x, 0.2 + dy, z), Q::IDENTITY)),
                    ("capsule", simple_collider(&capsule, dvec3(x, 0.4 + dy, z), Q::IDENTITY)),
                    ("box", simple_collider(&box_shape, dvec3(x, 0.2 + dy, z), Q::IDENTITY)),
                    ("convex", hull_collider(&convex_shape, &convex_hull, dvec3(x, 0.2 + dy, z), Q::IDENTITY)),
                    ("cylinder", simple_collider(&cylinder, dvec3(x, 0.2 + dy, z), Q::IDENTITY)),
                ];
                for (name, body) in cases {
                    let patch = contacts(body, floor, 0.02);
                    assert!(
                        !patch.contacts().is_empty(),
                        "{mesh_label}/{name} at ({x}, {dy}, {z}) lost floor contact"
                    );
                    for c in patch.contacts() {
                        assert!(
                            c.n.x.abs() < 1e-9 && c.n.z.abs() < 1e-9 && c.n.y > 0.999999,
                            "{mesh_label}/{name} at ({x}, {dy}, {z}) had tilted ghost normal {c:?}"
                        );
                    }
                    // Verify reverse argument order `(Mesh, Other)` produces exact negated normals.
                    let rev = contacts(floor, body, 0.02);
                    assert!(!rev.contacts().is_empty());
                    for c in rev.contacts() {
                        assert!(
                            c.n.x.abs() < 1e-9 && c.n.z.abs() < 1e-9 && c.n.y < -0.999999,
                            "{mesh_label}/{name} reversed at ({x}, {dy}, {z}) had tilted ghost normal {c:?}"
                        );
                    }
                }
            }

            // Also verify rotated + translated mesh pose keeps exact transformed face normal.
            let rot = Q::from_rotation_z(0.25) * Q::from_rotation_y(0.4);
            let pos = dvec3(3.0, -1.5, 2.0);
            let expected_up = (rot * V::Y).normalize();
            let rotated_floor = mesh_collider(mesh_shape, &tree, pos, rot);
            let local_pt = dvec3(-0.01, 0.199, -0.01);
            let world_pt = pos + rot * local_pt;
            let patch = contacts(simple_collider(&sphere, world_pt, Q::IDENTITY), rotated_floor, 0.02);
            assert!(!patch.contacts().is_empty());
            for c in patch.contacts() {
                assert!(
                    c.n.dot(expected_up) > 0.999999,
                    "{mesh_label} rotated mesh normal mismatch: got {:?}, expected {:?}",
                    c.n,
                    expected_up
                );
            }
        }
    }

    #[test]
    fn mesh_convex_step_preserves_corner_normals_and_avoids_ledge_backface_snag() {
        // 90 deg convex step: top tread x in [-2, 0], y = 0 (+Y); vertical riser x = 0, y in [-2, 0] (+X).
        let step_shape = Shape::Mesh {
            vertices: vec![
                [-2.0, 0.0, -2.0], // 0
                [-2.0, 0.0, 2.0],  // 1
                [0.0, 0.0, 2.0],   // 2
                [0.0, 0.0, -2.0],  // 3
                [0.0, -2.0, 2.0],  // 4
                [0.0, -2.0, -2.0], // 5
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]],
        };
        let Shape::Mesh { vertices, triangles } = &step_shape else {
            unreachable!()
        };
        let tree = mesh::MeshTree::new(vertices, triangles);
        let step = mesh_collider(&step_shape, &tree, V::ZERO, Q::IDENTITY);

        // 1. Sphere rolling past the 90 deg corner at (+0.12, +0.15, 0) (r = 0.2):
        //    must preserve the angled corner normal inside [+Y, +X].
        let sphere = Shape::Sphere { radius: 0.2 };
        let over_patch = contacts(
            simple_collider(&sphere, dvec3(0.12, 0.15, 0.0), Q::IDENTITY),
            step,
            0.02,
        );
        assert!(!over_patch.contacts().is_empty());
        let expected_corner = dvec3(0.12, 0.15, 0.0).normalize();
        assert!(
            over_patch
                .contacts()
                .iter()
                .any(|c| c.n.dot(expected_corner) > 0.999999),
            "convex step corner normal was not preserved: {:?}",
            over_patch.contacts()
        );

        // 2. Sphere approaching the step ledge on top tread (`x = -0.05, y = 0.199`):
        //    must NOT get a backward `-X` snag from the vertical riser!
        let before_patch = contacts(
            simple_collider(&sphere, dvec3(-0.05, 0.199, 0.0), Q::IDENTITY),
            step,
            0.02,
        );
        assert!(!before_patch.contacts().is_empty());
        for c in before_patch.contacts() {
            assert!(
                c.n.x >= -1e-9 && c.n.y > 0.999999,
                "sphere before convex ledge got backward snag normal {c:?}"
            );
        }

        // 3. Box sliding on top tread overhanging the riser by 0.5 mm (`x = -0.1995, y = 0.199`):
        //    must NOT hit the riser's `-X` backface!
        let box_shape = Shape::Box {
            half_extents: [0.2, 0.2, 0.2],
        };
        let ledge_box = contacts(
            simple_collider(&box_shape, dvec3(-0.1995, 0.199, 0.0), Q::IDENTITY),
            step,
            0.02,
        );
        assert!(!ledge_box.contacts().is_empty());
        for c in ledge_box.contacts() {
            assert!(
                c.n.x >= -1e-9 && c.n.y > 0.999999,
                "box overhanging convex ledge got backward backface snag {c:?}"
            );
        }

        // 4. Rotated box hitting the convex corner diagonally (both penetrating at
        //    (0.14, 0.14) where 0.14*sqrt(2) - 0.2 = -2 mm and speculative at
        //    (0.148, 0.148) where gap = +9.3 mm): angled corner normal in [+Y, +X] is preserved.
        for coord in [0.14_f64, 0.148_f64] {
            let diag_box = contacts(
                simple_collider(
                    &box_shape,
                    dvec3(coord, coord, 0.0),
                    Q::from_rotation_z(-FRAC_PI_4),
                ),
                step,
                0.02,
            );
            assert!(
                diag_box
                    .contacts()
                    .iter()
                    .any(|c| c.n.x > 0.7 && c.n.y > 0.7),
                "rotated box at ({coord}, {coord}) on convex step should preserve angled corner normal: {:?}",
                diag_box.contacts()
            );
        }
    }

    #[test]
    fn mesh_concave_floor_and_wall_produces_clean_floor_up_and_wall_stop() {
        // 90 deg concave L-mesh: floor x in [-2, 0], y = 0 (+Y); wall x = 0, y in [0, 2] (-X).
        let room_shape = Shape::Mesh {
            vertices: vec![
                [-2.0, 0.0, -2.0], // 0
                [-2.0, 0.0, 2.0],  // 1
                [0.0, 0.0, 2.0],   // 2
                [0.0, 0.0, -2.0],  // 3
                [0.0, 2.0, 2.0],   // 4
                [0.0, 2.0, -2.0],  // 5
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]],
        };
        let Shape::Mesh { vertices, triangles } = &room_shape else {
            unreachable!()
        };
        let tree = mesh::MeshTree::new(vertices, triangles);
        let room = mesh_collider(&room_shape, &tree, V::ZERO, Q::IDENTITY);

        // Sphere resting on floor and touching the concave wall (`x = -0.198, y = 0.199, r = 0.2`).
        let sphere = Shape::Sphere { radius: 0.2 };
        let patch = contacts(
            simple_collider(&sphere, dvec3(-0.198, 0.199, 0.0), Q::IDENTITY),
            room,
            0.02,
        );
        let has_floor = patch
            .contacts()
            .iter()
            .any(|c| c.n.y > 0.999999 && c.n.x.abs() < 1e-9);
        let has_wall = patch
            .contacts()
            .iter()
            .any(|c| c.n.x < -0.999999 && c.n.y.abs() < 1e-9);
        assert!(
            has_floor && has_wall,
            "concave corner must yield exact +Y floor and -X wall contacts: {:?}",
            patch.contacts()
        );
    }

    #[test]
    fn solved_grazing_cast_sweeps_to_slop_and_respects_compound_parts() {
        let (box_shape, box_hull) = convex_box([0.5; 3]);
        let floor = Motion::still(hull_collider(&box_shape, &box_hull, dvec3(0.0, -0.5, 0.0), Q::IDENTITY));

        // 1. Sub-SLOP grazing dip (starts at gap = 1e-5 <= SLOP, dips by 2e-5 < SLOP):
        //    unsolved cast stops at CAST_EPS; solved cast ignores the sub-SLOP graze.
        let shallow = Motion {
            collider: hull_collider(&box_shape, &box_hull, dvec3(0.0, 0.5 + 1.0e-5, 0.0), Q::IDENTITY),
            travel: dvec3(0.1, -2.0e-5, 0.0),
            spin: V::ZERO,
            center: V::ZERO,
        };
        assert!(cast_in(shallow, floor, None, None, |h| h.fraction > 1e-10).is_some());
        assert!(cast_in(shallow, floor, None, Some(Feature::NONE), |h| h.fraction > 1e-10).is_none());

        // 2. Deeper motion past SLOP (starts at gap = 1e-5, travels -1e-4 down -> gap = -9e-5 < -SLOP):
        //    solved cast still stops once penetration reaches SLOP.
        let deeper = Motion {
            travel: dvec3(0.1, -1.0e-4, 0.0),
            ..shallow
        };
        let hit = cast_in(deeper, floor, None, Some(Feature::NONE), |h| h.fraction > 1e-10)
            .expect("solved cast must still stop when penetration reaches SLOP");
        assert!(
            (hit.fraction - (1.0e-5 + SLOP - CAST_EPS) / 1.0e-4).abs() < 0.02,
            "unexpected solved hit fraction: {hit:?}"
        );

        // 3. Compound-vs-compound part_a/part matching and tagging:
        let make_part = |min: [f32; 3], max: [f32; 3]| Shape::Convex {
            vertices: vec![
                [min[0], min[1], min[2]], [max[0], min[1], min[2]],
                [max[0], max[1], min[2]], [min[0], max[1], min[2]],
                [min[0], min[1], max[2]], [max[0], min[1], max[2]],
                [max[0], max[1], max[2]], [min[0], max[1], max[2]],
            ],
            triangles: vec![
                [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
                [0, 1, 5], [0, 5, 4], [3, 7, 6], [3, 6, 2],
                [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
            ],
        };
        let comp_a = Shape::Compound {
            parts: vec![
                make_part([-0.5, 0.0, -0.5], [0.5, 0.5, 0.5]),
                make_part([-0.5, -0.5, -0.5], [0.5, 0.0, 0.5]),
            ],
        };
        let hull_a = convex::prepare(&comp_a).unwrap().unwrap();
        let comp_b = Shape::Compound {
            parts: vec![
                make_part([-2.0, -1.0, -2.0], [2.0, -0.5, 2.0]),
                make_part([-2.0, -0.5, -2.0], [2.0, 0.0, 2.0]),
            ],
        };
        let hull_b = convex::prepare(&comp_b).unwrap().unwrap();
        let ma = Motion {
            collider: hull_collider(&comp_a, &hull_a, dvec3(0.0, 0.5 + 1.0e-5, 0.0), Q::IDENTITY),
            travel: dvec3(0.1, -2.0e-5, 0.0),
            spin: V::ZERO,
            center: V::ZERO,
        };
        let mb = Motion::still(hull_collider(&comp_b, &hull_b, V::ZERO, Q::IDENTITY));

        // Unsolved cast hits part_a = 1 against part = 1 and tags both fields.
        let raw = cast_in(ma, mb, None, None, |h| h.fraction > 1e-10).unwrap();
        assert_eq!(raw.feature.part_a(), Some(1));
        assert_eq!(raw.feature.part(), Some(1));

        // Solved with matching (part_a = 1, part = 1) applies the SLOP allowance.
        assert!(cast_in(ma, mb, None, Some(raw.feature), |h| h.fraction > 1e-10).is_none());

        // Solved with a different part_a (0) or different part (0) does NOT suppress (1, 1).
        let wrong_a = Feature::NONE.with_part_a(0).with_part(1);
        let wrong_b = Feature::NONE.with_part_a(1).with_part(0);
        assert!(cast_in(ma, mb, None, Some(wrong_a), |h| h.fraction > 1e-10).is_some());
        assert!(cast_in(ma, mb, None, Some(wrong_b), |h| h.fraction > 1e-10).is_some());
    }
}
