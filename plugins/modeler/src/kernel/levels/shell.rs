//! A far level that keeps none of the parts of the model: one closed surface
//! around all that moves together, brought to a number of triangles. Its look
//! is baked, so it needs no border where a material ends, and a roof of single
//! tiles costs no more than a flat one. The order of the steps is that of
//! Chen et al., "Robust Low-Poly Meshing for General 3D Models" (2023): wrap,
//! then reduce, then unwrap and bake.
use super::{Level, cut, costs};
use super::collapse::{Queue, Web};
use crate::kernel::{
    compare::{Ask, High},
    fault::Result,
    finish::ray::Scene,
    glb,
    mesh::{Edges, INFLUENCES, Mesh, Piece, Set},
    organic::wrap::{self, wrap},
    solid::Bounds,
};
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use std::{collections::{BTreeMap, BTreeSet}, f64::consts::PI};

/// What a shell may stand for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cover {
    /// For each material of the set the body that it moves with. None keeps
    /// its own small mesh, as glass does.
    pub body: Vec<Option<u32>>,
    /// The material that the shell of each body wears.
    pub wears: Vec<u32>,
    /// Materials that only fill, and that nobody misses where they are thin.
    pub fill: Vec<bool>,
    /// Glass with something behind it, which the maps show through it.
    pub glass: Vec<bool>,
    /// The joint that a material without weights hangs on, where its body has
    /// weights.
    pub hangs: Vec<Option<u16>>,
}

/// Triangles of the wrapped surface for each one that is wanted.
const DENSE: f64 = 24.;
/// Of those, how many are left to the careful way of taking edges out, which
/// remembers how far each step went.
const EASE: f64 = 4.;
/// The least and the most of them.
const RANGE: [f64; 2] = [120_000., 240_000.];
/// No body is made simpler than this before that.
const LITTLE: usize = 500;
/// A first look at how large the surface is, by the size of the model.
const LOOK: f64 = 90.;
/// Openings that close, against the side of a cell.
const GAP: f64 = 1.;
/// Triangles that two small round things need to look round, at most an eighth
/// of all.
const ROUND: usize = 60;
/// Edges of the shell that turn by more are hard.
const HARD: f64 = 0.35 * PI;

/// A triangle of the set in model space, and where it is from.
struct Heap {
    corners: Vec<[DVec3; 3]>,
    /// Piece and triangle.
    from: Vec<[u32; 2]>,
}

/// A set with one closed surface around each of its bodies, from which levels
/// are made, from fine to coarse.
pub struct Wrapped<'a> {
    set: &'a Set,
    cover: &'a Cover,
    whole: Vec<Mesh>,
    heaps: Vec<Heap>,
    /// Gets coarser with each level.
    skins: Vec<Option<wrap::Skin>>,
    /// What keeps a mesh of its own, and the vertices that it had.
    stays: Set,
    olds: Vec<Vec<u32>>,
}
impl<'a> Wrapped<'a> {
    /// `most` is what the finest level may have. None if no material may be
    /// covered, or nothing would be left.
    pub fn new(set: &'a Set, cover: &'a Cover, most: usize) -> Option<Self> {
        let mut heaps: Vec<Heap> = cover.wears.iter().map(|_| Heap { corners: vec![], from: vec![] }).collect();
        let whole: Vec<Mesh> = set.pieces.iter().map(|p| p.mesh.moved(&p.place)).collect();
        for (i, mesh) in whole.iter().enumerate() {
            for t in 0..mesh.triangles.len() {
                if let Some(b) = cover.body.get(mesh.material(t) as usize).copied().flatten() {
                    heaps[b as usize].corners.push(mesh.corners(t));
                    heaps[b as usize].from.push([i as u32, t as u32]);
                }
            }
        }
        let size = Bounds::of(heaps.iter().flat_map(|h| h.corners.iter().flatten().copied()))?.size().length();
        // The largest body is what the others close.
        let long = |h: &Heap| Bounds::of(h.corners.iter().flatten().copied()).map_or(0., |b| b.size().length());
        let main = (0..heaps.len()).max_by(|&a, &b| long(&heaps[a]).total_cmp(&long(&heaps[b])).then(b.cmp(&a)));
        let skins = |cell: f64| -> Vec<Option<wrap::Skin>> {
            let one = |(k, h): (usize, &Heap)| {
                let beside: Vec<[DVec3; 3]> = heaps.iter().enumerate().filter(|(o, _)| Some(k) == main && *o != k).flat_map(|(_, h)| h.corners.iter().copied()).collect();
                let sheet = |t: usize| { let [i, k] = h.from[t]; !cover.fill[whole[i as usize].material(k as usize) as usize] };
                wrap(&h.corners, sheet, &beside, &wrap::Ask { cell, gap: GAP * cell })
            };
            heaps.iter().enumerate().map(one).collect()
        };
        let mut cell = size / LOOK;
        let first = count(&skins(cell));
        if first == 0. {
            return None;
        }
        // Four times as many with half the side.
        cell *= (first / (most as f64 * DENSE).clamp(RANGE[0], RANGE[1])).sqrt();
        let skins = skins(cell);
        let mut stays = Set { pieces: vec![], materials: set.materials.clone(), joints: set.joints.clone() };
        let mut olds = vec![];
        for p in &set.pieces {
            let taken = |m: u32| cover.body.get(m as usize).copied().flatten().is_some() || glb::is_coat(&set.materials[m as usize]);
            let mut mesh = part(&p.mesh, |m| !taken(m));
            olds.push(mesh.compact());
            if mesh.is_empty() {
                mesh = Mesh::default();
            }
            stays.pieces.push(Piece { mesh, ..p.clone() });
        }
        Some(Self { set, cover, whole, heaps, skins, stays, olds })
    }

    pub fn level(&mut self, high: &High, triangles: usize) -> Result<Level> {
        // What stays is thinned out by itself, and may have as much of the
        // triangles as it has of the surface. An eye needs more than that.
        let (mut made, mut from, mut least) = (self.stays.clone(), self.olds.iter().map(|o| (0..o.len() as u32).collect()).collect::<Vec<Vec<u32>>>(), false);
        let area = self.stays.whole().area();
        let share = (triangles as f64 * area / (area + self.skins.iter().flatten().map(spread).sum::<f64>())) as usize;
        let kinds = self.stays.pieces.iter().enumerate().flat_map(|(k, p)| (0..p.mesh.triangles.len()).map(move |t| (k, p.mesh.material(t)))).collect::<BTreeSet<_>>().len();
        let share = share.max((ROUND * kinds).min(triangles / 8));
        if self.stays.triangles() > share {
            (made, from, least) = thinned(&self.stays, share.max(4))?;
        }
        for (from, old) in from.iter_mut().zip(&self.olds) {
            from.iter_mut().for_each(|v| *v = old[*v as usize]);
        }
        let rest = triangles.saturating_sub(made.triangles()).max(triangles / 4);
        let ease = rest as f64 * EASE / count(&self.skins);
        let sparse = |s: wrap::Skin| { let most = (s.1.len() as f64 * ease) as usize; wrap::sparse(s, most.max(LITTLE)) };
        self.skins = std::mem::take(&mut self.skins).into_par_iter().map(|s| s.map(sparse)).collect();

        // One piece for each body, in model space.
        let mut dense = Set { materials: self.set.materials.clone(), ..Set::default() };
        let mut bodies = vec![];
        for ((heap, skin), &wears) in self.heaps.iter().zip(&self.skins).zip(&self.cover.wears) {
            let (Some((points, triangles)), Some(home)) = (skin, home(self.set, wears)) else { continue };
            let mut mesh = Mesh { positions: points.iter().map(|q| q.as_vec3()).collect(), triangles: triangles.clone(), materials: vec![wears; triangles.len()], ..Mesh::default() };
            mesh.make_normals(&Edges::Turn(PI));
            hang(&mut mesh, heap, &self.whole, self.cover);
            dense.pieces.push(Piece { mesh, ..Piece::default() });
            bodies.push((home, heap, wears));
        }
        let (low, _, more) = thinned(&dense, rest)?;
        least |= more;
        for (p, (home, heap, wears)) in low.pieces.into_iter().zip(bodies) {
            if p.mesh.is_empty() {
                continue;
            }
            // What the wrapped surface had for them is not worth keeping.
            let mut own = Mesh { positions: p.mesh.positions, triangles: p.mesh.triangles, materials: p.mesh.materials, ..Mesh::default() };
            own.make_normals(&Edges::Turn(HARD));
            hang(&mut own, heap, &self.whole, self.cover);
            let old = &self.set.pieces[home];
            let own = own.moved(&old.place.inverse());
            from[home].extend(nearest(&own.positions, &old.mesh, wears));
            made.pieces[home].mesh.append(&own);
        }
        // The names would only say that the shell shows none of the parts.
        let mut bare = made.clone();
        bare.materials.iter_mut().for_each(String::clear);
        let mut report = high.compare(&bare, &Ask { samples: super::SAMPLES, baked: true, ..Ask::default() })?;
        // What nobody can see is gone on purpose.
        report.surface.hausdorff = report.surface.visible.max;
        Ok(Level { set: made, from, report, least, shell: true, other: None })
    }
}
fn count(skins: &[Option<wrap::Skin>]) -> f64 {
    skins.iter().flatten().map(|s| s.1.len()).sum::<usize>() as f64
}
fn spread((points, triangles): &wrap::Skin) -> f64 {
    let one = |t: &[u32; 3]| { let [a, b, c] = t.map(|i| points[i as usize]); (b - a).cross(c - a).length() / 2. };
    triangles.iter().map(one).sum()
}
/// Down to a number of triangles, the vertices that they come from, and
/// whether there was no way to so few.
fn thinned(set: &Set, most: usize) -> Result<(Set, Vec<Vec<u32>>, bool)> {
    let all = set.whole();
    let mut piece = Vec::with_capacity(all.positions.len());
    set.pieces.iter().zip(0..).for_each(|(p, k)| piece.resize(piece.len() + p.mesh.positions.len(), k));
    let kinds: Vec<u32> = (0..set.materials.len() as u32).collect();
    let mut web = Web::new(&all, &kinds, &piece, costs(all.bounds().map_or(1., |b| b.size().length())));
    web.keep_apart();
    let more = Queue::new(&web).run(&mut web, most, f64::INFINITY);
    let (made, from) = cut(set, &all, &piece, &web)?;
    Ok((made, from, !more))
}
/// The piece that has a material.
fn home(set: &Set, material: u32) -> Option<usize> {
    set.pieces.iter().position(|p| (0..p.mesh.triangles.len()).any(|t| p.mesh.material(t) == material))
}
fn part(mesh: &Mesh, take: impl Fn(u32) -> bool) -> Mesh {
    let mut out = mesh.clone();
    let keep: Vec<usize> = (0..mesh.triangles.len()).filter(|&t| take(mesh.material(t))).collect();
    out.materials = keep.iter().map(|&t| mesh.material(t)).collect();
    out.triangles = keep.iter().map(|&t| mesh.triangles[t]).collect();
    out
}
/// Weights from the nearest place of what the shell stands for.
fn hang(own: &mut Mesh, heap: &Heap, whole: &[Mesh], cover: &Cover) {
    let hung = |[i, t]: [u32; 2]| cover.hangs[whole[i as usize].material(t as usize) as usize];
    if !heap.from.iter().any(|&[i, t]| !whole[i as usize].weights.is_empty() || hung([i, t]).is_some()) {
        return;
    }
    let scene = Scene::new(&heap.corners.iter().map(|t| t.map(|p| p.as_vec3())).collect::<Vec<_>>());
    let one = |p: &Vec3| {
        let mut sum: BTreeMap<u16, f32> = BTreeMap::new();
        if let Some((_, k, q)) = scene.closest(*p, f32::INFINITY, |_| true) {
            let [i, t] = heap.from[k as usize];
            let mesh = &whole[i as usize];
            match hung([i, t]) {
                Some(j) => _ = sum.insert(j, 1.),
                None if !mesh.weights.is_empty() => {
                    let tri = mesh.triangles[t as usize];
                    let w = shares(q.as_dvec3(), heap.corners[k as usize]);
                    for (v, w) in tri.into_iter().zip(w) {
                        for (j, x) in mesh.joints[v as usize].into_iter().zip(mesh.weights[v as usize]) {
                            *sum.entry(j).or_default() += x * w as f32;
                        }
                    }
                }
                None => {}
            }
        }
        let mut list: Vec<(u16, f32)> = sum.into_iter().filter(|x| x.1 > 1e-3).collect();
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        list.resize(INFLUENCES, (0, 0.));
        let all: f32 = list.iter().map(|x| x.1).sum();
        if all <= 0. {
            list[0].1 = 1.;
        }
        ([0, 1, 2, 3].map(|k| list[k].0), [0, 1, 2, 3].map(|k| list[k].1 / if all > 0. { all } else { 1. }))
    };
    (own.joints, own.weights) = own.positions.par_iter().map(one).unzip();
}
fn shares(p: DVec3, [a, b, c]: [DVec3; 3]) -> [f64; 3] {
    let n = (b - a).cross(c - a);
    let all = n.length_squared();
    if all < 1e-300 {
        return [1., 0., 0.];
    }
    let v = (p - a).cross(c - a).dot(n) / all;
    let w = (b - a).cross(p - a).dot(n) / all;
    let own = [1. - v - w, v, w].map(|x| x.clamp(0., 1.));
    own.map(|x| x / own.iter().sum::<f64>())
}
/// For each point the vertex of a material that it is nearest to.
fn nearest(points: &[Vec3], mesh: &Mesh, material: u32) -> Vec<u32> {
    let own: Vec<usize> = (0..mesh.triangles.len()).filter(|&t| mesh.material(t) == material).collect();
    let scene = Scene::new(&own.iter().map(|&t| mesh.triangles[t].map(|i| mesh.positions[i as usize])).collect::<Vec<_>>());
    let one = |p: &Vec3| {
        let tri = scene.closest(*p, f32::INFINITY, |_| true).map_or([0; 3], |(_, k, _)| mesh.triangles[own[k as usize]]);
        tri.into_iter().min_by(|a, b| mesh.positions[*a as usize].distance_squared(*p).total_cmp(&mesh.positions[*b as usize].distance_squared(*p))).unwrap_or(0)
    };
    points.par_iter().map(one).collect()
}
