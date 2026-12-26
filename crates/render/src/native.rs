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

#[path = "connecting.rs"]
mod connecting;
use connecting::Order;
pub use later::Leftover;
pub use connecting::{Connecting, Prepared, Screen, BESIDE};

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
    /// What checks and decodes this page's file, on any thread.
    pub fn page_reader(&self, id: u32) -> Result<crate::PageReader, String> {
        self.steady.world.reader(id)
    }
    /// Take a page that its [`Self::page_reader`] read.
    pub fn install_page(&mut self, page: crate::ReadyPage) -> Result<(), String> {
        let id = page.id();
        self.steady.world.install_ready(&self.queue, page)?;
        self.page_ready(id);
        Ok(())
    }
    /// Finish the fine cloth and hair of the pages so far, for a still.
    pub fn finish_fitting(&mut self) {
        if let Some(v) = &mut self.steady.world.visuals {
            v.finish_fitting();
        }
    }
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
    /// Why the device is gone, for whoever got an error from drawing.
    pub fn loss(&self) -> Option<String> {
        loss(&self.device, &self.fault)
    }
    /// Lose the device, as after a driver reset, to test recovery from it.
    pub fn lose_device(&self) {
        lose(&self.device);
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
        _fixed_products: bool,
        resolve: Option<[u32; 2]>,
        options: Option<String>,
        loading: crate::Loading,
        level: Level,
    ) -> JsResult<Opening> {
        Order::new(game, manifest_text, compact, [width, height], scale, resolve, options, loading, level)
            .open(Some(&|| canvas.clone().into()))?
            .begin_here()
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
        _fixed_products: bool,
        resolve: Option<[u32; 2]>,
        options: Option<String>,
        interface: Option<&[u8]>,
        level: Level,
    ) -> JsResult<Opening> {
        let loading = interface.map_or(crate::Loading::Black, |pack| crate::Loading::Interface(pack.to_vec()));
        Order::new(game, manifest_text, compact, [width, height], scale, resolve, options, loading, level).open(None)?.begin_here()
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
    /// Stage a level package or full scene reload and wait for its validation scopes.
    pub fn prepare_level_now(
        &self,
        game: &Game,
        id: String,
        manifest_text: String,
        base: Vec<u8>,
        coarse: Vec<u8>,
        sky: Vec<u8>,
    ) -> JsResult<PreparedLevel> {
        if id.is_empty() || (game.run.active_level().is_none() && id == game.project.scene.scene) {
            return wait(
                Some(&self.device),
                self.prepare_scene(game, &manifest_text, &base, &coarse, &sky),
            );
        }
        wait(
            Some(&self.device),
            self.prepare_level(game, id, manifest_text, base, coarse, sky),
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
    /// Synchronously replace the scene, including optional coarse materials and
    /// sky, at the current game tick.
    pub fn replace_scene_now(
        &mut self,
        game: &Game,
        manifest_text: &str,
        base: &[u8],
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
                coarse.unwrap_or(&[]),
                sky.unwrap_or(&[]),
            ),
        )
    }
    /// The interface layer that `interface_layer` last drew, as RGBA bytes
    /// whose colour is multiplied by its alpha.
    pub fn interface_pixels_now(&self) -> JsResult<Vec<u8>> {
        wait(Some(&self.device), self.layer_bytes())
    }
    /// The mean of the last two resolved pictures, in linear light.
    #[cfg(test)]
    pub(crate) fn resolved_now(&self) -> Vec<f32> {
        let mut sum = vec![];
        for image in &self.targets.history {
            let row = (image.width * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
            let usage = w::BufferUsages::MAP_READ | w::BufferUsages::COPY_DST;
            let back = crate::gpu::empty(&self.device, "resolved picture", usage, (row * image.height) as usize);
            let mut cmd = self.device.create_command_encoder(&Default::default());
            let layout = w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
            cmd.copy_texture_to_buffer(image.texture.as_image_copy(), w::TexelCopyBufferInfo { buffer: &back, layout }, image.texture.size());
            self.queue.submit([cmd.finish()]);
            back.map_async(w::MapMode::Read, .., |r| r.unwrap());
            self.device.poll(w::PollType::wait_indefinitely()).unwrap();
            let bytes = back.get_mapped_range(..).unwrap();
            let lines = bytes.chunks(row as usize).flat_map(|line| line[..image.width as usize * 8].as_chunks::<2>().0);
            let half = lines.map(|&b| 0.5 * half::f16::from_le_bytes(b).to_f32());
            if sum.is_empty() {
                sum = half.collect();
            } else {
                sum.iter_mut().zip(half).for_each(|(a, b)| *a += b);
            }
        }
        sum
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
    screen: Screen,
    device_ready: f64,
    /// The pipelines and when they were ready.
    programs: Job<(Box<Programs>, f64)>,
    progress: Arc<crate::pipeline_batch::Progress>,
    /// When to say next that the wait is long, by `timestamp`.
    report: f64,
    contents: Job<Box<Contents>>,
}

impl Opening {
    fn new(plan: Plan, recipe: Recipe, source: Source, project: world::Project, loading: crate::Loading) -> JsResult<Self> {
        let (interface, picture) = match loading {
            crate::Loading::Black => (None, None),
            crate::Loading::Interface(pack) => (Some(pack), None),
            crate::Loading::Picture(brand, pack) => (None, Some(crate::loading::Picture::new(brand, pack))),
        };
        let Context { device, queue, config, output_mode, .. } = &plan.context;
        let device_ready = crate::timestamp();
        // The interface's own small pipeline comes first, so that it does not
        // wait behind the large ones. A pack that fails here is loaded again
        // with the finished renderer, which reports why.
        let overlay = interface
            .and_then(|pack| {
                let white = crate::output::shader_white(config.format, config.color_space, output_mode.white());
                let made = || crate::ui::Overlay::create(device, config.format, white, &pack).ok();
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
        let depth = depth.create_view(&Default::default());
        Ok(Self {
            screen: Screen { plan, overlay, picture, depth, presentation: Default::default(), since: device_ready },
            device_ready,
            programs,
            progress,
            report: device_ready + SLOW,
            contents,
        })
    }
    pub fn tier_name(&self) -> &'static str {
        self.screen.plan.choice.tier.name()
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
                crate::journal::say(&format!("Still preparing the shaders after {seconds:.0} s."));
            } else if self.programs.thread.is_finished() {
                crate::journal::say(&format!("Still loading after {seconds:.0} s: the shaders are ready, the level's contents are not."));
            } else {
                crate::journal::say(&format!("Still compiling shaders after {seconds:.0} s: {done} of {all} pipelines are ready. The graphics driver has not returned {}.", self.progress.waiting()));
            }
        }
        age >= SLOW
    }
    /// Why the device stopped working, such as a driver that crashed over a
    /// shader. The compiles still running are then left behind.
    fn fault(&self) -> Option<String> {
        self.screen.plan.context.fault.lock().unwrap().clone()
    }
    pub fn resize(&mut self, width: u32, height: u32, scale: f32, resolve: Option<[u32; 2]>) {
        self.screen.plan.resolve = resolve;
        self.screen.resize(width, height, scale);
    }
    /// Present the loading screen. `Ok(false)` means that the surface was not
    /// available.
    pub fn draw(&mut self, game: &Game, interface: Option<&str>) -> JsResult<bool> {
        self.screen.draw(game, interface, self.progress.share())
    }
    /// Wait for the pipelines and the contents, then create the rest of the
    /// renderer. `Ok(None)` when this backend could not: `Renderer::begin` then
    /// takes the next one, or gives every reason once none is left.
    pub fn finish(self, game: &Game) -> JsResult<Option<Renderer>> {
        Ok(self.conclude(game)?.ok())
    }
    /// As `finish`. When the backend failed, its screen is left to draw while
    /// the next one opens, unless the device failed too.
    pub fn conclude(mut self, game: &Game) -> JsResult<Result<Renderer, Option<Box<Screen>>>> {
        while !self.ready() {
            self.slow();
            std::thread::sleep(Duration::from_millis(2));
        }
        let context = &self.screen.plan.context;
        let attempt = crate::backend::Attempt::resumed_with(context.device.adapter_info().backend, context.software);
        let stopped = self.fault().map(|reason| Failure { reason, backend: true });
        let lost = stopped.is_some();
        let Self { screen, device_ready, programs, contents, .. } = self;
        let parts = match stopped {
            Some(failure) => Err(failure),
            // Do not wait for one part when the other has failed.
            None if contents.failed() => contents.join().map(|_| unreachable!("it failed")),
            None => programs.join().and_then(|programs| Ok((programs, contents.join()?))),
        };
        let ((programs, compiled), contents) = match parts {
            Ok(parts) => parts,
            Err(Failure { reason, backend }) => {
                let reason = if backend { attempt.blame(reason) } else { reason };
                crate::backend::finish::<()>(&attempt, Err(reason))?;
                return Ok(Err((!lost).then(|| Box::new(screen))));
            }
        };
        let Screen { plan, overlay, .. } = screen;
        let made = wait(None, plan.finish(game, programs, contents, &attempt)).map(|mut renderer| {
            renderer.overlay = overlay;
            renderer.opened = [device_ready, compiled];
            renderer
        });
        Ok(crate::backend::finish(&attempt, made)?.ok_or(None))
    }
}

/// Whatever fails first on a lost device ends the frame, and that error does
/// not say why. wgpu calls back only when it notices the loss itself, which it
/// does not while it takes the next picture of a window.
fn loss(device: &Device, fault: &Mutex<Option<String>>) -> Option<String> {
    let _ = device.poll(w::PollType::Poll);
    let known = fault.lock().unwrap().clone().filter(|reason| reason.starts_with("device_lost"));
    #[cfg(windows)]
    let known = known.or_else(|| {
        let why = crate::loss::Witness::of(device).reason()?;
        crate::journal::say(&format!("The graphics device is lost: {why}"));
        Some(format!("device_lost: {why}"))
    });
    known
}
/// Direct3D 12 can take the device away by itself, so that everything finds out
/// as after a real loss. Elsewhere wgpu gives it back.
fn lose(device: &Device) {
    #[cfg(windows)]
    if crate::loss::remove(device) {
        return;
    }
    device.destroy();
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
    /// Why the device is gone, for whoever got an error from drawing.
    pub fn loss(&self) -> Option<String> {
        loss(&self.device, &self.fault)
    }
    /// Lose the device, as after a driver reset, to test recovery from it.
    pub fn lose_device(&self) {
        lose(&self.device);
    }
    pub fn open(canvas: impl Into<Canvas> + Clone, compact: bool, width: u32, height: u32) -> JsResult<Self> {
        let flat = crate::backend::open(|attempt| wait(None, planar::Flat::connect(Some(canvas.clone().into()), compact, width, height, attempt)))?;
        Ok(flat.present([width, height]))
    }
    pub fn open_headless(compact: bool, width: u32, height: u32) -> JsResult<Self> {
        let flat = crate::backend::open_headless(|attempt| wait(None, planar::Flat::connect(None, compact, width, height, attempt)))?;
        Ok(flat.present([width, height]))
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
#[path = "corner_tests.rs"]
mod corner_tests;

#[cfg(all(test, windows))]
#[path = "opening_tests.rs"]
mod opening_tests;

#[cfg(test)]
mod headless_tests {
    use super::*;

    pub(super) fn test_scene() -> (Game, String, Vec<u8>) {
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

    #[cfg(feature = "portable-ui")]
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
                .replace_scene_now(&game, &manifest_text, &base, None, None)
                .expect("replace_scene_now"),
        )
        .unwrap();
        assert_eq!(scene_reply["modelGeneration"], 3);

        // Full level preparation + commit_level keeps device alive.
        let prepared = renderer
            .prepare_level_now(&game, String::new(), manifest_text.clone(), base.clone(), vec![], vec![])
            .expect("prepare_level_now");
        renderer.commit_level(&game, prepared).expect("commit_level");
        renderer.request_capture();
        assert!(renderer.draw(&game, draw_opts).expect("draw after commit_level"));
        assert_eq!(renderer.occluded_frame_count(), 0);
        let after_commit = renderer.take_capture().expect("take_capture").expect("image");
        assert_eq!((after_commit.width, after_commit.height), (192, 128));
        assert_eq!(after_commit.rgba.len(), 192 * 128 * 4);
    }

    /// Timestamps between the passes change nothing in the picture, and name what has no timer.
    #[test]
    fn measuring_all_work_keeps_the_picture() {
        let (game, manifest, base) = test_scene();
        let [plain, measured] = [false, true].map(|on| {
            let level = Level { base: base.clone(), coarse: None };
            let mut r = Renderer::open_headless(&game, &manifest, false, 128, 96, 1.0, false, None, None, None, level).unwrap();
            let able = r.device.features().contains(w::Features::TIMESTAMP_QUERY | w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
            assert_eq!(on && r.measure_gpu(on), on && able);
            // Times arrive after 32 frames.
            for n in 0..40 {
                if n == 39 {
                    r.request_capture();
                }
                assert!(r.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).unwrap());
            }
            let image = r.take_capture().unwrap().unwrap().rgba;
            r.device.poll(w::PollType::wait_indefinitely()).unwrap();
            (image, r.gpu_parts(), on && able)
        });
        assert!(plain.0 == measured.0, "the picture changed");
        assert!(plain.1.iter().all(|row| !row.whole));
        let (_, rows, true) = measured else { return };
        assert_eq!(rows.len(), 32);
        for row in rows {
            let has = |name| row.parts.iter().any(|p| p.name.to_string() == name);
            assert!(row.whole && ["culling", "giUpdate", "forward", "atmosphere", "transfer"].into_iter().all(has), "{row:?}");
            let sum = row.parts.iter().map(|p| p.ms).sum::<f32>() + row.unnamed;
            assert!((sum - row.span - row.ahead).abs() < 0.01 && row.unnamed < row.span * 0.5, "{row:?}");
        }
    }

    /// A screen that shows a camera is drawn on its own in the middle of the frame, and the
    /// structures for rays are built before it. Both have to appear, each on its side of the start.
    #[test]
    fn screens_and_ray_structures_have_their_own_time() {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "screen", "name": "Screen", "components": {
                "Transform": {"translation": [0, 3, 6]}, "RenderTarget": {"target": [0, 0, 0], "fov": 50, "size": [256, 256]}
            }
        })).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let mut r = Renderer::open_headless(&game, &manifest, false, 128, 96, 1.0, false, None, None, None, Level { base, coarse: None }).unwrap();
        if !r.measure_gpu(true) {
            println!("this graphics card cannot time work between passes");
            return;
        }
        for _ in 0..32 {
            assert!(r.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).unwrap());
        }
        r.device.poll(w::PollType::wait_indefinitely()).unwrap();
        let rows = r.gpu_parts();
        assert_eq!(rows.len(), 32);
        let time = |row: &crate::gpu_parts::Row, name: &str| row.parts.iter().filter(|p| p.name.to_string() == name).map(|p| p.ms).sum::<f32>();
        let sums = ["sceneViews", "rayStructures", "forward"].map(|name| rows.iter().map(|row| time(row, name)).sum::<f32>());
        println!("ms in 32 frames: views in the scene {:.2}, structures for rays {:.2}, forward {:.2}", sums[0], sums[1], sums[2]);
        assert!(rows.iter().any(|row| time(row, "sceneViews") > 0.01), "{:?}", rows.last());
        if crate::ray_query::enabled(&r.device) {
            assert!(rows.iter().any(|row| time(row, "rayStructures") > 0.), "{:?}", rows[0]);
        }
        for row in &rows {
            let sum = |ahead: bool| row.parts.iter().filter(|p| (p.name.to_string() == "rayStructures") == ahead).map(|p| p.ms).sum::<f32>();
            assert!((sum(true) - row.ahead).abs() < 0.001 && (sum(false) + row.unnamed - row.span).abs() < 0.01, "{row:?}");
            assert!(row.parts.iter().all(|p| p.name.to_string() == "rayStructures" || p.at >= 0. && p.at + p.ms < row.span + 0.01), "{row:?}");
        }
    }

    /// The mean light from the probes on the side of a closed hull.
    /// The hull is turned, so the box of its only bone reaches metres past it,
    /// and no probe near its middle can move out of that box. `lamp` puts a bright panel
    /// into the hull, where nobody sees it.
    fn light_on_a_rigged_hull(gi: bool, lamp: bool) -> Vec3 {
        let (game, manifest, _) = test_scene();
        let mut stream = art::visual::Stream::default();
        // Two smaller shells stand for the parts in it, which make its box count as solid.
        let middle = vec3(0., 5., 0.);
        for size in [1., 0.9, 0.8] {
            let tips = [Vec3::X * 8., Vec3::Z * 12., Vec3::X * -8., Vec3::Z * -12.].map(|v| middle + v * size);
            for k in 0..4 {
                for tip in [middle + Vec3::Y * 5. * size, middle - Vec3::Y * 4.8 * size] {
                    let (mut a, mut b) = (tips[k], tips[(k + 1) % 4]);
                    let mut n = (b - a).cross(tip - a).normalize();
                    if n.dot(a - middle) < 0. {
                        std::mem::swap(&mut a, &mut b);
                        n = -n;
                    }
                    for p in [a, b, tip] {
                        stream.indices.push(stream.vertices.len() as u32);
                        stream.vertices.push(art::visual::ModelVertex::new(p, n, Vec2::ZERO));
                    }
                }
            }
        }
        let mut piece = art::visual::Piece::measure(&stream, 0).unwrap();
        piece.skin = Some(0);
        piece.material.color = [0.5, 0.5, 0.5, 1.];
        let mut pieces = vec![piece];
        if lamp {
            let first = stream.indices.len();
            for p in [vec3(0., 4., -2.), vec3(0., 4., 2.), vec3(0., 6., 0.)] {
                stream.indices.push(stream.vertices.len() as u32);
                stream.vertices.push(art::visual::ModelVertex::new(p, Vec3::X, Vec2::ZERO));
            }
            let mut panel = art::visual::Piece::measure(&stream, first).unwrap();
            panel.skin = Some(0);
            panel.material.glow = [0., 60., 0.];
            pieces.push(panel);
        }
        let mut manifest: Manifest = world::parse_json(&manifest).unwrap();
        let model = &mut manifest.visuals.models[0];
        model.pieces = pieces;
        model.rig.nodes = vec![art::visual::Node::default()];
        model.rig.skins = vec![art::visual::Skin { joints: vec![0], inverse: vec![Mat4::IDENTITY.to_cols_array()] }];
        let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
        manifest.pages = vec![page];
        let mut project = game.project.clone();
        let hull = project.scene.entities.iter_mut().find(|e| e.id == "pillar").unwrap();
        hull.components.transform.rotation = Quat::from_rotation_y(0.6).to_array();
        hull.components.visual = Some(serde_json::from_value(json!({"kind": "model", "asset": "pillar", "gi": gi})).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let manifest = serde_json::to_string(&manifest).unwrap();
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        for _ in 0..24 {
            assert!(renderer.draw(&game, r#"{"eye":[30,7,0],"target":[0,5.4,0],"fov":20}"#).expect("draw"));
        }
        let frame = renderer.diagnostic_frame_now(&game, r#"{"passes":["indirect"]}"#).expect("diagnostic_frame_now");
        let light: &[u8] = &frame.buffers["indirect"];
        // Sixteen pixels in the middle of the picture, all on the hull.
        let pixel = |x: usize, y: usize| {
            let at = (y * 64 + x) * 8;
            let part = |k: usize| half::f16::from_le_bytes([light[at + 2 * k], light[at + 2 * k + 1]]).to_f32();
            vec3(part(0), part(1), part(2))
        };
        (0..16).map(|i| pixel(30 + i % 4, 22 + i / 4)).sum::<Vec3>() / 16.
    }

    #[test]
    fn a_large_rigged_model_keeps_the_light_around_it() {
        let open = light_on_a_rigged_hull(false, false);
        assert!(open.min_element() > 0.01, "nothing to compare with: {open}");
        let hull = light_on_a_rigged_hull(true, false);
        assert!(hull.cmpgt(0.8 * open).all() && hull.cmplt(1.25 * open).all(), "{hull} beside {open} without the hull's own box");
        let lamp = light_on_a_rigged_hull(true, true);
        assert!((lamp - hull).abs().cmplt(0.05 * hull).all(), "{lamp} with a lamp inside the hull, {hull} without");
    }

    #[test]
    fn a_world_with_its_first_tiles_draws_on_while_their_pipelines_compile() {
        let (game, manifest, base) = test_scene();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        // As in a window. A picture that nobody follows up waits instead.
        renderer.exact = false;
        let look = |renderer: &mut Renderer| {
            renderer.request_capture();
            assert!(renderer.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
            renderer.take_capture().expect("take_capture").expect("image").rgba
        };
        for _ in 0..4 {
            look(&mut renderer);
        }
        assert!(renderer.outgrown().is_none());
        // As a level that is committed to a running game leaves it.
        let layers = [art::material::Layer { slot: 0, id: "stone".into(), virtual_edge: Some(4096), ..Default::default() }];
        renderer.steady.materials = crate::materials::Materials::new(&renderer.device, &layers, false, &renderer.render_budgets).unwrap();
        renderer.rebind_kinds();
        let module = renderer.program.lighting.clone();
        let mut before = look(&mut renderer);
        let start = std::time::Instant::now();
        let mut frames = 0;
        while renderer.outgrown().is_some() {
            assert!(renderer.program.lighting == module && !renderer.program.signals.feedback);
            assert!(start.elapsed().as_secs() < 240, "the wider group never came");
            before = look(&mut renderer);
            frames += 1;
        }
        assert!(frames > 0, "a frame waited for the pipelines");
        assert!(renderer.program.signals.feedback && renderer.program.lighting != module);
        assert!(renderer.targets.signals.feedback.is_some() && renderer.generation > 4, "the history of the running game stays");
        // No tile has arrived, so the picture is the same.
        for _ in 0..2 {
            let after = look(&mut renderer);
            let off: u32 = before.iter().zip(&after).map(|(a, b)| u32::from(a.abs_diff(*b))).sum();
            assert!(off < 2 * before.len() as u32, "mean difference {}", off as f32 / before.len() as f32);
        }
        assert_eq!(renderer.occluded_frame_count(), 0);
    }

    #[test]
    fn streamed_ground_is_lit_by_lamps_once_their_pipelines_are_there() {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        project.game.play = Some(serde_json::from_value(json!({"levels": {
            "version": 1, "initial": "start", "shared": ["camera", "pillar"], "scenes": {"start": {}}, "references": ["pillar"],
            "cells": {"size": 32, "origins": {"start": [0, 0, 0]}, "focus": "pillar", "terrain": {"segments": 8},
                "stream": {"extent": {"min": [-2, 0, -2], "max": [2, 0, 2]}, "assign": true}}
        }})).unwrap());
        // The only lamp is in a cell.
        project.scene.entities.push(serde_json::from_value(json!({"id": "lamp", "name": "Lamp", "components": {
            "Transform": {"translation": [3, 3, 0]}, "Light": {"color": "#ffffff", "lumens": 200000, "radius": 20, "shadow": "map"}
        }})).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        let look = |renderer: &mut Renderer| {
            renderer.request_capture();
            assert!(renderer.draw(&game, r#"{"eye":[0,6,9],"target":[0,0,0],"fov":60}"#).expect("draw"));
            let rgba = renderer.take_capture().expect("take_capture").expect("image").rgba;
            rgba.iter().map(|&v| f64::from(v)).sum::<f64>() / rgba.len() as f64
        };
        for x in -2..=2 {
            for z in -2..=2 {
                let pack = json!({"cell": [x, 0, z], "name": format!("c{x}_0_{z}"), "size": 32, "segments": 8, "heights": vec![0; 81], "entities": 0});
                renderer.cell_data(&pack.to_string()).expect("cell_data");
            }
        }
        assert!(renderer.program.ground.is_some(), "a streamed world has its ground from the first frame");
        assert!(renderer.program.lit_ground.is_some(), "and one that opens with lamps their light on it");
        // A lamp that comes later: a picture that nobody follows up waits.
        renderer.program.lit_ground = None;
        look(&mut renderer);
        let lit = look(&mut renderer);
        let casters = renderer.steady.world.visuals.as_ref().map_or(0, |v| v.shadow_keys().len());
        assert!(renderer.steady.local.plan.views > 0 && casters > 0, "the lamp has no shadow map, or nothing in it");
        // A game in a window goes on, with unlit ground at first.
        renderer.exact = false;
        renderer.program.lit_ground = None;
        renderer.later = None;
        let dark = look(&mut renderer);
        assert!(lit > dark + 5., "{lit} is lit and {dark} is not");
        let start = std::time::Instant::now();
        let until = |renderer: &mut Renderer, done: fn(&Renderer) -> bool| {
            while !done(renderer) {
                assert!(start.elapsed().as_secs() < 240, "the pipelines never came");
                look(renderer);
            }
            look(renderer)
        };
        let again = until(&mut renderer, |r| r.ground_lamps().is_some());
        assert!(again > (dark + lit) / 2., "{again} between {dark} and {lit}");
        // The first tiles bring another attachment, which the ground follows.
        let layers = [art::material::Layer { slot: 0, id: "stone".into(), virtual_edge: Some(4096), ..Default::default() }];
        renderer.steady.materials = crate::materials::Materials::new(&renderer.device, &layers, false, &renderer.render_budgets).unwrap();
        renderer.rebind_kinds();
        until(&mut renderer, |r| r.outgrown().is_none());
        let again = until(&mut renderer, |r| r.ground_lamps().is_some());
        assert!(again > (dark + lit) / 2., "{again} between {dark} and {lit}");
        assert_eq!(renderer.occluded_frame_count(), 0);
    }

    #[test]
    fn another_place_in_a_streamed_world_looks_as_if_the_game_had_opened_there() {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        project.game.play = Some(serde_json::from_value(json!({"levels": {
            "version": 1, "initial": "start", "shared": ["camera", "pillar"], "scenes": {"start": {}, "east": {}}, "references": ["pillar"],
            "cells": {"size": 32, "origins": {"start": [0, 0, 0], "east": [8, 0, 0]}, "focus": "pillar", "terrain": {"segments": 8},
                "stream": {"extent": {"min": [-2, 0, -2], "max": [10, 0, 2]}, "assign": true}}
        }})).unwrap());
        // A lamp on the left in the west, and one on the right in the east.
        for (id, x) in [("west", -3), ("east", 8 * 32 + 3)] {
            project.scene.entities.push(serde_json::from_value(json!({"id": id, "name": id, "components": {
                "Transform": {"translation": [x, 3, 0]}, "Light": {"color": "#ffffff", "lumens": 200000, "radius": 20, "shadow": "map"}
            }})).unwrap());
        }
        let source = r#"return {step(f){return f.tick===2?{level:{to:"east"}}:{}}}"#;
        project.scripts.insert(project.game.rules.clone(), source.into());
        let code = world::cook_rules(source).unwrap();
        let mut game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let open = |game: &Game| {
            let level = Level { base: base.clone(), coarse: None };
            let mut renderer = Renderer::open_headless(game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
            // As in a window. A still would build the world anew.
            renderer.exact = false;
            for (x, z) in (-2..=10).flat_map(|x| (-2..=2).map(move |z| (x, z))) {
                let pack = json!({"cell": [x, 0, z], "name": format!("c{x}_0_{z}"), "size": 32, "segments": 8, "heights": vec![0; 81], "entities": 0});
                renderer.cell_data(&pack.to_string()).expect("cell_data");
            }
            renderer
        };
        let look = |renderer: &mut Renderer, game: &Game| {
            for _ in 0..40 {
                assert!(renderer.draw(game, r#"{"eye":[0,6,9],"target":[0,0,0],"fov":60}"#).expect("draw"));
            }
            renderer.request_capture();
            assert!(renderer.draw(game, r#"{"eye":[0,6,9],"target":[0,0,0],"fov":60}"#).expect("draw"));
            renderer.take_capture().expect("take_capture").expect("image").rgba
        };
        let apart = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64;
        let mut renderer = open(&game);
        let west = look(&mut renderer, &game);
        game.advance(3).unwrap();
        let next = renderer.prepare_level_now(&game, "east".into(), manifest.clone(), base.clone(), vec![], vec![]).expect("prepare");
        game.advance(1).unwrap();
        assert_eq!(game.run.active_level().unwrap().id, "east");
        assert!(renderer.commit_level(&game, next).expect("commit"), "the world was built again");
        let east = look(&mut renderer, &game);
        let fresh = look(&mut open(&game), &game);
        assert!(apart(&west, &east) > 4., "the places look alike");
        assert!(apart(&fresh, &east) < 1., "{} apart from a game that opened there", apart(&fresh, &east));
        assert_eq!(renderer.occluded_frame_count(), 0);
    }

    #[test]
    fn a_far_shot_has_its_ground_at_the_cut_and_the_game_keeps_its_own() {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        let shot = |id: &str, range: [u32; 2], x: i32| json!({"id": id, "range": range, "tracks": {"eye": [x, 6, 9], "target": [x, 0, 0], "fov": 60}});
        // The second shot is 70 cells away, where no page is in reach of the first.
        project.game.play = Some(serde_json::from_value(json!({
            "levels": {
                "version": 1, "initial": "start", "shared": ["camera", "pillar"], "scenes": {"start": {}}, "references": ["pillar"],
                "cells": {"size": 32, "origins": {"start": [0, 0, 0]}, "focus": "pillar", "terrain": {"segments": 8},
                    "stream": {"extent": {"min": [-2, 0, -1], "max": [90, 0, 1]}, "assign": true, "far": {"cells": 16, "standins": 64}}}},
            "sequences": {"trip": {"version": 1, "fps": [60, 1], "shots": [shot("home", [0, 260], 0), shot("away", [260, 330], 70 * 32)]}}
        })).unwrap());
        for (id, x) in [("near", 3), ("far", 70 * 32 + 3)] {
            project.scene.entities.push(serde_json::from_value(json!({"id": id, "name": id, "components": {
                "Transform": {"translation": [x, 3, 0]}, "Light": {"color": "#ffffff", "lumens": 200000, "radius": 20}
            }})).unwrap());
        }
        let source = r#"return {step(f){return f.tick===1?{sequence:{play:"trip"}}:{}}}"#;
        project.scripts.insert(project.game.rules.clone(), source.into());
        let code = world::cook_rules(source).unwrap();
        let mut game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        renderer.exact = false;
        let world = game.run.stream_region().unwrap().world.clone();
        let mut asked = std::collections::BTreeMap::new();
        // The tick after the command shows frame 0.
        let (cut, end) = (2 + 260, 2 + 330);
        for tick in 1..end + 5 {
            game.advance(1).unwrap();
            assert_eq!(game.run.state.tick, tick);
            let x = if (cut..end).contains(&tick) { 70 * 32 } else { 0 };
            assert!(renderer.draw(&game, &json!({"eye": [x, 6, 9], "target": [x, 0, 0], "fov": 60, "live": true}).to_string()).expect("draw"));
            let wants: Value = serde_json::from_str(&renderer.cell_wants(&game)).unwrap();
            let names = |field: &str| wants[field].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect::<Vec<_>>();
            if [cut, end].contains(&tick) {
                assert_eq!(names("pages"), [""; 0], "at tick {tick}");
                assert_eq!(names("cells"), [""; 0], "at tick {tick}");
                assert_eq!(renderer.cells.unknown(), 0, "at tick {tick}");
            }
            for (x, z) in (-1..=5).flat_map(|x| (-1..=0).map(move |z| (x, z))) {
                if names("pages").contains(&format!("stream/pages/p{x}_0_{z}.json")) {
                    asked.entry(x).or_insert(tick);
                    let page = world::levels::stream::far::page(&world, [x, z], 0).unwrap();
                    renderer.cell_data(&page.to_string()).expect("page");
                }
            }
            for (x, z) in (-2..=90).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
                if names("cells").contains(&format!("stream/cells/c{x}_0_{z}.json")) {
                    let pack = json!({"cell": [x, 0, z], "name": format!("c{x}_0_{z}"), "size": 32, "segments": 8, "heights": vec![0; 81], "entities": 0});
                    renderer.cell_data(&pack.to_string()).expect("cell");
                }
            }
            if tick == 1 { println!("{wants}"); }
        }
        println!("{asked:?}");
        assert!(asked[&0] == 1 && !asked.contains_key(&2), "{asked:?}");
        assert!((cut - 185..cut - 170).contains(&asked[&4]), "{asked:?}");
    }

    #[test]
    fn every_actor_of_a_crowd_keeps_its_own_material_values() {
        const CROWD: usize = 200;
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        // Sixteen rows an actor. Blue is what a material shows without values of its own.
        let pads = (0..15).map(|i| format!(r#""pad{i}": {{"kind": "vec4", "default": [0, 0, 0, 0]}}"#)).collect::<Vec<_>>().join(", ");
        project.materials.insert("flag".into(), serde_json::from_str(&format!(
            r##"{{"params": {{{pads}, "tint": {{"kind": "color", "default": "#0000ff"}}}}, "unlit": true,
               "surface": "var o = oe_surface(p); o.base = vec3f(0.0); o.emission = params.tint + params.pad0.yzw; return o;"}}"##)).unwrap());
        let mut entities = serde_json::to_value(&project.scene.entities[..1]).unwrap();
        let mut manifest: Manifest = world::parse_json(&manifest).unwrap();
        manifest.visuals.slots = vec![0; CROWD];
        for i in 0..CROWD {
            // The later ones stand in front.
            entities.as_array_mut().unwrap().push(json!({"id": format!("a{i:03}"), "name": "One of many", "components": {
                "Transform": {"translation": [0, 0, i as f32 * 0.01]}, "Driver": {}, "Visual": {"kind": "model", "asset": "pillar", "material": "flag"}}}));
            manifest.labels.insert(2001 + i as u32, format!("a{i:03}"));
        }
        project.scene.entities = serde_json::from_value(entities).unwrap();
        // From the second tick on each has values of its own, and the last one is green.
        let rules = format!(r##"return {{step(f){{const actors={{}};if(f.tick>1)for(let i=0;i<{CROWD};i++)
            actors['a'+String(i).padStart(3,'0')]={{materials:{{'*':{{params:{{pad0:[i+1,0,0,0],tint:i==={CROWD}-1?'#00ff00':'#ff0000'}}}}}}}};
            return {{actors,state:{{t:f.tick}}}}}}}}"##);
        project.scripts.insert(project.game.rules.clone(), rules.clone());
        let mut game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(&rules).unwrap()).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &serde_json::to_string(&manifest).unwrap(), false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        let mut middle = |game: &Game| {
            let look = r#"{"eye":[0,1.2,7],"target":[0,1.2,0],"fov":30}"#;
            for _ in 0..3 {
                assert!(renderer.draw(game, look).expect("draw"));
            }
            renderer.request_capture();
            assert!(renderer.draw(game, look).expect("draw"));
            let at = (24 * 64 + 32) * 4;
            let rgb: [u8; 3] = renderer.take_capture().unwrap().unwrap().rgba[at..at + 3].try_into().unwrap();
            (rgb, renderer.steady.custom_materials.buffer.size())
        };
        game.advance(1).unwrap();
        let ([r, g, b], small) = middle(&game);
        assert!(b > 150 && r < 90 && g < 90, "without values of its own: {:?}", [r, g, b]);
        game.advance(2).unwrap();
        let ([r, g, b], large) = middle(&game);
        assert!(g > 150 && r < 90 && b < 90, "the last of the crowd is green: {:?}", [r, g, b]);
        assert!(large > small, "{CROWD} actors with 16 rows each need more than the {small} bytes at the start");
    }

    /// Boxes and planes of one colour each, by their quads and normals, on
    /// streamed ground. Answers with the light of the picture and a function
    /// from a place on the ground to its red, green and blue.
    fn on_streamed_ground(name: &str, environment: Value, look: Value, solids: &[([f32; 3], Vec<([Vec3; 4], Vec3)>)]) -> impl Fn(f32, f32) -> Vec3 + use<> {
        const SIZE: [u32; 2] = [200, 150];
        let (game, manifest, _) = test_scene();
        let mut stream = art::visual::Stream::default();
        let pieces = solids.iter().map(|([r, g, b], quads)| {
            let first = stream.indices.len();
            for (corners, n) in quads {
                let v = stream.vertices.len() as u32;
                stream.vertices.extend(corners.map(|p| art::visual::ModelVertex::new(p, *n, Vec2::ZERO)));
                stream.indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
            }
            let mut piece = art::visual::Piece::measure(&stream, first).unwrap();
            piece.material = art::visual::Finish { color: [*r, *g, *b, 1.], roughness: 0.9, ..Default::default() };
            piece
        }).collect::<Vec<_>>();
        let mut manifest: Manifest = world::parse_json(&manifest).unwrap();
        manifest.visuals.models[0].pieces = pieces;
        let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
        manifest.pages = vec![page];
        let mut project = game.project.clone();
        project.game.environment = serde_json::from_value(environment).unwrap();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        project.game.play = Some(serde_json::from_value(json!({"levels": {
            "version": 1, "initial": "start", "shared": ["camera", "pillar"], "scenes": {"start": {}}, "references": ["pillar"],
            "cells": {"size": 32, "origins": {"start": [0, 0, 0]}, "focus": "pillar", "terrain": {"segments": 8, "relief": 0, "ridges": 0},
                "stream": {"extent": {"min": [-2, 0, -2], "max": [2, 0, 2]}, "assign": true}}
        }})).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let manifest = serde_json::to_string(&manifest).unwrap();
        let mut renderer = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1.0, false, None, None, None, level).expect("open_headless");
        for x in -2..=2 {
            for z in -2..=2 {
                let pack = json!({"cell": [x, 0, z], "name": format!("c{x}_0_{z}"), "size": 32, "segments": 8, "heights": vec![0; 81], "entities": 0});
                renderer.cell_data(&pack.to_string()).expect("cell_data");
            }
        }
        let look = look.to_string();
        for _ in 0..90 {
            assert!(renderer.draw(&game, &look).expect("draw"));
        }
        renderer.request_capture();
        assert!(renderer.draw(&game, &look).expect("draw"));
        let picture = renderer.take_capture().unwrap().unwrap();
        // Set this to a folder to look at what the test sees.
        if let Ok(dir) = std::env::var("GROUND_PICTURES") {
            let mut out = format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).into_bytes();
            out.extend(picture.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(format!("{dir}/{name}.ppm"), out).unwrap();
        }
        let light = renderer.resolved_now();
        let clip = renderer.frame.clip;
        move |x, z| {
            let p = clip * vec3(x, 0.01, z).extend(1.);
            let at = [(p.x / p.w * 0.5 + 0.5) * SIZE[0] as f32, (0.5 - p.y / p.w * 0.5) * SIZE[1] as f32].map(|v| v as usize);
            let k = (at[1] * SIZE[0] as usize + at[0]) * 4;
            vec3(light[k], light[k + 1], light[k + 2])
        }
    }

    /// How bright the shadow of a wall is beside the sunlight, on a slab that
    /// is an ordinary model and on streamed ground. The colours cancel out.
    fn shade_on_streamed_ground(name: &str, environment: Value) -> [f32; 2] {
        let grey = [0.3; 3];
        let wall = (grey, vec![([vec3(-9., 0., 0.), vec3(9., 0., 0.), vec3(9., 3., 0.), vec3(-9., 3., 0.)], Vec3::Z)]);
        let slab = (grey, vec![([vec3(-9., 0.02, 12.), vec3(0., 0.02, 12.), vec3(0., 0.02, 0.), vec3(-9., 0.02, 0.)], Vec3::Y)]);
        let light = on_streamed_ground(name, environment, json!({"eye": [0, 14, 5], "target": [0, 0, 4.99], "fov": 50}), &[wall, slab]);
        // The mean of a patch two metres long and one wide.
        let patch = |x: f32, z: f32| (0..63).map(|i| light(x - 1. + (i % 9) as f32 / 4., z - 0.5 + (i / 9) as f32 / 6.).element_sum()).sum::<f32>() / 189.;
        [-3f32, 3.].map(|x| patch(x, 1.2) / patch(x, 8.))
    }

    #[test]
    fn a_figure_far_away_does_not_tint_the_streamed_ground_around_it() {
        // The camera looks at a place 60 m away, so the widest probes light the
        // ground here, and one of them stands where the figure does.
        let ground = |name, color| {
            let turn = |k: usize| Quat::from_rotation_y(k as f32 * std::f32::consts::FRAC_PI_2);
            let side = [vec3(-0.4, 0., 0.4), vec3(0.4, 0., 0.4), vec3(0.4, 2., 0.4), vec3(-0.4, 2., 0.4)];
            let mut quads = (0..4).map(|k| (side.map(|p| turn(k) * p), turn(k) * Vec3::Z)).collect::<Vec<_>>();
            quads.push(([vec3(-0.4, 2., 0.4), vec3(0.4, 2., 0.4), vec3(0.4, 2., -0.4), vec3(-0.4, 2., -0.4)], Vec3::Y));
            quads.push(([vec3(-0.4, 0., -0.4), vec3(0.4, 0., -0.4), vec3(0.4, 0., 0.4), vec3(-0.4, 0., 0.4)], Vec3::NEG_Y));
            let light = on_streamed_ground(name, json!({"sun": [0.7, 0.5, 0.5]}), json!({"eye": [76, 14, 0], "target": [60, 8, 0], "fov": 40}), &[(color, quads)]);
            (0..60).map(|i| light(3. + (i % 10) as f32 * 0.4, 1.5 + (i / 10) as f32 * 0.5)).sum::<Vec3>() / 60.
        };
        let [red, grey] = [("red", [0.8, 0.05, 0.05]), ("grey", [0.3; 3])].map(|(name, color)| ground(name, color));
        let tint = red.x / red.y / (grey.x / grey.y);
        assert!((tint - 1.).abs() < 0.01, "red over green is {tint} times what a grey figure leaves: {red} and {grey}");
    }

    #[test]
    fn streamed_ground_takes_the_light_of_the_sky_that_models_take() {
        // The default sky, one without clouds and one of a single colour.
        let sun = json!([0.2, 0.8, -0.55]);
        for (name, environment) in [
            ("default", json!({"sun": sun})),
            ("clear", json!({"sun": sun, "clouds": 0})),
            ("even", json!({"sun": sun, "clouds": 0, "sky": {"tint": "#8090a0", "brightness": 1, "ambient": 1}})),
        ] {
            let [slab, ground] = shade_on_streamed_ground(name, environment);
            assert!(slab > 0.02 && slab < 0.8, "{name}: no shadow on the slab to compare with: {slab}");
            assert!((ground / slab - 1.).abs() < 0.2, "{name}: the shadow keeps {ground} of the light on streamed ground and {slab} on a model");
        }
    }

    #[test]
    fn what_the_next_level_needs_compiles_while_this_one_runs() {
        let (game, manifest, base) = test_scene();
        let level = Level { base: base.clone(), coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        renderer.exact = false;
        let look = |renderer: &mut Renderer, game: &Game| {
            renderer.request_capture();
            assert!(renderer.draw(game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
            renderer.take_capture().expect("take_capture").expect("image").rgba
        };
        for _ in 0..4 {
            look(&mut renderer, &game);
        }
        // A level with a camera that draws into a texture, and fine maps that
        // can also come later.
        let mut project = game.project.clone();
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "screen", "name": "Screen", "components": {
                "Transform": {"translation": [0, 3, 6]}, "RenderTarget": {"target": [0, 0, 0], "fov": 50, "size": [64, 64]}
            }
        })).unwrap());
        let mut next: Manifest = world::parse_json(&manifest).unwrap();
        next.materials = vec![art::material::Layer { slot: 0, id: "stone".into(), detail_edge: Some(1024), ..Default::default() }];
        let waits = renderer.expect(&next, &project, false);
        assert!(renderer.compiling(waits), "the level would begin without a picture");
        let (module, start) = (renderer.program.lighting.clone(), std::time::Instant::now());
        let mut before = look(&mut renderer, &game);
        while renderer.compiling(waits) {
            assert!(renderer.program.lighting == module, "a frame waited for the pipelines");
            assert!(start.elapsed().as_secs() < 240, "the wider group never came");
            before = look(&mut renderer, &game);
        }
        let p = &renderer.program;
        assert!(p.rtt && p.detail && p.lighting != module);
        // This level goes on as it was.
        let after = look(&mut renderer, &game);
        let off: u32 = before.iter().zip(&after).map(|(a, b)| u32::from(a.abs_diff(*b))).sum();
        assert!(off < 2 * before.len() as u32, "mean difference {}", off as f32 / before.len() as f32);
        // The next one begins without another module.
        let module = renderer.program.lighting.clone();
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let other = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        renderer.replace_scene_now(&other, &manifest, &base, None, None).expect("replace_scene_now");
        look(&mut renderer, &other);
        assert!(renderer.program.lighting == module && renderer.steady.rtt.has_targets());
        // And one without it.
        renderer.replace_scene_now(&game, &manifest, &base, None, None).expect("replace_scene_now");
        look(&mut renderer, &game);
        assert!(renderer.program.lighting == module && !renderer.steady.rtt.has_targets());
    }

    /// Skin alone never compiles the program of hair. A level with hair waits
    /// for it, even when the thread for the others has long finished.
    #[test]
    fn a_game_compiles_the_program_of_hair_for_a_level_that_has_some() {
        let (game, manifest, base) = test_scene();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        renderer.exact = false;
        renderer.possible = later::possible(&game.project, Kinds::default(), true, false);
        assert!(renderer.possible.has(Kind::Living) && !renderer.possible.has(Kind::Hair) && !renderer.possible.has(Kind::Coat));
        let one_world = |opening, coats| later::possible(&game.project, opening, false, coats).shared(Kinds::MODELS).without(Kinds::one(Kind::ViewmodelBlend));
        assert_eq!(one_world(Kinds::one(Kind::Solid), false), Kinds::one(Kind::Sheer));
        assert_eq!(one_world(Kinds::one(Kind::Living), false), Kinds::one(Kind::Sheer).union(Kinds::one(Kind::Blend)));
        assert!(one_world(Kinds::default(), true).has(Kind::Coat));
        // A thread that made everything it was asked for.
        let held = renderer.program.held();
        let living = Kinds::one(Kind::Living);
        renderer.possible = held.union(living);
        renderer.later = later::Later::start(&renderer.device, &renderer.program, living, Kinds::default());
        let start = std::time::Instant::now();
        let look = |renderer: &mut Renderer| {
            assert!(start.elapsed().as_secs() < 240, "the pipelines never came");
            assert!(renderer.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
        };
        let level = |family: &str| {
            let mut next: Manifest = world::parse_json(&manifest).unwrap();
            next.visuals.models[0].pieces[0].material.shading = Some(serde_json::from_value(json!({"family": family})).unwrap());
            next
        };
        let waits = renderer.expect(&level("skin"), &game.project, false);
        while renderer.compiling(waits) {
            look(&mut renderer);
        }
        assert!(renderer.program.held().has(Kind::Living) && !renderer.possible.has(Kind::Hair));
        let waits = renderer.expect(&level("hair"), &game.project, false);
        assert!(renderer.compiling(waits), "the level would begin without a picture");
        while renderer.compiling(waits) {
            look(&mut renderer);
        }
        assert!(renderer.program.held().has(Kind::Hair));
    }

    /// A frame that needs a pipeline waits for the one in progress and its own,
    /// not for all that the thread was to compile first.
    #[test]
    fn a_pipeline_that_a_frame_needs_comes_before_the_others() {
        let (game, manifest, base) = test_scene();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        let held = renderer.program.held();
        let left = Kinds::MODELS.without(held);
        let last = left.iter().last().unwrap();
        assert!(left.iter().count() > 3, "too few are left to tell: {left:?}");
        renderer.later = later::Later::start(&renderer.device, &renderer.program, left, Kinds::default());
        renderer.admit_kinds(Kinds::one(last)).expect("admit_kinds");
        let new = renderer.program.held().without(held);
        assert!(new.has(last) && new.iter().count() <= 2, "waited for {new:?}");
    }

    /// The thread for the old shader may be deep inside the driver when a scene
    /// brings another one. Frames go on, and the thread for the new one follows.
    #[test]
    fn a_rebuild_does_not_wait_for_the_pipelines_of_the_old_shader() {
        let (game, manifest, base) = test_scene();
        let level = Level { base: base.clone(), coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        renderer.exact = false;
        let look = |renderer: &mut Renderer, game: &Game| assert!(renderer.draw(game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
        look(&mut renderer, &game);
        let every = u32::from(Kinds::ALL.bits());
        assert!(renderer.compiling(every), "nothing is left to compile");
        let (end, held) = std::sync::mpsc::channel::<()>();
        let (inside, gone) = std::sync::mpsc::channel::<()>();
        renderer.later = Some(later::Later::slow(&renderer.program, move || {
            let _inside = inside;
            let _ = held.recv_timeout(std::time::Duration::from_secs(120));
        }));
        let running = || matches!(gone.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        let mut project = game.project.clone();
        project.scene.entities.push(serde_json::from_value(json!({
            "id": "screen", "name": "Screen", "components": {
                "Transform": {"translation": [0, 3, 6]}, "RenderTarget": {"target": [0, 0, 0], "fov": 50, "size": [64, 64]}
            }
        })).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let other = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let old = renderer.program.lighting.clone();
        renderer.replace_scene_now(&other, &manifest, &base, None, None).expect("replace_scene_now");
        for _ in 0..6 {
            look(&mut renderer, &other);
            assert!(running(), "a frame waited for the old thread");
            assert!(renderer.compiling(every));
        }
        assert!(renderer.program.lighting != old);
        let kinds = renderer.program.held();
        end.send(()).unwrap();
        assert!(gone.recv().is_err());
        // Between its end and the next frame, a level still has to wait.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(renderer.compiling(every));
        let start = std::time::Instant::now();
        while renderer.compiling(every) {
            assert!(start.elapsed().as_secs() < 240, "no thread for the new shader");
            look(&mut renderer, &other);
        }
        assert!(!renderer.program.held().without(kinds).is_empty(), "nothing was compiled for the new shader");
    }

    /// The pipelines know camera screens from the start if any level has one.
    #[test]
    fn a_game_knows_the_screens_of_its_other_levels() {
        let (game, manifest, base) = test_scene();
        let opens = |initial: &str| {
            let mut project = game.project.clone();
            project.scene.entities.push(serde_json::from_value(json!({
                "id": "cctv", "name": "Camera", "tags": ["vault"], "components": {
                    "Transform": {"translation": [0, 3, 6]}, "RenderTarget": {"target": [0, 0, 0], "fov": 50, "size": [64, 64]}
                }
            })).unwrap());
            project.game.play.as_mut().unwrap().levels = Some(serde_json::from_value(json!({
                "version": 1, "initial": initial, "shared": ["camera", "pillar"], "scenes": {"hall": {}, "vault": {"tags": ["vault"], "terrain": {"form": "flat"}}}
            })).unwrap());
            let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
            let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
            let level = Level { base: base.clone(), coarse: None };
            let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
            assert!(renderer.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
            let (r, p) = (&renderer.steady, &renderer.program);
            (r.rtt.has_targets(), p.rtt)
        };
        assert_eq!(opens("hall"), (false, true));
        assert_eq!(opens("vault"), (true, true));
    }

    /// Fine maps arrive in a game whose shader does not know them yet.
    #[test]
    fn fine_maps_wait_for_their_shader_in_the_512_array() {
        let (game, manifest, base) = test_scene();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        renderer.exact = false;
        let look = |renderer: &mut Renderer| assert!(renderer.draw(&game, r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#).expect("draw"));
        (0..4).for_each(|_| look(&mut renderer));
        let layers = [art::material::Layer { slot: 0, id: "stone".into(), detail_edge: Some(1024), ..Default::default() }];
        renderer.steady.materials = crate::materials::Materials::new(&renderer.device, &layers, false, &renderer.render_budgets).unwrap();
        renderer.steady.materials.parameters[0] = [1024., 0., 256., 1024.];
        renderer.rebind_kinds();
        look(&mut renderer);
        assert!(!renderer.program.detail && renderer.steady.materials.shown()[0][0] <= 512., "a row that the shader cannot read");
        let start = std::time::Instant::now();
        while !renderer.program.detail {
            assert!(start.elapsed().as_secs() < 240, "the wider group never came");
            look(&mut renderer);
        }
        look(&mut renderer);
        assert_eq!(renderer.steady.materials.shown()[0][0], 1024.);
    }

    /// The colours of flat ground seen from 60 m above, without light. North is up.
    fn ground_from_above(terrain: Value, textures: &[(u32, [u8; 3])]) -> (Vec<[f32; 3]>, crate::lighting::Frame) {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        project.game.environment.vegetation = 0.0;
        project.game.terrain = Some(serde_json::from_value(terrain).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 128, 128, 1.0, false, None, None, None, level).expect("open_headless");
        if !textures.is_empty() {
            let average = |c: [u8; 3]| Some(c.map(|v| (f32::from(v) / 255.).powi(2)));
            let layers: Vec<_> = textures.iter().map(|&(slot, c)| art::material::Layer { slot, id: format!("t{slot}"), average: average(c), ..Default::default() }).collect();
            let mut materials = crate::materials::Materials::new(&renderer.device, &layers, false, &renderer.render_budgets).unwrap();
            textures.iter().for_each(|&(slot, c)| materials.paint(&renderer.queue, slot, c));
            renderer.steady.materials = materials;
            renderer.rebind_kinds();
        }
        for _ in 0..4 {
            assert!(renderer.draw(&game, r#"{"eye":[20,60,0.1],"target":[20,0,0],"fov":50}"#).expect("draw"));
        }
        let shown = renderer.diagnostic_frame_now(&game, r#"{"passes":["albedo"]}"#).unwrap();
        let half = |b: &[u8]| {
            let h = u16::from_le_bytes([b[0], b[1]]);
            let (e, m) = (i32::from(h >> 10 & 31), f32::from(h & 1023));
            if e == 0 { m * 2f32.powi(-24) } else { (1. + m / 1024.) * 2f32.powi(e - 15) }
        };
        (shown.buffers["albedo"].chunks_exact(8).map(|p| [half(p), half(&p[2..]), half(&p[4..])]).collect(), *renderer.frame)
    }
    #[test]
    fn grass_does_not_fray_the_soft_edge_of_a_shadow() {
        let (game, manifest, base) = test_scene();
        let mut project = game.project.clone();
        // The top of the pillar is 2.5 m high and level, and so is the edge of its shadow 2.5 m behind it.
        project.game.environment = serde_json::from_value(json!({"sun": [0.2, 0.6, 0.6], "clouds": 0, "vegetation": 0})).unwrap();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry"})).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 128, 128, 1.0, false, None, None, None, level).expect("open_headless");
        for _ in 0..4 {
            assert!(renderer.draw(&game, r#"{"eye":[-0.8,3,-2.49],"target":[-0.8,0,-2.5],"fov":40,"jitter":false}"#).expect("draw"));
        }
        let half = |b: &[u8]| {
            let h = u16::from_le_bytes([b[0], b[1]]);
            let (e, m) = (i32::from(h >> 10 & 31), f32::from(h & 1023));
            if e == 0 { m * 2f32.powi(-24) } else { (1. + m / 1024.) * 2f32.powi(e - 15) }
        };
        let shown = renderer.diagnostic_frame_now(&game, r#"{"passes":["shadow","normals"]}"#).unwrap();
        let lit = shown.buffers["shadow"].chunks_exact(8).map(half).collect::<Vec<_>>();
        if let Ok(dir) = std::env::var("GROUND_PICTURES") {
            let mut out = b"P5 128 128 255\n".to_vec();
            out.extend(lit.iter().map(|v| (v * 255.) as u8));
            std::fs::write(format!("{dir}/fray.pgm"), out).unwrap();
        }
        // Along a row of the picture the light is the same everywhere.
        let (mut off, mut far, mut n) = (0., 0, 0);
        for row in lit.chunks_exact(128) {
            let mean = row.iter().sum::<f32>() / 128.;
            if (0.05..0.95).contains(&mean) {
                off += row.iter().map(|v| (v - mean).powi(2)).sum::<f32>();
                far += row.iter().filter(|v| (*v - mean).abs() > 0.2).count();
                n += 128;
            }
        }
        let off = (off / n as f32).sqrt();
        println!("{n} pixels at the edge are off by {off}, {far} of them by more than a fifth");
        assert!(n > 128 * 4, "no soft edge in the picture: {n}");
        // The turned samples alone leave 0.05. When the blades tilted them it was 0.09, and 75 pixels stood out.
        assert!(off < 0.065 && far < 8, "the edge is off by {off}, and {far} pixels stand out");
    }
    fn mean(colors: impl Iterator<Item = [f32; 3]>) -> Vec3 {
        let (sum, n) = colors.fold((Vec3::ZERO, 0.), |(s, n), c| (s + Vec3::from_array(c), n + 1.));
        sum / n
    }

    /// Without a path the whole ground had patches of dirt, as if a path were near everywhere.
    #[test]
    fn dirt_lies_along_the_paths_only() {
        let ground = |paths: Value| ground_from_above(json!({"form": "flat", "turf": "#20a020", "trail": "#c02020", "paths": paths}), &[]).0;
        let bare = mean(ground(json!([])).into_iter());
        assert!(bare.x < 0.1 * bare.y, "dirt without a path: {bare}");
        // From west to east through the middle of the picture, 6 m of its 56 m.
        let crossed = ground(json!([{"points": [[-30, 0], [70, 0]], "width": 6}]));
        let rows = |r: std::ops::Range<usize>| mean(r.flat_map(|y| (0..128).map(move |x| y * 128 + x)).map(|i| crossed[i]));
        let (path, side) = (rows(62..66), rows(4..30));
        assert!(path.x > 5. * path.y, "no dirt on the path: {path}");
        assert!(side.x < 0.1 * side.y, "dirt far from the path: {side}");
    }

    #[test]
    fn ground_sends_back_the_colour_it_is_drawn_in() {
        let near = |textures: &[(u32, [u8; 3])]| {
            // The second one has paths 32 m wide every 7 m, so all of it is path.
            let side_by_side = (-4..5).map(|i| json!({"points": [[-300, 7 * i], [300, 7 * i]], "width": 32})).collect::<Vec<_>>();
            let [meadow, path] = [json!([]), json!(side_by_side)].map(|paths| {
                let (colors, frame) = ground_from_above(json!({"form": "flat", "paths": paths}), textures);
                let sent = if paths == json!([]) { frame.land } else { frame.ground_albedo[1] }.truncate();
                let drawn = mean(colors.into_iter());
                assert!((sent / drawn - 1.).abs().max_element() < 0.08, "drawn {drawn}, sent back {sent}, {paths}");
                drawn
            });
            assert!((path / meadow - 1.).abs().max_element() > 0.2, "{path} on the path, {meadow} beside it");
            meadow
        };
        let plain = near(&[]);
        let covered = near(&[(0, [110, 120, 60]), (1, [150, 110, 80]), (7, [170, 140, 90])]);
        assert!(covered.y / covered.x < 0.8 * plain.y / plain.x, "the textures were not drawn: {plain} {covered}");
    }

    #[test]
    fn a_replaced_scene_shows_its_own_terrain() {
        let (game, manifest, base) = test_scene();
        let with = |turf: &str| {
            let mut project = game.project.clone();
            project.game.environment.vegetation = 0.0;
            project.game.terrain = Some(serde_json::from_value(json!({
                "form": "flat", "turf": turf, "trail": turf
            })).unwrap());
            let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
            Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap()
        };
        let level = Level { base: base.clone(), coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, 64, 48, 1.0, false, None, None, None, level).expect("open_headless");
        // The mean of the ground at the bottom of the picture.
        let mut look = |game: &Game, replace: bool| {
            if replace {
                renderer.replace_scene_now(game, &manifest, &base, None, None).expect("replace_scene_now");
            }
            for _ in 0..4 {
                renderer.request_capture();
                assert!(renderer.draw(game, r#"{"eye":[0,2,6],"target":[0,0,0],"fov":50}"#).expect("draw"));
            }
            let image = renderer.take_capture().expect("take_capture").expect("image");
            let mut sum = [0u32; 3];
            for px in image.rgba[64 * 4 * 42..].chunks_exact(4) {
                (0..3).for_each(|k| sum[k] += u32::from(px[k]));
            }
            sum
        };
        let base_sum = look(&game, false);
        let [r, _, b] = look(&with("#c02020"), true);
        assert!(r > 2 * b, "red ground: {r} {b}");
        let [r, _, b] = look(&with("#2020c0"), true);
        assert!(b > 2 * r, "blue ground: {r} {b}");
        let restored = look(&game, true);
        for k in 0..3 {
            assert!(restored[k].abs_diff(base_sum[k]) < base_sum[k] / 10 + 256, "restored ground: {restored:?} vs {base_sum:?}");
        }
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

    #[cfg(feature = "portable-ui")]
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

    #[cfg(not(feature = "portable-ui"))]
    #[test]
    fn headless_planar_renderer_reports_portable_ui_disabled() {
        let mut planar = planar::PlanarRenderer::open_headless(false, 96, 64).expect("planar open_headless");
        let rep: Value = serde_json::from_str(&planar.report()).unwrap();
        assert_eq!(rep["device"]["headless"], true);
        let err = planar.interface_load(&[]).unwrap_err();
        assert!(err.contains("portable UI requires the pe-ui plugin"), "unexpected error: {err}");
    }

    fn push_quads(
        stream: &mut art::visual::Stream,
        quads: usize,
        x0: f32,
        y0: f32,
        z0: f32,
        w: f32,
        h: f32,
    ) -> usize {
        let first = stream.indices.len();
        for q in 0..quads {
            let dz = q as f32 * 0.05;
            let v0 = stream.vertices.len() as u32;
            stream.vertices.extend([
                art::visual::ModelVertex::new(vec3(x0, y0, z0 + dz), Vec3::Z, vec2(0.0, 0.0)),
                art::visual::ModelVertex::new(vec3(x0 + w, y0, z0 + dz), Vec3::Z, vec2(1.0, 0.0)),
                art::visual::ModelVertex::new(vec3(x0 + w, y0 + h, z0 + dz), Vec3::Z, vec2(1.0, 1.0)),
                art::visual::ModelVertex::new(vec3(x0, y0 + h, z0 + dz), Vec3::Z, vec2(0.0, 1.0)),
            ]);
            stream
                .indices
                .extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
        }
        first
    }

    fn er97_test_scene() -> (Game, String, Vec<u8>) {
        let mut stream = art::visual::Stream::default();

        // 1. Stationary tree: 2 pieces (6 quads = 12 tris, 8 quads = 16 tris => 28 tris total, 1 instance)
        let t_first_a = push_quads(&mut stream, 6, -2.0, 0.0, 0.0, 1.2, 2.5);
        let mut tree_a = art::visual::Piece::measure(&stream, t_first_a).unwrap();
        tree_a.material = art::visual::Finish {
            color: [0.25, 0.45, 0.2, 1.0],
            roughness: 0.7,
            ..Default::default()
        };
        let t_first_b = push_quads(&mut stream, 8, -2.2, 2.0, -0.2, 1.6, 1.8);
        let mut tree_b = art::visual::Piece::measure(&stream, t_first_b).unwrap();
        tree_b.material = art::visual::Finish {
            color: [0.18, 0.52, 0.16, 1.0],
            roughness: 0.8,
            ..Default::default()
        };

        // 2. Wind-blown leaves: 1 piece (5 quads = 10 tris) with wind enabled
        let l_first = push_quads(&mut stream, 5, 0.0, 0.2, 0.0, 1.2, 1.8);
        let mut leaves = art::visual::Piece::measure(&stream, l_first).unwrap();
        leaves.material = art::visual::Finish {
            color: [0.22, 0.65, 0.24, 1.0],
            roughness: 0.7,
            wind: Some(art::visual::wind::Wind::default()),
            ..Default::default()
        };

        // 3. Moving door: 1 piece (2 quads = 4 tris), driven by Psychoscript
        let d_first = push_quads(&mut stream, 2, -0.5, 0.0, 0.0, 1.0, 2.2);
        let mut door = art::visual::Piece::measure(&stream, d_first).unwrap();
        door.material = art::visual::Finish {
            color: [0.55, 0.35, 0.2, 1.0],
            roughness: 0.6,
            ..Default::default()
        };

        // 4. Static terrain shadow mesh cluster (3 quads = 6 tris)
        let mut ground = art::Mesh::default();
        for q in 0..3 {
            let x = -4.0 + q as f32 * 3.0;
            let base = ground.verts.len() as u32;
            let mk_v = |pos: [f32; 3]| art::Vertex {
                pos,
                normal: [0, 127, 0, 0],
                color: [120, 130, 110, 255],
                finish: [200, 0, 0, 0],
                uv: [0, 0],
                tag: 1000,
            };
            ground.verts.extend([
                mk_v([x, 0.0, -2.0]),
                mk_v([x + 2.5, 0.0, -2.0]),
                mk_v([x + 2.5, 0.0, 2.0]),
                mk_v([x, 0.0, 2.0]),
            ]);
            ground.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        let mut geo = art::scene::Geometry {
            visuals: stream,
            ..Default::default()
        };
        geo.add(&ground, 1000, 0, art::scene::CAST, 0);
        let (page, base) = geo.encode(0, "base.bin", 0);

        let mut manifest = Manifest {
            version: 1,
            ..Default::default()
        };
        manifest.pages.push(page);
        manifest.visuals.models.push(art::visual::Model {
            source: "stationary_tree".into(),
            pieces: vec![tree_a, tree_b],
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "wind_leaves".into(),
            pieces: vec![leaves],
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "moving_door".into(),
            pieces: vec![door],
            ..Default::default()
        });
        manifest.visuals.slots.extend([0, 1, 2]);
        manifest.labels.insert(1000, "terrain".into());
        manifest.labels.insert(2000, "camera".into());
        manifest.labels.insert(2001, "stationary_tree".into());
        manifest.labels.insert(2002, "wind_leaves".into());
        manifest.labels.insert(2003, "moving_door".into());

        let mut project = world::fixtures::example();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        project.game.environment.wind = 0.0;
        for asset in ["stationary_tree", "wind_leaves", "moving_door"] {
            project.assets.insert(
                asset.into(),
                serde_json::from_value(json!({
                    "format": "model",
                    "digest": format!("dg_{asset}"),
                    "source": format!("{asset}.glb"),
                    "license": "fixture"
                }))
                .unwrap(),
            );
        }
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id": "camera", "name": "Camera", "components": {
                    "Transform": {"translation": [0, 3, 8]},
                    "Camera": {"target": [0, 1, 0], "fov": 50}
                }},
                {"id": "stationary_tree", "name": "Stationary Tree", "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Visual": {"kind": "model", "asset": "stationary_tree"}
                }},
                {"id": "wind_leaves", "name": "Wind Leaves", "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Visual": {"kind": "model", "asset": "wind_leaves"}
                }},
                {"id": "moving_door", "name": "Moving Door", "components": {
                    "Transform": {"translation": [2.0, 0, 0]},
                    "Driver": {},
                    "Visual": {"kind": "model", "asset": "moving_door"}
                }}
            ]
        }))
        .unwrap();
        let src = "return {step(f){let x=f.tick<2?2.0:(f.tick<=6?2.0+(f.tick-1)*0.4:4.0);return {state:{t:f.tick},actors:{moving_door:{translation:[x,0,0]}}}}}";
        project.scripts.insert(project.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let manifest_text = serde_json::to_string(&manifest).unwrap();
        (game, manifest_text, base)
    }

    #[test]
    fn er97_shadow_caster_attribution_reasons_reconciliation_and_bounds() {
        let (mut game, manifest_text, base) = er97_test_scene();
        let (mut control_game, _, _) = er97_test_scene();

        let mut renderer = Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            160,
            120,
            1.0,
            false,
            None,
            None,
            None,
            Level {
                base: base.clone(),
                coarse: None,
            },
        )
        .expect("open_headless er97");

        let assert_reconciles = |rep: &Value, label: &str| {
            let attr = &rep["sunShadowAttribution"];
            assert!(attr.is_object(), "{label}: missing sunShadowAttribution");
            let rec = &attr["reconciliation"];
            assert_eq!(rec["reconciles"], true, "{label}: reconciliation failed: {rec}");
            assert_eq!(rec["deltaTriangles"], 0, "{label}: nonzero delta: {rec}");
            assert_eq!(
                rec["visualsAttributedTriangles"],
                rep["geometry"]["visuals"]["shadowTriangles"],
                "{label}: visuals shadow triangles mismatch"
            );
            assert!(
                attr["metricNote"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("not per-object GPU time"),
                "{label}: metricNote must explicitly disclaim per-object GPU timing"
            );
        };
        let near_cascade = |rep: &Value| -> Value {
            rep["sunShadowAttribution"]["cascades"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == "near")
                .unwrap()
                .clone()
        };

        let base_eye = [0.0f32, 3.0, 8.0];
        let base_target = [0.0f32, 1.0, 0.0];
        let base_sun = [0.4f32, 0.85, 0.35];

        let draw_frame = |r: &mut Renderer, g: &Game, opts: Value| -> Value {
            assert!(r.draw(g, &opts.to_string()).expect("draw"));
            serde_json::from_str(&r.report()).unwrap()
        };

        // 1. Cold start: stationary_tree (28 tris, 1 inst), wind_leaves (10), terrain (staticMesh), moving_door (4)
        let rep1 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep1, "cold_start");
        let near1 = near_cascade(&rep1);
        assert_eq!(near1["redrawn"], true);
        let rows1 = near1["rows"].as_array().unwrap();
        assert!(rows1.len() >= 4, "expected at least 4 caster rows in near: {rows1:?}");
        // Ranked strictly descending by submittedTriangles
        assert!(
            rows1
                .windows(2)
                .all(|w| w[0]["submittedTriangles"].as_u64() >= w[1]["submittedTriangles"].as_u64()),
            "rows must be ranked descending by submittedTriangles: {rows1:?}"
        );
        let find_row = |rows: &[Value], asset: &str| {
            rows.iter()
                .find(|r| r["asset"] == asset)
                .unwrap_or_else(|| panic!("missing row for {asset} in {rows:?}"))
                .clone()
        };
        let tree1 = find_row(rows1, "stationary_tree");
        assert_eq!(tree1["instanceCount"], 1);
        assert_eq!(tree1["submittedTriangles"], 28);
        assert_eq!(tree1["bucket"], "static");
        let leaves1 = find_row(rows1, "wind_leaves");
        assert_eq!(leaves1["instanceCount"], 1);
        assert_eq!(leaves1["submittedTriangles"], 10);
        assert_eq!(leaves1["bucket"], "static");
        let terrain1 = find_row(rows1, "terrain");
        assert_eq!(terrain1["source"], "staticMesh");
        assert_eq!(terrain1["bucket"], "static");
        assert!(terrain1["submittedTriangles"].as_u64().unwrap() >= 6);
        let door1 = find_row(rows1, "moving_door");
        assert_eq!(door1["instanceCount"], 1);
        assert_eq!(door1["submittedTriangles"], 4);
        assert_eq!(door1["bucket"], "static");

        // 2. Same state -> Skip / unchanged
        let rep2 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep2, "settled_skip");
        let near2 = near_cascade(&rep2);
        assert_eq!(near2["action"], "skip");
        assert_eq!(near2["refreshReasons"], json!(["unchanged"]));
        assert_eq!(near2["submittedTriangles"], 0);

        // 3. Move ONLY the door (tick 2 -> door leaves static, enters dynamic; tick 3 -> composeOverStatic)
        game.advance(2).unwrap();
        let rep3 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.03,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep3, "door_first_move");
        let near3 = near_cascade(&rep3);
        let door3 = near3["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["asset"] == "moving_door")
            .expect("moving_door row");
        assert_eq!(door3["bucket"], "dynamic");
        assert!(door3["reasons"].as_array().unwrap().contains(&json!("moved")));

        game.advance(1).unwrap();
        let rep4_build = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.05,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep4_build, "door_build_static");
        let near4_build = near_cascade(&rep4_build);
        assert_eq!(near4_build["action"], "buildStatic");
        assert_eq!(near4_build["refreshReasons"], json!(["dynamicCastersChanged"]));

        game.advance(1).unwrap();
        let rep4 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.07,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep4, "door_compose_over_static");
        let near4 = near_cascade(&rep4);
        assert_eq!(near4["action"], "compose");
        assert_eq!(near4["refreshReasons"], json!(["dynamicCastersChanged"]));
        assert_eq!(near4["staticTriangles"], 0);
        assert_eq!(near4["dynamicTriangles"], 4);
        assert_eq!(near4["rows"].as_array().unwrap().len(), 1);
        assert_eq!(near4["rows"][0]["asset"], "moving_door");
        assert_eq!(near4["rows"][0]["bucket"], "dynamic");

        // 4. Budget miss: shadowCacheMiB = 0 forces Full + budgetMiss while door moves
        game.advance(1).unwrap();
        let rep5 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 0.09,
                "shadowCacheMiB": 0, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep5, "budget_miss");
        let near5 = near_cascade(&rep5);
        assert_eq!(near5["action"], "full");
        let reasons5 = near5["refreshReasons"].as_array().unwrap();
        assert!(reasons5.contains(&json!("budgetMiss")), "expected budgetMiss: {reasons5:?}");
        assert!(near5["staticTriangles"].as_u64().unwrap() > 0);
        assert_eq!(near5["dynamicTriangles"], 4);

        // 5. Stop door (tick 7+) and settle dynamic_ttl (20 frames) with wind = 0
        game.advance(2).unwrap();
        for step in 0..20 {
            let _ = draw_frame(
                &mut renderer,
                &game,
                json!({
                    "eye": base_eye, "target": base_target, "fov": 50,
                    "sun": base_sun, "wind": 0.0, "seconds": 0.1 + step as f32 * 0.016,
                    "shadowCacheMiB": 32, "shadowAttribution": true
                }),
            );
        }

        // Enable wind: frame 1 transitions leaves & terrain into dynamic (full),
        // frame 2 builds static backup (buildStatic), frame 3 reuses static backup (compose)!
        let rep_wind1 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.8, "seconds": 1.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep_wind1, "wind_first");
        let rep_wind2 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.8, "seconds": 1.05,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep_wind2, "wind_build_static");
        assert_eq!(near_cascade(&rep_wind2)["action"], "buildStatic");
        let rep_wind3 = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": base_sun, "wind": 0.8, "seconds": 1.1,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep_wind3, "wind_compose");
        let near_w3 = near_cascade(&rep_wind3);
        assert_eq!(near_w3["action"], "compose");
        assert!(
            near_w3["refreshReasons"]
                .as_array()
                .unwrap()
                .contains(&json!("windInvalidated")),
            "expected windInvalidated: {:?}",
            near_w3["refreshReasons"]
        );
        let w_rows = near_w3["rows"].as_array().unwrap();
        let leaves_row = w_rows
            .iter()
            .find(|r| r["asset"] == "wind_leaves")
            .expect("wind_leaves dynamic row");
        assert_eq!(leaves_row["bucket"], "dynamic");
        assert!(leaves_row["reasons"].as_array().unwrap().contains(&json!("wind")));
        let terrain_row = w_rows
            .iter()
            .find(|r| r["asset"] == "terrain")
            .expect("terrain globalWindBucket row");
        assert_eq!(terrain_row["bucket"], "dynamic");
        assert!(
            terrain_row["reasons"]
                .as_array()
                .unwrap()
                .contains(&json!("globalWindBucket"))
        );
        // Stationary tree was NOT redrawn on wind compose!
        assert!(!w_rows.iter().any(|r| r["asset"] == "stationary_tree"));

        // 6. Wind off, settle, then move ONLY the camera -> cameraMoved (NOT sunMoved)
        for _ in 0..2 {
            let _ = draw_frame(
                &mut renderer,
                &game,
                json!({
                    "eye": base_eye, "target": base_target, "fov": 50,
                    "sun": base_sun, "wind": 0.0, "seconds": 2.0,
                    "shadowCacheMiB": 32, "shadowAttribution": true
                }),
            );
        }
        let moved_eye = [3.5f32, 3.0, 8.0];
        let moved_target = [3.5f32, 1.0, 0.0];
        let rep_cam = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": moved_eye, "target": moved_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 2.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep_cam, "camera_only_move");
        let near_cam = near_cascade(&rep_cam);
        let cam_reasons = near_cam["refreshReasons"].as_array().unwrap();
        assert!(cam_reasons.contains(&json!("cameraMoved")), "expected cameraMoved: {cam_reasons:?}");
        assert!(!cam_reasons.contains(&json!("sunMoved")), "unexpected sunMoved: {cam_reasons:?}");
        assert!(
            near_cam["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["asset"] == "stationary_tree" && r["bucket"] == "static")
        );

        // 7. Settle at moved camera, then move ONLY the sun -> sunMoved (NOT cameraMoved)
        let _ = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": moved_eye, "target": moved_target, "fov": 50,
                "sun": base_sun, "wind": 0.0, "seconds": 2.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        let rep_sun = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": moved_eye, "target": moved_target, "fov": 50,
                "sun": [-0.5, 0.8, 0.3], "wind": 0.0, "seconds": 2.0,
                "shadowCacheMiB": 32, "shadowAttribution": true
            }),
        );
        assert_reconciles(&rep_sun, "sun_only_move");
        let near_sun = near_cascade(&rep_sun);
        let sun_reasons = near_sun["refreshReasons"].as_array().unwrap();
        assert!(sun_reasons.contains(&json!("sunMoved")), "expected sunMoved: {sun_reasons:?}");
        assert!(!sun_reasons.contains(&json!("cameraMoved")), "unexpected cameraMoved: {sun_reasons:?}");

        // 8. Freeze shadow attribution while orbiting camera back to face the tree, and render shadowCasters overlay!
        let frozen_frame = rep_sun["sunShadowAttribution"]["frame"].as_u64().unwrap();
        let rep_frozen = draw_frame(
            &mut renderer,
            &game,
            json!({
                "eye": base_eye, "target": base_target, "fov": 50,
                "sun": [-0.5, 0.8, 0.3], "wind": 0.0, "seconds": 2.0,
                "shadowCacheMiB": 32, "shadowAttribution": true, "freezeShadowAttribution": true
            }),
        );
        assert_eq!(rep_frozen["sunShadowAttribution"]["frozen"], true);
        assert_eq!(rep_frozen["sunShadowAttribution"]["frame"], frozen_frame);

        let tree_row_id = rep_frozen["sunShadowAttribution"]["cascades"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "near")
            .unwrap()["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["asset"] == "stationary_tree")
            .unwrap()["rowId"]
            .as_str()
            .unwrap()
            .to_owned();

        let diag = renderer
            .diagnostic_frame_now(
                &game,
                &json!({
                    "passes": ["color"],
                    "overlays": ["shadowCasters"],
                    "xray": true,
                    "shadowHighlight": { "rowId": tree_row_id }
                })
                .to_string(),
            )
            .expect("diagnostic_frame_now shadowCasters");
        assert_eq!(diag.report["overlays"]["shadowCasters"]["available"], true);
        assert_eq!(diag.report["overlays"]["shadowCasters"]["strokes"], 12);
        assert_eq!(
            diag.report["sunShadowAttribution"]["reconciliation"]["reconciles"],
            true
        );
        let overlay_rgba = diag
            .buffers
            .get("shadowCasters")
            .expect("shadowCasters overlay buffer");
        assert!(
            overlay_rgba.chunks_exact(4).any(|px| px[3] > 0 && px[2] > 128),
            "expected visible cyan strokes in shadowCasters overlay"
        );

        // 9. Untouched simulation digest matches identically
        control_game.advance(game.tick()).unwrap();
        assert_eq!(game.digest(), control_game.digest());
    }

    /// The light from all around on a wall in its own shade, with sunlit grass
    /// before it: ground of a level's own, or of a streamed world. `paths` cross it.
    fn light_on_a_shaded_wall(streamed: bool, paths: Value) -> Vec3 {
        let (game, manifest, _) = test_scene();
        let mut stream = art::visual::Stream::default();
        let mut wall = |n: Vec3| {
            let first = stream.indices.len();
            let v = stream.vertices.len() as u32;
            let corners = [vec3(-5. * n.z, 0., 0.), vec3(5. * n.z, 0., 0.), vec3(5. * n.z, 5., 0.), vec3(-5. * n.z, 5., 0.)];
            stream.vertices.extend(corners.map(|p| art::visual::ModelVertex::new(p + n * 0.1, n, Vec2::ZERO)));
            stream.indices.extend([v, v + 1, v + 2, v, v + 2, v + 3]);
            let mut piece = art::visual::Piece::measure(&stream, first).unwrap();
            piece.material = art::visual::Finish { color: [0.8, 0.8, 0.8, 1.], roughness: 0.9, ..Default::default() };
            piece
        };
        let mut manifest: Manifest = world::parse_json(&manifest).unwrap();
        manifest.visuals.models[0].pieces = vec![wall(Vec3::Z), wall(-Vec3::Z)];
        let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
        manifest.pages = vec![page];
        let mut project = game.project.clone();
        project.game.environment = serde_json::from_value(json!({"sun": [0.3, 0.75, 0.6], "clouds": 0})).unwrap();
        project.game.terrain = Some(serde_json::from_value(json!({"form": "flat", "water": "dry", "turf": "#5f9a35", "beach": "#5f9a35", "trail": "#a04028", "paths": paths})).unwrap());
        let mut levels = json!({
            "version": 1, "initial": "start", "shared": ["camera", "pillar"], "scenes": {"start": {}}, "references": ["pillar"],
            "cells": {"size": 32, "origins": {"start": [0, 0, 0]}, "focus": "pillar", "terrain": {"segments": 8}}
        });
        if streamed {
            levels["cells"]["stream"] = json!({"extent": {"min": [-12, 0, -12], "max": [12, 0, 12]}, "assign": true});
        }
        project.game.play = Some(serde_json::from_value(json!({"levels": levels})).unwrap());
        let code = world::cook_rules(&project.scripts[&project.game.rules]).unwrap();
        let game = Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        assert_eq!(game.run.stream_region().is_some(), streamed);
        const SIZE: [usize; 2] = [120, 80];
        let manifest = serde_json::to_string(&manifest).unwrap();
        let level = Level { base, coarse: None };
        let mut renderer = Renderer::open_headless(&game, &manifest, false, SIZE[0] as u32, SIZE[1] as u32, 1.0, false, None, None, None, level).expect("open_headless");
        for _ in 0..90 {
            assert!(renderer.draw(&game, r#"{"eye":[0,2,-9],"target":[0,2,0],"fov":40}"#).expect("draw"));
        }
        let light = renderer.diagnostic_frame_now(&game, r#"{"passes":["bounce"]}"#).unwrap().buffers["bounce"].clone();
        let light = light.as_chunks::<2>().0.iter().map(|&b| half::f16::from_le_bytes(b).to_f32()).collect::<Vec<_>>();
        // The middle of the picture, a metre or more from the wall's edges.
        let pixels = (20..60).flat_map(|y| (40..80).map(move |x| (y * SIZE[0] + x) * 4));
        pixels.map(|k| Vec3::from_slice(&light[k..])).sum::<Vec3>() / 1600.
    }

    #[test]
    fn a_wall_takes_the_light_of_streamed_ground_as_that_of_a_level() {
        let [level, streamed] = [false, true].map(|streamed| light_on_a_shaded_wall(streamed, json!([])));
        assert!(level.y > 1.4 * level.x && level.y > 1.2 * level.z, "the grass gives no light: {level}");
        assert!((streamed / level - 1.).abs().max_element() < 0.08, "{streamed} in a streamed world, {level} in a level");
        // A path of red earth, 12 m wide, from left to right before the wall.
        let path = light_on_a_shaded_wall(false, json!([{"points": [[-60, -6], [60, -6]], "width": 12}]));
        assert!(path.x > 1.3 * level.x && path.y < 0.85 * level.y, "the path gives no light: {path}, and {level} without it");
    }
}
