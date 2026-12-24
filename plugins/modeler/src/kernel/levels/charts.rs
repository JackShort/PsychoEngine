//! Which island of the texture lies where. A long triangle can cut across a bay
//! of its island and show a spot of another one, in a colour that belongs
//! somewhere else on the model.
use crate::kernel::{finish::image::around, mesh::Mesh};
use glam::{DVec2, Vec2};
use std::collections::{BTreeMap, HashMap};

/// Cells across a texture.
const SIZE: usize = 1024;
/// Looks along one side of a triangle, at most.
const LOOKS: f64 = 14.;
/// Islands of one material of which one lies so far on the other show the same
/// thing, as the halves of a mirrored model do. Less is where two touch.
const TWINS: f64 = 0.6;
/// Smaller ones, in cells, say nothing about that.
const LEAST: usize = 64;
/// A material that lies on others by more than this has images of its own.
const APART: f64 = 0.1;
/// No island. The image shows what lies nearest.
const BLANK: u32 = u32::MAX;

pub struct Charts {
    /// The island of each triangle, and the texture it lies on.
    of: Vec<[u32; 2]>,
    /// For each texture, up to two islands for each cell.
    sheets: Vec<Vec<[u32; 2]>>,
}
fn top(up: &mut [u32], mut v: u32) -> u32 {
    while up[v as usize] != v {
        up[v as usize] = up[up[v as usize] as usize];
        v = up[v as usize];
    }
    v
}
/// The cells whose middle a triangle covers.
fn cells(c: [Vec2; 3], mut take: impl FnMut(usize)) {
    let c = c.map(|p| p * SIZE as f32);
    let clamp = |x: f32| (x.max(0.) as usize).min(SIZE - 1);
    let (low, high) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    for y in clamp(low.y)..=clamp(high.y) {
        for x in clamp(low.x)..=clamp(high.x) {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let s = [0, 1, 2].map(|k| (c[(k + 1) % 3] - c[k]).perp_dot(p - c[k]));
            if s.iter().all(|s| *s >= 0.) || s.iter().all(|s| *s <= 0.) {
                take(y * SIZE + x);
            }
        }
    }
}
impl Charts {
    /// None for a texture that repeats, which has no islands.
    pub fn new(mesh: &Mesh) -> Option<Self> {
        let uv = &mesh.uvs.first()?.at;
        if uv.iter().any(|p| p.min_element() < -1e-3 || p.max_element() > 1.001) {
            return None;
        }
        // Materials may have images of their own, so equal places only join
        // triangles of one.
        let mut same: HashMap<(u32, [u32; 2]), u32> = HashMap::new();
        let mut up: Vec<u32> = (0..uv.len() as u32).collect();
        let mut kinds: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (t, c) in mesh.triangles.iter().enumerate() {
            kinds.entry(mesh.material(t)).or_default().push(t);
            let ends = c.map(|v| *same.entry((mesh.material(t), uv[v as usize].to_array().map(f32::to_bits))).or_insert(v));
            for v in ends.into_iter().chain(*c) {
                let (a, b) = (top(&mut up, ends[0]), top(&mut up, v));
                up[a.max(b) as usize] = a.min(b);
            }
        }
        let mut of: Vec<[u32; 2]> = mesh.triangles.iter().map(|t| [top(&mut up, t[0]), 0]).collect();
        let mut sheets: Vec<Vec<[u32; 2]>> = vec![];
        for list in kinds.values() {
            let mut own: BTreeMap<u32, [u32; 2]> = BTreeMap::new();
            let mut size: HashMap<u32, usize> = HashMap::new();
            let mut both: BTreeMap<[u32; 2], usize> = BTreeMap::new();
            for &t in list {
                let chart = of[t][0];
                cells(mesh.triangles[t].map(|v| uv[v as usize]), |i| {
                    *size.entry(chart).or_default() += 1;
                    let [first, second] = own.entry(i as u32).or_insert([chart, BLANK]);
                    if *first != chart {
                        *both.entry([*first, chart]).or_default() += 1;
                        if *second == BLANK {
                            *second = chart;
                        }
                    }
                });
            }
            for ([a, b], n) in both {
                let least = size[&a].min(size[&b]);
                if least >= LEAST && n as f64 > TWINS * least as f64 {
                    let (a, b) = (top(&mut up, a), top(&mut up, b));
                    up[a.max(b) as usize] = a.min(b);
                }
            }
            let on = |s: &Vec<[u32; 2]>| own.keys().filter(|&&i| s[i as usize][0] != BLANK).count() as f64 <= APART * own.len() as f64;
            let k = sheets.iter().position(on).unwrap_or_else(|| {
                sheets.push(vec![[BLANK; 2]; SIZE * SIZE]);
                sheets.len() - 1
            });
            list.iter().for_each(|&t| of[t][1] = k as u32);
            for (i, [first, second]) in own {
                let cell = &mut sheets[k][i as usize];
                *cell = if cell[0] == BLANK { [first, second] } else { [cell[0], first] };
            }
        }
        for c in of.iter_mut().map(|o| &mut o[0]).chain(sheets.iter_mut().flatten().flatten().filter(|c| **c != BLANK)) {
            *c = top(&mut up, *c);
        }
        for s in &mut sheets {
            let mut full: Vec<bool> = s.iter().map(|c| c[0] != BLANK).collect();
            around(SIZE, &mut full, |i, near| s[i] = s[near[0]]);
        }
        Some(Self { of, sheets })
    }
    /// The share of a triangle that would show another island.
    pub fn stray(&self, triangle: u32, c: [DVec2; 3]) -> f64 {
        let long = (0..3).map(|k| c[k].distance(c[(k + 1) % 3])).fold(0., f64::max);
        let n = (long * SIZE as f64 / 2.).ceil().clamp(1., LOOKS) as usize;
        let [own, sheet] = self.of[triangle as usize];
        let (mut all, mut off) = (0u32, 0u32);
        for i in 0..=n {
            for j in 0..=n - i {
                let (u, v) = ((i as f64 + 1. / 3.) / (n + 1) as f64, (j as f64 + 1. / 3.) / (n + 1) as f64);
                let p = (c[0] + (c[1] - c[0]) * u + (c[2] - c[0]) * v) * SIZE as f64;
                // Beyond the border begins the other side.
                let [x, y] = [p.x, p.y].map(|x| (x.floor() as i64).rem_euclid(SIZE as i64) as usize);
                all += 1;
                off += u32::from(!self.sheets[sheet as usize][y * SIZE + x].contains(&own));
            }
        }
        f64::from(off) / f64::from(all)
    }
}
