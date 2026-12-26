//! Non-blocking optional pass timestamps. Query results are drained in short batches.
//! Every resolve slot has a 256-byte aligned offset. No image copy or CPU wait is required.
use crate::{gpu::empty, gpu_parts::{self, Row}, marks::{self, Marks, Part}, shared::Shared};
use serde_json::{Value, json};
use wgpu::{self as w, Buffer, BufferUsages as B, Device, QuerySet};
/// Pictures in a batch while every one of them is measured, see `Timer::next`.
const BATCH: u32 = 32;
/// To read out the times of a picture, the card has to finish it. The next one
/// cannot begin meanwhile, which costs about a millisecond. So only one picture
/// in this many is measured. An odd number, because some passes run in every
/// second, fourth or eighth picture, and a batch should see each of them.
const EVERY: u32 = 5;
/// Pictures in a batch of those.
const SPARSE: u32 = 8;
const PAIRS: u32 = 10;
pub(crate) const PASS_NAMES: [&str; PAIRS as usize] = [
    "culling",
    "shadowNear",
    "shadowFar",
    "giUpdate",
    "forward",
    "pyramid",
    "atmosphere",
    "reconstruct",
    "bloom",
    "transfer",
];
/// Ratio of summed pass durations to total frame GPU span above which passes
/// are flagged as overlapping on device (e.g. Metal TBDR / async queues).
pub(crate) const OVERLAP_THRESHOLD: f32 = 1.15;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PassTiming {
    pub name: &'static str,
    pub start_ms: f32,
    pub end_ms: f32,
    pub raw_ms: f32,
    pub exclusive_ms: f32,
    pub attributed_ms: f32,
    pub attributed_share: f32,
    pub watermark_delta_ms: f32,
    pub overlapped_ms: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FrameTimingSummary {
    pub frame: u32,
    pub total_ms: f32,
    pub pass_sum_ms: f32,
    pub union_ms: f32,
    pub overlap_ms: f32,
    pub overlap_ratio: f32,
    pub union_overlap_ratio: f32,
    pub overlapped: bool,
    pub interface_ms: Option<f32>,
    pub passes: Vec<PassTiming>,
}

/// Sweep-line analysis over core GPU pass intervals `[start_ms, end_ms]`
/// relative to frame start. Computes exact non-overlapping union duration,
/// exclusive time, equal-share attributed time (whose sum equals `union_ms`),
/// and submission-order completion watermark delta.
pub(crate) fn analyze_frame_passes(
    frame: u32,
    total_ms: f32,
    intervals: [Option<(f32, f32)>; PAIRS as usize],
    interface_ms: Option<f32>,
) -> FrameTimingSummary {
    let mut active: Vec<(usize, f32, f32)> = Vec::with_capacity(PAIRS as usize);
    let mut pass_sum_ms = 0.0f32;
    for (idx, item) in intervals.iter().enumerate() {
        if let Some((a, b)) = *item
            && a.is_finite()
            && b.is_finite()
            && b >= a
        {
            active.push((idx, a, b));
            pass_sum_ms += b - a;
        }
    }

    let mut points: Vec<f32> = Vec::with_capacity(active.len() * 2);
    for &(_, a, b) in &active {
        points.push(a);
        points.push(b);
    }
    points.sort_by(f32::total_cmp);
    points.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);

    let mut union_ms = 0.0f32;
    let mut exclusive = [0.0f32; PAIRS as usize];
    let mut attributed = [0.0f32; PAIRS as usize];
    let mut members: Vec<usize> = Vec::with_capacity(active.len());

    for seg in points.windows(2) {
        let (t0, t1) = (seg[0], seg[1]);
        let dt = t1 - t0;
        if dt <= 0.0 {
            continue;
        }
        let mid = t0 + 0.5 * dt;
        members.clear();
        for &(idx, a, b) in &active {
            if a <= mid && b >= mid {
                members.push(idx);
            }
        }
        if members.is_empty() {
            continue;
        }
        union_ms += dt;
        let share = dt / members.len() as f32;
        if members.len() == 1 {
            exclusive[members[0]] += dt;
        }
        for &idx in &members {
            attributed[idx] += share;
        }
    }

    let mut watermark = 0.0f32;
    let mut passes = Vec::with_capacity(active.len());
    for &(idx, a, b) in &active {
        let raw_ms = (b - a).max(0.0);
        let exclusive_ms = exclusive[idx];
        let attributed_ms = attributed[idx];
        let attributed_share = if union_ms > 0.0 {
            attributed_ms / union_ms
        } else {
            0.0
        };
        let watermark_delta_ms = (b - watermark).max(0.0);
        watermark = watermark.max(b);
        passes.push(PassTiming {
            name: PASS_NAMES[idx],
            start_ms: a,
            end_ms: b,
            raw_ms,
            exclusive_ms,
            attributed_ms,
            attributed_share,
            watermark_delta_ms,
            overlapped_ms: (raw_ms - exclusive_ms).max(0.0),
        });
    }

    let overlap_ms = (pass_sum_ms - union_ms).max(0.0);
    let overlap_ratio = if total_ms > 0.0 {
        pass_sum_ms / total_ms
    } else {
        0.0
    };
    let union_overlap_ratio = if union_ms > 0.0 {
        pass_sum_ms / union_ms
    } else {
        0.0
    };
    FrameTimingSummary {
        frame,
        total_ms,
        pass_sum_ms,
        union_ms,
        overlap_ms,
        overlap_ratio,
        union_overlap_ratio,
        overlapped: overlap_ratio > OVERLAP_THRESHOLD,
        interface_ms,
        passes,
    }
}

impl FrameTimingSummary {
    pub(crate) fn to_json(&self) -> Value {
        let passes: Vec<Value> = self
            .passes
            .iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "startMs": p.start_ms,
                    "endMs": p.end_ms,
                    "rawMs": p.raw_ms,
                    "exclusiveMs": p.exclusive_ms,
                    "attributedMs": p.attributed_ms,
                    "attributedShare": p.attributed_share,
                    "watermarkDeltaMs": p.watermark_delta_ms,
                    "overlappedMs": p.overlapped_ms,
                })
            })
            .collect();
        let mut out = json!({
            "frame": self.frame,
            "unit": "ms",
            "source": "timestamp-query",
            "totalMs": self.total_ms,
            "passSumMs": self.pass_sum_ms,
            "unionMs": self.union_ms,
            "overlapMs": self.overlap_ms,
            "overlapRatio": self.overlap_ratio,
            "unionOverlapRatio": self.union_overlap_ratio,
            "overlapped": self.overlapped,
            "interfaceMs": self.interface_ms,
            "passes": passes,
        });
        if self.overlapped {
            out["note"] = json!(
                "Core pass timestamps overlap on GPU (passSumMs exceeds totalMs). Use attributedMs, attributedShare, watermarkDeltaMs, or profile.forward toggle deltas instead of summing rawMs."
            );
        }
        out
    }
}
/// When the frame's last core pass ended. Nothing in the frame waits for that
/// pass, so Metal can copy its queries out before it writes its end, which
/// then still holds an earlier frame's value. The latest other pass stands in:
/// the row loses one short pass instead of being thrown away.
fn frame_end(last: Option<(u64, u64)>, others: impl Iterator<Item = (u64, u64)>) -> u64 {
    last.map_or_else(|| others.map(|(_, b)| b).max().unwrap_or(0), |(_, b)| b)
}
/// When the first of these passes began, leaving out empty ones and any that
/// belong to a later frame. Local shadow maps can be drawn before every core
/// pass, so a frame that starts with them must start there.
fn frame_start(others: impl Iterator<Item = (u64, u64)>, end: u64) -> u64 {
    others.filter(|&(a, b)| b > a && (end == 0 || b <= end)).map(|(a, _)| a).min().unwrap_or(u64::MAX)
}
/// What a frame took, in device ticks. The next frame can begin while this one is still being
/// drawn, and that time belongs to the earlier one.
fn frame_span(start: u64, end: u64, previous_end: u64) -> u64 {
    end.saturating_sub(start.max(previous_end))
}
// Ten core passes, UI, four authored passes, particles, volumetric lighting.
// Preserve the original public trace row layout. Align the next block.
const TIMELINE_QUERIES: u32 = 34;
// When geometry uses current-frame occlusion, include the depth prepass
// in the same public visibility interval as the subsequent depth pyramid.
// Slot 17 is the opaque depth prepass. 18..20 measure local map writes.
const LOCAL_QUERIES: u32 = TIMELINE_QUERIES + 2 + 2 * crate::shadows::UPDATES as u32;
// Lighting passes added after the public trace rows keep their own pairs:
// the occlusion trace and its filter, two distant sun cascades, the
// transparent pass when it stands alone, the skin filter, the virtual
// tile feedback gather, volumetric cloud shadow/sky, trace, and resolve,
// and the visibility buffer compute rasterizer + unpack, then the glossy
// reflection rays with their filter, then the cut of the sun's casters.
// Read them with `lighting`.
pub(crate) const LIGHTING_PAIRS: usize = 14;
const LIGHTING_QUERIES: u32 = LOCAL_QUERIES + 2 * LIGHTING_PAIRS as u32;
// Passes 0..4 stay in their original public timeline slots (pairs 11..15);
// passes 4..MAX_SCREEN_PASSES occupy dedicated pairs after `LIGHTING_PAIRS`
// so they never collide with particles (15), volumetric lighting (16), depth
// prepass (17), local shadows (18..20), or lighting pairs.
const LEGACY_SCREEN_PASS_PAIRS: usize = 4;
const EXTRA_SCREEN_PASS_PAIRS: usize = world::graphics::MAX_SCREEN_PASSES - LEGACY_SCREEN_PASS_PAIRS;
/// A pass of its own ahead of all others, see `Timer::begin`.
const START_PAIR: u32 = LIGHTING_QUERIES / 2 + EXTRA_SCREEN_PASS_PAIRS as u32;
/// When the picture before a measured one ended: its grading, then its interface. See `Timer::closing`.
const CLOSE_PAIR: u32 = START_PAIR + 1;
const QUERIES: u32 = 2 * CLOSE_PAIR + 2;
#[cfg(test)]
pub(crate) const PAIR_COUNT: usize = QUERIES as usize / 2;
/// Every pair after the core passes and the interface.
const OTHER_PAIRS: std::ops::Range<usize> = PAIRS as usize + 1..CLOSE_PAIR as usize;
const STRIDE: u64 = (QUERIES as u64 * 8).next_multiple_of(w::QUERY_RESOLVE_BUFFER_ALIGNMENT);
struct ExtraScreenPasses([Option<(u32, f32)>; EXTRA_SCREEN_PASS_PAIRS]);
impl Default for ExtraScreenPasses {
    fn default() -> Self {
        Self([None; EXTRA_SCREEN_PASS_PAIRS])
    }
}
pub struct Timer {
    set: QuerySet,
    marker: w::ComputePipeline,
    range: Buffer,
    count: u32,
    /// Pictures so far, and whether this one is timed.
    pictures: u32,
    timed: bool,
    /// Its number, the core passes it recorded, and its parts if somebody measures.
    frames: Vec<(u32, u32, Option<Vec<Part>>)>,
    /// `None` while nobody measures, and while a frame has them.
    marks: Option<Marks>,
    marked: Option<Buffer>,
    measures: bool,
    period: f32,
    overlay: Shared<Option<(u32, f32)>>,
    extensions: Shared<[Option<(u32, f32)>; 6 + crate::shadows::UPDATES]>,
    extra_passes: Shared<ExtraScreenPasses>,
    lighting: Shared<[Option<(u32, f32)>; LIGHTING_PAIRS]>,
    core_latest: Shared<[Option<(u32, f32)>; PAIRS as usize]>,
    ready: Shared<Vec<f32>>,
    parts: Shared<Vec<Row>>,
    summary: Shared<Option<FrameTimingSummary>>,
    detail: Option<Shared<Vec<f64>>>,
    prev_begin: Shared<Vec<u64>>,
    prev_end: Shared<u64>,
}
impl Timer {
    pub fn new(d: &Device, q: &w::Queue) -> Option<Self> {
        if !d.features().contains(w::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let set = d.create_query_set(&w::QuerySetDescriptor {
            label: Some("GPU frame passes"),
            ty: w::QueryType::Timestamp,
            count: QUERIES,
        });
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("frame start"),
            source: w::ShaderSource::Wgsl("@compute @workgroup_size(1) fn start(){}".into()),
        });
        let marker = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("frame start"),
            layout: None,
            module: &module,
            entry_point: Some("start"),
            compilation_options: Default::default(),
            cache: None,
        });
        let range = empty(
            d,
            "timestamp blocks",
            B::QUERY_RESOLVE | B::COPY_SRC,
            (STRIDE * u64::from(BATCH)) as usize,
        );
        Some(Self {
            set,
            marker,
            range,
            count: 0,
            pictures: 0,
            timed: true,
            frames: vec![],
            marks: None,
            marked: None,
            measures: false,
            period: q.get_timestamp_period(),
            ready: Shared::default(),
            parts: Shared::default(),
            summary: Shared::default(),
            detail: None,
            overlay: Shared::default(),
            extensions: Shared::default(),
            extra_passes: Shared::default(),
            lighting: Shared::default(),
            core_latest: Shared::default(),
            prev_begin: Shared::default(),
            prev_end: Shared::default(),
        })
    }
    /// Start a picture. While somebody looks at the single passes, each is
    /// timed, otherwise one in `EVERY`.
    pub fn next(&mut self) {
        self.timed = self.detail.is_some() || self.measures || self.pictures.is_multiple_of(EVERY);
        self.pictures = self.pictures.wrapping_add(1);
    }
    /// Whether the passes of this picture should note their times.
    pub fn timed(&self) -> bool {
        self.timed
    }
    /// Note when a frame begins, ahead of its first pass. Passes without timestamps, such as the
    /// compute work of plugins, then count in the frame's time wherever they stand. The pass
    /// dispatches one empty group, because a backend may write no times for a pass without work.
    pub fn begin(&self, e: &mut w::CommandEncoder) {
        let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
            label: Some("frame start"),
            timestamp_writes: Some(self.compute(START_PAIR)),
        });
        pass.set_pipeline(&self.marker);
        pass.dispatch_workgroups(1, 1, 1);
    }
    /// For the last passes of a picture, `0` its grading and `1` its interface: note when they end
    /// if the next picture is timed and this one is not. The next one begins while this one is
    /// still being graded, and without this that time would count as its own. It costs nothing, as
    /// the note is read out with the next picture.
    pub fn closing(&self, i: u32) -> Option<w::RenderPassTimestampWrites<'_>> {
        (!self.timed && self.pictures.is_multiple_of(EVERY)).then(|| w::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: None,
            end_of_pass_write_index: Some(CLOSE_PAIR * 2 + i),
        })
    }
    pub fn compute(&self, i: u32) -> w::ComputePassTimestampWrites<'_> {
        w::ComputePassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i * 2),
            end_of_pass_write_index: Some(i * 2 + 1),
        }
    }
    pub fn render(&self, i: u32) -> w::RenderPassTimestampWrites<'_> {
        w::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(i * 2),
            end_of_pass_write_index: Some(i * 2 + 1),
        }
    }
    pub fn try_compute(&self, i: u32) -> Option<w::ComputePassTimestampWrites<'_>> {
        (u64::from(i) * 2 + 1 < u64::from(QUERIES)).then(|| self.compute(i))
    }
    pub fn try_render(&self, i: u32) -> Option<w::RenderPassTimestampWrites<'_>> {
        (u64::from(i) * 2 + 1 < u64::from(QUERIES)).then(|| self.render(i))
    }
    pub(crate) fn resolve(
        &mut self,
        cmd: &mut w::CommandEncoder,
        d: &Device,
        frame: u32,
        encoded: u32,
        marks: Option<Marks>,
    ) -> Option<Buffer> {
        let parts = marks.zip(self.marked.as_ref()).map(|(mut marks, rows)| {
            let parts = marks.resolve(cmd, rows, self.count);
            self.marks = Some(marks);
            parts
        });
        self.frames.push((frame, encoded, parts));
        cmd.resolve_query_set(
            &self.set,
            0..QUERIES,
            &self.range,
            u64::from(self.count) * STRIDE,
        );
        self.count += 1;
        if self.count < if self.detail.is_some() || self.measures { BATCH } else { SPARSE } {
            return None;
        }
        self.count = 0;
        let data = empty(
            d,
            "GPU time samples",
            B::MAP_READ | B::COPY_DST,
            (self.range.size() + self.marked.as_ref().map_or(0, Buffer::size)) as usize,
        );
        cmd.copy_buffer_to_buffer(&self.range, 0, &data, 0, self.range.size());
        if let Some(rows) = &self.marked {
            cmd.copy_buffer_to_buffer(rows, 0, &data, self.range.size(), rows.size());
        }
        if !self.measures {
            self.marked = None;
        }
        Some(data)
    }
    /// Whether to time all work of a frame, and not only the passes with a timer. Costs a few
    /// timestamps a frame. Answers whether this card can.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn measure(&mut self, d: &Device, on: bool) -> bool {
        self.marks = on.then(|| Marks::new(d)).flatten();
        self.measures = self.marks.is_some();
        if self.measures && self.marked.is_none() {
            self.marked = Some(Marks::rows(d, BATCH));
        }
        self.measures
    }
    /// The marks for a frame, which come back with `resolve`.
    pub(crate) fn marks(&mut self, d: &Device) -> Option<Marks> {
        // A frame that failed did not bring them back.
        self.marks.take().or_else(|| self.measures.then(|| Marks::new(d)).flatten())
    }
    pub fn collect(&mut self, buf: Buffer) {
        let overlay = self.overlay.clone();
        let extensions = self.extensions.clone();
        let extra_passes = self.extra_passes.clone();
        let lighting = self.lighting.clone();
        let core_latest = self.core_latest.clone();
        let result = self.ready.clone();
        let split = self.parts.clone();
        let summary = self.summary.clone();
        let detail = self.detail.clone();
        let prev_begin = self.prev_begin.clone();
        let prev_end = self.prev_end.clone();
        let self_period = f64::from(self.period);
        let scale = self.period / 1_000_000.;
        let frames = std::mem::take(&mut self.frames);
        let marked = self.range.size() as usize;
        let reader = buf.clone();
        buf.map_async(w::MapMode::Read, .., move |out| {
            if out.is_err() {
                return;
            }
            let Ok(view) = reader.slice(..).get_mapped_range() else {
                return;
            };
            let mut list = result.borrow_mut();
            let mut prev = prev_begin.borrow_mut();
            if prev.len() < QUERIES as usize / 2 {
                prev.resize(QUERIES as usize / 2, 0);
            }
            let mut batch_ext = [None; 6 + crate::shadows::UPDATES];
            let mut batch_light = [None; LIGHTING_PAIRS];
            let mut batch_core = [None; PAIRS as usize];
            for (at, (n, encoded, parts)) in frames.into_iter().enumerate() {
                let row = &view[at * STRIDE as usize..][..STRIDE as usize];
                let t = |i: usize| u64::from_le_bytes(row[8 * i..8 * i + 8].try_into().unwrap());
                // A backend may omit the timestamps of an empty compute pass
                // (for example a scene with no occlusion clusters) or execute
                // independent render/compute passes concurrently (e.g. Metal
                // starting shadow or GI passes ahead of an empty cull pass).
                // Track each pair's prior begin timestamp so stale QuerySet
                // slots cannot masquerade as current-frame samples, and take
                // `start` as the earliest fresh begin across the frame.
                let ran = |i: usize| i >= PAIRS as usize || (encoded & (1u32 << i)) != 0;
                let fresh = |pair: usize, prev: &[u64]| -> Option<(u64, u64)> {
                    let (a, b) = (t(2 * pair), t(2 * pair + 1));
                    (a != 0 && b >= a && a != prev[pair]).then_some((a, b))
                };
                let mut end = if ran(PAIRS as usize - 1) {
                    let others = (0..PAIRS as usize - 1)
                        .filter(|&i| ran(i))
                        .chain(OTHER_PAIRS);
                    frame_end(fresh(PAIRS as usize - 1, &prev), others.filter_map(|i| fresh(i, &prev)))
                } else {
                    0
                };
                let ui = fresh(PAIRS as usize, &prev).filter(|&(a, b)| b > a);
                if let Some((_, ui1)) = ui {
                    end = end.max(ui1);
                }
                let mut start = u64::MAX;
                for i in 0..PAIRS as usize {
                    if ran(i)
                        && let Some((a, b)) = fresh(i, &prev)
                        && (end == 0 || b <= end)
                    {
                        start = start.min(a);
                    }
                }
                start = start.min(frame_start(OTHER_PAIRS.filter_map(|i| fresh(i, &prev)), end));
                if let Some((ui0, _)) = ui {
                    start = start.min(ui0);
                }
                if start == u64::MAX {
                    for pair in 0..QUERIES as usize / 2 {
                        let a = t(2 * pair);
                        if a != 0 {
                            prev[pair] = a;
                        }
                    }
                    continue;
                }
                let mut ui_ms = None;
                if let Some((ui0, ui1)) = ui
                    && ui0 >= start
                {
                    let ms = (ui1 - ui0) as f32 * scale;
                    *overlay.borrow_mut() = Some((n, ms));
                    ui_ms = Some(ms);
                }
                for (i, slot) in batch_ext.iter_mut().enumerate() {
                    let pair = 11 + i + usize::from(i >= 6);
                    retain_latest_in_batch(
                        slot,
                        fresh(pair, &prev)
                            .filter(|&(a, b)| a >= start && b > a && b <= end)
                            .map(|(a, b)| (n, (b - a) as f32 * scale)),
                    );
                }
                for (i, slot) in batch_light.iter_mut().enumerate() {
                    let pair = LOCAL_QUERIES as usize / 2 + i;
                    retain_latest_in_batch(
                        slot,
                        fresh(pair, &prev)
                            .filter(|&(a, b)| a >= start && b > a && b <= end)
                            .map(|(a, b)| (n, (b - a) as f32 * scale)),
                    );
                }
                for (i, slot) in extra_passes.borrow_mut().0.iter_mut().enumerate() {
                    let pair = LIGHTING_QUERIES as usize / 2 + i;
                    *slot = fresh(pair, &prev)
                        .filter(|&(a, b)| a >= start && b > a && b <= end)
                        .map(|(a, b)| (n, (b - a) as f32 * scale));
                }
                if end > start {
                    let interval = |i: usize| {
                        let (a, b) = (t(2 * i), t(2 * i + 1));
                        let z = t(TIMELINE_QUERIES as usize);
                        let last = t(TIMELINE_QUERIES as usize + 1);
                        if i == 5 && z >= start && z <= last && last <= a {
                            (z, b)
                        } else {
                            (a, b)
                        }
                    };
                    if let Some(spans) = &detail {
                        // Preserve relative offsets for the GPU lane. Never convert
                        // device ticks into a CPU time domain without calibration.
                        let mut spans = spans.borrow_mut();
                        let width = TIMELINE_QUERIES as usize + 2;
                        if spans.len() >= width * 512 {
                            spans.drain(..width * 32);
                        }
                        spans.push(n as f64);
                        spans.push(start as f64 * (self_period / 1_000_000.));
                        for i in 0..TIMELINE_QUERIES as usize / 2 {
                            let (a, b) = interval(i);
                            if ran(i) && a != 0 && a != prev[i] && a >= start && b >= a {
                                spans.push((a - start) as f64 * scale as f64);
                                spans.push((b - a) as f64 * scale as f64);
                            } else {
                                spans.extend_from_slice(&[f64::NAN, f64::NAN]);
                            }
                        }
                    }
                    if list.len() >= 12 * 512 {
                        list.drain(..12 * 32);
                    }
                    // A note from an earlier picture than the last is too old to change anything.
                    let closed = (2 * CLOSE_PAIR as usize..QUERIES as usize).map(t).max().unwrap_or(0);
                    let before = std::mem::replace(&mut *prev_end.borrow_mut(), end).max(closed);
                    let total_ms = frame_span(start, end, before) as f32 * scale;
                    // Nobody asks for them in a browser.
                    if cfg!(not(target_arch = "wasm32")) {
                        let frame = [start.max(before), end];
                        let row = if let Some(parts) = &parts {
                            let at = marked + at * marks::STRIDE as usize;
                            let t = |i: u32| u64::from_le_bytes(view[at + 8 * i as usize..][..8].try_into().unwrap());
                            let mut inside = parts.iter().filter(|p| !p.ahead).map(|p| (t(p.from), t(p.to), p.name)).collect::<Vec<_>>();
                            let mut row = gpu_parts::split(n, frame, &mut inside, scale);
                            for p in parts.iter().filter(|p| p.ahead) {
                                let (from, to) = (t(p.from), t(p.to));
                                row.before(gpu_parts::Part { name: p.name, at: (from as f64 - frame[0] as f64) as f32 * scale, ms: to.saturating_sub(from) as f32 * scale });
                            }
                            Row { whole: true, ..row }
                        } else {
                            let mut passes = (0..QUERIES as usize / 2)
                                .filter(|&i| ran(i))
                                .filter_map(|i| Some((fresh(i, &prev).filter(|&(a, b)| a >= start && b <= end)?, gpu_parts::name(i)?)))
                                .map(|((a, b), name)| (a, b, name))
                                .collect::<Vec<_>>();
                            gpu_parts::split(n, frame, &mut passes, scale)
                        };
                        let mut split = split.borrow_mut();
                        if split.len() >= 2 * BATCH as usize {
                            split.drain(..BATCH as usize);
                        }
                        split.push(row);
                    }
                    list.push(n as f32);
                    list.push(total_ms);
                    let mut intervals = [None; PAIRS as usize];
                    for i in 0..PAIRS as usize {
                        if !ran(i) {
                            list.push(if i == 1 || i == 2 { 0.0 } else { f32::NAN });
                            continue;
                        }
                        let (a, b) = interval(i);
                        if a != 0 && a != prev[i] && a >= start && b >= a {
                            let ms = (b - a) as f32 * scale;
                            intervals[i] = Some(((a - start) as f32 * scale, (b - start) as f32 * scale));
                            retain_latest_in_batch(&mut batch_core[i], Some((n, ms)));
                            list.push(ms);
                        } else {
                            list.push(f32::NAN);
                        }
                    }
                    *summary.borrow_mut() = Some(analyze_frame_passes(n, total_ms, intervals, ui_ms));
                }
                for pair in 0..QUERIES as usize / 2 {
                    let a = t(2 * pair);
                    if a != 0 {
                        prev[pair] = a;
                    }
                }
            }
            *extensions.borrow_mut() = batch_ext;
            *lighting.borrow_mut() = batch_light;
            *core_latest.borrow_mut() = batch_core;
            drop(view);
            reader.unmap();
        });
    }
    pub fn instrument(&mut self, enabled: bool) {
        if self.detail.is_some() != enabled {
            self.detail = enabled.then(Shared::default);
        }
    }
    pub const fn span_width()->u32{TIMELINE_QUERIES+2}
    pub fn layout(&self) -> Vec<f64> {
        self.detail
            .as_ref()
            .map(|s| std::mem::take(&mut *s.borrow_mut()))
            .unwrap_or_default()
    }
    /// Timestamp pair index for lighting pass `i`, for `compute` or `render`.
    pub const fn lighting_pair(i: usize) -> u32 {
        LOCAL_QUERIES / 2 + i as u32
    }
    /// Milliseconds and submission frame of lighting pass `i` in the last
    /// completed batch, or nothing if that frame did not encode the pass.
    pub fn lighting(&self, i: usize) -> Option<(u32, f32)> {
        self.lighting.borrow().get(i).copied().flatten()
    }
    pub fn extension(&self, i: usize) -> Option<(u32, f32)> {
        self.extensions.borrow().get(i).copied().flatten()
    }
    /// Timestamp pair index for authored screen pass `i` (`0..MAX_SCREEN_PASSES`).
    pub const fn screen_pass_pair(i: usize) -> Option<u32> {
        if i < LEGACY_SCREEN_PASS_PAIRS {
            Some(11 + i as u32)
        } else if i < world::graphics::MAX_SCREEN_PASSES {
            Some(LIGHTING_QUERIES / 2 + (i - LEGACY_SCREEN_PASS_PAIRS) as u32)
        } else {
            None
        }
    }
    /// Last completed GPU timing for authored screen pass `i`, safely returning
    /// `None` for any out-of-range pass index.
    pub fn screen_pass(&self, i: usize) -> Option<(u32, f32)> {
        if i < LEGACY_SCREEN_PASS_PAIRS {
            self.extension(i)
        } else {
            self.extra_passes
                .borrow()
                .0
                .get(i - LEGACY_SCREEN_PASS_PAIRS)
                .copied()
                .flatten()
        }
    }
    /// Last completed public trace row, if the caller has not drained it.
    /// No readback, timer reset or attribution to the current frame.
    pub fn recent_air_passes(&self) -> Option<(u32, [Option<f32>; 3])> {
        let ready = self.ready.borrow();
        let row = ready.chunks_exact(PAIRS as usize + 2).next_back()?;
        let times = [4, 6, 7].map(|i| {
            let v = row[2 + i];
            (v.is_finite() && v > 0.).then_some(v)
        });
        Some((row[0] as u32, times))
    }
    /// One pass of the last completed public trace row, under the same terms.
    pub fn recent_pass(&self, i: usize) -> Option<(u32, f32)> {
        let ready = self.ready.borrow();
        let row = ready.chunks_exact(PAIRS as usize + 2).next_back()?;
        let v = row[2 + i];
        (v.is_finite() && v > 0.).then_some((row[0] as u32, v))
    }
    /// Latest completed measurement of core pass `i` within the last resolved
    /// batch, even when the final frame of the batch skipped it.
    pub fn recent_pass_batch(&self, i: usize) -> Option<(u32, f32)> {
        self.core_latest.borrow().get(i).copied().flatten()
    }
    /// Latest completed whole-pass GPU timing for sun shadow cascade `0..5`
    /// (`near`, `far`, `distant0`, `distant1`, `detail`), if measured in the
    /// last resolved timestamp batch.
    pub fn sun_cascade_timing(&self, cascade: usize) -> Option<(u32, f32)> {
        match cascade {
            0 => self.recent_pass_batch(1),
            1 => self.recent_pass_batch(2),
            2 => self.lighting(2),
            3 => self.lighting(3),
            4 => self.lighting(7),
            _ => None,
        }
    }
    pub fn ui(&self) -> Option<(u32, f32)> {
        *self.overlay.borrow()
    }
    pub fn drain(&self) -> Vec<f32> {
        std::mem::take(&mut self.ready.borrow_mut())
    }
    /// What each named pass took in the frames since the last call, at most two batches of them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn drain_parts(&self) -> Vec<Row> {
        std::mem::take(&mut self.parts.borrow_mut())
    }
    /// Latest resolved frame's overlap-aware pass summary. Non-destructive and
    /// does not drain `ready`.
    pub fn report(&self) -> Value {
        match self.summary.borrow().as_ref() {
            Some(s) => s.to_json(),
            None => json!({"unavailable": "No completed GPU timestamp batch yet."}),
        }
    }
}

/// Retain the latest valid sample seen across a 32-frame timestamp batch so a
/// staggered or cached pass that skipped the final frame of the batch does not
/// get overwritten with `None`.
fn retain_latest_in_batch(slot: &mut Option<(u32, f32)>, sample: Option<(u32, f32)>) {
    if sample.is_some() {
        *slot = sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_whose_last_pass_is_unfinished_ends_with_the_latest_other_pass() {
        let others = [(10, 20), (15, 40), (30, 35)];
        assert_eq!(frame_end(Some((41, 44)), others.into_iter()), 44);
        assert_eq!(frame_end(None, others.into_iter()), 40);
        assert_eq!(frame_end(None, [].into_iter()), 0);
    }

    #[test]
    fn a_frame_can_start_with_a_pass_outside_the_core_ones() {
        assert_eq!(frame_start([(12, 15), (10, 20), (3, 3)].into_iter(), 40), 10);
        assert_eq!(frame_start([(30, 50)].into_iter(), 40), u64::MAX);
        assert_eq!(frame_start([].into_iter(), 0), u64::MAX);
        // The mark ahead of all passes, so that a plugin's work before the first timed one counts.
        assert!(OTHER_PAIRS.contains(&(START_PAIR as usize)));
        assert_eq!(frame_start([(5, 6), (20, 30)].into_iter(), 40), 5);
        // A frame that begins while the one before is still drawn takes the time after that one.
        assert_eq!(frame_span(5, 40, 0), 35);
        assert_eq!(frame_span(5, 40, 12), 28);
        assert_eq!(frame_span(5, 40, 41), 0);
        // The passes that shadows, authored effects and lighting record in.
        assert_eq!(OTHER_PAIRS.start, PAIRS as usize + 1);
        assert!(!OTHER_PAIRS.contains(&(CLOSE_PAIR as usize)));
        assert!(OTHER_PAIRS.contains(&18) && OTHER_PAIRS.contains(&(LOCAL_QUERIES as usize / 2 + LIGHTING_PAIRS - 1)));
    }

    #[test]
    fn sequential_passes_have_unit_overlap_and_exact_attribution() {
        let mut intervals = [None; PAIRS as usize];
        intervals[0] = Some((0.0, 1.0));
        intervals[1] = Some((1.0, 3.0));
        intervals[4] = Some((3.0, 9.0));
        intervals[9] = Some((9.0, 10.0));
        let s = analyze_frame_passes(64, 10.0, intervals, Some(0.5));
        assert!(!s.overlapped);
        assert!((s.overlap_ratio - 1.0).abs() < 1e-5);
        assert!((s.union_ms - 10.0).abs() < 1e-5);
        assert!((s.overlap_ms - 0.0).abs() < 1e-5);
        assert_eq!(s.passes.len(), 4);
        for p in &s.passes {
            assert!((p.raw_ms - p.exclusive_ms).abs() < 1e-5);
            assert!((p.raw_ms - p.attributed_ms).abs() < 1e-5);
            assert!((p.raw_ms - p.watermark_delta_ms).abs() < 1e-5);
            assert!(p.overlapped_ms.abs() < 1e-5);
        }
        let share_sum: f32 = s.passes.iter().map(|p| p.attributed_share).sum();
        assert!((share_sum - 1.0).abs() < 1e-5);
        assert!(s.to_json().get("note").is_none());
    }

    #[test]
    fn metal_style_overlapping_passes_flag_overlap_and_isolate_watermark() {
        // Mirrors Apple M3 Max Metal 3 overlap where downstream passes open early
        // while forward is still draining, inflating raw pass sum > 3x total GPU time.
        let mut intervals = [None; PAIRS as usize];
        intervals[0] = Some((0.0, 1.0)); // culling
        intervals[4] = Some((1.0, 60.0)); // forward: 59 ms
        intervals[6] = Some((5.0, 61.0)); // atmosphere: 56 ms raw, 1 ms tail
        intervals[7] = Some((8.0, 63.0)); // reconstruct: 55 ms raw, 2 ms tail
        intervals[9] = Some((10.0, 65.0)); // transfer: 55 ms raw, 2 ms tail
        let s = analyze_frame_passes(128, 65.0, intervals, None);
        assert!(s.overlapped);
        assert!((s.pass_sum_ms - 226.0).abs() < 1e-4);
        assert!((s.union_ms - 65.0).abs() < 1e-4);
        assert!(s.overlap_ratio > 3.4);
        let attr_sum: f32 = s.passes.iter().map(|p| p.attributed_ms).sum();
        assert!((attr_sum - s.union_ms).abs() < 1e-4);
        let share_sum: f32 = s.passes.iter().map(|p| p.attributed_share).sum();
        assert!((share_sum - 1.0).abs() < 1e-4);
        let by_name = |n: &str| s.passes.iter().find(|p| p.name == n).unwrap();
        assert!((by_name("forward").watermark_delta_ms - 59.0).abs() < 1e-4);
        assert!((by_name("atmosphere").watermark_delta_ms - 1.0).abs() < 1e-4);
        assert!((by_name("reconstruct").watermark_delta_ms - 2.0).abs() < 1e-4);
        assert!((by_name("transfer").watermark_delta_ms - 2.0).abs() < 1e-4);
        let json = s.to_json();
        assert_eq!(json["overlapped"], true);
        assert!(json["note"].as_str().unwrap().contains("profile.forward"));
    }

    #[test]
    fn gaps_between_passes_keep_union_below_total() {
        let mut intervals = [None; PAIRS as usize];
        intervals[0] = Some((0.0, 2.0));
        intervals[4] = Some((5.0, 10.0));
        let s = analyze_frame_passes(32, 12.0, intervals, None);
        assert!(!s.overlapped);
        assert!((s.union_ms - 7.0).abs() < 1e-5);
        assert!((s.pass_sum_ms - 7.0).abs() < 1e-5);
        let attr_sum: f32 = s.passes.iter().map(|p| p.attributed_ms).sum();
        assert!((attr_sum - 7.0).abs() < 1e-5);
    }

    #[test]
    fn screen_pass_timing_pairs_cover_all_64_without_colliding() {
        use std::collections::BTreeSet;
        let mut reserved = BTreeSet::new();
        for p in 0..11u32 {
            reserved.insert(p); // core passes + UI
        }
        for p in 15..21u32 {
            reserved.insert(p); // particles, medium, depth prepass, local shadows
        }
        for i in 0..LIGHTING_PAIRS {
            reserved.insert(Timer::lighting_pair(i));
        }
        let mut seen = BTreeSet::new();
        for i in 0..world::graphics::MAX_SCREEN_PASSES {
            let pair = Timer::screen_pass_pair(i).expect("valid screen pass timing pair");
            assert!(pair * 2 + 1 < QUERIES, "pair {pair} exceeds QUERIES {QUERIES}");
            assert!(!reserved.contains(&pair), "screen pass {i} collided with reserved pair {pair}");
            assert!(seen.insert(pair), "duplicate pair {pair} for screen pass {i}");
        }
        assert_eq!(Timer::screen_pass_pair(0), Some(11));
        assert_eq!(Timer::screen_pass_pair(3), Some(14));
        assert_eq!(Timer::screen_pass_pair(4), Some(LIGHTING_QUERIES / 2));
        assert_eq!(Timer::screen_pass_pair(world::graphics::MAX_SCREEN_PASSES), None);
        assert_eq!(Timer::screen_pass_pair(1000), None);
    }

    #[test]
    fn batch_slot_reduction_preserves_staggered_passes_without_wiping_on_skip() {
        let mut slot = None;
        // Pass ran on frame 12, then skipped frames 13..32 of the batch.
        retain_latest_in_batch(&mut slot, None);
        retain_latest_in_batch(&mut slot, Some((12, 1.45)));
        retain_latest_in_batch(&mut slot, None);
        assert_eq!(slot, Some((12, 1.45)));
        // A newer run in the same batch replaces the older sample.
        retain_latest_in_batch(&mut slot, Some((28, 1.12)));
        retain_latest_in_batch(&mut slot, None);
        assert_eq!(slot, Some((28, 1.12)));
        // A batch where the pass never executed stays None.
        let mut silent = None;
        retain_latest_in_batch(&mut silent, None);
        assert_eq!(silent, None);
    }
}
