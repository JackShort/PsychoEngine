//! Reuse exactly the player draw lists and palettes after culling, including
//! the sorted indirect terrain list. No update or presentation is submitted.
use super::*;
use std::ops::Range;
use wgpu::{BufferUsages as Usage, TextureFormat as Format};

pub(super) type Batch = (Range<u32>, Range<u32>);
#[derive(serde::Serialize)]
pub(super) struct Lists {
    pub sorted: u32,
    pub actors: Vec<Batch>,
    pub instances: Vec<Batch>,
    pub models: Vec<Batch>,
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
        let actors = geo
            .parts
            .iter()
            .cloned()
            .zip(r.steady.cast.ranges.iter().cloned())
            .filter(|(mesh, group)| !mesh.is_empty() && !group.is_empty())
            .collect();
        let mut instances:Vec<Batch> = geo.instances.submitted().collect();
        let mut models=Vec::new();
        let mut indirect=[(0,0);2];
        for (cut,_) in geo.cuts(){
            let selected=r.cluster_list(cut).await?;
            let commands=cut.elements.iter().filter(|entry|entry.instance.is_some()).count();
            indirect[cut.prototype as usize]=(commands,selected.len());
            if cut.prototype{instances.extend(selected)}else{models.extend(selected)}
        }
        models.extend(geo.visuals.iter().flat_map(|v|v.submitted()));
        Ok(Self {
            sorted,
            actors,
            instances,
            models,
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
            "actor":describe(&self.actors,(0,0)),"prototype":describe(&self.instances,self.indirect[1]),"visual":describe(&self.models,self.indirect[0])})
    }
    pub fn submissions(&self) -> Value {
        const LIMIT: usize = 8192;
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
        group("actor", &self.actors);
        group("visual", &self.models);
        json!({"count":total,"omitted":total-rows.len(),"rows":rows})
    }
}

/// Edges are expanded once per source, not per instance. Vertex buffers and
/// instance IDs are the same ones used by the forward pass.
struct Lines {
    sorted: Option<Buffer>,
    actors: Option<Buffer>,
    instances: Option<Buffer>,
    models: Option<Buffer>,
}
impl Lines {
    fn build(r: &Renderer, batches: &Lists) -> JsResult<Self> {
        let d = &r.device;
        let s = &r.steady.world;
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("triangle list to edges"),
            source: w::ShaderSource::Wgsl(include_str!("../shaders/diagnostic_edges.wgsl").into()),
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
        let actors = generate(&s.rig_indices, end(&batches.actors))?;
        let instances = generate(&s.source, end(&batches.instances))?;
        let models = match &s.visuals {
            Some(scene) if !batches.models.is_empty() => {
                generate(&scene.indices, scene.index_count())?
            }
            _ => None,
        };
        r.queue.submit([e.finish()]);
        Ok(Self {
            sorted,
            actors,
            instances,
            models,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Sight,
    Shade,
    Cost,
    Wire,
}
struct Stages {
    step: Step,
    actors: Option<RenderPipeline>,
    scenery: RenderPipeline,
    models: Option<RenderPipeline>,
}
impl Stages {
    fn make(d: &Device, m: &w::ShaderModule, lists: &Lists, step: Step) -> Self {
        let (fragment, format, z) = match step {
            Step::Sight => ("diagnostic_sight", Format::Rgba32Uint, true),
            Step::Shade => ("diagnostic_shaded", HDR, true),
            Step::Cost => ("diagnostic_cost", Format::Rgba8Unorm, false),
            Step::Wire => ("diagnostic_wire", Format::Rgba8Unorm, false),
        };
        let build = |vertex| raster(d, m, vertex, Some(fragment), &[format], z);
        Self {
            step,
            actors: (!lists.actors.is_empty()).then(|| build("character")),
            scenery: build("scenery"),
            models: (!lists.models.is_empty()).then(|| build("visual")),
        }
    }
    fn bind(
        &self,
        r: &Renderer,
        program: &RenderPipeline,
        uniform: &Buffer,
        extra: Option<(u32, &Buffer)>,
        depth: &Image,
        cost: Option<&Buffer>,
    ) -> BindGroup {
        let s = &r.steady;
        let p = &r.program;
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
                list.push(buf(26, &vis.deltas));
            }
        }
        match self.step {
            Step::Shade => {
                let t = &s.transport;
                let last = ((r.frames - 1) % 2) as usize;
                list.extend([
                    tex(39, &s.shadow.view),
                    tex(37, &s.distant.image.view),
                    sample(3, &p.shadow_filter),
                    buf(28, &t.lights),
                    buf(29, &t.cluster_words),
                    buf(6, &t.buffers[last]),
                    tex(8, &s.noise),
                    tex(11, &s.materials.maps[1]),
                    buf(13, &t.acceleration),
                    tex(22, s.dome.reflection_view(s.clouds.sky_coupled())),
                    tex(32, &t.reflection_map.view),
                    tex(33, &s.local.image.view),
                    buf(44, &s.local.book),
                    tex(45, &s.local.profiles.view),
                    buf(46, &s.local.tables),
                    tex(47, s.clouds.shadow_view()),
                    sample(34, &p.shadow_filter),
                    sample(23, &p.tile),
                ]);
                if p.rtt {
                    list.extend([tex(52, s.rtt.view()), sample(53, s.rtt.sampler())]);
                }
            }
            Step::Wire | Step::Cost => {
                list.push(tex(24, &depth.view));
                if let Some(storage) = cost {
                    list.push(buf(25, storage));
                }
            }
            Step::Sight => {}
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
        let fixed = self.bind(r, &self.scenery, &u, None, depth, cost);
        let actors = self
            .actors
            .as_ref()
            .map(|p| self.bind(r, p, &u, Some((7, &geo.poses)), depth, cost));
        let models = self
            .models
            .as_ref()
            .zip(geo.visuals.as_ref())
            .map(|(p, v)| self.bind(r, p, &u, Some((14, &v.joints)), depth, cost));
        let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("diagnostic replay of submitted geometry"),
            color_attachments: &[clear(&output.view)],
            depth_stencil_attachment: if matches!(self.step, Step::Sight | Step::Shade) {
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
        if let Some((program, binding)) = self.actors.as_ref().zip(actors.as_ref()) {
            pass.set_pipeline(program);
            pass.set_bind_group(0, binding, &[]);
            pass.set_vertex_buffer(0, geo.rig_vertices.slice(..));
            use_batch(
                &mut pass,
                lines
                    .and_then(|v| v.actors.as_ref())
                    .unwrap_or(&geo.rig_indices),
                &lists.actors,
            );
        }
        pass.set_pipeline(&self.scenery);
        pass.set_bind_group(0, &fixed, &[]);
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        if lists.sorted > 0 {
            let indices = lines.and_then(|v| v.sorted.as_ref()).unwrap_or(&geo.sorted);
            pass.set_index_buffer(indices.slice(..), w::IndexFormat::Uint32);
            pass.draw_indexed(0..lists.sorted * factor, 0, 0..1);
        }
        if !lists.instances.is_empty() {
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
            pass.set_pipeline(program);
            pass.set_bind_group(0, binding, &[]);
            pass.set_vertex_buffer(0, v.vertices.slice(..));
            pass.set_vertex_buffer(1, v.instance_ids.slice(..));
            use_batch(
                &mut pass,
                lines.and_then(|e| e.models.as_ref()).unwrap_or(&v.indices),
                &lists.models,
            );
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

fn observation(r: &Renderer) -> w::ShaderModule {
    // Match vertex displacement in the main pass without adding its
    // optional G-buffer outputs to the diagnostic fragment targets.
    let mut forward = super::super::graphics::forward(r.program.graph.spec.as_ref(), r.program.detail, r.program.signals.feedback, r.program.rtt);
    if r.program.signals.deformation {
        forward = world::extension_gpu::deformation::link(forward);
    }
    shader(
        &r.device,
        "observation",
        &[
            forward.as_str(),
            include_str!("../shaders/diagnostics.wgsl"),
        ]
        .join("\n"),
        true,
    )
}

/// Shade each of `channels` of the committed frame into an image of its
/// own, kept on the GPU, and return them with their depth. The path-traced
/// reference starts from these surfaces.
pub(super) fn shade_images(r: &Renderer, lists: &Lists, channels: &[u32]) -> (Vec<Image>, Image) {
    let d = &r.device;
    let [width, height, _, _] = r.targets.dimensions();
    let module = observation(r);
    let depth = Image::new(d, "reference depth", width, height, DEPTH);
    let pipeline = Stages::make(d, &module, lists, Step::Shade);
    let mut f = r.frame;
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
    let module = observation(r);
    let depth = image("diagnostic depth", DEPTH);
    let mut f = r.frame;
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
        let pipeline = Stages::make(d, &module, lists, Step::Sight);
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
        let pipeline = Stages::make(d, &module, lists, Step::Cost);
        let mut e = d.create_command_encoder(&Default::default());
        pipeline.draw(&mut e, r, lists, &f, &target, &depth, Some(&counters), None);
        r.queue.submit([e.finish()]);
        result.insert("cost".into(), r.copy_buffer(&counters).await?);
    }
    if options.wants("wireframe") {
        let lines = Lines::build(r, lists)?;
        let target = image("triangle edges", Format::Rgba8Unorm);
        let pipeline = Stages::make(d, &module, lists, Step::Wire);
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
        let last = ((r.frames - 1) % 2) as usize;
        let depth_src = if options.isolate { &depth } else { &r.targets.depth };
        let bg = group(
            d,
            &r.program.clouds.diagnostic,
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
            &r.program.clouds.diagnostic,
            &bg,
            width.div_ceil(8),
            height.div_ceil(8),
            None,
        );
        r.queue.submit([e.finish()]);
        result.insert("cloud".into(), pixels(r, &target, 8).await?);
    }
    let requested = CHANNELS
        .iter()
        .filter(|(name, _)| *name != "cloud" && options.wants(name))
        .collect::<Vec<_>>();
    if !requested.is_empty() {
        let target = image("shaded diagnostic", HDR);
        let pipeline = Stages::make(d, &module, lists, Step::Shade);
        for &(label, channel) in requested {
            f.settings[2] = channel;
            let mut e = d.create_command_encoder(&Default::default());
            pipeline.draw(&mut e, r, lists, &f, &target, &depth, None, None);
            r.queue.submit([e.finish()]);
            result.insert(label.into(), pixels(r, &target, 8).await?);
        }
    }
    Ok(depth)
}
