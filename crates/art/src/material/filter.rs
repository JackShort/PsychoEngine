//! Filter masked material pairs together. Preserve raw low-pass alpha
//! separately from compensation so quantization cannot accumulate.
use super::{ALPHA, CUTOUT, Tile, downsample, threshold};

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

/// Alpha, times sixteen, at four samples in the square between a texel and
/// its right, lower and diagonal neighbours, each a quarter texel in from a
/// corner. Texel centres alone miss what the sampler shows: at a low test
/// level the passing region reaches most of the way into the clear texels
/// next to an opaque one, and at a high level it shrinks to a point inside
/// it. Neighbours wrap, as the repeating sampler does.
fn taps(n: usize, x: usize, y: usize, at: impl Fn(usize) -> u32) -> [u32; 4] {
    let (right, below) = ((x + 1) % n, (y + 1) % n);
    let (a, b, c, d) = (at(y * n + x), at(y * n + right), at(below * n + x), at(below * n + right));
    [9 * a + 3 * b + 3 * c + d, 3 * a + 9 * b + c + 3 * d, 3 * a + b + 9 * c + 3 * d, a + 3 * b + 3 * c + 9 * d]
}
/// Share of a square image that passes an alpha test at `level` once the
/// sampler interpolates it.
pub fn sampled_cover(pixels: &[u8], level: u8) -> f32 {
    let n = (pixels.len() / 4).isqrt();
    let bar = 16 * level as u32;
    let mut pass = 0;
    for y in 0..n {
        for x in 0..n {
            pass += taps(n, x, y, |i| pixels[4 * i + 3] as u32).into_iter().filter(|v| *v >= bar).count();
        }
    }
    pass as f32 / (4 * n * n).max(1) as f32
}

/// Alpha value `t` lands on the test level and values keep their spacing
/// around it, so a sample between two mips tests the blend of both against
/// the blend of their two `t`s. The result stops one `reach` below the level
/// and three above, where `reach` is the room on the tighter side. Unbounded,
/// a low level sits at the foot of a block's range and a block codec rounds
/// the soft edge away. Bounded evenly, a dense texel can no longer carry the
/// blend with a sparser mip. Measured on brow, lash and hair cards through
/// BC7, three holds cover within one percent down to 32 texels.
fn remap(t: usize, level: usize) -> [u8; 256] {
    let reach = level.min(255 - level).max(1) as i32;
    std::array::from_fn(|a| (level as i32 + (a as i32 - t as i32).clamp(-reach, 3 * reach)).clamp(0, 255) as u8)
}
/// Hold the sampled cover of a mip at a test level away from one half.
///
/// One value for the whole level keeps its total and the shapes that carry
/// most of it. Paint much sparser than the rest, the tips of long lashes,
/// still goes as the level shrinks: a test passes a texel or fails it.
fn settle(pixels: &mut [u8], goal: f32, level: u8) {
    let n = (pixels.len() / 4).isqrt();
    let level = level.max(1) as usize;
    let count = |t: usize| {
        let map = remap(t, level);
        let bar = 16 * level as u32;
        let mut pass = 0;
        for y in 0..n {
            for x in 0..n {
                pass += taps(n, x, y, |i| map[pixels[4 * i + 3] as usize] as u32).into_iter().filter(|v| *v >= bar).count();
            }
        }
        pass
    };
    // The floor bounds how far a faint mip is amplified, as the half
    // opacity match does.
    let floor = (level * 5).div_ceil(16).max(1);
    // The count falls as `t` rises, so each question below has one answer:
    // the first `t` from which it holds.
    let first = |holds: &dyn Fn(usize) -> bool| {
        let (mut low, mut high) = (floor, 255usize);
        while low < high {
            let mid = (low + high) / 2;
            if holds(count(mid)) {
                high = mid;
            } else {
                low = mid + 1;
            }
        }
        low
    };
    let target = goal * (4 * n * n) as f32;
    // The nearest count from below and the nearest from above. Each holds
    // over a run of `t`, and within the run the value nearest the level
    // changes the mip least: none at all where it already shows the goal.
    let under = first(&|c| c as f32 <= target);
    let kept = count(under);
    let mut best = (kept.abs_diff(target.round() as usize), level.clamp(under, first(&|c| c < kept).max(under + 1) - 1));
    if under > floor {
        let over = count(under - 1);
        let rival = (over.abs_diff(target.round() as usize), level.clamp(first(&|c| c <= over), under - 1));
        if (rival.0, rival.1.abs_diff(level)) < (best.0, best.1.abs_diff(level)) {
            best = rival;
        }
    }
    if best.1 != level {
        let map = remap(best.1, level);
        for p in pixels.chunks_exact_mut(4) {
            p[3] = map[p[3] as usize];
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
        let level = threshold(self.flags);
        // Half opacity counts texel centres, as it always has. Any other
        // level measures what the sampler will show.
        // Half opacity counts texel centres, as it always has. Any other
        // level measures what the sampler will show.
        let coverage = (self.flags & CUTOUT != 0).then(|| {
            if level == 128 { covered(&self.color) } else { sampled_cover(&self.color, level) }
        });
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
                // Half opacity keeps the rank match every earlier stream
                // was filtered with.
                if level == 128 {
                    match_coverage(&mut scratch, goal);
                } else {
                    settle(&mut scratch, goal, level);
                }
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
    /// Thin strands on a clear ground: alpha falls off across two texels,
    /// as an eyelash or a wisp of hair is painted.
    fn strands(edge: usize) -> Vec<u8> {
        let mut color = vec![0u8; 4 * edge * edge];
        for y in 0..edge {
            for x in 0..edge {
                // Slanted lines seven texels apart, about two texels wide.
                let d = ((x + 3 * y / 8) % 7) as f32 - 3.;
                let fade = 1. - (y as f32 / edge as f32).powi(2) * 0.6;
                let alpha = (1.3 - d.abs() * 0.75).clamp(0., 1.) * fade;
                color[4 * (y * edge + x)..][..4].copy_from_slice(&[90, 60, 40, (alpha * 255.) as u8]);
            }
        }
        color
    }
    fn chain(flags: u32, edge: usize) -> Vec<(u32, Vec<u8>)> {
        let mut levels = vec![];
        Tile { edge: edge as u32, flags, slot: 0, color: strands(edge), response: vec![0; 4 * edge * edge] }
            .levels(|n, c, _| levels.push((n, c.to_vec())));
        levels
    }

    #[test]
    fn every_level_keeps_the_cover_of_the_materials_own_test() {
        // The exporter's hair, brow and lash cutoffs and the usual half.
        for cutoff in [0.27f32, 0.055, 0.5, 0.8] {
            let flags = ALPHA | super::super::cutout(cutoff);
            let level = threshold(flags);
            assert_eq!(level, (cutoff * 255.).ceil() as u8);
            let levels = chain(flags, 64);
            // What the shader will show: texel centres at one half, the
            // interpolated field at any other level.
            let covered_at = |c: &[u8], level: u8| if level == 128 { covered(c) } else { sampled_cover(c, level) };
            let full = covered_at(&levels[0].1, level);
            assert!(full > 0.03 && full < 0.9, "{cutoff}: {full}");
            for (n, color) in &levels[1..] {
                // Within two texels of the level or 1.2 percent of the image,
                // down to 4 by 4. Texels that share one alpha value pass or
                // fail together, so the match cannot always be exact.
                if *n >= 4 {
                    let slack = (2. / (n * n) as f32).max(0.012);
                    let kept = covered_at(color, level);
                    assert!((kept - full).abs() <= slack, "{cutoff} at {n}: {kept} vs {full}");
                }
            }
        }
    }

    #[test]
    fn the_earlier_filters_turn_lashes_solid_at_a_low_cutoff() {
        // Before, only a cutoff of exactly one half set the cutout flag. A
        // lash strip tested at 0.055 took plain averages and filled in: its
        // faint fringe passes the test over ever more of each smaller level.
        let level = threshold(super::super::cutout(0.055));
        let at = |flags: u32, edge: u32| {
            let levels = chain(flags, 64);
            let full = sampled_cover(&levels[0].1, level);
            sampled_cover(&levels.iter().find(|(n, _)| *n == edge).unwrap().1, level) - full
        };
        assert!(at(ALPHA, 16) > 0.3, "{}", at(ALPHA, 16));
        // Matching at one half while the shader tests far lower is no better.
        assert!(at(ALPHA | CUTOUT, 16) > 0.3);
        assert!(at(ALPHA | super::super::cutout(0.055), 16).abs() < 0.012);
        // Hair at 0.27 matched at one half grows as well.
        let hair = threshold(super::super::cutout(0.27));
        let half = chain(ALPHA | CUTOUT, 64);
        let grown = sampled_cover(&half[3].1, hair) - sampled_cover(&half[0].1, hair);
        assert!(half[3].0 == 8 && grown > 0.3, "{grown}");
    }

    #[test]
    fn half_opacity_streams_filter_exactly_as_before() {
        assert_eq!(super::super::cutout(0.5), CUTOUT);
        assert_eq!(threshold(CUTOUT), 128);
        assert_eq!(super::super::cutoff(CUTOUT), 0.5);
        // The fixed-level chain every earlier stream was filtered with,
        // written out again here as the reference.
        let mut color = strands(64);
        let mut response = vec![0; color.len()];
        let goal = covered(&color);
        let mut n = 64;
        let mut changed = 0;
        for (edge, level) in chain(ALPHA | CUTOUT, 64).into_iter().skip(1) {
            reduce(&mut color, &mut response, n);
            n /= 2;
            let mut hist = [0usize; 256];
            for p in color.chunks_exact(4) {
                hist[p[3] as usize] += 1;
            }
            let target = (goal * (n * n) as f32).round() as usize;
            let (mut count, mut best) = (0usize, (usize::MAX, 0, 128));
            for t in (40usize..256).rev() {
                count += hist[t];
                best = best.min((count.abs_diff(target), t.abs_diff(128), t));
            }
            let expected = color
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2], ((p[3] as usize * 128) / best.2).min(255) as u8])
                .collect::<Vec<_>>();
            changed += (best.2 != 128) as usize;
            assert_eq!(edge as usize, n);
            assert_eq!(level, expected, "level {n}");
        }
        // The comparison has to cover the rescale as well as the search.
        assert!(changed > 0);
    }

    #[test]
    fn flags_carry_a_test_level_only_on_cutouts() {
        use super::super::{cutoff, cutout, valid_flags, MODEL};
        assert_eq!(threshold(cutout(0.27)), 69);
        assert_eq!(threshold(cutout(0.055)), 15);
        assert_eq!(threshold(cutout(0.)), 1);
        assert_eq!(threshold(cutout(7.)), 255);
        assert!((cutoff(cutout(0.27)) - 69. / 255.).abs() < 1e-6);
        assert!(valid_flags(ALPHA | MODEL | cutout(0.27)));
        assert!(valid_flags(255));
        assert!(!valid_flags(ALPHA | 69 << 8));
        assert!(!valid_flags(1 << 16 | CUTOUT));
    }

    /// Share of a dense grid of trilinear samples at `lod` that pass `cutoff`.
    fn drawn(levels: &[(u32, Vec<u8>)], lod: f32, cutoff: f32) -> f32 {
        fn tap(c: &[u8], n: i32, u: f32, v: f32) -> f32 {
            let (x, y) = (u * n as f32 - 0.5, v * n as f32 - 0.5);
            let (x0, y0) = (x.floor() as i32, y.floor() as i32);
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let at = |x: i32, y: i32| c[4 * (y.rem_euclid(n) * n + x.rem_euclid(n)) as usize + 3] as f32;
            (at(x0, y0) * (1. - fx) + at(x0 + 1, y0) * fx) * (1. - fy)
                + (at(x0, y0 + 1) * (1. - fx) + at(x0 + 1, y0 + 1) * fx) * fy
        }
        let (i, f) = (lod.floor() as usize, lod.fract());
        let (a, b) = (&levels[i], &levels[(i + 1).min(levels.len() - 1)]);
        let side = 331;
        let mut pass = 0;
        for y in 0..side {
            for x in 0..side {
                let (u, v) = ((x as f32 + 0.37) / side as f32, (y as f32 + 0.61) / side as f32);
                let alpha = tap(&a.1, a.0 as i32, u, v) * (1. - f) + tap(&b.1, b.0 as i32, u, v) * f;
                pass += (alpha / 255. >= cutoff) as usize;
            }
        }
        pass as f32 / (side * side) as f32
    }
    #[test]
    fn drawn_cover_survives_blended_mips_and_block_coding() {
        use super::super::{bc7, block, cutout};
        // As a desktop adapter loads the chain: every level through BC7.
        let coded = |flags: u32| {
            chain(flags, 128)
                .into_iter()
                .map(|(n, c)| {
                    let side = n as usize;
                    (n, if n < 4 { c } else { block::tests::decode(&bc7::encode_rgba(&c, n, n), side, side, bc7::tests::decode_block) })
                })
                .collect::<Vec<_>>()
        };
        // Strands seven texels apart are gone as shapes two levels down, so
        // this is the hard case. Measured: 5 percent at hair's cutoff and 16
        // at the lash cutoff, where the plain mean closes the gaps instead.
        for (cutoff, slack) in [(0.27f32, 0.08), (0.055, 0.2)] {
            let levels = coded(ALPHA | cutout(cutoff));
            let base = drawn(&levels, 0., cutoff);
            for half in 1..=8 {
                let lod = half as f32 * 0.5;
                let kept = drawn(&levels, lod, cutoff) / base;
                assert!((kept - 1.).abs() <= slack, "{cutoff} at level {lod}: {kept}");
            }
        }
        let plain = coded(ALPHA);
        assert!(drawn(&plain, 3., 0.055) / drawn(&plain, 0., 0.055) > 1.5);
    }
    #[test]
    fn a_level_that_already_shows_the_goal_is_left_as_filtered() {
        // Even alpha above the test: every level is covered whatever lands
        // on the test level, so nothing is moved.
        for cutoff in [0.43f32, 0.055, 0.8] {
            let mut levels = vec![];
            Tile { edge: 16, flags: ALPHA | super::super::cutout(cutoff), slot: 0, color: [90, 60, 40, 230].repeat(256), response: vec![0; 1024] }
                .levels(|_, c, _| levels.push(c.to_vec()));
            assert!(levels.iter().flatten().skip(3).step_by(4).all(|a| *a == 230), "{cutoff}");
        }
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
