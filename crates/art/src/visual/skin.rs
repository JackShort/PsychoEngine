//! Light under skin: one reflectance profile, used three ways.
//!
//! The profile is Burley's normalized diffusion (Christensen and Burley
//! 2015). Up close the player filters diffuse light on screen with it. Where
//! its reach is under a pixel the surface shader uses [`wrap`], the same
//! profile integrated over a sphere of the local curvature. Thin parts pass
//! light by [`through`], the share of the profile beyond their thickness.
//!
//! Lengths are metres. `shaders/main.wgsl` and `shaders/skin.wgsl` in the
//! player hold the same constants and formulas. A test there compares them.
use super::ModelVertex;
use glam::Vec3;

/// Shape parameter `d` of the profile for red, green and blue at a
/// scattering weight of one. The ratios follow the measured skin profile of
/// d'Eon and Luebke (2007): each `d` has that profile's mean squared radius.
pub const SHAPE: [f32; 3] = [0.00045, 0.00009, 0.000072];
/// Mean radius of the profile in units of its shape.
pub const MEAN_RADII: f32 = 2.5;
/// Samples of the screen filter. Radii are in units of the red shape.
pub const TAPS: usize = 16;
/// The largest share of the profile's energy that a tap radius encloses.
/// The tail beyond carries the rest at radii too wide to sample.
pub const REACH: f32 = 0.97;

/// Energy within `r` of the entry point, for shape `d`.
pub fn enclosed(r: f32, d: f32) -> f32 {
    1. - through(r, d)
}
/// Share of the diffused light that travels farther than `distance`. Also
/// the light a slab of that thickness lets through.
pub fn through(distance: f32, d: f32) -> f32 {
    let x = distance.max(0.) / d;
    0.25 * (-x).exp() + 0.75 * (-x / 3.).exp()
}
/// Reflectance per unit area at `r`, for a surface albedo of one.
pub fn profile(r: f32, d: f32) -> f32 {
    ((-r / d).exp() + (-r / (3. * d)).exp()) / (8. * std::f32::consts::PI * d * r)
}
/// Radius that encloses the share `u` of the energy, in units of the shape.
/// Closed form of the inverse after Golubev (2019).
pub fn radius(u: f32) -> f32 {
    let u = (1. - u).clamp(1e-6, 1.) as f64;
    let g = 1. + 4. * u * (2. * u + (1. + 4. * u * u).sqrt());
    let c = 1. + g.cbrt() + 1. / g.cbrt();
    (3. * (c / (4. * u)).ln()) as f32
}
/// Radius and turn of every screen tap. Each ring holds an equal share of
/// the red profile's energy and the golden angle spreads them around.
pub fn taps() -> [[f32; 2]; TAPS] {
    std::array::from_fn(|i| {
        let u = (i as f32 + 0.5) / TAPS as f32 * REACH;
        [radius(u), i as f32 * 2.399_963_2]
    })
}
/// Width of the soft terminator for a profile of shape `d` on a sphere of
/// radius `d / k`.
fn width(k: f32) -> f32 {
    1.65 * k / (1. + 4.4 * k * k).sqrt()
}
/// Diffuse response to light at the cosine `x` from the normal, on a surface
/// whose radius of curvature is `1 / k` shapes. It reaches past the
/// terminator as the profile does and reflects the same total as Lambert.
pub fn wrap(x: f32, k: f32) -> f32 {
    let w = width(k.max(0.));
    if w < 1e-5 {
        return x.max(0.);
    }
    let w2 = w * w;
    0.5 * (x + (x * x + w2).sqrt()) / ((1. + w2).sqrt() + w2 * (1. / w).asinh())
}

const STEPS: f32 = 18.;
/// Thinnest and thickest skin a vertex can record.
pub const THIN: f32 = 0.0005;
pub const THICK: f32 = 0.064;

/// One signed byte of thickness in the fourth normal component of a skin
/// vertex. Zero means unmeasured and reads as opaque. The steps are even in
/// the logarithm: eighteen to a doubling, from half a millimetre.
pub fn encode(metres: f32) -> i8 {
    if !(metres > 0.) {
        return 0;
    }
    (1. + STEPS * (metres / THIN).max(1.).log2()).round().min(127.) as i8
}
pub fn decode(byte: i8) -> Option<f32> {
    (byte > 0).then(|| THIN * ((byte as f32 - 1.) / STEPS).exp2())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub vertices: usize,
    /// Vertices that arrived with a depth and kept it.
    pub authored: usize,
    /// Vertices thin enough to pass a visible share of red light.
    pub thin: usize,
    /// Thinnest measured vertex in metres.
    pub least: f32,
}

const EDGE: f32 = 1e-5;
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf holds `count` triangles from `first`. A branch holds its right
    /// child in `first` and a zero count; the left child follows it.
    first: u32,
    count: u32,
}
struct Tree {
    nodes: Vec<Node>,
    triangles: Vec<[Vec3; 3]>,
}
impl Tree {
    fn new(mut triangles: Vec<[Vec3; 3]>) -> Self {
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 1);
        if !triangles.is_empty() {
            let n = triangles.len();
            Self::split(&mut nodes, &mut triangles, 0, n);
        }
        Self { nodes, triangles }
    }
    fn split(nodes: &mut Vec<Node>, triangles: &mut [[Vec3; 3]], first: usize, count: usize) {
        let part = &mut triangles[first..first + count];
        let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
        for p in part.iter().flatten() {
            min = min.min(*p);
            max = max.max(*p);
        }
        let at = nodes.len();
        nodes.push(Node { min, max, first: first as u32, count: count as u32 });
        if count <= 4 {
            return;
        }
        let size = max - min;
        let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
        let centre = |t: &[Vec3; 3]| t[0][axis] + t[1][axis] + t[2][axis];
        let half = count / 2;
        part.select_nth_unstable_by(half, |a, b| centre(a).total_cmp(&centre(b)));
        Self::split(nodes, triangles, first, half);
        let right = nodes.len();
        Self::split(nodes, triangles, first + half, count - half);
        nodes[at].first = right as u32;
        nodes[at].count = 0;
    }
    /// Distance along the ray to the nearest triangle between `near` and `far`.
    fn nearest(&self, origin: Vec3, direction: Vec3, near: f32, mut far: f32) -> f32 {
        if self.nodes.is_empty() {
            return far;
        }
        let inverse = direction.recip();
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top] as usize;
            let node = &self.nodes[index];
            let a = (node.min - origin) * inverse;
            let b = (node.max - origin) * inverse;
            let enter = a.min(b).max_element().max(near);
            let exit = a.max(b).min_element().min(far);
            // A ray inside a slab divides zero by zero. That comparison is
            // false, which keeps the node.
            if enter > exit {
                continue;
            }
            if node.count == 0 {
                if top + 2 <= stack.len() {
                    stack[top] = node.first;
                    stack[top + 1] = index as u32 + 1;
                    top += 2;
                }
                continue;
            }
            for t in &self.triangles[node.first as usize..(node.first + node.count) as usize] {
                let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
                let p = direction.cross(e2);
                let det = e1.dot(p);
                if det.abs() < 1e-20 {
                    continue;
                }
                let s = origin - t[0];
                let u = s.dot(p) / det;
                let q = s.cross(e1);
                let v = direction.dot(q) / det;
                // A ray through a shared edge must find one of its triangles.
                if u < -EDGE || v < -EDGE || u + v > 1. + EDGE {
                    continue;
                }
                let hit = e2.dot(q) / det;
                if hit > near && hit < far {
                    far = hit;
                }
            }
        }
        far
    }
}

/// Rays from one vertex into the body with the cosine of their tilt: the
/// reversed normal, five at thirty degrees from it and six at fifty-five.
fn rays(normal: Vec3) -> [(Vec3, f32); 12] {
    let axis = if normal.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let side = normal.cross(axis).normalize_or(Vec3::X);
    let up = normal.cross(side);
    std::array::from_fn(|i| {
        if i == 0 {
            return (-normal, 1.);
        }
        let (tilt, turn) = if i < 6 {
            (30f32.to_radians(), (i - 1) as f32 * std::f32::consts::TAU / 5.)
        } else {
            (55f32.to_radians(), (i as f32 - 5.5) * std::f32::consts::TAU / 6.)
        };
        (-normal * tilt.cos() + (side * turn.cos() + up * turn.sin()) * tilt.sin(), tilt.cos())
    })
}

/// Measure how much body lies under every vertex and store it in the fourth
/// normal byte. `scale` is metres per unit of the positions.
///
/// Twelve rays travel inside the mesh. Each distance times the cosine of the
/// ray's tilt is the thickness of the sheet that ray would have crossed, and
/// the measure is the harmonic mean of those. A flat sheet reads its own
/// thickness, its rim a little less, and a ball nearly its radius. A long
/// way through the body cannot hide a short one. A ray that leaves through
/// an opening counts as thick.
pub fn measure(vertices: &mut [ModelVertex], indices: &[u32], scale: f32) -> Summary {
    let point = |i: u32| vertices.get(i as usize).map(|v| Vec3::from_array(v.pos));
    let triangles = indices
        .chunks_exact(3)
        .filter_map(|t| Some([point(t[0])?, point(t[1])?, point(t[2])?]))
        .filter(|t| t.iter().all(|p| p.is_finite()) && (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 0.)
        .collect::<Vec<_>>();
    let tree = Tree::new(triangles);
    let scale = if scale.is_finite() && scale > 0. { scale } else { 1. };
    let far = THICK / scale;
    // Start just under the surface, clear of the triangles around the vertex.
    let skip = far * 2e-3;
    let mut summary = Summary { least: THICK, ..Default::default() };
    for v in vertices.iter_mut() {
        let origin = Vec3::from_array(v.pos);
        let normal = Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or_zero();
        // A depth the model brought is final, as a fibre's direction is.
        let metres = if let Some(given) = decode(v.normal[3]) {
            summary.authored += 1;
            given
        } else if normal == Vec3::ZERO || !origin.is_finite() {
            v.normal[3] = encode(THICK);
            continue;
        } else {
            let mut inverse = 0.;
            for (ray, cosine) in rays(normal) {
                inverse += 1. / (tree.nearest(origin, ray, skip, far / cosine) * cosine).max(skip);
            }
            let metres = (12. / inverse * scale).clamp(THIN, THICK);
            v.normal[3] = encode(metres);
            metres
        };
        summary.vertices += 1;
        summary.thin += (through(metres, SHAPE[0]) > 0.01) as usize;
        summary.least = summary.least.min(metres);
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radii_invert_the_enclosed_energy() {
        for u in [0.01, 0.1, 0.33, 0.5, 0.9, 0.99] {
            assert!((enclosed(radius(u), 1.) - u).abs() < 2e-5, "{u}");
        }
        let taps = taps();
        assert!(taps.windows(2).all(|w| w[0][0] < w[1][0]));
        assert!(taps[0][0] < 0.2 && taps[TAPS - 1][0] > 7. && taps[TAPS - 1][0] < 9.);
        // The profile's second moment gave the shapes: fourteen squares.
        let n = 200_000;
        let mean = (0..n).map(|i| radius((i as f32 + 0.5) / n as f32)).sum::<f32>() / n as f32;
        assert!((mean - MEAN_RADII).abs() < 0.01, "{mean}");
    }

    /// The response of a sphere, integrated. Chord length and turn around the
    /// lit point measure equal areas on a sphere, so the radii of the profile
    /// sample its surface directly. Chords longer than the sphere do not exist.
    fn sphere(x: f32, k: f32) -> f32 {
        let (rings, turns) = (1500, 48);
        let top = enclosed(2. / k, 1.);
        let sine = (1. - x * x).max(0.).sqrt();
        let mut total = 0.;
        for i in 0..rings {
            let chord = radius((i as f32 + 0.5) / rings as f32 * top) * k;
            let c = 1. - 0.5 * chord * chord;
            let s = (1. - c * c).max(0.).sqrt();
            for j in 0..turns {
                let turn = (j as f32 + 0.5) / turns as f32 * std::f32::consts::TAU;
                total += (c * x + s * sine * turn.cos()).max(0.);
            }
        }
        total / (rings * turns) as f32
    }

    #[test]
    fn the_curvature_response_matches_the_profile_on_a_sphere() {
        for (k, slack) in [(0.01, 0.003), (0.03, 0.006), (0.06, 0.008), (0.1, 0.008), (0.2, 0.012), (0.4, 0.016), (0.8, 0.02)] {
            for step in 0..=20 {
                let x = step as f32 / 10. - 1.;
                let (exact, fitted) = (sphere(x, k), wrap(x, k));
                assert!((exact - fitted).abs() < slack, "k {k} x {x}: {exact} {fitted}");
            }
        }
        // Flat skin is Lambert, and curved skin is lit past the terminator.
        assert_eq!(wrap(0.4, 0.), 0.4);
        assert_eq!(wrap(-0.4, 0.), 0.);
        assert!(wrap(-0.1, 0.1) > 0.03 && wrap(0., 0.1) > 0.07);
    }

    #[test]
    fn the_curvature_response_reflects_what_lambert_does() {
        for k in [0.02, 0.1, 0.3, 1., 3.] {
            let n = 20_000;
            let total = (0..n).map(|i| wrap((i as f32 + 0.5) / n as f32 * 2. - 1., k)).sum::<f32>() * 2. / n as f32;
            assert!((total - 0.5).abs() < 2e-4, "{k} {total}");
        }
    }

    #[test]
    fn thickness_bytes_round_trip_and_zero_is_unmeasured() {
        assert_eq!(encode(0.), 0);
        assert_eq!(encode(f32::NAN), 0);
        assert_eq!(decode(0), None);
        assert_eq!(decode(-4), None);
        assert_eq!(encode(1e-9), 1);
        assert_eq!(encode(10.), 127);
        for mm in [0.5, 0.8, 2., 4., 11., 30., 64.] {
            let back = decode(encode(mm * 1e-3)).unwrap() * 1e3;
            assert!((back / mm - 1.).abs() < 0.02, "{mm} {back}");
        }
        assert!((decode(127).unwrap() - THICK).abs() < 1e-6);
    }

    fn slab(width: f32, height: f32, depth: f32, cells: usize) -> (Vec<ModelVertex>, Vec<u32>) {
        let half = Vec3::new(width, height, depth) / 2.;
        let (mut vertices, mut indices) = (vec![], vec![]);
        for axis in 0..3 {
            for sign in [-1., 1.] {
                let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut normal = Vec3::ZERO;
                normal[axis] = sign;
                let base = vertices.len() as u32;
                for j in 0..=cells {
                    for i in 0..=cells {
                        let mut p = normal * half;
                        p[a] = half[a] * (2. * i as f32 / cells as f32 - 1.);
                        p[b] = half[b] * (2. * j as f32 / cells as f32 - 1.);
                        vertices.push(ModelVertex::new(p, normal, glam::Vec2::ZERO));
                    }
                }
                let row = cells as u32 + 1;
                for j in 0..cells as u32 {
                    for i in 0..cells as u32 {
                        let k = base + i + j * row;
                        indices.extend([k, k + 1, k + row, k + 1, k + row + 1, k + row]);
                    }
                }
            }
        }
        (vertices, indices)
    }

    #[test]
    fn a_sheet_reads_near_its_thickness_and_a_block_reads_thick() {
        // An ear: four millimetres thick, far wider than that.
        let (mut vertices, indices) = slab(0.05, 0.06, 0.004, 10);
        let summary = measure(&mut vertices, &indices, 1.);
        assert_eq!(summary.vertices, vertices.len());
        let half = Vec3::new(0.025, 0.03, 0.002);
        let mut inside = 0;
        for v in &vertices {
            let metres = decode(v.normal[3]).unwrap();
            let p = Vec3::from_array(v.pos);
            // The box has hard edges. A vertex on one sends half its rays
            // outside, which a closed smooth skin never does.
            if (0..3).filter(|&k| (p[k].abs() - half[k]).abs() < 1e-6).count() > 1 {
                continue;
            }
            inside += 1;
            if v.normal[2] != 0 {
                assert!((0.0038..0.0042).contains(&metres), "face {metres}");
            } else {
                // The rim is no thicker than the faces it joins.
                assert!((0.0008..0.0042).contains(&metres), "rim {metres} at {p}");
            }
        }
        assert!(inside > 480 && summary.thin >= inside);
        assert!((0.0008..0.004).contains(&summary.least));
        // A head sized block passes nothing.
        let (mut vertices, indices) = slab(0.16, 0.2, 0.18, 6);
        let summary = measure(&mut vertices, &indices, 1.);
        assert_eq!(summary.thin, 0);
        let centre = vertices.iter().find(|v| v.normal[2] == 127 && v.pos[0].abs() < 0.03 && v.pos[1].abs() < 0.04).unwrap();
        // Slanted rays reach its side walls, which still reads as thick.
        assert!(centre.normal[3] >= 120);
        // The same sheet in centimetres measures the same in metres.
        let (mut small, indices) = slab(5., 6., 0.4, 10);
        measure(&mut small, &indices, 0.01);
        let (mut metric, _) = slab(0.05, 0.06, 0.004, 10);
        measure(&mut metric, &indices, 1.);
        assert!(small.iter().zip(&metric).all(|(a, b)| a.normal[3] == b.normal[3]));
    }

    #[test]
    fn an_open_sheet_and_an_empty_mesh_read_thick() {
        let quad = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|p: [f32; 2]| ModelVertex::new(Vec3::new(p[0], p[1], 0.) * 0.02, Vec3::Z, glam::Vec2::ZERO));
        let mut vertices = quad.to_vec();
        let summary = measure(&mut vertices, &[0, 1, 2, 0, 2, 3], 1.);
        assert!(vertices.iter().all(|v| v.normal[3] == 127));
        assert_eq!(summary.thin, 0);
        let mut lone = quad.to_vec();
        measure(&mut lone, &[], 1.);
        assert!(lone.iter().all(|v| v.normal[3] == 127));
        // A bad index names no triangle and cannot stop the measure.
        measure(&mut lone, &[0, 1, 9], 1.);
    }

    #[test]
    fn thin_skin_passes_red_before_blue() {
        let ear = SHAPE.map(|d| through(0.003, d));
        assert!(ear[0] > 0.05 && ear[0] > 20. * ear[1] && ear[1] > ear[2]);
        assert!(through(0.03, SHAPE[0]) < 1e-6);
        assert_eq!(through(0., SHAPE[1]), 1.);
    }
}
