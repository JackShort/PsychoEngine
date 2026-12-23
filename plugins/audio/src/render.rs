//! Thin `RenderPlugin` implementation for `pe-audio` (`feature = "render"`).
//!
//! Audio requires no WebGPU render or compute passes; keeping this feature flag
//! allows `pe_audio::register_all()` to work uniformly across `desktop`, `player`,
//! and `pe` while allocating **0 bytes** of GPU memory.

use crate::AudioPlugin;
use render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use world::Project;
use world::plugin::{PluginId, PluginState};

/// Zero-GPU-allocation `RenderPluginInstance` for `pe-audio`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioRenderInstance;

impl RenderPluginInstance for AudioRenderInstance {
    fn id(&self) -> PluginId {
        "audio"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[]
    }

    fn prepare(&mut self, _gpu: &GpuCtx<'_>, _sim: Option<&dyn PluginState>, _frame: &FrameView<'_>) {}

    fn encode(
        &mut self,
        _stage: RenderStage,
        _encoder: &mut wgpu::CommandEncoder,
        _ctx: &RenderPassCtx<'_>,
    ) {
    }

    fn report(&self) -> Value {
        json!({
            "gpuBytes": 0,
            "passes": 0,
        })
    }
}

impl RenderPlugin for AudioPlugin {
    fn id(&self) -> PluginId {
        "audio"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[]
    }

    /// Audio runs entirely on CPU simulation & DSP threads — never instantiates GPU passes.
    fn is_active(&self, _project: &Project) -> bool {
        false
    }

    fn create(
        &self,
        _gpu: &GpuCtx<'_>,
        _project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(AudioRenderInstance))
    }
}
