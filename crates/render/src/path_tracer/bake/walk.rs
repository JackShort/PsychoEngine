//! What a bake traces after its parts: rows of numbers, each with a place or a
//! direction to start from and room for the sums of its paths.
use super::*;

/// One entry point of path_bake.wgsl with all that it reads and writes.
pub(super) struct Desk {
    kernel: w::ComputePipeline,
    groups: [BindGroup; 2],
    volumes: Option<BindGroup>,
    sums: Buffer,
    /// Numbers in a row.
    width: usize,
}
/// Rows that are traced a batch at a time.
pub(super) struct Walk {
    pub rows: Vec<f32>,
    pub samples: u32,
    pub bounces: u32,
    /// The rows that are done, with their sums.
    pub done: Vec<f32>,
    /// Samples and rows of the batch under way. None before it is written.
    batch: Option<(u32, u32)>,
}
impl Walk {
    pub fn new(rows: Vec<f32>, samples: u32, bounces: u32) -> Self {
        Self { done: Vec::with_capacity(rows.len()), rows, samples, bounces, batch: None }
    }
    pub fn share(&self) -> f64 {
        self.done.len() as f64 / self.rows.len().max(1) as f64
    }
}
pub(super) trait Extra {
    fn work(&mut self) -> (&Desk, &mut Walk);
    /// Texels that take about as long, and how much of that is done.
    fn area(&self) -> u64;
    fn share(&self) -> f64;
    /// The walk is over: start the next one, or be done.
    fn turn(&mut self, report: &mut Value, ready: &mut Vec<Finished>) -> bool;
}

impl Renderer {
    pub(super) fn bake_desk(&self, kernels: &Kernels, scene: &Scene, volumes: &Volumes, uniform: &Buffer, entry: &str, words: usize) -> Desk {
        let d = &self.device;
        let slot = if entry == "path_air" { &kernels.air } else { &kernels.mirror };
        let kernel = slot.get_or_init(|| cs(d, &shader(d, "light baker", &bake_source(&kernels.code), true), entry)).clone();
        let sums = empty(d, "light baker rows", Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST, BATCH * words * 16);
        let own = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("light baker rows"),
            layout: &kernel.get_bind_group_layout(1),
            entries: &[buf(0, &scene.nodes), buf(1, &scene.triangles), buf(2, &scene.mesh), buf(3, &sums), buf(4, uniform)],
        });
        Desk { groups: [self.path_group(kernels, &kernel, &scene.uniform), own], volumes: volumes.group(d, &kernel), kernel, sums, width: words * 4 }
    }
    /// Trace one job of a walk. Returns whether all of it is done.
    pub(super) async fn bake_rows(&self, bake: &mut Bake, desk: &Desk, walk: &mut Walk) -> JsResult<bool> {
        let from = walk.done.len();
        let total = ((walk.rows.len() - from) / desk.width).min(BATCH) as u32;
        if total == 0 {
            return Ok(true);
        }
        let to = from + total as usize * desk.width;
        let (mut samples, mut first) = walk.batch.take().unwrap_or_else(|| {
            self.queue.write_buffer(&desk.sums, 0, bytemuck::cast_slice(&walk.rows[from..to]));
            (0, 0)
        });
        let mut run = bake.run;
        run.sample[1] = run.sample[1].min(walk.bounces);
        let begun = super::super::super::super::timestamp();
        let (mut spent, mut jobs) = (0, 0);
        while spent < bake.job && jobs < 16 && samples < walk.samples {
            let count = (total - first).min(bake.job.div_ceil(GROUP) * GROUP);
            run.size = [total, 0, first, count];
            run.sample[0] = samples;
            self.queue.write_buffer(&bake.uniform, 0, bytemuck::bytes_of(&run));
            self.bake_dispatch(&desk.kernel, &desk.groups, desk.volumes.as_ref(), count);
            (spent, jobs) = (spent + count, jobs + 1);
            first += count;
            if first >= total {
                (first, samples) = (0, samples + 1);
            }
        }
        self.copy_buffer(&bake.mark).await?;
        bake.timed(begun, spent);
        if samples < walk.samples {
            walk.batch = Some((samples, first));
            return Ok(false);
        }
        let bytes = self.copy_part(&desk.sums, (to - from) * 4).await?;
        walk.done.extend(bytemuck::pod_collect_to_vec::<u8, f32>(&bytes));
        Ok(to == walk.rows.len())
    }
}
