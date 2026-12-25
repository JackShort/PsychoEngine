//! Wider sun cascades and the detail cascade as layers of one depth array,
//! plus dirty-state and static/dynamic split caching across all five sun
//! cascades (`near`, `far`, `distant[0]`, `distant[1]`, `detail`).
use super::*;
use crate::shadow_cache::{Budget, Policy};
use crate::sun_tiles::{Casters, Moved, Parts, Shift, SunTiles, Turn};
use crate::cascades::{
    self, Action, CASCADES, CascadeCache, DETAIL, DETAIL_CASCADE, DETAIL_WIDTH, DISTANT,
    DynamicKey, Eye, Frustum, Gather, Held, LAYERS, Near, Plan, RefreshInput, RefreshReason, StaticKey,
};
use wgpu as w;

/// Timestamp pair of the detail cascade's depth pass.
const DETAIL_PAIR: usize = 7;

/// The far cascade draws plants that sway in every third frame. In between
/// they move by a small part of its texel, 7 cm in the standard profile.
const SWAY_TURNS: u32 = 3;

struct StaticLayer {
    texture: w::Texture,
    view: w::TextureView,
    bytes: usize,
}

/// Combined per-cascade shadow caster fingerprints gathered from visuals,
/// prototype instances, and fixed terrain shadow mesh.
#[derive(Clone, Copy, Default)]
pub(crate) struct ShadowState {
    pub static_hashes: [u64; CASCADES],
    pub static_counts: [u32; CASCADES],
    /// The static fingerprints without the casters' detail levels.
    pub static_places: [u64; CASCADES],
    /// Of static casters that are not among the models of the scene.
    pub others: [u64; CASCADES],
    pub dynamic_hashes: [u64; CASCADES],
    pub dynamic_counts: [u32; CASCADES],
    pub wind_hashes: [u64; CASCADES],
    pub non_wind_dynamic_hashes: [u64; CASCADES],
    /// Whether wind moves the plants of each cascade.
    pub wind: [bool; CASCADES],
}

/// Per-frame sun cascade frustums plus snapped geometry metadata used to
/// explain whether a refresh followed camera movement vs sun movement.
#[derive(Clone, Copy, Default)]
pub(crate) struct FrustumPlan {
    pub frustums: [Frustum; CASCADES],
    pub centers: [[u32; 3]; CASCADES],
    pub widths: [u32; CASCADES],
    pub cadence_due: [bool; CASCADES],
    pub suns: [Vec3; CASCADES],
    /// Views of the near, far and detail cascade, or `None` in a frame
    /// without shadow maps.
    near: Option<[Near; 3]>,
    /// The view stays for a while, so still casters are worth keeping.
    lasts: [bool; CASCADES],
    /// Finer than the picture can show, so neither drawn nor read.
    left_out: [bool; CASCADES],
}
impl FrustumPlan {
    /// Draw and shade the frame with the views of the near and far cascade.
    pub fn bind(&self, f: &mut Frame, side: u32) {
        if let Some([near, ..]) = self.near {
            let clip = |k: usize| if self.left_out[k] { cascades::NOWHERE } else { self.frustums[k].clip };
            (f.sun_near, f.sun_far, f.grade.z) = (clip(0), clip(1), near.width / side as f32);
        }
    }
}

pub(super) struct Distant {
    pub image: Image,
    layers: Vec<w::TextureView>,
    static_cache: [Option<StaticLayer>; CASCADES],
    policy: Policy,
    pub tiles: SunTiles,
    /// What of each wide map to clear in the kept depth, and to put back in the live one.
    parts: [[Option<Parts>; 2]; DISTANT],
    /// What of each kept depth goes on into a view that has moved.
    moved: [Option<Moved>; DISTANT],
    uniforms: Vec<Buffer>,
    /// Light view each layer was last drawn with. Shading keeps using it
    /// until the layer's next turn.
    pub clip: [Mat4; LAYERS],
    valid: [bool; LAYERS],
    held: [Held; DISTANT],
    /// The frame that last gathered the still casters of each layer.
    kept: [u32; DISTANT],
    near: Option<[Near; 3]>,
    /// Layers that require GPU work (render or static restore) this frame.
    pub due: [bool; LAYERS],
    /// Per-cascade action for all 5 sun cascades (0=near, 1=far, 2..3=distant, 4=detail).
    pub actions: [Action; CASCADES],
    /// Explicit refresh/skip explanations for all 5 sun cascades.
    pub reasons: [Vec<RefreshReason>; CASCADES],
    caches: [CascadeCache; CASCADES],
    pub scene_gen: u64,
    pub has_dynamic: [bool; CASCADES],
    pub wind: [bool; CASCADES],
    pub plan: Plan,
    left_out: [bool; CASCADES],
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
                | w::TextureUsages::COPY_SRC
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
            static_cache: std::array::from_fn(|_| None),
            policy: Policy::default(),
            tiles: SunTiles::default(),
            parts: Default::default(),
            moved: Default::default(),
            uniforms,
            clip: [Mat4::IDENTITY; LAYERS],
            valid: [false; LAYERS],
            held: [Held { center: Vec3::ZERO, sun: Vec3::Y }; DISTANT],
            kept: [0; DISTANT],
            near: None,
            due: [false; LAYERS],
            actions: [Action::Skip; CASCADES],
            reasons: std::array::from_fn(|_| vec![RefreshReason::ColdStart]),
            caches: [CascadeCache::default(); CASCADES],
            scene_gen: 0,
            has_dynamic: [false; CASCADES],
            wind: [false; CASCADES],
            plan: Plan::new(false, false, false, false),
            left_out: [false; CASCADES],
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
        let label = "sun static depth pool";
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC | w::TextureUsages::COPY_DST | w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        self.static_cache[layer] = Some(StaticLayer { texture, view, bytes: (side * side * 4) as usize });
    }
    pub fn static_view(&self, cascade: usize) -> &w::TextureView {
        &self.static_cache[cascade].as_ref().expect("assigned static shadow").view
    }
    pub fn copy_static_to_live(&self, e: &mut w::CommandEncoder, cascade: usize, target: &w::Texture, layer: usize) {
        let src = self.static_cache[cascade].as_ref().expect("assigned static shadow");
        let side = self.image.width;
        e.copy_texture_to_texture(
            w::TexelCopyTextureInfo {
                texture: &src.texture,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyTextureInfo {
                texture: target,
                mip_level: 0,
                origin: w::Origin3d { x: 0, y: 0, z: layer as u32 },
                aspect: w::TextureAspect::All,
            },
            w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        );
    }
    /// Keep what the live map of a wide cascade shows.
    fn keep_live(&self, e: &mut w::CommandEncoder, layer: usize) {
        let to = self.static_cache[2 + layer].as_ref().expect("assigned static shadow");
        let from = w::TexelCopyTextureInfo { origin: w::Origin3d { x: 0, y: 0, z: layer as u32 }, ..self.image.texture.as_image_copy() };
        e.copy_texture_to_texture(from, to.texture.as_image_copy(), to.texture.size());
    }
    pub fn static_bytes(&self) -> usize {
        self.static_cache.iter().flatten().map(|s| s.bytes).sum()
    }
    pub fn live_bytes(&self) -> usize {
        self.image.bytes + self.uniforms.len() * std::mem::size_of::<Frame>()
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
    /// the exact clip matrices used to rasterize them. `eye` is the camera if
    /// it is the only one that will look at the cascades.
    #[allow(clippy::too_many_arguments)]
    pub fn frustums(
        &self,
        plan: Plan,
        eye: Option<Eye>,
        pair_side: u32,
        near_width: f32,
        center: Vec3,
        detail: Vec3,
        sun: Vec3,
        frame: u32,
        fresh: bool,
        offline: bool,
        skip: bool,
    ) -> FrustumPlan {
        let fresh = fresh || offline;
        let mut out = FrustumPlan { suns: [sun; CASCADES], ..Default::default() };
        if skip {
            return out;
        }
        let side = self.image.width;
        if let Some(eye) = eye.filter(|_| !offline) {
            let widths = [near_width, 148., Plan::width(0), Plan::width(1)];
            let texels = std::array::from_fn(|k| if k < plan.count() as usize { widths[k] / [pair_side, side][k / 2] as f32 } else { 0. });
            out.left_out = eye.leaves_out(texels, widths, self.left_out);
        }
        let mut views = [(center, near_width), (center, 148.), (detail, DETAIL_WIDTH)].map(|(c, w)| Near::new(c, sun, w));
        let mut taken = false;
        for (i, (k, side)) in [(0, pair_side), (1, pair_side), (DETAIL_CASCADE, side)].into_iter().enumerate() {
            if k == DETAIL_CASCADE && !plan.detail {
                continue;
            }
            if let Some(old) = self.near.filter(|_| !fresh) {
                views[i] = old[i].next(views[i], side, plan.taps[1] > 0, taken);
                taken |= views[i].sun != old[i].sun;
            }
            let view = views[i];
            if out.left_out[k] {
                continue;
            }
            out.frustums[k] = Frustum::from_clip(view.clip(side));
            out.centers[k] = view.center.to_array().map(f32::to_bits);
            out.widths[k] = view.width.to_bits();
            out.suns[k] = view.sun;
            out.lasts[k] = view.lasts;
        }
        out.near = Some(views);
        for layer in (0..plan.distant).filter(|&layer| !out.left_out[2 + layer]) {
            let cadence_turn = plan.due(layer, frame, false);
            // After it was left out, its depth is of long ago.
            let changed = self.left_out[2 + layer] || self.caches[2 + layer].scene_changed(self.scene_gen);
            let width = Plan::width(layer);
            let held = (!fresh && self.valid[layer]).then_some(self.held[layer]);
            if let Some(view) = Held::next(held, Held { center, sun }, width, side, cadence_turn || changed) {
                let clip = cascades::matrix(view.center, view.sun, width, side, cascades::reach(width));
                out.frustums[2 + layer] = Frustum::from_clip(clip);
                out.frustums[2 + layer].calm = !offline;
                out.lasts[2 + layer] = !offline;
                out.centers[2 + layer] = view.center.to_array().map(f32::to_bits);
                out.suns[2 + layer] = view.sun;
                out.widths[2 + layer] = width.to_bits();
                out.cadence_due[2 + layer] = cadence_turn;
            } else if self.caches[2 + layer].keeps_still() {
                out.frustums[2 + layer] = Frustum::between(self.clip[layer], self.kept[layer]);
            }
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
        budget: Budget,
        plan: Plan,
        fp: &FrustumPlan,
        frame: u32,
        state: &ShadowState,
        casters: [Casters<'_>; DISTANT],
        programs: &crate::sun_tiles::Programs,
        cut_or_reset: bool,
        offline: bool,
        skip: bool,
    ) {
        let frustums = &fp.frustums;
        let fresh = cut_or_reset || offline;
        self.plan = plan;
        self.left_out = fp.left_out;
        self.due = [false; LAYERS];
        self.actions = [Action::Skip; CASCADES];
        self.reasons = std::array::from_fn(|_| Vec::new());
        self.frames = self.frames.saturating_add(1);
        self.last_skip = skip;
        self.near = fp.near.or(self.near);
        self.has_dynamic = std::array::from_fn(|k| state.dynamic_counts[k] > 0);
        self.wind = state.wind;
        let side = self.image.width;
        let active = [true, true, plan.distant > 0, plan.distant > 1, plan.detail];
        for layer in 0..LAYERS {
            if !active[2 + layer] {
                self.valid[layer] = false;
                self.caches[2 + layer].invalidate();
            }
        }
        // Simulate the dirty-state decision first. Only cascades whose static
        // depth can actually be reused this frame compete for a new slot.
        // Held distant layers retain their live state between scheduled turns.
        let mut trial = self.caches;
        let mut want = [false; CASCADES];
        let mut turns: [Option<Turn>; DISTANT] = Default::default();
        for k in 0..CASCADES {
            if skip {
                self.reasons[k].push(RefreshReason::SkipMaps);
                continue;
            }
            if !active[k] {
                self.reasons[k].push(RefreshReason::Disabled);
                continue;
            }
            if fp.left_out[k] {
                self.reasons[k].push(RefreshReason::FinerThanPicture);
                continue;
            }
            if !frustums[k].active {
                self.reasons[k].push(RefreshReason::CadenceHold);
                continue;
            }
            let dk = DynamicKey {
                hash: state.dynamic_hashes[k],
                count: state.dynamic_counts[k],
            };
            if frustums[k].gather == Gather::Movers {
                let decision = trial[k].follow(dk, state.wind_hashes[k], state.non_wind_dynamic_hashes[k]);
                want[k] = true;
                self.actions[k] = decision.action;
                self.reasons[k] = decision.reasons;
                self.due[k - 2] = decision.action != Action::Skip;
                continue;
            }
            let sk = StaticKey::new(
                frustums[k].clip,
                fp.suns[k],
                self.scene_gen,
                state.static_hashes[k],
                state.static_counts[k],
            );
            let force = fresh || (k >= 2 && !self.valid[k - 2]);
            // In the same view a wide map draws only what changed, and in one that has moved
            // on also what came into it.
            let turn = k.checked_sub(2).filter(|&layer| layer < DISTANT && !force).and_then(|layer| {
                let shift = match trial[k].moved(&sk, state.others[k]) {
                    Some(from) => Some(Shift::between(&from, &frustums[k].clip, side)?),
                    None if trial[k].keeps(&sk, state.others[k]) => None,
                    None => return None,
                };
                self.tiles.look(layer, casters[layer].stills, shift)
            });
            let decision = if let Some(turn) = turn {
                let some = !turn.tiles.is_empty() || turn.shift.is_some();
                turns[k - 2] = some.then_some(turn);
                trial[k].renew(sk, some, state.static_places[k], dk, state.wind_hashes[k], state.non_wind_dynamic_hashes[k])
            } else {
                trial[k].decide_explained(RefreshInput {
                    static_key: sk,
                    dynamic_key: dk,
                    center_bits: fp.centers[k],
                    width_bits: fp.widths[k],
                    wind_hash: state.wind_hashes[k],
                    non_wind_hash: state.non_wind_dynamic_hashes[k],
                    force_full: force,
                    cut_or_reset,
                    offline,
                    allow_static_cache: !offline,
                    held: fp.lasts[k],
                    places: state.static_places[k],
                    others: state.others[k],
                    sway_turns: if k == 1 && !offline { SWAY_TURNS } else { 0 },
                    cadence_due: fp.cadence_due[k],
                })
            };
            want[k] = matches!(
                decision.action,
                Action::BuildStaticAndCompose | Action::ComposeOverStatic | Action::PatchStaticAndCompose
            );
            self.actions[k] = decision.action;
            self.reasons[k] = decision.reasons;
            if k >= 2 {
                self.clip[k - 2] = frustums[k].clip;
                self.valid[k - 2] = true;
                if k - 2 < DISTANT {
                    self.kept[k - 2] = frame;
                    self.held[k - 2] = Held { center: Vec3::from_array(fp.centers[k].map(f32::from_bits)), sun: fp.suns[k] };
                }
                self.due[k - 2] = decision.action != Action::Skip;
            }
        }

        let prev_owners = self.policy.owners();
        let keep = self.policy.assign(budget, active.map(|on| on && !offline && !skip), want);
        // Evict before allocating. Transfer identical depth textures directly
        // between cascades so priority changes never transiently grow the pool.
        let mut free: [Option<StaticLayer>; CASCADES] = std::array::from_fn(|_| None);
        let mut n = 0;
        for k in 0..CASCADES {
            if !keep[k] {
                if let Some(layer) = self.static_cache[k].take() {
                    free[n] = Some(layer);
                    n += 1;
                }
                if frustums[k].gather == Gather::Movers {
                    // The live depth stays as it is until the next turn.
                    trial[k] = self.caches[k];
                    trial[k].release_static();
                    self.actions[k] = Action::Skip;
                    self.due[k - 2] = false;
                    self.reasons[k] = vec![RefreshReason::BudgetEvicted];
                    continue;
                }
                trial[k].release_static();
                if want[k] {
                    // Both Full and Compose leave exactly the same live keys.
                    self.actions[k] = Action::Full;
                    if prev_owners[k] {
                        self.reasons[k].push(RefreshReason::BudgetEvicted);
                    }
                    self.reasons[k].push(RefreshReason::BudgetMiss);
                }
            }
        }
        for k in 0..CASCADES {
            if self.actions[k] == Action::BuildStaticAndCompose && self.static_cache[k].is_none() {
                if n > 0 {
                    n -= 1;
                    self.static_cache[k] = free[n].take();
                } else {
                    self.ensure_static(d, k);
                }
            }
            debug_assert_eq!(trial[k].has_static_texture, self.static_cache[k].is_some());
        }
        self.tiles.begin();
        (self.parts, self.moved) = Default::default();
        for (layer, casters) in casters.into_iter().enumerate() {
            let k = 2 + layer;
            match self.actions[k] {
                Action::Skip => continue,
                Action::Full => {
                    self.tiles.forget(layer);
                    continue;
                }
                Action::BuildStaticAndCompose => self.tiles.build(layer, casters.stills),
                Action::PatchStaticAndCompose => {
                    if let Some(turn) = turns[layer].take() {
                        self.parts[layer][0] = Parts::new(d, programs, &turn.tiles.rects(), side, None);
                        self.moved[layer] = turn.shift.map(|shift| Moved::new(d, programs, &shift, self.static_view(k)));
                        self.tiles.renew(layer, turn);
                    }
                }
                Action::ComposeOverStatic => {}
            }
            self.tiles.lay(layer, casters.movers);
            if let Some(back) = &self.tiles.back[layer] {
                self.parts[layer][1] = Parts::new(d, programs, back, side, Some(self.static_view(k)));
            }
        }
        self.caches = trial;
        self.policy.record(self.actions);
        self.near_draws = self.near_draws.saturating_add(u32::from(self.actions[0] != Action::Skip));
        self.far_draws = self.far_draws.saturating_add(u32::from(self.actions[1] != Action::Skip));
        self.detail_draws = self.detail_draws.saturating_add(u32::from(self.due[DETAIL]));
        for layer in 0..DISTANT {
            self.distant_draws[layer] = self.distant_draws[layer].saturating_add(u32::from(self.due[layer]));
        }

        // A layer with no depth yet is left out rather than read as open sky.
        let ready = (0..plan.distant).take_while(|&layer| self.valid[layer] || fp.left_out[2 + layer]).count();
        f.cascade = [2 + ready as u32, plan.taps[0], plan.taps[1], self.valid[DETAIL] as u32];
        f.sun_wide = std::array::from_fn(|layer| if fp.left_out[2 + layer] { cascades::NOWHERE } else { self.clip[layer] });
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
                if frustums[2 + layer].calm {
                    data.weather.x = 0.;
                }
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
        timer: Option<&crate::timing::Timer>,
        far: &dyn Fn(&mut w::RenderPass<'_>, usize),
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
            let has_dyn = self.has_dynamic[cascade];
            // The kept depth where the live map differs from it, and what moves over that.
            let compose = |e: &mut w::CommandEncoder, timestamp_writes, copied: bool| {
                let known = self.tiles.back.get(layer).is_some_and(Option::is_some);
                let parts = self.parts.get(layer).and_then(|p| p[1].as_ref());
                if !known && !copied {
                    self.copy_static_to_live(e, cascade, &self.image.texture, layer);
                }
                if !has_dyn && parts.is_none() {
                    return;
                }
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some(label),
                    timestamp_writes,
                    color_attachments: &[],
                    depth_stencil_attachment: z_load(&self.layers[layer]),
                    ..Default::default()
                });
                if let Some(parts) = parts {
                    parts.restore(&mut pass, &p.sun_tiles);
                }
                if has_dyn {
                    b[layer].draw_cascade_dynamic(&mut pass, geo, p, cascade, self.wind[cascade]);
                }
            };
            match action {
                Action::Skip => {}
                Action::Full => {
                    let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                        label: Some(label),
                        timestamp_writes: ts(),
                        color_attachments: &[],
                        depth_stencil_attachment: z_attach_shadow(&self.layers[layer]),
                        ..Default::default()
                    });
                    b[layer].draw_cascade_full(&mut pass, geo, p, cascade);
                    far(&mut pass, cascade);
                }
                Action::BuildStaticAndCompose => {
                    {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some(label),
                            timestamp_writes: ts(),
                            color_attachments: &[],
                            depth_stencil_attachment: z_attach_shadow(self.static_view(cascade)),
                            ..Default::default()
                        });
                        b[layer].draw_cascade_static(&mut pass, geo, p, cascade, self.wind[cascade]);
                        far(&mut pass, cascade);
                    }
                    compose(e, None, false);
                }
                Action::PatchStaticAndCompose => {
                    let parts = self.parts.get(layer).and_then(|p| p[0].as_ref());
                    let moved = self.moved.get(layer).and_then(Option::as_ref);
                    if let Some(moved) = moved {
                        // The live map takes in what goes on, and the kept depth is a copy of that.
                        {
                            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                                label: Some(label),
                                timestamp_writes: ts(),
                                color_attachments: &[],
                                depth_stencil_attachment: z_attach_shadow(&self.layers[layer]),
                                ..Default::default()
                            });
                            moved.draw(&mut pass, &p.sun_tiles);
                            if let Some(parts) = parts {
                                parts.clear(&mut pass, &p.sun_tiles);
                                b[layer].draw_cascade_static(&mut pass, geo, p, cascade, self.wind[cascade]);
                                far(&mut pass, cascade);
                            }
                        }
                        self.keep_live(e, layer);
                    } else if let Some(parts) = parts {
                        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                            label: Some(label),
                            timestamp_writes: ts(),
                            color_attachments: &[],
                            depth_stencil_attachment: z_load(self.static_view(cascade)),
                            ..Default::default()
                        });
                        parts.clear(&mut pass, &p.sun_tiles);
                        b[layer].draw_cascade_static(&mut pass, geo, p, cascade, self.wind[cascade]);
                        far(&mut pass, cascade);
                    }
                    compose(e, None, moved.is_some());
                }
                Action::ComposeOverStatic => compose(e, ts(), false),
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
            "staticCache": self.policy.report(self.static_bytes()),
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
    pub fn report(&self, near: f32, side: u32, clock: Option<&crate::timing::Timer>) -> Value {
        let mut report = cascades::report(&self.plan, near, side, self.image.width);
        let live = self.live_bytes() + 2 * side as usize * side as usize * 4;
        report["liveBytes"] = json!(live);
        report["bytes"] = json!(live + self.static_bytes());
        report["staticCacheBytes"] = json!(self.static_bytes());
        report["drawnLayers"] = json!((0..DISTANT).filter(|&l| self.due[l]).collect::<Vec<_>>());
        report["refresh"] = self.refresh_report();
        report["cachedLayers"] = json!((0..self.plan.distant).filter(|&l| self.valid[l] && !self.due[l]).collect::<Vec<_>>());
        report["actions"] = json!(self.actions.map(Action::name));
        report["reasons"] = json!(
            self.reasons
                .iter()
                .map(|r| r.iter().map(|reason| reason.as_str()).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        );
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
