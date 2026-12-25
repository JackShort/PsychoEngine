//! How much a loose piece of surface is missed: the furthest any of its points
//! is from everything else that is still there.
use crate::kernel::check::tri::{self, Tri};
use glam::DVec3;

const LEAF: usize = 4;
/// Points asked for each piece.
const ASKED: usize = 96;

struct Node {
    lo: DVec3,
    hi: DVec3,
    /// The first slot of a leaf, or the second child. The first child follows
    /// its parent.
    first: u32,
    count: u32,
}
pub struct Rest {
    nodes: Vec<Node>,
    faces: Vec<(Tri, u32)>,
    points: Vec<Vec<DVec3>>,
    looks: Vec<Look>,
}
/// What a shell looks like: what its material looks like and how wide it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub material: u32,
    pub width: f64,
}
impl Rest {
    /// The triangles of each shell.
    pub fn new(shells: &[Vec<Tri>], looks: Vec<Look>) -> Self {
        let mut faces: Vec<(Tri, u32)> = shells.iter().zip(0..).flat_map(|(s, k)| s.iter().map(move |t| (*t, k))).collect();
        let points = shells.iter().map(|s| asked(s)).collect();
        let mut nodes = vec![];
        let n = faces.len();
        if n > 0 {
            split(&mut nodes, &mut faces, 0, n);
        }
        Self { nodes, faces, points, looks }
    }
    /// Metres by which the surface is off once this shell is gone too. Where
    /// something of another material shows instead, the spot is as wide as the
    /// shell was, or as far as the material is from there.
    pub fn reach(&self, shell: u32, gone: &[bool]) -> f64 {
        let own = self.looks[shell as usize];
        let of = |material: Option<u32>| self.points[shell as usize].iter().map(|&p| self.nearest(p, shell, gone, material)).fold(0., f64::max);
        of(None).max(of(Some(own.material)).min(own.width))
    }
    fn nearest(&self, p: DVec3, without: u32, gone: &[bool], material: Option<u32>) -> f64 {
        let mut best = f64::INFINITY;
        let far = |n: &Node| (p.clamp(n.lo, n.hi)).distance_squared(p);
        let mut open = vec![0usize];
        while let Some(i) = open.pop() {
            let n = &self.nodes[i];
            if far(n) >= best {
                continue;
            }
            if n.count > 0 {
                for (t, k) in &self.faces[n.first as usize..(n.first + n.count) as usize] {
                    if *k != without && !gone[*k as usize] && material.is_none_or(|m| self.looks[*k as usize].material == m) {
                        best = best.min(tri::closest(p, *t).0.distance_squared(p));
                    }
                }
                continue;
            }
            let (a, b) = (i + 1, n.first as usize);
            let (near, late) = if far(&self.nodes[a]) < far(&self.nodes[b]) { (a, b) } else { (b, a) };
            open.push(late);
            open.push(near);
        }
        best.sqrt()
    }
}
/// Corners, and places inside, evenly by area: all corners of a floor may lie
/// against walls.
fn asked(shell: &[Tri]) -> Vec<DVec3> {
    let step = (shell.len() * 3 / ASKED).max(1);
    let mut out: Vec<DVec3> = shell.iter().flatten().step_by(if step.is_multiple_of(3) { step + 1 } else { step }).copied().collect();
    let area = |t: &Tri| (t[1] - t[0]).cross(t[2] - t[0]).length();
    let every = shell.iter().map(area).sum::<f64>() / ASKED as f64;
    let mut sum = every / 2.;
    for t in shell {
        sum += area(t);
        let count = if every > 0. { (sum / every).floor().min(ASKED as f64) } else { 0. };
        sum -= count * every;
        // Halton's sequence for two sides, folded into the triangle.
        for i in 1..=count as u32 {
            let (mut u, mut v) = (halton(i, 2), halton(i, 3));
            if u + v > 1. {
                (u, v) = (1. - u, 1. - v);
            }
            out.push(t[0] + (t[1] - t[0]) * u + (t[2] - t[0]) * v);
        }
    }
    out
}
fn halton(mut i: u32, base: u32) -> f64 {
    let (mut f, mut out) = (1., 0.);
    while i > 0 {
        f /= f64::from(base);
        out += f * f64::from(i % base);
        i /= base;
    }
    out
}
fn split(nodes: &mut Vec<Node>, faces: &mut [(Tri, u32)], from: usize, to: usize) {
    let own = &mut faces[from..to];
    let of = |f: &(Tri, u32)| (f.0[0].min(f.0[1]).min(f.0[2]), f.0[0].max(f.0[1]).max(f.0[2]));
    let (lo, hi) = own.iter().map(of).fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    let at = nodes.len();
    nodes.push(Node { lo, hi, first: from as u32, count: (to - from) as u32 });
    if to - from <= LEAF {
        return;
    }
    let size = hi - lo;
    let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
    let middle = own.len() / 2;
    let key = |f: &(Tri, u32)| f.0[0][axis] + f.0[1][axis] + f.0[2][axis];
    own.select_nth_unstable_by(middle, |a, b| key(a).total_cmp(&key(b)));
    nodes[at].count = 0;
    split(nodes, faces, from, from + middle);
    nodes[at].first = nodes.len() as u32;
    split(nodes, faces, from + middle, to);
}
