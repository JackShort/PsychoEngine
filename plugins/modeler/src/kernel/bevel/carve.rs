//! Cut a curved patch along new borders and drop what lies outside them.
use super::{
    net::{Net, next},
    plane::{axes, flatten, triangulate},
    walk::{Place, Spot},
};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A step of a new border: two spots that share a facet.
pub struct Cut {
    pub from: (u32, Spot),
    pub to: (u32, Spot),
}
type Side = (u32, u32);
fn side(a: u32, b: u32) -> Side {
    (a.min(b), a.max(b))
}

/// Triangles of the patch, with their surfaces, inside `borders`, which are closed rings with the
/// patch on the left. `split` lists points on patch borders that the cuts do
/// not mention. `spare` points sit on the seam between two facets of one
/// plane, and are dropped from the result. None when the cuts cross.
pub fn carve(
    net: &Net,
    patch: usize,
    points: &[DVec3],
    cuts: &[Cut],
    split: &[(u32, Spot)],
    borders: &[Vec<u32>],
    spare: &HashSet<u32>,
) -> Option<Vec<([u32; 3], u32)>> {
    let all = &net.patches[patch].triangles;
    let inside = |t: u32| net.patch[t as usize] as usize == patch;
    // Points on each side, and chords across each facet.
    let mut on_side: HashMap<Side, Vec<(f64, u32)>> = HashMap::new();
    let mut chords: BTreeMap<u32, BTreeSet<Side>> = BTreeMap::new();
    let mut touched: BTreeSet<u32> = BTreeSet::new();
    let ends = cuts.iter().flat_map(|c| [c.from, c.to]).chain(split.iter().copied());
    for (id, spot) in ends {
        if let Place::Edge(h) = spot.place {
            let (a, b) = (net.from(h), net.to(h));
            let key = side(a, b);
            let t = net.at(key.0).distance(spot.at);
            let list = on_side.entry(key).or_default();
            if !list.iter().any(|x| x.1 == id) {
                list.push((t, id));
            }
            touched.extend([h / 3, net.twin[h as usize] / 3].into_iter().filter(|&t| inside(t)));
        }
    }
    for list in on_side.values_mut() {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let facets_of = |s: &Spot| -> Vec<u32> {
        match s.place {
            Place::Face(t) => vec![t],
            Place::Edge(h) => vec![h / 3, net.twin[h as usize] / 3],
            Place::Vertex(v) => {
                let start = net.leaving[v as usize];
                let (mut at, mut out) = (start, vec![]);
                loop {
                    out.push(at / 3);
                    at = next(net.twin[at as usize]);
                    if at == start {
                        return out;
                    }
                }
            }
        }
    };
    let mut wall: HashSet<Side> = HashSet::new();
    for c in cuts {
        if c.from.0 == c.to.0 {
            continue;
        }
        let there = facets_of(&c.to.1);
        let shared: Vec<u32> = facets_of(&c.from.1).into_iter().filter(|t| inside(*t) && there.contains(t)).collect();
        // Two shared facets mean the cut runs along the side between them.
        let &t = shared.first()?;
        if shared.len() == 1 {
            chords.entry(t).or_default().insert(side(c.from.0, c.to.0));
        }
        touched.extend(shared);
    }
    for ring in borders {
        for i in 0..ring.len() {
            wall.insert(side(ring[i], ring[(i + 1) % ring.len()]));
        }
    }
    // Split every touched facet along its chords.
    let mut pieces: Vec<([u32; 3], u32)> = vec![];
    for &t in all {
        if !touched.contains(&t) {
            pieces.push((net.solid.triangles[t as usize], t));
            continue;
        }
        let mut ring = vec![];
        for h in t * 3..t * 3 + 3 {
            let (a, b) = (net.from(h), net.to(h));
            ring.push(a);
            if let Some(list) = on_side.get(&side(a, b)) {
                let ids = list.iter().map(|x| x.1);
                if a < b { ring.extend(ids) } else { ring.extend(ids.rev()) }
            }
        }
        let flat = axes(net.solid.normal(t as usize));
        let none = BTreeSet::new();
        for piece in faces(&ring, chords.get(&t).unwrap_or(&none), &|i| flatten(points[i as usize], flat))? {
            let ring = piece.iter().map(|&i| (i, flatten(points[i as usize], flat))).collect();
            pieces.extend(triangulate(&[ring])?.into_iter().map(|x| (x, t)));
        }
    }
    // Everything reached from an old border without crossing a new one goes.
    let mut at: HashMap<Side, usize> = HashMap::new();
    for (i, (p, _)) in pieces.iter().enumerate() {
        for k in 0..3 {
            at.insert((p[k], p[(k + 1) % 3]), i);
        }
    }
    let mut gone = vec![false; pieces.len()];
    let mut stack: Vec<usize> = (0..pieces.len())
        .filter(|&i| {
            let p = pieces[i].0;
            (0..3).any(|k| !at.contains_key(&(p[(k + 1) % 3], p[k])) && !wall.contains(&side(p[k], p[(k + 1) % 3])))
        })
        .collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut gone[i], true) {
            continue;
        }
        let p = pieces[i].0;
        for k in 0..3 {
            if !wall.contains(&side(p[k], p[(k + 1) % 3])) {
                stack.extend(at.get(&(p[(k + 1) % 3], p[k])).filter(|&&j| !gone[j]));
            }
        }
    }
    let kept: Vec<([u32; 3], u32)> = pieces.iter().zip(&gone).filter(|(_, g)| !**g).map(|(p, _)| *p).collect();
    // What is left must be bounded by exactly the new borders.
    let mut open: HashSet<Side> = HashSet::new();
    for (p, _) in &kept {
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            if !open.remove(&(b, a)) {
                open.insert((a, b));
            }
        }
    }
    let mut wanted = 0;
    for ring in borders {
        for i in 0..ring.len() {
            wanted += 1;
            if !open.contains(&(ring[i], ring[(i + 1) % ring.len()])) {
                return None;
            }
        }
    }
    if wanted != open.len() {
        return None;
    }
    tidy(net, points, kept, &touched, spare)
}

/// Merge touched facets that share a plane, then triangulate each afresh.
fn tidy(net: &Net, points: &[DVec3], kept: Vec<([u32; 3], u32)>, touched: &BTreeSet<u32>, spare: &HashSet<u32>) -> Option<Vec<([u32; 3], u32)>> {
    let owner = |t: u32| net.solid.owner[t as usize];
    let mut facet: BTreeMap<u32, u32> = BTreeMap::new();
    for &seed in touched {
        if facet.contains_key(&seed) {
            continue;
        }
        let (n, o) = (net.solid.normal(seed as usize), net.solid.corners(seed as usize)[0]);
        facet.insert(seed, seed);
        let mut stack = vec![seed];
        while let Some(t) = stack.pop() {
            for h in t * 3..t * 3 + 3 {
                let other = net.twin[h as usize] / 3;
                if net.border[h as usize] || owner(other) != owner(seed) || facet.contains_key(&other) {
                    continue;
                }
                let level = net.solid.corners(other as usize).iter().all(|p| (*p - o).dot(n).abs() < 1e-8);
                if level && net.solid.normal(other as usize).dot(n) > 0.9 {
                    facet.insert(other, seed);
                    stack.push(other);
                }
            }
        }
    }
    let mut out = vec![];
    let mut groups: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
    for (p, t) in kept {
        match facet.get(&t) {
            Some(&f) => groups.entry(f).or_default().push(p),
            None => out.push((p, owner(t))),
        }
    }
    for (f, list) in groups {
        let flat = axes(net.solid.normal(f as usize));
        let rings: Vec<Vec<(u32, glam::DVec2)>> = rings(&list)?
            .into_iter()
            .map(|r| r.into_iter().filter(|i| !spare.contains(i)).map(|i| (i, flatten(points[i as usize], flat))).collect())
            .collect();
        out.extend(triangulate(&rings)?.into_iter().map(|t| (t, owner(f))));
    }
    Some(out)
}

/// Closed walks around a set of triangles, which stay on the left.
pub fn rings(list: &[[u32; 3]]) -> Option<Vec<Vec<u32>>> {
    let mut open: BTreeSet<Side> = BTreeSet::new();
    for p in list {
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            if !open.remove(&(b, a)) {
                open.insert((a, b));
            }
        }
    }
    let mut out = vec![];
    while let Some(&(first, mut at)) = open.first() {
        open.remove(&(first, at));
        let mut ring = vec![first];
        while at != first {
            ring.push(at);
            let &(a, b) = open.range((at, 0)..=(at, u32::MAX)).next()?;
            open.remove(&(a, b));
            at = b;
        }
        out.push(ring);
    }
    Some(out)
}

/// Pieces of a convex facet between chords that reach its outline.
fn faces(ring: &[u32], chords: &BTreeSet<Side>, p: &impl Fn(u32) -> glam::DVec2) -> Option<Vec<Vec<u32>>> {
    let mut links: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut sides: BTreeSet<Side> = BTreeSet::new();
    for i in 0..ring.len() {
        sides.insert(side(ring[i], ring[(i + 1) % ring.len()]));
    }
    sides.extend(chords.iter().copied());
    if sides.len() == ring.len() {
        return Some(vec![ring.to_vec()]);
    }
    let lines: Vec<Side> = chords.iter().copied().collect();
    for (i, &(a, b)) in lines.iter().enumerate() {
        for &(c, d) in &lines[i + 1..] {
            if [c, d].contains(&a) || [c, d].contains(&b) {
                continue;
            }
            let turn = |a, b, c| (p(b) - p(a)).perp_dot(p(c) - p(a));
            if turn(a, b, c) * turn(a, b, d) < 0. && turn(c, d, a) * turn(c, d, b) < 0. {
                return None;
            }
        }
    }
    for &(a, b) in &sides {
        links.entry(a).or_default().push(b);
        links.entry(b).or_default().push(a);
    }
    for (&a, list) in &mut links {
        list.sort_by(|&x, &y| {
            let angle = |i: u32| (p(i) - p(a)).to_angle();
            angle(x).total_cmp(&angle(y))
        });
    }
    let mut used: BTreeSet<Side> = BTreeSet::new();
    // The outline seen from outside is not a piece.
    for i in 0..ring.len() {
        used.insert((ring[(i + 1) % ring.len()], ring[i]));
    }
    let mut out = vec![];
    for &(a, b) in sides.iter().chain(&sides.iter().map(|&(a, b)| (b, a)).collect::<Vec<_>>()) {
        if used.contains(&(a, b)) {
            continue;
        }
        let (mut from, mut to, mut piece) = (a, b, vec![]);
        while used.insert((from, to)) {
            piece.push(from);
            // The next side clockwise from the way back keeps the piece left.
            let list = &links[&to];
            let k = list.iter().position(|&x| x == from)?;
            let step = list[(k + list.len() - 1) % list.len()];
            (from, to) = (to, step);
        }
        if (from, to) != (a, b) {
            return None;
        }
        out.push(piece);
    }
    Some(out)
}
