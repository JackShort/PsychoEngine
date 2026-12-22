//! `pe-ocean` — Unified Tier-1 compiled ocean, hydrodynamics, bounded hydrology,
//! spray, and WebGPU water plugin crate for PsychoEngine.

pub mod air;
pub mod compound;
pub mod geometry;
pub mod hydro;
pub mod hydrology;
pub mod piece;
pub mod propagator;
pub mod schema;
pub mod shelf;
pub mod sim;
pub mod trail;
pub mod waves;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct OceanPlugin;

/// Register `OceanPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(OceanPlugin);
}

/// Register `OceanPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(OceanPlugin);
}

/// Register `OceanPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(OceanPlugin);
}

/// Register all enabled `pe-ocean` plugin facets (`SimPlugin`, plus `RenderPlugin` and/or
/// `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
