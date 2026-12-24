//! Turn a finished plan into triangles.
use super::{
    carve::{Cut, carve},
    net::Net,
    plan::{Piece, Plan, Step, trouble},
    plane::{axes, flatten, triangulate},
    verify::{FOLDED, behind},
    walk::Place,
};
use crate::kernel::solid::{Bounds, Solid, Surface, SurfaceKind, WELD};
use glam::{DVec2, DVec3};
use std::collections::{BTreeMap, BTreeSet};

pub fn build(net: &Net, mut plan: Plan) -> Step<Solid> {
    let mut out = Solid { surfaces: net.solid.surfaces.clone(), ..Solid::default() };
    // One bevel surface for each material the bevel touches.
    let mut made: BTreeMap<Option<u32>, u32> = BTreeMap::new();
    let mut paint = |out: &mut Solid, run: usize| {
        let [a, b] = net.owners(run).map(|s| s.material);
        let material = a.or(b);
        *made.entry(material).or_insert_with(|| out.surface(Surface { material, ..Surface::new(super::NAME, SurfaceKind::Bevel) }))
    };
    for p in 0..net.patches.len() {
        let list = patch(net, &plan, p)?;
        for (t, owner) in list {
            out.triangle(t, owner);
        }
    }
    for run in 0..net.runs.len() {
        if plan.strips[run].is_some() {
            let surface = paint(&mut out, run);
            let count = plan.strips[run].as_ref().map_or(0, |s| s.rows.len()) - usize::from(!net.runs[run].closed);
            for i in 0..count {
                let ways = plan.outward(run, i);
                for t in step(&plan, run, i) {
                    face(&plan, t, &ways)?;
                    out.triangle(t, surface);
                }
            }
        }
    }
    for n in 0..net.nodes.len() {
        let list = plan.fill(n)?;
        let folded = plan.folded(n, &list) / plan.settings.width.powi(2);
        if folded > FOLDED {
            return trouble(net.at(net.nodes[n].vertex), "bevels cross at a corner");
        }
        if let Some(s) = net.nodes[n].spokes.iter().find(|s| plan.active(s)) {
            let surface = plan.cap_owner(n).unwrap_or_else(|| paint(&mut out, s.run));
            for t in list {
                out.triangle(t, surface);
            }
        }
    }
    out.points = plan.points;
    out.weld(WELD);
    pinch(&mut out);
    part(&mut out);
    straighten(&mut out);
    Ok(out)
}

/// A border point in the middle of a neighbour's long side leaves a triangle
/// without area between the two. Join it to the neighbour, which is then
/// divided at that point.
fn straighten(out: &mut Solid) {
    for _ in 0..8 {
        let thin: Vec<usize> = (0..out.triangles.len()).filter(|&t| out.cross(t).length_squared() < 1e-24).collect();
        if thin.is_empty() {
            return;
        }
        let sides = out.directed();
        let (mut moved, mut made) = (BTreeSet::new(), BTreeSet::new());
        for t in thin {
            let long = |k: usize| out.points[out.triangles[t][k] as usize].distance(out.points[out.triangles[t][(k + 1) % 3] as usize]);
            let k = (0..3).max_by(|&a, &b| long(a).total_cmp(&long(b))).unwrap_or(0);
            let [a, b, c] = [0, 1, 2].map(|i| out.triangles[t][(k + i) % 3]);
            let Some(&u) = sides.get(&(b, a)) else { continue };
            let u = u as usize;
            let Some(d) = out.triangles[u].into_iter().find(|&x| x != a && x != b) else { continue };
            let taken = sides.contains_key(&(c, d)) || sides.contains_key(&(d, c));
            if c == d || taken || made.contains(&(c.min(d), c.max(d))) || moved.contains(&t) || moved.contains(&u) || out.cross(t).length() > WELD * long(k) {
                continue;
            }
            (out.triangles[t], out.triangles[u]) = ([a, d, c], [d, b, c]);
            out.owner[t] = out.owner[u];
            made.insert((c.min(d), c.max(d)));
            moved.extend([t, u]);
        }
        if moved.is_empty() {
            return;
        }
    }
}

/// Drop triangles that lie back to back. A border that bends sharply where it
/// crosses a facet leaves such pairs on both of its sides.
fn pinch(out: &mut Solid) {
    let key = |t: [u32; 3]| {
        let k = (0..3).min_by_key(|&k| t[k]).unwrap_or(0);
        [t[k], t[(k + 1) % 3], t[(k + 2) % 3]]
    };
    let all: BTreeSet<[u32; 3]> = out.triangles.iter().map(|&t| key(t)).collect();
    let keep: Vec<bool> = out.triangles.iter().map(|&[a, b, c]| !all.contains(&key([a, c, b]))).collect();
    let mut k = keep.iter();
    out.triangles.retain(|_| *k.next().unwrap_or(&true));
    let mut k = keep.iter();
    out.owner.retain(|_| *k.next().unwrap_or(&true));
}

/// Two surfaces that meet along a bent line may both cut the bend short with
/// the same side. Turn that side in one of them, so that no side is used by
/// four triangles.
fn part(out: &mut Solid) {
    for _ in 0..8 {
        let mut sides: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (i, t) in out.triangles.iter().enumerate() {
            for k in 0..3 {
                sides.entry((t[k], t[(k + 1) % 3])).or_default().push(i);
            }
        }
        let shared: Vec<(u32, u32)> = sides.iter().filter(|(k, v)| k.0 < k.1 && v.len() > 1).map(|x| *x.0).collect();
        if shared.is_empty() {
            return;
        }
        let mut moved = BTreeSet::new();
        for (a, b) in shared {
            let far = |i: usize| out.triangles[i].iter().copied().find(|&x| x != a && x != b).unwrap_or(a);
            let area = |t: [u32; 3]| {
                let [p, q, r] = t.map(|i| out.points[i as usize]);
                (q - p).cross(r - p)
            };
            let none = vec![];
            let mut ways = vec![];
            for &i in &sides[&(a, b)] {
                for &j in sides.get(&(b, a)).unwrap_or(&none) {
                    let (c, d) = (far(i), far(j));
                    let new = [[a, d, c], [d, b, c]];
                    let free = c != d && !sides.contains_key(&(c, d)) && !sides.contains_key(&(d, c));
                    let up = area(out.triangles[i]) + area(out.triangles[j]);
                    let good = new.iter().map(|&t| area(t).normalize_or_zero().dot(up.normalize_or_zero())).fold(1., f64::min);
                    if out.owner[i] == out.owner[j] && free && good > 0.5 && !moved.contains(&i) && !moved.contains(&j) {
                        ways.push((good, i, j, new));
                    }
                }
            }
            if let Some(&(_, i, j, new)) = ways.iter().max_by(|x, y| x.0.total_cmp(&y.0)) {
                (out.triangles[i], out.triangles[j]) = (new[0], new[1]);
                moved.extend([i, j]);
            }
        }
        if moved.is_empty() {
            return;
        }
    }
}

/// Triangles of one patch inside its new borders.
fn patch(net: &Net, plan: &Plan, p: usize) -> Step<Vec<([u32; 3], u32)>> {
    let patch = &net.patches[p];
    let mut rings: Vec<Vec<u32>> = vec![];
    let mut changed = false;
    let mut split = vec![];
    for walk in &patch.loops {
        let mut ring: Vec<u32> = vec![];
        for (i, &v) in walk.iter().enumerate() {
            let piece_at = |v| net.sector_before(v).map(|(n, k)| (&plan.pieces[n][k], net.nodes[n].vertex));
            // The corner this run starts from, and whether the patch keeps it.
            let keeps = |v| matches!(piece_at(v), Some((Piece::Keep | Piece::Same, _)));
            match piece_at(v) {
                Some((Piece::Points(p), _)) => {
                    changed = true;
                    ring.extend(p);
                }
                Some((Piece::Keep, vertex)) => ring.push(vertex),
                _ => {}
            }
            if let Some(s) = &plan.strips[v.run] {
                changed = true;
                let side = &s.sides[usize::from(!v.forward)];
                let mut line = vec![];
                for (k, &id) in side.ids.iter().enumerate() {
                    line.push(id);
                    line.extend(side.full.get(k).into_iter().flatten());
                }
                if !v.forward {
                    line.reverse();
                }
                ring.extend(line);
                continue;
            }
            let (here, after) = (keeps(v), keeps(walk[(i + 1) % walk.len()]));
            let kept = if v.forward { [here, after] } else { [after, here] };
            let mut line = plan.rest(v.run, kept);
            if !v.forward {
                line.reverse();
            }
            for end in 0..2 {
                if let Some(&(s, id)) = plan.trims.get(&(v.run, end)) {
                    changed = true;
                    if s > 0. {
                        split.extend(plan.spot(id).map(|x| (id, x)));
                    }
                }
            }
            ring.extend(line);
        }
        ring.dedup();
        while ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        rings.push(ring);
    }
    let o = patch.triangles[0] as usize;
    if !changed {
        return Ok(patch.triangles.iter().map(|&t| (net.solid.triangles[t as usize], net.solid.owner[t as usize])).collect());
    }
    let centre = net.solid.corners(o)[0];
    if rings.iter().any(|r| r.len() < 3) {
        return trouble(centre, "a surface is narrower than the bevels around it");
    }
    if let (Some(n), false) = (patch.flat, patch.mixed) {
        let flat = axes(n);
        let rings: Vec<_> = rings.iter().map(|r| r.iter().filter(|i| !plan.spare.contains(i)).map(|&i| (i, flatten(plan.at(i), flat))).collect()).collect();
        let Some(list) = triangulate(&rings) else { return trouble(tightest(plan, &rings), "bevels on one surface run into each other") };
        return Ok(list.into_iter().map(|t| (t, net.solid.owner[o])).collect());
    }
    let cuts: Vec<Cut> = plan
        .cuts
        .get(&p)
        .into_iter()
        .flatten()
        .filter_map(|&[a, b]| Some(Cut { from: (a, plan.spot(a)?), to: (b, plan.spot(b)?) }))
        .collect();
    let Some(list) = carve(net, p, &plan.points, &cuts, &split, &rings, &plan.spare) else {
        return trouble(centre, "bevels on one surface run into each other");
    };
    match turned(net, plan, p, &list) {
        Some(at) => trouble(at, "bevels on one surface run into each other"),
        None => Ok(list),
    }
}

/// Where what is left of a curved patch faces away from how it was, unless
/// that is no more than a dimple.
fn turned(net: &Net, plan: &Plan, p: usize, list: &[([u32; 3], u32)]) -> Option<DVec3> {
    let width = plan.settings.width;
    let was: Vec<(Bounds, DVec3)> = net.patches[p]
        .triangles
        .iter()
        .filter_map(|&t| Some((Bounds::of(net.solid.corners(t as usize))?, net.solid.normal(t as usize))))
        .collect();
    let (mut area, mut worst) = (0., (0., None));
    for (t, _) in list {
        let c = t.map(|i| plan.at(i));
        let size = (c[1] - c[0]).cross(c[2] - c[0]).length() / 2.;
        let Some(b) = Bounds::of(c) else { continue };
        let near = |o: &Bounds| (o.min - width).cmple(b.max).all() && (o.max + width).cmpge(b.min).all();
        let ways: Vec<DVec3> = was.iter().filter(|(o, _)| near(o)).map(|x| x.1).collect();
        if let Some(at) = behind(c, &ways, width) {
            area += size;
            if size > worst.0 {
                worst = (size, Some(at));
            }
        }
    }
    worst.1.filter(|_| area > FOLDED * width * width)
}

/// The new border point with the least room to the rest of the outline, for a
/// message that says where a bevel does not fit.
fn tightest(plan: &Plan, rings: &[Vec<(u32, DVec2)>]) -> DVec3 {
    let sides: Vec<[(u32, DVec2); 2]> = rings.iter().flat_map(|r| (0..r.len()).map(|i| [r[i], r[(i + 1) % r.len()]])).collect();
    let mut best = (f64::MAX, rings[0][0].0);
    for &[(id, p), (_, after)] in sides.iter().filter(|s| s[0].0 as usize >= plan.net.solid.points.len()) {
        // Sides nearby on a fine curve are always close, so only sides that
        // run the other way count.
        for [a, b] in sides.iter().filter(|s| s[0].0 != id && s[1].0 != id && (s[1].1 - s[0].1).dot(after - p) < 0.) {
            let (d, off) = (b.1 - a.1, p - a.1);
            let gap = off.distance(d * (off.dot(d) / d.length_squared().max(1e-30)).clamp(0., 1.));
            if gap < best.0 {
                best = (gap, id);
            }
        }
    }
    plan.at(best.1)
}

/// Refuse a triangle of the bevel that faces into the solid.
fn face(plan: &Plan, t: [u32; 3], ways: &[DVec3]) -> Step<()> {
    behind(t.map(|i| plan.at(i)), ways, plan.settings.width).map_or(Ok(()), |at| trouble(at, "a surface is narrower than the bevels around it"))
}
impl Plan<'_> {
    /// Where the edge faces between a station and the next: halfway between
    /// the two faces beside it.
    pub fn outward(&self, run: usize, i: usize) -> Vec<DVec3> {
        let Some(s) = &self.strips[run] else { return vec![] };
        let edges = &self.net.runs[run].edges;
        let n = edges.len();
        let place = |i: usize| match s.stations[i % s.stations.len()].spot.place {
            Place::Vertex(v) => edges.iter().position(|&e| self.net.from(e) == v).unwrap_or(n),
            Place::Edge(h) => edges.iter().position(|&e| e == h).unwrap_or(0),
            Place::Face(_) => 0,
        };
        let from = place(i).min(n - 1);
        let ends_at_vertex = matches!(s.stations[(i + 1) % s.stations.len()].spot.place, Place::Vertex(_));
        let mut to = place(i + 1) + usize::from(!ends_at_vertex);
        if to <= from {
            to += n;
        }
        (from..to).map(|k| self.net.outward(edges[k % n])).collect()
    }
    /// Where the surface may face around a node: each edge that ends there, as
    /// a line, with the way it faces.
    pub fn around(&self, n: usize) -> Vec<([DVec3; 2], DVec3)> {
        let spokes = self.net.nodes[n].spokes.iter();
        spokes.map(|s| ([self.net.at(self.net.from(s.edge)), self.net.at(self.net.to(s.edge))], self.net.outward(s.edge))).collect()
    }
}

/// The part of a strip from one section to the next.
pub fn step(plan: &Plan, run: usize, i: usize) -> Vec<[u32; 3]> {
    let Some(s) = &plan.strips[run] else { return vec![] };
    let m = plan.settings.segments as usize;
    let (near, far) = (cells(&s.rows[i], m, plan), cells(&s.rows[(i + 1) % s.rows.len()], m, plan));
    let mut out = vec![];
    for j in 0..m {
        let mut ring = near[j].clone();
        if j + 1 == m {
            ring.extend(&s.sides[1].between[i]);
        }
        ring.extend(far[j].iter().rev());
        if j == 0 {
            ring.extend(s.sides[0].between[i].iter().rev());
        }
        ring.dedup();
        while ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        match ring[..] {
            [a, b, c] => out.push([a, b, c]),
            [a, b, c, d] => out.extend(plan.quad([a, b, c, d])),
            [_, _, _, ..] => out.extend(zip(plan, &ring)),
            _ => {}
        }
    }
    out
}
/// The points of each step of a section. A section that lies on a curved
/// surface has extra points where that surface bends.
fn cells(row: &[u32], m: usize, plan: &Plan) -> Vec<Vec<u32>> {
    if row.len() == m + 1 {
        return row.windows(2).map(<[u32]>::to_vec).collect();
    }
    // Extra points belong to the step they fall in, by share of the length.
    let mut length = vec![0.];
    for w in row.windows(2) {
        length.push(length[length.len() - 1] + plan.at(w[0]).distance(plan.at(w[1])));
    }
    let total = length[length.len() - 1];
    let mut out: Vec<Vec<u32>> = vec![];
    let mut at = 0;
    for j in 0..m {
        let mut cell = vec![row[at]];
        let goal = total * (j + 1) as f64 / m as f64;
        while at + 1 < row.len() && (j + 1 == m || length[at + 1] <= goal + 1e-9 || cell.len() < 2) && row.len() - 1 - at > m - 1 - j {
            at += 1;
            cell.push(row[at]);
        }
        out.push(cell);
    }
    out
}
/// Triangulate a step with extra border points.
fn zip(plan: &Plan, ring: &[u32]) -> Vec<[u32; 3]> {
    let normal = plan.newell(ring);
    if let Some(list) = plan.level(ring, Some(normal)) {
        return list;
    }
    let middle: DVec3 = ring.iter().map(|&i| plan.at(i)).sum::<DVec3>() / ring.len() as f64;
    // A folded step still closes as a fan from its most central point.
    let k = (0..ring.len()).min_by(|&a, &b| plan.at(ring[a]).distance(middle).total_cmp(&plan.at(ring[b]).distance(middle))).unwrap_or(0);
    (1..ring.len() - 1).map(|i| [ring[k], ring[(k + i) % ring.len()], ring[(k + i + 1) % ring.len()]]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{bevel::Settings, edges::chains, preview::sample::cylinder};

    #[test]
    fn a_curved_surface_may_not_be_turned_over() {
        let solid = cylinder(0.2, 0.5, 24);
        let net = Net::new(&solid, &chains(&solid)).unwrap();
        let plan = Plan::new(&net, Settings { width: 0.01, segments: 3, shape: 1. }, 0.7).unwrap();
        let side = net.patches.iter().position(|p| p.flat.is_none()).unwrap();
        let mut list: Vec<([u32; 3], u32)> = net.patches[side].triangles.iter().map(|&t| (net.solid.triangles[t as usize], 0)).collect();
        assert_eq!(turned(&net, &plan, side, &list), None);
        list[5].0.swap(0, 1);
        assert!(turned(&net, &plan, side, &list).is_some());
    }
}
