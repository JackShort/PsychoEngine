//! Baked light: the path tracer started from the texels of an atlas instead
//! of from a camera. The frame that the last draw committed gives the scene,
//! without anything that moves, and the cook has given every still part its
//! room (art::visual::room). Works through the parts in batches, a short job
//! at a time, like a picture does. See docs/baked-light.md.
use super::*;
use art::visual::light;
use cover::{Cover, Face, SPOTS, Texel};
use finish::Field;

#[path = "bake/again.rs"]
mod again;
#[path = "bake/air.rs"]
mod air;
#[path = "bake/cover.rs"]
mod cover;
#[path = "bake/mirror.rs"]
mod mirror;
#[path = "bake/walk.rs"]
mod walk;
#[path = "bake/finish.rs"]
mod finish;

/// Texels that are traced at once, and the words of each: match path_bake.wgsl.
const BATCH: usize = 1 << 16;
const WORDS: usize = 7;
const GROUP: u32 = 64;

#[derive(Deserialize, serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Paths a texel.
    samples: u32,
    /// Times a path may scatter after the texel's own surface.
    bounces: u32,
    /// The brightest a path may be. Absent, nothing is clamped.
    #[serde(skip_serializing_if = "Option::is_none")]
    clamp: Option<f32>,
    seed: u32,
    /// Rounds of the noise filter.
    smooth: u32,
    /// One direction for all colours of a texel, at half the bytes.
    shared: bool,
    /// Metres between the probes of the air, 0 for none.
    probe_spacing: f32,
    /// Texels along a face of the pictures for reflection volumes, 0 for none.
    reflection_edge: u32,
    /// Trace only the parts at these places of the atlas, 0 for the probes and
    /// from 1 the reflection volumes.
    #[serde(skip_serializing_if = "Option::is_none")]
    only: Option<Vec<u32>>,
    /// Boxes, lowest corner first, where something stood in the last bake
    /// that is gone. What came the bake sees for itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    gone: Vec<[f32; 6]>,
}
impl Default for Options {
    fn default() -> Self {
        Self { samples: 256, bounces: 8, clamp: None, seed: 0, smooth: 4, shared: false, probe_spacing: 0.5, reflection_edge: 64, only: None, gone: vec![] }
    }
}
impl Options {
    fn check(&self) -> Result<(), String> {
        if !(4..=65536).contains(&self.samples) || self.bounces > 64 || self.smooth > 32 || self.clamp.is_some_and(|c| !(c > 0. && c.is_finite())) {
            return Err("baked light takes 4 to 65536 samples, up to 64 bounces, up to 32 rounds of smoothing and a clamp above 0".into());
        }
        if self.probe_spacing != 0. && !(0.1..=64.).contains(&self.probe_spacing) {
            return Err("probeSpacing takes 0.1 to 64 metres, or 0 for no probes".into());
        }
        if self.reflection_edge != 0 && !(self.reflection_edge.is_power_of_two() && (16..=512).contains(&self.reflection_edge)) {
            return Err("reflectionEdge takes 16, 32, 64, 128, 256 or 512 texels, or 0 for no reflections".into());
        }
        Ok(())
    }
}
/// A part under way.
struct Part {
    place: u32,
    faces: Vec<Face>,
    size: [u32; 2],
    /// What keeps the light of the last bake.
    stays: Option<again::Stays>,
}
struct Open {
    part: usize,
    cover: Cover,
    field: Field,
    /// Texels handed out to batches, and those that came back.
    sent: usize,
    back: usize,
    lost: usize,
}
/// The light of a finished part: `rgb9e5` texels, layer after layer. At place
/// 0 the probes of the air, a row of `light::PROBE` words for each, and from
/// 1 the reflection volumes, level after level and face after face.
#[derive(Clone)]
pub struct Finished {
    pub place: u32,
    pub size: [u32; 2],
    pub texels: Vec<u32>,
}
struct Batch {
    /// Whether these are to compare the light of the last bake with, and
    /// their parts are given by their place.
    look: bool,
    /// The part among the open ones by its number, and the texel in it.
    texels: Vec<(usize, u32)>,
    samples: u32,
    first: u32,
}
pub(super) struct Bake {
    options: Options,
    kernels: std::rc::Rc<Kernels>,
    uniform: Buffer,
    sums: Buffer,
    mark: Buffer,
    groups: [BindGroup; 2],
    volumes: Option<BindGroup>,
    run: Run,
    parts: Vec<Part>,
    again: again::Again,
    /// The next part to open, and texels of all parts and of those done.
    next: usize,
    area: u64,
    done_area: u64,
    open: Vec<Open>,
    batch: Option<Batch>,
    /// What comes after all parts, last first.
    extras: Vec<Box<dyn walk::Extra>>,
    /// Texels a job, so that it takes about JOB_MS.
    job: u32,
    ready: Vec<Finished>,
    traced_ms: f64,
    finish_ms: f64,
    texels: u64,
    filled: u64,
    /// Sums over all texels: noise, brightness, and brightness that rare
    /// paths brought and that was taken out.
    noise: [f64; 3],
    blocks: Vec<Value>,
    report: Value,
    done: bool,
    _held: Vec<Buffer>,
}
impl Bake {
    /// Open parts until a batch is full or all have been handed out.
    fn fill(&mut self) -> Option<(Batch, Vec<[f32; WORDS * 4]>)> {
        let begun = super::super::super::timestamp();
        let rows = self.again.fill();
        if !rows.is_empty() {
            self.finish_ms += super::super::super::timestamp() - begun;
            let texels = rows.iter().map(|r| (r.0, r.1)).collect();
            return Some((Batch { look: true, texels, samples: 0, first: 0 }, rows.into_iter().map(|r| r.2).collect()));
        }
        self.parts.append(&mut self.again.changed);
        let mut texels = vec![];
        let mut words = vec![];
        loop {
            if self.open.last().is_none_or(|o| o.sent == o.cover.texels.len()) {
                let Some(part) = self.parts.get(self.next) else { break };
                let mut cover = cover::cover(&part.faces, part.size);
                let mut field = Field::new(part.size, cover.chart.clone());
                if let Some(stays) = &part.stays {
                    stays.open(&mut cover, &mut field, &part.faces);
                }
                self.open.push(Open { part: self.next, cover, field, sent: 0, back: 0, lost: 0 });
                self.next += 1;
            }
            let open = self.open.last_mut().unwrap();
            let room = (BATCH - texels.len()).min(open.cover.texels.len() - open.sent);
            for t in &open.cover.texels[open.sent..open.sent + room] {
                words.push(row(t));
                texels.push((open.part, t.index));
            }
            open.sent += room;
            if texels.len() == BATCH {
                break;
            }
        }
        self.finish_ms += super::super::super::timestamp() - begun;
        (!texels.is_empty()).then_some((Batch { look: false, texels, samples: 0, first: 0 }, words))
    }
    /// Take in what a batch found, and finish the parts that have it all.
    fn absorb(&mut self, batch: &Batch, rows: &[[f32; WORDS * 4]]) {
        let begun = super::super::super::timestamp();
        if batch.look {
            for (&(place, texel), row) in batch.texels.iter().zip(rows) {
                self.again.take(place, texel, &row[SPOTS * 3..], batch.samples);
            }
            for kept in self.again.settle(if self.options.shared { 2 } else { 4 }) {
                self.done_area += u64::from(kept.size[0]) * u64::from(kept.size[1]);
                self.ready.push(kept);
            }
            self.finish_ms += super::super::super::timestamp() - begun;
            return;
        }
        let mut at = 0;
        for (&(part, texel), row) in batch.texels.iter().zip(rows) {
            while self.open[at].part != part {
                at += 1;
            }
            let open = &mut self.open[at];
            let (i, sums) = (texel as usize, &row[SPOTS * 3..]);
            let n = sums[3];
            open.back += 1;
            self.texels += 1;
            if inside(n, batch.samples, sums[7]) {
                open.lost += 1;
                continue;
            }
            let mut value = [0.; 12];
            value[..3].copy_from_slice(&sums[..3]);
            (0..3).for_each(|k| value[3 + k * 3..6 + k * 3].copy_from_slice(&sums[4 + k * 4..7 + k * 4]));
            let f = &mut open.field;
            f.known[i] = true;
            f.value[i] = value.map(|v| v / n);
            f.bright[i] = sums[7] / n;
            f.error[i] = (sums[11] / n - f.bright[i] * f.bright[i]).max(0.) / (n - 1.);
            self.noise[0] += f64::from(f.error[i].sqrt());
            self.noise[1] += f64::from(f.bright[i]);
        }
        while self.open.first().is_some_and(|o| o.back == o.cover.texels.len()) {
            let mut open = self.open.remove(0);
            let f = &mut open.field;
            if self.options.smooth > 0 {
                self.noise[2] += f.calm();
            }
            f.smooth(self.options.smooth as usize);
            let filled = f.fill();
            f.close(&open.cover.seams);
            self.filled += filled as u64;
            let part = &self.parts[open.part];
            self.done_area += part.area();
            let area = part.area() as usize;
            let mut words = vec![0; area * if self.options.shared { 2 } else { 4 }];
            for (i, value) in f.value.iter().enumerate() {
                let (packed, n) = Field::pack(value, self.options.shared);
                (0..n).for_each(|k| words[k * area + i] = packed[k]);
            }
            if let Some(stays) = &part.stays {
                stays.close(&mut words, part.size);
            }
            self.ready.push(Finished { place: part.place, size: part.size, texels: words });
            let texels = open.cover.texels.len();
            let mean = f.bright.iter().zip(&f.chart).filter(|(_, c)| **c != 0).map(|(b, _)| f64::from(*b)).sum::<f64>() / texels.max(1) as f64;
            self.blocks.push(json!({"place": part.place, "size": part.size, "texels": texels, "inside": open.lost, "brightness": mean}));
        }
        self.finish_ms += super::super::super::timestamp() - begun;
    }
    /// Fit the next job to JOB_MS after one of `spent` paths that began then.
    fn timed(&mut self, begun: f64, spent: u32) {
        let ms = (super::super::super::timestamp() - begun).max(0.1);
        self.traced_ms += ms;
        let fit = f64::from(spent) * JOB_MS / ms;
        self.job = (fit.min(f64::from(self.job) * 2.) as u32).clamp(1 << 10, 1 << 22);
    }
    fn status(&self) -> Value {
        let mut out = self.report.clone();
        let batch = self.batch.as_ref().filter(|b| !b.look).map_or(0., |b| b.texels.len() as f64 * (f64::from(b.samples) + f64::from(b.first) / b.texels.len() as f64) / f64::from(self.options.samples));
        let open: u64 = self.open.iter().map(|o| o.back as u64).sum();
        let batch = batch + self.extras.last().map_or(0., |e| e.share() * e.area() as f64);
        out["progress"] = json!(if self.done { 1. } else { ((self.done_area as f64 + open as f64 + batch) / self.area.max(1) as f64).min(0.999) });
        out["parts"] = json!(self.parts.len());
        if self.again.asked > 0 {
            out["kept"] = json!(self.again.kept);
        }
        out["texels"] = json!(self.texels);
        out["filled"] = json!(self.filled);
        out["noise"] = json!(self.noise[0] / self.noise[1].max(1e-12));
        out["dropped"] = json!(self.noise[2] / self.noise[1].max(1e-12));
        out["traceMs"] = json!(self.traced_ms);
        out["finishMs"] = json!(self.finish_ms);
        out["samples"] = json!(self.options.samples);
        out["bounces"] = json!(self.options.bounces);
        out["done"] = json!(self.done);
        if self.done {
            out["blocks"] = json!(self.blocks);
        }
        out
    }
}
/// Whether a texel lies inside of something: all but `n` of its paths saw
/// back faces. In a corner where three walls touch more of them slip along
/// the faces, and find nothing. Such a dark texel would hand its darkness on
/// to all that is filled beside it, up to where a wall is seen.
fn inside(n: f32, samples: u32, bright: f32) -> bool {
    n < 2. || n < samples as f32 * if bright > 0. { 0.12 } else { 0.5 }
}
/// The words that a texel starts with.
fn row(t: &Texel) -> [f32; WORDS * 4] {
    let mut row = [0f32; WORDS * 4];
    for (k, (id, [u, v])) in t.spots.iter().enumerate() {
        row[k * 3..k * 3 + 3].copy_from_slice(&[f32::from_bits(*id), *u, *v]);
    }
    row
}
impl Part {
    fn area(&self) -> u64 {
        u64::from(self.size[0]) * u64::from(self.size[1])
    }
}

impl Renderer {
    /// Start to bake the light of the frame that the last draw committed,
    /// after `path_arm`. Returns what is baked, as JSON. `known` is light of
    /// an earlier bake for the same places of the atlas: a part keeps it if a
    /// sample of its texels shows no other light in this scene.
    /// Each has a place, a size and texels, like [`Finished`].
    pub async fn bake_start(&self, game: &Game, options: &str, known: Vec<(u32, [u32; 2], Vec<u32>)>) -> JsResult<String> {
        let options: Options = world::parse_json(options).map_err(err)?;
        options.check().map_err(err)?;
        if self.frames == 0 || self.last_tick != game.tick() || self.frame.settings[2] != 0 {
            return Err(err("baked light needs a drawn frame at the current tick"));
        }
        let visuals = self.steady.world.visuals.as_ref().filter(|v| v.is_gathered()).ok_or_else(|| err("call path_arm before the draw that bake_start works from"))?;
        if visuals.baked.as_ref().is_none_or(|b| !b.ready) {
            return Err(err("this level has no room for baked light, or its page has not arrived"));
        }
        let mut slot = self.path.bake.try_borrow_mut().map_err(|_| err("light is already being baked"))?;
        self.path.stop.set(false);
        *slot = None;
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let oom = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let bake = self.bake_build(options, &game.project, known).await;
        let a = oom.pop().await;
        let b = validation.pop().await;
        if let Some(e) = a.or(b) {
            return Err(err(e));
        }
        let bake = bake?;
        let report = bake.status().to_string();
        *slot = Some(bake);
        Ok(report)
    }
    async fn bake_build(&self, options: Options, project: &world::Project, known: Vec<(u32, [u32; 2], Vec<u32>)>) -> JsResult<Bake> {
        let d = &self.device;
        let started = super::super::super::timestamp();
        let volumes = Volumes::gather(&self.native_plugins, &crate::plugin::TraceCtx { device: d, queue: &self.queue }).map_err(err)?;
        let kernels = self.path_kernels(project, &volumes.code).map_err(err)?;
        let kernel = kernels.bake.get_or_init(|| cs(d, &shader(d, "light baker", &bake_source(&kernels.code), true), "path_bake"));
        let compiled = super::super::super::timestamp();
        let scene = self.path_world(&kernels, &volumes, project, true).await?;
        let visuals = self.steady.world.visuals.as_ref().unwrap();
        let baked = visuals.baked.as_ref().unwrap();
        let indices: Vec<u32> = bytemuck::pod_collect_to_vec(&self.copy_buffer(&visuals.indices).await?);
        let mut parts = parts(&scene, visuals.gathered(), &indices, baked);
        let bounds: BTreeMap<u32, Vec<f32>> = parts.iter().map(|p| (p.place, again::around(p).iter().flat_map(|v| v.to_array()).collect())).collect();
        parts.retain(|p| options.only.as_ref().is_none_or(|o| o.contains(&p.place)));
        let probes = air::plan(&scene, visuals.gathered(), options.probe_spacing);
        let (reflections, without) = mirror::plan(&project.game.environment.reflection_probes, options.reflection_edge);
        let wanted = |place: u32| options.only.as_ref().is_none_or(|o| o.contains(&place));
        let sums = empty(d, "baked light sums", Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST, BATCH * WORDS * 16);
        // Only path_air reads the last number of `world`.
        let reach = probes.map_or(0., |p| p.step.into_iter().fold(0f32, f32::max) * air::REACH);
        let trace = Run {
            size: [0; 4],
            sample: [0, options.bounces, options.seed, scene.total],
            // Lamps are things that a ray can meet once it has scattered.
            places: [scene.flat, 0, 0, 0],
            limits: [options.clamp.unwrap_or(0.), 0., 0., 0.],
            world: [scene.world[0], scene.world[1], scene.world[2], reach],
        };
        let mut params = bytemuck::bytes_of(&trace).to_vec();
        params.extend_from_slice(bytemuck::cast_slice(&kernels.table));
        let uniform = upload(d, "light baker run", Usage::UNIFORM | Usage::COPY_DST, &params);
        let own = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("light baker"),
            layout: &kernel.get_bind_group_layout(1),
            entries: &[buf(0, &scene.nodes), buf(1, &scene.triangles), buf(2, &scene.mesh), buf(3, &sums), buf(4, &uniform)],
        });
        let mut known: BTreeMap<u32, Finished> = known.into_iter().map(|(place, size, texels)| (place, Finished { place, size, texels })).collect();
        let mut changes: Vec<again::Box3> = options.gone.iter().map(|b| [art::Vec3::from_slice(b), art::Vec3::from_slice(&b[3..])]).collect();
        if !known.is_empty() {
            changes.extend(parts.iter().filter(|p| !known.contains_key(&p.place)).map(again::around));
        }
        for (i, v) in project.game.environment.reflection_probes.iter().enumerate() {
            let [middle, half] = [v.center, v.half_extents].map(art::Vec3::from);
            if changes.iter().any(|[lo, hi]| lo.cmple(middle + half).all() && hi.cmpge(middle - half).all()) {
                known.remove(&(1 + i as u32));
            }
        }
        let mut extras: Vec<Box<dyn walk::Extra>> = vec![];
        if let Some(mirror) = &reflections {
            let left: Vec<usize> = (0..mirror.captures.len()).filter(|i| wanted(1 + *i as u32)).collect();
            if !left.is_empty() {
                let desk = self.bake_desk(&kernels, &scene, &volumes, &uniform, "path_mirror", mirror::WORDS);
                extras.push(Box::new(mirror::Run::new(mirror.clone(), left, options.samples * 2, desk, &mut known)));
            }
        }
        if let Some(probes) = probes.filter(|_| wanted(0)) {
            let desk = self.bake_desk(&kernels, &scene, &volumes, &uniform, "path_air", air::WORDS);
            extras.push(Box::new(air::Run::new(probes, options.samples, desk)));
        }
        if parts.is_empty() && extras.is_empty() {
            return Err(err("nothing in this frame has room for baked light"));
        }
        let mut report = scene.report;
        report["bounds"] = json!(bounds);
        report["air"] = json!(probes);
        report["mirror"] = json!(reflections);
        report["withoutReflections"] = json!(without);
        report["setupMs"] = json!(compiled - started);
        let area = parts.iter().map(Part::area).sum::<u64>() + extras.iter().map(|e| e.area()).sum::<u64>();
        let layers = if options.shared { 2 } else { 4 };
        let again = again::Again::new(&mut parts, &mut known, changes, layers);
        let sun = self.bake_sun();
        report["sun"] = json!(sun);
        report["layers"] = json!(layers);
        Ok(Bake {
            groups: [self.path_group(&kernels, kernel, &scene.uniform), own],
            volumes: volumes.group(d, kernel),
            uniform,
            sums,
            mark: empty(d, "light baker mark", Usage::COPY_SRC, 4),
            run: trace,
            area,
            again,
            extras,
            done_area: 0,
            parts,
            next: 0,
            open: vec![],
            batch: None,
            job: 1 << 13,
            ready: vec![],
            traced_ms: 0.,
            finish_ms: 0.,
            texels: 0,
            filled: 0,
            noise: [0.; 3],
            blocks: vec![],
            report,
            done: false,
            options,
            _held: vec![scene.uniform, scene.nodes, scene.triangles, scene.mesh],
            kernels: kernels.clone(),
        })
    }
    /// The sun of the frame, as baked light remembers it.
    fn bake_sun(&self) -> [f32; 4] {
        crate::baked::sun(&self.frame)
    }
    async fn bake_run(&self, bake: &mut Bake, budget: f64) -> JsResult<()> {
        let begun = super::super::super::timestamp();
        while !bake.done && super::super::super::timestamp() - begun < budget && !self.path.stop.get() {
            if bake.batch.is_none() {
                let Some((batch, words)) = bake.fill() else {
                    let Some(mut extra) = bake.extras.pop() else {
                        bake.done = true;
                        break;
                    };
                    let (desk, walk) = extra.work();
                    if !self.bake_rows(bake, desk, walk).await? || extra.turn(&mut bake.report, &mut bake.ready) {
                        bake.extras.push(extra);
                    } else {
                        bake.done_area += extra.area();
                    }
                    continue;
                };
                self.queue.write_buffer(&bake.sums, 0, bytemuck::cast_slice(&words));
                bake.batch = Some(batch);
            }
            let Some(mut batch) = bake.batch.take() else { break };
            let total = batch.texels.len() as u32;
            let tick = super::super::super::timestamp();
            // Several samples of a small batch, or a share of one of a large.
            let (mut spent, mut jobs) = (0, 0);
            while spent < bake.job && jobs < 16 && batch.samples < bake.options.samples {
                let count = (total - batch.first).min(bake.job.div_ceil(GROUP) * GROUP);
                bake.run.size = [total, 0, batch.first, count];
                bake.run.sample[0] = batch.samples;
                self.queue.write_buffer(&bake.uniform, 0, bytemuck::bytes_of(&bake.run));
                self.bake_dispatch(bake.kernels.bake.get().unwrap(), &bake.groups, bake.volumes.as_ref(), count);
                (spent, jobs) = (spent + count, jobs + 1);
                batch.first += count;
                if batch.first >= total {
                    (batch.first, batch.samples) = (0, batch.samples + 1);
                }
            }
            self.copy_buffer(&bake.mark).await?;
            bake.timed(tick, spent);
            if batch.samples >= bake.options.samples {
                let rows: Vec<[f32; WORDS * 4]> = bytemuck::pod_collect_to_vec(&self.copy_part(&bake.sums, batch.texels.len() * WORDS * 16).await?);
                bake.absorb(&batch, &rows);
            } else {
                bake.batch = Some(batch);
            }
        }
        Ok(())
    }
    fn bake_dispatch(&self, kernel: &w::ComputePipeline, groups: &[BindGroup; 2], volumes: Option<&BindGroup>, count: u32) {
        let mut e = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor { label: Some("light baker"), timestamp_writes: None });
            pass.set_pipeline(kernel);
            pass.set_bind_group(0, &groups[0], &[]);
            pass.set_bind_group(1, &groups[1], &[]);
            if let Some(volumes) = volumes {
                pass.set_bind_group(2, volumes, &[]);
            }
            pass.dispatch_workgroups(count.div_ceil(GROUP), 1, 1);
        }
        self.queue.submit([e.finish()]);
    }
    async fn copy_part(&self, from: &Buffer, bytes: usize) -> JsResult<Vec<u8>> {
        let staging = self.staging(bytes);
        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(from, 0, &staging, 0, bytes as u64);
        self.queue.submit([e.finish()]);
        mapped(&staging).await
    }
    /// Work for about `ms` milliseconds and return the progress as JSON.
    pub async fn bake_step(&self, ms: f64) -> JsResult<String> {
        let mut slot = self.path.bake.try_borrow_mut().map_err(|_| err("light is already being baked"))?;
        let bake = slot.as_mut().ok_or_else(|| err("no light is being baked"))?;
        let ran = self.bake_run(bake, ms).await;
        let status = bake.status().to_string();
        if self.path.stop.get() {
            *slot = None;
            return Err(err("the bake was cancelled"));
        }
        ran?;
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        Ok(status)
    }
    /// The parts that were finished since the last call.
    pub fn bake_take(&self) -> JsResult<Vec<Finished>> {
        let mut slot = self.path.bake.try_borrow_mut().map_err(|_| err("light is still being baked"))?;
        let bake = slot.as_mut().ok_or_else(|| err("no light is being baked"))?;
        Ok(std::mem::take(&mut bake.ready))
    }
    /// Cancel. A step under way ends with its current job.
    pub fn bake_stop(&self) {
        self.path.stop.set(true);
        if let Ok(mut slot) = self.path.bake.try_borrow_mut() {
            *slot = None;
        }
    }
}
pub(super) fn bake_source(trace: &str) -> String {
    [trace, include_str!("../shaders/path_bake.wgsl")].join("\n")
}
/// The triangles of every part with room in the atlas, by its place there.
fn parts(scene: &Scene, gathered: &[crate::visual::Gathered], indices: &[u32], baked: &crate::baked::Baked) -> Vec<Part> {
    let mut leaf = vec![u32::MAX; scene.total as usize];
    scene.order.iter().enumerate().for_each(|(i, &id)| leaf[id as usize] = i as u32);
    let mut found = BTreeMap::<u32, Vec<Face>>::new();
    for chunk in scene.models.values().flat_map(|l| &l.chunks) {
        let place = gathered[chunk.placement as usize].place;
        if place == 0 || chunk.page != 0 {
            continue;
        }
        for t in 0..chunk.triangles {
            let id = chunk.out + t;
            // Triangles without any area are not among the leaves.
            if leaf[id as usize] == u32::MAX {
                continue;
            }
            let uv = [0, 1, 2].map(|k| baked.coordinate(indices[(chunk.first + t * 3 + k) as usize]).unwrap_or(light::NOWHERE));
            if uv.contains(&light::NOWHERE) {
                continue;
            }
            let at = id as usize * scene::POINT_WORDS;
            found.entry(place).or_default().push(Face {
                id: leaf[id as usize],
                uv: uv.map(|c| [c & 0xffff, c >> 16].map(|v| v as f32 / light::STEPS as f32)),
                corners: [0, 3, 6].map(|k| art::Vec3::from_slice(&scene.corners[at + k..])),
            });
        }
    }
    let part = |(place, faces): (u32, Vec<Face>)| {
        let end = |k: usize| faces.iter().flat_map(|f| &f.uv).map(|p| p[k]).fold(0f32, f32::max).ceil() as u32;
        Part { place, size: [end(0), end(1)], faces, stays: None }
    };
    let mut parts: Vec<Part> = found.into_iter().map(part).collect();
    // Small ones first: a bake that is stopped keeps the parts it finished.
    parts.sort_by_key(|p| (p.area(), p.place));
    parts
}

#[cfg(test)]
#[path = "bake/tests.rs"]
pub(super) mod tests;
#[cfg(test)]
#[path = "bake/shown.rs"]
mod shown;
