//! Stable event journal (`HistoryComponent` ring + `ContactTailComponent` overflow appendix).
//! Event identity survives replay, snapshot/restore, and re-delivery.

use crate::entity_key;
use crate::pages::Cursor;
use crate::schema::{ContactTailComponent, HistoryComponent};
use serde_json::{Value, json};

pub const BREAK: u32 = 1;
pub const DETACH: u32 = 2;
pub const RESTORE: u32 = 3;
pub const LAND: u32 = 4;
pub const CONTACT: u32 = 5;
pub const SLEEP: u32 = 6;
pub const WAKE: u32 = 7;
pub const REPAIR: u32 = 8;
pub const ANCHOR: u32 = 9;
pub const HIT: u32 = 10;
pub const ENTER: u32 = 11;
pub const BURST: u32 = 12;

pub fn event_id(target_id: &str, seq: u32) -> u32 {
    let salt = entity_key(target_id).wrapping_mul(0x45d9_f3b);
    ((salt as u64 + seq as u64) % 0xffff_ffff) as u32 + 1
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Event {
    pub kind: u32,
    pub part: u32,
    pub bond: u32,
    pub point: [f32; 3],
    pub cause: u32,
    pub material: u32,
    pub input: f32,
    pub applied: f32,
}

pub fn count_this_tick(history: &HistoryComponent, tick: u32) -> usize {
    let cap = history.ring_cap();
    if history.tick.len() < cap {
        return 0;
    }
    let n = (history.regular as usize).min(cap);
    (0..n)
        .take_while(|offset| history.tick[(history.regular as usize - 1 - offset) % cap] == tick)
        .count()
}

fn gap(history: &HistoryComponent, cap: usize) -> u32 {
    if history.sequence.saturating_sub(history.extra_to) < cap as u32 {
        history.extra_to.saturating_sub(history.extra_from)
    } else {
        0
    }
}

pub fn push_regular(history: &mut HistoryComponent, tick: u32, event: Event) {
    history.normalize();
    let cap = history.ring_cap();
    let k = history.regular as usize % cap;
    history.regular = history.regular.wrapping_add(1);
    history.sequence = history
        .sequence
        .checked_add(1)
        .expect("event sequence exhausted");
    history.lost = history
        .lost
        .max(history.sequence.saturating_sub(cap as u32 + gap(history, cap)));
    history.tick[k] = tick;
    history.kind[k] = event.kind;
    history.part[k] = event.part;
    history.bond[k] = event.bond;
    history.point[k] = event.point;
    history.cause[k] = event.cause;
    history.material[k] = event.material;
    history.input[k] = event.input;
    history.applied[k] = event.applied;
}

/// Collector for post-physics observations (`SLEEP`, `WAKE`, `LAND`, `CONTACT`, `ENTER`).
/// Reserves lifecycle slots first; extra `CONTACT` events spill cleanly into unbounded `ContactTailComponent`.
pub struct Observations {
    tick: u32,
    reserve: usize,
    remaining: usize,
    initialized: bool,
    overflow: Option<TailBuffer>,
}

struct TailBuffer {
    tick: u32,
    part: Vec<u32>,
    cause: Vec<u32>,
    material: Vec<u32>,
    input: Vec<f32>,
    x: Vec<f32>,
    y: Vec<f32>,
    z: Vec<f32>,
}

impl TailBuffer {
    fn new(tick: u32) -> Self {
        Self {
            tick,
            part: Vec::new(),
            cause: Vec::new(),
            material: Vec::new(),
            input: Vec::new(),
            x: Vec::new(),
            y: Vec::new(),
            z: Vec::new(),
        }
    }

    fn push(&mut self, e: Event) {
        self.part.push(e.part);
        self.cause.push(e.cause);
        self.material.push(e.material);
        self.input.push(e.input);
        self.x.push(e.point[0]);
        self.y.push(e.point[1]);
        self.z.push(e.point[2]);
    }

    fn write_to(&self, dst: &mut ContactTailComponent) {
        dst.tick = self.tick;
        dst.part.clone_from(&self.part);
        dst.cause.clone_from(&self.cause);
        dst.material.clone_from(&self.material);
        dst.input.clone_from(&self.input);
        dst.x.clone_from(&self.x);
        dst.y.clone_from(&self.y);
        dst.z.clone_from(&self.z);
    }
}

impl Observations {
    pub fn new(tick: u32, parts: usize) -> Self {
        Self {
            tick,
            reserve: 2 * parts,
            remaining: 0,
            initialized: false,
            overflow: None,
        }
    }

    pub fn push(&mut self, history: &mut HistoryComponent, event: Event) {
        if !self.initialized {
            history.normalize();
            let cap = history.ring_cap();
            self.remaining = cap.saturating_sub(self.reserve + count_this_tick(history, self.tick));
            self.initialized = true;
        }
        if event.kind == CONTACT {
            if self.remaining == 0 {
                self.overflow
                    .get_or_insert_with(|| TailBuffer::new(self.tick))
                    .push(event);
                return;
            }
            self.remaining -= 1;
        }
        push_regular(history, self.tick, event);
    }

    pub fn finish(
        &mut self,
        history: &mut HistoryComponent,
        tail_comp: &mut ContactTailComponent,
    ) -> u32 {
        let Some(ref tail) = self.overflow else {
            return 0;
        };
        let count = tail.part.len() as u32;
        if count == 0 {
            return 0;
        }
        history.lost = history.lost.max(history.extra_to);
        history.extra_from = history.sequence;
        history.sequence = history
            .sequence
            .checked_add(count)
            .expect("event sequence exhausted");
        history.extra_to = history.sequence;
        tail.write_to(tail_comp);
        count
    }
}

pub fn query(
    target_id: &str,
    history: Option<&HistoryComponent>,
    tail: Option<&ContactTailComponent>,
    seq: u32,
) -> Value {
    let read = history
        .zip(tail)
        .and_then(|(h, t)| Cursor::new(target_id, h, t).single(seq));
    let (tick, event) = read.unwrap_or_default();
    json!({
        "available": read.is_some(),
        "id": if read.is_some() { event_id(target_id, seq) } else { 0 },
        "sequence": seq,
        "tick": tick,
        "cosmetic": matches!(event.kind, BURST | ENTER),
        "kind": event.kind,
        "part": event.part,
        "bond": event.bond,
        "cause": event.cause,
        "material": event.material,
        "input": event.input,
        "applied": event.applied,
        "point": event.point,
    })
}

pub fn page(
    target_id: &str,
    history: Option<&HistoryComponent>,
    tail: Option<&ContactTailComponent>,
    after: u32,
) -> Value {
    let Some((h, t)) = history.zip(tail) else {
        return json!({
            "oldest": 0,
            "through": 0,
            "missed": 0,
            "ahead": after > 0,
            "count": 0,
            "sequence": vec![0u32; 32],
            "id": vec![0u32; 32],
            "tick": vec![0u32; 32],
            "cosmetic": vec![false; 32],
            "kind": vec![0u32; 32],
            "part": vec![0u32; 32],
            "bond": vec![0u32; 32],
            "cause": vec![0u32; 32],
            "material": vec![0u32; 32],
            "input": vec![0.0f32; 32],
            "applied": vec![0.0f32; 32],
            "point": vec![[0.0f32; 3]; 32],
        });
    };
    let log = Cursor::new(target_id, h, t);
    let base = after.max(log.lost);
    let count = log.seq.saturating_sub(base).min(32);
    let (ticks, items) = log.batch(base, count as usize);
    let mut sequence = [0u32; 32];
    let mut ids = [0u32; 32];
    for j in 0..count as usize {
        let seq = base + j as u32 + 1;
        sequence[j] = seq;
        ids[j] = event_id(target_id, seq);
    }
    json!({
        "oldest": if log.seq == 0 { 0 } else { log.lost + 1 },
        "through": log.seq,
        "missed": log.lost.saturating_sub(after),
        "ahead": after > log.seq,
        "count": count,
        "sequence": sequence.to_vec(),
        "id": ids.to_vec(),
        "tick": ticks.to_vec(),
        "cosmetic": items.iter().map(|e| matches!(e.kind, BURST | ENTER)).collect::<Vec<_>>(),
        "kind": items.iter().map(|e| e.kind).collect::<Vec<_>>(),
        "part": items.iter().map(|e| e.part).collect::<Vec<_>>(),
        "bond": items.iter().map(|e| e.bond).collect::<Vec<_>>(),
        "cause": items.iter().map(|e| e.cause).collect::<Vec<_>>(),
        "material": items.iter().map(|e| e.material).collect::<Vec<_>>(),
        "input": items.iter().map(|e| e.input).collect::<Vec<_>>(),
        "applied": items.iter().map(|e| e.applied).collect::<Vec<_>>(),
        "point": items.iter().map(|e| e.point).collect::<Vec<_>>(),
    })
}
