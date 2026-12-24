//! A convex space cut down by one plane after another.
//!
//! Every face is a polygon that shares its corners with its neighbours. A plane
//! shortens the polygons it passes through and closes the gap with one more, so
//! a cut costs one look at every corner (Sutherland and Hodgman 1974, "Reentrant
//! Polygon Clipping").
use super::mesh;
use crate::kernel::solid::{Solid, WELD};
use glam::DVec3;
use std::collections::{HashMap, HashSet};

pub struct Convex {
    points: Vec<DVec3>,
    /// Corners in use.
    live: Vec<u32>,
    /// Corners in turn, and the surface.
    faces: Vec<(Vec<u32>, u32)>,
}
/// What a cut leaves.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Left {
    Some,
    Nothing,
    /// Rounding tore the faces apart, so there is no answer.
    Unclear,
}
impl Convex {
    pub fn new(solid: &Solid) -> Self {
        Self {
            points: solid.points.clone(),
            live: (0..solid.points.len() as u32).collect(),
            faces: solid.triangles.iter().zip(&solid.owner).map(|(t, &o)| (t.to_vec(), o)).collect(),
        }
    }

    /// Keep what lies behind the plane through `at`. The new face gets `owner`.
    pub fn cut(&mut self, at: DVec3, normal: DVec3, owner: u32) -> Left {
        let mut ahead = vec![0.; self.points.len()];
        let (mut front, mut behind) = (false, false);
        for &i in &self.live {
            let d = (self.points[i as usize] - at).dot(normal);
            (front, behind) = (front | (d > WELD), behind | (d < -WELD));
            // Corners in the plane stay as they are.
            ahead[i as usize] = if d.abs() > WELD { d } else { 0. };
        }
        if !front || !behind {
            return if behind { Left::Some } else { Left::Nothing };
        }
        // The corner where each edge passes through.
        let mut through: HashMap<(u32, u32), u32> = HashMap::new();
        let mut faces = Vec::with_capacity(self.faces.len() + 1);
        // Edges in the plane, each beside one face that stays.
        let mut rim: HashSet<(u32, u32)> = HashSet::new();
        let old = ahead.len() as u32;
        for (face, o) in std::mem::take(&mut self.faces) {
            if face.iter().all(|&i| ahead[i as usize] >= 0.) {
                continue;
            }
            let mut kept = Vec::with_capacity(face.len() + 1);
            for (k, &a) in face.iter().enumerate() {
                let b = face[(k + 1) % face.len()];
                let (p, q) = (ahead[a as usize], ahead[b as usize]);
                if p <= 0. {
                    kept.push(a);
                }
                if p * q < 0. {
                    let points = &mut self.points;
                    kept.push(*through.entry((a.min(b), a.max(b))).or_insert_with(|| {
                        // From the same end for both faces.
                        let (a, b) = (a.min(b) as usize, a.max(b) as usize);
                        points.push(points[a].lerp(points[b], ahead[a] / (ahead[a] - ahead[b])));
                        points.len() as u32 - 1
                    }));
                }
            }
            let level = |i: u32| i >= old || ahead[i as usize] == 0.;
            for (k, &a) in kept.iter().enumerate() {
                let b = kept[(k + 1) % kept.len()];
                // An edge between two faces that stay is no part of the rim.
                if level(a) && level(b) && !rim.remove(&(a, b)) {
                    rim.insert((b, a));
                }
            }
            faces.push((kept, o));
        }
        let after: HashMap<u32, u32> = rim.iter().copied().collect();
        let Some(&first) = after.keys().min() else { return Left::Unclear };
        let mut cap = vec![first];
        while let Some(&next) = cap.last().and_then(|i| after.get(i)).filter(|&&i| i != first && cap.len() <= rim.len()) {
            cap.push(next);
        }
        if cap.len() != rim.len() || cap.len() < 3 {
            return Left::Unclear;
        }
        faces.push((cap, owner));
        self.faces = faces;
        self.live.retain(|&i| ahead[i as usize] <= 0.);
        self.live.extend(old..self.points.len() as u32);
        Left::Some
    }

    /// The same surfaces as the solid it began with. None when a face has no
    /// clear shape.
    pub fn solid(self, like: &Solid) -> Option<Solid> {
        let mut out = Solid { points: self.points, surfaces: like.surfaces.clone(), ..Solid::default() };
        for (face, owner) in self.faces {
            if let [a, b, c] = face[..] {
                out.triangle([a, b, c], owner);
                continue;
            }
            let o = out.points[face[0] as usize];
            let at = |i: usize| out.points[face[i % face.len()] as usize] - o;
            let normal = (0..face.len()).map(|i| at(i).cross(at(i + 1))).sum::<DVec3>();
            for t in mesh::fill(&out.points, &[face], normal)? {
                out.triangle(t, owner);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::cuboid, *};

    #[test]
    fn planes_cut_a_box_down_to_a_ball() {
        let block = cuboid([-1.; 3], [1.; 3]);
        let mut ball = Convex::new(&block);
        // Points spread evenly over a sphere, by the golden angle.
        let n = 700;
        for i in 0..n {
            let y = 1. - (f64::from(i) + 0.5) * 2. / f64::from(n);
            let (s, c) = libm::sincos(f64::from(i) * 2.399_963_229_728_653);
            let up = DVec3::new(c * libm::sqrt(1. - y * y), y, s * libm::sqrt(1. - y * y));
            assert_eq!(ball.cut(up * 0.5, up, 2), Left::Some);
        }
        let ball = ball.solid(&block).unwrap();
        assert!(ball.closure().is_closed() && ball.owner.iter().all(|&o| o == 2));
        let volume = 4. / 3. * std::f64::consts::PI * 0.125;
        assert!((1. ..1.02).contains(&(ball.volume() / volume)), "{}", ball.volume() / volume);
        assert_eq!(ball.shells().len(), 1);
    }
    #[test]
    fn a_plane_through_corners_uses_them() {
        let block = cuboid([0.; 3], [1.; 3]);
        let mut half = Convex::new(&block);
        assert_eq!(half.cut(DVec3::new(1., 0., 0.), DVec3::new(1., 0., 1.).normalize(), 0), Left::Some);
        assert_eq!(half.cut(DVec3::splat(5.), DVec3::Y, 0), Left::Some);
        let solid = Convex { points: half.points.clone(), live: vec![], faces: half.faces.clone() }.solid(&block).unwrap();
        assert!(solid.closure().is_closed() && (solid.volume() - 0.5).abs() < 1e-12);
        let apart = |i: usize| half.points[..i].iter().all(|p| p.distance(half.points[i]) > 0.1);
        assert!((1..half.points.len()).all(apart), "{:?}", half.points);
        assert_eq!(half.cut(DVec3::ZERO, DVec3::Y, 0), Left::Nothing);
    }
}
