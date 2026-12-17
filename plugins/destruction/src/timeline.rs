//! Fixed selections, stable order even when a new field reuses an old slot.
use super::*;
use damage::Selection;
const S: usize = 4;
const DONE: u32 = 1;
const CANCELLED: u32 = 2;
const RESTORED: u32 = 3;
const EXHAUSTED: u32 = 4;
const FAILED: u32 = 5;
struct Queue {
    id: u32,
    active: u32,
    request: [u32; S],
    start: [u32; S],
    end: [u32; S],
    mode: [u32; S],
    amount: [f32; S],
    cause: [u32; S],
    reason: [u32; S],
    code: [u32; S],
    last: [u32; S],
    affected: [u32; 3 * S],
    weights: [f32; B * S],
}
impl Queue {
    fn read(id: u32) -> Self {
        Self {
            id,
            active: read(id, FIELD, key("active")) & graph::low(S as u32),
            request: rows(id, FIELD, key("request")),
            start: rows(id, FIELD, key("start")),
            end: rows(id, FIELD, key("end")),
            mode: rows(id, FIELD, key("mode")),
            amount: rows(id, FIELD, key("amount")),
            cause: rows(id, FIELD, key("cause")),
            reason: rows(id, FIELD, key("reason")),
            code: rows(id, FIELD, key("code")),
            last: rows(id, FIELD, key("last")),
            affected: rows(id, FIELD, key("affected")),
            weights: rows(id, FIELD, key("weights")),
        }
    }
    fn save(&self) {
        let id = self.id;
        put_u(id, FIELD, key("active"), self.active);
        put(id, FIELD, key("request"), &self.request);
        put(id, FIELD, key("start"), &self.start);
        put(id, FIELD, key("end"), &self.end);
        put(id, FIELD, key("mode"), &self.mode);
        put(id, FIELD, key("amount"), &self.amount);
        put(id, FIELD, key("cause"), &self.cause);
        put(id, FIELD, key("reason"), &self.reason);
        put(id, FIELD, key("code"), &self.code);
        put(id, FIELD, key("last"), &self.last);
        put(id, FIELD, key("affected"), &self.affected);
        put(id, FIELD, key("weights"), &self.weights);
    }
    fn active(&self, i: usize) -> bool {
        self.active & (1 << i) != 0
    }
    fn find(&self, request: u32) -> Option<usize> {
        self.request
            .iter()
            .position(|x| *x == request && request != 0)
    }
    fn pick(&self, i: usize) -> Selection {
        Selection {
            bits: Flags(core::array::from_fn(|j| self.affected[3 * i + j])),
            weights: core::array::from_fn(|j| self.weights[B * i + j]),
        }
    }
    fn record(&mut self, i: usize, selection: &Selection) {
        self.affected[i * 3..i * 3 + 3].copy_from_slice(&selection.bits.0);
        self.weights[i * B..i * B + B].copy_from_slice(&selection.weights);
    }
    fn finish(&mut self, i: usize, reason: u32, code: u32, tick: u32) {
        self.active &= !(1 << i);
        self.reason[i] = reason;
        self.code[i] = code;
        self.last[i] = tick;
    }
}
pub fn enqueue(
    id: u32,
    tick: u32,
    pick: &Selection,
    amount: f32,
    mode: u32,
    cause: u32,
    delay: u32,
    duration: u32,
) -> Reply {
    let mut q = Queue::read(id);
    let Some(i) = (0..S)
        .filter(|&i| !q.active(i))
        .min_by_key(|&i| q.request[i])
    else {
        return Reply::fail(BUSY);
    };
    let Some(start) = tick.checked_add(delay) else {
        return Reply::fail(RANGE);
    };
    let Some(end) = start.checked_add(duration - 1) else {
        return Reply::fail(RANGE);
    };
    q.request[i] = number(key("request"));
    q.start[i] = start;
    q.end[i] = end;
    q.amount[i] = amount;
    q.mode[i] = mode;
    q.cause[i] = cause;
    q.code[i] = 0;
    q.reason[i] = 0;
    q.last[i] = 0;
    q.record(i, pick);
    q.active |= 1 << i;
    q.save();
    Reply::ok(pick.bits.count(), start)
}
pub fn cancel(id: u32, tick: u32) -> Reply {
    let mut q = Queue::read(id);
    let Some(i) = q.find(number(key("field"))) else {
        return Reply::fail(NO_MATCH);
    };
    if !q.active(i) {
        return Reply::fail(NO_MATCH);
    }
    q.finish(i, CANCELLED, 0, tick);
    q.save();
    Reply::ok(q.pick(i).bits.count(), tick)
}
pub fn query(id: u32) {
    let which = number(key("field"));
    let q = Queue::read(id);
    let pos = q.find(which);
    let i = pos.unwrap_or(0);
    let ok = pos.is_some();
    let pick = q.pick(i);
    bit(key("available"), ok);
    bit(key("active"), ok && q.active(i));
    result(key("field"), which);
    for (name, x) in [
        (key("start"), q.start[i]),
        (key("end"), q.end[i]),
        (key("last"), q.last[i]),
        (key("code"), q.code[i]),
        (key("mode"), q.mode[i]),
        (key("cause"), q.cause[i]),
        (key("reason"), q.reason[i]),
    ] {
        result(name, if ok { x } else { 0 });
    }
    result(key("amount"), if ok { q.amount[i] } else { 0. });
    result(key("affected"), if ok { pick.bits.0 } else { [0u32; 3] });
    result(key("weights"), if ok { pick.weights } else { [0.; B] });
}

pub fn schedule(g: &Graph, tick: u32) {
    let id = g.id;
    if read(id, FIELD, key("active")) == 0 {
        return;
    }
    let mut q = Queue::read(id);
    let mut left = q.active;
    let mut changed = false;
    while left != 0 {
        let i = (0..S)
            .filter(|&j| left & (1 << j) != 0)
            .min_by_key(|&j| q.request[j])
            .unwrap();
        left &= !(1 << i);
        if tick < q.start[i] {
            continue;
        }
        changed = true;
        if tick > q.end[i] {
            q.finish(i, DONE, 0, tick);
            continue;
        }
        let response = damage::pulse(g, &q.pick(i), q.amount[i], q.mode[i], q.cause[i], tick);
        q.last[i] = tick;
        match response.code {
            0 => {
                if tick == q.end[i] {
                    q.finish(i, DONE, 0, tick)
                }
            }
            NO_MATCH => q.finish(i, EXHAUSTED, NO_MATCH, tick),
            code => {
                q.finish(i, FAILED, code, tick);
                put_u(id, STATE, key("status"), code);
            }
        }
    }
    if changed {
        q.save();
    }
}

/// Retire only repaired joins. An active field on a separate wing retains
/// both its original weights and its original end tick.
pub fn restore(g: &Graph, group: u32, tick: u32) {
    if read(g.id, FIELD, key("active")) == 0 {
        return;
    }
    let mut q = Queue::read(g.id);
    for i in 0..S {
        if !q.active(i) {
            continue;
        }
        let mut pick = q.pick(i);
        for k in 0..g.b {
            if g.edge[k] & group != 0 {
                pick.bits.mark(k, false);
                pick.weights[k] = 0.;
            }
        }
        q.record(i, &pick);
        if pick.bits.count() == 0 {
            q.finish(i, RESTORED, 0, tick)
        }
    }
    q.save();
}
