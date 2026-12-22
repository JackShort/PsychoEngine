//! Quantized blend shapes. Mesh offsets are applied in bind space, before
//! skinning. The same packed displacement is used for GPU and CPU readback.
use super::*;

pub const MAX_MORPH_DELTAS: usize = 4_194_304;

/// Three little-endian snorm16 pairs. The position range is per target
/// and per LOD. A normal difference can span two unit lengths.
#[derive(Clone, Copy, Default, Debug, Pod, Zeroable, PartialEq)]
#[repr(C)]
pub struct MorphDelta {
    pub position: [i16; 3],
    pub normal: [i16; 3],
}
impl MorphDelta {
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
}
impl MorphSpan {
    pub fn count(&self) -> usize {
        let stored = if self.blocks.is_empty() {
            self.scales.len()
        } else {
            self.blocks.iter().flatten().count()
        };
        (self.vertices as usize).saturating_mul(stored)
    }
    pub fn target(&self, t: usize) -> std::ops::Range<usize> {
        let block = if self.blocks.is_empty() {
            t
        } else if let Some(i) = self.blocks[t] {
            i as usize
        } else {
            return 0..0;
        };
        let first = self.first as usize + block * self.vertices as usize;
        first..first + self.vertices as usize
    }
    pub fn delta(&self, stream: &Stream, t: usize, vertex: u32) -> MorphDelta {
        let range = self.target(t);
        if range.is_empty() {
            return MorphDelta::default();
        }
        stream.deltas[range.start + (vertex - self.vertex) as usize]
    }
    pub fn shifted(&self, vertices: u32, deltas: u32) -> Self {
        Self {
            vertex: self.vertex + vertices,
            first: self.first + deltas,
            ..self.clone()
        }
    }
    fn validate(&self, g: &Stream, indices: &[u32], targets: usize) -> Result<(), String> {
        let end = self
            .vertex
            .checked_add(self.vertices)
            .ok_or("morph vertex overflow")?;
        if targets == 0
            || self.scales.len() != targets
            || targets > MAX_MORPH_TARGETS
            || (!self.blocks.is_empty() && (self.blocks.len() != targets
                || self.blocks.iter().flatten().enumerate().any(|(i, &b)| b as usize != i)))
            || self.vertices == 0
            || end as usize > g.vertices.len()
            || self.count() > MAX_MORPH_DELTAS
            || (self.first as usize).saturating_add(self.count()) > g.deltas.len()
            || indices.iter().any(|&i| !(self.vertex..end).contains(&i))
            || self.scales.iter().any(|v| !(1e-20..=1e10).contains(v))
        {
            return Err("invalid blend shape vertex, target or delta range".into());
        }
        Ok(())
    }
}

#[cfg(feature = "cook")]
impl Imported {
    /// A rig drives every primitive on its node. A smile may move the face but
    /// leave a coat entirely still. Remove only blocks whose packed position AND
    /// normal offsets are all zero. Keep rig weights, order and LODs independent.
    pub fn compact_morphs(&mut self) -> Result<(), String> {
        fn pack<'a>(
            spans: impl Iterator<Item = &'a mut MorphSpan>,
            deltas: &mut Vec<MorphDelta>,
        ) -> Result<(), String> {
            let (mut read, mut write) = (0usize, 0usize);
            for span in spans {
                let len = span.vertices as usize;
                if read != span.first as usize || len == 0 || span.scales.len() > MAX_MORPH_TARGETS
                    || (!span.blocks.is_empty() && span.blocks.len() != span.scales.len())
                {
                    return Err("inconsistent shape blocks before packing".into());
                }
                span.first = write as u32;
                let mut blocks = Vec::with_capacity(span.scales.len());
                let mut stored = 0u16;
                for t in 0..span.scales.len() {
                    if !span.blocks.is_empty() && span.blocks[t].is_none() {
                        blocks.push(None);
                        continue;
                    }
                    let end = read.checked_add(len).filter(|&n| n <= deltas.len())
                        .ok_or("truncated shape block")?;
                    if deltas[read..end].iter().any(|d| *d != MorphDelta::default()) {
                        if read != write {
                            deltas.copy_within(read..end, write);
                        }
                        blocks.push(Some(stored));
                        stored += 1;
                        write += len;
                    } else {
                        blocks.push(None);
                    }
                    read = end;
                }
                span.blocks = if stored as usize == blocks.len() { vec![] } else { blocks };
            }
            if read != deltas.len() {
                return Err("unbound shape blocks before packing".into());
            }
            deltas.truncate(write);
            Ok(())
        }
        pack(self.model.pieces.iter_mut().filter_map(|p| p.morph.as_mut()), &mut self.stream.deltas)?;
        pack(self.model.pieces.iter_mut().filter_map(|p| p.detail_morph.as_mut()), &mut self.detail.deltas)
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
    pub(super) fn validate_morph(
        &self,
        g: &Stream,
        high: bool,
        indices: &[u32],
        rig: &Rig,
    ) -> Result<(), String> {
        let targets = self
            .node
            .and_then(|n| rig.morphs.get(&n))
            .map_or(0, Vec::len);
        match self.targets(high) {
            Some(span) => span.validate(g, indices, targets),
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
        self.slots
            .iter()
            .map(|&slot| self.models[slot as usize].morph_rows())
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
}
