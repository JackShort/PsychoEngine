//! Shared sky layout. Version 1 has seven log-encoded latitude/longitude
//! images. Version 2 also carries the diffuse coefficients and a BRDF
//! integral split into two factors. Neither requires an extra GPU binding.
use glam::{Vec3, Vec4, vec3};
use std::f32::consts::{PI, TAU};

pub const LEVELS: usize = 7;
pub const TOP: usize = 2048;
pub const LUT_WIDTH: usize = 128;
pub const LUT_BYTES: usize = LUT_WIDTH * LUT_WIDTH / 2;
pub const SH_BYTES: usize = 9 * 3 * 4;
pub const LIMIT: usize = 24 * 1024 * 1024;
pub const GGX: &[u8; 4] = b"DME2";
pub const BOX: &[u8; 4] = b"DME1";

pub struct SkyData<'a> {
    pub bands: [Vec4; 9],
    pub brdf: Option<&'a [u8]>,
    pub levels: [&'a [u8]; LEVELS],
}
pub fn read(data: &[u8]) -> Result<SkyData<'_>, String> {
    if data.len() > LIMIT {
        return Err("sky exceeds 24 MiB".into());
    }
    let (magic, mut stream) = data.split_at_checked(4).ok_or("incomplete sky")?;
    let mut bands = [Vec4::ZERO; 9];
    let brdf = if magic == GGX {
        let (head, rest) = stream
            .split_at_checked(SH_BYTES)
            .ok_or("incomplete sky coefficient table")?;
        for (band, rgb) in bands.iter_mut().zip(head.chunks_exact(12)) {
            for i in 0..3 {
                let c = f32::from_le_bytes(rgb[4 * i..4 * i + 4].try_into().unwrap());
                if !c.is_finite() || c.abs() > 128. {
                    return Err("invalid sky coefficient".into());
                }
                band[i] = c;
            }
        }
        let (lut, rest) = rest
            .split_at_checked(LUT_BYTES)
            .ok_or("incomplete BRDF integration map")?;
        stream = rest;
        Some(lut)
    } else if magic == BOX {
        None
    } else {
        return Err("invalid sky magic".into());
    };
    let mut levels = [&[][..]; LEVELS];
    for slot in &mut levels {
        let (len, rest) = stream.split_at_checked(4).ok_or("incomplete sky header")?;
        let length = u32::from_le_bytes(len.try_into().unwrap()) as usize;
        let (chunk, rest) = rest.split_at_checked(length).ok_or("truncated sky image")?;
        if chunk.is_empty() {
            return Err("empty sky image".into());
        }
        *slot = chunk;
        stream = rest;
    }
    if !stream.is_empty() {
        return Err("trailing data after sky".into());
    }
    Ok(SkyData {
        bands,
        brdf,
        levels,
    })
}

/// The azimuth increases from +X toward +Z. At the longitude seam the
/// azimuth is ±π. Pixels are integrated and sampled at their centres.
pub fn direction(u: f32, v: f32) -> Vec3 {
    let (z, x) = (TAU * (u - 0.5)).sin_cos();
    let (l, y) = (PI * v).sin_cos();
    vec3(x * l, y, z * l)
}
pub fn uv(d: Vec3) -> [f32; 2] {
    [0.5 + d.z.atan2(d.x) / TAU, d.y.clamp(-1., 1.).acos() / PI]
}
pub fn rotated(d: Vec3, yaw: f32) -> Vec3 {
    let (s, c) = yaw.sin_cos();
    vec3(c * d.x - s * d.z, d.y, s * d.x + c * d.z)
}
/// Real harmonic basis in a Y-up frame. The normalizations and clamped
/// cosine convolution factors are included in the stored coefficients.
pub fn basis(n: Vec3) -> [f32; 9] {
    let (x, y, z) = (n.x, n.y, n.z);
    [
        1.,
        x,
        y,
        z,
        x * y,
        y * z,
        z * x,
        3. * y * y - 1.,
        x * x - z * z,
    ]
}
pub fn diffuse(bands: &[Vec4; 9], n: Vec3) -> Vec3 {
    let mut rgb = Vec3::ZERO;
    for (a, k) in bands.iter().zip(basis(n)) {
        rgb += a.truncate() * k
    }
    rgb.max(Vec3::ZERO)
}
pub fn roughness(level: usize) -> f32 {
    let t = level as f32 / (LEVELS - 1) as f32;
    t * t
}
pub fn lod(r: f32) -> f32 {
    r.clamp(0., 1.).sqrt() * (LEVELS - 1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direction_and_level_mapping() {
        for i in 0..LEVELS {
            assert!((lod(roughness(i)) - i as f32).abs() < 1e-5);
        }
        for ix in 0..32 {
            for iy in 0..16 {
                let u = (ix as f32 + 0.5) / 32.;
                let v = (iy as f32 + 0.5) / 16.;
                let [a, b] = uv(direction(u, v));
                assert!((a - u).abs() + (b - v).abs() < 1e-5)
            }
        }
        assert!((rotated(Vec3::X, PI * 0.5) - Vec3::Z).length() < 1e-5);
    }
    #[test]
    fn bad_header_is_never_interpreted_as_legacy() {
        for magic in [BOX, GGX] {
            let mut data = magic.to_vec();
            if magic == GGX {
                data.resize(4 + SH_BYTES + LUT_BYTES, 0);
            }
            for _ in 0..LEVELS {
                data.extend(1_u32.to_le_bytes());
                data.push(7)
            }
            let d = read(&data).unwrap();
            assert_eq!(d.brdf.is_some(), magic == GGX);
            assert_eq!(d.levels[6], [7]);
            assert!(read(&data[..data.len() - 1]).is_err());
            data.push(1);
            assert!(read(&data).is_err());
            if magic == GGX {
                data.truncate(data.len() - 1);
                data[8..12].copy_from_slice(&f32::NAN.to_le_bytes());
                assert!(read(&data).is_err());
            }
        }
    }
}
