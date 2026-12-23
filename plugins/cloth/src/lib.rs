//! `pe-cloth` — Unified Tier-1 compiled cloth, XPBD textile, cosmetic wardrobe,
//! and WebGPU cloth rendering plugin crate for PsychoEngine.

pub mod air;
pub mod collision;
pub mod contact;
pub mod controls;
pub mod coupled;
pub mod curves;
pub mod distance;
pub mod facet;
pub mod flow;
pub mod indexed;
pub mod levels;
pub mod pattern;
pub mod records;
pub mod rig;
pub mod schema;
pub mod sim;
pub mod solve;
pub mod surface;
pub mod wardrobe;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "render")]
pub mod xpbd;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct ClothPlugin;

/// Register `ClothPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(ClothPlugin);
}

/// Register `ClothPlugin` globally as a `render::plugin::RenderPlugin` and register
/// `xpbd::ClothPresentationSimHost` as the compiled presentation-only XPBD cloth &
/// hair-strand groom simulation host.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(ClothPlugin);
    ::render::gpu_sim::register_presentation_sim_host(crate::xpbd::ClothPresentationSimHost);
}

/// Register `ClothPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(ClothPlugin);
}

/// Register all enabled `pe-cloth` plugin facets (`SimPlugin`, plus `RenderPlugin` and/or
/// `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
