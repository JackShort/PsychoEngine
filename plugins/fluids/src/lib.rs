//! `pe-fluids` — Unified Tier 1 compiled local fluid, fire, smoke, liquid, mud,
//! thermal radiation (`LightFeed`), detailed 3D GPU solver, and authoring cooker
//! plugin crate for PsychoEngine.

pub mod detail;
pub mod edit;
pub mod exitance;
pub mod math;
pub mod observe;
pub mod project;
pub mod radiation;
pub mod schema;
pub mod sim;
pub mod solve;
pub mod transport;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct FluidsPlugin;

/// Register `FluidsPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(FluidsPlugin);
}

/// Register `FluidsPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(FluidsPlugin);
}

/// Register `FluidsPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(FluidsPlugin);
}

/// Register all enabled `pe-fluids` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
