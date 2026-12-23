//! `pe-navigation` — Tier-1 compiled PsychoEngine 3D navigation mesh,
//! walkability service (`world::plugin::services::NavProvider`), and native
//! authoring plugin crate (`navigation.*`).

pub mod sim;
pub mod walk;

#[cfg(feature = "author")]
pub mod author;

/// Zero-sized plugin descriptor implementing `world::plugin::SimPlugin` and
/// (under `feature = "author"`) `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NavigationPlugin;

/// Register `NavigationPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::navigation::walk::register_walk_nav_host(&walk::HOST);
    world::plugin::register_global_sim_plugin(NavigationPlugin);
}

/// Register `NavigationPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(NavigationPlugin);
}

/// Register all enabled `pe-navigation` plugin facets (`SimPlugin`, plus
/// `AuthorPlugin` when `feature = "author"` is enabled).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "author")]
    register_author();
}
