//! Read a sparse set of locations from the last resolved game frame without
//! retaining the renderer borrow across mapping, pausing or advancing the game.
use super::*;

#[wasm_bindgen]
impl Renderer {
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = resolvedSamples)]
    pub fn resolved_samples(&self, points: &str) -> JsResult<js_sys::Promise> {
        if self.frames == 0
            || self.generation == 0
            || self.film.is_some()
            || self.frame.settings[2] != 0
        {
            return Err(err("expected a presented game frame"));
        }
        let input: Vec<[f64; 2]> = world::parse_json(points).map_err(err)?;
        if !(1..=128).contains(&input.len())
            || input.iter().flatten().any(|v| !(0.0..=1.).contains(v))
        {
            return Err(err("expected 1–128 normalized [u,v] positions"));
        }
        let frame = self.frames;
        let img = &self.targets.history[((frame - 1) % 2) as usize];
        let (width, height) = (img.width, img.height);
        let read = self.staging(input.len() * 8);
        let mut commands = self
            .device
            .create_command_encoder(&w::CommandEncoderDescriptor {
                label: Some("scene linear samples"),
            });
        let mut samples = Vec::with_capacity(input.len());
        let at = |v: f64, span: u32| ((v * f64::from(span)) as u32).min(span - 1);
        for (i, [u, v]) in input.into_iter().enumerate() {
            let x = at(u, width);
            let y = at(v, height);
            commands.copy_texture_to_buffer(
                w::TexelCopyTextureInfo {
                    texture: &img.texture,
                    mip_level: 0,
                    origin: w::Origin3d { x, y, z: 0 },
                    aspect: w::TextureAspect::All,
                },
                w::TexelCopyBufferInfo {
                    buffer: &read,
                    layout: w::TexelCopyBufferLayout {
                        offset: (i * 8) as u64,
                        bytes_per_row: None,
                        rows_per_image: None,
                    },
                },
                w::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            samples.push((x, y));
        }
        self.queue.submit([commands.finish()]);
        let grade = self.grade;
        let exposure = self.frame.grade.y;
        let projection = vec2(width as f32, height as f32);
        let focal = self.frame.lens.x;
        let height_internal = self.frame.screen.y;
        let fov_tan = height_internal / (2. * focal);
        let optics = self.optics;
        Ok(wasm_bindgen_futures::future_to_promise(async move {
            let bytes = mapped(&read).await?;
            let mut rows = Vec::with_capacity(samples.len());
            for ((x, y), px) in samples.into_iter().zip(bytes.chunks_exact(8)) {
                let rgba: [f32; 4] = std::array::from_fn(|i| {
                    half::f16::from_le_bytes([px[2 * i], px[2 * i + 1]]).to_f32()
                });
                let uv = vec2(
                    (x as f32 + 0.5) / width as f32,
                    (y as f32 + 0.5) / height as f32,
                );
                let sensor = (uv * 2. - Vec2::ONE) * fov_tan * projection / projection.y;
                let depth = rgba[3] / (1. + sensor.length_squared()).sqrt();
                if !rgba.iter().all(|v| v.is_finite()) {
                    return Err(err("non-finite HDR sample"));
                }
                rows.push(json!({"rgb":&rgba[..3],"uv":uv.to_array(),"depthMeters":depth}));
            }
            let data = json!({"gpuFrame":frame,"width":width,"height":height,"grade":grade,"exposure":exposure,"optics":optics,
                "fov":(2.*fov_tan.atan()).to_degrees(),"samples":rows,"readBytes":bytes.len(),
                "source":"Resolved scene-linear sRGB D65 before sharpening, defocus, bloom, grade, grain and UI"});
            Ok(JsValue::from_str(&data.to_string()))
        }))
    }
}
