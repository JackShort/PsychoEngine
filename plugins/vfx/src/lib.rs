//! `pe-vfx` — Native Tier 1 compiled VFX plugin crate for PsychoEngine.
//!
//! Unifies authored VFX emitters, custom Psychoscript-to-VIR1/WGSL
//! module compilation, deterministic 60 Hz fixed-tick particle & event simulation,
//! dynamic point light emission (`LightFeed`), GPU compute/translucent particle
//! rendering (`render` feature), and native cooker + flipbook PNG atlas baking
//! (`author` feature).

pub mod cook;
pub mod engine;
pub mod modules;
pub mod plan;
pub mod schema;
pub(crate) mod sha256;
pub mod sim;

// Internal crate alias preserved for `engine` and `modules::compiler`.
pub(crate) use modules::runtime as ir;

#[cfg(feature = "render")]
pub mod particles;
#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

pub use schema::{
    VfxBudgets, VfxConfig, VfxDecalComponent, VfxEmitterComponent, VfxFlipbookRef,
    VfxInstanceSpec, VfxQualityPolicy, VfxSourceComponent,
};
pub use sim::VfxState;

/// Zero-sized native Tier 1 VFX plugin entry point implementing `SimPlugin`,
/// `RenderPlugin` (`feature = "render"`), and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct VfxPlugin;

/// Register `VfxPlugin` into PsychoEngine's global deterministic simulation registry.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(VfxPlugin);
}

/// Register `VfxPlugin` into PsychoEngine's global GPU render plugin registry
/// and register the compiled GPU particle emitter & stateful simulation host.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(VfxPlugin);
    ::render::particles::register_particle_host(crate::particles::VfxParticleHost);
}

/// Register `VfxPlugin` into PsychoEngine's global authoring & cooker plugin registry.
#[cfg(feature = "author")]
pub fn register_author() {
    ::engine::plugin::register_global_author_plugin(VfxPlugin);
}

/// Register `VfxPlugin` into every compiled target domain enabled by crate features.
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
