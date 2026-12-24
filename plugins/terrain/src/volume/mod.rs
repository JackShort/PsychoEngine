//! True 3D Volumetric Mesh Terrain (`Cave`, `Arch`, `Overhang`, `Boolean`, `Noise3d`):
//! narrow-band SDF evaluation paired with Sharp-Feature Dual Contouring / Surface Nets
//! and watertight boundary-conforming seam stitching.

pub mod extract;
pub mod sdf;

pub use extract::{IsoSample, VolumeSampler, extract_volumetric_partition};
pub use sdf::{
    ColumnHit, CompiledVolumeModifiers, VolumeSample, evaluate_volume, raycast_column, smax, smin,
};

use crate::cache::{PartitionCoord, PartitionGrid};
use crate::field::TerrainField;
use crate::partition::CookedPartition;
use crate::schema::TerrainSpec;
use anyhow::Result;
use glam::Vec3;

/// Adapter implementing [`VolumeSampler`] over a [`CompiledVolumeModifiers`] + [`TerrainField`].
pub struct TerrainVolumeSampler<'a> {
    pub spec: &'a TerrainSpec,
    pub field: &'a TerrainField,
    pub compiled: &'a CompiledVolumeModifiers,
}

impl VolumeSampler for TerrainVolumeSampler<'_> {
    #[inline]
    fn sample(&self, p: Vec3) -> IsoSample {
        let s = self.compiled.evaluate(self.spec, self.field, p);
        IsoSample {
            sdf: s.sdf,
            cave_interior: s.cave_interior,
            overhang_mask: s.overhang_mask,
            material_override: s.material_override,
        }
    }

    #[inline]
    fn normal(&self, p: Vec3, eps: f32) -> Vec3 {
        self.compiled.normal(self.spec, self.field, p, eps)
    }

    #[inline]
    fn is_3d_active(&self, p: Vec3, margin: f32) -> bool {
        self.compiled.is_3d_active_at(p, margin)
    }
}

/// Build a single volumetric 3D mesh partition via narrow-band SDF + sharp-feature
/// boundary-conforming Dual Contouring.
pub fn build_volumetric_partition(
    spec: &TerrainSpec,
    grid: &PartitionGrid,
    field: &TerrainField,
    compiled: &CompiledVolumeModifiers,
    coord: PartitionCoord,
    material_ref: Option<String>,
    encode_color: fn([f32; 4]) -> [u8; 4],
) -> Result<CookedPartition> {
    let (min_xz, max_xz) = grid.partition_bounds(coord, spec.bounds);
    let voxel_size = spec.resolution.resolve().voxel_size;
    let y_range = compiled.partition_y_range(field, min_xz, max_xz, (voxel_size * 3.0).max(3.0));
    let sampler = TerrainVolumeSampler {
        spec,
        field,
        compiled,
    };
    extract_volumetric_partition(
        spec,
        grid,
        field,
        coord,
        y_range,
        &sampler,
        material_ref,
        encode_color,
    )
}
