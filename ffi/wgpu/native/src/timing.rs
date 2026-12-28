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

#[derive(Clone, Copy)]
struct RecordedPass {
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
    /// End tick of the previous completed frame (for non-overlapping `frame_span`).
    prev_end: u64,
    /// Completed frames waiting to be drained by the desktop player.
    ready: Vec<CompletedFrame>,
    screen: Vec<Option<ScreenTime>>,
}

#[derive(Clone, Copy)]
pub struct CompletedFrame {
    pub frame: u32,
    pub total_ms: f32,
    pub core_ms: [f32; CORE_PASSES],
    pub span_ms: f32,
    pub unnamed_ms: f32,
    pub part_mask: u32,
    pub parts_ms: [f32; GPU_PARTS],
}

impl CompletedFrame {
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
        Some(Self { queries, resolve_buf, read_bufs, period_ns, state: Arc::new(Mutex::new(state)) })
    }

    pub fn measure(&self, on: bool) {
        self.state.lock().unwrap().measure_all = on;
    }

    pub fn reset(&self) {
        let mut st = self.state.lock().unwrap();
        st.next_frame = 0;
        st.prev_end = 0;
        st.ready.clear();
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
        Some(FrameCapture { measure_all: st.measure_all, slot, passes: Vec::with_capacity(cap), sun_cascades: 0, distant_cascades: 0, bloom_end: None, saw_frame_pass: false })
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
            classify_pass(name, &mut cap.sun_cascades, &mut cap.distant_cascades)?
        };
        if is_frame {
            cap.saw_frame_pass = true;
        }
        if !cap.measure_all && core.is_none() && screen.is_none() {
            return None;
        }
        let slot = cap.slot?;
        if cap.passes.len() >= PAIRS_PER_SLOT {
            return None;
        }
        let pair_idx = cap.passes.len() as u32;
        cap.passes.push(RecordedPass { core, part, screen });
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
        if !cap.saw_frame_pass {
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
        let used = (cap.passes.len() as u32) * 2;
        let base_query = (slot as u32) * QUERIES_PER_SLOT;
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
        let used_bytes = (passes.len() as u64) * 16;
        let frame = {
            let mut st = self.state.lock().unwrap();
            st.next_frame = st.next_frame.wrapping_add(1);
            st.next_frame
        };
        let buf = self.read_bufs[slot].clone();
        let state = self.state.clone();
        let period_ns = self.period_ns;
        self.read_bufs[slot].map_async(w::MapMode::Read, 0..used_bytes, move |res| {
            let mut st = state.lock().unwrap();
            if res.is_ok() {
                if let Ok(view) = buf.get_mapped_range(0..used_bytes) {
                    let SharedState { prev_end, screen, .. } = &mut *st;
                    if let Some(mut done) = decode_frame(frame, &passes, &view, period_ns, prev_end, screen) {
                        // The low 30 bits name measured categories. Bit 31
                        // marks a row collected with only the core timers.
                        if !measure_all {
                            done.part_mask |= 1 << 31;
                        }
                        if st.ready.len() >= 256 {
                            st.ready.remove(0);
                        }
                        st.ready.push(done);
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
    pub fn drain_bytes(&self) -> Option<Vec<u8>> {
        let mut st = self.state.lock().unwrap();
        if st.ready.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(st.ready.len() * RECORD_BYTES);
        for rec in st.ready.drain(..) {
            rec.write_le(&mut out);
        }
        Some(out)
    }
}

/// Maps a renderer pass label to `(core_slot: Option<0..10>, part_idx: 0..30, is_main_frame_pass)`.
fn classify_pass(name: &str, sun_cascades: &mut u8, distant_cascades: &mut u8) -> Option<(Option<u8>, u8, bool)> {
    match name {
        "cull and refine" => Some((Some(0), 0, false)),
        "current conservative depth" => Some((Some(5), 5, false)),
        "sun cascade" => {
            let idx = if *sun_cascades == 0 { 1 } else { 2 };
            *sun_cascades = sun_cascades.saturating_add(1);
            Some((Some(idx), idx, false))
        }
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
        "present" => Some((Some(9), 9, true)),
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

fn decode_frame(frame: u32, passes: &[RecordedPass], raw: &[u8], period_ns: f64, prev_end: &mut u64, screen: &mut Vec<Option<ScreenTime>>) -> Option<CompletedFrame> {
    let ms_per_tick = period_ns / 1_000_000.0;
    let max_ticks = (10_000.0 / ms_per_tick) as u64;
    let mut intervals: Vec<(u64, u64, u8)> = Vec::with_capacity(passes.len());
    let mut core_ticks = [0u64; CORE_PASSES];
    let mut last_transfer: Option<(u64, u64)> = None;

    for (i, p) in passes.iter().enumerate() {
        let off = i * 16;
        if off + 16 > raw.len() {
            break;
        }
        let a = u64::from_le_bytes(raw[off..off + 8].try_into().ok()?);
        let b = u64::from_le_bytes(raw[off + 8..off + 16].try_into().ok()?);
        if a == 0 || b <= a || b - a > max_ticks {
            continue;
        }
        if let Some((group, stage)) = p.screen {
            let i = stage as usize;
            if screen.len() <= i {
                screen.resize(i + 1, None);
            }
            if screen[i].is_none_or(|s| frame.wrapping_sub(s.frame) < 1 << 31) {
                screen[i] = Some(ScreenTime { group, stage, frame, ms: ((b - a) as f64 * ms_per_tick) as f32 });
            }
        }
        if let Some(c) = p.core {
            let idx = c as usize;
            if idx < CORE_PASSES {
                core_ticks[idx] = core_ticks[idx].saturating_add(b - a);
            }
            if c == 9 {
                last_transfer = Some((a, b));
            }
        }
        intervals.push((a, b, p.part));
    }
    if intervals.is_empty() {
        return None;
    }
    let mut core_ms = [0.0f32; CORE_PASSES];
    for (c, &ticks) in core_ticks.iter().enumerate() {
        if ticks > 0 && ticks <= max_ticks {
            core_ms[c] = (ticks as f64 * ms_per_tick) as f32;
        }
    }

    // Match origin/main:crates/render/src/timing.rs::{frame_end, frame_start, frame_span}.
    let end = last_transfer.map_or_else(|| intervals.iter().map(|&(_, b, _)| b).max().unwrap_or(0), |(_, b)| b);
    let start = intervals.iter().filter(|&&(_, b, _)| end == 0 || b <= end).map(|&(a, _, _)| a).min().unwrap_or(u64::MAX);
    if start == u64::MAX || end <= start || end - start > max_ticks {
        return None;
    }
    let span_start = if *prev_end > start && *prev_end < end { *prev_end } else { start };
    let span_ticks = end.saturating_sub(span_start);
    let total_ms = (span_ticks as f64 * ms_per_tick) as f32;
    *prev_end = (*prev_end).max(end);

    // Non-overlapping sweep-line attribution matching `frame_time.blood::split_gpu_parts`.
    intervals.sort_by_key(|&(a, b, part)| (a, b, part));
    let mut parts_ms = [0.0f32; GPU_PARTS];
    let mut part_mask: u32 = 0;
    let mut done = span_start;
    let mut unnamed_ticks: u64 = 0;
    for &(a, b, part) in &intervals {
        let part_idx = part as usize;
        if part_idx >= GPU_PARTS {
            continue;
        }
        let from_t = a.clamp(span_start, end);
        let to_t = b.min(end);
        unnamed_ticks += from_t.saturating_sub(done);
        let eff_start = from_t.max(done);
        let dt = to_t.saturating_sub(eff_start);
        part_mask |= 1u32 << part_idx;
        parts_ms[part_idx] += (dt as f64 * ms_per_tick) as f32;
        if to_t > done {
            done = to_t;
        }
    }
    unnamed_ticks += end.saturating_sub(done);
    let unnamed_ms = (unnamed_ticks as f64 * ms_per_tick) as f32;

    Some(CompletedFrame { frame, total_ms, core_ms, span_ms: total_ms, unnamed_ms, part_mask, parts_ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_screen_stages_fit_and_do_not_alias_builtin_labels() {
        assert!(TOTAL_QUERIES <= w::QUERY_SET_MAX_QUERIES);
        assert_eq!(screen_stage("present"), None);
        assert_eq!(screen_stage("pe-screen/307/0/present"), Some((307, 0)));
        assert_eq!(screen_stage("pe-screen/307/63/end"), Some((307, 63)));
        assert_eq!(screen_stage("pe-screen/307/64/extra"), None);
        let passes: Vec<_> = (0..64).map(|i| RecordedPass { core: None, part: 11, screen: Some((307, i)) }).collect();
        let raw: Vec<_> = (1..=128u64).flat_map(u64::to_le_bytes).collect();
        let mut samples = Vec::new();
        let mut end = 0;
        let done = decode_frame(32, &passes, &raw, 1000.0, &mut end, &mut samples).unwrap();
        assert_eq!(samples.len(), 64);
        let last = samples[63].unwrap();
        assert_eq!((last.group, last.stage, last.frame), (307, 63, 32));
        assert_eq!(last.ms, 0.001);
        assert_eq!(done.part_mask, 1 << 11);
        assert!((done.parts_ms[11] - 0.064).abs() < 0.000001);
    }
}
