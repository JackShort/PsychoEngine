//! Scheduled delayed & multi-tick damage fields (`ScheduledComponent`).
//! Keeps fixed selections and stable request-ID execution order across slot reuse.

use crate::damage::{self, Selection};
use crate::graph::{Graph, low};
use crate::schema::ScheduledComponent;
use crate::sets::{Flags, PartSet, Size};
use crate::sim::CollectionRuntime;
use crate::{BUSY, NO_MATCH, RANGE, Reply, S};
use serde_json::{Value, json};

pub const DONE: u32 = 1;
pub const CANCELLED: u32 = 2;
pub const RESTORED: u32 = 3;
pub const EXHAUSTED: u32 = 4;
pub const FAILED: u32 = 5;

fn slot_active(q: &ScheduledComponent, i: usize) -> bool {
    (q.active & low(S as u32) & (1u32 << i)) != 0
}

fn find_slot(q: &ScheduledComponent, request: u32) -> Option<usize> {
    if request == 0 {
        return None;
    }
    q.request.iter().take(S).position(|&x| x == request)
}

/// Words of bond flags and rows of weights for one field.
fn strides(q: &ScheduledComponent) -> [usize; 2] {
    [q.affected.len() / S, q.weights.len() / S]
}

fn read_selection(q: &ScheduledComponent, i: usize) -> Selection {
    let [words, rows] = strides(q);
    Selection {
        bits: Flags::from_words(&q.affected[i * words..(i + 1) * words]),
        weights: q.weights[i * rows..(i + 1) * rows].to_vec(),
    }
}

fn write_selection(q: &mut ScheduledComponent, i: usize, selection: &Selection) {
    let [words, rows] = strides(q);
    q.affected[i * words..(i + 1) * words].copy_from_slice(selection.bits.words());
    q.weights[i * rows..(i + 1) * rows].copy_from_slice(&selection.weights);
}

fn finish_slot(q: &mut ScheduledComponent, i: usize, reason: u32, code: u32, tick: u32) {
    q.active &= !(1u32 << i);
    q.reason[i] = reason;
    q.code[i] = code;
    q.last[i] = tick;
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
    rt.scheduled.active &= low(S as u32);
    let Some(i) = (0..S)
        .filter(|&i| !slot_active(&rt.scheduled, i))
        .min_by_key(|&i| rt.scheduled.request[i])
    else {
        return Reply::fail(BUSY);
    };
    let Some(start) = tick.checked_add(delay) else {
        return Reply::fail(RANGE);
    };
    let Some(end) = start.checked_add(duration.saturating_sub(1)) else {
        return Reply::fail(RANGE);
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
    q.active |= 1u32 << i;
    Reply::ok(pick.bits.count(), start)
}

pub fn cancel(rt: &mut CollectionRuntime, field_id: u32, tick: u32) -> Reply {
    rt.scheduled.active &= low(S as u32);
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
    let found = rt.and_then(|r| find_slot(&r.scheduled, which).map(|i| (&r.scheduled, i)));
    if let Some((q, i)) = found {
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
            "affected": pick.bits,
            "weights": pick.weights,
        })
    } else {
        let rows = rt
            .map_or(Size::SMALL, |rt| Size::of(&rt.collection))
            .bond_rows();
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
            "affected": Flags::sized(rows),
            "weights": vec![0.0f32; rows],
        })
    }
}

pub fn schedule(rt: &mut CollectionRuntime, g: &Graph, tick: u32) {
    rt.scheduled.active &= low(S as u32);
    if rt.scheduled.active == 0 {
        return;
    }
    let mut left = rt.scheduled.active;
    while left != 0 {
        let i = (0..S)
            .filter(|&j| (left & (1u32 << j)) != 0)
            .min_by_key(|&j| rt.scheduled.request[j])
            .unwrap();
        left &= !(1u32 << i);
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
pub fn restore(rt: &mut CollectionRuntime, g: &Graph, group: &PartSet, tick: u32) {
    rt.scheduled.active &= low(S as u32);
    if rt.scheduled.active == 0 {
        return;
    }
    for i in 0..S {
        if !slot_active(&rt.scheduled, i) {
            continue;
        }
        let mut pick = read_selection(&rt.scheduled, i);
        for k in 0..g.b {
            if g.touches(k, group) {
                pick.bits.mark(k, false);
                pick.weights[k] = 0.0;
            }
        }
        write_selection(&mut rt.scheduled, i, &pick);
        if pick.bits.count() == 0 {
            finish_slot(&mut rt.scheduled, i, RESTORED, 0, tick);
        }
    }
}
