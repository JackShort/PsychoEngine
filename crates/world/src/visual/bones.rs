//! Checked, opt-in model pose bindings for fixed-step simulation
//! (ragdolls, hit regions, and bone/socket queries).
use crate::Result;

pub mod asset;

pub const MAX_SAMPLED_NODES: usize = 1_048_576;
pub const MAX_SAMPLE_WORK: usize = 64 * 1024 * 1024;

/// A model's checked pose binding: its rig, animation tracks and correction.
/// A linked physics ragdoll or hit-region binding starts from the pose this evaluates.
pub fn binding(
    source: &crate::Asset,
    total: &mut usize,
) -> Result<(
    crate::visual::evaluator::Rig,
    crate::visual::evaluator::Tracks,
    Option<[f32; 16]>,
)> {
    let data = asset::Data::load(source, total)?;
    Ok((data.rig, data.tracks, data.correction))
}
