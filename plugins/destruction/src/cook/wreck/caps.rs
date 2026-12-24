//! Closes a cut solid, so that a broken wall shows what it is made of and not its hollow back.
use super::{Corner, Triangle, cells::{Cells, Face}, solids::{Solid, bits}, split::{Cuts, Edge, NONE, refine}};
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How the faces of a break look.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Inside {
    pub paint: Option<[f32; 4]>,
    pub uv: Option<[f32; 2]>,
    /// Whether an image lies on the model, which then runs across the break in metres. Without
    /// one the place on the image is free for the material to read, and stays that of the solid.
    pub flat: bool,
}

/// One run of cuts along the surface of a solid, and the third cells at its ends.
struct Run {
    points: Vec<Vec3>,
    closed: bool,
    third: [u32; 2],
}
fn runs(edges: &[Edge]) -> Vec<Run> {
    let edges: Vec<&Edge> = edges.iter().filter(|e| bits(e.ends[0]) != bits(e.ends[1])).collect();
    let mut from: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
    let mut reached = HashSet::new();
    for (i, e) in edges.iter().enumerate() {
        from.entry(bits(e.ends[0])).or_default().push(i);
        reached.insert(bits(e.ends[1]));
    }
    let mut used = vec![false; edges.len()];
    let mut out = vec![];
    // Open runs begin where nothing arrives. What is left after them runs in circles.
    let mut starts: Vec<usize> = (0..edges.len()).filter(|&i| !reached.contains(&bits(edges[i].ends[0]))).collect();
    starts.extend(0..edges.len());
    for first in starts {
        if used[first] {
            continue;
        }
        let mut points = vec![edges[first].ends[0]];
        let mut now = first;
        let closed = loop {
            used[now] = true;
            let end = edges[now].ends[1];
            if bits(end) == bits(points[0]) {
                break true;
            }
            points.push(end);
            match from.get(&bits(end)).into_iter().flatten().find(|&&i| !used[i]) {
                Some(&next) => now = next,
                None => break false,
            }
        };
        out.push(Run { points, closed, third: [edges[first].third[0], edges[now].third[1]] });
    }
    out
}
#[derive(Clone, Copy)]
struct Dot {
    p: Vec3,
    /// Its place in the outlines, or NONE.
    ring: u32,
    /// The place where the straight side begins that it lies on, or NONE.
    line: u32,
}
/// The outlines of a break. Those that end inside the solid are closed along the border of the
/// cells, straight from corner to corner, so that all breaks that meet there agree.
#[derive(Default)]
struct Outlines {
    rings: Vec<Vec<Dot>>,
    /// The next place in the same outline, and whether the side to it runs inside the solid.
    next: Vec<(u32, bool)>,
}
impl Outlines {
    fn push(&mut self, points: Vec<(Vec3, bool)>) {
        if points.len() < 3 {
            return;
        }
        let first = self.next.len() as u32;
        let n = points.len() as u32;
        self.rings.push((0..n).map(|k| Dot { p: points[k as usize].0, ring: first + k, line: NONE }).collect());
        self.next.extend((0..n).map(|k| (first + (k + 1) % n, points[k as usize].1)));
    }
    /// What to do with the side between two dots: leave it, halve it straight, or let it wander.
    fn side(&self, p: &Dot, q: &Dot) -> Side {
        let on = |d: &Dot, line: u32| d.line == line || d.ring == line || d.ring == self.next[line as usize].0;
        if p.line != NONE && on(q, p.line) {
            return Side::Straight(p.line);
        }
        if q.line != NONE && on(p, q.line) {
            return Side::Straight(q.line);
        }
        if p.ring != NONE && q.ring != NONE {
            for (a, b) in [(p.ring, q.ring), (q.ring, p.ring)] {
                let (next, inside) = self.next[a as usize];
                if next == b {
                    return if inside { Side::Straight(a) } else { Side::Outline };
                }
            }
        }
        Side::Free
    }
}
enum Side {
    Outline,
    Straight(u32),
    Free,
}
/// `outside` tells how far a corner of the cells lies out of the solid, in steps.
fn outlines(cells: &Cells, face: Option<&Face>, edges: &[Edge], solid: &Solid, inner: bool, outside: &mut dyn FnMut(Vec3) -> f32) -> Outlines {
    let (closed, mut open): (Vec<_>, Vec<_>) = runs(edges).into_iter().partition(|c| c.closed);
    let mut out = Outlines::default();
    let plain = |points: &[Vec3]| points.iter().map(|&p| (p, false)).collect::<Vec<_>>();
    for r in &closed {
        out.push(plain(&r.points));
    }
    if let Some(f) = face.filter(|_| inner) {
        out.push(f.corners.iter().map(|&p| (p, true)).collect());
    }
    // Where along the border of the cells a run begins or ends.
    let stop = |p: Vec3, third: u32| {
        let f = face?;
        let side = f.beside.iter().position(|&b| b == third && b != NONE)?;
        Some((side, cells.along(f, side, p)))
    };
    while let Some(run) = open.pop() {
        let mut points = plain(&run.points);
        let mut third = run.third[1];
        let begin = run.third[0];
        loop {
            let end = points.last().unwrap().0;
            let n = face.map_or(0, |f| f.beside.len());
            let from = stop(end, third);
            // Sides to walk to a start, and the way along the last one. A way that leaves the solid
            // is none.
            let mut walk = |p: Vec3, third: u32, own: bool| {
                let ((k, t), (m, u)) = (from?, stop(p, third)?);
                let round = if (t - u).abs() > 0.03 {
                    u < t
                } else {
                    // Too close to tell by the place. A run that turns back on itself cuts a bite
                    // out of the whole face if it turns the wrong way, and is an island if not.
                    own && {
                        let o = points[0].0;
                        let turn: Vec3 = points.windows(2).map(|w| (w[0].0 - o).cross(w[1].0 - o)).sum();
                        turn.dot(face?.normal()) < 0.
                    }
                };
                let sides = if m == k && round { n } else { (m + n - k) % n };
                // The surface is only known at its corners, so the tip of a cell may show through it
                // unseen. A long way round has to have most of its corners inside.
                let mut out = [0; 2];
                for s in 0..sides {
                    let far = outside(face.unwrap().corners[(k + s) % n]);
                    out[0] += usize::from(far > 0.4);
                    out[1] += usize::from(far > 1.2);
                }
                (out[1] == 0 && (2 * sides <= n || out[0] <= 1)).then_some((sides, u))
            };
            let mut best: Option<(Option<(usize, f32)>, Option<usize>)> = None;
            let starts = std::iter::once((None, points[0].0, begin)).chain(open.iter().enumerate().map(|(i, r)| (Some(i), r.points[0], r.third[0])));
            for (i, p, third) in starts {
                let way = walk(p, third, i.is_none());
                let better = match (&best, way) {
                    (None, _) => true,
                    (Some((Some(b), _)), Some(w)) => w.0 < b.0 || w.0 == b.0 && w.1 < b.1,
                    (Some((None, _)), Some(_)) => true,
                    (Some((Some(_), _)), None) => false,
                    (Some((None, j)), None) => {
                        let old = j.map_or(points[0].0, |j| open[j].points[0]);
                        p.distance_squared(end) < old.distance_squared(end)
                    }
                };
                if better {
                    best = Some((way, i));
                }
            }
            let (way, next) = best.unwrap();
            points.last_mut().unwrap().1 = true;
            if let (Some((sides, _)), Some((k, _)), Some(f)) = (way, from, face) {
                points.extend((0..sides).map(|s| (f.corners[(k + s) % n], true)));
            }
            match next {
                Some(i) => {
                    let r = open.swap_remove(i);
                    third = r.third[1];
                    points.extend(plain(&r.points));
                }
                None => break,
            }
        }
        // A sheet has no inside to show.
        let length: f32 = points.windows(2).filter(|w| !w[0].1).map(|w| w[0].0.distance(w[1].0)).sum();
        if solid.closed || points.last().unwrap().0.distance(points[0].0) < 0.35 * length {
            out.push(points);
        }
    }
    out
}
/// The normal of an outline, as long as twice the area inside it.
fn facing(ring: &[Dot]) -> Vec3 {
    let o = ring[0].p;
    ring.windows(2).map(|w| (w[0].p - o).cross(w[1].p - o)).sum()
}
fn holds(ring: &[Vec2], p: Vec2) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}
struct Sheet {
    outline: Vec<Dot>,
    plane: Vec<Vec2>,
    axes: [Vec3; 2],
    normal: Vec3,
    size: f32,
    holes: Vec<Vec<Dot>>,
}
impl Sheet {
    fn new(outline: Vec<Dot>, normal: Vec3) -> Self {
        let n = normal.normalize_or(Vec3::Y);
        let axes = [n.any_orthonormal_vector(), n.cross(n.any_orthonormal_vector())];
        let mut s = Self { plane: vec![], outline, axes, normal: n, size: normal.length(), holes: vec![] };
        s.plane = s.outline.iter().map(|d| s.flat(d)).collect();
        s
    }
    fn flat(&self, d: &Dot) -> Vec2 {
        Vec2::new(d.p.dot(self.axes[0]), d.p.dot(self.axes[1]))
    }
    /// Triangles that use every side of the outlines once.
    fn fill(&self) -> Vec<[Dot; 3]> {
        let sides = self.outline.len() + self.holes.iter().map(Vec::len).sum::<usize>();
        if self.size > 1e-7 {
            let out = self.ears();
            if out.len() + 2 == sides + 2 * self.holes.len() {
                return out;
            }
        }
        // Too thin or too twisted for a plane. A fan is always closed.
        std::iter::once(&self.outline).chain(&self.holes).flat_map(|r| (2..r.len()).map(move |k| [r[0], r[k - 1], r[k]])).collect()
    }
    fn ears(&self) -> Vec<[Dot; 3]> {
        let mut dots = self.outline.clone();
        let mut starts = vec![];
        for h in &self.holes {
            starts.push(dots.len());
            dots.extend(h);
        }
        let plane: Vec<f32> = dots.iter().flat_map(|d| self.flat(d).to_array()).collect();
        let mut out = vec![];
        for t in earcutr::earcut(&plane, &starts, 2).unwrap_or_default().chunks_exact(3) {
            out.push([dots[t[0]], dots[t[1]], dots[t[2]]]);
        }
        out
    }
}
/// The outlines of a break as flat sheets with their holes. Each has its own direction, because
/// a border that wanders also cuts off corners sideways.
fn sheets(rings: Vec<Vec<Dot>>) -> Vec<Sheet> {
    let mut rings: Vec<(Vec<Dot>, Vec3)> = rings.into_iter().map(|r| (facing(&r), r)).map(|(n, r)| (r, n)).collect();
    rings.sort_by(|a, b| b.1.length_squared().total_cmp(&a.1.length_squared()));
    let mut out: Vec<Sheet> = vec![];
    let Some(main) = rings.first().map(|r| r.1) else { return out };
    for (ring, n) in rings {
        // A hole runs the other way, and the smallest outline around it owns it.
        let owner = (n.dot(main) < 0.)
            .then(|| {
                out.iter_mut()
                    .filter(|s| {
                        let near = (ring[0].p - s.outline[0].p).dot(s.normal).abs();
                        n.dot(s.normal) < 0. && near * near < s.size && holds(&s.plane, s.flat(&ring[0]))
                    })
                    .min_by(|a, b| a.size.total_cmp(&b.size))
            })
            .flatten();
        match owner {
            Some(s) => s.holes.push(ring),
            None => out.push(Sheet::new(ring, n)),
        }
    }
    out
}

/// The breaks that never reach the surface of a thick solid, or only as a hole in it.
fn deep(cells: &Cells, solids: &[Solid], shells: &HashMap<u32, Vec<[Vec3; 3]>>, faces: &mut BTreeMap<(u32, u32), Option<Face>>, cuts: &mut Cuts) -> BTreeSet<(u32, u32, u32)> {
    let mut out = BTreeSet::new();
    let cut: BTreeSet<u32> = cuts.keys().map(|k| k.0).collect();
    let thick: Vec<u32> = cut.into_iter().filter(|&s| solids[s as usize].closed && (solids[s as usize].hi - solids[s as usize].lo).min_element() > cells.pitch() * 0.4).collect();
    if thick.is_empty() {
        return out;
    }
    // A face that never meets the surface along a side is in the solid as a whole or not at all.
    let most = |f: &Face, test: &dyn Fn(Vec3) -> bool| 2 * f.corners.iter().filter(|&&p| test(p)).count() > f.corners.len();
    for a in 0..cells.len() {
        for b in cells.after(a) {
            let Some(f) = faces.entry((a, b)).or_insert_with(|| cells.face(a, b)) else { continue };
            if f.beside.contains(&NONE) {
                continue;
            }
            for &s in &thick {
                let solid = &solids[s as usize];
                if most(f, &|p| p.cmpgt(solid.lo).all() && p.cmplt(solid.hi).all()) {
                    out.insert((s, a, b));
                }
            }
        }
    }
    out.retain(|&(s, a, b)| {
        let f = faces[&(a, b)].as_ref().unwrap();
        let whole = cuts.get(&(s, a, b)).is_none_or(|e| e.iter().all(|e| e.third == [NONE; 2]));
        whole && shells.get(&s).is_some_and(|t| most(f, &|p| within(t, p)))
    });
    for &key in &out {
        cuts.entry(key).or_default();
    }
    out
}
/// Whether a point lies inside a closed shell.
fn within(shell: &[[Vec3; 3]], p: Vec3) -> bool {
    let way = Vec3::new(0.5773, 0.6123, 0.5401);
    let mut crossings = 0;
    for t in shell {
        let (u, v, o) = (t[1] - t[0], t[2] - t[0], p - t[0]);
        let h = way.cross(v);
        let d = u.dot(h);
        if d.abs() < 1e-12 {
            continue;
        }
        let x = o.dot(h) / d;
        let k = o.cross(u);
        let y = way.dot(k) / d;
        if x >= 0. && y >= 0. && x + y < 1. && v.dot(k) / d > 0. {
            crossings += 1;
        }
    }
    crossings % 2 == 1
}
/// Metres from a point to a triangle.
fn apart(t: &[Vec3; 3], p: Vec3) -> f32 {
    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
    let over = (0..3).all(|k| (t[(k + 1) % 3] - t[k]).cross(p - t[k]).dot(n) >= 0.);
    if over && n != Vec3::ZERO {
        return (p - t[0]).dot(n).abs();
    }
    let side = |a: Vec3, b: Vec3| {
        let d = b - a;
        (p - a - d * ((p - a).dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.)).length()
    };
    side(t[0], t[1]).min(side(t[1], t[2])).min(side(t[2], t[0]))
}
/// The faces of every break, for both sides of it.
/// Returns how many holes had to be filled afterwards.
pub(super) fn close(cells: &Cells, mut cuts: Cuts, solids: &[Solid], inside: Inside, step: f32, out: &mut Vec<Triangle>) -> usize {
    let mut faces: BTreeMap<(u32, u32), Option<Face>> = BTreeMap::new();
    let mut shells: HashMap<u32, Vec<[Vec3; 3]>> = cuts.keys().filter(|k| solids[k.0 as usize].closed).map(|k| (k.0, vec![])).collect();
    for t in out.iter() {
        if let Some(s) = shells.get_mut(&t.solid) {
            s.push(t.corners.map(|c| c.p));
        }
    }
    let deep = deep(cells, solids, &shells, &mut faces, &mut cuts);
    let mut known: HashMap<(u32, [u32; 3]), f32> = HashMap::new();
    for (key, edges) in &cuts {
        let &(solid, a, b) = key;
        let s = &solids[solid as usize];
        let inner = deep.contains(key);
        let face = faces.entry((a, b)).or_insert_with(|| cells.face(a, b)).as_ref();
        let mut outside = |p: Vec3| {
            if p.cmplt(s.lo - step * 1.3).any() || p.cmpgt(s.hi + step * 1.3).any() {
                return f32::MAX;
            }
            *known.entry((solid, bits(p))).or_insert_with(|| match shells.get(&solid) {
                Some(t) if !within(t, p) => t.iter().map(|t| apart(t, p)).fold(f32::MAX, f32::min) / step,
                _ => 0.,
            })
        };
        let mut outlines = outlines(cells, face, edges, s, inner, &mut outside);
        let mut faces = vec![];
        let mut n = Vec3::Y;
        for sheet in sheets(std::mem::take(&mut outlines.rings)) {
            if faces.is_empty() {
                n = sheet.normal;
            }
            // Wide faces wander like their outline does. That is fine enough already.
            let halves = |p: &Dot, q: &Dot| {
                if p.p.distance(q.p) <= step * 1.01 {
                    return None;
                }
                let middle = (p.p + q.p) * 0.5;
                match outlines.side(p, q) {
                    Side::Outline => None,
                    Side::Straight(line) => Some(Dot { p: middle, ring: NONE, line }),
                    Side::Free => Some(Dot { p: cells.settle(middle, sheet.normal, a, b), ring: NONE, line: NONE }),
                }
            };
            let mut dots = vec![];
            for t in sheet.fill() {
                refine(t, &halves, &|d| d.p, 14, &mut dots);
            }
            faces.extend(dots.into_iter().map(|t| t.map(|d| d.p)));
        }
        // One soft normal for each point, so the face keeps few vertices and simplifies well.
        let (mut known, mut points) = (HashMap::new(), vec![]);
        let ids: Vec<[u32; 3]> = faces
            .iter()
            .map(|t| {
                t.map(|p| {
                    *known.entry(bits(p)).or_insert_with(|| {
                        points.push(p);
                        points.len() as u32 - 1
                    })
                })
            })
            .collect();
        let mut normals = vec![Vec3::ZERO; points.len()];
        for (t, i) in faces.iter().zip(&ids) {
            let way = (t[1] - t[0]).cross(t[2] - t[0]);
            for &k in i {
                normals[k as usize] += way;
            }
        }
        let axes = (n.any_orthonormal_vector(), n.cross(n.any_orthonormal_vector()));
        let paint = inside.paint.unwrap_or(s.paint);
        for i in ids {
            let corner = |k: u32, side: f32| {
                let p = points[k as usize];
                Corner {
                    p,
                    n: normals[k as usize].normalize_or(n) * side,
                    paint,
                    uv: inside.uv.unwrap_or(if inside.flat { [p.dot(axes.0), p.dot(axes.1)] } else { s.uv }),
                    tangent: axes.0.extend(side),
                }
            };
            out.push(Triangle { corners: i.map(|k| corner(k, 1.)), solid, piece: s.piece, cell: a });
            out.push(Triangle { corners: [i[0], i[2], i[1]].map(|k| corner(k, -1.)), solid, piece: s.piece, cell: b });
        }
    }
    let cut: BTreeSet<u32> = cuts.keys().map(|k| k.0).filter(|&s| solids[s as usize].closed).collect();
    let mut patches = vec![];
    for (solid, cell, ring) in holes(out, &cut) {
        let s = &solids[solid as usize];
        let ring: Vec<Dot> = ring.into_iter().map(|p| Dot { p, ring: NONE, line: NONE }).collect();
        let sheet = Sheet::new(ring.clone(), facing(&ring));
        patches.extend(sheet.fill().into_iter().map(|t| {
            let corner = |d: Dot| Corner { p: d.p, n: sheet.normal, paint: inside.paint.unwrap_or(s.paint), uv: inside.uv.unwrap_or(s.uv), tangent: sheet.axes[0].extend(1.) };
            Triangle { corners: t.map(corner), solid, piece: s.piece, cell }
        }));
    }
    let count = patches.len();
    out.extend(patches);
    count
}
/// The holes that are left in the pieces of closed solids, as outlines to fill. Where the borders
/// of more than two cells nearly touch, the faces between them may disagree about a sliver.
fn holes(triangles: &[Triangle], solids: &BTreeSet<u32>) -> Vec<(u32, u32, Vec<Vec3>)> {
    let mut edges: Vec<(u32, u32, [u32; 3], [u32; 3], bool)> = vec![];
    for t in triangles.iter().filter(|t| solids.contains(&t.solid)) {
        let p = t.corners.map(|c| bits(c.p));
        for k in 0..3 {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            if a != b {
                edges.push((t.solid, t.cell, a.min(b), a.max(b), a < b));
            }
        }
    }
    edges.sort_unstable();
    let mut missing: BTreeMap<(u32, u32), BTreeMap<[u32; 3], Vec<[u32; 3]>>> = BTreeMap::new();
    for same in edges.chunk_by(|x, y| (x.0, x.1, x.2, x.3) == (y.0, y.1, y.2, y.3)) {
        let (solid, cell, a, b, _) = same[0];
        let ahead = same.iter().filter(|e| e.4).count();
        let back = same.len() - ahead;
        // What fills the hole runs against what is there.
        let (from, to) = if ahead > back { (b, a) } else { (a, b) };
        for _ in 0..ahead.abs_diff(back) {
            missing.entry((solid, cell)).or_default().entry(from).or_default().push(to);
        }
    }
    let mut out = vec![];
    for ((solid, cell), mut next) in missing {
        while let Some((&start, _)) = next.first_key_value() {
            let mut path = vec![start];
            while let Some(to) = path.last().and_then(|at| next.get_mut(at)).and_then(Vec::pop) {
                let at = *path.last().unwrap();
                if next[&at].is_empty() {
                    next.remove(&at);
                }
                match path.iter().position(|p| *p == to) {
                    Some(k) => {
                        let ring: Vec<Vec3> = path.drain(k..).map(|p| Vec3::from_array(p.map(f32::from_bits))).collect();
                        if ring.len() > 2 {
                            out.push((solid, cell, ring));
                        }
                        path.push(to);
                    }
                    None => path.push(to),
                }
            }
        }
    }
    out
}
