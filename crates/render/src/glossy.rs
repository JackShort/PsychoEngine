//! Reflections of glossy surfaces at half resolution. The opaque pass notes
//! the normal and roughness of every pixel it leaves to this pass, which
//! looks for the reflection on screen, traces a ray where the screen has no
//! answer, shares hits between neighbours and adds the difference to the
//! opaque colour. That happens before skin and glass read it. What is held in
//! first person goes through it again with a depth and a camera of its own.
//! Smoother surfaces, coats and glass keep a ray per pixel in the forward
//! pass, and so does every picture without the targets here: see
//! docs/mesh-tracing.md.
use crate::gpu::{HDR, Image, attach, group};
use wgpu as w;

/// Roughness from which a surface leaves its reflection to this pass. Under
/// it the lobe is narrower than a few pixels, and half resolution shows. All
/// surfaces have changed over at half as much again: see `opaque::GLOSSY_HELD`.
pub const SMOOTH: f32 = 0.08;

const NOTE: &str = world::wgsl!("shaders/surface_note.wgsl");

/// Where the forward pass keeps what this one needs of a pixel: a note of its
/// normal and roughness, and the separated specular light. A sample has no
/// room for all of it and skin light, but no skin pixel is ever noted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// An attachment for each.
    Apart,
    /// The note in the skin light.
    NoteInSkin,
    /// The specular light in the skin light. For worlds that also stream
    /// virtual tiles, which take the room of the separated light.
    LightInSkin,
}

/// The shaders of the pass.
pub fn source(keep: Keep) -> String {
    let note = if keep == Keep::NoteInSkin {
        "@group(1) @binding(2) var surface_notes:texture_2d<f32>;
fn noted(px:vec2i)->u32{return note_from_light(textureLoad(surface_notes,px,0));}"
    } else {
        "@group(1) @binding(2) var surface_notes:texture_2d<i32>;
fn noted(px:vec2i)->u32{return bitcast<u32>(textureLoad(surface_notes,px,0).r);}"
    };
    let light = if keep == Keep::LightInSkin {
        "@group(1) @binding(7) var separated:texture_2d<f32>;
fn specular_at(px:vec2i)->Specular{return specular_from_light(textureLoad(separated,px,0));}"
    } else {
        "@group(1) @binding(7) var separated:texture_2d<u32>;
fn specular_at(px:vec2i)->Specular{
    let s=unpack_indirect_gbuf(textureLoad(separated,px,0));
    return Specular(s.env_spec,s.spec_weight);
}"
    };
    let notes = &[note, light].join("\n");
    [NOTE, &world::wgsl!("shaders/glossy.wgsl").replace("/*NOTES*/", notes)].join("\n")
}

pub struct Programs {
    pub keep: Keep,
    /// The trace asks the card's ray queries and not the walk.
    pub ray_queries: bool,
    trace: w::ComputePipeline,
    filter: w::ComputePipeline,
    settle: w::ComputePipeline,
    smooth: w::Sampler,
    apply: w::RenderPipeline,
}
impl Programs {
    pub fn new(d: &w::Device, keep: Keep) -> Self {
        let source = source(keep);
        let plain = crate::gpu::shader(d, "glossy reflections", &source, true);
        let walk = || crate::gpu::cs(d, &plain, "glossy_trace");
        #[cfg(not(target_arch = "wasm32"))]
        let (trace, ray_queries) = crate::ray_query::glossy_pipeline(d, &source, walk);
        // Browsers have no ray queries.
        #[cfg(target_arch = "wasm32")]
        let (trace, ray_queries) = (walk(), false);
        let filter = crate::gpu::cs(d, &plain, "glossy_filter");
        let settle = crate::gpu::cs(d, &plain, "glossy_settle");
        let smooth = d.create_sampler(&w::SamplerDescriptor {
            label: Some("glossy history"),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let apply = crate::gpu::render(d, &plain, "glossy_apply".into(), create_apply);
        Self { keep, ray_queries, trace, filter, settle, smooth, apply }
    }
}
/// Adds to the opaque colour and leaves its alpha, the ambient share, alone.
fn create_apply(d: &w::Device, module: &w::ShaderModule) -> w::RenderPipeline {
    let add = w::BlendComponent { src_factor: w::BlendFactor::One, dst_factor: w::BlendFactor::One, operation: w::BlendOperation::Add };
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("glossy_apply"),
        layout: None,
        vertex: w::VertexState { module, entry_point: Some("glossy_screen"), compilation_options: Default::default(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module,
            entry_point: Some("glossy_apply"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState { format: HDR, blend: Some(w::BlendState { color: add, alpha: add }), write_mask: w::ColorWrites::COLOR })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// What the pass reads of the frame, all at render resolution.
pub struct Inputs<'a> {
    pub uniform: &'a w::Buffer,
    pub depth: &'a w::TextureView,
    pub color: &'a w::TextureView,
    pub motion: &'a w::TextureView,
    pub notes: &'a w::TextureView,
    pub separated: &'a w::TextureView,
}
pub struct Targets {
    hits: Image,
    rays: Image,
    shared: Image,
    /// What this frame and the last one put on the surfaces. Where held
    /// equipment covers the world, its own.
    settled: [Image; 2],
    world: Groups,
    held: Option<Held>,
}
/// The groups of held equipment, with the inputs they are made for.
struct Held {
    uniform: w::Buffer,
    depth: w::TextureView,
    groups: Groups,
}
struct Groups {
    /// The scene's lights, probes and traced rows.
    scene: w::BindGroup,
    trace: w::BindGroup,
    filter: [w::BindGroup; 2],
    settle: (w::BindGroup, [w::BindGroup; 2]),
    apply: (w::BindGroup, [w::BindGroup; 2]),
}
fn second(d: &w::Device, layout: w::BindGroupLayout, views: &[(u32, &w::TextureView)]) -> w::BindGroup {
    let entries: Vec<_> = views.iter().map(|&(i, v)| crate::gpu::tex(i, v)).collect();
    d.create_bind_group(&w::BindGroupDescriptor { label: Some("glossy reflections"), layout: &layout, entries: &entries })
}
impl Groups {
    fn new(
        d: &w::Device,
        p: &Programs,
        [hits, rays, shared]: [&Image; 3],
        settled: &[Image; 2],
        inputs: &Inputs<'_>,
        scene: &[w::BindGroupEntry<'_>],
    ) -> Self {
        let trace = second(
            d,
            p.trace.get_bind_group_layout(1),
            &[(0, inputs.depth), (1, inputs.color), (2, inputs.notes), (3, &hits.view), (4, &rays.view), (7, inputs.separated)],
        );
        let uniform = || [crate::gpu::buf(0, inputs.uniform)];
        let filter = [
            group(d, &p.filter, &uniform()),
            second(
                d,
                p.filter.get_bind_group_layout(1),
                &[(0, inputs.depth), (2, inputs.notes), (3, &shared.view), (5, &hits.view), (6, &rays.view)],
            ),
        ];
        let settle = std::array::from_fn(|i| {
            let views = [
                (0, inputs.depth),
                (2, inputs.notes),
                (3, &settled[i].view),
                (5, &shared.view),
                (6, &rays.view),
                (8, inputs.motion),
                (9, &settled[1 - i].view),
            ];
            let mut entries: Vec<_> = views.iter().map(|&(i, v)| crate::gpu::tex(i, v)).collect();
            entries.push(crate::gpu::sample(10, &p.smooth));
            d.create_bind_group(&w::BindGroupDescriptor {
                label: Some("glossy history"),
                layout: &p.settle.get_bind_group_layout(1),
                entries: &entries,
            })
        });
        let apply = std::array::from_fn(|i| {
            second(
                d,
                p.apply.get_bind_group_layout(1),
                &[(0, inputs.depth), (2, inputs.notes), (5, &settled[i].view), (7, inputs.separated)],
            )
        });
        let settle = (group(d, &p.settle, &uniform()), settle);
        let apply = (group(d, &p.apply, &uniform()), apply);
        Self { scene: group(d, &p.trace, scene), trace, filter, settle, apply }
    }
}
impl Targets {
    /// `scene` lists what the trace lights its hits with, uniform included.
    pub fn new(d: &w::Device, p: &Programs, size: [u32; 2], inputs: &Inputs<'_>, scene: &[w::BindGroupEntry<'_>]) -> Self {
        let [x, y] = size.map(|n| n.div_ceil(2).max(1));
        let [hits, rays, shared] = ["glossy hits", "glossy rays", "glossy shared hits"].map(|name| Image::storage(d, name, x, y, HDR));
        let settled = ["glossy reflections A", "glossy reflections B"].map(|name| Image::storage(d, name, x, y, HDR));
        let world = Groups::new(d, p, [&hits, &rays, &shared], &settled, inputs, scene);
        Self { hits, rays, shared, settled, world, held: None }
    }
    /// Get ready for held equipment. `inputs` and `scene` are as for `new`,
    /// with the depth and the camera of its own pass.
    pub fn hold(&mut self, d: &w::Device, p: &Programs, inputs: &Inputs<'_>, scene: &[w::BindGroupEntry<'_>]) {
        if self.held.as_ref().is_some_and(|h| h.uniform == *inputs.uniform && h.depth == *inputs.depth) {
            return;
        }
        let groups = Groups::new(d, p, [&self.hits, &self.rays, &self.shared], &self.settled, inputs, scene);
        self.held = Some(Held { uniform: inputs.uniform.clone(), depth: inputs.depth.clone(), groups });
    }
    pub fn holds(&self) -> bool {
        self.held.is_some()
    }
    /// What the targets of a picture this size take.
    pub fn bytes(size: [u32; 2]) -> usize {
        let [x, y] = size.map(|n| n.div_ceil(2).max(1) as usize);
        5 * 8 * x * y
    }
    /// The level's lights or traced rows moved to other buffers.
    pub fn rebind(&mut self, d: &w::Device, p: &Programs, scene: &[w::BindGroupEntry<'_>]) {
        self.world.scene = group(d, &p.trace, scene);
        self.held = None;
    }
    pub fn images(&self) -> [&Image; 5] {
        [&self.hits, &self.rays, &self.shared, &self.settled[0], &self.settled[1]]
    }
    /// `turn` changes between 0 and 1 from frame to frame: the half of the
    /// history that belongs to this one. With `held`, the surfaces are those
    /// that `hold` was called for.
    pub fn record(
        &self,
        e: &mut w::CommandEncoder,
        p: &Programs,
        turn: usize,
        color: &w::TextureView,
        times: Option<w::ComputePassTimestampWrites<'_>>,
        held: bool,
    ) {
        let groups = match &self.held {
            Some(h) if held => &h.groups,
            None if held => return,
            _ => &self.world,
        };
        let [x, y] = [self.hits.width, self.hits.height].map(|n| n.div_ceil(8));
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("glossy reflections"), timestamp_writes: times });
            pass.set_pipeline(&p.trace);
            pass.set_bind_group(0, &groups.scene, &[]);
            pass.set_bind_group(1, &groups.trace, &[]);
            pass.dispatch_workgroups(x, y, 1);
            pass.set_pipeline(&p.filter);
            pass.set_bind_group(0, &groups.filter[0], &[]);
            pass.set_bind_group(1, &groups.filter[1], &[]);
            pass.dispatch_workgroups(x, y, 1);
            pass.set_pipeline(&p.settle);
            pass.set_bind_group(0, &groups.settle.0, &[]);
            pass.set_bind_group(1, &groups.settle.1[turn], &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("glossy reflections over the opaque scene"),
            color_attachments: &[attach(color, true)],
            ..Default::default()
        });
        pass.set_pipeline(&p.apply);
        pass.set_bind_group(0, &groups.apply.0, &[]);
        pass.set_bind_group(1, &groups.apply.1[turn], &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
#[path = "glossy_tests.rs"]
pub(crate) mod tests;
