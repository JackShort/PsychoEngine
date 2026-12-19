//! Derived per-cell data shared by every region: navigation tiles and
//! their seam summaries. Built from source data only.
use super::*;

pub type Tile = ();

#[derive(Default)]
pub struct Memo {}

pub(super) fn tile(_w: &World, _c: &Content) -> Result<Option<Arc<Tile>>> {
    Ok(None)
}

pub(super) fn assemble(
    _w: &World,
    _live: &Live,
    _contents: &[Arc<Content>],
    _config: &crate::navigation::walk::Config,
    _region: &Project,
) -> Result<Option<Arc<crate::navigation::walk::Mesh>>> {
    Ok(None)
}
