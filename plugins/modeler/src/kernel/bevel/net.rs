//! The network of borders between smooth patches. Borders join into runs that
//! end at nodes, and a run is either being beveled or left alone.
use crate::kernel::{
    edges::{CREASE, Chain},
    fault::{Fault, Result},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use std::f64::consts::PI;
use std::collections::{HashMap, HashSet};

pub const NONE: u32 = u32::MAX;

pub struct Patch {
    pub triangles: Vec<u32>,
    /// Coplanar faces of several surfaces, as where two cuts share a floor.
    pub mixed: bool,
    /// The shared normal when every triangle lies in one plane.
    pub flat: Option<DVec3>,
    /// Closed walks along its border, with the patch on the left.
    pub loops: Vec<Vec<Visit>>,
}
/// One run as a patch border passes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visit {
    pub run: usize,
    /// The patch is on the run's left.
    pub forward: bool,
}

/// Consecutive borders between two patches.
pub struct Run {
    /// Half edges in order. Each lies in the patch on the left.
    pub edges: Vec<u32>,
    pub picked: bool,
    pub closed: bool,
    pub convex: bool,
    /// Patches on the left and right.
    pub sides: [usize; 2],
    /// Nodes at the start and the end. None for a closed run.
    pub nodes: [Option<usize>; 2],
}

/// A run leaving a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spoke {
    pub run: usize,
    /// 0 when the run starts here, 1 when it ends here.
    pub end: usize,
    /// The border half edge that leaves the node.
    pub edge: u32,
}
/// A point where a beveled run ends or several runs meet.
pub struct Node {
    pub vertex: u32,
    /// Clockwise seen from outside.
    pub spokes: Vec<Spoke>,
    /// The patch between each spoke and the next, and the angle it spans.
    pub sectors: Vec<(usize, f64)>,
}

pub struct Net {
    pub solid: Solid,
    pub twin: Vec<u32>,
    /// One half edge that leaves each vertex.
    pub leaving: Vec<u32>,
    pub border: Vec<bool>,
    /// The patch of each triangle.
    pub patch: Vec<u32>,
    pub patches: Vec<Patch>,
    pub runs: Vec<Run>,
    pub nodes: Vec<Node>,
}

pub fn next(e: u32) -> u32 {
    if e % 3 == 2 { e - 2 } else { e + 1 }
}
pub fn previous(e: u32) -> u32 {
    if e.is_multiple_of(3) { e + 2 } else { e - 1 }
}

impl Net {
    pub fn from(&self, e: u32) -> u32 {
        self.solid.triangles[e as usize / 3][e as usize % 3]
    }
    pub fn to(&self, e: u32) -> u32 {
        self.from(next(e))
    }
    pub fn at(&self, vertex: u32) -> DVec3 {
        self.solid.points[vertex as usize]
    }
    /// The vector along a half edge.
    pub fn along(&self, e: u32) -> DVec3 {
        self.at(self.to(e)) - self.at(self.from(e))
    }
    /// Halfway between the normals on both sides of an edge.
    pub fn outward(&self, e: u32) -> DVec3 {
        [e, self.twin[e as usize]].map(|h| self.solid.normal(h as usize / 3)).iter().sum::<DVec3>().normalize_or_zero()
    }
    /// Edges where two faces meet at less than 53 degrees.
    pub fn knives(&self) -> Vec<[DVec3; 2]> {
        let turn = |e: u32| self.solid.normal(e as usize / 3).dot(self.solid.normal(self.twin[e as usize] as usize / 3));
        let sharp = (0..self.twin.len() as u32).filter(|&e| e < self.twin[e as usize] && turn(e) < -0.6);
        sharp.map(|e| [self.at(self.from(e)), self.at(self.to(e))]).collect()
    }
    pub fn patch_of(&self, e: u32) -> usize {
        self.patch[e as usize / 3] as usize
    }
    /// The border that follows `e` around its patch, and the triangles between.
    pub fn follow(&self, e: u32) -> (u32, Vec<u32>) {
        let mut at = next(e);
        let mut fan = vec![at / 3];
        while !self.border[at as usize] {
            at = next(self.twin[at as usize]);
            fan.push(at / 3);
        }
        (at, fan)
    }
    /// The angle a triangle spans at a vertex.
    pub fn angle(&self, triangle: u32, vertex: u32) -> f64 {
        let t = self.solid.triangles[triangle as usize];
        let k = t.iter().position(|&i| i == vertex).unwrap_or(0);
        let [a, b, c] = [0, 1, 2].map(|i| self.at(t[(k + i) % 3]));
        (b - a).cross(c - a).length().atan2((b - a).dot(c - a))
    }

    pub fn new(solid: &Solid, chains: &[Chain]) -> Result<Self> {
        let mut solid = solid.clone();
        let twin = twins(&solid)?;
        separate(&mut solid, &twin);
        let count = solid.triangles.len();
        let mut picked = vec![false; count * 3];
        // Chains name points of the solid before corners were separated, so
        // match on triangles instead.
        for e in chains.iter().flat_map(|c| &c.edges) {
            let hit = (e.left < count as u32).then(|| (0..3).map(|k| e.left * 3 + k).find(|&h| twin[h as usize] / 3 == e.right)).flatten();
            let Some(h) = hit else {
                return Err(Fault::new("stale_edges", "A chosen edge does not belong to this solid.")
                    .fix("select the edges again after the last change to the solid"));
            };
            picked[h as usize] = true;
            picked[twin[h as usize] as usize] = true;
        }
        let normal: Vec<DVec3> = (0..count).map(|t| solid.normal(t)).collect();
        let border: Vec<bool> = (0..count * 3)
            .map(|h| {
                let (a, b) = (h / 3, twin[h] as usize / 3);
                let (o, p) = (solid.owner[a], solid.owner[b]);
                let sharp = || normal[a].cross(normal[b]).length().atan2(normal[a].dot(normal[b])) >= CREASE;
                let flush = || {
                    [o, p].iter().all(|&s| solid.surfaces[s as usize].kind == SurfaceKind::Flat)
                        && normal[a].cross(normal[b]).length() < 1e-7
                        && normal[a].dot(normal[b]) > 0.
                };
                picked[h] || (o != p && !flush()) || (solid.surfaces[o as usize].kind == SurfaceKind::Free && sharp())
            })
            .collect();
        let mut leaving = vec![NONE; solid.points.len()];
        for h in (0..count * 3).rev() {
            leaving[solid.triangles[h / 3][h % 3] as usize] = h as u32;
        }
        let mut net = Self { solid, twin, leaving, border, patch: vec![NONE; count], patches: vec![], runs: vec![], nodes: vec![] };
        net.find_patches(&normal);
        net.find_runs(&picked);
        net.find_loops();
        Ok(net)
    }

    fn find_patches(&mut self, normal: &[DVec3]) {
        let size = self.solid.bounds().map_or(1., |b| b.size().length());
        for seed in 0..self.patch.len() {
            if self.patch[seed] != NONE {
                continue;
            }
            let id = self.patches.len() as u32;
            self.patch[seed] = id;
            let mut list = vec![seed as u32];
            let mut i = 0;
            while i < list.len() {
                for h in list[i] * 3..list[i] * 3 + 3 {
                    let other = self.twin[h as usize] / 3;
                    if !self.border[h as usize] && self.patch[other as usize] == NONE {
                        self.patch[other as usize] = id;
                        list.push(other);
                    }
                }
                i += 1;
            }
            list.sort_unstable();
            // The largest triangle has the most reliable normal.
            let big = list.iter().copied().max_by(|&a, &b| {
                let size = |t: u32| self.solid.cross(t as usize).length_squared();
                size(a).total_cmp(&size(b)).then(b.cmp(&a))
            });
            let n = normal[big.unwrap_or(seed as u32) as usize];
            let o = self.solid.corners(seed)[0];
            let level = list.iter().all(|&t| {
                self.solid.corners(t as usize).iter().all(|p| (*p - o).dot(n).abs() < 1e-8 + size * 1e-10)
                    && normal[t as usize].dot(n) > -0.5
            });
            let mixed = list.iter().any(|&t| self.solid.owner[t as usize] != self.solid.owner[seed]);
            self.patches.push(Patch { triangles: list, mixed, flat: level.then_some(n), loops: vec![] });
        }
    }

    fn find_runs(&mut self, picked: &[bool]) {
        let total = self.border.len() as u32;
        // Spokes around every border vertex, in turn.
        let mut around: HashMap<u32, Vec<u32>> = HashMap::new();
        for h in 0..total {
            let v = self.from(h);
            if !self.border[h as usize] || around.contains_key(&v) {
                continue;
            }
            let mut list = vec![h];
            loop {
                let (n, _) = self.follow(self.twin[list[list.len() - 1] as usize]);
                if n == h {
                    break;
                }
                list.push(n);
            }
            around.insert(v, list);
        }
        let stops = |v: u32| {
            let list = &around[&v];
            list.len() != 2 || picked[list[0] as usize] != picked[list[1] as usize]
        };
        let mut used = vec![false; total as usize];
        let mut node: HashMap<u32, usize> = HashMap::new();
        for loops in [false, true] {
            for h in 0..total {
                if !self.border[h as usize] || used[h as usize] || (!loops && !stops(self.from(h))) {
                    continue;
                }
                let mut edges = vec![];
                let mut at = h;
                let closed = loop {
                    used[at as usize] = true;
                    used[self.twin[at as usize] as usize] = true;
                    edges.push(at);
                    let v = self.to(at);
                    if stops(v) {
                        break false;
                    }
                    let list = &around[&v];
                    at = if list[0] == self.twin[at as usize] { list[1] } else { list[0] };
                    if at == h {
                        break true;
                    }
                };
                let last = edges[edges.len() - 1];
                let run = self.runs.len();
                let mut nodes = [None; 2];
                if !closed {
                    for (end, v, e) in [(0, self.from(h), h), (1, self.to(last), self.twin[last as usize])] {
                        let id = *node.entry(v).or_insert_with(|| {
                            self.nodes.push(Node { vertex: v, spokes: vec![], sectors: vec![] });
                            self.nodes.len() - 1
                        });
                        nodes[end] = Some(id);
                        self.nodes[id].spokes.push(Spoke { run, end, edge: e });
                    }
                }
                let middle = edges[edges.len() / 2];
                let (l, r) = (middle as usize / 3, self.twin[middle as usize] as usize / 3);
                let convex = self.solid.cross(l).cross(self.solid.cross(r)).dot(self.along(middle)) > 0.;
                let sides = [middle, self.twin[middle as usize]].map(|e| self.patch_of(e));
                self.runs.push(Run { edges, picked: picked[h as usize], closed, convex, sides, nodes });
            }
        }
        for i in 0..self.nodes.len() {
            let order = &around[&self.nodes[i].vertex];
            let mut spokes: Vec<Spoke> = self.nodes[i].spokes.clone();
            spokes.sort_by_key(|s| order.iter().position(|&e| e == s.edge));
            let sectors = spokes
                .iter()
                .map(|s| {
                    let incoming = self.twin[s.edge as usize];
                    let (_, fan) = self.follow(incoming);
                    (self.patch_of(incoming), fan.iter().map(|&t| self.angle(t, self.nodes[i].vertex)).sum())
                })
                .collect();
            self.nodes[i].spokes = spokes;
            self.nodes[i].sectors = sectors;
        }
    }

    fn find_loops(&mut self) {
        let mut visit: HashMap<u32, Visit> = HashMap::new();
        for (run, r) in self.runs.iter().enumerate() {
            visit.insert(r.edges[0], Visit { run, forward: true });
            visit.insert(self.twin[r.edges[r.edges.len() - 1] as usize], Visit { run, forward: false });
        }
        let mut starts: Vec<u32> = visit.keys().copied().collect();
        starts.sort_unstable();
        let mut used = HashSet::new();
        for start in starts {
            if !used.insert(start) {
                continue;
            }
            let mut list = vec![];
            let mut at = start;
            loop {
                let v = visit[&at];
                list.push(v);
                let r = &self.runs[v.run];
                if r.closed {
                    break;
                }
                let last = if v.forward { r.edges[r.edges.len() - 1] } else { self.twin[r.edges[0] as usize] };
                at = self.follow(last).0;
                if at == start {
                    break;
                }
                used.insert(at);
            }
            let p = self.patch_of(start);
            self.patches[p].loops.push(list);
        }
    }

    /// Whether a spoke has no room beside a stronger bevel at its corner: the
    /// edge next to it stays sharp and the one after that is beveled.
    pub fn beaten(&self, node: usize, k: usize) -> bool {
        let node = &self.nodes[node];
        let n = node.spokes.len();
        if n < 3 {
            return false;
        }
        let picked = |k: usize| self.runs[node.spokes[k % n].run].picked;
        let angle = |k: usize| node.sectors[k % n].1;
        // Each neighbour with the sector before and after it, and the next one.
        let beside = [(k + 1, k, k + 1, k + 2), (k + n - 1, k + n - 1, k + n - 2, k + n - 2)];
        picked(k)
            && beside.iter().any(|&(other, near, far, beyond)| {
                !picked(other) && angle(near) >= PI * 1.17 && picked(beyond) && beyond % n != k && angle(far) < PI * 0.83
            })
    }
    /// Which sector of its node a visit starts in, for a run with nodes. The
    /// sector lies between the visit before it and this one.
    pub fn sector_before(&self, v: Visit) -> Option<(usize, usize)> {
        let run = &self.runs[v.run];
        let end = usize::from(!v.forward);
        let node = run.nodes[end]?;
        let list = &self.nodes[node].spokes;
        let k = list.iter().position(|s| s.run == v.run && s.end == end)?;
        Some((node, (k + list.len() - 1) % list.len()))
    }
    /// The surfaces on both sides of a run, halfway along.
    pub fn owners(&self, run: usize) -> [&Surface; 2] {
        let r = &self.runs[run];
        let e = r.edges[r.edges.len() / 2];
        [e, self.twin[e as usize]].map(|h| &self.solid.surfaces[self.solid.owner[h as usize / 3] as usize])
    }
    /// Names for messages.
    pub fn label(&self, run: usize) -> String {
        let [a, b] = self.owners(run).map(|s| s.name.as_str());
        format!("{a} / {b}")
    }
}

fn twins(solid: &Solid) -> Result<Vec<u32>> {
    let mut at: HashMap<(u32, u32), u32> = HashMap::with_capacity(solid.triangles.len() * 3);
    let mut clash = false;
    for (i, t) in solid.triangles.iter().enumerate() {
        for k in 0..3 {
            clash |= at.insert((t[k], t[(k + 1) % 3]), (i * 3 + k) as u32).is_some();
        }
    }
    let twin: Vec<u32> = solid
        .triangles
        .iter()
        .flat_map(|t| (0..3).map(|k| at.get(&(t[(k + 1) % 3], t[k])).copied().unwrap_or(NONE)))
        .collect();
    if clash || twin.contains(&NONE) {
        return Err(Fault::new("open_solid", "Only a closed solid can be beveled. This one has holes or shared edges.")
            .fix("build it from closed shapes with union and cut"));
    }
    Ok(twin)
}

/// Give every sheet of triangles that only touches others at a point its own
/// copy of that point.
fn separate(solid: &mut Solid, twin: &[u32]) {
    let mut seen = vec![false; twin.len()];
    let mut taken = vec![false; solid.points.len()];
    for h in 0..twin.len() as u32 {
        if seen[h as usize] {
            continue;
        }
        let v = solid.triangles[h as usize / 3][h as usize % 3];
        let id = if std::mem::replace(&mut taken[v as usize], true) { solid.point(solid.points[v as usize]) } else { v };
        let mut at = h;
        loop {
            seen[at as usize] = true;
            solid.triangles[at as usize / 3][at as usize % 3] = id;
            at = next(twin[at as usize]);
            if at == h {
                break;
            }
        }
    }
}
