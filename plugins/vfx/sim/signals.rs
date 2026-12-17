//! V1 named events watch a committed scalar write in one ordered module.
//! They reuse the checkpointed queue and never persist per-particle latch bits.
use super::*;
use plan::{MODULE_EVENT, op};

// One program can back up to 120 subscriptions in an acyclic plan. Derive
// scalar outputs once per referenced program, within this invocation only.
#[derive(Default, Copy, Clone)]
pub(super) struct Outputs {
    writes: u32,
    min: Vec4,
    max: Vec4,
}

impl Outputs {
    fn scan(&mut self, program: &ir::Program) -> bool {
        let mut pc = ir::HEADER;
        for _ in 0..program.words[1] {
            let Some(inst) = ir::decode(program, &mut pc) else {
                return false;
            };
            if inst.op == ir::op::PUT && inst.ty == 1 && inst.arg >= ir::field::CUSTOM {
                // ir::validate has checked the lane, range and payload size.
                let lane = (inst.arg - ir::field::CUSTOM) as usize;
                self.min[lane] = f32::from_bits(inst.payload[0]);
                self.max[lane] = f32::from_bits(inst.payload[1]);
                self.writes |= 1 << lane;
            }
        }
        true
    }
}

pub(super) fn valid(p: &Plan, outputs: &mut [Outputs; 8], i: usize, j: usize) -> bool {
    let spec = &p.signals[i][j];
    let source = &p.emitters[i];
    if spec.key == 0
        || spec.step >= source.module_count
        || spec.lane >= 4
        || spec.falling > 1
        || !spec.threshold.is_finite()
        || spec.copy.iter().any(|&n| n > 4)
        || p.signals[i][..j].iter().any(|other| other.key == spec.key)
    {
        return false;
    }
    let m = &source.modules[spec.step as usize];
    if m.op != op::CUSTOM || m.mode >= p.program_count {
        return false;
    }
    let output = &mut outputs[m.mode as usize];
    if output.writes == 0 && !output.scan(&p.programs[m.mode as usize]) {
        return false;
    }
    let lane = spec.lane as usize;
    output.writes & (1 << lane) != 0
        && (output.min[lane]..=output.max[lane]).contains(&spec.threshold)
        && spec
            .copy
            .iter()
            .all(|&n| n == 0 || output.writes & (1 << (n - 1)) != 0)
}

#[derive(Default)]
pub(super) struct Hits {
    mask: u32,
    attrs: [Vec4; 8],
}

impl Hits {
    pub(super) fn record(
        &mut self,
        p: &Plan,
        ei: usize,
        step: &plan::Module,
        before: Vec4,
        after: Vec4,
    ) {
        let e = &p.emitters[ei];
        for (j, event) in e.events[..e.event_count as usize].iter().enumerate() {
            if event.on < MODULE_EVENT {
                continue;
            }
            let spec = &p.signals[ei][j];
            if !core::ptr::eq(step, &e.modules[spec.step as usize]) {
                continue;
            }
            let i = spec.lane as usize;
            let t = spec.threshold;
            let crosses = if spec.falling != 0 {
                before[i] > t && after[i] <= t
            } else {
                before[i] < t && after[i] >= t
            };
            if crosses {
                self.mask |= 1 << j;
                self.attrs[j] = after;
            }
        }
    }

    pub(super) fn submit(mut self, state: &mut State, e: &Emitter, ei: usize, a: &Particle) {
        // Subscription order defines the queue order, including simultaneous
        // crossings. Body samples belong to the triggering instruction.
        while self.mask != 0 {
            let j = self.mask.trailing_zeros();
            self.mask &= self.mask - 1;
            let mut snapshot = *a;
            snapshot.body.attrs = self.attrs[j as usize];
            state.signal(e, ei, &snapshot, MODULE_EVENT + j, [0.; 3]);
        }
    }
}

pub(super) fn inherited(plan: &Plan, mut attrs: Vec4, parent: Option<&Pending>) -> Vec4 {
    if let Some(row) = parent.filter(|p| p.event >= MODULE_EVENT) {
        let signal =
            &plan.signals[row.parent_emitter as usize][(row.event - MODULE_EVENT) as usize];
        for (dest, source) in attrs.iter_mut().zip(signal.copy) {
            if source != 0 {
                *dest = row.attrs[source as usize - 1]
            }
        }
    }
    attrs
}

pub struct EventView {
    pub kind: u32,
    pub name: u32,
    pub emitted: u32,
    pub ordinal: u32,
    pub handle: u32,
    pub source: u32,
    pub target: u32,
    pub count: u32,
    pub parent: u32,
    pub position: Vec3,
    pub normal: Vec3,
    pub velocity: Vec3,
    pub tint: Vec4,
    pub attributes: Vec4,
}
impl State {
    pub fn event(&self, p: &Plan, i: usize) -> Option<EventView> {
        if i >= self.count as usize {
            return None;
        }
        let row = &self.pending[self.side as usize][i];
        let source = row.parent_emitter as usize;
        let name = if row.event >= MODULE_EVENT {
            p.signals[source][(row.event - MODULE_EVENT) as usize].key
        } else {
            0
        };
        Some(EventView {
            kind: row.event.min(MODULE_EVENT),
            name,
            emitted: row.tick,
            ordinal: row.ordinal,
            handle: row.handle,
            source: p.emitters[source].key,
            target: p.emitters[row.target as usize].key,
            count: row.count,
            parent: row.parent,
            position: row.point,
            normal: row.normal,
            velocity: row.velocity,
            tint: row.tint,
            attributes: row.attrs,
        })
    }
}
