//! Read-only world observation queries stamped with committed simulation state.
//! Implements exact Psychoscript parity for `trace`, `inspect`, `page`, `density`,
//! and `events` (and delegates `controller`, `queue`, `planner`, `surfaceInfo`, `edge`,
//! `flowCell`, `crossing`, `population`, `pedestrians` to their owning modules).

use crate::math::{ZERO, add, length, mul, row, sub, unit};
use crate::schema::{
    STATUS_ARRIVED, STATUS_CLOSED, STATUS_INVALIDATED, STATUS_OCCUPIED, STATUS_OVERSIZE,
    STATUS_PLANNING, STATUS_QUEUED, STATUS_UNAVAILABLE, STATUS_UNREACHABLE, STATUS_YIELDING,
};
use crate::sim::{CrowdEvent, CrowdsState};
use serde_json::{Value, json};

#[inline]
fn is_waiting(s: u32) -> bool {
    matches!(
        s,
        STATUS_PLANNING
            | STATUS_INVALIDATED
            | STATUS_QUEUED
            | STATUS_YIELDING
            | STATUS_CLOSED
            | STATUS_UNAVAILABLE
    )
}

pub fn trace(state: &CrowdsState, id: usize) -> Value {
    let m = state.members.get(id).cloned().unwrap_or_default();
    let b = m.booking;
    json!({
        "id": if m.actor_key != 0 { id as u32 } else { 0u32 },
        "generation": m.generation,
        "group": m.group,
        "slot": m.slot,
        "status": m.status,
        "since": m.since,
        "position": m.pos,
        "velocity": m.velocity,
        "wish": m.wish,
        "requested": m.request,
        "accepted": m.accepted,
        "facing": m.facing,
        "phase": m.phase,
        "target": m.target,
        "correction": m.correction,
        "error": m.error,
        "remaining": m.remaining,
        "neighbours": m.near,
        "truncated": m.lost,
        "conflicts": m.conflicts,
        "blockedBy": m.hit,
        "progress": m.progress,
        "reversals": m.reversals,
        "stalled": m.stall,
        "crossed": m.crossed,
        "lane": m.lane,
        "columns": m.columns,
        "tier": m.tier,
        "age": m.age,
        "field": m.field,
        "cell": m.cell,
        "next": m.next,
        "order": m.order,
        "point": b.point,
        "rank": b.rank,
        "seat": b.seat,
        "token": b.token,
        "expiry": b.expiry,
        "occupied": b.occupied != 0,
        "tick": state.tick,
    })
}

pub fn page(state: &CrowdsState, first: usize) -> Value {
    let mut ids = [0u32; 32];
    let mut points = [ZERO; 32];
    let mut motions = [[0.0f32; 4]; 32];
    let mut poses = [[0.0f32; 4]; 32];
    let mut detail = [[0.0f32; 4]; 32];
    let mut services = [[0.0f32; 4]; 32];
    for j in 0..32 {
        let idx = first + j;
        if idx == 0 || idx >= state.members.len() {
            break;
        }
        let m = &state.members[idx];
        if m.actor_key == 0 {
            continue;
        }
        ids[j] = idx as u32;
        points[j] = m.pos;
        motions[j] = row(m.velocity, m.status as f32);
        poses[j] = row(m.facing, m.phase);
        detail[j] = [m.slot as f32, m.columns as f32, m.crossed as f32, m.error];
        let b = m.booking;
        services[j] = [
            b.point as f32,
            b.rank as f32,
            b.seat as f32,
            b.occupied as f32,
        ];
    }
    json!({
        "ids": ids,
        "positions": points,
        "motions": motions,
        "poses": poses,
        "detail": detail,
        "services": services,
        "tick": state.tick,
    })
}

pub fn density(
    state: &CrowdsState,
    center: [f32; 3],
    radii: [f32; 3],
    volume: bool,
    group: u32,
) -> Value {
    let mut count = 0u32;
    let mut wait = 0u32;
    let mut age = 0u32;
    let mut velocity = ZERO;
    let mut speed = 0.0f32;
    for &id in &state.ids {
        let m = &state.members[id as usize];
        if m.enabled == 0 || (group != 0 && m.group != group) {
            continue;
        }
        let d = sub(m.pos, center);
        if d[0].abs() > radii[0] || d[1].abs() > radii[1] || d[2].abs() > radii[2] {
            continue;
        }
        count += 1;
        velocity = add(velocity, m.velocity);
        speed += length(m.velocity);
        if is_waiting(m.status) {
            wait += 1;
            age = age.max(state.tick.saturating_sub(m.since));
        }
    }
    let scale = 1.0 / count.max(1) as f32;
    let area = (4.0 * radii[0] * radii[2] * if volume { 2.0 * radii[1] } else { 1.0 }).max(1e-6);
    json!({
        "count": count,
        "density": count as f32 / area,
        "velocity": mul(velocity, scale),
        "speed": speed * scale,
        "waiting": wait,
        "age": age,
    })
}

pub fn group(state: &CrowdsState, gi: usize) -> Value {
    let g = state.groups.get(gi).copied().unwrap_or_default();
    let mut total = 0u32;
    let mut states = [0u32; 20];
    let mut center = ZERO;
    let mut heading = ZERO;
    let mut spread = 0.0f32;
    let mut error = 0.0f32;
    let mut earliest = f32::MAX;
    let mut latest = 0.0f32;
    let mut age = 0u32;
    let mut wait = 0u32;
    let mut blocker = 0u32;
    let mut columns = g.columns;
    let mut restored = 0u32;
    let mut neighbours = 0u32;
    let mut conflicts = 0u32;
    let mut lost = 0u32;

    for &id in &state.ids {
        let m = &state.members[id as usize];
        if m.group as usize != gi || m.enabled == 0 {
            continue;
        }
        total += 1;
        if (m.status as usize) < states.len() {
            states[m.status as usize] += 1;
        }
        center = add(center, m.pos);
        heading = add(heading, m.facing);
        let eta = m.remaining / g.limits[0].max(0.001);
        earliest = earliest.min(eta);
        latest = latest.max(eta);
        error += m.error;
        if is_waiting(m.status) {
            wait += 1;
        }
        if blocker == 0 && m.status != STATUS_ARRIVED && m.status != STATUS_OCCUPIED {
            blocker = id;
        }
        if m.columns != 0 {
            columns = columns.min(m.columns);
        }
        if m.crossed != 0 && m.columns == g.columns {
            restored += 1;
        }
        age = age.max(m.age);
        neighbours += m.near.iter().filter(|&&x| x != 0).count() as u32;
        conflicts += m.conflicts;
        lost += m.lost;
    }

    let inv = 1.0 / total.max(1) as f32;
    center = mul(center, inv);
    for &id in &state.ids {
        let m = &state.members[id as usize];
        if m.group as usize == gi && m.enabled != 0 {
            spread = spread.max(length(sub(m.pos, center)));
        }
    }
    let arrived = states[STATUS_ARRIVED as usize] + states[STATUS_OCCUPIED as usize];
    let denied = states[STATUS_UNREACHABLE as usize] + states[STATUS_OVERSIZE as usize];
    let eligible = if g.policy == 1 {
        total.saturating_sub(denied)
    } else {
        total
    };
    let met = if g.policy == 2 {
        g.leader != 0
            && (g.leader as usize) < state.members.len()
            && state.members[g.leader as usize].status == STATUS_ARRIVED
    } else {
        arrived as f32 >= g.quorum * eligible as f32
    };

    json!({
        "tick": state.tick,
        "members": total,
        "arrived": arrived,
        "waiting": wait,
        "unreachable": denied,
        "states": states,
        "crossings": g.crossings,
        "columns": columns,
        "restored": restored,
        "blocking": blocker,
        "center": center,
        "heading": unit(heading),
        "spread": spread,
        "meanError": error * inv,
        "cohesion": length(heading) * inv,
        "eta": [earliest.min(latest), latest],
        "done": met && eligible > 0,
        "reassigned": g.reassigned,
        "vacant": g.vacant,
        "leader": g.leader,
        "order": g.order,
        "field": g.field,
        "neighbours": neighbours,
        "checks": g.checks,
        "truncated": lost,
        "conflicts": conflicts,
        "updates": g.updates,
        "oldest": age,
        "overlap": g.overlap,
        "overlapTicks": g.overlap_ticks,
        "spacing": g.soft,
        "events": state.sequence,
    })
}

pub fn events(state: &CrowdsState, after: u32) -> Value {
    let ring_len = state.events.len().max(1);
    let next = after.saturating_add(1);
    let earliest = state
        .sequence
        .saturating_sub(ring_len as u32 - 1)
        .max(1);
    let item = if next > state.sequence || state.sequence == 0 {
        CrowdEvent::default()
    } else {
        state.events[((next.max(earliest) - 1) as usize) % ring_len]
    };
    json!({
        "sequence": item.sequence,
        "tick": item.tick,
        "id": item.id,
        "generation": item.generation,
        "kind": item.kind,
        "source": item.source,
        "value": item.value,
        "latest": state.sequence,
        "lost": earliest.saturating_sub(next),
    })
}
