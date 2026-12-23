//! `pe-crowds` — Unified Tier-1 compiled PsychoEngine crowd steering, formations,
//! flow fields, reservation queues, pedestrian districts, GPU figure/impostor rendering,
//! and native authoring plugin crate.

pub mod controller;
pub mod formation;
pub mod inspect;
pub mod junction;
pub mod math;
pub mod plan;
pub mod schema;
pub mod service;
pub mod sim;
pub mod steer;
pub mod transit;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct CrowdsPlugin;

/// Register `CrowdsPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(CrowdsPlugin);
}

/// Register `CrowdsPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(CrowdsPlugin);
}

/// Register `CrowdsPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(CrowdsPlugin);
}

/// Register all enabled `pe-crowds` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
