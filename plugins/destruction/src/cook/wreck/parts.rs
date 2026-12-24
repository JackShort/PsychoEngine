//! Puts what lies in one cell together into pieces, and finds what holds them.
use super::{Triangle, solids::root};
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug)]
pub(super) struct Part {
    pub lo: Vec3,
    pub hi: Vec3,
    /// Cubic metres of material, not of the space it encloses.
    pub volume: f32,
    /// Whether it stands on the ground.
    pub foot: bool,
    /// Whether it is part of the ground and never falls.
    pub lies: bool,
}
pub(super) struct Parts {
    /// The piece of each triangle.
    pub of: Vec<u32>,
    pub parts: Vec<Part>,
    /// Two pieces and the area in square metres where they meet, lowest piece first.
    pub joins: Vec<(u32, u32, f32)>,
}

/// Squares of a side about `size` on a triangle's surface.
fn dots(t: &[Vec3; 3], size: f32, mut visit: impl FnMut(Vec3)) {
    let (u, v) = (t[1] - t[0], t[2] - t[0]);
    let n = (u.length().max(v.length()).max((v - u).length()) / size).ceil().clamp(1., 64.) as u32;
    for i in 0..=n {
        for j in 0..=n - i {
            visit(t[0] + u * (i as f32 / n as f32) + v * (j as f32 / n as f32));
        }
    }
}

struct Atom {
    cell: u32,
    material: u16,
    area: f32,
    volume: f32,
    lo: Vec3,
    hi: Vec3,
}
/// `ground` is the first cell of what lies on the ground.
pub(super) fn gather(
    triangles: &[Triangle],
    closed: &[bool],
    piece_mat: &[u16],
    size: f32,
    base: f32,
    ground: u32,
) -> Parts {
    // What one solid leaves in one cell moves together.
    let mut number: HashMap<(u32, u32), u32> = HashMap::new();
    let mut atoms: Vec<Atom> = vec![];
    let mut of = Vec::with_capacity(triangles.len());
    let mut solids = vec![];
    for t in triangles {
        let next = atoms.len() as u32;
        let mat = piece_mat.get(t.piece as usize).copied().unwrap_or(0);
        let i = *number.entry((t.solid, t.cell)).or_insert(next);
        if i == next {
            atoms.push(Atom { cell: t.cell, material: mat, area: 0., volume: 0., lo: Vec3::MAX, hi: Vec3::MIN });
            solids.push(t.solid);
        }
        let a = &mut atoms[i as usize];
        let [p, q, r] = t.corners.map(|c| c.p);
        a.area += (q - p).cross(r - p).length() * 0.5;
        a.lo = a.lo.min(p.min(q).min(r));
        a.hi = a.hi.max(p.max(q).max(r));
        of.push(i);
    }
    let mut signed = vec![0f64; atoms.len()];
    for (t, &i) in triangles.iter().zip(&of) {
        // Measured from its own corner, so that large coordinates cancel.
        let o = atoms[i as usize].lo;
        let [p, q, r] = t.corners.map(|c| (c.p - o).as_dvec3());
        signed[i as usize] += p.dot(q.cross(r)) / 6.;
    }
    for ((a, v), &s) in atoms.iter_mut().zip(signed).zip(&solids) {
        let span = (a.hi - a.lo).max(Vec3::splat(0.02));
        // A sheet counts as a thin plate.
        a.volume = if closed[s as usize] { v.abs() as f32 } else { a.area * 0.06 }.min(span.element_product());
    }
    // Atoms meet where they share a cube. Two grids, half a cube apart, see what one border hides.
    let mut touch: HashMap<(u32, u32), f32> = HashMap::new();
    for shift in [0., 0.5] {
        let mut cubes: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
        for (t, &i) in triangles.iter().zip(&of) {
            dots(&t.corners.map(|c| c.p), size * 0.6, |p| {
                let list = cubes.entry((p / size + shift).floor().as_ivec3().to_array()).or_default();
                if !list.contains(&i) {
                    list.push(i);
                }
            });
        }
        for list in cubes.values() {
            for (k, &a) in list.iter().enumerate() {
                for &b in &list[k + 1..] {
                    *touch.entry((a.min(b), a.max(b))).or_default() += size * size * 0.5;
                }
            }
        }
    }
    let mut touch: Vec<((u32, u32), f32)> = touch.into_iter().collect();
    touch.sort_unstable_by_key(|e| e.0);
    // Within a cell, what touches and shares the same physical material is one piece.
    let mut parent: Vec<u32> = (0..atoms.len() as u32).collect();
    for &((a, b), _) in &touch {
        if atoms[a as usize].cell == atoms[b as usize].cell
            && atoms[a as usize].material == atoms[b as usize].material
        {
            let (x, y) = (root(&mut parent, a), root(&mut parent, b));
            parent[x.max(y) as usize] = x.min(y);
        }
    }
    let group: Vec<u32> = (0..atoms.len() as u32).map(|i| root(&mut parent, i)).collect();
    let mut weight: BTreeMap<u32, f32> = BTreeMap::new();
    let mut main: BTreeMap<(u32, u16), f32> = BTreeMap::new();
    for (a, &g) in atoms.iter().zip(&group) {
        *weight.entry(g).or_default() += a.volume + a.area * 0.01;
    }
    for (a, &g) in atoms.iter().zip(&group) {
        let m = main.entry((a.cell, a.material)).or_default();
        *m = m.max(weight[&g]);
    }
    let average = weight.values().sum::<f32>() / main.len().max(1) as f32;
    // A crumb that a border cut off goes with the neighbour it touches most (keeping distinct
    // materials such as glass windows or timber beams separate from heavier concrete walls).
    let mut own: BTreeSet<u32> = BTreeSet::new();
    let mut mat_avg: BTreeMap<u16, (f32, usize)> = BTreeMap::new();
    for (a, &g) in atoms.iter().zip(&group) {
        let e = mat_avg.entry(a.material).or_default();
        e.0 += weight[&g];
        e.1 += 1;
    }
    for (a, &g) in atoms.iter().zip(&group) {
        let w = weight[&g];
        let (sum, cnt) = mat_avg[&a.material];
        let local_avg = (sum / cnt.max(1) as f32).min(average);
        if w >= 0.3 * main[&(a.cell, a.material)] && w >= 0.12 * local_avg {
            own.insert(g);
        }
    }
    if own.is_empty() {
        own.extend(weight.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|e| *e.0));
    }
    let mut beside: BTreeMap<u32, BTreeMap<u32, f32>> = BTreeMap::new();
    for &((a, b), area) in &touch {
        let (x, y) = (group[a as usize], group[b as usize]);
        let lies = |g: u32| atoms[g as usize].cell >= ground;
        if x != y && lies(x) == lies(y) && atoms[x as usize].material == atoms[y as usize].material {
            *beside.entry(x).or_default().entry(y).or_default() += area;
            *beside.entry(y).or_default().entry(x).or_default() += area;
        }
    }
    let mut home: BTreeMap<u32, u32> = own.iter().map(|&g| (g, g)).collect();
    loop {
        // Crumbs of crumbs find their way in later rounds.
        let found: Vec<(u32, u32)> = weight
            .keys()
            .filter(|g| !home.contains_key(g))
            .filter_map(|g| {
                let near = beside.get(g)?.iter().filter(|e| home.contains_key(e.0)).max_by(|a, b| a.1.total_cmp(b.1))?;
                Some((*g, home[near.0]))
            })
            .collect();
        if found.is_empty() {
            break;
        }
        home.extend(found);
    }
    // What touches nothing stays with the nearest piece.
    let mut centre: BTreeMap<u32, (Vec3, Vec3)> = BTreeMap::new();
    for (a, &g) in atoms.iter().zip(&group) {
        let c = centre.entry(g).or_insert((Vec3::MAX, Vec3::MIN));
        *c = (c.0.min(a.lo), c.1.max(a.hi));
    }
    for &g in weight.keys() {
        if !home.contains_key(&g) {
            let c = (centre[&g].0 + centre[&g].1) * 0.5;
            let gap = |o: &u32| c.distance_squared(c.clamp(centre[o].0, centre[o].1));
            let other = |o: &u32| (atoms[*o as usize].cell >= ground) != (atoms[g as usize].cell >= ground);
            let near = *own.iter().min_by(|a, b| other(a).cmp(&other(b)).then(gap(a).total_cmp(&gap(b)))).unwrap();
            home.insert(g, near);
        }
    }
    let index: BTreeMap<u32, u32> = own.iter().enumerate().map(|(i, &g)| (g, i as u32)).collect();
    let part: Vec<u32> = group.iter().map(|g| index[&home[g]]).collect();
    let mut parts = vec![Part { lo: Vec3::MAX, hi: Vec3::MIN, volume: 0., foot: false, lies: false }; own.len()];
    for (a, &i) in atoms.iter().zip(&part) {
        let p = &mut parts[i as usize];
        p.lo = p.lo.min(a.lo);
        p.hi = p.hi.max(a.hi);
        p.volume += a.volume;
        p.lies |= a.cell >= ground;
    }
    for p in &mut parts {
        p.volume = p.volume.max(0.001);
        p.foot = p.lies || p.lo.y <= base;
    }
    let mut joins: BTreeMap<(u32, u32), f32> = BTreeMap::new();
    for ((a, b), area) in touch {
        let (x, y) = (part[a as usize], part[b as usize]);
        if x != y {
            *joins.entry((x.min(y), x.max(y))).or_default() += area;
        }
    }
    Parts {
        of: of.into_iter().map(|i| part[i as usize]).collect(),
        parts,
        joins: joins.into_iter().map(|((a, b), area)| (a, b, area)).collect(),
    }
}

/// Multi-level hierarchical clustering over connected pieces (UE Geometry Collection hierarchy).
/// Returns `(per_part_cluster_ids, join_levels, cluster_counts_per_level)`.
pub(super) fn cluster(
    parts: &[Part],
    joins: &[(u32, u32, f32)],
    pitch: f32,
    levels: u8,
    scale: f32,
) -> (Vec<Vec<u32>>, Vec<u8>, Vec<usize>) {
    let n = parts.len();
    if levels == 0 || n == 0 {
        return (vec![vec![]; n], vec![0; joins.len()], vec![]);
    }
    let mut adj: Vec<Vec<usize>> = vec![vec![]; n];
    for &(a, b, _) in joins {
        adj[a as usize].push(b as usize);
        adj[b as usize].push(a as usize);
    }
    let origin = parts.iter().fold(Vec3::MAX, |lo, p| lo.min(p.lo));
    let mut per_part = vec![vec![0u32; usize::from(levels)]; n];
    let mut counts = Vec::with_capacity(usize::from(levels));

    // Bottom-up connected spatial clustering: each level grows spatial bucket pitch by `scale`
    // and enforces graph connectivity inside every bucket so clusters are always contiguous chunks.
    for lvl in 0..usize::from(levels) {
        let step = (pitch * scale.powi(lvl as i32 + 1)).max(0.1);
        let bucket: Vec<[i32; 3]> = parts
            .iter()
            .map(|p| {
                let c = (p.lo + p.hi) * 0.5;
                let g = ((c - origin) / step).floor().as_ivec3();
                // Keep ground-lying pieces in their own layer so they never cluster with walls.
                [g.x, if p.lies { i32::MIN } else { g.y }, g.z]
            })
            .collect();
        let mut assigned = vec![u32::MAX; n];
        let mut next_id = 0u32;
        let mut queue = Vec::new();
        for start in 0..n {
            if assigned[start] != u32::MAX {
                continue;
            }
            let key = bucket[start];
            let prev_parent = if lvl > 0 { per_part[start][lvl - 1] } else { 0 };
            let cid = next_id;
            next_id += 1;
            assigned[start] = cid;
            queue.clear();
            queue.push(start);
            let mut cursor = 0;
            while let Some(u) = queue.get(cursor).copied() {
                cursor += 1;
                for &v in &adj[u] {
                    if assigned[v] != u32::MAX {
                        continue;
                    }
                    let same_child = lvl > 0 && per_part[v][lvl - 1] == prev_parent;
                    if bucket[v] == key || same_child {
                        assigned[v] = cid;
                        queue.push(v);
                    }
                }
            }
        }
        // Guarantee strict parent-child nesting: if any level-(lvl-1) cluster spanned two buckets,
        // unify all members of that child cluster to its lowest assigned parent ID.
        if lvl > 0 {
            let mut child_to_parent: BTreeMap<u32, u32> = BTreeMap::new();
            for i in 0..n {
                let child = per_part[i][lvl - 1];
                let p = assigned[i];
                child_to_parent.entry(child).and_modify(|e| *e = (*e).min(p)).or_insert(p);
            }
            let mut remap: BTreeMap<u32, u32> = BTreeMap::new();
            let mut compact = 0u32;
            for i in 0..n {
                let raw = child_to_parent[&per_part[i][lvl - 1]];
                let id = *remap.entry(raw).or_insert_with(|| {
                    let c = compact;
                    compact += 1;
                    c
                });
                assigned[i] = id;
            }
            next_id = compact;
        }
        for i in 0..n {
            per_part[i][lvl] = assigned[i];
        }
        counts.push(next_id as usize);
    }

    let join_levels: Vec<u8> = joins
        .iter()
        .map(|&(a, b, _)| {
            let (ca, cb) = (&per_part[a as usize], &per_part[b as usize]);
            for lvl in (0..usize::from(levels)).rev() {
                if ca[lvl] != cb[lvl] {
                    return (lvl + 1) as u8;
                }
            }
            0
        })
        .collect();
    (per_part, join_levels, counts)
}
