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
        Self {
            inner: cloud_host().map(|h| h.create_pipelines(d)),
        }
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
    pub(crate) fn get_or_init(&self) -> Option<&dyn CloudPipelinesHandle> {
        if !self.has_host {
            return None;
        }
        self.made
            .get_or_init(|| {
                #[cfg(not(target_arch = "wasm32"))]
                return crate::pipeline_batch::together(&self.device, || CloudPipelines::new(&self.device));
                #[cfg(target_arch = "wasm32")]
                CloudPipelines::new(&self.device)
            })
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
