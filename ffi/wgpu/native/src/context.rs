//! One graphics card with everything a program made on it.
use crate::{broken_off, codes};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::pin,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{
            AtomicBool, AtomicU32, AtomicU64,
            Ordering::{Acquire, Relaxed, Release},
        },
    },
    task::{Context as Task, Poll, Waker},
    time::{Duration, Instant},
};
use wgpu as w;

/// What a number of the stream stands for.
#[derive(Default)]
pub enum Slot {
    #[default]
    Empty,
    Buffer(w::Buffer),
    Texture(w::Texture),
    View(w::TextureView),
    Sampler(w::Sampler),
    Module(w::ShaderModule),
    GroupLayout(w::BindGroupLayout),
    PipelineLayout(w::PipelineLayout),
    Group(w::BindGroup),
    Render(w::RenderPipeline),
    Compute(w::ComputePipeline),
    Queries(w::QuerySet),
    Blas(w::Blas, Vec<w::BlasTriangleGeometrySizeDescriptor>),
    Tlas(Mutex<w::Tlas>),
}

pub struct Window {
    surface: Option<w::Surface<'static>>,
    pub format: w::TextureFormat,
    configured: bool,
    /// The image that this frame draws into, until it is shown.
    current: Option<(w::SurfaceTexture, w::TextureView)>,
    /// Stands for the window where there is none.
    pub image: Option<(w::Texture, w::TextureView)>,
    frames: WindowFrames,
}

/// Keep only the fences required by the configured depth. Once the scene
/// has been handed over, the next frame need not wait for its transfer.
#[derive(Default)]
struct WindowFrames {
    size: (u32, u32),
    latency: usize,
    flying: VecDeque<u64>,
    prompt: bool,
    active: bool,
    defer: bool,
    scripted: bool,
    covered: bool,
    missed: Option<Image>,
    handoff: crate::Handoff,
}

impl WindowFrames {
    fn begin(&mut self, direct: bool, scripted: bool) {
        self.active = true;
        self.defer = direct && self.prompt;
        self.prompt = false;
        self.scripted = scripted;
        self.covered = false;
        self.missed = None;
        self.handoff = crate::Handoff::default();
    }

    fn due(&mut self, completed: u64) -> Option<u64> {
        while self.flying.front().is_some_and(|&id| id <= completed) {
            self.flying.pop_front();
        }
        if self.flying.len() >= self.latency.max(1) { self.flying.front().copied() } else { None }
    }

    fn close(&mut self) -> (Image, crate::Handoff) {
        let out = self.handoff;
        let id = if out.scene != 0 { out.scene } else { out.submitted };
        if self.active && id != 0 {
            self.flying.push_back(id);
        }
        self.active = false;
        self.defer = false;
        self.covered = false;
        (self.missed.unwrap_or(Image::Ready), out)
    }
}

/// Whether there is an image of the window to draw into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Image {
    Ready = 0,
    /// Nobody would see it, or the screen is not done with the last ones. Try again later.
    NotNow = 1,
    /// The window has another size or place by now and wants to be configured again.
    Outdated = 2,
    /// Only a new context helps.
    Gone = 3,
}

#[derive(Default)]
pub struct Errors {
    /// The first one since the last stream began: whatever follows is often only its consequence.
    first: String,
    last: String,
    more: u32,
}

impl Errors {
    /// A new stream begins.
    pub fn start(&mut self) {
        self.first.clear();
        self.more = 0;
    }

    pub fn add(&mut self, text: String) {
        if self.first.is_empty() {
            self.first.clone_from(&text);
        } else {
            self.more += 1;
        }
        self.last = text;
    }

    pub fn text(&self) -> String {
        match self.more {
            0 => self.last.clone(),
            n => format!("{}\n\nand {n} more, the last of them:\n{}", self.first, self.last),
        }
    }
}

pub struct RayProbeHook {
    pub tlas_id: u32,
    pub rows_id: u32,
    pub hw_wgsl: String,
    pub probe_module_id: Option<u32>,
    pub probe_pipe_id: Option<u32>,
}

/// The command stream reuses small request numbers for each painter.
/// An old buffer can finish mapping after a scene has been replaced.
/// Publish only the answer for the most recent registration of a number.
#[derive(Default)]
pub struct Readbacks {
    pub ready: HashMap<u32, Result<Vec<u8>, ()>>,
    pending: HashMap<u32, u64>,
    next: u64,
}

impl Readbacks {
    fn begin(&mut self, request: u32) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.ready.remove(&request);
        self.pending.insert(request, self.next);
        self.next
    }

    fn finish(&mut self, request: u32, ticket: u64, result: Result<Vec<u8>, ()>) {
        if self.pending.get(&request) == Some(&ticket) {
            self.pending.remove(&request);
            self.ready.insert(request, result);
        }
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.ready.clear();
        // Keep the sequence across scene changes. Old callbacks still own
        // the buffers they must unmap and can arrive in any order.
    }
}

/// Reuse mapped chunks for per-frame buffer updates. A stream may stop
/// between uploads and submit, so the pending copies belong to the card.
struct Uploads {
    belt: w::util::StagingBelt,
    early: Option<w::CommandEncoder>,
    late: Option<w::CommandEncoder>,
    bytes: u64,
    textures: bool,
}

impl Uploads {
    const CHUNK: u64 = 4 << 20;

    fn new(device: &w::Device) -> Self {
        Self { belt: w::util::StagingBelt::new(device.clone(), Self::CHUNK), early: None, late: None, bytes: 0, textures: false }
    }

    fn write(&mut self, device: &w::Device, buf: &w::Buffer, at: u64, src: &[u8], late: bool) {
        let Some(size) = w::BufferSize::new(src.len() as u64) else { return };
        // Unlike independent render threads, an incoming stream may address
        // the same range more than once. Once closing copies begin, keep all
        // following writes with them to retain the order of the packets.
        let (slot, label) = if late || self.late.is_some() {
            (&mut self.late, "closing picture uploads")
        } else {
            (&mut self.early, "picture uploads")
        };
        let encoder = slot.get_or_insert_with(|| device.create_command_encoder(&w::CommandEncoderDescriptor { label: Some(label) }));
        self.belt.write_buffer(encoder, buf, at, size).copy_from_slice(src);
        self.bytes += size.get();
    }

    fn finish(&mut self, device: &w::Device) -> [Option<w::CommandBuffer>; 2] {
        if let Some(last) = self.late.as_ref().or(self.early.as_ref()) {
            self.belt.finish_and_recall_on_submit(last);
        }
        // A one-off level upload must not reserve the size of that level in
        // the dynamic frame pool for the rest of the session.
        if self.bytes > 4 * Self::CHUNK {
            self.belt = w::util::StagingBelt::new(device.clone(), Self::CHUNK);
        }
        self.bytes = 0;
        self.textures = false;
        [self.early.take(), self.late.take()].map(|enc| enc.map(w::CommandEncoder::finish))
    }
}

pub struct Context {
    pub info: w::AdapterInfo,
    pub features: u32,
    pub device: w::Device,
    pub queue: w::Queue,
    uploads: Mutex<Uploads>,
    pub window: Mutex<Window>,
    pub slots: RwLock<Vec<Slot>>,
    pub errors: Arc<Mutex<Errors>>,
    pub lost: Arc<AtomicBool>,
    pub broken_off: Arc<AtomicU32>,
    pub readbacks: Arc<Mutex<Readbacks>>,
    pub timing: Option<crate::timing::GpuTiming>,
    pub ray_device_error: Mutex<Option<String>>,
    pub ray_probes: Mutex<Option<RayProbeHook>>,
    pub present_deferred: AtomicBool,
    pub capture_armed: AtomicBool,
    pub lists: Mutex<HashMap<u64, w::CommandBuffer>>,
    pub next: AtomicU64,
    pub submissions: Mutex<HashMap<u64, w::SubmissionIndex>>,
    /// The number of the last submission, and of the last one that is finished with
    /// all before it.
    sent: AtomicU64,
    done: Arc<AtomicU64>,
    /// To ask for its memory.
    #[cfg_attr(target_vendor = "apple", allow(dead_code))]
    pub adapter: w::Adapter,
    _instance: w::Instance,
}

/// Every wait here is for work that wgpu does on this thread or that `poll` moves on.
pub fn wait<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut task = Task::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut task) {
            return value;
        }
        std::thread::sleep(Duration::from_micros(50));
    }
}

pub struct Wanted<'a> {
    pub backends: u32,
    pub flags: u32,
    pub dxc: Option<&'a str>,
    /// Kind of window system and its two handles; 0 for none.
    pub window: (u32, u64, u64),
    pub software: bool,
    pub features: u32,
    pub little_memory: bool,
}

/// Bits of `PE_WGPU_FEAT_*`.
fn features() -> [w::Features; 7] {
    use w::Features as F;
    [
        F::TIMESTAMP_QUERY,
        F::SHADER_F16,
        F::TEXTURE_COMPRESSION_BC,
        F::TEXTURE_COMPRESSION_ASTC,
        F::TEXTURE_COMPRESSION_ETC2,
        F::EXPERIMENTAL_RAY_QUERY,
        F::PRIMITIVE_INDEX,
    ]
}

/// wgpu can read the arguments of every indirect draw in a pass of its own before
/// the draw, which keeps the card waiting between the passes of a frame. The
/// engine's own shaders write all of ours, so a release only does this for
/// Direct3D 12, which needs it to hand the first vertex and instance over.
fn instance_flags(wanted: u32) -> w::InstanceFlags {
    let mut flags = w::InstanceFlags::from_env_or_default();
    flags.set(w::InstanceFlags::VALIDATION, wanted & 1 != 0 || flags.contains(w::InstanceFlags::VALIDATION));
    flags.set(w::InstanceFlags::DEBUG, wanted & 2 != 0 || flags.contains(w::InstanceFlags::DEBUG));
    if !cfg!(windows) && std::env::var_os("WGPU_VALIDATION_INDIRECT_CALL").is_none() {
        flags -= w::InstanceFlags::VALIDATION_INDIRECT_CALL;
    }
    flags
}

/// # Safety
/// The handles belong to a window that outlives the context.
unsafe fn surface(instance: &w::Instance, (kind, a, b): (u32, u64, u64)) -> Result<w::Surface<'static>, String> {
    use std::ptr::NonNull;
    use w::rwh::*;
    let pointer = |v: u64| NonNull::new(v as usize as *mut std::ffi::c_void);
    let no = || "the window has no handle".to_owned();
    let raw = |display: RawDisplayHandle, window: RawWindowHandle| w::SurfaceTargetUnsafe::RawHandle { raw_display_handle: Some(display), raw_window_handle: window };
    let target = match kind {
        #[cfg(target_vendor = "apple")]
        1 => w::SurfaceTargetUnsafe::CoreAnimationLayer(pointer(a).ok_or_else(no)?.as_ptr()),
        2 => {
            let mut window = Win32WindowHandle::new(std::num::NonZeroIsize::new(a as isize).ok_or_else(no)?);
            window.hinstance = std::num::NonZeroIsize::new(b as isize);
            raw(WindowsDisplayHandle::new().into(), window.into())
        }
        3 => raw(WaylandDisplayHandle::new(pointer(b).ok_or_else(no)?).into(), WaylandWindowHandle::new(pointer(a).ok_or_else(no)?).into()),
        4 => raw(XlibDisplayHandle::new(pointer(b), 0).into(), XlibWindowHandle::new(a as _).into()),
        _ => return Err(format!("there is no window system {kind} here")),
    };
    // SAFETY: the caller's promise.
    unsafe { instance.create_surface_unsafe(target) }.map_err(|e| e.to_string())
}

impl Context {
    /// # Safety
    /// The window's handles are alive and stay so as long as the context.
    pub unsafe fn open(wanted: &Wanted) -> Result<Self, String> {
        let mut backends = w::Backends::empty();
        for (bit, backend) in [w::Backends::VULKAN, w::Backends::METAL, w::Backends::DX12].into_iter().enumerate() {
            backends.set(backend, wanted.backends >> bit & 1 != 0);
        }
        let mut backend_options = w::BackendOptions::from_env_or_default();
        #[cfg(windows)]
        if backends.contains(w::Backends::DX12) {
            crate::dxil_cache::choose(wanted.dxc, &mut backend_options.dx12.shader_compiler);
        }
        #[cfg(not(windows))]
        if let Some(path) = wanted.dxc {
            backend_options.dx12.shader_compiler = w::Dx12Compiler::DynamicDxc { dxc_path: path.into() };
        }
        let instance = w::Instance::new(w::InstanceDescriptor { backends, flags: instance_flags(wanted.flags), backend_options, ..w::InstanceDescriptor::new_without_display_handle() });
        // SAFETY: the caller's promise.
        let surface = if wanted.window.0 == 0 { None } else { Some(unsafe { surface(&instance, wanted.window) }?) };
        let adapter = wait(instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: if wanted.software { w::PowerPreference::LowPower } else { w::PowerPreference::HighPerformance },
            force_fallback_adapter: wanted.software,
            compatible_surface: surface.as_ref(),
            ..Default::default()
        }))
        .map_err(|e| e.to_string())?;
        let mut required_features = w::Features::empty();
        let mut granted = 0;
        let adapter_features = adapter.features();
        for (bit, feature) in features().into_iter().enumerate() {
            if bit == 5 {
                continue;
            }
            if wanted.features >> bit & 1 != 0 && adapter_features.contains(feature) {
                required_features |= feature;
                granted |= 1 << bit;
            }
        }
        if required_features.contains(w::Features::TIMESTAMP_QUERY) {
            required_features |= adapter_features & w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        }
        let ray_offered = adapter_features.contains(w::Features::EXPERIMENTAL_RAY_QUERY);
        if ray_offered {
            granted |= 1 << 16;
        }
        // High flags bits 8..10 encode optional RaySwitch policy:
        // 0 = legacy caller (honor wanted.features bit 5), 1 = Auto, 2 = On, 3 = Off,
        // 4 = Forward, 5 = FailDevice, 6 = FailPipeline, 7 = FailBuild.
        let ray_mode = (wanted.flags >> 8) & 7;
        let want_rays = match ray_mode {
            0 => wanted.features & (1 << 5) != 0,
            1 => adapter.get_info().backend != w::Backend::Metal,
            2 | 4 | 5 | 6 | 7 => true,
            _ => false,
        };
        let rays = ray_offered && want_rays;
        if rays {
            required_features |= w::Features::EXPERIMENTAL_RAY_QUERY;
            granted |= 1 << 5;
        }
        let descriptor = |rays: bool| {
            let limits = adapter.limits();
            let mut required_limits = if rays { limits.clone().using_acceleration_structure_values(limits) } else { limits };
            if rays && ray_mode == 5 {
                // Match origin/main:crates/render/src/ray_query.rs forced device-creation failure.
                required_limits.max_texture_dimension_2d = u32::MAX;
            }
            w::DeviceDescriptor {
                label: Some("Game renderer"),
                required_features: if rays { required_features } else { required_features - w::Features::EXPERIMENTAL_RAY_QUERY },
                required_limits,
                // SAFETY: ray queries are the only experiment, and the engine's own shaders alone use them.
                experimental_features: if rays { unsafe { w::ExperimentalFeatures::enabled() } } else { w::ExperimentalFeatures::disabled() },
                memory_hints: if wanted.little_memory { w::MemoryHints::MemoryUsage } else { w::MemoryHints::Performance },
                ..Default::default()
            }
        };
        let mut ray_device_error: Option<String> = None;
        let (opened, used) = match wait(adapter.request_device(&descriptor(rays))) {
            Ok(opened) => (opened, descriptor(rays)),
            Err(err) if rays => {
                granted &= !(1 << 5);
                granted |= 1 << 17;
                ray_device_error = Some(err.to_string());
                (wait(adapter.request_device(&descriptor(false))).map_err(|e| e.to_string())?, descriptor(false))
            }
            Err(e) => return Err(e.to_string()),
        };
        let broken = Arc::new(AtomicU32::new(0));
        let (device, queue) = broken_off::with_listener(&adapter, &used, opened, &broken);
        let timing = crate::timing::GpuTiming::new(&device, &queue);
        let errors = Arc::new(Mutex::new(Errors::default()));
        let lost = Arc::new(AtomicBool::new(false));
        let kept = errors.clone();
        device.on_uncaptured_error(Arc::new(move |e: w::Error| note(&kept, &e)));
        let (kept, told) = (errors.clone(), lost.clone());
        device.set_device_lost_callback(move |reason, message| {
            if reason != w::DeviceLostReason::Destroyed {
                told.store(true, Relaxed);
                kept.lock().unwrap().last = message;
            }
        });
        let window = Window { surface, format: w::TextureFormat::Bgra8Unorm, configured: false, current: None, image: None, frames: WindowFrames::default() };
        Ok(Self {
            info: adapter.get_info(),
            features: granted,
            uploads: Mutex::new(Uploads::new(&device)),
            device,
            queue,
            window: Mutex::new(window),
            slots: RwLock::default(),
            errors,
            lost,
            broken_off: broken,
            readbacks: Arc::default(),
            timing,
            ray_device_error: Mutex::new(ray_device_error),
            ray_probes: Mutex::new(None),
            present_deferred: AtomicBool::new(false),
            capture_armed: AtomicBool::new(false),
            lists: Mutex::default(),
            next: AtomicU64::new(1),
            submissions: Mutex::default(),
            sent: AtomicU64::new(0),
            done: Arc::default(),
            adapter,
            _instance: instance,
        })
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Relaxed)
    }

    /// What `make` gives, unless the card or wgpu's checks refuse it.
    pub fn checked<T>(&self, make: impl FnOnce() -> T) -> Option<T> {
        let scopes = [w::ErrorFilter::Internal, w::ErrorFilter::OutOfMemory, w::ErrorFilter::Validation].map(|f| self.device.push_error_scope(f));
        let made = make();
        let mut bad = false;
        for scope in scopes.into_iter().rev() {
            if let Some(e) = wait(scope.pop()) {
                note(&self.errors, &e);
                bad = true;
            }
        }
        (!bad).then_some(made)
    }

    /// A shader from its text. Where it is refused, the last error names the line and
    /// the reason, which wgpu leaves out of its own error.
    pub fn shader(&self, label: Option<&str>, code: &str) -> Option<w::ShaderModule> {
        let mut why = None;
        let made = self.checked(|| {
            let module = self.device.create_shader_module(w::ShaderModuleDescriptor { label, source: w::ShaderSource::Wgsl(code.into()) });
            why = wait(module.get_compilation_info()).messages.into_iter().find(|m| m.message_type == w::CompilationMessageType::Error);
            module
        });
        if made.is_none()
            && let Some(why) = why
        {
            self.errors.lock().unwrap().add(why.message.trim().to_owned());
        }
        made
    }

    pub fn store(&self, id: u32, slot: Slot) {
        let mut slots = self.slots.write().unwrap();
        let at = id as usize;
        if slots.len() <= at {
            slots.resize_with((at + 1).next_power_of_two(), Slot::default);
        }
        slots[at] = slot;
    }

    /// Return only values the platform reports. Display and presentation
    /// choices, including all fallbacks, belong to the caller.
    pub fn surface_info(&self, hdr: bool) -> Option<crate::SurfaceInfo> {
        let window = self.window.lock().unwrap();
        let surface = window.surface.as_ref()?;
        let caps = surface.get_capabilities(&self.adapter);
        let modes = [w::PresentMode::Fifo, w::PresentMode::Immediate, w::PresentMode::Mailbox, w::PresentMode::FifoRelaxed];
        let mut present = 0;
        for (i, mode) in modes.iter().enumerate() {
            if caps.present_modes.contains(mode) {
                present |= 1 << i;
            }
        }
        let spaces = caps.color_spaces(w::TextureFormat::Rgba16Float);
        let extended = u32::from(spaces.contains(w::SurfaceColorSpaces::EXTENDED_SRGB))
            | (u32::from(spaces.contains(w::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR)) << 1);
        let info = if hdr && extended != 0 { surface.display_hdr_info(&self.adapter) } else { w::DisplayHdrInfo::default() };
        Some(crate::SurfaceInfo {
            present,
            extended,
            coarse: match info.coarse.and_then(|c| c.high_dynamic_range) { Some(true) => 2, Some(false) => 1, None => 0 },
            potential: info.headroom.and_then(|h| h.potential).unwrap_or_default(),
            current: info.headroom.and_then(|h| h.current).unwrap_or_default(),
            peak: info.luminance.and_then(|l| l.max_nits).unwrap_or_default(),
            white: info.luminance.and_then(|l| l.sdr_white_nits).unwrap_or_default(),
            headroom: info.tone_map_headroom().unwrap_or_default(),
        })
    }

    pub fn configure(&self, size: (u32, u32), format: u32, usage: u32, present: u32, alpha: u32, space: u32, latency: u32) -> bool {
        let mut window = self.window.lock().unwrap();
        let Some(format) = codes::format(format, window.format) else { return false };
        let usage = if usage == 0 { w::TextureUsages::RENDER_ATTACHMENT } else { w::TextureUsages::from_bits_truncate(usage) };
        window.current = None;
        window.image = None;
        window.frames = WindowFrames { size, latency: latency.max(1) as usize, ..WindowFrames::default() };
        let Some(surface) = &window.surface else {
            let made = self.checked(|| {
                let image = self.device.create_texture(&w::TextureDescriptor {
                    label: Some("window"),
                    size: w::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format,
                    usage: usage | w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC | w::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = image.create_view(&Default::default());
                (image, view)
            });
            window.format = format;
            window.image = made;
            return window.image.is_some();
        };
        let caps = surface.get_capabilities(&self.adapter);
        let surface_usage = if caps.usages.contains(w::TextureUsages::COPY_SRC) {
            usage | w::TextureUsages::COPY_SRC
        } else {
            usage
        };
        let config = w::SurfaceConfiguration {
            usage: surface_usage,
            format,
            width: size.0,
            height: size.1,
            present_mode: [w::PresentMode::Fifo, w::PresentMode::Immediate, w::PresentMode::Mailbox, w::PresentMode::FifoRelaxed].get(present as usize).copied().unwrap_or_default(),
            desired_maximum_frame_latency: latency.max(1),
            alpha_mode: [w::CompositeAlphaMode::Auto, w::CompositeAlphaMode::Opaque, w::CompositeAlphaMode::PreMultiplied].get(alpha as usize).copied().unwrap_or_default(),
            view_formats: vec![],
            color_space: [w::SurfaceColorSpace::Srgb, w::SurfaceColorSpace::ExtendedSrgb, w::SurfaceColorSpace::ExtendedSrgbLinear].get(space as usize).copied().unwrap_or(w::SurfaceColorSpace::Srgb),
        };
        let done = self.checked(|| surface.configure(&self.device, &config)).is_some();
        window.format = format;
        window.configured = done;
        done
    }

    /// Take an image on the first draw, after reconfiguration or after a
    /// missed draw. Otherwise we can use the scene boundary to ask late.
    pub fn begin_window(&self, direct: bool, scripted: bool) -> Image {
        let fence = {
            let mut window = self.window.lock().unwrap();
            if !window.configured && window.surface.is_some() {
                return Image::Outdated;
            }
            window.frames.due(self.done.load(Acquire))
        };
        if let Some(id) = fence {
            match self.poll(id, Duration::from_secs(1)) {
                0 => {
                    self.window.lock().unwrap().frames.due(id);
                }
                1 => return Image::NotNow,
                _ => return Image::Gone,
            }
        }
        {
            let mut window = self.window.lock().unwrap();
            let can_defer = direct && window.surface.is_some() && window.current.is_none();
            window.frames.begin(can_defer, scripted);
            if window.frames.defer {
                return Image::Ready;
            }
        }
        let status = self.take_image();
        if status != Image::Ready {
            self.window.lock().unwrap().frames.active = false;
        }
        status
    }

    pub fn pending_window(&self) -> bool {
        self.window.lock().unwrap().frames.defer
    }

    /// This call happens after the scene commands are in the queue, not
    /// merely after the CPU encoding of those commands has finished.
    pub fn ask_window(&self, scene: u64) -> bool {
        let start = Instant::now();
        let status = self.take_image();
        let mut window = self.window.lock().unwrap();
        let frame = &mut window.frames;
        frame.defer = false;
        frame.handoff.scene = scene;
        frame.handoff.late = 1;
        frame.handoff.late_acquire_ns = start.elapsed().as_nanos() as u64;
        if status != Image::Ready {
            frame.missed = Some(status);
        }
        status == Image::Ready
    }

    pub fn handoff(&self) -> (Image, crate::Handoff) {
        self.window.lock().unwrap().frames.close()
    }

    /// The image that this frame shows, taken from the window by the first who asks.
    pub fn window_view(&self) -> Option<w::TextureView> {
        self.take_image();
        let window = self.window.lock().unwrap();
        if window.surface.is_none() || window.frames.covered {
            return window.image.as_ref().map(|(_, view)| view.clone());
        }
        window.current.as_ref().map(|(_, view)| view.clone())
    }

    /// Takes the image for the next frame from the window, unless this frame has one.
    /// Waits for the screen as long as wgpu does, a second at most.
    pub fn take_image(&self) -> Image {
        if self.is_lost() {
            return Image::Gone;
        }
        let mut window = self.window.lock().unwrap();
        let Some(surface) = &window.surface else {
            return if window.image.is_some() { Image::Ready } else { Image::Outdated };
        };
        if window.current.is_some() || window.frames.covered {
            return Image::Ready;
        }
        if !window.configured {
            return Image::Outdated;
        }
        use w::CurrentSurfaceTexture as C;
        match surface.get_current_texture() {
            C::Success(image) | C::Suboptimal(image) => {
                let view = image.texture.create_view(&Default::default());
                window.current = Some((image, view));
                window.frames.defer = false;
                window.image = None;
                Image::Ready
            }
            // Scripted windows must still produce inspect and capture frames
            // when covered. A timeout isn't proof of occlusion.
            C::Occluded if window.frames.active && window.frames.scripted => {
                if window.image.is_none() {
                    let (width, height) = window.frames.size;
                    let image = self.device.create_texture(&w::TextureDescriptor {
                        label: Some("covered desktop display"),
                        size: w::Extent3d { width, height, depth_or_array_layers: 1 },
                        mip_level_count: 1, sample_count: 1,
                        dimension: w::TextureDimension::D2,
                        format: window.format,
                        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    });
                    let view = image.create_view(&Default::default());
                    window.image = Some((image, view));
                }
                window.frames.handoff.offscreen = 1;
                window.frames.covered = true;
                window.frames.defer = false;
                Image::Ready
            }
            C::Timeout | C::Occluded => Image::NotNow,
            C::Outdated => Image::Outdated,
            C::Lost | C::Validation => Image::Gone,
        }
    }

    pub fn present(&self) -> bool {
        if self.present_deferred.swap(false, Relaxed) {
            return false;
        }
        let capture = self.capture_armed.swap(false, Relaxed);
        let (taken, fmt, covered) = {
            let mut w = self.window.lock().unwrap();
            let offscreen = if capture && w.frames.covered { w.image.as_ref().map(|(image, _)| image.clone()) } else { None };
            (w.current.take(), w.format, offscreen)
        };
        if let Some(image) = covered {
            let res = self.capture_texture_rgba8(&image, fmt);
            self.readbacks.lock().unwrap().ready.insert(crate::timing::REQ_WINDOW_CAPTURE, res);
        }
        taken.is_some_and(|(image, _)| {
            if capture {
                let res = self.capture_texture_rgba8(&image.texture, fmt);
                self.readbacks.lock().unwrap().ready.insert(crate::timing::REQ_WINDOW_CAPTURE, res);
            }
            let start = Instant::now();
            self.queue.present(image);
            let mut w = self.window.lock().unwrap();
            if w.frames.active {
                w.frames.handoff.present_ns = start.elapsed().as_nanos() as u64;
                w.frames.prompt = true;
            }
            true
        })
    }

    fn capture_texture_rgba8(&self, texture: &w::Texture, format: w::TextureFormat) -> Result<Vec<u8>, ()> {
        let size = texture.size();
        let (w, h) = (size.width, size.height);
        if w == 0 || h == 0 || !texture.usage().contains(w::TextureUsages::COPY_SRC) {
            return Err(());
        }
        let unpadded = w * 4;
        let padded = unpadded.next_multiple_of(256);
        let total_bytes = u64::from(padded) * u64::from(h);
        let staging = self.device.create_buffer(&w::BufferDescriptor {
            label: Some("pe_wgpu_window_capture"),
            size: total_bytes,
            usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("window capture") });
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            w::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let idx = self.submit_now([enc.finish()]);
        let mapped = Arc::new(Mutex::new(None::<Result<(), ()>>));
        let slot = mapped.clone();
        staging.map_async(w::MapMode::Read, .., move |r| {
            *slot.lock().unwrap() = Some(r.map_err(|_| ()));
        });
        let _ = self.device.poll(w::PollType::Wait { submission_index: idx, timeout: Some(Duration::from_secs(10)) });
        if !matches!(*mapped.lock().unwrap(), Some(Ok(()))) {
            return Err(());
        }
        let view = staging.get_mapped_range(..).map_err(|_| ())?;
        let bgra = matches!(format, w::TextureFormat::Bgra8Unorm | w::TextureFormat::Bgra8UnormSrgb);
        let mut out = vec![0u8; (unpadded as usize) * (h as usize)];
        for y in 0..h as usize {
            let src = &view[y * padded as usize..y * padded as usize + unpadded as usize];
            let dst = &mut out[y * unpadded as usize..(y + 1) * unpadded as usize];
            if bgra {
                for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            } else {
                dst.copy_from_slice(src);
                for d in dst.chunks_exact_mut(4) {
                    d[3] = 255;
                }
            }
        }
        drop(view);
        staging.unmap();
        Ok(out)
    }

    pub fn upload(&self, buf: &w::Buffer, at: u64, src: &[u8], late: bool) {
        self.uploads.lock().unwrap().write(&self.device, buf, at, src, late);
    }

    pub fn texture_queued(&self) {
        self.uploads.lock().unwrap().textures = true;
    }

    pub fn has_uploads(&self) -> bool {
        let pending = self.uploads.lock().unwrap();
        pending.bytes != 0 || pending.textures
    }

    /// All submission paths, including window and offline readbacks, consume
    /// the same pending copies before commands that may observe their targets.
    pub fn submit_now(&self, lists: impl IntoIterator<Item = w::CommandBuffer>) -> Option<w::SubmissionIndex> {
        let copies = self.uploads.lock().unwrap().finish(&self.device);
        self.queue.submit(copies.into_iter().flatten().chain(lists))
    }

    pub fn submit(&self, lists: Vec<w::CommandBuffer>) -> u64 {
        // Held until the end, so that the numbers have the order of the work.
        let mut submissions = self.submissions.lock().unwrap();
        let start = Instant::now();
        let index = self.submit_now(lists);
        let submit_ns = start.elapsed().as_nanos() as u64;
        let id = self.sent.load(Relaxed) + 1;
        self.sent.store(id, Release);
        {
            let mut w = self.window.lock().unwrap();
            if w.frames.active {
                w.frames.handoff.submitted = id;
                w.frames.handoff.submit_ns += submit_ns;
            }
        }
        let done = self.done.clone();
        self.queue.on_submitted_work_done(move || {
            done.fetch_max(id, Release);
        });
        if let Some(index) = index {
            submissions.insert(id, index);
        }
        // A program that never asks for the old ones needs no list of them.
        if submissions.len() > 64 {
            submissions.retain(|&old, _| old + 32 > id);
        }
        id
    }

    /// 0 once the work is done, 1 when the time ran out, 2 when the card is gone.
    pub fn poll(&self, submission: u64, limit: Duration) -> i32 {
        let end = Instant::now() + limit;
        let index = self.submissions.lock().unwrap().get(&submission).cloned();
        loop {
            if self.is_lost() {
                return 2;
            }
            let left = end.saturating_duration_since(Instant::now());
            let kind = if left.is_zero() { w::PollType::Poll } else { w::PollType::Wait { submission_index: index.clone(), timeout: Some(left) } };
            match self.device.poll(kind) {
                Ok(status) if status.wait_finished() || status.is_queue_empty() => return 0,
                Ok(_) | Err(w::PollError::Timeout) if left.is_zero() => return 1,
                Ok(_) | Err(w::PollError::Timeout) => {}
                Err(_) => return 2,
            }
        }
    }

    /// The last submission and the last finished one, without a wait. Nothing is left
    /// to wait for once the card is gone.
    pub fn progress(&self) -> (u64, u64) {
        // Runs what `submit` left with the queue.
        let _ = self.device.poll(w::PollType::Poll);
        // In this order, so that no more is done than was sent.
        let done = self.done.load(Acquire);
        let sent = self.sent.load(Acquire);
        (sent, if self.is_lost() { sent } else { done })
    }

    /// Fetch part of a buffer into `readbacks`. Its answer comes with a later `poll`.
    pub fn fetch(&self, request: u32, buffer: &w::Buffer, from: u64, size: u64) {
        let (kept, answers) = (buffer.clone(), self.readbacks.clone());
        let ticket = answers.lock().unwrap().begin(request);
        buffer.map_async(w::MapMode::Read, from..from + size, move |result| {
            let bytes = result.map_err(|_| ()).and_then(|_| {
                let bytes = kept.get_mapped_range(from..from + size).map(|v| v.to_vec()).map_err(|_| ());
                kept.unmap();
                bytes
            });
            answers.lock().unwrap().finish(request, ticket, bytes);
        });
    }
}

pub fn note(errors: &Mutex<Errors>, e: &w::Error) {
    errors.lock().unwrap().add(e.to_string());
}


#[cfg(test)]
mod readback_tests {
    use super::Readbacks;

    #[test]
    fn late_previous_scene_cannot_release_a_mapped_ring_slot() {
        let mut answers = Readbacks::default();
        let old = answers.begin(40);
        let other = answers.begin(41);
        answers.clear();
        let new = answers.begin(40);

        answers.finish(40, old, Ok(vec![1]));
        answers.finish(41, other, Err(()));
        assert!(answers.ready.is_empty());
        answers.finish(40, new, Ok(vec![2]));
        assert_eq!(answers.ready.remove(&40), Some(Ok(vec![2])));
        assert!(answers.pending.is_empty());
    }

    #[test]
    fn latest_read_supersedes_uncollected_and_out_of_order_answers() {
        let mut answers = Readbacks::default();
        let first = answers.begin(40);
        answers.finish(40, first, Ok(vec![1]));
        let second = answers.begin(40);
        assert!(!answers.ready.contains_key(&40));
        let independent = answers.begin(41);
        let third = answers.begin(40);

        answers.finish(40, third, Ok(vec![3]));
        answers.finish(40, second, Err(()));
        answers.finish(41, independent, Err(()));
        assert_eq!(answers.ready.remove(&40), Some(Ok(vec![3])));
        assert_eq!(answers.ready.remove(&41), Some(Err(())));
        assert!(answers.pending.is_empty());
    }
}

#[cfg(test)]
mod desktop_flight_tests {
    use super::*;

    #[test]
    fn surface_asks_early_after_start_and_miss_then_waits_for_the_scene() {
        let mut f = WindowFrames { latency: 2, ..Default::default() };
        f.begin(true, false);
        assert!(!f.defer);
        f.handoff.submitted = 9;
        f.prompt = true;
        f.close();
        assert_eq!(f.due(0), None);
        f.begin(true, false);
        assert!(f.defer);
        f.handoff.scene = 11;
        f.handoff.submitted = 12;
        f.missed = Some(Image::Outdated);
        assert_eq!(f.close().0, Image::Outdated);
        assert_eq!(f.due(0), Some(9));
        assert_eq!(f.due(9), None);
        f.begin(true, false);
        assert!(!f.defer);
        f.handoff.submitted = 13;
        f.prompt = true;
        f.close();
        assert_eq!(f.due(10), Some(11));
        assert_eq!(f.due(11), None);
        f.begin(false, true);
        assert!(!f.defer && f.scripted);
    }
}
