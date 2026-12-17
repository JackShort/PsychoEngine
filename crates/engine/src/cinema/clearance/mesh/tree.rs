//! One object-space BVH per shared model. Distances and near-plane tests
//! are in world metres even under rotated and nonuniform instance scales.
use super::{Box3, DVec3, Plane, Sweep, face::Triangle, ray, sweep};
use glam::{DMat4, Vec3};

type Face = [Vec3; 3];
#[derive(Default)]
pub(super) struct Tree {
    faces: Vec<Face>,
    nodes: Vec<Node>,
    closed: bool,
}
struct Node {
    bounds: Box3,
    // In preorder, escape is the first node outside this subtree.
    escape: u32,
    first: u32,
    len: u32,
}
fn bounds(m: DMat4, local: Box3) -> Box3 {
    let p = m.transform_point3(local.center());
    let half = local.size() * 0.5;
    let radius = m.x_axis.truncate().abs() * half.x
        + m.y_axis.truncate().abs() * half.y
        + m.z_axis.truncate().abs() * half.z;
    Box3 {
        lo: p - radius,
        hi: p + radius,
    }
}

// A conservative topology check. Open walls and nonmanifold decorations
// still collide with surfaces, but never classify the entire room as solid.
fn closed(faces: &[Face]) -> bool {
    if faces.len() < 4 || faces.len() > 250_000 {
        return false;
    }
    let key = |v: Vec3| v.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
    let mut links = Vec::with_capacity(faces.len() * 3);
    for [p, q, r] in faces {
        for (a, b) in [(*p, *q), (*q, *r), (*r, *p)] {
            if a != b {
                let a = key(a);
                let b = key(b);
                links.push((a.min(b), a.max(b), a < b));
            }
        }
    }
    if links.len() % 2 != 0 {
        return false;
    }
    links.sort_unstable();
    let mut prior = None;
    for two in links.chunks_exact(2) {
        let (a, b, orientation) = two[0];
        if prior == Some((a, b)) || two[1] != (a, b, !orientation) {
            return false;
        }
        prior = Some((a, b));
    }
    true
}

impl Tree {
    pub fn build(faces: Vec<Face>) -> Self {
        let closed = closed(&faces);
        let mut nodes = Vec::new();
        let mut tree = Self {
            faces,
            nodes: vec![],
            closed,
        };
        Self::append(&mut nodes, 0, &mut tree.faces);
        tree.nodes = nodes;
        tree
    }

    fn append(nodes: &mut Vec<Node>, first: usize, faces: &mut [Face]) {
        let mut edges = Box3::empty();
        let mut centers = Box3::empty();
        for f in faces.iter() {
            for p in f {
                edges.add(p.as_dvec3());
            }
            centers.add((f[0] + f[1] + f[2]).as_dvec3());
        }
        let id = nodes.len();
        nodes.push(Node {
            bounds: edges,
            escape: 0,
            first: first as u32,
            len: 0,
        });
        if faces.len() <= 8 {
            nodes[id].len = faces.len() as u32;
        } else {
            let axis = centers.size().max_position();
            let mid = faces.len() / 2;
            let split = |v: &Face| v[0][axis] + v[1][axis] + v[2][axis];
            faces.select_nth_unstable_by(mid, |a, b| split(a).total_cmp(&split(b)));
            let (l, r) = faces.split_at_mut(mid);
            Self::append(nodes, first, l);
            Self::append(nodes, first + mid, r);
        }
        nodes[id].escape = nodes.len() as u32;
    }
    pub fn len(&self) -> usize {
        self.faces.len()
    }
    pub fn solid(&self) -> bool {
        self.closed
    }
    fn leaf(&self, n: &Node) -> &[Face] {
        &self.faces[n.first as usize..(n.first + n.len) as usize]
    }
    fn local(face: &Face) -> Triangle {
        Triangle(face.map(|p| p.as_dvec3()))
    }

    fn interior(&self, point: DVec3) -> bool {
        let bb = self.nodes[0].bounds;
        if !self.closed || point.cmplt(bb.lo).any() || point.cmpgt(bb.hi).any() {
            return false;
        }
        let span = bb.size().length().max(1.) * 2.;
        // A ray through an edge or a vertex is not counted twice.
        'sample: for axis in [
            DVec3::new(1., 0.417269, 0.633229),
            DVec3::new(-0.563001, 1., 0.113917),
            DVec3::new(0.066707, -0.326925, 1.),
        ] {
            let end = point + axis * span;
            let mut winding = 0_i32;
            let mut i = 0;
            while i < self.nodes.len() {
                let node = &self.nodes[i];
                if ray(point, end, node.bounds).is_none() {
                    i = node.escape as usize;
                    continue;
                }
                i += 1;
                for f in self.leaf(node) {
                    let tri = Self::local(f);
                    if let Some((_, edge)) = tri.hit(point, end, false) {
                        if edge {
                            continue 'sample;
                        }
                        let [a, b, c] = tri.0;
                        winding += if (b - a).cross(c - a).dot(axis) > 0. {
                            1
                        } else {
                            -1
                        };
                    }
                }
            }
            return winding != 0;
        }
        false
    }

    // A camera arm needs first contact only. Reject each inflated node by slab
    // distance before the existing two-sided world-space triangle sweep.
    pub fn contact(
        &self,
        world: DMat4,
        a: DVec3,
        b: DVec3,
        r: f64,
        mut best: f64,
        budget: &mut usize,
    ) -> anyhow::Result<f64> {
        let mut i = 0;
        while i < self.nodes.len() && best > 0. {
            let node = &self.nodes[i];
            *budget = budget.checked_sub(1 + node.len as usize).ok_or_else(|| {
                anyhow::anyhow!("Camera arm geometry budget exceeded, supply fewer samples")
            })?;
            let mut bb = bounds(world, node.bounds);
            bb.lo -= DVec3::splat(r + 1e-8);
            bb.hi += DVec3::splat(r + 1e-8);
            if ray(a, b, bb).is_none_or(|entry| entry > best) {
                i = node.escape as usize;
                continue;
            }
            if i == 0 && self.closed && self.interior(world.inverse().transform_point3(a)) {
                return Ok(0.);
            }
            i += 1;
            for f in self.leaf(node) {
                let tri = Triangle(f.map(|p| world.transform_point3(p.as_dvec3())));
                best = best.min(tri.sweep(a, b, r).contact);
            }
        }
        Ok(best)
    }

    pub fn cast(&self, world: DMat4, a: DVec3, b: DVec3, stop: f64) -> Option<f64> {
        let inverse = world.inverse();
        let a = inverse.transform_point3(a);
        let b = inverse.transform_point3(b);
        ray(a, b, self.nodes[0].bounds)?;
        if self.interior(a) {
            return Some(0.);
        }
        let mut hit = stop;
        let mut i = 0;
        while i < self.nodes.len() {
            let node = &self.nodes[i];
            if ray(a, b, node.bounds).is_none_or(|t| t > hit) {
                i = node.escape as usize;
                continue;
            }
            i += 1;
            for f in self.leaf(node) {
                if let Some((t, _)) = Self::local(f).hit(a, b, true) {
                    hit = hit.min(t);
                }
            }
        }
        (hit < stop).then_some(hit)
    }

    pub fn measure(
        &self,
        world: DMat4,
        start: DVec3,
        end: DVec3,
        near: &Plane,
        r: f64,
    ) -> (Sweep, bool) {
        let mut best = Sweep::empty();
        let mut penetrates = false;
        if self.closed {
            let inverse = world.inverse();
            if self.interior(inverse.transform_point3(start)) {
                best.enter(0., -r)
            }
            penetrates = self.interior(inverse.transform_point3(near.center));
        }
        let mut i = 0;
        while i < self.nodes.len() {
            let node = &self.nodes[i];
            let bound = bounds(world, node.bounds);
            let possibly_through = !penetrates && near.intersects(bound);
            let lower = sweep(start, end, bound, bound, r);
            let possibly_nearer = lower.clearance < best.clearance || lower.contact < best.contact;
            if !possibly_through && !possibly_nearer {
                i = node.escape as usize;
                continue;
            }
            i += 1;
            for f in self.leaf(node) {
                let tri = Triangle(f.map(|p| world.transform_point3(p.as_dvec3())));
                if possibly_through && tri.intersects(near) {
                    penetrates = true;
                }
                if possibly_nearer {
                    let s = tri.sweep(start, end, r);
                    if s.clearance < best.clearance || s.clearance == best.clearance && s.t < best.t
                    {
                        best.clearance = s.clearance;
                        best.t = s.t;
                    }
                    best.contact = best.contact.min(s.contact);
                }
            }
        }
        (best, penetrates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_mesh_and_nonuniform_world_scale() {
        let mut faces = vec![];
        for d in [Vec3::X, Vec3::Y, Vec3::Z] {
            for n in [-d, d] {
                let x = if n.x.abs() > 0. { Vec3::Y } else { Vec3::X };
                let y = n.cross(x);
                faces.push([n - x - y, n + x - y, n + x + y]);
                faces.push([n - x - y, n + x + y, n - x + y]);
            }
        }
        let closed = Tree::build(faces.clone());
        assert!(closed.solid() && closed.interior(DVec3::ZERO));
        let world = DMat4::from_scale_rotation_translation(
            DVec3::new(0.15, 3., 0.4),
            glam::DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
            DVec3::new(5., 0., 0.),
        );
        let end = DVec3::new(5., 0., 0.);
        let start = end + DVec3::Z * 3.;
        let mut near = Plane {
            center: end,
            right: DVec3::X * 0.08,
            up: DVec3::Y * 0.1,
        };
        let (approach, hit) = closed.measure(world, start, end, &near, 0.05);
        assert!(hit);
        assert!((approach.contact - 2.8 / 3.).abs() < 1e-8);
        assert!((closed.cast(world, start, end, 1.).unwrap() - 0.95).abs() < 1e-8);
        near.center = start;
        assert!(!closed.measure(world, start, start, &near, 0.05).1);
        let (trapped, _) = closed.measure(world, end, start, &near, 0.);
        assert_eq!(trapped.contact, 0.);
        faces.drain(..2);
        let open = Tree::build(faces);
        assert!(!open.solid() && !open.interior(DVec3::ZERO));
        assert_eq!(open.cast(world, start, end, 1.), None);
    }
}
