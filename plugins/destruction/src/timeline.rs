//! Dynamically sized scheduled delayed & multi-tick damage fields (`ScheduledComponent`).
//! Keeps fixed selections and stable request-ID execution order with no fixed 4-slot ceiling.

use crate::damage::{self, Selection};
use crate::graph::{BitSet, Graph};
use crate::schema::ScheduledComponent;
use crate::sim::CollectionRuntime;
use crate::{NO_MATCH, RANGE, Reply};
use serde_json::{Value, json};

pub const DONE: u32 = 1;
pub const CANCELLED: u32 = 2;
pub const RESTORED: u32 = 3;
pub const EXHAUSTED: u32 = 4;
pub const FAILED: u32 = 5;

/// Number of completed/inactive field slots retained before reusing the oldest inactive slot.
/// Active slots grow without bound beyond this threshold.
const INACTIVE_RETAIN_FLOOR: usize = 64;

fn slot_active(q: &ScheduledComponent, i: usize) -> bool {
    q.active.has(i)
}

fn find_slot(q: &ScheduledComponent, request: u32) -> Option<usize> {
    if request == 0 {
        return None;
    }
    q.request.iter().position(|&x| x == request)
}

fn read_selection(q: &ScheduledComponent, i: usize) -> Selection {
    Selection {
        bits: q.affected.get(i).cloned().unwrap_or_default(),
        weights: q.weights.get(i).cloned().unwrap_or_default(),
    }
}

fn write_selection(q: &mut ScheduledComponent, i: usize, selection: &Selection) {
    if i >= q.slot_count() {
        q.resize_slots(i + 1);
    } else {
        q.normalize();
    }
    q.affected[i] = selection.bits.clone();
    q.weights[i] = selection.weights.clone();
}

fn finish_slot(q: &mut ScheduledComponent, i: usize, reason: u32, code: u32, tick: u32) {
    q.active.remove(i);
    if i < q.reason.len() {
        q.reason[i] = reason;
        q.code[i] = code;
        q.last[i] = tick;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn enqueue(
    rt: &mut CollectionRuntime,
    request_id: u32,
    tick: u32,
    pick: &Selection,
    amount: f32,
    mode: u32,
    cause: u32,
    delay: u32,
    duration: u32,
) -> Reply {
    let Some(start) = tick.checked_add(delay) else {
        return Reply::fail(RANGE);
    };
    let Some(end) = start.checked_add(duration.saturating_sub(1)) else {
        return Reply::fail(RANGE);
    };
    rt.scheduled.normalize();
    let count = rt.scheduled.slot_count();
    let i = if count >= INACTIVE_RETAIN_FLOOR {
        if let Some(reuse) = (0..count)
            .filter(|&idx| !slot_active(&rt.scheduled, idx))
            .min_by_key(|&idx| rt.scheduled.request[idx])
        {
            reuse
        } else {
            rt.scheduled.resize_slots(count + 1);
            count
        }
    } else {
        rt.scheduled.resize_slots(count + 1);
        count
    };

    let q = &mut rt.scheduled;
    q.request[i] = request_id;
    q.start[i] = start;
    q.end[i] = end;
    q.amount[i] = amount;
    q.mode[i] = mode;
    q.cause[i] = cause;
    q.code[i] = 0;
    q.reason[i] = 0;
    q.last[i] = 0;
    write_selection(q, i, pick);
    q.active.insert(i);
    Reply::ok(pick.bits.count(), start)
}

pub fn cancel(rt: &mut CollectionRuntime, field_id: u32, tick: u32) -> Reply {
    rt.scheduled.normalize();
    let Some(i) = find_slot(&rt.scheduled, field_id) else {
        return Reply::fail(NO_MATCH);
    };
    if !slot_active(&rt.scheduled, i) {
        return Reply::fail(NO_MATCH);
    }
    let affected = read_selection(&rt.scheduled, i).bits.count();
    finish_slot(&mut rt.scheduled, i, CANCELLED, 0, tick);
    Reply::ok(affected, tick)
}

pub fn query(rt: Option<&CollectionRuntime>, which: u32) -> Value {
    let found = rt.and_then(|r| find_slot(&r.scheduled, which).map(|i| (r, &r.scheduled, i)));
    if let Some((_r, q, i)) = found {
        let pick = read_selection(q, i);
        json!({
            "available": true,
            "active": slot_active(q, i),
            "field": which,
            "start": q.start.get(i).copied().unwrap_or(0),
            "end": q.end.get(i).copied().unwrap_or(0),
            "last": q.last.get(i).copied().unwrap_or(0),
            "code": q.code.get(i).copied().unwrap_or(0),
            "mode": q.mode.get(i).copied().unwrap_or(0),
            "cause": q.cause.get(i).copied().unwrap_or(0),
            "reason": q.reason.get(i).copied().unwrap_or(0),
            "amount": q.amount.get(i).copied().unwrap_or(0.0),
            "affected": pick.bits.to_words_padded(3),
            "weights": pick.weights,
        })
    } else {
        json!({
            "available": false,
            "active": false,
            "field": which,
            "start": 0,
            "end": 0,
            "last": 0,
            "code": 0,
            "mode": 0,
            "cause": 0,
            "reason": 0,
            "amount": 0.0,
            "affected": [0, 0, 0],
            "weights": Vec::<f32>::new(),
        })
    }
}

pub fn schedule(rt: &mut CollectionRuntime, g: &Graph, tick: u32) {
    if rt.scheduled.active.is_empty() {
        return;
    }
    rt.scheduled.normalize();
    let count = rt.scheduled.slot_count();
    let mut active_slots: Vec<usize> = rt
        .scheduled
        .active
        .iter()
        .filter(|&i| i < count)
        .collect();
    // Drop any stale out-of-range active bits.
    if active_slots.len() as u32 != rt.scheduled.active.count() {
        let mut clean = BitSet::new();
        for &i in &active_slots {
            clean.insert(i);
        }
        rt.scheduled.active = clean;
    }
    active_slots.sort_by_key(|&i| (rt.scheduled.request[i], i));

    for i in active_slots {
        if tick < rt.scheduled.start[i] {
            continue;
        }
        if tick > rt.scheduled.end[i] {
            finish_slot(&mut rt.scheduled, i, DONE, 0, tick);
            continue;
        }
        let pick = read_selection(&rt.scheduled, i);
        let amount = rt.scheduled.amount[i];
        let mode = rt.scheduled.mode[i];
        let cause = rt.scheduled.cause[i];
        let end = rt.scheduled.end[i];
        let response = damage::pulse(rt, g, &pick, amount, mode, cause, tick);
        rt.scheduled.last[i] = tick;
        match response.code {
            0 => {
                if tick == end {
                    finish_slot(&mut rt.scheduled, i, DONE, 0, tick);
                }
            }
            NO_MATCH => finish_slot(&mut rt.scheduled, i, EXHAUSTED, NO_MATCH, tick),
            code => {
                finish_slot(&mut rt.scheduled, i, FAILED, code, tick);
                rt.dispatch.status = code;
            }
        }
    }
}

/// Retire only repaired joins from active scheduled fields.
pub fn restore(rt: &mut CollectionRuntime, g: &Graph, group: &BitSet, tick: u32) {
    if rt.scheduled.active.is_empty() {
        return;
    }
    rt.scheduled.normalize();
    let count = rt.scheduled.slot_count();
    let active_slots: Vec<usize> = rt
        .scheduled
        .active
        .iter()
        .filter(|&i| i < count)
        .collect();
    for i in active_slots {
        let mut pick = read_selection(&rt.scheduled, i);
        for k in 0..g.b {
            if g.edge[k].intersects(group) {
                pick.bits.mark(k, false);
                if k < pick.weights.len() {
                    pick.weights[k] = 0.0;
                }
            }
        }
        write_selection(&mut rt.scheduled, i, &pick);
        if pick.bits.is_empty() {
            finish_slot(&mut rt.scheduled, i, RESTORED, 0, tick);
        }
    }
}
