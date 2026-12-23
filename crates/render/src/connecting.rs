//! A graphics device that opens on a thread of its own.
//!
//! The graphics driver takes one to three seconds to start, and six were
//! measured on a busy computer. On the window's thread that is a window that
//! answers nothing, and Windows calls such a program unresponsive after five.
//! Only the swapchain is made on the window's thread: see `Context::present`.
//! macOS lets no other thread make a surface, so the player uses
//! `Renderer::begin` there.
use super::*;
use w::rwh::{self, HasDisplayHandle, HasWindowHandle};

/// A window whose handles were read on its own thread. winit gives them out on
/// no other.
struct Held<W> {
    window: Arc<W>,
    handle: rwh::RawWindowHandle,
    display: rwh::RawDisplayHandle,
}
// Safety: The handles only name the window, which stays while this exists. The
// systems that `BESIDE` is on for accept them on any thread.
unsafe impl<W: Send + Sync> Send for Held<W> {}
unsafe impl<W: Send + Sync> Sync for Held<W> {}
impl<W> Clone for Held<W> {
    fn clone(&self) -> Self {
        Self { window: self.window.clone(), ..*self }
    }
}
impl<W: HasWindowHandle + HasDisplayHandle> Held<W> {
    fn new(window: Arc<W>) -> JsResult<Self> {
        let handle = window.window_handle().map_err(err)?.as_raw();
        let display = window.display_handle().map_err(err)?.as_raw();
        Ok(Self { window, handle, display })
    }
}
impl<W> HasWindowHandle for Held<W> {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        // Safety: `window` keeps it valid.
        Ok(unsafe { rwh::WindowHandle::borrow_raw(self.handle) })
    }
}
impl<W> HasDisplayHandle for Held<W> {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        // Safety: as above.
        Ok(unsafe { rwh::DisplayHandle::borrow_raw(self.display) })
    }
}

/// Whether the player opens its devices this way on this system.
pub const BESIDE: bool = cfg!(windows);

/// A renderer whose device is still being opened.
pub struct Connecting<T = Prepared> {
    work: Job<T>,
    /// The screen of the backend that gave way. It draws until the next is ready.
    before: Option<Box<Screen>>,
    begun: f64,
    report: f64,
}

impl Renderer {
    /// As `begin`, without waiting for the device. Call it on the window's
    /// thread. `before` is what `Opening::conclude` left of the last backend.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_beside<W: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static>(
        window: Arc<W>,
        game: &Game,
        manifest_text: &str,
        compact: bool,
        width: u32,
        height: u32,
        scale: f32,
        resolve: Option<[u32; 2]>,
        options: Option<String>,
        loading: crate::Loading,
        level: Level,
        before: Option<Box<Screen>>,
    ) -> JsResult<Connecting> {
        let order = Order::new(game, manifest_text, compact, [width, height], scale, resolve, options, loading, level);
        let window = Held::new(window)?;
        Connecting::start(before, move || order.open(Some(&|| window.clone().into())))
    }
}
impl planar::PlanarRenderer {
    /// As `open`, without waiting for the device.
    pub fn open_beside<W: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static>(
        window: Arc<W>,
        compact: bool,
        width: u32,
        height: u32,
    ) -> JsResult<Connecting<planar::Flat>> {
        let window = Held::new(window)?;
        Connecting::start(None, move || {
            crate::backend::open(|attempt| wait(None, planar::Flat::connect(Some(window.clone().into()), compact, width, height, attempt)))
        })
    }
}

impl<T: Send + 'static> Connecting<T> {
    fn start(before: Option<Box<Screen>>, open: impl FnOnce() -> JsResult<T> + Send + 'static) -> JsResult<Self> {
        let begun = crate::timestamp();
        // Every backend has been tried by the time this fails.
        let work = Job::start("graphics device", move || open().map_err(|reason| Failure { reason, backend: false }))?;
        Ok(Self { work, before, begun, report: begun + SLOW })
    }
    /// Whether `adopt` can go on without waiting.
    pub fn ready(&self) -> bool {
        self.work.thread.is_finished()
    }
    /// Whether the wait is long enough to tell the player about it, as
    /// `Opening::slow` does for the shaders.
    pub fn slow(&mut self) -> bool {
        let age = crate::timestamp() - self.begun;
        if self.begun + age >= self.report {
            self.report = self.begun + age * 2.;
            eprintln!("Still opening the graphics device after {:.0} s.", age / 1e3);
        }
        age >= SLOW
    }
    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        if let Some(screen) = &mut self.before {
            screen.resize(width, height, scale);
        }
    }
    /// Draw the loading screen of the backend that gave way. `false` where there
    /// is none, or the surface was not available.
    pub fn draw(&mut self, game: &Game, interface: Option<&str>) -> bool {
        let Some(screen) = &mut self.before else { return false };
        // Its device may have been part of what failed. The window then keeps
        // its last picture.
        screen.draw(game, interface, 0.).unwrap_or_else(|_| {
            self.before = None;
            false
        })
    }
}
impl Connecting {
    /// The renderer to go on with, once the device is open. Call it on the
    /// window's thread.
    pub fn adopt(self, width: u32, height: u32, scale: f32, resolve: Option<[u32; 2]>) -> JsResult<Opening> {
        let mut prepared = self.work.join().map_err(|failure| failure.reason)?;
        let Plan { context, scale: old, resolve: asked, .. } = &mut prepared.plan;
        (*old, *asked) = (scale, resolve);
        [context.config.width, context.config.height] = display_dims(width, height);
        let picture = self.before.and_then(|before| before.retire());
        prepared.plan.context.present();
        let mut opening = prepared.begin()?;
        if let (Some(mine), Some((picture, since))) = (&mut opening.screen.picture, picture) {
            mine.follow(picture);
            opening.screen.since = since;
        }
        Ok(opening)
    }
}
impl Connecting<planar::Flat> {
    pub fn adopt(self, width: u32, height: u32) -> JsResult<planar::PlanarRenderer> {
        let flat = self.work.join().map_err(|failure| failure.reason)?;
        Ok(flat.present(display_dims(width, height)))
    }
}

/// What draws while a renderer opens: its device, its surface and either the
/// game's own loading interface or the picture.
pub struct Screen {
    pub(super) plan: Plan,
    pub(super) overlay: Option<crate::ui::Overlay>,
    /// For a game without a loading screen of its own.
    pub(super) picture: Option<crate::loading::Picture>,
    /// The interface tests scene depth. There is no scene yet.
    pub(super) depth: w::TextureView,
    pub(super) presentation: presentation::Presentation,
    /// When the wait for the picture began.
    pub(super) since: f64,
    /// Whether it has presented a frame.
    pub(super) shown: bool,
}
impl Screen {
    /// Let go of the window for the next backend, which goes on with the picture
    /// and the wait for it.
    fn retire(mut self) -> Option<(crate::loading::Picture, f64)> {
        // A Vulkan driver was seen to end the program without a word when a
        // swapchain that never showed a frame went away with its device. The
        // window may have been hidden all the while.
        if !self.shown {
            let _ = self.blank();
        }
        let Screen { mut plan, overlay, picture, depth, presentation, since, .. } = self;
        // Letting go of a device takes a third of a second. The surface has to
        // be gone before the window can have another swapchain.
        drop((presentation, overlay));
        drop(plan.context.output.take());
        let _ = std::thread::Builder::new().name("last device".into()).spawn(move || drop((plan, depth)));
        picture.map(|picture| (picture, since))
    }
    pub(super) fn resize(&mut self, width: u32, height: u32, scale: f32) {
        self.plan.scale = scale;
        let context = &mut self.plan.context;
        let [width, height] = display_dims(width, height);
        if [width, height] != [context.config.width, context.config.height] {
            (context.config.width, context.config.height) = (width, height);
            context.present();
        }
    }
    /// Present the interface over black, or the picture once the wait is long
    /// enough for one, or black alone. `share` is how much of the work is done.
    /// `Ok(false)` means that the surface was not available.
    pub(super) fn draw(&mut self, game: &Game, interface: Option<&str>, share: f32) -> JsResult<bool> {
        let Context { device, queue, output, config, output_mode, .. } = &self.plan.context;
        let Some(frame) = self.presentation.acquire(output.as_ref(), device, config)? else {
            return Ok(false);
        };
        let view = frame.texture().create_view(&Default::default());
        let mut commands = device.create_command_encoder(&Default::default());
        {
            let mut pass = commands.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("loading"),
                color_attachments: &[attach(&view, false)],
                ..Default::default()
            });
            if let Some(picture) = &mut self.picture {
                let white = crate::output::shader_white(config.format, config.color_space, output_mode.white());
                let age = crate::timestamp() - self.since;
                picture.draw(device, queue, &mut pass, (config.format, white), [config.width, config.height], self.plan.scale, age, share);
            }
        }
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
        self.shown = true;
        Ok(true)
    }
    /// Present black.
    fn blank(&mut self) -> JsResult<()> {
        let Context { device, queue, output, config, .. } = &self.plan.context;
        if let Some(frame) = self.presentation.acquire(output.as_ref(), device, config)? {
            let view = frame.texture().create_view(&Default::default());
            let mut commands = device.create_command_encoder(&Default::default());
            commands.begin_render_pass(&w::RenderPassDescriptor { label: Some("blank"), color_attachments: &[attach(&view, false)], ..Default::default() });
            let submission = queue.submit([commands.finish()]);
            self.presentation.finish(frame, queue, submission)?;
        }
        Ok(())
    }
}

/// Everything a renderer is opened with besides its window.
pub(super) struct Order {
    project: world::Project,
    switching: bool,
    manifest: String,
    compact: bool,
    size: [u32; 2],
    scale: f32,
    resolve: Option<[u32; 2]>,
    options: Option<String>,
    loading: crate::Loading,
    level: Level,
}
impl Order {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        game: &Game,
        manifest: &str,
        compact: bool,
        size: [u32; 2],
        scale: f32,
        resolve: Option<[u32; 2]>,
        options: Option<String>,
        loading: crate::Loading,
        level: Level,
    ) -> Self {
        let Basis { project, switching } = Basis::new(game);
        Self { project: project.clone(), switching, manifest: manifest.into(), compact, size, scale, resolve, options, loading, level }
    }
    /// Open the device, trying one backend after the other. `canvas` gives the
    /// window, once for each try.
    pub fn open(self, canvas: Option<&dyn Fn() -> Canvas>) -> JsResult<Prepared> {
        let attempt = |attempt: &crate::backend::Attempt| {
            let basis = Basis { project: &self.project, switching: self.switching };
            let [width, height] = self.size;
            wait(
                None,
                Plan::new(canvas.map(|c| c()), basis, self.manifest.clone(), self.compact, width, height, self.scale, self.resolve, self.options.clone(), attempt),
            )
        };
        let (plan, recipe, manifest) = if canvas.is_some() { crate::backend::open(attempt) } else { crate::backend::open_headless(attempt) }?;
        let Level { base, coarse } = self.level;
        Ok(Prepared { plan, recipe, source: Source { manifest, base, coarse }, project: self.project, loading: self.loading })
    }
}
/// An open device, and what its pipelines and the level's contents come from.
pub struct Prepared {
    plan: Plan,
    recipe: Recipe,
    source: Source,
    project: world::Project,
    loading: crate::Loading,
}
impl Prepared {
    /// Start on the pipelines and the contents, once `Context::present` was called.
    pub(super) fn begin(self) -> JsResult<Opening> {
        Opening::new(self.plan, self.recipe, self.source, self.project, self.loading)
    }
    /// Begin on the thread that opened the device.
    pub(super) fn begin_here(self) -> JsResult<Opening> {
        self.plan.context.present();
        self.begin()
    }
}
