//! Shared wgpu overlay. The browser supplies device events and a viewport,
//! never text metrics or layout. Gameplay sees only recorded semantic input.
use crate::render::{Renderer, planar::PlanarRenderer};
use crate::{Game, JsResult, err, gpu::*};
use interface::{
    Surface, Viewport,
    draw::{Atlas, EDGE, MAX_QUADS, Quad},
};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use wgpu::{self as w, BufferUsages as B};
pub struct Overlay {
    surface: Surface,
    plane: Option<interface::plane::Plane>,
    pub projection: [f32; 16],
    pub(crate) depth_offset: [f32; 2],
    /// Run the interface without drawing it, as for a headset frame.
    pub(crate) hidden: bool,
    pub plane_report: Value,
    atlas: Atlas,
    pipeline: w::RenderPipeline,
    surface_pipeline: Option<w::RenderPipeline>,
    format: w::TextureFormat,
    texture: w::Texture,
    view: w::TextureView,
    sampler: w::Sampler,
    quads: w::Buffer,
    screen: w::Buffer,
    viewport: Viewport,
    model: Value,
    time: f32,
    last: String,
    events: Vec<Value>,
    has_input: bool,
    result: String,
    srgb: bool,
    pub elapsed: f64,
}
const DISPLAY_BYTES: usize = 32;
pub const MEMORY: usize =
    MAX_QUADS * std::mem::size_of::<Quad>() + (EDGE * EDGE * 4) as usize + DISPLAY_BYTES;
impl Overlay {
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
    pub fn create(d: &w::Device, format: w::TextureFormat, packed: &[u8]) -> JsResult<Self> {
        let surface = Surface::load(packed).map_err(err)?;
        let pipeline = Self::ui_pipeline(d, format, false);
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("UI atlas"),
            size: w::Extent3d {
                width: EDGE,
                height: EDGE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let quads = empty(
            d,
            "UI draw list",
            B::COPY_DST | B::STORAGE,
            MAX_QUADS * std::mem::size_of::<Quad>(),
        );
        let screen = empty(d, "UI display", B::COPY_DST | B::UNIFORM, DISPLAY_BYTES);
        Ok(Self {
            plane: surface.package.config.plane.clone(),
            projection: [0.; 16],
            depth_offset: [0.; 2],
            plane_report: Value::Null,
            surface,
            atlas: Atlas::default(),
            pipeline,
            surface_pipeline: None,
            format,
            texture,
            view,
            sampler,
            quads,
            screen,
            viewport: Viewport::default(),
            model: json!({}),
            time: 0.,
            last: String::new(),
            events: vec![],
            has_input: false,
            hidden: false,
            result: String::new(),
            srgb: matches!(
                format,
                w::TextureFormat::Rgba8UnormSrgb | w::TextureFormat::Bgra8UnormSrgb
            ),
            elapsed: 0.,
        })
    }
    pub fn report(&self) -> Value {
        json!({"pass":"interface","gpuBytes":MEMORY,"cpuMs":self.elapsed,"draw":self.atlas.report(),"package":self.surface.package.digest,
          "projection":self.projection,"sceneDepthOffset":self.depth_offset,
       "nodes":self.surface.tree.nodes.len(),"timing":{"gpu":null,"reason":"No resolved timestamp sample"}})
    }
    fn prepare(&mut self, game: &Game, projection: [f32; 16], alpha: f32) -> JsResult<()> {
        let inputs = self.events.len();
        if let Err(error) = self.prepare_ui(game, projection, alpha, None) {
            let reason = error
                .as_string()
                .unwrap_or_else(|| "UI frame failed".into());
            let Some(rejection) = self.surface.rollback(reason) else {
                return Err(error);
            };
            // Swaps never retain more than one prior view. Undo a bad handler
            // at the same frame and consume the entire offending input batch.
            self.events.clear();
            self.plane = self.surface.package.config.plane.clone();
            self.last.clear();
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
        interface::bind_world(&mut self.model, &game.run);
        // Device batches preserve order. A menu activated by one event may
        // replace its children before the next event is delivered.
        let events = std::mem::take(&mut self.events);
        let mut results = vec![];
        let mut errors = vec![];
        for e in events {
            match self.surface.event_in_scene(
                &e,
                game.project.game.terrain(),
                game.run.state.host().map(|play| &play.physics),
            ) {
                Ok(value) => results.push(value),
                Err(reason) => {
                    errors.push(reason);
                    results.push(false);
                    continue;
                }
            }
            self.surface
                .update(
                    &self.model,
                    self.viewport.clone(),
                    self.time,
                    Some(projection),
                )
                .map_err(err)?;
        }
        self.surface
            .update(
                &self.model,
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
        let tree = &self.surface.tree;
        let focus = &self.surface.router.input.focus;
        let sem = tree.semantics();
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
        let key = world::fingerprint(&(&sem, focus));
        let mut packet = json!({"focus":focus,"locale":tree.viewport.locale,"autofocusPending":autofocus_pending,"input":results,"errors":errors,"modal":tree.modal.is_some(),
        "stack":tree.stack.iter().filter(|i|tree.nodes[**i].visible).map(|i|&tree.nodes[*i].id).collect::<Vec<_>>(),
        "editing":tree.get(focus).is_some_and(|n|n.edit_value.is_some()),"digest":self.surface.digest()});
        if key != self.last {
            packet["semantics"] = json!(sem);
            self.last = key
        }
        packet["commands"] = json!(self.surface.take_commands());
        if let Some((report, count)) = rollback {
            packet["input"] = json!(vec![true; count]);
            packet["errors"] = json!([report["reason"]]);
            packet["rollback"] = report;
        }
        self.result = packet.to_string();
        Ok(())
    }
    pub fn record(
        &mut self,
        game: &Game,
        d: &w::Device,
        q: &w::Queue,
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
        let start = crate::timestamp();
        self.prepare(game, projection, alpha)?;
        for update in self.atlas.patches.drain(..) {
            let [width, height] = update.size;
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    aspect: w::TextureAspect::All,
                    origin: w::Origin3d {
                        x: update.origin[0],
                        y: update.origin[1],
                        z: 0,
                    },
                },
                &update.pixels,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
                w::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        if !self.atlas.quads.is_empty() && !self.hidden {
            let pipeline = if self.atlas.panels.is_empty() {
                &self.pipeline
            } else {
                let offset = (MAX_QUADS - self.atlas.panels.len()) * std::mem::size_of::<Quad>();
                q.write_buffer(
                    &self.quads,
                    offset as u64,
                    bytemuck::cast_slice(&self.atlas.panels),
                );
                let format = self.format;
                &*self
                    .surface_pipeline
                    .get_or_insert_with(|| Self::ui_pipeline(d, format, true))
            };
            q.write_buffer(&self.quads, 0, bytemuck::cast_slice(&self.atlas.quads));
            let [w, h] = self.viewport.logical();
            q.write_buffer(
                &self.screen,
                0,
                bytemuck::cast_slice(&[
                    1. / w,
                    1. / h,
                    self.srgb as u32 as f32,
                    self.plane.is_some() as u32 as f32,
                    self.depth_offset[0],
                    self.depth_offset[1],
                    0.,
                    0.,
                ]),
            );
            let set = group(
                d,
                pipeline,
                &[
                    buf(0, &self.quads),
                    tex(1, &self.view),
                    sample(2, &self.sampler),
                    buf(3, &self.screen),
                    tex(4, depth),
                ],
            );
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("interface"),
                timestamp_writes,
                color_attachments: &[attach(display, self.plane.is_none())],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &set, &[]);
            pass.draw(0..6, 0..self.atlas.quads.len() as u32);
        }
        self.elapsed = crate::timestamp() - start;
        Ok(())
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
}
macro_rules! interface_api {
    ($renderer:ident,$planar:expr) => {
        #[wasm_bindgen]
        impl $renderer {
            pub fn interface_load(&mut self, packed: &[u8]) -> JsResult<String> {
                if let Some(layer) = &mut self.overlay {
                    let v = layer.surface.replace(packed).map_err(err)?;
                    layer.plane = layer.surface.package.config.plane.clone();
                    layer.last.clear();
                    return Ok(v.to_string());
                }
                let overlay = Overlay::create(&self.device, self.config.format, packed)?;
                if overlay.plane.is_some() != $planar {
                    return Err(err("UI package does not match renderer mode"));
                }
                let info = overlay.report();
                self.overlay = Some(overlay);
                Ok(info.to_string())
            }
            pub fn interface_frame(&mut self, data: &str) -> JsResult<()> {
                let layer = self.overlay.as_mut().ok_or_else(|| err("no UI loaded"))?;
                let f: Frame = world::parse_json(data).map_err(err)?;
                if !f.model.is_object() || f.events.len() + layer.events.len() > 128 {
                    return Err(err("invalid UI frame"));
                }
                layer.events.extend(f.events);
                layer.time = f.time_ms;
                layer.viewport = f.viewport;
                layer.model = f.model;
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
                layer.last.clear();
                Ok(())
            }
        }
    };
}
interface_api!(Renderer, false);
interface_api!(PlanarRenderer, true);
