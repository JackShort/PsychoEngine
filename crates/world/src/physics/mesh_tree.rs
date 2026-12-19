//! A flat bounding volume hierarchy over the triangles of one mesh, in the
//! mesh's local frame. Every node covers one contiguous run of a single
//! triangle order, and a walk visits leaves in that order, so a cast picks
//! the same winner among equal hits however many nodes it skips. The build
//! splits at the median along the widest axis, with ties broken by index,
//! so it is the same on every platform. The largest accepted mesh has 15
//! levels, so the walk needs no allocation.
use super::super::geometry::Bounds;
use super::super::*;

/// Triangles per leaf.
const LEAF: usize = 8;
/// A walk holds at most one entry per level plus one. There are at most 15 levels.
const STACK: usize = 32;

#[derive(Debug)]
pub(in crate::physics) struct MeshTree {
    nodes: Vec<Node>,
    /// Triangle indices in leaf order.
    order: Vec<u32>,
    /// Greatest distance of a vertex from the local origin. A turning
    /// kinematic mesh moves no point further than its spin times this.
    pub radius: f64,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Bounds,
    /// A leaf holds order[first..first + count]. A branch has no count. Its
    /// first child follows it and its second child is at `first`.
    first: u32,
    count: u32,
}

impl MeshTree {
    pub fn new(vertices: &[[f32; 3]], triangles: &[[u16; 3]]) -> Self {
        let mut items = triangles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let [a, b, c] = t.map(|k| vec(vertices[usize::from(k)]));
                let bounds = Bounds {
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                };
                (i, bounds)
            })
            .collect::<Vec<_>>();
        let radius = vertices
            .iter()
            .map(|&v| vec(v).length_squared())
            .fold(0., f64::max)
            .sqrt();
        let mut tree = Self {
            nodes: Vec::with_capacity(2 * items.len().div_ceil(LEAF)),
            order: Vec::with_capacity(items.len()),
            radius,
        };
        tree.build(&mut items);
        tree
    }
    fn build(&mut self, items: &mut [(usize, Bounds)]) {
        let bounds = items.iter().fold(items[0].1, |b, (_, v)| b.union(*v));
        let at = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            first: 0,
            count: 0,
        });
        if items.len() <= LEAF {
            self.nodes[at].first = self.order.len() as u32;
            self.nodes[at].count = items.len() as u32;
            self.order.extend(items.iter().map(|&(i, _)| i as u32));
            return;
        }
        let span = bounds.max - bounds.min;
        let axis = if span.y > span.x && span.y > span.z {
            1
        } else if span.z > span.x {
            2
        } else {
            0
        };
        let key = |b: Bounds| b.min[axis] + b.max[axis];
        items.sort_unstable_by(|a, b| key(a.1).total_cmp(&key(b.1)).then(a.0.cmp(&b.0)));
        let (a, b) = items.split_at_mut(items.len() / 2);
        self.build(a);
        self.nodes[at].first = self.nodes.len() as u32;
        self.build(b);
    }
    pub fn bounds(&self) -> Bounds {
        self.nodes[0].bounds
    }
    /// Depth-first, first child first, entering only nodes that pass.
    pub fn walk(&self, mut enter: impl FnMut(Bounds) -> bool, visit: &mut impl FnMut(usize)) {
        let mut stack = [0u32; STACK];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth] as usize;
            let node = self.nodes[index];
            if !enter(node.bounds) {
                continue;
            }
            if node.count > 0 {
                let run = node.first as usize..(node.first + node.count) as usize;
                self.order[run].iter().for_each(|&i| visit(i as usize));
            } else {
                stack[depth] = node.first;
                stack[depth + 1] = index as u32 + 1;
                depth += 2;
            }
        }
    }
    /// Triangles of every leaf whose box meets a local box.
    pub fn visit(&self, bounds: Bounds, visit: &mut impl FnMut(usize)) {
        self.walk(|b| b.intersects(bounds), visit)
    }
    /// Triangle indices in leaf order, the order every walk keeps.
    #[cfg(test)]
    pub fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.order.iter().map(|&i| i as usize)
    }
    #[cfg(test)]
    pub fn depth(&self) -> usize {
        fn below(t: &MeshTree, i: usize) -> usize {
            let n = t.nodes[i];
            if n.count > 0 {
                1
            } else {
                1 + below(t, i + 1).max(below(t, n.first as usize))
            }
        }
        below(self, 0)
    }
}

/// The first fraction in [0, 1] at which a segment is inside a box.
pub(in crate::physics) fn slab(origin: V, travel: V, lo: V, hi: V) -> Option<f64> {
    let (mut enter, mut exit) = (0f64, 1f64);
    for i in 0..3 {
        if travel[i] == 0. {
            if origin[i] < lo[i] || origin[i] > hi[i] {
                return None;
            }
            continue;
        }
        // Division rather than a reciprocal: a subnormal component then
        // gives an infinite bound rather than an overflow and a NaN.
        let (a, b) = ((lo[i] - origin[i]) / travel[i], (hi[i] - origin[i]) / travel[i]);
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter > exit {
            return None;
        }
    }
    Some(enter)
}

#[cfg(test)]
#[path = "large_mesh_tests.rs"]
mod tests;
