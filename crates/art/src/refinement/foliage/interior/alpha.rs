//! A bounded opacity estimate for ranking whole source cards. Never changes material bytes.
use crate::material;
pub(crate) struct Alpha {
    edge: usize,
    cutoff: [f32; 2],
    levels: Vec<Vec<u8>>,
    acceleration: Vec<u8>,
}
impl Alpha {
    pub(crate) fn read(packet: &[u8], slot: u8) -> Option<Self> {
        let flags = material::ALPHA | material::LEAVES;
        let mut matching = material::parse(packet)
            .ok()?
            .into_iter()
            .filter(|t| t.slot == u32::from(slot) && t.edge == 256 && t.flags & flags == flags);
        let packet = matching.next()?;
        if matching.next().is_some() {
            return None;
        }
        let tile = packet.decode().ok()?;
        Some(Self::from_tile(tile, slot))
    }
    fn from_tile(tile: material::Tile, slot: u8) -> Self {
        // Match the leaf tiers of main.wgsl threshold(). Cropped grass masks are ineligible.
        let cutoff = match slot {
            19 => [0.442, 0.476],
            21 | 22 => [0.293, 0.148],
            _ => [0.432, 0.335],
        };
        let mut a = Self {
            cutoff,
            edge: tile.edge as usize,
            levels: Vec::new(),
            acceleration: Vec::new(),
        };
        tile.levels(|_, color, _| a.levels.push(color.chunks_exact(4).map(|v| v[3]).collect()));
        a.acceleration = a.bins();
        a
    }
}

// Conservative cache for small mip levels. Each cell is aligned to
// the bilinear breakpoints of the 32-pixel level and all smaller mips.
// A trilinear function attains extrema at corners of its domain. Classify
// the entire cell only when none of these values approach the cutout.
// Boundary cells always use the original sampling path.
const GRID: usize = 64;
// Keep four bins per doubling of squared footprint, from 2^-12 through 2.
const SHIFT: u32 = 21;
const BELOW: u32 = 115 << (23 - SHIFT);
const ABOVE: u32 = 128 << (23 - SHIFT);
impl Alpha {
    fn bins(&self) -> Vec<u8> {
        let n = GRID * GRID;
        let [l, r] = self.cutoff;
        let lower = l.min(r) * 255. - 0.5;
        let upper = l.max(r) * 255. + 0.5;
        let mut table = vec![0; (ABOVE - BELOW) as usize * n];
        for bucket in BELOW..ABOVE {
            let limit = |k| f32::from_bits(k << SHIFT).sqrt();
            let span = [limit(bucket), limit(bucket + 1)];
            let [a, b] = span.map(|s| (s * self.edge as f32).log2() - 0.36);
            if a < 3. {
                continue;
            }
            let mut z = vec![a, b];
            if b.floor() > a.floor() {
                z.push(b.floor())
            }
            let side = GRID + 1;
            let mut bounds = vec![[255f32, 0f32]; side * side];
            for level in z {
                let i = (level as usize).min(self.levels.len() - 1);
                let j = (i + 1).min(self.levels.len() - 1);
                let bias = level - i as f32;
                for (q, t) in bounds.iter_mut().enumerate() {
                    let uv = [q % side, q / side].map(|x| x as f32 / GRID as f32);
                    let low = self.bilerp(uv, i);
                    let interpolated = low + bias * (self.bilerp(uv, j) - low);
                    t[0] = t[0].min(interpolated);
                    t[1] = t[1].max(interpolated);
                }
            }
            for y in 0..GRID {
                for x in 0..GRID {
                    let q = y * side + x;
                    let taps = [q, q + 1, q + side, q + side + 1];
                    let state = if taps.iter().all(|&p| bounds[p][1] < lower) {
                        1
                    } else if taps.iter().all(|&p| bounds[p][0] > upper) {
                        2
                    } else {
                        0
                    };
                    table[(bucket - BELOW) as usize * n + y * GRID + x] = state
                }
            }
        }
        table
    }
    #[inline(always)]
    pub(super) fn accepts(&self, u: f32, v: f32, squared: f32, scale: f32) -> bool {
        let bucket = (squared * scale * scale).to_bits() >> SHIFT;
        if (BELOW..ABOVE).contains(&bucket) {
            let cell = |p: f32| (p * GRID as f32).floor() as i32 as usize & (GRID - 1);
            let j = (bucket - BELOW) as usize * (GRID * GRID) + cell(v) * GRID + cell(u);
            let state = self.acceleration[j];
            if state > 0 {
                return state == 2;
            }
        }
        self.test([u, v], squared.sqrt() * scale)
    }
}

impl Alpha {
    #[inline(always)]
    fn bilerp(&self, uv: [f32; 2], i: usize) -> f32 {
        let edge = self.edge >> i;
        let m = edge - 1;
        let [u, v] = uv.map(|x| x * edge as f32 - 0.5);
        let f = u.floor();
        let g = v.floor();
        let (a, b) = (u - f, v - g);
        let x = f as i32 as usize & m;
        let y = g as i32 as usize & m;
        let q = &self.levels[i];
        let r = x + 1 & m;
        let one =
            |y: usize| f32::from(q[y * edge + x]).mul_add(1. - a, f32::from(q[y * edge + r]) * a);
        (1. - b) * one(y) + b * one(y + 1 & m)
    }
    #[inline(always)]
    fn test(&self, uv: [f32; 2], span: f32) -> bool {
        let z = (span * self.edge as f32).log2() - 0.36;
        let m = self.levels.len() - 1;
        let i = (z as usize).min(m);
        let mul = (z - i as f32).clamp(0., 1.);
        let lo = self.bilerp(uv, i);
        let value = if mul == 0. || i == m {
            lo
        } else {
            let hi = self.bilerp(uv, i + 1);
            lo + mul * (hi - lo)
        };
        let f = ((span - 0.0038) / (0.148 - 0.0038)).clamp(0., 1.);
        let [near, far] = self.cutoff;
        let threshold = (near + (far - near) * f * f * (3. - 2. * f)) * 255.;
        value >= threshold
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_visibility_agrees_with_trilinear_across_mips() {
        let mut color = [70, 100, 30, 255].repeat(256 * 256);
        for (i, p) in color.chunks_exact_mut(4).enumerate() {
            // Broad flat regions exercise both early answers. Sharp textured
            // transitions exercise the original bilinear fallback.
            let x = i % 256;
            let y = i / 256;
            p[3] = if x < 64 {
                0
            } else if x >= 192 {
                255
            } else {
                ((x * 17 + y * 43) % 256) as u8
            };
        }
        for slot in [19, 22, 6] {
            let tile = material::Tile {
                slot: u32::from(slot),
                edge: 256,
                flags: material::ALPHA | material::LEAVES,
                color: color.clone(),
                response: [128, 128, 255, 96].repeat(256 * 256),
            };
            let m = Alpha::from_tile(tile, slot);
            for state in [0, 1, 2] {
                assert!(m.acceleration.contains(&state))
            }
            let mut seed = 1729u32;
            let mut next = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 8) as f32 / 16777216.
            };
            for i in 0..32_768 {
                let u = 4. * next() - 2.;
                let v = if i % 4 == 0 {
                    (i % 257) as f32 / 256.
                } else {
                    next()
                };
                let bucket = (i % (ABOVE - BELOW + 2)) + (BELOW - 1);
                let squared =
                    f32::from_bits((bucket << SHIFT) + (seed_fraction(next()) << (SHIFT - 8)));
                let scale = 0.5 + next();
                assert_eq!(
                    m.accepts(u, v, squared, scale),
                    m.test([u, v], squared.sqrt() * scale)
                );
            }
        }
    }
    fn seed_fraction(f: f32) -> u32 {
        (f * 256.) as u32
    }
    #[test]
    fn projection_tracks_alpha_and_subtracts_existing_support() {
        use super::super::{Patch, weights};
        use crate::{Mesh, VERTEX_BYTES, Vertex};
        let card = |m: &mut Mesh, x: f32, z: f32| {
            let base = m.verts.len() as u32;
            for (u, v) in [(0u16, 0u16), (1, 0), (1, 1), (0, 1)] {
                m.verts.push(Vertex {
                    pos: [x + f32::from(u), f32::from(v), z],
                    uv: [u * 65535, v * 65535],
                    finish: [0, 0, 38, 1],
                    ..Default::default()
                })
            }
            m.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        };
        let mut low = Mesh::default();
        card(&mut low, 0., 0.); // An unrelated range before this prototype.
        card(&mut low, 1.2, 0.);
        let mut high = Mesh::default();
        card(&mut high, 0., 0.);
        let mut groups = [Patch {
            triangles: vec![0, 1],
            bytes: 4 * VERTEX_BYTES + 24,
            ..Default::default()
        }];
        let texture = |a| {
            Alpha::from_tile(
                material::Tile {
                    slot: 6,
                    edge: 256,
                    flags: material::ALPHA | material::LEAVES,
                    color: [50, 50, 40, a].repeat(256 * 256),
                    response: [128, 128, 255, 96].repeat(256 * 256),
                },
                6,
            )
        };
        let clear = texture(0);
        let solid = texture(255);
        let mut estimate = |mask: &Alpha, existing: &[usize]| {
            weights::<4>(
                &low,
                6,
                &high,
                38,
                mask,
                &mut groups,
                existing,
                &mut Default::default(),
            )
            .unwrap()
        };
        assert!(estimate(&clear, &[]).is_empty());
        assert!(!estimate(&solid, &[]).is_empty());
        assert!(estimate(&solid, &[0, 1]).is_empty());
        assert!(groups[0].cells.is_empty());

        // Overhead visibility includes already retained opaque branches.
        // A coincident leaf may not claim the same hole. The extra pass
        // must also honor the remaining upper raster budget.
        use super::super::{OVERHEAD, Pass};
        let mut mixed = high.clone();
        card(&mut mixed, 0., 0.);
        for v in &mut mixed.verts[4..] {
            v.finish[2] = 37;
        }
        let mut overhead = |retained: &[usize], boxes| {
            let mut pass = Pass {
                first: OVERHEAD,
                upper_boxes: boxes,
                ..Default::default()
            };
            weights::<4>(&low, 6, &mixed, 38, &solid, &mut groups, retained, &mut pass)
        };
        assert!(!overhead(&[], 1_000_000).unwrap().is_empty());
        assert!(overhead(&[2, 3], 1_000_000).unwrap().is_empty());
        assert!(overhead(&[2, 3], 0).is_none());

        let mut pass = Pass { first: OVERHEAD, upper_boxes: 1_000_000, ..Pass::default() };
        let mut sample = |p: &mut Pass| {
            weights::<4>(&low, 6, &mixed, 38, &solid, &mut groups, &[2, 3], p)
        };
        assert!(sample(&mut pass).unwrap().is_empty());
        assert!(pass.upper_boxes < 1_000_000);
        pass.first += super::super::UPPER;
        let remaining = pass.upper_boxes;
        assert!(sample(&mut pass).unwrap().is_empty());
        assert!(pass.upper_boxes < remaining);
        pass.upper_boxes = 0;
        assert!(sample(&mut pass).is_none());
    }

    #[test]
    fn invalid_coverage_inputs_are_optional() {
        assert!(Alpha::read(b"broken", 19).is_none());
        assert!(Alpha::read(&[], 22).is_none());
    }
}
