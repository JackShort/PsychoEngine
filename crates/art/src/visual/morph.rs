//! Quantized blend shapes. Mesh offsets are applied in bind space, before
//! skinning. The same packed displacement is used for GPU and CPU readback.
use super::*;

pub const MAX_MORPH_DELTAS: usize = 16_777_216;
/// Expanded morph delta ceiling for desktop-native (`game.budgets.target = "native"`)
/// builds where GPU adapters exceed WebGPU's 128 MiB storage-binding baseline.
pub const NATIVE_MAX_MORPH_DELTAS: usize = 67_108_864;
pub const fn max_morph_deltas(native: bool) -> usize {
    if native { NATIVE_MAX_MORPH_DELTAS } else { MAX_MORPH_DELTAS }
}

/// Three little-endian snorm16 pairs. The position range is per target
/// and per LOD. A normal difference can span two unit lengths.
#[derive(Clone, Copy, Default, Debug, Pod, Zeroable, PartialEq)]
#[repr(C)]
pub struct MorphDelta {
    pub position: [i16; 3],
    pub normal: [i16; 3],
}
impl MorphDelta {
    // A group index occupies exactly one 12-byte storage unit. The first
    // word counts from this target's start, so relocation never patches it.
    fn group(&self) -> (usize, u64) {
        let [offset, lo, hi]: [u32; 3] = bytemuck::cast(*self);
        (offset as usize, lo as u64 | ((hi as u64) << 32))
    }
    pub fn pack(p: Vec3, n: Vec3, scale: f32) -> Self {
        let encode = |v: Vec3| {
            v.to_array()
                .map(|x| (x.clamp(-1., 1.) * 32767.).round() as i16)
        };
        Self {
            position: encode(p / scale),
            normal: encode(n * 0.5),
        }
    }
    pub fn displacement(self, scale: f32) -> Vec3 {
        Vec3::from_array(self.position.map(|v| (v as f32 / 32767.).max(-1.))) * scale
    }
    pub fn direction(self) -> Vec3 {
        Vec3::from_array(self.normal.map(|v| (v as f32 / 32767.).max(-1.))) * 2.
    }
}

/// Within a stream all deltas belonging to one piece are contiguous in
/// target-major order. LOD remapping never relies on coincident positions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MorphSpan {
    pub vertex: u32,
    pub vertices: u32,
    pub first: u32,
    pub scales: Vec<f32>,
    /// Empty for legacy/dense spans. Otherwise one entry per logical target:
    /// an ordinal into the stored blocks, or None for an exact zero block.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Option<u16>>,
    /// Cumulative stored lengths in live block order, relative to first.
    /// Omitted for rectangular streams. Short blocks begin with one index
    /// record per 64 source vertices, followed by only the nonzero deltas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ends: Vec<u32>,
}

const GROUP: usize = 64;

impl MorphSpan {
    fn stored_blocks(&self) -> usize {
        if self.blocks.is_empty() {
            self.scales.len()
        } else {
            self.blocks.iter().flatten().count()
        }
    }
    pub fn count(&self) -> usize {
        self.ends.last().map_or_else(
            || (self.vertices as usize).saturating_mul(self.stored_blocks()),
            |&end| end as usize,
        )
    }
    /// Storage range, including any sparse index. Empty means a neutral shape.
    pub fn target(&self, t: usize) -> std::ops::Range<usize> {
        let block = if self.blocks.is_empty() {
            t
        } else if let Some(i) = self.blocks[t] {
            i as usize
        } else {
            return 0..0;
        };
        let base = self.first as usize;
        if self.ends.is_empty() {
            let first = base + block * self.vertices as usize;
            first..first + self.vertices as usize
        } else {
            let start = if block == 0 {
                0
            } else {
                self.ends[block - 1] as usize
            };
            base + start..base + self.ends[block] as usize
        }
    }
    /// Stored displacements only. Missing vertices have zero displacement.
    pub fn payload(&self, t: usize) -> std::ops::Range<usize> {
        let mut range = self.target(t);
        if !range.is_empty() && range.len() < self.vertices as usize {
            range.start += (self.vertices as usize).div_ceil(GROUP);
        }
        range
    }
    pub fn delta(&self, stream: &Stream, t: usize, vertex: u32) -> MorphDelta {
        let range = self.target(t);
        if range.is_empty() {
            return MorphDelta::default();
        }
        let v = (vertex - self.vertex) as usize;
        if range.len() == self.vertices as usize {
            return stream.deltas[range.start + v];
        }
        let (offset, mask) = stream.deltas[range.start + v / GROUP].group();
        let bit = 1u64 << (v % GROUP);
        if mask & bit == 0 {
            return MorphDelta::default();
        }
        let rank = (mask & (bit - 1)).count_ones() as usize;
        stream.deltas[range.start + offset + rank]
    }
    fn validate_index(&self, deltas: &[MorphDelta]) -> Result<(), String> {
        if self.ends.is_empty() {
            return Ok(());
        }
        let invalid = "invalid sparse blend shape index";
        if self.ends.len() != self.stored_blocks() {
            return Err(invalid.into());
        }
        let vertices = self.vertices as usize;
        let groups = vertices.div_ceil(GROUP);
        let mut start = 0usize;
        for &end in &self.ends {
            let block = deltas.get(start..end as usize).ok_or(invalid)?;
            start = end as usize;
            if block.len() == vertices {
                continue;
            }
            if block.len() > vertices || block.len() <= groups {
                return Err(invalid.into());
            }
            let mut expected = groups;
            for (i, header) in block[..groups].iter().enumerate() {
                let (offset, mask) = header.group();
                let remaining = vertices - i * GROUP;
                if offset != expected || (remaining < GROUP && mask >> remaining != 0) {
                    return Err(invalid.into());
                }
                expected += mask.count_ones() as usize;
            }
            if expected != block.len() {
                return Err(invalid.into());
            }
        }
        Ok(())
    }
    pub fn shifted(&self, vertices: u32, deltas: u32) -> Self {
        Self {
            vertex: self.vertex + vertices,
            first: self.first + deltas,
            ..self.clone()
        }
    }
    #[cfg(test)]
    fn validate(&self, g: &Stream, indices: &[u32], targets: usize) -> Result<(), String> {
        self.validate_for(g, indices, targets, false)
    }
    fn validate_for(&self, g: &Stream, indices: &[u32], targets: usize, native: bool) -> Result<(), String> {
        let end = self
            .vertex
            .checked_add(self.vertices)
            .ok_or("morph vertex overflow")?;
        if targets == 0
            || self.scales.len() != targets
            || targets > MAX_MORPH_TARGETS
            || (!self.blocks.is_empty()
                && (self.blocks.len() != targets
                    || self
                        .blocks
                        .iter()
                        .flatten()
                        .enumerate()
                        .any(|(i, &b)| b as usize != i)))
            || self.vertices == 0
            || end as usize > g.vertices.len()
            || self.count() > max_morph_deltas(native)
            || (self.first as usize).saturating_add(self.count()) > g.deltas.len()
            || indices.iter().any(|&i| !(self.vertex..end).contains(&i))
            || self.scales.iter().any(|v| !(1e-20..=1e10).contains(v))
        {
            return Err("invalid blend shape vertex, target or delta range".into());
        }
        let first = self.first as usize;
        self.validate_index(&g.deltas[first..first + self.count()])
    }
}

#[cfg(feature = "cook")]
impl Imported {
    /// A rig drives every primitive on its node. A smile may move the face but
    /// leave a coat entirely still. Remove only exact packed zeroes in both
    /// position and normal. Keep rig weights, order and LODs independent.
    pub fn compact_morphs(&mut self) -> Result<(), String> {
        fn pack<'a>(
            spans: impl Iterator<Item = &'a mut MorphSpan>,
            deltas: &mut Vec<MorphDelta>,
        ) -> Result<(), String> {
            let (mut read, mut write) = (0usize, 0usize);
            let mut headers = Vec::new();
            for span in spans {
                let len = span.vertices as usize;
                if read != span.first as usize
                    || len == 0
                    || span.scales.len() > MAX_MORPH_TARGETS
                    || (!span.blocks.is_empty()
                        && (span.blocks.len() != span.scales.len()
                            || span
                                .blocks
                                .iter()
                                .flatten()
                                .enumerate()
                                .any(|(i, &b)| b as usize != i)))
                {
                    return Err("inconsistent shape blocks before packing".into());
                }
                span.first = write as u32;
                if !span.ends.is_empty() {
                    let end = read
                        .checked_add(span.count())
                        .filter(|&n| n <= deltas.len())
                        .ok_or("truncated sparse shape block")?;
                    span.validate_index(&deltas[read..end])?;
                    deltas.copy_within(read..end, write);
                    write += end - read;
                    read = end;
                    continue;
                }
                let mut blocks = Vec::with_capacity(span.scales.len());
                let mut ends = Vec::with_capacity(span.scales.len());
                let mut sparse = false;
                for t in 0..span.scales.len() {
                    if !span.blocks.is_empty() && span.blocks[t].is_none() {
                        blocks.push(None);
                        continue;
                    }
                    let end = read
                        .checked_add(len)
                        .filter(|&n| n <= deltas.len())
                        .ok_or("truncated shape block")?;
                    let live = deltas[read..end]
                        .iter()
                        .filter(|&&d| d != MorphDelta::default())
                        .count();
                    if live == 0 {
                        blocks.push(None);
                        read = end;
                        continue;
                    }
                    blocks.push(Some(ends.len() as u16));
                    let groups = len.div_ceil(GROUP);
                    if len >= GROUP && groups + live < len {
                        // First compact left, then shift right into the saved space.
                        // Inserting the headers earlier would overwrite unread data.
                        sparse = true;
                        headers.clear();
                        let mut at = write;
                        for base in (read..end).step_by(GROUP) {
                            let mut mask = 0u64;
                            let offset = groups + at - write;
                            for i in base..end.min(base + GROUP) {
                                let d = deltas[i];
                                if d != MorphDelta::default() {
                                    mask |= 1u64 << (i - base);
                                    deltas[at] = d;
                                    at += 1;
                                }
                            }
                            headers.push(bytemuck::cast([
                                offset as u32,
                                mask as u32,
                                (mask >> 32) as u32,
                            ]));
                        }
                        deltas.copy_within(write..at, write + groups);
                        deltas[write..write + groups].copy_from_slice(&headers);
                        write = at + groups;
                    } else {
                        deltas.copy_within(read..end, write);
                        write += len;
                    }
                    ends.push((write - span.first as usize) as u32);
                    read = end;
                }
                span.blocks = if ends.len() == blocks.len() {
                    vec![]
                } else {
                    blocks
                };
                if sparse {
                    span.ends = ends;
                }
            }
            if read != deltas.len() {
                return Err("unbound shape blocks before packing".into());
            }
            deltas.truncate(write);
            Ok(())
        }
        pack(
            self.model
                .pieces
                .iter_mut()
                .filter_map(|p| p.morph.as_mut()),
            &mut self.stream.deltas,
        )?;
        pack(
            self.model
                .pieces
                .iter_mut()
                .filter_map(|p| p.detail_morph.as_mut()),
            &mut self.detail.deltas,
        )
    }
}

impl Piece {
    pub fn targets(&self, high: bool) -> Option<&MorphSpan> {
        if high && self.detail_morph.is_some() {
            self.detail_morph.as_ref()
        } else {
            self.morph.as_ref()
        }
    }
    pub fn deformed(&self, g: &Stream, high: bool, vertex: u32, pose: &Pose) -> (Vec3, Vec3) {
        let v = &g.vertices[vertex as usize];
        let mut p = Vec3::from_array(v.pos);
        let mut n =
            Vec3::from_array([v.normal[0], v.normal[1], v.normal[2]].map(|x| x as f32 / 127.));
        if let Some(span) = self.targets(high) {
            for (t, &w) in pose
                .weights(self.node)
                .iter()
                .enumerate()
                .filter(|(_, w)| **w != 0.)
            {
                let d = span.delta(g, t, vertex);
                p += d.displacement(span.scales[t]) * w;
                n += d.direction() * w;
            }
        }
        (p, n.normalize_or(Vec3::Y))
    }
    pub(super) fn validate_morph_for(
        &self,
        g: &Stream,
        high: bool,
        indices: &[u32],
        rig: &Rig,
        native: bool,
    ) -> Result<(), String> {
        let targets = self
            .node
            .and_then(|n| rig.morphs.get(&n))
            .map_or(0, Vec::len);
        match self.targets(high) {
            Some(span) => span.validate_for(g, indices, targets, native),
            None if targets == 0 => Ok(()),
            _ => Err("missing blend shape stream".into()),
        }
    }
}
impl Model {
    pub fn morph_rows(&self) -> usize {
        self.pieces
            .iter()
            .filter_map(|p| p.morph.as_ref())
            .map(|v| 1 + v.scales.len())
            .sum()
    }
    pub fn detail_deltas(&self) -> usize {
        self.pieces
            .iter()
            .filter_map(|p| p.detail_morph.as_ref())
            .fold(0usize, |n, v| n.saturating_add(v.count()))
    }
}
impl Catalog {
    pub fn morph_rows(&self) -> usize {
        self.copies()
            .unwrap_or_default()
            .iter()
            .zip(&self.models)
            .map(|([placed, reserved], m)| (placed + reserved) as usize * m.morph_rows())
            .sum()
    }
    pub fn detail_deltas(&self) -> usize {
        self.models
            .iter()
            .fold(0usize, |n, m| n.saturating_add(m.detail_deltas()))
    }
}

#[cfg(all(test, feature = "cook"))]
mod tests {
    use super::*;

    #[test]
    fn indexed_channels_are_lossless_on_mixed_blocks_and_partial_groups() {
        let mut asset = Imported::default();
        let zero = MorphDelta::default();
        let up = MorphDelta::pack(Vec3::Y, Vec3::ZERO, 1.);
        let tilt = MorphDelta::pack(Vec3::ZERO, Vec3::X, 1.);
        let n = 133;
        let mut a = vec![zero; n];
        for i in [0, 7, 31, 32, 40, 63, 64, 95, 96, 127, 128, 132] {
            a[i] = if i % 2 == 0 { tilt } else { up };
        }
        let mut b = vec![zero; n];
        b[132] = tilt;
        let dense = vec![up; n];
        let values = [a, vec![zero; n], dense, b];
        for (lod, stream) in [&mut asset.stream, &mut asset.detail]
            .into_iter()
            .enumerate()
        {
            stream.vertices = vec![ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::ZERO); n + 3];
            for i in 0..4 {
                let t = if lod == 0 { i } else { 3 - i };
                stream.deltas.extend_from_slice(&values[t]);
            }
        }
        let span = MorphSpan {
            first: 0,
            vertex: 3,
            vertices: n as u32,
            scales: vec![1.; 4],
            blocks: vec![],
            ends: vec![],
        };
        asset.model.pieces.push(Piece {
            morph: Some(span.clone()),
            detail_morph: Some(span),
            ..Default::default()
        });
        for _ in 0..2 {
            asset.compact_morphs().unwrap();
            for (high, stream) in [(false, &asset.stream), (true, &asset.detail)] {
                let span = asset.model.pieces[0].targets(high).unwrap();
                assert_eq!(span.count(), n + 12 + 1 + 6);
                assert_eq!(span.count(), stream.deltas.len());
                span.validate(stream, &[3, 5, 135], 4).unwrap();
                for i in 0..4 {
                    let row = &values[if high { 3 - i } else { i }];
                    for (v, &expected) in row.iter().enumerate() {
                        assert_eq!(span.delta(stream, i, v as u32 + 3), expected);
                    }
                }
            }
        }
        let span = asset.model.pieces[0].targets(false).unwrap();
        assert_eq!(span.blocks, [Some(0), None, Some(1), Some(2)]);
        assert_eq!(span.ends, [15, 148, 152]);
        let mut bad = span.clone();
        for ends in [
            vec![15, 148],
            vec![15, 12, 152],
            vec![15, 149, 152],
            vec![2, 148, 152],
        ] {
            bad.ends = ends;
            assert!(bad.validate(&asset.stream, &[3], 4).is_err());
        }
        // The last group has five valid vertices. A set bit in padding
        // cannot make a second vertex reachable or point outside this block.
        let stream = &mut asset.stream;
        stream.deltas[2] = bytemuck::cast([13u32, 0x21, 0]);
        assert!(span.validate(stream, &[3], 4).is_err());
        stream.deltas[2] = bytemuck::cast([u32::MAX, 0x11, 0]);
        assert!(span.validate(stream, &[3], 4).is_err());
    }

    #[test]
    fn compact_shapes_preserve_cpu_pose_and_logical_targets_across_lods() {
        let mut asset = Imported::default();
        let blank = MorphDelta::default();
        let up = MorphDelta::pack(Vec3::Y, Vec3::ZERO, 1.);
        let tilt = MorphDelta::pack(Vec3::ZERO, Vec3::X, 1.);
        let dense = |first| MorphSpan {
            first,
            vertex: 0,
            vertices: 2,
            scales: vec![1.; 3],
            blocks: vec![],
            ends: vec![],
        };
        for offset in [0, 6] {
            asset.model.pieces.push(Piece {
                node: Some(0),
                morph: Some(dense(offset)),
                detail_morph: Some(dense(offset)),
                ..Default::default()
            });
        }
        asset.stream.vertices = vec![ModelVertex::new(Vec3::Z, Vec3::Y, Vec2::ZERO); 2];
        asset.detail.vertices = asset.stream.vertices.clone();
        // The base face tips normals only. The detail face also moves.
        asset.stream.deltas = vec![blank; 12];
        asset.stream.deltas[3] = tilt;
        asset.stream.deltas[10] = up;
        asset.detail.deltas = vec![blank; 12];
        asset.detail.deltas[1] = up;
        asset.detail.deltas[5] = tilt;
        let mut pose = Pose::default();
        pose.morphs.insert(0, vec![0.75, -0.25, 0.4]);
        let sample = |a: &Imported| {
            let mut points = Vec::new();
            for (fine, g) in [(false, &a.stream), (true, &a.detail)] {
                for p in &a.model.pieces {
                    let span = p.targets(fine).unwrap();
                    span.validate(g, &[0, 1, 0], 3).unwrap();
                    for i in 0..2 {
                        points.push(p.deformed(g, fine, i, &pose));
                    }
                }
            }
            points
        };
        let before = sample(&asset);
        let legacy = serde_json::to_string(&dense(0)).unwrap();
        assert!(!legacy.contains("blocks"));
        assert_eq!(serde_json::from_str::<MorphSpan>(&legacy).unwrap().count(), 6);
        for _ in 0..2 {
            asset.compact_morphs().unwrap();
            assert_eq!(asset.stream.deltas, [blank, tilt, up, blank]);
            assert_eq!(asset.detail.deltas, [blank, up, blank, tilt]);
            assert_eq!(asset.model.detail_deltas(), 4);
            assert_eq!(asset.model.pieces[1].targets(false).unwrap().first, 2);
            assert_eq!(asset.model.pieces[1].targets(true).unwrap().count(), 0);
            assert_eq!(before, sample(&asset));
        }
        let span = asset.model.pieces[0].targets(true).unwrap();
        let wire = serde_json::to_vec(span).unwrap();
        let mut copy: MorphSpan = serde_json::from_slice(&wire).unwrap();
        assert_eq!(copy.blocks, [Some(0), None, Some(1)]);
        assert_eq!(copy.delta(&asset.detail, 2, 1), tilt);
        copy.blocks[2] = Some(0);
        assert!(copy.validate(&asset.detail, &[0, 1, 0], 3).is_err());
        copy.blocks.pop();
        assert!(copy.validate(&asset.detail, &[0, 1, 0], 3).is_err());
    }

    #[test]
    fn high_target_count_morph_span_above_old_256_cap_validates_and_deforms() {
        let targets = 512usize;
        let vertices = 4usize;
        let up = MorphDelta::pack(Vec3::Y, Vec3::ZERO, 1.0);
        let mut asset = Imported::default();
        asset.stream.vertices = vec![ModelVertex::new(Vec3::ZERO, Vec3::Y, Vec2::ZERO); vertices];
        // Populate 512 targets (2x old 256 cap) with target #511 displacing vertex 2 by +Y.
        asset.stream.deltas = vec![MorphDelta::default(); targets * vertices];
        asset.stream.deltas[(targets - 1) * vertices + 2] = up;
        asset.model.pieces.push(Piece {
            node: Some(0),
            morph: Some(MorphSpan {
                first: 0,
                vertex: 0,
                vertices: vertices as u32,
                scales: vec![1.0; targets],
                blocks: vec![],
                ends: vec![],
            }),
            ..Default::default()
        });
        asset.compact_morphs().unwrap();
        let span = asset.model.pieces[0].targets(false).unwrap();
        span.validate(&asset.stream, &[0, 1, 2, 3], targets).unwrap();
        assert_eq!(span.blocks.len(), targets);
        assert_eq!(span.delta(&asset.stream, targets - 1, 2), up);
        let mut pose = Pose::default();
        let mut weights = vec![0.0; targets];
        weights[targets - 1] = 0.5;
        pose.morphs.insert(0, weights);
        let (p, _) = asset.model.pieces[0].deformed(&asset.stream, false, 2, &pose);
        assert!((p.y - 0.5).abs() < 1e-3, "expected y ~= 0.5, got {p:?}");
    }
}
