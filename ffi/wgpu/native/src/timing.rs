//! Non-blocking GPU pass timestamp queries for desktop telemetry and frame-time profiling.
//!
//! Matches the 12-float core pass row layout of `origin/main:crates/render/src/timing.rs`
//! (`[frame, totalMs, culling, shadowNear, shadowFar, giUpdate, forward, pyramid, atmosphere,
//! reconstruct, bloom, transfer]`) and the 30-part breakdown of `frame_time.blood`
//! (`GPU_PART_NAMES`), draining completed frames asynchronously without ever stalling the CPU.
use std::sync::{Arc, Mutex};
use wgpu as w;

/// Number of in-flight frame query rings.
const SLOTS: usize = 16;
/// To read out the times of a picture on Metal, the card has to finish it; measuring 1 in
/// every 5 pictures matches `origin/main:crates/render/src/timing.rs::EVERY` (an odd stride
/// so passes running every 2nd/4th/8th frame are still sampled evenly).
const EVERY: u32 = 5;
/// Maximum timestamp pairs (begin + end) recorded per frame.
// 64 graph passes can follow the built-in scene. 16 × 256 timestamps
// stays within wgpu's 4096-query limit, with aligned per-slot resolves.
const PAIRS_PER_SLOT: usize = 128;
const QUERIES_PER_SLOT: u32 = (PAIRS_PER_SLOT * 2) as u32;
const TOTAL_QUERIES: u32 = QUERIES_PER_SLOT * SLOTS as u32;
const SLOT_BYTES: u64 = (QUERIES_PER_SLOT as u64) * 8;

/// Number of core passes in the 12-float `metrics.graphics.gpu` row.
pub const CORE_PASSES: usize = 10;
/// Number of named GPU parts in `frame_time.blood::GPU_PART_NAMES`.
pub const GPU_PARTS: usize = 30;
/// Serialized byte size of one completed frame record returned by `REQ_GPU_TIMINGS`:
/// `[u32 frame, f32 total_ms, f32 core[10], f32 span_ms, f32 unnamed_ms, u32 part_mask, f32 parts[30]]`
/// = 45 words = 180 bytes.
pub const RECORD_BYTES: usize = 45 * 4;

/// Reserved `pe_wgpu_take_readback` request ID to drain completed GPU pass timing records.
pub const REQ_GPU_TIMINGS: u32 = 0xffff_ff01;
/// Reserved `pe_wgpu_take_readback` request ID to read ray-query device-creation fallback reason.
pub const REQ_RAY_DEVICE_ERROR: u32 = 0xffff_ff02;
/// Reserved `pe_wgpu_take_readback` request ID to read back the captured swapchain RGBA8 pixels.
pub const REQ_WINDOW_CAPTURE: u32 = 0xffff_ff03;
/// Latest authored screen pass durations, separate from the fixed core row.
pub const REQ_SCREEN_TIMINGS: u32 = 0xffff_ff04;
/// A variable-length alternative to REQ_GPU_TIMINGS for the desktop recorder.
/// Both requests drain the same completed frames. The original ABI stays intact.
pub const REQ_GPU_TIMELINE: u32 = 0xffff_ff05;
const SCREEN_STAGES: usize = 64;

#[derive(Clone, Copy)]
struct ScreenTime {
    group: u32,
    stage: u32,
    frame: u32,
    ms: f32,
}

fn screen_stage(label: &str) -> Option<(u32, u32)> {
    let (group, rest) = label.strip_prefix("pe-screen/")?.split_once('/')?;
    let (index, _) = rest.split_once('/')?;
    let i = index.parse::<u32>().ok()?;
    (i < SCREEN_STAGES as u32).then_some((group.parse().ok()?, i))
}

#[derive(Clone)]
struct RecordedPass {
    label: String,
    core: Option<u8>,
    part: u8,
    screen: Option<(u32, u32)>,
}

#[derive(Default)]
struct SharedState {
    /// Opt-in instrumentation of every named pass on every frame.
    measure_all: bool,
    /// Whether each ring slot is free for recording.
    free: [bool; SLOTS],
    /// Monotonic frame counter incremented per completed 3D frame submission.
    next_frame: u32,
    /// Ignore in-flight callbacks from the previous renderer after reset.
    generation: u64,
    /// End tick of the previous completed frame (for non-overlapping `frame_span`).
    prev_end: u64,
    /// Completed frames waiting to be drained by the desktop player.
    ready: Vec<CompletedFrame>,
    ahead: Vec<(u32, f64, f32)>,
    screen: Vec<Option<ScreenTime>>,
}

#[derive(Clone, Debug)]
struct Part {
    at_ms: f32,
    duration_ms: f32,
    category: u8,
    label: String,
}

#[derive(Clone)]
pub struct CompletedFrame {
    start_ms: f64,
    whole: bool,
    ahead_ms: f32,
    detail_unnamed_ms: f32,
    parts: Vec<Part>,
    pub frame: u32,
    pub total_ms: f32,
    pub core_ms: [f32; CORE_PASSES],
    pub span_ms: f32,
    pub unnamed_ms: f32,
    pub part_mask: u32,
    pub parts_ms: [f32; GPU_PARTS],
}

impl CompletedFrame {
    fn add_ahead(&mut self, start: f64, duration_ms: f32) {
        let at_ms = (start - self.start_ms) as f32;
        if at_ms.is_finite() && (-10_000.0..=0.0).contains(&at_ms) && duration_ms > 0.0 {
            self.parts.push(Part { at_ms, duration_ms, category: u8::MAX, label: "rayStructures".into() });
            self.parts.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
            self.ahead_ms += duration_ms;
        }
    }

    /// The fixed row is followed by start, ahead time, uncovered time,
    /// source flag, count, then [offset, duration, category, label length, UTF-8].
    fn write_timeline(&self, out: &mut Vec<u8>) {
        self.write_le(out);
        out.extend_from_slice(&self.start_ms.to_le_bytes());
        out.extend_from_slice(&self.ahead_ms.to_le_bytes());
        out.extend_from_slice(&self.detail_unnamed_ms.to_le_bytes());
        out.extend_from_slice(&u32::from(self.whole).to_le_bytes());
        out.extend_from_slice(&(self.parts.len() as u32).to_le_bytes());
        for part in &self.parts {
            out.extend_from_slice(&part.at_ms.to_le_bytes());
            out.extend_from_slice(&part.duration_ms.to_le_bytes());
            out.extend_from_slice(&u32::from(part.category).to_le_bytes());
            out.extend_from_slice(&(part.label.len() as u32).to_le_bytes());
            out.extend_from_slice(part.label.as_bytes());
        }
    }

    pub fn write_le(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.frame.to_le_bytes());
        out.extend_from_slice(&self.total_ms.to_le_bytes());
        for v in self.core_ms {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.span_ms.to_le_bytes());
        out.extend_from_slice(&self.unnamed_ms.to_le_bytes());
        out.extend_from_slice(&self.part_mask.to_le_bytes());
        for v in self.parts_ms {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Active per-encoder capture state while recording one command buffer.
pub struct FrameCapture {
    generation: u64,
    marked: bool,
    /// The setting is latched at the start of a frame, including delayed readback.
    measure_all: bool,
    slot: Option<usize>,
    passes: Vec<RecordedPass>,
    sun_cascades: u8,
    distant_cascades: u8,
    bloom_end: Option<u32>,
    saw_frame_pass: bool,
}

pub struct GpuTiming {
    pub queries: w::QuerySet,
    encoder_marks: bool,
    resolve_buf: w::Buffer,
    read_bufs: Vec<w::Buffer>,
    period_ns: f64,
    state: Arc<Mutex<SharedState>>,
}

impl GpuTiming {
    pub fn new(device: &w::Device, queue: &w::Queue) -> Option<Self> {
        if !device.features().contains(w::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let period_ns = f64::from(queue.get_timestamp_period());
        if !period_ns.is_finite() || period_ns <= 0.0 {
            return None;
        }
        let queries = device.create_query_set(&w::QuerySetDescriptor {
            label: Some("pe_wgpu_gpu_timing"),
            ty: w::QueryType::Timestamp,
            count: TOTAL_QUERIES,
        });
        let resolve_buf = device.create_buffer(&w::BufferDescriptor {
            label: Some("pe_wgpu_gpu_timing_resolve"),
            size: SLOT_BYTES * SLOTS as u64,
            usage: w::BufferUsages::QUERY_RESOLVE | w::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut read_bufs = Vec::with_capacity(SLOTS);
        for i in 0..SLOTS {
            read_bufs.push(device.create_buffer(&w::BufferDescriptor {
                label: Some(&format!("pe_wgpu_gpu_timing_read_{i}")),
                size: SLOT_BYTES,
                usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
        }
        let mut state = SharedState::default();
        state.free = [true; SLOTS];
        Some(Self {
            queries, resolve_buf, read_bufs, period_ns,
            encoder_marks: device.features().contains(w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            state: Arc::new(Mutex::new(state)),
        })
    }

    pub fn measure(&self, on: bool) {
        self.state.lock().unwrap().measure_all = on;
    }

    pub fn reset(&self) {
        let mut st = self.state.lock().unwrap();
        st.generation = st.generation.wrapping_add(1);
        st.next_frame = 0;
        st.prev_end = 0;
        st.ready.clear();
        st.ahead.clear();
        st.screen.clear();
    }

    /// Reserves a free slot for every frame in detailed mode, otherwise every `EVERY`-th frame, or a lightweight counter-only capture
    /// on unmeasured frames. Never blocks.
    pub fn try_begin(&self) -> Option<FrameCapture> {
        let mut st = self.state.lock().unwrap();
        let slot = if st.measure_all || st.next_frame % EVERY == 0 {
            let found = st.free.iter().position(|&f| f);
            if let Some(s) = found {
                st.free[s] = false;
            }
            found
        } else {
            None
        };
        let cap = if slot.is_some() { 32 } else { 0 };
        Some(FrameCapture { generation: st.generation, marked: false, measure_all: st.measure_all, slot, passes: Vec::with_capacity(cap), sun_cascades: 0, distant_cascades: 0, bloom_end: None, saw_frame_pass: false })
    }

    pub fn marks_available(&self) -> bool {
        self.encoder_marks
    }

    /// The first pair bounds the work of the whole encoder, including gaps.
    /// Cards limited to in-pass timestamps continue to report only passes.
    pub fn begin_marks(&self, cap: &mut FrameCapture, encoder: &mut w::CommandEncoder) {
        if !cap.measure_all || !self.encoder_marks || cap.marked {
            return;
        }
        if let Some(slot) = cap.slot {
            encoder.write_timestamp(&self.queries, slot as u32 * QUERIES_PER_SLOT);
            cap.marked = true;
        }
    }

    /// Returns a slot that was acquired for an encoder that did not draw a 3D frame.
    pub fn cancel(&self, cap: FrameCapture) {
        if let Some(slot) = cap.slot {
            self.state.lock().unwrap().free[slot] = true;
        }
    }

    /// Allocates `(begin_query, end_query)` indices for `name` if it is a known engine pass
    /// and the capture has an active query slot with room. Bloom spans four sub-passes with one
    /// pair (`begin` on `"bloom"` / `"bloom of the last picture"`, `end` on `"bloom, joined"`),
    /// matching `origin/main:crates/render/src/bloom.rs`.
    pub fn record_pass(&self, cap: &mut FrameCapture, name: &str) -> Option<(Option<u32>, Option<u32>)> {
        if matches!(name, "bloom, an eighth" | "bloom, small levels") {
            return None;
        }
        if name == "bloom, joined" {
            let end = cap.bloom_end.take()?;
            return Some((None, Some(end)));
        }
        let screen = screen_stage(name);
        let (core, part, is_frame) = if screen.is_some() {
            (None, 11, false)
        } else {
            match classify_pass(name, &mut cap.sun_cascades, &mut cap.distant_cascades) {
                Some(known) => known,
                None if cap.measure_all && name.len() <= 255 => (None, u8::MAX, false),
                None => return None,
            }
        };
        if is_frame {
            cap.saw_frame_pass = true;
        }
        if !cap.measure_all && core.is_none() && screen.is_none() {
            return None;
        }
        let slot = cap.slot?;
        let count = cap.passes.len() + usize::from(cap.marked);
        if count >= PAIRS_PER_SLOT {
            return None;
        }
        let pair_idx = count as u32;
        let label = if cap.measure_all && name.len() <= 255 { name.to_owned() } else { String::new() };
        cap.passes.push(RecordedPass { label, core, part, screen });
        let base = (slot as u32) * QUERIES_PER_SLOT + pair_idx * 2;
        if matches!(name, "bloom" | "bloom of the last picture") {
            cap.bloom_end = Some(base + 1);
            return Some((Some(base), None));
        }
        Some((Some(base), Some(base + 1)))
    }

    /// Resolves recorded queries into the slot's staging buffer before finishing the encoder.
    /// Returns `Some(cap)` if the encoder drew a measured 3D frame and should be mapped after submit;
    /// otherwise frees any slot (advancing `next_frame` if a 3D frame drew unmeasured) and returns `None`.
    pub fn resolve(&self, mut cap: FrameCapture, encoder: &mut w::CommandEncoder) -> Option<FrameCapture> {
        if !cap.saw_frame_pass && (!cap.marked || !cap.passes.iter().any(|p| p.label == "rayStructures")) {
            self.cancel(cap);
            return None;
        }
        let Some(slot) = cap.slot else {
            let mut st = self.state.lock().unwrap();
            st.next_frame = st.next_frame.wrapping_add(1);
            return None;
        };
        if cap.passes.is_empty() {
            let mut st = self.state.lock().unwrap();
            st.free[slot] = true;
            st.next_frame = st.next_frame.wrapping_add(1);
            return None;
        }
        let used = (cap.passes.len() as u32 + u32::from(cap.marked)) * 2;
        let base_query = (slot as u32) * QUERIES_PER_SLOT;
        if cap.marked {
            encoder.write_timestamp(&self.queries, base_query + 1);
        }
        let resolve_offset = (slot as u64) * SLOT_BYTES;
        let copy_bytes = u64::from(used) * 8;
        encoder.resolve_query_set(&self.queries, base_query..base_query + used, &self.resolve_buf, resolve_offset);
        encoder.copy_buffer_to_buffer(&self.resolve_buf, resolve_offset, &self.read_bufs[slot], 0, copy_bytes);
        // Trim extra capacity before moving into callback.
        cap.passes.shrink_to_fit();
        Some(cap)
    }

    /// Schedules non-blocking `map_async` immediately after `queue.submit`.
    pub fn map_after_submit(&self, cap: FrameCapture) {
        let Some(slot) = cap.slot else {
            return;
        };
        let passes = cap.passes;
        let measure_all = cap.measure_all;
        let ahead = !cap.saw_frame_pass;
        let marked = cap.marked;
        let generation = cap.generation;
        let used_bytes = (passes.len() as u64 + u64::from(marked)) * 16;
        let frame = {
            let mut st = self.state.lock().unwrap();
            let frame = st.next_frame.wrapping_add(1);
            if !ahead {
                st.next_frame = frame;
            }
            frame
        };
        let buf = self.read_bufs[slot].clone();
        let state = self.state.clone();
        let period_ns = self.period_ns;
        self.read_bufs[slot].map_async(w::MapMode::Read, 0..used_bytes, move |res| {
            let mut st = state.lock().unwrap();
            if res.is_ok() {
                if st.generation == generation && let Ok(view) = buf.get_mapped_range(0..used_bytes) {
                    let mut prior = if ahead { 0 } else { st.prev_end };
                    if let Some(mut done) = decode_frame(frame, &passes, &view, period_ns, &mut prior, &mut st.screen, marked) {
                        if ahead {
                            for p in done.parts.iter().filter(|p| p.label == "rayStructures") {
                                let start = done.start_ms + f64::from(p.at_ms);
                                if let Some(row) = st.ready.iter_mut().find(|r| r.frame == frame) {
                                    row.add_ahead(start, p.duration_ms);
                                } else if st.ahead.len() < SLOTS {
                                    st.ahead.push((frame, start, p.duration_ms));
                                }
                            }
                        } else {
                            st.prev_end = prior;
                            st.ahead.retain(|&(for_frame, start, ms)| {
                                if for_frame == frame {
                                    done.add_ahead(start, ms);
                                }
                                for_frame.wrapping_sub(frame) as i32 > 0
                            });
                            // Keep the original core-only flag in the stable fixed row.
                            if !measure_all {
                                done.part_mask |= 1 << 31;
                            }
                            if st.ready.len() >= 256 {
                                st.ready.remove(0);
                            }
                            st.ready.push(done);
                        }
                    }
                }
                buf.unmap();
            }
            st.free[slot] = true;
        });
    }

    /// One bounded result per authored stage. The bind group changes on
    /// resize and replacement so delayed callbacks cannot time a new graph.
    pub fn drain_screen_bytes(&self) -> Option<Vec<u8>> {
        let mut st = self.state.lock().unwrap();
        let mut out = Vec::new();
        for sample in st.screen.iter_mut().filter_map(Option::take) {
            out.extend_from_slice(&sample.group.to_le_bytes());
            out.extend_from_slice(&sample.stage.to_le_bytes());
            out.extend_from_slice(&sample.frame.to_le_bytes());
            out.extend_from_slice(&sample.ms.to_le_bytes());
        }
        (!out.is_empty()).then_some(out)
    }

    /// Drains all completed frame records into packed little-endian bytes.
    pub fn drain_bytes(&self, timeline: bool) -> Option<Vec<u8>> {
        let mut st = self.state.lock().unwrap();
        if st.ready.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(st.ready.len() * RECORD_BYTES);
        for rec in st.ready.drain(..) {
            if timeline {
                rec.write_timeline(&mut out);
            } else {
                rec.write_le(&mut out);
            }
        }
        Some(out)
    }
}

/// Maps a renderer pass label to `(core_slot: Option<0..10>, part_idx: 0..30, is_main_frame_pass)`.
fn classify_pass(name: &str, sun_cascades: &mut u8, distant_cascades: &mut u8) -> Option<(Option<u8>, u8, bool)> {
    match name {
        "cull and refine" | "scene_order_compact" => Some((Some(0), 0, false)),
        "current conservative depth" => Some((Some(5), 5, false)),
        "sun cascade" => {
            let idx = if *sun_cascades == 0 { 1 } else { 2 };
            *sun_cascades = sun_cascades.saturating_add(1);
            Some((Some(idx), idx, false))
        }
        "outer sun cascade" => Some((Some(2), 2, false)),
        "multi-bounce DDGI" => Some((Some(3), 3, false)),
        "sky and forward" => Some((Some(4), 4, true)),
        "depth pyramid" | "coarse depth pyramid" => Some((Some(5), 5, false)),
        "contact, atmosphere, water and particles" => Some((Some(6), 6, false)),
        "motion reprojection and upscale" | "spatial resolve" => Some((Some(7), 7, false)),
        "bloom"
        | "bloom of the last picture"
        | "bloom, an eighth"
        | "bloom, small levels"
        | "bloom, joined" => Some((Some(8), 8, false)),
        "luminance histogram"
        | "exposure adaptation"
        | "velocity tile max"
        | "velocity neighbor max"
        | "reconstruction motion blur"
        | "dof prefilter"
        | "dof near dilate"
        | "two-layer bokeh dof" => Some((None, 8, false)),
        "present" | "transfer" => Some((Some(9), 9, true)),
        "pe_ui_overlay" | "ui_over_scene" => Some((None, 10, false)),
        "particle order" | "particle layer" | "particle outlines reset" | "particles_sim" | "particles_draw" => Some((None, 12, false)),
        "volumetric inject" | "volumetric integrate" => Some((None, 13, false)),
        "depth prepass" | "depth of late pieces" => Some((None, 14, false)),
        "local shadow move"
        | "local shadow static depth"
        | "local shadow composition"
        | "local shadow plugin layer"
        | "soft shadows" => Some((None, 15, false)),
        "contact shadow and ambient occlusion" => Some((None, 16, false)),
        "occlusion filter" => Some((None, 17, false)),
        "distant sun cascade 0" => Some((None, 18, false)),
        "distant sun cascade 1" => Some((None, 19, false)),
        "distant sun cascade" => {
            let part = if *distant_cascades == 0 { 18 } else { 19 };
            *distant_cascades = distant_cascades.saturating_add(1);
            Some((None, part, false))
        }
        "transparent over the finished opaque scene" | "clear transparent veil" | "refraction scene level" => Some((None, 20, false)),
        "skin diffusion" => Some((None, 21, false)),
        "virtual tile feedback" => Some((None, 22, false)),
        "detail sun cascade" => Some((None, 23, false)),
        "volumetric cloud shadows and sky dome" => Some((None, 24, false)),
        "volumetric clouds raymarch" => Some((None, 25, false)),
        "volumetric clouds resolve" => Some((None, 26, false)),
        "unpack levels" | "shift indices" => Some((None, 27, false)),
        "glossy reflections"
        | "glossy reflections over the opaque scene"
        | "screen-space near-field GI"
        | "SSGI bilateral filter" => Some((None, 28, false)),
        "cut casters" => Some((None, 29, false)),
        _ => None,
    }
}

fn decode_frame(
    frame: u32,
    passes: &[RecordedPass],
    raw: &[u8],
    period_ns: f64,
    prev_end: &mut u64,
    screen: &mut Vec<Option<ScreenTime>>,
    marked: bool,
) -> Option<CompletedFrame> {
    if !period_ns.is_finite() || period_ns <= 0.0 {
        return None;
    }
    let ms_per_tick = period_ns / 1_000_000.0;
    let max_ticks = (10_000.0 / ms_per_tick) as u64;
    let pair = |index: usize| -> Option<(u64, u64)> {
        let off = index * 16;
        let a = u64::from_le_bytes(raw.get(off..off + 8)?.try_into().ok()?);
        let b = u64::from_le_bytes(raw.get(off + 8..off + 16)?.try_into().ok()?);
        (a != 0 && b > a && b - a <= max_ticks).then_some((a, b))
    };
    let markers = if marked { Some(pair(0)?) } else { None };
    let mut intervals = Vec::with_capacity(passes.len());
    for i in 0..passes.len() {
        if let Some((a, b)) = pair(i + usize::from(marked)) {
            intervals.push((a, b, i));
        }
    }
    intervals.sort_by_key(|&(a, b, _)| (a, b));
    let (start, end) = match markers {
        Some(bounds) => bounds,
        None => (intervals.first()?.0, intervals.iter().map(|&(_, b, _)| b).max()?),
    };
    if end - start > max_ticks || end <= *prev_end {
        return None;
    }
    let begin = start.max(*prev_end);
    let ms = |ticks: u64| (ticks as f64 * ms_per_tick) as f32;
    let total_ms = ms(end - begin);
    let mut core_ms = [0.0f32; CORE_PASSES];
    let mut parts_ms = [0.0f32; GPU_PARTS];
    let mut part_mask: u32 = 0;
    let mut parts = Vec::with_capacity(intervals.len());
    let mut covered = begin;
    let mut unnamed = 0u64;
    let mut extra = 0u64;
    for (a, b, i) in intervals {
        if b <= begin || a >= end {
            continue;
        }
        let p = &passes[i];
        if let Some((group, stage)) = p.screen {
            let i = stage as usize;
            if screen.len() <= i {
                screen.resize(i + 1, None);
            }
            if screen[i].is_none_or(|s| frame.wrapping_sub(s.frame) < 1 << 31) {
                screen[i] = Some(ScreenTime { group, stage, frame, ms: ms(b - a) });
            }
        }
        if let Some(slot) = p.core {
            core_ms[slot as usize] += ms(b - a);
        }
        let from = a.max(covered);
        let to = b.min(end).max(from);
        unnamed += from - covered;
        covered = to;
        let duration_ms = ms(to - from);
        let category = p.part as usize;
        if category < GPU_PARTS {
            part_mask |= 1 << category;
            parts_ms[category] += duration_ms;
        } else {
            // The legacy row has no column for additional names.
            extra += to - from;
        }
        parts.push(Part { at_ms: ms(from - begin), duration_ms, category: p.part, label: p.label.clone() });
    }
    if parts.is_empty() {
        return None;
    }
    unnamed += end - covered;
    *prev_end = end;
    Some(CompletedFrame {
        frame, total_ms, core_ms, span_ms: total_ms,
        unnamed_ms: ms(unnamed + extra), part_mask, parts_ms,
        whole: marked, start_ms: begin as f64 * ms_per_tick,
        ahead_ms: 0.0, detail_unnamed_ms: ms(unnamed), parts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_sun_layers_do_not_depend_on_draw_order_or_cache_hits() {
        let (mut sun, mut distant) = (0, 0);
        let mut which = |name| classify_pass(name, &mut sun, &mut distant);
        assert_eq!(which("outer sun cascade"), Some((Some(2), 2, false)));
        assert_eq!(which("sun cascade"), Some((Some(1), 1, false)));
        assert_eq!(which("distant sun cascade 1"), Some((None, 19, false)));
        assert_eq!(which("distant sun cascade 0"), Some((None, 18, false)));
        assert_eq!(which("scene_order_compact"), Some((Some(0), 0, false)));
    }

    #[test]
    fn all_screen_stages_fit_and_do_not_alias_builtin_labels() {
        assert!(TOTAL_QUERIES <= w::QUERY_SET_MAX_QUERIES);
        assert_eq!(screen_stage("present"), None);
        assert_eq!(screen_stage("pe-screen/307/0/present"), Some((307, 0)));
        assert_eq!(screen_stage("pe-screen/307/63/end"), Some((307, 63)));
        assert_eq!(screen_stage("pe-screen/307/64/extra"), None);
        let passes: Vec<_> = (0..64).map(|i| RecordedPass { label: String::new(), core: None, part: 11, screen: Some((307, i)) }).collect();
        let raw: Vec<_> = (1..=128u64).flat_map(u64::to_le_bytes).collect();
        let mut samples = Vec::new();
        let mut end = 0;
        let done = decode_frame(32, &passes, &raw, 1000.0, &mut end, &mut samples, false).unwrap();
        assert_eq!(samples.len(), 64);
        let last = samples[63].unwrap();
        assert_eq!((last.group, last.stage, last.frame), (307, 63, 32));
        assert_eq!(last.ms, 0.001);
        assert_eq!(done.part_mask, 1 << 11);
        assert!((done.parts_ms[11] - 0.064).abs() < 0.000001);
    }

    fn pass(label: &str, part: u8) -> RecordedPass {
        RecordedPass { label: label.into(), core: None, part, screen: None }
    }

    #[test]
    fn marked_frame_preserves_gaps_duplicates_and_cross_pass_overlap() {
        let passes = [pass("first", 1), pass("third", 255), pass("second", 1)];
        let raw: Vec<_> = [100, 220, 103, 140, 190, 205, 137, 161].into_iter().flat_map(u64::to_le_bytes).collect();
        let row = decode_frame(3, &passes, &raw, 1e6, &mut 0, &mut Vec::new(), true).unwrap();
        assert_eq!((row.start_ms, row.span_ms, row.detail_unnamed_ms), (100.0, 120.0, 47.0));
        assert_eq!(row.parts.iter().map(|p| (p.label.as_str(), p.at_ms, p.duration_ms)).collect::<Vec<_>>(),
                   [("first",3.0,37.0), ("second",40.0,21.0), ("third",90.0,15.0)]);
        assert_eq!(row.parts_ms[1], 58.0);
        assert_eq!(row.unnamed_ms, 62.0);
        let mut with_ahead = row.clone();
        with_ahead.add_ahead(95.0, 3.0);
        with_ahead.add_ahead(103.0, 1.0);
        assert_eq!((with_ahead.ahead_ms, with_ahead.parts[0].at_ms), (3.0, -5.0));
        assert_eq!(with_ahead.span_ms, row.span_ms);
        let mut bytes = Vec::new();
        row.write_le(&mut bytes);
        assert_eq!(bytes.len(), 180);
        let mut details = Vec::new();
        row.write_timeline(&mut details);
        assert_eq!(details[..180], bytes);
        assert_eq!(details.len(), 180 + 24 + 3 * 16 + 16);
    }

    #[test]
    fn disjoint_dropped_and_late_rows_leave_the_previous_endpoint_intact() {
        let passes = [pass("a", 4)];
        let mut end = 50;
        let mut screen = Vec::new();
        for [from, to] in [[10, 40], [51, 50], [0, 54], [51, 51], [80, 10081]] {
            let raw: Vec<_> = [from,to].into_iter().flat_map(u64::to_le_bytes).collect();
            assert!(decode_frame(7, &passes, &raw, 1e6, &mut end, &mut screen, false).is_none());
            assert_eq!(end, 50);
        }
        let raw: Vec<_> = [45,65].into_iter().flat_map(u64::to_le_bytes).collect();
        let frame = decode_frame(8, &passes, &raw, 1e6, &mut end, &mut screen, false).unwrap();
        assert!(!frame.whole);
        assert_eq!((frame.start_ms, frame.span_ms, end), (50.,15.,65));
    }
}
