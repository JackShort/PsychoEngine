//! Reuse renderer depth pipelines so cutouts, skinned models, morphs and
//! terrain use their normal shadow geometry. A layer is a single light view.
use super::*;
use crate::shadows::{Caster, Plan};
use wgpu as w;

pub(super) struct Atlas {
    pub image: Image,
    pub plan: Plan,
    faces: Vec<w::TextureView>,
    uniforms: Vec<Buffer>,
}
/// Bind groups that draw every caster into one light view.
pub(super) struct Binding {
    fixed: BindGroup,
    actors: BindGroup,
    models: Option<BindGroup>,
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
            actors: group(d, &p.animated[0], &[buf(0, u), buf(7, &r.world.poses)]),
            models: p.visuals.as_ref().zip(models).map(|(g, m)| {
                super::material_group(
                    d,p,maps,
                    &g.shadow[0],
                    &[
                        buf(0, u),
                        sample(9, &p.tile),
                        tex(10, &maps.maps[0]),
                        buf(12, &maps.settings),
                        buf(14, &m.joints),
                        buf(26, &m.deltas),
                    ],
                )
            }),
        }
    }
    /// Every shadow caster of the world into the bound depth view. A
    /// distant sun cascade names its layer to draw its own wider caster list.
    pub fn draw(&self, pass: &mut w::RenderPass<'_>, geo: &Resources, p: &Programs, cast: &Cast, distant: Option<usize>) {
        pass.set_pipeline(&p.fixed[0]);
        pass.set_bind_group(0, &self.fixed, &[]);
        pass.set_vertex_buffer(0, geo.fixed.slice(..));
        pass.set_vertex_buffer(1, geo.instances.buffer.slice(..));
        pass.set_index_buffer(geo.shadow.slice(..), w::IndexFormat::Uint32);
        if geo.shadow_count > 0 {
            pass.draw_indexed(0..geo.shadow_count, 0, 0..1);
        }
        match distant {
            Some(layer) => geo.instances.draw_distant(pass, &geo.source, layer),
            None => geo.instances.draw(pass, &geo.source, true),
        }
        pass.set_pipeline(&p.animated[0]);
        pass.set_bind_group(0, &self.actors, &[]);
        geo.draw_actors(pass, cast);
        if let Some(((v, program), binding)) = geo.visuals.as_ref().zip(p.visuals.as_ref()).zip(self.models.as_ref()) {
            pass.set_pipeline(&program.shadow[0]);
            pass.set_bind_group(0, binding, &[]);
            match distant {
                Some(layer) => v.draw_distant(pass, layer),
                None => v.draw(pass, true, false),
            }
        }
    }
}
impl Atlas {
    pub fn new(d: &Device, project: &world::Project, compact: bool) -> Self {
        let ids = project
            .scene
            .entities
            .iter()
            .filter_map(|e| {
                e.components
                    .light
                    .as_ref()
                    .map(|l| (e.id.clone(), l.shadow.unwrap_or_default()))
            })
            .collect();
        let plan = Plan::new(ids, compact);
        let side = plan.resolution;
        let layers = plan.capacity.max(1) as u32;
        let name = "local shadow depth";
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(name),
            size: w::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: layers,
            },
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
        let faces = (0..layers)
            .map(|layer| {
                texture.create_view(&w::TextureViewDescriptor {
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    dimension: Some(w::TextureViewDimension::D2),
                    ..Default::default()
                })
            })
            .collect();
        let uniforms = (0..plan.budget)
            .map(|_| {
                empty(
                    d,
                    "local shadow pose",
                    w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
                    std::mem::size_of::<Frame>(),
                )
            })
            .collect();
        Self {
            image: Image {
                name,
                width: side,
                height: side,
                bytes: (side * side * 4 * layers) as usize,
                texture,
                view,
            },
            faces,
            uniforms,
            plan,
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
    ) -> Vec<Binding> {
        self.uniforms.iter().map(|u| Binding::new(d, p, r, maps, models, u)).collect()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        q: &Queue,
        f: &mut Frame,
        lights: &[Radiance],
        geometry: &[Caster],
        dynamic: bool,
        overrides: bool,
        skip: bool,
    ) {
        let eye = f.eye.truncate();
        self.plan.plan(
            lights,
            eye,
            (f.view.truncate() - eye).normalize_or_zero(),
            geometry,
            dynamic,
            overrides,
            skip,
        );
        if self.plan.capacity > 0 {
            f.shadow_clip = self.plan.matrices;
            f.shadow_pitch = vec4(1. / self.plan.resolution as f32, 1.45, 0.48, 0.);
        }
        for (i, row) in self.plan.slots.iter().enumerate() {
            if row[2] == 0 {
                continue;
            }
            let mut v = row[2] << 24;
            for j in 0..6 {
                v |= ((row[j / 4] >> (8 * (j % 4))) & 15) << (4 * j);
            }
            f.shadow_slots[i / 128][i / 4 % 32][i % 4] = v;
        }
        for (u, face) in self.uniforms.iter().zip(&self.plan.updates) {
            let mut data = *f;
            data.sun_near = face.key.clip;
            data.sun = (-face.axis).extend(0.);
            q.write_buffer(u, 0, bytemuck::bytes_of(&data));
        }
    }
    pub fn record(
        &self,
        e: &mut w::CommandEncoder,
        geo: &Resources,
        p: &Programs,
        b: &[Binding],
        cast: &Cast,
        timer: Option<&crate::timing::Timer>,
    ) {
        for (i, (face, group)) in self.plan.updates.iter().zip(b).enumerate() {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("local shadow face"),
                timestamp_writes: timer.map(|c| c.render(18 + i as u32)),
                color_attachments: &[],
                depth_stencil_attachment: z_attach(&self.faces[face.slot]),
                ..Default::default()
            });
            group.draw(&mut pass, geo, p, cast, None);
        }
    }
    pub fn report(&self, clock: Option<&crate::timing::Timer>) -> Value {
        let mut info = self.plan.report();
        info["bytes"] = json!(self.bytes());
        info["depthBytes"] = json!(self.image.bytes);
        info["timings"] = json!((0..self.plan.budget).filter_map(|i|{
        let (frame,ms)=clock?.extension(6+i)?;
        Some(json!({"frame":frame,"updateIndex":i,"gpu":ms,"unit":"ms","source":"timestamp-query"}))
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
