//! Plan against the asset's actual decoded streams. Only the conventional
//! startup stream is rebuilt. Never simplify an already reduced candidate.
use super::super::super::coarse_uv::Coverage;
use super::super::measurements::RigidViews;
use super::*;

#[derive(Default)]
struct Areas {
    values: Vec<f64>,
    // Corresponding area and stretch fraction for each textured piece.
    textured: Vec<(f64, f64)>,
    total: f64,
    severe: f64,
}
impl Areas {
    fn capture(data: &Imported, fine: bool, transforms: &[Mat4]) -> Result<Self> {
        let n = if fine && data.model.detail.is_some() {
            data.detail.vertices.len()
        } else {
            data.stream.vertices.len()
        };
        let mut lookup = vec![u32::MAX; n];
        let mut result = Self::default();
        for (i, xf) in transforms.iter().enumerate() {
            let mut part = raw_piece(data, fine, i, &mut lookup);
            for v in &mut part.vertices {
                v.pos = xf.transform_point3(Vec3::from_array(v.pos)).to_array();
            }
            let c = Coverage::measure(&part.vertices, &part.indices);
            let area = c.area * 0.5;
            ensure!(area.is_finite(), "nonfinite fitted surface area");
            result.values.push(area);
            if part.material.texture.is_some() || part.material.emissive_map.is_some() {
                result.textured.push((area, c.ratio()));
                result.total += area;
                result.severe += area * c.ratio();
            }
        }
        Ok(result)
    }
    fn ratio(&self) -> f64 {
        if self.total > 0. {
            self.severe / self.total
        } else {
            0.
        }
    }
    fn added(&self, reference: &Self) -> f64 {
        if reference.total == 0. {
            return 0.;
        }
        // Prevent one improved material from hiding damage to another. Use
        // the original fitted areas so shrinking a chart cannot erase loss.
        self.textured
            .iter()
            .zip(&reference.textured)
            .map(|(&(area, bad), &(original, was))| {
                original * ((if area == 0. { 1. } else { bad }) - was).max(0.)
            })
            .sum::<f64>()
            / reference.total
    }
}

pub(super) struct Geometry {
    pub source: Source,
    pub current: Vec<usize>,
    reference: Areas,
    views: RigidViews,
    transforms: Vec<Mat4>,
}
impl Geometry {
    pub fn capture(package: &mut Package) -> Result<Self> {
        let data = &mut package.imported;
        let rig = &data.model.rig;
        ensure!(
            rig.clips.is_empty()
                && rig.skins.is_empty()
                && rig.morphs.is_empty()
                && data.stream.keys.is_empty()
                && data.stream.deltas.is_empty()
                && data.detail.deltas.is_empty()
                && data
                    .model
                    .pieces
                    .iter()
                    .all(|p| p.skin.is_none() && p.morph.is_none() && p.detail_morph.is_none()),
            "LOD planning requires a rigid source with no skin, morphs or clips"
        );
        ensure!(
            data.model.mesh_id.is_empty(),
            "use an asset-local model before scene binding"
        );
        let fine = data.model.detail.is_some();
        let stream = if fine { &data.detail } else { &data.stream };
        ensure!(
            stream.indices.len() / 3 <= MAX_TRIANGLES,
            "LOD planning supports at most {MAX_TRIANGLES} detail triangles"
        );
        let mut source = Source {
            basis: Some(correction(&data.model)),
            ..Default::default()
        };
        let mut lookup = vec![u32::MAX; stream.vertices.len()];
        let mut current = vec![];
        for (i, p) in data.model.pieces.iter().enumerate() {
            source.add(raw_piece(data, fine, i, &mut lookup))?;
            current.push(p.count as usize / 3);
        }
        ensure!(
            source.pieces.len() == current.len() && !current.is_empty(),
            "empty material section"
        );
        let mut pose = Pose::default();
        rig.sample(&[], None, 0., false, &mut pose);
        let transforms: Vec<_> = source
            .pieces
            .iter()
            .map(|part| {
                correction(&data.model) * part.node.map_or(Mat4::IDENTITY, |i| pose.world[i])
            })
            .collect();
        let reference = Areas::capture(data, true, &transforms)?;
        source.rig = std::mem::take(&mut data.model.rig);
        let views = RigidViews::capture(&source, &package.maps)?;
        data.model.rig = std::mem::take(&mut source.rig);
        for part in &mut source.pieces {
            compact(part)
        }
        Ok(Self {
            source,
            current,
            views,
            reference,
            transforms,
        })
    }
    pub fn areas(&self) -> &[f64] {
        &self.reference.values
    }
    pub fn metrics(&self, data: &Imported, fine: bool) -> Result<Value> {
        let high = fine && data.model.detail.is_some();
        let stream = if high { &data.detail } else { &data.stream };
        let coverage = Areas::capture(data, fine, &self.transforms)?;
        let bind = self.views.compare(data, fine);
        Ok(json!({
            "triangles":stream.indices.len()/3,"vertices":stream.vertices.len(),"streamBytes":stream.byte_len(),
            "severeFraction":coverage.ratio(),"addedStretch":coverage.added(&self.reference),
            "texturedSquareMetres":coverage.total,"surfaceSquareMetres":coverage.values.iter().sum::<f64>(),
            "bind":bind,"deformation":{"available":false,"reason":"rigid source"}
        }))
    }
    pub fn split(&self, data: &mut Imported, threshold: u32) {
        let ranges = data
            .model
            .pieces
            .iter()
            .map(|p| [p.first, p.count])
            .collect();
        let detail = data.model.detail.get_or_insert_with(|| {
            data.detail = std::mem::take(&mut data.stream);
            Detail {
                page: 0,
                threshold: threshold as f32,
                ranges,
            }
        });
        detail.threshold = threshold as f32;
    }
    pub fn build(&self, data: &mut Imported, targets: &[usize]) -> Result<()> {
        ensure!(
            targets.len() == self.source.pieces.len(),
            "provide one target per source piece"
        );
        let mut stream = Stream::default();
        let mut pieces = Vec::with_capacity(targets.len());
        for ((part, &count), original) in self
            .source
            .pieces
            .iter()
            .zip(targets)
            .zip(&data.model.pieces)
        {
            ensure!(
                (1..=part.indices.len() / 3).contains(&count),
                "piece target exceeds source triangle range"
            );
            let reduced = simplify_piece(part, count, true, true)?;
            let mut section = append(&mut stream, reduced)?;
            // Bounds cover both levels, as in finish_indexed. Keep the
            // original fitted envelope and offsets, including static nodes.
            section.min = original.min;
            section.max = original.max;
            pieces.push(section);
        }
        data.stream = stream;
        data.model.pieces = pieces;
        data.stream.validate().map_err(anyhow::Error::msg)?;
        data.model
            .validate(&data.stream)
            .map_err(anyhow::Error::msg)?;
        data.model
            .validate_detail(&data.detail)
            .map_err(anyhow::Error::msg)?;
        Ok(())
    }
}

/// Reconnect only vertices with identical positions and all packed attributes
/// within a single rigid source material. Shared UV edges can then collapse.
/// The fine stream keeps all original indices and seams.
fn compact(part: &mut RawPiece) {
    let (count, remap) = meshopt::generate_vertex_remap(&part.vertices, Some(&part.indices));
    if count == part.vertices.len() {
        return;
    }
    let mut vertices = vec![part.vertices[0]; count];
    for index in &mut part.indices {
        let k = *index as usize;
        *index = remap[k];
        vertices[*index as usize] = part.vertices[k];
    }
    part.vertices = vertices;
    part.indices = meshopt::optimize_vertex_cache(&part.indices, count);
}
