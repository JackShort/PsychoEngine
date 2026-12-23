//! `pe-vegetation` — Unified Tier-1 compiled vegetation ecology, species profiles,
//! wind/trampling/bend response, GPU foliage culling & rendering, and native authoring
//! plugin crate for PsychoEngine.

pub mod bend;
pub mod ecology;
pub mod schema;
pub mod sim;
pub mod traits;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct VegetationPlugin;

/// Register `VegetationPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(VegetationPlugin);
}

/// Register `VegetationPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(VegetationPlugin);
}

/// Register `VegetationPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(VegetationPlugin);
}

/// Register all enabled `pe-vegetation` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
