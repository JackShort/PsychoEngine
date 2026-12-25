//! A bake as a project stores it: the light of each part by the digest of that
//! part, so that it finds its place in whatever atlas a later build lays out.
//! With it goes a digest of everything that the light came from or met, by
//! name, so that a changed level can say what changed.
use super::light::{Air, Light, Mirror, PROBE, corner};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAGIC: &[u8; 8] = b"PELIGHT1";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    /// Layers of a texel, 2 or 4.
    pub layers: u32,
    /// See `Light::sun`.
    pub sun: [f32; 4],
    pub around: BTreeMap<String, String>,
    pub blocks: Vec<Part>,
    /// See `Light::air`, and its probes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<Air>,
    #[serde(skip)]
    pub probes: Vec<u32>,
    /// See `Light::mirror`, and its texels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
    #[serde(skip)]
    pub cubes: Vec<u32>,
    /// `rgb9e5` texels of the parts in order, layer after layer in each.
    #[serde(skip)]
    pub texels: Vec<u32>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// `room::Block::digest`: geometry, charts and place in the world.
    pub digest: String,
    /// Texels, without the margin.
    pub size: [u32; 2],
    /// Its box in the world, lowest corner first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f32; 6]>,
}
impl Kept {
    fn words(&self, size: [u32; 2]) -> usize {
        size[0] as usize * size[1] as usize * self.layers as usize
    }
    pub fn push(&mut self, digest: String, size: [u32; 2], texels: &[u32]) -> Result<(), String> {
        if texels.len() != self.words(size) {
            return Err("the light of a part has the wrong size".into());
        }
        self.blocks.push(Part { digest, size, bounds: None });
        self.texels.extend_from_slice(texels);
        Ok(())
    }
    /// Every part with its texels.
    pub fn parts(&self) -> impl Iterator<Item = (&Part, &[u32])> {
        let mut at = 0;
        self.blocks.iter().map(move |b| {
            let from = at;
            at += self.words(b.size);
            (b, &self.texels[from..at])
        })
    }
    pub fn write(&self) -> Vec<u8> {
        let head = serde_json::to_vec(self).expect("plain data");
        let mut planes: [Vec<u8>; 4] = std::array::from_fn(|_| Vec::with_capacity(self.texels.len()));
        for (b, texels) in self.parts() {
            for row in texels.chunks_exact((b.size[0] as usize).max(1)) {
                let mut last = [0; 4];
                for t in row {
                    let now = split(*t);
                    (0..4).for_each(|k| planes[k].push(now[k].wrapping_sub(last[k])));
                    last = now;
                }
            }
        }
        let mut body = planes.concat();
        // Each byte of a probe beside the same byte of the next.
        for k in 0..PROBE * 4 {
            body.extend(self.probes.chunks_exact(PROBE).map(|p| p[k / 4].to_le_bytes()[k % 4]));
        }
        for k in 0..4 {
            let mut last = 0;
            body.extend(self.cubes.iter().map(|t| {
                let now = split(*t)[k];
                now.wrapping_sub(std::mem::replace(&mut last, now))
            }));
        }
        let mut out = MAGIC.to_vec();
        out.extend((head.len() as u32).to_le_bytes());
        out.extend(head);
        out.extend(miniz_oxide::deflate::compress_to_vec(&body, 6));
        out
    }
    /// What a stored bake says of itself, without its light.
    fn head(bytes: &[u8]) -> Option<(Self, &[u8])> {
        let rest = bytes.strip_prefix(MAGIC)?;
        let (length, rest) = rest.split_first_chunk::<4>()?;
        let (head, body) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
        Some((serde_json::from_slice(head).ok()?, body))
    }
    pub fn describe(bytes: &[u8]) -> Result<Self, String> {
        Self::head(bytes).map(|h| h.0).ok_or_else(|| "this is no baked light, or of another version".into())
    }
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let broken = || "this baked light is damaged".to_owned();
        let (mut out, body) = Self::head(bytes).ok_or("this is no baked light, or of another version")?;
        let sides = |b: &Part| b.size.iter().all(|s| (1..=super::light::MAX_EDGE).contains(s));
        if !matches!(out.layers, 2 | 4) || !out.blocks.iter().all(sides) || out.air.is_some_and(|a| a.check().is_err()) || out.mirror.as_ref().is_some_and(|m| m.check().is_err()) {
            return Err(broken());
        }
        let total = out.blocks.iter().try_fold(0usize, |n, b| n.checked_add(out.words(b.size))).filter(|n| *n <= 1 << 30).ok_or_else(broken)?;
        let probes = out.air.map_or(0, |a| a.count());
        let cubes = out.mirror.as_ref().map_or(0, Mirror::texels);
        let size = total * 4 + probes * PROBE * 4 + cubes * 4;
        let planes = miniz_oxide::inflate::decompress_to_vec_with_limit(body, size).map_err(|_| broken())?;
        if planes.len() != size {
            return Err(broken());
        }
        let mut texels = Vec::with_capacity(total);
        for b in &out.blocks {
            for _ in 0..b.size[1] * out.layers {
                let mut last = [0u8; 4];
                for _ in 0..b.size[0] {
                    let at = texels.len();
                    (0..4).for_each(|k| last[k] = last[k].wrapping_add(planes[total * k + at]));
                    texels.push(join(last));
                }
            }
        }
        out.texels = texels;
        let (bytes, planes) = planes[total * 4..].split_at(probes * PROBE * 4);
        let mut last = [0u8; 4];
        out.cubes = (0..cubes)
            .map(|i| {
                (0..4).for_each(|k| last[k] = last[k].wrapping_add(planes[cubes * k + i]));
                join(last)
            })
            .collect();
        out.probes = (0..probes * PROBE).map(|i| u32::from_le_bytes(std::array::from_fn(|b| bytes[(i % PROBE * 4 + b) * probes + i / PROBE]))).collect();
        Ok(out)
    }
}
/// The low eight bits of each colour, then what is left: neighbours differ
/// little in each of the four.
fn split(t: u32) -> [u8; 4] {
    let c = [t & 511, t >> 9 & 511, t >> 18 & 511];
    [c[0] >> 1, c[1] >> 1, c[2] >> 1, (c[0] & 1) | (c[1] & 1) << 1 | (c[2] & 1) << 2 | (t >> 27) << 3].map(|v| v as u8)
}
fn join(b: [u8; 4]) -> u32 {
    let [r, g, b, rest] = b.map(u32::from);
    (r << 1 | rest & 1) | (g << 1 | rest >> 1 & 1) << 9 | (b << 1 | rest >> 2 & 1) << 18 | (rest >> 3) << 27
}
impl Light {
    /// Lay the light of one part into the atlas.
    pub fn put(&self, atlas: &mut [u32], place: u32, size: [u32; 2], texels: &[u32]) {
        let (page, at) = corner(place);
        let [wide, high] = self.size.map(|v| v as usize);
        let across = size[0] as usize;
        for layer in 0..self.layers as usize {
            for y in 0..size[1] as usize {
                let to = ((page as usize * self.layers as usize + layer) * high + at[1] as usize + y) * wide + at[0] as usize;
                let from = (layer * size[1] as usize + y) * across;
                atlas[to..to + across].copy_from_slice(&texels[from..from + across]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stored_bake_comes_back_and_a_damaged_one_does_not() {
        let mut kept = Kept { layers: 2, sun: [0., 1., 0., 3.], around: [("sky".into(), "a".into())].into(), ..Default::default() };
        let light = |n: u32, seed: u32| (0..n).map(|i| (i + seed).wrapping_mul(0x9e37_79b9) ^ i << 20).collect::<Vec<_>>();
        kept.push("one".into(), [5, 3], &light(30, 1)).unwrap();
        kept.push("two".into(), [1, 7], &light(14, 9)).unwrap();
        assert!(kept.push("bad".into(), [2, 2], &light(4, 0)).is_err());
        kept.air = Some(Air { dims: [2, 3, 2], origin: [1., 2., 3.], step: [1.; 3] });
        kept.probes = light(12 * PROBE as u32, 5);
        kept.mirror = Some(Mirror { side: 8, levels: 1, captures: vec![[0.; 3]] });
        kept.cubes = light(384, 9);
        let bytes = kept.write();
        assert_eq!(Kept::read(&bytes).unwrap(), kept);
        assert_eq!(Kept::describe(&bytes).unwrap().around, kept.around);
        for cut in [0, 7, 11, 40, bytes.len() - 3] {
            assert!(Kept::read(&bytes[..cut]).is_err(), "{cut}");
        }
        let mut wrong = kept.clone();
        wrong.blocks[0].size = [6, 3];
        let head = serde_json::to_vec(&wrong).unwrap();
        let mut bad = MAGIC.to_vec();
        bad.extend((head.len() as u32).to_le_bytes());
        bad.extend(head);
        bad.extend(&bytes[12 + serde_json::to_vec(&kept).unwrap().len()..]);
        assert!(Kept::read(&bad).is_err());
    }
}
