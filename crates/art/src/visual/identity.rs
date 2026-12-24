//! Pin the actual deformation domain before catalog concatenation, cluster
//! construction or vertex relocation. The separate source digest covers
//! material layers and credits, which don't change these addresses.
use super::*;

impl Imported {
    /// Includes both independent LOD streams and *all* influences, targets
    /// and animation inputs. Material slot remaps and proxy boxes are ignored.
    pub fn mesh_id(&self) -> String {
        self.mesh_ids().0
    }

    /// Returns (mesh ID, rig ID). The rig ID identifies the sampled skeleton,
    /// including its coordinate correction, channel layout and actual keys.
    pub fn mesh_ids(&self) -> (String, String) {
        let m = &self.model;
        let rig = m.rig.rig_id(&self.stream.keys, m.correction);
        let pieces = m
            .pieces
            .iter()
            .map(|p| (p.first, p.count, p.node, p.skin, &p.morph, &p.detail_morph))
            .collect::<Vec<_>>();
        let streams = [&self.stream, &self.detail].map(|s| {
            [
                world::digest(bytemuck::cast_slice(&s.vertices)),
                world::digest(bytemuck::cast_slice(&s.indices)),
                world::digest(bytemuck::cast_slice(&s.deltas)),
            ]
        });
        let ranges = m.detail.as_ref().map(|d| &d.ranges);
        let id = if m.steps.is_empty() {
            world::fingerprint(&("mesh-v1", &rig, pieces, ranges, streams))
        } else {
            let steps = m.steps.iter().map(|s| &s.ranges).collect::<Vec<_>>();
            world::fingerprint(&("mesh-v1", &rig, pieces, ranges, streams, steps))
        };
        (id, rig)
    }
}
