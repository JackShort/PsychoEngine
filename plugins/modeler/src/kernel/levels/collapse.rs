//! Take away the edges that matter least, one at a time, on a surface that may
//! be open, in several shells and with seams.
//!
//! A point is a place, and a wedge is one set of attributes there (Hoppe 1999).
//! Both sides of a seam share points and not wedges, so no crack can open, and
//! where an edge goes each side joins its own wedges.
//!
//! Quadrics are means over areas and overlook what is long and thin. So every
//! point that was ever there also stays with the triangle nearest to it, as in
//! Klein, Liebich and Straßer, "Mesh Reduction with Error Control" (1996). The
//! largest of those distances is a true one in metres, and an edge waits its
//! turn by both.
use super::{
    charts::Charts,
    quadric::{Quadric, Values, slope},
    spare::{Look, Rest},
};
use crate::kernel::{check::tri, mesh::Mesh, organic::apart::{Room, crossed, slit}};
use glam::{DVec3, Vec2, Vec3};
use std::{cmp::Reverse, collections::{BinaryHeap, HashMap}};

/// Pull towards the points that were there, which spreads points evenly where
/// no place is better than another.
const STAY: f64 = 1e-6;
/// A line that must not move, against the surface beside it.
const LINE: f64 = 1.;
const OPEN: f64 = 4.;
/// Shape of a triangle from 0 to 1, below which it is a needle.
const NEEDLE: f64 = 0.2;
/// Below this a triangle is a line, and may face any way.
const SLIVER: f64 = 0.02;
/// A triangle that turns further than this at one step, as a cosine, costs
/// extra, and so does a new needle.
const TURN: f64 = 0.3;
/// That much more, in squared metres.
const EXTRA: f64 = 9.;
/// A normal that leans further from its triangle than this, as a cosine, lights
/// the wrong side.
const LEAN: f64 = 0.1;
/// Edges that could not go get another look each time the error has grown by
/// this much, in squared metres.
const AGAIN: f64 = 2.;
/// A spot in the colours of another place counts so many times its area.
const STRAY: f64 = 4.;
/// Tunnels that one step may close.
const LOOPS: usize = 4;
/// Sides of a triangle, against the whole model, from which its middle counts.
const LARGE: f64 = 0.03;
/// A piece that came loose with no more triangles than this may go.
const CRUMB: usize = 24;
/// Old points that one triangle remembers.
const WITNESSES: usize = 32;
const NONE: u32 = u32::MAX;

/// What a full step of an attribute counts, in metres on the surface.
#[derive(Clone, Copy, Debug)]
pub struct Costs {
    pub normal: f64,
    /// For a metre by which the texture slides.
    pub texture: f64,
    pub color: f64,
    pub weight: f64,
}

// Numbers of attributes.
const NORMAL: u32 = 0;
const COLOR: u32 = 3;
const UV: u32 = 8;
const JOINT: u32 = 1 << 16;

#[derive(Clone, Copy, Debug)]
struct Witness {
    at: Vec3,
    far: f32,
    /// What the surface looked like here. `NONE` on a border, and once no such
    /// surface is left around it.
    kind: u32,
}

#[derive(Clone)]
pub struct Web<'a> {
    mesh: &'a Mesh,
    /// Materials that look the same have the same number here.
    kinds: &'a [u32],
    points: Vec<DVec3>,
    /// Three wedges for each triangle. `NONE` for one that is gone.
    triangles: Vec<[u32; 3]>,
    /// The point of each wedge.
    point: Vec<u32>,
    /// Triangles around each point, some of which may be gone.
    around: Vec<Vec<u32>>,
    surface: Vec<Quadric>,
    /// Area behind each point's quadric.
    area: Vec<f64>,
    values: Vec<Values>,
    /// The old vertex that each wedge is nearest to.
    from: Vec<u32>,
    witnesses: Vec<Vec<Witness>>,
    /// Points where more than two triangles meet at an edge stay.
    stuck: Vec<bool>,
    stamp: Vec<u32>,
    /// Piece and material of each triangle as one number, and how many
    /// triangles each of them still has. None may lose its last.
    group: Vec<u32>,
    left: Vec<usize>,
    pub live: usize,
    costs: Costs,
    /// For each UV set, metres for one side of the texture.
    metres: Vec<f64>,
    middle: DVec3,
    charts: Option<std::sync::Arc<Charts>>,
    /// Where the triangles are, if none may run through another.
    room: Option<Room>,
}

struct Plan {
    kept: u32,
    gone: u32,
    at: DVec3,
    /// Mean square of all errors.
    cost: f64,
}

impl<'a> Web<'a> {
    /// `piece` numbers the mesh each vertex came from. Points of different
    /// pieces never join, even in one place.
    pub fn new(mesh: &'a Mesh, kinds: &'a [u32], piece: &[u32], costs: Costs) -> Self {
        let bounds = mesh.bounds();
        let middle = bounds.map_or(DVec3::ZERO, |b| b.center());
        let mut points: Vec<DVec3> = vec![];
        let mut seen = std::collections::HashMap::new();
        let point: Vec<u32> = mesh
            .positions
            .iter()
            .zip(piece)
            .map(|(p, k)| {
                *seen.entry((p.to_array().map(|x| (x + 0.).to_bits()), *k)).or_insert_with(|| {
                    points.push(p.as_dvec3() - middle);
                    points.len() as u32 - 1
                })
            })
            .collect();
        let n = points.len();
        let mut out = Self {
            mesh,
            kinds,
            triangles: mesh.triangles.clone(),
            around: vec![vec![]; n],
            surface: vec![Quadric::default(); n],
            area: vec![0.; n],
            values: vec![Values::default(); point.len()],
            from: (0..point.len() as u32).collect(),
            witnesses: vec![vec![]; mesh.triangles.len()],
            stuck: vec![false; n],
            stamp: vec![0; n],
            group: vec![0; mesh.triangles.len()],
            left: vec![],
            live: 0,
            metres: mesh.uvs.iter().map(|u| 1. / crate::kernel::compare::layout(mesh, &u.at).density.max(1e-9)).collect(),
            costs,
            middle,
            charts: Charts::new(mesh).map(Into::into),
            room: None,
            points,
            point,
        };
        let mut groups = std::collections::HashMap::new();
        for t in 0..out.triangles.len() {
            let c = out.triangles[t].map(|w| out.point[w as usize]);
            if c[0] == c[1] || c[1] == c[2] || c[2] == c[0] {
                out.triangles[t] = [NONE; 3];
                continue;
            }
            out.live += 1;
            let next = out.left.len() as u32;
            let group = *groups.entry((piece[mesh.triangles[t][0] as usize], mesh.material(t))).or_insert(next);
            if group == next {
                out.left.push(0);
            }
            out.group[t] = group;
            out.left[group as usize] += 1;
            c.iter().for_each(|&p| out.around[p as usize].push(t as u32));
        }
        out.lines();
        for t in 0..out.triangles.len() {
            out.measure(t);
        }
        for p in 0..n {
            if let Some(&t) = out.around[p].first() {
                let kind = Some(out.kind(t)).filter(|k| out.around[p].iter().all(|&o| out.kind(o) == *k)).unwrap_or(NONE);
                out.witnesses[t as usize].push(Witness { at: out.points[p].as_vec3(), far: 0., kind });
            }
        }
        // The middle of a large triangle is far from its corners.
        let large = bounds.map_or(0., |b| b.size().length() * LARGE).powi(2);
        for t in 0..out.triangles.len() as u32 {
            if out.triangles[t as usize][0] != NONE {
                let c = out.place(t);
                if cross(c).length() > large {
                    let kind = out.kind(t);
                    out.witnesses[t as usize].push(Witness { at: ((c[0] + c[1] + c[2]) / 3.).as_vec3(), far: 0., kind });
                }
            }
        }
        out
    }

    /// From now on no step makes triangles run through each other, or turns a
    /// thin part inside out.
    pub fn keep_apart(&mut self) {
        let area: f64 = (0..self.triangles.len() as u32).filter(|&t| self.triangles[t as usize][0] != NONE).map(|t| cross(self.place(t)).length()).sum();
        let mut room = Room::new((area / self.live.max(1) as f64).sqrt() * 2.);
        (0..self.triangles.len() as u32).filter(|&t| self.triangles[t as usize][0] != NONE).for_each(|t| room.put(t, &self.place(t)));
        self.room = Some(room);
    }
    fn ids(&self, t: u32) -> [u32; 3] {
        self.triangles[t as usize].map(|w| self.point[w as usize])
    }
    /// Whether more triangles would run through each other than do now, or
    /// leave a slit between them.
    fn tangles(&self, plan: &Plan, sides: &[u32]) -> bool {
        let Some(room) = &self.room else { return false };
        let (u, v) = (plan.kept, plan.gone);
        let mut fan: Vec<u32> = [u, v].iter().flat_map(|&p| self.around[p as usize].iter().copied()).filter(|&t| self.triangles[t as usize][0] != NONE).collect();
        fan.sort_unstable();
        fan.dedup();
        let count = |own: &[(u32, [u32; 3], [DVec3; 3])], enough: usize| {
            let mut n = 0;
            for (i, (_, ids, place)) in own.iter().enumerate() {
                n += own[..i].iter().filter(|o| crossed(*ids, place, o.1, &o.2) || slit(*ids, place, o.1, &o.2)).count();
                n += room.near(place).into_iter().filter(|&o| self.triangles[o as usize][0] != NONE && fan.binary_search(&o).is_err()).filter(|&o| {
                    let (other, at) = (self.ids(o), self.place(o));
                    crossed(*ids, place, other, &at) || slit(*ids, place, other, &at)
                }).count();
                if n > enough {
                    break;
                }
            }
            n
        };
        let after: Vec<_> = fan.iter().filter(|t| !sides.contains(t)).map(|&t| {
            let ids = self.ids(t);
            let place = ids.map(|p| if p == u || p == v { plan.at } else { self.points[p as usize] });
            (t, ids.map(|p| if p == v { u } else { p }), place)
        }).collect();
        if count(&after, 0) == 0 {
            return false;
        }
        let before: Vec<_> = fan.iter().map(|&t| (t, self.ids(t), self.place(t))).collect();
        count(&after, usize::MAX) > count(&before, usize::MAX)
    }

    fn kind(&self, t: u32) -> u32 {
        let m = self.mesh.material(t as usize);
        self.kinds.get(m as usize).copied().unwrap_or(m)
    }
    fn corner(&self, t: u32, p: u32) -> Option<usize> {
        self.triangles[t as usize].iter().position(|&w| w != NONE && self.point[w as usize] == p)
    }
    fn place(&self, t: u32) -> [DVec3; 3] {
        self.triangles[t as usize].map(|w| self.points[self.point[w as usize] as usize])
    }
    /// Triangles at an edge.
    fn sides(&self, u: u32, v: u32) -> Vec<u32> {
        self.around[u as usize].iter().copied().filter(|&t| self.corner(t, v).is_some()).collect()
    }

    /// Hold open edges and those where an attribute jumps in their place, and
    /// points at edges that are no surface altogether.
    fn lines(&mut self) {
        for t in 0..self.triangles.len() as u32 {
            if self.triangles[t as usize][0] == NONE {
                continue;
            }
            for k in 0..3 {
                let own = self.triangles[t as usize];
                let (i, j) = (own[k], own[(k + 1) % 3]);
                let (u, v) = (self.point[i as usize], self.point[j as usize]);
                let sides = self.sides(u, v);
                if sides.len() > 2 {
                    self.stuck[u as usize] = true;
                    self.stuck[v as usize] = true;
                }
                let other = sides.iter().find(|&&o| o != t);
                let weight = match other {
                    None => OPEN,
                    Some(&o) => {
                        let theirs = self.triangles[o as usize];
                        if self.mesh.material(t as usize) == self.mesh.material(o as usize) && theirs.contains(&i) && theirs.contains(&j) {
                            continue;
                        }
                        LINE
                    }
                };
                let [a, b, c] = self.place(t);
                let normal = (b - a).cross(c - a).normalize_or_zero();
                let (p, q) = (self.points[u as usize], self.points[v as usize]);
                let line = Quadric::plane((q - p).cross(normal).normalize_or_zero(), p, p.distance_squared(q) * weight * 0.5);
                self.surface[u as usize].add(&line);
                self.surface[v as usize].add(&line);
            }
        }
    }
    /// What a triangle adds to its corners.
    fn measure(&mut self, t: usize) {
        let tri = self.triangles[t];
        if tri[0] == NONE {
            return;
        }
        let place = self.place(t as u32);
        let cross = (place[1] - place[0]).cross(place[2] - place[0]);
        let area = cross.length() / 2.;
        if area < 1e-16 {
            return;
        }
        let mesh = self.mesh;
        let mut own = Values { weight: area, ..Values::default() };
        let mut put = |id: u32, value: &dyn Fn(usize) -> f64| {
            let x = tri.map(|w| value(w as usize));
            if x != [0.; 3] {
                let (g, d) = slope(place, cross, x);
                own.add(id, g, d, area);
            }
        };
        if !mesh.normals.is_empty() {
            (0..3).for_each(|k| put(NORMAL + k as u32, &|w| f64::from(mesh.normals[w][k]) * self.costs.normal));
        }
        if !mesh.colors.is_empty() {
            (0..4).for_each(|k| put(COLOR + k as u32, &|w| f64::from(mesh.colors[w][k]) * self.costs.color));
        }
        for (s, set) in mesh.uvs.iter().enumerate() {
            let scale = self.metres[s] * self.costs.texture;
            (0..2).for_each(|k| put(UV + (s * 2 + k) as u32, &|w| f64::from(set.at[w][k]) * scale));
        }
        if !mesh.weights.is_empty() {
            let mut joints: Vec<u16> = tri.iter().flat_map(|&w| (0..4).filter(move |&k| mesh.weights[w as usize][k] > 0.).map(move |k| mesh.joints[w as usize][k])).collect();
            joints.sort_unstable();
            joints.dedup();
            for j in joints {
                let of = |w: usize| (0..4).filter(|&k| mesh.joints[w][k] == j).map(|k| f64::from(mesh.weights[w][k])).sum::<f64>();
                put(JOINT + u32::from(j), &|w| of(w) * self.costs.weight);
            }
        }
        let normal = cross.normalize_or_zero();
        for (k, w) in tri.into_iter().enumerate() {
            let p = self.point[w as usize] as usize;
            self.surface[p].add(&Quadric::plane(normal, place[0], area));
            self.surface[p].add(&Quadric::point(place[k], area * STAY));
            self.area[p] += area;
            self.values[w as usize].join(&own);
        }
    }

    /// Wedges at two points that become one, a pair for each side of the edge.
    fn pairs(&self, u: u32, v: u32, sides: &[u32]) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = sides
            .iter()
            .filter_map(|&t| Some((self.triangles[t as usize][self.corner(t, u)?], self.triangles[t as usize][self.corner(t, v)?])))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
    fn wedges(&self, p: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self.around[p as usize].iter().filter_map(|&t| self.corner(t, p).map(|k| self.triangles[t as usize][k])).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Where the two ends of an edge would meet, and what that costs.
    fn plan(&self, u: u32, v: u32) -> Option<Plan> {
        let (fu, fv) = (self.stuck[u as usize], self.stuck[v as usize]);
        if fu && fv {
            return None;
        }
        let (kept, gone) = if fv { (v, u) } else { (u, v) };
        let sides = self.sides(kept, gone);
        let mut sum = self.surface[kept as usize];
        sum.add(&self.surface[gone as usize]);
        let pairs = self.pairs(kept, gone, &sides);
        for group in groups(&pairs) {
            let mut all = Values::default();
            group.iter().for_each(|&w| all.join(&self.values[w as usize]));
            sum.add(&all.quadric());
        }
        for w in self.wedges(kept).into_iter().chain(self.wedges(gone)).filter(|w| !pairs.iter().any(|p| p.0 == *w || p.1 == *w)) {
            sum.add(&self.values[w as usize].quadric());
        }
        let (p, r) = (self.points[kept as usize], self.points[gone as usize]);
        let at = if fu || fv {
            p
        } else {
            let best = sum.best().filter(|x| x.distance(p).max(x.distance(r)) < 1.5 * p.distance(r));
            [best, Some((p + r) * 0.5), Some(p), Some(r)].into_iter().flatten().min_by(|a, b| sum.at(*a).total_cmp(&sum.at(*b)))?
        };
        let area = (self.area[kept as usize] + self.area[gone as usize]).max(1e-300);
        // Between edges that cost alike, short ones first.
        Some(Plan { kept, gone, at, cost: sum.at(at) / area + 1e-7 * p.distance_squared(r) })
    }

    /// Points next to both ends of an edge without a triangle there. The three
    /// edges run around a tunnel or a neck, which closes when one of them goes.
    fn loops(&self, u: u32, v: u32, sides: &[u32]) -> Vec<u32> {
        let (a, b) = (self.next(u), self.next(v));
        a.into_iter().filter(|p| b.binary_search(p).is_ok() && !sides.iter().any(|&t| self.corner(t, *p).is_some())).collect()
    }
    /// The way the surface faced where a triangle is, by the normals it has.
    fn outward(&self, t: u32) -> DVec3 {
        let of = |w: u32| self.mesh.normals.get(self.from[w as usize] as usize).map_or(DVec3::ZERO, |n| n.as_dvec3());
        self.triangles[t as usize].map(of).into_iter().sum()
    }
    /// Whether every piece and material keeps a triangle without these.
    fn spares(&self, list: &[u32]) -> bool {
        list.iter().all(|t| self.left[self.group[*t as usize] as usize] > list.iter().filter(|o| self.group[**o as usize] == self.group[*t as usize]).count())
    }

    /// Whether the surface stays a surface, and no triangle turns over. If so,
    /// how many times its cost an ugly step should count.
    fn sound(&self, plan: &Plan) -> Option<f64> {
        let (u, v) = (plan.kept, plan.gone);
        let sides = self.sides(u, v);
        if sides.is_empty() || sides.len() > 2 || !self.spares(&sides) {
            return None;
        }
        let rim = |p: u32| self.next(p).iter().any(|&q| self.sides(p, q).len() == 1);
        // The link condition of Dey, Edelsbrunner, Guha and Nekhayev (1999).
        // Where it fails the surface is cut and healed, which needs a surface
        // on both sides.
        let loops = self.loops(u, v, &sides);
        if !loops.is_empty() {
            let whole = |&w: &u32| !self.stuck[w as usize] && !rim(w) && self.sides(u, w).len() == 2 && self.sides(v, w).len() == 2;
            if sides.len() != 2 || loops.len() > LOOPS || self.stuck[u as usize] || rim(u) || rim(v) || !loops.iter().all(whole) {
                return None;
            }
        }
        // Two open rims would touch in one point.
        if sides.len() == 2 && rim(u) && rim(v) {
            return None;
        }
        // Two triangles back to back on the same three points are a plate
        // without thickness, and chance decides at every pixel which one shows.
        let gone = &sides;
        let mut left: Vec<[u32; 3]> = [u, v]
            .iter()
            .flat_map(|&p| self.around[p as usize].iter().filter(move |t| !gone.contains(t) && self.corner(**t, p).is_some()))
            .map(|&t| {
                let mut own = self.triangles[t as usize].map(|w| self.point[w as usize]).map(|p| if p == v { u } else { p });
                own.sort_unstable();
                own
            })
            .collect();
        left.sort_unstable();
        if left.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        let (mut faces, mut extra) = (0, 1.);
        for p in [u, v] {
            for &t in self.around[p as usize].iter().filter(|t| !sides.contains(t)) {
                let Some(k) = self.corner(t, p) else { continue };
                faces += 1;
                let was = self.place(t);
                let mut now = was;
                now[k] = plan.at;
                let (x, y) = (cross(was), cross(now));
                let turn = x.normalize_or_zero().dot(y.normalize_or_zero());
                let (old, new) = (shape(x, was), shape(y, now));
                if new > SLIVER && (if old > SLIVER { turn <= 0. } else { self.outward(t).dot(y) <= 0. }) {
                    return None;
                }
                if (turn < TURN && old > 1e-3) || new < NEEDLE.min(0.9 * old) {
                    extra = EXTRA;
                }
            }
        }
        // A closed shell of four triangles is the smallest there is.
        (faces > 2 || sides.len() == 1 && faces > 0).then_some(extra)
    }
    /// Whether the texture of the triangles that stay keeps its side up. If so,
    /// what the spots cost that would show another part of it.
    fn unfolded(&self, plan: &Plan, pairs: &[(u32, u32)]) -> Option<f64> {
        let sets = self.mesh.uvs.len() as u32;
        let mut spots = 0.;
        if sets == 0 {
            return Some(spots);
        }
        let groups = groups(pairs);
        for p in [plan.kept, plan.gone] {
            for &t in &self.around[p as usize] {
                let Some(k) = self.corner(t, p) else { continue };
                if self.corner(t, if p == plan.kept { plan.gone } else { plan.kept }).is_some() {
                    continue;
                }
                let tri = self.triangles[t as usize];
                let mut own = Values::default();
                match groups.iter().find(|g| g.contains(&tri[k])) {
                    Some(g) => g.iter().for_each(|&w| own.join(&self.values[w as usize])),
                    None => own.join(&self.values[tri[k] as usize]),
                }
                for s in 0..sets {
                    let uv = |values: &Values, at: DVec3| {
                        let mut out = [0.; 2];
                        values.values(at).filter(|x| x.0 >= UV + s * 2 && x.0 < UV + s * 2 + 2).for_each(|x| out[(x.0 - UV - s * 2) as usize] = x.1);
                        glam::DVec2::from(out)
                    };
                    let at = |w: u32| uv(&self.values[w as usize], self.points[self.point[w as usize] as usize]);
                    let was = tri.map(at);
                    let mut now = was;
                    now[k] = uv(&own, plan.at);
                    let size = |c: [glam::DVec2; 3]| (c[1] - c[0]).perp_dot(c[2] - c[0]);
                    let (x, y) = (size(was), size(now));
                    // Smaller than this is a line in the texture already.
                    let least = 1e-9 * self.metres[s as usize].powi(2) * self.costs.texture.powi(2);
                    if x.abs() > least && x * y <= 0. {
                        return None;
                    }
                    if let Some(charts) = self.charts.as_ref().filter(|_| s == 0) {
                        let mut place = self.place(t);
                        place[k] = plan.at;
                        spots += STRAY * charts.stray(t, now.map(|p| p / (self.metres[0] * self.costs.texture))) * cross(place).length() / 2.;
                    }
                }
            }
        }
        Some(spots)
    }

    /// The triangles that would be left, and how far each old point would be
    /// from the nearest of them that looks the same. Where none does, a spot as
    /// wide as what goes gets another look.
    fn deviation(&self, plan: &Plan) -> (f64, Vec<(u32, Vec<Witness>)>) {
        let mut left: Vec<(u32, [DVec3; 3])> = vec![];
        let mut old: Vec<Witness> = vec![];
        let mut areas: Vec<(u32, f64)> = vec![];
        for p in [plan.kept, plan.gone] {
            for &t in &self.around[p as usize] {
                let Some(k) = self.corner(t, p) else { continue };
                let twice = self.corner(t, if p == plan.kept { plan.gone } else { plan.kept }).is_some();
                if !twice || p == plan.kept {
                    old.extend(&self.witnesses[t as usize]);
                    let (kind, area) = (self.kind(t), cross(self.place(t)).length() / 2.);
                    match areas.iter_mut().find(|a| a.0 == kind) {
                        Some(a) => a.1 += area,
                        None => areas.push((kind, area)),
                    }
                }
                if !twice {
                    let mut c = self.place(t);
                    c[k] = plan.at;
                    left.push((t, c));
                }
            }
        }
        let mut out: Vec<(u32, Vec<Witness>)> = left.iter().map(|l| (l.0, vec![])).collect();
        let kinds: Vec<u32> = left.iter().map(|l| self.kind(l.0)).collect();
        let mut most = 0f64;
        for w in old {
            let at = w.at.as_dvec3();
            let kept = w.kind != NONE && kinds.contains(&w.kind);
            let near = left
                .iter()
                .enumerate()
                .filter(|(i, _)| !kept || kinds[*i] == w.kind)
                .map(|(i, (_, c))| (i, at.distance_squared(tri::closest(at, *c).0)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, mut far)) = near {
                if w.kind != NONE && !kept {
                    far = far.max(areas.iter().find(|a| a.0 == w.kind).map_or(0., |a| a.1));
                }
                most = most.max(far);
                out[i].1.push(Witness { at: w.at, far: far as f32, kind: if kept { w.kind } else { NONE } });
            }
        }
        out.iter_mut().for_each(|o| thin(&mut o.1));
        (most, out)
    }

    fn remove(&mut self, t: u32) {
        let old = std::mem::replace(&mut self.triangles[t as usize], [NONE; 3]);
        if old[0] != NONE {
            // Unlink all three corners while we still know them. The point
            // opposite a collapsed edge may lose its last incident face.
            for w in old {
                let p = self.point[w as usize] as usize;
                self.around[p].retain(|&other| other != t);
            }
            self.live -= 1;
            self.left[self.group[t as usize] as usize] -= 1;
            self.witnesses[t as usize] = vec![];
        }
    }

    /// Take away whole shells.
    fn drop(&mut self, list: &[u32]) {
        for &t in list {
            for w in self.triangles[t as usize].into_iter().filter(|&w| w != NONE) {
                let p = self.point[w as usize] as usize;
                self.stamp[p] += 1;
                self.around[p].clear();
            }
        }
        list.iter().for_each(|&t| self.remove(t));
    }

    /// Returns the points whose surroundings changed.
    fn apply(&mut self, plan: &Plan, witnesses: Vec<(u32, Vec<Witness>)>) -> Vec<u32> {
        let (u, v) = (plan.kept, plan.gone);
        let sides = self.sides(u, v);
        let loops = self.loops(u, v, &sides);
        // Around each tunnel, the triangles that become neighbours: one from
        // each end, whichever run opposite ways along the edge.
        let mut mates: Vec<(u32, u32, u32)> = vec![];
        for &w in &loops {
            let leaves = |s: &Self, t: u32| s.corner(t, w).is_some_and(|k| { let next = s.triangles[t as usize][(k + 1) % 3]; [u, v].contains(&s.point[next as usize]) });
            for a in self.sides(u, w) {
                if let Some(b) = self.sides(v, w).into_iter().find(|&b| leaves(self, a) != leaves(self, b)) {
                    mates.extend([(a, w, b), (b, w, a)]);
                }
            }
        }
        let pairs = self.pairs(u, v, &sides);
        let mut to: Vec<(u32, u32)> = vec![];
        for group in groups(&pairs) {
            let first = group[0];
            let near = |w: u32| self.mesh.positions[self.from[w as usize] as usize].as_dvec3().distance_squared(plan.at + self.middle);
            let from = group.iter().copied().min_by(|&a, &b| near(a).total_cmp(&near(b))).map_or(self.from[first as usize], |w| self.from[w as usize]);
            for &w in &group[1..] {
                let add = std::mem::take(&mut self.values[w as usize]);
                self.values[first as usize].join(&add);
                to.push((w, first));
            }
            self.from[first as usize] = from;
        }
        sides.iter().for_each(|&t| self.remove(t));
        let moved = std::mem::take(&mut self.around[v as usize]);
        for t in moved.into_iter().chain(self.around[u as usize].clone()) {
            for k in 0..3 {
                let w = self.triangles[t as usize][k];
                let w = to.iter().find(|x| x.0 == w).map_or(w, |x| x.1);
                self.triangles[t as usize][k] = w;
                if self.point[w as usize] == v {
                    self.point[w as usize] = u;
                }
            }
            if !self.around[u as usize].contains(&t) {
                self.around[u as usize].push(t);
            }
        }
        let (q, area) = (self.surface[v as usize], self.area[v as usize]);
        self.surface[u as usize].add(&q);
        self.area[u as usize] += area;
        self.points[u as usize] = plan.at;
        self.stamp[u as usize] += 1;
        self.stamp[v as usize] += 1;
        if let Some(mut room) = self.room.take() {
            self.around[u as usize].iter().for_each(|&t| room.put(t, &self.place(t)));
            self.room = Some(room);
        }
        for (t, list) in witnesses {
            self.witnesses[t as usize] = list;
        }
        let mut changed = vec![u];
        if !loops.is_empty() {
            for p in std::iter::once(u).chain(loops) {
                changed.push(p);
                changed.extend(self.cut(p, &mates));
            }
            changed.retain(|&p| !self.around[p as usize].is_empty());
            changed.sort_unstable();
            changed.dedup();
        }
        changed
    }

    /// Give every fan of triangles around a point a point of its own. `mates`
    /// names the neighbour of a triangle at an edge that four share.
    fn cut(&mut self, p: u32, mates: &[(u32, u32, u32)]) -> Vec<u32> {
        let mut rest = self.around[p as usize].clone();
        let mut made = vec![];
        let mut fans: Vec<Vec<u32>> = vec![];
        while let Some(start) = rest.pop() {
            let mut fan = vec![start];
            let mut i = 0;
            while i < fan.len() {
                let t = fan[i];
                i += 1;
                for q in self.triangles[t as usize].map(|w| self.point[w as usize]).into_iter().filter(|&q| q != p) {
                    let at: Vec<u32> = self.sides(p, q);
                    let near = if at.len() == 2 {
                        at.into_iter().find(|&o| o != t)
                    } else {
                        mates.iter().find(|m| m.0 == t && (m.1 == p || m.1 == q)).map(|m| m.2)
                    };
                    if let Some(k) = near.and_then(|o| rest.iter().position(|&r| r == o)) {
                        fan.push(rest.swap_remove(k));
                    }
                }
            }
            fans.push(fan);
        }
        fans.sort_by_key(|f| (Reverse(f.len()), f[0]));
        for (k, fan) in fans.into_iter().enumerate() {
            if k == 0 {
                continue;
            }
            let new = self.points.len() as u32;
            self.points.push(self.points[p as usize]);
            self.surface.push(self.surface[p as usize]);
            self.area.push(self.area[p as usize]);
            self.stuck.push(false);
            self.stamp.push(0);
            self.around[p as usize].retain(|t| !fan.contains(t));
            let mut copies: Vec<(u32, u32)> = vec![];
            for &t in &fan {
                let Some(c) = self.corner(t, p) else { continue };
                let w = self.triangles[t as usize][c];
                let known = copies.iter().find(|x| x.0 == w).map(|x| x.1);
                let copy = known.unwrap_or(self.point.len() as u32);
                if known.is_none() {
                    self.point.push(new);
                    self.values.push(self.values[w as usize].clone());
                    self.from.push(self.from[w as usize]);
                    copies.push((w, copy));
                }
                self.triangles[t as usize][c] = copy;
            }
            self.around.push(fan);
            made.push(new);
        }
        self.stamp[p as usize] += 1;
        made
    }
    /// The whole shell around a point, if it is a closed crumb.
    fn crumb(&self, p: u32) -> Option<Vec<u32>> {
        let (mut open, mut known, mut own) = (vec![p], vec![p], vec![]);
        while let Some(q) = open.pop() {
            for &t in &self.around[q as usize] {
                if !own.contains(&t) {
                    own.push(t);
                }
            }
            if own.len() > CRUMB {
                return None;
            }
            for r in self.next(q).into_iter().filter(|r| !known.contains(r)).collect::<Vec<_>>() {
                known.push(r);
                open.push(r);
            }
        }
        (!own.is_empty()).then_some(own)
    }
    /// Half the length of a few triangles, corner to corner.
    fn extent(&self, list: &[u32]) -> f64 {
        crate::kernel::solid::Bounds::of(list.iter().flat_map(|&t| self.place(t))).map_or(0., |b| b.size().length() / 2.)
    }

    /// How far the old points of a few triangles are from all the others,
    /// squared, and which triangle each would stay with.
    fn missed(&self, list: &[u32]) -> (f64, Vec<(u32, Witness)>) {
        let old: Vec<Witness> = list.iter().flat_map(|&t| self.witnesses[t as usize].iter().copied()).collect();
        let Some(bounds) = crate::kernel::solid::Bounds::of(old.iter().map(|w| w.at.as_dvec3())) else { return (0., vec![]) };
        let (middle, radius) = ((bounds.min + bounds.max) / 2., bounds.size().length() / 2.);
        // From the middle to a box around each triangle, and to its corners.
        let rough = |t: u32| {
            let [a, b, c] = self.place(t);
            let near = middle.clamp(a.min(b).min(c), a.max(b).max(c)).distance(middle);
            (t, near, a.distance(middle).min(b.distance(middle)).min(c.distance(middle)))
        };
        let all: Vec<(u32, f64, f64)> = (0..self.triangles.len() as u32).filter(|t| self.triangles[*t as usize][0] != NONE && !list.contains(t)).map(rough).collect();
        let most = all.iter().map(|a| a.2).fold(f64::INFINITY, f64::min) + radius * 2.;
        let close: Vec<(u32, [DVec3; 3])> = all.iter().filter(|a| a.1 <= most).map(|a| (a.0, self.place(a.0))).collect();
        let mut far = 0f64;
        let heir = |w: Witness| {
            let at = w.at.as_dvec3();
            let (t, off) = close.iter().map(|(t, c)| (*t, at.distance_squared(tri::closest(at, *c).0))).min_by(|a, b| a.1.total_cmp(&b.1))?;
            far = far.max(off);
            Some((t, Witness { far: off as f32, kind: if self.kind(t) == w.kind { w.kind } else { NONE }, ..w }))
        };
        let heirs = old.into_iter().filter_map(heir).collect();
        (far, heirs)
    }
    fn inherit(&mut self, heirs: Vec<(u32, Witness)>) {
        let mut changed: Vec<u32> = heirs.iter().map(|h| h.0).collect();
        heirs.into_iter().for_each(|(t, w)| self.witnesses[t as usize].push(w));
        changed.sort_unstable();
        changed.dedup();
        changed.into_iter().for_each(|t| thin(&mut self.witnesses[t as usize]));
    }

    /// Points next to one, each once.
    fn next(&self, p: u32) -> Vec<u32> {
        let mut out: Vec<u32> = self.around[p as usize].iter().flat_map(|&t| self.triangles[t as usize]).map(|w| self.point[w as usize]).filter(|&q| q != p).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Triangles that hang together, and the points that were on them.
    fn shells(&self) -> Vec<Vec<u32>> {
        let mut of = vec![NONE; self.points.len()];
        let mut out: Vec<Vec<u32>> = vec![];
        for start in 0..self.points.len() as u32 {
            if of[start as usize] != NONE || self.around[start as usize].is_empty() {
                continue;
            }
            let k = out.len() as u32;
            of[start as usize] = k;
            let (mut open, mut own) = (vec![start], vec![]);
            while let Some(p) = open.pop() {
                own.extend(self.around[p as usize].iter().filter(|&&t| self.triangles[t as usize].iter().all(|&w| w != NONE) && self.point[self.triangles[t as usize][0] as usize] == p));
                for q in self.next(p) {
                    if of[q as usize] == NONE {
                        of[q as usize] = k;
                        open.push(q);
                    }
                }
            }
            own.sort_unstable();
            out.push(own);
        }
        out
    }

    /// The mesh as it is now, with the old vertex that each of its vertices is
    /// nearest to and the old triangle that each of its triangles was.
    pub fn mesh(&self) -> (Mesh, Vec<u32>, Vec<u32>) {
        let mut out = Mesh { uvs: self.mesh.uvs.iter().map(|u| crate::kernel::mesh::UvSet { name: u.name.clone(), at: vec![] }).collect(), ..Mesh::default() };
        let mut new = vec![NONE; self.point.len()];
        let (mut from, mut of) = (vec![], vec![]);
        for (t, tri) in self.triangles.iter().enumerate().filter(|(_, t)| t[0] != NONE) {
            let own = tri.map(|w| {
                if new[w as usize] == NONE {
                    new[w as usize] = from.len() as u32;
                    from.push(self.from[w as usize]);
                    self.write(w, &mut out);
                }
                new[w as usize]
            });
            out.triangles.push(own);
            if !self.mesh.materials.is_empty() {
                out.materials.push(self.mesh.materials[t]);
            }
            of.push(t as u32);
        }
        self.relight(&mut out, &mut from, &of);
        (out, from, of)
    }
    /// Where a thin part folds, its lower side comes to the top and would keep
    /// the normals of the lower side. Corners like that get normals from the
    /// triangles around them that face about the same way.
    fn relight(&self, out: &mut Mesh, from: &mut Vec<u32>, of: &[u32]) {
        if out.normals.is_empty() {
            return;
        }
        let leans = |mesh: &Mesh, t: usize, k: usize| {
            let n = mesh.normals[mesh.triangles[t][k] as usize].as_dvec3();
            n.dot(mesh.cross(t).normalize_or_zero()) < LEAN
        };
        // Leaves and grass lean on purpose, from the beginning.
        let bad: Vec<[bool; 3]> = (0..of.len()).map(|t| [0, 1, 2].map(|k| leans(out, t, k) && !leans(self.mesh, of[t] as usize, k))).collect();
        let mut near: HashMap<[u32; 3], Vec<(DVec3, f64)>> = HashMap::new();
        let place = |out: &Mesh, i: u32| out.positions[i as usize].to_array().map(|x| (x + 0.).to_bits());
        for t in 0..of.len() {
            let corners = out.triangles[t].map(|i| out.positions[i as usize].as_dvec3());
            let way = out.cross(t).normalize_or_zero();
            for k in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|j| corners[(k + j) % 3]);
                let angle = (b - a).angle_between(c - a);
                near.entry(place(out, out.triangles[t][k])).or_default().push((way, if angle.is_finite() { angle } else { 0. }));
            }
        }
        let (mut old, mut new): (Vec<u32>, Vec<Vec3>) = ((0..out.positions.len() as u32).collect(), vec![]);
        for (t, bad) in bad.iter().enumerate() {
            let way = out.cross(t).normalize_or_zero();
            for k in (0..3).filter(|&k| bad[k] && way != DVec3::ZERO) {
                let i = out.triangles[t][k];
                let sum: DVec3 = near[&place(out, i)].iter().filter(|(w, _)| w.dot(way) > 0.5).map(|(w, a)| *w * *a).sum();
                out.triangles[t][k] = old.len() as u32;
                old.push(i);
                new.push(sum.normalize_or(way).as_vec3());
                from.push(from[i as usize]);
            }
        }
        out.pick(&old);
        out.normals.truncate(old.len() - new.len());
        out.normals.extend(new);
    }
    fn write(&self, w: u32, out: &mut Mesh) {
        let (old, at) = (self.from[w as usize] as usize, self.points[self.point[w as usize] as usize]);
        let own = &self.values[w as usize];
        // A place that never moved keeps its values to the last bit.
        let still = (self.mesh.positions[old].as_dvec3() - self.middle).distance_squared(at) < 1e-16;
        out.positions.push(if still { self.mesh.positions[old] } else { (at + self.middle).as_vec3() });
        let mut normal = DVec3::ZERO;
        let mut color = [0f64; 4];
        let mut uvs = vec![[0f64; 2]; self.mesh.uvs.len()];
        let mut skin: Vec<(u16, f64)> = vec![];
        for (id, x) in own.values(at) {
            match id {
                JOINT.. => skin.push(((id - JOINT) as u16, x / self.costs.weight)),
                UV.. => uvs[((id - UV) / 2) as usize][((id - UV) % 2) as usize] = x / (self.metres[((id - UV) / 2) as usize] * self.costs.texture),
                COLOR.. => color[(id - COLOR) as usize] = x / self.costs.color,
                _ => normal[id as usize] = x / self.costs.normal,
            }
        }
        let still = still || own.weight <= 0.;
        if let Some(n) = self.mesh.normals.get(old) {
            out.normals.push(if still { *n } else { normal.normalize_or(n.as_dvec3()).as_vec3() });
        }
        if let Some(c) = self.mesh.colors.get(old) {
            out.colors.push(if still { *c } else { color.map(|x| x.clamp(0., 1.) as f32) });
        }
        for ((set, was), uv) in out.uvs.iter_mut().zip(&self.mesh.uvs).zip(uvs) {
            set.at.push(if still { was.at[old] } else { Vec2::new(uv[0] as f32, uv[1] as f32) });
        }
        if !self.mesh.weights.is_empty() {
            skin.retain(|x| x.1 > 1e-3);
            skin.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            skin.truncate(crate::kernel::mesh::INFLUENCES);
            let sum: f64 = skin.iter().map(|x| x.1).sum();
            if still || sum <= 0. {
                out.joints.push(self.mesh.joints[old]);
                out.weights.push(self.mesh.weights[old]);
            } else {
                skin.resize(crate::kernel::mesh::INFLUENCES, (0, 0.));
                out.joints.push([0, 1, 2, 3].map(|k| skin[k].0));
                out.weights.push([0, 1, 2, 3].map(|k| (skin[k].1 / sum) as f32));
            }
        }
    }
}

/// No more old points than one triangle remembers.
fn thin(list: &mut Vec<Witness>) {
    if list.len() > WITNESSES {
        list.sort_by(|a, b| b.far.total_cmp(&a.far));
        // The far ones, and some of the others so that all sides stay.
        let step = (list.len() - WITNESSES / 2).div_ceil(WITNESSES / 2);
        let rest: Vec<Witness> = list[WITNESSES / 2..].iter().step_by(step).copied().collect();
        list.truncate(WITNESSES / 2);
        list.extend(rest);
    }
}
/// Wedges that become one. Two sides may share a wedge at one end only, where
/// a seam ends, and then all of them join.
fn groups(pairs: &[(u32, u32)]) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![];
    for &(a, b) in pairs {
        match out.iter_mut().find(|g| g.contains(&a) || g.contains(&b)) {
            Some(g) => [a, b].into_iter().for_each(|w| if !g.contains(&w) { g.push(w) }),
            None => out.push(vec![a, b]),
        }
    }
    out
}
fn cross([a, b, c]: [DVec3; 3]) -> DVec3 {
    (b - a).cross(c - a)
}
/// One for an even triangle, zero for a line. `cross` is twice its area.
fn shape(cross: DVec3, [a, b, c]: [DVec3; 3]) -> f64 {
    let sides = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
    2. * 3f64.sqrt() * cross.length() / sides.max(1e-300)
}

/// Something that may go: an edge, or a whole shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    Edge(u32, u32, [u32; 2]),
    Shell(u32),
    /// What a cut left, by one of its points.
    Crumb(u32),
}
/// Edges and shells in the order of what they cost.
#[derive(Clone)]
pub struct Queue {
    open: BinaryHeap<Reverse<(u64, Item)>>,
    shells: Vec<Vec<u32>>,
    rest: std::sync::Arc<Rest>,
    /// Shells that went as a whole.
    gone: Vec<bool>,
    /// Edges that could not go when their turn came, and the squared error at
    /// which they are asked again.
    parked: Vec<(u32, u32)>,
    again: f64,
    /// The largest squared error taken so far.
    pub spent: f64,
}
impl Queue {
    pub fn new(web: &Web) -> Self {
        let shells = web.shells();
        let places: Vec<Vec<[DVec3; 3]>> = shells.iter().map(|s| s.iter().map(|&t| web.place(t)).collect()).collect();
        let look = |s: &Vec<u32>| {
            let mut area = std::collections::BTreeMap::<u32, f64>::new();
            s.iter().for_each(|&t| *area.entry(web.kind(t)).or_default() += cross(web.place(t)).length() / 2.);
            // The side of a cube with this surface.
            let width = (area.values().sum::<f64>() / 6.).sqrt();
            Look { material: area.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |a| a.0), width }
        };
        let rest = Rest::new(&places, shells.iter().map(look).collect());
        let mut out = Self { open: BinaryHeap::new(), gone: vec![false; shells.len()], shells, rest: rest.into(), parked: vec![], again: 0., spent: 0. };
        for k in 0..out.shells.len() as u32 {
            let reach = out.rest.reach(k, &out.gone);
            out.open.push(Reverse(((reach * reach).to_bits(), Item::Shell(k))));
        }
        out.edges(web);
        out
    }
    fn edges(&mut self, web: &Web) {
        for p in 0..web.points.len() as u32 {
            web.next(p).into_iter().filter(|&q| p < q).for_each(|q| self.offer(web, p, q));
        }
    }
    fn offer(&mut self, web: &Web, u: u32, v: u32) {
        if let Some(plan) = web.plan(u, v) {
            // Positive numbers sort by their bits.
            self.open.push(Reverse((plan.cost.to_bits(), Item::Edge(u, v, [u, v].map(|p| web.stamp[p as usize])))));
        }
    }
    /// Go on until at most `most` triangles are left, or until the next step
    /// would be off by more than `error` metres. False if nothing more can go.
    pub fn run(&mut self, web: &mut Web, most: usize, error: f64) -> bool {
        while web.live > most {
            let next = self.open.peek().map_or(f64::INFINITY, |n| f64::from_bits(n.0.0));
            if next > self.again && !self.parked.is_empty() {
                self.again = (next * AGAIN).max(self.spent * AGAIN).max(1e-18);
                for (u, v) in std::mem::take(&mut self.parked) {
                    self.offer(web, u, v);
                }
                continue;
            }
            let Some(&Reverse((key, item))) = self.open.peek() else { return false };
            if f64::from_bits(key) > error * error {
                return true;
            }
            self.open.pop();
            match item {
                Item::Shell(s) => {
                    // What it lay against may be gone by now.
                    let reach = self.rest.reach(s, &self.gone).powi(2);
                    if reach > f64::from_bits(key) * 1.0001 {
                        self.open.push(Reverse((reach.to_bits(), item)));
                        continue;
                    }
                    let list: Vec<u32> = self.shells[s as usize].iter().copied().filter(|&t| web.triangles[t as usize][0] != NONE).collect();
                    if !web.spares(&list) {
                        continue;
                    }
                    self.gone[s as usize] = true;
                    web.drop(&list);
                }
                Item::Crumb(p) => {
                    let Some(list) = web.crumb(p).filter(|l| web.spares(l)) else { continue };
                    // What lay beside it may be gone by now, as with the links
                    // of a chain.
                    let (far, heirs) = web.missed(&list);
                    let real = web.extent(&list).powi(2).max(far);
                    if real > f64::from_bits(key) * 1.0001 {
                        self.open.push(Reverse((real.to_bits(), item)));
                        continue;
                    }
                    web.drop(&list);
                    web.inherit(heirs);
                }
                Item::Edge(u, v, was) => {
                    if [u, v].map(|p| web.stamp[p as usize]) != was || web.around[u as usize].is_empty() {
                        continue;
                    }
                    let Some(plan) = web.plan(u, v) else { continue };
                    let sides = web.sides(plan.kept, plan.gone);
                    let extra = web.sound(&plan).and_then(|e| Some((e, web.unfolded(&plan, &web.pairs(plan.kept, plan.gone, &sides))?)));
                    let Some((extra, spots)) = extra else {
                        self.parked.push((u, v));
                        continue;
                    };
                    let (far, witnesses) = web.deviation(&plan);
                    let real = (plan.cost + far + spots) * extra;
                    // It costs more than it seemed, so others go first.
                    if real > f64::from_bits(key) * 1.0001 && self.open.peek().is_some_and(|n| f64::from_bits(n.0.0) < real) || real > error * error {
                        self.open.push(Reverse((real.to_bits(), item)));
                        continue;
                    }
                    if web.tangles(&plan, &sides) {
                        self.parked.push((u, v));
                        continue;
                    }
                    self.spent = self.spent.max(real);
                    if self.again.is_infinite() {
                        self.again = self.spent * AGAIN;
                    }
                    let changed = web.apply(&plan, witnesses);
                    for &p in &changed {
                        web.next(p).into_iter().for_each(|q| self.offer(web, p.min(q), p.max(q)));
                        if changed.len() > 1
                            && let Some(list) = web.crumb(p)
                        {
                            self.open.push(Reverse((web.extent(&list).powi(2).to_bits(), Item::Crumb(p))));
                        }
                    }
                }
            }
            self.spent = self.spent.max(f64::from_bits(key));
        }
        true
    }
}

#[test]
fn collapsing_an_edge_unlinks_the_opposite_tip() {
    // The first face is the only one touching 2. After collapsing 0--1
    // there is no surviving face at 0 from which to find that tip again.
    let mesh = Mesh {
        positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y, -Vec3::Y, -Vec3::X],
        normals: vec![Vec3::Z; 5],
        triangles: vec![[0, 1, 2], [1, 0, 3], [3, 0, 4]],
        ..Default::default()
    };
    let mut web = Web::new(&mesh, &[0; 3], &[0; 5], super::costs(1.));
    let plan = Plan { kept: 0, gone: 1, at: web.points[0], cost: 0. };
    web.apply(&plan, vec![]);
    assert!(web.next(2).is_empty());
    assert_eq!(web.next(3), vec![0, 4]);
    assert_eq!(web.shells(), vec![vec![2]]);
}
