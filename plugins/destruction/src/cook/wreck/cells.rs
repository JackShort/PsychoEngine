//! Which piece of a model a point belongs to.
//!
//! The pieces are the cells around the points of an uneven grid. The space is bent by a noise
//! before it is measured, so the borders between cells wander like a real break. Every triangle
//! asks the same function, and so both sides of a break fit without a gap.
pub(super) use crate::wreck::random;
use glam::{DMat3, DVec3, IVec3, UVec3, Vec3};

/// Smooth noise in -1..1 on each axis.
fn noise(seed: u32, p: Vec3) -> Vec3 {
    let base = p.floor();
    let f = p - base;
    let f = f * f * (Vec3::splat(3.) - 2. * f);
    let base = base.as_ivec3();
    let mut out = Vec3::ZERO;
    for i in 0..8 {
        let o = IVec3::new(i & 1, (i >> 1) & 1, i >> 2);
        let w = Vec3::select(o.cmpeq(IVec3::ONE), f, Vec3::ONE - f);
        let v = Vec3::from_array(std::array::from_fn(|k| random(seed, base + o, k as u32 + 7)));
        out += v * (w.x * w.y * w.z);
    }
    out * 2. - Vec3::ONE
}

/// The border between two cells.
pub(super) struct Face {
    /// The third cell along each side, or `u32::MAX` where the grid ends.
    pub beside: Vec<u32>,
    /// The end of each side, among the cells and in metres.
    places: Vec<Vec3>,
    pub corners: Vec<Vec3>,
}
impl Face {
    /// Towards the second cell.
    pub fn normal(&self) -> Vec3 {
        let o = self.corners[0];
        self.corners.windows(2).map(|w| (w[0] - o).cross(w[1] - o)).sum::<Vec3>().normalize_or_zero()
    }
}
pub(super) struct Cells {
    pub origin: Vec3,
    pub size: Vec3,
    pub count: UVec3,
    sites: Vec<Vec3>,
    seed: u32,
    /// Metres by which a break wanders off its plane.
    rough: f32,
}
impl Cells {
    pub fn new(lo: Vec3, hi: Vec3, piece: Vec3, jitter: f32, rough: f32, seed: u32) -> Self {
        let span = (hi - lo).max(Vec3::splat(0.01));
        let count = (span / piece).round().max(Vec3::ONE).as_uvec3();
        // An even grid has corners where eight cells meet, with no order among them.
        let jitter = jitter.max(0.02);
        let mut sites = Vec::with_capacity(count.element_product() as usize);
        for z in 0..count.z as i32 {
            for y in 0..count.y as i32 {
                for x in 0..count.x as i32 {
                    let at = IVec3::new(x, y, z);
                    let r = Vec3::from_array(std::array::from_fn(|k| random(seed, at, k as u32) * 2. - 1.));
                    // Storeys break near their floors, so the grid stays straighter upwards.
                    sites.push(at.as_vec3() + 0.5 + r * jitter * Vec3::new(1., 0.6, 1.));
                }
            }
        }
        Self { origin: lo, size: span / count.as_vec3(), count, sites, seed, rough }
    }
    /// How many cells hold a part of one of these boxes, borders taken as straight.
    pub fn filled(&self, boxes: impl Iterator<Item = (Vec3, Vec3)>) -> usize {
        let mut held = vec![false; self.count.element_product() as usize];
        let most = self.count.as_ivec3() - 1;
        for (lo, hi) in boxes {
            // What only grazes a cell makes no piece of its own.
            let inset = ((hi - lo) * 0.5).min(self.size * 0.15);
            let from = ((lo + inset - self.origin) / self.size).floor().as_ivec3().clamp(IVec3::ZERO, most);
            let to = ((hi - inset - self.origin) / self.size).floor().as_ivec3().clamp(IVec3::ZERO, most);
            for z in from.z..=to.z {
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        held[(x + self.count.x as i32 * (y + self.count.y as i32 * z)) as usize] = true;
                    }
                }
            }
        }
        held.iter().filter(|h| **h).count()
    }
    /// The place of a point among the sites, in cells.
    fn bend(&self, p: Vec3) -> Vec3 {
        let wide = noise(self.seed ^ 0x51, p / 2.3) * 0.65;
        let fine = noise(self.seed ^ 0xa7, p / 0.71) * 0.35;
        (p + (wide + fine) * self.rough - self.origin) / self.size
    }
    fn id(&self, at: IVec3) -> Option<usize> {
        let n = self.count.as_ivec3();
        (at.cmpge(IVec3::ZERO).all() && at.cmplt(n).all()).then(|| (at.x + n.x * (at.y + n.y * at.z)) as usize)
    }
    /// The nearest site and the second one, with their squared distances in cells.
    fn nearest(&self, p: Vec3) -> [(u32, f32); 2] {
        let q = self.bend(p);
        let home = q.floor().as_ivec3().clamp(IVec3::ZERO, self.count.as_ivec3() - 1);
        let mut best = [(u32::MAX, f32::MAX); 2];
        for z in -2..=2 {
            for y in -2..=2 {
                for x in -2..=2 {
                    let Some(i) = self.id(home + IVec3::new(x, y, z)) else { continue };
                    let d = self.sites[i].distance_squared(q);
                    if d < best[0].1 {
                        best = [(i as u32, d), best[0]];
                    } else if d < best[1].1 {
                        best[1] = (i as u32, d);
                    }
                }
            }
        }
        best
    }
    pub fn at(&self, p: Vec3) -> u32 {
        self.nearest(p)[0].0
    }
    /// The squared distance to a site. The lowest one owns the point.
    pub fn reach(&self, p: Vec3, site: u32) -> f32 {
        self.sites[site as usize].distance_squared(self.bend(p))
    }
    /// Whether a border may cross a ball around a point, in metres.
    pub fn border(&self, p: Vec3, radius: f32) -> bool {
        let [a, b] = self.nearest(p);
        if b.0 == u32::MAX {
            return false;
        }
        // The border is a plane between the two sites. Its slope turns cells into metres.
        let way = self.sites[b.0 as usize] - self.sites[a.0 as usize];
        (b.1 - a.1) * 0.5 / (way / self.size).length().max(1e-6) < radius
    }
    /// Metres between breaks, along the axes that have any.
    pub fn pitch(&self) -> f32 {
        let along = |all: bool| (0..3).filter(|&k| all || self.count[k] > 1).map(|k| self.size[k]).fold(f32::MAX, f32::min);
        let some = along(false);
        if some == f32::MAX { along(true) } else { some }
    }
    /// The point that lies in the given place among the cells.
    fn unbend(&self, q: Vec3) -> Vec3 {
        let flat = q * self.size + self.origin;
        let mut p = flat;
        for _ in 0..16 {
            let off = self.bend(p) - q;
            p -= off * self.size * 0.7;
        }
        // Where the noise folds, no point fits and the straight place will do.
        if (self.bend(p) - q).length() < 0.05 { p } else { flat }
    }
    /// Where four cells meet, the same in whatever order they are named.
    fn corner(&self, mut four: [u32; 4]) -> Option<Vec3> {
        four.sort_unstable();
        let s = four.map(|i| self.sites[i as usize].as_dvec3());
        let rows = [s[1] - s[0], s[2] - s[0], s[3] - s[0]];
        let m = DMat3::from_cols(rows[0], rows[1], rows[2]).transpose();
        let half = DVec3::new(rows[0].length_squared(), rows[1].length_squared(), rows[2].length_squared()) * 0.5;
        (m.determinant().abs() > 1e-9).then(|| (s[0] + m.inverse() * half).as_vec3())
    }
    /// The border between two cells: a polygon that turns to the left seen from the second cell.
    /// None if they do not touch, or if it runs out of the grid.
    pub fn face(&self, a: u32, b: u32) -> Option<Face> {
        // Exact enough that all borders that end in one corner see the same cells there.
        let (sa, sb) = (self.sites[a as usize].as_dvec3(), self.sites[b as usize].as_dvec3());
        let n = (sb - sa).normalize();
        let (middle, u) = ((sa + sb) * 0.5, n.any_orthonormal_vector());
        let v = n.cross(u);
        let far = 2. * f64::from(self.count.max_element()) + 8.;
        let mut ring: Vec<(DVec3, u32)> =
            [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| (middle + (u * x + v * y) * far, u32::MAX)).to_vec();
        let home = middle.floor().as_ivec3();
        for z in -3..=3 {
            for y in -3..=3 {
                for x in -3..=3 {
                    let Some(c) = self.id(home + IVec3::new(x, y, z)) else { continue };
                    if c as u32 == a || c as u32 == b || ring.len() < 3 {
                        continue;
                    }
                    let sc = self.sites[c].as_dvec3();
                    let past = |q: DVec3| q.distance_squared(sa) - q.distance_squared(sc);
                    let mut next = Vec::with_capacity(ring.len() + 1);
                    for k in 0..ring.len() {
                        let (p, q) = (ring[k], ring[(k + 1) % ring.len()]);
                        let (f, g) = (past(p.0), past(q.0));
                        if f <= 0. {
                            next.push(p);
                        }
                        if (f <= 0.) != (g <= 0.) {
                            let at = p.0 + (q.0 - p.0) * (f / (f - g));
                            next.push((at, if f <= 0. { c as u32 } else { p.1 }));
                        }
                    }
                    ring = next;
                }
            }
        }
        if ring.len() < 3 {
            return None;
        }
        let n = ring.len();
        let mut face = Face { beside: ring.iter().map(|r| r.1).collect(), places: vec![], corners: vec![] };
        for k in 0..n {
            // The corner after side k.
            let (c, d) = (ring[k].1, ring[(k + 1) % n].1);
            let q = (c != u32::MAX && d != u32::MAX && c != d).then(|| self.corner([a, b, c, d])).flatten().unwrap_or(ring[(k + 1) % n].0.as_vec3());
            face.places.push(q);
            face.corners.push(self.unbend(q));
        }
        Some(face)
    }
    /// How far along a side of a face a point lies.
    pub fn along(&self, face: &Face, side: usize, p: Vec3) -> f32 {
        let from = face.places[(side + face.places.len() - 1) % face.places.len()];
        (self.bend(p) - from).dot((face.places[side] - from).normalize_or_zero())
    }
    pub fn len(&self) -> u32 {
        self.sites.len() as u32
    }
    /// Cells that may touch a cell and come after it.
    pub fn after(&self, a: u32) -> impl Iterator<Item = u32> + '_ {
        let n = self.count;
        let at = IVec3::new((a % n.x) as i32, (a / n.x % n.y) as i32, (a / n.x / n.y) as i32);
        (0..125).map(|i| IVec3::new(i % 5, i / 5 % 5, i / 25) - 2).filter_map(move |o| self.id(at + o)).map(|i| i as u32).filter(move |&b| b > a)
    }
    /// Move a point along `n` onto the border between two sites.
    pub fn settle(&self, mut p: Vec3, n: Vec3, a: u32, b: u32) -> Vec3 {
        let gap = |p: Vec3| self.reach(p, a) - self.reach(p, b);
        let start = p;
        for _ in 0..4 {
            let g = gap(p);
            let slope = (gap(p + n * 0.02) - gap(p - n * 0.02)) / 0.04;
            if slope.abs() < 1e-4 {
                break;
            }
            p -= n * (g / slope).clamp(-0.2, 0.2);
        }
        if p.distance(start) > 1.5 * self.rough + 0.05 { start } else { p }
    }
}
