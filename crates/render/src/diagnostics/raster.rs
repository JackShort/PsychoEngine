//! Reuse exactly the player draw lists and palettes after culling, including
//! the sorted indirect terrain list. No update or presentation is submitted.
use super::*;
use std::ops::Range;
use wgpu::{BufferUsages as Usage, TextureFormat as Format};

pub(super) type Batch = (Range<u32>, Range<u32>);
#[derive(serde::Serialize)]
pub(super) struct Lists {
    pub sorted: u32,
    pub instances: Vec<Batch>,
    pub models: Vec<Batch>,
    #[serde(skip)]
    pub model_masters: Vec<u32>,
    /// The plain indices that the ranges of `models` count in.
    #[serde(skip)]
    pub model_indices: Option<Buffer>,
    indirect: [(usize,usize);2],
}
impl Lists {
    pub async fn read(r: &Renderer) -> JsResult<Self> {
        let geo = &r.steady.world;
        let commands = r.copy_buffer(&geo.commands).await?;
        let sorted = u32::from_le_bytes(commands[..4].try_into().unwrap());
        if sorted % 3 != 0 || u64::from(sorted) * 4 > geo.sorted.size() {
            return Err(err("invalid committed terrain draw length"));
        }
        let mut instances:Vec<Batch> = geo.instances.submitted().collect();
        let mut models=Vec::new();
        let mut model_masters=Vec::new();
        let mut indirect=[(0,0);2];
        for (cut,_) in geo.cuts(){
            let selected=r.cluster_list(cut).await?;
            let commands=cut.elements.iter().filter(|entry|entry.instance.is_some()).count();
            indirect[cut.prototype as usize]=(commands,selected.len());
            if cut.prototype{
                instances.extend(selected);
            }else{
                model_masters.extend(std::iter::repeat_n(0u32, selected.len()));
                models.extend(selected);
            }
        }
        for (indices, copies, master) in geo.visuals.iter().flat_map(|v| v.submitted_with_masters()) {
            models.push((indices, copies));
            model_masters.push(master);
        }
        let model_indices = match &geo.visuals {
            Some(v) if !models.is_empty() => Some(unfold(r, v, &mut models)?),
            _ => None,
        };
        Ok(Self {
            model_indices,
            sorted,
            instances,
            models,
            model_masters,
            indirect,
        })
    }
    pub fn report(&self) -> Value {
        let describe = |rows: &[Batch],(commands,patches):(usize,usize)| {
            let mut triangles = 0usize;
            let mut instances = 0usize;
            for (span, copies) in rows {
                triangles += span.len() / 3 * copies.len();
                instances += copies.len();
            }
            json!({"calls":rows.len()-patches+commands,"indexedTriangles":triangles,
                "instances":instances-patches+commands,"sourceRanges":rows.len(),"indirect":commands})
        };
        json!({"static":{"calls":1,"indexedTriangles":self.sorted/3,"instances":1},
            "prototype":describe(&self.instances,self.indirect[1]),"visual":describe(&self.models,self.indirect[0])})
    }
    pub fn submissions(&self) -> Value {
        const LIMIT: usize = 65_536;
        let mut rows = vec![];
        let mut total = 0;
        let mut group = |key: &str, batches: &[Batch]| {
            total += batches.len();
            for (call, (mesh, instances)) in batches
                .iter()
                .take(LIMIT.saturating_sub(rows.len()))
                .enumerate()
            {
                rows.push(
                    json!({"group":key,"call":call,"firstIndex":mesh.start,"indices":mesh.len(),
                    "firstInstance":instances.start,"instances":instances.len(),
                    "indexedTriangles":mesh.len()/3*instances.len()}),
                );
            }
        };
        group("static", &[(0..self.sorted, 0..1)]);
        group("prototype", &self.instances);
        group("visual", &self.models);
        json!({"count":total,"omitted":total-rows.len(),"rows":rows})
    }
}

/// Gather the triangles of some ranges into plain indices, each range once,
/// and point the ranges there. Pages of the hierarchy hold packed triangles.
fn unfold(r: &Renderer, v: &crate::visual::Visuals, batches: &mut [Batch]) -> JsResult<Buffer> {
    /// Indices in a job.
    const JOB: u32 = 64 * 12;
    let d = &r.device;
    let mut pages = v.cuts.iter().flat_map(|c| &c.committed).filter(|a| a[1] != 0 && a[0] >= v.fixed_indices()).map(|a| a[0]).collect::<Vec<_>>();
    pages.sort_unstable();
    let (mut jobs, mut places, mut total) = (Vec::<[u32; 4]>::new(), std::collections::BTreeMap::new(), 0u32);
    for (span, _) in batches {
        let to = *places.entry((span.start, span.end)).or_insert_with(|| {
            let page = pages.partition_point(|&first| first <= span.start).checked_sub(1).map(|k| pages[k]);
            let (first, page) = page.map_or((span.start, 0), |p| (span.start - p, p / 3 + 1));
            jobs.extend((0..span.len() as u32).step_by(JOB as usize).map(|at| [first + at, JOB.min(span.len() as u32 - at), total + at, page]));
            total += span.len() as u32;
            total - span.len() as u32
        });
        *span = to..to + span.len() as u32;
    }
    let limit = u64::from(d.limits().max_storage_buffer_binding_size);
    if u64::from(total) * 4 > limit || jobs.len() as u64 * 16 > limit {
        return Err(err("the drawn triangles exceed this graphics card's storage limit"));
    }
    let list = empty(d, "drawn model indices", Usage::STORAGE | Usage::INDEX | Usage::COPY_SRC, (total as usize * 4).max(4));
    if jobs.is_empty() {
        return Ok(list);
    }
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("drawn model triangles"),
        source: w::ShaderSource::Wgsl(world::wgsl!("../shaders/diagnostic_spans.wgsl").into()),
    });
    let pipeline = cs(d, &module, "unfold");
    let rows = upload(d, "drawn model ranges", Usage::STORAGE, &jobs);
    let binding = group(d, &pipeline, &[buf(0, &v.indices), buf(1, &rows), buf(2, &list)]);
    let mut e = d.create_command_encoder(&Default::default());
    let n = jobs.len() as u32;
    dispatch(&mut e, "drawn model triangles", &pipeline, &binding, n.min(65_535), n.div_ceil(65_535), None);
    r.queue.submit([e.finish()]);
    Ok(list)
}

/// Edges are expanded once per source, not per instance. Vertex buffers and
/// instance IDs are the same ones used by the forward pass.
struct Lines {
    sorted: Option<Buffer>,
    instances: Option<Buffer>,
    models: Option<Buffer>,
}
impl Lines {
    fn build(r: &Renderer, batches: &Lists) -> JsResult<Self> {
        let d = &r.device;
        let s = &r.steady.world;
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("triangle list to edges"),
            source: w::ShaderSource::Wgsl(world::wgsl!("../shaders/diagnostic_edges.wgsl").into()),
        });
        let pipeline = cs(d, &module, "expand");
        let mut e = d.create_command_encoder(&Default::default());
        let mut generate = |src: &Buffer, count: u32| -> JsResult<Option<Buffer>> {
            if count == 0 {
                return Ok(None);
            }
            let size = u64::from(count) * 8;
            let capacity = u64::from(d.limits().max_storage_buffer_binding_size);
            if size > capacity || src.size() > capacity || size / 2 > src.size() || count % 3 != 0 {
                return Err(err("wireframe index list exceeds adapter storage limit"));
            }
            let index = empty(
                d,
                "wireframe edges",
                Usage::STORAGE | Usage::INDEX,
                size as usize,
            );
            let binding = group(d, &pipeline, &[buf(0, src), buf(1, &index)]);
            dispatch(
                &mut e,
                "expand triangle edges",
                &pipeline,
                &binding,
                (count / 3).div_ceil(64),
                1,
                None,
            );
            Ok(Some(index))
        };
        let end = |items: &[Batch]| {
            items
                .iter()
                .map(|(indices, _)| indices.end)
                .max()
                .unwrap_or_default()
        };
        let sorted = generate(&s.sorted, batches.sorted)?;
        let instances = generate(&s.source, end(&batches.instances))?;
        let models = match &batches.model_indices {
            Some(list) => generate(list, end(&batches.models))?,
            None => None,
        };
        r.queue.submit([e.finish()]);
        Ok(Self {
            sorted,
            instances,
            models,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Sight,
    Shade,
    Surface,
    Exact,
    Cost,
    Wire,
}
struct ObservationModules {
    base: w::ShaderModule,
    custom: std::collections::BTreeMap<u32, w::ShaderModule>,
}

struct Stages {
    step: Step,
    scenery: RenderPipeline,
    custom_scenery: Option<(u32, RenderPipeline)>,
    models: Option<RenderPipeline>,
    custom_models: std::collections::BTreeMap<u32, RenderPipeline>,
}
impl Stages {
    fn make(
        d: &Device,
        modules: &ObservationModules,
        lists: &Lists,
        terrain_master: u32,
        step: Step,
    ) -> Self {
        let (fragment, format, z) = match step {
            Step::Sight => ("diagnostic_sight", Format::Rgba32Uint, true),
            Step::Shade => ("diagnostic_shaded", HDR, true),
            Step::Surface => ("diagnostic_surface", HDR, true),
            Step::Exact => ("diagnostic_surface", Format::Rgba32Float, true),
            Step::Cost => ("diagnostic_cost", Format::Rgba8Unorm, false),
            Step::Wire => ("diagnostic_wire", Format::Rgba8Unorm, false),
        };
        let build = |m: &w::ShaderModule, vertex| raster(d, m, vertex, Some(fragment), &[format], z);
        let custom_scenery = (terrain_master != 0)
            .then(|| modules.custom.get(&terrain_master).map(|m| (terrain_master, build(m, "scenery"))))
            .flatten();
        let mut custom_models = std::collections::BTreeMap::new();
        if !lists.models.is_empty() {
            for &master_id in &lists.model_masters {
                if master_id != 0
                    && !custom_models.contains_key(&master_id)
                    && let Some(m) = modules.custom.get(&master_id)
                {
                    custom_models.insert(master_id, build(m, "visual"));
                }
            }
        }
        Self {
            step,
            scenery: build(&modules.base, "scenery"),
            custom_scenery,
            models: (!lists.models.is_empty()).then(|| build(&modules.base, "visual")),
            custom_models,
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn bind(
        &self,
        r: &Renderer,
        program: &RenderPipeline,
        uniform: &Buffer,
        extra: Option<(u32, &Buffer)>,
        depth: &Image,
        cost: Option<&Buffer>,
        custom_usage: Option<world::materials::MasterBindingUsage>,
    ) -> BindGroup {
        let s = &r.steady;
        let p = &r.program;
        let is_visual = extra.is_some();
        let mut list = vec![
            buf(0, uniform),
            sample(9, &p.tile),
            tex(10, &s.materials.maps[0]),
            buf(12, &s.materials.settings),
        ];
        if let Some((slot, buf_ref)) = extra {
            list.push(buf(slot, buf_ref));
            if slot == 14 {
                let vis = s.world.visuals.as_ref().unwrap();
                list.push(buf(15, &vis.instances));
                list.extend([buf(26, &vis.deltas), buf(60, &vis.vertices)]);
            }
        }
        match self.step {
            Step::Shade => {
                let t = &s.transport;
                list.extend([
                    tex(39, &s.shadow.view),
                    tex(37, &s.distant.image.view),
                    sample(3, &p.shadow_filter),
                    buf(28, &t.lights),
                    buf(29, &t.cluster_words),
                    buf(6, &t.buffers[0]),
                    tex(8, &s.noise),
                    tex(11, &s.materials.maps[1]),
                    buf(13, &t.acceleration),
                    tex(22, s.dome.reflection_view(s.clouds.sky_coupled())),
                    tex(32, t.reflections()),
                    tex(33, &s.local.image.view),
                    buf(44, &s.local.book),
                    tex(45, &s.local.profiles.view),
                    buf(46, &s.local.tables),
                    tex(47, s.clouds.shadow_view()),
                    sample(34, &p.shadow_filter),
                    sample(23, &p.tile),
                ]);
                if let Some(bu) = custom_usage
                    && (bu.surface_uses_params || bu.mask_uses_params || (is_visual && bu.vertex_uses_params))
                {
                    list.push(buf(16, &s.custom_materials.buffer));
                }
                if p.rtt {
                    list.extend([tex(52, s.rtt.view()), sample(53, s.rtt.sampler())]);
                }
            }
            Step::Wire | Step::Cost => {
                list.push(tex(24, &depth.view));
                if let Some(storage) = cost {
                    list.push(buf(25, storage));
                }
                if let Some(bu) = custom_usage {
                    if bu.mask_uses_orm {
                        list.push(tex(11, &s.materials.maps[1]));
                    }
                    if bu.mask_uses_params || (is_visual && bu.vertex_uses_params) {
                        list.push(buf(16, &s.custom_materials.buffer));
                    }
                }
            }
            Step::Sight | Step::Surface | Step::Exact => {
                if let Some(bu) = custom_usage {
                    if bu.mask_uses_orm {
                        list.push(tex(11, &s.materials.maps[1]));
                    }
                    if bu.mask_uses_params || (is_visual && bu.vertex_uses_params) {
                        list.push(buf(16, &s.custom_materials.buffer));
                    }
                }
            }
        }
        super::super::material_group(&r.device, p, &s.materials, program, &list)
    }
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &self,
        encoder: &mut w::CommandEncoder,
        r: &Renderer,
        lists: &Lists,
        frame: &Frame,
        output: &Image,
        depth: &Image,
        cost: Option<&Buffer>,
        lines: Option<&Lines>,
    ) {
        let geo = &r.steady.world;
        let u = upload(
            &r.device,
            "observation uniforms",
            Usage::UNIFORM,
            std::slice::from_ref(frame),
        );
        let fixed = self.bind(r, &self.scenery, &u, None, depth, cost, None);
        let custom_fixed = self.custom_scenery.as_ref().and_then(|(tid, pipe)| {
            let bu = r.program.custom.get(*tid)?.programs.bindings;
            Some((pipe, self.bind(r, pipe, &u, None, depth, cost, Some(bu))))
        });
        let models = self
            .models
            .as_ref()
            .zip(geo.visuals.as_ref())
            .map(|(p, v)| self.bind(r, p, &u, Some((14, &v.joints)), depth, cost, None));
        let mut custom_model_bgs = std::collections::BTreeMap::new();
        if let Some(v) = geo.visuals.as_ref() {
            for (&master_id, pipe) in &self.custom_models {
                if let Some(active) = r.program.custom.get(master_id) {
                    let bg = self.bind(
                        r,
                        pipe,
                        &u,
                        Some((14, &v.joints)),
                        depth,
                        cost,
                        Some(active.programs.bindings),
                    );
                    custom_model_bgs.insert(master_id, bg);
                }
            }
        }
        let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("diagnostic replay of submitted geometry"),
            color_attachments: &[clear(&output.view)],
            depth_stencil_attachment: if matches!(self.step, Step::Sight | Step::Shade | Step::Surface | Step::Exact) {
                z_attach_scene(&depth.view)
            } else {
                None
            },
            ..Default::default()
        });
        let factor = if lines.is_some() { 2 } else { 1 };
        let use_batch = |pass: &mut w::RenderPass<'_>, source: &Buffer, batch: &[Batch]| {
            pass.set_index_buffer(source.slice(..), w::IndexFormat::Uint32);
            for (indices, copies) in batch {
                pass.draw_indexed(
                    indices.start * factor..indices.end * factor,
                    0,
                    copies.clone(),
                );
            }
        };
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        if lists.sorted > 0 {
            if let Some((pipe, bg)) = custom_fixed.as_ref() {
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, bg, &[]);
            } else {
                pass.set_pipeline(&self.scenery);
                pass.set_bind_group(0, &fixed, &[]);
            }
            let indices = lines.and_then(|v| v.sorted.as_ref()).unwrap_or(&geo.sorted);
            pass.set_index_buffer(indices.slice(..), w::IndexFormat::Uint32);
            pass.draw_indexed(0..lists.sorted * factor, 0, 0..1);
        }
        if !lists.instances.is_empty() {
            pass.set_pipeline(&self.scenery);
            pass.set_bind_group(0, &fixed, &[]);
            use_batch(
                &mut pass,
                lines
                    .and_then(|v| v.instances.as_ref())
                    .unwrap_or(&geo.source),
                &lists.instances,
            );
        }
        if let Some(((program, binding), v)) = self
            .models
            .as_ref()
            .zip(models.as_ref())
            .zip(geo.visuals.as_ref())
        {
            pass.set_vertex_buffer(0, v.instance_ids.slice(..));
            let source = lines.and_then(|e| e.models.as_ref()).or(lists.model_indices.as_ref()).unwrap_or(&v.indices);
            pass.set_index_buffer(source.slice(..), w::IndexFormat::Uint32);
            let mut active_master: Option<u32> = None;
            for ((indices, copies), &master) in lists.models.iter().zip(&lists.model_masters) {
                let eff = if master != 0
                    && self.custom_models.contains_key(&master)
                    && custom_model_bgs.contains_key(&master)
                {
                    master
                } else {
                    0
                };
                if active_master != Some(eff) {
                    if eff == 0 {
                        pass.set_pipeline(program);
                        pass.set_bind_group(0, binding, &[]);
                    } else {
                        pass.set_pipeline(&self.custom_models[&eff]);
                        pass.set_bind_group(0, &custom_model_bgs[&eff], &[]);
                    }
                    active_master = Some(eff);
                }
                pass.draw_indexed(
                    indices.start * factor..indices.end * factor,
                    0,
                    copies.clone(),
                );
            }
        }
    }
}

pub(super) fn clear(view: &w::TextureView) -> Option<w::RenderPassColorAttachment<'_>> {
    let mut a = attach(view, false)?;
    a.ops.load = w::LoadOp::Clear(w::Color::TRANSPARENT);
    Some(a)
}

pub(super) async fn pixels(r: &Renderer, image: &Image, bpp: u32) -> JsResult<Vec<u8>> {
    let row = image.width * bpp;
    let pitch = row.next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = r.staging((pitch * image.height) as usize);
    let mut e = r.device.create_command_encoder(&Default::default());
    e.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture: &image.texture,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &staging,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: None,
            },
        },
        w::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
    );
    r.queue.submit([e.finish()]);
    let mut bytes = mapped(&staging).await?;
    if pitch != row {
        let (src, n) = (pitch as usize, row as usize);
        for y in 1..image.height as usize {
            bytes.copy_within(y * src..y * src + n, y * n);
        }
        bytes.truncate(n * image.height as usize);
    }
    Ok(bytes)
}

fn observation(r: &Renderer, lists: &Lists, surface: bool) -> ObservationModules {
    // Match vertex displacement in the main pass without adding its
    // optional G-buffer outputs to the diagnostic fragment targets.
    let mut forward = super::super::graphics::forward(
        r.program.graph.spec.as_ref(),
        r.program.detail,
        r.program.signals.feedback,
        r.program.rtt,
    );
    if r.program.signals.presentation_sim {
        forward = world::graphics::deformation::link(forward);
    }
    let base = shader(&r.device, "observation", &crate::gpu::shader_source::observed(&forward, surface), true);
    let mut needed: std::collections::BTreeSet<u32> = lists
        .model_masters
        .iter()
        .copied()
        .filter(|&m| m != 0)
        .collect();
    if r.steady.custom_materials.terrain_master_id != 0 {
        needed.insert(r.steady.custom_materials.terrain_master_id);
    }
    let mut custom = std::collections::BTreeMap::new();
    for master_id in needed {
        if let Some(active) = r.program.custom.get(master_id) {
            let src = crate::gpu::shader_source::observed(&active.compiled.apply_to_main(&forward), surface);
            let disable_deriv = active.programs.has_surface || active.programs.has_mask;
            let linked = crate::gpu::shader_source::link_custom(&src, true, disable_deriv);
            custom.insert(master_id, module(&r.device, "observation custom", linked));
        }
    }
    ObservationModules { base, custom }
}

/// Shade each of `channels` of the committed frame into an image of its
/// own, kept on the GPU, and return them with their depth. The path-traced
/// reference starts from these surfaces.
pub(super) fn shade_images(r: &Renderer, lists: &Lists, channels: &[u32]) -> (Vec<Image>, Image) {
    let d = &r.device;
    let [width, height, _, _] = r.targets.dimensions();
    let modules = observation(r, lists, false);
    let depth = Image::new(d, "reference depth", width, height, DEPTH);
    let pipeline = Stages::make(
        d,
        &modules,
        lists,
        r.steady.custom_materials.terrain_master_id,
        Step::Shade,
    );
    let mut f = *r.frame;
    f.mask = [0; 4];
    let images = channels
        .iter()
        .map(|&channel| {
            f.settings[2] = channel;
            let image = Image::new(d, "reference surface", width, height, HDR);
            let mut e = d.create_command_encoder(&Default::default());
            pipeline.draw(&mut e, r, lists, &f, &image, &depth, None, None);
            r.queue.submit([e.finish()]);
            image
        })
        .collect();
    (images, depth)
}

pub(super) async fn capture(
    r: &Renderer,
    options: &Options,
    lists: &Lists,
    result: &mut std::collections::BTreeMap<String, Vec<u8>>,
) -> JsResult<Image> {
    let d = &r.device;
    let [width, height, _, _] = r.targets.dimensions();
    let image = |name, format| Image::new(d, name, width, height, format);
    let surfaces = SURFACES.iter().filter(|(name, _)| options.wants(name)).collect::<Vec<_>>();
    let modules = observation(r, lists, !surfaces.is_empty());
    let terrain_master = r.steady.custom_materials.terrain_master_id;
    let depth = image("diagnostic depth", DEPTH);
    let mut f = *r.frame;
    f.mask = if options.isolate {
        [
            options.low,
            options.high,
            options.cloth as u32,
            options.xray as u32,
        ]
    } else {
        [0, 0, 0, options.xray as u32]
    };
    f.settings[2] = 0;
    {
        let target = image("object, class, axial and device depth", Format::Rgba32Uint);
        let pipeline = Stages::make(d, &modules, lists, terrain_master, Step::Sight);
        let mut e = d.create_command_encoder(&Default::default());
        pipeline.draw(&mut e, r, lists, &f, &target, &depth, None, None);
        r.queue.submit([e.finish()]);
        result.insert("sight".into(), pixels(r, &target, 16).await?);
    }
    if options.wants("cost") {
        let size = width as usize * height as usize * 16;
        if size > r.device.limits().max_storage_buffer_binding_size as usize {
            return Err(err(
                "reduce the viewport to fit the diagnostic counter buffer",
            ));
        }
        let counters = empty(
            d,
            "diagnostic fragment counters",
            Usage::STORAGE | Usage::COPY_SRC,
            size,
        );
        let target = image("diagnostic cost attachment", Format::Rgba8Unorm);
        let pipeline = Stages::make(d, &modules, lists, terrain_master, Step::Cost);
        let mut e = d.create_command_encoder(&Default::default());
        pipeline.draw(&mut e, r, lists, &f, &target, &depth, Some(&counters), None);
        r.queue.submit([e.finish()]);
        result.insert("cost".into(), r.copy_buffer(&counters).await?);
    }
    if options.wants("wireframe") {
        let lines = Lines::build(r, lists)?;
        let target = image("triangle edges", Format::Rgba8Unorm);
        let pipeline = Stages::make(d, &modules, lists, terrain_master, Step::Wire);
        let mut e = d.create_command_encoder(&Default::default());
        pipeline.draw(&mut e, r, lists, &f, &target, &depth, None, Some(&lines));
        r.queue.submit([e.finish()]);
        result.insert("wireframe".into(), pixels(r, &target, 4).await?);
    }
    if options.wants("cloud") {
        let target = Image::with_usage(
            d,
            "cloud diagnostic",
            width,
            height,
            HDR,
            w::TextureUsages::STORAGE_BINDING,
        );
        if let Some(diag) = r.program.clouds.diagnostic() {
            let last = ((r.frames - 1) % 2) as usize;
            let depth_src = if options.isolate { &depth } else { &r.targets.depth };
            let bg = group(
                d,
                diag,
                &[
                    buf(0, &r.steady.uniform),
                    tex(5, &depth_src.view),
                    tex(8, r.targets.clouds.hist_view(last)),
                    tex(9, r.targets.clouds.meta_view(last)),
                    tex(10, &target.view),
                ],
            );
            let mut e = d.create_command_encoder(&Default::default());
            dispatch(
                &mut e,
                "volumetric cloud diagnostic",
                diag,
                &bg,
                width.div_ceil(8),
                height.div_ceil(8),
                None,
            );
            r.queue.submit([e.finish()]);
        }
        result.insert("cloud".into(), pixels(r, &target, 8).await?);
    }
    let requested = CHANNELS
        .iter()
        .filter(|(name, _)| *name != "cloud" && options.wants(name))
        .collect::<Vec<_>>();
    if !requested.is_empty() {
        let target = image("shaded diagnostic", HDR);
        let pipeline = Stages::make(d, &modules, lists, terrain_master, Step::Shade);
        for &(label, channel) in requested {
            f.settings[2] = channel;
            let mut e = d.create_command_encoder(&Default::default());
            pipeline.draw(&mut e, r, lists, &f, &target, &depth, None, None);
            r.queue.submit([e.finish()]);
            result.insert(label.into(), pixels(r, &target, 8).await?);
        }
    }
    for (step, format, bytes) in [(Step::Surface, HDR, 8), (Step::Exact, Format::Rgba32Float, 16)] {
        let asked = surfaces.iter().filter(|(name, _)| wide(name) == (bytes == 16)).collect::<Vec<_>>();
        if asked.is_empty() {
            continue;
        }
        let target = image("surface diagnostic", format);
        let pipeline = Stages::make(d, &modules, lists, terrain_master, step);
        for &&&(label, channel) in &asked {
            f.settings[2] = channel;
            let mut e = d.create_command_encoder(&Default::default());
            pipeline.draw(&mut e, r, lists, &f, &target, &depth, None, None);
            r.queue.submit([e.finish()]);
            result.insert(label.into(), pixels(r, &target, bytes).await?);
        }
    }
    Ok(depth)
}
