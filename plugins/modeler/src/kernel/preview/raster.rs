//! Which triangle each sample of the picture sees. Corners snap to 1/256 of a
//! pixel and edges are tested in integers, so neighbours never leave a crack
//! and never both claim a sample.
use super::{camera::Camera, scene::{Scene, Tuft}};
use crate::kernel::coat::{CUTOFF, Picture};
use rayon::prelude::*;
use std::sync::Arc;

/// Eight rows and columns with one sample each, in 1/16 of a pixel.
pub const SAMPLES: usize = 8;
const PATTERN: [[i64; 2]; SAMPLES] = [[9, 5], [7, 11], [13, 9], [5, 3], [3, 13], [1, 7], [11, 15], [15, 1]];
const UNIT: f64 = 256.;
const STEP: i64 = 256;
const BAND: usize = 32;

pub const EMPTY: u32 = u32::MAX;
/// Set on a sample that sees the inside of a face.
pub const INSIDE: u32 = 1 << 31;

/// Offset of a sample from the pixel's top left corner.
pub fn offset(sample: usize) -> [f64; 2] {
    PATTERN[sample].map(|x| x as f64 / 16.)
}

pub struct Seen {
    pub width: usize,
    /// The triangle seen by each sample, `SAMPLES` for a pixel.
    pub ids: Vec<u32>,
    pub keys: Vec<f32>,
    /// For a cut model: how many solids each sample's line of sight starts in,
    /// and the sum of their part numbers plus one. A line that starts in one
    /// solid leaves it once more than it enters.
    pub starts: Vec<[i16; 2]>,
}

impl Seen {
    /// A line of sight that starts inside solids sees their cut faces: how
    /// many, up to two, and which part, or the sum of them.
    pub fn cut(&self, sample: usize) -> Option<(u32, u32)> {
        let &[solids, sum] = self.starts.get(sample)?;
        (solids > 0).then(|| (solids.min(2) as u32, u32::from(sum as u16)))
    }
}

struct Tri {
    x: [i64; 3],
    y: [i64; 3],
    key: [f64; 3],
    id: u32,
    part: i16,
    /// Whether it is seen, and whether it counts toward `starts`.
    show: bool,
    count: bool,
    /// A picture that says where the triangle is solid, and at each corner the
    /// place in it, over the depth where things shrink with it.
    cut: Option<(Arc<Picture>, [[f64; 3]; 3])>,
}

/// What to do with a triangle, given its part and whether it is see-through.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Show,
    /// Only find out where solids begin and end.
    Count,
    Skip,
}
pub type Casting<'a> = &'a (dyn Fn(u32, bool) -> Role + Sync);

pub fn see(scene: &Scene, camera: &Camera, size: [usize; 2], roles: Casting) -> Seen {
    let samples = size[0] * size[1] * SAMPLES;
    let starts = vec![[0; 2]; if scene.plane.is_some() { samples } else { 0 }];
    let empty = Seen { width: size[0], ids: vec![EMPTY; samples], keys: vec![f32::INFINITY; samples], starts };
    draw(scene, camera, size, roles, empty, None)
}

/// The nearest outward faces that lie in front of `limit` and behind `last`.
pub fn peel(
    scene: &Scene,
    camera: &Camera,
    size: [usize; 2],
    roles: Casting,
    limit: &Seen,
    last: Option<&Seen>,
) -> Seen {
    // The first layer has nothing in front of it.
    let open = vec![f32::NEG_INFINITY; if last.is_none() { limit.keys.len() } else { 0 }];
    let after = last.map_or(open.as_slice(), |l| l.keys.as_slice());
    let empty = Seen { width: size[0], ids: vec![EMPTY; limit.ids.len()], keys: limit.keys.clone(), starts: vec![] };
    draw(scene, camera, size, roles, empty, Some(after))
}

/// Add triangles to what is already seen. With `after`, only outward faces
/// beyond those depths.
fn draw(
    scene: &Scene,
    camera: &Camera,
    size: [usize; 2],
    roles: Casting,
    mut out: Seen,
    after: Option<&[f32]>,
) -> Seen {
    let [width, height] = size;
    let tris = project(scene, camera, roles);
    let rows = height.div_ceil(BAND);
    let mut bands: Vec<Vec<u32>> = vec![vec![]; rows];
    for (i, t) in tris.iter().enumerate() {
        let lo = t.y[0].min(t.y[1]).min(t.y[2]).div_euclid(STEP).max(0);
        let hi = t.y[0].max(t.y[1]).max(t.y[2]).div_euclid(STEP).min(height as i64 - 1);
        let (left, right) = (t.x[0].min(t.x[1]).min(t.x[2]), t.x[0].max(t.x[1]).max(t.x[2]));
        if lo > hi || right < 0 || left >= width as i64 * STEP {
            continue;
        }
        for band in &mut bands[lo as usize / BAND..=hi as usize / BAND] {
            band.push(i as u32);
        }
    }
    let chunk = width * BAND * SAMPLES;
    let mut none: Vec<Vec<[i16; 2]>> = vec![vec![]; rows];
    let starts: Vec<&mut [[i16; 2]]> = if out.starts.is_empty() {
        none.iter_mut().map(|v| v.as_mut_slice()).collect()
    } else {
        out.starts.chunks_mut(chunk).collect()
    };
    let parts = out.ids.par_chunks_mut(chunk).zip(out.keys.par_chunks_mut(chunk)).zip(starts).zip(bands);
    parts.enumerate().for_each(|(row, (((ids, keys), starts), list))| {
        let mut target = Band {
            top: row * BAND,
            width,
            height: ids.len() / (width * SAMPLES),
            after: after.map(|a| &a[row * chunk..row * chunk + ids.len()]),
            ids,
            keys,
            starts,
        };
        for i in list {
            target.fill(&tris[i as usize]);
        }
    });
    out
}

fn project(scene: &Scene, camera: &Camera, roles: Casting) -> Vec<Tri> {
    let points: Vec<[f64; 4]> = scene
        .positions
        .par_iter()
        .map(|p| {
            let q = camera.project(p.as_dvec3());
            [q.x, q.y, q.z, camera.key(q.z)]
        })
        .collect();
    let behind = |d: f64| camera.perspective && d < camera.near;
    let mut out = Vec::with_capacity(scene.triangles.len());
    for (range, part) in scene.parts.iter().zip(0..) {
        let first = out.len();
        for id in range.clone() {
            let role = roles(part, scene.look(id).clear());
            if role == Role::Skip || (role == Role::Count && scene.plane.is_none()) {
                continue;
            }
            let corners = scene.triangles[id].map(|v| v as usize);
            let hidden = corners.map(|v| behind(points[v][2]));
            if hidden == [true; 3] {
                continue;
            }
            if let Some(tuft) = scene.tufts.get(&id) {
                if hidden == [false; 3] && role == Role::Show {
                    piece(&mut out, corners.map(|v| points[v]), id as u32, tuft, camera.perspective);
                }
                continue;
            }
            if hidden == [false; 3] {
                push(&mut out, corners.map(|v| points[v]), id as u32, part as i16, role == Role::Count);
                continue;
            }
            // Cut at the near plane. The pieces keep the triangle's number.
            let mut ring = vec![];
            for k in 0..3 {
                let (a, b) = (corners[k], corners[(k + 1) % 3]);
                if !hidden[k] {
                    ring.push(points[a]);
                }
                if hidden[k] != hidden[(k + 1) % 3] {
                    let (a, b) = (a.min(b), a.max(b));
                    let t = (camera.near - points[a][2]) / (points[b][2] - points[a][2]);
                    let p = scene.positions[a].as_dvec3().lerp(scene.positions[b].as_dvec3(), t);
                    let q = camera.project(p);
                    ring.push([q.x, q.y, camera.near, camera.key(camera.near)]);
                }
            }
            for i in 1..ring.len().saturating_sub(1) {
                push(&mut out, [ring[0], ring[i], ring[i + 1]], id as u32, part as i16, role == Role::Count);
            }
        }
        if thin(&out[first..]) {
            for id in range.clone().filter(|&id| roles(part, scene.look(id).clear()) == Role::Show) {
                let p = scene.triangles[id].map(|v| points[v as usize]);
                if !p.iter().any(|p| behind(p[2])) {
                    for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                        hair(&mut out, a, b, id as u32);
                    }
                }
            }
        }
    }
    out
}

/// Whether a part is on average narrower than a pixel, like a wire or a sheet
/// seen edge on. Samples would miss most of it.
fn thin(part: &[Tri]) -> bool {
    if part.is_empty() {
        return true;
    }
    let (mut lo, mut hi, mut area) = ([i64::MAX; 2], [i64::MIN; 2], 0.);
    for t in part {
        for (k, v) in [t.x, t.y].into_iter().enumerate() {
            lo[k] = v.into_iter().fold(lo[k], i64::min);
            hi[k] = v.into_iter().fold(hi[k], i64::max);
        }
        // Front and back together cover a closed shape twice.
        area += doubled(t).unsigned_abs() as f64 * 0.25;
    }
    let long = (0..2).map(|k| (hi[k] - lo[k]).max(0) as f64).fold(0., f64::max);
    area < UNIT * long
}
/// One edge drawn a pixel wide.
fn hair(out: &mut Vec<Tri>, a: [f64; 4], b: [f64; 4], id: u32) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let long = (dx * dx + dy * dy).sqrt();
    if long < 1. {
        return;
    }
    let (nx, ny) = (-dy / long * 0.5, dx / long * 0.5);
    let side = |p: [f64; 4], k: f64| [p[0] + nx * k, p[1] + ny * k, p[2], p[3]];
    let corners = [side(a, 1.), side(a, -1.), side(b, -1.), side(b, 1.)];
    for t in [[0, 1, 2], [0, 2, 3]] {
        let first = out.len();
        push(out, t.map(|k| corners[k]), id, 0, false);
        for t in &mut out[first..] {
            (t.count, t.id) = (false, id);
        }
    }
}
/// Twice the area over the picture. Positive when seen from inside, because
/// rows count downward.
fn doubled(t: &Tri) -> i64 {
    (t.x[1] - t.x[0]) * (t.y[2] - t.y[0]) - (t.x[2] - t.x[0]) * (t.y[1] - t.y[0])
}

/// A triangle of a coat, which has two sides and encloses nothing.
fn piece(out: &mut Vec<Tri>, p: [[f64; 4]; 3], id: u32, tuft: &Tuft, perspective: bool) {
    let first = out.len();
    push(out, p, id, 0, false);
    let Some(t) = out.get_mut(first) else { return };
    let mut places = [0, 1, 2].map(|k| {
        let w = if perspective { p[k][3] } else { 1. };
        [f64::from(tuft.uv[k].x) * w, f64::from(tuft.uv[k].y) * w, w]
    });
    if t.id & INSIDE == 0 {
        places.swap(1, 2);
    }
    (t.id, t.count) = (id, false);
    t.cut = tuft.picture.as_ref().filter(|p| p.cut).map(|p| (p.clone(), places));
}
fn push(out: &mut Vec<Tri>, p: [[f64; 4]; 3], id: u32, part: i16, clear: bool) {
    const FAR: f64 = 4e6;
    let mut t = Tri {
        x: p.map(|p| (p[0].clamp(-FAR, FAR) * UNIT).round() as i64),
        y: p.map(|p| (p[1].clamp(-FAR, FAR) * UNIT).round() as i64),
        key: p.map(|p| p[3]),
        id,
        part,
        show: !clear,
        count: true,
        cut: None,
    };
    let area = doubled(&t);
    if area == 0 {
        return;
    }
    if area > 0 {
        t.id |= INSIDE;
    } else {
        t.x.swap(1, 2);
        t.y.swap(1, 2);
        t.key.swap(1, 2);
    }
    out.push(t);
}

struct Band<'a> {
    top: usize,
    width: usize,
    height: usize,
    ids: &'a mut [u32],
    keys: &'a mut [f32],
    starts: &'a mut [[i16; 2]],
    after: Option<&'a [f32]>,
}
impl Band<'_> {
    fn fill(&mut self, t: &Tri) {
        if self.after.is_some() && t.id & INSIDE != 0 {
            return;
        }
        let low = |v: [i64; 3]| v[0].min(v[1]).min(v[2]).div_euclid(STEP);
        let high = |v: [i64; 3]| v[0].max(v[1]).max(v[2]).div_euclid(STEP);
        let (x0, x1) = (low(t.x).max(0), high(t.x).min(self.width as i64 - 1));
        let y0 = low(t.y).max(self.top as i64);
        let y1 = high(t.y).min((self.top + self.height) as i64 - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }
        // Each edge as a x + b y + c, not negative inside.
        let edges: [[i64; 3]; 3] = std::array::from_fn(|k| {
            let j = (k + 1) % 3;
            let (a, b) = (t.y[k] - t.y[j], t.x[j] - t.x[k]);
            // Samples exactly on an edge belong to the triangle on one side.
            let owned = a > 0 || (a == 0 && b > 0);
            [a, b, -(a * t.x[k] + b * t.y[k]) - i64::from(!owned)]
        });
        let shift: [[i64; SAMPLES]; 3] = std::array::from_fn(|k| {
            std::array::from_fn(|s| (edges[k][0] * PATTERN[s][0] + edges[k][1] * PATTERN[s][1]) * 16)
        });
        let most: [i64; 3] = std::array::from_fn(|k| shift[k].into_iter().max().unwrap_or(0));
        // Depth over the picture, from the first corner.
        let (dx1, dy1) = ((t.x[1] - t.x[0]) as f64, (t.y[1] - t.y[0]) as f64);
        let (dx2, dy2) = ((t.x[2] - t.x[0]) as f64, (t.y[2] - t.y[0]) as f64);
        let (k1, k2) = (t.key[1] - t.key[0], t.key[2] - t.key[0]);
        let inverse = 1. / (dx1 * dy2 - dx2 * dy1);
        let (sx, sy) = ((k1 * dy2 - k2 * dy1) * inverse, (k2 * dx1 - k1 * dx2) * inverse);
        let (nearest, farthest) =
            (t.key[0].min(t.key[1]).min(t.key[2]) as f32, t.key[0].max(t.key[1]).max(t.key[2]) as f32);
        let drop: [f32; SAMPLES] =
            std::array::from_fn(|s| ((PATTERN[s][0] as f64 * sx + PATTERN[s][1] as f64 * sy) * 16.) as f32);
        let inside = t.id & INSIDE != 0;
        // Front and back meet at an outline, where rounding would pick one. Push
        // the back away by a few roundings so the front always wins.
        let most_drop = drop.iter().fold(0f32, |m, d| m.max(d.abs()));
        let back = if inside { 2e-6 } else { 0. };
        let sign: i16 = if inside { 1 } else { -1 };
        // Whether the picture is solid at a sample.
        let solid = |x: i64, y: i64, s: usize| {
            let Some((picture, at)) = &t.cut else { return true };
            let (px, py) = ((x * STEP + PATTERN[s][0] * 16 - t.x[0]) as f64, (y * STEP + PATTERN[s][1] * 16 - t.y[0]) as f64);
            let (b, c) = ((px * dy2 - py * dx2) * inverse, (py * dx1 - px * dy1) * inverse);
            let [u, v, w] = [0, 1, 2].map(|k| at[0][k] + (at[1][k] - at[0][k]) * b + (at[2][k] - at[0][k]) * c);
            picture.at([(u / w) as f32, (v / w) as f32])[1] >= CUTOFF
        };
        for y in y0..=y1 {
            let mut e: [i64; 3] =
                std::array::from_fn(|k| edges[k][0] * x0 * STEP + edges[k][1] * y * STEP + edges[k][2]);
            let row = (y as usize - self.top) * self.width;
            for x in x0..=x1 {
                if (0..3).all(|k| e[k] + most[k] >= 0) {
                    let base = (t.key[0] + (x * STEP - t.x[0]) as f64 * sx + (y * STEP - t.y[0]) as f64 * sy) as f32;
                    let at = (row + x as usize) * SAMPLES;
                    for s in 0..SAMPLES {
                        if (e[0] + shift[0][s]) | (e[1] + shift[1][s]) | (e[2] + shift[2][s]) < 0 {
                            continue;
                        }
                        let key = (base + drop[s]).clamp(nearest, farthest);
                        let key = key + back * (key.abs() + most_drop);
                        if t.show && key < self.keys[at + s] && self.after.is_none_or(|a| key > a[at + s]) && solid(x, y, s) {
                            self.keys[at + s] = key;
                            self.ids[at + s] = t.id;
                        }
                        if t.count
                            && let Some(start) = self.starts.get_mut(at + s)
                        {
                            start[0] += sign;
                            start[1] = start[1].wrapping_add(sign * (t.part + 1));
                        }
                    }
                }
                for k in 0..3 {
                    e[k] += edges[k][0] * STEP;
                }
            }
        }
    }
}
