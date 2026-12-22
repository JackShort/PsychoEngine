//! Desktop entry points for the same renderer. Nothing here is compiled into
//! the browser module. The page hands over an OffscreenCanvas and lets the
//! browser drive promises; a native host hands over a window and waits here.
use super::*;
use std::{
    future::Future,
    task::{Context as Task, Poll, Waker},
    time::Duration,
};

/// Any window wgpu can present to, for example `Arc<winit::window::Window>`.
pub type Canvas = w::SurfaceTarget<'static>;
pub use super::presentation::Handoff;
pub(super) fn surface_target(canvas: Canvas) -> w::SurfaceTarget<'static> {
    canvas
}

/// Present in the same encoding as a browser canvas: the shaders write
/// display-referred values to a non-sRGB 8-bit target. Fall back to the
/// adapter's preference, which the present pass also understands.
pub(super) fn surface_config(
    output: &w::Surface<'static>,
    adapter: &w::Adapter,
    mut config: w::SurfaceConfiguration,
) -> w::SurfaceConfiguration {
    let caps = output.get_capabilities(adapter);
    if let Some(format) = [TextureFormat::Bgra8Unorm, TextureFormat::Rgba8Unorm]
        .into_iter()
        .find(|f| caps.formats.contains(f))
    {
        config.format = format;
    }
    // Optional. Only `capture` reads a presented frame back.
    if caps.usages.contains(w::TextureUsages::COPY_SRC) {
        config.usage |= w::TextureUsages::COPY_SRC;
    }
    config
}

/// Run a renderer future to completion. Adapter, device and error-scope
/// futures are already resolved on native backends. A buffer mapping
/// completes while its device is polled.
pub(super) fn wait<F: Future>(device: Option<&Device>, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut task = Task::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut task) {
            return value;
        }
        match device {
            Some(d) => {
                let _ = d.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            }
            None => std::thread::yield_now(),
        }
    }
}

pub(super) async fn mapped(buffer: &Buffer) -> JsResult<Vec<u8>> {
    let state = Arc::new(Mutex::new(None));
    let slot = state.clone();
    buffer.map_async(w::MapMode::Read, .., move |result| {
        *slot.lock().unwrap() = Some(result);
    });
    std::future::poll_fn(|_| match state.lock().unwrap().take() {
        Some(result) => Poll::Ready(result),
        None => Poll::Pending,
    })
    .await
    .map_err(err)?;
    let bytes = buffer.slice(..).get_mapped_range().map_err(err)?.to_vec();
    buffer.unmap();
    Ok(bytes)
}

/// One presented frame copied before it reaches the display.
pub(super) struct Capture {
    pending: bool,
    /// The copy, its size, pitch and format, and SDR white where the
    /// surface took linear values.
    frame: Option<(Buffer, u32, u32, u32, TextureFormat, Option<f32>)>,
}

/// Tightly packed RGBA8 rows, top to bottom, exactly as presented. An
/// extended-range frame is clipped at SDR white here, and `extended` keeps
/// its encoded RGB, three floats a pixel, where 1 is SDR white.
pub struct Image8 {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub extended: Vec<f32>,
}

fn copy_presented(
    device: &Device,
    queue: &Queue,
    config: &w::SurfaceConfiguration,
    capture: &mut Option<Capture>,
    texture: &w::Texture,
    white: f32,
) {
    let Some(capture) = capture.as_mut().filter(|c| c.pending) else {
        return;
    };
    capture.pending = false;
    if !config.usage.contains(w::TextureUsages::COPY_SRC) {
        return;
    }
    let (width, height) = (texture.width(), texture.height());
    let pitch = (width * crate::output::texel_bytes(config.format)).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let output = empty(
        device,
        "presented frame",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        (pitch * height) as usize,
    );
    let mut cmd = device.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &output,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: None,
            },
        },
        w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([cmd.finish()]);
    let linear = (config.color_space == w::SurfaceColorSpace::ExtendedSrgbLinear).then_some(white);
    capture.frame = Some((output, width, height, pitch, config.format, linear));
}

fn read_presented(device: &Device, capture: &mut Option<Capture>) -> JsResult<Option<Image8>> {
    let Some((buffer, width, height, pitch, format, linear)) = capture.as_mut().and_then(|c| c.frame.take())
    else {
        return Ok(None);
    };
    let data = wait(Some(device), mapped(&buffer))?;
    let swap = matches!(
        format,
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
    );
    if format == TextureFormat::Rgba16Float {
        let mut extended = crate::output::decode(&data, width, pitch, format);
        // scRGB: encode, so a capture reads the same on every surface.
        if let Some(white) = linear {
            crate::output::encode_linear(&mut extended, white);
        }
        let rgba = extended
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 1.].map(|v| (v.clamp(0., 1.) * 255.).round() as u8))
            .collect();
        return Ok(Some(Image8 { width, height, rgba, extended }));
    }
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in data.chunks_exact(pitch as usize) {
        for px in row[..(width * 4) as usize].chunks_exact(4) {
            rgba.extend_from_slice(&if swap {
                [px[2], px[1], px[0], 255]
            } else {
                [px[0], px[1], px[2], 255]
            });
        }
    }
    Ok(Some(Image8 {
        width,
        height,
        rgba,
        extended: vec![],
    }))
}

impl Renderer {
    /// Let scripted playback draw and capture while the window is covered.
    /// Disabled by default. A successful draw then includes offscreen frames.
    pub fn set_render_when_occluded(&mut self, enabled: bool) {
        self.presentation.set_render_when_occluded(enabled);
    }
    /// Completed offscreen draws since this renderer was opened.
    pub fn occluded_frame_count(&self) -> u32 {
        self.presentation.occluded_frames
    }
    /// The display steps of the last draw, once. `None` when it ended before
    /// asking for a surface.
    pub fn take_handoff(&mut self) -> Option<Handoff> {
        let last = std::mem::take(&mut self.presentation.handoff);
        last.acquire.map(|_| last)
    }
    /// Create the device for a window and start compiling the pipelines.
    /// Arguments match `Renderer.connect` on the page, `options` included.
    /// `interface` is a packed interface to draw meanwhile. A backend that
    /// cannot open a device gives way to the next: see backend.rs.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        canvas: impl Into<Canvas> + Clone,
        game: &Game,
        manifest_text: &str,
        compact: bool,
        width: u32,
        height: u32,
        scale: f32,
        fixed_products: bool,
        resolve: Option<[u32; 2]>,
        options: Option<String>,
        interface: Option<&[u8]>,
    ) -> JsResult<Opening> {
        let (plan, recipe) = crate::backend::open(|attempt| {
            let canvas = canvas.clone().into();
            wait(
                None,
                Plan::new(canvas, game, manifest_text.into(), compact, width, height, scale, Some(fixed_products), resolve, options.clone(), attempt),
            )
        })?;
        Opening::new(plan, recipe, interface)
    }
    /// Whether an interface is loaded, as one that drew the loading screen is.
    pub fn has_interface(&self) -> bool {
        self.overlay.is_some()
    }
    /// When the device was ready and when its pipelines were, by `timestamp`.
    pub fn opened(&self) -> [f64; 2] {
        self.opened
    }
    /// Run pending map callbacks: pass timers, plugin clocks and counters.
    pub fn pump(&self) {
        let _ = self.device.poll(w::PollType::Poll);
    }
    /// Hand uploads to the GPU when no frame will, so that their staging
    /// memory is released.
    pub fn flush(&self) {
        self.queue.submit([]);
        self.pump();
    }
    pub fn background_slice(&mut self, data: &crate::shared::Packet, offset: u32) -> JsResult<u32> {
        self.background_rows(data, offset)
    }
    pub fn material_slice(
        &mut self,
        slot: u32,
        edge: u32,
        data: &crate::shared::Packet,
        offset: u32,
    ) -> JsResult<u32> {
        self.material_rows(slot, edge, data, offset)
    }
    /// Stage a level package and wait for its validation scopes.
    pub fn prepare_level_now(
        &self,
        game: &Game,
        id: String,
        manifest_text: String,
        base: Vec<u8>,
        coarse: Vec<u8>,
        sky: Vec<u8>,
    ) -> JsResult<PreparedLevel> {
        wait(
            Some(&self.device),
            self.prepare_level(game, id, manifest_text, base, coarse, sky),
        )
    }
    /// Copy the next presented frame. A no-op where the surface cannot be read.
    pub fn request_capture(&mut self) {
        self.capture = Some(Capture {
            pending: true,
            frame: None,
        });
    }
    /// The live output mode, as `report()["output"]` gives it, without a
    /// whole report.
    pub fn output_report(&self) -> serde_json::Value {
        self.output_mode.status(&self.config, self.clock.as_ref())
    }
    pub(super) fn record_capture(&mut self, texture: &w::Texture) {
        let white = self.output_mode.white();
        copy_presented(&self.device, &self.queue, &self.config, &mut self.capture, texture, white)
    }
    /// The frame copied since `request_capture`, if it has been presented.
    pub fn take_capture(&mut self) -> JsResult<Option<Image8>> {
        read_presented(&self.device, &mut self.capture)
    }
}

/// A renderer whose pipelines are still compiling. A first launch can spend
/// ten seconds there, so it happens on another thread and the window's thread
/// stays free to answer events and draw a loading screen.
pub struct Opening {
    plan: Plan,
    overlay: Option<crate::ui::Overlay>,
    /// The interface tests scene depth. There is no scene yet.
    depth: w::TextureView,
    presentation: presentation::Presentation,
    device_ready: f64,
    /// The pipelines and when they were ready, or the compiler's reason.
    programs: std::thread::JoinHandle<JsResult<(Programs, f64)>>,
}

impl Opening {
    fn new(plan: Plan, recipe: Recipe, interface: Option<&[u8]>) -> JsResult<Self> {
        let Context { device, config, output_mode, .. } = &plan.context;
        let device_ready = crate::timestamp();
        // The interface's own small pipeline comes first, so that it does not
        // wait behind the large ones. A pack that fails here is loaded again
        // with the finished renderer, which reports why.
        let overlay = interface
            .and_then(|pack| {
                let white = crate::output::shader_white(config.format, config.color_space, output_mode.white());
                let made = || crate::ui::Overlay::create(device, config.format, white, pack).ok();
                match crate::ray_query::caught(device, made) {
                    (layer, None) => layer,
                    _ => None,
                }
            })
            .filter(|layer| !layer.planar());
        let depth = device.create_texture(&w::TextureDescriptor {
            label: Some("loading depth"),
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let d = device.clone();
        let programs = std::thread::Builder::new()
            .name("renderer".into())
            .stack_size(16 << 20)
            .spawn(move || {
                // Error scopes belong to a thread. A driver's compiler reports
                // failures as internal errors, not validation.
                match crate::ray_query::caught(&d, || crate::pipeline_batch::try_together(&d, || recipe.build(&d))) {
                    (Ok(programs), None) => Ok((programs, crate::timestamp())),
                    (_, Some(failure)) | (Err(failure), _) => Err(failure),
                }
            })
            .map_err(err)?;
        Ok(Self {
            depth: depth.create_view(&Default::default()),
            overlay,
            presentation: Default::default(),
            device_ready,
            programs,
            plan,
        })
    }
    pub fn tier_name(&self) -> &'static str {
        self.plan.choice.tier.name()
    }
    /// Whether `finish` can go on without waiting for a pipeline.
    pub fn ready(&self) -> bool {
        self.programs.is_finished() || self.fault().is_some()
    }
    /// Why the device stopped working, such as a driver that crashed over a
    /// shader. The compiles still running are then left behind.
    fn fault(&self) -> Option<String> {
        self.plan.context.fault.lock().unwrap().clone()
    }
    pub fn resize(&mut self, width: u32, height: u32, scale: f32, resolve: Option<[u32; 2]>) {
        self.plan.scale = scale;
        self.plan.resolve = resolve;
        let Context { device, output, config, .. } = &mut self.plan.context;
        let [width, height] = display_dims(width, height);
        if [width, height] != [config.width, config.height] {
            (config.width, config.height) = (width, height);
            output.configure(device, config);
        }
    }
    /// Present the interface over black, or black alone without a frame for it.
    /// `Ok(false)` means that the surface was not available.
    pub fn draw(&mut self, game: &Game, interface: Option<&str>) -> JsResult<bool> {
        let Context { device, queue, output, config, .. } = &self.plan.context;
        let Some(frame) = self.presentation.acquire(output, device, config)? else {
            return Ok(false);
        };
        let view = frame.texture().create_view(&Default::default());
        let mut commands = device.create_command_encoder(&Default::default());
        commands.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("loading"),
            color_attachments: &[attach(&view, false)],
            ..Default::default()
        });
        if let (Some(layer), Some(data)) = (&mut self.overlay, interface) {
            let flat = glam::Mat4::IDENTITY.to_cols_array();
            let drawn = layer
                .frame(data)
                .and_then(|_| layer.record(game, device, queue, &mut commands, &view, &self.depth, flat, 1., None));
            if drawn.is_err() {
                // The finished renderer loads it again and reports why.
                self.overlay = None;
            }
        }
        let submission = queue.submit([commands.finish()]);
        self.presentation.finish(frame, queue, submission)?;
        Ok(true)
    }
    /// Wait for the pipelines, then create the rest of the renderer. `Ok(None)`
    /// when this backend could not: `Renderer::begin` then takes the next one,
    /// or gives every reason once none is left.
    pub fn finish(self, game: &Game, base: Vec<u8>, human: Vec<u8>, horse: Vec<u8>) -> JsResult<Option<Renderer>> {
        let attempt = crate::backend::Attempt::resumed(self.plan.context.device.adapter_info().backend);
        let compiled = match self.fault() {
            Some(reason) => Err(reason),
            None => self.programs.join().unwrap_or_else(|_| Err("the renderer's pipelines could not be created".into())),
        };
        // The device can also stop while this waits for the pipelines.
        let compiled = match self.plan.context.fault.lock().unwrap().clone() {
            Some(reason) => Err(reason),
            None => compiled,
        };
        let made = compiled.map_err(|reason| attempt.blame(reason)).and_then(|(programs, compiled)| {
            let mut renderer = wait(None, self.plan.finish(game, programs, base, human, horse, &attempt))?;
            renderer.overlay = self.overlay;
            renderer.opened = [self.device_ready, compiled];
            Ok(renderer)
        });
        crate::backend::finish(&attempt, made)
    }
}

impl planar::PlanarRenderer {
    /// Same scripted playback opt-in as [`Renderer::set_render_when_occluded`].
    pub fn set_render_when_occluded(&mut self, enabled: bool) {
        self.presentation.set_render_when_occluded(enabled);
    }
    /// Completed offscreen draws since this renderer was opened.
    pub fn occluded_frame_count(&self) -> u32 {
        self.presentation.occluded_frames
    }
    /// The display steps of the last draw, once. `None` when it ended before
    /// asking for a surface.
    pub fn take_handoff(&mut self) -> Option<Handoff> {
        let last = std::mem::take(&mut self.presentation.handoff);
        last.acquire.map(|_| last)
    }
    pub fn open(canvas: impl Into<Canvas> + Clone, compact: bool, width: u32, height: u32) -> JsResult<Self> {
        crate::backend::open(|attempt| wait(None, Self::assemble(canvas.clone().into(), compact, width, height, attempt)))
    }
    pub fn pump(&self) {
        let _ = self.device.poll(w::PollType::Poll);
    }
    pub fn request_capture(&mut self) {
        self.capture = Some(Capture {
            pending: true,
            frame: None,
        });
    }
    pub(super) fn record_capture(&mut self, texture: &w::Texture) {
        copy_presented(&self.device, &self.queue, &self.config, &mut self.capture, texture, 1.)
    }
    pub fn take_capture(&mut self) -> JsResult<Option<Image8>> {
        read_presented(&self.device, &mut self.capture)
    }
}
