//! Stable event identity survives replay, save/restore and re-delivery.
use super::*;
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

pub fn event_id(id: u32, seq: u32) -> u32 {
    let salt = id.wrapping_mul(0x45d9f3b);
    ((salt as u64 + seq as u64) % 0xffffffff) as u32 + 1
}

#[derive(Clone, Copy, Default)]
pub struct Event {
    pub kind: u32,
    pub part: u32,
    pub bond: u32,
    pub point: V,
    pub cause: u32,
    pub material: u32,
    pub input: f32,
    pub applied: f32,
}

pub struct History {
    id: u32,
    tick: u32,
    start: u32,
    seq: u32,
    regular: u32,
    lost: u32,
    prefix: u32,
    end: u32,
    ticks: [u32; H],
    kinds: [u32; H],
    parts: [u32; H],
    bonds: [u32; H],
    points: [V; H],
    causes: [u32; H],
    materials: [u32; H],
    inputs: [f32; H],
    applied: [f32; H],
}

// An observation tick with no landing, sleep transition or new contact need
// never materialize the journal. Compute the contact quota exactly once,
// before the first append, even when the first event is a sleep transition.
pub struct Observations {
    id: u32,
    tick: u32,
    reserve: usize,
    remaining: usize,
    log: Option<History>,
    overflow: Option<Tail>,
}
impl Observations {
    pub fn new(id: u32, tick: u32, parts: usize) -> Self {
        Self {
            id,
            tick,
            reserve: 2 * parts,
            remaining: 0,
            log: None,
            overflow: None,
        }
    }
    #[inline(never)]
    pub fn push(&mut self, event: Event) {
        let log = self.log.get_or_insert_with(|| {
            let log = History::new(self.id, self.tick);
            // Lifecycle events always fit, even at peak contact pressure.
            self.remaining = H.saturating_sub(self.reserve + log.count_this_tick());
            log
        });
        if event.kind == CONTACT {
            if self.remaining == 0 {
                self.overflow
                    .get_or_insert_with(|| Tail::new(self.tick))
                    .push(event);
                return;
            }
            self.remaining -= 1;
        }
        log.push(event);
    }

    pub fn save(&mut self) -> u32 {
        let Some(log) = self.log.as_mut() else {
            return 0;
        };
        let appended = self.overflow.as_ref().map_or(0, |tail| log.extend(tail));
        log.save();
        appended
    }
}

impl History {
    pub fn new(id: u32, tick: u32) -> Self {
        let seq = read(id, HISTORY, key("sequence"));
        let regular = read(id, HISTORY, key("regular"));
        // Mutations retain even ignored suffix cells imported with the project.
        Self {
            id,
            tick,
            start: seq,
            seq,
            regular,
            lost: read(id, HISTORY, key("lost")),
            prefix: read(id, HISTORY, key("extraFrom")),
            end: read(id, HISTORY, key("extraTo")),
            ticks: rows(id, HISTORY, key("tick")),
            kinds: rows(id, HISTORY, key("kind")),
            parts: rows(id, HISTORY, key("part")),
            bonds: rows(id, HISTORY, key("bond")),
            points: rows(id, HISTORY, key("point")),
            causes: rows(id, HISTORY, key("cause")),
            materials: rows(id, HISTORY, key("material")),
            inputs: rows(id, HISTORY, key("input")),
            applied: rows(id, HISTORY, key("applied")),
        }
    }
    pub fn count_this_tick(&self) -> usize {
        let n = (self.regular as usize).min(H);
        (0..n)
            .take_while(|offset| self.ticks[(self.regular as usize - 1 - offset) % H] == self.tick)
            .count()
    }
    pub fn push(&mut self, event: Event) {
        let k = self.regular as usize % H;
        self.regular += 1;
        self.seq = self.seq.checked_add(1).expect("event sequence exhausted");
        self.lost = self
            .lost
            .max(self.seq.saturating_sub(H as u32 + self.gap()));
        self.ticks[k] = self.tick;
        self.kinds[k] = event.kind;
        self.parts[k] = event.part;
        self.bonds[k] = event.bond;
        self.points[k] = event.point;
        self.causes[k] = event.cause;
        self.materials[k] = event.material;
        self.inputs[k] = event.input;
        self.applied[k] = event.applied;
    }

    // Contacts beyond the ordinary ring form one contiguous appendix.
    // Its inclusive interval is (prefix,end]. Older appendices expire only
    // when replaced, or when H later regular events are available.
    fn gap(&self) -> u32 {
        if self.seq - self.end < H as u32 {
            self.end - self.prefix
        } else {
            0
        }
    }
    pub fn extend(&mut self, tail: &Tail) -> u32 {
        if tail.count == 0 {
            return 0;
        }
        self.lost = self.lost.max(self.end);
        self.prefix = self.seq;
        self.seq = self
            .seq
            .checked_add(tail.count)
            .expect("event sequence exhausted");
        self.end = self.seq;
        tail.save(self.id);
        tail.count
    }
    pub fn save(&self) {
        if self.start == self.seq {
            return;
        }
        let id = self.id;
        put_u(id, HISTORY, key("sequence"), self.seq);
        put_u(id, HISTORY, key("regular"), self.regular);
        put_u(id, HISTORY, key("lost"), self.lost);
        put_u(id, HISTORY, key("extraFrom"), self.prefix);
        put_u(id, HISTORY, key("extraTo"), self.end);
        put(id, HISTORY, key("tick"), &self.ticks);
        put(id, HISTORY, key("kind"), &self.kinds);
        put(id, HISTORY, key("part"), &self.parts);
        put(id, HISTORY, key("bond"), &self.bonds);
        put(id, HISTORY, key("point"), &self.points);
        put(id, HISTORY, key("cause"), &self.causes);
        put(id, HISTORY, key("material"), &self.materials);
        put(id, HISTORY, key("input"), &self.inputs);
        put(id, HISTORY, key("applied"), &self.applied);
    }
}

// At most 16 starts per member. Reserve command, structural and transition
// slots first. Remaining starts use a compact, common-tick contact appendix.
// Contact rows have no bond, applied dose or cosmetic flag.
pub(super) const T: usize = B + 4 * N + 64 + rank::KEEP * N - H;
pub(super) const TAIL: u32 = key("ContactTail");
pub struct Tail {
    tick: u32,
    count: u32,
    part: [u32; T],
    cause: [u32; T],
    material: [u32; T],
    input: [f32; T],
    x: [f32; T],
    y: [f32; T],
    z: [f32; T],
}
impl Tail {
    pub fn new(tick: u32) -> Self {
        Self {
            tick,
            count: 0,
            part: [0; T],
            cause: [0; T],
            material: [0; T],
            input: [0.; T],
            x: [0.; T],
            y: [0.; T],
            z: [0.; T],
        }
    }
    fn save(&self, id: u32) {
        put_u(id, TAIL, key("tick"), self.tick);
        put(id, TAIL, key("part"), &self.part);
        put(id, TAIL, key("cause"), &self.cause);
        put(id, TAIL, key("material"), &self.material);
        put(id, TAIL, key("input"), &self.input);
        put(id, TAIL, key("x"), &self.x);
        put(id, TAIL, key("y"), &self.y);
        put(id, TAIL, key("z"), &self.z);
    }
    pub fn push(&mut self, e: Event) {
        let i = self.count as usize;
        self.count += 1;
        self.part[i] = e.part;
        self.cause[i] = e.cause;
        self.material[i] = e.material;
        self.input[i] = e.input;
        self.x[i] = e.point[0];
        self.y[i] = e.point[1];
        self.z[i] = e.point[2];
    }
}
#[inline(never)]
pub fn query(id: u32) {
    let seq = number(key("sequence"));
    let log = pages::Cursor::new(id);
    let read = log.single(seq);
    let (tick, event) = read.unwrap_or_default();
    bit(key("available"), read.is_some());
    result(
        key("id"),
        if read.is_some() { event_id(id, seq) } else { 0 },
    );
    result(key("sequence"), seq);
    result(key("tick"), tick);
    bit(key("cosmetic"), matches!(event.kind, BURST | ENTER));
    result(key("kind"), event.kind);
    result(key("part"), event.part);
    result(key("bond"), event.bond);
    result(key("cause"), event.cause);
    result(key("material"), event.material);
    result(key("input"), event.input);
    result(key("applied"), event.applied);
    result(key("point"), event.point);
}

// The script quota is 64 calls per tick. Return 32 parallel records per
// call. A full assembly including overflow drains in at most 25 reads.
#[inline(never)]
pub fn page(id: u32) {
    let after = number(key("after"));
    let log = pages::Cursor::new(id);
    let base = after.max(log.lost);
    let count = log.seq.saturating_sub(base).min(32);
    result(key("oldest"), if log.seq == 0 { 0 } else { log.lost + 1 });
    result(key("through"), log.seq);
    result(key("missed"), log.lost.saturating_sub(after));
    bit(key("ahead"), after > log.seq);
    result(key("count"), count);
    let (ticks, items) = log.batch(base, count as usize);
    let mut sequence = [0; 32];
    let mut ids = [0; 32];
    for j in 0..count as usize {
        let seq = base + j as u32 + 1;
        sequence[j] = seq;
        ids[j] = event_id(id, seq);
    }
    result(key("sequence"), sequence);
    result(key("id"), ids);
    result(key("tick"), ticks);
    result(
        key("cosmetic"),
        items.map(|e| matches!(e.kind, BURST | ENTER) as u32),
    );
    result(key("kind"), items.map(|e| e.kind));
    result(key("part"), items.map(|e| e.part));
    result(key("bond"), items.map(|e| e.bond));
    result(key("cause"), items.map(|e| e.cause));
    result(key("material"), items.map(|e| e.material));
    result(key("input"), items.map(|e| e.input));
    result(key("applied"), items.map(|e| e.applied));
    result(key("point"), items.map(|e| e.point));
}
