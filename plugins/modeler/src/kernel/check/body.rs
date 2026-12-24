//! A solid prepared for questions: how far, how deep, what does a ray hit.
//! The tree is a plain median split over triangle bounds. The sign of a
//! distance comes from angle weighted normals, after Baerentzen and Aanaes,
//! "Signed Distance Computation Using the Angle Weighted Pseudonormal" (2005).
use super::tri::{self, Feature, Tri};
use crate::kernel::solid::{Bounds, Solid, SurfaceKind};
use glam::{DAffine3, DMat3, DVec3};

/// Triangles in one leaf.
const LEAF: usize = 4;
/// Shells that get their own sample points.
const SHELLS: usize = 64;
/// Facets meeting more sharply than this are a real corner, not a curve.
const SMOOTH: f64 = 1.05;

#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub center: DVec3,
    pub half: DVec3,
    /// The first triangle slot of a leaf, or the second child. The first child
    /// follows its parent directly.
    pub first: u32,
    /// Zero for a branch.
    pub count: u32,
    /// The shell that owns everything below, or `u32::MAX` for several.
    pub shell: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Body {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    pub normals: Vec<DVec3>,
    pub nodes: Vec<Node>,
    /// Triangle of each leaf slot.
    pub order: Vec<u32>,
    /// Corners and normal of each leaf slot, side by side in memory.
    faces: Vec<(Tri, DVec3)>,
    /// Separate connected shell of each triangle.
    pub shell: Vec<u32>,
    pub shells: usize,
    /// How far the true surface stands off each flat facet of a curve.
    /// Positive outside a convex curve, negative in a bore.
    pub sag: Vec<f64>,
    pub closed: bool,
    /// The triangle across each edge, `u32::MAX` where there is none.
    pub twins: Vec<[u32; 3]>,
    /// One point inside each of the first shells, and one of its corners.
    pub cores: Vec<DVec3>,
    pub heads: Vec<u32>,
    corner_normals: Vec<DVec3>,
    edge_normals: Vec<[DVec3; 3]>,
    /// Neighbouring points of each point, as ranges into `links`.
    starts: Vec<u32>,
    links: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near {
    /// Negative inside.
    pub signed: f64,
    pub point: DVec3,
    pub triangle: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    pub distance: f64,
    /// On the first body and on the second, both in the first body's space.
    pub from: DVec3,
    pub to: DVec3,
    pub triangles: [u32; 2],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub distance: f64,
    pub triangle: u32,
}

/// What a body is made from. Equal keys give equal bodies.
pub fn key(solid: &Solid) -> [u8; 32] {
    let mut bytes: Vec<u8> = Vec::with_capacity(solid.points.len() * 24 + solid.triangles.len() * 16 + 16);
    bytes.extend((solid.points.len() as u64).to_le_bytes());
    bytes.extend((solid.triangles.len() as u64).to_le_bytes());
    solid.points.iter().for_each(|p| p.to_array().iter().for_each(|x| bytes.extend(x.to_le_bytes())));
    solid.triangles.iter().flatten().chain(&solid.owner).for_each(|x| bytes.extend(x.to_le_bytes()));
    bytes.extend(solid.surfaces.iter().map(|s| s.kind as u8));
    *blake3::hash(&bytes).as_bytes()
}

impl Body {
    pub fn new(solid: &Solid) -> Self {
        let n = solid.triangles.len();
        let normals: Vec<DVec3> = (0..n).map(|t| solid.normal(t)).collect();
        let mut body = Self {
            points: solid.points.clone(),
            triangles: solid.triangles.clone(),
            normals,
            shell: vec![0; n],
            sag: vec![0.; n],
            order: (0..n as u32).collect(),
            ..Self::default()
        };
        for (i, shell) in solid.shells().iter().enumerate() {
            body.shells += 1;
            for &t in shell {
                body.shell[t as usize] = i as u32;
            }
        }
        let twins = twins(solid);
        body.closed = n > 0 && twins.iter().flatten().all(|&t| t != u32::MAX);
        body.normals_and_sag(solid, &twins);
        body.twins = twins;
        body.link();
        if n > 0 {
            let boxes: Vec<(DVec3, DVec3)> = (0..n)
                .map(|t| {
                    let [a, b, c] = body.corners(t as u32);
                    (a.min(b).min(c), a.max(b).max(c))
                })
                .collect();
            body.nodes.reserve(n);
            let mut order = std::mem::take(&mut body.order);
            body.split(&boxes, &mut order, 0);
            body.order = order;
            body.faces = body.order.iter().map(|&t| (body.corners(t), body.normals[t as usize])).collect();
            body.mark_shells();
        }
        body
    }
    pub fn corners(&self, triangle: u32) -> Tri {
        self.triangles[triangle as usize].map(|i| self.points[i as usize])
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn bounds(&self) -> Option<Bounds> {
        self.nodes.first().map(|n| Bounds { min: n.center - n.half, max: n.center + n.half })
    }
    /// How far the true surface stands off the facets at `p`, a point on
    /// triangle `t`, toward `way`. A drum lies on its side with its rim
    /// touching, but standing on its end it gains nothing.
    pub fn bulge(&self, t: u32, p: DVec3, way: DVec3) -> f64 {
        let way = way.normalize_or_zero();
        let edges: &[usize] = match tri::closest(p, self.corners(t)).1 {
            Feature::Face => &[],
            Feature::Edge(0) => &[0],
            Feature::Edge(1) => &[1],
            Feature::Edge(_) => &[2],
            Feature::Corner(0) => &[0, 2],
            Feature::Corner(1) => &[0, 1],
            Feature::Corner(_) => &[1, 2],
        };
        let near = edges.iter().map(|&k| self.twins[t as usize][k]).filter(|&n| n != u32::MAX);
        near.chain([t])
            .map(|t| t as usize)
            .filter(|&t| self.normals[t].dot(way) > 0.8)
            .fold(0., |most, t| self.sag[t].max(most))
    }
    /// How far a facet edge cuts into the open space of a bore. Zero elsewhere.
    pub fn chord(&self, triangle: u32, edge: usize) -> f64 {
        let own = self.sag[triangle as usize].min(0.);
        self.sag.get(self.twins[triangle as usize][edge] as usize).map_or(own, |s| own.min(*s))
    }
    pub fn neighbours(&self, point: u32) -> &[u32] {
        let i = point as usize;
        &self.links[self.starts[i] as usize..self.starts[i + 1] as usize]
    }

    fn mark_shells(&mut self) {
        let mut seen = 0;
        for t in 0..self.triangles.len() as u32 {
            // Shells are numbered by their first triangle.
            if self.shell[t as usize] != seen || seen as usize >= SHELLS {
                continue;
            }
            seen += 1;
            self.heads.push(self.triangles[t as usize][0]);
            let [a, b, c] = self.corners(t);
            let (from, inward) = ((a + b + c) / 3., -self.normals[t as usize]);
            if let Some(hit) = self.ray(from, inward, 1e-9, f64::INFINITY) {
                self.cores.push(from + inward * hit.distance * 0.5);
            }
        }
    }
    fn normals_and_sag(&mut self, solid: &Solid, twins: &[[u32; 3]]) {
        self.corner_normals = vec![DVec3::ZERO; self.points.len()];
        self.edge_normals = vec![[DVec3::ZERO; 3]; self.triangles.len()];
        for (t, twins) in twins.iter().enumerate() {
            let corners = self.corners(t as u32);
            let owner = solid.owner[t];
            let kind = solid.surfaces[owner as usize].kind;
            for k in 0..3 {
                let (p, q, r) = (corners[k], corners[(k + 1) % 3], corners[(k + 2) % 3]);
                let (u, v) = (q - p, r - p);
                let angle = u.cross(v).length().atan2(u.dot(v));
                self.corner_normals[self.triangles[t][k] as usize] += self.normals[t] * angle;
                self.edge_normals[t][k] = self.normals[t];
                let twin = twins[k];
                if twin == u32::MAX {
                    continue;
                }
                let other = self.normals[twin as usize];
                self.edge_normals[t][k] = self.normals[t] + other;
                if kind == SurfaceKind::Flat || solid.owner[twin as usize] != owner {
                    continue;
                }
                let bend = self.normals[t].cross(other);
                let turn = bend.length().atan2(self.normals[t].dot(other));
                if turn > SMOOTH || turn < 1e-6 {
                    continue;
                }
                // Facets of width w that turn by an angle a approximate an arc
                // whose middle stands w / 2 * tan(a / 4) off the chord.
                let width = v.reject_from(u).length();
                let sag = width * 0.5 * libm::tan(turn * 0.25);
                let signed = if bend.dot(u) >= 0. { sag } else { -sag };
                if signed.abs() > self.sag[t].abs() {
                    self.sag[t] = signed;
                }
            }
        }
    }
    fn link(&mut self) {
        let n = self.points.len();
        let mut pairs: Vec<(u32, u32)> =
            self.triangles.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).collect();
        pairs.extend(pairs.clone().into_iter().map(|(a, b)| (b, a)));
        pairs.sort_unstable();
        pairs.dedup();
        self.starts = vec![0; n + 1];
        for &(a, _) in &pairs {
            self.starts[a as usize + 1] += 1;
        }
        for i in 0..n {
            self.starts[i + 1] += self.starts[i];
        }
        self.links = pairs.into_iter().map(|(_, b)| b).collect();
    }
    fn split(&mut self, boxes: &[(DVec3, DVec3)], order: &mut [u32], base: usize) {
        let (mut lo, mut hi) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        let (mut near, mut far) = (lo, hi);
        for &t in order.iter() {
            let (a, b) = boxes[t as usize];
            (lo, hi) = (lo.min(a), hi.max(b));
            let c = a + b;
            (near, far) = (near.min(c), far.max(c));
        }
        let shell = self.shell[order[0] as usize];
        let one = order.iter().all(|&t| self.shell[t as usize] == shell);
        let at = self.nodes.len();
        self.nodes.push(Node {
            center: (lo + hi) * 0.5,
            // Rounding must never leave a corner outside its own box.
            half: (hi - lo) * 0.5 * (1. + 1e-12) + 1e-15,
            first: base as u32,
            count: order.len() as u32,
            shell: if one { shell } else { u32::MAX },
        });
        if order.len() <= LEAF {
            return;
        }
        let spread = (far - near).to_array();
        let axis = (0..3).fold(0, |a, b| if spread[b] > spread[a] { b } else { a });
        let middle = order.len() / 2;
        order.select_nth_unstable_by(middle, |&a, &b| {
            let c = |t: u32| {
                let (lo, hi) = boxes[t as usize];
                lo[axis] + hi[axis]
            };
            c(a).total_cmp(&c(b)).then(a.cmp(&b))
        });
        let (left, right) = order.split_at_mut(middle);
        self.split(boxes, left, base);
        self.nodes[at].first = self.nodes.len() as u32;
        self.nodes[at].count = 0;
        self.split(boxes, right, base + middle);
    }

    /// The nearest surface point within `limit`.
    pub fn nearest(&self, p: DVec3, limit: f64) -> Option<Near> {
        let mut best = limit * limit;
        let mut found: Option<(DVec3, Feature, u32)> = None;
        if self.nodes.is_empty() {
            return None;
        }
        let apart = |i: u32| {
            let n = &self.nodes[i as usize];
            ((p - n.center).abs() - n.half).max(DVec3::ZERO).length_squared()
        };
        // Median splits halve the count, so the tree is never deeper than this.
        let mut stack = [(0u32, 0f64); 40];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (i, bound) = stack[top];
            if bound > best {
                continue;
            }
            let n = &self.nodes[i as usize];
            if n.count == 0 {
                let (a, b) = (i + 1, n.first);
                let (da, db) = (apart(a), apart(b));
                let (near, far) = if db < da { ((b, db), (a, da)) } else { ((a, da), (b, db)) };
                if far.1 <= best {
                    stack[top] = far;
                    top += 1;
                }
                stack[top] = near;
                top += 1;
                continue;
            }
            for slot in n.first as usize..(n.first + n.count) as usize {
                let (corners, normal) = &self.faces[slot];
                // Nothing on a triangle is nearer than its plane.
                let above = (p - corners[0]).dot(*normal).abs() - 1e-12;
                if above > 0. && above * above > best * (1. + 1e-9) {
                    continue;
                }
                let t = self.order[slot];
                let (q, feature) = tri::closest(p, *corners);
                let d = p.distance_squared(q);
                if d < best || (found.is_none() && d <= best) {
                    best = d;
                    found = Some((q, feature, t));
                } else if d <= best * (1. + 1e-12)
                    && let Some(old) = found
                    && self.shell[old.2 as usize] != self.shell[t as usize]
                    && self.before(p, old)
                    && !self.before(p, (q, feature, t))
                {
                    // Two shells share this face, and one of them holds `p`.
                    found = Some((q, feature, t));
                }
            }
        }
        found.map(|(q, feature, t)| {
            let distance = best.sqrt();
            Near { signed: if self.before(p, (q, feature, t)) { distance } else { -distance }, point: q, triangle: t }
        })
    }
    /// Whether `p` lies on the outer side of the surface point nearest to it.
    fn before(&self, p: DVec3, (q, feature, t): (DVec3, Feature, u32)) -> bool {
        let n = match feature {
            Feature::Face => self.normals[t as usize],
            Feature::Edge(k) => self.edge_normals[t as usize][k as usize],
            Feature::Corner(k) => self.corner_normals[self.triangles[t as usize][k as usize] as usize],
        };
        (p - q).dot(n) >= 0.
    }

    /// The first surface along a ray, at least `from` and at most `to` away.
    pub fn ray(&self, origin: DVec3, direction: DVec3, from: f64, to: f64) -> Option<Hit> {
        let mut best = Hit { distance: to, triangle: u32::MAX };
        if self.nodes.is_empty() {
            return None;
        }
        let inverse = direction.recip();
        let mut stack = vec![0u32];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            let a = (n.center - n.half - origin) * inverse;
            let b = (n.center + n.half - origin) * inverse;
            // A ray inside a slab face gives NaN, which min and max discard.
            let enter = a.x.min(b.x).max(a.y.min(b.y)).max(a.z.min(b.z));
            let leave = a.x.max(b.x).min(a.y.max(b.y)).min(a.z.max(b.z));
            if enter > leave * (1. + 1e-12) + 1e-12 || leave < from || enter > best.distance {
                continue;
            }
            if n.count > 0 {
                for &t in &self.order[n.first as usize..(n.first + n.count) as usize] {
                    if let Some(d) = tri::ray(origin, direction, self.corners(t))
                        && d >= from
                        && d < best.distance
                    {
                        best = Hit { distance: d, triangle: t };
                    }
                }
            } else {
                stack.extend([n.first, i + 1]);
            }
        }
        (best.triangle != u32::MAX).then_some(best)
    }

    /// The smallest distance to another body, if it is under `limit`. `place`
    /// takes the other body's space to this one and must not scale.
    pub fn gap(&self, other: &Self, place: &DAffine3, limit: f64) -> Option<Gap> {
        self.approach(other, place, limit, false)
    }
    /// Whether another body is nearer than `limit`, which is quicker to say
    /// than how near.
    pub fn within(&self, other: &Self, place: &DAffine3, limit: f64) -> bool {
        self.approach(other, place, limit, true).is_some()
    }
    /// The smallest gap under `limit`, or with `any` the first one found.
    fn approach(&self, other: &Self, place: &DAffine3, limit: f64, any: bool) -> Option<Gap> {
        let mut best: Option<Gap> = None;
        let mut bound = limit;
        if self.nodes.is_empty() || other.nodes.is_empty() {
            return None;
        }
        let pairs = Pairs::new(place);
        let mut stack = vec![(pairs.apart(&self.nodes[0], &other.nodes[0]), 0u32, 0u32)];
        while let Some((d, i, j)) = stack.pop() {
            if d >= bound {
                continue;
            }
            let (a, b) = (&self.nodes[i as usize], &other.nodes[j as usize]);
            if a.count > 0 && b.count > 0 {
                let mut moved = [([DVec3::ZERO; 3], DVec3::ZERO); LEAF];
                let theirs = b.first as usize..(b.first + b.count) as usize;
                for (m, (corners, n)) in moved.iter_mut().zip(&other.faces[theirs.clone()]) {
                    *m = (corners.map(|p| place.transform_point3(p)), place.matrix3 * *n);
                }
                for slot in a.first as usize..(a.first + a.count) as usize {
                    let (p, m) = self.faces[slot];
                    for ((q, n), &t) in moved.iter().zip(&other.order[theirs.clone()]) {
                        // Most pairs are ruled out for much less than it costs
                        // to measure them.
                        if tri::apart(p, *q, m, *n) > bound {
                            continue;
                        }
                        let (d, from, to) = tri::between(p, *q, m, *n);
                        if d < bound {
                            bound = d;
                            best = Some(Gap { distance: d, from, to, triangles: [self.order[slot], t] });
                            if any {
                                return best;
                            }
                        }
                    }
                }
                if bound <= 0. {
                    break;
                }
                continue;
            }
            let mut next = children(self, i, other, j)
                .map(|(i, j)| (pairs.apart(&self.nodes[i as usize], &other.nodes[j as usize]), i, j));
            if next[0].0 < next[1].0 {
                next.swap(0, 1);
            }
            stack.extend(next);
        }
        best
    }

    /// The triangles that may reach into a box after `place`, in order.
    pub fn reaching(&self, place: &DAffine3, into: Bounds) -> Vec<u32> {
        let pairs = Pairs::new(place);
        let into = Node { center: into.center(), half: into.size() * 0.5, first: 0, count: 0, shell: 0 };
        let mut stack = if self.nodes.is_empty() { vec![] } else { vec![0u32] };
        let mut found = vec![];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if !pairs.meets(&into, n, 1e-9) {
                continue;
            }
            if n.count > 0 {
                found.extend(&self.order[n.first as usize..(n.first + n.count) as usize]);
            } else {
                stack.extend([n.first, i + 1]);
            }
        }
        found.sort_unstable();
        found
    }
    /// Visit triangle pairs whose boxes come within `reach` of each other.
    /// `enter` may skip a pair of nodes and `visit` returns false to stop.
    pub fn pairs(
        &self,
        other: &Self,
        place: &DAffine3,
        reach: f64,
        mut enter: impl FnMut(&Node, &Node) -> bool,
        mut visit: impl FnMut(u32, u32) -> bool,
    ) {
        if self.nodes.is_empty() || other.nodes.is_empty() {
            return;
        }
        let pairs = Pairs::new(place);
        let mut stack = vec![(0u32, 0u32)];
        while let Some((i, j)) = stack.pop() {
            let (a, b) = (&self.nodes[i as usize], &other.nodes[j as usize]);
            if !pairs.meets(a, b, reach) || !enter(a, b) {
                continue;
            }
            if a.count > 0 && b.count > 0 {
                for &s in &self.order[a.first as usize..(a.first + a.count) as usize] {
                    for &t in &other.order[b.first as usize..(b.first + b.count) as usize] {
                        if !visit(s, t) {
                            return;
                        }
                    }
                }
            } else {
                stack.extend(children(self, i, other, j));
            }
        }
    }
}

/// Open the larger node, or the only one that is a branch.
fn children(a: &Body, i: u32, b: &Body, j: u32) -> [(u32, u32); 2] {
    let (m, n) = (&a.nodes[i as usize], &b.nodes[j as usize]);
    if n.count > 0 || (m.count == 0 && m.half.max_element() >= n.half.max_element()) {
        [(m.first, j), (i + 1, j)]
    } else {
        [(i, n.first), (i, j + 1)]
    }
}

/// The triangle across each edge, `u32::MAX` at a hole or where more than two
/// triangles meet.
fn twins(solid: &Solid) -> Vec<[u32; 3]> {
    let mut edges: Vec<(u32, u32, bool, u32)> = Vec::with_capacity(solid.triangles.len() * 3);
    for (t, c) in solid.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            edges.push((a.min(b), a.max(b), a > b, (t * 3 + k) as u32));
        }
    }
    edges.sort_unstable();
    let mut out = vec![[u32::MAX; 3]; solid.triangles.len()];
    for group in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        if let [a, b] = group
            && a.2 != b.2
        {
            out[a.3 as usize / 3][a.3 as usize % 3] = b.3 / 3;
            out[b.3 as usize / 3][b.3 as usize % 3] = a.3 / 3;
        }
    }
    out
}

/// Box tests between two spaces.
struct Pairs {
    place: DAffine3,
    spread: DMat3,
}
impl Pairs {
    fn new(place: &DAffine3) -> Self {
        let m = place.matrix3;
        Self { place: *place, spread: DMat3::from_cols(m.x_axis.abs(), m.y_axis.abs(), m.z_axis.abs()) }
    }
    fn slack(&self, a: &Node, b: &Node) -> DVec3 {
        (self.place.transform_point3(b.center) - a.center).abs() - a.half - self.spread * b.half
    }
    fn meets(&self, a: &Node, b: &Node, reach: f64) -> bool {
        self.slack(a, b).max_element() <= reach
    }
    fn apart(&self, a: &Node, b: &Node) -> f64 {
        self.slack(a, b).max(DVec3::ZERO).length()
    }
}
