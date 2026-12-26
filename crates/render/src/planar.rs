//! Lightweight WebGPU path for orthographic worlds and interface-only titles.
//! Shares the device, presentation, timestamps, atlas and event pipeline.
use super::*;
use crate::{
    timing::Timer,
    ui::Overlay,
};
#[wasm_bindgen]
pub struct PlanarRenderer {
    pub(crate) device: Device,
    pub(super) queue: Queue,
    output: Option<w::Surface<'static>>,
    pub(super) presentation: presentation::Presentation,
    pub(crate) config: w::SurfaceConfiguration,
    pub(crate) overlay: Option<Box<Overlay>>,
    device_info: Value,
    clock: Option<Timer>,
    pub(super) fault: Arc<Mutex<Option<String>>>,
    frames: u32,
    presented: bool,
    last_tick: u32,
    compact: bool,
    depth: Image,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) capture: Option<native::Capture>,
}
#[derive(Deserialize)]
struct Options {
    alpha: f32,
}
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl PlanarRenderer {
    pub async fn connect(
        canvas: web_sys::OffscreenCanvas,
        compact: bool,
        width: u32,
        height: u32,
    ) -> JsResult<PlanarRenderer> {
        Ok(Flat::connect(Some(canvas), compact, width, height).await?.assemble())
    }
}
/// The open device of a planar renderer, before it draws to its window.
pub struct Flat {
    context: Context,
    compact: bool,
}
impl Flat {
    pub(super) async fn connect(
        canvas: Option<Canvas>,
        compact: bool,
        width: u32,
        height: u32,
        #[cfg(not(target_arch = "wasm32"))] attempt: &crate::backend::Attempt,
    ) -> JsResult<Self> {
        let context = connect_surface(
            canvas,
            width,
            height,
            &Default::default(),
            #[cfg(target_arch = "wasm32")]
            &[],
            #[cfg(not(target_arch = "wasm32"))]
            attempt,
        )
        .await;
        #[cfg(not(target_arch = "wasm32"))]
        let context = context.map_err(|e| attempt.blame(e));
        Ok(Self { context: context?, compact })
    }
    /// The renderer, once the window is free for it: see `Context::present`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn present(mut self, size: [u32; 2]) -> PlanarRenderer {
        [self.context.config.width, self.context.config.height] =
            display_dims(size[0], size[1], self.context.device.limits().max_texture_dimension_2d);
        self.context.present();
        self.assemble()
    }
    pub(super) fn assemble(self) -> PlanarRenderer {
        let Self { context, compact } = self;
        let Context { device, queue, output, config, device_info, clock, fault, .. } = context;
        // Depth is not sampled for a planar projection. The binding keeps
        // planar and spatial interfaces on the exact same shader and layout.
        let depth = Image::new(&device, "unused depth binding", 1, 1, DEPTH);
        PlanarRenderer {
            device,
            queue,
            output,
            config,
            device_info,
            clock,
            fault,
            depth,
            presentation: Default::default(),
            overlay: None,
            frames: 0,
            presented: false,
            last_tick: 0,
            compact,
            #[cfg(not(target_arch = "wasm32"))]
            capture: None,
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl PlanarRenderer {
    pub fn gpu_parts(&self) -> Vec<crate::gpu_parts::Row> {
        self.clock.as_ref().map(|c| c.drain_parts()).unwrap_or_default()
    }
}
#[wasm_bindgen]
impl PlanarRenderer {
    pub fn resize(&mut self, w: u32, h: u32) {
        let [width, height] = display_dims(w, h, self.device.limits().max_texture_dimension_2d);
        if width != self.config.width || height != self.config.height {
            self.presented = false;
            self.config.width = width;
            self.config.height = height;
            if let Some(output) = &self.output {
                output.configure(&self.device, &self.config);
            }
        }
    }
    pub fn instrument(&mut self, enabled: bool) {
        if let Some(c) = &mut self.clock {
            c.instrument(enabled)
        }
    }
    pub fn span_width(&self) -> u32 {
        Timer::span_width()
    }
    pub fn pass_spans(&self) -> Vec<f64> {
        self.clock.as_ref().map(|c| c.layout()).unwrap_or_default()
    }
    pub fn timings(&self) -> Vec<f32> {
        self.clock.as_ref().map(|c| c.drain()).unwrap_or_default()
    }
    pub fn frame_graph(&self) -> String {
        if !self.presented {
            return super::frame_graph::unavailable();
        }
        super::frame_graph::plane(self.frames, self.last_tick, &self.config, &self.depth)
    }
    pub fn frame_number(&self) -> u32 {
        self.frames
    }
    pub fn cpu(&self) -> Vec<f32> {
        vec![
            0.,
            self.overlay.as_ref().map_or(0., |ui| ui.elapsed as f32),
            0.,
        ]
    }
    pub fn requests(&self) -> Vec<u32> {
        vec![]
    }
    pub fn matrix(&self) -> Vec<f32> {
        self.overlay
            .as_ref()
            .map(|ui| ui.projection.to_vec())
            .unwrap_or_default()
    }
    pub fn draw(&mut self, game: &Game, options: &str) -> JsResult<bool> {
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let args: Options = world::parse_json(options).map_err(err)?;
        let Some(tex) = self.presentation.acquire(self.output.as_ref(), &self.device, &self.config)? else {
            return Ok(false);
        };
        let view = tex.texture().create_view(&Default::default());
        let ui = self
            .overlay
            .as_mut()
            .ok_or_else(|| err("missing plane package"))?;
        let mut commands = self
            .device
            .create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some("planar frame"),
            });
        if let Some(clock) = &mut self.clock {
            clock.next()
        }
        ui.record(
            game,
            &self.device,
            &self.queue,
            &mut commands,
            &view,
            &self.depth.view,
            [0.; 16],
            args.alpha,
            self.clock.as_ref().filter(|c| c.measures()).map(|c| c.render(10)),
        )?;
        let sample = self
            .clock
            .as_mut()
            .filter(|c| c.measures())
            .and_then(|c| c.resolve(&mut commands, &self.device, self.frames + 1, 1 << 10));
        let submission = self.presentation.submit(|| self.queue.submit([commands.finish()]));
        #[cfg(not(target_arch = "wasm32"))]
        self.record_capture(tex.texture());
        if let (Some(data), Some(clock)) = (sample, &mut self.clock) {
            clock.collect(data)
        }
        self.presentation.finish(tex, &self.queue, submission)?;
        self.presented = true;
        self.frames = self.frames.wrapping_add(1);
        self.last_tick = game.run.state.tick;
        Ok(true)
    }
    pub fn report(&self) -> String {
        let interface_bytes = self.overlay.as_ref().map_or(0, |ui| ui.memory());
        let timestamps = if self.clock.is_some() { 32768 } else { 0 };
        let mut ui = self.overlay.as_ref().map(|r| r.report());
        if let Some(info) = &mut ui {
            info["pass"] = json!("sprites and interface");
            if let Some((frame, ms)) = self.clock.as_ref().and_then(Timer::ui) {
                info["timing"] =
                    json!({"frame":frame,"gpu":ms,"unit":"ms","source":"timestamp-query"});
            }
        }
        json!({"interface":ui,"plane":self.overlay.as_ref().map(|u|&u.plane_report),"mode":"planar","device":self.device_info,
        "profile":if self.compact{"compact"}else{"standard"},"frame":self.frames,"tick":self.last_tick,
        "matrix":self.matrix(),"internal":dims(self.config.width,self.config.height,1.,self.device.limits().max_texture_dimension_2d),
        "memoryEstimate":interface_bytes+timestamps+self.depth.bytes,"allocations":[{"id":"interface","bytes":interface_bytes},
        {"id":"timestamps","bytes":timestamps},{"id":"depthBinding","bytes":self.depth.bytes}],
        "lighting":{"bytes":0,"unavailable":"Unlit orthographic scene"},"localLights":[],"materialBytes":0,"materials":[],
        "geometry":{"resident":[],"unavailable":"Planar scenes use the shared atlas"}}).to_string()
    }
}
