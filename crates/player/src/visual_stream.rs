//! GPU vertex streams reuse the existing model-delta binding. A descriptor
//! row contains only checked offsets. Payload words never address storage.
//! The renderer keeps the last *presentation* even when zero or many fixed
//! ticks separate the two frames.
use super::*;
use world::extension_gpu::deformation::{Sample, Space, Span};

pub(super) struct Slot {
    index: usize,
    coarse: Option<Span>,
    fine: Option<Span>,
    stride: u32,
    mode: u32,
    pub travel: f32,
}
impl Slot {
    pub(super) fn high(&self, available: bool, wanted: bool) -> bool {
        available && self.fine.is_some() && (wanted || self.coarse.is_none())
    }
    pub(super) fn force_fine(&self) -> bool {
        self.coarse.is_none()
    }
    pub(super) fn has_fine(&self) -> bool {
        self.fine.is_some()
    }
}
struct Transfer {
    plugin: String,
    buffer: String,
    size: u32,
    offset: u32,
}
#[derive(Default)]
pub(super) struct Streams {
    buffers: Vec<Transfer>,
    /// Last word index reserved for CPU descriptors, before the GPU payload.
    start: u32,
    header_rows: usize,
    pub active: usize,
    pub epoch: u32,
    clock: [f32; 2],
}
impl Streams {
    pub fn bind(
        &mut self,
        project: &Project,
        node: &Visual,
        model: &Model,
    ) -> Result<Option<Box<Slot>>, String> {
        let Some(b) = &node.deformation else {
            return Ok(None);
        };
        let Some((s, size)) = b.resolve(project)? else {
            return Ok(None);
        };
        b.check_mesh(
            &model.mesh_id,
            model.vertex_count,
            model.detail_vertex_count,
        )?;
        let index = if let Some(i) = self
            .buffers
            .iter()
            .position(|x| x.plugin == b.plugin && x.buffer == s.buffer)
        {
            i
        } else {
            let i = self.buffers.len();
            self.buffers.push(Transfer {
                plugin: b.plugin.clone(),
                buffer: s.buffer.clone(),
                size,
                offset: 0,
            });
            i
        };
        self.header_rows += 2 * model.pieces.len();
        let mode = u32::from(s.space == Space::Offset) | (u32::from(s.sample == Sample::Tick) << 1);
        Ok(Some(Box::new(Slot {
            index,
            coarse: b.coarse,
            fine: b.fine,
            stride: s.stride(),
            mode,
            travel: s.radius(),
        })))
    }
    pub fn reserve(&mut self, rows: &mut MorphRows) -> Result<(), String> {
        if self.buffers.is_empty() {
            return Ok(());
        }
        rows.capacity += self.header_rows;
        // A packed reference stores bit 31 as the stream marker, a 23-bit
        // descriptor index, and the original emissive map in the low byte.
        if rows.capacity > 0x007f_ffff {
            return Err("too many deformation or morph descriptors".into());
        }
        self.start = rows.capacity as u32 * 16;
        let mut at = self.start;
        for b in &mut self.buffers {
            b.offset = at;
            at = at
                .checked_add(2 * b.size)
                .ok_or("deformation history overflow")?;
        }
        if u64::from(at - self.start) > world::extension_gpu::deformation::MAX_HISTORY_BYTES {
            return Err("deformation history exceeds 64 MiB".into());
        }
        rows.capacity = at as usize / 16;
        Ok(())
    }
    pub fn begin(&mut self, alpha: f32) {
        self.active = 0;
        self.epoch = self.epoch.wrapping_add(1);
        self.clock = [alpha.clamp(0., 1.), self.clock[0]];
    }
    fn parity(&self) -> u32 {
        self.epoch & 1
    }
    pub fn write(
        &mut self,
        rows: &mut MorphRows,
        binding: Option<&Slot>,
        base_vertex: u32,
        high: bool,
        morph: u32,
        reset: bool,
    ) -> u32 {
        let Some(slot) = binding else { return morph };
        let Some(range) = (if high { slot.fine } else { slot.coarse }) else {
            return morph;
        };
        let b = &self.buffers[slot.index];
        let offset = b.offset + range.first * slot.stride;
        let now = offset + self.parity() * b.size;
        let old = if reset || self.epoch == 1 {
            now
        } else {
            offset + (1 - self.parity()) * b.size
        };
        let at = rows.rows.len();
        rows.rows.push([base_vertex, now / 4, old / 4, morph]);
        let prior = if old == now {
            self.clock[0]
        } else {
            self.clock[1]
        };
        rows.rows.push([
            slot.mode,
            self.clock[0].to_bits(),
            prior.to_bits(),
            slot.travel.to_bits(),
        ]);
        self.active += 1;
        debug_assert!(rows.rows.len() * 16 <= self.start as usize);
        0x8000_0000 | (((at + 1) as u32) << 8)
    }
}
impl Visuals {
    pub fn deformation_copies(&self) -> impl Iterator<Item = (&str, &str, u64, u64)> {
        let plan = &self.planner.streams;
        plan.buffers.iter().map(move |b| {
            (
                b.plugin.as_str(),
                b.buffer.as_str(),
                u64::from(b.offset + plan.parity() * b.size),
                u64::from(b.size),
            )
        })
    }
    pub fn uses_deformation(&self) -> bool {
        !self.planner.streams.buffers.is_empty()
    }
    pub fn deformation_report(&self) -> Value {
        let plan = &self.planner.streams;
        if plan.buffers.is_empty() {
            return Value::Null;
        }
        let transfers = self
            .deformation_copies()
            .map(|(owner, id, _, bytes)| {
                json!({
            "plugin":owner,"buffer":id,"bytes":bytes})
            })
            .collect::<Vec<_>>();
        let mut parts = vec![];
        for root in &self.planner.roots {
            for part in &root.parts {
                let Some(b) = part.deformation.as_deref() else {
                    continue;
                };
                let span = if part.high { b.fine } else { b.coarse };
                parts.push(json!({"entity":root.id,"tag":root.tag,"partKey":part.part_key,
                    "transfer":b.index,"travelM":b.travel,"stride":b.stride,"visible":part.drawn,
                    "lod":if part.high{"fine"}else{"coarse"},"span":span,
                    "status":if span.is_none(){"waitingForDetail"}else if !part.drawn{"culled"}else{"active"}}))
            }
        }
        json!({"version":1,"activeDraws":plan.active,"currentAlpha":plan.clock[0],
            "priorAlpha":plan.clock[1],"historyBytes":plan.buffers.iter().map(|b|2*b.size).sum::<u32>(),
            "transfers":transfers,"placements":parts})
    }
}
