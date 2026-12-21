//! Pure-Rust deterministic Khronos BC7 (Modes 5 & 6) block encoder.
//! - Mode 6: 1 subset, 7+1 p-bit RGBA endpoints, 4-bit shared indices (best for
//!   smooth albedo, normal maps, and correlated RGBA blocks).
//! - Mode 5: 1 subset, 7-bit RGB + 8-bit A endpoints, independent 2-bit RGB and
//!   2-bit A indices (best for alpha cutouts and metal/non-metal boundaries so
//!   alpha/metallic transitions never corrupt RGB or tangent-normal XY).
//! Encodes each 4x4 RGBA8 block into 16 bytes (1 byte/pixel = 4x VRAM savings).

const WEIGHTS4: [u32; 16] = [
    0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64,
];
const WEIGHTS2: [u32; 4] = [0, 21, 43, 64];

/// Encoded BC7 byte size for an image of `width x height` pixels (including
/// sub-4x4 mip levels such as 2x2 and 1x1, which occupy one 16-byte block).
#[inline]
pub fn encoded_bytes(width: u32, height: u32) -> usize {
    width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16
}

/// Encode an RGBA8 image (or horizontal 4-row-aligned strip) into BC7 blocks.
/// Dimensions smaller than 4 (e.g. 2x2 or 1x1 mips) clamp edge texels.
pub fn encode_rgba(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    debug_assert_eq!(rgba.len(), w * h * 4);
    let bx = w.div_ceil(4);
    let by = h.div_ceil(4);
    let mut out = Vec::with_capacity(bx * by * 16);
    let mut block = [[0u8; 4]; 16];
    for ty in 0..by {
        let y0 = ty * 4;
        for tx in 0..bx {
            let x0 = tx * 4;
            for py in 0..4 {
                let sy = (y0 + py).min(h - 1);
                let row = sy * w;
                for px in 0..4 {
                    let sx = (x0 + px).min(w - 1);
                    let off = (row + sx) * 4;
                    block[py * 4 + px] = [
                        rgba[off],
                        rgba[off + 1],
                        rgba[off + 2],
                        rgba[off + 3],
                    ];
                }
            }
            out.extend_from_slice(&encode_block(&block));
        }
    }
    out
}

#[inline]
fn quantize_endpoint_m6(ep: [f32; 4]) -> ([u8; 4], u8, [u8; 4]) {
    let mut best_p = 0u8;
    let mut best_err = f32::MAX;
    let mut best_q7 = [0u8; 4];
    let mut best_u8 = [0u8; 4];
    for p in 0u8..=1u8 {
        let mut q7 = [0u8; 4];
        let mut u8v = [0u8; 4];
        let mut err = 0.0f32;
        for c in 0..4 {
            let target = ep[c].clamp(0.0, 255.0);
            let k = ((target - p as f32) * 0.5).round().clamp(0.0, 127.0) as u8;
            let val = (k << 1) | p;
            let d = target - val as f32;
            err += d * d;
            q7[c] = k;
            u8v[c] = val;
        }
        if err < best_err {
            best_err = err;
            best_p = p;
            best_q7 = q7;
            best_u8 = u8v;
        }
    }
    (best_q7, best_p, best_u8)
}

#[inline]
fn pack_mode6(e0: [u8; 4], e1: [u8; 4], p0: u8, p1: u8, idx: &[u8; 16]) -> [u8; 16] {
    let mut bits: u128 = 1u128 << 6;
    let mut pos = 7u32;
    for c in 0..4 {
        bits |= u128::from(e0[c] & 0x7F) << pos;
        pos += 7;
        bits |= u128::from(e1[c] & 0x7F) << pos;
        pos += 7;
    }
    bits |= u128::from(p0 & 1) << 63;
    bits |= u128::from(p1 & 1) << 64;
    debug_assert!(idx[0] < 8);
    bits |= u128::from(idx[0] & 0x7) << 65;
    pos = 68;
    for &i in &idx[1..] {
        bits |= u128::from(i & 0xF) << pos;
        pos += 4;
    }
    bits.to_le_bytes()
}

#[inline]
fn pack_mode5(
    c0: [u8; 3],
    c1: [u8; 3],
    a0: u8,
    a1: u8,
    c_idx: &[u8; 16],
    a_idx: &[u8; 16],
) -> [u8; 16] {
    // Khronos BC7 Mode 5 (rotation = 0, independent A channel):
    // bits 0..6    : mode = 0b100000 (bit 5 = 1)
    // bits 6..8    : rotation = 0
    // bits 8..50   : R0, R1, G0, G1, B0, B1 (7 bits each)
    // bits 50..66  : A0, A1 (8 bits each)
    // bits 66..97  : color 2-bit indices (idx[0] = 1 bit anchor < 2)
    // bits 97..128 : alpha 2-bit indices (idx[0] = 1 bit anchor < 2)
    let mut bits: u128 = 1u128 << 5;
    let mut pos = 8u32;
    for c in 0..3 {
        bits |= u128::from(c0[c] & 0x7F) << pos;
        pos += 7;
        bits |= u128::from(c1[c] & 0x7F) << pos;
        pos += 7;
    }
    bits |= u128::from(a0) << 50;
    bits |= u128::from(a1) << 58;
    debug_assert!(c_idx[0] < 2 && a_idx[0] < 2);
    bits |= u128::from(c_idx[0] & 1) << 66;
    pos = 67;
    for &i in &c_idx[1..] {
        bits |= u128::from(i & 0x3) << pos;
        pos += 2;
    }
    bits |= u128::from(a_idx[0] & 1) << 97;
    pos = 98;
    for &i in &a_idx[1..] {
        bits |= u128::from(i & 0x3) << pos;
        pos += 2;
    }
    bits.to_le_bytes()
}

fn encode_block(pixels: &[[u8; 4]; 16]) -> [u8; 16] {
    let mut lo = [255u8; 4];
    let mut hi = [0u8; 4];
    let mut sum = [0.0f32; 4];
    for p in pixels {
        for c in 0..4 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
            sum[c] += p[c] as f32;
        }
    }
    // Fast path for flat constant blocks.
    if lo == hi {
        let ep = [lo[0] as f32, lo[1] as f32, lo[2] as f32, lo[3] as f32];
        let (q7, p, _) = quantize_endpoint_m6(ep);
        return pack_mode6(q7, q7, p, p, &[0u8; 16]);
    }
    let (m6, err6) = encode_mode6(pixels, lo, hi, sum);
    // Only evaluate Mode 5 when alpha varies alongside RGB (cutouts, metallic masks).
    let rgb_span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(hi[2] - lo[2]);
    let alpha_span = hi[3] - lo[3];
    #[cfg(not(fault = "bc7_skip_mode5_alpha"))]
    if alpha_span > 8 && rgb_span > 4 {
        let (m5, err5) = encode_mode5(pixels, lo, hi, sum);
        if err5 < err6 {
            return m5;
        }
    }
    #[cfg(fault = "bc7_skip_mode5_alpha")]
    let _ = (alpha_span, rgb_span);
    m6
}

fn encode_mode6(
    pixels: &[[u8; 4]; 16],
    lo: [u8; 4],
    hi: [u8; 4],
    sum: [f32; 4],
) -> ([u8; 16], i64) {
    let mean = [sum[0] / 16.0, sum[1] / 16.0, sum[2] / 16.0, sum[3] / 16.0];
    let mut dom = 0usize;
    let mut best_span = 0u8;
    for c in 0..4 {
        let span = hi[c] - lo[c];
        if span > best_span {
            best_span = span;
            dom = c;
        }
    }
    let mut axis = [0.0f32; 4];
    for p in pixels {
        let sign = if (p[dom] as f32) >= mean[dom] {
            1.0
        } else {
            -1.0
        };
        for c in 0..4 {
            axis[c] += sign * (p[c] as f32 - mean[c]);
        }
    }
    let axis_len2 = axis.iter().map(|v| v * v).sum::<f32>();
    if axis_len2 < 1e-6 {
        for c in 0..4 {
            axis[c] = (hi[c] - lo[c]) as f32;
        }
    }
    let mut min_t = f32::MAX;
    let mut max_t = f32::MIN;
    let mut min_idx = 0usize;
    let mut max_idx = 0usize;
    for (k, p) in pixels.iter().enumerate() {
        let t = (0..4)
            .map(|c| (p[c] as f32 - mean[c]) * axis[c])
            .sum::<f32>();
        if t < min_t {
            min_t = t;
            min_idx = k;
        }
        if t > max_t {
            max_t = t;
            max_idx = k;
        }
    }
    let mut e0 = pixels[min_idx].map(|v| v as f32);
    let mut e1 = pixels[max_idx].map(|v| v as f32);

    let d = [e1[0] - e0[0], e1[1] - e0[1], e1[2] - e0[2], e1[3] - e0[3]];
    let dd = d.iter().map(|v| v * v).sum::<f32>();
    if dd > 1e-4 {
        let inv_dd = 1.0 / dd;
        let mut a00 = 0.0f32;
        let mut a01 = 0.0f32;
        let mut a11 = 0.0f32;
        let mut b0 = [0.0f32; 4];
        let mut b1 = [0.0f32; 4];
        for p in pixels {
            let proj = ((0..4)
                .map(|c| (p[c] as f32 - e0[c]) * d[c])
                .sum::<f32>()
                * inv_dd)
                .clamp(0.0, 1.0);
            let idx = (proj * 15.0 + 0.5) as usize;
            let w1 = WEIGHTS4[idx.min(15)] as f32 * (1.0 / 64.0);
            let w0 = 1.0 - w1;
            a00 += w0 * w0;
            a01 += w0 * w1;
            a11 += w1 * w1;
            for c in 0..4 {
                let v = p[c] as f32;
                b0[c] += w0 * v;
                b1[c] += w1 * v;
            }
        }
        let det = a00 * a11 - a01 * a01;
        if det.abs() > 1e-4 {
            let inv_det = 1.0 / det;
            for c in 0..4 {
                e0[c] = ((a11 * b0[c] - a01 * b1[c]) * inv_det).clamp(0.0, 255.0);
                e1[c] = ((a00 * b1[c] - a01 * b0[c]) * inv_det).clamp(0.0, 255.0);
            }
        }
    }

    let (mut q0, mut p0, u0) = quantize_endpoint_m6(e0);
    let (mut q1, mut p1, u1) = quantize_endpoint_m6(e1);
    let mut palette = [[0i32; 4]; 16];
    for i in 0..16 {
        let w = WEIGHTS4[i] as i32;
        let iw = 64 - w;
        for c in 0..4 {
            palette[i][c] = (iw * u0[c] as i32 + w * u1[c] as i32 + 32) >> 6;
        }
    }
    let mut indices = [0u8; 16];
    let mut total_err = 0i64;
    let dir = [
        u1[0] as f32 - u0[0] as f32,
        u1[1] as f32 - u0[1] as f32,
        u1[2] as f32 - u0[2] as f32,
        u1[3] as f32 - u0[3] as f32,
    ];
    let dir2 = dir.iter().map(|v| v * v).sum::<f32>();
    if dir2 > 1e-4 {
        let inv_dir2 = 1.0 / dir2;
        for (k, p) in pixels.iter().enumerate() {
            let proj = ((0..4)
                .map(|c| (p[c] as f32 - u0[c] as f32) * dir[c])
                .sum::<f32>()
                * inv_dir2)
                .clamp(0.0, 1.0);
            let center = (proj * 15.0 + 0.5) as usize;
            let start = center.saturating_sub(1);
            let end = (center + 1).min(15);
            let mut best_i = center.min(15);
            let mut best_e = i32::MAX;
            for i in start..=end {
                let mut e = 0i32;
                for c in 0..4 {
                    let diff = p[c] as i32 - palette[i][c];
                    e += diff * diff;
                }
                if e < best_e {
                    best_e = e;
                    best_i = i;
                }
            }
            indices[k] = best_i as u8;
            total_err += best_e as i64;
        }
    } else {
        for p in pixels {
            for c in 0..4 {
                let diff = p[c] as i32 - palette[0][c];
                total_err += (diff * diff) as i64;
            }
        }
    }

    if indices[0] >= 8 {
        std::mem::swap(&mut q0, &mut q1);
        std::mem::swap(&mut p0, &mut p1);
        for idx in &mut indices {
            *idx = 15 - *idx;
        }
    }
    (pack_mode6(q0, q1, p0, p1, &indices), total_err)
}

#[inline]
fn unquant7(v: u8) -> u8 {
    (v << 1) | (v >> 6)
}

#[inline]
fn quant7(v: f32) -> u8 {
    ((v.clamp(0.0, 255.0) * (127.0 / 255.0)).round() as u8).min(127)
}

fn encode_mode5(
    pixels: &[[u8; 4]; 16],
    lo: [u8; 4],
    hi: [u8; 4],
    sum: [f32; 4],
) -> ([u8; 16], i64) {
    // 1) Independent 3D RGB fit (7-bit endpoints + 2-bit indices).
    let mean = [sum[0] / 16.0, sum[1] / 16.0, sum[2] / 16.0];
    let mut dom = 0usize;
    let mut best_span = 0u8;
    for c in 0..3 {
        let span = hi[c] - lo[c];
        if span > best_span {
            best_span = span;
            dom = c;
        }
    }
    let mut axis = [0.0f32; 3];
    for p in pixels {
        let sign = if (p[dom] as f32) >= mean[dom] {
            1.0
        } else {
            -1.0
        };
        for c in 0..3 {
            axis[c] += sign * (p[c] as f32 - mean[c]);
        }
    }
    if axis.iter().map(|v| v * v).sum::<f32>() < 1e-6 {
        for c in 0..3 {
            axis[c] = (hi[c] - lo[c]) as f32;
        }
    }
    let mut min_t = f32::MAX;
    let mut max_t = f32::MIN;
    let mut min_k = 0usize;
    let mut max_k = 0usize;
    for (k, p) in pixels.iter().enumerate() {
        let t = (0..3)
            .map(|c| (p[c] as f32 - mean[c]) * axis[c])
            .sum::<f32>();
        if t < min_t {
            min_t = t;
            min_k = k;
        }
        if t > max_t {
            max_t = t;
            max_k = k;
        }
    }
    let mut e0 = [pixels[min_k][0] as f32, pixels[min_k][1] as f32, pixels[min_k][2] as f32];
    let mut e1 = [pixels[max_k][0] as f32, pixels[max_k][1] as f32, pixels[max_k][2] as f32];
    let d = [e1[0] - e0[0], e1[1] - e0[1], e1[2] - e0[2]];
    let dd = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    if dd > 1e-4 {
        let inv_dd = 1.0 / dd;
        let (mut a00, mut a01, mut a11) = (0.0f32, 0.0f32, 0.0f32);
        let (mut b0, mut b1) = ([0.0f32; 3], [0.0f32; 3]);
        for p in pixels {
            let proj = (((p[0] as f32 - e0[0]) * d[0]
                + (p[1] as f32 - e0[1]) * d[1]
                + (p[2] as f32 - e0[2]) * d[2])
                * inv_dd)
                .clamp(0.0, 1.0);
            let idx = (proj * 3.0 + 0.5) as usize;
            let w1 = WEIGHTS2[idx.min(3)] as f32 * (1.0 / 64.0);
            let w0 = 1.0 - w1;
            a00 += w0 * w0;
            a01 += w0 * w1;
            a11 += w1 * w1;
            for c in 0..3 {
                let v = p[c] as f32;
                b0[c] += w0 * v;
                b1[c] += w1 * v;
            }
        }
        let det = a00 * a11 - a01 * a01;
        if det.abs() > 1e-4 {
            let inv_det = 1.0 / det;
            for c in 0..3 {
                e0[c] = ((a11 * b0[c] - a01 * b1[c]) * inv_det).clamp(0.0, 255.0);
                e1[c] = ((a00 * b1[c] - a01 * b0[c]) * inv_det).clamp(0.0, 255.0);
            }
        }
    }
    let mut c0 = [quant7(e0[0]), quant7(e0[1]), quant7(e0[2])];
    let mut c1 = [quant7(e1[0]), quant7(e1[1]), quant7(e1[2])];
    let u0 = [unquant7(c0[0]) as i32, unquant7(c0[1]) as i32, unquant7(c0[2]) as i32];
    let u1 = [unquant7(c1[0]) as i32, unquant7(c1[1]) as i32, unquant7(c1[2]) as i32];
    let mut c_pal = [[0i32; 3]; 4];
    for i in 0..4 {
        let w = WEIGHTS2[i] as i32;
        let iw = 64 - w;
        for c in 0..3 {
            c_pal[i][c] = (iw * u0[c] + w * u1[c] + 32) >> 6;
        }
    }
    let mut c_idx = [0u8; 16];
    let mut total_err = 0i64;
    for (k, p) in pixels.iter().enumerate() {
        let mut best_i = 0usize;
        let mut best_e = i32::MAX;
        for i in 0..4 {
            let e = (p[0] as i32 - c_pal[i][0]).pow(2)
                + (p[1] as i32 - c_pal[i][1]).pow(2)
                + (p[2] as i32 - c_pal[i][2]).pow(2);
            if e < best_e {
                best_e = e;
                best_i = i;
            }
        }
        c_idx[k] = best_i as u8;
        total_err += best_e as i64;
    }
    if c_idx[0] >= 2 {
        std::mem::swap(&mut c0, &mut c1);
        for i in &mut c_idx {
            *i = 3 - *i;
        }
    }

    // 2) Independent 1D Alpha fit (exact 8-bit endpoints + 2-bit indices).
    let mut a0 = lo[3];
    let mut a1 = hi[3];
    let mut a_pal = [0i32; 4];
    for i in 0..4 {
        let w = WEIGHTS2[i] as i32;
        a_pal[i] = ((64 - w) * a0 as i32 + w * a1 as i32 + 32) >> 6;
    }
    let mut a_idx = [0u8; 16];
    for (k, p) in pixels.iter().enumerate() {
        let mut best_i = 0usize;
        let mut best_e = i32::MAX;
        for i in 0..4 {
            let d = p[3] as i32 - a_pal[i];
            let e = d * d;
            if e < best_e {
                best_e = e;
                best_i = i;
            }
        }
        a_idx[k] = best_i as u8;
        total_err += best_e as i64;
    }
    if a_idx[0] >= 2 {
        std::mem::swap(&mut a0, &mut a1);
        for i in &mut a_idx {
            *i = 3 - *i;
        }
    }

    (pack_mode5(c0, c1, a0, a1, &c_idx, &a_idx), total_err)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Independent Khronos BC7 Mode 5 + Mode 6 decoder for exact bit-level validation.
    pub fn decode_block(bytes: &[u8]) -> [[u8; 4]; 16] {
        let bits = u128::from_le_bytes(bytes[..16].try_into().unwrap());
        let mode = bits.trailing_zeros();
        let mut out = [[0u8; 4]; 16];
        match mode {
            6 => {
                let mut pos = 7u32;
                let mut e0 = [0u32; 4];
                let mut e1 = [0u32; 4];
                for c in 0..4 {
                    e0[c] = ((bits >> pos) & 0x7F) as u32;
                    pos += 7;
                    e1[c] = ((bits >> pos) & 0x7F) as u32;
                    pos += 7;
                }
                let p0 = ((bits >> 63) & 1) as u32;
                let p1 = ((bits >> 64) & 1) as u32;
                for c in 0..4 {
                    e0[c] = (e0[c] << 1) | p0;
                    e1[c] = (e1[c] << 1) | p1;
                }
                let idx0 = ((bits >> 65) & 0x7) as usize;
                pos = 68;
                for k in 0..16 {
                    let idx = if k == 0 {
                        idx0
                    } else {
                        let v = ((bits >> pos) & 0xF) as usize;
                        pos += 4;
                        v
                    };
                    let w = WEIGHTS4[idx];
                    let iw = 64 - w;
                    for c in 0..4 {
                        out[k][c] = ((iw * e0[c] + w * e1[c] + 32) >> 6) as u8;
                    }
                }
            }
            5 => {
                assert_eq!((bits >> 6) & 3, 0, "expected rotation 0");
                let mut pos = 8u32;
                let mut c0 = [0u32; 3];
                let mut c1 = [0u32; 3];
                for c in 0..3 {
                    let v0 = ((bits >> pos) & 0x7F) as u32;
                    pos += 7;
                    let v1 = ((bits >> pos) & 0x7F) as u32;
                    pos += 7;
                    c0[c] = (v0 << 1) | (v0 >> 6);
                    c1[c] = (v1 << 1) | (v1 >> 6);
                }
                let a0 = ((bits >> 50) & 0xFF) as u32;
                let a1 = ((bits >> 58) & 0xFF) as u32;
                let c0_idx = ((bits >> 66) & 1) as usize;
                let a0_idx = ((bits >> 97) & 1) as usize;
                for k in 0..16 {
                    let ci = if k == 0 {
                        c0_idx
                    } else {
                        ((bits >> (67 + 2 * (k as u32 - 1))) & 3) as usize
                    };
                    let ai = if k == 0 {
                        a0_idx
                    } else {
                        ((bits >> (98 + 2 * (k as u32 - 1))) & 3) as usize
                    };
                    let cw = WEIGHTS2[ci];
                    let aw = WEIGHTS2[ai];
                    for c in 0..3 {
                        out[k][c] = (((64 - cw) * c0[c] + cw * c1[c] + 32) >> 6) as u8;
                    }
                    out[k][3] = (((64 - aw) * a0 + aw * a1 + 32) >> 6) as u8;
                }
            }
            other => panic!("unexpected BC7 mode {other}"),
        }
        out
    }

    fn psnr(orig: &[u8], decoded: &[u8]) -> f64 {
        let mse: f64 = orig
            .iter()
            .zip(decoded)
            .map(|(&a, &b)| {
                let d = a as f64 - b as f64;
                d * d
            })
            .sum::<f64>()
            / orig.len() as f64;
        if mse <= 1e-12 {
            99.0
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        }
    }

    #[test]
    fn roundtrip_quality_across_gradients_cutouts_and_sub_block_mips() {
        let (w, h) = (16u32, 16u32);
        // 1) Smooth opaque PBR albedo + normal gradient (exercises Mode 6).
        let mut opaque = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                opaque[i] = (40 + x * 12) as u8;
                opaque[i + 1] = (40 + x * 8 + y * 4) as u8;
                opaque[i + 2] = (128 + x * 6) as u8;
                opaque[i + 3] = 255;
            }
        }
        let enc_opaque = encode_rgba(&opaque, w, h);
        assert_eq!(enc_opaque.len(), encoded_bytes(w, h));
        assert_eq!(enc_opaque.len(), (w * h) as usize); // 4x smaller than RGBA8
        let mut dec_opaque = vec![0u8; opaque.len()];
        for ty in 0..4 {
            for tx in 0..4 {
                let blk = decode_block(&enc_opaque[(ty * 4 + tx) * 16..]);
                for py in 0..4 {
                    for px in 0..4 {
                        let i = (((ty * 4 + py) * 16 + (tx * 4 + px)) * 4) as usize;
                        dec_opaque[i..i + 4].copy_from_slice(&blk[py * 4 + px]);
                    }
                }
            }
        }
        let db_opaque = psnr(&opaque, &dec_opaque);
        assert!(db_opaque > 42.0, "expected >42 dB BC7 PSNR on smooth opaque, got {db_opaque:.2} dB");

        // 2) Alpha cutout edge over a shaded RGB ramp (exercises Mode 5 independent alpha!).
        let mut cutout = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let shade = (40 + x * 9 + y * 5) as u8;
                cutout[i] = shade;
                cutout[i + 1] = shade.saturating_add(24);
                cutout[i + 2] = shade / 2 + 20;
                cutout[i + 3] = if x + y > 14 { 255 } else { 0 };
            }
        }
        let enc_cutout = encode_rgba(&cutout, w, h);
        let mut dec_cutout = vec![0u8; cutout.len()];
        for ty in 0..4 {
            for tx in 0..4 {
                let blk = decode_block(&enc_cutout[(ty * 4 + tx) * 16..]);
                for py in 0..4 {
                    for px in 0..4 {
                        let i = (((ty * 4 + py) * 16 + (tx * 4 + px)) * 4) as usize;
                        dec_cutout[i..i + 4].copy_from_slice(&blk[py * 4 + px]);
                    }
                }
            }
        }
        let db_cutout = psnr(&cutout, &dec_cutout);
        assert!(db_cutout > 40.0, "expected >40 dB BC7 PSNR on cutout+gradient, got {db_cutout:.2} dB");
        // Verify alpha cutout masks stay within 1/255 across the entire 16x16 image.
        for k in 0..(w * h) as usize {
            assert!(dec_cutout[k * 4 + 3].abs_diff(cutout[k * 4 + 3]) <= 1);
        }

        // 3) Sub-4x4 mip levels (2x2 and 1x1) encode to a single valid 16-byte block.
        let mip2 = [
            80u8, 90, 100, 255, 100, 110, 120, 255,
            96, 106, 116, 255, 116, 126, 136, 255,
        ];
        let enc2 = encode_rgba(&mip2, 2, 2);
        assert_eq!(enc2.len(), 16);
        let blk2 = decode_block(&enc2);
        for y in 0..2 {
            for x in 0..2 {
                let off = (y * 2 + x) * 4;
                for c in 0..4 {
                    assert!(blk2[y * 4 + x][c].abs_diff(mip2[off + c]) <= 2);
                }
            }
        }
        let mip1 = [123u8, 45, 200, 255];
        let enc1 = encode_rgba(&mip1, 1, 1);
        assert_eq!(enc1.len(), 16);
        let blk1 = decode_block(&enc1);
        for c in 0..4 {
            assert!(blk1[0][c].abs_diff(mip1[c]) <= 1);
        }
    }
}
