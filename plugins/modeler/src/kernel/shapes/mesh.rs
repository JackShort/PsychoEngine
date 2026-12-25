//! Solids written out face by face.
use super::skin::{flatten, quad};
use crate::kernel::{
    doc::Point3,
    fault::{Fault, Result},
    profile::{finite, flat_polygon, show},
    solid::{Solid, Surface, SurfaceKind, WELD},
};
use glam::{DVec2, DVec3};
use std::collections::{BTreeMap, VecDeque};

pub fn mesh(points: &[Point3], faces: &[Vec<u32>], names: &[String], crease: Option<f64>) -> Result<Solid> {
    for (i, p) in points.iter().enumerate() {
        finite(&format!("points[{i}]"), p)?;
    }
    if faces.len() < 4 {
        return Err(Fault::new("mesh_too_small", format!("The mesh has {} faces. A closed solid needs at least 4.", faces.len()))
            .fix("list every face, including the bottom"));
    }
    if names.len() > 1 && names.len() != faces.len() {
        return Err(Fault::new(
            "mesh_names",
            format!("There are {} names for {} faces. Give one name for all, or one for each face.", names.len(), faces.len()),
        )
        .fix("repeat a name to put several faces on one surface"));
    }
    if let Some(c) = crease.filter(|c| !(0. ..=180.).contains(c)) {
        return Err(Fault::new("out_of_range", format!("mesh() crease is {c}. It is the angle in degrees above which an edge is hard, from 0 to 180.")).fix("crease: 40"));
    }
    let points: Vec<DVec3> = points.iter().map(|&p| DVec3::from_array(p)).collect();
    let mut faces = joined(&points, faces)?;
    orient(&points, &mut faces)?;

    let mut s = Solid { points, ..Solid::default() };
    let mut known: BTreeMap<&str, u32> = BTreeMap::new();
    for (i, f) in faces.iter().enumerate() {
        let name = names.get(if names.len() == 1 { 0 } else { i }).map_or("body", String::as_str);
        let o = *known.entry(name).or_insert_with(|| s.surface(Surface::new(name, SurfaceKind::Curved)));
        fill(&mut s, f, o).map_err(|e| {
            Fault::new(&e.code, format!("`faces[{i}]`: {}", e.message)).fix(e.fix)
        })?;
    }
    if s.volume() < 0. {
        s.turn();
    }
    // Sharp edges inside one name come from the angle between faces. Whoever
    // gives that angle means every edge.
    if crease.is_none() {
        flatten(&mut s);
    }
    for x in s.surfaces.iter_mut().filter(|x| x.kind == SurfaceKind::Curved) {
        (x.kind, x.crease) = (SurfaceKind::Free, crease);
    }
    Ok(s)
}

/// Point every face at the first of equal points, and drop repeats.
fn joined(points: &[DVec3], faces: &[Vec<u32>]) -> Result<Vec<Vec<u32>>> {
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|&a, &b| points[a].x.total_cmp(&points[b].x).then(a.cmp(&b)));
    let mut same: Vec<u32> = (0..points.len() as u32).collect();
    for (k, &i) in order.iter().enumerate() {
        for &j in &order[k + 1..] {
            if points[j].x - points[i].x > WELD {
                break;
            }
            if points[i].distance(points[j]) <= WELD {
                let least = same[i].min(same[j]);
                (same[i], same[j]) = (least, least);
            }
        }
    }
    faces
        .iter()
        .enumerate()
        .map(|(i, f)| {
            if let Some(bad) = f.iter().find(|&&v| v as usize >= points.len()) {
                return Err(Fault::new(
                    "mesh_index",
                    format!("`faces[{i}]` uses point {bad}, but there are {} points, numbered from 0 to {}.", points.len(), points.len().saturating_sub(1)),
                )
                .fix("count points from 0"));
            }
            let mut out: Vec<u32> = f.iter().map(|&v| same[v as usize]).collect();
            out.dedup();
            if out.len() > 1 && out.first() == out.last() {
                out.pop();
            }
            if out.len() < 3 {
                return Err(Fault::new("mesh_face_small", format!("`faces[{i}]` has {} different points. It needs at least 3.", out.len()))
                    .fix("remove the face, or list its corners in order around it"));
            }
            Ok(out)
        })
        .collect()
}

/// Make neighbouring faces wind the same way. Each separate shell keeps the
/// direction that most of its faces already have.
fn orient(points: &[DVec3], faces: &mut [Vec<u32>]) -> Result<()> {
    let mut edges: BTreeMap<(u32, u32), Vec<(usize, bool)>> = BTreeMap::new();
    for (i, f) in faces.iter().enumerate() {
        for k in 0..f.len() {
            let (a, b) = (f[k], f[(k + 1) % f.len()]);
            edges.entry((a.min(b), a.max(b))).or_default().push((i, a < b));
        }
    }
    let at = |i: u32| {
        let p = points[i as usize];
        format!("[{}, {}, {}]", show(p.x), show(p.y), show(p.z))
    };
    let open: Vec<_> = edges.iter().filter(|(_, f)| f.len() == 1).collect();
    if let Some(((a, b), f)) = open.first() {
        return Err(Fault::new(
            "mesh_open",
            format!(
                "The mesh has {} open edges, so it does not enclose a volume. The first runs from point {a} {} to point {b} {} on `faces[{}]`.",
                open.len(),
                at(*a),
                at(*b),
                f[0].0
            ),
        )
        .fix("add the missing faces. Neighbouring faces must share both end points of an edge"));
    }
    if let Some(((a, b), f)) = edges.iter().find(|(_, f)| f.len() > 2) {
        return Err(Fault::new(
            "mesh_branches",
            format!("{} faces share the edge from point {a} {} to point {b} {}. Exactly two may.", f.len(), at(*a), at(*b)),
        )
        .fix("remove faces inside the solid, or build the pieces separately and join them with a union"));
    }
    let mut turned: Vec<Option<bool>> = vec![None; faces.len()];
    for start in 0..faces.len() {
        if turned[start].is_some() {
            continue;
        }
        turned[start] = Some(false);
        let mut shell = vec![start];
        let mut queue = VecDeque::from([start]);
        while let Some(i) = queue.pop_front() {
            let f = &faces[i];
            for k in 0..f.len() {
                let (a, b) = (f[k], f[(k + 1) % f.len()]);
                let pair = &edges[&(a.min(b), a.max(b))];
                let (mine, other) = if pair[0].0 == i { (pair[0], pair[1]) } else { (pair[1], pair[0]) };
                // Agreeing neighbours cross the edge in opposite directions.
                let want = turned[i].unwrap_or(false) ^ (mine.1 == other.1);
                match turned[other.0] {
                    None => {
                        turned[other.0] = Some(want);
                        shell.push(other.0);
                        queue.push_back(other.0);
                    }
                    Some(x) if x != want => {
                        return Err(Fault::new("mesh_one_sided", format!("The faces around `faces[{i}]` form a surface with one side, like a Möbius strip."))
                            .fix("check the point order of the faces that meet there"));
                    }
                    Some(_) => {}
                }
            }
        }
        let flips = shell.iter().filter(|&&i| turned[i] == Some(true)).count();
        if flips * 2 > shell.len() {
            for i in shell {
                turned[i] = turned[i].map(|x| !x);
            }
        }
    }
    for (f, t) in faces.iter_mut().zip(turned) {
        if t == Some(true) {
            f.reverse();
        }
    }
    Ok(())
}

fn fill(s: &mut Solid, f: &[u32], owner: u32) -> Result<()> {
    let p: Vec<DVec3> = f.iter().map(|&i| s.points[i as usize]).collect();
    if let [a, b, c] = *f {
        s.triangle([a, b, c], owner);
        return Ok(());
    }
    // Newell's normal, which also works for a face that is not quite flat.
    let normal = (0..p.len()).map(|i| (p[i] - p[0]).cross(p[(i + 1) % p.len()] - p[0])).sum::<DVec3>();
    let Some(normal) = normal.try_normalize() else {
        return Err(Fault::new("mesh_face_flat", "It encloses no area. Its points lie on one line, or its edges cross and cancel out.").fix("remove it, or list its corners in order around it"));
    };
    let x = (p[1] - p[0]).reject_from(normal).normalize_or(normal.any_orthonormal_vector());
    let y = normal.cross(x);
    let flat: Vec<DVec2> = p.iter().map(|q| DVec2::new((*q - p[0]).dot(x), (*q - p[0]).dot(y))).collect();
    let n = f.len();
    let convex = (0..n).all(|i| (flat[(i + 1) % n] - flat[i]).perp_dot(flat[(i + 2) % n] - flat[(i + 1) % n]) > 0.);
    if let ([a, b, c, d], true) = (f, convex) {
        quad(s, [*a, *b, *c, *d], owner);
        return Ok(());
    }
    for t in flat_polygon(flat)? {
        s.triangle(t.map(|i| f[i as usize]), owner);
    }
    Ok(())
}
