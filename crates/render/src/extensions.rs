//! GPU ABI 1. A package sees only the resources declared in its grant-checked
//! graph. No renderer handles, device queues or simulation pointers cross it.
use super::*;
use crate::shared::{Flag, Shared};
use std::collections::BTreeMap as Map;
use w::{BindingType as Ty, BufferUsages as B, ShaderStages as Mask, TextureUsages as T};
use world::extension_gpu::{
    self as abi, Access, Binding, Blend, Depth, Format, Graph, Resource, Stage,
};

#[derive(Clone, Copy, bytemuck::Zeroable, bytemuck::Pod)]
#[repr(C)]
struct Uniform {
    clip: Mat4,
    previous: Mat4,
    inverse_clip: Mat4,
    eye: Vec4,
    sun: Vec4,
    weather: Vec4,
    storm: Vec4,
    screen: Vec4,
    clock: Vec4,
    ids: [u32; 4],
    sky: Vec4,
    tint: Vec4,
    solar: Vec4,
    lunar: Vec4,
    direct: Vec4,
    aerial: Vec4,
}
const _: () = assert!(std::mem::size_of::<Uniform>() as u64 == abi::FRAME_BYTES);

enum Allocation {
    Buffer(Buffer),
    Image(Image),
}
impl Allocation {
    fn create(
        d: &Device,
        q: &Queue,
        project: &world::Project,
        spec: &Resource,
    ) -> Result<Self, String> {
        if let Resource::Texture {
            extent: [x, y],
            format: f,
        } = *spec
        {
            let image = Image::with_usage(
                d,
                "plugin texture",
                x,
                y,
                format(f),
                T::STORAGE_BINDING | T::COPY_SRC | T::COPY_DST,
            );
            return Ok(Self::Image(image));
        }
        let b = empty(
            d,
            "plugin storage",
            B::STORAGE | B::COPY_DST | B::COPY_SRC,
            spec.bytes() as usize,
        );
        match spec {
            Resource::Terrain { origin_channel: None, .. } => {
                let data = spec.terrain_heights(project.game.terrain())?;
                q.write_buffer(&b, 0, bytemuck::cast_slice(&data));
            }
            Resource::Buffer { data, .. } if !data.is_empty() => {
                q.write_buffer(&b, 0, &spec.initial()?)
            }
            _ => (),
        }
        Ok(Self::Buffer(b))
    }
}
fn format(f: Format) -> TextureFormat {
    match f {
        Format::Rgba16Float => HDR,
        Format::Rgba8Unorm => TextureFormat::Rgba8Unorm,
        Format::R32Float => TextureFormat::R32Float,
    }
}
fn buffer(ty: w::BufferBindingType) -> Ty {
    Ty::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}
fn sampled(sample_type: w::TextureSampleType) -> Ty {
    Ty::Texture {
        sample_type,
        view_dimension: w::TextureViewDimension::D2,
        multisampled: false,
    }
}
fn ty(g: &Graph, b: &Binding) -> Ty {
    let float = |filterable| sampled(w::TextureSampleType::Float { filterable });
    match b.resource.as_str() {
        input if abi::material(input).is_some() => float(true),
        "@scene" | "@sky" | "@normals" => float(true),
        "@ids" | "@materialIds" => sampled(w::TextureSampleType::Uint),
        "@depth" => sampled(w::TextureSampleType::Depth),
        "@repeat" | "@clamp" => Ty::Sampler(w::SamplerBindingType::Filtering),
        "@params" => buffer(w::BufferBindingType::Storage { read_only: true }),
        id => match &g.resources[id] {
            Resource::Texture { format: f, .. } if b.access == Access::Write => {
                Ty::StorageTexture {
                    access: w::StorageTextureAccess::WriteOnly,
                    format: format(*f),
                    view_dimension: w::TextureViewDimension::D2,
                }
            }
            Resource::Texture { format: f, .. } => float(*f != Format::R32Float),
            _ => buffer(w::BufferBindingType::Storage {
                read_only: b.access == Access::Read,
            }),
        },
    }
}
#[derive(Clone)]
enum Pipeline {
    Compute(ComputePipeline),
    Render(RenderPipeline),
}
#[derive(Clone)]
struct Program {
    name: String,
    spec: abi::Pass,
    pipeline: Pipeline,
    layout: w::BindGroupLayout,
    bind: Option<BindGroup>,
    executed: bool,
    vertices: u32,
    instances_per_layer: u32,
    partial_row_bytes: usize,
    copies: [bool; 2],
    index: u32,
}
impl Program {
    fn surface(d:&Device,label:Option<&str>,slots:&w::PipelineLayout,p:&abi::Pass,
               module:&w::ShaderModule,measured:bool)->RenderPipeline {
        let blend = match p.blend {
            Blend::Replace => None,
            Blend::Alpha => Some(w::BlendState::ALPHA_BLENDING),
            Blend::Add => Some(w::BlendState {
                color: w::BlendComponent {
                    src_factor: w::BlendFactor::SrcAlpha,
                    dst_factor: w::BlendFactor::One,
                    operation: w::BlendOperation::Add,
                },
                alpha: w::BlendComponent::REPLACE,
            }),
        };
        let mut targets = vec![Some(w::ColorTargetState {
            format: HDR,
            blend,
            write_mask: if blend.is_none() {
                w::ColorWrites::ALL
            } else {
                w::ColorWrites::COLOR
            },
        })];
        if p.stage == Stage::Draw {
            targets.push(Some(w::ColorTargetState {
                format: HDR,
                blend: None,
                write_mask: if blend.is_none() {
                    w::ColorWrites::ALL
                } else {
                    w::ColorWrites::empty()
                },
            }))
        }
        if measured {
            targets.push(Some(coverage::target()));
        }
        d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label,
            layout: Some(slots),
            vertex: w::VertexState {
                module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(w::FragmentState {
                module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            primitive: Default::default(),
            depth_stencil: (p.depth != Depth::None).then_some(w::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(p.depth == Depth::Write),
                depth_compare: Some(w::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    }
    fn new(d: &Device, owner: &str, g: &Graph, p: &abi::Pass, index: u32) -> Result<Self, String> {
        let name = format!("plugin.{owner}.{}", p.id);
        let label = Some(name.as_str());
        let stage = if p.compute() {
            Mask::COMPUTE
        } else {
            Mask::VERTEX_FRAGMENT
        };
        let entries = std::iter::once(buffer(w::BufferBindingType::Uniform))
            .chain(p.bindings.iter().map(|b| ty(g, b)))
            .chain(p.scene_inputs().map(illumination::entry))
            .enumerate()
            .map(|(i, ty)| w::BindGroupLayoutEntry {
                binding: i as u32,
                ty,
                visibility: stage,
                count: None,
            })
            .collect::<Vec<_>>();
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label,
            entries: &entries,
        });
        let slots = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = &d.create_shader_module(w::ShaderModuleDescriptor {
            label,
            source: w::ShaderSource::Wgsl(g.wgsl(p)?.into()),
        });
        let pipeline = if p.compute() {
            Pipeline::Compute(d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                label,
                layout: Some(&slots),
                module,
                entry_point: Some("cs_main"),
                compilation_options: Default::default(),
                cache: None,
            }))
        } else {
            Pipeline::Render(Self::surface(d,label,&slots,p,module,false))
        };
        let mut spec = p.clone();
        spec.source = String::new();
        Ok(Self {
            name,
            spec,
            pipeline,
            layout,
            bind: None,
            executed: false,
            vertices: p.vertices,
            instances_per_layer: 0,
            partial_row_bytes: 0,
            copies: [false; 2],
            index,
        })
    }
    fn bind(
        &mut self,
        d: &Device,
        host: &Host,
        p: &Programs,
        t: &Targets,
        steady: &Persistent,
        owned: &Map<String, Allocation>,
        local: Option<&Buffer>,
    ) {
        let mut entries = vec![buf(0, local.unwrap_or(&host.uniform))];
        for (i, b) in self.spec.bindings.iter().enumerate() {
            let slot = i as u32 + 1;
            entries.push(match b.resource.as_str() {
                "@repeat" => sample(slot, &p.tile),
                "@clamp" => sample(slot, &p.sampler),
                "@params" => buf(slot, &host.params),
                "@sky" => tex(slot, &steady.dome.view),
                input if abi::material(input).is_some() => tex(slot, &host.layers[input].0),
                "@scene" => tex(slot, &host.images[0].as_ref().unwrap().view),
                "@depth" => tex(slot, &host.images[1].as_ref().unwrap().view),
                "@normals" => tex(slot, &t.signals.normals.as_ref().unwrap().view),
                "@ids" => tex(slot, &t.signals.ids.as_ref().unwrap().view),
                "@materialIds" => tex(slot, &t.signals.material_ids.as_ref().unwrap().view),
                id => match &owned[id] {
                    Allocation::Buffer(b) => buf(slot, b),
                    Allocation::Image(i) => tex(slot, &i.view),
                },
            })
        }
        for input in self.spec.scene_inputs(){
            entries.push(host.lighting.as_ref().unwrap().bind(input,entries.len() as u32,steady,p));
        }
        self.bind = Some(d.create_bind_group(&w::BindGroupDescriptor {
            label: Some(&self.name),
            layout: &self.layout,
            entries: &entries,
        }));
    }
    fn record(
        &self,
        e: &mut w::CommandEncoder,
        t: &Targets,
        host: &Host,
        timing: Option<&Profile>,
    ) {
        let p = &self.spec;
        let label = Some(self.name.as_str());
        let bindings = self.bind.as_ref().unwrap();
        for (i, &copy) in self.copies.iter().enumerate() {
            if copy {
                let src = if i == 0 {
                    &t.water.texture
                } else {
                    &t.depth.texture
                };
                let dst = &host.images[i].as_ref().unwrap().texture;
                e.copy_texture_to_texture(src.as_image_copy(), dst.as_image_copy(), src.size());
            }
        }
        let base = self.index * 2;
        match &self.pipeline {
            Pipeline::Compute(pipe) => {
                let timestamp_writes = timing.map(|v| w::ComputePassTimestampWrites {
                    query_set: &v.set,
                    beginning_of_pass_write_index: Some(base),
                    end_of_pass_write_index: Some(base + 1),
                });
                let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                    label,
                    timestamp_writes,
                });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, bindings, &[]);
                let [x, y, z] = p.groups;
                pass.dispatch_workgroups(x, y, z);
            }
            Pipeline::Render(pipe) => {
                let timestamp_writes = timing.map(|v| w::RenderPassTimestampWrites {
                    query_set: &v.set,
                    beginning_of_pass_write_index: Some(base),
                    end_of_pass_write_index: Some(base + 1),
                });
                let probe=host.coverage.as_ref().filter(|m|m.index==self.index);
                let pipe=probe.map_or(pipe,|m|&m.pipeline);
                let color = [attach(&t.water.view, true), attach(&t.motion.view, true),
                    probe.and_then(|m| attach(&m.image().view,false))];
                let depth_stencil_attachment =
                    (p.depth != Depth::None).then_some(w::RenderPassDepthStencilAttachment {
                        view: &t.depth.view,
                        stencil_ops: None,
                        depth_ops: Some(w::Operations {
                            load: w::LoadOp::Load,
                            store: w::StoreOp::Store,
                        }),
                    });
                let count = if p.stage == Stage::Post { 1 } else if probe.is_some() { 3 } else { 2 };
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label,
                    color_attachments: &color[..count],
                    depth_stencil_attachment,
                    timestamp_writes,
                    ..Default::default()
                });
                pass.set_pipeline(pipe);
                pass.set_bind_group(0, bindings, &[]);
                let layers = p.instance_rows.as_ref().map_or(1, |r| r.layers);
                for layer in 0..layers {
                    let first = layer * (p.instances / layers);
                    pass.draw(0..self.vertices, first..first + self.instances_per_layer);
                }
            }
        }
    }
}

#[path="extensions/illumination.rs"]
mod illumination;
#[path="extensions/coverage.rs"]
mod coverage;
pub(super) use coverage::Selection as Coverage;
struct Host {
    lighting:Option<illumination::Scene>,
    coverage: Option<coverage::Meter>,
    uniform: Buffer,
    params: Buffer,
    images: [Option<Image>; 2],
    needs: [bool; 2],
    layers: Map<String, (w::TextureView, u32)>,
    reload: bool,
    size: [u32; 2],
}
impl Host {
    fn resize(&mut self, d: &Device, t: &Targets) -> bool {
        let w = t.water.width;
        let h = t.water.height;
        if self.size == [w, h] {
            return false;
        }
        self.size = [w, h];
        for i in 0..2 {
            if self.needs[i] {
                let (name, f) = if i == 0 {
                    ("plugin.scene", HDR)
                } else {
                    ("plugin.depth", DEPTH)
                };
                self.images[i] = Some(Image::with_usage(d, name, w, h, f, T::COPY_DST));
            }
        }
        true
    }
}
struct Package {
    id: String,
    variant: Option<abi::variant::Selection>,
    input: Option<String>,
    local: Option<Buffer>,
    pending_reset: bool,
    reset_at: Option<u32>,
    digest: String,
    version: String,
    passes: Vec<Program>,
    resources: Map<String, Resource>,
    // Retain only a compact projection for reporting, never serialize a full
    // initialized buffer into a diagnostic frame.
    descriptors: Vec<Value>,
    owned: Map<String, Allocation>,
    channels: Vec<Channel>,
    windows: Vec<terrain::Window>,
    bytes: usize,
}
struct Channel {
    id: String,
    key: String,
    scratch: Vec<u8>,
    used: usize,
    published:Option<u32>,
}
impl Package {
    fn allocate(&mut self, d: &Device, q: &Queue, project: &world::Project) -> Result<(), String> {
        self.owned.clear();
        self.windows.clear();
        for (k, res) in &self.resources {
            if res.moving_cells() != 0 {
                self.windows.push(terrain::Window::new(k, res)?);
            }
            self.owned
                .insert(k.clone(), Allocation::create(d, q, project, res)?);
        }
        Ok(())
    }
    fn update_channels(&mut self, q: &Queue, game: &Game) -> Result<(), String> {
        for grid in &mut self.windows {
            grid.sync(&self.id, &self.owned, q, game)?;
        }
        for c in &mut self.channels {
            let data = game
                .run
                .extension_channel(&self.id, &c.id)
                .unwrap_or_default();
            let Allocation::Buffer(b) = &self.owned[&c.key] else {
                unreachable!()
            };
            if data.len() as u64 > b.size() {
                return Err(format!("{}.{} channel overflow", self.id, c.id));
            }
            let n = c.used.max(data.len()).next_multiple_of(4);
            c.scratch.resize(n, 0);
            c.scratch[..data.len()].copy_from_slice(data);
            c.scratch[data.len()..].fill(0);
            if n != 0 {
                q.write_buffer(b, 0, &c.scratch);
            }
            c.used = data.len();
            c.published=game.run.extension_publication_tick(&self.id,&c.id);
        }
        Ok(())
    }
}
#[path = "extensions/terrain.rs"]
mod terrain;
#[path = "extensions/order.rs"]
mod order;
#[path = "extensions/reload.rs"]
mod reload;
#[path = "extensions/history.rs"]
mod history;

#[derive(Default)]
pub(super) struct Runtime {
    history: Option<history::History>,
    schedule: abi::order::Schedule,
    pub(super) providers:Value,
    pub(super) replaces_water: bool,
    host: Option<Host>,
    packages: Vec<Package>,
    profile: Option<Profile>,
    tick: Option<u32>,
    epoch: u32,
    delta: u32,
    frame: u32,
    reset: bool,
    resets: u32,
}

impl Runtime {
    pub(super) fn new(
        d: &Device,
        q: &Queue,
        project: &world::Project,
        t: &Targets,
        p: &Programs,
        steady: &Persistent,
    ) -> Result<Self, String> {
        let mut state = Self::default();
        state.providers=world::plugins::simulation::providers::inspect(project.game.play.as_ref());
        state.replaces_water=state.providers.get(world::plugins::simulation::providers::RENDER).is_some();
        let Some(play) = project.game.play.as_ref() else {
            return Ok(state);
        };
        abi::check_totals(
            play.plugins
                .values()
                .filter_map(|v| v.manifest.gpu.as_ref()),
        )?;
        state.schedule = abi::order::resolve(play)?;
        // Skin light, tile feedback and the indirect G-buffer are the renderer's
        // own attachments. Scenes gain skin or feedback through `admit_skin` / `admit_tiles`.
        let wanted = opaque::Demand { scatter: p.signals.scatter, feedback: p.signals.feedback, indirect: p.signals.indirect, ..opaque::Demand::new(project,p.signals.fixed_products)? };
        if wanted != p.signals {
            return Err("level changes required opaque GPU inputs".into());
        }
        let mut count = 0;
        let mut needs = [false; 2];
        for (id, plugin) in &play.plugins {
            let Some(g) = plugin.manifest.gpu.as_ref() else {
                continue;
            };
            let mut passes = vec![];
            let input = play.plugin_inputs.get(id);
            let variant = g.select_product(p.signals.fixed_products, input.map(|p| &p.buffers))?;
            for pass in &g.passes {
                let pass = g.resolved_pass(pass, variant.as_ref());
                needs[0] |= pass.requests("@scene");
                needs[1] |= pass.requests("@depth");
                passes.push(Program::new(d, id, g, &pass, count)?);
                count += 1;
            }
            let mut item = Package::for_input(id,plugin,passes,input,None,variant)?;
            item.allocate(d, q, project)?;
            state.packages.push(item);
        }
        if count > 0 || p.signals.deformation {
            let mut receivers=state.packages.iter().flat_map(|item|&item.passes)
                .filter_map(|pass|pass.spec.lighting).peekable();
            let lighting=receivers.peek().is_some().then(||illumination::Scene::new(d,
                receivers.any(|l|l.atmosphere)));
            let mut host = Host {
                lighting,
                coverage: None,
                uniform: empty(
                    d,
                    "extension frame",
                    B::UNIFORM | B::COPY_DST,
                    abi::FRAME_BYTES as usize,
                ),
                params: empty(
                    d,
                    "extension params",
                    B::STORAGE | B::COPY_DST,
                    abi::PARAMS_BYTES as usize,
                ),
                images: [None, None],
                layers: Map::new(),
                reload: false,
                needs,
                size: [0; 2],
            };
            host.resize(d, t);
            for b in state
                .packages
                .iter()
                .flat_map(|item| &item.passes)
                .flat_map(|p| &p.spec.bindings)
            {
                if let Some((id, response)) = abi::material(&b.resource) {
                    if !host.layers.contains_key(&b.resource) {
                        host.layers.insert(
                            b.resource.clone(),
                            steady.materials.extension_view(id, response)?,
                        );
                    }
                }
            }
            for item in &mut state.packages {
                for pass in &mut item.passes {
                    pass.bind(d, &host, p, t, steady, &item.owned, item.local.as_ref());
                }
            }
            for (i, &(owner, local)) in state.schedule.slots.iter().enumerate() {
                state.packages[owner].passes[local].index = i as u32;
            }
            state.host = Some(host);
            state.profile = Profile::new(d, q, count);
        }
        Ok(state)
    }
    pub(super) fn atmosphere(&mut self,q:&Queue,field:Option<world::climate::field::Field<'_>>,
        scripted:[f32;4],incident:[f32;4]){
        if let Some(scene)=self.host.as_mut().and_then(|host|host.lighting.as_mut()){
            scene.atmosphere(q,field,scripted,incident);
        }
    }
    /// Whether an installed pass reads local lights, and so the plugin
    /// copy of the local shadow atlas.
    pub(super) fn reads_local_lights(&self) -> bool {
        self.host.as_ref().is_some_and(|h| h.lighting.is_some())
            && self.packages.iter().flat_map(|item| &item.passes).any(|pass| pass.spec.lighting.is_some_and(|l| l.local))
    }
    pub(super) fn lighting_changed(&mut self) {
        if let Some(host)=&mut self.host {
            host.reload |= host.lighting.is_some();
        }
    }
    pub(super) fn material_change(&mut self) {
        if let Some(host) = &mut self.host {
            host.reload |= !host.layers.is_empty();
        }
    }
    pub(super) fn check_layers(&self, manifest: &Manifest) -> Result<(), String> {
        if let Some(host) = &self.host {
            for key in host.layers.keys() {
                let (id, _) = abi::material(key).unwrap();
                if !manifest.materials.iter().any(|v| v.id == id) {
                    return Err(format!("replacement drops bound material {id}"));
                }
            }
        }
        Ok(())
    }
    /// Extension packages keep one host image set and one tick history.
    pub(super) fn hosted(&self) -> bool {
        self.host.is_some()
    }
    pub(super) fn targets_changed(&mut self) {
        if let Some(host)=&mut self.host {
            host.size=[0;2];
        }
    }
    pub(super) fn prepare(
        &mut self,
        d: &Device,
        q: &Queue,
        game: &Game,
        frame: u32,
        alpha: f32,
        offline: bool,
        f: &Frame,
        p: &Programs,
        t: &Targets,
        r: &Persistent,
        measure: Option<&Coverage>,
        film_params: Option<&Map<String, Value>>,
    ) -> Result<(), String> {
        let Some(host) = &mut self.host else {
            if measure.is_some(){return Err("no draw passes to measure".into())}
            return Ok(());
        };
        let ticks = game.run.state.tick;
        let fresh = self.tick.is_none();
        let rewind = !fresh
            && (self.epoch != game.renderer_epoch || self.tick.is_some_and(|prev| ticks < prev));
        let reset = rewind || fresh;
        let delta = if reset {
            0
        } else {
            ticks - self.tick.unwrap_or(ticks)
        };
        let mut resize = host.resize(d, t);
        coverage::prepare(&mut host.coverage,measure,&self.packages,d,game,host.size)?;
        if host.reload {
            for (key, pair) in &mut host.layers {
                let (id, response) = abi::material(key).unwrap();
                *pair = r.materials.extension_view(id, response)?;
            }
            host.reload = false;
            resize = true;
        }
        let [x, y] = host.size.map(|v| v as f32);
        let flags =
            (reset as u32) | ((offline as u32) << 1) | (f.settings[0] << 2) | (f.settings[1] << 3);
        let hz = world::HZ as f32;
        let mut u = Uniform {
            clip: f.clip,
            previous: f.previous,
            inverse_clip: f.inv_clip,
            eye: f.eye,
            sun: f.sun,
            weather: f.weather,
            storm: f.storm,
            screen: vec4(x, y, x.recip(), y.recip()),
            clock: vec4(
                f.eye.w,
                delta as f32 / hz,
                ticks as f32 / hz,
                alpha.clamp(0., 1.),
            ),
            ids: [ticks, delta, frame, flags],
            sky: f.sky,
            tint: f.zenith,
            solar: f.solar,
            lunar: f.lunar,
            direct: f.direct,
            aerial: f.aerial,
        };
        if let Some(history) = &mut self.history {
            history.stamp(&mut u);
        }
        q.write_buffer(&host.uniform, 0, bytemuck::bytes_of(&u));
        let packed_params = game.gpu_params(film_params);
        q.write_buffer(&host.params, 0, bytemuck::cast_slice(&packed_params));
        if let Some(l)=&mut host.lighting {l.upload(q,f,r);}
        for item in &mut self.packages {
            // Seeking can restore another immutable product without a live
            // command. The committed edition, never a dev receipt, is authoritative.
            let active = game.run.plugin_input(&item.id);
            if item.input.as_deref() != active.map(|v| v.digest.as_str()) {
                *item = item.rebuild(d, q, &game.project, active)?;
            } else if rewind {
                item.allocate(d, q, &game.project)?
            }
            let local_reset = reset || item.pending_reset;
            if let Some(buffer) = &item.local {
                let mut frame = u;
                if item.pending_reset {
                    frame.ids[3] |= 1;
                    frame.ids[1] = 0;
                    frame.clock.y = 0.;
                    item.reset_at = Some(ticks);
                }
                q.write_buffer(buffer, 0, bytemuck::bytes_of(&frame));
            }
            if local_reset || delta != 0 {
                item.update_channels(q, game)?
            }
            for pass in &mut item.passes {
                if resize || rewind || pass.bind.is_none() {
                    pass.bind(d, host, p, t, r, &item.owned, item.local.as_ref())
                }
                pass.instances_per_layer = pass.spec.instances;
                if let Some(rows) = &pass.spec.instance_rows {
                    let bytes = item.channels.iter().find(|c| c.key == rows.resource)
                        .ok_or_else(|| format!("{}: missing instanceRows binding", pass.name))?.used;
                    pass.instances_per_layer = rows.count_per_layer(pass.spec.instances, bytes);
                    pass.partial_row_bytes = bytes % rows.stride as usize;
                }
                let needed = pass.spec.compute()
                    || pass.vertices > 0 && self.history.as_ref().is_none_or(|h| h.needs_draw(pass.index));
                pass.executed = needed && pass.instances_per_layer != 0 && (f.settings[2]==0 || (pass.index as usize)<self.schedule.before_geometry) && match pass.spec.stage {
                    Stage::Init => local_reset,
                    Stage::Update | Stage::Particle => local_reset || delta != 0,
                    _ => true,
                };
            }
            item.pending_reset = false;
        }
        self.plan_copies();
        self.epoch = game.renderer_epoch;
        self.tick = Some(ticks);
        self.delta = delta;
        self.reset = reset;
        self.resets = self.resets.saturating_add(reset as u32);
        self.frame = frame;
        if let Some(profile) = &mut self.profile {
            profile.start(frame, offline||f.settings[2]!=0);
        }
        Ok(())
    }
    pub(super) fn before_geometry(&self,e:&mut w::CommandEncoder,t:&Targets,models:Option<&crate::visual::Visuals>,journal:&mut Journal){
        let Some(host)=&self.host else{return};
        if self.schedule.before_geometry>0 {
            journal.add(Pass::GeometryInputs);
            let timing=self.profile.as_ref().filter(|p|p.sampling);
            for (_,pass) in self.ordered_passes().take(self.schedule.before_geometry){
                if pass.executed{pass.record(e,t,host,timing)}
            }
        }
        let Some(models)=models.filter(|m|m.uses_deformation()) else{return};
        journal.add(Pass::Deformation);
        for (owner,id,offset,bytes) in models.deformation_copies(){
            // A binding is validated against the same installed graph at
            // cook and at renderer creation. Rewind can replace the allocation.
            let pkg=&self.packages[self.packages.binary_search_by_key(&owner, |p|p.id.as_str()).expect("validated deformation owner")];
            let Allocation::Buffer(buffer)=&pkg.owned[id] else{unreachable!()};
            e.copy_buffer_to_buffer(buffer,0,&models.deltas,offset,bytes);
        }
    }
    pub(super) fn record(&self, e: &mut w::CommandEncoder, t: &Targets, journal: &mut Journal) {
        let Some(host) = &self.host else { return };
        let timing = self.profile.as_ref().filter(|p| p.sampling);
        journal.add(Pass::Extensions);
        for (_, pass) in self.ordered_passes().skip(self.schedule.before_geometry) {
            if pass.executed {
                pass.record(e, t, host, timing)
            }
        }
        if let Some(p) = timing {
            p.resolve(e);
        }
    }
    pub(super) fn collect(&mut self) {
        if let Some(p) = &mut self.profile {
            if p.sampling {
                let mut mask = 0u128;
                for package in &self.packages {
                    for pass in &package.passes {
                        if pass.executed {
                            mask |= 1u128 << pass.index;
                        }
                    }
                }
                p.collect(self.frame, mask);
            }
        }
    }

    pub(super) fn accounting(&self, mut allocations: Option<&mut Vec<Value>>) -> usize {
        let Some(h) = &self.host else { return 0 };
        let mut sum = 0usize;
        let mut add = |id: &str, bytes: usize| {
            if let Some(a) = allocations.as_deref_mut() {
                a.push(json!({"id":id,"bytes":bytes}));
            }
            sum += bytes;
        };
        add("plugin.frame", abi::FRAME_BYTES as usize);
        if let Some(history) = &self.history {
            add("plugin.filmHistory", history.resident());
        }
        if let Some(scene)=&h.lighting {
            add("plugin.lighting",abi::illumination::FRAME_BYTES as usize);
            if scene.has_atmosphere(){add("plugin.atmosphere",abi::illumination::ATMOSPHERE_BYTES as usize);}
        }
        if let Some(m)=&h.coverage {add(m.image().name,m.image().bytes);}
        for img in h.images.iter().flatten() {
            add(img.name, img.bytes);
        }
        if let Some(p) = &self.profile {
            add("plugin.timestamps", p.capacity as usize * 16);
        }
        // Admission runs every frame. Only format names for an actual report.
        for item in &self.packages {
            sum += item.bytes;
            if let Some(a) = allocations.as_deref_mut() {
                a.push(json!({"id":format!("plugin.{}", item.id),"bytes":item.bytes}));
            }
            if item.local.is_some() {
                sum += abi::FRAME_BYTES as usize;
                if let Some(a) = allocations.as_deref_mut() {
                    a.push(json!({"id":format!("plugin.{}.frame", item.id),"bytes":abi::FRAME_BYTES}));
                }
            }
        }
        sum
    }
    pub(super) fn report(&self) -> Value {
        if self.host.is_none() {
            return Value::Null;
        }
        let mut entries = vec![];
        let sample = self.profile.as_ref().map(|p| p.last.borrow());
        for item in &self.packages {
            let passes=item.passes.iter().map(|pass|{
                let timing=sample.as_ref().and_then(|r|r.as_ref()).and_then(|(frame,list)|
                    list.get(pass.index as usize)?.map(|v|json!({"gpu":v,"unit":"ms","source":"timestamp-query","frame":frame})));
                let p=&pass.spec;
json!({"name":pass.name,"order":pass.index,"beforeGeometry":(pass.index as usize)<self.schedule.before_geometry,"stage":p.stage,"executed":pass.executed,"groups":p.groups,"workgroup":p.workgroup,
                    "vertices":p.vertices,"instances":p.instances,"instanceRows":p.instance_rows,"vertexRows":p.vertex_rows,"verticesPerInstance":pass.vertices,
                    "submittedVertices":if pass.executed && !p.compute(){pass.vertices*pass.instances_per_layer*p.instance_rows.as_ref().map_or(1,|r|r.layers)}else{0},
                    "submittedInstances":if pass.executed && !p.compute(){pass.instances_per_layer*p.instance_rows.as_ref().map_or(1,|r|r.layers)}else{0},
                    "ignoredTailBytes":pass.partial_row_bytes,"depth":p.depth,"blend":p.blend,"bindings":p.bindings,"lighting":p.lighting,
                    "copiedScene":pass.copies[0],"copiedDepth":pass.copies[1],"timing":timing})
            }).collect::<Vec<_>>();
            let resources=&item.descriptors;
            let mut entry=json!({"id":item.id,"version":item.version,"digest":item.digest,"inputDigest":item.input,"inputResetTick":item.reset_at,"bytes":item.bytes,
                "resources":resources,"passes":passes,"channels":item.channels.iter().map(|c|json!({"id":c.id,"resource":c.key,"used":c.used,"publishedTick":c.published,"revision":world::digest(&c.scratch[..c.used]),"tick":self.tick})).collect::<Vec<_>>()});
            if !item.windows.is_empty() {
                entry["terrainWindows"] = Value::Array(item.windows.iter().map(terrain::Window::report).collect());
            }
            if let Some(variant) = &item.variant {
                entry["productVariant"] = json!(variant);
            }
            entries.push(entry);
        }
        let coverage=self.host.as_ref().and_then(|h|h.coverage.as_ref()).map(|m|m.report(self.frame));
        let lighting=self.host.as_ref().and_then(|h|h.lighting.as_ref()).map(|m|m.report());
        json!({"lighting":lighting,"coverage":coverage,"abi":abi::ABI,"order":self.schedule,"frame":self.frame,"tick":self.tick,"deltaTicks":self.delta,
            "reset":self.reset,"resets":self.resets,"materialMips":self.host.as_ref().unwrap().layers.iter().map(|(name,(_,mip))|(name,*mip)).collect::<Map<_,_>>(),"timers":self.profile.is_some(),"packages":entries})
    }
}

type Measurements = Shared<Option<(u32, Vec<Option<f32>>)>>;
struct Profile {
    set: w::QuerySet,
    results: Buffer,
    readback: Buffer,
    capacity: u32,
    period: f32,
    sampling: bool,
    pending: Flag,
    last: Measurements,
}
impl Profile {
    fn new(d: &Device, q: &Queue, count: u32) -> Option<Self> {
        if count==0 || !d.features().contains(w::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let n = count as usize * 16;
        let set = d.create_query_set(&w::QuerySetDescriptor {
            label: Some("plugin stages"),
            ty: w::QueryType::Timestamp,
            count: count * 2,
        });
        Some(Self {
            set,
            results: empty(d, "plugin timestamps", B::QUERY_RESOLVE | B::COPY_SRC, n),
            readback: empty(d, "plugin clock readback", B::MAP_READ | B::COPY_DST, n),
            capacity: count * 2,
            period: q.get_timestamp_period(),
            sampling: false,
            pending: Flag::default(),
            last: Shared::default(),
        })
    }
    fn start(&mut self, frame: u32, offline: bool) {
        self.sampling =
            !offline && !self.pending.get() && (frame % 8 == 1 || self.last.borrow().is_none());
    }
    fn resolve(&self, e: &mut w::CommandEncoder) {
        e.resolve_query_set(&self.set, 0..self.capacity, &self.results, 0);
        e.copy_buffer_to_buffer(&self.results, 0, &self.readback, 0, self.results.size());
    }
    fn collect(&mut self, frame: u32, mask: u128) {
        if !self.sampling {
            return;
        }
        self.sampling = false;
        self.pending.set(true);
        let pending = self.pending.clone();
        let last = self.last.clone();
        let buffer = self.readback.clone();
        let scale = self.period / 1_000_000.;
        self.readback.map_async(w::MapMode::Read, .., move |ok| {
            pending.set(false);
            if ok.is_err() {
                return;
            }
            if let Ok(view) = buffer.slice(..).get_mapped_range() {
                let values = view
                    .chunks_exact(16)
                    .enumerate()
                    .map(|(i, pair)| {
                        // WebGPU can retain an older value for an unwritten query.
                        if (mask >> i) & 1 == 0 {
                            return None;
                        }
                        let a = u64::from_le_bytes(pair[..8].try_into().unwrap());
                        let b = u64::from_le_bytes(pair[8..].try_into().unwrap());
                        if a > 0 && b > a {
                            Some((b - a) as f32 * scale)
                        } else {
                            None
                        }
                    })
                    .collect();
                *last.borrow_mut() = Some((frame, values));
            }
            buffer.unmap();
        });
    }
}
impl Runtime {
    pub(super) fn describe(&self, out: &mut frame_graph::Layout,early:bool) {
        let Some(host) = &self.host else { return };
        if early || self.schedule.before_geometry==0 {
        for img in host.images.iter().flatten() {
            out.image(img.name, img, false);
        }
        for pkg in &self.packages {
            let key = |id: &str| format!("plugin/{}/{id}", pkg.id);
            for (name, alloc) in &pkg.owned {
                if let Allocation::Image(i) = alloc {
                    out.persistent_image(&key(name), i);
                }
            }
        }
        }
        for (pkg, p) in self.ordered_passes().filter(|(_,pass)| ((pass.index as usize)<self.schedule.before_geometry)==early) {
            let key = |id: &str| format!("plugin/{}/{id}", pkg.id);
            if !p.executed {
                continue;
            }
            for (i, &copy) in p.copies.iter().enumerate() {
                if copy {
                    let src = if i == 0 { "scene" } else { "depth" };
                    let dst = host.images[i].as_ref().unwrap().name;
                    out.stage(
                        &format!("{}.copy.{src}", p.name),
                        "copy",
                        &[src],
                        &[dst],
                        &[],
                    );
                }
            }
            let mut reads = vec![];
            let mut writes = vec![];
            let mut buffers = vec!["plugin.frame".to_string()];
            if let Some(light)=p.spec.lighting{
                if light.local||light.directional{buffers.push("plugin.lighting".into());}
                if light.atmosphere{buffers.push("plugin.atmosphere".into());}
                if light.directional{
                    reads.push("shadowNear".into());
                    reads.push("shadowFar".into());
                }
                if light.local {
                    buffers.push("lights".into());
                    buffers.push("scene BVH".into());
                    if host.lighting.as_ref().is_some_and(|l|l.mapped){reads.push("localShadows".into())}
                }
            }
            for entry in &p.spec.bindings {
                match entry.resource.as_str() {
                    "@scene" => reads.push("plugin.scene".into()),
                    "@depth" => reads.push("plugin.depth".into()),
                    "@normals" => reads.push("plugin.normals".into()),
                    "@ids" => reads.push("plugin.ids".into()),
                    "@materialIds" => reads.push("plugin.materialIds".into()),
                    "@sky" => buffers.push("sky".into()),
                    input if abi::material(input).is_some() => buffers.push(input.to_string()),
                    "@repeat" | "@clamp" => (),
                    k => {
                        if matches!(pkg.owned[k], Allocation::Image(_)) {
                            if entry.access == Access::Read {
                                reads.push(key(k))
                            } else {
                                writes.push(key(k))
                            }
                        } else {
                            buffers.push(key(k))
                        }
                    }
                }
            }
            if !p.spec.compute() {
                reads.push("scene".into());
                writes.push("scene".into());
                if p.spec.depth != Depth::None {
                    reads.push("depth".into());
                }
                if p.spec.depth == Depth::Write {
                    writes.push("depth".into())
                }
                if p.spec.stage == Stage::Draw && p.spec.blend == Blend::Replace {
                    writes.push("motion".into())
                }
            }
            fn refs(v: &[String]) -> Vec<&str> {
                v.iter().map(|s| s.as_str()).collect()
            }
            out.stage(
                &p.name,
                if p.spec.compute() {
                    "compute"
                } else {
                    "render"
                },
                &refs(&reads),
                &refs(&writes),
                &refs(&buffers),
            );
        }
    }
}

impl Renderer {
    fn stage_extension_data(
        &self,
        plugin: &str,
        id: &str,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> JsResult<(Buffer, u32, u32, u32)> {
        if self.extensions.frame == 0
            || self.extensions.frame != self.frames
            || self.generation == 0
        {
            return Err(err("no plugin data for the last submitted frame"));
        }
        let package = self
            .extensions
            .packages
            .iter()
            .find(|p| p.id == plugin)
            .ok_or_else(|| err("no GPU plugin with that ID"))?;
        let allocation = if id == "@coverage" {
            let m = self
                .extensions
                .host
                .as_ref()
                .and_then(|h| h.coverage.as_ref())
                .filter(|m| {
                    m.key.plugin == plugin
                        && package
                            .passes
                            .iter()
                            .any(|p| p.index == m.index && p.executed)
                })
                .ok_or_else(|| err("no coverage measurement for this package and frame"))?;
            &m.storage
        } else {
            package
                .owned
                .get(id)
                .ok_or_else(|| err("unknown plugin resource"))?
        };
        let mut e = self.device.create_command_encoder(&Default::default());
        const MAX: u32 = 4 * 1024 * 1024;
        let bad = || err("invalid plugin readback range (4 MiB staging limit)");
        if width == 0 || height == 0 || height > 4096 || width > MAX {
            return Err(bad());
        }
        let (out, row, stride) = match allocation {
            Allocation::Buffer(b) => {
                if y != 0
                    || height != 1
                    || x % 4 != 0
                    || width % 4 != 0
                    || u64::from(x) + u64::from(width) > b.size()
                {
                    return Err(bad());
                }
                let out = self.staging(width as usize);
                e.copy_buffer_to_buffer(b, x as u64, &out, 0, width as u64);
                (out, width, width)
            }
            Allocation::Image(i) => {
                if x.saturating_add(width) > i.width || y.saturating_add(height) > i.height {
                    return Err(bad());
                }
                let row = width * if i.texture.format() == HDR { 8 } else { 4 };
                let stride = row.next_multiple_of(256);
                if stride * height > MAX {
                    return Err(bad());
                }
                let out = self.staging((stride * height) as usize);
                e.copy_texture_to_buffer(
                    w::TexelCopyTextureInfo {
                        texture: &i.texture,
                        mip_level: 0,
                        origin: w::Origin3d { x, y, z: 0 },
                        aspect: w::TextureAspect::All,
                    },
                    w::TexelCopyBufferInfo {
                        buffer: &out,
                        layout: w::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(stride),
                            rows_per_image: Some(height),
                        },
                    },
                    w::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                (out, row, stride)
            }
        };
        self.queue.submit([e.finish()]);
        Ok((out, row, stride, height))
    }

    async fn read_extension_staging(
        out: Buffer,
        row: u32,
        stride: u32,
        height: u32,
    ) -> JsResult<Vec<u8>> {
        let mut bytes = mapped(&out).await?;
        if row != stride {
            for i in 1..height {
                bytes.copy_within(
                    (stride * i) as usize..(stride * i + row) as usize,
                    (row * i) as usize,
                );
            }
            bytes.truncate((row * height) as usize);
        }
        Ok(bytes)
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) async fn extension_data_bytes(
        &self,
        plugin: &str,
        id: &str,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> JsResult<Vec<u8>> {
        let (out, row, stride, height) =
            self.stage_extension_data(plugin, id, x, y, width, height)?;
        Self::read_extension_staging(out, row, stride, height).await
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Renderer {
    /// Explicit, bounded inspection. Texture rectangles are returned as
    /// tightly packed native texels. For buffers x and width are byte counts.
    #[wasm_bindgen(js_name=extensionData)]
    pub fn extension_data(
        &self,
        plugin: &str,
        id: &str,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> JsResult<js_sys::Promise> {
        let (out, row, stride, height) =
            self.stage_extension_data(plugin, id, x, y, width, height)?;
        // The next mutable draw must not wait for the submitted GPU copy.
        Ok(wasm_bindgen_futures::future_to_promise(async move {
            let bytes = Self::read_extension_staging(out, row, stride, height).await?;
            Ok(js_sys::Uint8Array::from(bytes.as_slice()).into())
        }))
    }
}
