//! Charts for surfaces that curve two ways, such as a bent pipe or a body.
//!
//! A patch is opened along its best hidden line when it is a tube, then laid
//! flat with the least change of angles (Lévy, Petitjean, Ray and Maillot,
//! "Least Squares Conformal Maps", 2002). That leaves sizes free, so a second
//! step brings every triangle close to its real size (Liu, Zhang, Xu, Gotsman
//! and Gortler, "A Local/Global Approach to Mesh Parameterization", 2008). A
//! patch with a sharp tip is cut open from its rim to there, as Gu, Gortler
//! and Hoppe do ("Geometry Images", 2002). One that still stretches too much
//! or covers itself is halved and tried again.
use super::{
    CREASE, Shape,
    grow::{Chart, Cover, STRETCH, VIEW, stretch},
};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap},
};

const NONE: u32 = u32::MAX;
/// Cuts to sharp tips before a patch is halved.
const CUTS: usize = 3;
/// The share of a patch that may stretch too much for such a cut to help.
const TIP: f64 = 0.2;
/// Triangles of a free patch face within this of its middle.
const CONE: f64 = 0.55;

/// The mesh and its half edge partners.
pub struct Skin<'a> {
    pub solid: Shape<'a>,
    pub mates: &'a [u32],
}

pub fn lay(skin: &Skin, triangles: Vec<u32>, limit: f64) -> Vec<Chart> {
    split(skin, &triangles, limit, 0)
}
fn split(skin: &Skin, triangles: &[u32], limit: f64, depth: u32) -> Vec<Chart> {
    let one = |list: Vec<u32>| {
        if let Some(chart) = skin.flatten(&list, limit) {
            return vec![chart];
        }
        if list.len() == 1 || depth > 24 {
            return list.iter().map(|&t| skin.alone(t)).collect();
        }
        let (a, b) = skin.halve(&list);
        let (mut a, b) = rayon::join(|| split(skin, &a, limit, depth + 1), || split(skin, &b, limit, depth + 1));
        a.extend(b);
        a
    };
    let lists: Vec<Vec<Chart>> = skin.islands(triangles).into_par_iter().map(one).collect();
    lists.into_iter().flatten().collect()
}

/// Split an organic surface into patches that each face one way.
pub fn patches(skin: &Skin, triangles: &[u32]) -> Vec<Vec<u32>> {
    let s = skin.solid;
    let view = VIEW.normalize();
    let inside: HashMap<u32, usize> = triangles.iter().enumerate().map(|(i, &t)| (t, i)).collect();
    let normals: Vec<DVec3> = triangles.iter().map(|&t| s.normal(t as usize)).collect();
    let mut of = vec![usize::MAX; triangles.len()];
    let mut order: Vec<usize> = (0..triangles.len()).collect();
    order.sort_by(|&a, &b| normals[b].dot(view).total_cmp(&normals[a].dot(view)).then(a.cmp(&b)));
    let mut out: Vec<Vec<u32>> = vec![];
    for seed in order {
        if of[seed] != usize::MAX {
            continue;
        }
        let id = out.len();
        let mut heap = BinaryHeap::from([(Reverse(0u64), seed)]);
        let mut mean = normals[seed];
        let mut list = vec![];
        let start = middle(s, triangles[seed]);
        while let Some((_, i)) = heap.pop() {
            if of[i] != usize::MAX || normals[i].dot(mean.normalize_or(view)) < CONE {
                continue;
            }
            of[i] = id;
            list.push(triangles[i]);
            mean += s.cross(triangles[i] as usize);
            for (_, g) in skin.around(triangles[i]) {
                if let Some(&j) = inside.get(&g)
                    && of[j] == usize::MAX
                    && normals[i].dot(normals[j]) > libm::cos(CREASE)
                {
                    let d = middle(s, g).distance(start);
                    heap.push((Reverse((d * 1e9) as u64), j));
                }
            }
        }
        list.sort_unstable();
        out.push(list);
    }
    out
}

fn middle(s: Shape, t: u32) -> DVec3 {
    s.corners(t as usize).into_iter().sum::<DVec3>() / 3.
}

/// A patch cut open: one vertex for each group of corners that stay joined.
struct Open {
    vertex: Vec<[u32; 3]>,
    count: usize,
}

impl Skin<'_> {
    /// Neighbours of a triangle as (half edge, triangle).
    fn around(&self, t: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        (t * 3..t * 3 + 3).filter_map(|h| {
            let m = self.mates[h as usize];
            (m != NONE).then_some((h, m / 3))
        })
    }
    fn islands(&self, triangles: &[u32]) -> Vec<Vec<u32>> {
        let mut left: BTreeMap<u32, bool> = triangles.iter().map(|&t| (t, false)).collect();
        let mut out = vec![];
        for &seed in triangles {
            if left[&seed] {
                continue;
            }
            left.insert(seed, true);
            let mut list = vec![seed];
            let mut i = 0;
            while i < list.len() {
                for (_, g) in self.around(list[i]) {
                    if left.get(&g) == Some(&false) {
                        left.insert(g, true);
                        list.push(g);
                    }
                }
                i += 1;
            }
            list.sort_unstable();
            out.push(list);
        }
        out
    }
    fn alone(&self, t: u32) -> Chart {
        let [a, b, c] = self.solid.corners(t as usize);
        let x = (b - a).normalize_or(DVec3::X);
        let y = self.solid.normal(t as usize).cross(x);
        let uv = [a, b, c].map(|p| DVec2::new((p - a).dot(x), (p - a).dot(y)));
        Chart { triangles: vec![t], uv: vec![uv], outline: vec![[uv[0], uv[1]], [uv[1], uv[2]], [uv[2], uv[0]]] }
    }
    /// Distances over the triangles from one of them, by place in the list.
    fn spread(&self, list: &[u32], seeds: &[usize]) -> Vec<(f64, usize)> {
        let place: HashMap<u32, usize> = list.iter().enumerate().map(|(i, &t)| (t, i)).collect();
        let mut far = vec![(f64::INFINITY, 0); list.len()];
        let mut heap = BinaryHeap::new();
        for (k, &s) in seeds.iter().enumerate() {
            far[s] = (0., k);
            heap.push((Reverse(0u64), s));
        }
        // Whole nanometres keep the order exact.
        while let Some((Reverse(d), i)) = heap.pop() {
            if d as f64 * 1e-9 > far[i].0 + 1e-9 {
                continue;
            }
            for (_, g) in self.around(list[i]) {
                let Some(&j) = place.get(&g) else { continue };
                let next = far[i].0 + middle(self.solid, list[i]).distance(middle(self.solid, g));
                if next + 1e-9 < far[j].0 {
                    far[j] = (next, far[i].1);
                    heap.push((Reverse((next * 1e9) as u64), j));
                }
            }
        }
        far
    }
    fn halve(&self, list: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let last = |far: &[(f64, usize)]| (0..far.len()).fold(0, |m, i| if far[i].0 > far[m].0 { i } else { m });
        let a = last(&self.spread(list, &[0]));
        let b = last(&self.spread(list, &[a]));
        if a == b {
            return (list[..list.len() / 2].to_vec(), list[list.len() / 2..].to_vec());
        }
        let far = self.spread(list, &[a, b]);
        let pick = |k: usize| (0..list.len()).filter(|&i| far[i].1 == k).map(|i| list[i]).collect();
        (pick(0), pick(1))
    }
    fn flatten(&self, list: &[u32], limit: f64) -> Option<Chart> {
        let place: HashMap<u32, u32> = list.iter().enumerate().map(|(i, &t)| (t, i as u32)).collect();
        let mut loops = self.loops(list, &place);
        if loops.is_empty() {
            return None;
        }
        loops.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut cut: Vec<[u32; 2]> = vec![];
        if loops.len() > 1 && loops[1].0 > loops[0].0 * 0.12 {
            let (path, length) = self.path(list, &loops[0].1, &loops[1].1)?;
            if length > limit {
                return None;
            }
            cut = path.windows(2).map(|w| [w[0].min(w[1]), w[0].max(w[1])]).collect();
            cut.sort_unstable();
        }
        let mut rim: Vec<u32> = loops.iter().flat_map(|l| l.1.iter().copied()).chain(cut.iter().flatten().copied()).collect();
        for _ in 0..=CUTS {
            let open = self.open(list, &place, &cut);
            let first = self.conformal(list, &open)?;
            let uv = self.even(list, &open, first)?;
            let tip = match self.judge(list, &open, &uv) {
                Ok(chart) => return Some(chart),
                Err(worst) => worst.filter(|p| !rim.contains(p))?,
            };
            let (path, length) = self.path(list, &rim, &[tip])?;
            if length > limit {
                return None;
            }
            cut.extend(path.windows(2).map(|w| [w[0].min(w[1]), w[0].max(w[1])]));
            cut.sort_unstable();
            rim.extend(path);
        }
        None
    }
    /// Boundary loops with their lengths and points.
    fn loops(&self, list: &[u32], place: &HashMap<u32, u32>) -> Vec<(f64, Vec<u32>)> {
        let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &t in list {
            let c = self.solid.triangles[t as usize];
            for k in 0..3 {
                let m = self.mates[t as usize * 3 + k];
                if m == NONE || !place.contains_key(&(m / 3)) {
                    next.entry(c[k]).or_default().push(c[(k + 1) % 3]);
                }
            }
        }
        let mut out = vec![];
        while let Some((&start, _)) = next.iter().find(|(_, v)| !v.is_empty()) {
            let (mut at, mut points, mut length) = (start, vec![], 0.);
            while let Some(to) = next.get_mut(&at).and_then(Vec::pop) {
                length += self.solid.points[at as usize].distance(self.solid.points[to as usize]);
                points.push(at);
                at = to;
            }
            out.push((length, points));
        }
        out
    }
    /// The cheapest line between two loops, along edges that face away from
    /// the viewer where it can.
    fn path(&self, list: &[u32], from: &[u32], to: &[u32]) -> Option<(Vec<u32>, f64)> {
        let s = self.solid;
        let view = VIEW.normalize();
        let mut edges: BTreeMap<u32, Vec<(u32, f64)>> = BTreeMap::new();
        for &t in list {
            let c = s.triangles[t as usize];
            let seen = 1. + 3. * (s.normal(t as usize).dot(view) + 0.6).max(0.);
            for k in 0..3 {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                let d = s.points[a as usize].distance(s.points[b as usize]) * seen;
                edges.entry(a).or_default().push((b, d));
                edges.entry(b).or_default().push((a, d));
            }
        }
        let mut far: HashMap<u32, (u64, u32)> = HashMap::new();
        let mut heap = BinaryHeap::new();
        for &p in from {
            far.insert(p, (0, NONE));
            heap.push(Reverse((0u64, p)));
        }
        while let Some(Reverse((d, p))) = heap.pop() {
            if far[&p].0 < d {
                continue;
            }
            if to.contains(&p) {
                let (mut path, mut at, mut length) = (vec![p], p, 0.);
                while far[&at].1 != NONE {
                    let up = far[&at].1;
                    length += s.points[at as usize].distance(s.points[up as usize]);
                    path.push(up);
                    at = up;
                }
                return Some((path, length));
            }
            for &(q, w) in &edges[&p] {
                let next = d + (w * 1e9) as u64 + 1;
                if far.get(&q).is_none_or(|f| next < f.0) {
                    far.insert(q, (next, p));
                    heap.push(Reverse((next, q)));
                }
            }
        }
        None
    }
    fn open(&self, list: &[u32], place: &HashMap<u32, u32>, cut: &[[u32; 2]]) -> Open {
        let mut root: Vec<u32> = (0..list.len() as u32 * 3).collect();
        fn find(root: &mut [u32], mut i: u32) -> u32 {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        }
        for (i, &t) in list.iter().enumerate() {
            let c = self.solid.triangles[t as usize];
            for k in 0..3 {
                let m = self.mates[t as usize * 3 + k];
                let Some(&j) = (m != NONE).then(|| place.get(&(m / 3))).flatten() else { continue };
                let (a, b) = (c[k], c[(k + 1) % 3]);
                if cut.binary_search(&[a.min(b), a.max(b)]).is_ok() {
                    continue;
                }
                // The mate leaves the corner this edge arrives at.
                let (i, k, n) = (i as u32 * 3, k as u32, m % 3);
                for (x, y) in [(i + k, j * 3 + (n + 1) % 3), (i + (k + 1) % 3, j * 3 + n)] {
                    let (x, y) = (find(&mut root, x), find(&mut root, y));
                    root[x.max(y) as usize] = x.min(y);
                }
            }
        }
        let mut number: HashMap<u32, u32> = HashMap::new();
        let vertex = (0..list.len() as u32)
            .map(|i| {
                [0, 1, 2].map(|k| {
                    let r = find(&mut root, i * 3 + k);
                    let n = number.len() as u32;
                    *number.entry(r).or_insert(n)
                })
            })
            .collect();
        Open { vertex, count: number.len() }
    }
    /// Minimise the change of angles by conjugate gradients, with two far
    /// points held in place.
    fn conformal(&self, list: &[u32], open: &Open) -> Option<Vec<DVec2>> {
        let s = self.solid;
        let n = open.count;
        let mut points = vec![DVec3::ZERO; n];
        for (i, &t) in list.iter().enumerate() {
            for k in 0..3 {
                points[open.vertex[i][k] as usize] = s.points[s.triangles[t as usize][k] as usize];
            }
        }
        // Opposite sides of each triangle as complex weights.
        let weights: Vec<[DVec2; 3]> = list
            .iter()
            .map(|&t| {
                let [a, b, c] = s.corners(t as usize);
                let normal = s.cross(t as usize);
                let (x, area) = ((b - a).normalize_or(DVec3::X), normal.length().max(1e-18));
                let y = (normal / area).cross(x);
                let z = [a, b, c].map(|p| DVec2::new((p - a).dot(x), (p - a).dot(y)));
                [z[2] - z[1], z[0] - z[2], z[1] - z[0]].map(|w| w / area.sqrt())
            })
            .collect();
        let far = |from: DVec3| (0..n).fold(0, |m, i| if points[i].distance_squared(from) > points[m].distance_squared(from) { i } else { m });
        let a = far(points[0]);
        let b = far(points[a]);
        if a == b {
            return None;
        }
        let axis = points[b] - points[a];
        // A first guess: the shape seen from its average side.
        let normal: DVec3 = list.iter().map(|&t| s.cross(t as usize)).sum();
        let up = normal.cross(axis).normalize_or(axis.any_orthonormal_vector());
        let along = axis.normalize();
        let mut x: Vec<DVec2> = points.iter().map(|&p| DVec2::new((p - points[a]).dot(along), (p - points[a]).dot(up))).collect();
        let mul = |a: DVec2, b: DVec2| DVec2::new(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
        // Gradient of the energy, zero where a point is held.
        let apply = |x: &[DVec2], out: &mut Vec<DVec2>| {
            out.clear();
            out.resize(n, DVec2::ZERO);
            for (v, w) in open.vertex.iter().zip(&weights) {
                let r = (0..3).map(|k| mul(w[k], x[v[k] as usize])).sum::<DVec2>();
                for k in 0..3 {
                    out[v[k] as usize] += mul(DVec2::new(w[k].x, -w[k].y), r);
                }
            }
            (out[a], out[b]) = (DVec2::ZERO, DVec2::ZERO);
        };
        let mut scale = vec![1e-30; n];
        for (v, w) in open.vertex.iter().zip(&weights) {
            (0..3).for_each(|k| scale[v[k] as usize] += w[k].length_squared());
        }
        let mut r = vec![];
        apply(&x, &mut r);
        r.iter_mut().for_each(|r| *r = -*r);
        let mut z: Vec<DVec2> = r.iter().zip(&scale).map(|(r, s)| *r / *s).collect();
        let mut p = z.clone();
        let dot = |a: &[DVec2], b: &[DVec2]| a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum::<f64>();
        let mut rz = dot(&r, &z);
        let (first, mut q) = (rz, vec![]);
        for _ in 0..(n * 2).clamp(50, 3000) {
            if rz <= first * 1e-13 || rz < 1e-26 {
                break;
            }
            apply(&p, &mut q);
            let step = rz / dot(&p, &q).max(1e-300);
            for i in 0..n {
                x[i] += p[i] * step;
                r[i] -= q[i] * step;
                z[i] = r[i] / scale[i];
            }
            let next = dot(&r, &z);
            let keep = next / rz;
            rz = next;
            p.iter_mut().zip(&z).for_each(|(p, z)| *p = *z + *p * keep);
        }
        x.iter().all(|p| p.is_finite()).then_some(x)
    }
    /// Alternate between the best turn of every triangle and the positions
    /// that agree with those turns.
    fn even(&self, list: &[u32], open: &Open, mut x: Vec<DVec2>) -> Option<Vec<DVec2>> {
        let n = open.count;
        // Each triangle flat in its own plane, and half cotangents of the
        // angles across from its sides.
        let flat: Vec<[DVec2; 3]> = list.iter().map(|&t| self.alone(t).uv[0]).collect();
        let weights: Vec<[f64; 3]> = flat
            .iter()
            .map(|p| {
                [0, 1, 2].map(|k| {
                    let (a, b) = (p[k] - p[(k + 2) % 3], p[(k + 1) % 3] - p[(k + 2) % 3]);
                    (a.dot(b) / a.perp_dot(b).max(1e-18)).clamp(0.02, 20.) * 0.5
                })
            })
            .collect();
        let area = |uv: [DVec2; 3]| (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]);
        let real: f64 = flat.iter().map(|&f| area(f)).sum();
        let now: f64 = open.vertex.iter().map(|v| area(v.map(|i| x[i as usize]))).sum();
        if now <= 0. {
            return None;
        }
        let grow = (real / now).sqrt();
        x.iter_mut().for_each(|p| *p *= grow);
        let mut scale = vec![1e-12; n];
        for (v, w) in open.vertex.iter().zip(&weights) {
            for k in 0..3 {
                scale[v[k] as usize] += w[k];
                scale[v[(k + 1) % 3] as usize] += w[k];
            }
        }
        let apply = |x: &[DVec2], out: &mut Vec<DVec2>| {
            out.clear();
            out.resize(n, DVec2::ZERO);
            for (v, w) in open.vertex.iter().zip(&weights) {
                for k in 0..3 {
                    let (a, b) = (v[k] as usize, v[(k + 1) % 3] as usize);
                    let pull = (x[a] - x[b]) * w[k];
                    out[a] += pull;
                    out[b] -= pull;
                }
            }
        };
        let dot = |a: &[DVec2], b: &[DVec2]| a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum::<f64>();
        let (mut have, mut q) = (vec![], vec![]);
        for _ in 0..12 {
            let mut want = vec![DVec2::ZERO; n];
            for ((v, w), p) in open.vertex.iter().zip(&weights).zip(&flat) {
                let side = |k: usize| (p[k] - p[(k + 1) % 3], x[v[k] as usize] - x[v[(k + 1) % 3] as usize]);
                let turn = (0..3)
                    .map(|k| {
                        let (a, b) = side(k);
                        DVec2::new(a.dot(b), a.perp_dot(b)) * w[k]
                    })
                    .sum::<DVec2>()
                    .normalize_or(DVec2::X);
                for k in 0..3 {
                    let pull = turn.rotate(side(k).0) * w[k];
                    want[v[k] as usize] += pull;
                    want[v[(k + 1) % 3] as usize] -= pull;
                }
            }
            apply(&x, &mut have);
            let mut r: Vec<DVec2> = want.iter().zip(&have).map(|(w, h)| *w - *h).collect();
            let mut z: Vec<DVec2> = r.iter().zip(&scale).map(|(r, s)| *r / *s).collect();
            let mut p = z.clone();
            let mut rz = dot(&r, &z);
            let first = rz;
            for _ in 0..n.clamp(20, 400) {
                if rz <= first * 1e-6 || rz < 1e-24 {
                    break;
                }
                apply(&p, &mut q);
                let step = rz / dot(&p, &q).max(1e-300);
                for i in 0..n {
                    x[i] += p[i] * step;
                    r[i] -= q[i] * step;
                    z[i] = r[i] / scale[i];
                }
                let next = dot(&r, &z);
                let keep = next / rz;
                rz = next;
                p.iter_mut().zip(&z).for_each(|(p, z)| *p = *z + *p * keep);
            }
            if first < real * 1e-8 {
                break;
            }
        }
        x.iter().all(|p| p.is_finite()).then_some(x)
    }
    /// Turn positions into a chart of the right size, if it is a good one.
    /// Otherwise the point where it stretches most, when a few tips are all
    /// that is wrong.
    fn judge(&self, list: &[u32], open: &Open, x: &[DVec2]) -> Result<Chart, Option<u32>> {
        let area = |uv: &[DVec2; 3]| (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]);
        let uv: Vec<[DVec2; 3]> = open.vertex.iter().map(|v| v.map(|i| x[i as usize])).collect();
        let real: Vec<f64> = list.iter().map(|&t| self.solid.cross(t as usize).length()).collect();
        let (all, flat) = (real.iter().sum::<f64>(), uv.iter().map(area).sum::<f64>());
        if !(flat > 0. && all > 0.) {
            return Err(None);
        }
        let grow = (all / flat).sqrt();
        let uv: Vec<[DVec2; 3]> = uv.into_iter().map(|t| t.map(|p| p * grow)).collect();
        let (mut bad, mut points) = (0., BTreeMap::<u32, (f64, u32)>::new());
        for ((&t, uv), &r) in list.iter().zip(&uv).zip(&real).filter(|(_, r)| **r >= all * 1e-7) {
            let by = stretch(self.alone(t).uv[0], *uv).unwrap_or(1.);
            bad += if by < STRETCH { 0. } else { r };
            for p in self.solid.triangles[t as usize] {
                let e = points.entry(p).or_default();
                (e.0, e.1) = (e.0 + by.min(100.), e.1 + 1);
            }
        }
        if bad > all * TIP {
            return Err(None);
        }
        if bad > 0. {
            let mean = |e: (f64, u32)| e.0 / f64::from(e.1);
            let worst = points.into_iter().map(|(p, e)| (mean(e), p)).reduce(|a, b| if b.0 > a.0 { b } else { a });
            return Err(worst.map(|w| w.1));
        }
        let mut cover = Cover::default();
        let mut order: Vec<usize> = (0..list.len()).collect();
        order.sort_by(|&a, &b| real[b].total_cmp(&real[a]).then(a.cmp(&b)));
        for i in order {
            if real[i] < all * 1e-7 {
                continue;
            }
            if cover.hits(uv[i]) {
                return Err(None);
            }
            cover.add(uv[i]);
        }
        let mut sides: HashMap<(u32, u32), [DVec2; 2]> = HashMap::new();
        for (v, uv) in open.vertex.iter().zip(&uv) {
            for k in 0..3 {
                let j = (k + 1) % 3;
                if sides.remove(&(v[j], v[k])).is_none() {
                    sides.insert((v[k], v[j]), [uv[k], uv[j]]);
                }
            }
        }
        let mut outline: Vec<_> = sides.into_iter().collect();
        outline.sort_unstable_by_key(|s| s.0);
        Ok(Chart { triangles: list.to_vec(), uv, outline: outline.into_iter().map(|s| s.1).collect() })
    }
}
