//! The C interface of `pe.ffi.wgpu`; its other half is ffi/wgpu/raw.blood.
//!
//! A context has a number, and so has everything made on it. A function answers
//! 0 or a count where it worked, and less than 0 where it did not. Nothing here
//! panics on what a caller passes, as the program above has no Rust to catch it.
#![allow(clippy::missing_safety_doc)]
mod broken_off;
#[cfg(any(windows, target_os = "linux", target_os = "android", target_os = "freebsd"))]
mod card;
mod codes;
mod context;
#[cfg(windows)]
mod dxil_cache;
#[cfg(windows)]
mod loss;
mod stream;
mod timing;
mod wgsl;

use context::{Context, Wanted};
use std::{
    sync::{Arc, RwLock, atomic::Ordering::Relaxed},
    time::Duration,
};
use stream::Report;
use wgpu as w;

static CONTEXTS: RwLock<Vec<Option<Arc<Context>>>> = RwLock::new(Vec::new());

fn context(id: u64) -> Option<Arc<Context>> {
    let at = usize::try_from(id.checked_sub(1)?).ok()?;
    CONTEXTS.read().unwrap().get(at)?.clone()
}
/// # Safety
/// `data` is null or has `len` items that live as long as the call.
unsafe fn list<'a, T>(data: *const T, len: usize) -> &'a [T] {
    // SAFETY: the caller's promise.
    if data.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(data, len) } }
}
/// # Safety
/// `data` is null or has room for `len` bytes that nothing else uses.
unsafe fn room<'a>(data: *mut u8, len: usize) -> &'a mut [u8] {
    // SAFETY: the caller's promise.
    if data.is_null() || len == 0 { &mut [] } else { unsafe { std::slice::from_raw_parts_mut(data, len) } }
}
/// # Safety
/// `out` is null or points to a `T` that nothing else uses.
unsafe fn put<T>(out: *mut T, value: T) {
    if !out.is_null() {
        // SAFETY: the caller's promise.
        unsafe { out.write(value) }
    }
}

#[repr(C)]
pub struct Limits {
    max_buffer_size: u64,
    max_storage_buffer_binding_size: u64,
    max_uniform_buffer_binding_size: u64,
    max_texture_dimension_2d: u32,
    max_storage_buffers_per_stage: u32,
    max_sampled_textures_per_stage: u32,
    max_compute_workgroups_per_dim: u32,
    max_tlas_instance_count: u32,
    max_texture_array_layers: u32,
}
#[repr(C)]
pub struct AdapterInfo {
    backend: u32,
    card_kind: u32,
    vendor_id: u32,
    device_id: u32,
    features: u32,
    name_len: u32,
    name: [u8; 96],
}
#[repr(C)]
pub struct SurfaceInfo {
    present: u32,
    extended: u32,
    coarse: u32,
    potential: f32,
    current: f32,
    peak: f32,
    white: f32,
    headroom: f32,
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SurfaceConfig {
    width: u32,
    height: u32,
    format: u32,
    usage: u32,
    present_mode: u32,
    alpha_mode: u32,
    color_space: u32,
    max_latency: u32,
}
#[repr(C)]
pub struct RowCopy {
    bytes_per_row: u32,
    tight_row_bytes: u32,
    rows_per_stripe: u32,
    stripe_count: u32,
}
#[repr(C)]
#[derive(Default)]
pub struct CardMemory {
    total_bytes: u64,
    budget_bytes: u64,
    used_bytes: u64,
    kind: u32,
    source: u32,
    has_total: u32,
    has_budget: u32,
    has_used: u32,
    _pad: u32,
}

#[repr(C)]
pub struct Submissions {
    sent: u64,
    done: u64,
}

/// Only for its size: what raw.blood says about the surface.
#[repr(C)]
pub struct SurfaceExtras([u32; 4]);
#[repr(C)]
pub struct TlasInstance {
    blas: u64,
    transform: [f32; 12],
    custom_data: u32,
    mask_and_flags: u32,
}
#[repr(C)]
#[derive(Default)]
pub struct DxilStats([u64; 5]);

#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_has_native_backend() -> u32 {
    1
}
/// Colour spaces, waits with a limit and ray queries, which wgpu's own C library
/// has not got.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_has_ext_backend() -> u32 {
    1
}
/// Size and alignment of every struct here, for the test in wgpu_tests.blood.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_layout_report(out: *mut [u32; 16]) {
    macro_rules! sizes {
        ($($t:ty),*) => { [$(size_of::<$t>() as u32, align_of::<$t>() as u32),*] };
    }
    // SAFETY: the caller's promise.
    unsafe { put(out, sizes!(CardMemory, Limits, AdapterInfo, SurfaceConfig, DxilStats, RowCopy, SurfaceExtras, TlasInstance)) };
}

/// Only Direct3D 12 has a cache of compiled shaders: see dxil_cache.rs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_dxil_global_stats(out: *mut DxilStats) {
    #[cfg(windows)]
    let stats = dxil_cache::total();
    #[cfg(not(windows))]
    let stats = DxilStats::default();
    // SAFETY: the caller's promise.
    unsafe { put(out, stats) };
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_dxil_thread_stats(out: *mut DxilStats) {
    #[cfg(windows)]
    let stats = dxil_cache::here();
    #[cfg(not(windows))]
    let stats = DxilStats::default();
    // SAFETY: the caller's promise.
    unsafe { put(out, stats) };
}
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_dxil_is_available() -> u32 {
    #[cfg(windows)]
    return dxil_cache::available().into();
    #[cfg(not(windows))]
    0
}

const LOST: [&str; 4] = ["parent device is lost", "device is lost", "device lost", "devicelost"];
/// Whether a message of wgpu says that the card is gone.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_msg_is_device_lost(message: *const u8, len: usize) -> u32 {
    // SAFETY: the caller's promise.
    let text = String::from_utf8_lossy(unsafe { list(message, len) }).to_lowercase();
    u32::from(LOST.iter().any(|w| text.contains(w)))
}

/// How to read an image back in parts that fit in one buffer. -1 for no image at
/// all and -2 where not even one row fits.
fn plan(width: u32, height: u32, bytes: u32, most: u64) -> Result<RowCopy, i32> {
    let tight = width.checked_mul(bytes).filter(|&n| n > 0 && height > 0).ok_or(-1)?;
    let row = tight.checked_next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT).ok_or(-1)?;
    let most = if most == 0 { u64::MAX } else { most };
    let rows = (most / u64::from(row)).min(u64::from(height)) as u32;
    if rows == 0 {
        return Err(-2);
    }
    Ok(RowCopy { bytes_per_row: row, tight_row_bytes: tight, rows_per_stripe: rows, stripe_count: height.div_ceil(rows) })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_plan_row_copy(width: u32, height: u32, bytes: u32, most: u64, out: *mut RowCopy) -> i32 {
    match plan(width, height, bytes, most) {
        Ok(plan) if !out.is_null() => {
            // SAFETY: the caller's promise.
            unsafe { put(out, plan) };
            0
        }
        Ok(_) => -1,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn pe_wgpu_context_create(
    backends: u32,
    flags: u32,
    dx12_compiler: u32,
    dxc_path: *const u8,
    dxc_path_len: usize,
    surface_kind: u32,
    surface_a: u64,
    surface_b: u64,
    software: u32,
    features: u32,
    memory_hint: u32,
) -> u64 {
    // SAFETY: the caller's promise.
    let dxc = std::str::from_utf8(unsafe { list(dxc_path, dxc_path_len) }).ok().filter(|p| dx12_compiler == 1 && !p.is_empty());
    let wanted = Wanted { backends, flags, dxc, window: (surface_kind, surface_a, surface_b), software: software != 0, features, little_memory: memory_hint == 1 };
    // SAFETY: the caller keeps the window for as long as the context.
    match unsafe { Context::open(&wanted) } {
        Ok(c) => {
            let mut all = CONTEXTS.write().unwrap();
            let at = all.iter().position(Option::is_none).unwrap_or_else(|| {
                all.push(None);
                all.len() - 1
            });
            all[at] = Some(Arc::new(c));
            at as u64 + 1
        }
        Err(why) => {
            *REFUSED.lock().unwrap() = why;
            0
        }
    }
}
/// Why the last context did not open.
static REFUSED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_destroy(id: u64) {
    let gone = usize::try_from(id.wrapping_sub(1)).ok().and_then(|at| CONTEXTS.write().unwrap().get_mut(at)?.take());
    drop(gone);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_adapter_info(id: u64, out: *mut AdapterInfo) -> i32 {
    let Some(c) = context(id).filter(|_| !out.is_null()) else { return -1 };
    let mut name = [0; 96];
    let text = c.info.name.as_bytes();
    let len = text.len().min(name.len());
    name[..len].copy_from_slice(&text[..len]);
    let info = AdapterInfo {
        backend: match c.info.backend {
            w::Backend::Vulkan => 1,
            w::Backend::Metal => 2,
            w::Backend::Dx12 => 4,
            _ => 0,
        },
        card_kind: kind(&c.info),
        vendor_id: c.info.vendor,
        device_id: c.info.device,
        // The high byte carries the granted color attachment budget. Match raw.blood.
        features: c.features | (c.device.limits().max_color_attachment_bytes_per_sample.min(255) << 24),
        name_len: len as u32,
        name,
    };
    // SAFETY: the caller's promise.
    unsafe { put(out, info) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_limits(id: u64, out: *mut Limits) -> i32 {
    let Some(c) = context(id).filter(|_| !out.is_null()) else { return -1 };
    let l = c.device.limits();
    let limits = Limits {
        max_buffer_size: l.max_buffer_size,
        max_storage_buffer_binding_size: l.max_storage_buffer_binding_size,
        max_uniform_buffer_binding_size: l.max_uniform_buffer_binding_size,
        max_texture_dimension_2d: l.max_texture_dimension_2d,
        max_storage_buffers_per_stage: l.max_storage_buffers_per_shader_stage,
        max_sampled_textures_per_stage: l.max_sampled_textures_per_shader_stage,
        max_compute_workgroups_per_dim: l.max_compute_workgroups_per_dimension,
        max_tlas_instance_count: l.max_tlas_instance_count,
        max_texture_array_layers: l.max_texture_array_layers,
    };
    // SAFETY: the caller's promise.
    unsafe { put(out, limits) };
    0
}

/// One of `CARD_*` in raw.blood.
fn kind(info: &w::AdapterInfo) -> u32 {
    match info.device_type {
        w::DeviceType::DiscreteGpu => 1,
        // Apple's cards share all memory with the processor.
        w::DeviceType::IntegratedGpu if info.backend == w::Backend::Metal => 2,
        w::DeviceType::IntegratedGpu => 3,
        w::DeviceType::Cpu => 4,
        _ => 0,
    }
}
/// What the card has, may give and has given. -3 where the driver does not say,
/// and on macOS, which is asked in metal_vram.blood.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_card_memory(id: u64, out: *mut CardMemory) -> i32 {
    let Some(c) = context(id).filter(|_| !out.is_null()) else { return -1 };
    #[cfg(any(windows, target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let card = card::read(&c.adapter, kind(&c.info));
    #[cfg(not(any(windows, target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let card = { drop(c); None };
    let known = card.is_some();
    // SAFETY: the caller's promise.
    unsafe { put(out, card.unwrap_or_default()) };
    if known { 0 } else { -3 }
}

#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_is_device_lost(id: u64) -> u32 {
    context(id).map_or(1, |c| u32::from(c.is_lost()))
}

/// Toggle detailed timestamps without replacing the device or losing pending frames.
/// Returns zero if this card cannot measure pass timings.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_measure_gpu(id: u64, on: u32) -> u32 {
    let Some(context) = context(id) else { return 0 };
    let Some(clock) = context.timing.as_ref() else { return 0 };
    clock.measure(on != 0);
    1
}

/// The first error of the last stream of a context and the last one after it, or
/// why none opened for context 0. Answers its
/// whole length without room for it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_last_error(id: u64, out: *mut u8, cap: usize) -> u64 {
    let text = if id == 0 { REFUSED.lock().unwrap().clone() } else { context(id).map(|c| c.errors.lock().unwrap().text()).unwrap_or_default() };
    // SAFETY: the caller's promise.
    let room = unsafe { room(out, cap) };
    // The drawing of a refused shader has signs of several bytes.
    let n = text.floor_char_boundary(room.len());
    room[..n].copy_from_slice(&text.as_bytes()[..n]);
    if room.is_empty() { text.len() as u64 } else { n as u64 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_surface_info(id: u64, hdr: u32, out: *mut SurfaceInfo) -> i32 {
    // SAFETY: the caller supplies writable storage for one result.
    let (Some(c), Some(out)) = (context(id), unsafe { out.as_mut() }) else { return -1 };
    let Some(info) = c.surface_info(hdr != 0) else { return -2 };
    *out = info;
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_configure_surface(id: u64, config: *const SurfaceConfig) -> i32 {
    // SAFETY: the caller's promise.
    let (Some(c), Some(s)) = (context(id), unsafe { config.as_ref() }) else { return -1 };
    if c.is_lost() {
        return -1;
    }
    let done = c.configure((s.width, s.height), s.format, s.usage, s.present_mode, s.alpha_mode, s.color_space, s.max_latency);
    if done { 0 } else { -2 }
}

/// Timings for the last desktop draw. Only the time acquiring an image
/// after the scene was submitted is included here. The caller measures
/// the wait at begin itself, before it starts recording.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Handoff {
    pub late_acquire_ns: u64,
    pub submit_ns: u64,
    pub present_ns: u64,
    pub scene: u64,
    pub submitted: u64,
    pub offscreen: u32,
    pub late: u32,
}

/// Enforce the configured frames-in-flight limit. A draw may defer taking
/// the image until SCENE_READY if its last draw reached the window.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_begin_window(id: u64, direct: u32, scripted: u32) -> i32 {
    context(id).map_or(3, |c| c.begin_window(direct != 0, scripted != 0) as i32)
}

/// Return IMAGE_READY, IMAGE_NOT_NOW, IMAGE_OUTDATED, or IMAGE_GONE, as
/// for context_window_image. The status includes a late surface refusal.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_handoff(id: u64, out: *mut Handoff) -> i32 {
    // SAFETY: the caller supplies writable storage for one result.
    let (Some(c), Some(out)) = (context(id), unsafe { out.as_mut() }) else { return 3 };
    let (status, handoff) = c.handoff();
    *out = handoff;
    status as i32
}

/// Whether the next frame has an image of the window to draw into, and takes it: 0 yes,
/// 1 not now, 2 after the window was configured again, 3 not with this context.
/// Without this call a frame takes the image itself, and one that gets none is an error.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_window_image(id: u64) -> i32 {
    context(id).map_or(3, |c| c.take_image() as i32)
}

/// Wait for a submission, or for all of them with 0.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_poll_timeout(id: u64, submission: u64, milliseconds: u32) -> i32 {
    context(id).map_or(2, |c| c.poll(submission, Duration::from_millis(milliseconds.into())))
}

/// How many submissions were sent, and up to which one the card has finished them.
/// Never waits. After a loss everything counts as done.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_submissions(id: u64, out: *mut Submissions) -> i32 {
    let Some(c) = context(id).filter(|_| !out.is_null()) else { return -1 };
    let (sent, done) = c.progress();
    // SAFETY: the caller's promise.
    unsafe { put(out, Submissions { sent, done }) };
    0
}

/// Why Direct3D 12 lost the device, 0 while it has not. -3 where something else
/// draws.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_context_dx12_removed_reason(id: u64, out: *mut u32) -> i32 {
    let Some(c) = context(id).filter(|_| !out.is_null()) else { return -1 };
    #[cfg(windows)]
    let reason = loss::reason(&c.device);
    #[cfg(not(windows))]
    let reason = { drop(c); None };
    // SAFETY: the caller's promise.
    unsafe { put(out, reason.unwrap_or(0)) };
    if reason.is_some() { 0 } else { -3 }
}
/// Lose the device as if the card had gone, for tests. -3 where that is not possible.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_context_dx12_remove_device(id: u64) -> i32 {
    let Some(c) = context(id) else { return -1 };
    #[cfg(windows)]
    let gone = loss::remove(&c.device);
    #[cfg(not(windows))]
    let gone = { drop(c); false };
    if gone { 0 } else { -3 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_compile_wgsl(id: u64, label: *const u8, label_len: usize, code: *const u8, len: usize) -> i32 {
    // SAFETY: the caller's promise.
    let (label, code) = unsafe { (std::str::from_utf8(list(label, label_len)), std::str::from_utf8(list(code, len))) };
    let (Some(c), Ok(code)) = (context(id), code) else { return -1 };
    if c.is_lost() {
        return -1;
    }
    if let Ok(lbl) = label {
        if lbl == "__pe_present:defer" {
            c.present_deferred.store(true, Relaxed);
            return 0;
        }
        if lbl == "__pe_present:now" {
            c.present_deferred.store(false, Relaxed);
            return 0;
        }
        if lbl == "__pe_capture:arm" {
            c.capture_armed.store(true, Relaxed);
            return 0;
        }
        if lbl == "__pe_ray_probes:off" {
            *c.ray_probes.lock().unwrap() = None;
            return 0;
        }
        if let Some(rest) = lbl.strip_prefix("__pe_ray_probes:") {
            let mut parts = rest.split(':');
            let (Some(tlas_id), Some(rows_id)) = (parts.next().and_then(|s| s.parse::<u32>().ok()), parts.next().and_then(|s| s.parse::<u32>().ok())) else {
                return -1;
            };
            if code.is_empty() {
                return -1;
            }
            c.errors.lock().unwrap().start();
            if c.shader(Some("probe traversal"), code).is_some() {
                *c.ray_probes.lock().unwrap() = Some(context::RayProbeHook {
                    tlas_id,
                    rows_id,
                    hw_wgsl: code.to_owned(),
                    probe_module_id: None,
                    probe_pipe_id: None,
                });
                return 0;
            }
            return -2;
        }
    }
    if code.is_empty() {
        return -1;
    }
    c.errors.lock().unwrap().start();
    if c.shader(label.ok(), code).is_some() { 0 } else { -2 }
}

/// Run a stream on the thread that owns the card. -1 for a card that is gone and
/// -2 for a stream that ends in the middle of a command.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_execute_stream(id: u64, words: *const u32, word_count: usize, payload: *const u8, payload_len: usize, out: *mut Report) -> i32 {
    let mut report = Report::default();
    let Some(c) = context(id).filter(|c| !c.is_lost()) else { return -1 };
    // SAFETY: the caller's promise.
    let (words, payload) = unsafe { (list(words, word_count), list(payload, payload_len)) };
    let done = stream::execute(&c, words, payload, &mut report);
    // SAFETY: the caller's promise.
    unsafe { put(out, report) };
    if done.is_ok() { 0 } else { -2 }
}

/// Make a command list from a stream, on any thread. Command 64 sends it off.
/// Answers its number, or 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_record_stream(id: u64, words: *const u32, word_count: usize, payload: *const u8, payload_len: usize, out: *mut Report) -> u64 {
    let mut report = Report::default();
    let Some(c) = context(id).filter(|c| !c.is_lost()) else { return 0 };
    // SAFETY: the caller's promise.
    let (words, payload) = unsafe { (list(words, word_count), list(payload, payload_len)) };
    let made = stream::record(&c, words, payload, &mut report);
    // SAFETY: the caller's promise.
    unsafe { put(out, report) };
    let Ok(Some(made)) = made else { return 0 };
    let number = c.next.fetch_add(1, Relaxed);
    c.lists.lock().unwrap().insert(number, made);
    number
}

/// Copy the answer to a request. -3 while there is none, -4 where the card gave
/// none, -2 where `cap` is too small, and its length without room for it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_take_readback(id: u64, request: u32, out: *mut u8, cap: usize) -> i64 {
    let Some(c) = context(id) else { return -1 };
    if request == timing::REQ_RAY_DEVICE_ERROR {
        let guard = c.ray_device_error.lock().unwrap();
        let Some(msg) = guard.as_deref() else { return -3 };
        let bytes = msg.as_bytes();
        if out.is_null() || cap == 0 {
            return bytes.len() as i64;
        }
        if cap < bytes.len() {
            return -2;
        }
        // SAFETY: the caller's promise.
        let room = unsafe { room(out, cap) };
        room[..bytes.len()].copy_from_slice(bytes);
        return bytes.len() as i64;
    }
    let _ = c.device.poll(w::PollType::Poll);
    let answers = &mut c.readbacks.lock().unwrap().ready;
    if matches!(request, timing::REQ_GPU_TIMINGS | timing::REQ_GPU_TIMELINE) && !answers.contains_key(&request) {
        if let Some(bytes) = c.timing.as_ref().and_then(|t| t.drain_bytes(request == timing::REQ_GPU_TIMELINE)) {
            answers.insert(request, Ok(bytes));
        }
    }
    if request == timing::REQ_SCREEN_TIMINGS && !answers.contains_key(&request) {
        if let Some(bytes) = c.timing.as_ref().and_then(|t| t.drain_screen_bytes()) {
            answers.insert(request, Ok(bytes));
        }
    }
    let len = match answers.get(&request) {
        None => return -3,
        Some(Err(())) => {
            answers.remove(&request);
            return -4;
        }
        Some(Ok(bytes)) => bytes.len(),
    };
    if out.is_null() || cap == 0 {
        return len as i64;
    }
    if cap < len {
        return -2;
    }
    if let Some(Ok(bytes)) = answers.remove(&request) {
        // SAFETY: the caller's promise.
        let room = unsafe { room(out, cap) };
        room[..len].copy_from_slice(&bytes);
    }
    len as i64
}

/// The image that stands for the window of a context without one, in tight rows.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pe_wgpu_read_headless_pixels(id: u64, out: *mut u8, cap: usize, width: *mut u32, height: *mut u32) -> i32 {
    let Some(c) = context(id).filter(|c| !c.is_lost()) else { return -1 };
    let Some(image) = c.window.lock().unwrap().image.as_ref().map(|(t, _)| t.clone()) else { return -1 };
    // SAFETY: the caller's promise.
    unsafe {
        put(width, image.width());
        put(height, image.height());
    }
    let Some(bytes) = image.format().block_copy_size(None) else { return -2 };
    let Ok(plan) = plan(image.width(), image.height(), bytes, c.device.limits().max_buffer_size) else { return -2 };
    let tight = plan.tight_row_bytes as usize;
    // SAFETY: the caller's promise.
    let out = unsafe { room(out, cap) };
    if out.len() < tight * image.height() as usize {
        return -3;
    }
    let size = u64::from(plan.bytes_per_row) * u64::from(plan.rows_per_stripe);
    let usage = w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ;
    let Some(buffer) = c.checked(|| c.device.create_buffer(&w::BufferDescriptor { label: Some("picture"), size, usage, mapped_at_creation: false })) else { return -4 };
    for (part, rows) in out[..tight * image.height() as usize].chunks_mut(tight * plan.rows_per_stripe as usize).enumerate() {
        let n = (rows.len() / tight) as u32;
        let sent = c.checked(|| {
            let mut encoder = c.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                w::TexelCopyTextureInfo { texture: &image, mip_level: 0, origin: w::Origin3d { x: 0, y: part as u32 * plan.rows_per_stripe, z: 0 }, aspect: w::TextureAspect::All },
                w::TexelCopyBufferInfo { buffer: &buffer, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(plan.bytes_per_row), rows_per_image: Some(n) } },
                w::Extent3d { width: image.width(), height: n, depth_or_array_layers: 1 },
            );
            c.submit_now([encoder.finish()])
        });
        if sent.is_none() {
            return -5;
        }
        buffer.map_async(w::MapMode::Read, .., |_| {});
        if c.device.poll(w::PollType::wait_indefinitely()).is_err() {
            return -6;
        }
        let Ok(mapped) = buffer.get_mapped_range(..) else { return -6 };
        for (to, from) in rows.chunks_mut(tight).zip(mapped.chunks(plan.bytes_per_row as usize)) {
            to.copy_from_slice(&from[..tight]);
        }
        drop(mapped);
        buffer.unmap();
    }
    0
}

/// Forget everything that a context made, and its answers.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_clear_resources(id: u64) {
    if let Some(c) = context(id) {
        c.slots.write().unwrap().clear();
        c.readbacks.lock().unwrap().clear();
        c.lists.lock().unwrap().clear();
        *c.ray_probes.lock().unwrap() = None;
        c.present_deferred.store(false, Relaxed);
        c.capture_armed.store(false, Relaxed);
        if let Some(t) = &c.timing {
            t.reset();
        }
    }
}

/// Contexts that open after this count work that the system broke off.
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_broken_off_listen() {
    broken_off::LISTENS.store(true, Relaxed);
}
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_broken_off_is_listening() -> u32 {
    broken_off::LISTENS.load(Relaxed).into()
}
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_broken_off_total() -> u32 {
    broken_off::TOTAL.load(Relaxed)
}
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_broken_off_context_count(id: u64) -> u32 {
    context(id).map_or(0, |c| c.broken_off.load(Relaxed))
}
#[unsafe(no_mangle)]
pub extern "C" fn pe_wgpu_broken_off_inject_for_test(id: u64, count: u32) {
    // Without a card the loss still counts for the program.
    let nowhere = std::sync::atomic::AtomicU32::new(0);
    broken_off::note(context(id).as_ref().map_or(&nowhere, |c| &c.broken_off), count);
}
