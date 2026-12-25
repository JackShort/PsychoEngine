//! What a surface point knows about the shape around it: how near a worn edge
//! or a dirty corner is, how much sky it sees, and how the piece of material
//! it belongs to lies.
use super::ray::{Scene, covered, open};
use crate::kernel::{
    model::Model,
    shade::{Shaded, facets, mates, shade},
    solid::{Solid, SurfaceKind},
};
use glam::{DVec3, Mat3, Vec3};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap},
    hash::{BuildHasherDefault, Hasher},
};

/// One plank, bolt or plate: faces that meet at outer edges and share a
/// material. An inner corner is where one piece was joined to another.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Turns part space into the piece's own: x along the grain, then the
    /// wider and the thinner way across.
    pub turn: Mat3,
    pub center: Vec3,
    /// Along those axes.
    pub size: Vec3,
    /// Mostly turned about its long axis, like a rod or a wheel.
    pub round: bool,
    /// Differs between pieces and stays the same when others change.
    pub seed: u32,
    /// The recipe chose the way its grain runs.
    pub told: bool,
}

impl Piece {
    /// The same piece with its grain along the side that lies nearest `way`.
    fn along(mut self, way: Option<Vec3>) -> Self {
        let Some(way) = way else { return self };
        let near = (self.turn * way).abs();
        let k = (0..3).fold(0, |a, b| if near[b] > near[a] * 1.001 { b } else { a });
        let [a, b] = [(k + 1) % 3, (k + 2) % 3];
        let rows = self.turn.transpose();
        let (x, mut y, mut z) = (rows.col(k), rows.col(a), rows.col(b));
        let (mut wide, mut thin) = (self.size[a], self.size[b]);
        // The wider way across comes second, without mirroring the piece.
        if thin > wide {
            (y, z) = (z, -y);
            (wide, thin) = (thin, wide);
        }
        self.told = true;
        self.turn = Mat3::from_cols(x, y, z).transpose();
        self.size = Vec3::new(self.size[k], wide, thin);
        self
    }
}

pub struct Form {
    pub reach: f32,
    pub shaded: Shaded,
    /// The piece of each triangle.
    pub of: Vec<u32>,
    pub pieces: Vec<Piece>,
    edges: Edges,
    /// Triangles that are a rounded edge or corner all over: how strongly it
    /// is an outer edge and an inner corner.
    pub bands: Vec<[f32; 2]>,
}

/// A share of what one texel shows, and how close that is to an outer edge and
/// to an inner corner, each from 0 to 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Near {
    pub edge: f32,
    pub crease: f32,
    pub share: f32,
}
/// The most shares a texel is split into.
pub const SHARES: usize = 18;

fn within(reach: f32, piece: &Piece) -> f32 {
    reach.min(piece.size.min_element() * 0.2).max(reach * 0.1)
}

impl Form {
    /// `paint` names the material of every surface.
    pub fn new(solid: &Solid, paint: &dyn Fn(u32) -> Option<u32>) -> Self {
        let mates = mates(solid);
        let (facet, facets) = facets(solid, &mates);
        let size = solid.bounds().map_or(1., |b| b.size().max_element());
        let grain = |s: u32| solid.surfaces[s as usize].grain.map(|g| g.as_vec3());
        // Boards that a recipe turned apart stay apart, also when the rounded
        // edge between them could go with either.
        let mut way: Vec<Option<Vec3>> = facets.iter().map(|f| grain(f.surface)).collect();
        let kind = |f: u32| solid.surfaces[facets[f as usize].surface as usize].kind;
        // Real edges wear over millimetres on a tool and a centimetre on a machine.
        let reach = (0.010 * size.sqrt()).clamp(0.0012, 0.018) as f32;
        // How wide each rounded edge is: its area over half its outline.
        let mut wide = vec![[0f64; 2]; solid.surfaces.len()];
        for (h, &m) in mates.iter().enumerate() {
            let own = solid.owner[h / 3] as usize;
            if m == u32::MAX || solid.owner[m as usize / 3] as usize != own {
                let c = solid.corners(h / 3);
                wide[own][1] += c[h % 3].distance(c[(h % 3 + 1) % 3]);
            }
            wide[own][0] += solid.cross(h / 3).length() / 6.;
        }
        let wide = |f: u32| match kind(f) {
            SurfaceKind::Bevel => {
                let [area, outline] = wide[facets[f as usize].surface as usize];
                (2. * area / outline.max(1e-12)) as f32
            }
            _ => 0.,
        };
        let mut root: Vec<u32> = (0..facets.len() as u32).collect();
        fn find(root: &mut [u32], mut i: u32) -> u32 {
            while root[i as usize] != i {
                root[i as usize] = root[root[i as usize] as usize];
                i = root[i as usize];
            }
            i
        }
        let mut folds = vec![];
        // The length of all folds around each facet.
        let mut around = vec![0f32; facets.len()];
        for (h, &m) in mates.iter().enumerate() {
            if m == u32::MAX || (m as usize) < h {
                continue;
            }
            let (f, g) = (facet[h / 3], facet[m as usize / 3]);
            if f == g {
                continue;
            }
            let (a, b) = (&facets[f as usize], &facets[g as usize]);
            let angle = libm::atan2(a.normal.cross(b.normal).length(), a.normal.dot(b.normal));
            let t = solid.triangles[h / 3];
            let ends = [t[h % 3], t[(h % 3 + 1) % 3]].map(|i| solid.points[i as usize]);
            let mid = (ends[0] + ends[1]) * 0.5;
            // The far corner of the second triangle lies below the first
            // face on an outer edge.
            let far = solid.triangles[m as usize / 3][(m as usize % 3 + 2) % 3];
            let below = (solid.points[far as usize] - mid).normalize_or_zero().dot(a.normal);
            let outer = below < 0.;
            if (outer || angle < 0.35) && paint(a.surface) == paint(b.surface) {
                let (x, y) = (find(&mut root, f), find(&mut root, g));
                let (p, q) = (way[x as usize], way[y as usize]);
                if p.zip(q).is_none_or(|(p, q)| p.dot(q).abs() > 0.99) {
                    root[x.max(y) as usize] = x.min(y);
                    way[x.min(y) as usize] = p.or(q);
                }
            }
            let kinds = (kind(f), kind(g));
            let soft = kinds.0 == SurfaceKind::Bevel || kinds.1 == SurfaceKind::Bevel;
            let same = a.surface == b.surface;
            // Only an edge that turns enough can be knocked.
            let sharp = |turn: f32| super::noise::smooth(0.45, 1.1, turn);
            let mut radius = 0.;
            let strength = if soft || (same && kinds.0 != SurfaceKind::Flat) {
                // A rounded edge counts by how tight it is.
                let line = ends[1] - ends[0];
                let way = line.normalize_or(DVec3::X);
                let across = |c: DVec3| (c - mid - way * (c - mid).dot(way)).length();
                // The narrower side is the edge, the other may be a wide face.
                let step = 2. * across(a.center).min(across(b.center));
                radius = (step / angle.max(1e-3)) as f32;
                // A strip of n facets has n + 1 folds.
                let turn = if soft { angle as f32 * (wide(f).max(wide(g)) / step.max(1e-9) as f32 + 1.) } else { 9. };
                (1. - super::noise::smooth(reach * 1.2, reach * 5., radius)) * sharp(turn)
            } else {
                sharp(angle as f32)
            };
            let long = ends[0].distance(ends[1]) as f32;
            [f, g].into_iter().for_each(|f| around[f as usize] += long);
            if strength > 0.02 && angle > 0.02 {
                let line = Line { a: ends[0].as_vec3(), b: ends[1].as_vec3(), strength, wide: wide(f).max(wide(g)) };
                folds.push((line, [f, g], outer, radius));
            }
        }
        // Number the pieces in order and measure them.
        let mut number: BTreeMap<u32, u32> = BTreeMap::new();
        let of: Vec<u32> = facet
            .iter()
            .map(|&f| {
                let r = find(&mut root, f);
                let n = number.len() as u32;
                *number.entry(r).or_insert(n)
            })
            .collect();
        let mut members = vec![vec![]; number.len()];
        of.iter().enumerate().for_each(|(t, &p)| members[p as usize].push(t as u32));
        // Lines that only divide a flat face into triangles say nothing.
        let inside = |h: usize| mates[h] != u32::MAX && facet[mates[h] as usize / 3] == facet[h / 3];
        let pieces: Vec<Piece> = members.iter().map(|list| measure(solid, list, &inside).along(list.iter().find_map(|&t| grain(solid.owner[t as usize])))).collect();
        let mut bands = vec![[0f32; 2]; facets.len()];
        let mut lines = vec![];
        for (mut line, both, outer, radius) in folds {
            // A tube is round all over and has no edge.
            let own = number[&find(&mut root, both[0])] as usize;
            line.strength *= 1. - super::noise::smooth(0.36, 0.48, radius / pieces[own].size.min_element().max(1e-9));
            if line.strength < 0.02 {
                continue;
            }
            for f in both.into_iter().filter(|&f| kind(f) == SurfaceKind::Bevel) {
                // Its long sides say what it is, not the corners at its ends.
                bands[f as usize][usize::from(!outer)] += line.strength * line.a.distance(line.b) / around[f as usize].max(1e-9);
            }
            line.strength = if outer { line.strength } else { -line.strength };
            lines.push(line);
        }
        let bands = facet.iter().map(|&f| bands[f as usize]).collect();
        // A form of thin bars alone asks no further than its thickest one.
        let furthest = pieces.iter().map(|p| within(reach, p)).fold(reach * 0.1, f32::max);
        Self { bands, reach, shaded: shade(solid), of, pieces, edges: Edges::new(lines, furthest) }
    }
    /// The same edges and corners, felt from further away or only up close.
    pub fn lines(&self, width: f32) -> Edges {
        Edges::new(self.edges.lines.clone(), width)
    }
    /// How wide a band along the edges of a piece may be, so that small things
    /// keep most of their skin. A thin sheet still has wide faces.
    pub fn band(&self, triangle: u32, width: f32) -> f32 {
        let s = self.pieces[self.of[triangle as usize] as usize].size;
        let middle = s.element_sum() - s.max_element() - s.min_element();
        width.min((middle * 0.25).max(1e-5))
    }
    /// How far from an edge its wear can get. Thin bars keep most of their
    /// skin.
    fn reach_at(&self, triangle: u32) -> f32 {
        within(self.reach, &self.pieces[self.of[triangle as usize] as usize])
    }
    /// What a texel around `p` shows of edges and corners, and how many texels
    /// a rounded edge there and the reach of its wear are wide. `right` and `up` lead to the next texels. `bands` are the shares
    /// that lie on rounded edges.
    ///
    /// A texel stands for twice its own width, so that a line thinner than a
    /// texel keeps one strength wherever it falls between their middles.
    pub fn near<'a>(&self, triangle: u32, p: Vec3, [right, up]: [Vec3; 2], bands: [Near; 2], out: &'a mut [Near; SHARES]) -> (&'a [Near], [f32; 2]) {
        let reach = self.reach_at(triangle);
        let on = self.bands[triangle as usize];
        let texel = right.length().max(up.length());
        let mut wide = 0f32;
        let mut at = |p: Vec3| {
            let (near, w) = self.edges.at(p, reach);
            wide = wide.max(w);
            near
        };
        let rest = 1. - bands[0].share - bands[1].share;
        let mut count = 0;
        if rest < 0.99 {
            for b in bands.into_iter().filter(|b| b.share > 0.) {
                out[count] = b;
                count += 1;
            }
        }
        if rest > 0.01 {
            let far = reach > texel * 8. || ![Vec3::ZERO, right + up, right - up, up - right, -right - up].iter().any(|&d| self.edges.any(p + d));
            let sides = if far { 1 } else if reach > texel * 1.5 { 3 } else { 4 };
            for i in 0..sides * sides {
                let step = |k: usize| (2 * k + 1) as f32 / sides as f32 - 1.;
                let [edge, crease] = at(p + right * step(i % sides) + up * step(i / sides));
                out[count] = Near { edge, crease, share: rest / (sides * sides) as f32 };
                count += 1;
            }
        } else {
            at(p);
        }
        if rest >= 0.99 && on != [0.; 2] {
            // A sliver between texels, seen by nobody else.
            out[0] = Near { edge: on[0], crease: on[1], share: 1. };
            count = 1;
        }
        (&out[..count], [wide / texel, reach / texel])
    }
}

/// The main axis of a piece is its longest extent along an edge direction, so
/// planks get their length and not their diagonal.
fn measure(solid: &Solid, list: &[u32], inside: &dyn Fn(usize) -> bool) -> Piece {
    let mut ways: BTreeMap<[i32; 3], (f64, DVec3)> = BTreeMap::new();
    let mut add = |d: DVec3, weight: f64| {
        let Some(d) = d.try_normalize() else { return };
        // One name for a direction and its reverse.
        let d = if d.x + d.y * 1e-3 + d.z * 1e-6 < 0. { -d } else { d };
        let e = ways.entry((d * 24.).round().to_array().map(|x| x as i32)).or_insert((0., d));
        e.0 += weight;
    };
    for d in [DVec3::X, DVec3::Y, DVec3::Z] {
        add(d, 1e-9);
    }
    let (mut area, mut center, mut curved) = (0., DVec3::ZERO, 0.);
    for &t in list {
        let c = solid.corners(t as usize);
        let size = solid.cross(t as usize).length() * 0.5;
        area += size;
        center += (c[0] + c[1] + c[2]) / 3. * size;
        curved += if solid.surfaces[solid.owner[t as usize] as usize].kind == SurfaceKind::Curved { size } else { 0. };
        (0..3).filter(|k| !inside(t as usize * 3 + k)).for_each(|k| add(c[(k + 1) % 3] - c[k], c[k].distance(c[(k + 1) % 3])));
    }
    let mut best: Vec<(f64, DVec3)> = ways.into_values().collect();
    best.sort_by(|a, b| b.0.total_cmp(&a.0));
    best.truncate(10);
    for d in [DVec3::X, DVec3::Y, DVec3::Z] {
        best.push((0., d));
    }
    let span = |d: DVec3| {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for p in list.iter().flat_map(|&t| solid.corners(t as usize)) {
            (lo, hi) = (lo.min(p.dot(d)), hi.max(p.dot(d)));
        }
        (hi - lo, (hi + lo) * 0.5)
    };
    // A small lead for the model's own axes settles ties.
    let score = |d: DVec3| span(d).0 * if d.abs().max_element() > 0.9999 { 1.02 } else { 1. };
    // Short edges, as on a cut corner, do not lead either.
    let main = best.iter().fold(0f64, |a, b| a.max(b.0));
    let long = |b: &&(f64, DVec3)| b.0 >= main * 0.1 || b.1.abs().max_element() > 0.9999;
    let x = best.iter().filter(long).map(|b| b.1).reduce(|a, b| if score(b) > score(a) * 1.001 { b } else { a }).unwrap_or(DVec3::X);
    // The width follows long edges too, or a square end would get a diagonal.
    let side = |b: &(f64, DVec3)| (b.1.dot(x).abs() < 0.95).then_some((b.0, (b.1 - x * b.1.dot(x)).try_normalize()?));
    let most = best.iter().filter_map(side).fold(0f64, |a, b| a.max(b.0));
    let side = best.iter().filter_map(side).filter(|b| b.0 >= most * 0.4).map(|b| b.1);
    let mut y = side.reduce(|a, b| if span(b).0 > span(a).0 * 1.001 { b } else { a }).unwrap_or(x.any_orthonormal_vector());
    let mut z = x.cross(y);
    if span(z).0 > span(y).0 * 1.001 {
        (y, z) = (z, -y);
    }
    let mut round = curved > area * 0.3;
    let (mut x, mut size) = (x, DVec3::new(span(x).0, span(y).0, span(z).0));
    if round && size.x < size.y * 1.05 && size.z < size.y * 0.8 {
        // A wheel or a washer turns about its short way.
        (x, y, z) = (z, x, y);
        size = DVec3::new(size.z, size.x, size.y);
    } else if round && size.z < size.y * 0.8 {
        round = false;
    }
    let middle = x * span(x).1 + y * span(y).1 + z * span(z).1;
    // From where it is, so adding a bolt elsewhere changes nothing here.
    // A little off the halves, where many a middle lies and rounding would
    // decide.
    let mark = ((center / area.max(1e-18) + middle) * 500. + 1e-4).round();
    let seed = mark.to_array().iter().fold(2_166_136_261u32, |h, &x| (h ^ x as i32 as u32).wrapping_mul(16_777_619));
    Piece {
        turn: Mat3::from_cols(x.as_vec3(), y.as_vec3(), z.as_vec3()).transpose(),
        center: middle.as_vec3(),
        size: size.as_vec3(),
        round,
        seed: seed ^ seed >> 13,
        told: false,
    }
}

#[derive(Clone)]
struct Line {
    a: Vec3,
    b: Vec3,
    /// Above zero for an outer edge, below for an inner corner.
    strength: f32,
    /// The width of the rounded edge it borders.
    wide: f32,
}
/// Cells are numbers already, so mixing them is enough.
#[derive(Default)]
struct Mix(u64);
impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 29
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(4) {
            let mut x = [0; 4];
            x[..b.len()].copy_from_slice(b);
            self.write_i32(i32::from_le_bytes(x));
        }
    }
    fn write_i32(&mut self, x: i32) {
        self.0 = (self.0.rotate_left(23) ^ x as u32 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn write_usize(&mut self, _: usize) {}
}
/// How many lines are looked at together.
const LANES: usize = 8;
/// Lines by where they start, the way to their end, and one over its length
/// squared.
#[derive(Clone, Copy)]
struct Bundle {
    a: [[f32; LANES]; 3],
    side: [[f32; LANES]; 3],
    inverse: [f32; LANES],
    /// `u32::MAX` where there is none.
    line: [u32; LANES],
}
impl Bundle {
    const EMPTY: Self = Self { a: [[f32::MAX; LANES]; 3], side: [[0.; LANES]; 3], inverse: [0.; LANES], line: [u32::MAX; LANES] };
    fn set(&mut self, k: usize, l: &Line, i: u32) {
        let side = l.b - l.a;
        for axis in 0..3 {
            (self.a[axis][k], self.side[axis][k]) = (l.a[axis], side[axis]);
        }
        (self.inverse[k], self.line[k]) = (1. / side.length_squared().max(1e-18), i);
    }
    /// Squared distances to a point.
    #[inline]
    fn far(&self, p: [f32; 3]) -> [f32; LANES] {
        // Plain loops over the lanes, which the compiler turns into wide steps.
        let ([ax, ay, az], [sx, sy, sz]) = (&self.a, &self.side);
        let (mut x, mut y, mut z, mut out) = ([0.; LANES], [0.; LANES], [0.; LANES], [0.; LANES]);
        for k in 0..LANES {
            (x[k], y[k], z[k]) = (p[0] - ax[k], p[1] - ay[k], p[2] - az[k]);
        }
        for k in 0..LANES {
            let t = (x[k] * sx[k] + y[k] * sy[k] + z[k] * sz[k]) * self.inverse[k];
            let t = if t > 0. { t } else { 0. };
            let t = if t < 1. { t } else { 1. };
            let (x, y, z) = (x[k] - sx[k] * t, y[k] - sy[k] * t, z[k] - sz[k] * t);
            out[k] = x * x + y * y + z * z;
        }
        out
    }
}
type Cells = HashMap<[i32; 3], Vec<u32>, BuildHasherDefault<Mix>>;
/// Edge lines in a grid of cells as wide as an edge's influence.
pub struct Edges {
    lines: Vec<Line>,
    /// Where the bundles of each cell start and end.
    cells: HashMap<[i32; 3], [u32; 2], BuildHasherDefault<Mix>>,
    bundles: Vec<Bundle>,
    reach: f32,
}
impl Edges {
    fn new(lines: Vec<Line>, reach: f32) -> Self {
        let mut cells = Cells::default();
        for (i, l) in lines.iter().enumerate() {
            // Walk along the line and note every cell within reach.
            let steps = (l.a.distance(l.b) / (reach * 0.5)).ceil().clamp(1., 20_000.) as u32;
            let mut last = None;
            for k in 0..=steps {
                let c = (l.a.lerp(l.b, k as f32 / steps as f32) / reach).floor().as_ivec3();
                if last.replace(c) == Some(c) {
                    continue;
                }
                for x in -1..=1 {
                    for y in -1..=1 {
                        for z in -1..=1 {
                            let list = cells.entry([c.x + x, c.y + y, c.z + z]).or_default();
                            if list.last() != Some(&(i as u32)) {
                                list.push(i as u32);
                            }
                        }
                    }
                }
            }
        }
        let mut bundles = vec![];
        let cells = cells
            .into_iter()
            .map(|(cell, list)| {
                let first = bundles.len() as u32;
                for some in list.chunks(LANES) {
                    let mut b = Bundle::EMPTY;
                    some.iter().enumerate().for_each(|(k, &i)| b.set(k, &lines[i as usize], i));
                    bundles.push(b);
                }
                (cell, [first, bundles.len() as u32])
            })
            .collect();
        Self { lines, cells, bundles, reach }
    }
    fn any(&self, p: Vec3) -> bool {
        self.cells.contains_key(&(p / self.reach).floor().as_ivec3().to_array())
    }
    /// Nearness to an outer edge and an inner corner, and how wide the
    /// nearest rounded one is. `reach` is no more than the cells hold.
    pub fn at(&self, p: Vec3, reach: f32) -> ([f32; 2], f32) {
        let (mut out, mut wide) = ([0f32; 2], 0f32);
        let Some(&[first, end]) = self.cells.get(&(p / self.reach).floor().as_ivec3().to_array()) else { return (out, wide) };
        // Most lines of a cell are out of reach, which takes no root to see. The
        // quick way may round a little differently, so it leaves room.
        let room = reach * 1.001 + p.abs().max_element() * 1e-6;
        for b in &self.bundles[first as usize..end as usize] {
            let far = b.far(p.to_array());
            for k in (0..LANES).filter(|&k| far[k] <= room * room) {
                let l = &self.lines[b.line[k] as usize];
                let side = l.b - l.a;
                let t = ((p - l.a).dot(side) / side.length_squared().max(1e-18)).clamp(0., 1.);
                let near = 1. - p.distance(l.a + side * t) / reach;
                let slot = &mut out[usize::from(l.strength < 0.)];
                *slot = slot.max(near * l.strength.abs());
                wide = if near > 0. { wide.max(l.wide) } else { wide };
            }
        }
        (out, wide)
    }
}

/// Everything fixed to the same moving part, as one shadow caster in the
/// space of the model at rest. Glass casts none.
pub struct Sky {
    scenes: Vec<Scene>,
    group: Vec<usize>,
    far: f32,
    lift: f32,
}
impl Sky {
    pub fn new(model: &Model, origins: &[Vec3], clear: &dyn Fn(Option<u32>) -> bool) -> Self {
        let mut group: Vec<usize> = vec![];
        let mut lists: Vec<Vec<[Vec3; 3]>> = vec![];
        for (i, p) in model.parts.iter().enumerate() {
            let g = match p.parent {
                Some(up) if p.joint.is_none() && p.reach.is_none() => group[up],
                _ => {
                    lists.push(vec![]);
                    lists.len() - 1
                }
            };
            group.push(g);
            for t in 0..p.solid.triangles.len() {
                if !clear(p.solid.surfaces[p.solid.owner[t] as usize].material.or(p.material)) {
                    lists[g].push(p.solid.corners(t).map(|c| c.as_vec3() + origins[i]));
                }
            }
        }
        let size = model.bounds().map_or(1., |b| b.size().max_element()) as f32;
        let scenes = lists.iter().map(|l| Scene::new(l)).collect();
        Self { scenes, group, far: size * 0.3, lift: size * 2e-5 }
    }
    /// Whether two parts shade each other.
    pub fn together(&self, a: usize, b: usize) -> bool {
        self.group[a] == self.group[b]
    }
    /// Triangles of a part that lie so close under something else that nobody
    /// sees them, such as the underside of a roof tile. `origin` is the part's.
    pub fn buried(&self, part: usize, solid: &Solid, origin: Vec3) -> Vec<bool> {
        let size = self.far / 0.3;
        let near = (size * 0.05).min(0.15);
        let scene = &self.scenes[self.group[part]];
        (0..solid.triangles.len())
            .into_par_iter()
            .map(|t| {
                let [a, b, c] = solid.corners(t).map(|p| p.as_vec3() + origin);
                let n = solid.normal(t).as_vec3();
                let hid = |u: f32, v: f32| covered(scene, a + (b - a) * u + (c - a) * v, n, near, self.lift);
                // Its middle, places by its corners, then more on a large one.
                let first = [[0.334, 0.333], [0.04, 0.04], [0.92, 0.04], [0.04, 0.92], [0.48, 0.48], [0.48, 0.04], [0.04, 0.48]];
                let more = ((b - a).cross(c - a).length() * 0.5 / (near * near * 0.1)).min(200.) as u32;
                first.iter().all(|&[u, v]| hid(u, v))
                    && (0..more).all(|k| {
                        let (u, v) = ((k as f32 * 0.754_877_7 + 0.5).fract(), (k as f32 * 0.569_840_3 + 0.5).fract());
                        if u + v > 1. { hid(1. - u, 1. - v) } else { hid(u, v) }
                    })
            })
            .collect()
    }
    /// How open each point of a part is, 0 to 1. Points are in model space.
    pub fn open(&self, part: usize, points: &[(Vec3, Vec3)], rays: u32) -> Vec<f32> {
        self.within(part, points, rays, self.far)
    }
    /// The same, when only what is nearer than `far` closes a point in.
    pub fn within(&self, part: usize, points: &[(Vec3, Vec3)], rays: u32, far: f32) -> Vec<f32> {
        open(&self.scenes[self.group[part]], points, rays, far, self.lift)
    }
}
