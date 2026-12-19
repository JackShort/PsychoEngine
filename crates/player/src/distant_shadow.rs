//! Wider sun cascades as layers of one depth array. Each layer draws the
//! same casters as the near pair through the near depth pipelines, with a
//! frame copy whose `sun_near` holds that layer's view.
use super::*;
use crate::cascades::{self, DISTANT, Plan};
use wgpu as w;

pub(super) struct Distant {
    pub image: Image,
    layers: Vec<w::TextureView>,
    uniforms: Vec<Buffer>,
    /// Light view each layer was last drawn with. Shading keeps using it
    /// until the layer's next turn.
    pub clip: [Mat4; DISTANT],
    valid: [bool; DISTANT],
    /// Layers to draw this frame.
    pub due: [bool; DISTANT],
    pub plan: Plan,
}
impl Distant {
    pub fn new(d: &Device, side: u32) -> Self {
        let name = "distant sun";
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(name),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: DISTANT as u32 },
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            mip_level_count: 1,
            sample_count: 1,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layers = (0..DISTANT as u32)
            .map(|layer| {
                texture.create_view(&w::TextureViewDescriptor {
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    dimension: Some(w::TextureViewDimension::D2),
                    ..Default::default()
                })
            })
            .collect();
        let uniforms = (0..DISTANT)
            .map(|_| empty(d, "distant sun pose", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>()))
            .collect();
        Self {
            image: Image { name, width: side, height: side, bytes: (side * side * 4) as usize * DISTANT, texture, view },
            layers,
            uniforms,
            clip: [Mat4::IDENTITY; DISTANT],
            valid: [false; DISTANT],
            due: [false; DISTANT],
            plan: Plan::new(false, false, false, false),
        }
    }
    pub fn bytes(&self) -> usize {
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
    /// Chooses the layers to draw and writes the cascade block of the
    /// frame. `fresh` redraws every layer. `skip` draws none and keeps the
    /// stored views, for a frame that records no shadow pass.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(&mut self, q: &Queue, f: &mut Frame, plan: Plan, center: Vec3, sun: Vec3, frame: u32, fresh: bool, skip: bool) {
        self.plan = plan;
        self.due = [false; DISTANT];
        let side = self.image.width;
        for layer in 0..plan.distant {
            if skip || !plan.due(layer, frame, fresh || !self.valid[layer]) {
                continue;
            }
            let width = Plan::width(layer);
            self.clip[layer] = cascades::matrix(center, sun, width, side, cascades::reach(width));
            self.valid[layer] = true;
            self.due[layer] = true;
        }
        // A layer with no depth yet is left out rather than read as open sky.
        let ready = (0..plan.distant).take_while(|&layer| self.valid[layer]).count();
        f.cascade = [2 + ready as u32, plan.taps[0], plan.taps[1], 0];
        f.sun_wide = self.clip;
        f.cascade_pitch = vec4(f.grade.z, f.grade.w, Plan::width(0) / side as f32, Plan::width(1) / side as f32);
        let depth = |width: f32| 2. * cascades::reach(width) + 11. - 0.01;
        f.cascade_depth = vec4(246.99, 246.99, depth(Plan::width(0)), depth(Plan::width(1)));
        let mid = |reach: f32| (reach - 0.01) / (2. * reach + 11. - 0.01);
        f.cascade_mid = vec4(mid(118.), mid(118.), mid(cascades::reach(Plan::width(0))), mid(cascades::reach(Plan::width(1))));
        f.soft = vec4(0.035, 0.45, 0.5, 0.);
        for layer in 0..DISTANT {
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
        for layer in (0..DISTANT).filter(|&layer| self.due[layer]) {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("distant sun cascade"),
                timestamp_writes: timer.map(|c| c.render(crate::timing::Timer::lighting_pair(2 + layer))),
                color_attachments: &[],
                depth_stencil_attachment: z_attach(&self.layers[layer]),
                ..Default::default()
            });
            b[layer].draw(&mut pass, geo, p, cast, Some(layer));
        }
    }
    pub fn report(&self, near: f32, side: u32, clock: Option<&crate::timing::Timer>) -> Value {
        let mut report = cascades::report(&self.plan, near, side, self.image.width);
        report["bytes"] = json!(self.bytes());
        report["drawnLayers"] = json!((0..DISTANT).filter(|&l| self.due[l]).collect::<Vec<_>>());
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
