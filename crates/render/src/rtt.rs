//! Secondary 3D cameras rendered into a shared up-to-16-layer 2D texture array
//! (`@group(0) @binding(52)` + `@binding(53)`) for picture-in-picture scopes,
//! security cameras, and in-world monitors.
//!
//! Non-RTT scenes allocate 0 bytes and keep 0 extra shader bindings. When a
//! scene defines `RenderTarget` entities, `RttAtlas` allocates the shared
//! `Rgba16Float` mipmapped array and each `RttSlot` allocates lightweight
//! per-slot render targets lazily on first activation — skipping the 3D
//! volumetric froxel grid (analytic `integrate_air` runs instead), bloom,
//! DoF, motion blur, and tile/cluster feedback readbacks.
use super::far_field::Arrivals;
use super::*;
use std::collections::BTreeMap;

/// Static configuration extracted from a scene entity's `RenderTarget` component.
#[derive(Clone, Debug)]
pub(super) struct RttSpec {
    pub id: String,
    pub slot: usize,
    pub default_eye: [f32; 3],
    pub target: [f32; 3],
    pub fov: f32,
    pub roll: f32,
    pub near_meters: Option<f32>,
    pub far_meters: Option<f32>,
    pub size: [u32; 2],
    pub active: bool,
    pub every: u32,
    pub mode: world::RttMode,
    pub exposure: f32,
    pub taa: bool,
    pub hide_tags: Vec<u32>,
}

impl RttSpec {
    pub(super) fn default_state(&self) -> world::RenderTargetState {
        world::RenderTargetState {
            eye: self.default_eye,
            target: self.target,
            fov: self.fov,
            roll: self.roll,
            near_meters: self.near_meters,
            far_meters: self.far_meters,
            active: self.active,
            cut: false,
            exposure: self.exposure,
            every: self.every,
            refresh_serial: 0,
        }
    }

    pub(super) fn slot_dims(&self, atlas_edge: u32) -> [u32; 2] {
        let cap = atlas_edge.max(64);
        let clamp = |v: u32| v.clamp(64, cap).next_multiple_of(2).min(cap);
        [clamp(self.size[0]), clamp(self.size[1])]
    }
}

pub(super) fn has_render_targets(project: &world::Project) -> bool {
    project
        .scene
        .entities
        .iter()
        .any(|e| e.components.render_target.is_some())
}

pub(super) fn extract_specs(project: &world::Project) -> Vec<RttSpec> {
    let tags: BTreeMap<&str, u32> = project
        .scene
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.as_str(), 2000 + i as u32))
        .collect();
    project
        .scene
        .entities
        .iter()
        .filter_map(|e| {
            let rt = e.components.render_target.as_ref()?;
            Some((e, rt))
        })
        .take(world::MAX_RENDER_TARGETS)
        .enumerate()
        .map(|(slot, (e, rt))| {
            let mut hide_tags = Vec::with_capacity(rt.hide.len());
            for id in &rt.hide {
                if let Some(&tag) = tags.get(id.as_str())
                    && tag != 0
                    && !hide_tags.contains(&tag)
                {
                    hide_tags.push(tag);
                }
            }
            RttSpec {
                id: e.id.clone(),
                slot,
                default_eye: project.position(e),
                target: rt.target,
                fov: rt.fov,
                roll: rt.roll,
                near_meters: rt.near_meters,
                far_meters: rt.far_meters,
                size: rt.size,
                active: rt.active,
                every: rt.every,
                mode: rt.mode,
                exposure: rt.exposure,
                taa: rt.taa,
                hide_tags,
            }
        })
        .collect()
}

/// Shared mipmapped `Rgba16Float` texture array (up to `world::MAX_RENDER_TARGETS`
/// = 16 layers, up to 2048px edge) bound at `@group(0) @binding(52)` and sampled
/// with `@binding(53)` on forward passes.
pub(super) struct RttAtlas {
    pub specs: Vec<RttSpec>,
    pub atlas_edge: u32,
    pub mip_levels: u32,
    image: Option<Image>,
    sampler: Option<w::Sampler>,
    layer_mip0: Vec<w::TextureView>,
    layer_mips: Vec<Vec<(w::TextureView, BindGroup)>>,
    pub bytes: usize,
}

impl RttAtlas {
    pub(super) fn new(
        d: &Device,
        p: &Programs,
        project: &world::Project,
        compact: bool,
        keep_binding: bool,
    ) -> Self {
        Self::with(d, p, extract_specs(project), compact, keep_binding)
    }
    /// Give the pipelines that read it something to bind, in a world without
    /// such cameras.
    pub(super) fn allocate(&mut self, d: &Device, p: &Programs, compact: bool) {
        if self.image.is_none() {
            *self = Self::with(d, p, std::mem::take(&mut self.specs), compact, true);
        }
    }
    fn with(d: &Device, p: &Programs, specs: Vec<RttSpec>, compact: bool, keep_binding: bool) -> Self {
        if specs.is_empty() && !keep_binding {
            return Self {
                specs,
                atlas_edge: 0,
                mip_levels: 0,
                image: None,
                sampler: None,
                layer_mip0: vec![],
                layer_mips: vec![],
                bytes: 0,
            };
        }
        let layers = (specs.len() as u32).clamp(1, world::MAX_RENDER_TARGETS as u32);
        let (atlas_edge, mip_levels) = if specs.is_empty() {
            (1, 1)
        } else {
            let max_dim = d.limits().max_texture_dimension_2d;
            let cap = if compact { 512 } else { max_dim }.min(max_dim).max(64);
            let requested = specs
                .iter()
                .flat_map(|s| s.size)
                .max()
                .unwrap_or(512);
            let edge = requested
                .clamp(64, cap)
                .checked_next_power_of_two()
                .unwrap_or(cap)
                .min(cap);
            let mips = edge.ilog2().saturating_sub(4).max(5).min(edge.ilog2() + 1);
            (edge, mips)
        };
        let bytes: usize = (layers as usize).saturating_mul(
            (0..mip_levels)
                .map(|k| {
                    let side = (atlas_edge >> k).max(1) as usize;
                    side.saturating_mul(side).saturating_mul(8)
                })
                .fold(0usize, usize::saturating_add),
        );
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt targets"),
            size: w::Extent3d {
                width: atlas_edge,
                height: atlas_edge,
                depth_or_array_layers: layers,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: HDR,
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::COPY_DST
                | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            label: Some("rtt linear mip clamp"),
            address_mode_u: w::AddressMode::ClampToEdge,
            address_mode_v: w::AddressMode::ClampToEdge,
            address_mode_w: w::AddressMode::ClampToEdge,
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            mipmap_filter: w::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let layer_view = |layer: u32, mip: u32| {
            texture.create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::D2),
                base_mip_level: mip,
                mip_level_count: Some(1),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let mut layer_mip0 = Vec::with_capacity(layers as usize);
        let mut layer_mips = Vec::with_capacity(layers as usize);
        for layer in 0..layers {
            layer_mip0.push(layer_view(layer, 0));
            let chain = (1..mip_levels)
                .map(|mip| {
                    let src = layer_view(layer, mip - 1);
                    let dst = layer_view(layer, mip);
                    let bg = group(d, &p.scene_mip, &[tex(1, &src), sample(4, &p.sampler)]);
                    (dst, bg)
                })
                .collect();
            layer_mips.push(chain);
        }
        let image = Image {
            name: "rtt targets",
            width: atlas_edge,
            height: atlas_edge,
            bytes,
            view,
            texture,
        };
        Self {
            specs,
            atlas_edge,
            mip_levels,
            image: Some(image),
            sampler: Some(sampler),
            layer_mip0,
            layer_mips,
            bytes,
        }
    }

    pub(super) fn has_targets(&self) -> bool {
        !self.specs.is_empty()
    }

    pub(super) fn is_allocated(&self) -> bool {
        self.image.is_some() && !self.specs.is_empty()
    }

    pub(super) fn image(&self) -> Option<&Image> {
        self.image.as_ref().filter(|_| !self.specs.is_empty())
    }

    pub(super) fn view(&self) -> &w::TextureView {
        &self
            .image
            .as_ref()
            .expect("RTT atlas view requested when unallocated")
            .view
    }

    pub(super) fn sampler(&self) -> &w::Sampler {
        self.sampler
            .as_ref()
            .expect("RTT sampler requested when unallocated")
    }

    pub(super) fn layer_mip0(&self, slot: usize) -> &w::TextureView {
        &self.layer_mip0[slot]
    }

    pub(super) fn layer_mips(&self, slot: usize) -> &[(w::TextureView, BindGroup)] {
        &self.layer_mips[slot]
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Lightweight per-slot offscreen render targets allocated lazily on first
/// activation of an RTT camera.
pub(super) struct RttSlot {
    pub dims: [u32; 2],
    pub taa_enabled: bool,
    pub signal_key: opaque::Demand,
    pub signals: opaque::Maps,
    pub skin: Option<BindGroup>,
    pub scene: Image,
    pub scene_levels: Vec<(w::TextureView, BindGroup)>,
    pub refract: Option<BindGroup>,
    pub custom_refract: BTreeMap<u32, BindGroup>,
    pub veil: Image,
    pub veiled: std::cell::Cell<bool>,
    pub custom_gbuf: Option<crate::custom_gbuf::CustomGbufTargets>,
    pub custom_generation: u64,
    pub color: Image,
    pub motion: Image,
    pub depth: Image,
    pub hiz: Image,
    pub wide: Image,
    pub reduce: BindGroup,
    pub select: scene_order::Selection,
    pub pyramid: BindGroup,
    pub contact: Image,
    pub contact_trace: Image,
    pub contact_pass: BindGroup,
    pub contact_filter: BindGroup,
    pub clouds: crate::clouds::CloudTargets,
    pub water: Image,
    /// `compose[frame][cloud_idx]`. The probe records no longer alternate with
    /// the frame, only the cloud history of each slot does (`history_idx`).
    pub compose: [[BindGroup; 2]; 2],
    pub indirect_fallback: Option<Image>,
    pub ssgi_dummy: Image,
    pub compose_indirect: BindGroup,
    pub dust: Option<ParticleGroups>,
    pub particles: Option<ParticleLayer>,
    pub history: Option<[Image; 2]>,
    pub taa: Option<[BindGroup; 2]>,
    pub blit_water: BindGroup,
    pub blit_taa: Option<[BindGroup; 2]>,
    pub frame: Frame,
    pub generation: u32,
    pub history_idx: usize,
    pub last_rendered_frame: Option<u32>,
    pub last_refresh_serial: u32,
    pub populated: bool,
    /// Set while the picture lacks what was still loading when it was drawn:
    /// what had arrived by then, and the time in milliseconds.
    pub early: Option<(u64, f64)>,
    pub stamp: BindGroup,
}

impl RttSlot {
    #[allow(clippy::too_many_arguments)]
    fn compose_matrix(
        d: &Device,
        p: &Programs,
        r: &Persistent,
        color: &Image,
        motion: &Image,
        depth: &Image,
        contact: &Image,
        clouds: &crate::clouds::CloudTargets,
    ) -> [[BindGroup; 2]; 2] {
        let u = &r.uniform;
        let sky_refl = r.dome.reflection_view(r.clouds.sky_coupled());
        std::array::from_fn(|_| {
            std::array::from_fn(|cloud| {
                group(
                    d,
                    &p.compose,
                    &[
                        buf(0, u),
                        tex(1, &color.view),
                        tex(2, &motion.view),
                        tex(3, &depth.view),
                        sample(4, &p.sampler),
                        tex(7, &contact.view),
                        tex(8, &r.shadow.view),
                        buf(26, &r.transport.buffers[0]),
                        tex(22, sky_refl),
                        sample(23, &p.tile),
                        buf(28, &r.transport.lights),
                        buf(29, &r.transport.cluster_words),
                        buf(13, &r.transport.acceleration),
                        tex(31, &r.medium.view),
                        tex(33, &r.local.image.view),
                        buf(44, &r.local.book),
                        tex(45, &r.local.profiles.view),
                        buf(46, &r.local.tables),
                        tex(47, r.clouds.shadow_view()),
                        tex(48, clouds.hist_view(cloud)),
                        tex(49, clouds.meta_view(cloud)),
                        sample(34, &p.shadow_filter),
                    ],
                )
            })
        })
    }

    pub(super) fn new(
        d: &Device,
        p: &Programs,
        r: &Persistent,
        stamp: BindGroup,
        dims: [u32; 2],
        taa_enabled: bool,
        last_picture: &w::TextureView,
    ) -> Self {
        let [w, h] = dims;
        let u = &r.uniform;
        let color = Image::new(d, "rtt opaque", w, h, HDR);
        let motion = Image::new(d, "rtt motion", w, h, HDR);
        let depth = Image::new(d, "rtt depth", w, h, DEPTH);
        let (scene, scene_levels) = Targets::scene_copy(d, p, 1, 1);
        let refract = Targets::refract_groups(d, p, &scene, &depth).0;
        let custom_refract = Targets::custom_refract_groups(d, p, &scene, &depth).0;
        let custom_generation = p.custom.generation();
        let hiz = Image::new(
            d,
            "rtt visibility depth",
            w.div_ceil(8).max(1),
            h.div_ceil(8).max(1),
            TextureFormat::R32Float,
        );
        let wide = Image::new(
            d,
            "rtt coarse visibility depth",
            w.div_ceil(64).max(1),
            h.div_ceil(64).max(1),
            TextureFormat::R32Float,
        );
        let reduce = group(d, &p.reduce, &[tex(5, &hiz.view), tex(7, &wide.view)]);
        let contact = Image::storage(
            d,
            "rtt contact",
            w.div_ceil(2).max(1),
            h.div_ceil(2).max(1),
            TextureFormat::R32Uint,
        );
        let contact_trace = Image::storage(
            d,
            "rtt contact trace",
            contact.width,
            contact.height,
            TextureFormat::R32Uint,
        );
        let water = Image::new(d, "rtt compose", w, h, HDR);
        let signals = p.signals.allocate(d, w, h);
        let skin = p
            .skin
            .as_ref()
            .zip(signals.scatter.as_ref())
            .map(|(filter, light)| crate::skin::bind(d, filter, u, &light.view, &depth.view));
        let select = p.select.bind(d, u, &r.world, &hiz.view);
        let pyramid = group(d, &p.pyramid, &[tex(6, &depth.view), tex(7, &hiz.view)]);
        let contact_pass = group(
            d,
            &p.contact_half,
            &[
                buf(0, u),
                tex(3, &depth.view),
                tex(8, &r.shadow.view),
                tex(9, &contact_trace.view),
                sample(34, &p.shadow_filter),
            ],
        );
        let contact_filter = group(
            d,
            &p.contact_filter,
            &[tex(7, &contact_trace.view), tex(9, &contact.view)],
        );
        let clouds = crate::clouds::CloudTargets::new(
            d,
            &p.clouds,
            &r.clouds,
            &r.dome,
            u,
            &p.sampler,
            &p.tile,
            w,
            h,
            &depth,
        );
        let compose = Self::compose_matrix(d, p, r, &color, &motion, &depth, &contact, &clouds);
        let indirect_fallback = signals
            .indirect
            .is_none()
            .then(|| Image::new(d, "rtt indirect fallback", 1, 1, TextureFormat::Rgba16Uint));
        let ssgi_dummy = Image::new(d, "rtt ssgi dummy", 1, 1, HDR);
        let indirect_view = &signals
            .indirect
            .as_ref()
            .or(indirect_fallback.as_ref())
            .expect("rtt indirect gbuf or fallback")
            .view;
        let veil = Targets::veil(d, 1, 1);
        let compose_indirect = Targets::compose_indirect_group(d, p, indirect_view, &ssgi_dummy, &veil);
        let dust = Targets::dust_group(d, p, r, &depth, &water, &veil);
        let blit_water = group(
            d,
            &p.rtt_blit,
            &[buf(0, u), tex(1, &water.view), sample(4, &p.sampler), tex(5, last_picture)],
        );
        let (history, taa, blit_taa) = if taa_enabled {
            let hist = [
                Image::new(d, "rtt history A", w, h, HDR),
                Image::new(d, "rtt history B", w, h, HDR),
            ];
            let taa_bg = std::array::from_fn(|i| {
                group(
                    d,
                    &p.temporal,
                    &[
                        buf(0, u),
                        tex(1, &water.view),
                        tex(2, &motion.view),
                        sample(4, &p.sampler),
                        tex(5, &hist[1 - i].view),
                    ],
                )
            });
            let blit_bg = std::array::from_fn(|i| {
                group(
                    d,
                    &p.rtt_blit,
                    &[buf(0, u), tex(1, &hist[i].view), sample(4, &p.sampler), tex(5, last_picture)],
                )
            });
            (Some(hist), Some(taa_bg), Some(blit_bg))
        } else {
            (None, None, None)
        };
        Self {
            dims,
            taa_enabled,
            signal_key: p.signals,
            signals,
            skin,
            scene,
            scene_levels,
            refract,
            custom_refract,
            veil,
            veiled: Default::default(),
            custom_gbuf: None,
            custom_generation,
            color,
            motion,
            depth,
            hiz,
            wide,
            reduce,
            select,
            pyramid,
            contact,
            contact_trace,
            contact_pass,
            contact_filter,
            clouds,
            water,
            compose,
            indirect_fallback,
            ssgi_dummy,
            compose_indirect,
            dust,
            particles: None,
            history,
            taa,
            blit_water,
            blit_taa,
            frame: Frame::default(),
            generation: 0,
            history_idx: 0,
            last_rendered_frame: None,
            last_refresh_serial: 0,
            populated: false,
            early: None,
            stamp,
        }
    }

    pub(super) fn ensure_veil(&mut self, d: &Device, p: &Programs, r: &Persistent) {
        if self.veil.width != self.color.width || self.veil.height != self.color.height {
            self.veil = Targets::veil(d, self.color.width, self.color.height);
            let indirect = self.signals.indirect.as_ref().or(self.indirect_fallback.as_ref());
            let indirect_view = &indirect.expect("rtt indirect gbuf or fallback").view;
            self.compose_indirect =
                Targets::compose_indirect_group(d, p, indirect_view, &self.ssgi_dummy, &self.veil);
            self.dust = Targets::dust_group(d, p, r, &self.depth, &self.water, &self.veil);
        }
    }

    pub(super) fn ensure_glass(&mut self, d: &Device, p: &Programs) {
        if self.scene.width != self.color.width || self.scene.height != self.color.height {
            (self.scene, self.scene_levels) =
                Targets::scene_copy(d, p, self.color.width, self.color.height);
            self.refract = Targets::refract_groups(d, p, &self.scene, &self.depth).0;
            self.custom_refract = Targets::custom_refract_groups(d, p, &self.scene, &self.depth).0;
            self.custom_generation = p.custom.generation();
        }
    }

    pub(super) fn ensure_custom_gbuf(&mut self, d: &Device, p: &Programs, r: &Persistent) {
        let size = (self.color.width, self.color.height);
        if self.custom_gbuf.as_ref().is_some_and(|c| c.size == size) {
            return;
        }
        self.custom_gbuf = Some(crate::custom_gbuf::CustomGbufTargets::new(
            d,
            size.0,
            size.1,
            |g0, g1| Targets::custom_resolve_groups(d, p, r, g0, g1),
            |_, _| vec![],
        ));
    }

    pub(super) fn rebind_steady(
        &mut self,
        d: &Device,
        p: &Programs,
        r: &Persistent,
        stamp: BindGroup,
    ) {
        let u = &r.uniform;
        self.clouds.rebind(
            d,
            &p.clouds,
            &r.clouds,
            &r.dome,
            u,
            &p.sampler,
            &p.tile,
            self.color.width,
            self.color.height,
            &self.depth,
        );
        self.compose = Self::compose_matrix(
            d,
            p,
            r,
            &self.color,
            &self.motion,
            &self.depth,
            &self.contact,
            &self.clouds,
        );
        let indirect_view = &self
            .signals
            .indirect
            .as_ref()
            .or(self.indirect_fallback.as_ref())
            .expect("rtt indirect gbuf or fallback")
            .view;
        self.compose_indirect = Targets::compose_indirect_group(d, p, indirect_view, &self.ssgi_dummy, &self.veil);
        self.dust = Targets::dust_group(d, p, r, &self.depth, &self.water, &self.veil);
        self.refract = Targets::refract_groups(d, p, &self.scene, &self.depth).0;
        self.custom_refract = Targets::custom_refract_groups(d, p, &self.scene, &self.depth).0;
        if let Some(cg) = &mut self.custom_gbuf {
            cg.rebuild_resolve_groups(
                |g0, g1| Targets::custom_resolve_groups(d, p, r, g0, g1),
                |_, _| vec![],
            );
        }
        self.custom_generation = p.custom.generation();
        self.select = p.select.bind(d, u, &r.world, &self.hiz.view);
        self.contact_pass = group(
            d,
            &p.contact_half,
            &[
                buf(0, u),
                tex(3, &self.depth.view),
                tex(8, &r.shadow.view),
                tex(9, &self.contact_trace.view),
                sample(34, &p.shadow_filter),
            ],
        );
        self.stamp = stamp;
    }

    pub(super) fn bytes(&self) -> usize {
        let base: usize = [
            &self.scene,
            &self.color,
            &self.motion,
            &self.depth,
            &self.hiz,
            &self.wide,
            &self.contact,
            &self.contact_trace,
            &self.water,
        ]
        .into_iter()
        .chain(self.signals.iter())
        .chain(self.history.iter().flatten())
        .chain(self.particles.iter().flat_map(|v| v.images()))
        .map(|i| i.bytes)
        .sum();
        base + self.clouds.bytes() + self.custom_gbuf.as_ref().map_or(0, |c| c.bytes)
    }
}

/// Whether an active RTT camera should re-render on `current_frame`.
pub(super) fn is_due(
    state: &world::RenderTargetState,
    populated: bool,
    last_rendered_frame: Option<u32>,
    last_refresh_serial: u32,
    current_frame: u32,
    global_cut: bool,
) -> bool {
    if !state.active {
        return false;
    }
    if !populated || state.cut || global_cut || state.refresh_serial != last_refresh_serial {
        return true;
    }
    let Some(last) = last_rendered_frame else {
        return true;
    };
    if state.every == 0 {
        return false;
    }
    current_frame.wrapping_sub(last) >= state.every
}

/// Milliseconds after which a picture drawn on demand takes in what has
/// arrived, although a streamed world goes on loading.
const LATEST: f64 = 2000.;

/// Whether a picture that a streamed world drew before it had loaded should be
/// drawn again: once everything is there, or after `LATEST`. A film or still
/// has everything before it draws.
fn is_early(early: Option<(u64, f64)>, arrivals: Arrivals, live: bool, now: f64) -> bool {
    early.is_some_and(|(what, at)| !live || what != arrivals.what && (!arrivals.more || now - at >= LATEST))
}

pub(super) fn rtt_optic(
    state: &world::RenderTargetState,
    width: f32,
    height: f32,
) -> Result<crate::lens::Optic, String> {
    let (near, far) = world::validate_clip_planes(state.near_meters, state.far_meters)?;
    let eye = Vec3::from_array(state.eye);
    let target = Vec3::from_array(state.target);
    let dir = (target - eye).normalize_or(Vec3::NEG_Z);
    let up = if dir.y.abs() > 0.99995 {
        Vec3::NEG_Z
    } else {
        Vec3::Y
    };
    let view = Mat4::from_rotation_z(-state.roll) * Mat4::look_to_rh(eye, dir, up);
    let fov = state.fov.clamp(5., 155.).to_radians();
    let proj = crate::lens::perspective_reverse_z(fov, width / height, near, far);
    let px = height / (2. * (fov * 0.5).tan());
    Ok(crate::lens::Optic {
        view,
        proj,
        px,
        near,
        far,
        directed: state.near_meters.is_some() || state.far_meters.is_some(),
    })
}

pub(super) struct RttPlan {
    pub slot: usize,
    pub state: world::RenderTargetState,
    pub dims: [u32; 2],
    pub optic: crate::lens::Optic,
    pub view: View,
    pub mode: world::RttMode,
    pub taa: bool,
    pub hide_tags: Vec<u32>,
}

impl RttPlan {
    pub(super) fn gpu_hide_tags(&self) -> [u32; 2] {
        [
            self.hide_tags.first().copied().unwrap_or(0),
            self.hide_tags.get(1).copied().unwrap_or(0),
        ]
    }
}

impl Renderer {
    pub(super) fn rtt_populated_mask(&self) -> u32 {
        let mut mask = 0u32;
        for (idx, slot) in self.rtt_slots.iter().enumerate() {
            if slot.as_ref().is_some_and(|s| s.populated) {
                mask |= 1u32 << idx;
            }
        }
        mask
    }

    pub(super) fn rtt_report(&self) -> Value {
        let atlas_bytes = self.steady.rtt.bytes();
        let slot_bytes: usize = self
            .rtt_slots
            .iter()
            .filter_map(|s| s.as_ref().map(|s| s.bytes()))
            .sum();
        let slots: Vec<Value> = self
            .steady
            .rtt
            .specs
            .iter()
            .map(|spec| {
                let slot = self.rtt_slots[spec.slot].as_ref();
                json!({
                    "id": spec.id,
                    "slot": spec.slot,
                    "mode": match spec.mode {
                        world::RttMode::Optical => "optical",
                        world::RttMode::Monitor => "monitor",
                    },
                    "size": slot.map(|s| s.dims).unwrap_or_else(|| spec.slot_dims(self.steady.rtt.atlas_edge)),
                    "allocated": slot.is_some(),
                    "populated": slot.is_some_and(|s| s.populated),
                    "loading": slot.is_some_and(|s| s.early.is_some()),
                    "generation": slot.map_or(0, |s| s.generation),
                    "taa": spec.taa,
                    "bytes": slot.map_or(0, |s| s.bytes()),
                })
            })
            .collect();
        json!({
            "enabled": self.program.rtt,
            "atlasEdge": self.steady.rtt.atlas_edge,
            "mipLevels": self.steady.rtt.mip_levels,
            "atlasBytes": atlas_bytes,
            "slotBytes": slot_bytes,
            "populatedMask": self.rtt_populated_mask(),
            "slots": slots,
        })
    }

    /// A picture that shows everything that has come to rest is not early any
    /// more. What arrives later, as the player walks on, leaves it as it is.
    pub(super) fn rtt_settle(&mut self) {
        let arrivals = self.cells.arrivals;
        for slot in self.rtt_slots.iter_mut().flatten() {
            slot.early = slot.early.filter(|(what, _)| arrivals.more || *what != arrivals.what);
        }
    }

    /// Resolve active RTT cameras that are due to render on this frame.
    pub(super) fn plan_rtt(
        &self,
        game: &Game,
        camera: &Camera,
        alpha: f32,
        global_cut: bool,
    ) -> Result<Vec<RttPlan>, String> {
        if !self.program.rtt || !self.steady.rtt.is_allocated() || matches!(camera.debug, 4 | 12) {
            return Ok(vec![]);
        }
        for (id, st) in &camera.render_targets {
            st.validate()
                .map_err(|e| format!("renderTargets.{id}: {e}"))?;
        }
        let host_targets = game.monitors(alpha);
        let atlas_edge = self.steady.rtt.atlas_edge;
        let mut due = Vec::new();
        let now = crate::timestamp();
        for spec in &self.steady.rtt.specs {
            let state = camera
                .render_targets
                .get(&spec.id)
                .cloned()
                .or_else(|| host_targets.get(&spec.id).cloned())
                .unwrap_or_else(|| spec.default_state());
            let slot = self.rtt_slots[spec.slot].as_ref();
            let populated = slot.is_some_and(|s| s.populated);
            let last_frame = slot.and_then(|s| s.last_rendered_frame);
            let last_serial = slot.map_or(0, |s| s.last_refresh_serial);
            let early = slot.and_then(|s| s.early);
            let wanted = is_due(
                &state,
                populated,
                last_frame,
                last_serial,
                self.frames,
                global_cut,
            );
            if !wanted && !(state.active && is_early(early, self.cells.arrivals, camera.live, now)) {
                continue;
            }
            let dims = spec.slot_dims(atlas_edge);
            let optic = rtt_optic(&state, dims[0] as f32, dims[1] as f32)?;
            let eye = Vec3::from_array(state.eye);
            let view = View {
                eye,
                clip: optic.proj * optic.view,
                px: optic.px,
                compact: self.compact,
            };
            due.push(RttPlan {
                slot: spec.slot,
                state,
                dims,
                optic,
                view,
                mode: spec.mode,
                taa: spec.taa,
                hide_tags: spec.hide_tags.clone(),
            });
        }
        Ok(due)
    }

    /// Ensure per-slot targets exist and match current dimensions, signals and steady bindings.
    pub(super) fn prepare_rtt_slots(
        &mut self,
        plans: &[RttPlan],
        refractive: bool,
        has_custom_gbuf: bool,
    ) {
        let stamp = self.bind.gi[0].clone();
        for plan in plans {
            let slot = &mut self.rtt_slots[plan.slot];
            let rebuild = slot.as_ref().is_none_or(|s| {
                s.dims != plan.dims
                    || s.taa_enabled != plan.taa
                    || s.signal_key != self.program.signals
            });
            if rebuild {
                *slot = Some(Box::new(RttSlot::new(
                    &self.device,
                    &self.program,
                    &self.steady,
                    stamp.clone(),
                    plan.dims,
                    plan.taa,
                    &self.steady.rtt.layer_mips(plan.slot)[0].0,
                )));
            } else if let Some(s) = slot.as_mut()
                && (s.stamp != stamp
                    || s.custom_generation != self.program.custom.generation()
                    || s.clouds.active() != self.steady.clouds.is_allocated())
            {
                s.rebind_steady(&self.device, &self.program, &self.steady, stamp.clone());
            }
            if self.steady.world.visuals.as_ref().is_some_and(|m| !m.transparent_draws_slice().is_empty())
                && let Some(s) = slot.as_mut()
            {
                s.ensure_veil(&self.device, &self.program, &self.steady);
            }
            if refractive
                && let Some(s) = slot.as_mut()
            {
                s.ensure_glass(&self.device, &self.program);
            }
            if has_custom_gbuf
                && let Some(s) = slot.as_mut()
            {
                s.ensure_custom_gbuf(&self.device, &self.program, &self.steady);
            }
        }
    }

    /// Render every due RTT camera into `self.steady.rtt` before display views run.
    /// Returns the updated populated bitmask (bits 0..15), with slots drawn now
    /// marked in bits 16..31.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_rtt_views(
        &mut self,
        game: &Game,
        camera: &Camera,
        posed: &world::State,
        plans: &[RttPlan],
        base_frame: &Frame,
        probe_idx: usize,
        alpha: f32,
        weather: Vec4,
        global_cut: bool,
        effects: bool,
        cluster_depth: bool,
        journal: &mut Journal,
    ) -> u32 {
        let mut populated_mask = self.rtt_populated_mask();
        for plan in plans {
            let mut slot = self.rtt_slots[plan.slot]
                .take()
                .expect("RTT slot must be prepared before rendering");
            let [w, h] = slot.dims;
            let (width, height) = (w as f32, h as f32);
            let last = crate::lens::settle(&slot.frame, base_frame.origin);
            let eye = Vec3::from_array(plan.state.eye);
            let focus = Vec3::from_array(plan.state.target);
            let delta = last.eye.truncate().distance(eye);
            let reset = global_cut || plan.state.cut || slot.generation == 0 || delta > 8.;
            if reset {
                slot.generation = 0;
            }
            let jitter = if plan.taa && camera.jitter {
                halton(slot.generation % 8 + 1) * vec2(2. / width, 2. / height)
            } else {
                Vec2::ZERO
            };
            let clip = tr(jitter.x, jitter.y, 0.) * plan.optic.proj * plan.optic.view;
            let (inv_clip, camera_dir) = crate::lens::inverse_clip_reverse_z(
                plan.optic.view,
                plan.optic.proj,
                jitter,
                eye,
                plan.optic.near,
                plan.optic.far,
            );
            let clip_changed = (last.clip_planes.x - plan.optic.near).abs() > 1e-6
                || (last.clip_planes.y - plan.optic.far).abs() > 1e-4;
            let mut f = *base_frame;
            f.optics = Vec4::ZERO;
            f.motion_ctrl = Vec4::W * settling(slot.generation,8);
            f.prev_eye = if reset {
                eye.extend(0.)
            } else {
                last.eye.truncate().extend(0.)
            };
            f.clip = clip;
            f.previous = if reset { clip } else { last.clip };
            crate::bends::carry(&mut f, &last, reset);
            f.inv_clip = inv_clip;
            f.eye = eye.extend(camera.seconds);
            f.view = focus.extend(if reset { camera.seconds } else { last.eye.w });
            f.screen = vec4(width, height, width, height);
            f.lens = vec4(plan.optic.px, jitter.x, jitter.y, 1.0);
            f.settings[1] = reset as u32;
            f.settings[2] = 0;
            f.aux = vec4(
                0.,
                (clip_changed || delta > 0.25 || focus.distance(last.view.truncate()) > 0.35) as u32
                    as f32,
                last.lens.y,
                last.lens.z,
            );
            f.clip_planes = vec4(
                plan.optic.near,
                plan.optic.far,
                plan.optic.near.recip(),
                plan.optic.far.recip(),
            );
            f.camera_dir = camera_dir.extend(plan.optic.directed as u32 as f32);
            // Skip 3D volumetric froxel grid in RTT slots: analytic `integrate_air` runs in compose.
            f.air_counts[2] = 0;
            f.air_counts[3] = 0;
            // `rtt_blit` reads `f.grade.y` as exposure and `f.display[0].w > 0.5` as Monitor mode.
            f.grade.y = plan.state.exposure;
            f.display[0].w = match plan.mode {
                world::RttMode::Optical => 0.0,
                world::RttMode::Monitor => 1.0,
            };
            let gpu_hide = plan.gpu_hide_tags();
            f.rtt = [
                (plan.slot + 1) as u32,
                populated_mask,
                gpu_hide[0],
                gpu_hide[1],
            ];
            {
                let r = &mut self.steady;
                let rtt_view = View {
                    eye,
                    clip,
                    px: plan.optic.px,
                    compact: self.compact,
                };
                r.fx.prepare(
                    &self.queue,
                    posed,
                    rtt_view,
                    camera.seconds,
                    alpha,
                    weather.x,
                    weather.z,
                    f.storm.x,
                    effects,
                    camera.film_run.is_none(),
                );
                if r.fx.airborne()
                    && slot.particles.is_none()
                    && let Some(history) = &slot.history
                {
                    let u = &r.uniform;
                    let layer = ParticleLayer::new(&self.device, &self.program, u, &slot.motion, history);
                    slot.particles = Some(layer);
                }
                r.world.rewind(&self.queue);
                // Pictures on screens in the scene keep a ray per pixel.
                f.occlusion_range.w = 0.;
                self.queue.write_buffer(&r.uniform, 0, bytemuck::bytes_of(&f));
            }
            if !self.native_plugins.is_empty() {
                self.prepare_native_plugins_for_frame(
                    game,
                    &f,
                    slot.dims,
                    camera.seconds,
                    0.0,
                    game.run.state.tick,
                    alpha,
                    false,
                    false,
                    false,
                    false,
                );
            }
            let saved_visual_hide = self
                .steady
                .world
                .visuals
                .as_mut()
                .map(|v| v.apply_rtt_hide_tags(&self.queue, &plan.hide_tags))
                .unwrap_or_default();
            let mut saved_scenery_hide = Vec::new();
            if plan.hide_tags.len() > 2 {
                let extra = &plan.hide_tags[2..];
                let stride = std::mem::size_of::<art::scene::Cluster>() as u64;
                let fine2_off = std::mem::offset_of!(art::scene::Cluster, fine) as u64 + 8;
                let buf_len = self.steady.world.clusters.size();
                for (idx, c) in self.steady.world.ranges.iter().enumerate() {
                    if extra.contains(&c.coarse[2]) && (c.fine[2] & art::scene::INSTANCE) == 0 {
                        let offset = idx as u64 * stride + fine2_off;
                        if offset + 4 <= buf_len {
                            let patched = c.fine[2] | art::scene::INSTANCE;
                            self.queue.write_buffer(
                                &self.steady.world.clusters,
                                offset,
                                bytemuck::bytes_of(&patched),
                            );
                            saved_scenery_hide.push((idx, c.fine[2]));
                        }
                    }
                }
            }
            let mut e = self
                .device
                .create_command_encoder(&w::CommandEncoderDescriptor {
                    label: Some("rtt view"),
                });
            self.record_rtt_slot(&mut e, &slot, &f, plan.slot, probe_idx, cluster_depth);
            self.queue.submit([e.finish()]);
            if !saved_visual_hide.is_empty()
                && let Some(vis) = self.steady.world.visuals.as_mut()
            {
                vis.restore_rtt_hide_tags(&self.queue, saved_visual_hide);
            }
            if !saved_scenery_hide.is_empty() {
                let stride = std::mem::size_of::<art::scene::Cluster>() as u64;
                let fine2_off = std::mem::offset_of!(art::scene::Cluster, fine) as u64 + 8;
                for (idx, orig) in saved_scenery_hide {
                    let offset = idx as u64 * stride + fine2_off;
                    self.queue.write_buffer(
                        &self.steady.world.clusters,
                        offset,
                        bytemuck::bytes_of(&orig),
                    );
                }
            }
            slot.frame = f;
            slot.generation = slot.generation.saturating_add(1);
            slot.history_idx = 1 - slot.history_idx;
            slot.last_rendered_frame = Some(self.frames);
            slot.last_refresh_serial = plan.state.refresh_serial;
            slot.populated = true;
            let arrivals = self.cells.arrivals;
            let streamed = game.run.stream_region().is_some();
            slot.early = (streamed && camera.live && arrivals.more).then(|| (arrivals.what, crate::timestamp()));
            populated_mask |= 0x0001_0001u32 << plan.slot;
            self.rtt_slots[plan.slot] = Some(slot);
            journal.add(Pass::Rtt(plan.slot));
        }
        populated_mask
    }

    fn record_rtt_slot(
        &mut self,
        e: &mut w::CommandEncoder,
        slot: &RttSlot,
        f: &Frame,
        slot_idx: usize,
        probe_idx: usize,
        cluster_depth: bool,
    ) {
        let p = &self.program;
        let r = &self.steady;
        let b = &self.bind;
        let geo = &r.world;
        let cut_view = crate::lens::MAX_VIEWS + slot_idx;
        let domains = geo.cuts().count();
        let depth_cut = cluster_depth && domains != 0;
        let has_custom_gbuf = slot.custom_gbuf.is_some()
            && geo.visuals.as_ref().is_some_and(|m| m.has_custom_gbuf_draws());
        let separate_depth = depth_cut || has_custom_gbuf;
        let cloud_idx = slot.history_idx;

        for (cut, _) in geo.cuts() {
            e.clear_buffer(&cut.feedback, 0, None);
            e.clear_buffer(&cut.sw_queue, 0, Some(16));
        }
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("rtt cull and refine"),
                timestamp_writes: None,
            });
            p.select.encode(&mut pass, &slot.select, geo.ranges.len() as u32);
            for (cut, source, joints) in geo.cuts_with_joints() {
                cut.encode(
                    &self.device,
                    &mut pass,
                    &r.uniform,
                    (&slot.hiz.view, &slot.wide.view),
                    source,
                    joints,
                    false,
                    cut_view,
                );
            }
        }
        let mut depth = z_attach_scene(&slot.depth.view);
        if separate_depth {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some(if depth_cut { "rtt cluster depth prepass" } else { "rtt depth prepass" }),
                timestamp_writes: None,
                color_attachments: &opaque::forward_attachments(
                    &slot.color,
                    &slot.motion,
                    &slot.signals,
                    false,
                    false,
                    false,
                )[..p.signals.formats().len()],
                depth_stencil_attachment: z_attach_scene(&slot.depth.view),
                ..Default::default()
            });
            self.record_coverage(&mut pass, false);
            drop(pass);
            if depth_cut {
                for (cut, _) in geo.cuts() {
                    e.clear_buffer(&cut.feedback, 0, None);
                    e.clear_buffer(&cut.sw_queue, 0, Some(16));
                }
                dispatch(
                    e,
                    "rtt depth pyramid",
                    &p.pyramid,
                    &slot.pyramid,
                    slot.hiz.width.div_ceil(8),
                    slot.hiz.height.div_ceil(8),
                    None,
                );
                dispatch(
                    e,
                    "rtt coarse depth pyramid",
                    &p.reduce,
                    &slot.reduce,
                    slot.wide.width.div_ceil(8),
                    slot.wide.height.div_ceil(8),
                    None,
                );
                let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                    label: Some("rtt current conservative depth"),
                    timestamp_writes: None,
                });
                for (cut, source, joints) in geo.cuts_with_joints() {
                    cut.encode(
                        &self.device,
                        &mut pass,
                        &r.uniform,
                        (&slot.hiz.view, &slot.wide.view),
                        source,
                        joints,
                        true,
                        cut_view,
                    );
                }
                drop(pass);
            }
            depth.as_mut().unwrap().depth_ops.as_mut().unwrap().load = w::LoadOp::Load;
        }
        if has_custom_gbuf
            && let Some(cg) = &slot.custom_gbuf
        {
            self.record_custom_gbuf(e, cg, &slot.depth.view);
        }
        let mut veil_drawn = false;
        {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("rtt sky and forward"),
                timestamp_writes: None,
                color_attachments: &opaque::forward_attachments(
                    &slot.color,
                    &slot.motion,
                    &slot.signals,
                    separate_depth,
                    f.shading[1] & 1 != 0,
                    true,
                )[..p.signals.formats().len()],
                depth_stencil_attachment: depth,
                ..Default::default()
            });
            if !separate_depth {
                self.record_coverage(&mut pass, false);
            }
            self.record_scenery(&mut pass, probe_idx);
            self.record_opaque_models(&mut pass, probe_idx);
            if has_custom_gbuf
                && let (Some(cg), Some(resolve_pipe)) =
                    (&slot.custom_gbuf, p.surface.custom_resolve_ready_pipe())
            {
                pass.set_pipeline(resolve_pipe);
                pass.set_bind_group(0, &cg.resolve_groups[probe_idx], &[]);
                pass.draw(0..3, 0..1);
            }
            self.cells.draw(&mut pass, &self.queue, f, self.sun_maps(r, p), &b.plugin_frame[probe_idx], self.ground_lamps());
            pass.set_pipeline(&p.sky);
            pass.set_bind_group(0, &b.sky, &[]);
            pass.draw(0..3, 0..1);
            if let Some(m) = geo.visuals.as_ref().filter(|_| p.visuals.is_some() && b.visuals.is_some()) {
                let through = !m.transparent_draws_slice().is_empty();
                let refract = through && self.quality.has(quality::REFRACTION) && m.refractive();
                let spread = p
                    .skin
                    .as_ref()
                    .zip(slot.skin.as_ref())
                    .filter(|_| f.shading[1] & 1 != 0);
                if through || spread.is_some() {
                    drop(pass);
                    if let Some((filter, inputs)) = spread {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some("rtt skin diffusion"),
                            timestamp_writes: None,
                            color_attachments: &[attach(&slot.color.view, true)],
                            ..Default::default()
                        });
                        pass.set_pipeline(filter);
                        pass.set_bind_group(0, inputs, &[]);
                        pass.draw(0..3, 0..1);
                    }
                    if refract {
                        e.copy_texture_to_texture(
                            slot.color.texture.as_image_copy(),
                            slot.scene.texture.as_image_copy(),
                            w::Extent3d {
                                width: slot.color.width,
                                height: slot.color.height,
                                depth_or_array_layers: 1,
                            },
                        );
                        if m.frosted() {
                            for (view, source) in &slot.scene_levels {
                                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                                    label: Some("rtt refraction scene level"),
                                    color_attachments: &[attach(view, false)],
                                    ..Default::default()
                                });
                                pass.set_pipeline(&p.scene_mip);
                                pass.set_bind_group(0, source, &[]);
                                pass.draw(0..3, 0..1);
                            }
                        }
                    }
                    if through {
                        slot.veiled.set(true);
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some("rtt transparent"),
                            timestamp_writes: None,
                            color_attachments: &opaque::transparent_attachments(
                                &slot.color,
                                &slot.motion,
                                &slot.veil,
                            ),
                            depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                                view: &slot.depth.view,
                                depth_ops: None,
                                stencil_ops: None,
                            }),
                            ..Default::default()
                        });
                        self.record_transparent_models(&mut pass, probe_idx, slot.refract.as_ref(), &slot.custom_refract);
                        veil_drawn = true;
                    }
                }
            }
        }
        if !veil_drawn && slot.veiled.replace(false) {
            e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("rtt clear transparent veil"),
                color_attachments: &[attach(&slot.veil.view, false)],
                ..Default::default()
            });
        }
        if !depth_cut {
            dispatch(
                e,
                "rtt occlusion history",
                &p.pyramid,
                &slot.pyramid,
                slot.hiz.width.div_ceil(8),
                slot.hiz.height.div_ceil(8),
                None,
            );
        }
        // Particle trajectories remain read-only for RTT passes so they never advance simulation twice.
        r.fx.record_analytic(
            &self.device,
            e,
            &p.particles,
            b.simulate.as_ref(),
            None,
            self.frames.wrapping_add(1),
            true,
        );
        r.fx.record_order(&self.device, e, &p.particles, &r.uniform);
        if self.film.is_none() {
            let (x, y) = (slot.contact.width.div_ceil(8), slot.contact.height.div_ceil(8));
            dispatch(e, "rtt contact", &p.contact_half, &slot.contact_pass, x, y, None);
            dispatch(
                e,
                "rtt contact filter",
                &p.contact_filter,
                &slot.contact_filter,
                x,
                y,
                None,
            );
        }
        if f.cloud_ctrl[0] != 0 {
            slot.clouds.record(e, &p.clouds, cloud_idx, None);
        }
        let layer = slot.particles.as_ref().and_then(|v| v.drawn(r.fx.airborne()));
        {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("rtt compose"),
                timestamp_writes: None,
                color_attachments: &[attach(&slot.water.view, false)],
                ..Default::default()
            });
            pass.set_pipeline(&p.compose);
            pass.set_bind_group(0, &slot.compose[probe_idx][cloud_idx], &[]);
            pass.set_bind_group(1, &slot.compose_indirect, &[]);
            pass.draw(0..3, 0..1);
            let sprites = if layer.is_some() { r.fx.marks() } else { r.fx.sprites() };
            if sprites > 0
                && let (Some(dust), Some(scene_pipe)) =
                    (slot.dust.as_ref(), p.particles.scene_pipeline(&self.device, r.fx.look(p.detail)))
            {
                pass.set_pipeline(scene_pipe);
                pass.set_bind_group(0, &dust.scene, &[]);
                if layer.is_some() {
                    pass.draw(0..6, 0..sprites);
                } else {
                    r.fx.draw(&mut pass, 0..sprites);
                }
            }
        }
        encode_native_plugins(
            &mut self.native_plugins,
            crate::plugin::RenderStage::SkyAndAtmosphere,
            e,
            &self.device,
            &self.queue,
            p,
            r,
            &slot.depth,
            &slot.motion,
            &slot.water,
            &b.plugin_frame[probe_idx],
            None,
        );
        encode_native_plugins(
            &mut self.native_plugins,
            crate::plugin::RenderStage::Water,
            e,
            &self.device,
            &self.queue,
            p,
            r,
            &slot.depth,
            &slot.motion,
            &slot.water,
            &b.plugin_frame[probe_idx],
            None,
        );
        encode_native_plugins(
            &mut self.native_plugins,
            crate::plugin::RenderStage::Translucent,
            e,
            &self.device,
            &self.queue,
            p,
            r,
            &slot.depth,
            &slot.motion,
            &slot.water,
            &b.plugin_frame[probe_idx],
            None,
        );
        if let (Some(history), Some(taa), Some(blit_taa)) =
            (&slot.history, &slot.taa, &slot.blit_taa)
        {
            let h = slot.history_idx;
            quad(e, "rtt temporal", &p.temporal, &taa[h], &history[h].view, None);
            let shown = layer.map_or(h, |layer| {
                layer.record(e, &self.device, p, r, slot.dust.as_ref(), history, h)
            });
            quad(
                e,
                "rtt blit",
                &p.rtt_blit,
                &blit_taa[shown],
                r.rtt.layer_mip0(slot_idx),
                None,
            );
        } else {
            quad(
                e,
                "rtt blit",
                &p.rtt_blit,
                &slot.blit_water,
                r.rtt.layer_mip0(slot_idx),
                None,
            );
        }
        for (view, source) in r.rtt.layer_mips(slot_idx) {
            quad(e, "rtt mip", &p.scene_mip, source, view, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cadence_and_on_demand_scheduling() {
        let mut st = world::RenderTargetState {
            eye: [0., 2., 5.],
            target: [0., 1., 0.],
            fov: 50.,
            roll: 0.,
            near_meters: None,
            far_meters: None,
            active: true,
            cut: false,
            exposure: 1.,
            every: 3,
            refresh_serial: 0,
        };
        // Unpopulated always renders on first active frame.
        assert!(is_due(&st, false, None, 0, 0, false));
        // Populated at frame 0 with every=3: skipped on frames 1 & 2, due on frame 3.
        assert!(!is_due(&st, true, Some(0), 0, 1, false));
        assert!(!is_due(&st, true, Some(0), 0, 2, false));
        assert!(is_due(&st, true, Some(0), 0, 3, false));
        // Explicit cut or global cut forces immediate render.
        assert!(is_due(&st, true, Some(0), 0, 1, true));
        st.cut = true;
        assert!(is_due(&st, true, Some(0), 0, 1, false));
        st.cut = false;
        // On-demand (every == 0) waits until refresh_serial advances.
        st.every = 0;
        assert!(!is_due(&st, true, Some(0), 0, 100, false));
        st.refresh_serial = 1;
        assert!(is_due(&st, true, Some(0), 0, 100, false));
        // Inactive never renders even if unpopulated or refreshed.
        st.active = false;
        assert!(!is_due(&st, false, None, 0, 0, true));
        assert!(!is_due(&st, true, Some(0), 0, 100, false));

        // One that a streamed world drew too early waits for the rest.
        let arrivals = |what, more| Arrivals { what, more, ..Default::default() };
        let early = Some((7, 1000.));
        assert!(!is_early(early, arrivals(7, true), true, 9000.), "nothing has arrived");
        assert!(!is_early(early, arrivals(8, true), true, 1500.), "more is on its way");
        assert!(is_early(early, arrivals(8, false), true, 1500.), "everything is there");
        assert!(is_early(early, arrivals(8, true), true, 3000.), "a world that keeps loading");
        assert!(is_early(early, arrivals(7, true), false, 1000.), "a still has everything");
        let mut seen = Arrivals::default();
        let mut more = |what, wanting, now| {
            seen.note(what, wanting, now);
            seen.more
        };
        assert!(more(1, true, 1000.) && more(1, true, 5000.), "files are still wanted");
        assert!(more(2, false, 6000.) && more(2, false, 6200.) && !more(2, false, 6300.), "the last one has just come");
        assert!(!is_early(None, arrivals(8, false), true, 9000.), "a picture of the whole world stays");
    }

    #[test]
    fn extract_specs_resolves_positions_and_hide_tags() {
        let mut project = world::fixtures::example();
        let housing_idx = project.scene.entities.len();
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "cam_housing",
                "name": "Housing",
                "components": {
                    "Transform": { "translation": [1.0, 2.0, 3.0] },
                    "Visual": { "kind": "box" }
                }
            }))
            .unwrap(),
        );
        let lens_idx = project.scene.entities.len();
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "cam_lens",
                "name": "Lens",
                "components": {
                    "Transform": { "translation": [1.0, 2.0, 3.2] },
                    "Visual": { "kind": "plane", "renderTarget": "cctv_cam" }
                }
            }))
            .unwrap(),
        );
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "cctv_cam",
                "name": "CCTV",
                "components": {
                    "Transform": { "translation": [4.0, 5.0, 6.0] },
                    "RenderTarget": {
                        "target": [0.0, 1.0, 0.0],
                        "fov": 18.0,
                        "mode": "monitor",
                        "exposure": 1.4,
                        "size": [512, 288],
                        "every": 2,
                        "taa": true,
                        "hide": ["cam_housing", "cam_lens"]
                    }
                }
            }))
            .unwrap(),
        );
        assert!(has_render_targets(&project));
        let specs = extract_specs(&project);
        assert_eq!(specs.len(), 1);
        let s = &specs[0];
        assert_eq!(s.id, "cctv_cam");
        assert_eq!(s.slot, 0);
        assert_eq!(s.default_eye, [4.0, 5.0, 6.0]);
        assert_eq!(s.fov, 18.0);
        assert_eq!(s.mode, world::RttMode::Monitor);
        assert_eq!(s.hide_tags, [2000 + housing_idx as u32, 2000 + lens_idx as u32]);
        assert_eq!(s.slot_dims(512), [512, 288]);
        assert_eq!(s.slot_dims(256), [256, 256]);
        assert_eq!(s.slot_dims(2048), [512, 288]);
    }

    #[test]
    fn extract_specs_supports_sixteen_targets_at_up_to_2048() {
        let mut project = world::fixtures::example();
        for i in 0..world::MAX_RENDER_TARGETS {
            project.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("rt_cam_{i}"),
                    "name": format!("RT {i}"),
                    "components": {
                        "Transform": { "translation": [i as f32, 2.0, 5.0] },
                        "RenderTarget": {
                            "target": [0.0, 1.0, 0.0],
                            "size": if i == 15 { [2048, 2048] } else { [512, 512] }
                        }
                    }
                }))
                .unwrap(),
            );
        }
        let specs = extract_specs(&project);
        assert_eq!(specs.len(), 16);
        assert_eq!(specs[15].slot, 15);
        assert_eq!(specs[15].slot_dims(2048), [2048, 2048]);
        assert_eq!(specs[15].slot_dims(256), [256, 256]);
    }

    #[test]
    fn extract_specs_preserves_unlimited_hide_tags_and_high_res_dims() {
        let mut project = world::fixtures::example();
        let base_idx = project.scene.entities.len();
        let mut hide_ids = Vec::new();
        for i in 0..6usize {
            let id = format!("hide_part_{i}");
            hide_ids.push(id.clone());
            project.scene.entities.push(
                serde_json::from_value(json!({
                    "id": id,
                    "name": format!("Part {i}"),
                    "components": {
                        "Transform": { "translation": [i as f32, 1.0, 0.0] },
                        "Visual": { "kind": "box" }
                    }
                }))
                .unwrap(),
            );
        }
        project.scene.entities.push(
            serde_json::from_value(json!({
                "id": "hi_res_cam",
                "name": "HiRes",
                "components": {
                    "Transform": { "translation": [0.0, 3.0, 5.0] },
                    "RenderTarget": {
                        "target": [0.0, 1.0, 0.0],
                        "size": [4096, 4096],
                        "hide": hide_ids
                    }
                }
            }))
            .unwrap(),
        );
        let specs = extract_specs(&project);
        assert_eq!(specs.len(), 1);
        let expected: Vec<u32> = (0..6).map(|i| 2000 + (base_idx + i) as u32).collect();
        assert_eq!(specs[0].hide_tags, expected, "all hidden entity tags must be preserved without 2-slot truncation");
        assert_eq!(specs[0].slot_dims(4096), [4096, 4096]);
        assert_eq!(specs[0].slot_dims(8192), [4096, 4096]);
    }

    #[test]
    fn gpu_rtt_blit_mip_sampling_guards_and_hide_tag_culling() {
        use bytemuck::{Pod, Zeroable};
        use std::task::{Context, Poll, Wake, Waker};
        use std::time::Duration;
        use wgpu::BufferUsages as B;

        struct NoopWake;
        impl Wake for NoopWake {
            fn wake(self: Arc<Self>) {}
        }
        fn wait<F: std::future::Future>(d: Option<&w::Device>, f: F) -> F::Output {
            let mut f = std::pin::pin!(f);
            let waker = Waker::from(Arc::new(NoopWake));
            let mut cx = Context::from_waker(&waker);
            loop {
                if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                    return v;
                }
                if let Some(dev) = d {
                    let _ = dev.poll(w::PollType::Wait {
                        submission_index: None,
                        timeout: Some(Duration::from_millis(4)),
                    });
                } else {
                    std::thread::yield_now();
                }
            }
        }

        let instance = w::Instance::default();
        let Ok(adapter) = wait(
            None,
            instance.request_adapter(&w::RequestAdapterOptions {
                power_preference: w::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            }),
        ) else {
            eprintln!("skipping RTT GPU test: no WebGPU adapter available");
            return;
        };
        let Ok((d, q)) = wait(
            None,
            adapter.request_device(&w::DeviceDescriptor {
                label: Some("rtt gpu test"),
                ..Default::default()
            }),
        ) else {
            eprintln!("skipping RTT GPU test: failed to open device");
            return;
        };

        // 1. Compile production `screen.wgsl` (`rtt_blit` + `scene_mip`) and production
        // `main.wgsl` linked with `link_rtt(..., true)` (`visual_depth` + `model_surface`).
        let post_mod = shader(&d, "rtt post test", &shader_source::image_formation(), false);
        let rtt_blit_pipe = screen(&d, &post_mod, "rtt_blit", HDR);
        let scene_mip_pipe = screen(&d, &post_mod, "scene_mip", HDR);

        let main_src = crate::materials::link_rtt(
            crate::materials::link_virtual(
                crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
                false,
            ),
            true,
        );
        let main_mod = shader(&d, "rtt main test", &main_src, true);
        let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
        let depth_pipe = raster(&d, &main_mod, "visual_depth", Some("solid_depth"), &formats, true);
        let color_pipe = forward_surface(
            &d,
            &main_mod,
            "visual",
            "model_surface",
            &formats,
            ForwardFeatures::default(),
        );

        let linear_sampler = d.create_sampler(&w::SamplerDescriptor {
            label: Some("rtt test linear"),
            address_mode_u: w::AddressMode::ClampToEdge,
            address_mode_v: w::AddressMode::ClampToEdge,
            address_mode_w: w::AddressMode::ClampToEdge,
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            mipmap_filter: w::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let shadow_sampler = d.create_sampler(&w::SamplerDescriptor {
            compare: Some(w::CompareFunction::GreaterEqual),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });

        let frame_buf = empty(
            &d,
            "rtt test frame",
            B::UNIFORM | B::COPY_DST,
            std::mem::size_of::<Frame>(),
        );

        // Helper to read back an Rgba16Float 2D layer/mip texel at (x, y).
        let read_hdr_texel = |texture: &w::Texture, layer: u32, mip: u32, width: u32, height: u32, x: u32, y: u32| -> [f32; 4] {
            let pitch = (width * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
            let staging = empty(&d, "rtt readback", B::COPY_DST | B::MAP_READ, (pitch * height) as usize);
            let mut enc = d.create_command_encoder(&Default::default());
            enc.copy_texture_to_buffer(
                w::TexelCopyTextureInfo {
                    texture,
                    mip_level: mip,
                    origin: w::Origin3d { x: 0, y: 0, z: layer },
                    aspect: w::TextureAspect::All,
                },
                w::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: w::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(pitch),
                        rows_per_image: Some(height),
                    },
                },
                w::Extent3d { width, height, depth_or_array_layers: 1 },
            );
            q.submit([enc.finish()]);
            let slice = staging.slice(..);
            let done = Arc::new(Mutex::new(None));
            let slot = done.clone();
            slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
            wait(
                Some(&d),
                std::future::poll_fn(|_| match done.lock().unwrap().take() {
                    Some(r) => Poll::Ready(r),
                    None => Poll::Pending,
                }),
            )
            .unwrap();
            let data = slice.get_mapped_range().unwrap();
            let off = (y * pitch + x * 8) as usize;
            let px = [
                half::f16::from_le_bytes([data[off], data[off + 1]]).to_f32(),
                half::f16::from_le_bytes([data[off + 2], data[off + 3]]).to_f32(),
                half::f16::from_le_bytes([data[off + 4], data[off + 5]]).to_f32(),
                half::f16::from_le_bytes([data[off + 6], data[off + 7]]).to_f32(),
            ];
            drop(data);
            staging.unmap();
            px
        };

        // 2. Allocate a 4-layer mipmapped Rgba16Float RTT atlas (16x16, 4 mips) and a 16x16 HDR source.
        let edge = 16u32;
        let mips = 4u32;
        let rtt_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt test atlas"),
            size: w::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: world::MAX_RENDER_TARGETS as u32,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: HDR,
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::COPY_DST
                | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let rtt_array_view = rtt_tex.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let rtt_layer_view = |layer: u32, mip: u32| {
            rtt_tex.create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::D2),
                base_mip_level: mip,
                mip_level_count: Some(1),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };

        let src_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt test hdr src"),
            size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: HDR,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let src_view = src_tex.create_view(&Default::default());
        let blit_bg = |layer: u32| {
            let last = rtt_layer_view(layer, 1);
            group(&d, &rtt_blit_pipe, &[buf(0, &frame_buf), tex(1, &src_view), sample(4, &linear_sampler), tex(5, &last)])
        };

        let write_src_split = |left: [f32; 3], right: [f32; 3]| {
            let mut raw = Vec::with_capacity((edge * edge * 8) as usize);
            for _y in 0..edge {
                for x in 0..edge {
                    let c = if x < edge / 2 { left } else { right };
                    for v in [c[0], c[1], c[2], 1.0] {
                        raw.extend_from_slice(&half::f16::from_f32(v).to_le_bytes());
                    }
                }
            }
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &src_tex,
                    mip_level: 0,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                &raw,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(edge * 8),
                    rows_per_image: Some(edge),
                },
                w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
            );
        };

        // Test A: Optical mode into layer 1 — linear pass-through * exposure (0.5).
        write_src_split([2.0, 0.4, 0.1], [2.0, 0.4, 0.1]);
        {
            let mut fr = Frame::default();
            fr.grade.y = 0.5;
            fr.display[0].w = 0.0; // Optical
            q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));
            let mut enc = d.create_command_encoder(&Default::default());
            quad(&mut enc, "rtt blit optical", &rtt_blit_pipe, &blit_bg(1), &rtt_layer_view(1, 0), None);
            for mip in 1..mips {
                let prev = rtt_layer_view(1, mip - 1);
                let next = rtt_layer_view(1, mip);
                let mip_bg = group(&d, &scene_mip_pipe, &[tex(1, &prev), sample(4, &linear_sampler)]);
                quad(&mut enc, "rtt mip", &scene_mip_pipe, &mip_bg, &next, None);
            }
            q.submit([enc.finish()]);
        }
        let opt_m0 = read_hdr_texel(&rtt_tex, 1, 0, edge, edge, edge / 2, edge / 2);
        let opt_m1 = read_hdr_texel(&rtt_tex, 1, 1, edge / 2, edge / 2, edge / 4, edge / 4);
        assert!((opt_m0[0] - 1.0).abs() < 0.02 && (opt_m0[1] - 0.2).abs() < 0.01 && (opt_m0[2] - 0.05).abs() < 0.01,
            "Optical blit must preserve linear * exposure, got {opt_m0:?}");
        assert!((opt_m1[0] - 1.0).abs() < 0.02 && (opt_m1[1] - 0.2).abs() < 0.01,
            "scene_mip must populate mip 1, got {opt_m1:?}");
        assert!(opt_m0[3] > 0.99, "a first picture is all new, got {opt_m0:?}");

        // Drawn again, only the half that differs from the last picture is marked as changed.
        let redraw = || {
            let mut enc = d.create_command_encoder(&Default::default());
            quad(&mut enc, "rtt blit again", &rtt_blit_pipe, &blit_bg(1), &rtt_layer_view(1, 0), None);
            q.submit([enc.finish()]);
        };
        write_src_split([2.0, 0.4, 0.1], [2.0, 0.6, 0.1]);
        redraw();
        let same = read_hdr_texel(&rtt_tex, 1, 0, edge, edge, 2, edge / 2);
        let changed = read_hdr_texel(&rtt_tex, 1, 0, edge, edge, edge - 3, edge / 2);
        assert!(same[3] < 0.01 && changed[3] > 0.99, "same {same:?}, changed {changed:?}");
        write_src_split([2.0, 0.4, 0.1], [2.0, 0.4, 0.1]);
        redraw();

        // Test B: Monitor mode into layer 2 — soft Neutral highlight shoulder on bright half,
        // untouched shadow values on dark half (no black crush).
        write_src_split([4.0, 0.4, 0.1], [0.2, 0.1, 0.05]);
        {
            let mut fr = Frame::default();
            fr.grade.y = 1.0;
            fr.display[0].w = 1.0; // Monitor
            q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));
            let mut enc = d.create_command_encoder(&Default::default());
            quad(&mut enc, "rtt blit monitor", &rtt_blit_pipe, &blit_bg(2), &rtt_layer_view(2, 0), None);
            q.submit([enc.finish()]);
        }
        let mon_hi = read_hdr_texel(&rtt_tex, 2, 0, edge, edge, 2, edge / 2);
        let mon_lo = read_hdr_texel(&rtt_tex, 2, 0, edge, edge, edge - 3, edge / 2);
        assert!(mon_hi[0] > 0.65 && mon_hi[0] < 1.0 && mon_hi[0] > mon_hi[1],
            "Monitor mode must compress bright highlights into (0.65, 1.0) preserving hue, got {mon_hi:?}");
        assert!((mon_lo[0] - 0.2).abs() < 0.01 && (mon_lo[1] - 0.1).abs() < 0.01 && (mon_lo[2] - 0.05).abs() < 0.01,
            "Monitor mode must leave dark values <= 0.65 uncrushed, got {mon_lo:?}");

        // 3. Test sampling `rtt_targets` through production `visual_depth` + `visual` + `model_surface`.
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct TestObj {
            current: [Vec4; 3],
            previous: [Vec4; 3],
            tint: Vec4,
            glow: Vec4,
            response: Vec4,
            meta: [u32; 4],
            uv_xform: Vec4,
            custom_mat: [u32; 4],
        }
        #[repr(C)]
        #[derive(Clone, Copy, Pod, Zeroable)]
        struct TestJoint {
            current: Mat4,
            previous: Mat4,
        }
        let size = 32u32;
        let color_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt forward color"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba32Float,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let motion_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt forward motion"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: HDR,
            usage: w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("rtt forward depth"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let make_tex = |fmt: w::TextureFormat, layers: u32, fill: Option<&[u8]>| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: None,
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: fmt,
                usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if let Some(bytes) = fill {
                for layer in 0..layers {
                    q.write_texture(
                        w::TexelCopyTextureInfo {
                            texture: &t,
                            mip_level: 0,
                            origin: w::Origin3d { x: 0, y: 0, z: layer },
                            aspect: w::TextureAspect::All,
                        },
                        bytes,
                        w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes.len() as u32), rows_per_image: Some(1) },
                        w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    );
                }
            }
            let dim = if layers > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 };
            t.create_view(&w::TextureViewDescriptor { dimension: Some(dim), ..Default::default() })
        };

        let sun_pair = make_tex(w::TextureFormat::Depth32Float, 4, None);
        let sun_distant = make_tex(w::TextureFormat::Depth32Float, 2, None);
        let local_depth = make_tex(w::TextureFormat::Depth32Float, 2, None);
        let white = [255u8, 255, 255, 255];
        let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
        let mat_rgb = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let mat_orm = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&[0, 0, 0, 255]));
        let local_rad = d
            .create_texture(&w::TextureDescriptor {
                label: Some("local_rad_cube"),
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
            })
            .create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::CubeArray),
                ..Default::default()
            });
        let light_profiles = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let cloud_shadow = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

        let probes_buf = empty(&d, "probes", B::STORAGE, 256);
        let lights_buf = empty(&d, "lights", B::STORAGE, 256);
        let clusters_buf = empty(&d, "clusters", B::STORAGE, 256);
        let nodes_buf = empty(&d, "nodes", B::STORAGE, 256);
        let joints_buf = upload(&d, "joints", B::STORAGE, &[TestJoint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
        let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
        let surfaces_buf = empty(&d, "surfaces", B::UNIFORM, art::material::MAX_LAYERS * 16);
        let lamp_book_buf = empty(&d, "lamp book", B::UNIFORM, crate::shadows::BOOK_BYTES);
        let lamp_tables_buf = empty(&d, "lamp tables", B::UNIFORM, crate::shadows::TABLE_BYTES);

        let verts = [
            art::visual::ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
            art::visual::ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1., 0.)),
            art::visual::ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
            art::visual::ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0., 0.)),
            art::visual::ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1., 1.)),
            art::visual::ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0., 1.)),
        ];
        let vbuf = upload(&d, "rtt quad verts", B::VERTEX, &verts);
        let id_buf = upload(&d, "rtt quad inst ids", B::VERTEX, &[0u32]);
        let ibuf = empty(&d, "rtt quad inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<TestObj>());

        let bind_depth = group(&d, &depth_pipe, &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf)]);
        let bind_color = group(
            &d,
            &color_pipe,
            &[
                buf(0, &frame_buf),
                tex(39, &sun_pair),
                sample(3, &shadow_sampler),
                tex(37, &sun_distant),
                buf(28, &lights_buf),
                buf(29, &clusters_buf),
                buf(6, &probes_buf),
                tex(8, &noise_view),
                sample(9, &linear_sampler),
                tex(10, &mat_rgb),
                tex(11, &mat_orm),
                buf(12, &surfaces_buf),
                buf(13, &nodes_buf),
                tex(22, &sky_view),
                sample(23, &linear_sampler),
                tex(32, &local_rad),
                tex(33, &local_depth),
                buf(44, &lamp_book_buf),
                tex(45, &light_profiles),
                buf(46, &lamp_tables_buf),
                tex(47, &cloud_shadow),
                sample(34, &shadow_sampler),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf),
                tex(52, &rtt_array_view),
                sample(53, &linear_sampler),
            ],
        );

        let eye = vec3(0.0, 0.0, 4.0);
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
        let clip = proj * view;
        let id_rows = [Mat4::IDENTITY.row(0), Mat4::IDENTITY.row(1), Mat4::IDENTITY.row(2)];
        let no_layer = art::material::MAX_LAYERS as u32;

        let render_center = |rtt_uniform: [u32; 4], shading1: u32, tag: u32, meta3: u32, glow: Vec3, debug_mode: u32| -> [f32; 4] {
            let mut fr = Frame::default();
            fr.clip = clip;
            fr.previous = clip;
            fr.eye = eye.extend(0.0);
            fr.view = vec4(0., 0., -1., 0.);
            fr.screen = vec4(size as f32, size as f32, 1.0, 0.0);
            fr.lens = vec4(size as f32, 0.0, 0.0, 1.0);
            fr.sun = vec4(0.0, 1.0, 0.0, 1.0);
            fr.direct = vec4(4.0, 4.0, 4.0, 1.0);
            fr.zenith = vec4(0.0, 0.0, 0.0, 1.0);
            fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
            fr.shading[1] = shading1;
            fr.settings = [0, 0, debug_mode, 0];
            fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
            fr.dims0 = [2, 2, 2, 0];
            fr.rtt = rtt_uniform;
            q.write_buffer(&frame_buf, 0, bytemuck::bytes_of(&fr));

            let (meta2, meta3, cm2) = crate::visual::pack_material_slots(no_layer, meta3, 0, 0, 0);
            let inst = TestObj {
                current: id_rows,
                previous: id_rows,
                tint: vec4(0.8, 0.8, 0.8, 1.0),
                glow: glow.extend(0.0),
                response: vec4(1.0, 0.0, 1.0, 0.0),
                meta: [tag, 0, meta2, meta3],
                uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
                custom_mat: [0, 0, cm2, 0],
            };
            q.write_buffer(&ibuf, 0, bytemuck::bytes_of(&inst));

            let color_view = color_tex.create_view(&Default::default());
            let motion_view = motion_tex.create_view(&Default::default());
            let depth_view = depth_tex.create_view(&Default::default());
            let mut enc = d.create_command_encoder(&Default::default());
            let clear = w::Color { r: 0.25, g: 0.5, b: 0.75, a: 1.0 };
            {
                let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("rtt test depth"),
                    color_attachments: &[
                        Some(w::RenderPassColorAttachment {
                            view: &color_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: w::Operations { load: w::LoadOp::Clear(clear), store: w::StoreOp::Store },
                        }),
                        Some(w::RenderPassColorAttachment {
                            view: &motion_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                        }),
                    ],
                    depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&depth_pipe);
                pass.set_bind_group(0, &bind_depth, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.draw(0..6, 0..1);
            }
            {
                let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("rtt test forward"),
                    color_attachments: &[
                        Some(w::RenderPassColorAttachment {
                            view: &color_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store },
                        }),
                        Some(w::RenderPassColorAttachment {
                            view: &motion_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store },
                        }),
                    ],
                    depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&color_pipe);
                pass.set_bind_group(0, &bind_color, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.set_vertex_buffer(1, id_buf.slice(..));
                pass.draw(0..6, 0..1);
            }
            let pitch = (size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
            let staging = empty(&d, "rtt forward read", B::COPY_DST | B::MAP_READ, (pitch * size) as usize);
            enc.copy_texture_to_buffer(
                w::TexelCopyTextureInfo {
                    texture: &color_tex,
                    mip_level: 0,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                w::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: w::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(pitch),
                        rows_per_image: Some(size),
                    },
                },
                w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            );
            q.submit([enc.finish()]);
            let slice = staging.slice(..);
            let done = Arc::new(Mutex::new(None));
            let slot = done.clone();
            slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
            wait(
                Some(&d),
                std::future::poll_fn(|_| match done.lock().unwrap().take() {
                    Some(r) => Poll::Ready(r),
                    None => Poll::Pending,
                }),
            )
            .unwrap();
            let data = slice.get_mapped_range().unwrap();
            let off = ((size / 2) * pitch + (size / 2) * 16) as usize;
            let px = *bytemuck::from_bytes::<[f32; 4]>(&data[off..off + 16]);
            drop(data);
            staging.unmap();
            px
        };

        let slot1 = crate::visual::RTT_SLOT_BASE + 1;
        // Case 1: Populated layer 1 renders exact RTT feed in glow channel (debug=10) & final (debug=0).
        let sampled_glow = render_center([0, 1 << 1, 0, 0], 0, 2005, slot1, Vec3::ONE, 10);
        assert!(
            (sampled_glow[0] - 1.0).abs() < 0.03
                && (sampled_glow[1] - 0.2).abs() < 0.02
                && (sampled_glow[2] - 0.05).abs() < 0.02,
            "Populated RTT layer 1 must sample (1.0, 0.2, 0.05), got {sampled_glow:?}"
        );
        let tinted_glow = render_center([0, 1 << 1, 0, 0], 0, 2005, slot1, vec3(0.5, 1.0, 0.0), 10);
        assert!(
            (tinted_glow[0] - 0.5).abs() < 0.03
                && (tinted_glow[1] - 0.2).abs() < 0.02
                && tinted_glow[2].abs() < 0.01,
            "RTT glow tint must modulate sampled feed, got {tinted_glow:?}"
        );

        // Case 2: Self-read guard (`f.rtt.x == slot + 1`) returns dark fallback (zero recursion).
        let self_read = render_center([2, 1 << 1, 0, 0], 0, 2005, slot1, Vec3::ONE, 10);
        assert!(
            self_read[0].abs() < 1e-4 && self_read[1].abs() < 1e-4 && self_read[2].abs() < 1e-4,
            "Self-read RTT guard must return black, got {self_read:?}"
        );

        // Case 3: Unpopulated layer guard (`(f.rtt.y & (1 << slot)) == 0`) returns dark fallback.
        let unpopulated = render_center([0, 0, 0, 0], 0, 2005, slot1, Vec3::ONE, 10);
        assert!(
            unpopulated[0].abs() < 1e-4
                && unpopulated[1].abs() < 1e-4
                && unpopulated[2].abs() < 1e-4,
            "Unpopulated RTT guard must return black, got {unpopulated:?}"
        );

        // Case 4: Hide-tag culling hides tags listed in `f.rtt.z` and `f.rtt.w` during RTT pass,
        // while keeping other tags visible and keeping hidden tags visible in display view (`f.rtt.x == 0`).
        let hidden_z = render_center([1, 0, 2007, 2009], 0, 2007, no_layer, vec3(0.9, 0.1, 0.1), 10);
        assert!(
            (hidden_z[0] - 0.25).abs() < 1e-3 && (hidden_z[1] - 0.5).abs() < 1e-3 && (hidden_z[2] - 0.75).abs() < 1e-3,
            "Tag matching f.rtt.z must be culled in RTT pass (leaving clear color), got {hidden_z:?}"
        );
        let hidden_w = render_center([1, 0, 2007, 2009], 0, 2009, no_layer, vec3(0.9, 0.1, 0.1), 10);
        assert!(
            (hidden_w[0] - 0.25).abs() < 1e-3 && (hidden_w[1] - 0.5).abs() < 1e-3 && (hidden_w[2] - 0.75).abs() < 1e-3,
            "Tag matching f.rtt.w must be culled in RTT pass (leaving clear color), got {hidden_w:?}"
        );
        let not_hidden = render_center([1, 0, 2007, 2009], 0, 2008, no_layer, vec3(0.9, 0.1, 0.1), 10);
        assert!(
            (not_hidden[0] - 0.9).abs() < 0.02 && (not_hidden[1] - 0.1).abs() < 0.02,
            "Unlisted tag must still render in RTT pass, got {not_hidden:?}"
        );
        let display_shows = render_center([0, 0, 2007, 2009], 0, 2007, no_layer, vec3(0.9, 0.1, 0.1), 10);
        assert!(
            (display_shows[0] - 0.9).abs() < 0.02 && (display_shows[1] - 0.1).abs() < 0.02,
            "Display view (f.rtt.x == 0) must not hide tags, got {display_shows:?}"
        );

        // Case 5: Viewmodel pass (`VIEWMODEL_PASS`) sampling live RTT scope renders exact
        // RTT radiance without world fog washout AND preserves negative view-distance alpha.
        let vm_scope = render_center([0, 1 << 1, 0, 0], crate::lighting::VIEWMODEL_PASS, 2005, slot1, Vec3::ONE, 0);
        assert!(
            (vm_scope[0] - 1.0).abs() < 0.05
                && (vm_scope[1] - 0.2).abs() < 0.05
                && (vm_scope[2] - 0.05).abs() < 0.05,
            "Viewmodel RTT scope must sample live RTT layer cleanly, got {vm_scope:?}"
        );
        assert!(
            vm_scope[3] < -3.5 && vm_scope[3] > -4.5,
            "Viewmodel RTT scope must preserve negative camera-distance alpha (~ -4.0), got {}",
            vm_scope[3]
        );
    }
}
