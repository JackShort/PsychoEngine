//! Non-blocking optional pass timestamps. Query results are drained in short batches.
//! Every resolve slot has a 256-byte aligned offset. No image copy or CPU wait is required.
use crate::{gpu::empty, shared::Shared};
use wgpu::{self as w, Buffer, BufferUsages as B, Device, QuerySet};
const BATCH: u32 = 32;
const PAIRS: u32 = 10;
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
// tile feedback gather, and volumetric cloud shadow/sky, trace, and resolve.
// Read them with `lighting`.
pub(crate) const LIGHTING_PAIRS: usize = 11;
const QUERIES: u32 = LOCAL_QUERIES + 2 * LIGHTING_PAIRS as u32;
const STRIDE: u64 = (QUERIES as u64 * 8).next_multiple_of(w::QUERY_RESOLVE_BUFFER_ALIGNMENT);
pub(crate) struct Timer {
    set: QuerySet,
    range: Buffer,
    count: u32,
    frames: Vec<u32>,
    period: f32,
    overlay: Shared<Option<(u32, f32)>>,
    extensions: Shared<[Option<(u32, f32)>; 6 + crate::shadows::UPDATES]>,
    lighting: Shared<[Option<(u32, f32)>; LIGHTING_PAIRS]>,
    ready: Shared<Vec<f32>>,
    detail: Option<Shared<Vec<f64>>>,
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
        let range = empty(
            d,
            "timestamp blocks",
            B::QUERY_RESOLVE | B::COPY_SRC,
            (STRIDE * u64::from(BATCH)) as usize,
        );
        Some(Self {
            set,
            range,
            count: 0,
            frames: vec![],
            period: q.get_timestamp_period(),
            ready: Shared::default(),
            detail: None,
            overlay: Shared::default(),
            extensions: Shared::default(),
            lighting: Shared::default(),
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
    pub fn resolve(
        &mut self,
        cmd: &mut w::CommandEncoder,
        d: &Device,
        frame: u32,
    ) -> Option<Buffer> {
        self.frames.push(frame);
        cmd.resolve_query_set(
            &self.set,
            0..QUERIES,
            &self.range,
            u64::from(self.count) * STRIDE,
        );
        self.count += 1;
        if self.count != BATCH {
            return None;
        }
        self.count = 0;
        let data = empty(
            d,
            "GPU time samples",
            B::MAP_READ | B::COPY_DST,
            self.range.size() as usize,
        );
        cmd.copy_buffer_to_buffer(&self.range, 0, &data, 0, self.range.size());
        Some(data)
    }
    pub fn collect(&mut self, buf: Buffer) {
        let overlay = self.overlay.clone();
        let extensions = self.extensions.clone();
        let lighting = self.lighting.clone();
        let result = self.ready.clone();
        let detail = self.detail.clone();
        let self_period = f64::from(self.period);
        let scale = self.period / 1_000_000.;
        let frames = std::mem::take(&mut self.frames);
        let reader = buf.clone();
        buf.map_async(w::MapMode::Read, .., move |out| {
            if out.is_err() {
                return;
            }
            let Ok(view) = reader.slice(..).get_mapped_range() else {
                return;
            };
            let mut list = result.borrow_mut();
            for (row, n) in view.chunks_exact(STRIDE as usize).zip(frames) {
                let t = |i: usize| u64::from_le_bytes(row[8 * i..8 * i + 8].try_into().unwrap());
                // A backend may omit the timestamps of an empty compute pass
                // (for example a scene with no occlusion clusters). Keep valid
                // later samples while labelling the absent pass explicitly.
                let Some(start) = (0..=PAIRS as usize).map(|i| t(i * 2)).find(|v| *v != 0) else {
                    continue;
                };
                let mut end = t(2 * PAIRS as usize - 1);
                let (ui0, ui1) = (t(2 * PAIRS as usize), t(2 * PAIRS as usize + 1));
                if ui0 >= start && ui1 > ui0 {
                    *overlay.borrow_mut() = Some((n, (ui1 - ui0) as f32 * scale));
                    end = end.max(ui1);
                }
                for (i, slot) in extensions.borrow_mut().iter_mut().enumerate() {
                    let pair=11+i+usize::from(i>=6);
                    let a=t(2*pair);
                    let b=t(2*pair+1);
                    *slot = if a != 0 && a >= start && b > a && b <= end {
                        Some((n, (b - a) as f32 * scale))
                    } else {
                        None
                    };
                }
                for (i, slot) in lighting.borrow_mut().iter_mut().enumerate() {
                    let pair = LOCAL_QUERIES as usize / 2 + i;
                    let (a, b) = (t(2 * pair), t(2 * pair + 1));
                    *slot = (a != 0 && a >= start && b > a).then(|| (n, (b - a) as f32 * scale));
                }
                if end <= start {
                    continue;
                }
                let interval = |i: usize| {
                    let (a, b) = (t(2 * i), t(2 * i + 1));
                    let z = t(TIMELINE_QUERIES as usize);
                    let last = t(TIMELINE_QUERIES as usize+1);
                    if i == 5 && z >= start && z <= last && last <= a {(z,b)} else {(a,b)}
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
                    for i in 0..TIMELINE_QUERIES as usize/2 {
                        let (a, b) = interval(i);
                        if a >= start && b >= a {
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
                list.push(n as f32);
                list.push((end - start) as f32 * scale);
                for i in 0..PAIRS as usize {
                    let (a, b) = interval(i);
                    list.push(if a != 0 && b >= a {
                        (b - a) as f32 * scale
                    } else {
                        f32::NAN
                    });
                }
            }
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
    pub fn ui(&self) -> Option<(u32, f32)> {
        *self.overlay.borrow()
    }
    pub fn drain(&self) -> Vec<f32> {
        std::mem::take(&mut self.ready.borrow_mut())
    }
}
