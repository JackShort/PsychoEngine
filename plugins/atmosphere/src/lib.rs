//! `pe-atmosphere` — Unified Tier-1 compiled atmosphere, local weather regions,
//! volumetric storm clouds, wind/gust/swirl flow, precipitation, dynamic lightning,
//! surface coatings, and WebGPU storm plugin crate for PsychoEngine.

pub mod attach;
pub mod edit;
pub mod field;
pub mod grid;
pub mod inspect;
pub mod lightning;
pub mod schema;
pub mod sim;
pub mod travel;

#[cfg(feature = "render")]
pub mod clouds;
#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AtmospherePlugin;

/// Register `AtmospherePlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(AtmospherePlugin);
}

/// Register `AtmospherePlugin` globally as a `render::plugin::RenderPlugin`
/// and register `AtmosphereCloudHost` as the compiled volumetric cloud host.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(AtmospherePlugin);
    ::render::clouds::register_cloud_host(crate::clouds::AtmosphereCloudHost);
}

/// Register `AtmospherePlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(AtmospherePlugin);
}

/// Register all enabled `pe-atmosphere` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
