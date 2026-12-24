//! Quads between rings of points. A ring runs counter-clockwise around its
//! outline and rows follow one another along the path.
use super::budget;
use crate::kernel::{
    fault::Result,
    profile::{Name, Region, Ring, triangulate},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::{DVec2, DVec3};
use std::collections::BTreeMap;

/// An outline's place in space: origin and the directions of its coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Station {
    pub origin: DVec3,
    pub u: DVec3,
    pub v: DVec3,
}
impl Station {
    pub fn place(&self, p: DVec2) -> DVec3 {
        self.origin + self.u * p.x + self.v * p.y
    }
    fn is_point(&self) -> bool {
        self.u == DVec3::ZERO && self.v == DVec3::ZERO
    }
}

/// The wall each outline edge belongs to, counted through every ring.
pub struct Walls {
    pub names: Vec<String>,
    /// For each ring of the region, for each edge.
    pub of: Vec<Vec<usize>>,
}

/// Number the smooth runs of a ring. Edge i goes from point i to the next.
pub fn runs(corners: &[bool]) -> (Vec<usize>, usize) {
    let mut run = 0;
    let mut out: Vec<usize> = corners
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            run += usize::from(c && i > 0);
            run
        })
        .collect();
    // The run before the first corner continues the last one.
    if run > 0 && !corners[0] {
        for r in out.iter_mut().filter(|r| **r == run) {
            *r = 0;
        }
        return (out, run);
    }
    (out, run + 1)
}

pub fn sharp(r: &Ring) -> Vec<bool> {
    (0..r.len()).map(|i| r.ends_surface(i)).collect()
}

/// The runs of a ring, which also end where the recipe names an edge, and the
/// name each one was given.
pub fn named_runs(r: &Ring, mut corners: Vec<bool>) -> (Vec<usize>, usize, Vec<Name>) {
    for (i, c) in corners.iter_mut().enumerate() {
        *c |= r.renamed(i);
    }
    let (of, count) = runs(&corners);
    let names = (0..count).map(|run| of.iter().position(|&x| x == run).and_then(|i| r.names[i].clone())).collect();
    (of, count, names)
}
/// Give surfaces that share a name a number each, so that every one can be
/// reached. The bare name still finds them all.
pub fn number(names: &mut [(String, bool)]) {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let all: Vec<String> = names.iter().filter(|n| n.1).map(|n| n.0.clone()).collect();
    for (name, _) in names.iter_mut().filter(|n| n.1) {
        if all.iter().filter(|n| *n == name).count() > 1 {
            let next = seen.entry(name.clone()).or_default();
            *name = format!("{name}.{next}");
            *next += 1;
        }
    }
}

/// `side`, or `side.0`, `side.1`... when there are several. Holes are `hole.0`
/// or, where a hole has corners, `hole.0.0`, `hole.0.1`... An edge that the recipe
/// named keeps that name instead.
pub fn walls(region: &Region) -> Walls {
    walls_at(region, |_, r| sharp(r))
}
pub fn walls_at(region: &Region, corners: impl Fn(usize, &Ring) -> Vec<bool>) -> Walls {
    let mut out = Walls { names: vec![], of: vec![] };
    let mut rings = vec![];
    for a in &region.areas {
        for (k, r) in a.rings().enumerate() {
            rings.push((k == 0, named_runs(r, corners(rings.len(), r))));
        }
    }
    let sides: usize = rings.iter().filter(|r| r.0).map(|r| r.1.1).sum();
    let (mut side, mut hole) = (0, 0);
    let mut names = vec![];
    for (outer, (list, count, given)) in rings {
        let first = names.len();
        for (i, given) in given.iter().enumerate().take(count) {
            names.push(match (given, outer, sides, count) {
                (Some(name), ..) => (name.to_string(), true),
                (_, true, 1, _) => ("side".into(), false),
                (_, true, ..) => (format!("side.{}", side + i), false),
                (_, false, _, 1) => (format!("hole.{hole}"), false),
                (_, false, ..) => (format!("hole.{hole}.{i}"), false),
            });
        }
        if outer {
            side += count;
        } else {
            hole += 1;
        }
        out.of.push(list.into_iter().map(|i| first + i).collect());
    }
    number(&mut names);
    out.names = names.into_iter().map(|n| n.0).collect();
    out
}

/// Two triangles across the shorter diagonal, or fewer where corners coincide.
/// Counter-clockwise from outside. A tie always goes the same way.
pub fn quad(s: &mut Solid, [a, b, c, d]: [u32; 4], surface: u32) {
    let p = |i: u32| s.points[i as usize];
    let (one, two) = (p(a).distance_squared(p(c)), p(b).distance_squared(p(d)));
    let pair = if two < one * (1. - 1e-9) { [[a, b, d], [b, c, d]] } else { [[a, b, c], [a, c, d]] };
    for t in pair {
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            s.triangle(t, surface);
        }
    }
}

/// Fewest points left on a small ring.
const LEAST: usize = 8;

/// Fill the strip between two rows, the lower one first. They have as many
/// steps as each other, or one has a whole number of steps for each of the
/// other's. Both run counter-clockwise and list their last point. `owner`
/// gives the surface of a step of the finer row.
pub fn strip(s: &mut Solid, low: &[u32], high: &[u32], owner: impl Fn(usize) -> Option<u32>) {
    let (a, b) = (low.len() - 1, high.len() - 1);
    let (fine, coarse, up) = if a >= b { (low, high, true) } else { (high, low, false) };
    if coarse[0] == coarse[1] && coarse.len() == 2 {
        // A fan around a pole.
        for k in 0..fine.len() - 1 {
            let Some(o) = owner(k) else { continue };
            let (tip, side) = (coarse[0], [fine[k], fine[k + 1]]);
            quad(s, if up { [side[0], side[1], tip, tip] } else { [tip, tip, side[1], side[0]] }, o);
        }
        return;
    }
    let every = a.max(b) / a.min(b);
    for j in 0..coarse.len() - 1 {
        let first = j * every;
        if every == 1 {
            let Some(o) = owner(j) else { continue };
            quad(s, [low[j], low[j + 1], high[j + 1], high[j]], o);
            continue;
        }
        let mut put = |t: [u32; 3], step: usize| {
            let Some(o) = owner(step) else { return };
            if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
                s.triangle(if up { t } else { [t[0], t[2], t[1]] }, o);
            }
        };
        // Half of the short steps look at one end of the long one.
        let half = every / 2;
        for k in 0..every {
            let to = if k < half { j } else { j + 1 };
            put([fine[first + k], fine[first + k + 1], coarse[to]], first + k);
        }
        put([fine[first + half], coarse[j + 1], coarse[j]], first + half);
    }
}

/// How many points of a ring can be left out between two that stay, so that
/// the ring moves by no more than `gap`. A power of two, and never more than
/// leaves [`LEAST`]. Corners between surfaces always stay.
fn stride(ring: &[DVec3], walls: &[usize], gap: f64) -> usize {
    let n = ring.len();
    let mut best = 1;
    let mut m = 2;
    while n.is_multiple_of(m) && n / m >= LEAST {
        let kept = (0..n).all(|i| i % m == 0 || walls[i] == walls[(i + n - 1) % n]);
        let close = || {
            (0..n).step_by(m).all(|i| {
                let (a, b) = (ring[i], ring[(i + m) % n]);
                let along = b - a;
                (1..m).all(|k| {
                    let p = ring[i + k] - a;
                    let t = (p.dot(along) / along.length_squared().max(1e-300)).clamp(0., 1.);
                    p.distance(along * t) <= gap
                })
            })
        };
        if !kept || !close() {
            break;
        }
        best = m;
        m *= 2;
    }
    best
}

pub struct Skin<'a> {
    pub region: &'a Region,
    pub walls: Walls,
    /// One outline for each row. A single one is used for all.
    pub stations: Vec<Station>,
    /// The band of each step between rows, one more step in a closed loop. Bands end at sharp bends.
    pub bands: Vec<usize>,
    pub closed: bool,
    /// Names of the first and last cap.
    pub caps: [&'a str; 2],
    /// Small rows may leave out points that lie this close to the rest.
    pub thin: f64,
}

/// Follow the stations with the outline and cap the ends. The stations' u, v
/// and direction of travel are right-handed, or `turn` puts it right.
pub fn build(skin: &Skin, left_handed: bool) -> Result<Solid> {
    let points: Vec<DVec2> = skin.region.points().collect();
    let rows: Vec<Vec<DVec3>> = skin.stations.iter().map(|s| points.iter().map(|&p| s.place(p)).collect()).collect();
    let caps = if skin.closed {
        None
    } else {
        let flat = caps(skin.region)?;
        let end = |s: Option<&Station>| if s.is_some_and(Station::is_point) { vec![] } else { flat.clone() };
        Some([end(skin.stations.first()), end(skin.stations.last())])
    };
    weave(&rows, &skin.walls, &skin.bands, caps.as_ref(), skin.caps, left_handed, skin.thin)
}

/// Triangles of a flat outline, counted through every area.
pub fn caps(region: &Region) -> Result<Vec<[u32; 3]>> {
    let mut out = vec![];
    let mut first = 0;
    for a in &region.areas {
        out.extend(triangulate(a)?.into_iter().map(|t| t.map(|i| i + first)));
        first += a.rings().map(Ring::len).sum::<usize>() as u32;
    }
    Ok(out)
}

/// Rows hold the points of every ring, one ring after another. `caps` are the
/// triangles of the first and last row, or none for a closed loop. A row that
/// is much smaller than the widest one keeps every second point or fewer, as
/// long as the rest lie within `thin` of what is left.
pub fn weave(
    rows: &[Vec<DVec3>],
    walls: &Walls,
    bands: &[usize],
    caps: Option<&[Vec<[u32; 3]>; 2]>,
    names: [&str; 2],
    left_handed: bool,
    thin: f64,
) -> Result<Solid> {
    let width = rows.first().map_or(0, Vec::len);
    budget(width.saturating_mul(rows.len()).saturating_mul(2))?;
    let mut s = Solid::default();
    for p in rows.iter().flatten() {
        s.point(*p);
    }
    let id = |row: usize, i: usize| (row % rows.len() * width + i) as u32;
    if let Some([first, last]) = caps {
        for (name, row, flat) in [(names[0], 0, first), (names[1], rows.len() - 1, last)] {
            let o = s.surface(Surface::new(name, SurfaceKind::Flat));
            for &[a, b, c] in flat {
                let t = if row == 0 { [a, c, b] } else { [a, b, c] };
                s.triangle(t.map(|i| id(row, i as usize)), o);
            }
        }
    }
    let count = bands.iter().max().map_or(1, |b| b + 1);
    let first = s.surfaces.len() as u32;
    for name in &walls.names {
        for band in 0..count {
            // A smooth pipe with bends is side.0, side.1... along its length.
            let name = if count == 1 { name.clone() } else { format!("{name}.{band}") };
            s.surface(Surface::new(name, SurfaceKind::Curved));
        }
    }
    // How many points each row of each ring can spare.
    let mut at = 0;
    let mut loose = vec![];
    for ring in &walls.of {
        let n = ring.len();
        let row_of = |row: usize| {
            // Caps use every point of their row.
            let capped = caps.is_some_and(|c| row == 0 && !c[0].is_empty() || row == rows.len() - 1 && !c[1].is_empty());
            let every = if thin <= 0. || capped { 1 } else { stride(&rows[row][at..at + n], ring, thin) };
            (every, (0..=n).step_by(every).map(|i| id(row, at + i % n)).collect::<Vec<u32>>())
        };
        loose.push((0..rows.len()).map(row_of).collect::<Vec<_>>());
        at += n;
    }
    for (row, band) in bands.iter().enumerate() {
        for (ring, loose) in walls.of.iter().zip(&loose) {
            let (low, high) = (&loose[row], &loose[(row + 1) % rows.len()]);
            let fine = low.0.min(high.0);
            strip(&mut s, &low.1, &high.1, |i| Some(first + (ring[i * fine] * count + band) as u32));
        }
    }
    if left_handed {
        s.turn();
    }
    flatten(&mut s);
    Ok(s)
}

/// Mark curved surfaces that turned out to lie in one plane.
pub fn flatten(s: &mut Solid) {
    let mut plane: Vec<Option<(DVec3, f64)>> = vec![None; s.surfaces.len()];
    let mut flat = vec![true; s.surfaces.len()];
    let size = s.bounds().map_or(1., |b| b.size().max_element());
    // The largest triangle gives the steadiest normal.
    let mut best = vec![0.; s.surfaces.len()];
    for t in 0..s.triangles.len() {
        let (o, n) = (s.owner[t] as usize, s.cross(t));
        if n.length() > best[o] {
            best[o] = n.length();
            let n = n.normalize();
            plane[o] = Some((n, n.dot(s.corners(t)[0])));
        }
    }
    for t in 0..s.triangles.len() {
        let o = s.owner[t] as usize;
        let Some((n, d)) = plane[o] else { continue };
        flat[o] &= s.corners(t).iter().all(|p| (p.dot(n) - d).abs() < size * 1e-7) && s.cross(t).dot(n) >= 0.;
    }
    for (i, surface) in s.surfaces.iter_mut().enumerate() {
        if surface.kind == SurfaceKind::Curved && flat[i] {
            surface.kind = SurfaceKind::Flat;
        }
    }
}
