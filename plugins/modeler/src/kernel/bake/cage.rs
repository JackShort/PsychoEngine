//! Where the rays start and how far they look.
use super::{Ask, High};
use crate::kernel::{finish::ray::Scene, mesh::Mesh};
use glam::Vec3;
use rayon::prelude::*;

pub struct Cage {
    /// For each point: the mean normal around it, how far out rays start and
    /// how far in they look.
    ways: Vec<Vec3>,
    out: Vec<f32>,
    inside: Vec<f32>,
    /// The point of each vertex.
    point: Vec<u32>,
    /// The longest way through the detailed meshes.
    pub size: f32,
    pub beyond: f32,
}
/// What lies further out than this share of the size is a part that the cheap
/// mesh left out, and no reason to look from further away.
const MOST: f32 = 0.1;
/// Rays start and end at least this share of the size away.
const LEAST: f32 = 5e-4;
/// How much further than the gap, because rays may cross it at a slant.
const MARGIN: f32 = 1.5;

impl Cage {
    pub fn new(low: &Mesh, high: &High, ask: &Ask) -> Self {
        let top = low.topology();
        let points = top.points.len();
        let mut ways = vec![Vec3::ZERO; points];
        let corners: Vec<[Vec3; 3]> = low.triangles.iter().map(|t| t.map(|i| low.positions[i as usize])).collect();
        let faces: Vec<Vec3> = corners.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a).normalize_or_zero()).collect();
        for (t, tri) in low.triangles.iter().enumerate() {
            for k in 0..3 {
                let [a, b, c] = [0, 1, 2].map(|j| corners[t][(k + j) % 3]);
                let angle = (b - a).angle_between(c - a);
                if angle.is_finite() {
                    ways[top.point[tri[k] as usize] as usize] += faces[t] * angle;
                }
            }
        }
        // Two sides of a sheet cancel out. The normals of its vertices differ.
        for (i, &p) in top.point.iter().enumerate() {
            if ways[p as usize].length_squared() < 1e-6 {
                ways[p as usize] = low.normals[i];
            }
        }
        ways.iter_mut().for_each(|w| *w = w.normalize_or(Vec3::Y));

        let all = || high.list.iter().flat_map(|s| &s.mesh.positions);
        let (lo, hi) = all().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
        let size = (hi - lo).length();
        let gaps = gaps(low, &corners, &faces, high, size * MOST);
        let mut most = vec![[0f32; 2]; points];
        for (t, tri) in low.triangles.iter().enumerate() {
            for &i in tri {
                let m = &mut most[top.point[i as usize] as usize];
                *m = [m[0].max(gaps.far[t][0]), m[1].max(gaps.far[t][1])];
            }
        }
        let least = size * LEAST;
        let out: Vec<f32> = most.iter().map(|m| ask.extrude.unwrap_or((m[0] * MARGIN + least).min(size * MOST))).collect();
        let inside: Vec<f32> = most.iter().map(|m| ask.reach.unwrap_or(m[1] * MARGIN * 2. + least * 4.)).collect();
        // Twice the area, so that many small triangles do not outvote a wall.
        let (mut over, mut sum) = (0f64, 0f64);
        for (t, height, area) in gaps.list {
            let cage = low.triangles[t as usize].iter().map(|&i| out[top.point[i as usize] as usize]).fold(0., f32::max);
            sum += f64::from(area);
            over += if height > cage { f64::from(area) } else { 0. };
        }
        Self { ways, out, inside, point: top.point, size, beyond: (over / sum.max(1e-30)) as f32 }
    }
    /// At a place of a triangle: the way out, how far out and how far in.
    pub fn at(&self, tri: [u32; 3], at: [f32; 2]) -> (Vec3, f32, f32) {
        let p = tri.map(|i| self.point[i as usize] as usize);
        let w = [1. - at[0] - at[1], at[0], at[1]];
        let mean = |l: &[f32]| (0..3).map(|k| l[p[k]] * w[k]).sum::<f32>();
        let way: Vec3 = (0..3).map(|k| self.ways[p[k]] * w[k]).sum();
        (way.normalize_or(Vec3::Y), mean(&self.out), mean(&self.inside))
    }
    pub fn most(&self) -> [f32; 2] {
        [&self.out, &self.inside].map(|l| l.iter().copied().fold(0., f32::max))
    }
}

struct Gaps {
    /// For each cheap triangle, how far the detailed surface near it lies
    /// outside and inside.
    far: Vec<[f32; 2]>,
    /// Cheap triangle, height over it and twice the area, for each detailed
    /// triangle that has one near.
    list: Vec<(u32, f32, f32)>,
}
/// Ask from every detailed triangle for the cheap one that stands for it: the
/// nearest that faces about the same way.
fn gaps(low: &Mesh, corners: &[[Vec3; 3]], faces: &[Vec3], high: &High, most: f32) -> Gaps {
    let scene = Scene::new(corners);
    let list: Vec<(u32, f32, f32)> = high
        .list
        .iter()
        .flat_map(|s| s.mesh.triangles.iter().map(|t| t.map(|i| s.mesh.positions[i as usize])))
        .collect::<Vec<_>>()
        .into_par_iter()
        .enumerate()
        .flat_map_iter(|(i, [a, b, c])| {
            let cross = (b - a).cross(c - a);
            let n = cross.normalize_or_zero();
            let scene = &scene;
            // The corners count for how far. The middle stands for the area.
            [(a, 0.), (b, 0.), (c, 0.), ((a + b + c) / 3., cross.length())].into_iter().filter_map(move |(p, area)| {
                let (d, t, q) = scene.closest(p, most, |t| faces[t as usize].dot(n) > 0.2 && high.kin(low.material(t as usize), i as u32))?;
                Some((t, if (p - q).dot(faces[t as usize]) < 0. { -d } else { d }, area))
            })
        })
        .collect();
    let mut far = vec![[0f32; 2]; corners.len()];
    for &(t, h, _) in &list {
        let f = &mut far[t as usize];
        *f = [f[0].max(h), f[1].max(-h)];
    }
    Gaps { far, list }
}
