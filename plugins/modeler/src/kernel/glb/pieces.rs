//! Split a hollow solid into convex pieces, so a mug holds water and a frame
//! can be walked through. The search follows Mamou's V-HACD and Wei and
//! others, "Approximate Convex Decomposition for 3D Meshes with
//! Collision-Aware Concavity" (2022): cut the worst piece where the hulls of
//! its halves waste the least. Only hulls and volumes are needed, so a cut
//! works on the surface alone and never builds a closed mesh.
use super::collider::Hull;
use crate::kernel::{check::body::Body, solid::Solid};
use glam::DVec3;
use rayon::prelude::*;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, OnceLock},
};

/// Most pieces for one part. The engine's compound shape allows 16.
const MOST: usize = 16;
/// Cut into this many first, then join those that waste the least. The first
/// cuts are guesses, and joining can undo a bad one, as V-HACD does.
const SPARE: usize = 40;
/// Planes tried for each cut.
const PLANES: usize = 48;
/// A hull this much larger than its solid still needs work.
const WASTE: f64 = 0.2;

type Triangle = [DVec3; 3];
type Plane = (DVec3, f64);

#[derive(Default)]
struct Half {
    soup: Vec<Triangle>,
    /// Fans that close the cuts. They may fold over themselves, but their
    /// signed volume is right, and stays right when they are cut again.
    caps: Vec<Triangle>,
}
struct Piece {
    half: Half,
    hull: Hull,
    volume: f64,
    /// Volume the hull adds to the solid.
    waste: f64,
    /// How far the hull strays from the solid.
    stray: f64,
    /// The planes worth trying and what each would leave. Every taste starts
    /// from the same whole, so these and the pieces after each cut are shared.
    trials: OnceLock<Vec<Trial>>,
    cuts: Mutex<Vec<(Plane, Vec<Arc<Piece>>)>>,
}
struct Trial {
    /// How much of the inner edges the plane follows.
    follows: f64,
    plane: Plane,
    /// The hull's volume and the unfinished part of it, for both halves.
    halves: [(f64, f64); 2],
}
/// A plane along inner edges, with the middle and length of each.
struct Crease {
    plane: Plane,
    edges: Vec<(DVec3, f64)>,
}

/// What a cut is judged by, beside the size of its hulls.
#[derive(Clone, Copy)]
struct Taste {
    /// For following the longest inner edges.
    along: f64,
    /// Against halves that need more cuts.
    unfinished: f64,
}
/// The first cuts of a frame or a box all look alike, and one step ahead does
/// not show which is right. No taste was best for every example, so each is
/// tried and the tightest result kept, unless the first is close already.
const CLOSE: f64 = 1.15;
const TASTES: [Taste; 3] = [
    Taste { along: 0., unfinished: 0.5 },
    Taste { along: 0.1, unfinished: 0.5 },
    Taste { along: 0.2, unfinished: 1. },
];

pub fn split(solid: &Solid, body: &Body, slack: f64) -> Vec<Hull> {
    let creases = creases(body, slack * 0.25);
    let soup = (0..solid.triangles.len()).map(|t| solid.corners(t)).collect();
    let Some(whole) = piece(Half { soup, caps: vec![] }, body).map(Arc::new) else { return vec![] };
    // One more piece must earn its cost.
    let cost = |h: &[Hull]| h.iter().map(Hull::volume).sum::<f64>() * (1. + h.len() as f64 * 0.01);
    let [first, others @ ..] = TASTES;
    let first = attempt(&whole, body, slack, &creases, first);
    if !first.is_empty() && cost(&first) < solid.volume() * CLOSE {
        return first;
    }
    let mut all = vec![first];
    all.par_extend(others.par_iter().map(|&t| attempt(&whole, body, slack, &creases, t)));
    all.into_iter().filter(|h| !h.is_empty()).min_by(|a, b| cost(a).total_cmp(&cost(b))).unwrap_or_default()
}
fn attempt(first: &Arc<Piece>, body: &Body, slack: f64, creases: &[Crease], taste: Taste) -> Vec<Hull> {
    let least = first.volume * 1e-4;
    let mut done: Vec<Arc<Piece>> = vec![];
    let mut open = vec![first.clone()];
    while let Some(i) = (0..open.len()).max_by(|&a, &b| open[a].waste.total_cmp(&open[b].waste)) {
        let p = open.swap_remove(i);
        // Mostly empty, and a few samples may have missed every window.
        let fits = p.stray <= slack && (p.waste < p.volume * 0.5 || !p.hull.opens(body, slack));
        if fits || done.len() + open.len() + 2 > SPARE {
            done.push(p);
            continue;
        }
        match best(&p, creases, least, taste) {
            Some(plane) => {
                let known = p.cuts.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.0 == plane).map(|c| c.1.clone());
                open.extend(known.unwrap_or_else(|| {
                    let halves: Vec<Option<Piece>> = cut(&p.half, plane).into_par_iter().map(|s| piece(s, body)).collect();
                    let halves: Vec<Arc<Piece>> = halves.into_iter().flatten().filter(|p| p.volume > least).map(Arc::new).collect();
                    p.cuts.lock().unwrap_or_else(|e| e.into_inner()).push((plane, halves.clone()));
                    halves
                }));
            }
            None => done.push(p),
        }
    }
    reduce(merge(done, body, slack)).into_iter().map(|p| p.hull.clone()).collect()
}
fn piece(half: Half, body: &Body) -> Option<Piece> {
    let hull = Hull::new(&half.corners())?;
    let (volume, stray) = (hull.volume(), hull.stray(body));
    Some(Piece { waste: (volume - half.volume()).max(0.), ..Piece::joined(half, hull, volume, stray) })
}
impl Piece {
    fn joined(half: Half, hull: Hull, volume: f64, stray: f64) -> Self {
        Self { half, hull, volume, waste: 0., stray, trials: OnceLock::new(), cuts: Mutex::default() }
    }
}
impl Half {
    /// Every corner once, in the order they appear. Neighbours share corners
    /// to the last bit, and a hull of six copies takes six times as long.
    fn corners(&self) -> Vec<DVec3> {
        let mut seen = HashSet::with_capacity(self.soup.len());
        self.soup.iter().flatten().copied().filter(|p| seen.insert(p.to_array().map(f64::to_bits))).collect()
    }
    fn volume(&self) -> f64 {
        let o = self.soup.first().map_or(DVec3::ZERO, |t| t[0]);
        let six = |t: &Triangle| (t[0] - o).dot((t[1] - o).cross(t[2] - o));
        self.soup.iter().chain(&self.caps).map(six).sum::<f64>() / 6.
    }
}

/// The planes of both faces at every inner corner. Planes closer than `near`
/// are one.
fn creases(body: &Body, near: f64) -> Vec<Crease> {
    let mut out: Vec<Crease> = vec![];
    for t in 0..body.triangles.len() as u32 {
        let c = body.corners(t);
        for k in 0..3 {
            let twin = body.twins[t as usize][k];
            if twin == u32::MAX || twin < t {
                continue;
            }
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let (m, n) = (body.normals[t as usize], body.normals[twin as usize]);
            let long = a.distance(b);
            if m.cross(n).dot(b - a) >= -0.05 * long {
                continue;
            }
            for n in [m, n] {
                let (d, edge) = (n.dot(a), ((a + b) * 0.5, long));
                let same = |c: &&mut Crease| {
                    let turn = c.plane.0.dot(n);
                    turn.abs() > 0.999 && (c.plane.1 * turn.signum() - d).abs() < near
                };
                let full = out.len() >= 600;
                match out.iter_mut().find(same) {
                    Some(c) => c.edges.push(edge),
                    None if !full => out.push(Crease { plane: (n, d), edges: vec![edge] }),
                    None => {}
                }
            }
        }
    }
    out
}

/// The plane that leaves the least to do. A half whose hull already fits is
/// finished, so peeling one wall off a box beats cutting the box in two, though
/// neither makes the hulls any smaller yet. Even halves break a tie.
fn best(p: &Piece, creases: &[Crease], least: f64, taste: Taste) -> Option<Plane> {
    let mut best: Option<(f64, Plane)> = None;
    for t in p.trials.get_or_init(|| trials(p, creases)) {
        let [a, b] = t.halves;
        let total = a.0 + b.0 + (a.1 + b.1) * taste.unfinished + (a.0 - b.0).abs() * 0.02;
        let score = total / p.volume - t.follows * taste.along;
        if a.0 > least && b.0 > least && best.is_none_or(|x| score < x.0 - 1e-6) {
            best = Some((score, t.plane));
        }
    }
    best.map(|b| b.1)
}
fn trials(p: &Piece, creases: &[Crease]) -> Vec<Trial> {
    let (lo, hi) = p.hull.points.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(a, b), &x| (a.min(x), b.max(x)));
    // Each with how much of the inner edges it follows.
    let mut planes: Vec<(f64, Plane)> = vec![];
    for n in DVec3::AXES {
        for f in [0.5, 0.25, 0.75] {
            planes.push((0., (n, n.dot(lo.lerp(hi, f)))));
        }
    }
    // Across the long way of a bent piece, wherever that points.
    let (middle, along) = long_way(&p.hull.points);
    let reach = p.hull.points.iter().map(|x| (*x - middle).dot(along)).fold((0f64, 0f64), |(a, b), x| (a.min(x), b.max(x)));
    for f in [0.5, 0.33, 0.67] {
        planes.push((0., (along, middle.dot(along) + reach.0 + (reach.1 - reach.0) * f)));
    }
    let inside = |x: DVec3| x.cmpge(lo - 1e-9).all() && x.cmple(hi + 1e-9).all();
    let mut near: Vec<(f64, Plane)> = creases
        .iter()
        .map(|c| (c.edges.iter().filter(|e| inside(e.0)).map(|e| e.1).sum::<f64>(), c.plane))
        .filter(|c| c.0 > 0.)
        .collect();
    near.sort_by(|a, b| b.0.total_cmp(&a.0));
    let longest = near.first().map_or(1., |c| c.0);
    planes.extend(near.into_iter().map(|c| (c.0 / longest, c.1)).take(PLANES - planes.len()));
    let whole = &p.half;
    let measure = |(follows, plane): (f64, Plane)| {
        let halves = cut(whole, plane).map(|half| {
            let points = half.corners();
            let volume = if points.len() < 4 { 0. } else { Hull::new(&points).map_or(0., |h| h.volume()) };
            let left = ((volume - half.volume()) / (volume * WASTE).max(1e-300)).clamp(0., 1.);
            (volume, volume * left)
        });
        Trial { follows, plane, halves }
    };
    planes.into_par_iter().map(measure).collect()
}

/// The middle of some points and the direction in which they spread the most,
/// by power iteration on their covariance.
fn long_way(points: &[DVec3]) -> (DVec3, DVec3) {
    let middle = points.iter().sum::<DVec3>() / points.len().max(1) as f64;
    let size = points.iter().map(|p| p.distance(middle)).fold(1e-300, f64::max);
    let mut way = DVec3::new(0.61, 0.53, 0.59).normalize();
    for _ in 0..40 {
        let next: DVec3 = points.iter().map(|p| (*p - middle) / size).map(|p| p * p.dot(way)).sum();
        way = next.normalize_or(way);
    }
    (middle, way)
}

/// What lies in front of a plane, then behind it.
fn cut(half: &Half, plane: Plane) -> [Half; 2] {
    let mut out = [Half::default(), Half::default()];
    let mut rim: Vec<[DVec3; 2]> = vec![];
    let [front, back] = &mut out;
    clip(&half.soup, plane, [&mut front.soup, &mut back.soup], &mut rim);
    clip(&half.caps, plane, [&mut front.caps, &mut back.caps], &mut rim);
    if let Some(&[o, _]) = rim.first() {
        for [a, b] in rim {
            // The rim runs along the front half, so its cap runs against it.
            front.caps.push([o, b, a]);
            back.caps.push([o, a, b]);
        }
    }
    out
}
/// `rim` collects the edges of the front half that lie in the plane.
fn clip(soup: &[Triangle], (n, d): Plane, mut out: [&mut Vec<Triangle>; 2], rim: &mut Vec<[DVec3; 2]>) {
    for tri in soup {
        let side = tri.map(|p| p.dot(n) - d).map(|s| if s.abs() <= 1e-9 { 0. } else { s });
        let edges = [0, 1, 2].map(|i| [tri[i], tri[(i + 1) % 3]]);
        if side == [0.; 3] {
            // A face in the plane bounds the side its solid is on.
            let facing = (tri[1] - tri[0]).cross(tri[2] - tri[0]).dot(n);
            if facing > 0. {
                out[1].push(*tri);
            } else if facing < 0. {
                out[0].push(*tri);
                rim.extend(edges);
            }
            continue;
        }
        for (k, list) in out.iter_mut().enumerate() {
            let sign = if k == 0 { 1. } else { -1. };
            // Each corner, and whether it lies in the plane.
            let mut poly: Vec<(DVec3, bool)> = Vec::with_capacity(4);
            for i in 0..3 {
                let j = (i + 1) % 3;
                if side[i] * sign >= 0. {
                    poly.push((tri[i], side[i] == 0.));
                }
                if side[i] * side[j] < 0. {
                    // From the front corner, so both neighbours agree.
                    let (a, b) = if side[i] > 0. { (i, j) } else { (j, i) };
                    poly.push((tri[a].lerp(tri[b], side[a] / (side[a] - side[b])), true));
                }
            }
            if poly.iter().all(|p| p.1) {
                continue;
            }
            for i in 1..poly.len() - 1 {
                list.push([poly[0].0, poly[i].0, poly[i + 1].0]);
            }
            for i in (0..poly.len()).filter(|_| k == 0) {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                if a.1 && b.1 {
                    rim.push([a.0, b.0]);
                }
            }
        }
    }
}

/// Join neighbours whose common hull adds next to nothing.
fn merge(mut pieces: Vec<Arc<Piece>>, body: &Body, slack: f64) -> Vec<Arc<Piece>> {
    loop {
        let mut best: Option<(f64, usize, usize, Piece)> = None;
        for i in 0..pieces.len() {
            for j in i + 1..pieces.len() {
                let points: Vec<DVec3> = pieces[i].hull.points.iter().chain(&pieces[j].hull.points).copied().collect();
                let Some(hull) = Hull::new(&points) else { continue };
                let volume = hull.volume();
                let waste = volume / (pieces[i].volume + pieces[j].volume) - 1.;
                if waste < 0.02 && best.as_ref().is_none_or(|b| waste < b.0) {
                    let stray = hull.stray(body);
                    if stray <= slack.max(pieces[i].stray).max(pieces[j].stray) {
                        best = Some((waste, i, j, Piece::joined(Half::default(), hull, volume, stray)));
                    }
                }
            }
        }
        let Some((_, i, j, piece)) = best else { return pieces };
        pieces.remove(j);
        pieces[i] = Arc::new(piece);
    }
}

/// Join pieces until few enough are left, each time the two whose common hull
/// adds the least volume.
fn reduce(mut pieces: Vec<Arc<Piece>>) -> Vec<Arc<Piece>> {
    let join = |a: &Piece, b: &Piece| {
        let points: Vec<DVec3> = a.hull.points.iter().chain(&b.hull.points).copied().collect();
        let hull = Hull::new(&points)?;
        let volume = hull.volume();
        Some((volume - a.volume - b.volume, Piece::joined(Half::default(), hull, volume, f64::INFINITY)))
    };
    // How much each pair would add. Boxes that are far apart need no hull.
    let mut added: Vec<Vec<f64>> = vec![];
    let row = |pieces: &[Arc<Piece>], i: usize| -> Vec<f64> {
        (0..i).into_par_iter().map(|j| join(&pieces[i], &pieces[j]).map_or(f64::INFINITY, |x| x.0)).collect()
    };
    if pieces.len() > MOST {
        added = (0..pieces.len()).map(|i| row(&pieces, i)).collect();
    }
    while pieces.len() > MOST {
        let mut best = (f64::INFINITY, 0, 0);
        for (i, list) in added.iter().enumerate() {
            for (j, &x) in list.iter().enumerate() {
                if x < best.0 {
                    best = (x, i, j);
                }
            }
        }
        let (_, i, j) = best;
        let Some((_, joined)) = (i != j).then(|| join(&pieces[i], &pieces[j])).flatten() else { return pieces };
        // The new piece goes last, so every other row stays as it was.
        for k in [i, j] {
            pieces.remove(k);
            added.remove(k);
            added.iter_mut().filter(|list| list.len() > k).for_each(|list| {
                list.remove(k);
            });
        }
        pieces.push(Arc::new(joined));
        added.push(row(&pieces, pieces.len() - 1));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::check::fixtures::{block, both, pipe};

    #[test]
    fn halves_know_their_volume_through_several_cuts() {
        let half = |s: &Solid| Half { soup: (0..s.triangles.len()).map(|t| s.corners(t)).collect(), caps: vec![] };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} is not {b}");
        let tube = pipe(0.5, 0.4, 1., 32, [0.3, 0.2, 0.1]);
        let whole = half(&tube);
        let mut total = 0.;
        for a in cut(&whole, (DVec3::new(1., 2., 0.5).normalize(), 0.3)) {
            for b in cut(&a, (DVec3::Z, 0.17)) {
                for c in cut(&b, (DVec3::Y, 0.31)) {
                    assert!(c.volume() > 0.);
                    total += c.volume();
                }
            }
        }
        near(total, tube.volume());
        // Planes that lie in a face, from both sides.
        let stack = both(block([1., 1., 1.], [0., 0.5, 0.]), &block([0.5, 1., 0.5], [0., 1.5, 0.]));
        for n in [DVec3::Y, DVec3::NEG_Y] {
            let mut v = cut(&half(&stack), (n, n.y)).map(|h| h.volume());
            v.sort_by(f64::total_cmp);
            near(v[0], 0.25);
            near(v[1], 1.);
        }
    }
    #[test]
    fn an_open_crate_keeps_its_inside() {
        let walls = [([0.05, 0.4, 0.6], [-0.475, 0.25, 0.]), ([0.05, 0.4, 0.6], [0.475, 0.25, 0.]), ([0.9, 0.4, 0.05], [0., 0.25, -0.275]), ([0.9, 0.4, 0.05], [0., 0.25, 0.275])];
        let mut all = vec![block([1., 0.05, 0.6], [0., 0.025, 0.])];
        all.extend(walls.map(|(size, at)| block(size, at)));
        let s = crate::kernel::csg::union(&all.iter().collect::<Vec<_>>()).unwrap();
        let hulls = split(&s, &Body::new(&s), 0.02);
        assert_eq!(hulls.len(), 5);
        let sum: f64 = hulls.iter().map(Hull::volume).sum();
        assert!((sum / s.volume() - 1.).abs() < 1e-3, "{sum} {}", s.volume());
    }
}
