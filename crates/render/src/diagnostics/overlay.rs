//! Measured world-space primitives are submitted as line and point instances.
//! Offscreen overlays share the sampled camera and respect the measured depth.
use super::*;
use std::collections::BTreeMap;
const MAX_LINES: usize = 524_288;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Stroke {
    a: Vec4,
    b: Vec4,
    color: Vec4,
}

#[derive(Default)]
pub(super) struct Sketch {
    layers: BTreeMap<String, Vec<Stroke>>,
    omitted: BTreeMap<String, usize>,
}
impl Sketch {
    pub fn new(options: &Options) -> JsResult<Self> {
        let mut sketch = Self::default();
        for name in &options.overlays {
            if !matches!(
                name.as_str(),
                "bounds" | "colliders" | "skeleton" | "joints" | "navigation" | "shadowCasters"
            ) {
                return Err(err("unknown diagnostic overlay"));
            }
            sketch.layers.insert(name.clone(), vec![]);
        }
        Ok(sketch)
    }
    pub fn needs(&self, name: &str) -> bool {
        self.layers.contains_key(name)
    }
    pub fn line(&mut self, name: &str, a: Vec3, b: Vec3, color: u32, radius: f32) {
        let Some(lines) = self.layers.get_mut(name) else {
            return;
        };
        if lines.len() >= MAX_LINES || !a.is_finite() || !b.is_finite() {
            *self.omitted.entry(name.to_string()).or_default() += 1;
            return;
        }
        let rgb = vec3(
            (color >> 16) as f32,
            ((color >> 8) & 255) as f32,
            (color & 255) as f32,
        ) / 255.;
        lines.push(Stroke {
            a: a.extend(radius),
            b: b.extend(0.),
            color: rgb.extend(0.97),
        });
    }
    pub fn cube(&mut self, name: &str, model: Mat4, lo: Vec3, hi: Vec3, color: u32) {
        for i in 0..8 {
            let corner = |k: u32| {
                model.transform_point3(vec3(
                    if k & 1 == 0 { lo.x } else { hi.x },
                    if k & 2 == 0 { lo.y } else { hi.y },
                    if k & 4 == 0 { lo.z } else { hi.z },
                ))
            };
            for edge in [1, 2, 4] {
                if i & edge == 0 {
                    self.line(name, corner(i), corner(i | edge), color, 1.15)
                }
            }
        }
    }
    pub fn shadow_casters(
        &mut self,
        attr: Option<&crate::shadow_attribution::ShadowAttribution>,
        filter: Option<&crate::shadow_attribution::HighlightFilter>,
    ) {
        if !self.needs("shadowCasters") {
            return;
        }
        let Some(attr) = attr else {
            return;
        };
        for (bounds, bucket) in attr.matching_bounds(filter) {
            let color = match bucket {
                crate::shadow_attribution::CasterBucket::Static => 0x52e5ff,
                crate::shadow_attribution::CasterBucket::Dynamic => 0xff55cc,
            };
            self.cube(
                "shadowCasters",
                Mat4::IDENTITY,
                Vec3::from_array(bounds.min),
                Vec3::from_array(bounds.max),
                color,
            );
        }
    }
    pub fn summary(&self) -> Value {
        let mut result = json!({});
        for (key, rows) in &self.layers {
            result[key] = json!({"strokes":rows.len(),"omitted":self.omitted.get(key).copied().unwrap_or(0),
                "available":!rows.is_empty(),"reason":rows.is_empty().then_some("No matching world geometry at this sampled tick")});
        }
        result
    }
    pub fn upload_all(&self, d: &Device) -> Option<(Buffer, u32)> {
        let mut all = Vec::new();
        for rows in self.layers.values() {
            all.extend_from_slice(rows);
        }
        if all.is_empty() {
            return None;
        }
        let gpu_cap = (d.limits().max_storage_buffer_binding_size as usize) / std::mem::size_of::<Stroke>();
        let count = all.len().min(gpu_cap).min(u32::MAX as usize) as u32;
        if count == 0 {
            return None;
        }
        let buffer = upload(d, "live diagnostic strokes", w::BufferUsages::STORAGE, &all[..count as usize]);
        Some((buffer, count))
    }
    pub async fn render(
        &self,
        r: &Renderer,
        depth: &Image,
        xray: bool,
        output: &mut BTreeMap<String, Vec<u8>>,
    ) -> JsResult<()> {
        if self.layers.is_empty() {
            return Ok(());
        }
        let d = &r.device;
        let module = shader(
            d,
            "diagnostic lines",
            include_str!("../shaders/diagnostic_overlay.wgsl"),
            false,
        );
        let target = Image::new(
            d,
            "inspection strokes",
            depth.width,
            depth.height,
            TextureFormat::Rgba8Unorm,
        );
        let pipeline = raster(
            d,
            &module,
            "diagnostic_stroke",
            Some("paint"),
            &[TextureFormat::Rgba8Unorm],
            false,
        );
        let mut f = *r.frame;
        f.mask[3] = xray as u32;
        let uniform = upload(
            d,
            "diagnostic projection",
            w::BufferUsages::UNIFORM,
            std::slice::from_ref(&f),
        );
        let binding_for = |instances: &Buffer| {
            group(
                d,
                &pipeline,
                &[buf(0, &uniform), buf(1, instances), tex(2, &depth.view)],
            )
        };
        for (name, lines) in &self.layers {
            if lines.is_empty() {
                continue;
            }
            let instances = upload(d, "diagnostic strokes", w::BufferUsages::STORAGE, lines);
            let binding = binding_for(&instances);
            let mut e = d.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("inspection overlay"),
                    color_attachments: &[raster::clear(&target.view)],
                    ..Default::default()
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &binding, &[]);
                pass.draw(0..6, 0..lines.len() as u32);
            }
            r.queue.submit([e.finish()]);
            output.insert(name.clone(), raster::pixels(r, &target, 4).await?);
        }
        Ok(())
    }
}
