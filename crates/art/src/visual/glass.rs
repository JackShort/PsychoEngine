//! How deep glass is. The bounds of a piece say little: the panes of a
//! lantern, or the walls of a bottle, are one piece with a room of air in it.
use super::ModelVertex;
use super::skin::Tree;
use crate::Vec3;

/// Rays along each axis. Their median ignores rims and small knobs.
const RAYS: usize = 15;

/// For the faces that look along X, Y and Z: how far it is through the glass
/// behind them, and how large they are together, in the piece's own units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Depth([[f32; 2]; 3]);

impl Depth {
    /// `None` without a face to start from.
    pub fn measure(vertices: &[ModelVertex], indices: &[u32]) -> Option<Self> {
        let mut faces: [Vec<(Vec3, Vec3, f32)>; 3] = Default::default();
        let mut triangles = vec![];
        let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
        for t in indices.chunks_exact(3) {
            let v = [vertices.get(t[0] as usize)?, vertices.get(t[1] as usize)?, vertices.get(t[2] as usize)?];
            let p = v.map(|v| Vec3::from_array(v.pos));
            let across = (p[1] - p[0]).cross(p[2] - p[0]);
            let area = across.length() * 0.5;
            if !(area > 0. && area.is_finite()) {
                continue;
            }
            // The winding may face either way. The normals face outward.
            let outward = v.iter().map(|v| Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32)).sum::<Vec3>();
            let normal = across.normalize() * if across.dot(outward) < 0. { -1. } else { 1. };
            let size = normal.abs();
            let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
            faces[axis].push(((p[0] + p[1] + p[2]) / 3., normal, area));
            for p in p {
                lo = lo.min(p);
                hi = hi.max(p);
            }
            triangles.push(p);
        }
        if triangles.is_empty() {
            return None;
        }
        let tree = Tree::new(triangles);
        let far = (hi - lo).length() * 1.01;
        Some(Self(std::array::from_fn(|axis| {
            let area = faces[axis].iter().map(|f| f.2).sum::<f32>();
            let mut depths = Vec::with_capacity(RAYS);
            let (mut passed, mut next) = (0., 0);
            for &(from, normal, size) in &faces[axis] {
                passed += size;
                while next < RAYS && (next as f32 + 0.5) / RAYS as f32 * area <= passed {
                    let depth = tree.nearest(from, -normal, far * 1e-5, far);
                    // A sheet without a back has no depth of its own.
                    depths.push(if depth < far { depth } else { 0. });
                    next += 1;
                }
            }
            depths.sort_by(f32::total_cmp);
            [depths.get(depths.len() / 2).copied().unwrap_or(0.), area]
        })))
    }
    /// Depth behind the largest faces of a piece drawn at this scale.
    pub fn at(&self, scale: Vec3) -> f32 {
        let seen = |axis: usize| self.0[axis][1] * scale[(axis + 1) % 3] * scale[(axis + 2) % 3];
        let axis = if seen(0) >= seen(1) && seen(0) >= seen(2) { 0 } else if seen(1) >= seen(2) { 1 } else { 2 };
        self.0[axis][0] * scale[axis]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vec2;

    fn add(vertices: &mut Vec<ModelVertex>, indices: &mut Vec<u32>, middle: Vec3, half: Vec3, out: f32) {
        for axis in 0..3 {
            for side in [-1f32, 1.] {
                let (mut normal, mut across, mut up) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
                normal[axis] = side;
                across[(axis + 1) % 3] = side;
                up[(axis + 2) % 3] = 1.;
                let v = vertices.len() as u32;
                for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                    vertices.push(ModelVertex::new(middle + (normal + across * a + up * b) * half, normal * out, vec2(0., 0.)));
                }
                indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
            }
        }
    }
    fn depth(boxes: &[(Vec3, Vec3, f32)], scale: Vec3) -> f32 {
        let (mut vertices, mut indices) = (vec![], vec![]);
        for &(middle, half, out) in boxes {
            add(&mut vertices, &mut indices, middle, half, out);
        }
        Depth::measure(&vertices, &indices).unwrap().at(scale)
    }
    fn near(found: f32, right: f32) {
        assert!((found / right - 1.).abs() < 0.02, "{found} instead of {right}");
    }
    #[test]
    fn a_lantern_is_as_deep_as_one_pane() {
        let wide = Vec3::new(0.08, 0.12, 0.0015);
        let deep = Vec3::new(0.0015, 0.12, 0.08);
        let panes = [(Vec3::Z * 0.09, wide, 1.), (Vec3::Z * -0.09, wide, 1.), (Vec3::X * 0.09, deep, 1.), (Vec3::X * -0.09, deep, 1.)];
        near(depth(&panes, Vec3::ONE), 0.003);
        near(depth(&panes, Vec3::splat(2.)), 0.006);
    }
    #[test]
    fn a_hollow_box_is_as_deep_as_its_wall_and_a_solid_one_as_its_width() {
        let shell = [(Vec3::ZERO, Vec3::splat(0.1), 1.), (Vec3::ZERO, Vec3::splat(0.096), -1.)];
        near(depth(&shell, Vec3::ONE), 0.004);
        near(depth(&[(Vec3::ZERO, Vec3::splat(0.1), 1.)], Vec3::ONE), 0.2);
    }
    #[test]
    fn a_unit_box_stretched_into_a_window_is_as_deep_as_the_window() {
        near(depth(&[(Vec3::ZERO, Vec3::splat(0.5), 1.)], Vec3::new(2., 1.5, 0.02)), 0.02);
    }
    #[test]
    fn a_ball_is_as_deep_as_it_is_wide_and_a_bare_sheet_has_no_depth() {
        let (rows, turns) = (24u32, 48u32);
        let point = |i: u32, k: u32| {
            let (a, b) = (std::f32::consts::PI * i as f32 / rows as f32, std::f32::consts::TAU * k as f32 / turns as f32);
            Vec3::new(a.sin() * b.cos(), a.cos(), a.sin() * b.sin())
        };
        let vertices: Vec<_> = (0..=rows).flat_map(|i| (0..=turns).map(move |k| point(i, k))).map(|p| ModelVertex::new(p * 0.05, p, vec2(0., 0.))).collect();
        let indices: Vec<_> = (0..rows).flat_map(|i| (0..turns).map(move |k| i * (turns + 1) + k)).flat_map(|v| [v, v + 1, v + turns + 1, v + 1, v + turns + 2, v + turns + 1]).collect();
        near(Depth::measure(&vertices, &indices).unwrap().at(Vec3::ONE), 0.1);
        let sheet: Vec<_> = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| ModelVertex::new(Vec3::new(x, y, 0.), Vec3::Z, vec2(0., 0.))).into();
        assert_eq!(Depth::measure(&sheet, &[0, 1, 2, 0, 2, 3]).unwrap().at(Vec3::ONE), 0.);
        assert_eq!(Depth::measure(&sheet, &[]), None);
    }
}
