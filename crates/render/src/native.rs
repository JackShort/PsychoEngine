//! Desktop entry points for the same renderer. Nothing here is compiled into
//! the browser module. The page hands over an OffscreenCanvas and lets the
//! browser drive promises; a native host hands over a window and waits here.
use super::*;
use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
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
pub(crate) fn wait<F: Future>(device: Option<&Device>, future: F) -> F::Output {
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

pub(crate) async fn mapped(buffer: &Buffer) -> JsResult<Vec<u8>> {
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
        level: Level,
    ) -> JsResult<Opening> {
        let (plan, recipe, manifest) = crate::backend::open(|attempt| {
            let canvas = canvas.clone().into();
            wait(
                None,
                Plan::new(Some(canvas), game, manifest_text.into(), compact, width, height, scale, Some(fixed_products), resolve, options.clone(), attempt),
            )
        })?;
        let Level { base, human, horse, coarse } = level;
        let source = Source { manifest, base, human, horse, coarse, ensemble: has_ensemble(game) };
        Opening::new(plan, recipe, source, game.project.clone(), interface)
    }
    /// Create a windowless native renderer device and start compiling pipelines.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_headless(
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
        level: Level,
    ) -> JsResult<Opening> {
        let (plan, recipe, manifest) = crate::backend::open_headless(|attempt| {
            wait(
                None,
                Plan::new(None, game, manifest_text.into(), compact, width, height, scale, Some(fixed_products), resolve, options.clone(), attempt),
            )
        })?;
        let Level { base, human, horse, coarse } = level;
        let source = Source { manifest, base, human, horse, coarse, ensemble: has_ensemble(game) };
        Opening::new(plan, recipe, source, game.project.clone(), interface)
    }
    /// Open a headless renderer to completion, retrying backends and software
    /// fallback automatically if shader compilation or device setup fails.
    #[allow(clippy::too_many_arguments)]
    pub fn open_headless(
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
        level: Level,
    ) -> JsResult<Renderer> {
        loop {
            let opening = Self::begin_headless(
                game,
                manifest_text,
                compact,
                width,
                height,
                scale,
                fixed_products,
                resolve,
                options.clone(),
                interface,
                level.clone(),
            )?;
            if let Some(renderer) = opening.finish(game)? {
                return Ok(renderer);
            }
        }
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
    /// Stage a full scene reload (including ensemble actor bytes) while
    /// keeping the device and compiled pipelines alive.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_level_with_actors_now(
        &mut self,
        game: &Game,
        manifest_text: &str,
        base: &[u8],
        human: &[u8],
        horse: &[u8],
        coarse: Option<&[u8]>,
        sky: Option<&[u8]>,
    ) -> JsResult<PreparedLevel> {
        let device = self.device.clone();
        wait(
            Some(&device),
            self.prepare_level_with_actors(
                game,
                manifest_text,
                base,
                human,
                horse,
                coarse.unwrap_or(&[]),
                sky.unwrap_or(&[]),
            ),
        )
    }
    /// Synchronously replace material textures at the current game tick.
    pub fn replace_materials_now(
        &mut self,
        game: &Game,
        manifest_text: &str,
        coarse: &[u8],
    ) -> JsResult<String> {
        let device = self.device.clone();
        wait(
            Some(&device),
            self.replace_materials(game, game.tick(), manifest_text.to_owned(), coarse.to_vec()),
        )
    }
    /// Synchronously replace visual models at the current game tick.
    pub fn replace_models_now(
        &mut self,
        game: &Game,
        manifest_text: &str,
        base: &[u8],
    ) -> JsResult<String> {
        let device = self.device.clone();
        wait(
            Some(&device),
            self.replace_models(game, game.tick(), manifest_text.to_owned(), base.to_vec(), Vec::new()),
        )
    }
    /// Synchronously replace the scene, including optional ensemble actors,
    /// coarse materials and sky, at the current game tick.
    #[allow(clippy::too_many_arguments)]
    pub fn replace_scene_now(
        &mut self,
        game: &Game,
        manifest_text: &str,
        base: &[u8],
        human: &[u8],
        horse: &[u8],
        coarse: Option<&[u8]>,
        sky: Option<&[u8]>,
    ) -> JsResult<String> {
        let device = self.device.clone();
        wait(
            Some(&device),
            self.replace_scene_inner(
                game,
                game.tick(),
                manifest_text,
                base,
                human,
                horse,
                coarse.unwrap_or(&[]),
                sky.unwrap_or(&[]),
            ),
        )
    }
    /// Synchronously read back a bounded GPU extension resource rectangle or buffer slice.
    pub fn extension_data_now(
        &self,
        plugin: &str,
        id: &str,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> JsResult<Vec<u8>> {
        wait(
            Some(&self.device),
            self.extension_data_bytes(plugin, id, x, y, width, height),
        )
    }
    /// Synchronously accumulate path-traced reference samples on the last committed frame.
    pub fn reference_frame_now(&self, game: &Game, text: &str) -> JsResult<diagnostics::ReferenceOutput> {
        wait(Some(&self.device), self.reference_frame_data(game, text))
    }
    /// Synchronously capture diagnostic buffers and report on the last committed frame.
    pub fn diagnostic_frame_now(&self, game: &Game, text: &str) -> JsResult<diagnostics::DiagnosticOutput> {
        wait(Some(&self.device), self.diagnostic_frame_data(game, text))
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

/// The level's files besides its manifest, as the bundle holds them.
#[derive(Clone)]
pub struct Level {
    pub base: Vec<u8>,
    pub human: Vec<u8>,
    pub horse: Vec<u8>,
    /// The maps to start with.
    pub coarse: Option<Vec<u8>>,
}
/// Why a renderer could not be made, and whether another graphics backend may
/// do better. It cannot when the fault is in the game's files.
struct Failure {
    reason: String,
    backend: bool,
}
/// Work for the renderer on a thread of its own.
struct Job<T> {
    thread: std::thread::JoinHandle<Result<T, Failure>>,
    failed: Arc<AtomicBool>,
}
impl<T: Send + 'static> Job<T> {
    fn start(name: &str, work: impl FnOnce() -> Result<T, Failure> + Send + 'static) -> JsResult<Self> {
        let failed = Arc::new(AtomicBool::new(false));
        let flag = failed.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .stack_size(16 << 20)
            .spawn(move || {
                crate::pipeline_batch::awaited();
                work().inspect_err(|_| flag.store(true, Ordering::Release))
            })
            .map_err(err)?;
        Ok(Self { thread, failed })
    }
    fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }
    fn join(self) -> Result<T, Failure> {
        let died = |_| Err(Failure { reason: "the renderer could not be created".into(), backend: true });
        self.thread.join().unwrap_or_else(died)
    }
}

/// Longer than a first launch takes, in milliseconds. One takes 7 to 24 s on
/// the machines measured, and 42 s with seven of them at once.
const SLOW: f64 = 60_000.;

/// A renderer whose pipelines are still compiling. A first launch can spend
/// ten seconds there, so it happens on another thread and the window's thread
/// stays free to answer events and draw a loading screen. The level's contents
/// are created meanwhile, on one more thread.
pub struct Opening {
    plan: Plan,
    overlay: Option<crate::ui::Overlay>,
    /// The interface tests scene depth. There is no scene yet.
    depth: w::TextureView,
    presentation: presentation::Presentation,
    device_ready: f64,
    /// The pipelines and when they were ready.
    programs: Job<(Programs, f64)>,
    progress: Arc<crate::pipeline_batch::Progress>,
    /// When to say next that the wait is long, by `timestamp`.
    report: f64,
    contents: Job<Contents>,
}

impl Opening {
    fn new(plan: Plan, recipe: Recipe, source: Source, project: world::Project, interface: Option<&[u8]>) -> JsResult<Self> {
        let Context { device, queue, config, output_mode, .. } = &plan.context;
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
        // Error scopes belong to a thread. A driver's compiler reports failures
        // as internal errors, not validation.
        let progress = Arc::<crate::pipeline_batch::Progress>::default();
        let counts = progress.clone();
        let programs = Job::start("renderer", move || {
            match crate::ray_query::caught(&d, || crate::pipeline_batch::try_together(&d, &counts, || recipe.build(&d))) {
                (Ok(programs), None) => Ok((programs, crate::timestamp())),
                (_, Some(reason)) | (Err(reason), _) => Err(Failure { reason, backend: true }),
            }
        })?;
        let (d, q, budgets) = (device.clone(), queue.clone(), plan.choice.render_budgets.clone());
        let contents = Job::start("contents", move || {
            match crate::ray_query::caught(&d, || Contents::new(&d, &q, &project, source, &budgets)) {
                (Ok(contents), None) => Ok(contents),
                (Err(reason), _) => Err(Failure { reason, backend: false }),
                (_, Some(reason)) => Err(Failure { reason, backend: true }),
            }
        })?;
        Ok(Self {
            depth: depth.create_view(&Default::default()),
            overlay,
            presentation: Default::default(),
            device_ready,
            programs,
            progress,
            report: device_ready + SLOW,
            contents,
            plan,
        })
    }
    pub fn tier_name(&self) -> &'static str {
        self.plan.choice.tier.name()
    }
    /// Whether `finish` can go on without waiting. One failure is enough: the
    /// other work is then left behind.
    pub fn ready(&self) -> bool {
        self.programs.thread.is_finished() && self.contents.thread.is_finished()
            || self.programs.failed()
            || self.contents.failed()
            || self.fault().is_some()
    }
    /// The pipelines that are compiled and all there are.
    pub fn progress(&self) -> (usize, usize) {
        self.progress.count()
    }
    /// Whether the wait is long enough to tell the player about it. A graphics
    /// driver can take minutes, or never return, and neither it nor a thread
    /// inside it can be stopped. The launch goes on, and the log says what it
    /// waits for, each time at twice the age.
    pub fn slow(&mut self) -> bool {
        let age = crate::timestamp() - self.device_ready;
        if self.device_ready + age >= self.report {
            self.report = self.device_ready + age * 2.;
            let (done, all) = self.progress();
            let seconds = age / 1e3;
            if all == 0 {
                eprintln!("Still preparing the shaders after {seconds:.0} s.");
            } else if self.programs.thread.is_finished() {
                eprintln!("Still loading after {seconds:.0} s: the shaders are ready, the level's contents are not.");
            } else {
                eprintln!("Still compiling shaders after {seconds:.0} s: {done} of {all} pipelines are ready. The graphics driver has not returned {}.", self.progress.waiting());
            }
        }
        age >= SLOW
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
            if let Some(output) = output {
                output.configure(device, config);
            }
        }
    }
    /// Present the interface over black, or black alone without a frame for it.
    /// `Ok(false)` means that the surface was not available.
    pub fn draw(&mut self, game: &Game, interface: Option<&str>) -> JsResult<bool> {
        let Context { device, queue, output, config, .. } = &self.plan.context;
        let Some(frame) = self.presentation.acquire(output.as_ref(), device, config)? else {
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
    /// Wait for the pipelines and the contents, then create the rest of the
    /// renderer. `Ok(None)` when this backend could not: `Renderer::begin` then
    /// takes the next one, or gives every reason once none is left.
    pub fn finish(mut self, game: &Game) -> JsResult<Option<Renderer>> {
        while !self.ready() {
            self.slow();
            std::thread::sleep(Duration::from_millis(2));
        }
        let attempt = crate::backend::Attempt::resumed_with(
            self.plan.context.device.adapter_info().backend,
            self.plan.context.software,
        );
        let stopped = self.fault().map(|reason| Failure { reason, backend: true });
        let Self { plan, overlay, device_ready, programs, contents, .. } = self;
        let parts = match stopped {
            Some(failure) => Err(failure),
            // Do not wait for one part when the other has failed.
            None if contents.failed() => contents.join().map(|_| unreachable!("it failed")),
            None => programs.join().and_then(|programs| Ok((programs, contents.join()?))),
        };
        let blame = |Failure { reason, backend }| if backend { attempt.blame(reason) } else { reason };
        let made = parts.map_err(blame).and_then(|((programs, compiled), contents)| {
            let mut renderer = wait(None, plan.finish(game, programs, contents, &attempt))?;
            renderer.overlay = overlay;
            renderer.opened = [device_ready, compiled];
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
        crate::backend::open(|attempt| wait(None, Self::assemble(Some(canvas.clone().into()), compact, width, height, attempt)))
    }
    pub fn open_headless(compact: bool, width: u32, height: u32) -> JsResult<Self> {
        crate::backend::open_headless(|attempt| wait(None, Self::assemble(None, compact, width, height, attempt)))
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

#[cfg(test)]
mod headless_tests {
    use super::*;

    fn test_scene() -> (Game, String, Vec<u8>) {
        let mut stream = art::visual::Stream::default();
        let v0 = stream.vertices.len() as u32;
        stream.vertices.extend([
            art::visual::ModelVertex::new(vec3(-1.5, 0.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
            art::visual::ModelVertex::new(vec3(1.5, 0.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
            art::visual::ModelVertex::new(vec3(1.5, 2.5, 0.0), Vec3::Z, vec2(1.0, 1.0)),
            art::visual::ModelVertex::new(vec3(-1.5, 2.5, 0.0), Vec3::Z, vec2(0.0, 1.0)),
        ]);
        let first = stream.indices.len() as u32;
        stream
            .indices
            .extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
        let mut piece = art::visual::Piece::measure(&stream, first as usize).unwrap();
        piece.material = art::visual::Finish {
            color: [0.85, 0.3, 0.2, 1.0],
            roughness: 0.6,
            metallic: 0.0,
            ..Default::default()
        };

        let geo = art::scene::Geometry {
            visuals: stream,
            ..Default::default()
        };
        let (page, base) = geo.encode(0, "base.bin", 0);
        let mut manifest = Manifest {
            version: 1,
            ..Default::default()
        };
        manifest.pages.push(page);
        manifest.visuals.models.push(art::visual::Model {
            source: "pillar".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(0);
        manifest.labels.insert(2000, "camera".into());
        manifest.labels.insert(2001, "pillar".into());

        let mut project = world::fixtures::example();
        project.game.armies.clear();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        project.assets.insert(
            "pillar".into(),
            serde_json::from_value(json!({
                "format": "model",
                "digest": "abc",
                "source": "pillar.glb",
                "license": "fixture"
            }))
            .unwrap(),
        );
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id": "camera", "name": "Camera", "components": {
                    "Transform": {"translation": [0, 2, 6]},
                    "Camera": {"target": [0, 1, 0], "fov": 50}
                }},
                {"id": "pillar", "name": "Pillar", "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Driver": {},
                    "Visual": {"kind": "model", "asset": "pillar"}
                }}
            ]
        }))
        .unwrap();
        let src = "return {step(f){return {state:{t:f.tick}}}}";
        project.scripts.insert(project.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let manifest_text = serde_json::to_string(&manifest).unwrap();
        (game, manifest_text, base)
    }

    fn planar_ui_package() -> Vec<u8> {
        let header = serde_json::to_vec(&json!({
            "config": {
                "version": 1,
                "initial": {},
                "fonts": {},
                "images": {},
                "strings": {},
                "themes": {},
                "theme": "",
                "locale": "",
                "entry": "",
                "hotKeys": {},
                "presentation": null,
                "plane": {"clear": "#244888"}
            },
            "sheet": {"rules": [], "frames": {}},
            "fonts": ["system"],
            "images": []
        }))
        .unwrap();
        let ui_src = r##"return {step(input){return {tree:[{tag:"panel",props:{style:{width:48,height:24,background:"#40c080"}},children:[],text:""}],state:input.state,local:input.local,commands:[],windows:{}}}}"##;
        let code = world::cook_rules(ui_src).unwrap();
        let font = include_bytes!("../../../tests/fixtures/folio.ui/Hack-Regular.ttf");
        let mut out = b"PUI0001\n".to_vec();
        for blob in [header.as_slice(), code.as_slice(), font.as_slice()] {
            out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
            out.extend_from_slice(blob);
        }
        out
    }

    #[test]
    fn headless_renderer_capture_resize_diagnostics_reference_and_hot_reload() {
        let (game, manifest_text, base) = test_scene();
        let mut renderer = Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            128,
            96,
            1.0,
            false,
            None,
            None,
            None,
            Level {
                base: base.clone(),
                human: vec![],
                horse: vec![],
                coarse: None,
            },
        )
        .expect("open_headless");

        let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
        assert_eq!(rep["device"]["headless"], true);
        assert_eq!(renderer.occluded_frame_count(), 0);

        let draw_opts = r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#;
        renderer.request_capture();
        assert!(renderer.draw(&game, draw_opts).expect("headless draw"));
        assert_eq!(renderer.occluded_frame_count(), 0);
        let handoff = renderer.take_handoff().expect("handoff recorded");
        assert!(handoff.offscreen);
        assert!(handoff.acquire.is_some() && handoff.submit.is_some());

        let img = renderer.take_capture().expect("take_capture").expect("image");
        assert_eq!((img.width, img.height), (128, 96));
        assert_eq!(img.rgba.len(), 128 * 96 * 4);
        assert!(img.rgba.chunks_exact(4).any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0));

        // Diagnostics on native.
        let diag = renderer
            .diagnostic_frame_now(&game, r#"{"passes":["color","albedo","normals"]}"#)
            .expect("diagnostic_frame_now");
        let w = diag.report["width"].as_u64().unwrap() as usize;
        let h = diag.report["height"].as_u64().unwrap() as usize;
        assert_eq!((w, h), (128, 96));
        assert_eq!(diag.buffers.get("sight").map(Vec::len), Some(w * h * 16));
        assert_eq!(diag.buffers.get("color").map(Vec::len), Some(w * h * 8));
        assert_eq!(diag.buffers.get("albedo").map(Vec::len), Some(w * h * 8));
        assert_eq!(diag.buffers.get("normals").map(Vec::len), Some(w * h * 8));

        // Path-traced reference on native.
        let ref_out = renderer
            .reference_frame_now(&game, r#"{"samples":1,"bounces":2}"#)
            .expect("reference_frame_now");
        assert_eq!(ref_out.report["samples"], 1);
        assert_eq!(ref_out.report["bounces"], 2);
        assert_eq!(ref_out.probe.len(), w * h * 4);
        assert_eq!(ref_out.reflection.len(), w * h * 4);
        assert_eq!(ref_out.lamps.len(), w * h * 4);
        assert_eq!(ref_out.color.len(), w * h * 4);
        assert!(renderer.extension_data_now("missing", "buf", 0, 0, 4, 1).is_err());

        // Headless resize captures at new size.
        renderer.resize(192, 128, 1.0, None, None);
        renderer.request_capture();
        assert!(renderer.draw(&game, draw_opts).expect("draw after resize"));
        assert_eq!(renderer.occluded_frame_count(), 0);
        let resized = renderer.take_capture().expect("take_capture").expect("resized image");
        assert_eq!((resized.width, resized.height), (192, 128));
        assert_eq!(resized.rgba.len(), 192 * 128 * 4);

        // Hot-reload sync wrappers keep device alive.
        let mat_reply: Value = serde_json::from_str(
            &renderer
                .replace_materials_now(&game, &manifest_text, &[])
                .expect("replace_materials_now"),
        )
        .unwrap();
        assert_eq!(mat_reply["modelGeneration"], 1);

        let mod_reply: Value = serde_json::from_str(
            &renderer
                .replace_models_now(&game, &manifest_text, &base)
                .expect("replace_models_now"),
        )
        .unwrap();
        assert_eq!(mod_reply["modelGeneration"], 2);

        let scene_reply: Value = serde_json::from_str(
            &renderer
                .replace_scene_now(&game, &manifest_text, &base, &[], &[], None, None)
                .expect("replace_scene_now"),
        )
        .unwrap();
        assert_eq!(scene_reply["modelGeneration"], 3);

        // Full level preparation with actor bytes + commit_level keeps device alive.
        let prepared = renderer
            .prepare_level_with_actors_now(&game, &manifest_text, &base, &[], &[], None, None)
            .expect("prepare_level_with_actors_now");
        renderer.commit_level(&game, prepared).expect("commit_level");
        renderer.request_capture();
        assert!(renderer.draw(&game, draw_opts).expect("draw after commit_level"));
        assert_eq!(renderer.occluded_frame_count(), 0);
        let after_commit = renderer.take_capture().expect("take_capture").expect("image");
        assert_eq!((after_commit.width, after_commit.height), (192, 128));
        assert_eq!(after_commit.rgba.len(), 192 * 128 * 4);
    }

    #[test]
    fn headless_hdr_output_captures_extended_values() {
        let (game, manifest_text, base) = test_scene();
        let mut renderer = Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            64,
            48,
            1.0,
            false,
            None,
            Some(r#"{"output":"hdr","headroom":4.0}"#.into()),
            None,
            Level {
                base,
                human: vec![],
                horse: vec![],
                coarse: None,
            },
        )
        .expect("open_headless hdr");

        let out_rep = renderer.output_report();
        assert_eq!(out_rep["mode"], "hdr");
        assert_eq!(out_rep["format"], "Rgba16Float");
        assert_eq!(out_rep["colorSpace"], "extended-srgb");

        renderer.request_capture();
        assert!(renderer.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).unwrap());
        let img = renderer.take_capture().unwrap().unwrap();
        assert_eq!((img.width, img.height), (64, 48));
        assert_eq!(img.rgba.len(), 64 * 48 * 4);
        assert_eq!(img.extended.len(), 64 * 48 * 3);
        assert_eq!(renderer.occluded_frame_count(), 0);
    }

    #[test]
    fn headless_planar_renderer_captures_and_resizes_cleanly() {
        let (game, _, _) = test_scene();
        let mut planar = planar::PlanarRenderer::open_headless(false, 96, 64).expect("planar open_headless");
        let rep: Value = serde_json::from_str(&planar.report()).unwrap();
        assert_eq!(rep["device"]["headless"], true);

        let pack = planar_ui_package();
        planar.interface_load(&pack).expect("interface_load");
        planar
            .interface_frame(r#"{"model":{},"viewport":{"size":[96,64]},"timeMs":0}"#)
            .expect("interface_frame");
        planar.request_capture();
        assert!(planar.draw(&game, r#"{"alpha":1.0}"#).expect("planar draw"));
        assert_eq!(planar.occluded_frame_count(), 0);
        let img = planar.take_capture().expect("take_capture").expect("planar image");
        assert_eq!((img.width, img.height), (96, 64));
        assert_eq!(img.rgba.len(), 96 * 64 * 4);
        assert!(img.rgba.chunks_exact(4).any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0));

        planar.resize(128, 80);
        planar
            .interface_frame(r#"{"model":{},"viewport":{"size":[128,80]},"timeMs":16}"#)
            .expect("interface_frame resize");
        planar.request_capture();
        assert!(planar.draw(&game, r#"{"alpha":1.0}"#).expect("planar draw resize"));
        assert_eq!(planar.occluded_frame_count(), 0);
        let resized = planar.take_capture().expect("take_capture").expect("resized planar");
        assert_eq!((resized.width, resized.height), (128, 80));
        assert_eq!(resized.rgba.len(), 128 * 80 * 4);
    }
}
