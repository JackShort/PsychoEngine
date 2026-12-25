//! A model of the project as the simulator takes it: triangles in metres, at
//! one or at many moments, in a file beside the run. And what a grid of cells
//! makes of it: how far each cell near the surface is from it, and which cells
//! are inside.
use crate::volume::{CELLS, EDGE};
use glam::{DVec2, IVec3, Vec3};
use std::sync::atomic::{AtomicUsize, Ordering};

const MAGIC: &[u8; 8] = b"PEMODEL1";
/// Corners and triangles that a model may have.
pub const MOST: usize = 4_000_000;

/// Triangles between corners that are where they belong at each pose.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub triangles: Vec<[u32; 3]>,
    /// One pose for a model that stands still, or the moments of a movement
    /// that starts over, evenly apart.
    pub poses: Vec<Vec<[f32; 3]>>,
    /// Seconds that all poses take together.
    pub seconds: f32,
    /// Whether it stops at the last pose.
    pub once: bool,
}
/// A mesh with what follows from it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solid {
    pub mesh: Mesh,
    /// The triangles that go around something. The others are a skin.
    pub closed: Vec<bool>,
    /// How thick its walls are before it is scaled. None for a mere skin.
    pub thick: Option<f32>,
}
impl Solid {
    pub fn new(mesh: Mesh, hollow: bool) -> Self {
        let closed = if hollow { vec![false; mesh.triangles.len()] } else { mesh.closed() };
        let thick = if closed.contains(&false) { None } else { thickness(&mesh, &closed) };
        Self { mesh, closed, thick }
    }
}
/// The file of a mesh, named after what is in it.
pub fn file(name: &str) -> String {
    format!("{name}.mesh")
}
impl Mesh {
    pub fn write(&self) -> Vec<u8> {
        let corners = self.poses.first().map_or(0, Vec::len);
        let mut out = MAGIC.to_vec();
        for n in [self.triangles.len(), corners, self.poses.len()] {
            out.extend((n as u32).to_le_bytes());
        }
        // A clip that stops has its time below zero.
        out.extend((if self.once { -self.seconds } else { self.seconds }).to_le_bytes());
        out.extend(self.triangles.iter().flatten().flat_map(|i| i.to_le_bytes()));
        out.extend(self.poses.iter().flatten().flatten().flat_map(|x| x.to_le_bytes()));
        out
    }
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let words: Vec<[u8; 4]> = rest.as_chunks::<4>().0.to_vec();
        let count = |k: usize| words.get(k).map(|w| u32::from_le_bytes(*w) as usize);
        let (triangles, corners, poses) = (count(0)?, count(1)?, count(2)?);
        let seconds = f32::from_le_bytes(*words.get(3)?);
        if triangles > MOST || corners > MOST || rest.len() != 16 + 12 * (triangles + corners.checked_mul(poses)?) {
            return None;
        }
        let three = |w: &[[u8; 4]]| -> Vec<[[u8; 4]; 3]> { w.as_chunks::<3>().0.to_vec() };
        let list: Vec<[u32; 3]> = three(&words[4..4 + 3 * triangles]).into_iter().map(|t| t.map(u32::from_le_bytes)).collect();
        let places: Vec<[f32; 3]> = three(&words[4 + 3 * triangles..]).into_iter().map(|t| t.map(f32::from_le_bytes)).collect();
        let sound = list.iter().flatten().all(|i| (*i as usize) < corners) && places.iter().flatten().all(|x| x.is_finite());
        sound.then(|| Self { triangles: list, poses: if corners > 0 { places.chunks(corners).map(<[_]>::to_vec).collect() } else { vec![] }, seconds: seconds.abs(), once: seconds < 0. })
    }
    /// The corners at a time, and how fast each one moves.
    fn at(&self, time: f32) -> (Vec<Vec3>, Vec<Vec3>) {
        let all = |p: &[[f32; 3]]| p.iter().copied().map(Vec3::from).collect::<Vec<_>>();
        let count = self.poses.len();
        if count < 2 || self.seconds <= 0. {
            let still = self.poses.first().map(|p| all(p)).unwrap_or_default();
            return (still.clone(), vec![Vec3::ZERO; still.len()]);
        }
        let step = self.seconds / (count - usize::from(self.once)) as f32;
        let at = if self.once { (time / step).clamp(0., (count - 1) as f32) } else { (time / step).rem_euclid(count as f32) };
        let (i, part) = (at as usize % count, at.fract());
        let next = if self.once { (i + 1).min(count - 1) } else { (i + 1) % count };
        let (a, b) = (all(&self.poses[i]), all(&self.poses[next]));
        if self.once && time < 0. {
            return (a, vec![Vec3::ZERO; self.poses[0].len()]);
        }
        (a.iter().zip(&b).map(|(a, b)| a.lerp(*b, part)).collect(), a.iter().zip(&b).map(|(a, b)| (*b - *a) / step).collect())
    }
    pub fn moves(&self) -> bool {
        self.poses.len() > 1
    }
    /// Which triangles belong to a surface without a hole. What such a surface
    /// goes around is solid. Any other is a skin.
    pub fn closed(&self) -> Vec<bool> {
        let corners = self.poses.first().map_or(0, Vec::len);
        let mut group: Vec<u32> = (0..corners as u32).collect();
        fn top(group: &mut [u32], mut i: u32) -> u32 {
            while group[i as usize] != i {
                group[i as usize] = group[group[i as usize] as usize];
                i = group[i as usize];
            }
            i
        }
        // Every edge has to be gone along as often one way as the other.
        let mut edges: Vec<(u32, u32, i32)> = vec![];
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                edges.push(if a < b { (a, b, 1) } else { (b, a, -1) });
                let (x, y) = (top(&mut group, a), top(&mut group, b));
                group[x.max(y) as usize] = x.min(y);
            }
        }
        edges.sort_unstable();
        let mut open = vec![false; corners];
        for same in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            if same.iter().map(|e| e.2).sum::<i32>() != 0 {
                open[top(&mut group, same[0].0) as usize] = true;
            }
        }
        self.triangles.iter().map(|t| !open[top(&mut group, t[0]) as usize]).collect()
    }
}

/// Where a model is among the cells at a moment.
pub struct Stand<'a> {
    pub solid: &'a Solid,
    pub time: f32,
    /// How fast that time runs.
    pub pace: f32,
    pub scale: Vec3,
    pub turn: glam::Quat,
    /// Metres from the corner of the grid, and metres a second.
    pub at: Vec3,
    pub speed: Vec3,
    pub cell: f32,
}
/// How a model lies in the bricks around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Field {
    /// The first brick, and how many there are along each axis.
    pub low: [i32; 3],
    pub size: [i32; 3],
    /// For each of them 0 for air, 1 for the inside, or 2 and more for the
    /// place of its cells.
    pub table: Vec<u32>,
    /// Speed of the nearest bit of the surface in metres a second, and how far
    /// it is in cells. Inside it is less than zero.
    pub cells: Vec<[f32; 4]>,
    /// Cells that are solid only because a wall is thinner than they are.
    pub thin: usize,
}
/// Bricks that a field may reach over.
const ROOM: usize = 1 << 24;

fn threads<T: Send>(count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let next = AtomicUsize::new(0);
    let many = std::thread::available_parallelism().map_or(4, |n| n.get().min(8)).min(count.max(1));
    let mut all: Vec<(usize, T)> = std::thread::scope(|s| {
        let list: Vec<_> = (0..many)
            .map(|_| {
                s.spawn(|| {
                    let mut done = vec![];
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= count {
                            return done;
                        }
                        done.push((i, work(i)));
                    }
                })
            })
            .collect();
        list.into_iter().filter_map(|t| t.join().ok()).flatten().collect()
    });
    all.sort_by_key(|x| x.0);
    all.into_iter().map(|x| x.1).collect()
}
/// The nearest point of a triangle, as shares of its corners (after Ericson
/// 2005).
fn nearest(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0. && d2 <= 0. {
        return Vec3::X;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0. && d4 <= d3 {
        return Vec3::Y;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0. && d1 >= 0. && d3 <= 0. {
        let v = d1 / (d1 - d3);
        return Vec3::new(1. - v, v, 0.);
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0. && d5 <= d6 {
        return Vec3::Z;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0. && d2 >= 0. && d6 <= 0. {
        let w = d2 / (d2 - d6);
        return Vec3::new(1. - w, 0., w);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return Vec3::new(0., 1. - w, w);
    }
    let all = va + vb + vc;
    if all.abs() < 1e-30 {
        return Vec3::X;
    }
    Vec3::new(va, vb, vc) / all
}
/// Whether the way from `p` to `q` goes through a triangle.
fn through(p: Vec3, q: Vec3, [a, b, c]: [Vec3; 3]) -> bool {
    let (ab, ac, way) = (b - a, c - a, q - p);
    let n = ab.cross(ac);
    let d = -way.dot(n);
    if d.abs() < 1e-12 {
        return false;
    }
    let ap = p - a;
    let t = ap.dot(n) / d;
    let e = ap.cross(way) / d;
    let (v, w) = (ac.dot(e), -ab.dot(e));
    // An edge between two triangles belongs to both.
    const E: f32 = 1e-5;
    (-E..=1. + E).contains(&t) && v >= -E && w >= -E && v + w <= 1. + E
}

struct Rows {
    low: IVec3,
    size: IVec3,
    /// For each row along x, where it goes through the surface, and which way.
    list: Vec<Vec<(f32, i32)>>,
}
impl Rows {
    /// A row is a little off the middles of its cells, so that no corner or
    /// edge of an ordinary model lies on it.
    const OFF: DVec2 = DVec2::new(1.7e-4, 2.9e-4);
    fn new(low: IVec3, size: IVec3, corners: &[Vec3], triangles: &[[u32; 3]], closed: &[bool]) -> Self {
        let (tall, deep) = (size.y * EDGE, size.z * EDGE);
        let mut list = vec![vec![]; (tall * deep) as usize];
        let flat = |i: u32| {
            let p = corners[i as usize].as_dvec3();
            DVec2::new(p.y - f64::from(low.y * EDGE) - 0.5, p.z - f64::from(low.z * EDGE) - 0.5) - Self::OFF
        };
        for (t, _) in triangles.iter().zip(closed).filter(|(_, c)| **c) {
            let p = t.map(flat);
            // Both triangles at an edge work it out from the same end, so that
            // a row goes through exactly one of them.
            let side = |a: usize, b: usize, q: DVec2| {
                let (first, last, way) = if t[a] < t[b] { (p[a], p[b], 1.) } else { (p[b], p[a], -1.) };
                let e = (last - first).perp_dot(q - first);
                (if e == 0. { 1e-300 } else { e }) * way
            };
            let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
            let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            let x = t.map(|i| f64::from(corners[i as usize].x));
            for z in (lo.y.ceil().max(0.) as i32)..=(hi.y.floor().min(f64::from(deep - 1)) as i32) {
                for y in (lo.x.ceil().max(0.) as i32)..=(hi.x.floor().min(f64::from(tall - 1)) as i32) {
                    let q = DVec2::new(f64::from(y), f64::from(z));
                    let e = [side(1, 2, q), side(2, 0, q), side(0, 1, q)];
                    if e.iter().all(|e| *e > 0.) || e.iter().all(|e| *e < 0.) {
                        let all = e[0] + e[1] + e[2];
                        let x = if all.abs() > 1e-30 { (e[0] * x[0] + e[1] * x[1] + e[2] * x[2]) / all } else { x[0] };
                        list[(z * tall + y) as usize].push((x as f32, if area > 0. { 1 } else { -1 }));
                    }
                }
            }
        }
        for row in &mut list {
            row.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        Self { low, size, list }
    }
    fn inside(&self, c: IVec3) -> bool {
        let p = c - self.low * EDGE;
        if p.min_element() < 0 || p.y >= self.size.y * EDGE || p.z >= self.size.z * EDGE {
            return false;
        }
        let x = c.x as f32 + 0.5;
        self.list[(p.z * self.size.y * EDGE + p.y) as usize].iter().take_while(|h| h.0 <= x).map(|h| h.1).sum::<i32>() != 0
    }
}

impl Field {
    /// The cells within `band` cells of a model, which may have cells up to
    /// that far around it. With `wall`, no two cells of air that touch have a
    /// bit of the surface between them: where they would, the nearer one
    /// becomes solid.
    pub fn new(s: &Stand, band: f32, wall: bool) -> Result<Self, String> {
        let (mesh, closed) = (&s.solid.mesh, &s.solid.closed);
        let (corners, speeds) = mesh.at(s.time);
        let place = |p: Vec3| s.turn * (p * s.scale);
        let corners: Vec<Vec3> = corners.into_iter().map(|p| (place(p) + s.at) / s.cell).collect();
        let speeds: Vec<Vec3> = speeds.into_iter().map(|v| place(v) * s.pace + s.speed).collect();
        let triangles = &mesh.triangles;
        let Some((lo, hi)) = triangles.iter().flatten().map(|i| corners[*i as usize]).map(|p| (p, p)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) else { return Ok(Self::default()) };
        let brick = |p: Vec3| (p / EDGE as f32).floor().as_ivec3();
        if !(lo.is_finite() && hi.is_finite()) || (hi - lo).max_element() > 1e7 {
            return Err("a model is larger than any grid".into());
        }
        let (low, high) = (brick(lo - band - 1.), brick(hi + band + 1.));
        let size = high - low + 1;
        let many = size.as_i64vec3().element_product() as usize;
        if many > ROOM {
            return Err(format!("a model is {} by {} by {} cells large, which is too many. Use larger cells", size.x * EDGE, size.y * EDGE, size.z * EDGE));
        }
        let number = |b: IVec3| { let k = b - low; (k.x + size.x * (k.y + size.y * k.z)) as usize };
        let of = |t: &[u32; 3]| t.map(|i| corners[i as usize]);
        // The triangles that each brick has to look at.
        let mut near: Vec<Vec<u32>> = vec![vec![]; many];
        let half = EDGE as f32 * 0.5;
        for (n, t) in triangles.iter().enumerate() {
            let [a, b, c] = of(t);
            let (from, to) = (brick(a.min(b).min(c) - band), brick(a.max(b).max(c) + band));
            let normal = (b - a).cross(c - a).normalize_or_zero();
            let reach = half * normal.abs().element_sum() + band;
            for z in from.z..=to.z {
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        let k = IVec3::new(x, y, z);
                        let middle = (k.as_vec3() + 0.5) * EDGE as f32;
                        if (middle - a).dot(normal).abs() <= reach {
                            near[number(k)].push(n as u32);
                        }
                    }
                }
            }
        }
        let rows = Rows::new(low, size, &corners, triangles, closed);
        let list: Vec<usize> = (0..many).filter(|n| !near[*n].is_empty()).collect();
        let first = |n: usize| { let (n, s) = (n as i32, size); (low + IVec3::new(n % s.x, n / s.x % s.y, n / (s.x * s.y))) * EDGE };
        let spot = |i: usize| IVec3::new(i as i32 % EDGE, i as i32 / EDGE % EDGE, i as i32 / (EDGE * EDGE));
        // How far, and which triangle.
        let raw: Vec<Vec<(f32, u32)>> = threads(list.len(), |k| {
            let from = first(list[k]);
            let mut out = vec![(band * band, u32::MAX); CELLS];
            for n in &near[list[k]] {
                let t = of(&triangles[*n as usize]);
                let normal = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
                let (lo, hi) = (t[0].min(t[1]).min(t[2]) - band - 0.5, t[0].max(t[1]).max(t[2]) + band - 0.5);
                let (lo, hi) = ((lo.ceil().as_ivec3() - from).max(IVec3::ZERO), (hi.floor().as_ivec3() - from).min(IVec3::splat(EDGE - 1)));
                for z in lo.z..=hi.z {
                    for y in lo.y..=hi.y {
                        for x in lo.x..=hi.x {
                            let p = (from + IVec3::new(x, y, z)).as_vec3() + 0.5;
                            let best = &mut out[(x + EDGE * (y + EDGE * z)) as usize];
                            if (p - t[0]).dot(normal).powi(2) > best.0 {
                                continue;
                            }
                            let w = nearest(p, t);
                            let d = p.distance_squared(t[0] * w.x + t[1] * w.y + t[2] * w.z);
                            if d < best.0 {
                                *best = (d, *n);
                            }
                        }
                    }
                }
            }
            for (i, (d, _)) in out.iter_mut().enumerate() {
                let far = d.sqrt();
                // A cell right on a face where two parts meet is inside too.
                *d = if rows.inside(from + spot(i)) { -far.max(1e-3) } else { far };
            }
            out
        });
        let mut place_of = vec![u32::MAX; many];
        list.iter().enumerate().for_each(|(k, n)| place_of[*n] = k as u32);
        let far = |c: IVec3| {
            let k = c.div_euclid(IVec3::splat(EDGE)) - low;
            if k.min_element() < 0 || (size - k).min_element() <= 0 {
                return band;
            }
            let l = c.rem_euclid(IVec3::splat(EDGE));
            match place_of[number(k + low)] {
                u32::MAX => if rows.inside(c) { -band } else { band },
                n => raw[n as usize][(l.x + EDGE * (l.y + EDGE * l.z)) as usize].0,
            }
        };
        // Two cells of air that touch, even at a corner, are at most so far
        // from a surface between them.
        const REACH: f32 = 0.8661;
        let mut added: Vec<Vec<usize>> = if wall {
            threads(list.len(), |k| {
                let from = first(list[k]);
                let mut out = vec![];
                for (i, (d, _)) in raw[k].iter().enumerate().filter(|(_, r)| r.0 >= 0. && r.0 <= 2. * REACH) {
                    let c = from + spot(i);
                    let p = c.as_vec3() + 0.5;
                    let parted = (0..27).filter(|n| *n != 13).any(|n| {
                        let o = c + IVec3::new(n % 3, n / 3 % 3, n / 9) - 1;
                        let other = far(o);
                        // The nearer of the two, or the first of two alike.
                        let own = *d < other || (*d == other && (c.z, c.y, c.x) < (o.z, o.y, o.x));
                        other >= 0. && own && {
                            let q = o.as_vec3() + 0.5;
                            let (lo, hi) = (p.min(q) - 1e-3, p.max(q) + 1e-3);
                            near[list[k]].iter().map(|t| of(&triangles[*t as usize])).any(|t| {
                                t[0].min(t[1]).min(t[2]).cmple(hi).all() && t[0].max(t[1]).max(t[2]).cmpge(lo).all() && through(p, q, t)
                            })
                        }
                    });
                    if parted {
                        out.push(i);
                    }
                }
                out
            })
        } else {
            vec![]
        };
        let mut out = Self { low: low.to_array(), size: size.to_array(), table: vec![0; many], cells: Vec::with_capacity(list.len() * CELLS), thin: added.iter().map(Vec::len).sum() };
        for (n, (code, at)) in out.table.iter_mut().zip(&place_of).enumerate() {
            *code = if *at != u32::MAX { *at + 2 } else { u32::from(rows.inside(first(n) + EDGE / 2)) };
        }
        added.resize(list.len(), vec![]);
        for ((k, n), added) in list.iter().enumerate().zip(added) {
            let from = first(*n);
            let start = out.cells.len();
            for (i, (d, t)) in raw[k].iter().enumerate() {
                let mut v = s.speed;
                if *t != u32::MAX && mesh.moves() {
                    let ids = triangles[*t as usize];
                    let w = nearest((from + spot(i)).as_vec3() + 0.5, of(&ids));
                    v = speeds[ids[0] as usize] * w.x + speeds[ids[1] as usize] * w.y + speeds[ids[2] as usize] * w.z;
                }
                out.cells.push([v.x, v.y, v.z, *d]);
            }
            for i in added {
                out.cells[start + i][3] = -0.25;
            }
        }
        Ok(out)
    }
    /// How far a cell is from the surface, in cells.
    pub fn get(&self, c: [i32; 3]) -> f32 {
        let c = IVec3::from(c);
        let (k, l) = (c.div_euclid(IVec3::splat(EDGE)) - IVec3::from(self.low), c.rem_euclid(IVec3::splat(EDGE)));
        let n = IVec3::from(self.size);
        if k.min_element() < 0 || (n - k).min_element() <= 0 {
            return f32::MAX;
        }
        match self.table[(k.x + n.x * (k.y + n.y * k.z)) as usize] {
            0 => f32::MAX,
            1 => f32::MIN,
            at => self.cells[(at as usize - 2) * CELLS + (l.x + EDGE * (l.y + EDGE * l.z)) as usize][3],
        }
    }
    /// Bricks with a cell that is nearer than this, or inside.
    pub fn within(&self, reach: f32) -> Vec<[i32; 3]> {
        let n = self.size;
        let near = |code: u32| match code {
            0 => false,
            1 => true,
            at => self.cells[(at as usize - 2) * CELLS..][..CELLS].iter().any(|c| c[3] < reach),
        };
        self.table.iter().enumerate().filter(|(_, c)| near(**c)).map(|(i, _)| { let i = i as i32; [self.low[0] + i % n[0], self.low[1] + i / n[0] % n[1], self.low[2] + i / (n[0] * n[1])] }).collect()
    }
    /// The highest speed of any bit of the surface.
    pub fn fastest(&self) -> f32 {
        self.cells.iter().map(|c| Vec3::new(c[0], c[1], c[2]).length()).fold(0., f32::max)
    }
}

/// How thick the walls of closed surfaces are, from a point of each triangle
/// straight in to the other side: the thickness that a twentieth of the area
/// stays below. None if nothing is closed.
fn thickness(mesh: &Mesh, closed: &[bool]) -> Option<f32> {
    let corners: Vec<Vec3> = mesh.poses.first()?.iter().map(|p| Vec3::from(*p)).collect();
    let all: Vec<[Vec3; 3]> = mesh.triangles.iter().zip(closed).filter(|(_, c)| **c).map(|(t, _)| t.map(|i| corners[i as usize])).collect();
    let area = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).length();
    let sum: f32 = all.iter().map(area).sum();
    // Points evenly over the area.
    const POINTS: usize = 400;
    let mut picks = vec![];
    let mut seen = 0.;
    for t in &all {
        seen += area(t);
        while ((picks.len() as f32 + 0.5) / POINTS as f32) * sum < seen && picks.len() < POINTS {
            picks.push(*t);
        }
    }
    let mut found = threads(picks.len(), |k| {
        let t = picks[k];
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        // Not the middle, where a facing triangle may have its edge.
        let p = t[0] * 0.38 + t[1] * 0.35 + t[2] * 0.27;
        let size = (corners.iter().fold(Vec3::MIN, |a, b| a.max(*b)) - corners.iter().fold(Vec3::MAX, |a, b| a.min(*b))).length();
        let from = p - n * size * 1e-5;
        let way = -n * size;
        all.iter()
            .filter_map(|[a, b, c]| {
                let (ab, ac) = (*b - *a, *c - *a);
                let m = ab.cross(ac);
                let d = -way.dot(m);
                if d.abs() < 1e-20 {
                    return None;
                }
                let ap = from - *a;
                let (t, e) = (ap.dot(m) / d, ap.cross(way) / d);
                let (v, w) = (ac.dot(e), -ab.dot(e));
                (t > 0. && v >= 0. && w >= 0. && v + w <= 1.).then_some(t * size)
            })
            .fold(f32::MAX, f32::min)
    });
    found.sort_by(f32::total_cmp);
    found.get(found.len() / 20).copied().filter(|t| *t < f32::MAX)
}
