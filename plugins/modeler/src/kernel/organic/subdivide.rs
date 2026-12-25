//! Smooth subdivision after Catmull and Clark, "Recursively Generated
//! B-Spline Surfaces on Arbitrary Topological Meshes" (1978), with the
//! semi-sharp edges of DeRose, Kass and Truong, "Subdivision Surfaces in
//! Character Animation" (1998).
//!
//! A solid is triangles, but most of them stand for quads and larger flat
//! polygons. Those are put back together first. Subdividing the triangles
//! themselves, as Loop's scheme does, turns the diagonal of every flat quad
//! into a ridge: a box comes out lopsided, and its corners differ by how many
//! diagonals happen to meet there.
use crate::kernel::{
    doc::EdgeQuery,
    edges,
    fault::{Fault, Result},
    solid::{Solid, SurfaceKind},
};
use glam::DVec3;
use std::collections::{HashMap, HashSet};

/// Largest result. More detail than this is not a cage any more.
const MOST: usize = 500_000;
/// Triangles closer to parallel than this are one flat polygon. Cosine.
const FLAT: f64 = 0.999_998;

pub(super) struct Cage {
    pub points: Vec<DVec3>,
    pub faces: Vec<Vec<u32>>,
    pub owner: Vec<u32>,
    /// Edges that hold their shape for this many levels.
    pub sharp: HashMap<(u32, u32), f64>,
}

/// Round a solid by splitting every face `levels` times. `keep` names edges
/// that stay sharp, for `hold` levels or for good.
pub fn subdivide(solid: &Solid, levels: u32, keep: Option<&EdgeQuery>, hold: Option<f64>) -> Result<Solid> {
    if !(1..=5).contains(&levels) {
        return Err(Fault::new("subdivide_levels", format!("Subdivide 1 to 5 times, not {levels}.")).fix("subdivide(2)"));
    }
    if let Some(h) = hold.filter(|h| !(*h > 0. && h.is_finite())) {
        return Err(Fault::new("subdivide_hold", format!("`hold` counts levels and must be more than 0, not {h}."))
            .fix("Use 1 for a tight round edge, 2 for a tighter one, or leave it out to keep the edge sharp."));
    }
    let mut sharp = HashMap::new();
    if let Some(q) = keep {
        for e in edges::select(solid, q)?.iter().flat_map(|c| &c.edges) {
            sharp.insert(key(e.ends[0], e.ends[1]), hold.unwrap_or(f64::INFINITY));
        }
    }
    let mut cage = cage(solid, sharp);
    let corners: usize = cage.faces.iter().map(Vec::len).sum();
    let count = corners * 2 * 4usize.pow(levels - 1);
    if count > MOST {
        let fits = (1..levels).rev().find(|l| corners * 2 * 4usize.pow(l - 1) <= MOST);
        let fault = Fault::new(
            "too_many_triangles",
            format!("Subdividing {} faces {levels} times gives {count} triangles. The limit is {MOST}.", cage.faces.len()),
        );
        return Err(fault.fix(fits.map_or("Subdivide a simpler shape, or lower its `segments`.".into(), |l| format!("subdivide({l})"))));
    }
    for _ in 0..levels {
        cage = smooth(&cage);
    }
    Ok(solidify(cage, solid))
}

fn solidify(cage: Cage, from: &Solid) -> Solid {
    let mut out = Solid { surfaces: from.surfaces.clone(), points: cage.points, ..Solid::default() };
    for s in &mut out.surfaces {
        s.kind = SurfaceKind::Free;
    }
    for (f, &o) in cage.faces.iter().zip(&cage.owner) {
        let p = |i: usize| out.points[f[i] as usize];
        let turn = f.len() == 4 && {
            let across = |a: usize, b: usize, c: usize, d: usize| {
                let n = |x: usize, y: usize, z: usize| (p(y) - p(x)).cross(p(z) - p(x)).normalize_or_zero();
                n(a, b, c).dot(n(a, c, d))
            };
            across(1, 2, 3, 0) > across(0, 1, 2, 3) + 1e-9
        };
        let f: Vec<u32> = if turn { [&f[1..], &f[..1]].concat() } else { f.clone() };
        out.fan(&f, o);
    }
    out
}

pub(super) fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// Put flat polygons and quads back together.
fn cage(solid: &Solid, sharp: HashMap<(u32, u32), f64>) -> Cage {
    let n = solid.triangles.len();
    let directed = solid.directed();
    let normals: Vec<DVec3> = (0..n).map(|t| solid.normal(t)).collect();
    let mut used = vec![false; n];
    let (mut faces, mut owner) = (vec![], vec![]);
    let mate = |t: usize, k: usize| {
        let (a, b) = (solid.triangles[t][k], solid.triangles[t][(k + 1) % 3]);
        let u = *directed.get(&(b, a))? as usize;
        (solid.owner[u] == solid.owner[t] && !sharp.contains_key(&key(a, b))).then_some(u)
    };
    // Whole flat faces with one convex outline.
    let mut seen = vec![false; n];
    for seed in 0..n {
        if seen[seed] {
            continue;
        }
        seen[seed] = true;
        let (mut group, mut i) = (vec![seed], 0);
        while i < group.len() {
            for k in 0..3 {
                if let Some(u) = mate(group[i], k).filter(|&u| !seen[u] && normals[u].dot(normals[seed]) > FLAT) {
                    seen[u] = true;
                    group.push(u);
                }
            }
            i += 1;
        }
        if group.len() >= 2 && let Some(outline) = outline(solid, &group, normals[seed]) {
            group.iter().for_each(|&t| used[t] = true);
            faces.push(outline);
            owner.push(solid.owner[seed]);
        }
    }
    // Pairs, best quads first.
    let mut pairs: Vec<(f64, usize, usize, [u32; 4])> = vec![];
    for t in (0..n).filter(|&t| !used[t]) {
        for k in 0..3 {
            let Some(u) = mate(t, k).filter(|&u| u > t && !used[u]) else { continue };
            let c = solid.triangles[t];
            let far = solid.triangles[u].into_iter().find(|v| !c.contains(v)).unwrap_or(c[k]);
            let quad = [c[k], far, c[(k + 1) % 3], c[(k + 2) % 3]];
            if let Some(cost) = cost(quad.map(|v| solid.points[v as usize]), normals[t].dot(normals[u])) {
                pairs.push((cost, t, u, quad));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (_, t, u, quad) in pairs {
        if !used[t] && !used[u] {
            (used[t], used[u]) = (true, true);
            faces.push(quad.to_vec());
            owner.push(solid.owner[t]);
        }
    }
    for t in (0..n).filter(|&t| !used[t]) {
        faces.push(solid.triangles[t].to_vec());
        owner.push(solid.owner[t]);
    }
    Cage { points: solid.points.clone(), faces, owner, sharp }
}

/// The boundary of a flat group, if it is one convex loop through all points.
fn outline(solid: &Solid, group: &[usize], up: DVec3) -> Option<Vec<u32>> {
    let edges: HashSet<(u32, u32)> =
        group.iter().flat_map(|&t| { let [a, b, c] = solid.triangles[t]; [(a, b), (b, c), (c, a)] }).collect();
    let mut next: HashMap<u32, u32> = HashMap::new();
    for &t in group {
        let c = solid.triangles[t];
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            if !edges.contains(&(b, a)) && next.insert(a, b).is_some() {
                return None;
            }
        }
    }
    let points: HashSet<u32> = group.iter().flat_map(|&t| solid.triangles[t]).collect();
    // Start at the lowest corner number, so the result has one form only.
    let start = *next.keys().min()?;
    let (mut out, mut at) = (vec![start], next[&start]);
    while at != start {
        out.push(at);
        at = *next.get(&at)?;
        if out.len() > next.len() {
            return None;
        }
    }
    if out.len() != points.len() || out.len() < 4 {
        return None;
    }
    let p = |i: usize| solid.points[out[i % out.len()] as usize];
    let convex = (0..out.len()).all(|i| {
        let (a, b) = (p(i + 1) - p(i), p(i + 2) - p(i + 1));
        a.cross(b).dot(up) >= -1e-9 * a.length() * b.length()
    });
    convex.then_some(out)
}

/// How far a quad is from a rectangle. None when it is not worth making.
fn cost(p: [DVec3; 4], bend: f64) -> Option<f64> {
    if bend < 0.9 {
        return None;
    }
    let up = (p[1] - p[0]).cross(p[2] - p[0]) + (p[2] - p[0]).cross(p[3] - p[0]);
    let mut worst = 0f64;
    for i in 0..4 {
        let (a, b) = (p[(i + 1) % 4] - p[i], p[(i + 3) % 4] - p[i]);
        let c = a.normalize_or_zero().dot(b.normalize_or_zero()).abs();
        if a.cross(b).dot(up) <= 0. {
            return None;
        }
        worst = worst.max(c);
    }
    (worst < 0.9).then_some(worst + (1. - bend) * 10.)
}

/// One round. Every face becomes one quad for each of its corners.
pub(super) fn smooth(cage: &Cage) -> Cage {
    struct Edge {
        number: u32,
        ends: (u32, u32),
        faces: DVec3,
        sharp: f64,
    }
    let mut edges: Vec<Edge> = vec![];
    let mut find: HashMap<(u32, u32), usize> = HashMap::new();
    let centers: Vec<DVec3> = cage
        .faces
        .iter()
        .map(|f| f.iter().map(|&i| cage.points[i as usize]).sum::<DVec3>() / f.len() as f64)
        .collect();
    let n = cage.points.len();
    let (mut around, mut valence) = (vec![DVec3::ZERO; n], vec![0f64; n]);
    for (f, &c) in cage.faces.iter().zip(&centers) {
        for i in 0..f.len() {
            let ends = key(f[i], f[(i + 1) % f.len()]);
            let e = *find.entry(ends).or_insert_with(|| {
                let sharp = cage.sharp.get(&ends).copied().unwrap_or(0.);
                edges.push(Edge { number: (n + edges.len()) as u32, ends, faces: DVec3::ZERO, sharp });
                edges.len() - 1
            });
            edges[e].faces += c;
            around[f[i] as usize] += c;
            valence[f[i] as usize] += 1.;
        }
    }
    // Sharp edges at each point: how many, their sharpness and far ends.
    let mut creases: Vec<(u32, f64, DVec3)> = vec![(0, 0., DVec3::ZERO); n];
    let mut middles = vec![DVec3::ZERO; n];
    for e in &edges {
        let (a, b) = (cage.points[e.ends.0 as usize], cage.points[e.ends.1 as usize]);
        for (v, far) in [(e.ends.0, b), (e.ends.1, a)] {
            middles[v as usize] += (a + b) * 0.5;
            if e.sharp > 0. {
                let c = &mut creases[v as usize];
                *c = (c.0 + 1, c.1 + e.sharp, c.2 + far);
            }
        }
    }
    let mut points = Vec::with_capacity(n + edges.len() + cage.faces.len());
    for v in 0..n {
        let (p, k) = (cage.points[v], valence[v]);
        if k == 0. {
            points.push(p);
            continue;
        }
        let soft = (around[v] / k + 2. * middles[v] / k + (k - 3.) * p) / k;
        let (count, sharp, far) = creases[v];
        // One sharp edge that just ends does not hold its end.
        let firm = match count {
            0 | 1 => soft,
            2 => (far + 6. * p) / 8.,
            _ => p,
        };
        let sharp = sharp / f64::from(count.max(1));
        points.push(if sharp >= 1. { firm } else { soft.lerp(firm, sharp) });
    }
    let mut sharp = HashMap::new();
    for e in &edges {
        let middle = (cage.points[e.ends.0 as usize] + cage.points[e.ends.1 as usize]) * 0.5;
        let soft = (middle * 2. + e.faces) / 4.;
        points.push(if e.sharp >= 1. { middle } else { soft.lerp(middle, e.sharp) });
        if e.sharp > 1. {
            sharp.insert(key(e.ends.0, e.number), e.sharp - 1.);
            sharp.insert(key(e.ends.1, e.number), e.sharp - 1.);
        }
    }
    let (mut faces, mut owner) = (vec![], vec![]);
    for (i, f) in cage.faces.iter().enumerate() {
        let center = points.len() as u32;
        points.push(centers[i]);
        let number = |k: usize| edges[find[&key(f[k % f.len()], f[(k + 1) % f.len()])]].number;
        for k in 0..f.len() {
            faces.push(vec![f[k], number(k), center, number(k + f.len() - 1)]);
            owner.push(cage.owner[i]);
        }
    }
    Cage { points, faces, owner, sharp }
}
