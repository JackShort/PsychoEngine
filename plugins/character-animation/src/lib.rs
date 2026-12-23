//! `pe-animation` — Unified Tier-1 compiled character animation plugin crate for PsychoEngine.
//!
//! Unifies all 25 `character-animation.*` entity components, multi-effector 2-bone IK +
//! foot planting + secondary springs (`Rig`/`Posture`/`Adaptation`), paged motion matching
//! (`Library`/`MotionPage`/`ContactIndex`/`Mover`/`MotionDetails`/`Follower`/`Warp`),
//! budgeted spatial gaze (`AttentionPlan`/`Attention`/`AttentionStyle`/`AttentionMember`),
//! active physical ragdoll & recovery (`Puppet`/`Drive`), paired choreography
//! (`Ensemble`/`Role`), coarticulated speech (`Utterance`/`SpeechPage`/`Dialogue`),
//! legacy `MotionBank`/`Performer`, and the `PoseProvider` cross-plugin service consumed
//! by `pe-cloth`, `pe-vfx`, and `pe-crowds`.

pub mod attention;
pub mod bindings;
pub mod body;
pub mod codec;
pub mod dialogue;
pub mod ensemble;
pub mod matcher;
pub mod math;
pub mod motion;
pub mod physical;
pub mod schedule;
pub mod schema;
pub mod sim;
pub mod speech;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod cook;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AnimationPlugin;

/// Register `AnimationPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(AnimationPlugin);
}

/// Register `AnimationPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(AnimationPlugin);
}

/// Register `AnimationPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(AnimationPlugin);
}

/// Register all enabled `pe-animation` plugin facets (`SimPlugin`, plus `RenderPlugin` and/or
/// `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
