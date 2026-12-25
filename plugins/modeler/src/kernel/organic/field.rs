//! Signed distance to closed solids, and the smooth minimum that melts them
//! together. Everything here is a pure function of a point, so samples can be
//! taken in any order on any thread.
//!
//! The smooth minimum solves `sum(max(0, m + r - d_i)^2) = r^2` for `m`. For
//! two faces that meet at a right angle that is exactly a round fillet of
//! radius `r`, and it treats any number of shapes alike, whatever their order.
//! Shapes further away than `r` have no influence at all.
//!
//! A smooth minimum alone swells where two shapes run alongside each other,
//! because both are near. Gourmel et al., "A Gradient-Based Implicit Blend"
//! (2013), show that the blend should depend on the angle between the two
//! surfaces instead. Here the radius fades to nothing as they become parallel.
use crate::kernel::{
    check::{body::{Body, Near}, tri},
    shade::{facets, mates, shade},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;

/// Share of the way to the true curve for a point on a facet. Half is exact
/// for a circular arc. After Boubekeur and Alexa, "Phong Tessellation" (2008).
const PHONG: f64 = 0.5;
/// The most a curve may stand off an edge, as a share of its length. An arc
/// over 80 degrees, the sharpest that shades as smooth, stands off this much.
const SAG: f64 = 0.16;

/// A curve that stands off by more than this share of its facet needs a second
/// look for the point that belongs to it.
const COARSE: f64 = 0.01;

/// Along a facet the curve rises by up to four times this. It is what a
/// circle of 16 sides has.
const STEEP: f64 = 0.05;

/// One solid, ready to be measured from anywhere.
pub struct Source {
    pub body: Body,
    owner: Vec<u32>,
    /// Smooth normals at the corners of each triangle.
    normals: Vec<[DVec3; 3]>,
    /// How far the curve stands off the middle of each edge, positive outside.
    /// The first edge runs from the first corner to the second.
    arcs: Vec<[f64; 3]>,
    curved: Vec<bool>,
    /// No smooth surface stands further off its facets than this.
    pub lift: f64,
    /// The same where the facets are so coarse that the distance to the curve
    /// changes much faster than the point moves. Otherwise nothing.
    pub loose: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Negative inside.
    pub distance: f64,
    /// Direction in which the distance grows. Unit length.
    pub normal: DVec3,
    pub triangle: u32,
}

impl Source {
    pub fn new(solid: &Solid) -> Self {
        let normals = tangents(solid);
        let curved: Vec<bool> = solid.owner.iter().map(|&o| solid.surfaces[o as usize].kind != SurfaceKind::Flat).collect();
        let body = Body::new(solid);
        // An arc of length e whose normals turn by a stands e a / 8 off its chord.
        let mut arcs: Vec<[f64; 3]> = (0..curved.len())
            .map(|t| {
                let (c, n) = (body.corners(t as u32), normals[t]);
                [(0, 1), (1, 2), (2, 0)].map(|(i, j)| {
                    let (edge, most) = (c[j] - c[i], SAG * c[i].distance(c[j]));
                    if curved[t] { (edge.dot(n[j] - n[i]) * PHONG * 0.25).clamp(-most, most) } else { 0. }
                })
            })
            .collect();
        agree(solid, &normals, &curved, &mut arcs);
        let lift = arcs.iter().map(|a| a.iter().map(|x| x.abs()).sum()).fold(0., f64::max);
        let steep = |t: usize| {
            let c = body.corners(t as u32);
            (0..3).any(|k| arcs[t][k].abs() > STEEP * c[k].distance(c[(k + 1) % 3]))
        };
        let loose = if (0..arcs.len()).any(steep) { lift } else { 0. };
        Self { body, owner: solid.owner.clone(), normals, arcs, curved, lift, loose }
    }
    pub fn surface(&self, triangle: u32) -> u32 {
        self.owner[triangle as usize]
    }
    /// `hint` is any triangle, best the one nearest to the point before. It
    /// saves work and never changes the answer.
    pub fn sample(&self, p: DVec3, hint: u32) -> Option<Sample> {
        let near = self.body.nearest(p, self.bound(p, hint))?;
        let t = near.triangle as usize;
        let face = self.body.normals[t];
        let away = (p - near.point) / if near.signed == 0. { 1. } else { near.signed };
        if !self.curved[t] {
            let normal = if near.signed.abs() < 1e-9 { face } else { away.normalize_or(face) };
            return Some(Sample { distance: near.signed, normal, triangle: near.triangle });
        }
        let (lift, smooth) = self.lift(near.triangle, near.point);
        let away = if near.signed.abs() < 1e-9 { smooth } else { away.normalize_or(smooth) };
        // Off a facet's edge the direction to the edge is only an effect of
        // the facets. Off a real edge it is the shape.
        let normal = if away.dot(smooth) > 0.9 { smooth } else { away };
        Some(Sample { distance: near.signed - lift, normal, triangle: near.triangle })
    }
    fn bound(&self, p: DVec3, hint: u32) -> f64 {
        if (hint as usize) >= self.owner.len() {
            return f64::INFINITY;
        }
        p.distance(tri::closest(p, self.body.corners(hint)).0) * (1. + 1e-9) + 1e-12
    }
    /// How far the curve that the facets stand for lies outside a point on
    /// one of them, and the curve's normal there.
    fn lift(&self, triangle: u32, q: DVec3) -> (f64, DVec3) {
        let c = self.body.corners(triangle);
        let n = self.normals[triangle as usize];
        let w = weights(q, c);
        let smooth = (n[0] * w[0] + n[1] * w[1] + n[2] * w[2]).normalize_or(self.body.normals[triangle as usize]);
        // Boubekeur and Alexa's patch, written per edge. It is nothing at the
        // corners, which lie on the curve, and whole in the middle of an edge.
        let [a, b, c] = self.arcs[triangle as usize];
        (4. * (a * w[0] * w[1] + b * w[1] * w[2] + c * w[2] * w[0]), smooth)
    }
    /// The nearest point of the smooth surface, its normal and its triangle.
    /// `hint` is as in `sample`, and becomes the triangle found.
    pub fn project(&self, p: DVec3, hint: &mut u32) -> Option<(DVec3, DVec3, u32)> {
        let near = self.body.nearest(p, self.bound(p, *hint))?;
        *hint = near.triangle;
        if !self.curved[near.triangle as usize] {
            return Some((near.point, self.body.normals[near.triangle as usize], near.triangle));
        }
        let (mut near, mut lift, mut smooth) = (near, 0., DVec3::ZERO);
        for round in 0..3 {
            (lift, smooth) = self.lift(near.triangle, near.point);
            // A wide wedge of space is nearest to the same edge between two
            // coarse facets. Looking from below the curve instead of from on it
            // finds the place that belongs to the point, so points already on
            // the curve stay where they are and do not gather along the edges.
            if round == 2 || lift.abs() < COARSE * span(&self.body.corners(near.triangle)) || lift * near.signed <= 0. {
                break;
            }
            let Some(next) = self.body.nearest(p - smooth * lift, f64::INFINITY) else { break };
            near = Near { signed: near.signed, ..next };
        }
        *hint = near.triangle;
        Some((near.point + smooth * lift, smooth, near.triangle))
    }
}

/// Two facets that differ much in length see a different bend, and so a
/// different curve above the edge they share. The surface would jump there, and
/// a point beyond the edge is as near to one as to the other. Meet halfway.
fn agree(solid: &Solid, normals: &[[DVec3; 3]], curved: &[bool], arcs: &mut [[f64; 3]]) {
    let guess = arcs.to_vec();
    for (c, m) in mates(solid).into_iter().enumerate() {
        let (t, k, u, l) = (c / 3, c % 3, m as usize / 3, m as usize % 3);
        // Beyond a real edge the other surface has a curve of its own.
        let smooth = |a: usize, b: usize| normals[t][a].dot(normals[u][b]) > 0.5;
        if curved[t] && curved[u] && smooth(k, (l + 1) % 3) && smooth((k + 1) % 3, l) {
            arcs[t][k] = (guess[t][k] + guess[u][l]) * 0.5;
        }
    }
}

/// The normals of the curve at the corners of each triangle. Shading spreads a
/// bend evenly over both sides of an edge. Next to the short facets of a cap,
/// that would tilt the ends of a long straight limb and make it look like one
/// long arc, much too fat in the middle. So a facet heeds a neighbour only a
/// little that is much shorter across the bend: the curve is there.
fn tangents(solid: &Solid) -> Vec<[DVec3; 3]> {
    let shaded = shade(solid);
    let mut normals: Vec<[DVec3; 3]> = shaded.triangles.iter().map(|t| t.map(|i| shaded.normals[i as usize])).collect();
    let (of, facets) = facets(solid, &mates(solid));
    let kind = |f: u32| solid.surfaces[facets[f as usize].surface as usize].kind;
    let shades = normals.clone();
    let shade = |c: u32| shades[c as usize / 3][c as usize % 3];
    let mut order: Vec<(u32, u32)> = solid.triangles.iter().flatten().enumerate().map(|(c, &p)| (p, c as u32)).collect();
    order.sort_unstable();
    let mut spans: Vec<Span> = facets.iter().map(|f| Span::new(f.normal)).collect();
    for (t, &f) in of.iter().enumerate() {
        solid.corners(t).into_iter().for_each(|p| spans[f as usize].add(p));
    }
    let mut around: Vec<(u32, f64)> = vec![];
    for (point, &(_, c)) in order.chunk_by(|a, b| a.0 == b.0).flat_map(|p| p.iter().map(move |c| (p, c))) {
        let own = of[c as usize / 3];
        if !matches!(kind(own), SurfaceKind::Curved | SurfaceKind::Free) {
            continue;
        }
        around.clear();
        for &(_, d) in point {
            let f = of[d as usize / 3];
            if shade(d).distance_squared(shade(c)) > 1e-12 {
                continue;
            }
            // As shading weighs them.
            let weight = if kind(f) == SurfaceKind::Free { angle(solid, d) * facets[f as usize].area } else { 1. };
            match around.iter_mut().find(|x| x.0 == f) {
                Some(x) if kind(f) == SurfaceKind::Free => x.1 += weight,
                Some(_) => {}
                None => around.push((f, weight)),
            }
        }
        if around.iter().any(|x| kind(x.0) != kind(own)) {
            continue;
        }
        let (normal, at) = (|f: u32| facets[f as usize].normal, solid.points[point[0].0 as usize]);
        let heed = |f: u32| {
            let bend = normal(own).cross(normal(f));
            if f == own || bend.length_squared() < 1e-12 {
                return 1.;
            }
            let long = |f: u32| spans[f as usize].from(at, bend.cross(normal(f)).normalize_or_zero());
            (long(f) / long(own).max(1e-12)).min(1.).powi(2)
        };
        let heeds: Vec<f64> = around.iter().map(|x| heed(x.0)).collect();
        if heeds.iter().any(|&h| h < 1.) {
            let parts = || around.iter().zip(&heeds).map(|(&(f, w), &h)| (normal(f) * w, h));
            let (even, heeded): (DVec3, DVec3) = (parts().map(|x| x.0).sum(), parts().map(|x| x.0 * x.1).sum());
            let n = shade(c) + heeded.normalize_or_zero() - even.normalize_or_zero();
            normals[c as usize / 3][c as usize % 3] = n.normalize_or(shade(c));
        }
    }
    normals
}
/// How far a facet reaches, in a few directions within its plane.
struct Span {
    ways: [DVec3; Span::WAYS],
    ends: [[f64; 2]; Span::WAYS],
}
impl Span {
    const WAYS: usize = 12;
    fn new(normal: DVec3) -> Self {
        let (u, v) = normal.any_orthonormal_pair();
        let way = |k: usize| {
            let turn = std::f64::consts::PI * k as f64 / Self::WAYS as f64;
            u * libm::cos(turn) + v * libm::sin(turn)
        };
        Self { ways: std::array::from_fn(way), ends: [[f64::INFINITY, f64::NEG_INFINITY]; Self::WAYS] }
    }
    fn add(&mut self, p: DVec3) {
        for (way, [low, high]) in self.ways.iter().zip(&mut self.ends) {
            let x = p.dot(*way);
            (*low, *high) = (low.min(x), high.max(x));
        }
    }
    /// The distance from a corner of the facet to its far side.
    fn from(&self, p: DVec3, way: DVec3) -> f64 {
        let near = |k: usize| self.ways[k].dot(way).abs();
        let k = (1..Self::WAYS).fold(0, |m, k| if near(k) > near(m) { k } else { m });
        let x = p.dot(self.ways[k]);
        (self.ends[k][1] - x).max(x - self.ends[k][0])
    }
}
fn angle(solid: &Solid, c: u32) -> f64 {
    let (p, k) = (solid.corners(c as usize / 3), c as usize % 3);
    let (a, b) = (p[(k + 1) % 3] - p[k], p[(k + 2) % 3] - p[k]);
    libm::atan2(a.cross(b).length(), a.dot(b))
}

fn span(c: &[DVec3; 3]) -> f64 {
    c[0].distance(c[1]).max(c[1].distance(c[2])).max(c[2].distance(c[0]))
}

/// Barycentric weights of a point on a triangle. Slivers fall back to the
/// nearest corner.
fn weights(q: DVec3, [a, b, c]: [DVec3; 3]) -> [f64; 3] {
    let (u, v, w) = (b - a, c - a, q - a);
    let (uu, uv, vv, wu, wv) = (u.dot(u), u.dot(v), v.dot(v), w.dot(u), w.dot(v));
    let det = uu * vv - uv * uv;
    if det <= 1e-14 * uu * vv {
        let d = [a, b, c].map(|p| p.distance_squared(q));
        let k = (0..3).fold(0, |m, k| if d[k] < d[m] { k } else { m });
        return [0, 1, 2].map(|i| f64::from(u8::from(i == k)));
    }
    let s = ((vv * wu - uv * wv) / det).clamp(0., 1.);
    let t = ((uu * wv - uv * wu) / det).clamp(0., 1.);
    let r = (1. - s - t).max(0.);
    let sum = r + s + t;
    [r / sum, s / sum, t / sum]
}

/// One input of the smooth minimum.
#[derive(Clone, Copy, Debug)]
pub struct Term {
    pub distance: f64,
    pub normal: DVec3,
    pub item: u32,
    pub triangle: u32,
}

/// Value and direction of the smooth minimum. `terms` is sorted on the way,
/// so its first entry is the nearest afterwards.
pub fn melt(terms: &mut [Term], radius: f64) -> (f64, DVec3) {
    if terms.is_empty() {
        return (f64::INFINITY, DVec3::Y);
    }
    // Item numbers only break exact ties, where either answer is the same.
    terms.sort_unstable_by(|a, b| a.distance.total_cmp(&b.distance).then(a.item.cmp(&b.item)));
    let first = terms[0].distance;
    let close = terms.iter().take_while(|t| t.distance < first + radius).count();
    if close < 2 || radius <= 0. {
        return (first, terms[0].normal);
    }
    let near = &terms[..close];
    // Pairs count by how much both of them take part.
    let part = |t: &Term| (first + radius - t.distance) * (first + radius - t.distance);
    let (mut sum, mut total) = (0., 0.);
    for (i, a) in near.iter().enumerate() {
        for b in &near[i + 1..] {
            let w = part(a) * part(b);
            // Twice the squared sine of half the angle between the surfaces.
            let open = (1. - a.normal.dot(b.normal)).clamp(0., 2.);
            sum += w * open.sqrt().min(1.);
            total += w;
        }
    }
    let r = if total > 0. { radius * sum / total } else { 0. };
    if r <= 1e-9 * radius {
        return (first, terms[0].normal);
    }
    // Add shapes in order of distance until the next one is out of reach.
    let (mut n, mut s, mut q) = (0., 0., 0.);
    let mut m = first;
    for t in near {
        if t.distance >= m + r {
            break;
        }
        let d = t.distance - first;
        n += 1.;
        s += d;
        q += d * d;
        // n x^2 - 2 s x + q = r^2 with x = m + r - first. Take the larger root.
        let x = (s + (s * s - n * (q - r * r)).max(0.).sqrt()) / n;
        m = first + x - r;
    }
    let mut normal = DVec3::ZERO;
    for t in near {
        normal += t.normal * (m + r - t.distance).max(0.);
    }
    (m, normal.normalize_or(terms[0].normal))
}

/// Room to work in, and what each source answered last.
#[derive(Default)]
pub struct Scratch {
    terms: Vec<Term>,
    last: Vec<Last>,
}
impl Scratch {
    /// The last triangle, for work with a single source.
    pub fn hint(&mut self) -> &mut u32 {
        if self.last.is_empty() {
            self.last.push(Last::NONE);
        }
        &mut self.last[0].triangle
    }
}
#[derive(Clone, Copy)]
struct Last {
    triangle: u32,
    at: DVec3,
    distance: f64,
}
impl Last {
    const NONE: Self = Self { triangle: u32::MAX, at: DVec3::ZERO, distance: f64::NEG_INFINITY };
}

/// The whole blend as one distance field.
pub struct Field {
    pub sources: Vec<Source>,
    /// How many of the sources add material. The rest remove it.
    pub solid: usize,
    pub radius: f64,
}
/// The field at one point.
#[derive(Clone, Copy, Debug)]
pub struct Value {
    pub distance: f64,
    pub normal: DVec3,
    /// The source whose surface this belongs to, and its triangle.
    pub item: u32,
    pub triangle: u32,
}

/// Anything with a distance to its surface that can be turned into a mesh.
pub trait Distance: Sync {
    /// See [`Field::at`].
    fn at(&self, p: DVec3, items: &[u32], scratch: &mut Scratch) -> Value;
    /// See [`Field::relevant`].
    fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>>;
    fn everything(&self) -> Vec<u32>;
    /// How far the surface may bulge out of the box it is known to fill.
    fn bulge(&self) -> f64 {
        0.
    }
    /// How much two distances may differ beyond the way between their places.
    fn loose(&self, _items: &[u32]) -> f64 {
        0.
    }
}
impl Distance for Field {
    fn at(&self, p: DVec3, items: &[u32], scratch: &mut Scratch) -> Value {
        self.at(p, items, scratch)
    }
    fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        self.relevant(p, reach, items)
    }
    fn everything(&self) -> Vec<u32> {
        self.everything()
    }
    fn bulge(&self) -> f64 {
        self.sources[..self.solid].iter().map(|s| s.lift).fold(0., f64::max)
    }
    fn loose(&self, items: &[u32]) -> f64 {
        items.iter().map(|&i| 2. * self.sources[i as usize].loose).fold(0., f64::max)
    }
}

impl Field {
    /// `items` lists the sources that can matter here, in order.
    pub fn at(&self, p: DVec3, items: &[u32], scratch: &mut Scratch) -> Value {
        let Scratch { terms, last } = scratch;
        last.resize(self.sources.len(), Last::NONE);
        let split = items.partition_point(|&i| (i as usize) < self.solid);
        let mut read = |i: u32, terms: &mut Vec<Term>, least: &mut f64| {
            let (source, last) = (&self.sources[i as usize], &mut last[i as usize]);
            // A distance changes no faster than the point moves. A shape that
            // is surely out of reach of the nearest one has no influence.
            if last.distance - 2. * source.lift - last.at.distance(p) > *least + self.radius {
                return;
            }
            if let Some(s) = source.sample(p, last.triangle) {
                *last = Last { triangle: s.triangle, at: p, distance: s.distance };
                *least = least.min(s.distance);
                terms.push(Term { distance: s.distance, normal: s.normal, item: i, triangle: s.triangle });
            }
        };
        terms.clear();
        let mut least = f64::INFINITY;
        items[..split].iter().for_each(|&i| read(i, terms, &mut least));
        let (distance, normal) = melt(terms, self.radius);
        let nearest = terms.first().map_or((0, 0), |t| (t.item, t.triangle));
        if split == items.len() {
            return Value { distance, normal, item: nearest.0, triangle: nearest.1 };
        }
        // Taking away is melting the empty space together.
        terms.clear();
        terms.push(Term { distance: -distance, normal: -normal, item: nearest.0, triangle: nearest.1 });
        let mut least = -distance;
        items[split..].iter().for_each(|&i| read(i, terms, &mut least));
        let (distance, normal) = melt(terms, self.radius);
        Value { distance: -distance, normal: -normal, item: terms[0].item, triangle: terms[0].triangle }
    }
    pub fn everything(&self) -> Vec<u32> {
        (0..self.sources.len() as u32).collect()
    }
    /// The sources that can shape the surface within `reach` of `p`, or None
    /// where there is no surface. Each comes with its triangle nearest to a
    /// point close by, which then becomes the one nearest to `p`.
    pub fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        let split = items.partition_point(|&(i, _)| (i as usize) < self.solid);
        let near = |&(i, hint): &(u32, u32)| {
            let s = &self.sources[i as usize];
            s.body.nearest(p, s.bound(p, hint)).map_or((f64::INFINITY, u32::MAX), |n| (n.signed, n.triangle))
        };
        let (all, found): (Vec<f64>, Vec<u32>) = items.iter().map(near).unzip();
        // Blending moves the surface by less than the radius.
        let slack = 1.02 * reach + 0.7 * self.radius;
        // The curves lie off the facets by up to `lift`, to either side.
        let lift = |k: usize| self.sources[items[k].0 as usize].lift;
        let least = |from: usize, to: usize, side: f64| (from..to).map(|k| all[k] + side * lift(k)).fold(f64::INFINITY, f64::min);
        let (near, cut) = ([least(0, split, -1.), least(0, split, 1.)], [least(split, all.len(), -1.), least(split, all.len(), 1.)]);
        if near[0] > slack || (near[1] < -slack && cut[0] > slack) || cut[1] < -slack {
            return None;
        }
        let limit = near[1] + 2. * slack + self.radius;
        let keep = |k: usize| all[k] - lift(k) <= if k < split { limit } else { 2. * slack + self.radius };
        Some(items.iter().enumerate().filter(|&(k, _)| keep(k)).map(|(k, i)| (i.0, found[k])).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn term(distance: f64, normal: DVec3, item: u32) -> Term {
        Term { distance, normal, item, triangle: 0 }
    }
    #[test]
    fn a_right_angle_melts_into_a_round_fillet() {
        // Walls at x = 0 and y = 0 with a fillet of radius 1 centred on (1, 1).
        for degrees in [185., 200., 225., 260.] {
            let a = f64::to_radians(degrees);
            let p = DVec3::new(1. + a.cos(), 1. + a.sin(), 0.);
            let (d, n) = melt(&mut [term(p.x, DVec3::X, 0), term(p.y, DVec3::Y, 1)], 1.);
            assert!(d.abs() < 1e-12, "{degrees}: {d}");
            assert!(n.distance(DVec3::new(-a.cos(), -a.sin(), 0.)) < 1e-9, "the normal points at the centre");
        }
        // Beyond the radius nothing changes.
        let far = melt(&mut [term(0.2, DVec3::X, 0), term(1.3, DVec3::Y, 1)], 1.);
        assert_eq!(far, (0.2, DVec3::X));
    }
    #[test]
    fn the_order_of_shapes_does_not_matter_and_parallel_ones_do_not_swell() {
        let a = [term(0.1, DVec3::X, 0), term(0.3, DVec3::Y, 1), term(0.25, DVec3::Z, 2)];
        let (mut p, mut q) = (a, [a[2], a[0], a[1]]);
        assert_eq!(melt(&mut p, 0.5), melt(&mut q, 0.5));
        assert_eq!(melt(&mut [term(0.1, DVec3::X, 0), term(0.1, DVec3::X, 1)], 0.5).0, 0.1);
    }
}
