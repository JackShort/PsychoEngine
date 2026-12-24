//! Persistent GPU-resident live buffer inspector, spatial overlay renderer and
//! 1-pixel GPU picker. Lazily allocated only when dev-mode `liveView` is active,
//! so standalone exports and normal gameplay pay zero memory or runtime cost.
use super::*;
use bytemuck::{Pod, Zeroable};
use std::{cell::RefCell, rc::Rc};
use wgpu::{BufferUsages as Usage, TextureFormat as Format};

const MAX_SELECTED_VEC4: usize = 64;
const MAX_SELECTED: usize = MAX_SELECTED_VEC4 * 4;

/// All 20 supported live buffer/view modes.
/// Returns `(present_mode, shaded_channel_opt, needs_wire, needs_cost)`.
fn mode_spec(mode: &str) -> Result<(u32, Option<u32>, bool, bool), &'static str> {
    match mode {
        "" | "presented" => Ok((0, None, false, false)),
        "color" => Ok((1, Some(0), false, false)),
        "albedo" => Ok((2, Some(7), false, false)),
        "normals" => Ok((3, Some(14), false, false)),
        "material" => Ok((4, Some(15), false, false)),
        "direct" => Ok((5, Some(1), false, false)),
        "indirect" => Ok((6, Some(2), false, false)),
        "bounce" => Ok((7, Some(8), false, false)),
        "specular" => Ok((8, Some(3), false, false)),
        "shadow" => Ok((9, Some(6), false, false)),
        "fog" => Ok((10, Some(13), false, false)),
        "emission" => Ok((11, Some(10), false, false)),
        "localRadiance" => Ok((12, Some(17), false, false)),
        "airVisibility" => Ok((13, Some(18), false, false)),
        "depth" => Ok((14, None, false, false)),
        "velocity" => Ok((15, Some(16), false, false)),
        "ids" => Ok((16, None, false, false)),
        "materialIds" => Ok((17, None, false, false)),
        "wireframe" => Ok((18, Some(0), true, false)),
        "cost" => Ok((19, None, false, true)),
        "cloud" => Ok((20, Some(25), false, false)),
        _ => Err("unknown live view mode"),
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(crate) struct LiveView {
    pub active: bool,
    pub mode: String,
    pub overlays: Vec<String>,
    pub xray: bool,
    pub isolate: bool,
    pub selected_tags: Vec<u32>,
    pub highlight_selected: bool,
    pub shadow_highlight: Option<crate::shadow_attribution::HighlightFilter>,
    pub freeze_shadows: bool,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct LiveFilterUniform {
    params: [u32; 4], // x=isolate, y=tagCount, z=xray, w=0
    tags: [[u32; 4]; MAX_SELECTED_VEC4],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct LivePresentUniform {
    info: [u32; 4],   // x=mode, y=width, z=height, w=flags
    params: [f32; 4], // x=exposure, y=tagCount, z=0, w=0
    tags: [[u32; 4]; MAX_SELECTED_VEC4],
}

fn pack_tags(tags: &[u32]) -> (u32, [[u32; 4]; MAX_SELECTED_VEC4]) {
    let mut out = [[0u32; 4]; MAX_SELECTED_VEC4];
    let n = tags.len().min(MAX_SELECTED);
    for (i, &tag) in tags.iter().take(n).enumerate() {
        out[i / 4][i % 4] = tag;
    }
    (n as u32, out)
}

const EXPAND_INDIRECT_WGSL: &str = r#"
@group(0) @binding(0) var<storage,read> cmd:array<u32>;
@group(0) @binding(1) var<storage,read> triangles:array<u32>;
@group(0) @binding(2) var<storage,read_write> edges:array<u32>;
@group(0) @binding(3) var<storage,read_write> out_cmd:array<u32>;
@compute @workgroup_size(64)
fn expand_indirect(@builtin(global_invocation_id) gid:vec3u){
    let count=cmd[0];
    if gid.x==0u{
        let cap=arrayLength(&edges)/2u;
        let clamped=min(count,cap);
        out_cmd[0]=clamped*2u;
        out_cmd[1]=1u;
        out_cmd[2]=0u;
        out_cmd[3]=0u;
        out_cmd[4]=0u;
    }
    let i=3u*gid.x;
    let j=2u*i;
    if i+2u>=count||j+5u>=arrayLength(&edges)||i+2u>=arrayLength(&triangles){return;}
    let a=triangles[i];let b=triangles[i+1u];let c=triangles[i+2u];
    edges[j]=a;edges[j+1u]=b;
    edges[j+2u]=b;edges[j+3u]=c;
    edges[j+4u]=c;edges[j+5u]=a;
}
"#;

/// Pipelines that compile while frames go on without them. Creating them in the
/// frame that first needs them would hold the picture until they are done, which
/// for the lighting shader can take many seconds.
struct Later<T>(Option<Rc<RefCell<Option<T>>>>);
impl<T> Default for Later<T> {
    fn default() -> Self {
        Self(None)
    }
}
impl<T: Clone + 'static> Later<T> {
    /// What `make` creates, once it has compiled. The first call starts that.
    /// `make` runs twice, and must only create pipelines.
    fn get(&mut self, host: Option<&PipelineBatch>, make: impl Fn() -> T + 'static) -> Option<T> {
        let cell = self.0.get_or_insert_with(|| {
            let cell = Rc::new(RefCell::new(None));
            let Some(batch) = host.map(PipelineBatch::again) else {
                cell.replace(Some(make()));
                return cell;
            };
            batch.collect();
            drop(make());
            // Frames in between create their own pipelines the usual way.
            batch.finish();
            let out = cell.clone();
            wasm_bindgen_futures::spawn_local(async move {
                batch.compile().await;
                batch.replay();
                let made = make();
                batch.finish();
                out.replace(Some(made));
            });
            cell
        });
        cell.borrow().clone()
    }
}

#[derive(Clone)]
struct LiveStagePipelines {
    scenery: RenderPipeline,
    custom_scenery: Option<(u32, RenderPipeline)>,
    models: Option<RenderPipeline>,
    custom_models: std::collections::BTreeMap<u32, RenderPipeline>,
}

impl LiveStagePipelines {
    fn new(
        d: &Device,
        module: &w::ShaderModule,
        custom_modules: &std::collections::BTreeMap<u32, w::ShaderModule>,
        terrain_master: u32,
        fragment: &str,
        format: Format,
        depth: bool,
        has_models: bool,
    ) -> Self {
        let build = |m: &w::ShaderModule, vs| raster(d, m, vs, Some(fragment), &[format], depth);
        let custom_scenery = (terrain_master != 0)
            .then(|| custom_modules.get(&terrain_master).map(|m| (terrain_master, build(m, "scenery"))))
            .flatten();
        let mut custom_models = std::collections::BTreeMap::new();
        if has_models {
            for (&master_id, m) in custom_modules {
                custom_models.insert(master_id, build(m, "visual"));
            }
        }
        Self {
            scenery: build(module, "scenery"),
            custom_scenery,
            models: has_models.then(|| build(module, "visual")),
            custom_models,
        }
    }
}

#[derive(Clone)]
struct WirePipelines {
    stages: LiveStagePipelines,
    expand_static: ComputePipeline,
    expand_indirect: ComputePipeline,
}

struct WireCache {
    model_generation: u32,
    source_indices: usize,
    model_indices: u32,
    sorted_capacity: u64,
    sorted_edges: Option<Buffer>,
    sorted_cmd: Buffer,
    instances_edges: Option<Buffer>,
    models_edges: Option<Buffer>,
}

struct StrokeCache {
    key: String,
    buffer: Option<Buffer>,
    count: u32,
}

pub(crate) struct LiveInspector {
    width: u32,
    height: u32,
    surface_format: Format,
    detail: bool,
    rtt: bool,
    custom_generation: u64,
    terrain_master: u32,
    has_models: bool,
    diag_module: w::ShaderModule,
    custom_diag_modules: std::collections::BTreeMap<u32, w::ShaderModule>,
    present_module: w::ShaderModule,
    filter_buf: Buffer,
    present_buf: Buffer,
    frame_buf: Buffer,
    depth: Image,
    sight: Image,
    shaded: Image,
    wire: Image,
    cost_dummy: Buffer,
    cost_buf: Option<Buffer>,
    sight_pipes: Later<LiveStagePipelines>,
    shade_pipes: Later<LiveStagePipelines>,
    wire_pipes: Later<WirePipelines>,
    cost_pipes: Later<LiveStagePipelines>,
    present_pipe: Later<RenderPipeline>,
    outline_pipe: Later<RenderPipeline>,
    stroke_pipe: Later<RenderPipeline>,
    wire_cache: Option<WireCache>,
    stroke_cache: Option<StrokeCache>,
    /// `sight` holds a drawn frame.
    sighted: bool,
    /// The last frame showed all that was asked for.
    complete: bool,
    last_mode: String,
    last_shaded: bool,
    last_frame: u32,
}

fn alpha_pipeline(
    d: &Device,
    module: &w::ShaderModule,
    vs: &str,
    fs: &str,
    format: Format,
) -> RenderPipeline {
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some(fs),
        layout: None,
        vertex: w::VertexState {
            module,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: w::PrimitiveState {
            topology: w::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState {
                format,
                blend: Some(w::BlendState::ALPHA_BLENDING),
                write_mask: w::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl LiveInspector {
    fn new(r: &Renderer, width: u32, height: u32) -> Self {
        let d = &r.device;
        let has_models = r.program.visuals.is_some();
        let mut forward = super::super::graphics::forward(
            r.program.graph.spec.as_ref(),
            r.program.detail,
            r.program.signals.feedback,
            r.program.rtt,
        );
        if r.program.signals.presentation_sim {
            forward = world::graphics::deformation::link(forward);
        }
        let diag = include_str!("../shaders/diagnostic_live.wgsl")
            .replace("tags:array<vec4u,16>", "tags:array<vec4u,64>")
            .replace("min(live_filter.params.y,64u)", "min(live_filter.params.y,256u)");
        let diag_module = shader(
            d,
            "live diagnostic raster",
            &[forward.as_str(), diag.as_str()].join("\n"),
            true,
        );
        let mut custom_diag_modules = std::collections::BTreeMap::new();
        for (master_id, active) in r.program.custom.active_iter() {
            let src = format!("{}\n{diag}", active.compiled.apply_to_main(&forward));
            let disable_deriv = active.programs.has_surface || active.programs.has_mask;
            let linked = crate::gpu::shader_source::link_custom(&src, true, disable_deriv);
            custom_diag_modules.insert(master_id, module(d, "live diagnostic custom", linked));
        }
        let present_src = include_str!("../shaders/diagnostic_live_present.wgsl")
            .replace("tags:array<vec4u,16>", "tags:array<vec4u,64>")
            .replace("min(u32(cfg.params.y),64u)", "min(u32(cfg.params.y),256u)");
        let present_module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("live diagnostic present"),
            source: w::ShaderSource::Wgsl(present_src.into()),
        });

        let [depth, sight, shaded, wire] = Self::images(d, width, height);

        let filter_buf = empty(
            d,
            "live filter uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<LiveFilterUniform>(),
        );
        let present_buf = empty(
            d,
            "live present uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<LivePresentUniform>(),
        );
        let frame_buf = empty(
            d,
            "live frame uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<Frame>(),
        );
        let cost_dummy = empty(d, "live cost dummy", Usage::STORAGE | Usage::COPY_DST, 16);

        Self {
            width,
            height,
            surface_format: r.config.format,
            detail: r.program.detail,
            rtt: r.program.rtt,
            custom_generation: r.program.custom.generation(),
            terrain_master: r.steady.custom_materials.terrain_master_id,
            has_models,
            diag_module,
            custom_diag_modules,
            present_module,
            filter_buf,
            present_buf,
            frame_buf,
            depth,
            sight,
            shaded,
            wire,
            cost_dummy,
            cost_buf: None,
            sight_pipes: Default::default(),
            shade_pipes: Default::default(),
            wire_pipes: Default::default(),
            cost_pipes: Default::default(),
            present_pipe: Default::default(),
            outline_pipe: Default::default(),
            stroke_pipe: Default::default(),
            wire_cache: None,
            stroke_cache: None,
            sighted: false,
            complete: false,
            last_mode: "presented".into(),
            last_shaded: false,
            last_frame: 0,
        }
    }

    fn images(d: &Device, width: u32, height: u32) -> [Image; 4] {
        [
            Image::new(d, "live sight depth", width, height, DEPTH),
            Image::new(d, "live sight", width, height, Format::Rgba32Uint),
            Image::with_usage(d, "live shaded", width, height, HDR, w::TextureUsages::STORAGE_BINDING),
            Image::new(d, "live wire", width, height, Format::Rgba8Unorm),
        ]
    }
    /// Follow the render size. The pipelines do not depend on it.
    fn resize(&mut self, d: &Device, width: u32, height: u32) {
        [self.depth, self.sight, self.shaded, self.wire] = Self::images(d, width, height);
        (self.width, self.height) = (width, height);
        self.cost_buf = None;
        self.sighted = false;
    }
    /// The pipelines of one geometry pass.
    fn stage(&self, d: &Device, fragment: &'static str, format: Format, depth: bool) -> impl Fn() -> LiveStagePipelines + 'static {
        let (d, module, custom_modules, terrain_master, models) = (
            d.clone(),
            self.diag_module.clone(),
            self.custom_diag_modules.clone(),
            self.terrain_master,
            self.has_models,
        );
        move || LiveStagePipelines::new(&d, &module, &custom_modules, terrain_master, fragment, format, depth, models)
    }

    pub(crate) fn invalidate_geometry(&mut self) {
        self.wire_cache = None;
        self.stroke_cache = None;
    }

    fn bind_stage(
        &self,
        r: &Renderer,
        pipeline: &RenderPipeline,
        kind: u8, // 0=sight, 1=shade, 2=wire, 3=cost
        extra: Option<(u32, &Buffer)>,
        cost_buf: Option<&Buffer>,
        custom_usage: Option<world::materials::MasterBindingUsage>,
    ) -> BindGroup {
        let s = &r.steady;
        let p = &r.program;
        let is_visual = extra.is_some();
        let mut list = vec![
            buf(0, &self.frame_buf),
            sample(9, &p.tile),
            tex(10, &s.materials.maps[0]),
            buf(12, &s.materials.settings),
            buf(38, &self.filter_buf),
        ];
        if let Some((slot, buf_ref)) = extra {
            list.push(buf(slot, buf_ref));
            if slot == 14 {
                let vis = s.world.visuals.as_ref().unwrap();
                list.push(buf(15, &vis.instances));
                list.push(buf(26, &vis.deltas));
            }
        }
        match kind {
            1 => {
                let t = &s.transport;
                list.extend([
                    tex(39, &s.shadow.view),
                    sample(3, &p.shadow_filter),
                    buf(28, &t.lights),
                    buf(29, &t.cluster_words),
                    tex(37, &s.distant.image.view),
                    buf(6, &t.buffers[0]),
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
                if let Some(bu) = custom_usage
                    && (bu.surface_uses_params || bu.mask_uses_params || (is_visual && bu.vertex_uses_params))
                {
                    list.push(buf(16, &s.custom_materials.buffer));
                }
                if p.rtt {
                    list.extend([tex(52, s.rtt.view()), sample(53, s.rtt.sampler())]);
                }
            }
            2 | 3 => {
                list.push(tex(24, &self.depth.view));
                if let Some(storage) = cost_buf {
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
            _ => {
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
        super::super::material_group(&r.device, p, &s.materials, pipeline, &list)
    }

    fn draw_geometry(
        &self,
        e: &mut w::CommandEncoder,
        r: &Renderer,
        pipes: &LiveStagePipelines,
        kind: u8,
        output: &Image,
        with_depth: bool,
        cost_buf: Option<&Buffer>,
    ) {
        let geo = &r.steady.world;
        let fixed_bg = self.bind_stage(r, &pipes.scenery, kind, None, cost_buf, None);
        let custom_fixed = pipes.custom_scenery.as_ref().and_then(|(tid, pipe)| {
            let bu = r.program.custom.get(*tid)?.programs.bindings;
            Some((pipe, self.bind_stage(r, pipe, kind, None, cost_buf, Some(bu))))
        });
        let models_bg = pipes.models.as_ref().zip(geo.visuals.as_ref()).map(|(p, v)| {
            self.bind_stage(r, p, kind, Some((14, &v.joints)), cost_buf, None)
        });
        let mut custom_model_bgs = std::collections::BTreeMap::new();
        if let Some(v) = geo.visuals.as_ref() {
            for (&master_id, pipe) in &pipes.custom_models {
                if let Some(active) = r.program.custom.get(master_id) {
                    let bg = self.bind_stage(
                        r,
                        pipe,
                        kind,
                        Some((14, &v.joints)),
                        cost_buf,
                        Some(active.programs.bindings),
                    );
                    custom_model_bgs.insert(master_id, bg);
                }
            }
        }

        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("live inspector geometry"),
            color_attachments: &[raster::clear(&output.view)],
            depth_stencil_attachment: with_depth.then(|| z_attach_scene(&self.depth.view)).flatten(),
            ..Default::default()
        });
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        pass.set_index_buffer(geo.sorted.slice(..), w::IndexFormat::Uint32);
        if let Some((pipe, bg)) = custom_fixed.as_ref() {
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            pass.draw_indexed_indirect(&geo.commands, 0);
            if geo.instances.count > 0 {
                pass.set_pipeline(&pipes.scenery);
                pass.set_bind_group(0, &fixed_bg, &[]);
                geo.instances.draw(&mut pass, &geo.source, false);
            }
        } else {
            pass.set_pipeline(&pipes.scenery);
            pass.set_bind_group(0, &fixed_bg, &[]);
            pass.draw_indexed_indirect(&geo.commands, 0);
            geo.instances.draw(&mut pass, &geo.source, false);
        }
        if let Some(((prog, bg), v)) = pipes
            .models
            .as_ref()
            .zip(models_bg.as_ref())
            .zip(geo.visuals.as_ref())
        {
            if let Some(c) = &v.cuts {
                pass.set_pipeline(prog);
                pass.set_bind_group(0, bg, &[]);
                pass.set_vertex_buffer(0, v.vertices.slice(..));
                c.draw(&mut pass, &v.instance_ids, 4, None);
            }
            v.bind_model_buffers(&mut pass, true);
            let mut active_master: Option<u32> = None;
            for (indices, copies, master) in v.submitted_with_masters() {
                let eff = if master != 0
                    && pipes.custom_models.contains_key(&master)
                    && custom_model_bgs.contains_key(&master)
                {
                    master
                } else {
                    0
                };
                if active_master != Some(eff) {
                    if eff == 0 {
                        pass.set_pipeline(prog);
                        pass.set_bind_group(0, bg, &[]);
                    } else {
                        pass.set_pipeline(&pipes.custom_models[&eff]);
                        pass.set_bind_group(0, &custom_model_bgs[&eff], &[]);
                    }
                    active_master = Some(eff);
                }
                pass.draw_indexed(indices, 0, copies);
            }
        }
    }

    fn ensure_wire_cache(&mut self, e: &mut w::CommandEncoder, r: &Renderer, pipes: &WirePipelines) {
        let d = &r.device;
        let (expand_static_pipe, expand_indirect_pipe) = (&pipes.expand_static, &pipes.expand_indirect);
        let geo = &r.steady.world;
        let model_indices = geo.visuals.as_ref().map_or(0, |v| v.index_count());
        let sorted_cap = geo.sorted.size();
        let valid = self.wire_cache.as_ref().is_some_and(|c| {
            c.model_generation == geo.model_generation
                && c.source_indices == geo.index_count
                && c.model_indices == model_indices
                && c.sorted_capacity == sorted_cap
        });
        if !valid {
            let limit = u64::from(d.limits().max_storage_buffer_binding_size);
            let expand_static = |e: &mut w::CommandEncoder, src: &Buffer, count: u32| -> Option<Buffer> {
                if count < 3 || count % 3 != 0 {
                    return None;
                }
                let size = u64::from(count) * 8;
                if size > limit || src.size() > limit || size / 2 > src.size() {
                    return None;
                }
                let out = empty(d, "live wire edges", Usage::STORAGE | Usage::INDEX, size as usize);
                let bg = group(d, expand_static_pipe, &[buf(0, src), buf(1, &out)]);
                dispatch(
                    e,
                    "live expand static wire",
                    expand_static_pipe,
                    &bg,
                    (count / 3).div_ceil(64),
                    1,
                    None,
                );
                Some(out)
            };
            let instances_edges = expand_static(e, &geo.source, geo.index_count as u32);
            let models_edges = geo
                .visuals
                .as_ref()
                .and_then(|v| expand_static(e, &v.indices, v.index_count()));
            let sorted_edges = if sorted_cap >= 12 && sorted_cap * 2 <= limit && sorted_cap <= limit
            {
                Some(empty(
                    d,
                    "live sorted wire edges",
                    Usage::STORAGE | Usage::INDEX,
                    (sorted_cap * 2) as usize,
                ))
            } else {
                None
            };
            let sorted_cmd = empty(
                d,
                "live sorted wire cmd",
                Usage::STORAGE | Usage::INDIRECT | Usage::COPY_DST,
                20,
            );
            self.wire_cache = Some(WireCache {
                model_generation: geo.model_generation,
                source_indices: geo.index_count,
                model_indices,
                sorted_capacity: sorted_cap,
                sorted_edges,
                sorted_cmd,
                instances_edges,
                models_edges,
            });
        }
        // Expand dynamic culled terrain/static indices each frame on GPU (zero readback).
        if let Some(cache) = &self.wire_cache
            && let Some(edges) = &cache.sorted_edges
        {
            let max_tris = (geo.index_count / 3).max(1) as u32;
            let bg = group(
                &r.device,
                expand_indirect_pipe,
                &[
                    buf(0, &geo.commands),
                    buf(1, &geo.sorted),
                    buf(2, edges),
                    buf(3, &cache.sorted_cmd),
                ],
            );
            dispatch(
                e,
                "live expand sorted wire",
                expand_indirect_pipe,
                &bg,
                max_tris.div_ceil(64),
                1,
                None,
            );
        }
    }

    fn draw_wireframe(&self, e: &mut w::CommandEncoder, r: &Renderer, wire_pipes: &LiveStagePipelines) {
        let Some(cache) = &self.wire_cache else { return };
        let geo = &r.steady.world;
        let fixed_bg = self.bind_stage(r, &wire_pipes.scenery, 2, None, None, None);
        let models_bg = wire_pipes
            .models
            .as_ref()
            .zip(geo.visuals.as_ref())
            .map(|(p, v)| self.bind_stage(r, p, 2, Some((14, &v.joints)), None, None));
        let mut custom_model_bgs = std::collections::BTreeMap::new();
        if let Some(v) = geo.visuals.as_ref() {
            for (&master_id, pipe) in &wire_pipes.custom_models {
                if let Some(active) = r.program.custom.get(master_id) {
                    let bg = self.bind_stage(
                        r,
                        pipe,
                        2,
                        Some((14, &v.joints)),
                        None,
                        Some(active.programs.bindings),
                    );
                    custom_model_bgs.insert(master_id, bg);
                }
            }
        }

        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("live inspector wireframe"),
            color_attachments: &[raster::clear(&self.wire.view)],
            depth_stencil_attachment: None,
            ..Default::default()
        });
        pass.set_pipeline(&wire_pipes.scenery);
        pass.set_bind_group(0, &fixed_bg, &[]);
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        if let Some(edges) = &cache.sorted_edges {
            pass.set_index_buffer(edges.slice(..), w::IndexFormat::Uint32);
            pass.draw_indexed_indirect(&cache.sorted_cmd, 0);
        }
        if let Some(edges) = &cache.instances_edges {
            pass.set_index_buffer(edges.slice(..), w::IndexFormat::Uint32);
            for (span, copies) in geo.instances.submitted() {
                if !span.is_empty() && !copies.is_empty() {
                    pass.draw_indexed(span.start * 2..span.end * 2, 0, copies);
                }
            }
        }
        if let Some((((prog, bg), v), edges)) = wire_pipes
            .models
            .as_ref()
            .zip(models_bg.as_ref())
            .zip(geo.visuals.as_ref())
            .zip(cache.models_edges.as_ref())
        {
            pass.set_vertex_buffer(0, v.vertices.slice(..));
            pass.set_vertex_buffer(1, v.instance_ids.slice(..));
            pass.set_index_buffer(edges.slice(..), w::IndexFormat::Uint32);
            let mut active_master: Option<u32> = None;
            for (span, copies, master) in v.submitted_with_masters() {
                if !span.is_empty() && !copies.is_empty() {
                    let eff = if master != 0
                        && wire_pipes.custom_models.contains_key(&master)
                        && custom_model_bgs.contains_key(&master)
                    {
                        master
                    } else {
                        0
                    };
                    if active_master != Some(eff) {
                        if eff == 0 {
                            pass.set_pipeline(prog);
                            pass.set_bind_group(0, bg, &[]);
                        } else {
                            pass.set_pipeline(&wire_pipes.custom_models[&eff]);
                            pass.set_bind_group(0, &custom_model_bgs[&eff], &[]);
                        }
                        active_master = Some(eff);
                    }
                    pass.draw_indexed(span.start * 2..span.end * 2, 0, copies);
                }
            }
        }
    }

    fn build_bounds_strokes(r: &Renderer, game: &Game, selected: &[u32], sketch: &mut overlay::Sketch) {
        if !sketch.needs("bounds") {
            return;
        }
        let is_sel = |tag: u32| selected.contains(&tag);
        let draw_proxy = |sketch: &mut overlay::Sketch, p: &BoxProxy, default_color: u32| {
            let tag = (-p.min[3]).max(0.0) as u32;
            let lo = vec3(p.min[0], p.min[1], p.min[2]);
            let hi = vec3(p.max[0], p.max[1], p.max[2]);
            if !lo.is_finite() || !hi.is_finite() || (hi - lo).length_squared() < 1e-6 {
                return;
            }
            let color = if tag != 0 && is_sel(tag) { 0xffd84d } else { default_color };
            sketch.cube("bounds", Mat4::IDENTITY, lo, hi, color);
        };
        for p in &r.steady.world.manifest.proxies {
            draw_proxy(sketch, p, 0x52e5ff);
        }
        if let Some(vis) = &r.steady.world.visuals {
            for p in vis.proxies() {
                draw_proxy(sketch, p, 0x7df78a);
            }
        }
        // Fallback: authored entities with Prop/Visual/Light.
        for (i, entity) in game.project.scene.entities.iter().enumerate() {
            let tag = 2000 + i as u32;
            let tr = &entity.components.transform;
            let has_geom = entity.components.prop.is_some()
                || entity.components.visual.is_some()
                || entity.components.light.is_some();
            if !has_geom {
                continue;
            }
            let prop_size = entity
                .components
                .prop
                .as_ref()
                .map(|p| Vec3::from_array(p.size))
                .unwrap_or(Vec3::ONE);
            let center = Vec3::from_array(tr.translation);
            let scale = (Vec3::from_array(tr.scale).abs() * prop_size.abs()).max(Vec3::splat(0.15));
            let half = scale * 0.5;
            let rot = Quat::from_array(tr.rotation).normalize();
            let model = Mat4::from_rotation_translation(rot, center);
            let color = if is_sel(tag) { 0xffd84d } else { 0x45c8ff };
            sketch.cube("bounds", model, -half, half, color);
        }
    }

    fn ensure_strokes(&mut self, r: &Renderer, game: &Game, view: &LiveView) {
        if view.overlays.is_empty() {
            self.stroke_cache = None;
            return;
        }
        let shadow_key = if view.overlays.iter().any(|o| o == "shadowCasters") {
            let meta = r
                .active_shadow_attribution()
                .map(|(a, frozen)| (a.frame, a.tick, frozen, a.total_submitted_triangles));
            format!("{meta:?}:{:?}", view.shadow_highlight)
        } else {
            String::new()
        };
        let key = format!(
            "{}:{}:{:?}:{:?}:{}",
            game.tick(),
            r.steady.world.model_generation,
            view.overlays,
            view.selected_tags,
            shadow_key
        );
        if self.stroke_cache.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let opts = Options {
            overlays: view.overlays.clone(),
            low: 1,
            high: 0x00ff_ffff,
            xray: view.xray,
            shadow_highlight: view.shadow_highlight.clone(),
            ..Default::default()
        };
        let Ok(mut sketch) = overlay::Sketch::new(&opts) else {
            self.stroke_cache = None;
            return;
        };
        Self::build_bounds_strokes(r, game, &view.selected_tags, &mut sketch);
        let _ = spatial::physics(game, &mut sketch);
        let _ = spatial::navigation(game, &r.frame, &opts, &mut sketch);
        sketch.shadow_casters(
            r.active_shadow_attribution().map(|(a, _)| a),
            view.shadow_highlight.as_ref(),
        );
        if sketch.needs("skeleton") || sketch.needs("joints") {
            let g = &r.steady.world;
            let (joints, _) = if let Some(v) = &g.visuals {
                v.posed_joints(&g.manifest.visuals, 1, 0x00ff_ffff, pose::MAX_JOINTS)
                    .unwrap_or_default()
            } else {
                (vec![], 0)
            };
            let _ = pose::joint_rows(&joints, &r.frame, &mut sketch);
        }
        let uploaded = sketch.upload_all(&r.device);
        let (buffer, count) = match uploaded {
            Some((b, n)) => (Some(b), n),
            None => (None, 0),
        };
        self.stroke_cache = Some(StrokeCache { key, buffer, count });
    }
}

impl Renderer {
    pub(crate) fn invalidate_live_inspector(&mut self) {
        if let Some(live) = &mut self.live {
            live.invalidate_geometry();
        }
    }

    pub(crate) fn encode_live_view(
        &mut self,
        game: &Game,
        e: &mut w::CommandEncoder,
        display: &w::TextureView,
        view: &LiveView,
    ) -> JsResult<()> {
        if !view.active {
            return Ok(());
        }
        let (present_mode, shaded_channel, needs_wire, needs_cost) =
            mode_spec(&view.mode).map_err(err)?;
        let [w, h, _, _] = self.targets.dimensions();
        let rebuild = self.live.as_ref().is_none_or(|l| {
            l.surface_format != self.config.format
                || l.detail != self.program.detail
                || l.rtt != self.program.rtt
                || l.custom_generation != self.program.custom.generation()
                || l.terrain_master != self.steady.custom_materials.terrain_master_id
                || l.has_models != self.program.visuals.is_some()
        });
        if rebuild {
            self.live = Some(Box::new(LiveInspector::new(self, w, h)));
        }

        // Take ownership temporarily so we can pass `&*self` into helper methods cleanly.
        let mut live = self.live.take().unwrap();
        if [live.width, live.height] != [w, h] {
            live.resize(&self.device, w, h);
        }
        let (tag_count, packed_tags) = pack_tags(&view.selected_tags);
        let isolate = view.isolate && tag_count > 0;
        let filter = LiveFilterUniform {
            params: [isolate as u32, tag_count, view.xray as u32, 0],
            tags: packed_tags,
        };
        self.queue
            .write_buffer(&live.filter_buf, 0, bytemuck::bytes_of(&filter));

        let effective_channel = if present_mode == 0 && isolate {
            Some(0u32)
        } else {
            shaded_channel
        };

        // Start every compile this view needs, then draw with the finished ones.
        // Until the view has all of them, the game's own picture stays.
        let d = &self.device;
        let host = self.pipelines.as_ref();
        let sight_pipes = live.sight_pipes.get(host, live.stage(d, "live_sight", Format::Rgba32Uint, true));
        let needs_shade = effective_channel.is_some_and(|c| c != 25);
        let shade_pipes = if needs_shade { live.shade_pipes.get(host, live.stage(d, "live_shaded", HDR, true)) } else { None };
        let wire_pipes = if needs_wire {
            let stages = live.stage(d, "diagnostic_wire", Format::Rgba8Unorm, false);
            let d = d.clone();
            live.wire_pipes.get(host, move || {
                let expand = |label, code: &str, entry| {
                    let source = w::ShaderSource::Wgsl(code.into());
                    cs(&d, &d.create_shader_module(w::ShaderModuleDescriptor { label: Some(label), source }), entry)
                };
                WirePipelines {
                    stages: stages(),
                    expand_static: expand("live wire static expand", include_str!("../shaders/diagnostic_edges.wgsl"), "expand"),
                    expand_indirect: expand("live wire indirect expand", EXPAND_INDIRECT_WGSL, "expand_indirect"),
                }
            })
        } else {
            None
        };
        let cost_pipes = if needs_cost { live.cost_pipes.get(host, live.stage(d, "live_cost", Format::Rgba8Unorm, false)) } else { None };
        let screen_pipe = |fragment: &'static str| {
            let (d, module, format) = (d.clone(), live.present_module.clone(), live.surface_format);
            move || match fragment {
                "live_outline" => alpha_pipeline(&d, &module, "fullscreen", fragment, format),
                _ => screen(&d, &module, fragment, format),
            }
        };
        let full = present_mode != 0 || isolate;
        let outlined = view.highlight_selected && tag_count > 0;
        let present_pipe = if full { live.present_pipe.get(host, screen_pipe("live_present")) } else { None };
        let outline_pipe = if outlined { live.outline_pipe.get(host, screen_pipe("live_outline")) } else { None };
        let ready = sight_pipes.is_some()
            && (!needs_shade || shade_pipes.is_some())
            && (!needs_wire || wire_pipes.is_some())
            && (!needs_cost || cost_pipes.is_some())
            && (!full || present_pipe.is_some());
        live.complete = ready && (full || !outlined || outline_pipe.is_some());
        let Some(sight_pipes) = sight_pipes else {
            self.live = Some(live);
            return Ok(());
        };
        let effective_channel = effective_channel.filter(|_| ready);
        let present_mode = if ready { present_mode } else { 0 };

        let mut f = *self.frame;
        f.mask = [0, 0, 0, view.xray as u32];
        f.settings[2] = effective_channel.unwrap_or(0);
        self.queue
            .write_buffer(&live.frame_buf, 0, bytemuck::bytes_of(&f));

        // 1. Always render sight + depth (fast GPU-only pass for instant 1-pixel hover/pick & outlines).
        live.draw_geometry(e, self, &sight_pipes, 0, &live.sight, true, None);
        live.sighted = true;

        // 2. Render shaded diagnostic channel when needed (including presented+isolate).
        if effective_channel == Some(25) {
            if let Some(diag) = self.program.clouds.diagnostic() {
                let cur = (self.frames % 2) as usize;
                let bg = group(
                    &self.device,
                    diag,
                    &[
                        buf(0, &self.steady.uniform),
                        tex(5, &self.targets.depth.view),
                        tex(8, self.targets.clouds.hist_view(cur)),
                        tex(9, self.targets.clouds.meta_view(cur)),
                        tex(10, &live.shaded.view),
                    ],
                );
                dispatch(
                    e,
                    "live cloud diagnostic",
                    diag,
                    &bg,
                    w.div_ceil(8),
                    h.div_ceil(8),
                    None,
                );
            }
        } else if let Some(pipes) = shade_pipes.as_ref().filter(|_| ready) {
            live.draw_geometry(e, self, pipes, 1, &live.shaded, true, None);
        }

        // 3. Wireframe expansion + rasterization (zero CPU readback).
        if let Some(pipes) = wire_pipes.as_ref().filter(|_| ready) {
            live.ensure_wire_cache(e, self, pipes);
            live.draw_wireframe(e, self, &pipes.stages);
        }

        // 4. Fragment cost counters.
        if let Some(pipes) = cost_pipes.as_ref().filter(|_| ready) {
            let size = (w as usize) * (h as usize) * 16;
            let limit = self.device.limits().max_storage_buffer_binding_size as usize;
            if size <= limit {
                if live.cost_buf.as_ref().is_none_or(|b| b.size() as usize != size) {
                    live.cost_buf = Some(empty(
                        &self.device,
                        "live cost counters",
                        Usage::STORAGE | Usage::COPY_DST,
                        size,
                    ));
                }
                if let Some(cb) = &live.cost_buf {
                    e.clear_buffer(cb, 0, None);
                    live.draw_geometry(
                        e,
                        self,
                        pipes,
                        3,
                        &live.wire,
                        false,
                        Some(cb),
                    );
                }
            }
        }

        // 5. Present diagnostic channel or selection outline onto display.
        let is_srgb = matches!(
            self.config.format,
            Format::Bgra8UnormSrgb | Format::Rgba8UnormSrgb
        );
        let flags = (is_srgb as u32)
            | ((isolate as u32) << 1)
            | ((view.highlight_selected as u32) << 2)
            | ((live.cost_buf.is_some() as u32) << 3);
        let exposure = (self.frame.grade.y * self.grade.stops.exp2()).clamp(0.05, 64.0);
        let present_u = LivePresentUniform {
            info: [present_mode, w, h, flags],
            params: [exposure, tag_count as f32, 0.0, 0.0],
            tags: packed_tags,
        };
        self.queue
            .write_buffer(&live.present_buf, 0, bytemuck::bytes_of(&present_u));

        if let Some(present_pipe) = present_pipe.as_ref().filter(|_| ready) {
            let cost_ref = live.cost_buf.as_ref().unwrap_or(&live.cost_dummy);
            let bg = group(
                &self.device,
                present_pipe,
                &[
                    buf(0, &live.present_buf),
                    tex(1, &live.sight.view),
                    tex(2, &live.shaded.view),
                    tex(3, &live.wire.view),
                    buf(4, cost_ref),
                ],
            );
            quad(e, "live diagnostic present", present_pipe, &bg, display, None);
        } else if let Some(outline_pipe) = &outline_pipe {
            let bg = group(
                &self.device,
                outline_pipe,
                &[buf(0, &live.present_buf), tex(1, &live.sight.view)],
            );
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("live selection outline"),
                color_attachments: &[attach(display, true)],
                ..Default::default()
            });
            pass.set_pipeline(outline_pipe);
            pass.set_bind_group(0, &bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 6. Spatial overlays (bounds, colliders, navigation, skeleton, joints) with xray.
        live.ensure_strokes(self, game, view);
        if live
            .stroke_cache
            .as_ref()
            .is_some_and(|c| c.count > 0 && c.buffer.is_some())
        {
            let (d, format) = (self.device.clone(), live.surface_format);
            let stroke_pipe = live.stroke_pipe.get(self.pipelines.as_ref(), move || {
                let module = shader(&d, "live diagnostic strokes", include_str!("../shaders/diagnostic_overlay.wgsl"), false);
                alpha_pipeline(&d, &module, "diagnostic_stroke", "paint", format)
            });
            live.complete &= stroke_pipe.is_some();
            if let Some(stroke_pipe) = &stroke_pipe {
                let cache = live.stroke_cache.as_ref().unwrap();
                let buf_ref = cache.buffer.as_ref().unwrap();
                let bg = group(
                    &self.device,
                    stroke_pipe,
                    &[
                        buf(0, &live.frame_buf),
                        buf(1, buf_ref),
                        tex(2, &live.depth.view),
                    ],
                );
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("live spatial overlays"),
                    color_attachments: &[attach(display, true)],
                    ..Default::default()
                });
                pass.set_pipeline(stroke_pipe);
                pass.set_bind_group(0, &bg, &[]);
                pass.draw(0..6, 0..cache.count);
            }
        }

        live.last_mode = if view.mode.is_empty() || !ready {
            "presented".into()
        } else {
            view.mode.clone()
        };
        live.last_shaded = effective_channel.is_some();
        live.last_frame = self.frames.wrapping_add(1);
        self.live = Some(live);
        Ok(())
    }
}

fn resolve_tag_entity(r: &Renderer, game: &Game, tag: u32) -> (Option<String>, &'static str) {
    if tag == 0 {
        return (None, "none");
    }
    if let Some(id) = r.steady.world.manifest.labels.get(&tag) {
        return (Some(id.clone()), "entity");
    }
    if let Some(id) = r.steady.world.visuals.as_ref().and_then(|v| v.cell_label(tag)) {
        return (Some(id.into()), "entity");
    }
    if tag >= 2000 {
        let idx = (tag - 2000) as usize;
        if let Some(entity) = game.project.scene.entities.get(idx) {
            return (Some(entity.id.clone()), "entity");
        }
    }
    match tag {
        1000 => (Some("terrain".into()), "terrain"),
        1001 => (Some("water".into()), "water"),
        1002 => (Some("cover".into()), "cover"),
        1003 => (Some("foliage".into()), "foliage"),
        _ => (None, "unknown"),
    }
}

#[wasm_bindgen]
impl Renderer {
    /// Whether the last frame left out part of the live view, whose shaders
    /// are still compiling.
    #[wasm_bindgen(js_name=liveCompiling)]
    pub fn live_compiling(&self) -> bool {
        self.live.as_ref().is_some_and(|live| !live.complete)
    }
    /// Read a single 1x1 pixel from the GPU live sight & active buffer textures
    /// (256-byte row copy) to resolve exact entity ID, material slot, world XYZ,
    /// axial/device depth, and active buffer value without colliders.
    #[wasm_bindgen(js_name=livePick)]
    pub async fn live_pick(&self, game: &Game, u: f32, v: f32) -> JsResult<String> {
        let Some(live) = &self.live else {
            return Ok(json!({"hit":false,"reason":"live inspector is not active"}).to_string());
        };
        if !live.sighted {
            return Ok(json!({"hit":false,"compiling":true,"reason":"the picker's shaders are still compiling"}).to_string());
        }
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return Ok(json!({"hit":false,"reason":"coordinates out of bounds"}).to_string());
        }
        let ix = ((u * live.width as f32).floor() as i32).clamp(0, live.width as i32 - 1) as u32;
        let iy = ((v * live.height as f32).floor() as i32).clamp(0, live.height as i32 - 1) as u32;
        let pitch = w::COPY_BYTES_PER_ROW_ALIGNMENT;
        let sight_stage = self.staging(pitch as usize);
        let val_stage = self.staging(pitch as usize);
        let val_src = if live.last_shaded {
            &live.shaded
        } else {
            &self.targets.color
        };

        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture: &live.sight.texture,
                mip_level: 0,
                origin: w::Origin3d { x: ix, y: iy, z: 0 },
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyBufferInfo {
                buffer: &sight_stage,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            w::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        e.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture: &val_src.texture,
                mip_level: 0,
                origin: w::Origin3d { x: ix, y: iy, z: 0 },
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyBufferInfo {
                buffer: &val_stage,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            w::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([e.finish()]);
        let sight_bytes = mapped(&sight_stage).await?;
        let val_bytes = mapped(&val_stage).await?;

        let u32_at = |buf: &[u8], i: usize| {
            u32::from_le_bytes(buf[i * 4..i * 4 + 4].try_into().unwrap())
        };
        let tag = u32_at(&sight_bytes, 0);
        let kind_plus_one = u32_at(&sight_bytes, 1);
        let axial = f32::from_bits(u32_at(&sight_bytes, 2));
        let device_depth = f32::from_bits(u32_at(&sight_bytes, 3));

        let mut buf_val = [0.0f32; 4];
        for i in 0..4 {
            buf_val[i] = half::f16::from_le_bytes([val_bytes[i * 2], val_bytes[i * 2 + 1]]).to_f32();
        }
        if kind_plus_one == 0 {
            return Ok(json!({
                "hit": false,
                "pixel": [ix, iy],
                "mode": live.last_mode,
                "frame": live.last_frame,
                "bufferValue": buf_val
            })
            .to_string());
        }

        let ndc_x = ((ix as f32 + 0.5) / live.width as f32) * 2.0 - 1.0;
        let ndc_y = 1.0 - ((iy as f32 + 0.5) / live.height as f32) * 2.0;
        let clip_p = self.frame.inv_clip * Vec4::new(ndc_x, ndc_y, device_depth, 1.0);
        let world_pos = if clip_p.w.abs() > 1e-6 {
            (clip_p.truncate() / clip_p.w).to_array()
        } else {
            [0.0; 3]
        };

        let mat_class = kind_plus_one - 1;
        let material_slot: Option<u32> = if mat_class >= 64 {
            Some(mat_class - 64)
        } else {
            None
        };
        let material_id = material_slot.and_then(|slot| {
            self.steady
                .world
                .manifest
                .materials
                .iter()
                .find(|m| m.slot == slot)
                .map(|m| m.id.clone())
        });
        let (entity, kind) = resolve_tag_entity(self, game, tag);

        Ok(json!({
            "hit": true,
            "tag": tag,
            "entity": entity,
            "kind": kind,
            "materialClass": mat_class,
            "materialSlot": material_slot,
            "material": material_id,
            "worldPos": world_pos,
            "axialDepth": axial,
            "deviceDepth": device_depth,
            "bufferValue": buf_val,
            "mode": live.last_mode,
            "pixel": [ix, iy],
            "frame": live.last_frame
        })
        .to_string())
    }
}
