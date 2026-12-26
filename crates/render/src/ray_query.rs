//! Hardware ray queries for traced probes, reflection-probe rays, forward
//! glossy reflections, and proxy lamp shadow rays of the desktop player.
//! Where the adapter offers `EXPERIMENTAL_RAY_QUERY`, the traced rows of
//! traced.rs also become one bottom-level structure per model and a top-level
//! structure of their active placements (supporting fast per-frame TLAS-only
//! refit without rebuilding static BLASes), and both `probes.wgsl` and
//! `main.wgsl` trace through `shaders/trace_native.wgsl`. The browser Wasm
//! build stays strictly on the portable `trace_walk.wgsl` software walk.
//!
//! A device that cannot trace in hardware takes the walk for the session:
//! one whose request with ray queries fails is requested again without
//! them, and one whose probe pipeline or structures fail keeps its device
//! and drops the structures. If only fragment-stage ray queries fail on an
//! adapter, probes keep hardware ray queries while forward falls back to the
//! software walk. `path` says which, and why. `PSYCHOENGINE_RAY_QUERY=off`
//! keeps the walk everywhere, for comparison; `fail-device`, `fail-pipeline`
//! and `fail-build` make that step fail on purpose, for tests.
//!
//! On Metal everything takes the walk by choice, see `pays`.
//! `PSYCHOENGINE_RAY_QUERY=on` traces the probes in hardware there, and
//! `forward` the forward pass too.
use crate::traced::Mesh;
use art::trace::{Row, ROW_BYTES};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use w::BufferUsages as B;
use wgpu as w;

const RAY_QUERY: w::Features = w::Features::EXPERIMENTAL_RAY_QUERY;

/// What `PSYCHOENGINE_RAY_QUERY` asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    /// Nothing: ray queries where they pay.
    Auto,
    /// Trace the probes in hardware wherever the adapter can.
    On,
    Off,
    /// Trace the forward pass in hardware even where that does not pay.
    Forward,
    /// Make one step fail on purpose.
    Fail(Step),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Device,
    Pipeline,
    Build,
}
fn parse(value: Option<&str>) -> Switch {
    match value.map(str::to_lowercase).as_deref() {
        Some("0" | "off" | "false" | "no") => Switch::Off,
        Some("1" | "on" | "true" | "yes") => Switch::On,
        Some("forward") => Switch::Forward,
        Some("fail-device") => Switch::Fail(Step::Device),
        Some("fail-pipeline") => Switch::Fail(Step::Pipeline),
        Some("fail-build") => Switch::Fail(Step::Build),
        _ => Switch::Auto,
    }
}
fn switch() -> Switch {
    parse(std::env::var("PSYCHOENGINE_RAY_QUERY").ok().as_deref())
}
fn forced(step: Step) -> bool {
    switch() == Switch::Fail(step)
}

/// Why a device's probe rays trace as they do.
#[derive(Clone, Debug, PartialEq)]
pub enum Path {
    /// The adapter offers ray queries and the probe rays use them.
    Hardware,
    /// The adapter does not offer them.
    NotOffered,
    /// The adapter offers them, but the walk is the better choice there.
    PassedOver,
    /// `PSYCHOENGINE_RAY_QUERY=off`.
    SwitchedOff,
    /// The device request with them failed; the device was requested without them.
    DeviceFailed(String),
    /// The device has them, but the probe pipeline that uses them failed.
    PipelineFailed(String),
    /// Creating or building the acceleration structures failed.
    BuildFailed(String),
}
impl Path {
    pub fn hardware(&self) -> bool {
        *self == Path::Hardware
    }
    /// For the renderer's report: which path, whether the adapter offers
    /// ray queries, and why the walk is in use.
    pub fn report(&self) -> Value {
        let (state, reason) = match self {
            Path::Hardware => ("in use", None),
            Path::NotOffered => ("not offered", None),
            Path::PassedOver => ("passed over", Some("On Metal the walk is about as fast and takes much less memory. PSYCHOENGINE_RAY_QUERY=on uses ray queries.")),
            Path::SwitchedOff => ("switched off", Some("PSYCHOENGINE_RAY_QUERY=off")),
            Path::DeviceFailed(e) => ("device creation failed", Some(e.as_str())),
            Path::PipelineFailed(e) => ("pipeline failed", Some(e.as_str())),
            Path::BuildFailed(e) => ("build failed", Some(e.as_str())),
        };
        json!({"path":if self.hardware(){"ray queries"}else{"walk"},"offered":*self!=Path::NotOffered,"state":state,"reason":reason})
    }
}

/// Per-device ray query state: `(device_key, path, forward_enabled)`.
static PATHS: Mutex<Vec<(u64, Path, bool)>> = Mutex::new(Vec::new());
fn key(d: &w::Device) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}
fn set(d: &w::Device, path: Path) {
    let k = key(d);
    let forward = path.hardware();
    let mut paths = PATHS.lock().unwrap();
    paths.retain(|(other, _, _)| *other != k);
    paths.push((k, path, forward));
}
fn set_forward(d: &w::Device, forward: bool) {
    let k = key(d);
    let mut paths = PATHS.lock().unwrap();
    if let Some(entry) = paths.iter_mut().find(|(other, _, _)| *other == k) {
        entry.2 = forward && entry.1.hardware();
    } else {
        let p = if d.features().contains(RAY_QUERY) { Path::Hardware } else { Path::NotOffered };
        paths.push((k, p.clone(), forward && p.hardware()));
    }
}
/// Why the device's probe rays trace as they do. A device requested
/// elsewhere goes by its features.
pub fn path(d: &w::Device) -> Path {
    let known = PATHS.lock().unwrap().iter().find(|(k, _, _)| *k == key(d)).map(|(_, p, _)| p.clone());
    known.unwrap_or(if d.features().contains(RAY_QUERY) { Path::Hardware } else { Path::NotOffered })
}

/// Whether ray queries are worth having on a back end at all.
///
/// On Metal they are not. They take 0.7 GB more memory (M3 Max, macOS 27),
/// and the probes, which now rest most of the time, are a little slower with
/// them in small scenes and at most 0.25 ms a frame faster in a large game.
///
/// On Vulkan and Direct3D 12 they are (RTX 4090 Laptop, Windows 11): the
/// probes are faster in every scene measured, by up to 0.25 ms a frame, for at
/// most 45 MiB more of the card's memory. See docs/mesh-tracing.md.
fn pays(backend: w::Backend, switch: Switch) -> bool {
    match switch {
        Switch::Off => false,
        Switch::Auto => backend != w::Backend::Metal,
        Switch::On | Switch::Forward | Switch::Fail(_) => true,
    }
}
/// Whether to request ray queries from an adapter.
pub fn wanted(adapter: &w::Adapter) -> bool {
    adapter.features().contains(RAY_QUERY) && pays(adapter.get_info().backend, switch())
}
/// Whether the device traces probe rays in hardware.
pub fn enabled(d: &w::Device) -> bool {
    d.features().contains(RAY_QUERY) && path(d).hardware()
}
/// Whether the forward pass uses them as well where the probes do.
///
/// On Metal it does not. For one fragment pipeline with a ray query the
/// driver sets aside 1.4 to 1.5 GB (M3 Max, macOS 27), whatever the scene or
/// the size of the picture, and the first frame has to find it. The pass is
/// also slower than with the walk in every scene measured.
///
/// On Vulkan and Direct3D 12 it does. A frame with many reflections is 1.6 to
/// 3.6 ms shorter. One with hardly any is up to 0.25 ms longer, mainly as a
/// shader with a ray query is slower even when it traces nothing.
fn forward_pays(backend: w::Backend, switch: Switch) -> bool {
    backend != w::Backend::Metal || switch == Switch::Forward
}
/// Whether the device also traces forward reflections & proxy lamp shadows in hardware.
pub fn forward_enabled(d: &w::Device) -> bool {
    if !enabled(d) || !forward_pays(d.adapter_info().backend, switch()) {
        return false;
    }
    PATHS
        .lock()
        .unwrap()
        .iter()
        .find(|(k, _, _)| *k == key(d))
        .map_or(true, |(_, _, fwd)| *fwd)
}
/// Full per-device report for `report().device.rayQueryPath`, including which
/// stages currently execute through hardware ray queries.
pub fn device_report(d: &w::Device) -> Value {
    let mut rep = path(d).report();
    let stages = if forward_enabled(d) {
        json!(["probes", "reflections", "lampShadows"])
    } else if enabled(d) {
        json!(["probes"])
    } else {
        json!([])
    };
    rep["stages"] = stages;
    rep
}

/// Request the device, with ray queries where `descriptor` asks for them.
/// If that request fails, request it again without them: the probe rays
/// then take the walk.
pub async fn request_device(adapter: &w::Adapter, mut descriptor: w::DeviceDescriptor<'_>) -> Result<(w::Device, w::Queue), w::RequestDeviceError> {
    let offered = adapter.features().contains(RAY_QUERY);
    if !descriptor.required_features.contains(RAY_QUERY) {
        let (d, q) = match crate::broken_off::request_device(adapter, &descriptor).await {
            Ok(pair) => pair,
            Err(_) => {
                descriptor.required_limits = w::Limits::default();
                crate::broken_off::request_device(adapter, &descriptor).await?
            }
        };
        set(&d, match (offered, switch()) {
            (false, _) => Path::NotOffered,
            (true, Switch::Off) => Path::SwitchedOff,
            (true, _) => Path::PassedOver,
        });
        return Ok((d, q));
    }
    let mut with = descriptor.clone();
    // SAFETY: wgpu asks the caller to accept that its experimental ray
    // queries may have bugs. They trace only the probe update pass,
    // and PSYCHOENGINE_RAY_QUERY=off turns them off.
    with.experimental_features = unsafe { w::ExperimentalFeatures::enabled() };
    with.required_limits = with.required_limits.clone().using_acceleration_structure_values(adapter.limits());
    if forced(Step::Device) {
        // A limit no adapter meets, so the request fails as a real one would.
        with.required_limits.max_texture_dimension_2d = u32::MAX;
    }
    match crate::broken_off::request_device(adapter, &with).await {
        Ok((d, q)) => {
            set(&d, Path::Hardware);
            Ok((d, q))
        }
        Err(failure) => {
            descriptor.required_features.remove(RAY_QUERY);
            let (d, q) = match crate::broken_off::request_device(adapter, &descriptor).await {
                Ok(pair) => pair,
                Err(_) => {
                    descriptor.required_limits = w::Limits::default();
                    crate::broken_off::request_device(adapter, &descriptor).await?
                }
            };
            set(&d, Path::DeviceFailed(failure.to_string()));
            Ok((d, q))
        }
    }
}

/// Errors of the device work `f` does, caught instead of reaching the
/// device's handler. Native error scopes resolve at once.
pub(crate) fn caught<T>(d: &w::Device, f: impl FnOnce() -> T) -> (T, Option<String>) {
    let scopes = [w::ErrorFilter::Validation, w::ErrorFilter::OutOfMemory, w::ErrorFilter::Internal].map(|filter| d.push_error_scope(filter));
    let value = crate::pipeline_batch::recoverable(f);
    let mut first = None;
    for scope in scopes.into_iter().rev() {
        let mut future = std::pin::pin!(scope.pop());
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let error = loop {
            if let std::task::Poll::Ready(e) = future.as_mut().poll(&mut cx) {
                break e;
            }
            std::thread::yield_now();
        };
        first = first.or(error.map(|e| e.to_string()));
    }
    (value, first)
}

/// The probe update pipeline: through ray queries where the device traces
/// in hardware and the pipeline builds, otherwise the walk. A failed build
/// moves the device to the walk for the session.
pub fn probe_pipeline(d: &w::Device) -> w::ComputePipeline {
    let source = world::wgsl!("shaders/probes.wgsl");
    let walk = || crate::gpu::cs(d, &crate::gpu::shader(d, "probe traversal", source, true), "update_probes");
    if !enabled(d) {
        return walk();
    }
    let mut linked = crate::gpu::shader_source::link_ray_query(source);
    if forced(Step::Pipeline) {
        linked.push_str("\nfn forced_failure()->u32{return 1.5;}\n");
    }
    let (pipeline, failure) = caught(d, || {
        let module = crate::gpu::module(d, "probe traversal with ray queries", linked);
        crate::gpu::cs(d, &module, "update_probes")
    });
    match failure {
        None => pipeline,
        Some(e) => {
            set(d, Path::PipelineFailed(e));
            walk()
        }
    }
}

/// Compile the forward lighting shader and build its pipelines with hardware
/// ray queries (for glossy reflections and proxy lamp shadow rays) where the
/// device supports them, falling back cleanly to the software walk inside an
/// error scope if fragment-stage ray queries fail on an adapter.
pub fn forward_module_and_build<T>(d: &w::Device, src: &str, build: impl Fn(&w::ShaderModule) -> T) -> (T, bool) {
    let walk = || {
        let module = crate::gpu::shader(d, "forward lighting", src, true);
        (build(&module), false)
    };
    if !forward_enabled(d) || forced(Step::Pipeline) {
        return walk();
    }
    let linked = crate::gpu::shader_source::link_ray_query(src);
    let (result, failure) = caught(d, || {
        let module = crate::gpu::module(d, "forward lighting with ray queries", linked);
        build(&module)
    });
    match failure {
        None => (result, true),
        Some(_) => {
            set_forward(d, false);
            walk()
        }
    }
}

/// The trace of the pass for glossy surfaces, through ray queries where the
/// forward pass has them, and whether it is. If it fails, only this one walks.
pub fn glossy_pipeline(d: &w::Device, source: &str, walk: impl FnOnce() -> w::ComputePipeline) -> (w::ComputePipeline, bool) {
    if !forward_enabled(d) || forced(Step::Pipeline) {
        return (walk(), false);
    }
    let linked = crate::gpu::shader_source::link_ray_query(source);
    let (pipeline, failure) = caught(d, || {
        let module = crate::gpu::module(d, "glossy reflections with ray queries", linked);
        crate::gpu::cs(d, &module, "glossy_trace")
    });
    if failure.is_none() { (pipeline, true) } else { (walk(), false) }
}

/// Compile a per-Master custom material shader module and build its pipelines,
/// recording exact module compile timings and falling back to the software walk
/// if fragment-stage ray queries fail on an adapter.
pub fn custom_module_and_build<T>(
    d: &w::Device,
    label: &str,
    src: &str,
    want_ray_queries: bool,
    disable_derivative_uniformity: bool,
    build: impl Fn(&w::ShaderModule, crate::pipeline_batch::CompileRecord, bool) -> T,
) -> T {
    let walk = || {
        let linked = crate::gpu::shader_source::link_custom(src, true, disable_derivative_uniformity);
        let (module, rec) = crate::pipeline_batch::module_timed(d, label, linked);
        build(&module, rec, false)
    };
    if !want_ray_queries || !forward_enabled(d) || forced(Step::Pipeline) {
        return walk();
    }
    let linked = crate::gpu::shader_source::link_ray_query_custom(src, disable_derivative_uniformity);
    let rq_label = format!("{label} (ray queries)");
    let (result, failure) = caught(d, || {
        let (module, rec) = crate::pipeline_batch::module_timed(d, &rq_label, linked);
        build(&module, rec, true)
    });
    match failure {
        None => result,
        Some(_) => {
            set_forward(d, false);
            walk()
        }
    }
}

/// What a build reads and the structures do not keep.
struct Staged {
    vertices: Option<w::Buffer>,
    rows: w::Buffer,
}

pub struct Scene {
    device: w::Device,
    tlas: w::Tlas,
    slots: usize,
    /// One row per dense active placement slot, with its tint and emission, then
    /// every model's triangle rows in the order of its geometry.
    rows: w::Buffer,
    blas: Vec<(w::Blas, w::BlasTriangleGeometrySizeDescriptor)>,
    firsts: Vec<u32>,
    /// Models that others have replaced. wgpu keeps those of the last build
    /// alone alive, and frees them as it submits the next one, although an
    /// earlier frame may still trace them. `build` lets go of them in time.
    replaced: RefCell<Vec<w::Blas>>,
    fits: bool,
    staged: RefCell<Option<Staged>>,
    pending_instance_rows: RefCell<Option<Vec<Row>>>,
    pending_triangle_rows: RefCell<Option<Vec<Row>>>,
    pending: Cell<bool>,
    tlas_dirty: Cell<bool>,
    blas_builds: Cell<u64>,
    tlas_refits: Cell<u64>,
    pub models: usize,
    pub instances: usize,
    pub triangles: usize,
    pub bytes: usize,
    pub reason: Option<String>,
    /// Why creating or building the structures failed. The renderer then
    /// drops the scene and the probe/forward rays take the walk.
    failed: RefCell<Option<String>>,
}

impl Scene {
    /// Room for every triangle and placement a mesh of `rows` rows can hold,
    /// so a later install keeps the same bindings.
    pub fn new(d: &w::Device, rows: usize, mesh: &Mesh) -> Self {
        let slots = (rows.div_ceil(4) as u32).clamp(1, d.limits().max_tlas_instance_count.max(1));
        let ((tlas, buffer), failure) = caught(d, || {
            let tlas = d.create_tlas(&w::CreateTlasDescriptor {
                label: Some("traced placements"),
                max_instances: slots,
                flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: w::AccelerationStructureUpdateMode::Build,
            });
            (tlas, crate::gpu::empty(d, "traced triangles", B::STORAGE | B::COPY_DST, (slots as usize + rows.max(1)) * ROW_BYTES))
        });
        let mut scene = Self {
            device: d.clone(),
            tlas,
            slots: slots as usize,
            bytes: buffer.size() as usize,
            rows: buffer,
            blas: vec![],
            firsts: vec![],
            replaced: RefCell::new(vec![]),
            fits: false,
            staged: RefCell::new(None),
            pending_instance_rows: RefCell::new(None),
            pending_triangle_rows: RefCell::new(None),
            pending: Cell::new(false),
            tlas_dirty: Cell::new(false),
            blas_builds: Cell::new(0),
            tlas_refits: Cell::new(0),
            models: 0,
            instances: 0,
            triangles: 0,
            reason: None,
            failed: RefCell::new(None),
        };
        match failure {
            Some(e) => scene.fail(e),
            None => scene.install(mesh),
        }
        scene
    }
    /// Pack active instances densely into `tlas[0..active_count]` so
    /// `hit.instance_index` matches `traced_rows[0..active_count]` 1-to-1.
    fn pack_active_instances(&mut self, mesh: &Mesh) -> Vec<Row> {
        let mut active_rows: Vec<Row> = Vec::with_capacity(self.slots);
        let mut active_idx = 0usize;
        let instances = self.tlas.get_mut_slice(0..self.slots).expect("placement slots");
        for entry in instances.iter_mut() {
            *entry = None;
        }
        if self.fits {
            for p in mesh.placed.iter().filter(|p| p.active) {
                if active_idx >= self.slots || p.shape >= self.blas.len() {
                    break;
                }
                let m = p.world.transpose().to_cols_array();
                instances[active_idx] = Some(w::TlasInstance::new(
                    &self.blas[p.shape].0,
                    m[..12].try_into().unwrap(),
                    self.firsts[p.shape],
                    0xff,
                    0,
                    w::AccelerationStructureInstanceFlags::empty(),
                ));
                active_rows.push([p.tint.x, p.tint.y, p.tint.z, p.emission, 0., 0., 0., 0., 0., 0., 0., 0.]);
                active_idx += 1;
            }
        }
        self.instances = active_idx;
        active_rows
    }
    /// Stage the models and placements of `mesh` for `build` to build.
    pub fn install(&mut self, mesh: &Mesh) {
        let slots = self.slots;
        let mut rows: Vec<Row> = Vec::with_capacity(slots + mesh.triangles);
        rows.extend(
            mesh.placed
                .iter()
                .filter(|p| p.active)
                .map(|p| [p.tint.x, p.tint.y, p.tint.z, p.emission, 0., 0., 0., 0., 0., 0., 0., 0.]),
        );
        rows.resize(slots.max(rows.len()), [0.; 12]);
        let mut vertices: Vec<[f32; 3]> = Vec::with_capacity(mesh.triangles * 3);
        let mut firsts = Vec::with_capacity(mesh.shapes.len() + 1);
        for shape in 0..mesh.shapes.len() {
            firsts.push(rows.len() as u32);
            let slice = mesh.shape_slice(shape);
            let mut j = 0usize;
            while j < slice.len() {
                let count = slice[j][7] as usize;
                for t in &slice[j + 1..j + 1 + count] {
                    let v = [t[0], t[1], t[2]];
                    vertices.extend([v, [v[0] + t[4], v[1] + t[5], v[2] + t[6]], [v[0] + t[8], v[1] + t[9], v[2] + t[10]]]);
                    rows.push(*t);
                }
                j += 1 + count;
            }
        }
        firsts.push(rows.len() as u32);
        let fits = mesh.placed.len() <= slots && rows.len() * ROW_BYTES <= self.rows.size() as usize && rows.len() < 1 << 24;
        self.reason = (!fits).then(|| format!("{} placements and {} triangles exceed the level's room for ray queries", mesh.placed.len(), vertices.len() / 3));
        let device = self.device.clone();
        let ((blas, staged), failure) = caught(&device, || {
            let blas: Vec<_> = if fits { firsts.windows(2).map(|pair| self.model((pair[1] - pair[0]) * 3)).collect() } else { vec![] };
            let staged = fits.then(|| Staged {
                vertices: (!vertices.is_empty()).then(|| crate::gpu::upload(&device, "traced vertices", B::BLAS_INPUT, &vertices)),
                rows: crate::gpu::upload(&device, "traced triangles staged", B::COPY_SRC, &rows),
            });
            (blas, staged)
        });
        if let Some(e) = failure {
            self.fail(e);
            return;
        }
        let old = std::mem::replace(&mut self.blas, blas);
        self.replaced.borrow_mut().extend(old.into_iter().map(|(blas, _)| blas));
        self.firsts = firsts;
        self.fits = fits;
        let _ = self.pack_active_instances(mesh);
        self.models = self.blas.len();
        self.triangles = if fits { vertices.len() / 3 } else { 0 };
        *self.staged.borrow_mut() = staged;
        *self.pending_instance_rows.borrow_mut() = None;
        *self.pending_triangle_rows.borrow_mut() = None;
        self.pending.set(true);
        self.tlas_dirty.set(false);
    }
    /// Fast per-frame TLAS-only update when dynamic instances move, hide, show,
    /// or re-tint. Reuses all resident model BLASes with zero BLAS rebuilds.
    pub fn update_instances(&mut self, q: &w::Queue, mesh: &Mesh) {
        if self.failed() || !self.fits || self.blas.is_empty() {
            return;
        }
        let active_rows = self.pack_active_instances(mesh);
        if self.pending.get() {
            *self.pending_instance_rows.borrow_mut() = Some(active_rows);
        } else {
            if !active_rows.is_empty() {
                q.write_buffer(&self.rows, 0, bytemuck::cast_slice(&active_rows));
            }
            self.tlas_dirty.set(true);
        }
    }
    /// Update packed triangle albedo/emission rows in place (e.g. after coarse
    /// diffuse texture arrival) with zero BLAS or TLAS rebuilds. `shapes` are
    /// the models with a changed row, in order.
    pub fn update_triangle_rows(&self, q: &w::Queue, mesh: &Mesh, shapes: &[usize]) {
        if self.failed() || !self.fits || self.blas.is_empty() {
            return;
        }
        let gather = |shapes: std::ops::Range<usize>| {
            let mut rows: Vec<Row> = Vec::new();
            for shape in shapes {
                let slice = mesh.shape_slice(shape);
                let mut j = 0usize;
                while j < slice.len() {
                    let count = slice[j][7] as usize;
                    rows.extend_from_slice(&slice[j + 1..j + 1 + count]);
                    j += 1 + count;
                }
            }
            rows
        };
        if self.pending.get() {
            // The build that is still to come replaces every row.
            *self.pending_triangle_rows.borrow_mut() = Some(gather(0..mesh.shapes.len()));
            return;
        }
        for run in crate::traced::runs(shapes) {
            let first = self.firsts[run.start] as u64;
            q.write_buffer(&self.rows, first * ROW_BYTES as u64, bytemuck::cast_slice(&gather(run)));
        }
    }
    /// The buffer with the triangle rows and the first of them.
    #[cfg(test)]
    pub fn triangle_rows(&self) -> (&w::Buffer, usize) {
        (&self.rows, self.slots)
    }
    /// Give up on the structures: the device takes the walk for the session.
    fn fail(&self, reason: String) {
        if self.failed.borrow().is_none() {
            set(&self.device, Path::BuildFailed(reason.clone()));
            *self.failed.borrow_mut() = Some(reason);
        }
    }
    /// Whether creating or building the structures failed.
    pub fn failed(&self) -> bool {
        self.failed.borrow().is_some()
    }
    fn model(&self, vertex_count: u32) -> (w::Blas, w::BlasTriangleGeometrySizeDescriptor) {
        let size = w::BlasTriangleGeometrySizeDescriptor {
            vertex_format: w::VertexFormat::Float32x3,
            vertex_count,
            index_format: None,
            index_count: None,
            flags: w::AccelerationStructureGeometryFlags::OPAQUE,
        };
        let blas = self.device.create_blas(
            &w::CreateBlasDescriptor {
                label: Some("traced model"),
                flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: w::AccelerationStructureUpdateMode::Build,
            },
            w::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
        );
        (blas, size)
    }
    /// Build what `install` staged (full BLAS + TLAS) or refit ONLY the TLAS
    /// when dynamic instances moved, in a submission of its own ahead of the
    /// pass that traces it, so that a failure costs neither that pass's frame
    /// nor the session. Whether the structures are ready to trace.
    pub fn build(&self, q: &w::Queue) -> bool {
        self.build_marked(q, None)
    }
    /// The same, with its GPU time noted as `rayStructures`.
    pub(crate) fn build_marked(&self, q: &w::Queue, mut marks: Option<&mut crate::marks::Marks>) -> bool {
        if self.failed() {
            return false;
        }
        let full = self.pending.replace(false);
        let tlas_only = !full && self.tlas_dirty.replace(false);
        if !full && !tlas_only {
            return true;
        }
        let staged = if full { self.staged.take() } else { None };
        let ((), failure) = caught(&self.device, || {
            let mut e = self.device.create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some(if full { "traced structures" } else { "traced tlas refit" }),
            });
            if let Some(marks) = &mut marks {
                marks.ahead(&mut e, crate::gpu_parts::Name::Pass("rayStructures"));
            }
            if full {
                self.record(&mut e, staged.as_ref());
            } else {
                e.build_acceleration_structures(std::iter::empty(), std::iter::once(&self.tlas));
            }
            if let Some(marks) = &mut marks {
                marks.end(&mut e);
            }
            q.submit([e.finish()]);
        });
        let replaced = self.replaced.take();
        if !replaced.is_empty() {
            q.on_submitted_work_done(move || drop(replaced));
        }
        match failure {
            None => {
                if full {
                    self.blas_builds.set(self.blas_builds.get() + 1);
                    if let Some(inst) = self.pending_instance_rows.take()
                        && !inst.is_empty()
                    {
                        q.write_buffer(&self.rows, 0, bytemuck::cast_slice(&inst));
                    }
                    if let Some(tris) = self.pending_triangle_rows.take()
                        && !tris.is_empty()
                    {
                        q.write_buffer(&self.rows, (self.slots * ROW_BYTES) as u64, bytemuck::cast_slice(&tris));
                    }
                } else {
                    self.tlas_refits.set(self.tlas_refits.get() + 1);
                }
                true
            }
            Some(reason) => {
                self.fail(reason);
                false
            }
        }
    }
    fn record(&self, e: &mut w::CommandEncoder, staged: Option<&Staged>) {
        if let Some(s) = staged {
            e.copy_buffer_to_buffer(&s.rows, 0, &self.rows, 0, s.rows.size());
        }
        // Past the end of the vertices, so the build fails as a real one would.
        let mut first = if forced(Step::Build) { 1 << 24 } else { 0 };
        let entries: Vec<w::BlasBuildEntry> = match staged.and_then(|s| s.vertices.as_ref()) {
            None => vec![],
            Some(vertices) => self
                .blas
                .iter()
                .map(|(blas, size)| {
                    let entry = w::BlasBuildEntry {
                        blas,
                        geometry: w::BlasGeometries::TriangleGeometries(vec![w::BlasTriangleGeometry {
                            size,
                            vertex_buffer: vertices,
                            first_vertex: first,
                            vertex_stride: 12,
                            index_buffer: None,
                            first_index: None,
                            transform_buffer: None,
                            transform_buffer_offset: None,
                        }]),
                    };
                    first += size.vertex_count;
                    entry
                })
                .collect(),
        };
        e.build_acceleration_structures(entries.iter(), std::iter::once(&self.tlas));
    }
    /// Bindings 58 and 59 of the probe update pass.
    pub fn entries(&self) -> [w::BindGroupEntry<'_>; 2] {
        [w::BindGroupEntry { binding: 58, resource: self.tlas.as_binding() }, crate::gpu::buf(59, &self.rows)]
    }
    pub fn summary(&self) -> Value {
        json!({
            "models": self.models,
            "instances": self.instances,
            "triangles": self.triangles,
            "bytes": self.bytes,
            "blasBuilds": self.blas_builds.get(),
            "tlasRefits": self.tlas_refits.get(),
            "reason": self.reason,
            "failed": *self.failed.borrow(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_reads_off_and_forced_failures() {
        assert_eq!(parse(None), Switch::Auto);
        assert_eq!(parse(Some("OFF")), Switch::Off);
        assert_eq!(parse(Some("0")), Switch::Off);
        assert_eq!(parse(Some("fail-device")), Switch::Fail(Step::Device));
        assert_eq!(parse(Some("fail-pipeline")), Switch::Fail(Step::Pipeline));
        assert_eq!(parse(Some("fail-build")), Switch::Fail(Step::Build));
        assert_eq!(parse(Some("on")), Switch::On);
        assert_eq!(parse(Some("forward")), Switch::Forward);
    }

    #[test]
    fn metal_traces_in_hardware_only_when_asked() {
        for backend in [w::Backend::Vulkan, w::Backend::Dx12] {
            assert!(pays(backend, Switch::Auto) && !pays(backend, Switch::Off));
        }
        assert!(!pays(w::Backend::Metal, Switch::Auto));
        assert!(pays(w::Backend::Metal, Switch::On) && pays(w::Backend::Metal, Switch::Forward));
        // A step can only fail where it runs.
        assert!(pays(w::Backend::Metal, Switch::Fail(Step::Device)));
        assert!(!forward_pays(w::Backend::Metal, Switch::On));
        assert!(forward_pays(w::Backend::Metal, Switch::Forward));
        assert!(forward_pays(w::Backend::Vulkan, Switch::Auto));
        assert!(forward_pays(w::Backend::Dx12, Switch::Auto));
    }

    #[test]
    fn report_says_which_path_and_why() {
        let hardware = Path::Hardware.report();
        assert_eq!((hardware["path"].as_str(), hardware["offered"].as_bool(), hardware["reason"].is_null()), (Some("ray queries"), Some(true), true));
        let missing = Path::NotOffered.report();
        assert_eq!((missing["path"].as_str(), missing["offered"].as_bool(), missing["state"].as_str()), (Some("walk"), Some(false), Some("not offered")));
        let failed = Path::DeviceFailed("limits".into()).report();
        assert_eq!((failed["path"].as_str(), failed["offered"].as_bool(), failed["state"].as_str(), failed["reason"].as_str()), (Some("walk"), Some(true), Some("device creation failed"), Some("limits")));
        assert_eq!(Path::SwitchedOff.report()["state"], "switched off");
        let passed = Path::PassedOver.report();
        assert_eq!((passed["path"].as_str(), passed["offered"].as_bool(), passed["state"].as_str()), (Some("walk"), Some(true), Some("passed over")));
        assert_eq!(Path::PipelineFailed(String::new()).report()["state"], "pipeline failed");
        assert_eq!(Path::BuildFailed(String::new()).report()["state"], "build failed");
    }

    #[test]
    fn forward_and_probe_ray_query_shaders_and_tlas_refit_validate_on_gpu_when_offered() {
        fn block_on<F: std::future::Future>(fut: F) -> F::Output {
            let mut fut = std::pin::pin!(fut);
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            loop {
                if let std::task::Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
                    return out;
                }
                std::thread::yield_now();
            }
        }
        // Static WGSL validation of forward ray queries (works even on headless machines without GPU).
        let fwd_src = crate::gpu::shader_source::link_ray_query(include_str!("shaders/main.wgsl"));
        assert!(fwd_src.contains("enable wgpu_ray_query;") && fwd_src.contains("rayQueryInitialize"));

        let Some(adapter) = crate::test_card::adapter() else { return };
        if !adapter.features().contains(RAY_QUERY) {
            return crate::test_card::left_out(format_args!("the rest: {} has no ray queries", adapter.get_info().name));
        }
        let desc = w::DeviceDescriptor {
            label: Some("ray query unit test"),
            required_features: RAY_QUERY,
            ..Default::default()
        };
        let (device, queue) = block_on(request_device(&adapter, desc)).unwrap_or_else(|e| panic!("the graphics card did not open: {e}"));
        assert!(enabled(&device));
        // Build both probe (compute) and forward (fragment) ray-query pipelines.
        let _probe = probe_pipeline(&device);
        let (_fwd_module, fwd_ok) = forward_module_and_build(&device, include_str!("shaders/main.wgsl"), |m| {
            crate::gpu::forward_surface(&device, m, "scenery", "surface", &[crate::gpu::HDR, crate::gpu::HDR], Default::default())
        });
        // Build BLAS + TLAS from a dynamic traced mesh, then perform TLAS-only refit.
        let mut lib = crate::traced::Library::new(1024);
        let m = lib.model(&crate::traced::cube(art::vec3(0.8, 0.2, 0.2)), None).unwrap();
        let slot = lib.place_instance(m, art::Mat4::from_translation(art::vec3(0., 0.5, -4.)), art::Vec3::ONE, 0., 2001, true, true).unwrap();
        let mut mesh = crate::traced::assemble(&[&lib], 0);
        let mut scene = Scene::new(&device, mesh.rows.len(), &mesh);
        assert!(scene.build(&queue), "initial BLAS+TLAS build failed: {:?}", scene.summary());
        assert_eq!(scene.summary()["blasBuilds"], 1);
        assert_eq!(scene.summary()["tlasRefits"], 0);
        // Move the dynamic instance -> TLAS-only refit with ZERO additional BLAS builds!
        let updates = [crate::traced::DynamicUpdate {
            slot,
            world: art::Mat4::from_translation(art::vec3(3., 0.5, -4.)),
            tint: art::vec3(0.2, 0.9, 0.2),
            emission: 1.,
            active: true,
        }];
        assert!(mesh.refit_instances(0, &updates).is_some());
        scene.update_instances(&queue, &mesh);
        assert!(scene.build(&queue), "TLAS-only refit failed: {:?}", scene.summary());
        assert_eq!(scene.summary()["blasBuilds"], 1, "TLAS refit must NOT rebuild BLASes");
        assert_eq!(scene.summary()["tlasRefits"], 1);
        // Hide the dynamic instance -> dense active instance count drops to 0 cleanly.
        let hide = [crate::traced::DynamicUpdate {
            slot,
            world: art::Mat4::IDENTITY,
            tint: art::Vec3::ONE,
            emission: 0.,
            active: false,
        }];
        assert!(mesh.refit_instances(0, &hide).is_some());
        scene.update_instances(&queue, &mesh);
        assert!(scene.build(&queue));
        assert_eq!(scene.instances, 0);
        assert_eq!(scene.summary()["blasBuilds"], 1);
        assert_eq!(scene.summary()["tlasRefits"], 2);
        let rep = device_report(&device);
        assert_eq!(rep["path"], "ray queries");
        if fwd_ok {
            assert_eq!(rep["stages"], json!(["probes", "reflections", "lampShadows"]));
        } else {
            assert_eq!(rep["stages"], json!(["probes"]));
        }
    }

    /// A frame that traces the old models may still run when others replace
    /// them. The library frees the old ones as it submits the next build.
    #[test]
    fn replaced_models_stay_until_the_frames_that_trace_them_are_done() {
        fn block_on<F: std::future::Future>(fut: F) -> F::Output {
            let (mut fut, mut cx) = (std::pin::pin!(fut), std::task::Context::from_waker(std::task::Waker::noop()));
            loop {
                if let std::task::Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
                    return out;
                }
                std::thread::yield_now();
            }
        }
        card_turn::take();
        for backends in [w::Backends::VULKAN, w::Backends::DX12] {
            let instance = w::Instance::new(w::InstanceDescriptor { backends, ..w::InstanceDescriptor::new_without_display_handle() });
            let adapter = match block_on(instance.request_adapter(&Default::default())) {
                Ok(adapter) if adapter.features().contains(RAY_QUERY) => adapter,
                Ok(adapter) => {
                    // On Direct3D 12 they need `dxcompiler.dll`, which `scripts/with-env` finds in `target/native`.
                    crate::test_card::left_out(format_args!("{backends:?}: {} has no ray queries", adapter.get_info().name));
                    continue;
                }
                Err(e) => {
                    crate::test_card::left_out(format_args!("{backends:?}: {e}"));
                    continue;
                }
            };
            let desc = w::DeviceDescriptor { required_features: RAY_QUERY, ..Default::default() };
            let (d, q) = block_on(request_device(&adapter, desc)).unwrap_or_else(|e| panic!("{backends:?} did not open: {e}"));
            let mesh = |n: u32| {
                let mut lib = crate::traced::Library::new(1024);
                for k in 0..n {
                    let model = lib.model(&crate::traced::cube(art::vec3(0.1 * k as f32, 0.2, 0.2)), None).unwrap();
                    assert!(lib.place(model, art::Mat4::from_translation(art::vec3(k as f32, 0.5, -4.)), art::Vec3::ONE, 0., 2001 + k));
                }
                crate::traced::assemble(&[&lib], 0)
            };
            let held = || d.generate_allocator_report().map(|r| r.allocations.iter().filter(|a| a.name == "traced model").count());
            let mut scene = Scene::new(&d, 1024, &mesh(3));
            assert!(scene.build(&q), "{:?}", scene.summary());
            assert_eq!(held(), Some(3));
            // A frame that traces them.
            let module = crate::gpu::module(&d, "one ray", "enable wgpu_ray_query;
                @group(0) @binding(58) var scene:acceleration_structure;
                @group(0) @binding(0) var<storage,read_write> hits:array<atomic<u32>>;
                @compute @workgroup_size(8,8) fn trace(@builtin(global_invocation_id) i:vec3u){
                    for(var n=0u;n<64u;n++){
                        var q:ray_query;
                        rayQueryInitialize(&q,scene,RayDesc(0u,0xffu,.01,100.,vec3f(f32(i.x)*.01,.5,0.),vec3f(0.,0.,-1.)));
                        while rayQueryProceed(&q){}
                        if rayQueryGetCommittedIntersection(&q).kind!=0u{atomicAdd(&hits[0],1u);}
                    }
                }".into());
            let pipeline = crate::gpu::cs(&d, &module, "trace");
            let hits = crate::gpu::empty(&d, "hits", B::STORAGE, 16);
            let [tlas, _] = scene.entries();
            let group = crate::gpu::group(&d, &pipeline, &[crate::gpu::buf(0, &hits), tlas]);
            let mut e = d.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(8, 8, 1);
            }
            q.submit([e.finish()]);
            // Others come in their place.
            scene.install(&mesh(2));
            assert!(scene.build(&q), "{:?}", scene.summary());
            assert_eq!(held(), Some(5), "{backends:?}: freed while a frame may still trace them");
            d.poll(w::PollType::wait_indefinitely()).unwrap();
            assert_eq!(held(), Some(2), "{backends:?}: the old models stay for good");
        }
    }
}
