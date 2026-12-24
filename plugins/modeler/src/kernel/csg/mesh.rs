//! Triangles as half edges: edge `3 * t + k` runs from corner `k` of triangle
//! `t` to the next. Also fills flat loops with well-shaped triangles.
use crate::kernel::solid::{WELD, edges};
use glam::{DVec2, DVec3};
use manifold_rust::{linalg::Vec2, polygon::triangulate_idx, types::PolyVert};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub type Loop = Vec<u32>;

pub fn next(h: usize) -> usize {
    if h % 3 == 2 { h - 2 } else { h + 1 }
}
pub fn start(triangles: &[[u32; 3]], h: usize) -> u32 {
    triangles[h / 3][h % 3]
}
pub fn find(root: &mut [u32], mut i: u32) -> u32 {
    while root[i as usize] != i {
        root[i as usize] = root[root[i as usize] as usize];
        i = root[i as usize];
    }
    i
}

/// The opposite of every half edge. None unless each edge has exactly two.
pub fn twins(triangles: &[[u32; 3]]) -> Option<Vec<u32>> {
    let all = edges(triangles);
    let mut out = vec![0; all.len()];
    if !all.len().is_multiple_of(2) {
        return None;
    }
    for pair in all.chunks(2) {
        let ((a, b, h), (c, d, g)) = (pair[0], pair[1]);
        if (a, b) != (c, d) || start(triangles, h as usize) == start(triangles, g as usize) {
            return None;
        }
        (out[h as usize], out[g as usize]) = (g, h);
    }
    // Four in a row would pass as two pairs.
    if all.chunks(2).zip(all.chunks(2).skip(1)).any(|(p, q)| (p[0].0, p[0].1) == (q[0].0, q[0].1)) {
        return None;
    }
    Some(out)
}
/// Half edges whose edge is not used exactly once in each direction.
pub fn unpaired(triangles: &[[u32; 3]]) -> Vec<usize> {
    let mut out = vec![];
    for group in edges(triangles).chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
        let ok = group.len() == 2 && start(triangles, group[0].2 as usize) != start(triangles, group[1].2 as usize);
        if !ok {
            out.extend(group.iter().map(|g| g.2 as usize));
        }
    }
    out
}

/// Triangulate a flat region from its border loops, which run
/// counter-clockwise around `normal` with holes the other way. None when the
/// loops cannot be filled without folding over.
pub fn fill(points: &[DVec3], loops: &[Loop], normal: DVec3) -> Option<Vec<[u32; 3]>> {
    let normal = normal.try_normalize()?;
    if loops.iter().any(|l| l.len() < 3) {
        return None;
    }
    // Triangles that only cover each other have no border and no area.
    if loops.is_empty() {
        return Some(vec![]);
    }
    let (u, v) = plane(normal);
    // A point where a loop touches itself appears twice, so number visits.
    let visits: Vec<u32> = loops.iter().flatten().copied().collect();
    let origin = points[visits[0] as usize];
    let flat: Vec<DVec2> = visits
        .iter()
        .map(|&i| points[i as usize] - origin)
        .map(|p| DVec2::new(p.dot(u), p.dot(v)))
        .collect();
    let mut i = 0;
    let polygons = loops
        .iter()
        .map(|l| {
            l.iter()
                .map(|_| {
                    i += 1;
                    let p = flat[i - 1];
                    PolyVert { pos: Vec2::new(p.x, p.y), idx: i as i32 - 1 }
                })
                .collect()
        })
        .collect();
    let mut out: Vec<[u32; 3]> =
        triangulate_idx(&polygons, -1., true).into_iter().map(|t| [t.x as u32, t.y as u32, t.z as u32]).collect();
    // Euler's count for a connected area with holes.
    if out.len() + 4 != visits.len() + 2 * loops.len() {
        return None;
    }
    delaunay(&flat, &mut out);
    let reach = flat.iter().map(|p| p.abs().max_element()).fold(0., f64::max);
    let twice = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| flat[i as usize]);
        (b - a).perp_dot(c - a)
    };
    if out.iter().any(|t| twice(t) < -1e-9 * reach) {
        return None;
    }
    Some(out.into_iter().map(|t| t.map(|i| visits[i as usize])).collect())
}
/// Two axes across `normal`, exact for planes that face along an axis.
pub fn plane(normal: DVec3) -> (DVec3, DVec3) {
    let b = crate::kernel::solid::basis(normal);
    (b.z_axis, b.x_axis)
}

/// Lawson's flips: turn an inner edge while the angles facing it add up to
/// more than half a turn. Ends at the triangulation with the widest narrow
/// angles, and gets rid of flat triangles wherever a flip can.
fn delaunay(flat: &[DVec2], triangles: &mut [[u32; 3]]) {
    let mut edge: HashMap<(u32, u32), u32> = HashMap::with_capacity(triangles.len() * 3);
    for (t, c) in triangles.iter().enumerate() {
        for k in 0..3 {
            edge.insert((c[k], c[(k + 1) % 3]), t as u32);
        }
    }
    let mut queue: Vec<(u32, u32)> =
        triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)]).filter(|(a, b)| a < b).collect();
    let mut budget = 40 * triangles.len() + 100;
    while let Some((a, b)) = queue.pop() {
        let (Some(&t), Some(&u)) = (edge.get(&(a, b)), edge.get(&(b, a))) else { continue };
        let far = |t: u32| triangles[t as usize].into_iter().find(|&i| i != a && i != b);
        let (Some(c), Some(d)) = (far(t), far(u)) else { continue };
        let [pa, pb, pc, pd] = [a, b, c, d].map(|i| flat[i as usize]);
        // Sine of the sum of the angles at c and d.
        let (ca, cb, da, db) = (pa - pc, pb - pc, pa - pd, pb - pd);
        let (cos_c, cos_d) = (ca.dot(cb), db.dot(da));
        let (sin_c, sin_d) = (ca.perp_dot(cb), db.perp_dot(da));
        let sum = sin_c * cos_d + cos_c * sin_d;
        let scale = (ca.length_squared() * cb.length_squared() * da.length_squared() * db.length_squared()).sqrt();
        if sum >= -1e-9 * scale || c == d || edge.contains_key(&(c, d)) || edge.contains_key(&(d, c)) {
            continue;
        }
        // Both new triangles must turn the right way.
        let (left, right) = ((pd - pc).perp_dot(pb - pc), (pc - pd).perp_dot(pa - pd));
        let thin = 1e-12 * (pc - pd).length_squared();
        if left <= thin || right <= thin || budget == 0 {
            continue;
        }
        budget -= 1;
        triangles[t as usize] = [c, d, b];
        triangles[u as usize] = [d, c, a];
        edge.remove(&(a, b));
        edge.remove(&(b, a));
        for i in [t, u] {
            let f = triangles[i as usize];
            for k in 0..3 {
                edge.insert((f[k], f[(k + 1) % 3]), i);
            }
        }
        queue.extend([(a, c), (c, b), (b, d), (d, a)].map(|(x, y)| (x.min(y), x.max(y))));
    }
}

/// Merge the ends of edges no longer than `tolerance` where that keeps the
/// mesh closed. The earlier point stays. `from` picks the triangles whose edges
/// count.
pub fn collapse(
    points: &[DVec3], triangles: &mut Vec<[u32; 3]>, face: &mut Vec<u32>, tolerance: f64, from: impl Fn(&[u32; 3]) -> bool,
) {
    loop {
        let short: BTreeSet<(u32, u32)> = triangles
            .iter()
            .filter(|t| from(t))
            .flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)])
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|&(a, b)| points[a as usize].distance(points[b as usize]) <= tolerance)
            .collect();
        if short.is_empty() {
            return;
        }
        let ends: BTreeSet<u32> = short.iter().flat_map(|&(a, b)| [a, b]).collect();
        let mut around: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for (t, c) in triangles.iter().enumerate() {
            for &i in c.iter().filter(|i| ends.contains(i)) {
                around.entry(i).or_default().push(t as u32);
            }
        }
        let ring = |i: u32| -> BTreeSet<u32> {
            around[&i].iter().flat_map(|&t| triangles[t as usize]).filter(|&j| j != i).collect()
        };
        // One edge at a time in each neighbourhood, so the rings stay true.
        let mut busy: BTreeSet<u32> = BTreeSet::new();
        let mut merge: BTreeMap<u32, u32> = BTreeMap::new();
        for (a, b) in short {
            let (ra, rb) = (ring(a), ring(b));
            if ra.intersection(&rb).count() != 2 || busy.contains(&a) || busy.contains(&b) {
                continue;
            }
            if ra.iter().chain(&rb).any(|i| merge.contains_key(i) || merge.values().any(|m| m == i)) {
                continue;
            }
            busy.extend(ra.iter().chain(&rb));
            merge.insert(b, a);
        }
        if merge.is_empty() {
            return;
        }
        let mut n = 0;
        for t in 0..triangles.len() {
            let c = triangles[t].map(|i| merge.get(&i).copied().unwrap_or(i));
            if c[0] != c[1] && c[1] != c[2] && c[2] != c[0] {
                (triangles[n], face[n]) = (c, face[t]);
                n += 1;
            }
        }
        triangles.truncate(n);
        face.truncate(n);
    }
}

/// Where a solid touches itself, one place has several points, and a pinched
/// face can join two of them by an edge without length. Merging them would use
/// some other edge twice. Instead the triangles around both become closed fans
/// with a point each, which removes the edge and keeps every triangle's shape.
pub fn part(points: &mut Vec<DVec3>, triangles: &mut Vec<[u32; 3]>, owner: &mut Vec<u32>, tolerance: f64) {
    for _ in 0..triangles.len() {
        let short = |&(a, b): &(u32, u32)| a < b && points[a as usize].distance(points[b as usize]) <= tolerance;
        let edges: BTreeSet<(u32, u32)> = triangles.iter().flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)]).filter(short).collect();
        let Some(((a, b), (mut gone, fans))) = edges.into_iter().find_map(|e| Some((e, fans(triangles, e)?))) else { return };
        for fan in fans {
            // Two triangles are the two sides of one, and cancel.
            if fan.len() == 2 {
                gone.extend(fan);
                continue;
            }
            // Something else may hang on the old points, so all get new ones.
            let own = points.len() as u32;
            points.push(points[a as usize]);
            for t in fan {
                triangles[t] = triangles[t].map(|i| if i == a || i == b { own } else { i });
            }
        }
        gone.sort_unstable_by(|a, b| b.cmp(a));
        for t in gone {
            triangles.remove(t);
            owner.remove(t);
        }
    }
}
/// Triangles around an edge without length, as fans that use no edge twice,
/// after the two triangles beside the edge. None when they do not go once
/// around it.
fn fans(triangles: &[[u32; 3]], (a, b): (u32, u32)) -> Option<(Vec<usize>, Vec<Vec<usize>>)> {
    let one = |i: u32| i == a || i == b;
    // For each neighbour of either end, the triangle after it and the next one.
    let mut from: BTreeMap<(u32, u32), (usize, u32)> = BTreeMap::new();
    let mut beside = vec![];
    for (t, c) in triangles.iter().enumerate() {
        let near = c.iter().filter(|i| one(**i)).count();
        if near == 2 {
            beside.push(t);
        } else if near == 1 {
            let k = c.iter().position(|i| one(*i))?;
            if from.insert((c[k], c[(k + 1) % 3]), (t, c[(k + 2) % 3])).is_some() {
                return None;
            }
        }
    }
    let [first, _] = beside[..] else { return None };
    // Walk around both points as if they were one, from beside the edge.
    let (mut hub, mut at) = (a, triangles[first].into_iter().find(|i| !one(*i))?);
    let (mut path, mut out): (Vec<(u32, usize)>, Vec<Vec<usize>>) = (vec![], vec![]);
    let mut seen = BTreeSet::new();
    loop {
        // Past a removed triangle the walk goes on around the other point.
        let &(t, to) = from.get(&(hub, at)).or_else(|| {
            hub = if hub == a { b } else { a };
            from.get(&(hub, at))
        })?;
        if !seen.insert(t) {
            break;
        }
        path.push((at, t));
        if let Some(k) = path.iter().position(|p| p.0 == to) {
            out.push(path.drain(k..).map(|p| p.1).collect());
        }
        at = to;
    }
    path.is_empty().then_some((beside, out))
}

/// Which triangles run along each directed edge, kept up to date while
/// triangles change. Few do, so only points where one did have a list of their
/// own, and the others share one that is never touched.
pub struct Edges {
    /// Where the edges that leave each point begin in `all`.
    from: Vec<u32>,
    /// The other end and the triangle.
    all: Vec<(u32, u32)>,
    /// Which of `changed` a point has, or none.
    slot: Vec<u32>,
    changed: Vec<Vec<(u32, u32)>>,
}
impl Edges {
    pub fn new(triangles: &[[u32; 3]]) -> Self {
        let most = triangles.iter().flatten().max().map_or(0, |&m| m as usize + 1);
        let mut from = vec![0; most + 1];
        for &a in triangles.iter().flatten() {
            from[a as usize + 1] += 1;
        }
        for i in 0..most {
            from[i + 1] += from[i];
        }
        let mut place = from.clone();
        let mut all = vec![(0, 0); triangles.len() * 3];
        for (t, i) in triangles.iter().zip(0..) {
            for (a, b) in Self::of(t) {
                all[place[a as usize] as usize] = (b, i);
                place[a as usize] += 1;
            }
        }
        Self { from, all, slot: vec![u32::MAX; most], changed: vec![] }
    }
    fn of(&[a, b, c]: &[u32; 3]) -> [(u32, u32); 3] {
        [(a, b), (b, c), (c, a)]
    }
    /// The edges that leave a point.
    fn leaving(&self, a: u32) -> &[(u32, u32)] {
        let a = a as usize;
        match self.slot.get(a) {
            Some(&u32::MAX) if a + 1 < self.from.len() => &self.all[self.from[a] as usize..self.from[a + 1] as usize],
            None | Some(&u32::MAX) => &[],
            Some(&k) => &self.changed[k as usize],
        }
    }
    fn along(&self, a: u32, b: u32) -> impl Iterator<Item = usize> {
        self.leaving(a).iter().filter(move |e| e.0 == b).map(|e| e.1 as usize)
    }
    /// The first triangle that runs from `a` to `b`.
    pub fn first(&self, a: u32, b: u32) -> Option<usize> {
        self.along(a, b).min()
    }
    /// The triangle that runs from `a` to `b`, if just one does.
    pub fn only(&self, a: u32, b: u32) -> Option<usize> {
        let mut found = self.along(a, b);
        found.next().filter(|_| found.next().is_none())
    }
    fn own(&mut self, a: u32) -> &mut Vec<(u32, u32)> {
        let i = a as usize;
        if i >= self.slot.len() {
            self.slot.resize(i + 1, u32::MAX);
        }
        if self.slot[i] == u32::MAX {
            let own = self.leaving(a).to_vec();
            self.slot[i] = self.changed.len() as u32;
            self.changed.push(own);
        }
        &mut self.changed[self.slot[i] as usize]
    }
    pub fn put(&mut self, triangles: &mut Vec<[u32; 3]>, i: usize, t: [u32; 3]) {
        if i < triangles.len() {
            for (a, b) in Self::of(&triangles[i]) {
                self.own(a).retain(|e| *e != (b, i as u32));
            }
            triangles[i] = t;
        } else {
            triangles.push(t);
        }
        for (a, b) in Self::of(&t) {
            self.own(a).push((b, i as u32));
        }
    }
}

/// Remove triangles without height. The middle corner lies on the long side,
/// so the neighbour there is divided at that corner and the shape stays. Where
/// the dividing edge is in use already, `force` adds a point instead.
pub fn absorb(points: &mut Vec<DVec3>, triangles: &mut Vec<[u32; 3]>, owner: &mut Vec<u32>, height: f64, force: bool) {
    // The long side of a triangle without height, and the corner on it.
    let flat = |points: &[DVec3], t: &[u32; 3]| {
        let at = |i: u32| points[i as usize];
        let k = (0..3).max_by(|&i, &j| {
            let long = |k: usize| at(t[k]).distance_squared(at(t[(k + 1) % 3]));
            long(i).total_cmp(&long(j))
        })?;
        let (a, b, middle) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        let along = (at(b) - at(a)).normalize_or_zero();
        ((at(middle) - at(a)).cross(along).length() <= height).then_some((a, b, middle))
    };
    // Only these can take a step, always the first one that is able to. Few
    // meshes have any.
    let mut thin: BTreeSet<usize> = (0..triangles.len()).filter(|&i| flat(points, &triangles[i]).is_some()).collect();
    if thin.is_empty() {
        return;
    }
    let mut edges = Edges::new(triangles);
    // Every step removes one, so this many are enough.
    for _ in 0..triangles.len() {
        let mut blocked = None;
        let step = thin.iter().find_map(|&i| {
            let (a, b, middle) = flat(points, &triangles[i])?;
            let j = edges.first(b, a)?;
            let far = triangles[j].into_iter().find(|&c| c != a && c != b)?;
            let joined = edges.first(middle, far).is_some() || edges.first(far, middle).is_some();
            if force && joined && far != middle && blocked.is_none() && points[a as usize].distance(points[b as usize]) > WELD {
                blocked = Some((i, j, [a, far, b, middle]));
            }
            (far != middle && !joined).then_some((i, j, [b, middle, far], [middle, a, far]))
        });
        let n = triangles.len();
        let changed = if let Some((i, j, first, second)) = step {
            owner[i] = owner[j];
            vec![(i, first), (j, second)]
        } else {
            // The new edge is there already, on another sheet. Four triangles
            // around a point inside the neighbour do without it.
            let Some((i, j, [a, far, b, middle])) = blocked else { return };
            let x = points.len() as u32;
            points.push([a, b, far].iter().map(|&k| points[k as usize]).sum::<DVec3>() / 3.);
            owner[i] = owner[j];
            owner.extend([owner[j]; 2]);
            vec![(i, [a, far, x]), (j, [far, b, x]), (n, [b, middle, x]), (n + 1, [middle, a, x])]
        };
        for (i, t) in changed {
            edges.put(triangles, i, t);
            if flat(points, &t).is_some() { thin.insert(i) } else { thin.remove(&i) };
        }
    }
}
