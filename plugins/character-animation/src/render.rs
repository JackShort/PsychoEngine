//! Dormant-safe `RenderPlugin` hook for `pe-animation` (`feature = "render"`).
//!
//! Character animation runs deterministically on the CPU during `NativePhase::{PrePhysics,
//! Animation, PostPhysics}`, publishing world-space joint matrices via `PoseProvider` and
//! (when `writePresentation` is enabled) updating entity `Presentation` animation channels.
//! Because `pe-animation` requires no custom WGSL compute or draw passes of its own, this
//! module provides a zero-allocation `RenderPluginInstance` that registers cleanly with
//! `pe_animation::register_all()` across native and `wasm32-unknown-unknown` targets and
//! exposes live animation pose telemetry in renderer frame diagnostics.

use crate::AnimationPlugin;
use crate::schema::PLUGIN_ID;
use crate::sim::{AnimationState, is_plugin_active};
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use world::Project;
use world::plugin::{PluginId, PluginState};

impl RenderPlugin for AnimationPlugin {
    fn id(&self) -> PluginId {
        PLUGIN_ID
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[]
    }

    fn is_active(&self, project: &Project) -> bool {
        is_plugin_active(project)
    }

    fn create(
        &self,
        _gpu: &GpuCtx<'_>,
        _project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(AnimationRenderInstance::default()))
    }
}

/// Zero-allocation renderer bridge exposing CPU-solved animation telemetry in frame reports.
#[derive(Clone, Debug, Default)]
pub struct AnimationRenderInstance {
    last_sim_tick: u32,
    pose_actors: usize,
    cached_joints: usize,
    posture_count: usize,
    mover_count: usize,
    dialogue_count: usize,
    puppet_count: usize,
    publish_poses: bool,
    write_presentation: bool,
}

impl RenderPluginInstance for AnimationRenderInstance {
    fn id(&self) -> PluginId {
        PLUGIN_ID
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[]
    }

    fn prepare(&mut self, _gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, _frame: &FrameView<'_>) {
        if let Some(anim) = sim.and_then(|s| s.as_any().downcast_ref::<AnimationState>()) {
            self.last_sim_tick = anim.tick;
            self.pose_actors = anim.pose_actor_count();
            self.cached_joints = anim.total_cached_joints();
            self.posture_count = anim.postures.len();
            self.mover_count = anim.movers.len();
            self.dialogue_count = anim.dialogues.len();
            self.puppet_count = anim.puppets.len();
            self.publish_poses = anim.config.publish_poses;
            self.write_presentation = anim.config.write_presentation;
        }
    }

    fn encode(
        &mut self,
        _stage: RenderStage,
        _encoder: &mut wgpu::CommandEncoder,
        _ctx: &RenderPassCtx<'_>,
    ) {
        // CPU-evaluated skeletal/IK/gaze/physical results flow through PoseProvider & Presentation.
    }

    fn report(&self) -> Value {
        json!({
            "plugin": PLUGIN_ID,
            "gpuBytes": 0,
            "simTick": self.last_sim_tick,
            "poseActors": self.pose_actors,
            "cachedJoints": self.cached_joints,
            "postures": self.posture_count,
            "movers": self.mover_count,
            "dialogues": self.dialogue_count,
            "puppets": self.puppet_count,
            "publishPoses": self.publish_poses,
            "writePresentation": self.write_presentation,
        })
    }
}
