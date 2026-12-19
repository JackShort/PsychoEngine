//! Pure-Rust deterministic ASTC 4x4 LDR block encoder (`astc-4x4-unorm`).
//! Every block uses one partition and a full 4x4 weight grid, so no weight
//! is interpolated across texels. Four layouts are emitted:
//! - Void extent: one exact colour for flat blocks.
//! - RGB direct (endpoint mode 8), 4-bit weights, 192-level endpoints:
//!   opaque albedo and any block whose alpha is 255.
//! - RGBA direct (mode 12), 3-bit weights, 192-level endpoints: correlated
//!   RGBA such as normal XY with roughness and metallic.
//! - RGBA direct, dual plane with alpha on the second plane, 2-bit weights,
//!   48-level endpoints: cutouts and masks whose alpha moves independently.
//! The endpoint ranges are the largest the remaining bits allow, which is
//! what a decoder infers. The encoder runs in the player at upload on
//! devices that expose `texture-compression-astc` and not BC.

const WEIGHTS4: [i32; 16] = [0, 4, 8, 12, 17, 21, 25, 29, 35, 39, 43, 47, 52, 56, 60, 64];
const WEIGHTS3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const WEIGHTS2: [i32; 4] = [0, 21, 43, 64];

/// 4x4 weight grid, one plane, weights 0..=15.
const MODE_4BIT: u128 = 0x242;
/// 4x4 weight grid, one plane, weights 0..=7.
const MODE_3BIT: u128 = 0x53;
/// 4x4 weight grid, two planes, weights 0..=3.
const MODE_DUAL_2BIT: u128 = 0x442;

/// The five trits a packed byte holds, least significant first.
const fn unpack_trits(t: u32) -> [u32; 5] {
    let (c, t3, t4);
    if ((t >> 2) & 7) == 7 {
        c = ((t >> 5) << 2) | (t & 3);
        t3 = 2;
        t4 = 2;
    } else {
        c = t & 31;
        if ((t >> 5) & 3) == 3 {
            t4 = 2;
            t3 = t >> 7;
        } else {
            t4 = t >> 7;
            t3 = (t >> 5) & 3;
        }
    }
    let (t0, t1, t2);
    if (c & 3) == 3 {
        t2 = 2;
        t1 = c >> 4;
        t0 = ((c >> 3) & 1) << 1 | ((c >> 2) & 1 & !(c >> 3));
    } else if ((c >> 2) & 3) == 3 {
        t2 = 2;
        t1 = 2;
        t0 = c & 3;
    } else {
        t2 = c >> 4;
        t1 = (c >> 2) & 3;
        t0 = ((c >> 1) & 1) << 1 | (c & 1 & !(c >> 1));
    }
    [t0, t1, t2, t3, t4]
}

/// Smallest packed byte for `t0 + 3*t1 + 9*t2 + 27*t3 + 81*t4`.
const TRITS: [u8; 243] = {
    let mut table = [0u8; 243];
    let mut t = 256;
    while t > 0 {
        t -= 1;
        let v = unpack_trits(t);
        table[(v[0] + 3 * v[1] + 9 * v[2] + 27 * v[3] + 81 * v[4]) as usize] = t as u8;
    }
    table
};

/// Colour value of a trit and `bits` low bits, for the 48-level (four bits)
/// and 192-level (six bits) endpoint ranges.
const fn unquantize(trit: u32, low: u32, bits: u32) -> u8 {
    let a = if (low & 1) == 1 { 0x1FF } else { 0 };
    let x = low >> 1;
    let (b, c) = if bits == 4 {
        ((x << 6) | x, 22)
    } else {
        ((x << 4) | (x >> 4), 5)
    };
    let t = (trit * c + b) ^ a;
    ((a & 0x80) | (t >> 2)) as u8
}

struct Range {
    bits: u32,
    /// Code whose colour is nearest each 8-bit target.
    code: [u8; 256],
    value: [u8; 192],
}

const fn range(bits: u32) -> Range {
    let count = 3 << bits;
    let mut value = [0u8; 192];
    let mut i = 0;
    while i < count {
        value[i] = unquantize((i >> bits) as u32, (i & ((1 << bits) - 1)) as u32, bits);
        i += 1;
    }
    let mut code = [0u8; 256];
    let mut target = 0;
    while target < 256 {
        let mut best = 256;
        let mut i = 0;
        while i < count {
            let d = (value[i] as i32 - target as i32).abs();
            if d < best {
                best = d;
                code[target] = i as u8;
            }
            i += 1;
        }
        target += 1;
    }
    Range { bits, code, value }
}

static RANGE_48: Range = range(4);
static RANGE_192: Range = range(6);

impl Range {
    fn snap(&self, v: f32) -> i32 {
        self.value[self.code[v.clamp(0., 255.).round() as usize] as usize] as i32
    }
    /// Integer sequence encoding of endpoint values already on this range.
    fn pack(&self, values: &[i32]) -> u128 {
        let mut out = 0u128;
        let mut at = 0u32;
        let mut push = |v: u32, n: u32| {
            out |= (v as u128) << at;
            at += n;
        };
        for group in values.chunks(5) {
            let mut codes = [0u32; 5];
            for (c, v) in codes.iter_mut().zip(group) {
                *c = self.code[*v as usize] as u32;
            }
            let t = codes.map(|c| c >> self.bits);
            let packed = TRITS[(t[0] + 3 * t[1] + 9 * t[2] + 27 * t[3] + 81 * t[4]) as usize] as u32;
            for (i, c) in codes.iter().take(group.len()).enumerate() {
                push(c & ((1 << self.bits) - 1), self.bits);
                let (shift, n) = [(0, 2), (2, 2), (4, 1), (5, 2), (7, 1)][i];
                push((packed >> shift) & ((1 << n) - 1), n);
            }
        }
        out
    }
}

/// Encode an RGBA8 image (or a four-row-aligned strip) into ASTC 4x4
/// blocks. Dimensions below four clamp edge texels into one block.
pub fn encode_rgba(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    super::block::blocks(rgba, width, height, encode_block)
}

struct Line {
    /// Endpoint values after quantization, per channel.
    ends: [[i32; 4]; 2],
    index: [u8; 16],
    err: i32,
}

/// Fit one line through `count` channels starting at `first`: principal
/// direction from a sign-folded covariance, one least-squares endpoint
/// refinement, then the nearest palette entry per texel.
fn line(
    pixels: &[[u8; 4]; 16],
    first: usize,
    count: usize,
    weights: &[i32],
    snap: impl Fn(f32) -> i32,
) -> Line {
    let channels = first..first + count;
    let mut mean = [0f32; 4];
    let mut lo = [255u8; 4];
    let mut hi = [0u8; 4];
    for p in pixels {
        for c in channels.clone() {
            mean[c] += p[c] as f32 / 16.;
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    let widest = channels
        .clone()
        .max_by_key(|c| (hi[*c] - lo[*c], usize::MAX - c))
        .unwrap();
    let mut axis = [0f32; 4];
    for p in pixels {
        let sign = if p[widest] as f32 >= mean[widest] { 1. } else { -1. };
        for c in channels.clone() {
            axis[c] += sign * (p[c] as f32 - mean[c]);
        }
    }
    if axis.iter().map(|v| v * v).sum::<f32>() < 1e-6 {
        for c in channels.clone() {
            axis[c] = (hi[c] - lo[c]) as f32;
        }
    }
    let (mut low, mut high) = ((f32::MAX, 0), (f32::MIN, 0));
    for (k, p) in pixels.iter().enumerate() {
        let t: f32 = channels.clone().map(|c| (p[c] as f32 - mean[c]) * axis[c]).sum();
        if t < low.0 {
            low = (t, k);
        }
        if t > high.0 {
            high = (t, k);
        }
    }
    let mut e0 = pixels[low.1].map(|v| v as f32);
    let mut e1 = pixels[high.1].map(|v| v as f32);
    let top = (weights.len() - 1) as f32;
    let span: [f32; 4] = std::array::from_fn(|c| e1[c] - e0[c]);
    let length: f32 = channels.clone().map(|c| span[c] * span[c]).sum();
    if length > 1e-4 {
        let (mut a00, mut a01, mut a11) = (0f32, 0f32, 0f32);
        let (mut b0, mut b1) = ([0f32; 4], [0f32; 4]);
        for p in pixels {
            let t: f32 = channels.clone().map(|c| (p[c] as f32 - e0[c]) * span[c]).sum();
            let i = ((t / length).clamp(0., 1.) * top + 0.5) as usize;
            let w1 = weights[i.min(weights.len() - 1)] as f32 / 64.;
            let w0 = 1. - w1;
            a00 += w0 * w0;
            a01 += w0 * w1;
            a11 += w1 * w1;
            for c in channels.clone() {
                b0[c] += w0 * p[c] as f32;
                b1[c] += w1 * p[c] as f32;
            }
        }
        let det = a00 * a11 - a01 * a01;
        if det.abs() > 1e-4 {
            for c in channels.clone() {
                e0[c] = (a11 * b0[c] - a01 * b1[c]) / det;
                e1[c] = (a00 * b1[c] - a01 * b0[c]) / det;
            }
        }
    }
    let mut ends = [[0i32; 4]; 2];
    for c in channels.clone() {
        ends[0][c] = snap(e0[c]);
        ends[1][c] = snap(e1[c]);
    }
    let mut out = Line {
        ends,
        index: [0; 16],
        err: 0,
    };
    // The palette is close to uniform along the quantized line, so only the
    // projected level and its two neighbours can be nearest.
    let dir: [i32; 4] = std::array::from_fn(|c| ends[1][c] - ends[0][c]);
    let length: i32 = channels.clone().map(|c| dir[c] * dir[c]).sum();
    let last = weights.len() as i32 - 1;
    for (k, p) in pixels.iter().enumerate() {
        let centre = if length == 0 {
            0
        } else {
            let t: i32 = channels.clone().map(|c| (p[c] as i32 - ends[0][c]) * dir[c]).sum();
            ((t.clamp(0, length) * last * 2 + length) / (2 * length)).min(last)
        };
        let mut best = i32::MAX;
        for i in (centre - 1).max(0)..=(centre + 1).min(last) {
            let w = weights[i as usize];
            let mut e = 0;
            for c in channels.clone() {
                let d = p[c] as i32 - (((64 - w) * ends[0][c] + w * ends[1][c] + 32) >> 6);
                e += d * d;
            }
            if e < best {
                best = e;
                out.index[k] = i as u8;
            }
        }
        out.err += best;
    }
    out
}

/// A decoder swaps the endpoints and contracts blue when the second RGB
/// sum is the smaller one. Present them in the plain order instead.
fn ordered(ends: &mut [[i32; 4]; 2], planes: &mut [&mut [u8; 16]], top: u8) {
    let sum = |e: &[i32; 4]| e[0] + e[1] + e[2];
    if sum(&ends[1]) < sum(&ends[0]) {
        ends.swap(0, 1);
        for plane in planes {
            for i in plane.iter_mut() {
                *i = top - *i;
            }
        }
    }
}

fn interleaved(ends: &[[i32; 4]; 2], count: usize) -> [i32; 8] {
    std::array::from_fn(|i| if i / 2 < count { ends[i % 2][i / 2] } else { 0 })
}

/// Weights fill the block downwards from bit 127, most significant first.
fn weight_bits(index: impl Iterator<Item = u8>, bits: u32) -> u128 {
    let mut stream = 0u128;
    for (k, i) in index.enumerate() {
        stream |= (i as u128) << (k as u32 * bits);
    }
    stream.reverse_bits()
}

fn encode_block(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let mut lo = [255u8; 4];
    let mut hi = [0u8; 4];
    for p in pixels {
        for c in 0..4 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    if lo == hi {
        let [r, g, b, a] = lo;
        return [0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, r, r, g, g, b, b, a, a];
    }
    if lo[3] == 255 {
        let mut fit = line(pixels, 0, 3, &WEIGHTS4, |v| RANGE_192.snap(v));
        ordered(&mut fit.ends, &mut [&mut fit.index], 15);
        let bits = MODE_4BIT
            | 8 << 13
            | RANGE_192.pack(&interleaved(&fit.ends, 3)[..6]) << 17
            | weight_bits(fit.index.into_iter(), 4);
        return bits.to_le_bytes();
    }
    let mut single = line(pixels, 0, 4, &WEIGHTS3, |v| RANGE_192.snap(v));
    let rgb_span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(hi[2] - lo[2]);
    if hi[3] - lo[3] > 8 && rgb_span > 4 {
        let mut color = line(pixels, 0, 3, &WEIGHTS2, |v| RANGE_48.snap(v));
        let mut alpha = line(pixels, 3, 1, &WEIGHTS2, |v| RANGE_48.snap(v));
        if color.err + alpha.err < single.err {
            let mut ends = color.ends;
            ends[0][3] = alpha.ends[0][3];
            ends[1][3] = alpha.ends[1][3];
            ordered(&mut ends, &mut [&mut color.index, &mut alpha.index], 3);
            let pairs = (0..32).map(|i| if i % 2 == 0 { color.index[i / 2] } else { alpha.index[i / 2] });
            // The two-bit plane selector sits directly below the weights.
            let bits = MODE_DUAL_2BIT
                | 12 << 13
                | RANGE_48.pack(&interleaved(&ends, 4)) << 17
                | 3 << 62
                | weight_bits(pairs, 2);
            return bits.to_le_bytes();
        }
    }
    ordered(&mut single.ends, &mut [&mut single.index], 7);
    let bits = MODE_3BIT
        | 12 << 13
        | RANGE_192.pack(&interleaved(&single.ends, 4)) << 17
        | weight_bits(single.index.into_iter(), 3);
    bits.to_le_bytes()
}

#[cfg(test)]
pub(super) fn decode_block(bytes: &[u8]) -> [[u8; 4]; 16] {
    let bits = u128::from_le_bytes(bytes[..16].try_into().unwrap());
    let field = |at: u32, n: u32| ((bits >> at) & ((1 << n) - 1)) as u32;
    if field(0, 9) == 0x1FC {
        assert_eq!(bytes[..8], [0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        let texel = [0, 1, 2, 3].map(|c| (field(64 + 16 * c, 16) >> 8) as u8);
        return [texel; 16];
    }
    let mode = field(0, 11) as u128;
    assert_eq!(field(11, 2), 0, "one partition");
    let rgba = match field(13, 4) {
        8 => false,
        12 => true,
        other => panic!("unexpected endpoint mode {other}"),
    };
    let dual = mode == MODE_DUAL_2BIT;
    assert_eq!(mode, if dual { mode } else if rgba { MODE_3BIT } else { MODE_4BIT });
    let count = if rgba { 8 } else { 6 };
    let mut values = [0u32; 8];
    {
        // Read the trit sequence back with the specification's own layout.
        let low = if dual { 4 } else { 6 };
        let mut at = 17;
        for group in 0..2 {
            let n = if group == 0 { 5 } else { count - 5 };
            let mut part = [0u32; 5];
            let mut packed = 0;
            for i in 0..n {
                part[i] = field(at, low);
                at += low;
                let (shift, bits) = [(0, 2), (2, 2), (4, 1), (5, 2), (7, 1)][i];
                packed |= field(at, bits) << shift;
                at += bits;
            }
            let trits = unpack_trits(packed);
            for i in 0..n {
                values[group * 5 + i] = unquantize(trits[i], part[i], low) as u32;
            }
        }
        assert_eq!(at, if dual { 62 } else if rgba { 78 } else { 63 });
    }
    let end = |e: usize| -> [u32; 4] {
        std::array::from_fn(|c| if 2 * c < count { values[2 * c + e] } else { 255 })
    };
    let (e0, e1) = (end(0), end(1));
    assert!(e1[0] + e1[1] + e1[2] >= e0[0] + e0[1] + e0[2], "blue contraction");
    if dual {
        assert_eq!(field(62, 2), 3, "alpha on the second plane");
    }
    let per = if dual { 2 } else if rgba { 3 } else { 4 };
    let table: &[i32] = if dual { &WEIGHTS2 } else if rgba { &WEIGHTS3 } else { &WEIGHTS4 };
    let stream = bits.reverse_bits();
    let weight = |n: u32| table[((stream >> (n * per)) & ((1 << per) - 1)) as usize] as u32;
    std::array::from_fn(|k| {
        std::array::from_fn(|c| {
            let w = if dual { weight(2 * k as u32 + (c == 3) as u32) } else { weight(k as u32) };
            let wide = |v: u32| (v << 8) | v;
            (((64 - w) * wide(e0[c]) + w * wide(e1[c]) + 32) >> 14) as u8
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::block::tests::{cutout, decode, gradient, psnr};
    use super::*;

    #[test]
    fn trit_packing_covers_every_combination() {
        for (n, packed) in TRITS.iter().enumerate() {
            let t = unpack_trits(*packed as u32);
            assert_eq!((t[0] + 3 * t[1] + 9 * t[2] + 27 * t[3] + 81 * t[4]) as usize, n);
            // A short final group must leave its unused high bits clear.
            if n < 27 {
                assert_eq!(packed >> 5, 0);
            }
        }
    }

    #[test]
    fn endpoint_ranges_reach_both_extremes_and_stay_dense() {
        for (range, count, step) in [(&RANGE_48, 48, 4), (&RANGE_192, 192, 1)] {
            let mut seen: Vec<u8> = range.value[..count].to_vec();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), count);
            assert_eq!((seen[0], seen[count - 1]), (0, 255));
            for target in 0..=255 {
                assert!((range.snap(target as f32) - target).abs() <= step);
            }
        }
    }

    #[test]
    fn gradients_cutouts_and_small_mips_round_trip() {
        let smooth = gradient();
        let encoded = encode_rgba(&smooth, 16, 16);
        assert_eq!(encoded.len(), 256);
        let db = psnr(&smooth, &decode(&encoded, 16, 16, decode_block));
        assert!(db > 42., "smooth gradient {db:.2} dB");

        let mask = cutout();
        let back = decode(&encode_rgba(&mask, 16, 16), 16, 16, decode_block);
        let db = psnr(&mask, &back);
        assert!(db > 36., "cutout {db:.2} dB");
        for (a, b) in mask.chunks_exact(4).zip(back.chunks_exact(4)) {
            assert!(a[3].abs_diff(b[3]) <= 1, "{} {}", a[3], b[3]);
        }

        // Flat blocks, including one-texel mips, are exact.
        let one = [123u8, 45, 200, 77];
        assert_eq!(decode_block(&encode_rgba(&one, 1, 1))[15], one);

        // Translucent but correlated RGBA takes the single-plane layout.
        let mut soft = gradient();
        for (k, p) in soft.chunks_exact_mut(4).enumerate() {
            p[3] = 60 + (k % 16) as u8 * 9;
        }
        let db = psnr(&soft, &decode(&encode_rgba(&soft, 16, 16), 16, 16, decode_block));
        assert!(db > 40., "correlated alpha {db:.2} dB");
    }

    #[test]
    fn descending_endpoints_are_reordered() {
        // The bright texel comes first, so the raw fit runs high to low.
        let px: [[u8; 4]; 16] = std::array::from_fn(|k| {
            let v = 240 - 14 * k as u8;
            [v, v, v, if k < 8 { 255 } else { 0 }]
        });
        for alpha in [true, false] {
            let mut block = px;
            if !alpha {
                block.iter_mut().for_each(|p| p[3] = 255);
            }
            let back = decode_block(&encode_block(&block));
            for (a, b) in block.iter().zip(&back) {
                assert!(a[0].abs_diff(b[0]) <= 36 && a[3].abs_diff(b[3]) <= 1);
            }
        }
    }
}
