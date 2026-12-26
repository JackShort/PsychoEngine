//! Native compiled render plugin contracts for PsychoEngine (Tier 1 plugin crates).
//!
//! Core renderer code depends only on these traits; compiled plugin crates implement
//! [`RenderPlugin`] and [`RenderPluginInstance`] and register at target startup
//! (`pe`, `player`, `desktop`). Plugins that are not enabled in
//! `project.game.plugin_configs` stay dormant and allocate zero GPU resources.

use glam::{Mat4, Vec3, Vec4};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};
use world::plugin::{PluginId, PluginState};

/// Link a plugin WGSL shader source against PsychoEngine's core `@group(0)` header
/// (`global.wgsl`, plus clustered local lights, sun cascades, and proxy tracing when
/// `with_shadows` is `true`).
pub fn link_shader(wgsl: &str, with_shadows: bool) -> String {
    crate::gpu::shader_source::link(wgsl, with_shadows)
}

/// Build the core `@group(0)` [`wgpu::BindGroupLayout`] shared by native render plugins.
///
/// Covers every core frame, sky, cloud-shadow, sun-cascade, local-light-cluster,
/// light-profile, proxy-BVH, and DDGI-probe binding declared by `link_shader(..., true)`.
pub fn create_plugin_frame_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::{
        BindGroupLayoutEntry, BindingType, BufferBindingType, SamplerBindingType, ShaderStages,
        TextureSampleType, TextureViewDimension,
    };
    let vfc = ShaderStages::VERTEX | ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
    let fc = ShaderStages::FRAGMENT | ShaderStages::COMPUTE;
    let uniform = |binding, visibility| BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let storage_ro = |binding, visibility| BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let tex2d = |binding, sample_type, view_dimension| BindGroupLayoutEntry {
        binding,
        visibility: fc,
        ty: BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    };
    let sampler = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: fc,
        ty: BindingType::Sampler(ty),
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("plugin frame group 0"),
        entries: &[
            uniform(0, vfc),
            sampler(3, SamplerBindingType::Comparison),
            storage_ro(6, fc),
            storage_ro(13, fc),
            tex2d(
                22,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2,
            ),
            sampler(23, SamplerBindingType::Filtering),
            storage_ro(28, fc),
            storage_ro(29, fc),
            tex2d(33, TextureSampleType::Depth, TextureViewDimension::D2Array),
            sampler(34, SamplerBindingType::Comparison),
            tex2d(37, TextureSampleType::Depth, TextureViewDimension::D2Array),
            tex2d(39, TextureSampleType::Depth, TextureViewDimension::D2Array),
            uniform(44, fc),
            tex2d(
                45,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2Array,
            ),
            uniform(46, fc),
            tex2d(
                47,
                TextureSampleType::Float { filterable: true },
                TextureViewDimension::D2,
            ),
        ],
    })
}

/// Ordered hook points inside the core [`crate::Renderer`] frame graph where native
/// render plugins may record compute or render passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RenderStage {
    /// Pre-geometry GPU compute (spectrum synthesis, culling prep, fluid/field ticks).
    PreCompute,
    /// Vertex displacement / skinning / morph deltas written before shadow cascades.
    VertexDeform,
    /// Pre-shadow hook running right before directional and local shadow passes.
    PreShadow,
    /// Opaque geometry rendered into the HDR color, motion, and scene depth targets.
    Opaque,
    /// Custom sky dome, clouds, or atmospheric scattering after core composition.
    SkyAndAtmosphere,
    /// Water surface and underwater rendering over the composed linear HDR scene.
    Water,
    /// World-space translucent surfaces and volumetric effects over water.
    Translucent,
    /// Linear HDR post-processing prior to temporal/spatial resolve and film readback.
    PostLinear,
    /// Resolved HDR overlay rendered after TAA/bloom/exposure and before display transfer.
    Overlay,
}

impl RenderStage {
    /// Every [`RenderStage`] in canonical execution order.
    pub const ALL: [RenderStage; 9] = [
        Self::PreCompute,
        Self::VertexDeform,
        Self::PreShadow,
        Self::Opaque,
        Self::SkyAndAtmosphere,
        Self::Water,
        Self::Translucent,
        Self::PostLinear,
        Self::Overlay,
    ];

    /// Stable camelCase identifier used in FrameGraph JSON and diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            Self::PreCompute => "preCompute",
            Self::VertexDeform => "vertexDeform",
            Self::PreShadow => "preShadow",
            Self::Opaque => "opaque",
            Self::SkyAndAtmosphere => "skyAndAtmosphere",
            Self::Water => "water",
            Self::Translucent => "translucent",
            Self::PostLinear => "postLinear",
            Self::Overlay => "overlay",
        }
    }

    /// Pass kind reported in FrameGraph diagnostics (`"compute"` or `"render"`).
    pub const fn kind(self) -> &'static str {
        match self {
            Self::PreCompute | Self::VertexDeform => "compute",
            Self::PreShadow
            | Self::Opaque
            | Self::SkyAndAtmosphere
            | Self::Water
            | Self::Translucent
            | Self::PostLinear
            | Self::Overlay => "render",
        }
    }
}

impl fmt::Display for RenderStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Device and target-format context passed during plugin creation, resize, and per-frame prepare.
#[derive(Clone, Copy)]
pub struct GpuCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub hdr_format: wgpu::TextureFormat,
    pub depth_format: wgpu::TextureFormat,
    pub extent: [u32; 2],
    pub frame_bind_group_layout: &'a wgpu::BindGroupLayout,
}

/// Read-only per-frame camera, lighting, weather, and timing snapshot passed to
/// [`RenderPluginInstance::prepare`].
#[derive(Clone, Copy, Debug)]
pub struct FrameView<'a> {
    pub clip: Mat4,
    pub previous_clip: Mat4,
    pub inverse_clip: Mat4,
    pub eye: Vec3,
    pub sun_dir: Vec3,
    pub sun_strength: f32,
    pub weather: Vec4,
    pub storm: Vec4,
    pub screen: Vec4,
    pub time_seconds: f32,
    pub dt: f32,
    pub tick: u32,
    pub alpha: f32,
    pub gpu_frame: u32,
    /// The picture starts over: a camera cut, another size or anything `restart` stands for.
    /// What a plugin gathers per pixel over several frames is no longer valid.
    pub reset: bool,
    pub camera_cut: bool,
    /// The game on screen is at another moment than it would be by playing on: after a rewind, a
    /// jump of more than a second or a change of level. What a plugin moves on from tick to tick in
    /// the world, such as fire or foam, starts over. It goes on through a camera cut. Films and
    /// stills set it with `reset`.
    pub restart: bool,
    pub compact_profile: bool,
    pub offline: bool,
    /// How far the origin of a streamed world has moved since the level opened, in metres. A place
    /// that the plugin keeps from frame to frame, on the graphics card or beside it, moves by the
    /// difference to the `origin` it was made with. Several moves, a seek or a rollback can lie
    /// between two frames. A place in the opening frame, like one in the settings, is this far off.
    /// Shaders read the same from `f.origin`.
    pub origin: Vec3,
    /// Optional borrowed reference to the active project metadata (terrain, environment, configs).
    pub project: Option<&'a world::Project>,
}

impl Default for FrameView<'_> {
    fn default() -> Self {
        Self {
            clip: Mat4::IDENTITY,
            previous_clip: Mat4::IDENTITY,
            inverse_clip: Mat4::IDENTITY,
            eye: Vec3::ZERO,
            sun_dir: Vec3::Y,
            sun_strength: 1.0,
            weather: Vec4::ZERO,
            storm: Vec4::ZERO,
            screen: Vec4::new(1.0, 1.0, 1.0, 1.0),
            time_seconds: 0.0,
            dt: 0.0,
            tick: 0,
            alpha: 1.0,
            gpu_frame: 0,
            reset: false,
            camera_cut: false,
            restart: false,
            compact_profile: false,
            offline: false,
            origin: Vec3::ZERO,
            project: None,
        }
    }
}

/// Direct typed borrows of core renderer GPU resources passed to
/// [`RenderPluginInstance::encode`].
///
/// All references borrow live renderer objects with zero marshalling or intermediate copies.
#[derive(Clone, Copy)]
pub struct RenderPassCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub frame_uniform: &'a wgpu::Buffer,
    pub frame_bind_group: &'a wgpu::BindGroup,
    pub hdr_color_view: &'a wgpu::TextureView,
    pub hdr_color_texture: &'a wgpu::Texture,
    pub depth_view: &'a wgpu::TextureView,
    pub depth_texture: &'a wgpu::Texture,
    pub motion_view: &'a wgpu::TextureView,
    pub sampler_repeat: &'a wgpu::Sampler,
    pub sampler_clamp: &'a wgpu::Sampler,
    pub shadow_near_view: Option<&'a wgpu::TextureView>,
    pub shadow_far_view: Option<&'a wgpu::TextureView>,
    pub shadow_filter_sampler: Option<&'a wgpu::Sampler>,
    pub lights_buffer: Option<&'a wgpu::Buffer>,
    pub light_clusters_buffer: Option<&'a wgpu::Buffer>,
    pub box_bvh_buffer: Option<&'a wgpu::Buffer>,
    pub vertex_delta_buffer: Option<&'a wgpu::Buffer>,
    pub extent: [u32; 2],
}

/// A resource that carries a plugin's simulation from one tick to the next. Needs the usages
/// `COPY_SRC` and `COPY_DST`. A texture has one mip level.
pub enum History<'a> {
    Buffer(&'a wgpu::Buffer),
    Texture(&'a wgpu::Texture),
}

impl<'a> History<'a> {
    fn bytes(&self) -> u64 {
        match self {
            Self::Buffer(b) => b.size(),
            Self::Texture(t) => u64::from(Self::pitch(t)) * u64::from(t.height() * t.depth_or_array_layers()),
        }
    }

    /// Bytes from one row to the next in a copy.
    fn pitch(t: &wgpu::Texture) -> u32 {
        let texel = t.format().block_copy_size(None).expect("history of one plane");
        (t.width() * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
    }

    fn in_copy<'b>(t: &wgpu::Texture, buffer: &'b wgpu::Buffer) -> wgpu::TexelCopyBufferInfo<'b> {
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(Self::pitch(t)),
            rows_per_image: Some(t.height()),
        };
        wgpu::TexelCopyBufferInfo { buffer, layout }
    }
}

/// Where a plugin goes on from in [`RenderPluginInstance::resume`].
#[derive(Clone, Copy, Debug)]
pub struct Kept {
    pub tick: u32,
    /// The [`FrameView::origin`] that the history was made with.
    pub origin: Vec3,
    /// What [`RenderPluginInstance::history_size`] was then.
    pub size: [u32; 3],
}

/// A copy of a plugin's [`RenderPluginInstance::history`], with a buffer for each part, as one
/// for all of them could be larger than the device allows. Its memory is free as soon as it is
/// dropped, so submit the commands that read or write it first.
#[derive(Default)]
pub struct HeldHistory {
    parts: Vec<wgpu::Buffer>,
    pub size: [u32; 3],
}

impl HeldHistory {
    pub fn copy(device: &wgpu::Device, commands: &mut wgpu::CommandEncoder, plugin: &dyn RenderPluginInstance) -> Self {
        let parts = plugin.history().into_iter().map(|part| {
            let held = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("held plugin history"),
                size: part.bytes(),
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            match part {
                History::Buffer(b) => commands.copy_buffer_to_buffer(b, 0, &held, 0, b.size()),
                History::Texture(t) => {
                    commands.copy_texture_to_buffer(t.as_image_copy(), History::in_copy(t, &held), t.size())
                }
            }
            held
        });
        Self { parts: parts.collect(), size: plugin.history_size() }
    }

    pub fn bytes(&self) -> usize {
        self.parts.iter().map(|b| b.size() as usize).sum()
    }

    /// Put `held` back into `parts`. They are as new for none, or if they did not exist then.
    pub fn restore(held: Option<&Self>, device: &wgpu::Device, commands: &mut wgpu::CommandEncoder, parts: &[History<'_>]) {
        let held = held.map(|h| &h.parts).filter(|p| !p.is_empty());
        // Only a render target can be cleared by itself.
        let blank = held.is_none().then(|| {
            let textures = parts.iter().filter(|p| matches!(p, History::Texture(_)));
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("blank plugin history"),
                size: textures.map(History::bytes).max().unwrap_or(4),
                usage: wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        });
        for (i, part) in parts.iter().enumerate() {
            let held = held.map(|h| &h[i]);
            match part {
                History::Buffer(b) => match held {
                    Some(held) => commands.copy_buffer_to_buffer(held, 0, b, 0, b.size()),
                    None => commands.clear_buffer(b, 0, None),
                },
                History::Texture(t) => {
                    if let Some(from) = held.or(blank.as_ref()) {
                        commands.copy_buffer_to_texture(History::in_copy(t, from), t.as_image_copy(), t.size());
                    }
                }
            }
        }
    }
}

impl Drop for HeldHistory {
    fn drop(&mut self) {
        // A browser would free them whenever it next collects garbage.
        for buffer in &self.parts {
            buffer.destroy();
        }
    }
}

/// For the tests of a plugin that keeps a history. Steps `instance` through `states`, one a tick
/// from `first` on, and panics unless it ends the same after going on from a held moment and
/// after starting again from rest, each out of the state that it had come to by then.
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub fn check_history(
    instance: &mut dyn RenderPluginInstance,
    gpu: &GpuCtx<'_>,
    project: &world::Project,
    first: u32,
    states: &[Box<dyn PluginState>],
) {
    use wgpu::{BufferUsages as B, TextureFormat as F, TextureUsages as T};
    let d = gpu.device;
    let submit = |commands: wgpu::CommandEncoder| gpu.queue.submit([commands.finish()]);
    let image = |format, usage| {
        let size = wgpu::Extent3d { width: gpu.extent[0], height: gpu.extent[1], depth_or_array_layers: 1 };
        let texture = d.create_texture(&wgpu::TextureDescriptor {
            label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format, usage, view_formats: &[], texture_binding_view_dimension: None,
        });
        (texture.create_view(&Default::default()), texture)
    };
    let (color, depth) = (image(F::Rgba16Float, T::TEXTURE_BINDING), image(F::Depth32Float, T::TEXTURE_BINDING));
    let sampler = d.create_sampler(&Default::default());
    let buffer = d.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: B::UNIFORM, mapped_at_creation: false });
    let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[] });
    let group = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &[] });
    let ctx = RenderPassCtx {
        device: d, queue: gpu.queue, frame_uniform: &buffer, frame_bind_group: &group,
        hdr_color_view: &color.0, hdr_color_texture: &color.1, depth_view: &depth.0, depth_texture: &depth.1,
        motion_view: &color.0, sampler_repeat: &sampler, sampler_clamp: &sampler, shadow_near_view: None,
        shadow_far_view: None, shadow_filter_sampler: None, lights_buffer: None, light_clusters_buffer: None,
        box_bvh_buffer: None, vertex_delta_buffer: None, extent: gpu.extent,
    };
    let step = |instance: &mut dyn RenderPluginInstance, i: usize| {
        let tick = first + i as u32;
        assert!(instance.keeps_history(Some(&*states[i])), "no history at tick {tick}");
        let frame = FrameView {
            tick, time_seconds: tick as f32 / world::HZ as f32, dt: 1. / world::HZ as f32,
            eye: Vec3::new(3., 2., 8.), offline: true, project: Some(project), ..Default::default()
        };
        instance.prepare(gpu, Some(&*states[i]), &frame);
        let mut commands = d.create_command_encoder(&Default::default());
        instance.encode(RenderStage::PreCompute, &mut commands, &ctx);
        submit(commands);
    };
    let resume = |instance: &mut dyn RenderPluginInstance, held: Option<(u32, &HeldHistory)>| {
        instance.resume(gpu, held.map(|h| Kept { tick: h.0, origin: Vec3::ZERO, size: h.1.size }));
        let mut commands = d.create_command_encoder(&Default::default());
        HeldHistory::restore(held.map(|h| h.1), d, &mut commands, &instance.history());
        submit(commands);
    };
    let hold = |instance: &dyn RenderPluginInstance| {
        let mut commands = d.create_command_encoder(&Default::default());
        let held = HeldHistory::copy(d, &mut commands, instance);
        submit(commands);
        held
    };
    let read = |held: &HeldHistory| {
        let size = held.bytes() as u64;
        let out = d.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: B::COPY_DST | B::MAP_READ, mapped_at_creation: false });
        let mut commands = d.create_command_encoder(&Default::default());
        let mut at = 0;
        for part in &held.parts {
            commands.copy_buffer_to_buffer(part, 0, &out, at, part.size());
            at += part.size();
        }
        submit(commands);
        out.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        out.slice(..).get_mapped_range().unwrap().to_vec()
    };
    let middle = states.len() / 2;
    resume(instance, None);
    let mut between = None;
    for i in 0..states.len() {
        step(instance, i);
        if i == middle {
            between = Some(hold(instance));
        }
    }
    let (between, whole) = (between.unwrap(), read(&hold(instance)));
    assert!(whole != read(&between) && whole.iter().any(|&b| b != 0), "nothing happened");
    let differ = |got: Vec<u8>| got.iter().zip(&whole).filter(|(a, b)| a != b).count();
    resume(instance, Some((first + middle as u32, &between)));
    assert_eq!(read(&hold(instance)), read(&between), "a held moment came back changed");
    for i in middle + 1..states.len() {
        step(instance, i);
    }
    assert_eq!(differ(read(&hold(instance))), 0, "bytes that depend on more than the history");
    resume(instance, None);
    for i in 0..states.len() {
        step(instance, i);
    }
    assert_eq!(differ(read(&hold(instance))), 0, "bytes that depend on what came before rest");
}

/// Live per-renderer GPU instance of an active compiled render plugin.
///
/// Uses [`wgpu::WasmNotSendSync`] so instances are `Send + Sync` on all native targets
/// while remaining compatible with `wgpu`'s single-threaded WebGPU handles on `wasm32`.
pub trait RenderPluginInstance: wgpu::WasmNotSendSync {
    /// Stable plugin identifier matching the entry in `project.game.plugin_configs`.
    fn id(&self) -> PluginId;

    /// Render stages in which [`Self::encode`] should be invoked.
    fn stages(&self) -> &'static [RenderStage];

    /// Called once per frame before pass encoding to upload uniforms/buffers from typed
    /// simulation state and frame camera data.
    fn prepare(&mut self, gpu: &GpuCtx<'_>, sim: Option<&dyn PluginState>, frame: &FrameView<'_>);

    /// Record compute or render passes for `stage` into `encoder`.
    fn encode(
        &mut self,
        stage: RenderStage,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &RenderPassCtx<'_>,
    );

    /// Whether the picture at this moment depends on what [`Self::encode`] simulated on the GPU at
    /// earlier ticks. A film then takes the plugin from rest through the ticks before a frame.
    /// There it calls [`Self::prepare`] once a tick and encodes [`RenderStage::PreCompute`] alone,
    /// which must not read the frame's bind group.
    fn keeps_history(&self, _sim: Option<&dyn PluginState>) -> bool {
        false
    }

    /// Go on from the end of a tick, whose [`Self::history`] the renderer is about to put back, or
    /// from rest. Allocates whatever a later [`Self::history`] names, in the size it had then.
    fn resume(&mut self, _gpu: &GpuCtx<'_>, _from: Option<Kept>) {}

    /// What decides the sizes of the [`Self::history`], if they can change. Zeros say that nothing
    /// is allocated.
    fn history_size(&self) -> [u32; 3] {
        [0; 3]
    }

    /// Everything on the GPU that a step reads from the one before it, always in the same order,
    /// or nothing while it is not allocated.
    fn history(&self) -> Vec<History<'_>> {
        vec![]
    }

    /// Called whenever the renderer's internal render targets are resized or recreated.
    fn resize(&mut self, _gpu: &GpuCtx<'_>, _extent: [u32; 2]) {}

    /// Optional GPU storage buffer (`array<vec4f, 256>`, 4096 B) providing bounded-water records
    /// for core GPU particle water-immersion checks.
    fn water_records_buffer(&self) -> Option<&wgpu::Buffer> {
        None
    }

    /// Whether this plugin draws anything in [`RenderStage::Overlay`], if it lists that stage.
    /// The picture then gets its particles before, in a pass of their own.
    fn draws_overlay(&self) -> bool {
        true
    }

    /// Whether particles bounce off what this plugin draws in [`RenderStage::Opaque`]. They then
    /// move after that stage, and what the card draws next waits for them.
    fn stops_particles(&self) -> bool {
        false
    }

    /// What a path-traced picture needs to trace what this plugin draws. The path tracer calls
    /// this after a frame is drawn, for that frame. While the traced picture shows, a plugin that
    /// gives something here is not asked to draw its sky, water and translucent stages over it.
    /// `None`: it draws them over the picture as ever, and the picture's report says so.
    ///
    /// Only the authoring player has this. A plugin keeps its side behind a feature of its own that
    /// `crates/desktop` turns on with `path-tracer`, so that no game carries it.
    #[cfg(any(test, feature = "path-tracer"))]
    fn trace(&self, _gpu: &TraceCtx<'_>) -> Option<Traced> {
        None
    }

    /// Optional structured diagnostics payload included in FrameGraph and renderer reports.
    fn report(&self) -> Value {
        Value::Null
    }
}

/// Where a plugin may record copies and compute for [`RenderPluginInstance::trace`].
#[cfg(any(test, feature = "path-tracer"))]
pub struct TraceCtx<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
}

/// What a plugin gives the path tracer: see docs/path-tracer.md.
#[cfg(any(test, feature = "path-tracer"))]
#[derive(Default)]
pub struct Traced {
    pub volumes: Option<TracedVolumes>,
    pub meshes: Vec<TracedMesh>,
    /// What this plugin shows and does not give, and what stands in its place.
    pub left_out: Vec<[String; 2]>,
}
/// Smoke, fire, clouds of dust: anything that light passes through.
#[cfg(any(test, feature = "path-tracer"))]
pub struct TracedVolumes {
    /// WGSL with three functions, named after the plugin's id with `_` for
    /// other characters. For a plugin `fog`:
    ///
    /// ```wgsl
    /// fn fog_count()->u32
    /// fn fog_next(k:u32,o:vec3f,d:vec3f,start:f32,range:f32)->TracedSpan
    /// fn fog_at(k:u32,p:vec3f,straight:bool)->TracedPoint
    /// ```
    ///
    /// It may read the frame as `f`. Its own bindings are in group 2 and
    /// count from 0, in the order of `inputs`.
    pub code: std::borrow::Cow<'static, str>,
    pub inputs: Vec<TracedInput>,
}
/// The closed surfaces of a liquid or another clear solid. Triangles go
/// counterclockwise seen from outside, in world space.
#[cfg(any(test, feature = "path-tracer"))]
pub struct TracedMesh {
    /// Three corners a triangle, each of three `vec4f`: the place and the
    /// index of refraction, the normal and the roughness, and a matte colour
    /// with the share of the surface that it covers, as foam does.
    /// What light loses inside belongs to a volume of the same plugin.
    pub corners: wgpu::Buffer,
    /// One `u32`: how many triangles there are. Needs `COPY_SRC`.
    pub count: wgpu::Buffer,
    /// How many `corners` has room for.
    pub most: u32,
}
#[cfg(any(test, feature = "path-tracer"))]
#[derive(Clone)]
pub enum TracedInput {
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
    Sampler(wgpu::Sampler),
}

/// Compiled-in render plugin factory registered at target startup.
pub trait RenderPlugin: Send + Sync + 'static {
    /// Stable plugin identifier matching `project.game.plugin_configs` and its paired `SimPlugin`.
    fn id(&self) -> PluginId;

    /// Render stages this plugin participates in when active.
    fn stages(&self) -> &'static [RenderStage];

    /// Whether this render plugin should be instantiated for `project`
    /// (default: enabled in `project.game.plugin_configs`).
    fn is_active(&self, project: &world::Project) -> bool {
        project.game.plugin_configs.contains_key(self.id())
    }

    /// Allocate pipelines and GPU resources for an active project.
    /// Never called when [`Self::is_active`] returns `false`.
    fn create(
        &self,
        gpu: &GpuCtx<'_>,
        project: &world::Project,
    ) -> Result<Box<dyn RenderPluginInstance>, String>;
}

/// Deterministic, ordered registry of compiled-in [`RenderPlugin`] factories.
#[derive(Default, Clone)]
pub struct RenderPluginRegistry {
    plugins: BTreeMap<PluginId, Arc<dyn RenderPlugin>>,
    order: Vec<PluginId>,
}

impl RenderPluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<P: RenderPlugin>(&mut self, plugin: P) -> Result<(), String> {
        self.register_arc(Arc::new(plugin))
    }

    pub fn register_arc(&mut self, plugin: Arc<dyn RenderPlugin>) -> Result<(), String> {
        let id = plugin.id();
        if self.plugins.contains_key(id) {
            return Err(format!("duplicate render plugin registration: {id}"));
        }
        self.plugins.insert(id, plugin);
        self.order = self.plugins.keys().copied().collect();
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn RenderPlugin>> {
        self.plugins.get(id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn RenderPlugin>> {
        self.order.iter().filter_map(|id| self.plugins.get(id))
    }

    pub fn ids(&self) -> &[PluginId] {
        &self.order
    }

    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Return only the registered plugins for which [`RenderPlugin::is_active`] returns `true`.
    /// Dormant plugins are skipped so they allocate zero GPU resources.
    pub fn active_plugins<'a>(&'a self, project: &world::Project) -> Vec<&'a Arc<dyn RenderPlugin>> {
        self.iter()
            .filter(|plugin| plugin.is_active(project))
            .collect()
    }

    /// Instantiate GPU plugin instances strictly for plugins where [`RenderPlugin::is_active`] is `true`.
    pub fn instantiate_active(
        &self,
        gpu: &GpuCtx<'_>,
        project: &world::Project,
    ) -> Result<Vec<Box<dyn RenderPluginInstance>>, String> {
        let mut instances = Vec::new();
        for plugin in self.active_plugins(project) {
            instances.push(plugin.create(gpu, project)?);
        }
        Ok(instances)
    }
}

fn global_store() -> &'static RwLock<RenderPluginRegistry> {
    static GLOBAL: OnceLock<RwLock<RenderPluginRegistry>> = OnceLock::new();
    GLOBAL.get_or_init(|| RwLock::new(RenderPluginRegistry::new()))
}

/// Register a compiled-in [`RenderPlugin`] globally (idempotent for duplicate IDs during startup).
pub fn register_global_render_plugin<P: RenderPlugin>(plugin: P) {
    let mut reg = global_store().write().expect("render plugin registry lock");
    if reg.get(plugin.id()).is_none() {
        reg.register(plugin)
            .expect("valid compiled render plugin registration");
    }
}

/// Snapshot of all globally registered compiled [`RenderPlugin`]s.
pub fn global_render_registry() -> RenderPluginRegistry {
    global_store()
        .read()
        .expect("render plugin registry lock")
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DummyInstance {
        id: PluginId,
        stages: &'static [RenderStage],
        report: Value,
    }

    impl RenderPluginInstance for DummyInstance {
        fn id(&self) -> PluginId {
            self.id
        }

        fn stages(&self) -> &'static [RenderStage] {
            self.stages
        }

        fn prepare(
            &mut self,
            _gpu: &GpuCtx<'_>,
            _sim: Option<&dyn PluginState>,
            _frame: &FrameView<'_>,
        ) {
        }

        fn encode(
            &mut self,
            _stage: RenderStage,
            _encoder: &mut wgpu::CommandEncoder,
            _ctx: &RenderPassCtx<'_>,
        ) {
        }

        fn report(&self) -> Value {
            self.report.clone()
        }
    }

    struct DummyPlugin {
        id: PluginId,
        stages: &'static [RenderStage],
        create_calls: Arc<AtomicUsize>,
    }

    impl DummyPlugin {
        fn new(id: PluginId, stages: &'static [RenderStage]) -> Self {
            Self {
                id,
                stages,
                create_calls: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    impl RenderPlugin for DummyPlugin {
        fn id(&self) -> PluginId {
            self.id
        }

        fn stages(&self) -> &'static [RenderStage] {
            self.stages
        }

        fn create(
            &self,
            _gpu: &GpuCtx<'_>,
            _project: &world::Project,
        ) -> Result<Box<dyn RenderPluginInstance>, String> {
            self.create_calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(DummyInstance {
                id: self.id,
                stages: self.stages,
                report: json!({"ok": true}),
            }))
        }
    }

    #[test]
    fn registry_registers_and_orders_deterministically() {
        let mut reg = RenderPluginRegistry::new();
        assert!(reg.is_empty());
        assert_eq!(reg.len(), 0);

        reg.register(DummyPlugin::new(
            "pe-ocean",
            &[RenderStage::PreCompute, RenderStage::Water],
        ))
        .unwrap();
        reg.register(DummyPlugin::new(
            "pe-atmosphere",
            &[RenderStage::SkyAndAtmosphere],
        ))
        .unwrap();

        assert!(!reg.is_empty());
        assert_eq!(reg.len(), 2);
        assert_eq!(reg.ids(), &["pe-atmosphere", "pe-ocean"]);
        assert_eq!(
            reg.iter().map(|p| p.id()).collect::<Vec<_>>(),
            vec!["pe-atmosphere", "pe-ocean"]
        );
        assert_eq!(
            reg.get("pe-ocean").unwrap().stages(),
            &[RenderStage::PreCompute, RenderStage::Water]
        );
        assert!(reg.get("pe-missing").is_none());
    }

    #[test]
    fn registry_rejects_duplicate_registration() {
        let mut reg = RenderPluginRegistry::new();
        reg.register(DummyPlugin::new("pe-ocean", &[RenderStage::Water]))
            .unwrap();

        let err = reg
            .register(DummyPlugin::new("pe-ocean", &[RenderStage::PostLinear]))
            .unwrap_err();
        assert!(err.contains("duplicate"));
        assert!(err.contains("pe-ocean"));
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.get("pe-ocean").unwrap().stages(), &[RenderStage::Water]);
    }

    #[test]
    fn dormant_plugins_filtered_by_project_plugin_configs() {
        let mut reg = RenderPluginRegistry::new();
        let ocean = DummyPlugin::new("pe-ocean", &[RenderStage::PreCompute, RenderStage::Water]);
        let ocean_calls = ocean.create_calls.clone();
        let atmo = DummyPlugin::new("pe-atmosphere", &[RenderStage::SkyAndAtmosphere]);
        let foliage = DummyPlugin::new("pe-foliage", &[RenderStage::VertexDeform, RenderStage::Opaque]);

        reg.register(ocean).unwrap();
        reg.register(atmo).unwrap();
        reg.register(foliage).unwrap();

        let mut project = world::fixtures::example();
        assert!(project.game.plugin_configs.is_empty());
        assert!(reg.active_plugins(&project).is_empty());

        project
            .game
            .plugin_configs
            .insert("pe-ocean".into(), json!({"seaLevel": 0.0}));
        let active_ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(active_ids, vec!["pe-ocean"]);

        project
            .game
            .plugin_configs
            .insert("pe-atmosphere".into(), json!({"clouds": true}));
        let active_ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(active_ids, vec!["pe-atmosphere", "pe-ocean"]);
        assert_eq!(ocean_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn render_stage_ordering_is_canonical() {
        let expected = [
            RenderStage::PreCompute,
            RenderStage::VertexDeform,
            RenderStage::PreShadow,
            RenderStage::Opaque,
            RenderStage::SkyAndAtmosphere,
            RenderStage::Water,
            RenderStage::Translucent,
            RenderStage::PostLinear,
            RenderStage::Overlay,
        ];
        assert_eq!(RenderStage::ALL, expected);

        for pair in RenderStage::ALL.windows(2) {
            assert!(
                pair[0] < pair[1],
                "expected {:?} < {:?}",
                pair[0],
                pair[1]
            );
        }

        let mut shuffled = vec![
            RenderStage::Overlay,
            RenderStage::Water,
            RenderStage::PreCompute,
            RenderStage::Translucent,
            RenderStage::Opaque,
            RenderStage::PreShadow,
            RenderStage::PostLinear,
            RenderStage::VertexDeform,
            RenderStage::SkyAndAtmosphere,
        ];
        shuffled.sort();
        assert_eq!(shuffled, expected);

        let names: std::collections::BTreeSet<_> =
            RenderStage::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), RenderStage::ALL.len());
        assert_eq!(RenderStage::PreCompute.kind(), "compute");
        assert_eq!(RenderStage::VertexDeform.kind(), "compute");
        assert_eq!(RenderStage::Water.kind(), "render");
        assert_eq!(RenderStage::Overlay.kind(), "render");
    }

    #[test]
    fn global_registry_registration_is_idempotent() {
        const TEST_ID: PluginId = "__test_global_render_plugin__";
        register_global_render_plugin(DummyPlugin::new(TEST_ID, &[RenderStage::PostLinear]));
        register_global_render_plugin(DummyPlugin::new(TEST_ID, &[RenderStage::Overlay]));

        let reg = global_render_registry();
        let entry = reg.get(TEST_ID).expect("registered globally");
        // First registration wins; duplicate call is a safe no-op.
        assert_eq!(entry.stages(), &[RenderStage::PostLinear]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_traits_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Box<dyn RenderPluginInstance>>();
        assert_send_sync::<Arc<dyn RenderPlugin>>();
        assert_send_sync::<RenderPluginRegistry>();
    }

    #[test]
    fn custom_is_active_controls_activation_for_legacy_water_projects() {
        struct LegacyOceanRenderPlugin;
        impl RenderPlugin for LegacyOceanRenderPlugin {
            fn id(&self) -> PluginId {
                "ocean"
            }
            fn stages(&self) -> &'static [RenderStage] {
                &[RenderStage::PreCompute, RenderStage::Water]
            }
            fn is_active(&self, project: &world::Project) -> bool {
                project.game.plugin_configs.contains_key(self.id())
                    || project.game.terrain().water != world::Water::Dry
            }
            fn create(
                &self,
                _gpu: &GpuCtx<'_>,
                _project: &world::Project,
            ) -> Result<Box<dyn RenderPluginInstance>, String> {
                Ok(Box::new(DummyInstance {
                    id: self.id(),
                    stages: self.stages(),
                    report: Value::Null,
                }))
            }
        }

        let mut reg = RenderPluginRegistry::new();
        reg.register(LegacyOceanRenderPlugin).unwrap();

        let mut project = world::fixtures::example();
        project.game.terrain = Some(world::Terrain {
            water: world::Water::Dry,
            ..world::Terrain::default()
        });
        assert!(reg.active_plugins(&project).is_empty());

        project.game.terrain.as_mut().unwrap().water = world::Water::Sea;
        let ids: Vec<_> = reg.active_plugins(&project).into_iter().map(|p| p.id()).collect();
        assert_eq!(ids, vec!["ocean"]);
    }

    #[test]
    fn link_shader_with_core_group0_lighting_validates_and_matches_layout() {
        let sample_wgsl = r#"
@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((vid << 1u) & 2u), f32(vid & 2u));
    let _ray = normalize(camera_ray(uv));
    return vec4f(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let uv = pos.xy / max(f.screen.xy, vec2f(1.0));
    let p = f.eye.xyz + normalize(camera_ray(uv)) * 10.0;
    let n = vec3f(0.0, 1.0, 0.0);
    let sun_vis = umbra(p, n, true, pos.xy) * cloud_shadow(p);
    var lit = sky_light(n) * 0.25 + sunlight() * sun_vis + indirect(p, n) * 0.1;
    if (f.counts.z > 0u) {
        let list = lamp_list(p);
        for (var i = 0u; i < list.count; i++) {
            let inc = local_light(lamp_at(list, i), p, n, n);
            lit += inc.radiance * inc.cosine;
        }
    }
    let trans = aerial_transmittance(f.eye.xyz, p, 10.0);
    let _clip_uv = uv_for(f.clip * vec4f(p, 1.0));
    return vec4f(lit * trans, 10.0);
}
"#;
        let linked = link_shader(sample_wgsl, true);
        let module = naga::front::wgsl::parse_str(&linked)
            .unwrap_or_else(|e| panic!("linked plugin WGSL parse error:\n{}", e.emit_to_string(&linked)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("linked plugin WGSL validation error:\n{}", e.emit_to_string(&linked)));

        // Also validate pipeline creation against create_plugin_frame_bind_group_layout on real wgpu when available.
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some((device, _queue)) = crate::test_card::device() {
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                let group0_layout = create_plugin_frame_bind_group_layout(&device);
                let pipe_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("plugin group0 test pipeline layout"),
                    bind_group_layouts: &[Some(&group0_layout)],
                    immediate_size: 0,
                });
                let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("plugin group0 test shader"),
                    source: wgpu::ShaderSource::Wgsl(linked.into()),
                });
                let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("plugin group0 test pipeline"),
                    layout: Some(&pipe_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::Rgba16Float,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                assert!(
                    crate::render::native::wait(Some(&device), scope.pop()).is_none(),
                    "plugin pipeline with core group 0 layout failed wgpu validation"
                );
            }
        }
    }
}
