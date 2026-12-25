//! Planet-scale volumetric clouds: deterministic GPU 3D/2D noise LUTs,
//! sun-aligned volumetric cloud shadow map, cloud-coupled procedural sky dome,
//! and half-resolution depth-aware temporally reprojected raymarching.
//!
//! Clear-sky and authored-panorama scenes stay dormant (zero dispatch cost and
//! minimal 1x1 stand-in bindings) until volumetric clouds become active.

use ::render::{
    clouds::{
        CloudHost, CloudPipelinesHandle, CloudSystemHandle, CloudTargetsHandle,
        RESOLVE_TIMING_PAIR, SHADOW_TIMING_PAIR, TRACE_TIMING_PAIR,
    },
    dome::Dome,
    gpu::{HDR, Image, buf, cs, dispatch, dispatch_3d, group, sample, shader, tex, upload},
    lighting::Frame,
    tier::Tier,
    timing::Timer,
};
use glam::{Vec3, Vec4, vec4};
use serde_json::{Value, json};
use std::any::Any;
use wgpu::{
    self as w, BindGroup, Buffer, ComputePipeline, Device, Queue, Sampler, TextureFormat,
    TextureView,
};
use world::climate::{ResolvedClouds, Weather};

/// Raw WGSL source for planet-scale volumetric clouds.
pub const CLOUDS_WGSL: &str = world::wgsl!("../shaders/clouds.wgsl");

/// Compiled-in `pe-atmosphere` volumetric cloud backend registered with core `render`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AtmosphereCloudHost;

impl CloudHost for AtmosphereCloudHost {
    fn create_pipelines(&self, device: &Device) -> Box<dyn CloudPipelinesHandle> {
        Box::new(CloudPipelines::new(device))
    }

    fn create_system(&self, device: &Device, queue: &Queue, tier: Tier) -> Box<dyn CloudSystemHandle> {
        Box::new(CloudSystem::new(device, queue, tier))
    }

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
    ) -> Box<dyn CloudTargetsHandle> {
        let p = programs.map(|p| {
            p.as_any()
                .downcast_ref::<CloudPipelines>()
                .expect("pe-atmosphere CloudPipelines")
        });
        let sys = system
            .as_any()
            .downcast_ref::<CloudSystem>()
            .expect("pe-atmosphere CloudSystem");
        Box::new(CloudTargets::new(
            device, p, sys, dome, uniform, sampler, tile, width, height, depth,
        ))
    }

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
    ) -> ResolvedClouds {
        CloudSystem::setup_frame(
            frame,
            env,
            weather,
            focus,
            sun_dir,
            frame_index,
            offline,
            shadow_res,
        )
    }
}

/// Compute pipelines compiled from `shaders/clouds.wgsl`.
pub struct CloudPipelines {
    pub bake_shape: ComputePipeline,
    pub bake_detail: ComputePipeline,
    pub bake_weather: ComputePipeline,
    pub shadow: ComputePipeline,
    pub sky: ComputePipeline,
    pub trace: ComputePipeline,
    pub resolve: ComputePipeline,
    pub diagnostic: ComputePipeline,
}

impl CloudPipelines {
    pub fn new(d: &Device) -> Self {
        let module = shader(d, "volumetric clouds", CLOUDS_WGSL, false);
        Self {
            bake_shape: cs(d, &module, "cloud_bake_shape"),
            bake_detail: cs(d, &module, "cloud_bake_detail"),
            bake_weather: cs(d, &module, "cloud_bake_weather"),
            shadow: cs(d, &module, "cloud_shadow_bake"),
            sky: cs(d, &module, "cloud_sky_bake"),
            trace: cs(d, &module, "cloud_trace"),
            resolve: cs(d, &module, "cloud_resolve"),
            diagnostic: cs(d, &module, "cloud_diagnostic"),
        }
    }
}

impl CloudPipelinesHandle for CloudPipelines {
    fn diagnostic(&self) -> &ComputePipeline {
        &self.diagnostic
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Compute texel-snapped sun-aligned orthographic projection rows mapping any
/// world position `p` into `[0, 1]^2` shadow-map UVs along `sun_dir`.
pub fn shadow_projection(
    focus: Vec3,
    base_world_y: f32,
    sun_dir: Vec3,
    reach: f32,
    res: u32,
) -> (Vec4, Vec4) {
    let l = sun_dir.normalize_or(Vec3::Y);
    let up = if l.y.abs() > 0.96 { Vec3::Z } else { Vec3::Y };
    let r = up.cross(l).normalize_or(Vec3::X);
    let u = l.cross(r).normalize_or(Vec3::Z);
    let span = (reach * 2.0).max(256.0);
    let inv_span = 1.0 / span;
    let texel = span / res.max(1) as f32;
    let raw_center = Vec3::new(focus.x, base_world_y, focus.z);
    // Snap center to shadow-texel increments along R and U to prevent shadow swimming.
    let cr = (raw_center.dot(r) / texel).round() * texel;
    let cu = (raw_center.dot(u) / texel).round() * texel;
    let row_u = (r * inv_span).extend(0.5 - cr * inv_span);
    let row_v = (u * inv_span).extend(0.5 - cu * inv_span);
    (row_u, row_v)
}

fn tex_3d(d: &Device, label: &'static str, size: u32) -> (w::Texture, TextureView, usize) {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size: w::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D3,
        format: TextureFormat::Rgba8Unorm,
        usage: w::TextureUsages::STORAGE_BINDING
            | w::TextureUsages::TEXTURE_BINDING
            | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    let bytes = (size * size * size * 4) as usize;
    (texture, view, bytes)
}

fn tex_2d_unorm(d: &Device, label: &'static str, size: u32) -> (w::Texture, TextureView, usize) {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size: w::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: w::TextureUsages::STORAGE_BINDING
            | w::TextureUsages::TEXTURE_BINDING
            | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    let bytes = (size * size * 4) as usize;
    (texture, view, bytes)
}

fn storage_hdr_rw(d: &Device, label: &'static str, width: u32, height: u32) -> Image {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size: w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: HDR,
        usage: w::TextureUsages::TEXTURE_BINDING
            | w::TextureUsages::STORAGE_BINDING
            | w::TextureUsages::COPY_SRC
            | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    Image {
        texture,
        view,
        bytes: (width * height * 8) as usize,
        name: label,
        width,
        height,
    }
}

fn white_shadow_standin(d: &Device, q: &Queue) -> Image {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some("cloud shadow stand-in"),
        size: w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: HDR,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    // IEEE-754 binary16 constants for 1.0 (0x3C00) and 0.0 (0x0000).
    let one: u16 = 0x3C00;
    let zero: u16 = 0x0000;
    let pixel: [u16; 4] = [one, zero, zero, zero];
    q.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&pixel),
        w::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(1),
        },
        w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&Default::default());
    Image {
        texture,
        view,
        bytes: 8,
        name: "cloudShadow",
        width: 1,
        height: 1,
    }
}

/// Persistent planet-scale cloud LUTs and sun-aligned shadow map.
pub struct CloudSystem {
    tier: Tier,
    allocated: bool,
    sky_coupled: bool,
    baked_seed: Option<u32>,
    pub shape_size: u32,
    pub detail_size: u32,
    pub weather_size: u32,
    pub shadow_size: u32,
    _shape_tex: Option<w::Texture>,
    pub shape_view: TextureView,
    _detail_tex: Option<w::Texture>,
    pub detail_view: TextureView,
    _weather_tex: Option<w::Texture>,
    pub weather_view: TextureView,
    pub shadow_image: Image,
    shadow_bg: Option<BindGroup>,
    sky_bg: Option<BindGroup>,
    pub lut_bytes: usize,
    pub shadow_bytes: usize,
}

impl CloudSystem {
    pub fn new(d: &Device, q: &Queue, tier: Tier) -> Self {
        let (shape_size, detail_size, weather_size, shadow_size) = if tier.compact() {
            (64, 32, 128, 128)
        } else {
            (128, 32, 256, 256)
        };
        let (s_tex, shape_view, _) = tex_3d(d, "cloud shape stand-in", 1);
        let (d_tex, detail_view, _) = tex_3d(d, "cloud detail stand-in", 1);
        let (w_tex, weather_view, _) = tex_2d_unorm(d, "cloud weather stand-in", 1);
        let shadow_image = white_shadow_standin(d, q);
        Self {
            tier,
            allocated: false,
            sky_coupled: false,
            baked_seed: None,
            shape_size,
            detail_size,
            weather_size,
            shadow_size,
            _shape_tex: Some(s_tex),
            shape_view,
            _detail_tex: Some(d_tex),
            detail_view,
            _weather_tex: Some(w_tex),
            weather_view,
            shadow_image,
            shadow_bg: None,
            sky_bg: None,
            lut_bytes: 0,
            shadow_bytes: 0,
        }
    }

    pub fn is_allocated(&self) -> bool {
        self.allocated
    }

    pub fn sky_coupled(&self) -> bool {
        self.sky_coupled
    }

    /// Keep reflection sky bindings synchronized if clouds turn off dynamically.
    pub fn sync_sky_coupling(&mut self, sky_coupled: bool) -> bool {
        if self.sky_coupled == sky_coupled {
            return false;
        }
        self.sky_coupled = sky_coupled;
        true
    }

    pub fn shadow_view(&self) -> &TextureView {
        &self.shadow_image.view
    }

    pub fn bytes(&self) -> usize {
        self.lut_bytes + self.shadow_bytes
    }

    /// Lazily allocate and GPU-bake deterministic 3D/2D cloud LUTs and the
    /// sun-aligned cloud shadow map the first time clouds become active.
    /// Returns `true` when texture views changed and bind groups must refresh.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_active(
        &mut self,
        d: &Device,
        q: &Queue,
        p: &CloudPipelines,
        u: &Buffer,
        dome: &mut Dome,
        repeat: &Sampler,
        seed: u32,
        sky_coupled: bool,
    ) -> bool {
        let mut changed = false;
        if !self.allocated {
            let (st, sv, sb) = tex_3d(d, "cloud base shape 3D", self.shape_size);
            let (dt, dv, db) = tex_3d(d, "cloud detail curl 3D", self.detail_size);
            let (wt, wv, wb) = tex_2d_unorm(d, "cloud weather 2D", self.weather_size);
            let shadow = storage_hdr_rw(d, "cloudShadow", self.shadow_size, self.shadow_size);
            self._shape_tex = Some(st);
            self.shape_view = sv;
            self._detail_tex = Some(dt);
            self.detail_view = dv;
            self._weather_tex = Some(wt);
            self.weather_view = wv;
            self.shadow_bytes = shadow.bytes;
            self.shadow_image = shadow;
            self.lut_bytes = sb + db + wb;
            self.allocated = true;

            // Deterministic one-shot GPU bake of 3D shape, 3D detail+curl, and 2D weather LUTs.
            let params_shape = upload(
                d,
                "cloud bake shape",
                w::BufferUsages::UNIFORM,
                &[seed, 0u32, self.shape_size, 0u32],
            );
            let params_detail = upload(
                d,
                "cloud bake detail",
                w::BufferUsages::UNIFORM,
                &[seed, 1u32, self.detail_size, 0u32],
            );
            let params_weather = upload(
                d,
                "cloud bake weather",
                w::BufferUsages::UNIFORM,
                &[seed, 2u32, self.weather_size, 0u32],
            );
            let bg_shape = group(
                d,
                &p.bake_shape,
                &[tex(12, &self.shape_view), buf(14, &params_shape)],
            );
            let bg_detail = group(
                d,
                &p.bake_detail,
                &[tex(12, &self.detail_view), buf(14, &params_detail)],
            );
            let bg_weather = group(
                d,
                &p.bake_weather,
                &[tex(13, &self.weather_view), buf(14, &params_weather)],
            );
            let mut cmd = d.create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some("bake cloud noise LUTs"),
            });
            dispatch_3d(
                &mut cmd,
                "cloud base shape LUT",
                &p.bake_shape,
                &bg_shape,
                self.shape_size.div_ceil(4),
                self.shape_size.div_ceil(4),
                self.shape_size.div_ceil(4),
                None,
            );
            dispatch_3d(
                &mut cmd,
                "cloud detail curl LUT",
                &p.bake_detail,
                &bg_detail,
                self.detail_size.div_ceil(4),
                self.detail_size.div_ceil(4),
                self.detail_size.div_ceil(4),
                None,
            );
            dispatch(
                &mut cmd,
                "cloud weather LUT",
                &p.bake_weather,
                &bg_weather,
                self.weather_size.div_ceil(8),
                self.weather_size.div_ceil(8),
                None,
            );
            q.submit([cmd.finish()]);
            self.baked_seed = Some(seed);
            self.shadow_bg = Some(group(
                d,
                &p.shadow,
                &[
                    buf(0, u),
                    tex(1, &self.shape_view),
                    tex(2, &self.detail_view),
                    tex(3, &self.weather_view),
                    sample(23, repeat),
                    tex(10, &self.shadow_image.view),
                ],
            ));
            changed = true;
        } else if self.baked_seed != Some(seed) {
            let params_weather = upload(
                d,
                "cloud bake weather",
                w::BufferUsages::UNIFORM,
                &[seed, 2u32, self.weather_size, 0u32],
            );
            let bg_weather = group(
                d,
                &p.bake_weather,
                &[tex(13, &self.weather_view), buf(14, &params_weather)],
            );
            let mut cmd = d.create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some("rebake cloud weather LUT"),
            });
            dispatch(
                &mut cmd,
                "cloud weather LUT",
                &p.bake_weather,
                &bg_weather,
                self.weather_size.div_ceil(8),
                self.weather_size.div_ceil(8),
                None,
            );
            q.submit([cmd.finish()]);
            self.baked_seed = Some(seed);
        }

        if sky_coupled && dome.ensure_cloud_sky(d, self.tier.compact()) {
            changed = true;
        }
        if self.sky_coupled != sky_coupled {
            self.sky_coupled = sky_coupled;
            changed = true;
        }
        if sky_coupled && (changed || self.sky_bg.is_none()) {
            self.rebind_sky(d, p, u, dome, repeat);
        }
        changed
    }

    pub fn rebind_sky(
        &mut self,
        d: &Device,
        p: &CloudPipelines,
        u: &Buffer,
        dome: &Dome,
        repeat: &Sampler,
    ) {
        if !self.allocated {
            return;
        }
        self.shadow_bg = Some(group(
            d,
            &p.shadow,
            &[
                buf(0, u),
                tex(1, &self.shape_view),
                tex(2, &self.detail_view),
                tex(3, &self.weather_view),
                sample(23, repeat),
                tex(10, &self.shadow_image.view),
            ],
        ));
        if let Some(cloud_sky_view) = dome.cloud_sky_storage_view() {
            self.sky_bg = Some(group(
                d,
                &p.sky,
                &[
                    buf(0, u),
                    tex(1, &self.shape_view),
                    tex(2, &self.detail_view),
                    tex(3, &self.weather_view),
                    tex(22, dome.clear_view()),
                    sample(23, repeat),
                    tex(10, cloud_sky_view),
                ],
            ));
        } else {
            self.sky_bg = None;
        }
    }

    /// Populate all volumetric cloud uniform fields on `Frame`.
    #[allow(clippy::too_many_arguments)]
    pub fn setup_frame(
        f: &mut Frame,
        env: &world::Environment,
        weather: &Weather,
        focus: Vec3,
        sun_dir: Vec3,
        frame_index: u32,
        offline: bool,
        shadow_res: u32,
    ) -> ResolvedClouds {
        let rc = ResolvedClouds::resolve(env, weather);
        let sea_level = rc.sea_level + f.origin.y;
        let base_world_y = sea_level + rc.base_altitude;
        let cirrus_world_y = sea_level + rc.cirrus_altitude;
        let temporal = rc.active && !offline && f.settings[2] == 0;
        let flags = (u32::from(temporal))
            | (u32::from(rc.sky_coupled) << 1)
            | (u32::from(rc.cirrus_active) << 2);
        f.cloud_shell = vec4(rc.planet_radius, base_world_y, rc.thickness, cirrus_world_y);
        f.cloud_shape = vec4(rc.coverage, rc.cloud_type, rc.density, rc.anvil);
        f.cloud_detail = vec4(rc.detail, rc.erosion, rc.curl, rc.cirrus);
        f.cloud_light = vec4(
            rc.multi_scatter,
            rc.silver_lining,
            rc.shadows.strength,
            rc.shadows.reach,
        );
        f.cloud_motion = vec4(
            rc.wind[0],
            rc.wind[1],
            rc.evolution,
            (frame_index & 0xFFFF) as f32,
        );
        f.cloud_ctrl = [
            u32::from(rc.active),
            u32::from(rc.shadow_active),
            rc.seed,
            flags,
        ];
        if rc.shadow_active {
            let (u_row, v_row) =
                shadow_projection(focus, base_world_y, sun_dir, rc.shadows.reach, shadow_res);
            f.cloud_shadow_u = u_row;
            f.cloud_shadow_v = v_row;
        } else {
            f.cloud_shadow_u = Vec4::ZERO;
            f.cloud_shadow_v = Vec4::ZERO;
        }
        rc
    }

    /// Record the shared per-frame cloud shadow map and cloud-coupled sky dome
    /// passes (executed once per frame on view 0 before GI probe updates).
    pub fn record_shared(
        &self,
        e: &mut w::CommandEncoder,
        p: &CloudPipelines,
        f: &Frame,
        dome: &Dome,
        timer: Option<&Timer>,
    ) {
        if !self.allocated || f.cloud_ctrl[0] == 0 {
            return;
        }
        let run_shadow = f.cloud_ctrl[1] != 0 && self.shadow_bg.is_some();
        let run_sky = (f.cloud_ctrl[3] & 2) != 0 && self.sky_bg.is_some();
        if !run_shadow && !run_sky {
            return;
        }
        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
            label: Some("volumetric cloud shadows and sky dome"),
            timestamp_writes: timer.map(|c| c.compute(Timer::lighting_pair(SHADOW_TIMING_PAIR))),
        });
        if run_shadow {
            pass.set_pipeline(&p.shadow);
            pass.set_bind_group(0, self.shadow_bg.as_ref().unwrap(), &[]);
            pass.dispatch_workgroups(
                self.shadow_size.div_ceil(8),
                self.shadow_size.div_ceil(8),
                1,
            );
        }
        if run_sky {
            let [dw, dh] = dome.cloud_sky_dims();
            pass.set_pipeline(&p.sky);
            pass.set_bind_group(0, self.sky_bg.as_ref().unwrap(), &[]);
            pass.dispatch_workgroups(dw.div_ceil(8), dh.div_ceil(8), 1);
        }
    }

    pub fn report(
        &self,
        f: &Frame,
        targets: Option<&CloudTargets>,
        dome: &Dome,
        timer: Option<&Timer>,
    ) -> Value {
        let active = f.cloud_ctrl[0] != 0;
        let temporal = active && (f.cloud_ctrl[3] & 1) != 0;
        let shadow_active = f.cloud_ctrl[1] != 0;
        let sky_coupled = (f.cloud_ctrl[3] & 2) != 0;
        let shadow_ms = timer
            .filter(|_| active)
            .and_then(|c| c.lighting(SHADOW_TIMING_PAIR));
        let trace_ms = timer
            .filter(|_| active)
            .and_then(|c| c.lighting(TRACE_TIMING_PAIR));
        let resolve_ms = timer
            .filter(|_| active)
            .and_then(|c| c.lighting(RESOLVE_TIMING_PAIR));
        let timing = match (shadow_ms, trace_ms, resolve_ms) {
            (_, Some((frame, tr)), Some((_, res))) => {
                let sh = shadow_ms.map_or(0.0, |(_, v)| v);
                json!({
                    "frame": frame,
                    "gpuMs": sh + tr + res,
                    "shadowAndSkyMs": sh,
                    "raymarchMs": tr,
                    "resolveMs": res,
                    "source": "timestamp-query"
                })
            }
            _ => json!({
                "gpuMs": null,
                "reason": if active {
                    "No completed device timestamp or below resolution"
                } else {
                    "Volumetric clouds inactive (zero-cost clear-sky fast path)"
                }
            }),
        };
        let target_bytes = targets.map_or(0, |t| t.bytes);
        let resolution = targets
            .filter(|t| t.active)
            .map_or([0, 0], |t| [t.width, t.height]);
        let total_bytes = self.bytes() + target_bytes + dome.cloud_sky_bytes();
        json!({
            "active": active,
            "temporal": temporal,
            "shadowActive": shadow_active,
            "skyCoupled": sky_coupled,
            "resolution": resolution,
            "shadowMapSize": if self.allocated { [self.shadow_size, self.shadow_size] } else { [0, 0] },
            "skyDomeSize": if sky_coupled { dome.cloud_sky_dims() } else { [0, 0] },
            "lutShapeSize": if self.allocated { self.shape_size } else { 0 },
            "bytes": total_bytes,
            "lutBytes": self.lut_bytes,
            "shadowBytes": self.shadow_bytes,
            "targetBytes": target_bytes,
            "skyDomeBytes": dome.cloud_sky_bytes(),
            "coverage": f.cloud_shape.x,
            "cirrus": f.cloud_detail.w,
            "timing": timing,
        })
    }
}

impl CloudSystemHandle for CloudSystem {
    fn shadow_size(&self) -> u32 {
        self.shadow_size
    }

    fn shadow_image(&self) -> &Image {
        &self.shadow_image
    }

    fn is_allocated(&self) -> bool {
        self.allocated
    }

    fn sky_coupled(&self) -> bool {
        self.sky_coupled
    }

    fn sync_sky_coupling(&mut self, sky_coupled: bool) -> bool {
        CloudSystem::sync_sky_coupling(self, sky_coupled)
    }

    fn shadow_view(&self) -> &TextureView {
        CloudSystem::shadow_view(self)
    }

    fn bytes(&self) -> usize {
        CloudSystem::bytes(self)
    }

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
    ) -> bool {
        let p = programs
            .as_any()
            .downcast_ref::<CloudPipelines>()
            .expect("pe-atmosphere CloudPipelines");
        CloudSystem::ensure_active(self, device, queue, p, uniform, dome, tile, seed, sky_coupled)
    }

    fn record_shared(
        &self,
        encoder: &mut w::CommandEncoder,
        programs: &dyn CloudPipelinesHandle,
        frame: &Frame,
        dome: &Dome,
        timer: Option<&Timer>,
    ) {
        let p = programs
            .as_any()
            .downcast_ref::<CloudPipelines>()
            .expect("pe-atmosphere CloudPipelines");
        CloudSystem::record_shared(self, encoder, p, frame, dome, timer);
    }

    fn report(
        &self,
        frame: &Frame,
        targets: Option<&dyn CloudTargetsHandle>,
        dome: &Dome,
        timer: Option<&Timer>,
    ) -> Value {
        let targets = targets.and_then(|t| t.as_any().downcast_ref::<CloudTargets>());
        CloudSystem::report(self, frame, targets, dome, timer)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Per-view half-resolution cloud raymarch and ping-pong temporal targets.
pub struct CloudTargets {
    pub active: bool,
    pub width: u32,
    pub height: u32,
    pub raw: Image,
    pub raw_meta: Image,
    pub hist: [Image; 2],
    pub meta: [Image; 2],
    trace_bg: Option<[BindGroup; 2]>,
    resolve_bg: Option<[BindGroup; 2]>,
    pub bytes: usize,
}

impl CloudTargets {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        d: &Device,
        p: Option<&CloudPipelines>,
        clouds: &CloudSystem,
        dome: &Dome,
        u: &Buffer,
        clamp_sampler: &Sampler,
        repeat_sampler: &Sampler,
        full_w: u32,
        full_h: u32,
        depth: &Image,
    ) -> Self {
        let active = clouds.is_allocated() && p.is_some();
        let (width, height) = if active {
            (full_w.div_ceil(2).max(1), full_h.div_ceil(2).max(1))
        } else {
            (1, 1)
        };
        let raw = storage_hdr_rw(d, "cloudRaw", width, height);
        let raw_meta = storage_hdr_rw(d, "cloudRawMeta", width, height);
        let hist = [
            storage_hdr_rw(d, "cloudHistoryA", width, height),
            storage_hdr_rw(d, "cloudHistoryB", width, height),
        ];
        let meta = [
            storage_hdr_rw(d, "cloudMetaA", width, height),
            storage_hdr_rw(d, "cloudMetaB", width, height),
        ];
        let bytes = if active {
            raw.bytes
                + raw_meta.bytes
                + hist[0].bytes
                + hist[1].bytes
                + meta[0].bytes
                + meta[1].bytes
        } else {
            0
        };
        let (trace_bg, resolve_bg) = if let Some(p) = p.filter(|_| active) {
            let trace = std::array::from_fn(|i| {
                group(
                    d,
                    &p.trace,
                    &[
                        buf(0, u),
                        tex(1, &clouds.shape_view),
                        tex(2, &clouds.detail_view),
                        tex(3, &clouds.weather_view),
                        sample(4, clamp_sampler),
                        tex(5, &depth.view),
                        tex(9, &meta[1 - i].view),
                        tex(10, &raw.view),
                        tex(11, &raw_meta.view),
                        tex(22, dome.clear_view()),
                        sample(23, repeat_sampler),
                    ],
                )
            });
            let resolve = std::array::from_fn(|i| {
                group(
                    d,
                    &p.resolve,
                    &[
                        buf(0, u),
                        sample(4, clamp_sampler),
                        tex(5, &depth.view),
                        tex(6, &raw.view),
                        tex(7, &raw_meta.view),
                        tex(8, &hist[1 - i].view),
                        tex(9, &meta[1 - i].view),
                        tex(10, &hist[i].view),
                        tex(11, &meta[i].view),
                    ],
                )
            });
            (Some(trace), Some(resolve))
        } else {
            (None, None)
        };
        Self {
            active,
            width,
            height,
            raw,
            raw_meta,
            hist,
            meta,
            trace_bg,
            resolve_bg,
            bytes,
        }
    }

    pub fn hist_view(&self, i: usize) -> &TextureView {
        &self.hist[i].view
    }

    pub fn meta_view(&self, i: usize) -> &TextureView {
        &self.meta[i].view
    }

    /// Rebind per-view cloud passes when steady resources change, preserving
    /// temporal history unless cloud allocation state changed.
    #[allow(clippy::too_many_arguments)]
    pub fn rebind(
        &mut self,
        d: &Device,
        p: &CloudPipelines,
        clouds: &CloudSystem,
        dome: &Dome,
        u: &Buffer,
        clamp_sampler: &Sampler,
        repeat_sampler: &Sampler,
        full_w: u32,
        full_h: u32,
        depth: &Image,
    ) {
        if self.active != clouds.is_allocated() {
            *self = Self::new(
                d,
                Some(p),
                clouds,
                dome,
                u,
                clamp_sampler,
                repeat_sampler,
                full_w,
                full_h,
                depth,
            );
            return;
        }
        if !self.active {
            return;
        }
        self.trace_bg = Some(std::array::from_fn(|i| {
            group(
                d,
                &p.trace,
                &[
                    buf(0, u),
                    tex(1, &clouds.shape_view),
                    tex(2, &clouds.detail_view),
                    tex(3, &clouds.weather_view),
                    sample(4, clamp_sampler),
                    tex(5, &depth.view),
                    tex(9, &self.meta[1 - i].view),
                    tex(10, &self.raw.view),
                    tex(11, &self.raw_meta.view),
                    tex(22, dome.clear_view()),
                    sample(23, repeat_sampler),
                ],
            )
        }));
        self.resolve_bg = Some(std::array::from_fn(|i| {
            group(
                d,
                &p.resolve,
                &[
                    buf(0, u),
                    sample(4, clamp_sampler),
                    tex(5, &depth.view),
                    tex(6, &self.raw.view),
                    tex(7, &self.raw_meta.view),
                    tex(8, &self.hist[1 - i].view),
                    tex(9, &self.meta[1 - i].view),
                    tex(10, &self.hist[i].view),
                    tex(11, &self.meta[i].view),
                ],
            )
        }));
    }

    pub fn record(
        &self,
        e: &mut w::CommandEncoder,
        p: &CloudPipelines,
        i: usize,
        timer: Option<&Timer>,
    ) {
        if !self.active {
            return;
        }
        let (Some(trace_bg), Some(resolve_bg)) = (&self.trace_bg, &self.resolve_bg) else {
            return;
        };
        let (gx, gy) = (self.width.div_ceil(8), self.height.div_ceil(8));
        // Keep trace and resolve in separate compute passes so Metal/Vulkan
        // synchronize storage writes to `raw`/`raw_meta` before sampled reads.
        dispatch(
            e,
            "volumetric clouds raymarch",
            &p.trace,
            &trace_bg[i],
            gx,
            gy,
            timer.map(|c| c.compute(Timer::lighting_pair(TRACE_TIMING_PAIR))),
        );
        dispatch(
            e,
            "volumetric clouds resolve",
            &p.resolve,
            &resolve_bg[i],
            gx,
            gy,
            timer.map(|c| c.compute(Timer::lighting_pair(RESOLVE_TIMING_PAIR))),
        );
    }
}

impl CloudTargetsHandle for CloudTargets {
    fn active(&self) -> bool {
        self.active
    }

    fn bytes(&self) -> usize {
        self.bytes
    }

    fn hist_image(&self, i: usize) -> &Image {
        &self.hist[i]
    }

    fn meta_image(&self, i: usize) -> &Image {
        &self.meta[i]
    }

    fn hist_view(&self, i: usize) -> &TextureView {
        CloudTargets::hist_view(self, i)
    }

    fn meta_view(&self, i: usize) -> &TextureView {
        CloudTargets::meta_view(self, i)
    }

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
    ) {
        let p = programs
            .as_any()
            .downcast_ref::<CloudPipelines>()
            .expect("pe-atmosphere CloudPipelines");
        let sys = system
            .as_any()
            .downcast_ref::<CloudSystem>()
            .expect("pe-atmosphere CloudSystem");
        CloudTargets::rebind(
            self, device, p, sys, dome, uniform, sampler, tile, width, height, depth,
        );
    }

    fn record(
        &self,
        encoder: &mut w::CommandEncoder,
        programs: &dyn CloudPipelinesHandle,
        i: usize,
        timer: Option<&Timer>,
    ) {
        let p = programs
            .as_any()
            .downcast_ref::<CloudPipelines>()
            .expect("pe-atmosphere CloudPipelines");
        CloudTargets::record(self, encoder, p, i, timer);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn shadow_projection_is_orthonormal_and_sun_invariant() {
        let sun = Vec3::new(-0.55, 0.65, -0.52).normalize();
        let focus = Vec3::new(123.4, 20.0, -456.7);
        let (u, v) = shadow_projection(focus, 1500.0, sun, 2400.0, 256);
        let p0 = Vec3::new(focus.x, 1500.0, focus.z);
        let uv0 = [p0.extend(1.0).dot(u), p0.extend(1.0).dot(v)];
        // Center stays within 1 texel of (0.5, 0.5) after texel snapping.
        assert!((uv0[0] - 0.5).abs() <= 1.0 / 256.0 + 1e-4);
        assert!((uv0[1] - 0.5).abs() <= 1.0 / 256.0 + 1e-4);
        // Moving along the sun ray leaves the projected UV unchanged!
        for k in [-1500.0, 0.0, 800.0, 3200.0] {
            let pk = p0 + sun * k;
            let uvk = [pk.extend(1.0).dot(u), pk.extend(1.0).dot(v)];
            assert!((uvk[0] - uv0[0]).abs() < 1e-4, "{uvk:?} vs {uv0:?}");
            assert!((uvk[1] - uv0[1]).abs() < 1e-4, "{uvk:?} vs {uv0:?}");
        }
    }

    #[test]
    fn register_render_registers_volumetric_cloud_host() {
        crate::register_render();
        assert!(::render::clouds::host_registered());
    }

    #[test]
    fn clouds_wgsl_validates_and_fits_binding_budget() {
        let src = ::render::gpu::shader_source::link(CLOUDS_WGSL, false);
        let module = naga::front::wgsl::parse_str(&src)
            .unwrap_or_else(|e| panic!("clouds.wgsl parse error:\n{}", e.emit_to_string(&src)));
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::CUBE_ARRAY_TEXTURES,
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("clouds.wgsl validation error:\n{}", e.emit_to_string(&src)));

        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).unwrap();

        let entry_names: BTreeSet<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for expected in [
            "cloud_bake_shape",
            "cloud_bake_detail",
            "cloud_bake_weather",
            "cloud_shadow_bake",
            "cloud_sky_bake",
            "cloud_trace",
            "cloud_resolve",
            "cloud_diagnostic",
        ] {
            assert!(
                entry_names.contains(expected),
                "missing expected clouds.wgsl entry point {expected}"
            );
        }

        for (index, entry) in module.entry_points.iter().enumerate() {
            let reads = info.get_entry_point(index);
            let mut sampled = 0usize;
            let mut samplers = 0usize;
            let mut storage = 0usize;
            let mut storage_textures = 0usize;
            let mut uniforms = 0usize;
            let mut largest_uniform = 0u32;

            for (h, g) in module.global_variables.iter() {
                if g.binding.is_none() || reads[h].is_empty() {
                    continue;
                }
                match (&module.types[g.ty].inner, g.space) {
                    (
                        naga::TypeInner::Image {
                            class: naga::ImageClass::Storage { .. },
                            ..
                        },
                        _,
                    ) => storage_textures += 1,
                    (naga::TypeInner::Image { .. }, _) => sampled += 1,
                    (naga::TypeInner::Sampler { .. }, _) => samplers += 1,
                    (_, naga::AddressSpace::Uniform) => {
                        uniforms += 1;
                        largest_uniform = largest_uniform.max(layouter[g.ty].size);
                    }
                    (_, naga::AddressSpace::Storage { .. }) => storage += 1,
                    _ => {}
                }
            }

            let name = format!("clouds/{}:{:?}", entry.name, entry.stage);
            assert!(sampled <= 8, "{name}: sampled={sampled} > 8");
            assert_eq!(storage, 0, "{name}: storage={storage} != 0");
            assert!(
                storage_textures <= 2,
                "{name}: storage_textures={storage_textures} > 2"
            );
            assert!(samplers <= 16, "{name}: samplers={samplers} > 16");
            assert!(uniforms <= 12, "{name}: uniforms={uniforms} > 12");
            assert!(
                largest_uniform < 65536 * 3 / 4,
                "{name}: largest_uniform={largest_uniform} >= 49152"
            );
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "clouds_tests.rs"]
mod clouds_tests;
