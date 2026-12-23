//! `pe-vehicles` — Unified Tier-1 compiled modular vehicles, suspension, tires,
//! powertrain, propulsion, aerofoils, hover, mass-separation, and recipe
//! authoring plugin crate for PsychoEngine.

pub mod contact;
pub mod ground;
pub mod mass;
pub mod math;
pub mod parts;
pub mod power;
pub mod principal;
pub mod schema;
pub mod signals;
pub mod sim;
pub mod tires;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct VehiclesPlugin;

/// Register `VehiclesPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(VehiclesPlugin);
}

/// Register `VehiclesPlugin` render hooks (clean no-op: vehicles render via core meshes).
#[cfg(feature = "render")]
pub fn register_render() {
    render::register_render();
}

/// Register `VehiclesPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(VehiclesPlugin);
}

/// Register all enabled `pe-vehicles` plugin facets (`SimPlugin`, plus `render`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
