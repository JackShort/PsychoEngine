//! `pe-npc` — Tier-1 compiled PsychoEngine NPC policy, scored-point spatial query,
//! and navigation-coupled runtime probe plugin crate.

pub mod runtime;
pub mod sim;

#[cfg(feature = "author")]
pub mod author;

/// Zero-sized plugin descriptor implementing `world::plugin::SimPlugin` and
/// (under `feature = "author"`) `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NpcPlugin;

/// Register `NpcPlugin` globally as a `world::plugin::SimPlugin` and wire the
/// NPC runtime host into `world::npc`.
pub fn register_sim() {
    world::npc::register_npc_host(&runtime::HOST);
    world::plugin::register_global_sim_plugin(NpcPlugin);
}

/// Register `NpcPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(NpcPlugin);
}

/// Register all enabled `pe-npc` plugin facets (`SimPlugin`, plus `AuthorPlugin`
/// when `feature = "author"` is enabled).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "author")]
    register_author();
}
