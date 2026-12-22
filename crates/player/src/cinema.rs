//! Optional, offscreen only. One full-frame float32 accumulator shares all
//! upstream player passes. Readback stripes have no optical seams because the
//! lens, lighting and screen-space effects are evaluated on the entire image.
use super::*;
use crate::rig::FilmPose;
use wgpu::BufferUsages as B;

pub(super) struct Film {
    sum: Buffer,
    params: Buffer,
    resolve: ComputePipeline,
    channels: [BindGroup; 3],
    poses: Vec<FilmPose>,
    pose_bytes: usize,
}

/// The images a sample can come from: beauty, a debug pass and motion.
fn channels(d: &Device, targets: &Targets, resolve: &ComputePipeline, sum: &Buffer, params: &Buffer) -> [BindGroup; 3] {
    [targets.resolved(), &targets.color, &targets.motion].map(|image| {
        group(d, resolve, &[tex(0, &image.view), buf(1, sum), buf(2, params)])
    })
}

impl Film {
    /// Read the new images once a level has replaced the render targets.
    pub(super) fn rebind(&mut self, d: &Device, targets: &Targets) {
        self.channels = channels(d, targets, &self.resolve, &self.sum, &self.params);
    }

    pub(super) fn bytes(&self) -> usize {
        self.sum.size() as usize + 16 + self.pose_bytes
    }

    pub(super) fn pose(&self, cast: &mut Cast, tick: u32, alpha: f32) -> JsResult<()> {
        let index = tick as usize;
        let key = self.poses.get(index).ok_or_else(|| err("missing film pose key"))?;
        cast.film_pose(&self.poses[index.saturating_sub(1)], key, alpha.clamp(0., 1.));
        Ok(())
    }
}

#[wasm_bindgen]
impl Renderer {
    #[wasm_bindgen(js_name = filmPartialLights)]
    pub fn film_partial_lights(&self) -> String {
        let partial = &self.steady.transport.clusters.partial;
        if partial.is_empty() { return String::new(); }
        let ids = self.steady.lamps.film_slots(partial).collect::<Vec<_>>();
        serde_json::to_string(&ids).unwrap()
    }

    #[wasm_bindgen(js_name = filmClipVersion)]
    pub fn film_clip_version(&self) -> u32 { 1 }

    #[wasm_bindgen(js_name = filmStabilizationVersion)]
    pub fn film_stabilization_version(&self) -> u32 { 1 }

    #[wasm_bindgen(js_name = filmLightVersion)]
    pub fn film_light_version(&self) -> u32 { 1 }

    #[wasm_bindgen(js_name = filmPoseVersion)]
    pub fn film_pose_version(&self) -> u32 { 1 }

    /// Explicit offline pose pairs can advance on the film clock while
    /// the gameplay clock pauses or runs backward.
    #[wasm_bindgen(js_name = filmMotionVersion)]
    pub fn film_motion_version(&self) -> u32 { 1 }

    /// Film mode is immutable for a renderer's lifetime. It never acquires a
    /// canvas texture and never reads back post-processed display RGB.
    #[wasm_bindgen(js_name = filmStart)]
    pub fn film_start(&mut self, shadows: u32) -> JsResult<()> {
        if self.compact || self.frames != 0 || self.film.is_some() {
            return Err(err("use a fresh standard renderer for film"));
        }
        let [width,height,out_w,out_h] = self.targets.dimensions();
        let size = width as usize * height as usize * 16;
        if (width,height) != (out_w,out_h) ||
            size > self.device.limits().max_storage_buffer_binding_size as usize ||
            shadows < 512 || !shadows.is_power_of_two() ||
            shadows > self.device.limits().max_texture_dimension_2d {
            return Err(err("unsupported film resolution or shadow size"));
        }
        if self.steady.world.resident.len() != self.steady.world.manifest.pages.len() {
            return Err(err("all geometry pages must be resident before film capture"));
        }
        self.clock = None;
        let d = &self.device;
        if self.steady.shadow[0].width != shadows {
            self.steady.shadow = crate::sun_pair::SunPair::new(d, shadows);
            self.steady.distant.invalidate();
            self.bind = SteadyBindings::new(d, &self.program, &self.steady);
            self.targets.rebind_steady(d, &self.program, &self.steady);
            // A film can choose a different atlas size from the new player's
            // default. Rebind any scene readers before the first shutter sample.
            self.extensions.lighting_changed();
        }
        let sum = empty(d, "film linear accumulation", B::STORAGE | B::COPY_SRC, size);
        let params = empty(d, "sample weight and channel", B::UNIFORM | B::COPY_DST, 16);
        let shader = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("linear shutter integration"),
            source: w::ShaderSource::Wgsl(include_str!("shaders/cinema.wgsl").into()),
        });
        let resolve = cs(d, &shader, "accumulate");
        let channels = channels(d, &self.targets, &resolve, &sum, &params);
        self.film = Some(Film{ sum, params, resolve, channels, poses: Vec::new(), pose_bytes: 0 });
        Ok(())
    }

    #[wasm_bindgen(js_name = filmKey)]
    pub fn film_key(&mut self, game: &Game) -> JsResult<()> {
        let film = self.film.as_mut().ok_or_else(|| err("film not started"))?;
        if film.poses.len() != game.run.state.tick as usize {
            return Err(err("film keys must be committed exactly once per tick starting at 0"));
        }
        let pose = self.steady.cast.film_key(&game.run.state);
        film.pose_bytes += pose.bytes();
        if film.pose_bytes > 96 * 1024 * 1024 {
            return Err(err("clip history exceeds 96 MiB; shorten the take"));
        }
        film.poses.push(pose);
        Ok(())
    }

    #[wasm_bindgen(js_name = filmSample)]
    pub fn film_sample(&self, weight: f32, first: bool, motion: bool) -> JsResult<()> {
        let film = self.film.as_ref().ok_or_else(|| err("film not started"))?;
        if self.frames == 0 || !(weight > 0. && weight <= 1.) {
            return Err(err("invalid film sample"));
        }
        let channel = if motion {2} else if self.frame.settings[2] != 0 {1} else {0};
        let [w,h,_,_] = self.targets.dimensions();
        let params = [weight, first as u8 as f32, motion as u8 as f32, 0.];
        self.queue.write_buffer(&film.params, 0, bytemuck::cast_slice(&params));
        let mut cmd = self.device.create_command_encoder(&Default::default());
        dispatch(&mut cmd, "integrate film sample", &film.resolve, &film.channels[channel],
                 w.div_ceil(8), h.div_ceil(8), None);
        self.queue.submit([cmd.finish()]);
        Ok(())
    }

    #[wasm_bindgen(js_name = filmPixels)]
    pub async fn film_pixels(&self, row: u32, rows: u32) -> JsResult<Vec<u8>> {
        let film = self.film.as_ref().ok_or_else(|| err("film not started"))?;
        let [w,h,_,_] = self.targets.dimensions();
        if rows == 0 || row >= h || rows > h - row || rows > 256 {
            return Err(err("film readback requires 1 to 256 rows inside the frame"));
        }
        let pitch = u64::from(w) * 16;
        let len = pitch * u64::from(rows);
        let output = self.staging(len as usize);
        let mut cmd = self.device.create_command_encoder(&Default::default());
        cmd.copy_buffer_to_buffer(&film.sum, pitch * u64::from(row), &output, 0, len);
        self.queue.submit([cmd.finish()]);
        let bytes = mapped(&output).await?;
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        Ok(bytes)
    }
}

/// Direct a presentation pose without changing a single authoritative byte.
/// Only already-driven entities may receive a shot layer.
pub(super) fn overrides(
    source: &world::State,
    alpha: f32,
    layers: &std::collections::BTreeMap<String,Value>
) -> JsResult<world::State> {
    if layers.len()>128 {return Err(err("film override budget exceeded"))}
    let mut state=source.clone();
    let play=state.play.as_mut().or(state.passive.as_mut()).ok_or_else(||err("animation tracks require a driven scene"))?;
    for (id,layer) in layers{
        let pose=source.presentation(id,alpha).ok_or_else(||err(format!("missing actor {id}")))?;
        let (layer,edit)=world::visual::film::project(&pose,layer).map_err(err)?;
        if let Some(edit)=edit{play.joint_layers.direct(id,&edit)}
        play.poses.insert(id.clone(),layer.clone());
        play.previous.insert(id.clone(),layer);
    }
    Ok(state)
}
