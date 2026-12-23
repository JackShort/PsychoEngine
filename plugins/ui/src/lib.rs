//! `pe-ui` — Tier-1 compiled PsychoEngine portable UI plugin crate.
//!
//! Exposes portable UI primitives (`interface`), deterministic simulation state
//! (`sim`), an optional zero-overhead overlay render hook (`feature = "render"`),
//! and native authoring/replay commands (`feature = "author"`).

pub use interface;

pub mod sim;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

/// Zero-sized plugin descriptor implementing `world::plugin::SimPlugin`, and
/// (under feature flags) `render::plugin::RenderPlugin` (`feature = "render"`)
/// and `engine::plugin::AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct UiPlugin;

/// Register `UiPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(UiPlugin);
}

/// Register `UiPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(UiPlugin);
}

/// Register `UiPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(UiPlugin);
}

/// Register all enabled `pe-ui` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
