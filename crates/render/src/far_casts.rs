//! Shadows of distant models. The card of each is drawn into the sun cascades
//! that it can reach, turned to the sun. Still casters keep their depth there
//! until something about them changes, so what a cascade holds of the cards
//! goes into the same fingerprint.
use super::*;
use crate::cascades::{CASCADES, Frustum};

const SLOT: usize = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    clip: [f32; 16],
    sun: [f32; 4],
}
/// The light of a cascade in this frame, and metres of a texel of its map.
pub(crate) struct View {
    pub frustum: Frustum,
    pub sun: Vec3,
    pub texel: f32,
}
/// Where the cards of a frame are drawn from, and how many cells of `shown`,
/// nearest first, each cascade draws.
#[derive(Default)]
pub(super) struct Casts {
    uniform: Option<(Buffer, w::BindGroup)>,
    cells: [u32; CASCADES],
    /// Cards that each of them held when it last had a turn.
    pub counts: [u32; CASCADES],
}

fn layout(d: &Device) -> w::BindGroupLayout {
    d.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: Some("far shadows"), entries: &[uniform_entry(0, true)] })
}
pub(in super::super) fn pipeline(d: &Device) -> RenderPipeline {
    let module = crate::gpu::module(d, "far shadows", crate::gpu::shader_source::far_casts());
    let [cells, look] = layouts(d);
    let layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label: Some("far shadows"),
        bind_group_layouts: &[Some(&layout(d)), Some(&cells), Some(&look)],
        immediate_size: 0,
    });
    crate::gpu::render(d, &module, "far shadows".into(), move |d, module| {
        d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("far shadows"),
            layout: Some(&layout),
            vertex: w::VertexState { module, entry_point: Some("cast_stand"), compilation_options: Default::default(), buffers: &[Some(ROW)] },
            primitive: w::PrimitiveState { cull_mode: None, topology: w::PrimitiveTopology::TriangleStrip, ..Default::default() },
            // As for the other casters of a cascade in gpu.rs.
            depth_stencil: Some(w::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(w::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: w::DepthBiasState { constant: 2, slope_scale: 1.1, clamp: 0. },
            }),
            multisample: Default::default(),
            fragment: Some(w::FragmentState { module, entry_point: Some("cast_cover"), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        })
    })
}

impl Stands {
    /// Choose the cells whose cards each cascade of this frame draws. Answers
    /// with a fingerprint and a count of what still casters they add to it.
    /// The planner has placed its models already: one that stands casts itself.
    pub(in super::super) fn cast(
        &mut self,
        d: &Device,
        q: &w::Queue,
        visuals: Option<&crate::visual::Visuals>,
        views: [View; CASCADES],
    ) -> [(u64, u32); CASCADES] {
        self.casts.cells = [0; CASCADES];
        if self.shown.is_empty() {
            self.casts.counts = [0; CASCADES];
            return Default::default();
        }
        // What a cascade holds, as a number that changes with it.
        let mix = |a: u64, b: u64| (a ^ b).wrapping_mul(0x9e3779b97f4a7c15).rotate_left(29);
        let mut stands = HashMap::<usize, u64>::new();
        for &(n, k) in &self.close {
            let cell = self.shown[n].cell;
            if visuals.is_some_and(|v| v.stands_beyond(cell, self.known[&cell].stands[k].tree.0)) {
                let v = stands.entry(n).or_default();
                *v = mix(*v, k as u64 + 1);
            }
        }
        let own = &mut self.casts;
        let (uniform, _) = own.uniform.get_or_insert_with(|| {
            let buffer = empty(d, "far shadows", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, SLOT * CASCADES);
            let slot = w::BufferBinding { buffer: &buffer, offset: 0, size: w::BufferSize::new(std::mem::size_of::<Uniform>() as u64) };
            let entries = &[w::BindGroupEntry { binding: 0, resource: w::BindingResource::Buffer(slot) }];
            let bind = d.create_bind_group(&w::BindGroupDescriptor { label: Some("far shadows"), layout: &layout(d), entries });
            (buffer, bind)
        });
        let cells: Vec<_> = (self.shown.iter().enumerate())
            .filter(|(_, s)| s.fade >= 1.)
            .map(|(n, s)| {
                let at = std::array::from_fn(|i| ((i64::from(s.cell[i]) - i64::from(self.origin[i])) * self.size) as f32);
                let mut key = if stands.is_empty() { 0 } else { stands.get(&n).copied().unwrap_or(0) };
                for i in 0..3 {
                    key = mix(key, u64::from(s.cell[i] as u32) | (u64::from(at[i].to_bits()) << 32));
                }
                let at = Vec3::from_array(at);
                (n as u32 + 1, key, at + s.reach[0], at + s.reach[1], s.models)
            })
            .collect();
        std::array::from_fn(|k| {
            let view = &views[k];
            if !view.frustum.active {
                return (0, 0);
            }
            let mut found = self.painted;
            let mut count = 0;
            for &(n, key, low, high, models) in &cells {
                if !view.frustum.reaches_aabb(low, high) {
                    continue;
                }
                found = mix(found, key);
                count += models;
                own.cells[k] = n;
            }
            own.counts[k] = count;
            if count == 0 {
                return (0, 0);
            }
            let row = Uniform { clip: view.frustum.clip.to_cols_array(), sun: view.sun.extend(view.texel).to_array() };
            q.write_buffer(uniform, (k * SLOT) as u64, bytemuck::bytes_of(&row));
            (found, count)
        })
    }
    /// Into the pass of a cascade, after its other still casters.
    pub(in super::super) fn draw_casts(&self, pass: &mut w::RenderPass<'_>, pipeline: &RenderPipeline, cascade: usize) {
        let (Some((_, uniform)), Some(rows), Some((_, cells))) = (&self.casts.uniform, &self.drawn.rows, &self.drawn.cells) else { return };
        let most = self.casts.cells[cascade];
        if most == 0 {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, rows.slice(..));
        pass.set_bind_group(0, uniform, &[(cascade * SLOT) as u32]);
        pass.set_bind_group(1, cells, &[]);
        for &(look, start, count) in &self.drawn.ranges {
            let Some(shape) = self.shapes.get(&look).and_then(|s| s.as_ref()).filter(|s| s.casts) else { continue };
            let Some(picture) = &shape.picture else { continue };
            // The rows of a look are those of the nearest cells first.
            let near = self.drawn.homes[start as usize..(start + count) as usize].partition_point(|&n| n < most) as u32;
            if near > 0 {
                pass.set_bind_group(2, &picture.bind, &[]);
                pass.draw(0..6, start..start + near);
            }
        }
    }
}
