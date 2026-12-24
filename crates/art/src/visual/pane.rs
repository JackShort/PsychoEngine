//! Thin panes of glass. Both broad sides of one get the same light, so the
//! side toward the eye can draw what the two add up to. That holds where a view
//! ray enters through one broad side and leaves through the other. To tell, the
//! shader has to know where on the pane it is, so a pane is a piece with two
//! flat rectangles across one axis. Anything in doubt is drawn as a solid.
use super::ModelVertex;
use crate::{Mat4, Vec2, Vec3, vec2};

/// Metres between the sides. The light at the far side of thicker glass is not
/// that of the near one.
const DEEPEST: f32 = 0.05;
/// How many times wider than deep.
const WIDER: f32 = 12.;
/// The rim's share of the surface.
const RIM: f32 = 0.12;
/// Triangles a mesh may have before it is left a solid unseen.
const MOST: usize = 20_000;
/// Vertex normals along the axis of a pane mark its broad sides. The shader
/// draws the line at this cosine (`PANE_SIDE` in main.wgsl).
const SIDE: f32 = 0.9;

/// The broad sides that a closed mesh has across X, Y and Z. A unit box has all
/// three, and its scale decides whether one pair makes it a pane.
#[derive(Clone, Debug, PartialEq)]
pub struct Panes([Option<Sides>; 3]);
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sides {
    middle: Vec3,
    /// The rectangle along the two axes that follow this one in X, Y, Z, X.
    half: Vec2,
    /// From one side to the other.
    depth: f32,
    /// Area of the rest of the mesh as seen along X, Y and Z.
    rim: Vec3,
}
/// A pane where it stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    /// The axis of the piece that it is thin along.
    pub axis: usize,
    pub middle: Vec3,
    /// The rectangle of its broad sides along the next two axes.
    pub half: Vec2,
    /// Metres between them.
    pub depth: f32,
}

impl Panes {
    /// `None` when the mesh is no pane at any scale.
    pub fn find(vertices: &[ModelVertex], indices: &[u32]) -> Option<Self> {
        if indices.is_empty() || indices.len() / 3 > MOST {
            return None;
        }
        let corners = indices.iter().map(|&i| vertices.get(i as usize)).collect::<Option<Vec<_>>>()?;
        // A colour that changes would differ between the sides.
        if corners.iter().any(|v| v.color != corners[0].color) {
            return None;
        }
        let faces: Vec<_> = corners.chunks_exact(3).map(|t| [0, 1, 2].map(|k| Vec3::from_array(t[k].pos))).collect();
        if !crate::trace::closed(&faces) {
            return None;
        }
        let normals: Vec<_> = corners.iter().map(|v| Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or_zero()).collect();
        let sides = [0, 1, 2].map(|axis| Sides::find(&faces, &normals, axis));
        sides.iter().any(Option::is_some).then_some(Self(sides))
    }
    /// The pane that the mesh is where `place` puts it.
    pub fn at(&self, place: &Mat4) -> Option<Pane> {
        let axes = [place.x_axis, place.y_axis, place.z_axis].map(|a| a.truncate());
        let scale = Vec3::from_array(axes.map(Vec3::length));
        if !(scale.min_element() > 0. && scale.is_finite()) {
            return None;
        }
        let [x, y, z] = [0, 1, 2].map(|i| axes[i] / scale[i]);
        if x.dot(y).abs().max(y.dot(z).abs()).max(z.dot(x).abs()) > 1e-3 {
            return None;
        }
        (0..3).find_map(|axis| {
            let s = self.0[axis]?;
            let across = vec2(scale[(axis + 1) % 3], scale[(axis + 2) % 3]);
            let (size, depth) = (s.half * 2. * across, s.depth * scale[axis]);
            // Areas grow with the scale of the two axes that they span.
            let rim = (0..3).map(|k| s.rim[k] * scale[(k + 1) % 3] * scale[(k + 2) % 3]).sum::<f32>();
            let fits = depth <= DEEPEST && size.min_element() >= depth * WIDER && rim <= RIM * (rim + 2. * size.x * size.y);
            fits.then_some(Pane { axis, middle: s.middle, half: s.half, depth })
        })
    }
}
impl Pane {
    /// Scale and offset that take a point's place along the next two axes to
    /// -1 and 1 at the ends of the rectangle.
    pub fn frame(&self) -> [f32; 4] {
        let middle = vec2(self.middle[(self.axis + 1) % 3], self.middle[(self.axis + 2) % 3]);
        let (scale, offset) = (self.half.recip(), -middle / self.half);
        [scale.x, scale.y, offset.x, offset.y]
    }
    /// Metres from a point to the pane, whose piece stands at `place`.
    pub fn distance(&self, place: &Mat4, from: Vec3) -> f32 {
        let scale = Vec3::new(place.x_axis.truncate().length(), place.y_axis.truncate().length(), place.z_axis.truncate().length());
        let away = (place.inverse().transform_point3(from) - self.middle).abs() * scale;
        let (a, b) = ((self.axis + 1) % 3, (self.axis + 2) % 3);
        let out = Vec3::new(away[self.axis] - self.depth * 0.5, away[a] - self.half.x * scale[a], away[b] - self.half.y * scale[b]);
        out.max(Vec3::ZERO).length()
    }
}
impl Sides {
    fn find(faces: &[[Vec3; 3]], normals: &[Vec3], axis: usize) -> Option<Self> {
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let (lo, hi) = faces.iter().flatten().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[axis]), hi.max(p[axis])));
        let depth = hi - lo;
        // The rectangle and the area of the lower and the upper side.
        let mut found = [(Vec2::MAX, Vec2::MIN, 0f32); 2];
        let mut rim = Vec3::ZERO;
        for (p, normals) in faces.iter().zip(normals.chunks_exact(3)) {
            let area = (p[1] - p[0]).cross(p[2] - p[0]) * 0.5;
            let side = |up: usize| {
                let (plane, sign) = if up == 1 { (hi, 1.) } else { (lo, -1.) };
                p.iter().all(|p| (p[axis] - plane).abs() <= depth * 1e-3) && normals.iter().all(|n| n[axis] * sign > 0.995)
            };
            if let Some(up) = [0, 1].into_iter().find(|&up| side(up)) {
                let (from, to, sum) = &mut found[up];
                for p in p {
                    *from = from.min(vec2(p[a], p[b]));
                    *to = to.max(vec2(p[a], p[b]));
                }
                *sum += area[axis].abs();
            } else if normals.iter().any(|n| n[axis].abs() >= SIDE - 0.05) {
                // Bent, or something else that faces the same way.
                return None;
            } else {
                rim += area.abs();
            }
        }
        let [(from, to, area), (from2, to2, area2)] = found;
        let size = to - from;
        let whole = size.x * size.y;
        let same = (from - from2).abs().max((to - to2).abs()).max_element() <= size.max_element() * 1e-3;
        let mut middle = Vec3::splat((lo + hi) * 0.5);
        [middle[a], middle[b]] = ((from + to) * 0.5).to_array();
        let full = |area: f32| (area / whole - 1.).abs() < 2e-3;
        (depth > 0. && whole > 0. && same && full(area) && full(area2)).then_some(Self { middle, half: size * 0.5, depth, rim })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vec2;
    use glam::Quat;

    #[derive(Default, Clone)]
    struct Mesh(Vec<ModelVertex>, Vec<u32>);
    impl Mesh {
        fn face(&mut self, at: [Vec3; 4], normal: Vec3) {
            let v = self.0.len() as u32;
            self.0.extend(at.map(|p| ModelVertex::new(p, normal, vec2(0., 0.))));
            self.1.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
        }
        /// `out` is -1 for a room of air inside glass.
        fn block(mut self, middle: Vec3, half: Vec3, out: f32) -> Self {
            for axis in 0..3 {
                for side in [-1f32, 1.] {
                    let (mut normal, mut across, mut up) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
                    normal[axis] = side;
                    across[(axis + 1) % 3] = side * out;
                    up[(axis + 2) % 3] = 1.;
                    let corner = |a: f32, b: f32| middle + (normal + across * a + up * b) * half;
                    self.face([corner(-1., -1.), corner(1., -1.), corner(1., 1.), corner(-1., 1.)], normal * out);
                }
            }
            self
        }
        /// A pane of strips along X, `rise` higher in the middle than at its ends.
        fn bent(rise: f32, half: Vec3) -> Self {
            let mut m = Self::default();
            let strips = 16;
            let at = |k: i32, y: f32, z: f32| {
                let x = k as f32 / strips as f32 * 2. - 1.;
                Vec3::new(x * half.x, y * half.y, z * half.z + rise * (1. - x * x))
            };
            for k in 0..strips {
                for z in [-1f32, 1.] {
                    let (a, b) = if z > 0. { (k, k + 1) } else { (k + 1, k) };
                    let p = [at(a, -1., z), at(b, -1., z), at(b, 1., z), at(a, 1., z)];
                    m.face(p, (p[1] - p[0]).cross(p[2] - p[0]).normalize());
                }
                for y in [-1f32, 1.] {
                    let (a, b) = if y < 0. { (k, k + 1) } else { (k + 1, k) };
                    m.face([at(b, y, -1.), at(b, y, 1.), at(a, y, 1.), at(a, y, -1.)], Vec3::Y * y);
                }
            }
            for (k, x) in [(0, -1f32), (strips, 1.)] {
                let (a, b) = if x > 0. { (-1., 1.) } else { (1., -1.) };
                m.face([at(k, a, -1.), at(k, b, -1.), at(k, b, 1.), at(k, a, 1.)], Vec3::X * x);
            }
            m
        }
        fn turned(mut self, turn: Quat) -> Self {
            for v in &mut self.0 {
                let normal = Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32) / 127.;
                *v = ModelVertex::new(turn * Vec3::from_array(v.pos), turn * normal, vec2(0., 0.));
            }
            self
        }
        fn at(&self, scale: Vec3) -> Option<Pane> {
            Panes::find(&self.0, &self.1)?.at(&Mat4::from_scale(scale))
        }
    }
    fn block(half: Vec3) -> Mesh {
        Mesh::default().block(Vec3::ZERO, half, 1.)
    }
    const PANE: Vec3 = Vec3::new(0.6, 0.9, 0.003);

    #[test]
    fn a_box_is_a_pane_when_it_is_thin_where_it_stands() {
        let found = block(PANE).at(Vec3::ONE).unwrap();
        assert_eq!((found.axis, found.middle, found.half, found.depth), (2, Vec3::ZERO, vec2(0.6, 0.9), 0.006));
        let aside = Mesh::default().block(Vec3::new(1., 2., 3.), PANE, 1.).at(Vec3::ONE).unwrap();
        let [x, y, dx, dy] = aside.frame();
        assert!((1.6 * x + dx - 1.).abs() < 1e-4 && (1.1 * y + dy + 1.).abs() < 1e-4);
        // The unit box that a scene stretches into a window, or leaves a block.
        let unit = block(Vec3::splat(0.5));
        for (scale, axis) in [(Vec3::new(5., 3., 0.03), 2), (Vec3::new(0.03, 3., 5.), 0), (Vec3::new(3., 0.03, 5.), 1)] {
            let found = unit.at(scale).unwrap();
            assert_eq!((found.axis, found.half), (axis, Vec2::splat(0.5)));
            assert!((found.depth - 0.03).abs() < 1e-6);
        }
        assert_eq!(unit.at(Vec3::ONE), None);
        assert_eq!(unit.at(Vec3::new(1.28, 2.1, 0.26)), None, "a thick flat block");
        assert_eq!(unit.at(Vec3::new(0.2, 2., 0.03)), None, "a narrow bar");
        assert_eq!(unit.at(Vec3::new(0., 2., 0.03)), None, "nothing");
        assert_eq!(block(PANE).at(Vec3::splat(10.)), None, "too deep in metres");
    }
    #[test]
    fn a_sheet_with_one_side_or_a_hole_in_its_rim_is_no_pane() {
        let pane = block(PANE);
        for faces in [1, 5] {
            assert_eq!(Panes::find(&pane.0, &pane.1[..faces * 6]), None);
        }
        assert_eq!(Panes::find(&pane.0, &[]), None);
        assert_eq!(Panes::find(&pane.0, &[0, 1, 99]), None);
    }
    #[test]
    fn a_pane_that_is_bent_even_slightly_stays_a_solid() {
        assert!(Mesh::bent(0., PANE).at(Vec3::ONE).is_some());
        for rise in [0.0005, 0.01, 0.2] {
            assert_eq!(Mesh::bent(rise, PANE).at(Vec3::ONE), None, "{rise}");
        }
    }
    #[test]
    fn a_piece_with_more_than_one_pane_or_room_in_it_stays_a_solid() {
        let wide = Vec3::new(0.083, 0.115, 0.0015);
        let deep = Vec3::new(0.0015, 0.115, 0.083);
        let two = |by: Vec3| block(wide).block(by, wide, 1.).at(Vec3::ONE);
        assert_eq!(two(Vec3::Z * 0.02), None, "behind each other");
        assert_eq!(two(Vec3::X * 0.2), None, "beside each other");
        let lantern = block(wide).block(Vec3::Z * 0.2, wide, 1.).block(Vec3::new(0.09, 0., 0.1), deep, 1.).block(Vec3::new(-0.09, 0., 0.1), deep, 1.);
        assert_eq!(lantern.at(Vec3::ONE), None);
        assert_eq!(block(Vec3::splat(0.1)).block(Vec3::ZERO, Vec3::splat(0.096), -1.).at(Vec3::ONE), None, "the walls of a box");
        let gap = block(Vec3::new(0.6, 0.9, 0.01)).block(Vec3::ZERO, Vec3::new(0.59, 0.89, 0.006), -1.);
        assert_eq!(gap.at(Vec3::ONE), None, "air between two panes");
    }
    #[test]
    fn a_pane_may_turn_but_not_stand_askew_in_its_piece() {
        let pane = Panes::find(&block(PANE).0, &block(PANE).1).unwrap();
        let turn = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.3);
        assert!(pane.at(&(Mat4::from_quat(turn) * Mat4::from_scale(Vec3::new(1., 2., 1.)))).is_some());
        let sheared = Mat4::from_rotation_y(0.4) * Mat4::from_scale(Vec3::new(1., 2., 1.)) * Mat4::from_rotation_z(0.4);
        assert_eq!(pane.at(&sheared), None);
        assert_eq!(block(PANE).turned(turn).at(Vec3::ONE), None);
    }
    #[test]
    fn a_ball_is_no_pane() {
        let (rows, turns) = (24u32, 48u32);
        let point = |i: u32, k: u32| {
            let (a, b) = (std::f32::consts::PI * i as f32 / rows as f32, std::f32::consts::TAU * (k % turns) as f32 / turns as f32);
            Vec3::new(a.sin() * b.cos(), a.cos(), a.sin() * b.sin())
        };
        let vertices: Vec<_> = (0..=rows).flat_map(|i| (0..=turns).map(move |k| point(i, k))).map(|p| ModelVertex::new(p * 0.05, p, vec2(0., 0.))).collect();
        let indices: Vec<_> = (0..rows).flat_map(|i| (0..turns).map(move |k| i * (turns + 1) + k)).flat_map(|v| [v, v + 1, v + turns + 1, v + 1, v + turns + 2, v + turns + 1]).collect();
        assert_eq!(Panes::find(&vertices, &indices), None);
    }
    #[test]
    fn the_distance_to_a_pane_is_that_to_its_nearest_side() {
        let place = Mat4::from_translation(Vec3::X * 3.) * Mat4::from_scale(Vec3::splat(2.));
        let pane = Panes::find(&block(PANE).0, &block(PANE).1).unwrap().at(&place).unwrap();
        let near = |p: Vec3, d: f32| assert!((pane.distance(&place, p) - d).abs() < 1e-3, "{p}: {}", pane.distance(&place, p));
        near(Vec3::new(3., 0., 1.006), 1.);
        near(Vec3::new(3., 0., 0.), 0.);
        near(Vec3::new(6.2, 0., 0.), 2.);
    }
}
