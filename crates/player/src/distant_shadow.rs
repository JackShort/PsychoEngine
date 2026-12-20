//! Wider sun cascades as layers of one depth array. Each layer draws the
//! same casters as the near pair through the near depth pipelines, with a
//! frame copy whose `sun_near` holds that layer's view. The last layer
//! holds the detail cascade, finer than the near one, around the near part
//! of the view.
use super::*;
use crate::cascades::{self, DETAIL, DETAIL_WIDTH, DISTANT, LAYERS, Plan};
use wgpu as w;

/// Timestamp pair of the detail cascade's depth pass.
const DETAIL_PAIR: usize = 7;
pub(super) struct Distant {
    pub image: Image,
    layers: Vec<w::TextureView>,
    uniforms: Vec<Buffer>,
    /// Light view each layer was last drawn with. Shading keeps using it
    /// until the layer's next turn.
    pub clip: [Mat4; LAYERS],
    valid: [bool; LAYERS],
    /// Layers to draw this frame.
    pub due: [bool; LAYERS],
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
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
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
            uniforms,
            clip: [Mat4::IDENTITY; LAYERS],
            valid: [false; LAYERS],
            due: [false; LAYERS],
            plan: Plan::new(false, false, false, false),
            frames: 0,
            near_draws: 0,
            far_draws: 0,
            detail_draws: 0,
            distant_draws: [0; DISTANT],
            last_skip: false,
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
    /// stored views, for a frame that records no shadow pass. `detail` is
    /// the centre of the detail cascade, which follows the view every frame.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(&mut self, q: &Queue, f: &mut Frame, plan: Plan, center: Vec3, detail: Vec3, sun: Vec3, frame: u32, fresh: bool, skip: bool) {
        self.plan = plan;
        self.due = [false; LAYERS];
        self.frames = self.frames.saturating_add(1);
        self.last_skip = skip;
        if !skip {
            self.near_draws = self.near_draws.saturating_add(1);
            self.far_draws = self.far_draws.saturating_add(1);
        }
        let side = self.image.width;
        for layer in 0..plan.distant {
            if skip || !plan.due(layer, frame, fresh || !self.valid[layer]) {
                continue;
            }
            let width = Plan::width(layer);
            self.clip[layer] = cascades::matrix(center, sun, width, side, cascades::reach(width));
            self.valid[layer] = true;
            self.due[layer] = true;
            self.distant_draws[layer] = self.distant_draws[layer].saturating_add(1);
        }
        // The detail cascade shares the near pair's depth reach, so the
        // near pair's span and centre depth serve it in shading.
        if !plan.detail {
            self.valid[DETAIL] = false;
        } else if !skip {
            self.clip[DETAIL] = cascades::matrix(detail, sun, DETAIL_WIDTH, side, 118.);
            self.valid[DETAIL] = true;
            self.due[DETAIL] = true;
            self.detail_draws = self.detail_draws.saturating_add(1);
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
        for layer in (0..LAYERS).filter(|&layer| self.due[layer]) {
            let detail = layer == DETAIL;
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some(if detail { "detail sun cascade" } else { "distant sun cascade" }),
                timestamp_writes: timer.map(|c| c.render(crate::timing::Timer::lighting_pair(if detail { DETAIL_PAIR } else { 2 + layer }))),
                color_attachments: &[],
                depth_stencil_attachment: z_attach(&self.layers[layer]),
                ..Default::default()
            });
            // The detail square lies inside the near cascade, so the near
            // pair's casters are all that can reach it.
            b[layer].draw(&mut pass, geo, p, cast, (!detail).then_some(layer));
        }
    }
    pub fn refresh_report(&self) -> Value {
        let mut last_layers = Vec::with_capacity(LAYERS + 2);
        if !self.last_skip && self.frames > 0 {
            last_layers.push("near");
            last_layers.push("far");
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
    pub fn report(&self, near: f32, side: u32, clock: Option<&crate::timing::Timer>) -> Value {
        let mut report = cascades::report(&self.plan, near, side, self.image.width);
        report["bytes"] = json!(self.bytes());
        report["drawnLayers"] = json!((0..DISTANT).filter(|&l| self.due[l]).collect::<Vec<_>>());
        report["refresh"] = self.refresh_report();
        if self.plan.detail {
            report["detail"]["drawn"] = json!(self.due[DETAIL]);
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
