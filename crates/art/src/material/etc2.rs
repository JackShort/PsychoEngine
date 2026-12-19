//! Pure-Rust deterministic ETC2 RGBA8 block encoder (`etc2-rgba8unorm`).
//! Each 4x4 block is 16 bytes: an EAC alpha word followed by an ETC2 colour
//! word, both big-endian. Texels are addressed column-major (`x * 4 + y`).
//! - Colour: the ETC1 individual and differential modes over both sub-block
//!   orientations, plus the ETC2 planar mode for smooth gradients. The T and H
//!   modes are never emitted.
//! - Alpha: an exhaustive search of the sixteen EAC modifier tables, skipped
//!   for flat alpha (opaque albedo, constant metallic).
//! The encoder runs in the player at upload on devices that expose
//! `texture-compression-etc2` and neither BC nor ASTC.

/// Small and large intensity modifier of each ETC1 table. A two-bit texel
/// index selects `+small, +large, -small, -large`.
const MODIFIERS: [[i32; 2]; 8] = [
    [2, 8],
    [5, 17],
    [9, 29],
    [13, 42],
    [18, 60],
    [24, 80],
    [33, 106],
    [47, 183],
];

/// EAC alpha modifier tables. A three-bit texel index selects one entry.
const ALPHA: [[i32; 8]; 16] = [
    [-3, -6, -9, -15, 2, 5, 8, 14],
    [-3, -7, -10, -13, 2, 6, 9, 12],
    [-2, -5, -8, -13, 1, 4, 7, 12],
    [-2, -4, -6, -13, 1, 3, 5, 12],
    [-3, -6, -8, -12, 2, 5, 7, 11],
    [-3, -7, -9, -11, 2, 6, 8, 10],
    [-4, -7, -8, -11, 3, 6, 7, 10],
    [-3, -5, -8, -11, 2, 4, 7, 10],
    [-2, -6, -8, -10, 1, 5, 7, 9],
    [-2, -5, -8, -10, 1, 4, 7, 9],
    [-2, -4, -8, -10, 1, 3, 7, 9],
    [-2, -5, -7, -10, 1, 4, 6, 9],
    [-3, -4, -7, -10, 2, 3, 6, 9],
    [-1, -2, -3, -10, 0, 1, 2, 9],
    [-4, -6, -8, -9, 3, 5, 7, 8],
    [-3, -5, -7, -9, 2, 4, 6, 8],
];

/// Encode an RGBA8 image (or a four-row-aligned strip) into ETC2 RGBA8
/// blocks. Dimensions below four clamp edge texels into one block.
pub fn encode_rgba(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    super::block::blocks(rgba, width, height, encode_block)
}

pub(super) fn encode_block(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&encode_alpha(pixels).to_be_bytes());
    out[8..].copy_from_slice(&encode_color(pixels).to_be_bytes());
    out
}

fn encode_alpha(pixels: &[[u8; 4]; 16]) -> u64 {
    let mut lo = 255i32;
    let mut hi = 0i32;
    for p in pixels {
        lo = lo.min(p[3] as i32);
        hi = hi.max(p[3] as i32);
    }
    if lo == hi {
        // Table 13 holds a zero modifier at index 4, so flat alpha is exact.
        let mut bits = (lo as u64) << 56 | 1 << 52 | 13 << 48;
        for i in 0..16 {
            bits |= 4 << (45 - 3 * i);
        }
        return bits;
    }
    if hi - lo <= 5 {
        // Table 13 with multiplier one spans -3..=2 in unit steps: exact.
        let base = (lo + 3).min(255);
        let mut bits = (base as u64) << 56 | 1 << 52 | 13 << 48;
        for (k, p) in pixels.iter().enumerate() {
            let index = match p[3] as i32 - base {
                0 => 4,
                1 => 5,
                2 => 6,
                d => (-1 - d) as u64,
            };
            bits |= index << (45 - 3 * ((k % 4) * 4 + k / 4));
        }
        return bits;
    }
    // Score one table and multiplier, giving up once `limit` is passed.
    let score = |t: usize, mult: i32, limit: i32| -> (i32, u64) {
        let table = &ALPHA[t];
        // Centre the table's span on the block's alpha span.
        let base = ((lo + hi - (table[3] + table[7]) * mult) as f32 * 0.5)
            .round()
            .clamp(0., 255.) as i32;
        let levels = table.map(|m| (base + m * mult).clamp(0, 255));
        let mut err = 0;
        let mut bits = (base as u64) << 56 | (mult as u64) << 52 | (t as u64) << 48;
        for (k, p) in pixels.iter().enumerate() {
            let a = p[3] as i32;
            let mut near = (i32::MAX, 0u64);
            for (i, level) in levels.iter().enumerate() {
                let d = (a - level).abs();
                if d < near.0 {
                    near = (d, i as u64);
                }
            }
            err += near.0 * near.0;
            if err >= limit {
                return (i32::MAX, 0);
            }
            // Row-major input, column-major storage.
            let texel = (k % 4) * 4 + k / 4;
            bits |= near.1 << (45 - 3 * texel);
        }
        (err, bits)
    };
    let scale = |t: usize| {
        let range = ALPHA[t][7] - ALPHA[t][3];
        ((hi - lo) as f32 / range as f32).round().clamp(1., 15.) as i32
    };
    let mut best = (i32::MAX, 0u64);
    let mut at = 0;
    for t in 0..16 {
        let coded = score(t, scale(t), best.0);
        if coded.0 < best.0 {
            best = coded;
            at = t;
        }
    }
    // The rounded multiplier is not always the best one for its table.
    for mult in [scale(at) - 1, scale(at) + 1] {
        if (1..=15).contains(&mult) {
            let coded = score(at, mult, best.0);
            if coded.0 < best.0 {
                best = coded;
            }
        }
    }
    best.1
}

#[inline]
fn expand5(v: i32) -> i32 {
    (v << 3) | (v >> 2)
}
#[inline]
fn expand4(v: i32) -> i32 {
    (v << 4) | v
}
#[inline]
fn expand6(v: i32) -> i32 {
    (v << 2) | (v >> 4)
}
#[inline]
fn expand7(v: i32) -> i32 {
    (v << 1) | (v >> 6)
}

/// Row-major texels of each sub-block: `[flip][half]`. Without flip the
/// halves sit side by side, with flip one above the other.
const HALVES: [[[usize; 8]; 2]; 2] = [
    [[0, 1, 4, 5, 8, 9, 12, 13], [2, 3, 6, 7, 10, 11, 14, 15]],
    [[0, 1, 2, 3, 4, 5, 6, 7], [8, 9, 10, 11, 12, 13, 14, 15]],
];

#[derive(Clone, Copy)]
struct Half {
    base: [i32; 3],
    table: usize,
    /// Two-bit modifier index per member texel.
    index: [u8; 8],
    /// Upper bound of the squared error: clamping can only lower it.
    err: i32,
}

/// Best table and per-texel modifiers for one sub-block base colour. The
/// modifier moves all three channels together, so the nearest one follows
/// from the summed residual.
fn fit(pixels: &[[u8; 4]; 16], members: &[usize; 8], base: [i32; 3]) -> Half {
    let mut sum = [0i32; 8];
    let mut fixed = 0i32;
    for (s, k) in sum.iter_mut().zip(members) {
        let p = pixels[*k];
        let d = [
            p[0] as i32 - base[0],
            p[1] as i32 - base[1],
            p[2] as i32 - base[2],
        ];
        *s = d[0] + d[1] + d[2];
        fixed += d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    }
    let mut best = Half {
        base,
        table: 0,
        index: [0; 8],
        err: i32::MAX,
    };
    for (t, [small, large]) in MODIFIERS.iter().enumerate() {
        let mut err = fixed;
        let mut index = [0u8; 8];
        for (i, s) in index.iter_mut().zip(&sum) {
            let a = s.abs();
            let big = 3 * (small + large) < 2 * a;
            let m = if big { *large } else { *small };
            err += 3 * m * m - 2 * m * a;
            *i = big as u8 + 2 * (*s < 0) as u8;
        }
        if err < best.err {
            best = Half {
                base,
                table: t,
                index,
                err,
            };
        }
    }
    best
}

fn modifier(table: usize, index: u8) -> i32 {
    let m = MODIFIERS[table][(index & 1) as usize];
    if index & 2 != 0 { -m } else { m }
}

/// Mean of the member texels after removing their chosen modifiers.
fn recentre(pixels: &[[u8; 4]; 16], members: &[usize; 8], h: &Half) -> [f32; 3] {
    let mut sum = [0i32; 3];
    for (k, i) in members.iter().zip(h.index) {
        let m = modifier(h.table, i);
        for c in 0..3 {
            sum[c] += pixels[*k][c] as i32 - m;
        }
    }
    sum.map(|v| v as f32 / 8.)
}

fn quantize(mean: [f32; 3], levels: f32) -> [i32; 3] {
    mean.map(|v| (v.clamp(0., 255.) * levels / 255.).round() as i32)
}

/// Two sub-blocks in one orientation, before packing.
struct Pair {
    flip: bool,
    differential: bool,
    q: [[i32; 3]; 2],
    h: [Half; 2],
}

impl Pair {
    fn new(pixels: &[[u8; 4]; 16], flip: bool) -> Self {
        let members = &HALVES[flip as usize];
        let mut mean = [[0f32; 3]; 2];
        for half in 0..2 {
            for k in members[half] {
                for c in 0..3 {
                    mean[half][c] += pixels[k][c] as f32 / 8.;
                }
            }
        }
        let coarse = [quantize(mean[0], 31.), quantize(mean[1], 31.)];
        let differential = near(coarse);
        let q = if differential {
            coarse
        } else {
            [quantize(mean[0], 15.), quantize(mean[1], 15.)]
        };
        let h = Self::fits(pixels, flip, differential, q);
        Self {
            flip,
            differential,
            q,
            h,
        }
    }
    fn fits(pixels: &[[u8; 4]; 16], flip: bool, differential: bool, q: [[i32; 3]; 2]) -> [Half; 2] {
        let expand = if differential { expand5 } else { expand4 };
        [0, 1].map(|i| fit(pixels, &HALVES[flip as usize][i], q[i].map(expand)))
    }
    fn bound(&self) -> i32 {
        self.h[0].err + self.h[1].err
    }
    /// One refinement: move each base to the mean its modifiers leave behind.
    fn refine(&mut self, pixels: &[[u8; 4]; 16]) {
        let levels = if self.differential { 31. } else { 15. };
        let members = &HALVES[self.flip as usize];
        let moved = [0, 1].map(|i| quantize(recentre(pixels, &members[i], &self.h[i]), levels));
        if moved != self.q && (!self.differential || near(moved)) {
            let again = Self::fits(pixels, self.flip, self.differential, moved);
            if again[0].err + again[1].err < self.bound() {
                self.q = moved;
                self.h = again;
            }
        }
    }
    /// Squared error of the decoded block, clamping included.
    fn error(&self, pixels: &[[u8; 4]; 16]) -> i32 {
        let mut err = 0;
        for half in 0..2 {
            let h = &self.h[half];
            for (k, i) in HALVES[self.flip as usize][half].iter().zip(h.index) {
                let m = modifier(h.table, i);
                for c in 0..3 {
                    let d = pixels[*k][c] as i32 - (h.base[c] + m).clamp(0, 255);
                    err += d * d;
                }
            }
        }
        err
    }
    fn pack(&self) -> u64 {
        let q = self.q;
        let mut hi = 0u64;
        for c in 0..3 {
            let pair = if self.differential {
                (q[0][c] << 3) | ((q[1][c] - q[0][c]) & 7)
            } else {
                (q[0][c] << 4) | q[1][c]
            };
            hi |= (pair as u64) << (24 - 8 * c as u32);
        }
        hi |= (self.h[0].table as u64) << 5 | (self.h[1].table as u64) << 2;
        hi |= (self.differential as u64) << 1 | self.flip as u64;
        let mut lo = 0u64;
        for half in 0..2 {
            for (k, i) in HALVES[self.flip as usize][half].iter().zip(self.h[half].index) {
                // Row-major input, column-major storage.
                let texel = (k % 4) * 4 + k / 4;
                lo |= (i as u64 & 1) << texel | (i as u64 >> 1) << (16 + texel);
            }
        }
        hi << 32 | lo
    }
}

/// The differential mode stores the second base as a 3-bit signed offset.
fn near(q: [[i32; 3]; 2]) -> bool {
    (0..3).all(|c| (-4..=3).contains(&(q[1][c] - q[0][c])))
}

fn pack_planar(o: [i32; 3], h: [i32; 3], v: [i32; 3]) -> u64 {
    let [ro, go, bo] = o.map(|x| x as u64);
    let [rh, gh, bh] = h.map(|x| x as u64);
    let [rv, gv, bv] = v.map(|x| x as u64);
    let mut bits = ro << 57 | (go >> 6) << 56 | (go & 63) << 49 | (bo >> 5) << 48;
    bits |= ((bo >> 3) & 3) << 43 | (bo & 7) << 39;
    bits |= (rh >> 1) << 34 | 1 << 33 | (rh & 1) << 32;
    bits |= gh << 25 | bh << 19 | rv << 13 | gv << 6 | bv;
    // The differential decoder reads these fields as R, G and B sums. Keep
    // the first two in range and force the third out of range to select
    // the planar mode.
    if ((bits >> 58) & 1) != 0 {
        bits |= 1 << 63;
    }
    if ((bits >> 50) & 1) != 0 {
        bits |= 1 << 55;
    }
    if ((bits >> 43) & 3) + ((bits >> 40) & 3) < 4 {
        bits |= 1 << 42;
    } else {
        bits |= 7 << 45;
    }
    bits
}

/// Least-squares plane per channel on the 4x4 lattice: quantized corner
/// colours and the exact squared error of their decode.
fn planar(pixels: &[[u8; 4]; 16]) -> ([[i32; 3]; 3], i32) {
    let mut corners = [[0i32; 3]; 3];
    let mut err = 0;
    for c in 0..3 {
        let (mut sum, mut dx, mut dy) = (0i32, 0i32, 0i32);
        for (k, p) in pixels.iter().enumerate() {
            let v = p[c] as i32;
            sum += v;
            dx += (2 * (k % 4) as i32 - 3) * v;
            dy += (2 * (k / 4) as i32 - 3) * v;
        }
        let (dx, dy) = (dx as f32 / 40., dy as f32 / 40.);
        let o = sum as f32 / 16. - 1.5 * (dx + dy);
        let levels = if c == 1 { 127. } else { 63. };
        let q = |v: f32| (v.clamp(0., 255.) * levels / 255.).round() as i32;
        let expand = if c == 1 { expand7 } else { expand6 };
        let coded = [q(o), q(o + 4. * dx), q(o + 4. * dy)];
        let [o, h, v] = coded.map(expand);
        for (k, p) in pixels.iter().enumerate() {
            let (x, y) = ((k % 4) as i32, (k / 4) as i32);
            let d = p[c] as i32 - ((x * (h - o) + y * (v - o) + 4 * o + 2) >> 2).clamp(0, 255);
            err += d * d;
        }
        for (corner, value) in corners.iter_mut().zip(coded) {
            corner[c] = value;
        }
    }
    (corners, err)
}

fn encode_color(pixels: &[[u8; 4]; 16]) -> u64 {
    let (side, stacked) = (Pair::new(pixels, false), Pair::new(pixels, true));
    let mut best = if stacked.bound() < side.bound() { stacked } else { side };
    best.refine(pixels);
    let err = best.error(pixels);
    // A near-exact block cannot gain from the plane.
    if err > 48 {
        let ([o, h, v], plane) = planar(pixels);
        if plane < err {
            return pack_planar(o, h, v);
        }
    }
    best.pack()
}

/// Reference decode of the colour modes this encoder emits, in row-major
/// order.
#[cfg(test)]
fn decode_color(bits: u64) -> [[u8; 3]; 16] {
    let mut out = [[0u8; 3]; 16];
    let field = |at: u32, n: u32| ((bits >> at) & ((1 << n) - 1)) as i32;
    let signed = |at: u32| {
        let v = field(at, 3);
        if v >= 4 { v - 8 } else { v }
    };
    let differential = field(33, 1) == 1;
    if differential {
        let b = field(43, 5) + signed(40);
        if !(0..=31).contains(&b) {
            let o = [
                expand6(field(57, 6)),
                expand7(field(56, 1) << 6 | field(49, 6)),
                expand6(field(48, 1) << 5 | field(43, 2) << 3 | field(39, 3)),
            ];
            let h = [
                expand6(field(34, 5) << 1 | field(32, 1)),
                expand7(field(25, 7)),
                expand6(field(19, 6)),
            ];
            let v = [
                expand6(field(13, 6)),
                expand7(field(6, 7)),
                expand6(field(0, 6)),
            ];
            for k in 0..16 {
                let (x, y) = ((k % 4) as i32, (k / 4) as i32);
                for c in 0..3 {
                    let value = (x * (h[c] - o[c]) + y * (v[c] - o[c]) + 4 * o[c] + 2) >> 2;
                    out[k][c] = value.clamp(0, 255) as u8;
                }
            }
            return out;
        }
    }
    let mut base = [[0i32; 3]; 2];
    for c in 0..3 {
        let at = 56 - 8 * c as u32;
        if differential {
            let first = field(at + 3, 5);
            base[0][c] = expand5(first);
            base[1][c] = expand5(first + signed(at));
        } else {
            base[0][c] = expand4(field(at + 4, 4));
            base[1][c] = expand4(field(at, 4));
        }
    }
    let tables = [field(37, 3) as usize, field(34, 3) as usize];
    let flip = field(32, 1) == 1;
    for k in 0..16 {
        let half = HALVES[flip as usize][1].contains(&k) as usize;
        let texel = ((k % 4) * 4 + k / 4) as u32;
        let index = (field(texel, 1) | field(16 + texel, 1) << 1) as u8;
        let m = modifier(tables[half], index);
        for c in 0..3 {
            out[k][c] = (base[half][c] + m).clamp(0, 255) as u8;
        }
    }
    out
}

#[cfg(test)]
pub(super) fn decode_block(bytes: &[u8]) -> [[u8; 4]; 16] {
    let alpha = u64::from_be_bytes(bytes[..8].try_into().unwrap());
    let color = decode_color(u64::from_be_bytes(bytes[8..16].try_into().unwrap()));
    let base = (alpha >> 56) as i32;
    let mult = ((alpha >> 52) & 15) as i32;
    let table = &ALPHA[((alpha >> 48) & 15) as usize];
    std::array::from_fn(|k| {
        let texel = (k % 4) * 4 + k / 4;
        let index = ((alpha >> (45 - 3 * texel)) & 7) as usize;
        let a = (base + table[index] * mult).clamp(0, 255) as u8;
        [color[k][0], color[k][1], color[k][2], a]
    })
}

#[cfg(test)]
mod tests {
    use super::super::block::tests::{cutout, decode, gradient, psnr};
    use super::*;

    #[test]
    fn gradients_cutouts_and_small_mips_round_trip() {
        let smooth = gradient();
        let encoded = encode_rgba(&smooth, 16, 16);
        assert_eq!(encoded.len(), 256);
        let db = psnr(&smooth, &decode(&encoded, 16, 16, decode_block));
        assert!(db > 38., "smooth gradient {db:.2} dB");

        let mask = cutout();
        let back = decode(&encode_rgba(&mask, 16, 16), 16, 16, decode_block);
        let db = psnr(&mask, &back);
        assert!(db > 31., "cutout {db:.2} dB");
        // A hard mask keeps full-range alpha on both sides of its edge.
        for (a, b) in mask.chunks_exact(4).zip(back.chunks_exact(4)) {
            assert!(a[3].abs_diff(b[3]) <= 4, "{} {}", a[3], b[3]);
        }

        let one = [123u8, 45, 200, 77];
        let block = decode_block(&encode_rgba(&one, 1, 1));
        for c in 0..3 {
            assert!(block[0][c].abs_diff(one[c]) <= 4);
        }
        assert_eq!(block[0][3], 77);
    }

    #[test]
    fn planar_selector_never_reads_as_another_mode() {
        // Every origin blue value must overflow the differential sum while
        // red and green stay in range.
        for o in 0..64 {
            for g in [0, 1, 63, 64, 126, 127] {
                let bits = pack_planar([o, g, 63 - o], [63 - o, g, o], [o, 127 - g, o]);
                assert!(((bits >> 33) & 1) != 0);
                let sum = |at: u32| {
                    let d = ((bits >> at) & 7) as i32;
                    ((bits >> (at + 3)) & 31) as i32 + if d >= 4 { d - 8 } else { d }
                };
                assert!((0..=31).contains(&sum(56)), "red {o}");
                assert!((0..=31).contains(&sum(48)), "green {g}");
                assert!(!(0..=31).contains(&sum(40)), "blue {o}");
            }
        }
    }

    #[test]
    fn flat_alpha_is_exact_and_varying_alpha_stays_close() {
        for a in [0u8, 1, 127, 254, 255] {
            let px = [[9, 9, 9, a]; 16];
            assert!(decode_block(&encode_block(&px)).iter().all(|p| p[3] == a));
        }
        // A span of at most five levels is exact anywhere in the range.
        for low in [0u8, 1, 100, 250] {
            let px: [[u8; 4]; 16] = std::array::from_fn(|k| [9, 9, 9, low + (k % 6) as u8]);
            let back = decode_block(&encode_block(&px));
            assert!(px.iter().zip(&back).all(|(a, b)| a[3] == b[3]), "{low}");
        }
        let ramp: [[u8; 4]; 16] = std::array::from_fn(|k| [0, 0, 0, (k * 17) as u8]);
        let back = decode_block(&encode_block(&ramp));
        for (a, b) in ramp.iter().zip(&back) {
            // Eight levels across the full range sit about 36 apart.
            assert!(a[3].abs_diff(b[3]) <= 18, "{} {}", a[3], b[3]);
        }
    }
}
