//! Hardware ray queries for the traced probe and reflection-probe rays of
//! the desktop player. Where the adapter offers `EXPERIMENTAL_RAY_QUERY`,
//! the traced rows of traced.rs also become one bottom-level structure per
//! model and a top-level structure of their placements, and the probe
//! update pass traces through them (shaders/trace_native.wgsl). Screen
//! reflections and lamp shadows in the forward pass, and the browser, keep
//! the software walk. `PSYCHOENGINE_RAY_QUERY=off` keeps the walk
//! everywhere, for comparison.
use crate::traced::Mesh;
use art::trace::{Row, ROW_BYTES};
use std::cell::{Cell, RefCell};
use w::BufferUsages as B;
use wgpu as w;

/// Whether to request ray queries from an adapter that offers them.
pub fn wanted(adapter: w::Features) -> bool {
    let off = std::env::var("PSYCHOENGINE_RAY_QUERY").is_ok_and(|v| matches!(v.to_lowercase().as_str(), "0" | "off" | "false" | "no"));
    adapter.contains(w::Features::EXPERIMENTAL_RAY_QUERY) && !off
}
/// Whether the device traces probe rays in hardware.
pub fn enabled(d: &w::Device) -> bool {
    d.features().contains(w::Features::EXPERIMENTAL_RAY_QUERY)
}
/// The probe update module: traced through ray queries where enabled.
pub fn probe_module(d: &w::Device) -> w::ShaderModule {
    let source = include_str!("shaders/probes.wgsl");
    if !enabled(d) {
        return crate::gpu::shader(d, "probe traversal", source, true);
    }
    d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("probe traversal with ray queries"),
        source: w::ShaderSource::Wgsl(crate::gpu::shader_source::link_ray_query(source).into()),
    })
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
}

impl Scene {
    /// Room for every triangle and placement a mesh of `rows` rows can hold,
    /// so a later install keeps the same bindings.
    pub fn new(d: &w::Device, rows: usize, mesh: &Mesh) -> Self {
        let slots = (rows.div_ceil(4) as u32).clamp(1, d.limits().max_tlas_instance_count.max(1));
        let tlas = d.create_tlas(&w::CreateTlasDescriptor {
            label: Some("traced placements"),
            max_instances: slots,
            flags: w::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: w::AccelerationStructureUpdateMode::Build,
        });
        let buffer = crate::gpu::empty(d, "traced triangles", B::STORAGE | B::COPY_DST, (slots as usize + rows.max(1)) * ROW_BYTES);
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
        };
        scene.install(mesh);
        scene
    }
    /// Stage the models and placements of `mesh` for `record` to build.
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
        self.blas = if fits { firsts.windows(2).map(|pair| self.model((pair[1] - pair[0]) * 3)).collect() } else { vec![] };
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
        *self.staged.borrow_mut() = fits.then(|| Staged {
            vertices: (!vertices.is_empty()).then(|| crate::gpu::upload(&self.device, "traced vertices", B::BLAS_INPUT, &vertices)),
            rows: crate::gpu::upload(&self.device, "traced triangles staged", B::COPY_SRC, &rows),
        });
        self.pending.set(true);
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
    /// Build what `install` staged, before the pass that traces it.
    pub fn record(&self, e: &mut w::CommandEncoder) {
        if !self.pending.replace(false) {
            return;
        }
        let staged = self.staged.take();
        if let Some(s) = &staged {
            e.copy_buffer_to_buffer(&s.rows, 0, &self.rows, 0, s.rows.size());
        }
        let mut first = 0;
        let entries: Vec<w::BlasBuildEntry> = match staged.as_ref().and_then(|s| s.vertices.as_ref()) {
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
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({"models":self.models,"instances":self.instances,"triangles":self.triangles,"bytes":self.bytes,"reason":self.reason})
    }
}
