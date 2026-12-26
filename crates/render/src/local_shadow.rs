//! Reuse renderer depth pipelines so cutouts, skinned models, morphs and
//! terrain use their normal shadow geometry. Every view is a tile of one
//! depth atlas; shadows.rs decides which tiles to draw. Static casters can
//! live in a second, cached atlas, from which a tile is restored before the
//! casters that move draw over it.
use super::*;
use crate::shadows::{BOOK_BYTES, Camera, Caster, Draw, Move, Plan, TABLE_BYTES, Tables, book_bytes};
use crate::lighting::clusters::MAX_LAMPS;
use wgpu as w;

/// Depth copies between the atlas, the static cache and plugin layers.
#[derive(Clone)]
pub(super) struct Blits {
    clear: w::RenderPipeline,
    restore: w::RenderPipeline,
    export: w::RenderPipeline,
    moved: w::RenderPipeline,
}
impl Blits {
    pub(super) fn new(d: &Device) -> Self {
        let module = crate::gpu::module(d, "local shadow copies", world::wgsl!("shaders/local_blit.wgsl").into());
        let pipeline = |fs: &'static str| {
            crate::gpu::render(d, &module, fs.into(), move |d, module| d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(fs),
                layout: None,
                vertex: w::VertexState { module, entry_point: Some("cover"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(w::FragmentState { module, entry_point: Some(fs), compilation_options: Default::default(), targets: &[] }),
                primitive: Default::default(),
                depth_stencil: Some(w::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(w::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            }))
        };
        Self { clear: pipeline("clear_tile"), restore: pipeline("restore_tile"), export: pipeline("export_tile"), moved: pipeline("move_tile") }
    }
}
fn depth_texture(d: &Device, name: &'static str, side: u32, layers: u32, view: w::TextureViewDimension) -> (w::Texture, w::TextureView) {
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some(name),
        size: w::Extent3d { width: side, height: side, depth_or_array_layers: layers },
        dimension: w::TextureDimension::D2,
        format: DEPTH,
        mip_level_count: 1,
        sample_count: 1,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let sampled = texture.create_view(&w::TextureViewDescriptor { dimension: Some(view), ..Default::default() });
    (texture, sampled)
}
/// Static casters of every tile, drawn apart from those that move.
struct Cache {
    _texture: w::Texture,
    target: w::TextureView,
    restore: BindGroup,
}
impl Cache {
    fn new(d: &Device, blits: &Blits, side: u32) -> Self {
        let (texture, sampled) = depth_texture(d, "local static shadow depth", side, 1, w::TextureViewDimension::D2);
        let target = texture.create_view(&Default::default());
        let restore = group(d, &blits.restore, &[tex(0, &sampled)]);
        Self { _texture: texture, target, restore }
    }
}
/// The atlas texture, sampled as a one-layer array and drawn as a 2D target.
fn atlas_image(d: &Device, side: u32) -> (Image, w::TextureView) {
    let name = "local shadow depth";
    let (texture, view) = depth_texture(d, name, side, 1, w::TextureViewDimension::D2Array);
    let target = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2), ..Default::default() });
    (Image { name, width: side, height: side, bytes: (side * side * 4) as usize, texture, view }, target)
}
pub(super) struct Atlas {
    /// The atlas, viewed as a one-layer array for the existing bindings.
    pub image: Image,
    target: w::TextureView,
    cache: Option<Cache>,
    /// Fixed layers of the public plugin ABI, copied from atlas tiles.
    pub legacy: Image,
    legacy_layers: Vec<w::TextureView>,
    legacy_sources: Buffer,
    legacy_group: Option<BindGroup>,
    /// The shader's directory of views, binding 44.
    pub book: Buffer,
    /// The area highlight table and profile gains, binding 46.
    pub tables: Buffer,
    /// Spot light profiles, binding 45. They change with the project, as
    /// the atlas does, so they live here.
    pub profiles: crate::light_profiles::Profiles,
    pub plan: Plan,
    had_overflow_faces: bool,
    uniforms: Vec<Buffer>,
    blits: Blits,
}
/// Bind groups that draw casters into one light view.
pub(super) struct Binding {
    fixed: BindGroup,
    models: Option<BindGroup>,
    custom_opaque: std::collections::BTreeMap<u32, BindGroup>,
    custom_cutout: std::collections::BTreeMap<u32, BindGroup>,
}
impl Binding {
    /// Groups for the near sun depth pipelines, which take their light
    /// view from `sun_near` of the frame copy in `u`.
    pub fn new(
        d: &Device,
        p: &Programs,
        r: &Persistent,
        maps: &crate::materials::Materials,
        models: Option<&crate::visual::Visuals>,
        u: &Buffer,
    ) -> Self {
        let mut custom_opaque = std::collections::BTreeMap::new();
        let mut custom_cutout = std::collections::BTreeMap::new();
        if let Some(m) = models {
            for (master_id, active) in p.custom.active_iter() {
                let mp = &active.programs;
                let bu = mp.bindings;
                if let Some(pipe) = mp.shadow_opaque(0) {
                    let mut list = vec![
                        buf(0, u),
                        buf(14, &m.joints),
                        buf(15, &m.instances),
                        buf(26, &m.deltas), buf(60, &m.vertices),
                    ];
                    if bu.vertex_uses_params {
                        list.push(buf(16, &r.custom_materials.buffer));
                    }
                    custom_opaque.insert(master_id, group(d, pipe, &list));
                }
                if let Some(pipe) = mp.shadow_cutout(0) {
                    let mut list = vec![
                        buf(0, u),
                        sample(9, &p.tile),
                        tex(10, &maps.maps[0]),
                        buf(12, &maps.settings),
                        buf(14, &m.joints),
                        buf(15, &m.instances),
                        buf(26, &m.deltas), buf(60, &m.vertices),
                    ];
                    if bu.mask_uses_orm {
                        list.push(tex(11, &maps.maps[1]));
                    }
                    if bu.vertex_uses_params || bu.mask_uses_params {
                        list.push(buf(16, &r.custom_materials.buffer));
                    }
                    custom_cutout.insert(master_id, super::material_group(d, p, maps, pipe, &list));
                }
            }
        }
        Self {
            fixed: super::material_group(
                d,p,maps,
                &p.fixed[0],
                &[
                    buf(0, u),
                    sample(9, &p.tile),
                    tex(10, &maps.maps[0]),
                    buf(12, &maps.settings),
                ],
            ),
            models: p.visuals.as_ref().zip(models).map(|(g, m)| {
                let list = [
                    buf(0, u),
                    sample(9, &p.tile),
                    tex(10, &maps.maps[0]),
                    buf(12, &maps.settings),
                    buf(14, &m.joints),
                    buf(15, &m.instances),
                    buf(26, &m.deltas), buf(60, &m.vertices),
                ];
                super::material_group(d, p, maps, &g.shadow[0], &list)
            }),
            custom_opaque,
            custom_cutout,
        }
    }
    fn draw_custom_ranges(
        &self,
        pass: &mut w::RenderPass<'_>,
        v: &crate::visual::Visuals,
        p: &Programs,
        draws: &[crate::visual::Draw],
        ranges: &[crate::visual::CustomRange],
        near: Option<(&crate::shadows::Volume, bool)>,
    ) {
        if ranges.is_empty() {
            return;
        }
        for range in ranges {
            let Some(active) = p.custom.get(range.master) else { continue };
            let pair = if range.masked {
                active.programs.shadow_cutout(0).zip(self.custom_cutout.get(&range.master))
            } else {
                active.programs.shadow_opaque(0).zip(self.custom_opaque.get(&range.master))
            };
            let Some((pipe, bg)) = pair else { continue };
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            let draws = &draws[range.start..range.end];
            match near {
                Some((volume, moving)) => v.draw_near(pass, draws, volume, moving),
                None => v.draw_slice(pass, draws),
            }
        }
    }
    /// Clustered casters, or those near one lamp face that move or don't.
    fn draw_cuts<'r>(
        &self,
        pass: &mut w::RenderPass<'_>,
        v: &crate::visual::Visuals,
        p: &Programs,
        runs: impl Iterator<Item = &'r [crate::visual::CutDraw]>,
        near: Option<(&crate::shadows::Volume, bool)>,
    ) {
        for run in runs {
            let (master, masked) = (run[0].master, run[0].masked);
            let pair = if master == 0 {
                p.visuals.as_ref().map(|g| &g.shadow[0]).zip(self.models.as_ref())
            } else {
                p.custom.get(master).and_then(|active| {
                    if masked {
                        active.programs.shadow_cutout(0).zip(self.custom_cutout.get(&master))
                    } else {
                        active.programs.shadow_opaque(0).zip(self.custom_opaque.get(&master))
                    }
                })
            };
            let Some((pipe, bg)) = pair else { continue };
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bg, &[]);
            v.draw_shadow_cuts(pass, run, near);
        }
    }
    /// Terrain, instances and the models that hold still, for one lamp face.
    pub fn draw_static(&self, pass: &mut w::RenderPass<'_>, geo: &Resources, p: &Programs, volume: &crate::shadows::Volume) {
        pass.set_pipeline(&p.fixed[0]);
        pass.set_bind_group(0, &self.fixed, &[]);
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        pass.set_index_buffer(geo.shadow.slice(..), w::IndexFormat::Uint32);
        if geo.shadow_count > 0 {
            pass.draw_indexed(0..geo.shadow_count, 0, 0..1);
        }
        geo.instances.draw(pass, &geo.source, true);
        self.draw_models(pass, geo, p, volume, false);
    }
    /// The models near one lamp face, either those that move or the others.
    fn draw_models(&self, pass: &mut w::RenderPass<'_>, geo: &Resources, p: &Programs, volume: &crate::shadows::Volume, moving: bool) {
        if let Some(((v, program), binding)) = geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.models.as_ref()) {
            let builtin = v.builtin_shadow_draws();
            if !builtin.is_empty() {
                pass.set_pipeline(&program.shadow[0]);
                pass.set_bind_group(0, binding, &[]);
                v.draw_near(pass, builtin, volume, moving);
            }
            self.draw_custom_ranges(pass, v, p, v.shadow_draws_slice(), v.custom_shadow_ranges(), Some((volume, moving)));
            self.draw_cuts(pass, v, p, v.lamp_cuts(), Some((volume, moving)));
        }
    }
    /// Static casters of one frustum-culled sun cascade (distant or detail).
    pub fn draw_cascade_static(&self, pass: &mut w::RenderPass<'_>, geo: &Resources, p: &Programs, cascade: usize, wind: bool) {
        if !wind && (geo.shadow_count > 0 || geo.instances.count > 0) {
            pass.set_pipeline(&p.fixed[0]);
            pass.set_bind_group(0, &self.fixed, &[]);
            pass.set_vertex_buffer(0, geo.fixed.slice(..));
            pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
            if geo.shadow_count > 0 {
                pass.set_index_buffer(geo.shadow.slice(..), w::IndexFormat::Uint32);
                pass.draw_indexed(0..geo.shadow_count, 0, 0..1);
            }
            geo.instances.draw_cascade(pass, &geo.source, cascade);
        }
        if let Some(((v, program), binding)) = geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.models.as_ref()) {
            let builtin = v.builtin_cascade_draws(cascade, false);
            if !builtin.is_empty() {
                pass.set_pipeline(&program.shadow[0]);
                pass.set_bind_group(0, binding, &[]);
                v.draw_slice(pass, builtin);
            }
            self.draw_custom_ranges(pass, v, p, v.cascade_draws_slice(cascade, false), v.custom_cascade_ranges(cascade, false), None);
            self.draw_cuts(pass, v, p, v.cascade_cuts(cascade, false), None);
        }
    }
    /// Dynamic casters of one frustum-culled sun cascade (distant or detail).
    pub fn draw_cascade_dynamic(
        &self,
        pass: &mut w::RenderPass<'_>,
        geo: &Resources,
        p: &Programs,
        cascade: usize,
        wind: bool,
    ) {
        if wind && (geo.shadow_count > 0 || geo.instances.count > 0) {
            pass.set_pipeline(&p.fixed[0]);
            pass.set_bind_group(0, &self.fixed, &[]);
            pass.set_vertex_buffer(0, geo.fixed.slice(..));
            pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
            if geo.shadow_count > 0 {
                pass.set_index_buffer(geo.shadow.slice(..), w::IndexFormat::Uint32);
                pass.draw_indexed(0..geo.shadow_count, 0, 0..1);
            }
            geo.instances.draw_cascade(pass, &geo.source, cascade);
        }
        if let Some(((v, program), binding)) = geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.models.as_ref()) {
            let builtin = v.builtin_cascade_draws(cascade, true);
            if !builtin.is_empty() {
                pass.set_pipeline(&program.shadow[0]);
                pass.set_bind_group(0, binding, &[]);
                v.draw_slice(pass, builtin);
            }
            self.draw_custom_ranges(pass, v, p, v.cascade_draws_slice(cascade, true), v.custom_cascade_ranges(cascade, true), None);
            self.draw_cuts(pass, v, p, v.cascade_cuts(cascade, true), None);
        }
    }
    /// Both static and dynamic casters of one frustum-culled sun cascade in one pass.
    pub fn draw_cascade_full(
        &self,
        pass: &mut w::RenderPass<'_>,
        geo: &Resources,
        p: &Programs,
        cascade: usize,
    ) {
        if geo.shadow_count > 0 || geo.instances.count > 0 {
            pass.set_pipeline(&p.fixed[0]);
            pass.set_bind_group(0, &self.fixed, &[]);
            pass.set_vertex_buffer(0, geo.fixed.slice(..));
            pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
            if geo.shadow_count > 0 {
                pass.set_index_buffer(geo.shadow.slice(..), w::IndexFormat::Uint32);
                pass.draw_indexed(0..geo.shadow_count, 0, 0..1);
            }
            geo.instances.draw_cascade(pass, &geo.source, cascade);
        }
        if let Some(((v, program), binding)) = geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.models.as_ref()) {
            let b_static = v.builtin_cascade_draws(cascade, false);
            let b_dyn = v.builtin_cascade_draws(cascade, true);
            if !b_static.is_empty() || !b_dyn.is_empty() {
                pass.set_pipeline(&program.shadow[0]);
                pass.set_bind_group(0, binding, &[]);
                v.draw_slice(pass, b_static);
                v.draw_slice(pass, b_dyn);
            }
            self.draw_custom_ranges(pass, v, p, v.cascade_draws_slice(cascade, false), v.custom_cascade_ranges(cascade, false), None);
            self.draw_custom_ranges(pass, v, p, v.cascade_draws_slice(cascade, true), v.custom_cascade_ranges(cascade, true), None);
            self.draw_cuts(pass, v, p, v.cascade_cuts(cascade, false), None);
            self.draw_cuts(pass, v, p, v.cascade_cuts(cascade, true), None);
        }
    }
}
fn on_tile(pass: &mut w::RenderPass<'_>, d: &Draw) {
    let t = d.tile;
    pass.set_viewport(t.x as f32, t.y as f32, t.size as f32, t.size as f32, 0., 1.);
    pass.set_scissor_rect(t.x, t.y, t.size, t.size);
}
fn pose(d: &Device) -> Buffer {
    empty(d, "local shadow pose", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>())
}
fn load(view: &w::TextureView) -> Option<w::RenderPassDepthStencilAttachment<'_>> {
    Some(w::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
        stencil_ops: None,
    })
}
/// What the plan of the lamps' shadows reads of a frame.
pub struct View {
    camera: Camera,
    maps: bool,
    first: bool,
}
impl View {
    pub fn of(f: &Frame) -> Self {
        let eye = f.eye.truncate();
        Self {
            camera: Camera { eye, forward: (f.view.truncate() - eye).normalize_or_zero(), clip: f.clip, focal: f.lens.x.max(1.) },
            maps: f.shading[0] & crate::quality::LOCAL_MAPS != 0,
            first: f.counts[3] == 0,
        }
    }
    /// Only ordinary live play can omit the lamp caster lists. A capture,
    /// inspector or audit can ask for the geometry even when shading uses
    /// proxies. RenderPassCtx exposes the sun maps, light buffers and BVH,
    /// never the CPU caster lists for lamp maps. Installed render plugins
    /// (including ordinary particles) do not make this a diagnostic view.
    pub(super) fn needs_casters(&self, camera: &super::Camera, offline: bool, inspecting: bool) -> bool {
        self.maps || !camera.live || offline || inspecting || camera.audit || camera.debug != 0 || camera.tiles_only || camera.settle
    }
}
#[cfg(test)]
mod tests {
    use super::View;
    use super::super::{Camera, Frame, quality};

    #[test]
    fn only_unobserved_live_views_can_skip_lamp_casters() {
        let mut player = Camera { live: true, ..Default::default() };
        let mut frame = Frame::default();
        let view = |maps| {
            let mut request = quality::Overrides::default();
            request.local_shadow_maps = Some(maps);
            quality::Quality::new(true, false, &request, 900.).features
        };
        frame.shading[0] = view(false);
        let off = View::of(&frame);
        let ordinary = |camera: &Camera| off.needs_casters(camera, false, false);
        assert!(!ordinary(&player));
        assert!(off.needs_casters(&player, true, false));
        assert!(off.needs_casters(&player, false, true));
        assert!(ordinary(&Camera::default()));
        player.audit = true;
        assert!(ordinary(&player));
        player.audit = false;
        player.debug = 2;
        assert!(ordinary(&player));
        player.debug = 0;
        frame.shading[0] = view(true);
        assert!(View::of(&frame).needs_casters(&player, false, false));
    }
}
impl Atlas {
    pub fn new_with_edge(d: &Device, project: &world::Project, world: Option<&world::levels::stream::World>, tier: crate::tier::Tier, max_edge: u32, blits: &Blits) -> Self {
        let lights = project.scene.entities.iter().filter_map(|e| e.components.light.as_ref().map(|l| (e.id.clone(), l)));
        let ids = lights.clone().map(|(id, l)| (id, l.shadow.unwrap_or_default())).collect();
        // A spot has one face, a rectangle five and every other light six.
        let faces = |l: &world::Light| {
            use world::illumination::{Shadow, Source};
            if l.shadow != Some(Shadow::Map) { 0 } else if l.spot.is_some() { 1 } else if matches!(l.source, Some(Source::Rect { .. })) { 5 } else { 6 }
        };
        let cells = world.map(world::levels::stream::cell_lights).unwrap_or_default();
        let faces = lights.map(|(_, l)| faces(l)).chain(cells.iter().map(|(l, n)| faces(l) * (*n).min(MAX_LAMPS as u64) as usize)).sum::<usize>().min(6 * MAX_LAMPS);
        let budget = crate::shadows::Budget::with_edge(tier, max_edge.min(d.limits().max_texture_dimension_2d));
        let plan = Plan::with_budget(ids, budget, faces);
        let (image, target) = atlas_image(d, plan.edge);
        let (edge, layers) = (plan.budget.legacy.0, plan.legacy.len().max(1) as u32);
        let legacy_name = "local shadow plugin layers";
        let (legacy_texture, legacy_view) = depth_texture(d, legacy_name, edge, layers, w::TextureViewDimension::D2Array);
        let legacy_layers = (0..layers)
            .map(|layer| {
                legacy_texture.create_view(&w::TextureViewDescriptor {
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    dimension: Some(w::TextureViewDimension::D2),
                    ..Default::default()
                })
            })
            .collect();
        let uniforms = (0..plan.slots()).map(|_| pose(d)).collect();
        // Frames upload only the views they use. The tables are written once.
        let profiles = crate::light_profiles::Profiles::new(d, project, world, tier);
        let book = upload(d, "local shadow book", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::slice::from_ref(&*plan.book));
        let tables = Tables { lobes: crate::shadows::lobe_cells(), gains: profiles.gains() };
        let tables = upload(d, "lamp tables", w::BufferUsages::UNIFORM, std::slice::from_ref(&tables));
        let legacy_sources = empty(d, "local shadow plugin sources", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, 16 * crate::shadows::LEGACY);
        let legacy_group = (!plan.legacy.is_empty()).then(|| group(d, &blits.export, &[tex(1, &image.view), buf(2, &legacy_sources)]));
        Self {
            image,
            target,
            cache: None,
            legacy: Image { name: legacy_name, width: edge, height: edge, bytes: (edge * edge * 4 * layers) as usize, texture: legacy_texture, view: legacy_view },
            legacy_layers,
            legacy_sources,
            legacy_group,
            book,
            tables,
            profiles,
            uniforms,
            plan,
            had_overflow_faces: false,
            blits: blits.clone(),
        }
    }
    /// Lift the limits of live play on the faces of one frame. Returns whether
    /// the bindings have to be made anew.
    pub fn film(&mut self, d: &Device) -> bool {
        self.plan.film();
        let before = self.uniforms.len();
        self.uniforms.resize_with(self.plan.slots().max(before), || pose(d));
        self.uniforms.len() > before
    }
    pub fn cache_bytes(&self) -> usize {
        self.cache.as_ref().map_or(0, |_| self.image.bytes)
    }
    /// Depth maps alone, live and saved: what the shadow pool counts.
    pub fn depth_bytes(&self) -> usize {
        self.image.bytes + self.cache_bytes()
    }
    pub fn bytes(&self) -> usize {
        self.image.bytes + self.cache_bytes() + self.legacy.bytes + BOOK_BYTES + TABLE_BYTES + self.uniforms.len() * std::mem::size_of::<Frame>() + self.profiles.bytes()
    }
    pub fn bind(
        &self,
        d: &Device,
        p: &Programs,
        r: &Persistent,
        maps: &crate::materials::Materials,
        models: Option<&crate::visual::Visuals>,
    ) -> Vec<Binding> {
        self.uniforms.iter().map(|u| Binding::new(d, p, r, maps, models, u)).collect()
    }
    /// Decide which faces draw in this frame. `prepare` then sends that.
    pub fn plan(&mut self, view: &View, lights: &[Radiance], [still, moving]: [&[Caster]; 2], wind: bool, overrides: bool, skip: bool, offline: bool) {
        // An exposure gives out the tiles anew.
        if offline && view.first {
            self.plan.clear();
        }
        self.plan.plan(lights, &view.camera, still, moving, wind, !offline, overrides, skip, view.maps, false);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        d: &Device,
        q: &dyn crate::post::Mail,
        f: &mut Frame,
        lights: &[Radiance],
        clusters: &crate::lighting::clusters::Clusters,
        cluster_words: &Buffer,
        offline: bool,
    ) {
        self.profiles.upload(q);
        if !offline && f.shading[2] > 0 {
            clusters.budget_mesh_lamps(&mut self.plan.modes, lights, crate::lighting::clusters::MAX_MESH_LAMPS_PER_CELL);
        }
        if self.plan.cache && self.cache.is_none() {
            self.cache = Some(Cache::new(d, &self.blits, self.plan.edge));
        }
        let legacy = self.plan.legacy.iter().flatten().count();
        f.shadow_clip = self.plan.legacy_matrices;
        f.shadow_pitch = vec4(if legacy > 0 { 1. / self.legacy.width as f32 } else { 0. }, 1.45, 0.48, 1. / self.plan.edge as f32);
        for (i, mode) in self.plan.modes.iter().enumerate() {
            if *mode == 0 {
                continue;
            }
            let mut v = (*mode as u32) << 24;
            for (j, layer) in self.plan.legacy_slots[i].iter().enumerate() {
                v |= (*layer as u32 & 15) << (4 * j);
            }
            f.shadow_slots[i / 128][i / 4 % 32][i % 4] = v;
        }
        q.write_late(&self.book, 0, &bytemuck::bytes_of(&*self.plan.book)[..book_bytes(self.plan.views)]);
        let faces_off = crate::lighting::clusters::WORDS + crate::decals::WORDS;
        let views_off = faces_off + crate::shadows::EXTRA_FACE_WORDS;
        f.shadow_book = [faces_off as u32, views_off as u32, self.plan.views as u32, 0];
        if self.plan.overflow_faces_used || self.had_overflow_faces {
            q.write_late(cluster_words, (faces_off * 4) as u64, bytemuck::cast_slice(&self.plan.extra_faces));
            self.had_overflow_faces = self.plan.overflow_faces_used;
        }
        if self.plan.views > crate::shadows::UNIFORM_VIEWS {
            let extra_n = self.plan.views - crate::shadows::UNIFORM_VIEWS;
            q.write_late(cluster_words, (views_off * 4) as u64, bytemuck::cast_slice(&self.plan.extra_views[..extra_n]));
        }
        let mut written = vec![false; self.uniforms.len()];
        for face in self.plan.updates.iter().chain(&self.plan.compositions) {
            if std::mem::replace(&mut written[face.slot], true) {
                continue;
            }
            let mut data = *f;
            data.sun_near = face.clip;
            data.sun = (-face.axis).extend(0.);
            q.write(&self.uniforms[face.slot], 0, bytemuck::bytes_of(&data));
        }
        if !self.plan.exports.is_empty() {
            let mut sources = [Vec4::ZERO; crate::shadows::LEGACY];
            for (layer, tile, _) in &self.plan.exports {
                sources[*layer] = vec4(tile.x as f32, tile.y as f32, tile.size as f32 / self.legacy.width as f32, 0.);
            }
            q.write(&self.legacy_sources, 0, bytemuck::cast_slice(&sources));
        }
    }
    /// Take up the edge the last frame's plan asked for, before this frame
    /// records anything: a new atlas, and static cache if there is one,
    /// with every tile that fits copied to its new place. The old images
    /// live on in groups built earlier until those are dropped. True when
    /// every group that binds the atlas must be built again, which the
    /// caller does before any view of this frame binds it.
    pub fn resize(&mut self, d: &Device, q: &Queue) -> bool {
        let Some(moves) = self.plan.apply_resize() else { return false };
        let side = self.plan.edge;
        let (image, target) = atlas_image(d, side);
        let cache = self.cache.as_ref().map(|_| Cache::new(d, &self.blits, side));
        if !moves.is_empty() {
            let mut e = d.create_command_encoder(&w::CommandEncoderDescriptor { label: Some("local shadow resize") });
            self.carry(d, &mut e, &moves, &self.target, &target);
            if let (Some(old), Some(new)) = (&self.cache, &cache) {
                self.carry(d, &mut e, &moves, &old.target, &new.target);
            }
            q.submit([e.finish()]);
        }
        self.legacy_group = self.legacy_group.as_ref().map(|_| group(d, &self.blits.export, &[tex(1, &image.view), buf(2, &self.legacy_sources)]));
        (self.image, self.target, self.cache) = (image, target, cache);
        true
    }
    /// Copy each moved tile from `from` to its new place in `to`.
    fn carry(&self, d: &Device, e: &mut w::CommandEncoder, moves: &[Move], from: &w::TextureView, to: &w::TextureView) {
        // As many as the table of local_blit.wgsl holds.
        const MOVES: usize = 2048;
        let parts = moves.chunks(MOVES).map(|moves| {
            let mut offsets = vec![Vec4::ZERO; MOVES];
            for (offset, (a, b)) in offsets.iter_mut().zip(moves) {
                let scale = (a.size / b.size) as f32;
                *offset = vec4(a.x as f32 - b.x as f32 * scale, a.y as f32 - b.y as f32 * scale, scale, 0.);
            }
            let table = upload(d, "local shadow moves", w::BufferUsages::UNIFORM, &offsets);
            (moves, group(d, &self.blits.moved, &[tex(0, from), buf(3, &table)]))
        });
        let parts = parts.collect::<Vec<_>>();
        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("local shadow move"),
            color_attachments: &[],
            depth_stencil_attachment: load(to),
            ..Default::default()
        });
        pass.set_pipeline(&self.blits.moved);
        for (moves, bind) in &parts {
            pass.set_bind_group(0, bind, &[]);
            for (k, (_, t)) in moves.iter().enumerate() {
                pass.set_viewport(t.x as f32, t.y as f32, t.size as f32, t.size as f32, 0., 1.);
                pass.set_scissor_rect(t.x, t.y, t.size, t.size);
                pass.draw(0..3, k as u32..k as u32 + 1);
            }
        }
    }
    /// Whether this frame draws or copies any local shadow depth.
    pub fn busy(&self) -> bool {
        !self.plan.updates.is_empty() || !self.plan.compositions.is_empty() || !self.plan.exports.is_empty()
    }
    pub fn record(
        &self,
        e: &mut w::CommandEncoder,
        geo: &Resources,
        p: &Programs,
        b: &[Binding],
        timer: Option<&crate::timing::Timer>,
    ) {
        let plan = &self.plan;
        if !plan.updates.is_empty() {
            let target = self.cache.as_ref().filter(|_| plan.cache).map_or(&self.target, |c| &c.target);
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("local shadow static depth"),
                timestamp_writes: timer.map(|c| c.render(18)),
                color_attachments: &[],
                depth_stencil_attachment: load(target),
                ..Default::default()
            });
            for face in &plan.updates {
                on_tile(&mut pass, face);
                pass.set_pipeline(&self.blits.clear);
                pass.draw(0..3, 0..1);
                b[face.slot].draw_static(&mut pass, geo, p, &face.volume);
            }
        }
        if let Some(cache) = self.cache.as_ref().filter(|_| !plan.compositions.is_empty()) {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("local shadow composition"),
                timestamp_writes: timer.map(|c| c.render(19)),
                color_attachments: &[],
                depth_stencil_attachment: load(&self.target),
                ..Default::default()
            });
            for face in &plan.compositions {
                on_tile(&mut pass, face);
                pass.set_pipeline(&self.blits.restore);
                pass.set_bind_group(0, &cache.restore, &[]);
                pass.draw(0..3, 0..1);
                b[face.slot].draw_models(&mut pass, geo, p, &face.volume, true);
            }
        }
        if let Some(copy) = &self.legacy_group {
            for (i, (layer, _, _)) in plan.exports.iter().enumerate() {
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("local shadow plugin layer"),
                    timestamp_writes: timer.filter(|_| i == 0).map(|c| c.render(20)),
                    color_attachments: &[],
                    depth_stencil_attachment: load(&self.legacy_layers[*layer]),
                    ..Default::default()
                });
                pass.set_pipeline(&self.blits.export);
                pass.set_bind_group(0, copy, &[]);
                let layer = *layer as u32;
                pass.draw(0..3, layer..layer + 1);
            }
        }
    }
    pub fn report(&self, clock: Option<&crate::timing::Timer>) -> Value {
        let mut info = self.plan.report();
        info["bytes"] = json!(self.bytes());
        info["depthBytes"] = json!(self.image.bytes);
        info["staticBytes"] = json!(self.cache_bytes());
        info["pluginBytes"] = json!(self.legacy.bytes);
        info["bookBytes"] = json!(BOOK_BYTES);
        info["overflowBookBytes"] = json!(crate::shadows::OVERFLOW_WORDS * 4);
        info["tableBytes"] = json!(TABLE_BYTES);
        info["profiles"] = self.profiles.report();
        // The atlas and its static cache at the profile's largest edge,
        // plus every plugin layer at once.
        let (edge, (side, layers)) = (self.plan.budget.edge as usize, self.plan.budget.legacy);
        info["budgetBytes"] = json!(2 * edge * edge * 4 + (side * side) as usize * layers * 4);
        info["pluginResolution"] = json!(self.legacy.width);
        let stages = ["static", "composition", "plugin"];
        info["timings"] = json!((0..crate::shadows::UPDATES).filter_map(|i|{
            let (frame,ms)=clock?.extension(6+i)?;
            Some(json!({"frame":frame,"updateIndex":i,"stage":stages[i],"gpu":ms,"unit":"ms","source":"timestamp-query"}))
        }).collect::<Vec<_>>());
        if info["timings"].as_array().is_some_and(Vec::is_empty) {
            info["timingUnavailable"] = json!(if clock.is_none() {
                "No timestamp queries"
            } else {
                "No measured update in the latest resolved frame"
            });
        }
        info
    }
}
