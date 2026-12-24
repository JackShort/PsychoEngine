//! Points spread over a mesh, and the nearest point on another one.
use crate::kernel::{
    check::body::Body,
    mesh::Mesh,
    solid::{Solid, Surface, SurfaceKind},
};
use glam::{DVec3, Vec3};

/// A mesh prepared for questions about distance.
pub struct Ground<'a> {
    pub mesh: &'a Mesh,
    body: Body,
    /// The triangle of the mesh that each triangle of the body is.
    of: Vec<u32>,
}
/// A place on a mesh.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spot {
    pub triangle: u32,
    pub weights: [f64; 3],
}
#[derive(Clone, Copy, Debug)]
pub struct Found {
    pub distance: f64,
    pub point: DVec3,
    pub spot: Spot,
}

impl<'a> Ground<'a> {
    pub fn new(mesh: &'a Mesh) -> Self {
        let top = mesh.topology();
        let mut solid = Solid { points: top.points.iter().map(|p| p.as_dvec3()).collect(), ..Solid::default() };
        let one = solid.surface(Surface::new("all", SurfaceKind::Flat));
        let mut of = vec![];
        for (t, tri) in mesh.triangles.iter().enumerate() {
            if mesh.cross(t).length_squared() > 1e-30 {
                solid.triangle(tri.map(|i| top.point[i as usize]), one);
                of.push(t as u32);
            }
        }
        Self { mesh, body: Body::new(&solid), of }
    }
    pub fn nearest(&self, p: DVec3) -> Option<Found> {
        let near = self.body.nearest(p, f64::INFINITY)?;
        let triangle = self.of[near.triangle as usize];
        let [a, b, c] = self.mesh.corners(triangle as usize);
        let n = (b - a).cross(c - a);
        let whole = n.length_squared();
        let weight = |x: DVec3, y: DVec3| ((x - near.point).cross(y - near.point).dot(n) / whole).clamp(0., 1.);
        let (u, v) = (weight(b, c), weight(c, a));
        Some(Found { distance: near.signed.abs(), point: near.point, spot: Spot { triangle, weights: [u, v, (1. - u - v).max(0.)] } })
    }
    /// How far one can go from a place on the surface before something is in
    /// the way. What is nearer than `skip` does not count.
    pub fn free(&self, from: DVec3, way: DVec3, skip: f64) -> f64 {
        self.body.ray(from, way, skip, f64::INFINITY).map_or(f64::INFINITY, |hit| hit.distance)
    }
}

impl Spot {
    pub fn point(&self, mesh: &Mesh) -> DVec3 {
        let [a, b, c] = mesh.corners(self.triangle as usize);
        a * self.weights[0] + b * self.weights[1] + c * self.weights[2]
    }
    /// A value of the three vertices, mixed.
    pub fn mix<T: Copy>(&self, mesh: &Mesh, list: &[T], zero: T, add: impl Fn(T, T, f32) -> T) -> T {
        mesh.triangles[self.triangle as usize].iter().zip(self.weights).fold(zero, |sum, (&i, w)| add(sum, list[i as usize], w as f32))
    }
    pub fn normal(&self, mesh: &Mesh) -> DVec3 {
        if mesh.normals.is_empty() {
            return mesh.cross(self.triangle as usize).normalize_or_zero();
        }
        self.mix(mesh, &mesh.normals, Vec3::ZERO, |s, n, w| s + n * w).as_dvec3().normalize_or_zero()
    }
}

/// `count` places, one in each of as many pieces of equal area, so that every
/// region gets its share. The same mesh and seed give the same places.
pub fn spread(mesh: &Mesh, count: usize, seed: u64) -> Vec<Spot> {
    let mut until = Vec::with_capacity(mesh.triangles.len());
    let mut sum = 0.;
    for t in 0..mesh.triangles.len() {
        sum += mesh.cross(t).length();
        until.push(sum);
    }
    if sum <= 0. {
        return vec![];
    }
    // SplitMix64, by Steele, Lea and Flood (2014).
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as f64 / u64::MAX as f64
    };
    (0..count)
        .map(|i| {
            let at = (i as f64 + next()) / count as f64 * sum;
            let t = until.partition_point(|&u| u < at).min(until.len() - 1);
            let (r, v) = (next().sqrt(), next());
            Spot { triangle: t as u32, weights: [1. - r, r * (1. - v), r * v] }
        })
        .collect()
}
