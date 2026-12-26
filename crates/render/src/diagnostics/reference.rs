//! Path-traced reference: ground truth for the real-time estimates of the
//! committed frame. The surfaces come from the diagnostic raster replay;
//! shaders/reference.wgsl follows paths from them through the traced scene
//! and adds one sample per pixel each pass. Samples accumulate while the
//! camera, tick and light stay as they were.
use super::*;
use wgpu::BufferUsages as Usage;

/// Raster channels the reference starts from, in its binding order 51-55:
/// normal, base colour, reflectance, lobe (roughness, metalness) and glow.
const SURFACES: [u32; 5] = [14, 7, 22, 23, 10];
/// Rows of four floats a pixel holds in the sums. See reference.wgsl.
const ROWS: usize = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Samples a pixel to add in this call.
    samples: u32,
    /// The most bounces of a path, after the surface it leaves.
    bounces: u32,
    /// Start again even if nothing changed.
    reset: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self { samples: 16, bounces: 12, reset: false }
    }
}

pub(crate) struct Reference {
    key: Vec<u32>,
    // The bind group reads these; they live as long as it does.
    _surfaces: Vec<Image>,
    _depth: Image,
    _uniform: Buffer,
    sums: Buffer,
    pass: Buffer,
    pipeline: w::ComputePipeline,
    group: BindGroup,
    samples: u32,
    width: u32,
    height: u32,
}

impl Reference {
    fn build(r: &Renderer, lists: &raster::Lists, key: Vec<u32>) -> Self {
        let d = &r.device;
        let [width, height, _, _] = r.targets.dimensions();
        let (surfaces, depth) = raster::shade_images(r, lists, &SURFACES);
        let module = shader(
            d,
            "path-traced reference",
            &[world::wgsl!("../shaders/probes.wgsl"), world::wgsl!("../shaders/reference.wgsl")].join("\n"),
            true,
        );
        let pipeline = cs(d, &module, "reference_trace");
        // The reference traces the level's triangles whether or not the last
        // draw did: the truth does not change with the switch.
        let t = &r.steady.transport;
        let mut f = *r.frame;
        f.mesh = [crate::lighting::TRACE_BASE, t.traced.tree, crate::lighting::TRACE_PROBES, 0];
        let uniform = upload(d, "reference frame", Usage::UNIFORM, std::slice::from_ref(&f));
        let pass = empty(d, "reference pass", Usage::UNIFORM | Usage::COPY_DST | Usage::COPY_SRC, 16);
        let sums = empty(
            d,
            "reference sums",
            Usage::STORAGE | Usage::COPY_SRC,
            width as usize * height as usize * ROWS * 16,
        );
        let s = &r.steady;
        let p = &r.program;
        let group = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("path-traced reference"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                buf(0, &uniform),
                buf(13, &t.acceleration),
                buf(28, &t.lights),
                buf(29, &t.cluster_words),
                tex(22, s.dome.reflection_view(s.clouds.sky_coupled())),
                sample(23, &p.tile),
                tex(47, s.clouds.shadow_view()),
                tex(50, &depth.view),
                tex(51, &surfaces[0].view),
                tex(52, &surfaces[1].view),
                tex(53, &surfaces[2].view),
                tex(54, &surfaces[3].view),
                tex(55, &surfaces[4].view),
                buf(56, &sums),
                buf(57, &pass),
            ],
        });
        Self { key, _surfaces: surfaces, _depth: depth, _uniform: uniform, sums, pass, pipeline, group, samples: 0, width, height }
    }
}

/// What must hold still for samples to keep accumulating.
fn still(r: &Renderer, bounces: u32) -> Vec<u32> {
    let f = &r.frame;
    let [width, height, _, _] = r.targets.dimensions();
    let mut key = vec![width, height, r.last_tick, r.generation, bounces, f.counts[1], f.counts[2], f.cloud_ctrl[0], f.cloud_ctrl[1], f.cloud_ctrl[2], f.cloud_ctrl[3]];
    for v in [f.clip.to_cols_array().as_slice(), &f.eye.to_array(), &f.sun.to_array(), &f.direct.to_array(), &f.cloud_shape.to_array(), &f.cloud_detail.to_array()] {
        key.extend(v.iter().map(|x| x.to_bits()));
    }
    key
}

#[derive(Clone, Debug)]
pub struct ReferenceOutput {
    pub probe: Vec<f32>,
    pub reflection: Vec<f32>,
    pub lamps: Vec<f32>,
    pub color: Vec<f32>,
    pub report: serde_json::Value,
}

fn random_seed() -> u32 {
    #[cfg(target_arch = "wasm32")]
    {
        (js_sys::Math::random() * u32::MAX as f64) as u32
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(1);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos() ^ (d.as_secs() as u32));
        world::mix(nanos ^ n.wrapping_mul(0x9e37_79b9))
    }
}

impl Renderer {
    pub(crate) async fn reference_frame_data(
        &self,
        game: &Game,
        text: &str,
    ) -> JsResult<ReferenceOutput> {
        if self.frames == 0 || self.last_tick != game.tick() || self.film.is_some() {
            return Err(err("the reference requires a committed real-time frame at the requested tick"));
        }
        let options: Options = world::parse_json(text).map_err(err)?;
        if options.samples == 0 || options.samples > 65536 || options.bounces == 0 || options.bounces > 64 {
            return Err(err("reference samples must be 1 to 65536 and bounces 1 to 64"));
        }
        let mut slot = self.reference.try_borrow_mut().map_err(|_| err("a reference is already running"))?;
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let key = still(self, options.bounces);
        let started = crate::timestamp();
        if options.reset || slot.as_ref().is_none_or(|s| s.key != key) {
            let lists = raster::Lists::read(self).await?;
            *slot = Some(Reference::build(self, &lists, key));
        }
        let reference = slot.as_mut().unwrap();
        let seed = random_seed();
        self.queue.write_buffer(&reference.pass, 0, bytemuck::cast_slice(&[reference.width, reference.height, options.bounces, seed]));
        // Each pass is one sample a pixel. Submit a few at a time, sized to
        // about a tenth of a second, so the GPU never runs long unbroken.
        let mut done = 0;
        let mut batch = 1;
        let traced = crate::timestamp();
        while done < options.samples {
            let count = batch.min(options.samples - done);
            let tick = crate::timestamp();
            let mut e = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("path-traced reference"), timestamp_writes: None });
                pass.set_pipeline(&reference.pipeline);
                pass.set_bind_group(0, &reference.group, &[]);
                for _ in 0..count {
                    pass.dispatch_workgroups(reference.width.div_ceil(8), reference.height.div_ceil(8), 1);
                }
            }
            self.queue.submit([e.finish()]);
            self.copy_buffer(&reference.pass).await?;
            done += count;
            let each = (crate::timestamp() - tick) / count as f64;
            batch = ((100. / each.max(0.1)) as u32).clamp(1, 16);
        }
        reference.samples += done;
        let traced_ms = crate::timestamp() - traced;
        let sums: Vec<f32> = bytemuck::pod_collect_to_vec(&self.copy_buffer(&reference.sums).await?);
        let a = oom.pop().await;
        let b = validation.pop().await;
        if let Some(e) = a.or(b) {
            *slot = None;
            return Err(err(e));
        }
        let pixels = reference.width as usize * reference.height as usize;
        let mut out = [vec![0f32; pixels * 4], vec![0f32; pixels * 4], vec![0f32; pixels * 4], vec![0f32; pixels * 4]];
        let y = [0.2126f32, 0.7152, 0.0722];
        let mut surfaces = 0;
        for i in 0..pixels {
            let row = &sums[i * ROWS * 4..(i + 1) * ROWS * 4];
            let n = row[3];
            // Each estimate's sum of squared luminance: see reference.wgsl.
            let squares = [row[7], row[11], row[15], row[16]];
            for (k, estimate) in out.iter_mut().enumerate() {
                let cell = &mut estimate[i * 4..i * 4 + 4];
                if n < 1. {
                    cell[3] = -1.;
                    continue;
                }
                let mean = [row[k * 4] / n, row[k * 4 + 1] / n, row[k * 4 + 2] / n];
                let lum = mean[0] * y[0] + mean[1] * y[1] + mean[2] * y[2];
                let variance = if n > 1. { ((squares[k] / n - lum * lum) * n / (n - 1.)).max(0.) } else { 0. };
                cell[..3].copy_from_slice(&mean);
                cell[3] = (variance / n).sqrt();
            }
            if n >= 1. {
                surfaces += 1;
            }
        }
        let report = json!({
            "width": reference.width, "height": reference.height, "samples": reference.samples, "added": done,
            "bounces": options.bounces, "surfacePixels": surfaces,
            "msPerSample": traced_ms / done as f64, "ms": crate::timestamp() - started,
            "traced": {"instanceRows": self.steady.transport.traced.tree, "boxRows": self.frame.counts[1], "lamps": self.frame.counts[2]},
        });
        let [probe, reflection, lamps, color] = out;
        Ok(ReferenceOutput { probe, reflection, lamps, color, report })
    }
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
impl Renderer {
    /// Add samples to the path-traced reference of the committed frame and
    /// return per pixel, for each estimate, linear RGB and the standard
    /// error of its luminance (-1 where no surface is): `probe` (cosine-
    /// weighted radiance, comparable to the `bounce` channel), `reflection`
    /// (comparable to `reflection`), `lamps` (irradiance, comparable to
    /// `lampIrradiance`) and `color` (the whole radiance).
    #[wasm_bindgen(js_name=referenceFrame)]
    pub async fn reference_frame(&self, game: &Game, text: &str) -> JsResult<JsValue> {
        let output = self.reference_frame_data(game, text).await?;
        let result = js_sys::Object::new();
        for (name, data) in [
            ("probe", &output.probe),
            ("reflection", &output.reflection),
            ("lamps", &output.lamps),
            ("color", &output.color),
        ] {
            js_sys::Reflect::set(&result, &JsValue::from_str(name), js_sys::Float32Array::from(data.as_slice()).as_ref())?;
        }
        js_sys::Reflect::set(&result, &JsValue::from_str("report"), &JsValue::from_str(&output.report.to_string()))?;
        Ok(result.into())
    }
}
