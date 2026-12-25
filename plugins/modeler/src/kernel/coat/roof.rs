//! What a coat does at hard edges. A roof is covered face by face, from the
//! eave up. Its pieces end at the edges, and a row of them lies over each ridge.
use super::{Ground, lay::Seat, place::{Field, contour}};
use glam::DVec3;
use std::collections::{BTreeMap, HashMap};

/// Normals that differ by more than about 20 degrees make an edge hard.
const HARD: f64 = 0.94;
/// A face that lies flatter than this across the direction has no eave.
const FLAT: f64 = 0.15;
/// How far the slope may differ over one face, for rows that lie evenly.
const EVEN: f64 = 0.08;

struct Edge {
    ends: [DVec3; 2],
    /// Whether the coat runs beside it, and not toward or away from it.
    beside: bool,
}
/// The triangles that no hard edge parts.
struct Face {
    edges: Vec<Edge>,
    /// How steeply it falls along the direction, if it does so evenly.
    slope: Option<f64>,
    /// Its first and last level along the direction.
    levels: [f64; 2],
}
/// Where two faces fall away from each other.
pub struct Ridge {
    pub ends: [DVec3; 2],
    pub sides: [Side; 2],
}
#[derive(Clone, Copy)]
pub struct Side {
    pub triangle: u32,
    pub normal: DVec3,
    /// From the ridge into the face.
    pub into: DVec3,
}
pub struct Roof {
    pub way: DVec3,
    face_of: Vec<u32>,
    faces: Vec<Face>,
    /// Lines of ridge edges.
    pub ridges: Vec<Vec<Ridge>>,
}

fn find(up: &mut [u32], mut i: u32) -> u32 {
    while up[i as usize] != i {
        up[i as usize] = up[up[i as usize] as usize];
        i = up[i as usize];
    }
    i
}

impl Roof {
    pub fn new(ground: &Ground, way: DVec3) -> Self {
        let solid = ground.solid;
        let fall = |t: usize| { let n = solid.normal(t); way - n * way.dot(n) };
        let mut sides: BTreeMap<[u32; 2], Vec<u32>> = BTreeMap::new();
        for (t, c) in solid.triangles.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (c[k], c[(k + 1) % 3]);
                sides.entry([a.min(b), a.max(b)]).or_default().push(t as u32);
            }
        }
        let lit = |t: u32, v: u32| {
            let k = solid.triangles[t as usize].iter().position(|&x| x == v).unwrap_or(0);
            ground.shaded.normals[ground.shaded.triangles[t as usize][k] as usize]
        };
        let hard = |e: &[u32; 2], l: &[u32]| l.len() != 2 || e.iter().any(|&v| lit(l[0], v).dot(lit(l[1], v)) < HARD);
        let mut up: Vec<u32> = (0..solid.triangles.len() as u32).collect();
        for (_, l) in sides.iter().filter(|(e, l)| !hard(e, l)) {
            let (a, b) = (find(&mut up, l[0]), find(&mut up, l[1]));
            up[a.max(b) as usize] = a.min(b);
        }
        let mut number = HashMap::new();
        let face_of: Vec<u32> = (0..solid.triangles.len() as u32).map(|t| { let r = find(&mut up, t); let n = number.len() as u32; *number.entry(r).or_insert(n) }).collect();
        let mut faces: Vec<Face> = (0..number.len()).map(|_| Face { edges: vec![], slope: None, levels: [f64::INFINITY, f64::NEG_INFINITY] }).collect();
        let mut slopes = vec![[0f64, 0., f64::INFINITY, f64::NEG_INFINITY]; faces.len()];
        for t in 0..solid.triangles.len() {
            let (f, area) = (face_of[t] as usize, solid.cross(t).length());
            let s = fall(t).length();
            slopes[f] = [slopes[f][0] + area, slopes[f][1] + area * s, slopes[f][2].min(s), slopes[f][3].max(s)];
            for p in solid.corners(t) {
                let l = &mut faces[f].levels;
                *l = [l[0].min(p.dot(way)), l[1].max(p.dot(way))];
            }
        }
        for (f, [area, sum, low, high]) in faces.iter_mut().zip(slopes) {
            f.slope = (high - low < EVEN && low > FLAT).then(|| sum / area);
        }
        let mut found: Vec<([u32; 2], Ridge)> = vec![];
        for (e, l) in sides.iter().filter(|(e, l)| hard(e, l)) {
            let ends = e.map(|v| solid.points[v as usize]);
            let Some(along) = (ends[1] - ends[0]).try_normalize() else { continue };
            let side = |t: u32| {
                let normal = solid.normal(t as usize);
                let into = normal.cross(along);
                let middle: DVec3 = solid.corners(t as usize).iter().sum::<DVec3>() / 3.;
                Side { triangle: t, normal, into: if into.dot(middle - ends[0]) < 0. { -into } else { into } }
            };
            let falls = |s: &Side| { let f = fall(s.triangle as usize); if f.length() > FLAT { f.normalize().dot(s.into) } else { 0. } };
            for &t in l {
                let s = side(t);
                let steep = fall(t as usize).length() > FLAT;
                faces[face_of[t as usize] as usize].edges.push(Edge { ends, beside: steep && falls(&s).abs() < 0.25 });
            }
            if let [a, b] = l[..] {
                let (a, b) = (side(a), side(b));
                if falls(&a) > 0.25 && falls(&b) > 0.25 && a.normal.dot(b.into) < 0. {
                    found.push((*e, Ridge { ends, sides: [a, b] }));
                }
            }
        }
        Self { way, face_of, faces, ridges: chains(found) }
    }
    pub fn face(&self, triangle: u32) -> u32 {
        self.face_of[triangle as usize]
    }
    /// Whether this face gets rows of its own.
    pub fn even(&self, triangle: u32) -> bool {
        self.faces[self.face(triangle) as usize].slope.is_some()
    }
    /// How far a face goes from a point on it, back and forth along `d`. `past`
    /// is added where the coat runs beside the edge, so that a corner closes.
    pub fn span(&self, face: u32, p: DVec3, d: DVec3, n: DVec3, past: f64) -> [f64; 2] {
        let across = n.cross(d);
        let mut hits: Vec<(f64, f64)> = vec![];
        for e in &self.faces[face as usize].edges {
            let [a, b] = e.ends.map(|q| q - p);
            let (u, v) = (a.dot(across), b.dot(across));
            if (u > 0.) == (v > 0.) {
                continue;
            }
            let q = a.lerp(b, u / (u - v));
            let x = q.dot(d);
            // On a round face the edges of its far side do not count.
            if q.dot(n).abs() <= 0.3 * x.abs() + 1e-6 {
                hits.push((x, if e.beside { past } else { 0. }));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let after = hits.partition_point(|h| h.0 <= 0.);
        // An even number ahead: the point lies beside the face, so the
        // stretch next to it counts.
        if hits.len() >= 2 && hits.len() % 2 == 0 && after % 2 == 0 {
            let near = hits.chunks_exact(2).min_by(|a, b| { let far = |c: &[(f64, f64)]| c[0].0.max(-c[1].0); far(a).total_cmp(&far(b)) });
            if let Some([a, b]) = near {
                return [a.0 - a.1, b.0 + b.1];
            }
        }
        [after.checked_sub(1).map_or(f64::NEG_INFINITY, |i| hits[i].0 - hits[i].1), hits.get(after).map_or(f64::INFINITY, |h| h.0 + h.1)]
    }
    /// End a piece with its face, `past` its lower edge. None if too little of
    /// it is left.
    pub fn trim(&self, mut s: Seat, length: f64, past: f64) -> Option<Seat> {
        let fall = self.way - s.normal * self.way.dot(s.normal);
        if s.face.is_none() && fall.length() > FLAT {
            // Hair that is combed over a crown keeps its direction.
            let way = s.way.filter(|_| !self.even(s.root.triangle)).unwrap_or(fall.normalize());
            let face = self.face(s.root.triangle);
            s.way = Some(way);
            s.face = Some((face, self.span(face, s.start, way, s.normal, 0.)[1]));
        }
        let far = s.face.map_or(f64::INFINITY, |f| f.1);
        s.share[0] = s.share[0].min((far + past) / length);
        (s.share[0] > 0.25).then_some(s)
    }
    /// Rows from the eave up. Each lies half a piece beside the next, fills its
    /// face from side to side and leaves `row` of the one below in sight.
    pub fn courses(&self, ground: &Ground, field: &Field, size: [f64; 2], row: f64, past: f64) -> Vec<Seat> {
        let [length, width] = size;
        let mut out = vec![];
        for (f, face) in self.faces.iter().enumerate() {
            let Some(slope) = face.slope else { continue };
            let [top, low] = face.levels;
            let mut levels = vec![];
            let mut at = low - (length - past) * slope;
            while at > top + 0.15 * row * slope {
                levels.push(at);
                at -= row * slope;
            }
            // The last one hangs from the upper edge.
            levels.push(top);
            for (k, at) in levels.into_iter().enumerate() {
                // Measured near the tips, where a face that widens is widest.
                let look = (at + 0.9 * length * slope).min(low - 1e-3 * (low - top));
                let back = (look - at) / slope;
                for line in contour(ground, self.way, look) {
                    for (run, closed) in runs(&line, |t| self.face_of[t as usize] == f as u32) {
                        for (t, p, share) in cells(&run, closed, width, k % 2 == 1) {
                            let root = ground.root(t, p);
                            if !field.holds(&root, p) {
                                continue;
                            }
                            let n = ground.normal(&root);
                            let way = (self.way - n * self.way.dot(n)).normalize_or(self.way);
                            out.push(Seat { root, start: p - way * back, normal: n, way: Some(way), share: [1., share], face: Some((f as u32, back + self.span(f as u32, p, way, n, 0.)[1])) });
                        }
                    }
                }
            }
        }
        out
    }
}

/// Ridge edges in lines, each from one end to the other.
fn chains(found: Vec<([u32; 2], Ridge)>) -> Vec<Vec<Ridge>> {
    let mut at: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, (e, _)) in found.iter().enumerate() {
        e.iter().for_each(|&v| at.entry(v).or_default().push(i));
    }
    let way = |r: &Ridge| (r.ends[1] - r.ends[0]).normalize_or_zero();
    let next = |i: usize, v: u32, gone: &[bool]| {
        // At a hip three ridges meet, and none goes on into another.
        let l = &at[&v];
        l.iter().copied().find(|&j| l.len() == 2 && j != i && !gone[j] && way(&found[i].1).dot(way(&found[j].1)).abs() > 0.8)
    };
    let mut gone = vec![false; found.len()];
    let mut lines: Vec<Vec<(usize, bool)>> = vec![];
    for i in 0..found.len() {
        if gone[i] {
            continue;
        }
        gone[i] = true;
        let mut line = std::collections::VecDeque::from([(i, false)]);
        for back in [false, true] {
            let (mut j, mut v) = (i, found[i].0[usize::from(!back)]);
            while let Some(k) = next(j, v, &gone) {
                gone[k] = true;
                let turned = (found[k].0[0] == v) == back;
                v = if found[k].0[0] == v { found[k].0[1] } else { found[k].0[0] };
                if back { line.push_front((k, turned)) } else { line.push_back((k, turned)) }
                j = k;
            }
        }
        lines.push(line.into());
    }
    let mut all: Vec<Option<Ridge>> = found.into_iter().map(|f| Some(f.1)).collect();
    lines.into_iter().map(|l| l.into_iter().filter_map(|(i, turned)| {
        let mut r = all[i].take()?;
        if turned { r.ends.reverse(); }
        Some(r)
    }).collect()).collect()
}

/// The stretches of a line that lie on one face, and whether one goes round.
fn runs(line: &[(u32, DVec3)], on: impl Fn(u32) -> bool) -> Vec<(Vec<(u32, DVec3)>, bool)> {
    let steps = line.len() - 1;
    let closed = line[0].1.distance(line[steps].1) < 1e-9;
    if (0..steps).all(|i| on(line[i].0)) {
        return vec![(line.to_vec(), closed)];
    }
    // A round one starts where the face changes.
    let first = if closed { (0..steps).find(|&i| !on(line[i].0)).unwrap_or(0) } else { 0 };
    let mut out: Vec<(Vec<(u32, DVec3)>, bool)> = vec![];
    let mut open = false;
    for i in (0..steps).map(|i| (first + i) % steps) {
        if on(line[i].0) {
            if !open {
                out.push((vec![line[i]], false));
            }
            if let Some(l) = out.last_mut() {
                l.0.push((line[i].0, line[i + 1].1));
                let k = l.0.len() - 2;
                l.0[k].0 = line[i].0;
            }
        }
        open = on(line[i].0);
    }
    out
}

/// Places in a line for pieces side by side, each with its share of the width.
/// The outer ones are cut, and what is left of a narrow one goes to the next.
fn cells(line: &[(u32, DVec3)], closed: bool, width: f64, odd: bool) -> Vec<(u32, DVec3, f64)> {
    let mut until = vec![0.];
    line.windows(2).for_each(|w| until.push(until[until.len() - 1] + w[0].1.distance(w[1].1)));
    let long = until[until.len() - 1];
    if long < 1e-9 {
        return vec![];
    }
    let half = if odd { 0.5 } else { 0. };
    let mut cuts: Vec<f64> = if closed {
        let count = (long / width).round().max(1.);
        (0..=count as usize).map(|i| (i as f64 + half) * long / count).collect()
    } else {
        let each = (long / 2. / width).ceil() as i64 + 1;
        std::iter::once(0.).chain((-each..=each).map(|i| long / 2. + (i as f64 + half) * width).filter(|x| (1e-9..long - 1e-9).contains(x))).chain([long]).collect()
    };
    if !closed {
        if cuts.len() > 2 && cuts[1] - cuts[0] < 0.35 * width { cuts.remove(1); }
        let n = cuts.len();
        if n > 2 && cuts[n - 1] - cuts[n - 2] < 0.35 * width { cuts.remove(n - 2); }
    }
    cuts.windows(2).map(|c| {
        let x = ((c[0] + c[1]) / 2.).rem_euclid(long);
        let i = until.partition_point(|&u| u <= x).clamp(1, line.len() - 1);
        let part = until[i] - until[i - 1];
        let p = line[i - 1].1.lerp(line[i].1, if part > 0. { (x - until[i - 1]) / part } else { 0. });
        (line[i - 1].0, p, (c[1] - c[0]) / width)
    }).collect()
}

/// A place on a line of ridge edges, `s` metres from its start.
pub fn along(line: &[Ridge], mut s: f64) -> (DVec3, DVec3, [Side; 2]) {
    for (i, r) in line.iter().enumerate() {
        let long = r.ends[0].distance(r.ends[1]);
        if s <= long || i + 1 == line.len() {
            let way = (r.ends[1] - r.ends[0]) / long.max(1e-12);
            // The same side stays the first all along.
            let first = line[0].sides[0].into;
            let sides = if r.sides[0].into.dot(first) >= r.sides[1].into.dot(first) { r.sides } else { [r.sides[1], r.sides[0]] };
            return (r.ends[0] + way * s, way, sides);
        }
        s -= long;
    }
    unreachable!("a line has edges")
}
pub fn long(line: &[Ridge]) -> f64 {
    line.iter().map(|r| r.ends[0].distance(r.ends[1])).sum()
}
