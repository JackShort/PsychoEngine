//! Shared wgpu overlay. The browser supplies device events and a viewport,
//! never text metrics or layout. Gameplay sees only recorded semantic input.
use wgpu as w;

#[cfg_attr(not(feature = "portable-ui"), allow(dead_code))]
pub struct OverlayView<'a> {
    pub vp: [f32; 16],
    pub port: [u32; 4],
    pub depth: &'a w::TextureView,
    pub depth_offset: [f32; 2],
}

#[cfg(feature = "portable-ui")]
mod full {
use super::OverlayView;
use crate::render::{Renderer, planar::PlanarRenderer};
use crate::{Game, JsResult, err, gpu::*};
use interface::{
    Surface, Viewport,
    draw::{Atlas, DEFAULT_QUAD_CAPACITY, MAX_QUADS, PAGE, Quad},
};
use serde_json::{Value, json};
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use wgpu::{self as w, BufferUsages as B};
use world::elements::Elements;
pub struct Overlay {
    surface: Surface,
    plane: Option<interface::plane::Plane>,
    pub projection: [f32; 16],
    pub(crate) depth_offset: [f32; 2],
    /// Run the interface without drawing it, as for a headset frame.
    pub(crate) hidden: bool,
    /// The stable camera of the last scene draw, offline ones included.
    pub(crate) camera: [f32; 16],
    /// Leave it out of the frame, for a layer of its own.
    pub(crate) apart: bool,
    /// The interface alone over nothing, for a capture or a film.
    layer: Option<w::Texture>,
    pub plane_report: Value,
    atlas: Atlas,
    pipeline: w::RenderPipeline,
    surface_pipeline: Option<w::RenderPipeline>,
    format: w::TextureFormat,
    images: w::Texture,
    images_view: w::TextureView,
    glyphs: w::Texture,
    glyphs_view: w::TextureView,
    sampler: w::Sampler,
    quads: w::Buffer,
    quads_capacity: usize,
    screen: w::Buffer,
    /// Per-view `(quads, capacity, screen)` buffers lazily allocated only for multi-view/stereo
    /// frames (`views.len() > 1`) so single-view builds pay zero extra memory.
    view_buffers: Vec<(w::Buffer, usize, w::Buffer)>,
    diegetic: Option<interface::Diegetic>,
    viewport: Viewport,
    model: Value,
    time: f32,
    /// The list for screen readers and pages, and the focus it was sent with.
    elements: Elements,
    last: Option<String>,
    last_feedback_key: Option<(u32, u64, u64, String)>,
    cached_idle_feedback: String,
    uploaded_draw_version: Option<(u64, usize, usize)>,
    uploaded_screen: Option<[u32; 8]>,
    events: Vec<Value>,
    has_input: bool,
    result: String,
    /// See `output::shader_white`: 0 encodes, else linear times this.
    srgb: f32,
    pub elapsed: f64,
    /// What came of `ready`, and how long it took, until `record` asks.
    ran: Option<(JsResult<()>, f64)>,
}
const DISPLAY_BYTES: usize = 32;
fn max_quad_capacity(d: &w::Device) -> usize {
    let quad_bytes = std::mem::size_of::<Quad>();
    let by_storage = (d.limits().max_storage_buffer_binding_size as usize) / quad_bytes;
    let by_buffer = (d.limits().max_buffer_size as usize) / quad_bytes;
    MAX_QUADS.min(by_storage).min(by_buffer).max(1)
}
fn grow_quad_capacity(current: usize, needed: usize, max_cap: usize) -> usize {
    let target = needed.min(max_cap);
    let mut cap = current.max(DEFAULT_QUAD_CAPACITY.min(max_cap)).max(1);
    while cap < target && cap < max_cap {
        cap = cap.saturating_mul(2).min(max_cap);
    }
    cap.min(max_cap)
}
impl Overlay {
    pub(crate) fn memory(&self) -> usize {
        let mut buffers = self.quads_capacity * std::mem::size_of::<Quad>() + DISPLAY_BYTES;
        for &(_, cap, _) in &self.view_buffers {
            buffers += cap * std::mem::size_of::<Quad>() + DISPLAY_BYTES;
        }
        let texels = |t: &w::Texture| (t.width() * t.height() * t.depth_or_array_layers()) as usize;
        buffers + texels(&self.images) * 4 + texels(&self.glyphs)
    }
    fn ui_pipeline(d: &w::Device, format: w::TextureFormat, panels: bool) -> w::RenderPipeline {
        let source = if panels {
            concat!(
                include_str!("shaders/ui.wgsl"),
                "\n",
                include_str!("shaders/ui-surface.wgsl")
            )
        } else {
            include_str!("shaders/ui.wgsl")
        };
        let shader = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("portable UI"),
            source: w::ShaderSource::Wgsl(source.into()),
        });
        d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("interface"),
            layout: None,
            vertex: w::VertexState {
                module: &shader,
                entry_point: Some(if panels { "surfaceVertex" } else { "uiVertex" }),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(w::FragmentState {
                module: &shader,
                entry_point: Some(if panels {
                    "surfaceFragment"
                } else {
                    "uiFragment"
                }),
                compilation_options: Default::default(),
                targets: &[Some(w::ColorTargetState {
                    format,
                    blend: Some(w::BlendState::ALPHA_BLENDING),
                    write_mask: w::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
    fn images(d: &w::Device, [width, height]: [u32; 2]) -> JsResult<(w::Texture, w::TextureView)> {
        let limit = d.limits().max_texture_dimension_2d;
        if width.max(height) > limit {
            return Err(err(format!("UI atlas needs {width} x {height}, device supports {limit}")));
        }
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("UI images"),
            size: w::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        Ok((texture, view))
    }
    fn glyphs(d: &w::Device, pages: usize) -> (w::Texture, w::TextureView) {
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("UI glyphs"),
            size: w::Extent3d { width: PAGE, height: PAGE, depth_or_array_layers: pages.max(1) as u32 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: Some(w::TextureViewDimension::D2Array),
            view_formats: &[],
        });
        let view = texture.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        (texture, view)
    }
    pub fn create(d: &w::Device, format: w::TextureFormat, white: f32, packed: &[u8]) -> JsResult<Box<Self>> {
        let surface = Surface::load(packed).map_err(err)?;
        let atlas = Atlas::from_package(&surface.package).map_err(err)?;
        let (images, images_view) = Self::images(d, atlas.size())?;
        let (glyphs, glyphs_view) = Self::glyphs(d, atlas.pages());
        let pipeline = Self::ui_pipeline(d, format, false);
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let quads_capacity = DEFAULT_QUAD_CAPACITY.min(max_quad_capacity(d));
        let quads = empty(
            d,
            "UI draw list",
            B::COPY_DST | B::STORAGE,
            quads_capacity * std::mem::size_of::<Quad>(),
        );
        let screen = empty(d, "UI display", B::COPY_DST | B::UNIFORM, DISPLAY_BYTES);
        Ok(Box::new(Self {
            plane: surface.package.config.plane.clone(),
            projection: [0.; 16],
            depth_offset: [0.; 2],
            plane_report: Value::Null,
            surface,
            atlas,
            pipeline,
            surface_pipeline: None,
            format,
            images,
            images_view,
            glyphs,
            glyphs_view,
            sampler,
            quads,
            quads_capacity,
            screen,
            view_buffers: vec![],
            diegetic: None,
            viewport: Viewport::default(),
            model: json!({}),
            time: 0.,
            elements: Elements::default(),
            last: None,
            last_feedback_key: None,
            cached_idle_feedback: String::new(),
            uploaded_draw_version: None,
            uploaded_screen: None,
            events: vec![],
            has_input: false,
            hidden: false,
            camera: [0.; 16],
            layer: None,
            apart: false,
            result: String::new(),
            srgb: white,
            elapsed: 0.,
            ran: None,
        }))
    }
    /// Whether this interface draws a planar world rather than over a scene.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn planar(&self) -> bool {
        self.plane.is_some()
    }
    /// Take the next frame's model, viewport and events.
    pub(crate) fn frame(&mut self, data: &str) -> JsResult<()> {
        let f: Frame = world::parse_json(data).map_err(err)?;
        if !f.model.is_object() || f.events.len() + self.events.len() > 1024 {
            return Err(err("invalid UI frame"));
        }
        self.events.extend(f.events);
        self.time = f.time_ms;
        self.viewport = f.viewport;
        self.model = f.model;
        self.diegetic = f.diegetic;
        self.has_input = true;
        Ok(())
    }
    pub fn report(&self) -> Value {
        json!({"pass":"interface","gpuBytes":self.memory(),"cpuMs":self.elapsed,"draw":self.atlas.report(),"package":self.surface.package.digest,
          "projection":self.projection,"sceneDepthOffset":self.depth_offset,
       "nodes":self.surface.tree.nodes.len(),"timing":{"gpu":null,"reason":"No resolved timestamp sample"}})
    }
    fn prepare(&mut self, game: &Game, projection: [f32; 16], alpha: f32) -> JsResult<()> {
        let inputs = self.events.len();
        if let Err(error) = self.prepare_ui(game, projection, alpha, None) {
            let reason = crate::fault_text(&error)
                .unwrap_or_else(|| "UI frame failed".into());
            let Some(rejection) = self.surface.rollback(reason) else {
                return Err(error);
            };
            // Swaps never retain more than one prior view. Undo a bad handler
            // at the same frame and consume the entire offending input batch.
            self.events.clear();
            self.plane = self.surface.package.config.plane.clone();
            self.last = None;
            self.last_feedback_key = None;
            self.cached_idle_feedback.clear();
            self.uploaded_draw_version = None;
            self.prepare_ui(game, projection, alpha, Some((rejection, inputs)))?;
        }
        Ok(())
    }
    fn prepare_ui(
        &mut self,
        game: &Game,
        projection: [f32; 16],
        alpha: f32,
        rollback: Option<(Value, usize)>,
    ) -> JsResult<()> {
        let s = &game.run.state;
        let batch = self
            .plane
            .as_ref()
            .map(|p| {
                p.sample(
                    &game.project,
                    s,
                    alpha,
                    &self.viewport,
                    &self.surface.package.images,
                )
            })
            .transpose()
            .map_err(err)?;
        let projection = batch.as_ref().map_or(projection, |b| b.clip);
        self.projection = projection;
        // Device batches preserve order. A menu activated by one event may
        // replace its children before the next event is delivered.
        let events = std::mem::take(&mut self.events);
        let mut results = vec![];
        let mut errors = vec![];
        for e in events {
            match self.surface.event_in_scene(
                &e,
                game.project.game.terrain(),
                game.run.state.play.as_ref().map(|play| &play.physics),
            ) {
                Ok(value) => results.push(value),
                Err(reason) => {
                    errors.push(reason);
                    results.push(false);
                    continue;
                }
            }
            self.surface
                .update_with_world(
                    &self.model,
                    &game.run,
                    self.viewport.clone(),
                    self.time,
                    Some(projection),
                )
                .map_err(err)?;
        }
        self.surface
            .update_with_world(
                &self.model,
                &game.run,
                self.viewport.clone(),
                self.time,
                Some(projection),
            )
            .map_err(err)?;
        self.atlas.prepare(&self.surface).map_err(err)?;
        if self.surface.can_rollback() && self.atlas.dropped > 0 {
            return Err(err("replacement exceeds the UI atlas or draw budget"));
        }
        if let Some(batch) = batch {
            self.atlas.composite_plane(&batch).map_err(err)?;
            self.plane_report = batch.report();
        }
        let revision = self.surface.revision();
        let tree_version = self.surface.tree.version;
        let state_version = self.surface.state_version();
        let focus = &self.surface.router.input.focus;
        let idle_packet = rollback.is_none()
            && results.is_empty()
            && errors.is_empty()
            && !self.surface.has_commands();
        if idle_packet
            && self.last.is_some()
            && !self.cached_idle_feedback.is_empty()
            && self.last_feedback_key.as_ref().is_some_and(|(r, tv, sv, f)| {
                *r == revision && *tv == tree_version && *sv == state_version && f == focus
            })
        {
            self.result = self.cached_idle_feedback.clone();
            return Ok(());
        }
        let tree = &self.surface.tree;
        let elements = tree.elements(&self.elements);
        if !Arc::ptr_eq(&elements, &self.elements) {
            self.elements = elements;
            self.last = None;
        }
        // An entrance animation can lay out the initial button at zero
        // opacity. The first present is earlier than the first usable menu.
        let autofocus_pending = focus.is_empty()
            && tree.nodes.iter().any(|n| {
                n.flag("autofocus")
                    && n.focusable
                    && !n.disabled
                    && tree.in_scope(n)
                    && n.paint.visible
                    && n.alpha <= 0.001
                    && n.bounds.intersect(n.clip).area() > 0.
            });
        let mut packet = json!({"focus":focus,"locale":tree.viewport.locale,"autofocusPending":autofocus_pending,"input":results,"errors":errors,"modal":tree.modal.is_some(),
        "stack":tree.stack.iter().filter(|i|tree.nodes[**i].visible).map(|i|&tree.nodes[*i].id).collect::<Vec<_>>(),
        "editing":tree.get(focus).is_some_and(|n|n.edit_value.is_some()),"digest":self.surface.digest()});
        let focus_owned = focus.clone();
        packet["commands"] = json!(self.surface.take_commands());
        if idle_packet {
            self.cached_idle_feedback = packet.to_string();
            self.last_feedback_key =
                Some((revision, tree_version, state_version, focus_owned));
        } else {
            self.last_feedback_key = None;
        }
        if let Some((report, count)) = rollback {
            packet["input"] = json!(vec![true; count]);
            packet["errors"] = json!([report["reason"]]);
            packet["rollback"] = report;
        }
        self.result = packet.to_string();
        let focus = &self.surface.router.input.focus;
        if self.last.as_ref() != Some(focus) {
            self.last = Some(focus.clone());
            // The desktop takes the elements themselves.
            if cfg!(target_arch = "wasm32") {
                self.result.pop();
                self.result += ",\"semantics\":";
                self.result += &serde_json::to_string(&*self.elements).map_err(err)?;
                self.result.push('}');
            }
        }
        Ok(())
    }
    fn upload_patches(&mut self, d: &w::Device, q: &w::Queue) -> JsResult<()> {
        // A hot replacement (or rollback) may change the packing. Atlas
        // reset queues every sprite, so resize before uploading any patch.
        if [self.images.width(), self.images.height()] != self.atlas.size() {
            (self.images, self.images_view) = Self::images(d, self.atlas.size())?;
            self.uploaded_draw_version = None;
        }
        let layers = self.glyphs.depth_or_array_layers();
        let pages = self.atlas.pages().max(1) as u32;
        if layers != pages {
            let (glyphs, view) = Self::glyphs(d, self.atlas.pages());
            let mut commands = d.create_command_encoder(&Default::default());
            commands.copy_texture_to_texture(
                self.glyphs.as_image_copy(),
                glyphs.as_image_copy(),
                w::Extent3d { depth_or_array_layers: pages.min(layers), ..glyphs.size() },
            );
            q.submit([commands.finish()]);
            (self.glyphs, self.glyphs_view) = (glyphs, view);
        }
        for update in self.atlas.patches.drain(..) {
            let [width, height] = update.size;
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: if update.page.is_some() { &self.glyphs } else { &self.images },
                    mip_level: 0,
                    aspect: w::TextureAspect::All,
                    origin: w::Origin3d {
                        x: update.origin[0],
                        y: update.origin[1],
                        z: update.page.unwrap_or(0) as u32,
                    },
                },
                &update.pixels,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * if update.page.is_some() { 1 } else { 4 }),
                    rows_per_image: Some(height),
                },
                w::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn draw_batch(
        &mut self,
        d: &w::Device,
        q: &dyn crate::post::Mail,
        enc: &mut w::CommandEncoder,
        display: &w::TextureView,
        depth: &w::TextureView,
        view_logical: [f32; 2],
        depth_offset: [f32; 2],
        port: Option<[u32; 4]>,
        slot: usize,
        timestamp_writes: Option<w::RenderPassTimestampWrites<'_>>,
    ) {
        if self.atlas.quads.is_empty() {
            return;
        }
        let max_cap = max_quad_capacity(d);
        let needed = self.atlas.quads.len().saturating_add(self.atlas.panels.len());
        while slot > self.view_buffers.len() {
            let cap = grow_quad_capacity(0, needed, max_cap);
            let qb = empty(
                d,
                "UI view draw list",
                B::COPY_DST | B::STORAGE,
                cap * std::mem::size_of::<Quad>(),
            );
            let sb = empty(d, "UI view display", B::COPY_DST | B::UNIFORM, DISPLAY_BYTES);
            self.view_buffers.push((qb, cap, sb));
        }
        let slot_cap = if slot == 0 {
            if needed > self.quads_capacity && self.quads_capacity < max_cap {
                let new_cap = grow_quad_capacity(self.quads_capacity, needed, max_cap);
                self.quads = empty(
                    d,
                    "UI draw list",
                    B::COPY_DST | B::STORAGE,
                    new_cap * std::mem::size_of::<Quad>(),
                );
                self.quads_capacity = new_cap;
                self.uploaded_draw_version = None;
            }
            self.quads_capacity
        } else {
            let entry = &mut self.view_buffers[slot - 1];
            if needed > entry.1 && entry.1 < max_cap {
                let new_cap = grow_quad_capacity(entry.1, needed, max_cap);
                entry.0 = empty(
                    d,
                    "UI view draw list",
                    B::COPY_DST | B::STORAGE,
                    new_cap * std::mem::size_of::<Quad>(),
                );
                entry.1 = new_cap;
            }
            entry.1
        };
        let (quads_buf, screen_buf) = if slot == 0 {
            (&self.quads, &self.screen)
        } else {
            let (qb, _, sb) = &self.view_buffers[slot - 1];
            (qb, sb)
        };
        let panel_count = self.atlas.panels.len().min(slot_cap);
        let quad_count = self.atlas.quads.len().min(slot_cap.saturating_sub(panel_count));
        if quad_count == 0 {
            return;
        }
        let draw_sig = (self.atlas.draw_version, quad_count, panel_count);
        let need_quad_upload = slot != 0 || self.uploaded_draw_version != Some(draw_sig);
        let pipeline = if panel_count == 0 {
            &self.pipeline
        } else {
            if need_quad_upload {
                let offset = (slot_cap - panel_count) * std::mem::size_of::<Quad>();
                let tail = self.atlas.panels.len() - panel_count;
                q.write_late(
                    quads_buf,
                    offset as u64,
                    bytemuck::cast_slice(&self.atlas.panels[tail..]),
                );
            }
            let format = self.format;
            &*self
                .surface_pipeline
                .get_or_insert_with(|| Self::ui_pipeline(d, format, true))
        };
        if need_quad_upload {
            q.write_late(
                quads_buf,
                0,
                bytemuck::cast_slice(&self.atlas.quads[..quad_count]),
            );
            if slot == 0 {
                self.uploaded_draw_version = Some(draw_sig);
            }
        }
        let [w, h] = view_logical;
        let panel_shift = (MAX_QUADS - slot_cap) as f32;
        let screen_data = [
            1. / w,
            1. / h,
            self.srgb,
            self.plane.is_some() as u32 as f32,
            depth_offset[0],
            depth_offset[1],
            panel_shift,
            0.,
        ];
        let screen_bits = screen_data.map(f32::to_bits);
        if slot != 0 || self.uploaded_screen != Some(screen_bits) {
            q.write_late(screen_buf, 0, bytemuck::cast_slice(&screen_data));
            if slot == 0 {
                self.uploaded_screen = Some(screen_bits);
            }
        }
        let set = group(
            d,
            pipeline,
            &[
                buf(0, quads_buf),
                tex(1, &self.images_view),
                sample(2, &self.sampler),
                buf(3, screen_buf),
                tex(4, depth),
                tex(5, &self.glyphs_view),
            ],
        );
        let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("interface"),
            timestamp_writes,
            color_attachments: &[attach(display, self.plane.is_none())],
            ..Default::default()
        });
        if let Some([x, y, pw, ph]) = port {
            pass.set_viewport(x as f32, y as f32, pw as f32, ph as f32, 0., 1.);
            pass.set_scissor_rect(x, y, pw, ph);
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &set, &[]);
        pass.draw(0..6, 0..quad_count as u32);
    }
    /// Run the interface for the picture that `record` draws next. It needs the game and the
    /// camera and nothing of the picture, so this can come before or beside other work. What
    /// went wrong comes from `record`.
    pub(crate) fn ready(&mut self, game: &Game, projection: [f32; 16], alpha: f32) {
        if !self.has_input {
            return;
        }
        let start = crate::timestamp();
        let world_diegetic = self
            .diegetic
            .as_ref()
            .filter(|spec| spec.space == "world")
            .cloned();
        let done = self
            .surface
            .set_diegetic(world_diegetic)
            .map_err(err)
            .and_then(|_| self.prepare(game, projection, alpha));
        self.ran = Some((done, crate::timestamp() - start));
    }
    pub fn record(
        &mut self,
        game: &Game,
        d: &w::Device,
        q: &dyn crate::post::Mail,
        enc: &mut w::CommandEncoder,
        display: &w::TextureView,
        depth: &w::TextureView,
        projection: [f32; 16],
        alpha: f32,
        timestamp_writes: Option<w::RenderPassTimestampWrites<'_>>,
    ) -> JsResult<()> {
        if !self.has_input {
            return Ok(());
        }
        if self.ran.is_none() {
            self.ready(game, projection, alpha);
        }
        let start = crate::timestamp();
        let (done, took) = self.ran.take().unwrap_or((Ok(()), 0.));
        done?;
        self.upload_patches(d, q)?;
        if !self.atlas.quads.is_empty() && !self.hidden {
            let logical = self.viewport.logical();
            let offset = self.depth_offset;
            self.draw_batch(
                d,
                q,
                enc,
                display,
                depth,
                logical,
                offset,
                None,
                0,
                timestamp_writes,
            );
        }
        self.elapsed = took + crate::timestamp() - start;
        Ok(())
    }
    /// Render world-anchored (`world={[x,y,z]}`), world-surface (`surface={...}`),
    /// and diegetic 3D headset UI into every stereo eye or multi-view camera using
    /// each view's exact projection matrix, viewport, and depth buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn record_views(
        &mut self,
        game: &Game,
        d: &w::Device,
        q: &dyn crate::post::Mail,
        enc: &mut w::CommandEncoder,
        display: &w::TextureView,
        full_depth: &w::TextureView,
        views: &[OverlayView<'_>],
        stereo: bool,
        xr_rig: Option<&crate::stereo::Rig>,
        alpha: f32,
        mut timestamp_writes: Option<w::RenderPassTimestampWrites<'_>>,
    ) -> JsResult<()> {
        if !self.has_input || views.is_empty() {
            return Ok(());
        }
        let start = crate::timestamp();
        let world_diegetic = self.diegetic.as_ref().and_then(|spec| {
            if spec.space == "xr" {
                xr_rig.map(|rig| rig.place_diegetic(spec))
            } else {
                Some(spec.clone())
            }
        });
        self.surface.set_diegetic(world_diegetic).map_err(err)?;
        if let Some(rig) = xr_rig {
            transform_xr_events(&mut self.events, rig);
        }
        self.prepare(game, views[0].vp, alpha)?;
        self.upload_patches(d, q)?;
        let density = (self.viewport.pixel_ratio * self.viewport.scale).max(0.25);
        let mut next_slot = 0usize;
        if stereo || self.surface.tree.has_spatial() {
            for v in views {
                let view_logical = [
                    (v.port[2] as f32 / density).max(1.),
                    (v.port[3] as f32 / density).max(1.),
                ];
                self.atlas
                    .prepare_for_view(
                        &self.surface,
                        v.vp,
                        view_logical,
                        interface::DrawFilter::WorldOnly,
                    )
                    .map_err(err)?;
                self.upload_patches(d, q)?;
                if !self.atlas.quads.is_empty() {
                    let ts = timestamp_writes.take();
                    self.draw_batch(
                        d,
                        q,
                        enc,
                        display,
                        v.depth,
                        view_logical,
                        v.depth_offset,
                        Some(v.port),
                        next_slot,
                        ts,
                    );
                    next_slot += 1;
                }
            }
        }
        if !stereo {
            self.atlas
                .prepare_filtered(&self.surface, interface::DrawFilter::ScreenOnly)
                .map_err(err)?;
            self.upload_patches(d, q)?;
            if !self.atlas.quads.is_empty() {
                let logical = self.viewport.logical();
                let offset = self.depth_offset;
                let ts = timestamp_writes.take();
                self.draw_batch(
                    d,
                    q,
                    enc,
                    display,
                    full_depth,
                    logical,
                    offset,
                    None,
                    next_slot,
                    ts,
                );
            }
        }
        self.elapsed = crate::timestamp() - start;
        Ok(())
    }
}
fn transform_xr_events(events: &mut [Value], rig: &crate::stereo::Rig) {
    for event in events {
        let Some(ray) = event.get_mut("xrRay").and_then(Value::as_object_mut) else {
            continue;
        };
        if ray.get("space").and_then(Value::as_str) != Some("xr") {
            continue;
        }
        let read3 = |v: Option<&Value>| -> Option<[f32; 3]> {
            let a = v?.as_array()?;
            if a.len() != 3 {
                return None;
            }
            Some([
                a[0].as_f64()? as f32,
                a[1].as_f64()? as f32,
                a[2].as_f64()? as f32,
            ])
        };
        if let (Some(o), Some(d)) = (read3(ray.get("origin")), read3(ray.get("direction"))) {
            let (wo, wd) = rig.place_ray(o, d);
            ray.insert("origin".into(), json!(wo));
            ray.insert("direction".into(), json!(wd));
            ray.insert("space".into(), json!("world"));
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Frame {
    model: Value,
    viewport: Viewport,
    time_ms: f32,
    #[serde(default)]
    events: Vec<Value>,
    #[serde(default)]
    diegetic: Option<interface::Diegetic>,
}
macro_rules! interface_api {
    ($renderer:ident,$planar:expr) => {
        #[wasm_bindgen]
        impl $renderer {
            pub fn interface_load(&mut self, packed: &[u8]) -> JsResult<String> {
                if let Some(layer) = &mut self.overlay {
                    let v = layer.surface.replace(packed).map_err(err)?;
                    layer.plane = layer.surface.package.config.plane.clone();
                    layer.last = None;
                    layer.last_feedback_key = None;
                    layer.cached_idle_feedback.clear();
                    layer.uploaded_draw_version = None;
                    return Ok(v.to_string());
                }
                let overlay = Overlay::create(&self.device, self.config.format, self.surface_white(), packed)?;
                if overlay.plane.is_some() != $planar {
                    return Err(err("UI package does not match renderer mode"));
                }
                let info = overlay.report();
                self.overlay = Some(overlay);
                Ok(info.to_string())
            }
            /// Drop the interface, so that later frames draw none.
            pub fn interface_close(&mut self) {
                self.overlay = None;
            }
            pub fn interface_frame(&mut self, data: &str) -> JsResult<()> {
                self.overlay.as_mut().ok_or_else(|| err("no UI loaded"))?.frame(data)
            }
            /// Fast-path frame update when platform `model`, `viewport`,
            /// `diegetic` are unchanged and `events` is empty.
            pub fn interface_tick(&mut self, time_ms: f32) -> JsResult<()> {
                let layer = self.overlay.as_mut().ok_or_else(|| err("no UI loaded"))?;
                layer.time = time_ms;
                layer.has_input = true;
                Ok(())
            }
            pub fn interface_feedback(&mut self) -> String {
                self.overlay
                    .as_mut()
                    .map(|v| std::mem::take(&mut v.result))
                    .unwrap_or_default()
            }
            pub fn interface_tree(&self, start: usize, limit: usize, hidden: bool) -> String {
                self.overlay
                    .as_ref()
                    .map(|layer| layer.surface.inspect(start, limit, hidden).to_string())
                    .unwrap_or_default()
            }
            pub fn interface_item(&self, data: &str) -> JsResult<String> {
                let layer = self.overlay.as_ref().ok_or_else(|| err("no UI loaded"))?;
                let item = layer
                    .surface
                    .item(&world::parse_json(data).map_err(err)?)
                    .map_err(err)?;
                Ok(item.to_string())
            }
            pub fn interface_snapshot(&self) -> String {
                self.overlay
                    .as_ref()
                    .map(|layer| layer.surface.snapshot().to_string())
                    .unwrap_or_default()
            }
            pub fn interface_restore(&mut self, data: &str) -> JsResult<()> {
                let layer = self.overlay.as_mut().ok_or_else(|| err("no UI loaded"))?;
                layer
                    .surface
                    .restore(&world::parse_json(data).map_err(err)?)
                    .map_err(err)?;
                layer.last = None;
                layer.last_feedback_key = None;
                layer.cached_idle_feedback.clear();
                layer.uploaded_draw_version = None;
                Ok(())
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        impl $renderer {
            /// What the packets of a page call `semantics`.
            pub fn interface_elements(&self) -> Elements {
                self.overlay.as_ref().map(|layer| layer.elements.clone()).unwrap_or_default()
            }
        }
    };
}
interface_api!(Renderer, false);
interface_api!(PlanarRenderer, true);

/// The interface apart from the frame, for captures and films.
#[wasm_bindgen]
impl Renderer {
    /// Leave the loaded interface out of drawn frames.
    #[wasm_bindgen(setter)]
    pub fn set_interface_apart(&mut self, on: bool) {
        if let Some(layer) = &mut self.overlay {
            layer.apart = on;
        }
    }
    /// Run the interface for the committed tick with what `interface_frame`
    /// passed. With `show`, also draw it over nothing, behind the depth of
    /// the last scene draw, for `interface_pixels`.
    pub fn interface_layer(&mut self, game: &Game, alpha: f32, show: bool) -> JsResult<()> {
        let mut layer = self.overlay.take().ok_or_else(|| err("no UI loaded"))?;
        let done = self.interface_pass(&mut layer, game, alpha, show);
        self.overlay = Some(layer);
        done
    }
    /// The layer as rows of RGBA bytes, encoded for the display, its colour
    /// multiplied by its alpha: over a picture it is `rgb + (1 - a) * picture`.
    #[cfg(target_arch = "wasm32")]
    pub async fn interface_pixels(&self) -> JsResult<Vec<u8>> {
        self.layer_bytes().await
    }
}
impl Renderer {
    fn interface_pass(&self, layer: &mut Overlay, game: &Game, alpha: f32, show: bool) -> JsResult<()> {
        let size = w::Extent3d { width: self.config.width, height: self.config.height, depth_or_array_layers: 1 };
        if show && layer.layer.as_ref().is_none_or(|t| t.size() != size) {
            layer.layer = Some(self.device.create_texture(&w::TextureDescriptor {
                label: Some("interface layer"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: self.config.format,
                usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }));
        }
        let mut commands = self.device.create_command_encoder(&Default::default());
        layer.hidden = !show;
        let camera = layer.camera;
        let depth = self.scene_depth();
        // A step without a picture still needs a target to pass on.
        let target = layer.layer.as_ref().map(|t| t.create_view(&Default::default()));
        let target = if show { target.as_ref().unwrap() } else { depth };
        if show {
            commands.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("clear interface layer"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Store },
                })],
                ..Default::default()
            });
        }
        let done = layer.record(game, &self.device, &self.queue, &mut commands, target, depth, camera, alpha, None);
        layer.hidden = false;
        self.queue.submit([commands.finish()]);
        done
    }
    pub(crate) async fn layer_bytes(&self) -> JsResult<Vec<u8>> {
        let image = self.overlay.as_ref().and_then(|l| l.layer.clone()).ok_or_else(|| err("no interface layer drawn"))?;
        let (width, height) = (image.width(), image.height());
        let swap = match image.format() {
            w::TextureFormat::Bgra8Unorm => true,
            w::TextureFormat::Rgba8Unorm => false,
            other => return Err(err(format!("cannot read an interface layer in {other:?}"))),
        };
        let pitch = (width * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let output = empty(&self.device, "interface readback", B::COPY_DST | B::MAP_READ, (pitch * height) as usize);
        let mut commands = self.device.create_command_encoder(&Default::default());
        commands.copy_texture_to_buffer(
            image.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &output,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None },
            },
            image.size(),
        );
        self.queue.submit([commands.finish()]);
        let bytes = crate::render::mapped(&output).await?;
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for row in bytes.chunks_exact(pitch as usize) {
            out.extend_from_slice(&row[..(width * 4) as usize]);
        }
        if swap {
            out.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn xr_space_rays_transform_through_stereo_rig_to_world_space() {
        let rig = crate::stereo::Rig::from_camera([5.0, 2.0, 1.0], [5.0, 2.0, -4.0], 1.6).unwrap();
        let mut events = vec![
            json!({"type":"pointermove","xrRay":{"space":"xr","origin":[0.2,1.6,-0.3],"direction":[0.0,0.0,-1.0]}}),
            json!({"type":"pointerdown","xrRay":{"space":"world","origin":[1.0,1.0,1.0],"direction":[0.0,0.0,-1.0]}}),
        ];
        transform_xr_events(&mut events, &rig);
        assert_eq!(events[0]["xrRay"]["space"], "world");
        let o0 = events[0]["xrRay"]["origin"].as_array().unwrap();
        assert!((o0[0].as_f64().unwrap() - 5.2).abs() < 1e-4);
        assert!((o0[1].as_f64().unwrap() - 2.0).abs() < 1e-4);
        assert!((o0[2].as_f64().unwrap() - 0.7).abs() < 1e-4);
        // World-space rays are left untouched.
        assert_eq!(events[1]["xrRay"]["origin"], json!([1.0, 1.0, 1.0]));
    }
    #[test]
    fn frame_parses_optional_diegetic_panel() {
        let raw = json!({
            "model": {"phase": "paused"},
            "viewport": {"size": [1280, 720]},
            "timeMs": 120.0,
            "diegetic": {"space": "xr", "center": [0.0, 1.6, -1.5], "orientation": [0.0, 0.0, 0.0, 1.0],
                         "width": 1.6, "height": 0.9, "curvatureRadius": 2.0, "segments": 8}
        });
        let f: Frame = serde_json::from_value(raw).unwrap();
        let d = f.diegetic.unwrap();
        assert_eq!(d.space, "xr");
        assert_eq!(d.segments, 8);
        assert!(d.validate().is_ok());
    }
    #[test]
    fn dynamic_quad_buffer_grows_by_doubling_and_preserves_panel_tail_indices() {
        assert_eq!(grow_quad_capacity(DEFAULT_QUAD_CAPACITY, 100, MAX_QUADS), DEFAULT_QUAD_CAPACITY);
        assert_eq!(grow_quad_capacity(DEFAULT_QUAD_CAPACITY, 20_000, MAX_QUADS), 32_768);
        assert_eq!(grow_quad_capacity(32_768, 70_000, MAX_QUADS), 131_072);
        assert_eq!(grow_quad_capacity(131_072, 200_000, MAX_QUADS), MAX_QUADS);
        // Hardware storage limit clamps cleanly.
        assert_eq!(grow_quad_capacity(DEFAULT_QUAD_CAPACITY, 200_000, 65_536), 65_536);
        // Verify shader formula `u32(-d.x.w - 2. - screen.panelShift)` lands on `cap - 1 - panel_idx`
        // for every capacity from DEFAULT_QUAD_CAPACITY up to MAX_QUADS and every valid panel index.
        for cap in [DEFAULT_QUAD_CAPACITY, 32_768, 65_536, 131_072, MAX_QUADS] {
            let panel_shift = (MAX_QUADS - cap) as f32;
            for panel_idx in [0usize, 1, 31, 63, interface::panel::MAX_PANELS - 1] {
                let encoded_depth = -((MAX_QUADS + 1 - panel_idx) as f32);
                let decoded = (-encoded_depth - 2.0 - panel_shift) as u32 as usize;
                assert_eq!(decoded, cap - 1 - panel_idx, "cap={cap} panel={panel_idx}");
            }
        }
    }
}
}

#[cfg(feature = "portable-ui")]
pub use full::Overlay;

#[cfg(not(feature = "portable-ui"))]
mod stub {
    use super::OverlayView;
    use crate::render::{Renderer, planar::PlanarRenderer};
    use crate::{Game, JsResult, err};
    use serde_json::{Value, json};
    use wasm_bindgen::prelude::*;
    use wgpu as w;

    const DISABLED: &str = "portable UI requires the pe-ui plugin";

    pub struct Overlay {
        pub projection: [f32; 16],
        pub(crate) depth_offset: [f32; 2],
        pub(crate) hidden: bool,
        pub(crate) camera: [f32; 16],
        pub(crate) apart: bool,
        pub plane_report: Value,
        pub elapsed: f64,
    }

    impl Overlay {
        pub(crate) fn memory(&self) -> usize {
            0
        }
        pub fn create(
            _d: &w::Device,
            _format: w::TextureFormat,
            _white: f32,
            _packed: &[u8],
        ) -> JsResult<Box<Self>> {
            Err(err(DISABLED))
        }
        #[cfg(not(target_arch = "wasm32"))]
        pub(crate) fn planar(&self) -> bool {
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        pub(crate) fn frame(&mut self, _data: &str) -> JsResult<()> {
            Err(err(DISABLED))
        }
        pub fn report(&self) -> Value {
            json!({"pass":"interface","disabled":true,"reason":DISABLED})
        }
        pub(crate) fn ready(&mut self, _game: &Game, _projection: [f32; 16], _alpha: f32) {}
        #[allow(clippy::too_many_arguments)]
        pub fn record(
            &mut self,
            _game: &Game,
            _d: &w::Device,
            _q: &dyn crate::post::Mail,
            _enc: &mut w::CommandEncoder,
            _display: &w::TextureView,
            _depth: &w::TextureView,
            _projection: [f32; 16],
            _alpha: f32,
            _timestamp_writes: Option<w::RenderPassTimestampWrites<'_>>,
        ) -> JsResult<()> {
            Err(err(DISABLED))
        }
        #[allow(clippy::too_many_arguments)]
        pub fn record_views(
            &mut self,
            _game: &Game,
            _d: &w::Device,
            _q: &dyn crate::post::Mail,
            _enc: &mut w::CommandEncoder,
            _display: &w::TextureView,
            _full_depth: &w::TextureView,
            _views: &[OverlayView<'_>],
            _stereo: bool,
            _xr_rig: Option<&crate::stereo::Rig>,
            _alpha: f32,
            _timestamp_writes: Option<w::RenderPassTimestampWrites<'_>>,
        ) -> JsResult<()> {
            Err(err(DISABLED))
        }
    }

    macro_rules! interface_stub_api {
        ($renderer:ident) => {
            #[wasm_bindgen]
            impl $renderer {
                pub fn interface_load(&mut self, packed: &[u8]) -> JsResult<String> {
                    let _ = Overlay::create(
                        &self.device,
                        self.config.format,
                        self.surface_white(),
                        packed,
                    )?;
                    Err(err(DISABLED))
                }
                pub fn interface_close(&mut self) {
                    self.overlay = None;
                }
                pub fn interface_frame(&mut self, _data: &str) -> JsResult<()> {
                    Err(err(DISABLED))
                }
                pub fn interface_tick(&mut self, _time_ms: f32) -> JsResult<()> {
                    Err(err(DISABLED))
                }
                pub fn interface_feedback(&mut self) -> String {
                    String::new()
                }
                pub fn interface_tree(&self, _start: usize, _limit: usize, _hidden: bool) -> String {
                    String::new()
                }
                pub fn interface_item(&self, _data: &str) -> JsResult<String> {
                    Err(err(DISABLED))
                }
                pub fn interface_snapshot(&self) -> String {
                    String::new()
                }
                pub fn interface_restore(&mut self, _data: &str) -> JsResult<()> {
                    Err(err(DISABLED))
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            impl $renderer {
                pub fn interface_elements(&self) -> world::elements::Elements {
                    Default::default()
                }
            }
        };
    }
    interface_stub_api!(Renderer);
    interface_stub_api!(PlanarRenderer);

    #[wasm_bindgen]
    impl Renderer {
        #[wasm_bindgen(setter)]
        pub fn set_interface_apart(&mut self, on: bool) {
            if let Some(layer) = &mut self.overlay {
                layer.apart = on;
            }
        }
        pub fn interface_layer(&mut self, _game: &Game, _alpha: f32, _show: bool) -> JsResult<()> {
            Err(err(DISABLED))
        }
        #[cfg(target_arch = "wasm32")]
        pub async fn interface_pixels(&self) -> JsResult<Vec<u8>> {
            self.layer_bytes().await
        }
    }
    impl Renderer {
        pub(crate) async fn layer_bytes(&self) -> JsResult<Vec<u8>> {
            Err(err(DISABLED))
        }
    }
}

#[cfg(not(feature = "portable-ui"))]
pub use stub::Overlay;
