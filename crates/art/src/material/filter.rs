//! Filter masked material pairs together. Preserve raw low-pass alpha
//! separately from compensation so quantization cannot accumulate.
use super::{ALPHA, CUTOUT, Tile, downsample};

pub fn covered(pixels: &[u8]) -> f32 {
    pixels.chunks_exact(4).filter(|p| p[3] >= 128).count() as f32 / (pixels.len() / 4).max(1) as f32
}

/// Closest rank to the original coverage. Break ties in favor of the
/// smallest change and clamp amplification at the extreme end of the chain.
pub fn match_coverage(pixels: &mut [u8], goal: f32) {
    let mut hist = [0usize; 256];
    for p in pixels.chunks_exact(4) {
        hist[p[3] as usize] += 1;
    }
    let target = (goal * (pixels.len() / 4) as f32).round() as usize;
    let mut count = 0usize;
    let mut best = (usize::MAX, 0, 128);
    for t in (40usize..256).rev() {
        count += hist[t];
        best = best.min((count.abs_diff(target), t.abs_diff(128), t));
    }
    let t = best.2;
    if t != 128 {
        for p in pixels.chunks_exact_mut(4) {
            p[3] = ((p[3] as usize * 128) / t).min(255) as u8;
        }
    }
}

/// Extend neighboring material data into transparent texels before JPEG
/// packing and bilinear filtering. Never change alpha, including for padding.
pub fn pad(color: &mut [u8], response: &mut [u8], edge: usize) {
    for index in 0..edge * edge {
        if color[4 * index + 3] != 0 {
            continue;
        }
        let (x, y) = (index % edge, index / edge);
        let mut best = 0;
        let mut source = 0;
        for j in y.saturating_sub(1)..=(y + 1).min(edge - 1) {
            for i in x.saturating_sub(1)..=(x + 1).min(edge - 1) {
                let at = 4 * (j * edge + i);
                if color[at + 3] > best {
                    best = color[at + 3];
                    source = at;
                }
            }
        }
        if best > 0 {
            color.copy_within(source..source + 3, 4 * index);
            response.copy_within(source..source + 4, 4 * index);
        }
    }
}
/// Alpha-weighted linear-light color and parameter averages. Transparent
/// neighbors do not contribute their tangent normals, metal or roughness.
pub fn reduce(color: &mut Vec<u8>, response: &mut Vec<u8>, n: usize) {
    let half = n / 2;
    for y in 0..half {
        for x in 0..half {
            let base = 8 * (y * n + x);
            let dest = 4 * (y * half + x);
            let ids = [base, base + 4, base + n * 4, base + n * 4 + 4];
            let weights = ids.map(|p| color[p + 3] as u32);
            let sum = weights.iter().sum::<u32>();
            let (weights, den) = if sum == 0 {
                ([1; 4], 4)
            } else {
                (weights, sum)
            };
            for c in 0..4 {
                let mut light = 0u32;
                let mut param = 0u32;
                for k in 0..4 {
                    let i = ids[k] + c;
                    let v = color[i] as u32;
                    light += weights[k] * v * v;
                    param += weights[k] * response[i] as u32;
                }
                color[dest + c] = if c == 3 {
                    ((sum + 2) / 4) as u8
                } else {
                    ((light + den / 2) / den).isqrt() as u8
                };
                response[dest + c] = ((param + den / 2) / den) as u8;
            }
        }
    }
    color.truncate(4 * half * half);
    response.truncate(4 * half * half);
}

impl Tile {
    /// The caller uploads each level immediately. Both streaming paths and
    /// both runtime targets use this implementation.
    pub fn levels(mut self, mut put: impl FnMut(u32, &[u8], &[u8])) {
        let mut n = self.edge as usize;
        let masked = self.flags & ALPHA != 0;
        let coverage = (self.flags & CUTOUT != 0).then(|| covered(&self.color));
        let mut scratch = Vec::new();
        put(n as u32, &self.color, &self.response);
        while n > 1 {
            if masked {
                reduce(&mut self.color, &mut self.response, n);
            } else {
                downsample(&mut self.color, n, true);
                downsample(&mut self.response, n, false);
            }
            n /= 2;
            if let Some(goal) = coverage {
                scratch.clear();
                scratch.extend_from_slice(&self.color);
                match_coverage(&mut scratch, goal);
                put(n as u32, &scratch, &self.response);
            } else {
                put(n as u32, &self.color, &self.response);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_background_cannot_darken_colors_or_change_roughness() {
        let mut color = [vec![219, 171, 25, 255], vec![0, 0, 0, 0].repeat(3)].concat();
        let mut parameter = [vec![113, 122, 199, 9], vec![18, 72, 50, 255].repeat(3)].concat();
        let mut padded = color.clone();
        let mut params = parameter.clone();
        pad(&mut padded, &mut params, 2);
        assert_eq!(padded[4..8], [219, 171, 25, 0]);
        assert_eq!(params[4..8], [113, 122, 199, 9]);
        reduce(&mut color, &mut parameter, 2);
        assert_eq!(color, [219, 171, 25, 64]);
        assert_eq!(parameter, [113, 122, 199, 9]);
    }
    #[test]
    fn cutout_preserves_density_and_blend_keeps_mean() {
        // One 2x2 block has two leaves and two blocks have one each.
        // Alternatively, one has a single leaf per block over varying opacities.
        let mut color = vec![0; 64];
        for (i, v) in [(0, 255), (1, 168), (3, 180), (8, 156)] {
            color[4 * i + 3] = v;
        }
        let tile = |flags| Tile {
            edge: 4,
            flags,
            slot: 0,
            color: color.clone(),
            response: vec![0; 64],
        };
        assert_eq!(covered(&color), 0.25);
        tile(ALPHA | CUTOUT).levels(|n, c, _| {
            if n == 2 {
                assert_eq!(covered(c), 0.25);
                assert_eq!(c[15], 0)
            }
        });
        tile(ALPHA).levels(|n, c, _| {
            if n == 2 {
                assert_eq!(covered(c), 0.);
                assert_eq!(c[3], 106)
            }
        });
    }
    #[test]
    fn full_and_empty_cards_are_fixed_points() {
        for alpha in [0, 255] {
            let mut v = [12, 34, 56, alpha].repeat(16);
            let original = v.clone();
            let goal = covered(&v);
            match_coverage(&mut v, goal);
            assert_eq!(v, original);
        }
    }
}
