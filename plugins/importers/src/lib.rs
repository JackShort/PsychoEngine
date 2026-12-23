//! `pe-importers` — Tier-1 compiled PsychoEngine Fab marketplace bridge and
//! 3D model preparation/inspection authoring plugin.

pub mod author;
pub mod fab;

/// Zero-sized Tier-1 compiled authoring plugin descriptor implementing
/// `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ImportersPlugin;

/// Register `ImportersPlugin` globally as an `engine::plugin::AuthorPlugin`.
pub fn register_author() {
    engine::plugin::register_global_author_plugin(ImportersPlugin);
}

/// Register all enabled `pe-importers` plugin facets (`AuthorPlugin`).
pub fn register_all() {
    register_author();
}
