//! Wider sun cascades and the detail cascade as layers of one depth array,
//! plus dirty-state and static/dynamic split caching across all five sun
//! cascades (`near`, `far`, `distant[0]`, `distant[1]`, `detail`).
use super::*;
use crate::cascades::{
    self, Action, CASCADES, CascadeCache, DETAIL, DETAIL_CASCADE, DETAIL_WIDTH, DISTANT,
    DynamicKey, Frustum, LAYERS, Plan, StaticKey,
};
use wgpu as w;

/// Timestamp pair of the detail cascade's depth pass.
const DETAIL_PAIR: usize = 7;

struct StaticLayer {
    texture: w::Texture,
    view: w::TextureView,
    bytes: usize,
}

/// Combined per-cascade shadow caster fingerprints gathered from visuals,
/// prototype instances, fixed terrain shadow mesh, and rigged crowd actors.
#[derive(Clone, Copy, Default)]
pub(crate) struct ShadowState {
    pub static_hashes: [u64; CASCADES],
    pub static_counts: [u32; CASCADES],
    pub dynamic_hashes: [u64; CASCADES],
    pub dynamic_counts: [u32; CASCADES],
    pub has_cast_actors: [bool; CASCADES],
    pub wind: bool,
}

pub(super) struct Distant {
    pub image: Image,
    layers: Vec<w::TextureView>,
    static_cache: [Option<StaticLayer>; LAYERS],
    uniforms: Vec<Buffer>,
    /// Light view each layer was last drawn with. Shading keeps using it
    /// until the layer's next turn.
    pub clip: [Mat4; LAYERS],
    valid: [bool; LAYERS],
    /// Layers that require GPU work (render or static restore) this frame.
    pub due: [bool; LAYERS],
    /// Per-cascade action for all 5 sun cascades (0=near, 1=far, 2..3=distant, 4=detail).
    pub actions: [Action; CASCADES],
    caches: [CascadeCache; CASCADES],
    pub scene_gen: u64,
    pub has_cast_actors: [bool; CASCADES],
    pub has_dynamic: [bool; CASCADES],
    pub wind: bool,
    pub plan: Plan,
    frames: u32,
    near_draws: u32,
    far_draws: u32,
    detail_draws: u32,
    distant_draws: [u32; DISTANT],
    last_skip: bool,
}
impl Distant {
    pub fn new(d: &Device, side: u32) -> Self {
        let name = "distant sun";
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(name),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: LAYERS as u32 },
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            mip_level_count: 1,
            sample_count: 1,
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layers = (0..LAYERS as u32)
            .map(|layer| {
                texture.create_view(&w::TextureViewDescriptor {
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    dimension: Some(w::TextureViewDimension::D2),
                    ..Default::default()
                })
            })
            .collect();
        let uniforms = (0..LAYERS)
            .map(|_| empty(d, "distant sun pose", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>()))
            .collect();
        Self {
            image: Image { name, width: side, height: side, bytes: (side * side * 4) as usize * LAYERS, texture, view },
            layers,
            static_cache: [None, None, None],
            uniforms,
            clip: [Mat4::IDENTITY; LAYERS],
            valid: [false; LAYERS],
            due: [false; LAYERS],
            actions: [Action::Skip; CASCADES],
            caches: [CascadeCache::default(); CASCADES],
            scene_gen: 0,
            has_cast_actors: [false; CASCADES],
            has_dynamic: [false; CASCADES],
            wind: false,
            plan: Plan::new(false, false, false, false),
            frames: 0,
            near_draws: 0,
            far_draws: 0,
            detail_draws: 0,
            distant_draws: [0; DISTANT],
            last_skip: false,
        }
    }
    /// Invalidate all sun cascades immediately (e.g. page arrival, material
    /// stream/replacement, model replacement, or shadow resize).
    pub fn invalidate(&mut self) {
        self.scene_gen = self.scene_gen.wrapping_add(1);
        for c in &mut self.caches {
            c.invalidate();
        }
    }
    fn ensure_static(&mut self, d: &Device, layer: usize) {
        if self.static_cache[layer].is_some() {
            return;
        }
        let side = self.image.width;
        let label = match layer {
            0 => "distant sun 0 static cache",
            1 => "distant sun 1 static cache",
            _ => "detail sun static cache",
        };
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        self.static_cache[layer] = Some(StaticLayer { texture, view, bytes: (side * side * 4) as usize });
    }
    fn copy_static_to_live(&self, e: &mut w::CommandEncoder, layer: usize) {
        let Some(src) = &self.static_cache[layer] else { return };
        let side = self.image.width;
        e.copy_texture_to_texture(
            w::TexelCopyTextureInfo {
                texture: &src.texture,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyTextureInfo {
                texture: &self.image.texture,
                mip_level: 0,
                origin: w::Origin3d { x: 0, y: 0, z: layer as u32 },
                aspect: w::TextureAspect::All,
            },
            w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        );
    }
    pub fn static_bytes(&self) -> usize {
        self.static_cache.iter().flatten().map(|s| s.bytes).sum()
    }
    pub fn bytes(&self) -> usize {
        self.image.bytes + self.static_bytes() + self.uniforms.len() * std::mem::size_of::<Frame>()
    }
    pub fn bind(
        &self,
        d: &Device,
        p: &Programs,
        r: &Persistent,
        maps: &crate::materials::Materials,
        models: Option<&crate::visual::Visuals>,
    ) -> Vec<local_shadow::Binding> {
        self.uniforms.iter().map(|u| local_shadow::Binding::new(d, p, r, maps, models, u)).collect()
    }
    /// Computes the exact orthographic light-space frustum for every active sun
    /// cascade BEFORE scene extraction so casters are culled and hashed against
    /// the exact clip matrices used to rasterize them.
    #[allow(clippy::too_many_arguments)]
    pub fn frustums(
        &self,
        plan: Plan,
        near_clip: Mat4,
        far_clip: Mat4,
        center: Vec3,
        detail: Vec3,
        sun: Vec3,
        frame: u32,
        fresh: bool,
        skip: bool,
    ) -> [Frustum; CASCADES] {
        let mut out = [Frustum::default(); CASCADES];
        if skip {
            return out;
        }
        out[0] = Frustum::from_clip(near_clip);
        out[1] = Frustum::from_clip(far_clip);
        let side = self.image.width;
        for layer in 0..plan.distant {
            let active = fresh
                || !self.valid[layer]
                || self.caches[2 + layer].needs_immediate_recenter(self.scene_gen, sun)
                || plan.due(layer, frame, false);
            if active {
                let width = Plan::width(layer);
                let clip = cascades::matrix(center, sun, width, side, cascades::reach(width));
                out[2 + layer] = Frustum::from_clip(clip);
            }
        }
        if plan.detail {
            out[DETAIL_CASCADE] = Frustum::from_clip(cascades::matrix(detail, sun, DETAIL_WIDTH, side, 118.));
        }
        out
    }
    /// Decides each cascade's cache action from the gathered caster state,
    /// allocates lazy static backup layers only when promoted, and writes the
    /// frame cascade uniforms.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        d: &Device,
        q: &Queue,
        f: &mut Frame,
        sun_pair: &mut crate::sun_pair::SunPair,
        plan: Plan,
        frustums: &[Frustum; CASCADES],
        sun: Vec3,
        state: &ShadowState,
        fresh: bool,
        offline: bool,
        skip: bool,
    ) {
        self.plan = plan;
        self.due = [false; LAYERS];
        self.actions = [Action::Skip; CASCADES];
        self.frames = self.frames.saturating_add(1);
        self.last_skip = skip;
        self.has_cast_actors = state.has_cast_actors;
        self.has_dynamic = std::array::from_fn(|k| state.dynamic_counts[k] > 0);
        self.wind = state.wind;
        let side = self.image.width;
        let allow_static = !offline;

        if !skip {
            // Near and far sun cascades (0, 1).
            for level in 0..2 {
                let sk = StaticKey::new(
                    frustums[level].clip,
                    sun,
                    self.scene_gen,
                    state.static_hashes[level],
                    state.static_counts[level],
                );
                let dk = DynamicKey {
                    hash: state.dynamic_hashes[level],
                    count: state.dynamic_counts[level],
                };
                let action = self.caches[level].decide(sk, dk, fresh, allow_static);
                if action == Action::BuildStaticAndCompose {
                    sun_pair.ensure_static(d, level);
                }
                self.actions[level] = action;
            }
            if self.actions[0] != Action::Skip {
                self.near_draws = self.near_draws.saturating_add(1);
            }
            if self.actions[1] != Action::Skip {
                self.far_draws = self.far_draws.saturating_add(1);
            }
            // Distant sun cascades (layers 0..plan.distant -> cascades 2..).
            for layer in 0..DISTANT {
                let k = 2 + layer;
                if layer >= plan.distant {
                    self.valid[layer] = false;
                    self.caches[k].invalidate();
                    continue;
                }
                if !frustums[k].active {
                    // Off-cadence frame with unchanged sun and scene generation:
                    // keep the held clip and depth texture so distant layers stay
                    // staggered and never collide on the same frame.
                    self.actions[k] = Action::Skip;
                    self.due[layer] = false;
                    continue;
                }
                let sk = StaticKey::new(
                    frustums[k].clip,
                    sun,
                    self.scene_gen,
                    state.static_hashes[k],
                    state.static_counts[k],
                );
                let dk = DynamicKey {
                    hash: state.dynamic_hashes[k],
                    count: state.dynamic_counts[k],
                };
                let action = self.caches[k].decide(sk, dk, fresh || !self.valid[layer], allow_static);
                if action == Action::BuildStaticAndCompose {
                    self.ensure_static(d, layer);
                }
                self.clip[layer] = frustums[k].clip;
                self.valid[layer] = true;
                self.due[layer] = action != Action::Skip;
                self.actions[k] = action;
                if self.due[layer] {
                    self.distant_draws[layer] = self.distant_draws[layer].saturating_add(1);
                }
            }
            // Detail sun cascade (layer DETAIL -> cascade 4).
            if !plan.detail {
                self.valid[DETAIL] = false;
                self.caches[DETAIL_CASCADE].invalidate();
            } else {
                let k = DETAIL_CASCADE;
                let sk = StaticKey::new(
                    frustums[k].clip,
                    sun,
                    self.scene_gen,
                    state.static_hashes[k],
                    state.static_counts[k],
                );
                let dk = DynamicKey {
                    hash: state.dynamic_hashes[k],
                    count: state.dynamic_counts[k],
                };
                let action = self.caches[k].decide(sk, dk, fresh || !self.valid[DETAIL], allow_static);
                if action == Action::BuildStaticAndCompose {
                    self.ensure_static(d, DETAIL);
                }
                self.clip[DETAIL] = frustums[k].clip;
                self.valid[DETAIL] = true;
                self.due[DETAIL] = action != Action::Skip;
                self.actions[k] = action;
                if self.due[DETAIL] {
                    self.detail_draws = self.detail_draws.saturating_add(1);
                }
            }
        } else {
            if !plan.detail {
                self.valid[DETAIL] = false;
            }
            for layer in plan.distant..DISTANT {
                self.valid[layer] = false;
            }
        }

        // A layer with no depth yet is left out rather than read as open sky.
        let ready = (0..plan.distant).take_while(|&layer| self.valid[layer]).count();
        f.cascade = [2 + ready as u32, plan.taps[0], plan.taps[1], self.valid[DETAIL] as u32];
        f.sun_wide = self.clip;
        f.cascade_pitch = vec4(f.grade.z, f.grade.w, Plan::width(0) / side as f32, Plan::width(1) / side as f32);
        let depth = |width: f32| 2. * cascades::reach(width) + 11. - 0.01;
        f.cascade_depth = vec4(246.99, 246.99, depth(Plan::width(0)), depth(Plan::width(1)));
        let mid = |reach: f32| (reach - 0.01) / (2. * reach + 11. - 0.01);
        f.cascade_mid = vec4(mid(118.), mid(118.), mid(cascades::reach(Plan::width(0))), mid(cascades::reach(Plan::width(1))));
        f.soft = vec4(0.035, 0.45, 0.5, DETAIL_WIDTH / side as f32);
        for layer in 0..LAYERS {
            if self.due[layer] {
                let mut data = *f;
                data.sun_near = self.clip[layer];
                q.write_buffer(&self.uniforms[layer], 0, bytemuck::bytes_of(&data));
            }
        }
    }
    pub fn record(
        &self,
        e: &mut w::CommandEncoder,
        geo: &Resources,
        p: &Programs,
        b: &[local_shadow::Binding],
        cast: &Cast,
        timer: Option<&crate::timing::Timer>,
    ) {
        for layer in 0..LAYERS {
            let cascade = 2 + layer;
            let action = self.actions[cascade];
            if action == Action::Skip {
                continue;
            }
            let detail = layer == DETAIL;
            let label = if detail { "detail sun cascade" } else { "distant sun cascade" };
            let ts = || timer.map(|c| c.render(crate::timing::Timer::lighting_pair(if detail { DETAIL_PAIR } else { 2 + layer })));
            let cast_actors = self.has_cast_actors[cascade];
            let has_dyn = self.has_dynamic[cascade];
            match action {
                Action::Skip => {}
                Action::Full => {
                    let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                        label: Some(label),
                        timestamp_writes: ts(),
                        color_attachments: &[],
                        depth_stencil_attachment: z_attach(&self.layers[layer]),
                        ..Default::default()
                    });
                    b[layer].draw_cascade_full(&mut pass, geo, p, cast, cascade, cast_actors);
                }
                Action::BuildStaticAndCompose => {
                    if let Some(static_layer) = &self.static_cache[layer] {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some(label),
                            timestamp_writes: ts(),
                            color_attachments: &[],
                            depth_stencil_attachment: z_attach(&static_layer.view),
                            ..Default::default()
                        });
                        b[layer].draw_cascade_static(&mut pass, geo, p, cascade, self.wind);
                    }
                    self.copy_static_to_live(e, layer);
                    if has_dyn {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some(label),
                            timestamp_writes: None,
                            color_attachments: &[],
                            depth_stencil_attachment: z_load(&self.layers[layer]),
                            ..Default::default()
                        });
                        b[layer].draw_cascade_dynamic(&mut pass, geo, p, cast, cascade, self.wind, cast_actors);
                    }
                }
                Action::ComposeOverStatic => {
                    self.copy_static_to_live(e, layer);
                    if has_dyn {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some(label),
                            timestamp_writes: ts(),
                            color_attachments: &[],
                            depth_stencil_attachment: z_load(&self.layers[layer]),
                            ..Default::default()
                        });
                        b[layer].draw_cascade_dynamic(&mut pass, geo, p, cast, cascade, self.wind, cast_actors);
                    }
                }
            }
        }
    }
    pub fn refresh_report(&self) -> Value {
        let mut last_layers = Vec::with_capacity(LAYERS + 2);
        if !self.last_skip && self.frames > 0 {
            if self.actions[0] != Action::Skip {
                last_layers.push("near");
            }
            if self.actions[1] != Action::Skip {
                last_layers.push("far");
            }
        }
        for (layer, name) in ["distant0", "distant1"].into_iter().enumerate().take(self.plan.distant) {
            if self.due[layer] {
                last_layers.push(name);
            }
        }
        if self.due[DETAIL] {
            last_layers.push("detail");
        }
        let total_passes = u64::from(self.near_draws)
            + u64::from(self.far_draws)
            + u64::from(self.detail_draws)
            + self.distant_draws.iter().map(|&n| u64::from(n)).sum::<u64>();
        let intervals = &[1, 1, self.plan.interval[0], self.plan.interval[1]][..self.plan.count() as usize];
        json!({
            "frames": self.frames,
            "nearDraws": self.near_draws,
            "farDraws": self.far_draws,
            "detailDraws": self.detail_draws,
            "distantDraws": &self.distant_draws[..self.plan.distant],
            "totalCascadePasses": total_passes,
            "passesPerFrame": if self.frames > 0 { total_passes as f64 / f64::from(self.frames) } else { 0.0 },
            "lastFramePasses": last_layers.len(),
            "lastFrameLayers": last_layers,
            "intervals": intervals,
            "detailInterval": if self.plan.detail { 1 } else { 0 },
        })
    }
    pub fn report(&self, near: f32, side: u32, pair_static_bytes: usize, clock: Option<&crate::timing::Timer>) -> Value {
        let mut report = cascades::report(&self.plan, near, side, self.image.width);
        report["bytes"] = json!(self.bytes());
        report["staticCacheBytes"] = json!(self.static_bytes() + pair_static_bytes);
        report["drawnLayers"] = json!((0..DISTANT).filter(|&l| self.due[l]).collect::<Vec<_>>());
        report["refresh"] = self.refresh_report();
        report["cachedLayers"] = json!((0..self.plan.distant).filter(|&l| self.valid[l] && !self.due[l]).collect::<Vec<_>>());
        report["actions"] = json!(self.actions.map(Action::name));
        if self.plan.detail {
            report["detail"]["drawn"] = json!(self.due[DETAIL]);
            report["detail"]["cached"] = json!(self.valid[DETAIL] && !self.due[DETAIL]);
            report["detail"]["bytes"] = json!((self.image.width * self.image.width * 4) as usize + std::mem::size_of::<Frame>());
            report["detail"]["timing"] = match clock.and_then(|c| c.lighting(DETAIL_PAIR)) {
                Some((frame, ms)) => json!({"frame":frame,"ms":ms,"source":"timestamp-query","includes":"the detail cascade's depth pass"}),
                None => json!({"unavailable":"No completed timestamp batch drew the detail cascade."}),
            };
        }
        let passes: Vec<_> = (0..self.plan.distant)
            .filter_map(|layer| {
                let (frame, ms) = clock?.lighting(2 + layer)?;
                Some(json!({"frame":frame,"cascade":2+layer,"ms":ms}))
            })
            .collect();
        report["timing"] = if passes.is_empty() {
            json!({"unavailable":"No completed timestamp batch drew a distant cascade."})
        } else {
            json!({"distant":passes,"source":"timestamp-query","includes":"depth passes of the distant cascades; filtering is part of the forward pass"})
        };
        report
    }
}
