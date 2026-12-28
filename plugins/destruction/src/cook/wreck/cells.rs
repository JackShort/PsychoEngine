//! Which piece of a model a point belongs to.
//!
//! The pieces are the cells around Voronoi sites (jittered grid, staggered masonry, directional
//! anisotropic grain, focal clustered sites, or concentric radial rings & spokes). Space may be
//! bent by 3D noise before measuring distance, so break borders wander organically without gaps.
pub(super) use crate::wreck::random;
use super::MOST_CELLS;
use anyhow::{Result, ensure};
use glam::{DMat3, DVec3, IVec3, Mat3, UVec3, Vec3};
use std::f32::consts::TAU;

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
    /// When `Some`, arbitrary site lists (Clustered / Radial) use bucket lookup instead of 1:1 grid IDs.
    buckets: Option<Vec<Vec<u32>>>,
    /// Optional anisotropic metric transform for Directional (wood/splinter) fracturing.
    aniso: Mat3,
    aniso_inv: Mat3,
    seed: u32,
    /// Metres by which a break wanders off its plane.
    rough: f32,
}
// Check before reserving or generating sites. The dimensions of an imported model
// need not fit in the cell index, even when every recipe length is in range.
fn grid_count(span: Vec3, piece: Vec3) -> Result<UVec3> {
    let count = (span / piece).round().max(Vec3::ONE).as_uvec3();
    let n = u128::from(count.x) * u128::from(count.y) * u128::from(count.z);
    ensure!(n <= u128::from(MOST_CELLS), "a grid of {n} cells is over the limit of {MOST_CELLS}. Use larger pieces");
    Ok(count)
}

// Keep the inset within thin or flat source meshes.
fn inset(p: Vec3, lo: Vec3, hi: Vec3, margin: f32) -> Vec3 {
    let d = ((hi - lo) * 0.5).min(Vec3::splat(margin));
    p.max(lo + d).min(hi - d).clamp(lo, hi)
}

impl Cells {
    pub fn new(lo: Vec3, hi: Vec3, piece: Vec3, jitter: f32, rough: f32, seed: u32) -> Result<Self> {
        let span = (hi - lo).max(Vec3::splat(0.01));
        let count = grid_count(span, piece)?;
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
        Ok(Self {
            origin: lo,
            size: span / count.as_vec3(),
            count,
            sites,
            buckets: None,
            aniso: Mat3::IDENTITY,
            aniso_inv: Mat3::IDENTITY,
            seed,
            rough,
        })
    }

    /// Staggered brick/masonry courses: straighter bed joints with alternating half-block stagger.
    pub fn masonry(lo: Vec3, hi: Vec3, piece: Vec3, stagger: f32, jitter: f32, rough: f32, seed: u32) -> Result<Self> {
        let span = (hi - lo).max(Vec3::splat(0.01));
        let count = grid_count(span, piece)?;
        let j = jitter.clamp(0.015, 0.25);
        let st = stagger.clamp(0., 0.75);
        let mut sites = Vec::with_capacity(count.element_product() as usize);
        for z in 0..count.z as i32 {
            for y in 0..count.y as i32 {
                let shift = if y & 1 == 1 { st } else { 0. };
                for x in 0..count.x as i32 {
                    let at = IVec3::new(x, y, z);
                    let r = Vec3::from_array(std::array::from_fn(|k| random(seed, at, k as u32) * 2. - 1.));
                    let px = (x as f32 + 0.5 + shift + r.x * j).clamp(0.05, count.x as f32 - 0.05);
                    let py = y as f32 + 0.5 + r.y * j * 0.2;
                    let pz = (z as f32 + 0.5 + shift * 0.5 + r.z * j).clamp(0.05, count.z as f32 - 0.05);
                    sites.push(Vec3::new(px, py, pz));
                }
            }
        }
        Ok(Self {
            origin: lo,
            size: span / count.as_vec3(),
            count,
            sites,
            buckets: None,
            aniso: Mat3::IDENTITY,
            aniso_inv: Mat3::IDENTITY,
            seed,
            rough: rough * 0.35,
        })
    }

    /// Anisotropic Voronoi stretched along `grain` by `elongation` (ideal for wood/timber splinters).
    pub fn directional(lo: Vec3, hi: Vec3, piece: Vec3, grain: Vec3, elongation: f32, jitter: f32, rough: f32, seed: u32) -> Result<Self> {
        let g = grain.normalize_or(Vec3::Y);
        let e = elongation.clamp(1.0, 16.0);
        // Compress space along `grain` by `1/e` before distance checks => pieces elongate along `grain`.
        let outer = Mat3::from_cols(g * g.x, g * g.y, g * g.z);
        let aniso = Mat3::IDENTITY + outer * (1.0 / e - 1.0);
        let aniso_inv = Mat3::IDENTITY + outer * (e - 1.0);
        // The metric is linear. Only the projected bounds are needed.
        let mut alo = Vec3::MAX;
        let mut ahi = Vec3::MIN;
        for k in 0..8 {
            let corner = Vec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2]);
            let q = aniso * corner;
            alo = alo.min(q);
            ahi = ahi.max(q);
        }
        let mut out = Self::new(alo, ahi, piece, jitter, rough, seed)?;
        out.aniso = aniso;
        out.aniso_inv = aniso_inv;
        Ok(out)
    }

    /// Build arbitrary Voronoi cells with spatial bucket acceleration (used by Clustered & Radial).
    fn from_world_sites(lo: Vec3, hi: Vec3, world_sites: Vec<Vec3>, ref_size: Vec3, rough: f32, seed: u32) -> Self {
        let span = (hi - lo).max(Vec3::splat(0.01));
        let count = (span / ref_size).round().clamp(Vec3::ONE, Vec3::splat(32.)).as_uvec3();
        let size = span / count.as_vec3();
        let mut sites = Vec::with_capacity(world_sites.len());
        let mut buckets = vec![Vec::new(); count.element_product() as usize];
        let most = count.as_ivec3() - 1;
        for (idx, wp) in world_sites.into_iter().enumerate() {
            let q = (wp - lo) / size;
            let cell = q.floor().as_ivec3().clamp(IVec3::ZERO, most);
            let bi = (cell.x + count.x as i32 * (cell.y + count.y as i32 * cell.z)) as usize;
            buckets[bi].push(idx as u32);
            sites.push(q);
        }
        Self {
            origin: lo,
            size,
            count,
            sites,
            buckets: Some(buckets),
            aniso: Mat3::IDENTITY,
            aniso_inv: Mat3::IDENTITY,
            seed,
            rough,
        }
    }

    /// Clustered Voronoi: coarse base coverage plus dense focal fracture sites around `centers`.
    pub fn clustered(
        lo: Vec3,
        hi: Vec3,
        piece: Vec3,
        centers: &[Vec3],
        spread: f32,
        target_pieces: u32,
        jitter: f32,
        rough: f32,
        seed: u32,
    ) -> Result<Self> {
        let coarse = piece * 1.45;
        let base_grid = Self::new(lo, hi, coarse, jitter, rough, seed)?;
        let mut world_sites: Vec<Vec3> = base_grid.sites.iter().map(|&q| q * base_grid.size + base_grid.origin).collect();
        let extra = (target_pieces as usize).saturating_sub(world_sites.len()).max(centers.len() * 6).min(1024);
        let radius = spread.max(piece.min_element() * 0.5);
        for i in 0..extra {
            let c = centers[i % centers.len().max(1)];
            let at = IVec3::new(i as i32, 31, 17);
            let r = Vec3::new(
                random(seed, at, 0) * 2. - 1.,
                random(seed, at, 1) * 2. - 1.,
                random(seed, at, 2) * 2. - 1.,
            );
            let dist = random(seed, at, 3).powf(0.6) * radius;
            let p = inset(c + r.normalize_or(Vec3::X) * dist, lo, hi, 0.01);
            if world_sites.iter().all(|q| q.distance_squared(p) > 1e-4) {
                world_sites.push(p);
            }
        }
        Ok(Self::from_world_sites(lo, hi, world_sites, piece, rough, seed))
    }

    /// Radial web fracture: concentric rings and angular spokes around `center` orthogonal to `axis`.
    pub fn radial(
        lo: Vec3,
        hi: Vec3,
        center: Vec3,
        axis: Vec3,
        rings: u32,
        spokes: u32,
        jitter: f32,
        rough: f32,
        seed: u32,
    ) -> Self {
        let n = axis.normalize_or(Vec3::Z);
        let u = n.any_orthonormal_vector();
        let v = n.cross(u);
        let span = (hi - lo).max(Vec3::splat(0.01));
        // Scale site insets and duplicate rejection with props smaller
        // than the nominal radius. Fixed centimetre thresholds would
        // discard every spoke of a small, otherwise valid model.
        let scale = (span.max_element() / 0.25).min(1.);
        let max_r = (0..8)
            .map(|k| {
                let c = Vec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2]) - center;
                c.dot(u).hypot(c.dot(v))
            })
            .fold(0.25f32 * scale, f32::max);
        let (ax_lo, ax_hi) = (0..8).fold((f32::MAX, f32::MIN), |(a, b), k| {
            let c = Vec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2]);
            let d = (c - center).dot(n);
            (a.min(d), b.max(d))
        });
        let rings = rings.clamp(1, 32);
        let spokes = spokes.clamp(3, 64);
        let ref_pitch = (max_r / rings as f32).max(0.1 * scale).min(span.max_element());
        let ax_span = (ax_hi - ax_lo).max(0.01);
        let layers = ((ax_span / (ref_pitch * 1.5)).round() as u32).clamp(1, 8);
        let mut world_sites = Vec::with_capacity(((rings * spokes + 1) * layers) as usize);
        let j = jitter.clamp(0.01, 0.35);
        for l in 0..layers {
            let ax_pos = ax_lo + (l as f32 + 0.5) / layers as f32 * ax_span;
            let twist = l as f32 * 0.43;
            let hub_off = Vec3::new(
                random(seed, IVec3::new(l as i32, 7, 13), 0) - 0.5,
                random(seed, IVec3::new(l as i32, 7, 13), 1) - 0.5,
                random(seed, IVec3::new(l as i32, 7, 13), 2) - 0.5,
            ) * (ref_pitch * 0.08);
            let hub = center + n * ax_pos + hub_off;
            world_sites.push(inset(hub, lo, hi, 0.01 * scale));
            for r in 0..rings {
                let rad = ((r as f32 + 0.55) / rings as f32) * max_r * 0.85;
                for s in 0..spokes {
                    let at = IVec3::new(r as i32, s as i32, l as i32 + 53);
                    let dr = (random(seed, at, 0) * 2. - 1.) * j * (max_r / rings as f32) * 0.35;
                    let da = (random(seed, at, 1) * 2. - 1.) * j * (TAU / spokes as f32) * 0.3;
                    let dz = (random(seed, at, 2) * 2. - 1.) * (ax_span / layers as f32) * 0.14;
                    let ang = twist + (s as f32 + 0.5) / spokes as f32 * TAU + da;
                    let spoke = center + n * (ax_pos + dz) + (u * ang.cos() + v * ang.sin()) * (rad + dr).max(0.02 * scale);
                    let p = inset(spoke, lo, hi, 0.02 * scale);
                    if world_sites.iter().all(|q| q.distance_squared(p) > 1e-3 * scale * scale) {
                        world_sites.push(p);
                    }
                }
            }
        }
        let _ = rough;
        Self::from_world_sites(lo, hi, world_sites, Vec3::splat(ref_pitch), 0.0, seed)
    }

    /// How many cells hold a part of one of these boxes, borders taken as straight.
    pub fn filled(&self, boxes: impl Iterator<Item = (Vec3, Vec3)>) -> usize {
        if self.buckets.is_some() {
            return self.sites.len();
        }
        let mut held = vec![false; self.count.element_product() as usize];
        let most = self.count.as_ivec3() - 1;
        for (lo, hi) in boxes {
            let (lo, hi) = if self.aniso != Mat3::IDENTITY {
                let mut alo = Vec3::MAX;
                let mut ahi = Vec3::MIN;
                for k in 0..8 {
                    let c = Vec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2]);
                    let q = self.aniso * c;
                    alo = alo.min(q);
                    ahi = ahi.max(q);
                }
                (alo, ahi)
            } else {
                (lo, hi)
            };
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
        let warped = p + (wide + fine) * self.rough;
        let mapped = if self.aniso != Mat3::IDENTITY { self.aniso * warped } else { warped };
        (mapped - self.origin) / self.size
    }
    fn id(&self, at: IVec3) -> Option<usize> {
        let n = self.count.as_ivec3();
        (at.cmpge(IVec3::ZERO).all() && at.cmplt(n).all()).then(|| (at.x + n.x * (at.y + n.y * at.z)) as usize)
    }
    /// The nearest site and the second one, with their squared distances in cells.
    fn nearest(&self, p: Vec3) -> [(u32, f32); 2] {
        let q = self.bend(p);
        let mut best = [(u32::MAX, f32::MAX); 2];
        if let Some(ref buckets) = self.buckets {
            if self.sites.len() <= 256 {
                for (i, s) in self.sites.iter().enumerate() {
                    let d = s.distance_squared(q);
                    if d < best[0].1 {
                        best = [(i as u32, d), best[0]];
                    } else if d < best[1].1 {
                        best[1] = (i as u32, d);
                    }
                }
                return best;
            }
            let home = q.floor().as_ivec3().clamp(IVec3::ZERO, self.count.as_ivec3() - 1);
            // Each larger search revisits the smaller box. Counting the
            // same site twice would invent a border in an empty bucket.
            for radius in [2i32, 4] {
                best = [(u32::MAX, f32::MAX); 2];
                for z in -radius..=radius {
                    for y in -radius..=radius {
                        for x in -radius..=radius {
                            let Some(bi) = self.id(home + IVec3::new(x, y, z)) else { continue };
                            for &i in &buckets[bi] {
                                let d = self.sites[i as usize].distance_squared(q);
                                if d < best[0].1 {
                                    best = [(i, d), best[0]];
                                } else if d < best[1].1 {
                                    best[1] = (i, d);
                                }
                            }
                        }
                    }
                }
                if best[1].0 != u32::MAX {
                    return best;
                }
            }
            best = [(u32::MAX, f32::MAX); 2];
            for (i, s) in self.sites.iter().enumerate() {
                let d = s.distance_squared(q);
                if d < best[0].1 {
                    best = [(i as u32, d), best[0]];
                } else if d < best[1].1 {
                    best[1] = (i as u32, d);
                }
            }
            return best;
        }
        let home = q.floor().as_ivec3().clamp(IVec3::ZERO, self.count.as_ivec3() - 1);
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
        let grad = if self.aniso != Mat3::IDENTITY {
            self.aniso.transpose() * (way / self.size)
        } else {
            way / self.size
        };
        (b.1 - a.1) * 0.5 / grad.length().max(1e-6) < radius
    }
    /// Metres between breaks, along the axes that have any.
    pub fn pitch(&self) -> f32 {
        let along = |all: bool| (0..3).filter(|&k| all || self.count[k] > 1).map(|k| self.size[k]).fold(f32::MAX, f32::min);
        let some = along(false);
        if some == f32::MAX { along(true) } else { some }
    }
    /// The point that lies in the given place among the cells.
    fn unbend(&self, q: Vec3) -> Vec3 {
        let linear = q * self.size + self.origin;
        let flat = if self.aniso != Mat3::IDENTITY { self.aniso_inv * linear } else { linear };
        let mut p = flat;
        for _ in 0..16 {
            let off = (self.bend(p) - q) * self.size;
            let step = if self.aniso != Mat3::IDENTITY { self.aniso_inv * off } else { off };
            p -= step * 0.7;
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
        let n = (sb - sa).normalize_or_zero();
        if n == DVec3::ZERO {
            return None;
        }
        let (middle, u) = ((sa + sb) * 0.5, n.any_orthonormal_vector());
        let v = n.cross(u);
        let far = 2. * f64::from(self.count.max_element()) + 8.;
        let mut ring: Vec<(DVec3, u32)> =
            [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)].map(|(x, y)| (middle + (u * x + v * y) * far, u32::MAX)).to_vec();
        let clip_with = |c: u32, ring: &mut Vec<(DVec3, u32)>| {
            if c == a || c == b || ring.len() < 3 {
                return;
            }
            let sc = self.sites[c as usize].as_dvec3();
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
                    next.push((at, if f <= 0. { c } else { p.1 }));
                }
            }
            *ring = next;
        };
        if self.buckets.is_some() {
            for c in 0..self.sites.len() as u32 {
                clip_with(c, &mut ring);
            }
        } else {
            let home = middle.floor().as_ivec3();
            for z in -3..=3 {
                for y in -3..=3 {
                    for x in -3..=3 {
                        let Some(c) = self.id(home + IVec3::new(x, y, z)) else { continue };
                        clip_with(c as u32, &mut ring);
                    }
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
    pub fn after(&self, a: u32) -> Vec<u32> {
        if self.buckets.is_some() {
            let sa = self.sites[a as usize];
            let mut out = Vec::new();
            for b in (a + 1)..self.sites.len() as u32 {
                if self.sites[b as usize].distance_squared(sa) < 36. {
                    out.push(b);
                }
            }
            return out;
        }
        let n = self.count;
        let at = IVec3::new((a % n.x) as i32, (a / n.x % n.y) as i32, (a / n.x / n.y) as i32);
        (0..125)
            .map(|i| IVec3::new(i % 5, i / 5 % 5, i / 25) - 2)
            .filter_map(|o| self.id(at + o))
            .map(|i| i as u32)
            .filter(|&b| b > a)
            .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wider_bucket_search_never_counts_the_first_site_twice() {
        let first = Vec3::splat(0.5);
        for x in [3.5, 8.5] {
            let mut sites = vec![first, Vec3::new(x, 0.5, 0.5)];
            sites.extend((0..255).map(|i| Vec3::new(20. + i as f32 * 0.03, 0.5, 0.5)));
            let cells = Cells::from_world_sites(Vec3::ZERO, Vec3::new(32., 1., 1.), sites, Vec3::ONE, 0., 1);
            let [a, b] = cells.nearest(first);
            assert_eq!((a.0, b.0), (0, 1));
            assert_eq!(b.1, (x - 0.5) * (x - 0.5));
        }
    }

    #[test]
    fn site_margins_cannot_move_a_site_out_of_a_thin_pane() {
        let lo = Vec3::new(-1., 0., 0.);
        let hi = Vec3::new(1., 1., 0.005);
        assert_eq!(inset(hi, lo, hi, 0.02), Vec3::new(0.98, 0.98, 0.0025));
    }
}
