//! Checks on hand-written outlines. Crossings are found on an integer grid, so
//! the answer never depends on rounding.
use super::{Area, Region, Ring, finite, show};
use crate::kernel::{
    fault::{Fault, Result},
    solid::MAX_COORDINATE,
};
use glam::DVec2;

/// Finer than a nanometre, and 10 km still fits an exact product in an i128.
const GRID: f64 = (1u64 << 30) as f64;
pub type Cell = [i64; 2];
pub fn cell(p: DVec2) -> Cell {
    (p * GRID).round().to_array().map(|x| x as i64)
}
/// Positive when c lies left of the line from a to b.
pub fn side(a: Cell, b: Cell, c: Cell) -> i128 {
    let d = |p: Cell, q: Cell, k: usize| i128::from(q[k]) - i128::from(p[k]);
    d(a, b, 0) * d(a, c, 1) - d(a, b, 1) * d(a, c, 0)
}
/// p, already known to be on the line through a and b, lies between them.
fn between(a: Cell, b: Cell, p: Cell) -> bool {
    (0..2).all(|k| (a[k].min(b[k])..=a[k].max(b[k])).contains(&p[k]))
}
/// Two closed segments share a point.
pub fn touch(a: Cell, b: Cell, c: Cell, d: Cell) -> bool {
    let (c1, d1, a1, b1) = (side(a, b, c).signum(), side(a, b, d).signum(), side(c, d, a).signum(), side(c, d, b).signum());
    (c1 * d1 < 0 && a1 * b1 < 0)
        || (c1 == 0 && between(a, b, c))
        || (d1 == 0 && between(a, b, d))
        || (a1 == 0 && between(c, d, a))
        || (b1 == 0 && between(c, d, b))
}

struct Edge {
    ring: usize,
    index: usize,
    count: usize,
    ends: [Cell; 2],
}
/// The first two edges that meet anywhere but at a shared corner.
pub fn crossing(rings: &[&Ring]) -> Option<[(usize, usize); 2]> {
    let mut edges: Vec<Edge> = vec![];
    for (ring, r) in rings.iter().enumerate() {
        let cells: Vec<Cell> = r.points.iter().map(|&p| cell(p)).collect();
        let count = cells.len();
        edges.extend((0..count).map(|index| Edge { ring, index, count, ends: [cells[index], cells[(index + 1) % count]] }));
    }
    let low = |e: &Edge| e.ends[0][0].min(e.ends[1][0]);
    edges.sort_by_key(|e| (low(e), e.ring, e.index));
    let mut active: Vec<usize> = vec![];
    for i in 0..edges.len() {
        let e = &edges[i];
        active.retain(|&j| edges[j].ends[0][0].max(edges[j].ends[1][0]) >= low(e));
        for &j in &active {
            let f = &edges[j];
            let next = |a: &Edge, b: &Edge| a.ring == b.ring && (a.index + 1) % a.count == b.index;
            let hit = if next(e, f) || next(f, e) {
                // Neighbours share a corner. They cross only by folding back.
                let (a, b) = if next(e, f) { (e, f) } else { (f, e) };
                let ([p, q], r) = (a.ends, b.ends[1]);
                side(p, q, r) == 0 && (between(p, q, r) || between(q, r, p))
            } else {
                touch(e.ends[0], e.ends[1], f.ends[0], f.ends[1])
            };
            if hit {
                let mut pair = [(e.ring, e.index), (f.ring, f.index)];
                pair.sort_unstable();
                return Some(pair);
            }
        }
        active.push(i);
    }
    None
}

fn edge(r: &Ring, i: usize) -> String {
    let at = |p: DVec2| format!("[{}, {}]", show(p.x), show(p.y));
    format!("{} to {}", at(r.at(i)), at(r.at(i + 1)))
}

/// Clean one outer ring, turn it counter-clockwise and reject what has no
/// clear inside.
pub fn ring(r: &mut Ring, name: &str) -> Result<()> {
    if r.points.iter().any(|p| p.abs().max_element() > MAX_COORDINATE) {
        return Err(Fault::new("coordinate_range", format!("`{name}` has a point more than {MAX_COORDINATE} m from the origin."))
            .fix("Recipes use metres. For millimetres use `mm(12)`."));
    }
    let given = r.len();
    r.simplify(1e-9);
    if r.len() < 3 {
        return Err(Fault::new(
            "outline_too_few_points",
            format!("`{name}` has {given} points, and {} once repeats and points along straight edges are dropped. It needs at least 3 corners.", r.len()),
        )
        .fix("list the corners in order around the shape, without repeating the first"));
    }
    if let Some([a, b]) = crossing(&[r]) {
        return Err(Fault::new(
            "outline_crosses",
            format!("`{name}` crosses or touches itself where the edge {} meets the edge {}.", edge(r, a.1), edge(r, b.1)),
        )
        .fix("list the corners in order around the shape. For overlapping pieces use a union of outlines"));
    }
    let area = r.area();
    if area.abs() < 1e-12 {
        return Err(Fault::new("outline_empty", format!("`{name}` encloses no area."))
            .fix("Recipes use metres. For millimetres use `mm(12)`."));
    }
    if area < 0. {
        r.reverse();
    }
    Ok(())
}

pub fn polygon(points: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> Result<Region> {
    let read = |name: &str, list: &[[f64; 2]]| -> Result<Ring> {
        for p in list {
            finite(name, p)?;
        }
        let mut r = Ring::new(list.iter().map(|&p| DVec2::from_array(p)).collect());
        ring(&mut r, name)?;
        Ok(r)
    };
    let outer = read("points", points)?;
    let mut inner = vec![];
    for (i, h) in holes.iter().enumerate() {
        let mut r = read(&format!("holes[{i}]"), h)?;
        r.reverse();
        inner.push(r);
    }
    let rings: Vec<&Ring> = std::iter::once(&outer).chain(&inner).collect();
    let name = |r: usize| if r == 0 { "points".into() } else { format!("holes[{}]", r - 1) };
    if let Some([a, b]) = crossing(&rings) {
        return Err(Fault::new(
            "holes_cross",
            format!(
                "`{}` and `{}` meet where the edge {} touches the edge {}.",
                name(a.0),
                name(b.0),
                edge(rings[a.0], a.1),
                edge(rings[b.0], b.1)
            ),
        )
        .fix("keep holes inside the outline and apart from each other, or cut one outline from another"));
    }
    for (i, h) in inner.iter().enumerate() {
        if !contains(&outer, h.points[0]) {
            return Err(Fault::new("hole_outside", format!("`holes[{i}]` lies outside `points`."))
                .fix("hole corners use the same coordinates as the outline, so move them inside it"));
        }
        if let Some(j) = (0..inner.len()).find(|&j| j != i && contains(&inner[j], h.points[0])) {
            return Err(Fault::new("holes_cross", format!("`holes[{i}]` lies inside `holes[{j}]`."))
                .fix("remove the inner hole, or make it a separate outline to keep an island"));
        }
    }
    Ok(Region { areas: vec![Area { outer, holes: inner }] })
}

/// Even-odd test. The point must not lie on the ring.
pub fn contains(r: &Ring, p: DVec2) -> bool {
    (0..r.len()).fold(false, |inside, i| {
        let (a, b) = (r.at(i), r.at(i + 1));
        inside ^ ((a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x)
    })
}

/// Triangles of one polygon that keep all of its points.
pub fn flat_polygon(points: Vec<DVec2>) -> Result<Vec<[u32; 3]>> {
    let r = Ring::new(points);
    if let Some([a, b]) = crossing(&[&r]) {
        return Err(Fault::new(
            "outline_crosses",
            format!("It crosses or touches itself where the edge after its corner {} meets the edge after its corner {}.", a.1, b.1),
        )
        .fix("list its corners in order around it"));
    }
    super::triangulate(&Area { outer: r, holes: vec![] })
}
