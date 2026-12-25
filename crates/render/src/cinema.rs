//! Optional, offscreen only. One full-frame float32 accumulator shares all
//! upstream player passes. Readback stripes have no optical seams because the
//! lens, lighting and screen-space effects are evaluated on the entire image.
use super::*;
use crate::{gpu_sim, particles};
use std::sync::Arc;
use wgpu::BufferUsages as B;

pub(super) struct Film {
    sum: Buffer,
    params: Buffer,
    resolve: ComputePipeline,
    channels: [BindGroup; 3],
}

/// Names a stretch of ticks that the simulation of cloth, hair and particles goes through in
/// order: any number for the shot, and the tick at which it starts from rest.
#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub(super) struct Run(pub(super) u32, pub(super) u32);

/// The simulation on its way to the exposures of a film, to a still or to the pictures of a clip.
/// Every draw takes it from the tick before, so a picture does not depend on what was drawn last.
#[derive(Default)]
pub(super) struct Lead {
    held: Vec<Moment>,
    /// Where the last step ended, while nothing else was drawn.
    at: Option<(Run, u32, Arc<gpu_sim::Held>)>,
    advancing: bool,
    clock: u32,
}
struct Moment {
    run: Run,
    tick: u32,
    used: u32,
    models: Arc<gpu_sim::Held>,
    particles: Option<particles::ParticleHeld>,
}
impl Moment {
    fn bytes(&self) -> usize {
        self.models.bytes() + self.particles.as_ref().map_or(0, particles::ParticleHeld::bytes)
    }
}
impl Lead {
    pub(super) fn bytes(&self) -> usize {
        self.held.iter().map(Moment::bytes).sum()
    }
    pub(super) fn advancing(&self) -> bool {
        self.advancing
    }
    /// What is held belongs to other models or to another game.
    pub(super) fn leave(&mut self) {
        self.held.clear();
        self.at = None;
    }
}
/// Memory for moments beyond those the exposure at hand needs.
const LEAD_BYTES: usize = 64 << 20;
const LEAD_MOMENTS: usize = 64;
/// Ticks between the moments that a film holds for a shot that runs backwards or is drawn again. Its
/// worker compares the game's digest before each of them (`simulate` in cinema-runtime.mjs).
const LEAD_STRIDE: u32 = 64;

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
        self.sum.size() as usize + 16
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
        // Models that only the cells of a streamed world place come with the pictures that show them.
        let world = &self.steady.world;
        let later = |id| world.visuals.as_ref().is_some_and(|v| v.of_cells(id));
        if world.manifest.pages.iter().any(|p| !world.resident.contains(&p.id) && !later(p.id)) {
            return Err(err("all other geometry pages must be resident before film capture"));
        }
        self.clock = None;
        let d = &self.device;
        let sun = self.steady.shadow[0].width != shadows;
        if sun {
            self.steady.shadow = crate::sun_pair::SunPair::new(d, shadows);
            self.steady.distant.invalidate();
        }
        if self.steady.local.film(d) || sun {
            self.bind = SteadyBindings::new(d, &self.program, &self.steady, self.water_records_buffer());
            self.targets.rebind_steady(d, &self.program, &self.steady, self.bind.viewmodel_uniform());
        }
        let sum = empty(d, "film linear accumulation", B::STORAGE | B::COPY_SRC, size);
        let params = empty(d, "sample weight and channel", B::UNIFORM | B::COPY_DST, 16);
        let shader = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("linear shutter integration"),
            source: w::ShaderSource::Wgsl(world::wgsl!("shaders/cinema.wgsl").into()),
        });
        let resolve = cs(d, &shader, "accumulate");
        let channels = channels(d, &self.targets, &resolve, &sum, &params);
        self.film = Some(Film{ sum, params, resolve, channels });
        Ok(())
    }

    /// Whether anything in the level remembers where it has been: cloth, hair, ribbons, or what
    /// particles leave on impact.
    #[wasm_bindgen(js_name = filmSimulates)]
    pub fn film_simulates(&self) -> bool {
        self.steady.fx.remembers()
            || self.steady.world.visuals.as_ref().is_some_and(|v| v.uses_presentation_sim())
    }

    /// Begin an exposure that needs the simulation at `ticks`, in the order in which they come,
    /// and return for each the tick from which to step there. That is the tick itself if it is
    /// held, and the one before `run` starts if nothing on the way is. `afresh` lets go of all
    /// that is held: a still can come from another game than the one before.
    #[wasm_bindgen(js_name = filmSimulationOpen)]
    pub fn film_simulation_open(&mut self, shot: u32, from: u32, ticks: &[u32], afresh: bool) -> JsResult<Vec<i32>> {
        let (run, lead) = (Run(shot, from), &mut self.lead);
        if afresh {
            lead.leave();
        }
        lead.clock += 1;
        let mut before = from as i32 - 1;
        Ok(ticks.iter().map(|&tick| {
            let held = lead.held.iter_mut().filter(|m| m.run == run && m.tick <= tick).max_by_key(|m| m.tick);
            let start = held.map_or(from as i32 - 1, |m| {
                m.used = lead.clock;
                m.tick as i32
            });
            let start = start.max(before);
            before = tick as i32;
            start
        }).collect())
    }

    /// Advance the simulation of `run` to the game's tick, from the tick before or from rest at
    /// the start of the run, and draw nothing. `keep` holds the result for the draws of this
    /// exposure, which name the run as `filmRun`.
    #[wasm_bindgen(js_name = filmSimulationStep)]
    pub fn film_simulation_step(&mut self, game: &Game, options: &str, keep: bool) -> JsResult<()> {
        self.lead.advancing = true;
        // Between two pictures of a clip their light goes on.
        let light = (self.light_frame, self.generation);
        let outcome = self.draw(game, options);
        (self.light_frame, self.generation) = light;
        self.lead.advancing = false;
        outcome?;
        let (run, tick, models) = self.lead.at.clone().ok_or_else(|| err("the simulation did not step"))?;
        let filming = self.film.is_some();
        if !keep && !(filming && (tick - run.1).is_multiple_of(LEAD_STRIDE)) {
            return Ok(());
        }
        let particles = if self.steady.fx.has_stateful() {
            let mut commands = self.device.create_command_encoder(&Default::default());
            let held = self.steady.fx.hold(&self.device, &mut commands);
            self.queue.submit([commands.finish()]);
            held
        } else {
            None
        };
        let lead = &mut self.lead;
        // A still or a clip never goes back.
        lead.held.retain(|m| filming && (m.run != run || m.tick != tick));
        // Only what this exposure needs must stay.
        let used = lead.clock - u32::from(!keep);
        lead.held.push(Moment { run, tick, used, models, particles });
        while lead.held.len() > LEAD_MOMENTS || lead.held.iter().map(Moment::bytes).sum::<usize>() > LEAD_BYTES {
            let oldest = (0..lead.held.len()).filter(|&i| lead.held[i].used < lead.clock).min_by_key(|&i| lead.held[i].used);
            let Some(oldest) = oldest else { break };
            lead.held.swap_remove(oldest);
        }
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

    /// Start an exposure that shows only the virtual tiles it asks for. Draw
    /// each of its samples with `tilesOnly` and call `filmTiles` after each,
    /// load what `virtualRequests` lists, then call `filmTilesShow`.
    #[wasm_bindgen(js_name = filmTilesOpen)]
    pub fn film_tiles_open(&mut self) {
        self.steady.materials.tiles.open();
    }

    /// Add every tile the last draw wants to the exposure's. The last sample
    /// starts the readback.
    #[wasm_bindgen(js_name = filmTiles)]
    pub fn film_tiles(&mut self, first: bool, last: bool) {
        let (Some(requests), Some(gather)) = (self.targets.signals.feedback.as_ref(), self.program.gather.as_ref()) else { return };
        let mut cmd = self.device.create_command_encoder(&Default::default());
        self.steady.materials.tiles.encode(&self.device, &self.queue, &mut cmd, gather, &requests.view,
            [requests.width, requests.height], 1, None, first, last);
        self.queue.submit([cmd.finish()]);
    }

    /// Show the loaded tiles, and only those the exposure asked for.
    #[wasm_bindgen(js_name = filmTilesShow)]
    pub fn film_tiles_show(&mut self) {
        self.steady.materials.tiles.show(&self.device, &self.queue);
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

impl Renderer {
    /// Take the simulation to the tick before the game's, for this draw to go on from.
    pub(super) fn film_motion(&mut self, game: &Game, run: Run) -> JsResult<gpu_sim::FilmMotion> {
        let tick = game.run.state.tick;
        let lead = &mut self.lead;
        let last = lead.at.take();
        let entered = game.run.active_level().map_or(0, |v| v.entered);
        let clock = tick.saturating_sub(entered) as f32 / world::HZ as f32;
        let mut motion = gpu_sim::FilmMotion { from: None, clock, advance: lead.advancing };
        if tick <= run.1 {
            return Ok(motion);
        }
        if let Some((_, _, models)) = last.filter(|(r, t, _)| lead.advancing && *r == run && t + 1 == tick) {
            motion.from = Some(models);
            return Ok(motion);
        }
        let held = lead.held.iter().find(|m| m.run == run && m.tick + 1 == tick)
            .ok_or_else(|| err(format!("cloth, hair and particles were not simulated to tick {}", tick - 1)))?;
        motion.from = Some(held.models.clone());
        if let Some(particles) = &held.particles {
            let mut commands = self.device.create_command_encoder(&Default::default());
            self.steady.fx.resume(game.renderer_epoch, particles, &mut commands);
            self.queue.submit([commands.finish()]);
        }
        Ok(motion)
    }

    /// The part of a draw that moves cloth, hair and particles by one tick.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance_film(&mut self, game: &Game, state: &world::State, mut f: Frame, camera: &Camera,
        sight: Sight<'_>, dt: f32, center: Vec3, weather: Vec4) -> JsResult<()> {
        let r = &mut self.steady;
        if let Some(v) = &mut r.world.visuals {
            v.set_wind(weather.x, camera.seconds);
            v.set_presentation_sim(dt, true, false);
            let budget = crate::lighting::dynamic_proxy_budget(r.world.manifest.proxies.len(), camera.boxes.len());
            let ground = game.run.nav.stage.as_ref().map_or_else(|| game.project.game.terrain(), |s| &s.terrain);
            v.update(&self.queue, &r.world.manifest.visuals, state, Some(ground), sight, camera.alpha, true, false, budget, None);
        }
        if r.fx.has_stateful() {
            if r.fx.collides() {
                let moving = r.world.visuals.as_ref().map(|models| models.proxies()).unwrap_or(&[]);
                let planes = r.world.visuals.as_ref().map(|m| m.planes()).unwrap_or_default();
                r.transport.cells = crate::lighting::Cells::of(&game.run, f.eye.truncate());
                let (terrain, water_y) = (game.project.game.terrain(), game.project.game.environment.water_y);
                if self.film.is_some() {
                    r.transport.update(&self.queue, &mut f, center, terrain, water_y, moving, &camera.boxes, &[], true,
                        camera.rays, (0, planes), false);
                } else {
                    r.transport.follow_boxes(&self.queue, &mut f, center, terrain, water_y, moving, &camera.boxes, planes);
                }
            }
            self.queue.write_buffer(&r.uniform, 0, bytemuck::bytes_of(&f));
            let mut commands = self.device.create_command_encoder(&Default::default());
            let water = Self::resolve_water_records(&self.native_plugins, &self.water_records_fallback);
            r.fx.record_stateful(&self.device, &mut commands, &self.program.particles, &r.uniform,
                &r.transport.acceleration, &self.targets.depth.view, water, None, self.frames, true, true);
            self.queue.submit([commands.finish()]);
        }
        let models = Arc::new(r.world.visuals.as_ref().map_or_else(Default::default, |v| v.hold_presentation_sim()));
        if let Some(run) = camera.film_run {
            self.lead.at = Some((run, game.run.state.tick, models));
        }
        Ok(())
    }
}

/// Direct a presentation pose without changing a single authoritative byte.
/// Only already-driven entities may receive a shot layer.
pub(super) fn overrides(
    source: &world::State,
    alpha: f32,
    layers: &std::collections::BTreeMap<String,Value>
) -> JsResult<world::State> {
    let mut state=source.clone();
    let play=state.play.as_mut().ok_or_else(||err("animation tracks require a driven scene"))?;
    for (id,layer) in layers{
        let pose=source.presentation(id,alpha).ok_or_else(||err(format!("missing actor {id}")))?;
        let (layer,edit)=world::visual::film::project(&pose,layer).map_err(err)?;
        if let Some(edit)=edit{play.joint_layers.direct(id,&edit)}
        play.poses.insert(id.clone(),layer.clone());
        play.previous.insert(id.clone(),layer);
    }
    Ok(state)
}
