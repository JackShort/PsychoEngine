//! Common blend-shape ingestion. Position and normal offsets stay indexed by
//! their original vertices until the final fetch remap, never by position.
use super::*;
use world::visual::MORPH_LIMIT;

pub(super) const MAX_SOURCE_DELTAS: usize = 134_217_728;

#[derive(Clone, Copy, Default)]
pub(super) struct RawDelta {
    pub position: Vec3,
    pub normal: Vec3,
}

impl Source {
    pub(super) fn check_morph_budget(&self, count: usize, vertices: usize) -> Result<()> {
        ensure!(
            count <= MAX_MORPH_TARGETS
                && self
                    .morph_samples
                    .saturating_add(count.saturating_mul(vertices))
                    <= MAX_SOURCE_DELTAS,
            "source blend shapes exceed {MAX_MORPH_TARGETS} per node or {MAX_SOURCE_DELTAS} vertex deltas. Select fewer nodes or disable morphs"
        );
        Ok(())
    }

    pub(super) fn register_morphs<'a>(
        &mut self,
        node: usize,
        items: impl Iterator<Item = (&'a str, f32)>,
    ) -> Result<()> {
        let mut names = BTreeSet::new();
        let mut rows = Vec::new();
        for (i, (raw, weight)) in items.enumerate() {
            ensure!(
                i < MAX_MORPH_TARGETS && (-MORPH_LIMIT..=MORPH_LIMIT).contains(&weight),
                "invalid morph count or rest weight"
            );
            let mut name = raw.trim().to_owned();
            if name.len() > 256 || name.is_empty() || name.starts_with('#') || names.contains(&name)
            {
                name = format!("target-{i}");
                while names.contains(&name) {
                    name.push('_');
                }
            }
            names.insert(name.clone());
            rows.push(MorphTarget { name, weight, wrinkle: [0.; 4] });
        }
        if !rows.is_empty() {
            ensure!(
                self.rig.morph_count() + rows.len() <= MAX_MORPH_ROWS,
                "too many morph targets"
            );
            self.rig.morphs.insert(node, rows);
        }
        Ok(())
    }

    pub(super) fn weight_budget(&self, node: usize, times: usize, curve: Curve) -> Result<usize> {
        let width = self
            .rig
            .morphs
            .get(&node)
            .context("node has no morph targets")?
            .len();
        let stride = if curve == Curve::Cubic { 3 } else { 1 };
        let samples = times.saturating_mul(stride);
        ensure!(
            times > 0
                && samples
                    .saturating_mul(width.div_ceil(4))
                    .saturating_add(self.keys.len())
                    <= NATIVE_MAX_KEYS,
            "invalid or excessive morph samples"
        );
        Ok(samples * width)
    }
    // Flattened key-major, then [in tangent, value, out tangent] for cubic,
    // then target. This ordering also matches glTF weight samplers.
    pub(super) fn weight_track(
        &mut self,
        clip: &mut Clip,
        node: usize,
        curve: Curve,
        times: &[f32],
        values: &[f32],
    ) -> Result<()> {
        ensure!(
            self.weight_budget(node, times.len(), curve)? == values.len(),
            "mismatched morph key counts"
        );
        let width = self.rig.morphs[&node].len();
        let stride = if curve == Curve::Cubic { 3 } else { 1 };
        for first in (0..width).step_by(4) {
            let lanes = (width - first).min(4);
            clip.channels.push(Channel {
                node,
                path: Path::Weights(first as u16),
                curve,
                first: self.keys.len() as u32,
                count: times.len() as u32,
            });
            for (i, row) in values.chunks_exact(width).enumerate() {
                let mut value = [0.; 4];
                value[..lanes].copy_from_slice(&row[first..first + lanes]);
                let time = times[i / stride];
                self.keys.push(Key { time, value });
                clip.length = clip.length.max(time);
            }
        }
        Ok(())
    }
}

impl RawPiece {
    pub(super) fn target_count(&self) -> usize {
        self.vertices.len().saturating_mul(self.targets.len())
    }
    pub(super) fn check_morphs(&self) -> Result<()> {
        ensure!(
            self.targets.len() <= MAX_MORPH_TARGETS
                && self.targets.iter().all(|t| t.len() == self.vertices.len()
                    && t.iter().all(|d| d.position.is_finite()
                        && d.position.abs().max_element() <= 1e10
                        && d.normal.is_finite()
                        && d.normal.abs().max_element() <= 2.01)),
            "invalid blend shape vertex count or displacement"
        );
        Ok(())
    }
    pub(super) fn position(&self, i: usize, pose: &Pose) -> Vec3 {
        let mut point = Vec3::from_array(self.vertices[i].pos);
        for (row, &w) in self.targets.iter().zip(pose.weights(self.node)) {
            point += row[i].position * w;
        }
        point
    }
    pub(super) fn encode_morphs(
        &self,
        stream: &mut Stream,
        base: u32,
    ) -> Result<Option<MorphSpan>> {
        if self.targets.is_empty() {
            return Ok(None);
        }
        self.check_morphs()?;
        ensure!(
            stream.deltas.len() + self.target_count() <= NATIVE_MAX_MORPH_DELTAS,
            "blend shapes exceed {NATIVE_MAX_MORPH_DELTAS} deltas. Reduce triangles or disable morphs"
        );
        let mut span = MorphSpan {
            vertex: base,
            vertices: self.vertices.len() as u32,
            first: stream.deltas.len() as u32,
            scales: Vec::with_capacity(self.targets.len()),
            blocks: vec![],
            ends: vec![],
        };
        stream.deltas.reserve(self.target_count());
        for shape in &self.targets {
            let max = shape
                .iter()
                .map(|d| d.position.abs().max_element())
                .fold(0., f32::max);
            let scale = if max < 1e-20 { 1. } else { max };
            span.scales.push(scale);
            stream.deltas.extend(
                shape
                    .iter()
                    .map(|d| MorphDelta::pack(d.position, d.normal, scale)),
            );
        }
        Ok(Some(span))
    }

    /// Reserve three of meshoptimizer's attribute slots for each vertex's most
    /// pronounced target. Normalize the scale across the whole primitive.
    pub(super) fn deformation_attribute(&self) -> Option<Vec<Vec3>> {
        if self.targets.is_empty() {
            return None;
        }
        let mut out = vec![Vec3::ZERO; self.vertices.len()];
        let mut extent = 0f32;
        for shape in &self.targets {
            for (d, p) in shape.iter().zip(&mut out) {
                if d.position.length_squared() > p.length_squared() {
                    *p = d.position;
                    extent = extent.max(p.abs().max_element());
                }
            }
        }
        if extent < 1e-20 {
            return None;
        }
        for x in &mut out {
            *x /= extent;
        }
        Some(out)
    }
    pub(super) fn compact(&self, indices: &mut [u32]) -> (Vec<ModelVertex>, Vec<Vec<RawDelta>>) {
        let mut remap = vec![u32::MAX; self.vertices.len()];
        let mut order = Vec::new();
        for index in indices {
            let prev = *index as usize;
            let id = &mut remap[prev];
            if *id == u32::MAX {
                *id = order.len() as u32;
                order.push(prev);
            }
            *index = *id;
        }
        (
            order.iter().map(|&i| self.vertices[i]).collect(),
            self.targets
                .iter()
                .map(|shape| order.iter().map(|&i| shape[i]).collect())
                .collect(),
        )
    }
}

/// Match generated base normals for a mesh with no authored normals. For
/// authored normals, missing normal targets mean an unchanged direction.
pub(super) fn generate_normals(vertices: &[ModelVertex], indices: &[u32], target: &mut [RawDelta]) {
    let point = |i: usize| Vec3::from_array(vertices[i].pos) + target[i].position;
    let mut normals = vec![Vec3::ZERO; vertices.len()];
    for triangle in indices.chunks_exact(3) {
        let [a, b, c] = [triangle[0], triangle[1], triangle[2]].map(|x| x as usize);
        let n = (point(b) - point(a)).cross(point(c) - point(a));
        for i in [a, b, c] {
            normals[i] += n;
        }
    }
    for ((d, v), n) in target.iter_mut().zip(vertices).zip(normals) {
        let base = Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32) / 127.;
        d.normal = n.normalize_or(base) - base;
    }
}
