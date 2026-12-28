//! Volumetric cloud render-host contract and dormant 1x1 stand-in.
//!
//! All volumetric cloud shaders (`clouds.wgsl`), 3D noise LUTs, sun-aligned cloud
//! shadow baking, and half-resolution temporal raymarching live in the compiled
//! `pe-atmosphere` plugin crate, which registers its [`CloudHost`] via
//! [`register_cloud_host`] during `pe_atmosphere::register_render()`.
//!
//! When `pe-atmosphere` is omitted (e.g., `pe build --custom --no-plugins`),
//! core `render` compiles zero cloud shaders and binds minimal 1x1 white/transparent
//! stand-ins so core `@group(0)` bindings (`@binding(47..49)`) remain valid.

use crate::{
    dome::Dome,
    gpu::{Image, HDR},
    lighting::Frame,
    tier::Tier,
    timing::Timer,
};
use glam::{Vec3, Vec4};
use serde_json::{Value, json};
use std::any::Any;
use std::sync::{Arc, OnceLock, RwLock};
use wgpu::{self as w, Buffer, ComputePipeline, Device, Queue, Sampler, TextureFormat, TextureView};
use world::climate::{ResolvedClouds, Weather};

/// Timestamp query slots in `timing::Timer::lighting_pair`.
pub const SHADOW_TIMING_PAIR: usize = 8;
pub const TRACE_TIMING_PAIR: usize = 9;
pub const RESOLVE_TIMING_PAIR: usize = 10;

/// Compiled cloud compute pipelines owned by `pe-atmosphere`.
pub trait CloudPipelinesHandle: w::WasmNotSendSync {
    fn diagnostic(&self) -> &ComputePipeline;
    fn as_any(&self) -> &dyn Any;
}

/// Persistent volumetric cloud LUTs, shadow map, and sky-coupling state owned by `pe-atmosphere`.
pub trait CloudSystemHandle: w::WasmNotSendSync {
    fn shadow_size(&self) -> u32;
    fn shadow_image(&self) -> &Image;
    fn is_allocated(&self) -> bool;
    fn sky_coupled(&self) -> bool;
    fn sync_sky_coupling(&mut self, sky_coupled: bool) -> bool;
    fn shadow_view(&self) -> &TextureView;
    fn bytes(&self) -> usize;
    #[allow(clippy::too_many_arguments)]
    fn ensure_active(
        &mut self,
        device: &Device,
        queue: &Queue,
        programs: &dyn CloudPipelinesHandle,
        uniform: &Buffer,
        dome: &mut Dome,
        tile: &Sampler,
        seed: u32,
        sky_coupled: bool,
    ) -> bool;
    fn record_shared(
        &self,
        encoder: &mut w::CommandEncoder,
        programs: &dyn CloudPipelinesHandle,
        frame: &Frame,
        dome: &Dome,
        timer: Option<&Timer>,
    );
    fn report(
        &self,
        frame: &Frame,
        targets: Option<&dyn CloudTargetsHandle>,
        dome: &Dome,
        timer: Option<&Timer>,
    ) -> Value;
    fn as_any(&self) -> &dyn Any;
}

/// Per-view half-resolution temporal volumetric cloud history & metadata targets owned by `pe-atmosphere`.
pub trait CloudTargetsHandle: w::WasmNotSendSync {
    fn active(&self) -> bool;
    fn bytes(&self) -> usize;
    fn hist_image(&self, i: usize) -> &Image;
    fn meta_image(&self, i: usize) -> &Image;
    fn hist_view(&self, i: usize) -> &TextureView;
    fn meta_view(&self, i: usize) -> &TextureView;
    #[allow(clippy::too_many_arguments)]
    fn rebind(
        &mut self,
        device: &Device,
        programs: &dyn CloudPipelinesHandle,
        system: &dyn CloudSystemHandle,
        dome: &Dome,
        uniform: &Buffer,
        sampler: &Sampler,
        tile: &Sampler,
        width: u32,
        height: u32,
        depth: &Image,
    );
    fn record(
        &self,
        encoder: &mut w::CommandEncoder,
        programs: &dyn CloudPipelinesHandle,
        i: usize,
        timer: Option<&Timer>,
    );
    fn as_any(&self) -> &dyn Any;
}

/// Compiled-in volumetric cloud backend factory registered by `pe-atmosphere`.
pub trait CloudHost: Send + Sync + 'static {
    fn create_pipelines(&self, device: &Device) -> Box<dyn CloudPipelinesHandle>;
    fn create_system(&self, device: &Device, queue: &Queue, tier: Tier) -> Box<dyn CloudSystemHandle>;
    #[allow(clippy::too_many_arguments)]
    fn create_targets(
        &self,
        device: &Device,
        programs: Option<&dyn CloudPipelinesHandle>,
        system: &dyn CloudSystemHandle,
        dome: &Dome,
        uniform: &Buffer,
        sampler: &Sampler,
        tile: &Sampler,
        width: u32,
        height: u32,
        depth: &Image,
    ) -> Box<dyn CloudTargetsHandle>;
    #[allow(clippy::too_many_arguments)]
    fn setup_frame(
        &self,
        frame: &mut Frame,
        env: &world::Environment,
        weather: &Weather,
        focus: Vec3,
        sun_dir: Vec3,
        frame_index: u32,
        offline: bool,
        shadow_res: u32,
    ) -> ResolvedClouds;
}

fn cloud_host_store() -> &'static RwLock<Option<Arc<dyn CloudHost>>> {
    static HOST: OnceLock<RwLock<Option<Arc<dyn CloudHost>>>> = OnceLock::new();
    HOST.get_or_init(|| RwLock::new(None))
}

/// Register the compiled `pe-atmosphere` volumetric cloud host (idempotent).
pub fn register_cloud_host<H: CloudHost>(host: H) {
    let mut slot = cloud_host_store().write().expect("cloud host lock");
    *slot = Some(Arc::new(host));
}

fn cloud_host() -> Option<Arc<dyn CloudHost>> {
    cloud_host_store().read().expect("cloud host lock").clone()
}

/// Returns whether a compiled volumetric cloud host (`pe-atmosphere`) is registered.
pub fn host_registered() -> bool {
    cloud_host().is_some()
}

/// Stand-in 1x1 cloud shadow texture returning full sun transmittance (`1.0`).
fn dummy_shadow_image(d: &Device, q: &Queue) -> Image {
    let img = Image::with_usage(
        d,
        "cloud shadow stand-in",
        1,
        1,
        TextureFormat::Rgba8Unorm,
        w::TextureUsages::COPY_DST,
    );
    q.write_texture(
        w::TexelCopyTextureInfo {
            texture: &img.texture,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        &[255u8, 255, 255, 255],
        w::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    img
}

/// Compiled cloud compute pipelines wrapper (`None` when `pe-atmosphere` is absent).
pub(crate) struct CloudPipelines {
    inner: Option<Box<dyn CloudPipelinesHandle>>,
}

impl CloudPipelines {
    pub(crate) fn new(d: &Device) -> Self {
        let make = || Self {
            inner: cloud_host().map(|h| h.create_pipelines(d)),
        };
        #[cfg(not(target_arch = "wasm32"))]
        return crate::pipeline_batch::together(d, make);
        #[cfg(target_arch = "wasm32")]
        make()
    }
    pub(crate) fn as_handle(&self) -> Option<&dyn CloudPipelinesHandle> {
        self.inner.as_deref()
    }
}

/// Lazy holder for volumetric cloud pipelines; immediately ready (no-op) without `pe-atmosphere`.
pub(crate) struct CloudPrograms {
    device: Device,
    made: OnceLock<CloudPipelines>,
    has_host: bool,
}

impl CloudPrograms {
    pub(crate) fn new(d: &Device, at_once: bool) -> Self {
        let has_host = host_registered();
        let programs = Self {
            device: d.clone(),
            made: OnceLock::new(),
            has_host,
        };
        if !has_host {
            let _ = programs.made.set(CloudPipelines { inner: None });
        } else if at_once {
            programs.set(CloudPipelines::new(d));
        }
        programs
    }
    pub(crate) fn ready(&self) -> bool {
        !self.has_host || self.made.get().is_some()
    }
    pub(crate) fn set(&self, pipelines: CloudPipelines) {
        let _ = self.made.set(pipelines);
    }
    /// Precompile volumetric cloud compute pipelines ahead of first active use.
    /// Returns `true` when cloud pipelines are compiled and ready (or no host is registered).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn precompile(&self) -> bool {
        if !self.has_host {
            return true;
        }
        let _ = self.get_or_init();
        self.ready()
    }
    pub(crate) fn get_or_init(&self) -> Option<&dyn CloudPipelinesHandle> {
        if !self.has_host {
            return None;
        }
        self.made
            .get_or_init(|| CloudPipelines::new(&self.device))
            .as_handle()
    }
    pub(crate) fn diagnostic(&self) -> Option<&ComputePipeline> {
        self.get_or_init().map(|h| h.diagnostic())
    }
}

/// Persistent volumetric cloud subsystem (`None` handle falls back to a 1x1 white shadow stand-in).
pub(crate) struct CloudSystem {
    inner: Option<Box<dyn CloudSystemHandle>>,
    fallback_shadow: Option<Image>,
}

impl CloudSystem {
    pub(crate) fn new(d: &Device, q: &Queue, tier: Tier) -> Self {
        if let Some(host) = cloud_host() {
            Self {
                inner: Some(host.create_system(d, q, tier)),
                fallback_shadow: None,
            }
        } else {
            Self {
                inner: None,
                fallback_shadow: Some(dummy_shadow_image(d, q)),
            }
        }
    }
    pub(crate) fn shadow_size(&self) -> u32 {
        self.inner.as_ref().map_or(1, |s| s.shadow_size())
    }
    pub(crate) fn shadow_image(&self) -> &Image {
        if let Some(s) = &self.inner {
            s.shadow_image()
        } else {
            self.fallback_shadow.as_ref().expect("fallback cloud shadow")
        }
    }
    pub(crate) fn is_allocated(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.is_allocated())
    }
    pub(crate) fn sky_coupled(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.sky_coupled())
    }
    pub(crate) fn sync_sky_coupling(&mut self, sky_coupled: bool) -> bool {
        self.inner
            .as_mut()
            .is_some_and(|s| s.sync_sky_coupling(sky_coupled))
    }
    pub(crate) fn shadow_view(&self) -> &TextureView {
        if let Some(s) = &self.inner {
            s.shadow_view()
        } else {
            &self.fallback_shadow.as_ref().expect("fallback cloud shadow").view
        }
    }
    pub(crate) fn bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |s| s.bytes())
    }
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn prewarm_for_env(
        &mut self,
        d: &Device,
        q: &Queue,
        programs: &CloudPrograms,
        env: &world::Environment,
        uniform: &Buffer,
        dome: &mut Dome,
        tile: &Sampler,
    ) -> bool {
        let weather = Weather::from(env);
        let spec = ResolvedClouds::resolve(env, &weather);
        if !spec.active {
            return false;
        }
        self.ensure_active(d, q, programs, uniform, dome, tile, spec.seed, spec.sky_coupled)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_active(
        &mut self,
        d: &Device,
        q: &Queue,
        programs: &CloudPrograms,
        uniform: &Buffer,
        dome: &mut Dome,
        tile: &Sampler,
        seed: u32,
        sky_coupled: bool,
    ) -> bool {
        let (Some(sys), Some(p)) = (self.inner.as_mut(), programs.get_or_init()) else {
            return false;
        };
        sys.ensure_active(d, q, p, uniform, dome, tile, seed, sky_coupled)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn setup_frame(
        f: &mut Frame,
        env: &world::Environment,
        weather: &Weather,
        focus: Vec3,
        sun_dir: Vec3,
        frame_index: u32,
        offline: bool,
        shadow_res: u32,
    ) -> ResolvedClouds {
        if let Some(host) = cloud_host() {
            return host.setup_frame(f, env, weather, focus, sun_dir, frame_index, offline, shadow_res);
        }
        f.cloud_shell = Vec4::ZERO;
        f.cloud_shape = Vec4::ZERO;
        f.cloud_detail = Vec4::ZERO;
        f.cloud_light = Vec4::ZERO;
        f.cloud_motion = Vec4::ZERO;
        f.cloud_ctrl = [0; 4];
        f.cloud_shadow_u = Vec4::ZERO;
        f.cloud_shadow_v = Vec4::ZERO;
        let mut rc = ResolvedClouds::resolve(env, weather);
        rc.active = false;
        rc.shadow_active = false;
        rc.sky_coupled = false;
        rc.cirrus_active = false;
        rc
    }
    pub(crate) fn record_shared(
        &self,
        e: &mut w::CommandEncoder,
        programs: &CloudPrograms,
        f: &Frame,
        dome: &Dome,
        timer: Option<&Timer>,
    ) {
        if let (Some(sys), Some(p)) = (self.inner.as_deref(), programs.get_or_init()) {
            sys.record_shared(e, p, f, dome, timer);
        }
    }
    pub(crate) fn report(
        &self,
        f: &Frame,
        targets: &CloudTargets,
        dome: &Dome,
        timer: Option<&Timer>,
    ) -> Value {
        if let Some(sys) = &self.inner {
            sys.report(f, targets.inner.as_deref(), dome, timer)
        } else {
            json!({
                "active": false,
                "allocated": false,
                "skyCoupled": false,
                "disabled": true,
                "bytes": 0,
            })
        }
    }
}

/// Per-view cloud raymarch history targets (`None` handle falls back to 1x1 stand-in textures).
pub(crate) struct CloudTargets {
    inner: Option<Box<dyn CloudTargetsHandle>>,
    fallback_hist: Option<[Image; 2]>,
    fallback_meta: Option<[Image; 2]>,
}

impl CloudTargets {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        d: &Device,
        programs: &CloudPrograms,
        system: &CloudSystem,
        dome: &Dome,
        uniform: &Buffer,
        sampler: &Sampler,
        tile: &Sampler,
        width: u32,
        height: u32,
        depth: &Image,
    ) -> Self {
        if let (Some(host), Some(sys)) = (cloud_host(), system.inner.as_deref()) {
            let p = if sys.is_allocated() {
                programs.get_or_init()
            } else {
                None
            };
            Self {
                inner: Some(host.create_targets(
                    d, p, sys, dome, uniform, sampler, tile, width, height, depth,
                )),
                fallback_hist: None,
                fallback_meta: None,
            }
        } else {
            Self {
                inner: None,
                fallback_hist: Some([
                    Image::storage(d, "cloud hist stand-in A", 1, 1, HDR),
                    Image::storage(d, "cloud hist stand-in B", 1, 1, HDR),
                ]),
                fallback_meta: Some([
                    Image::storage(d, "cloud meta stand-in A", 1, 1, TextureFormat::Rgba8Unorm),
                    Image::storage(d, "cloud meta stand-in B", 1, 1, TextureFormat::Rgba8Unorm),
                ]),
            }
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.inner.as_ref().is_some_and(|t| t.active())
    }
    pub(crate) fn bytes(&self) -> usize {
        self.inner.as_ref().map_or(0, |t| t.bytes())
    }
    pub(crate) fn hist_image(&self, i: usize) -> &Image {
        if let Some(t) = &self.inner {
            t.hist_image(i)
        } else {
            &self.fallback_hist.as_ref().expect("fallback cloud hist")[i]
        }
    }
    pub(crate) fn meta_image(&self, i: usize) -> &Image {
        if let Some(t) = &self.inner {
            t.meta_image(i)
        } else {
            &self.fallback_meta.as_ref().expect("fallback cloud meta")[i]
        }
    }
    pub(crate) fn hist_view(&self, i: usize) -> &TextureView {
        if let Some(t) = &self.inner {
            t.hist_view(i)
        } else {
            &self.fallback_hist.as_ref().expect("fallback cloud hist")[i].view
        }
    }
    pub(crate) fn meta_view(&self, i: usize) -> &TextureView {
        if let Some(t) = &self.inner {
            t.meta_view(i)
        } else {
            &self.fallback_meta.as_ref().expect("fallback cloud meta")[i].view
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebind(
        &mut self,
        d: &Device,
        programs: &CloudPrograms,
        system: &CloudSystem,
        dome: &Dome,
        uniform: &Buffer,
        sampler: &Sampler,
        tile: &Sampler,
        width: u32,
        height: u32,
        depth: &Image,
    ) {
        let (Some(t), Some(sys), Some(p)) = (
            self.inner.as_mut(),
            system.inner.as_deref(),
            programs.get_or_init(),
        ) else {
            return;
        };
        t.rebind(d, p, sys, dome, uniform, sampler, tile, width, height, depth);
    }
    pub(crate) fn record(
        &self,
        e: &mut w::CommandEncoder,
        programs: &CloudPrograms,
        i: usize,
        timer: Option<&Timer>,
    ) {
        if let (Some(t), Some(p)) = (self.inner.as_deref(), programs.get_or_init()) {
            t.record(e, p, i, timer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::shader_source;
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    #[test]
    fn cloud_extinction_shaders_validate_and_wire_helpers() {
        let screen = shader_source::link(&shader_source::image_formation(), false);
        assert!(screen.contains("fn cloud_layer_to("));
        assert!(screen.contains("fn cloud_transmittance("));
        assert!(screen.contains("cloud_layer_to(cl,cl_s.log_depth,f.eye.xyz,ray,near_along(ray),d,solid,veil_d)"));
        let screen_mod = naga::front::wgsl::parse_str(&screen)
            .unwrap_or_else(|e| panic!("screen\n{}", e.emit_to_string(&screen)));
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&screen_mod)
            .unwrap_or_else(|e| panic!("screen validate\n{e:?}"));

        let gas = shader_source::link(include_str!("shaders/gas.wgsl"), true);
        assert!(gas.contains("fn cloud_transmittance("));
        assert!(gas.contains("cloud_transmittance(f.eye.xyz,p,distance_to_gas)"));
        assert!(gas.contains("cloud_transmittance(f.eye.xyz,f.eye.xyz+ray*first_gas,first_gas)"));
        let gas_mod = naga::front::wgsl::parse_str(&gas)
            .unwrap_or_else(|e| panic!("gas\n{}", e.emit_to_string(&gas)));
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&gas_mod)
            .unwrap_or_else(|e| panic!("gas validate\n{e:?}"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cloud_extinction_gpu_before_inside_beyond_and_motion() {
        use bytemuck::{Pod, Zeroable};

        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct Probe {
            origin: [f32; 4],   // xyz = origin, w = near_t
            target: [f32; 4],   // xyz = target_p, w = effect_d
            cloud: [f32; 4],    // cloud rgb + transmittance a
            meta: [f32; 4],     // x = log_cloud_d, y = scene_d, z = solid (1/0), w = hidden
        }

        let Some((device, queue)) = crate::test_card::device() else {
            return;
        };

        // Link the ACTUAL shared `global.wgsl` helpers (`cloud_transmittance` and
        // `cloud_layer_to`) into a headless compute probe so the GPU evaluates the
        // exact WGSL executed by `screen.wgsl`, `gas.wgsl`, and `particles.wgsl`.
        let probe_wgsl = shader_source::link(
            r#"
struct CloudProbe {
    eye_near: vec4f,
    dest_eff: vec4f,
    cl_in: vec4f,
    info: vec4f,
}
struct CloudProbeOut {
    layer_out: vec4f,
    comp_out: vec4f,
}
@group(1) @binding(0) var<storage, read> cloud_probes: array<CloudProbe>;
@group(1) @binding(1) var<storage, read_write> cloud_out: array<CloudProbeOut>;
@compute @workgroup_size(1)
fn eval_cloud_extinction(@builtin(global_invocation_id) gid: vec3u) {
    let idx = gid.x;
    if idx >= arrayLength(&cloud_probes) { return; }
    let pr = cloud_probes[idx];
    let delta = pr.dest_eff.xyz - pr.eye_near.xyz;
    let dist = length(delta);
    let ray = delta / max(dist, 1e-5);
    let tr = cloud_transmittance(pr.eye_near.xyz, pr.dest_eff.xyz, dist);
    let cl_v = cloud_layer_to(
        pr.cl_in,
        pr.info.x,
        pr.eye_near.xyz,
        ray,
        pr.eye_near.w,
        pr.info.y,
        pr.info.z > 0.5,
        pr.dest_eff.w
    );
    let bright = vec3f(10.0, 2.0, 0.5);
    let hidden = sat(pr.info.w);
    let bg_c = bright * pr.cl_in.a + pr.cl_in.rgb;
    let veil_c = mix(bg_c, bright * cl_v.a + cl_v.rgb, hidden);
    cloud_out[idx] = CloudProbeOut(cl_v, vec4f(veil_c, tr));
}
"#,
            false,
        );
        let parsed = naga::front::wgsl::parse_str(&probe_wgsl)
            .unwrap_or_else(|e| panic!("probe parse\n{}", e.emit_to_string(&probe_wgsl)));
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&parsed)
            .unwrap_or_else(|e| panic!("probe validate\n{e:?}"));

        let module = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("er259 cloud extinction probe"),
            source: w::ShaderSource::Wgsl(probe_wgsl.into()),
        });
        let pipeline = device.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("er259 cloud extinction pipeline"),
            layout: None,
            module: &module,
            entry_point: Some("eval_cloud_extinction"),
            compilation_options: Default::default(),
            cache: None,
        });

        let run_probes = |frame: &Frame, probes: &[Probe]| -> Vec<([f32; 4], [f32; 4])> {
            let f_buf = crate::gpu::upload(&device, "frame", w::BufferUsages::UNIFORM, &[*frame]);
            let in_buf = crate::gpu::upload(&device, "probes", w::BufferUsages::STORAGE, probes);
            let out_bytes = probes.len() * 32;
            let out_buf = crate::gpu::empty(
                &device,
                "out",
                w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC,
                out_bytes,
            );
            let read_buf = crate::gpu::empty(
                &device,
                "readback",
                w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
                out_bytes,
            );
            let bg0 = device.create_bind_group(&w::BindGroupDescriptor {
                label: Some("er259 bg0"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[w::BindGroupEntry {
                    binding: 0,
                    resource: f_buf.as_entire_binding(),
                }],
            });
            let bg1 = device.create_bind_group(&w::BindGroupDescriptor {
                label: Some("er259 bg1"),
                layout: &pipeline.get_bind_group_layout(1),
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: in_buf.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: out_buf.as_entire_binding(),
                    },
                ],
            });
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bg0, &[]);
                pass.set_bind_group(1, &bg1, &[]);
                pass.dispatch_workgroups(probes.len() as u32, 1, 1);
            }
            enc.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, out_bytes as u64);
            queue.submit(Some(enc.finish()));
            read_buf.map_async(w::MapMode::Read, .., |r| r.unwrap());
            device.poll(w::PollType::wait_indefinitely()).unwrap();
            let view = read_buf.get_mapped_range(..).unwrap();
            let words: &[[f32; 8]] = bytemuck::cast_slice(&view);
            let res = words
                .iter()
                .map(|w| ([w[0], w[1], w[2], w[3]], [w[4], w[5], w[6], w[7]]))
                .collect();
            drop(view);
            read_buf.unmap();
            res
        };

        let make_frame = |active: bool, base_alt: f32, cirrus: f32| -> Frame {
            let mut f = Frame::default();
            f.cloud_shell = Vec4::new(6_371_000.0, base_alt, 1200.0, 8500.0);
            f.cloud_shape = Vec4::new(0.92, 0.35, 1.4, 0.0);
            f.cloud_detail = Vec4::new(0.5, 0.4, 0.3, cirrus);
            f.cloud_ctrl = [u32::from(active), 0, 7, u32::from(cirrus > 0.0001) << 2];
            f
        };

        let eye = Vec3::new(0.0, 1400.0, 0.0);
        let city = Vec3::new(0.0, 10.0, -800.0);
        let to_city = city - eye;
        let scene_d = to_city.length();
        let ray = to_city / scene_d;
        let cl = [0.72f32, 0.74, 0.78, 0.01];
        let log_d = (1.0f32 + 420.0).log2();

        // 1. Clouds OFF: zero regression.
        let off_probe = Probe {
            origin: [eye.x, eye.y, eye.z, 0.1],
            target: [city.x, city.y, city.z, scene_d * 0.95],
            cloud: [0.0, 0.0, 0.0, 1.0],
            meta: [0.0, scene_d, 1.0, 0.9],
        };
        let off_out = run_probes(&make_frame(false, 570.0, 0.0), &[off_probe]);
        assert_eq!(off_out[0].1[3], 1.0, "clouds off must have exact transmittance 1.0");
        assert_eq!(off_out[0].0, [0.0, 0.0, 0.0, 1.0]);

        // 2. 570 m overcast viewed from 1,400 m: before, inside (41 motion steps), beyond,
        //    plus ground camera looking below deck and upward from ground.
        let mut probes = Vec::new();
        let before_t = (1400.0 - 1320.0) / (-ray.y);
        let before_p = eye + ray * before_t;
        probes.push(Probe {
            origin: [eye.x, eye.y, eye.z, 0.1],
            target: [before_p.x, before_p.y, before_p.z, before_t],
            cloud: cl,
            meta: [log_d, scene_d, 1.0, 0.9],
        });
        for i in 0..=40 {
            let alt = 1260.0 - (i as f32 / 40.0) * 720.0;
            let dist = (1400.0 - alt) / (-ray.y);
            let pt = eye + ray * dist;
            probes.push(Probe {
                origin: [eye.x, eye.y, eye.z, 0.1],
                target: [pt.x, pt.y, pt.z, dist],
                cloud: cl,
                meta: [log_d, scene_d, 1.0, 0.9],
            });
        }
        // Beyond deck (city street / ground perimeter effect at 95% of opaque distance).
        probes.push(Probe {
            origin: [eye.x, eye.y, eye.z, 0.1],
            target: [city.x, city.y, city.z, scene_d * 0.95],
            cloud: cl,
            meta: [log_d, scene_d, 1.0, 0.9],
        });
        // Ground camera looking at an effect below the 570 m overcast.
        probes.push(Probe {
            origin: [0.0, 10.0, 0.0, 0.1],
            target: [0.0, 300.0, -200.0, Vec3::new(0.0, 290.0, -200.0).length()],
            cloud: cl,
            meta: [log_d, 3000.0, 1.0, 0.9],
        });

        let out = run_probes(&make_frame(true, 570.0, 0.0), &probes);

        // Before cloud deck: zero extinction, foreground veil matches full unoccluded brightness.
        let (cl_before, comp_before) = out[0];
        assert!((comp_before[3] - 1.0).abs() < 1e-6, "before deck transmittance={}", comp_before[3]);
        assert!((cl_before[3] - 1.0).abs() < 1e-6 && cl_before[0].abs() < 1e-6);
        let want_fg_r = 10.0 * (cl[3] * 0.1 + 1.0 * 0.9) + cl[0] * 0.1;
        assert!((comp_before[0] - want_fg_r).abs() < 1e-3, "before veil should stay fully visible");

        // Inside cloud deck: monotonic smooth extinction without popping.
        let (mut prev_t, mut prev_v) = (1.0f32, 1.0f32);
        let (mut max_step_t, mut max_step_v) = (0.0f32, 0.0f32);
        for &(layer, comp) in &out[1..=41] {
            let tr = comp[3];
            assert!(tr <= prev_t + 1e-5, "cloud_transmittance must be monotonic: {tr} > {prev_t}");
            assert!(layer[3] <= prev_v + 1e-5, "cloud_layer_to.a must be monotonic: {} > {prev_v}", layer[3]);
            max_step_t = max_step_t.max(prev_t - tr);
            max_step_v = max_step_v.max(prev_v - layer[3]);
            prev_t = tr;
            prev_v = layer[3];
        }
        let mid_t = out[1 + 12].1[3];
        let mid_v = out[1 + 12].0[3];
        assert!(mid_t > 0.02 && mid_t < 0.98, "interior transmittance should be partial: {mid_t}");
        assert!(mid_v > 0.02 && mid_v < 0.98, "interior cloud_layer_to.a should be partial: {mid_v}");
        assert!(max_step_t < 0.15, "transmittance step too steep in motion: {max_step_t}");
        assert!(max_step_v < 0.25, "cloud_layer_to step too steep in motion: {max_step_v}");

        // Beyond cloud deck: gas/particles extinguish (< 5%), transparent veil matches opaque streets.
        let (cl_beyond, comp_beyond) = out[42];
        assert!(comp_beyond[3] < 0.05, "ground plume behind 570 m overcast must extinguish: {}", comp_beyond[3]);
        assert!((cl_beyond[3] - cl[3]).abs() < 1e-4 && (cl_beyond[0] - cl[0]).abs() < 1e-4);
        let opaque_r = 10.0 * cl[3] + cl[0];
        assert!(
            (comp_beyond[0] - opaque_r).abs() < 1e-3,
            "beyond-cloud veil ({}) must match opaque street behind cloud ({opaque_r})",
            comp_beyond[0]
        );

        // Ground camera below deck sees zero cloud extinction.
        assert!((out[43].1[3] - 1.0).abs() < 1e-6);

        // 3. Raised ceiling (1,680 m) keeps 1,400 m survey view completely clear.
        let high_out = run_probes(&make_frame(true, 1680.0, 0.0), &[probes[42]]);
        assert!((high_out[0].1[3] - 1.0).abs() < 1e-6);
        assert!((high_out[0].0[3] - 1.0).abs() < 1e-6);

        // 4. Upper cirrus layer + cumulus hole separation.
        let up_ray = Vec3::new(0.0, 0.8, -0.6).normalize();
        let cirrus_d = (8500.0 - 1400.0) / up_ray.y;
        let cirrus_log = (1.0f32 + cirrus_d).log2();
        let pre_p = eye + up_ray * 4000.0;
        let post_p = eye + up_ray * 12000.0;
        let cir_probes = [
            Probe {
                origin: [eye.x, eye.y, eye.z, 0.1],
                target: [pre_p.x, pre_p.y, pre_p.z, 4000.0],
                cloud: [0.5, 0.5, 0.55, 0.6],
                meta: [cirrus_log, 20000.0, 0.0, 0.9],
            },
            Probe {
                origin: [eye.x, eye.y, eye.z, 0.1],
                target: [post_p.x, post_p.y, post_p.z, 12000.0],
                cloud: [0.5, 0.5, 0.55, 0.6],
                meta: [cirrus_log, 20000.0, 0.0, 0.9],
            },
        ];
        let cir_out = run_probes(&make_frame(true, 570.0, 0.65), &cir_probes);
        assert!((cir_out[0].1[3] - 1.0).abs() < 1e-6, "before cirrus should stay unextinguished");
        assert!(cir_out[0].0[3] > 0.99, "cloud_layer_to before cirrus should stay ~1.0");
        assert!(cir_out[1].1[3] < 0.92, "beyond cirrus should extinguish: {}", cir_out[1].1[3]);
        assert!((cir_out[1].0[3] - 0.6).abs() < 1e-3, "cloud_layer_to beyond cirrus should match cloud alpha");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cloud_programs_precompile_is_idempotent_and_prewarm_skips_clear_skies() {
        let Some((device, queue)) = crate::test_card::device() else {
            return;
        };
        let programs = CloudPrograms::new(&device, false);
        assert!(programs.precompile());
        assert!(programs.ready());
        assert!(programs.precompile());

        let mut system = CloudSystem::new(&device, &queue, Tier::Compact);
        let project = world::fixtures::example();
        let mut env = project.game.environment.clone();
        env.clouds = 0.0;
        env.atmosphere = None;
        let uniform = crate::gpu::empty(
            &device,
            "cloud prewarm test uniform",
            w::BufferUsages::UNIFORM,
            std::mem::size_of::<Frame>(),
        );
        let mut dome = Dome::new(&device, &project.game, true);
        let tile = device.create_sampler(&crate::gpu::tile_sampler());
        assert!(
            !system.prewarm_for_env(&device, &queue, &programs, &env, &uniform, &mut dome, &tile),
            "clear sky must not allocate cloud LUTs during prewarm"
        );
        assert!(!system.is_allocated());
    }
}
