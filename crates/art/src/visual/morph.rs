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
}
impl MorphSpan {
    pub fn count(&self) -> usize {
        (self.vertices as usize).saturating_mul(self.scales.len())
    }
    pub fn target(&self, t: usize) -> std::ops::Range<usize> {
        let first = self.first as usize + t * self.vertices as usize;
        first..first + self.vertices as usize
    }
    pub fn delta(&self, stream: &Stream, t: usize, vertex: u32) -> MorphDelta {
        stream.deltas[self.target(t).start + (vertex - self.vertex) as usize]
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
