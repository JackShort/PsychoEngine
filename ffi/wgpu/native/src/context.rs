//! One graphics card with everything a program made on it.
use crate::{broken_off, codes};
use std::{
    collections::HashMap,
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

pub struct Context {
    pub info: w::AdapterInfo,
    pub features: u32,
    pub device: w::Device,
    pub queue: w::Queue,
    pub window: Mutex<Window>,
    pub slots: RwLock<Vec<Slot>>,
    pub errors: Arc<Mutex<Errors>>,
    pub lost: Arc<AtomicBool>,
    pub broken_off: Arc<AtomicU32>,
    pub readbacks: Arc<Mutex<HashMap<u32, Result<Vec<u8>, ()>>>>,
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
        for (bit, feature) in features().into_iter().enumerate() {
            if wanted.features >> bit & 1 != 0 && adapter.features().contains(feature) {
                required_features |= feature;
                granted |= 1 << bit;
            }
        }
        let rays = required_features.contains(w::Features::EXPERIMENTAL_RAY_QUERY);
        let descriptor = |rays: bool| {
            let limits = adapter.limits();
            w::DeviceDescriptor {
                label: Some("Game renderer"),
                required_features: if rays { required_features } else { required_features - w::Features::EXPERIMENTAL_RAY_QUERY },
                required_limits: if rays { limits.clone().using_acceleration_structure_values(limits) } else { limits },
                // SAFETY: ray queries are the only experiment, and the engine's own shaders alone use them.
                experimental_features: if rays { unsafe { w::ExperimentalFeatures::enabled() } } else { w::ExperimentalFeatures::disabled() },
                memory_hints: if wanted.little_memory { w::MemoryHints::MemoryUsage } else { w::MemoryHints::Performance },
                ..Default::default()
            }
        };
        let (opened, used) = match wait(adapter.request_device(&descriptor(rays))) {
            Ok(opened) => (opened, descriptor(rays)),
            Err(_) if rays => {
                granted &= !(1 << 5);
                (wait(adapter.request_device(&descriptor(false))).map_err(|e| e.to_string())?, descriptor(false))
            }
            Err(e) => return Err(e.to_string()),
        };
        let broken = Arc::new(AtomicU32::new(0));
        let (device, queue) = broken_off::with_listener(&adapter, &used, opened, &broken);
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
        let window = Window { surface, format: w::TextureFormat::Bgra8Unorm, configured: false, current: None, image: None };
        Ok(Self {
            info: adapter.get_info(),
            features: granted,
            device,
            queue,
            window: Mutex::new(window),
            slots: RwLock::default(),
            errors,
            lost,
            broken_off: broken,
            readbacks: Arc::default(),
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

    pub fn configure(&self, size: (u32, u32), format: u32, usage: u32, present: u32, alpha: u32, space: u32, latency: u32) -> bool {
        let mut window = self.window.lock().unwrap();
        let Some(format) = codes::format(format, window.format) else { return false };
        let usage = if usage == 0 { w::TextureUsages::RENDER_ATTACHMENT } else { w::TextureUsages::from_bits_truncate(usage) };
        window.current = None;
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
        let config = w::SurfaceConfiguration {
            usage,
            format,
            width: size.0,
            height: size.1,
            present_mode: [w::PresentMode::Fifo, w::PresentMode::Immediate, w::PresentMode::Mailbox].get(present as usize).copied().unwrap_or_default(),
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

    /// The image that this frame shows, taken from the window by the first who asks.
    pub fn window_view(&self) -> Option<w::TextureView> {
        self.take_image();
        let window = self.window.lock().unwrap();
        if window.surface.is_none() {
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
        if window.current.is_some() {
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
                Image::Ready
            }
            C::Timeout | C::Occluded => Image::NotNow,
            C::Outdated => Image::Outdated,
            C::Lost | C::Validation => Image::Gone,
        }
    }

    pub fn present(&self) -> bool {
        let taken = self.window.lock().unwrap().current.take();
        taken.is_some_and(|(image, _)| {
            self.queue.present(image);
            true
        })
    }

    pub fn submit(&self, lists: Vec<w::CommandBuffer>) -> u64 {
        // Held until the end, so that the numbers have the order of the work.
        let mut submissions = self.submissions.lock().unwrap();
        let index = self.queue.submit(lists);
        let id = self.sent.load(Relaxed) + 1;
        self.sent.store(id, Release);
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
        buffer.map_async(w::MapMode::Read, from..from + size, move |result| {
            let bytes = result.map_err(|_| ()).and_then(|_| {
                let bytes = kept.get_mapped_range(from..from + size).map(|v| v.to_vec()).map_err(|_| ());
                kept.unmap();
                bytes
            });
            answers.lock().unwrap().insert(request, bytes);
        });
    }
}

pub fn note(errors: &Mutex<Errors>, e: &w::Error) {
    errors.lock().unwrap().add(e.to_string());
}
