//! Lightweight `RenderPlugin` implementation for `pe-ui` (`feature = "render"`).
//!
//! Declares `RenderStage::Overlay` participation while keeping zero GPU
//! allocations of its own: core `crates/render/src/ui.rs` retains ownership of
//! the `Renderer.overlay` host slot so `render` has zero crate cycle on `pe-ui`.
//! Dormant on blank projects unless `"ui"` is enabled in `project.game.plugin_configs`.

use crate::UiPlugin;
use crate::sim::{UiPluginState, is_project_active};
use ::render::plugin::{
    FrameView, GpuCtx, RenderPassCtx, RenderPlugin, RenderPluginInstance, RenderStage,
};
use serde_json::{Value, json};
use world::Project;
use world::plugin::{PluginId, PluginState};

/// Zero-GPU-allocation `RenderPluginInstance` for `pe-ui`.
#[derive(Clone, Debug, Default)]
pub struct UiRenderInstance {
    extent: [u32; 2],
    revision: u64,
    tick: u32,
    has_ui: bool,
    active_screen: String,
    prepared_frames: u64,
}

impl UiRenderInstance {
    /// Construct a lightweight overlay plugin instance with zero GPU allocations.
    pub fn new(extent: [u32; 2], has_ui: bool) -> Self {
        Self {
            extent,
            revision: u64::from(has_ui),
            tick: 0,
            has_ui,
            active_screen: String::new(),
            prepared_frames: 0,
        }
    }
}

impl RenderPluginInstance for UiRenderInstance {
    fn id(&self) -> PluginId {
        "ui"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::Overlay]
    }

    fn draws_overlay(&self) -> bool {
        false
    }

    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>) {
        self.extent = gpu.extent;
        self.tick = frame.tick;
        self.prepared_frames = self.prepared_frames.saturating_add(1);
        if let Some(ui) = sim.and_then(|s| s.as_any().downcast_ref::<UiPluginState>()) {
            self.revision = ui.revision;
            self.has_ui = ui.has_ui;
            self.active_screen = ui.active_screen.clone();
        }
    }

    fn encode(
        &mut self,
        _stage: RenderStage,
        _encoder: &mut wgpu::CommandEncoder,
        _ctx: &RenderPassCtx<'_>,
    ) {
        // Core `Renderer.overlay` (`crates/render/src/ui.rs`) encodes the host
        // portable UI overlay pass so `render` keeps zero crate cycle on `pe-ui`.
    }

    fn resize(&mut self, _gpu: &GpuCtx<'_>, extent: [u32; 2]) {
        self.extent = extent;
    }

    fn report(&self) -> Value {
        json!({
            "gpuBytes": 0,
            "passes": 0,
            "extent": self.extent,
            "revision": self.revision,
            "tick": self.tick,
            "hasUi": self.has_ui,
            "activeScreen": self.active_screen,
            "preparedFrames": self.prepared_frames,
        })
    }
}

impl RenderPlugin for UiPlugin {
    fn id(&self) -> PluginId {
        "ui"
    }

    fn stages(&self) -> &'static [RenderStage] {
        &[RenderStage::Overlay]
    }

    fn is_active(&self, project: &Project) -> bool {
        is_project_active(project)
    }

    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String> {
        Ok(Box::new(UiRenderInstance::new(
            gpu.extent,
            !project.ui.is_null(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::render::plugin::RenderPluginRegistry;

    #[test]
    fn ui_render_plugin_metadata_and_dormancy() {
        assert_eq!(RenderPlugin::id(&UiPlugin), "ui");
        assert_eq!(RenderPlugin::stages(&UiPlugin), &[RenderStage::Overlay]);

        let mut reg = RenderPluginRegistry::new();
        reg.register(UiPlugin).expect("register UiPlugin");
        assert_eq!(reg.ids(), &["ui"]);

        let mut project = world::fixtures::example();
        assert!(reg.active_plugins(&project).is_empty());

        project.game.plugin_configs.insert("ui".into(), json!(true));
        let active: Vec<_> = reg
            .active_plugins(&project)
            .into_iter()
            .map(|p| p.id())
            .collect();
        assert_eq!(active, vec!["ui"]);

        let inst = UiRenderInstance::new([1280, 720], true);
        assert_eq!(inst.id(), "ui");
        assert_eq!(inst.stages(), &[RenderStage::Overlay]);
        let report = inst.report();
        assert_eq!(report["gpuBytes"], 0);
        assert_eq!(report["passes"], 0);
        assert_eq!(report["extent"], json!([1280, 720]));
        assert_eq!(report["hasUi"], true);
    }
}
