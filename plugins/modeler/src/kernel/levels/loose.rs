//! Levels of a coat. Taking edges out of a small card leaves a ruin of it, so a
//! coat loses whole pieces, and those that stay grow until they hide as much as
//! before: Cook, Halstead, Planck and Ryu, "Stochastic Simplification of
//! Aggregate Detail" (2007). Each level keeps some of the pieces of the one
//! before, so nothing jumps when they change. In the end the coat goes, and the
//! paint below has the same colour on average.
use crate::kernel::{
    coat,
    glb,
    mesh::{Mesh, Set},
};
use glam::{DVec3, Vec3};

/// With fewer pieces than one in so many, the coat goes. By then each would be
/// more than twice as wide, which is further off than the bare body.
const LAST: f64 = 5.;
/// How much of the area that goes is made up for. Pieces lie several deep, and
/// from afar fewer layers hide the body as well.
const FILL: f64 = 0.72;

/// The pieces of one coat on one piece of a set.
struct Coat {
    of: usize,
    /// The vertices and triangles of each, by their numbers in the original.
    pieces: Vec<Card>,
    /// Those that the last level kept.
    kept: Vec<u32>,
    triangles: usize,
}
struct Card {
    vertices: Vec<u32>,
    triangles: Vec<u32>,
    root: DVec3,
    out: DVec3,
    /// Across and along.
    side: DVec3,
    way: DVec3,
}

pub struct Loose {
    coats: Vec<Coat>,
    whole: usize,
}
/// The set without its coats, and the coats. None if it has none. Every number
/// in the first list is a vertex of the original.
pub fn split(set: &Set) -> Option<(Set, Vec<Vec<u32>>, Loose)> {
    let worn: Vec<bool> = set.materials.iter().map(|m| glb::is_coat(m)).collect();
    let is = |m: u32| worn.get(m as usize) == Some(&true);
    let mut out = set.clone();
    let mut olds = vec![];
    let mut loose = Loose { coats: vec![], whole: set.triangles() };
    for (k, p) in out.pieces.iter_mut().enumerate() {
        let m = &mut p.mesh;
        let mut kinds: Vec<u32> = m.materials.iter().copied().filter(|&m| is(m)).collect();
        kinds.sort_unstable();
        kinds.dedup();
        loose.coats.extend(kinds.into_iter().map(|kind| cards(&set.pieces[k].mesh, kind, k)));
        let keep: Vec<usize> = (0..m.triangles.len()).filter(|&t| !is(m.material(t))).collect();
        if keep.len() == m.triangles.len() {
            olds.push((0..m.positions.len() as u32).collect());
            continue;
        }
        m.materials = keep.iter().map(|&t| m.material(t)).collect();
        m.triangles = keep.iter().map(|&t| m.triangles[t]).collect();
        olds.push(m.compact());
    }
    (!loose.coats.is_empty() && out.triangles() > 0).then_some((out, olds, loose))
}

fn cards(mesh: &Mesh, kind: u32, of: usize) -> Coat {
    // Pieces do not share vertices, but the sides of a thick one may only meet
    // in place.
    let mut top: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    fn find(top: &mut [u32], mut v: u32) -> u32 {
        while top[v as usize] != v {
            top[v as usize] = top[top[v as usize] as usize];
            v = top[v as usize];
        }
        v
    }
    let mine: Vec<u32> = (0..mesh.triangles.len() as u32).filter(|&t| mesh.material(t as usize) == kind).collect();
    let mut place = std::collections::HashMap::new();
    for &t in &mine {
        let tri = mesh.triangles[t as usize];
        for v in tri {
            let same = *place.entry(mesh.positions[v as usize].to_array().map(f32::to_bits)).or_insert(v);
            for (a, b) in [(v, tri[0]), (v, same)] {
                let (a, b) = (find(&mut top, a), find(&mut top, b));
                top[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut lists: std::collections::BTreeMap<u32, (Vec<u32>, Vec<u32>)> = Default::default();
    for &t in &mine {
        let list = lists.entry(find(&mut top, mesh.triangles[t as usize][0])).or_default();
        list.0.extend(mesh.triangles[t as usize]);
        list.1.push(t);
    }
    let pieces: Vec<Card> = lists.into_values().map(|(mut vertices, triangles)| {
        vertices.sort_unstable();
        vertices.dedup();
        card(mesh, vertices, triangles)
    }).collect();
    Coat { of, kept: (0..pieces.len() as u32).collect(), triangles: mine.len(), pieces }
}
fn card(mesh: &Mesh, vertices: Vec<u32>, triangles: Vec<u32>) -> Card {
    let at = |v: u32| mesh.positions[v as usize].as_dvec3();
    let mean = |list: &mut dyn Iterator<Item = DVec3>| {
        let (sum, n) = list.fold((DVec3::ZERO, 0.), |(s, n), p| (s + p, n + 1.));
        sum / f64::max(n, 1.)
    };
    let out = mean(&mut vertices.iter().map(|&v| mesh.normals.get(v as usize).map_or(Vec3::Y, |n| *n).as_dvec3())).normalize_or(DVec3::Y);
    let center = mean(&mut vertices.iter().map(|&v| at(v)));
    // The picture runs from the root to the tip, so it says which end is which.
    let v_of = |v: u32| mesh.uvs.first().map_or(0., |u| u.at[v as usize].y);
    let (low, high) = vertices.iter().map(|&v| v_of(v)).fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
    if high - low < 1e-6 {
        return Card { vertices, triangles, root: center, out, side: DVec3::ZERO, way: DVec3::ZERO };
    }
    let row = |end: f32| mean(&mut vertices.iter().filter(|&&v| (v_of(v) - end).abs() < 1e-3).map(|&v| at(v)));
    let (root, tip) = (row(low), row(high));
    let way = (tip - root).normalize_or_zero();
    Card { root, out, side: way.cross(out).normalize_or_zero(), way, vertices, triangles }
}

impl Loose {
    /// Every coat keeps its share of the triangles. What is left for the body?
    pub fn body(&self, most: usize) -> usize {
        let coats: usize = self.coats.iter().map(|c| c.triangles).sum();
        let share = coats as f64 / self.whole.max(1) as f64;
        most - ((most as f64 * share) as usize).min(self.triangles(most, share))
    }
    fn triangles(&self, most: usize, share: f64) -> usize {
        let scale = most as f64 * share / self.coats.iter().map(|c| c.triangles).sum::<usize>().max(1) as f64;
        self.coats.iter().map(|c| kept(c, scale) * c.triangles / c.pieces.len().max(1)).sum()
    }
    /// Thin the coats out until they fit, and lay them on a level of the body.
    /// `most` counts body and coats, `error` is how far a piece may grow.
    pub fn lay(&mut self, set: &Set, low: &mut Set, from: &mut [Vec<u32>], most: Option<usize>, error: Option<f64>) {
        let by_count = most.map_or(1., |m| m as f64 / self.whole.max(1) as f64);
        for c in &mut self.coats {
            let mesh = &set.pieces[c.of].mesh;
            let long = c.pieces.iter().map(|p| reach(mesh, p)).sum::<f64>() / c.pieces.len().max(1) as f64;
            // A piece that is `error` wider hides this many of its neighbours.
            let by_error = error.map_or(1., |e| 1. / (1. + e / long.max(1e-9)).powi(2));
            let scale = if most.is_some() && error.is_some() { by_count.max(by_error) } else { by_count.min(by_error) };
            let keep = kept(c, scale.min(1.)).min(c.kept.len());
            let area = mesh_area(set, c.of);
            let points: Vec<DVec3> = c.kept.iter().map(|&k| c.pieces[k as usize].root).collect();
            let normals: Vec<DVec3> = c.kept.iter().map(|&k| c.pieces[k as usize].out).collect();
            c.kept = coat::thin(&points, &normals, area, keep).into_iter().map(|i| c.kept[i as usize]).collect();
            let grown = (c.pieces.len() as f64 / c.kept.len().max(1) as f64).powf(FILL);
            // Longer pieces change the outline, wider ones hardly do.
            let along = grown.powf(0.25).min(1.35);
            let across = grown / along;
            let (own, old) = build(mesh, c, across, along);
            if !own.triangles.is_empty() {
                low.pieces[c.of].mesh.append(&own);
                from[c.of].extend(old);
            }
        }
    }
}
fn kept(c: &Coat, scale: f64) -> usize {
    let keep = (c.pieces.len() as f64 * scale) as usize;
    if (keep as f64) < c.pieces.len() as f64 / LAST { 0 } else { keep }
}
fn reach(mesh: &Mesh, c: &Card) -> f64 {
    c.vertices.iter().map(|&v| mesh.positions[v as usize].as_dvec3().distance(c.root)).fold(0., f64::max)
}
/// Of what is no coat.
fn mesh_area(set: &Set, piece: usize) -> f64 {
    let m = &set.pieces[piece].mesh;
    let firm = |t: &usize| !set.materials.get(m.material(*t) as usize).is_some_and(|n| glb::is_coat(n));
    (0..m.triangles.len()).filter(firm).map(|t| { let [a, b, c] = m.corners(t); (b - a).cross(c - a).length() / 2. }).sum()
}

/// The kept pieces as a mesh of their own, and the vertices they came from.
fn build(mesh: &Mesh, c: &Coat, across: f64, along: f64) -> (Mesh, Vec<u32>) {
    let mut own = mesh.clone();
    own.triangles.clear();
    own.materials.clear();
    for &k in &c.kept {
        let card = &c.pieces[k as usize];
        for &t in &card.triangles {
            own.triangles.push(mesh.triangles[t as usize]);
            own.materials.push(mesh.material(t as usize));
        }
        for &v in &card.vertices {
            let p = &mut own.positions[v as usize];
            let d = p.as_dvec3() - card.root;
            let (s, w) = (d.dot(card.side), d.dot(card.way));
            let new = if card.way == DVec3::ZERO { d * (across * along).sqrt() } else { d + card.side * s * (across - 1.) + card.way * w * (along - 1.) };
            *p = (card.root + new).as_vec3();
        }
    }
    let old = own.compact();
    (own, old)
}
