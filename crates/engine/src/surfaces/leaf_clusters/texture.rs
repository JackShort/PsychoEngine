//! Offline leaf-group shading. Preserve the authored opacity at every
//! texel. Visibility and shadows read the original layer at runtime.

use super::super::{average, encode as encode_tile};
use anyhow::{Context, Result};
use art::{
    Vec2, Vec3,
    material::{self, Layer},
};

pub(super) const INITIAL_LIMIT: usize = 8 * 1024;
const PACKET_LIMIT: usize = 256 * 1024;

/// The cooker folds a centered blade into a small spray. Match the entire
/// silhouette first. A name, model family or slot cannot be sufficient
/// evidence of a single blade.
pub(super) fn blade(alpha: &[u8], n: usize) -> bool {
    if !(64..=512).contains(&n) || alpha.len() != n * n {
        return false;
    }
    let mut total = 0;
    let mut inside = 0;
    let mut hits = 0;
    let mut max_width = 0;
    for (j, row) in alpha.chunks_exact(n).enumerate() {
        let mut width = 0;
        let v = (j as f32 + 0.5) / n as f32;
        let half = 0.245 * (1. - 7.1 * (v - 0.54).powi(2));
        for (i, &a) in row.iter().enumerate() {
            let covered = usize::from(a >= 112);
            width += covered;
            if (0.18..=0.80).contains(&v) && ((i as f32 + 0.5) / n as f32 - 0.5).abs() < half {
                inside += 1;
                hits += covered;
            }
        }
        if !(0.18..=0.83).contains(&v) && width * 4 > n {
            return false;
        }
        total += width;
        max_width = max_width.max(width);
    }
    (n * n * 22..=n * n * 33).contains(&(total * 100))
        && (n * 48..=n * 61).contains(&(max_width * 100))
        && hits * 100 >= inside * 96
        && material::cutouts::grid(alpha, n, n, 1, 1).is_some()
}

// A spray of overlapping, irregularly staggered real leaves within
// the unchanged cutout. Each row gives stem, tip and transverse scale
// in the unit card. Draw rear leaves before the younger central ones.
const SPRAY: [[f32; 5]; 14] = [
    [0.45, 0.78, 0.24, 0.67, 0.34],
    [0.53, 0.78, 0.72, 0.65, 0.34],
    [0.43, 0.61, 0.20, 0.51, 0.35],
    [0.55, 0.59, 0.78, 0.45, 0.31],
    [0.50, 0.68, 0.40, 0.43, 0.35],
    [0.57, 0.47, 0.68, 0.25, 0.35],
    [0.44, 0.42, 0.33, 0.22, 0.34],
    [0.54, 0.36, 0.47, 0.10, 0.33],
    [0.46, 0.58, 0.26, 0.36, 0.33],
    [0.49, 0.58, 0.63, 0.36, 0.33],
    [0.48, 0.70, 0.73, 0.59, 0.35],
    [0.48, 0.75, 0.29, 0.55, 0.35],
    [0.50, 0.83, 0.55, 0.60, 0.30],
    [0.48, 0.62, 0.44, 0.36, 0.28],
];

fn sample(tile: &material::Tile, uv: Vec2) -> [f32; 8] {
    let p = uv * tile.edge as f32 - 0.5;
    let n = tile.edge as usize;
    let k = 4 * (p.y as usize * n + p.x as usize);
    let (fx, fy) = (p.x.fract(), p.y.fract());
    let mut sum = [0f32; 8];
    for (at, w) in [
        (k, (1. - fx) * (1. - fy)),
        (k + 4, fx * (1. - fy)),
        (k + n * 4, (1. - fx) * fy),
        (k + n * 4 + 4, fx * fy),
    ] {
        for c in 0..4 {
            sum[c] += tile.color[at + c] as f32 * w;
            sum[4 + c] += tile.response[at + c] as f32 * w;
        }
    }
    sum
}

pub(super) fn raster(source: &material::Tile, slot: u32) -> material::Tile {
    let edge = source.edge;
    let n = edge as usize;
    let mut color = source.color.clone();
    let mut response = source.response.clone();

    let leaves = SPRAY.map(|[x, y, u, v, w]| {
        let root = Vec2::new(x, y);
        let ray = Vec2::new(u, v) - root;
        let axis = ray.normalize();
        let right = Vec2::new(-axis.y, axis.x);
        (root, right, axis, w, ray.length())
    });
    for j in 0..n {
        for i in 0..n {
            let dst = 4 * (j * n + i);
            if color[dst + 3] == 0 {
                continue;
            }
            let p = Vec2::new(i as f32 + 0.5, j as f32 + 0.5) / edge as f32;
            let mut rgb = Vec3::from_array([0, 1, 2].map(|k| color[dst + k] as f32)) * 0.56;
            let mut normal = Vec2::ZERO;
            let mut rough = source.response[dst + 2] as f32;
            for (k, &(root, right, axis, w, h)) in leaves.iter().enumerate() {
                let d = p - root;
                let uv = Vec2::new(0.49 + d.dot(right) / w, 0.85 - 0.73 * d.dot(axis) / h);
                if !(0.13..0.87).contains(&uv.x) || !(0.05..0.92).contains(&uv.y) {
                    continue;
                }
                let local = sample(source, uv);
                let buried = uv + Vec2::new(-0.026, 0.058);
                let shadow = source.color[4
                    * ((buried.y * edge as f32) as usize * n + (buried.x * edge as f32) as usize)
                    + 3] as f32
                    / 255.;
                let opacity = local[3] / 255.;
                let gain = 0.85 + 0.05 * ((k * 11 + 1) % 7) as f32;
                rgb = (rgb * (1. - 0.35 * shadow))
                    .lerp(Vec3::new(local[0], local[1], local[2]) * gain, opacity);
                let tilt =
                    right * (local[4] - 128. + 150. * (uv.x - 0.49)) - axis * (local[5] - 128.);
                normal = normal.lerp(tilt, opacity);
                rough += (local[6] - rough) * opacity;
            }
            for k in 0..3 {
                color[dst + k] = rgb[k].round() as u8
            }
            response[dst] = (128. + normal.x).round() as u8;
            response[dst + 1] = (128. + normal.y).round() as u8;
            response[dst + 2] = rough.round() as u8;
        }
    }
    material::filter::pad(&mut color, &mut response, n);
    material::Tile {
        slot,
        edge,
        flags: source.flags | material::MODEL,
        color,
        response,
    }
}

pub(super) fn encode(tile: material::Tile, authored: &[material::Encoded<'_>]) -> Result<Vec<u8>> {
    let (slot, flags) = (tile.slot, tile.flags);
    let mut packets = Vec::new();
    let mut status = Ok(());
    tile.levels(|edge, color, response| {
        if !material::EDGES.contains(&edge) || status.is_err() {
            return;
        }
        let n = color.len() / 4;
        let mut rgb = Vec::with_capacity(n * 3);
        let mut nrm = Vec::with_capacity(n * 3);
        // Legacy assets can carry independently resized masks at 64 and
        // 256. Generating a fresh pyramid from the largest blade would
        // filter these differently from the original even before JPEG.
        let mut extra = if let Some(source) = authored.iter().find(|t| t.edge == edge) {
            match miniz_oxide::inflate::decompress_to_vec_with_limit(source.extra, 2 * n) {
                Ok(v) if v.len() == 2 * n => v,
                _ => {
                    status = Err(anyhow::anyhow!("invalid source leaf coverage at {edge}"));
                    return;
                }
            }
        } else {
            Vec::with_capacity(n * 2)
        };
        for (a, b) in color.chunks_exact(4).zip(response.chunks_exact(4)) {
            rgb.extend_from_slice(&a[..3]);
            nrm.extend_from_slice(&b[..3]);
            if authored.is_empty() {
                extra.extend_from_slice(&[a[3], b[3]])
            }
        }
        status =
            encode_tile(edge, slot, flags, &rgb, &nrm, &extra).map(|packet| packets.push(packet));
    });
    status?;
    // Tile::levels walks from large to small. MAT1 assets are stored
    // in residency order, starting at the 64 px foundation.
    packets.reverse();
    Ok(packets.concat())
}

pub(super) fn prepare(
    source: &[u8],
    source_slot: u32,
    id: &str,
    slot: u32,
) -> Result<Option<(Layer, Vec<u8>)>> {
    let tiles = material::parse(source).map_err(anyhow::Error::msg)?;
    material::detail::stack(&tiles).map_err(anyhow::Error::msg)?;
    let Some(tile) = tiles
        .iter()
        .find(|m| m.slot == source_slot && m.edge == 512)
    else {
        return Ok(None);
    };
    if tile.flags & 0xff & !material::CUTOUT != (material::ALPHA | material::LEAVES) {
        return Ok(None);
    }
    let raw = tile.decode().map_err(anyhow::Error::msg)?;
    let alpha = raw.color.chunks_exact(4).map(|p| p[3]).collect::<Vec<_>>();
    if !blade(&alpha, 512) {
        return Ok(None);
    }
    let map = raster(&raw, slot);
    let bytes = encode(map, &tiles)?;
    let stack = material::parse(&bytes).map_err(anyhow::Error::msg)?;
    material::detail::stack(&stack).map_err(anyhow::Error::msg)?;
    let small = stack
        .iter()
        .find(|t| t.edge == 64)
        .context("missing cluster base")?;
    if small.bytes.len() > INITIAL_LIMIT || bytes.len() > PACKET_LIMIT {
        return Ok(None);
    }
    let base = small.decode().map_err(anyhow::Error::msg)?;
    // Normalize the local 32-bit slot in each MAT1 header. The same
    // derived stack can move between slots during a level transition.
    let mut hash = blake3::Hasher::new();
    for tile in stack {
        hash.update(&tile.bytes[..4])
            .update(&[0; 4])
            .update(&tile.bytes[8..]);
    }
    let layer = Layer {
        slot,
        flags: base.flags,
        id: format!("{id}/leaf-clusters"),
        average: Some(average(&base.color, true)),
        coverage: Some(material::mean_coverage(&base.color)),
        digest: Some(hash.finalize().to_hex().to_string()),
        ..Default::default()
    };
    Ok(Some((layer, bytes)))
}
