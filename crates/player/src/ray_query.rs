//! Hardware ray queries for the traced probe and reflection-probe rays of
//! the desktop player. Where the adapter offers `EXPERIMENTAL_RAY_QUERY`,
//! the traced rows of traced.rs also become one bottom-level structure per
//! model and a top-level structure of their placements, and the probe
//! update pass traces through them (shaders/trace_native.wgsl). Screen
//! reflections and lamp shadows in the forward pass, and the browser, keep
//! the software walk.
//!
//! A device that cannot trace in hardware takes the walk for the session:
//! one whose request with ray queries fails is requested again without
//! them, and one whose probe pipeline or structures fail keeps its device
//! and drops the structures. `path` says which, and why.
//! `PSYCHOENGINE_RAY_QUERY=off` keeps the walk everywhere, for comparison;
//! `fail-device`, `fail-pipeline` and `fail-build` make that step fail on
//! purpose, for tests.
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
    On,
    Off,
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
        Some("fail-device") => Switch::Fail(Step::Device),
        Some("fail-pipeline") => Switch::Fail(Step::Pipeline),
        Some("fail-build") => Switch::Fail(Step::Build),
        _ => Switch::On,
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
            Path::SwitchedOff => ("switched off", Some("PSYCHOENGINE_RAY_QUERY=off")),
            Path::DeviceFailed(e) => ("device creation failed", Some(e.as_str())),
            Path::PipelineFailed(e) => ("pipeline failed", Some(e.as_str())),
            Path::BuildFailed(e) => ("build failed", Some(e.as_str())),
        };
        json!({"path":if self.hardware(){"ray queries"}else{"walk"},"offered":*self!=Path::NotOffered,"state":state,"reason":reason})
    }
}

/// The path of each device this process created, by the device's identity.
static PATHS: Mutex<Vec<(u64, Path)>> = Mutex::new(Vec::new());
fn key(d: &w::Device) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}
fn set(d: &w::Device, path: Path) {
    let k = key(d);
    let mut paths = PATHS.lock().unwrap();
    paths.retain(|(other, _)| *other != k);
    paths.push((k, path));
}
/// Why the device's probe rays trace as they do. A device requested
/// elsewhere goes by its features.
pub fn path(d: &w::Device) -> Path {
    let known = PATHS.lock().unwrap().iter().find(|(k, _)| *k == key(d)).map(|(_, p)| p.clone());
    known.unwrap_or(if d.features().contains(RAY_QUERY) { Path::Hardware } else { Path::NotOffered })
}

/// Whether to request ray queries from an adapter that offers them.
pub fn wanted(adapter: w::Features) -> bool {
    adapter.contains(RAY_QUERY) && switch() != Switch::Off
}
/// Whether the device traces probe rays in hardware.
pub fn enabled(d: &w::Device) -> bool {
    d.features().contains(RAY_QUERY) && path(d).hardware()
}

/// Request the device, with ray queries where `descriptor` asks for them.
/// If that request fails, request it again without them: the probe rays
/// then take the walk.
pub async fn request_device(adapter: &w::Adapter, mut descriptor: w::DeviceDescriptor<'_>) -> Result<(w::Device, w::Queue), w::RequestDeviceError> {
    let offered = adapter.features().contains(RAY_QUERY);
    if !descriptor.required_features.contains(RAY_QUERY) {
        let (d, q) = match adapter.request_device(&descriptor).await {
            Ok(pair) => pair,
            Err(_) => {
                descriptor.required_limits = w::Limits::default();
                adapter.request_device(&descriptor).await?
            }
        };
        set(&d, if offered { Path::SwitchedOff } else { Path::NotOffered });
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
    match adapter.request_device(&with).await {
        Ok((d, q)) => {
            set(&d, Path::Hardware);
            Ok((d, q))
        }
        Err(failure) => {
            descriptor.required_features.remove(RAY_QUERY);
            let (d, q) = match adapter.request_device(&descriptor).await {
                Ok(pair) => pair,
                Err(_) => {
                    descriptor.required_limits = w::Limits::default();
                    adapter.request_device(&descriptor).await?
                }
            };
            set(&d, Path::DeviceFailed(failure.to_string()));
            Ok((d, q))
        }
    }
}

/// Errors of the device work `f` does, caught instead of reaching the
/// device's handler. Native error scopes resolve at once.
fn caught<T>(d: &w::Device, f: impl FnOnce() -> T) -> (T, Option<String>) {
    let scopes = [w::ErrorFilter::Validation, w::ErrorFilter::OutOfMemory, w::ErrorFilter::Internal].map(|filter| d.push_error_scope(filter));
    let value = f();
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
    let source = include_str!("shaders/probes.wgsl");
    let walk = || crate::gpu::cs(d, &crate::gpu::shader(d, "probe traversal", source, true), "update_probes");
    if !enabled(d) {
        return walk();
    }
    let mut linked = crate::gpu::shader_source::link_ray_query(source);
    if forced(Step::Pipeline) {
        linked.push_str("\nfn forced_failure()->u32{return 1.5;}\n");
    }
    let (pipeline, failure) = caught(d, || {
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("probe traversal with ray queries"),
            source: w::ShaderSource::Wgsl(linked.into()),
        });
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

/// What a build reads and the structures do not keep.
struct Staged {
    vertices: Option<w::Buffer>,
    rows: w::Buffer,
}

pub struct Scene {
    device: w::Device,
    tlas: w::Tlas,
    /// One row per placement slot, with its tint and emission, then every
    /// model's triangle rows in the order of its geometry.
    rows: w::Buffer,
    blas: Vec<(w::Blas, w::BlasTriangleGeometrySizeDescriptor)>,
    staged: RefCell<Option<Staged>>,
    pending: Cell<bool>,
    pub models: usize,
    pub instances: usize,
    pub triangles: usize,
    pub bytes: usize,
    pub reason: Option<String>,
    /// Why creating or building the structures failed. The renderer then
    /// drops the scene and the probe rays take the walk.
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
            bytes: buffer.size() as usize,
            rows: buffer,
            blas: vec![],
            staged: RefCell::new(None),
            pending: Cell::new(false),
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
    /// Stage the models and placements of `mesh` for `build` to build.
    pub fn install(&mut self, mesh: &Mesh) {
        let slots = self.tlas.get().len();
        let mut rows: Vec<Row> = Vec::with_capacity(slots + mesh.triangles);
        rows.extend(mesh.placed.iter().map(|p| [p.tint.x, p.tint.y, p.tint.z, p.emission, 0., 0., 0., 0., 0., 0., 0., 0.]));
        rows.resize(slots.max(rows.len()), [0.; 12]);
        let mut vertices: Vec<[f32; 3]> = Vec::with_capacity(mesh.triangles * 3);
        let mut firsts = Vec::with_capacity(mesh.shapes.len() + 1);
        for &(start, end) in &mesh.shapes {
            firsts.push(rows.len() as u32);
            let mut j = start;
            while j < end {
                let count = mesh.rows[j][7] as usize;
                for t in &mesh.rows[j + 1..j + 1 + count] {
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
        self.blas = blas;
        let instances = self.tlas.get_mut_slice(0..slots).expect("placement slots");
        for (slot, entry) in instances.iter_mut().enumerate() {
            *entry = mesh.placed.get(slot).filter(|_| fits).map(|p| {
                // The rows of the placement, as the structure takes them.
                let m = p.world.transpose().to_cols_array();
                w::TlasInstance::new(&self.blas[p.shape].0, m[..12].try_into().unwrap(), firsts[p.shape], 0xff, 0, w::AccelerationStructureInstanceFlags::empty())
            });
        }
        self.models = self.blas.len();
        self.instances = if fits { mesh.placed.len() } else { 0 };
        self.triangles = if fits { vertices.len() / 3 } else { 0 };
        *self.staged.borrow_mut() = staged;
        self.pending.set(true);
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
    /// Build what `install` staged, in a submission of its own ahead of the
    /// pass that traces it, so that a failure costs neither that pass's
    /// frame nor the session. Whether the structures are ready to trace.
    pub fn build(&self, q: &w::Queue) -> bool {
        if self.failed() {
            return false;
        }
        if !self.pending.replace(false) {
            return true;
        }
        let staged = self.staged.take();
        let ((), failure) = caught(&self.device, || {
            let mut e = self.device.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("traced structures") });
            self.record(&mut e, staged.as_ref());
            q.submit([e.finish()]);
        });
        match failure {
            None => true,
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
        json!({"models":self.models,"instances":self.instances,"triangles":self.triangles,"bytes":self.bytes,"reason":self.reason,"failed":*self.failed.borrow()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_reads_off_and_forced_failures() {
        assert_eq!(parse(None), Switch::On);
        assert_eq!(parse(Some("OFF")), Switch::Off);
        assert_eq!(parse(Some("0")), Switch::Off);
        assert_eq!(parse(Some("fail-device")), Switch::Fail(Step::Device));
        assert_eq!(parse(Some("fail-pipeline")), Switch::Fail(Step::Pipeline));
        assert_eq!(parse(Some("fail-build")), Switch::Fail(Step::Build));
        assert_eq!(parse(Some("on")), Switch::On);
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
        assert_eq!(Path::PipelineFailed(String::new()).report()["state"], "pipeline failed");
        assert_eq!(Path::BuildFailed(String::new()).report()["state"], "build failed");
    }
}
