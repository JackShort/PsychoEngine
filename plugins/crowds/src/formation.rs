//! Stable formation slot identities, custom role-aware slot assignment, and narrow-gate
//! approach, passage, and regroup lane scheduling.

use crate::math::{
    V, ZERO, add, cos_f32, dot, length, local, mul, noise, side, sin_f32, smooth, sqrt_f32, sub,
    unit,
};
use crate::schema::{
    STATUS_APPROACH, STATUS_CLOSED, STATUS_MOVING, STATUS_OVERSIZE, STATUS_PASSAGE,
    STATUS_REGROUP, STATUS_YIELDING,
};
use crate::sim::{Ack, CrowdsState, Gate, Group, Offset};

fn delta(g: &Group, slot: u32, offsets: &[Offset], gi: u32) -> V {
    let k = slot.saturating_sub(1);
    let c = g.columns.max(1);
    let n = g.count.max(1) as f32;
    let span = (c - 1) as f32 * 0.5;
    let [dx, dz] = g.spacing;
    let local_offset = match g.shape {
        0 => ZERO,
        1..=3 => [((k % c) as f32 - span) * dx, 0.0, -((k / c) as f32) * dz],
        4 | 5 => {
            let angle = if g.shape == 4 {
                k as f32 * core::f32::consts::TAU / n
            } else {
                g.arc * (k as f32 / (n - 1.0).max(1.0) - 0.5)
            };
            [sin_f32(angle) * g.radius, 0.0, cos_f32(angle) * g.radius]
        }
        6 => {
            let d = ((k + 1) / 2) as f32;
            [if k % 2 == 0 { d * dx } else { -d * dx }, 0.0, -d * dz]
        }
        7 => {
            // Seeded sunflower disc rotated as a whole so central clearances survive rerolls.
            let angle = k as f32 * 2.399_963_1 + noise(g.seed) * core::f32::consts::TAU;
            let d = sqrt_f32(k as f32 / n) * g.radius;
            [sin_f32(angle) * d, 0.0, cos_f32(angle) * d]
        }
        _ => offsets
            .iter()
            .find(|x| x.group == gi && x.slot == slot)
            .map_or(ZERO, |x| x.point),
    };
    local(local_offset, g.heading)
}

/// Set or overwrite a page of custom local XYZ formation offsets and optional roles.
pub fn set_offsets(
    state: &mut CrowdsState,
    gi: usize,
    first: usize,
    count: usize,
    points: &[V],
    roles: &[u32],
) -> Ack {
    if gi == 0 || gi > state.max_groups {
        return Err((4, gi as u32));
    }
    if first == 0
        || count == 0
        || first.saturating_add(count) > state.max_members.saturating_add(1)
    {
        return Err((6, state.max_members as u32));
    }
    if points.len() < count {
        return Err((4, count as u32));
    }
    state.ensure_group(gi);
    let min_sep = (2.0 * state.groups[gi].largest).max(0.001);
    let mut found: Vec<Option<usize>> = vec![None; count];
    let mut added = 0usize;
    for j in 0..count {
        for k in 0..j {
            if length(sub(points[k], points[j])) < min_sep {
                return Err((8, (first + j) as u32));
            }
        }
        for (index, x) in state.offsets.iter().enumerate() {
            if x.group != gi as u32 {
                continue;
            }
            let slot = x.slot as usize;
            if slot == first + j {
                found[j] = Some(index);
            }
            if (slot < first || slot >= first + count) && length(sub(points[j], x.point)) < min_sep
            {
                return Err((8, (first + j) as u32));
            }
        }
        if found[j].is_none() {
            added += 1;
        }
    }
    let max_offsets = state.max_members.saturating_mul(2);
    if state.offsets.len() + added > max_offsets {
        return Err((6, max_offsets.min(u32::MAX as usize) as u32));
    }
    for j in 0..count {
        let off = Offset {
            group: gi as u32,
            slot: (first + j) as u32,
            point: points[j],
            role: roles.get(j).copied().unwrap_or(0),
        };
        if let Some(idx) = found[j] {
            state.offsets[idx] = off;
        } else {
            state.offsets.push(off);
        }
    }
    Ok(count as u32)
}

fn assign(state: &mut CrowdsState, gi: usize) -> Ack {
    let g = state.groups[gi];
    let max_slot = state
        .offsets
        .iter()
        .filter(|row| row.group == gi as u32)
        .map(|row| row.slot as usize)
        .max()
        .unwrap_or(0)
        .min(state.max_members);
    let seat_cap = max_slot + 1;
    let mut seats = vec![ZERO; seat_cap];
    let mut roles = vec![0u32; seat_cap];
    let mut used = vec![false; seat_cap];
    let mut count = 0usize;
    for row in &state.offsets {
        if row.group == gi as u32 {
            let j = row.slot as usize;
            if j > 0 && j < seat_cap {
                roles[j] = row.role;
                seats[j] = add(g.goal, local(row.point, g.heading));
                used[j] = true;
                count = count.max(j);
            }
        }
    }
    if count < g.count as usize {
        return Err((9, count as u32));
    }
    let available = used.iter().filter(|&&x| x).count() as u32;
    if available < g.count {
        return Err((9, available));
    }
    let mut choices = vec![0u32; state.members.len()];
    let mut changed = 0u32;
    for &id in &state.ids {
        let m = &state.members[id as usize];
        if m.group != gi as u32 || m.enabled == 0 {
            continue;
        }
        let mut best = f32::MAX;
        let mut chosen = 0usize;
        let mut visited = 0usize;
        let start = m.slot.saturating_sub(1) as usize;
        for k in 0..count {
            let j = (start + k) % count + 1;
            if !used[j] {
                continue;
            }
            let mut cost = length(sub(m.pos, seats[j]));
            if j != m.slot as usize {
                cost += g.switch_cost;
            }
            if roles[j] != 0 && roles[j] != m.role {
                cost += 50_000.0;
            }
            if cost < best {
                best = cost;
                chosen = j;
            }
            visited += 1;
            if visited >= 16 {
                break;
            }
        }
        if chosen == 0 {
            return Err((9, id));
        }
        used[chosen] = false;
        choices[id as usize] = chosen as u32;
        if m.slot as usize != chosen {
            changed += 1;
        }
    }
    let vacancy = available - g.count;
    for &id in &state.ids {
        let j = choices[id as usize];
        if j != 0 {
            let m = &mut state.members[id as usize];
            if m.slot != j {
                m.slot = j;
            }
        }
    }
    state.groups[gi].vacant = vacancy;
    state.groups[gi].reassigned = changed;
    Ok(changed)
}

#[allow(clippy::too_many_arguments)]
pub fn edit_formation(
    state: &mut CrowdsState,
    gi: usize,
    shape: u32,
    columns: u32,
    spacing: [f32; 2],
    facing: [f32; 2],
    radius: f32,
    arc: f32,
    leader: u32,
    policy: u32,
    quorum: f32,
    adaptive: bool,
    switch_cost: f32,
) -> Ack {
    if gi == 0 || gi > state.max_groups {
        return Err((4, gi as u32));
    }
    state.ensure_group(gi);
    let dir = unit([facing[0], 0.0, facing[1]]);
    if length(dir) < 0.99 {
        return Err((4, gi as u32));
    }
    let mut g = state.groups[gi];
    g.shape = shape;
    g.heading = dir;
    g.spacing = spacing;
    g.leader = leader;
    g.radius = radius;
    g.arc = arc;
    g.policy = policy;
    g.quorum = quorum;
    g.adaptive = u32::from(adaptive);
    g.switch_cost = switch_cost;
    g.changed = state.tick;
    g.columns = match g.shape {
        2 => g.count.max(1),
        3 => 1,
        _ => columns.max(1),
    };
    let min_sep = 2.0 * g.largest;
    if (1..=3).contains(&g.shape)
        && ((g.columns > 1 && g.spacing[0] < min_sep)
            || (g.count > g.columns && g.spacing[1] < min_sep))
    {
        return Err((8, g.columns));
    }
    let old = state.groups[gi];
    state.groups[gi] = g;
    if g.shape == 8 || g.shape == 9 {
        if let Err(e) = assign(state, gi) {
            state.groups[gi] = old;
            return Err(e);
        }
    }
    state.recensus();
    Ok(g.columns)
}

#[allow(clippy::too_many_arguments)]
pub fn edit_gate(
    state: &mut CrowdsState,
    gi: usize,
    id: u32,
    center: V,
    width: f32,
    thickness: f32,
    approach: f32,
    clearance: f32,
    pitch: f32,
    open: bool,
    enabled: bool,
) -> Ack {
    if gi == 0 || gi > state.max_groups {
        return Err((4, gi as u32));
    }
    state.ensure_group(gi);
    let g = &mut state.groups[gi];
    g.gate = Gate {
        id: if enabled { id } else { 0 },
        center,
        width,
        thickness,
        approach,
        clearance,
        pitch,
        open: u32::from(open),
        columns: 1,
    };
    state.recensus();
    Ok(state.groups[gi].gate.columns)
}

pub fn destination(state: &CrowdsState, id: usize) -> V {
    let m = &state.members[id];
    let g = &state.groups[m.group as usize];
    if m.personal != 0 {
        return m.goal;
    }
    add(g.goal, delta(g, m.slot, &state.offsets, m.group))
}

/// Derive one predecessor per gate lane when roster, gate, or order changes.
/// Central columns alternate lanes across successive rows.
pub fn schedule(state: &mut CrowdsState) {
    let mut sorted: Vec<((u32, u32, u32, u32), u32)> = Vec::with_capacity(state.ids.len());
    for &id in &state.ids {
        let m = &mut state.members[id as usize];
        let g = &state.groups[m.group as usize];
        let gate = g.gate;
        m.ahead = 0;
        m.lane = 0;
        if g.active == 0
            || gate.id == 0
            || gate.columns == 0
            || m.enabled == 0
            || m.personal != 0
            || 2.0 * (m.radius + gate.clearance) > gate.width
        {
            continue;
        }
        let c = g.columns.max(1);
        let index = m.slot.saturating_sub(1);
        let row = index / c;
        let col = index % c;
        let scaled = (2 * col + 1) * gate.columns;
        let mut lane = scaled / (2 * c) + 1;
        if scaled % (2 * c) == 0 && row % 2 == 0 {
            lane -= 1;
        }
        let distance = (2 * col + 1).abs_diff(c);
        m.lane = lane;
        sorted.push(((m.group, lane, row, distance), id));
    }
    sorted.sort_unstable();
    let mut last = 0usize;
    for &(_, id) in &sorted {
        if last != 0
            && state.members[last].group == state.members[id as usize].group
            && state.members[last].lane == state.members[id as usize].lane
        {
            state.members[id as usize].ahead = last as u32;
        }
        last = id as usize;
    }
}

pub fn aim(state: &mut CrowdsState, id: usize, dest: V) -> (V, u32) {
    let gi = state.members[id].group as usize;
    let g = state.groups[gi];
    let gate = g.gate;
    let heading = g.heading;
    if gate.id == 0 {
        return (dest, STATUS_MOVING);
    }
    let m_pos = state.members[id].pos;
    let m_radius = state.members[id].radius;
    let m_lane = state.members[id].lane;
    let m_ahead = state.members[id].ahead;
    let m_crossed = state.members[id].crossed;
    if state.members[id].personal != 0 {
        return (dest, STATUS_MOVING);
    }
    let right = side(heading);
    let offset = sub(m_pos, gate.center);
    let along = dot(heading, offset);
    let x = dot(right, offset);
    if m_lane == 0 || gate.columns == 0 {
        // Under split policy, an outside oversized file clears the approach laterally.
        let half_width = 0.5 * g.columns.saturating_sub(1) as f32 * g.spacing[0];
        if g.policy == 1 && x.abs() + 0.05 >= half_width && along < -gate.thickness {
            let bay = (half_width + m_radius + g.largest + g.spacing[0] * 0.5)
                .max(gate.width * 0.5 + m_radius);
            let shift = if x < 0.0 { -1.0 } else { 1.0 } * (bay - x.abs()).max(0.0);
            return (add(m_pos, mul(right, shift)), STATUS_OVERSIZE);
        }
        return (m_pos, STATUS_OVERSIZE);
    }
    let half = gate.thickness * 0.5 + g.largest + gate.clearance;
    let stage = half + gate.approach;
    let clearance = half + 0.2;
    let fully_out = along >= clearance;
    let mut hit = 0u32;
    let mut status = STATUS_MOVING;
    let mut target = dest;
    let mut columns = g.columns;
    let mut crossed = false;
    if along < stage {
        let lateral = dot(sub(dest, gate.center), right);
        let lane_x = gate.width * ((m_lane as f32 - 0.5) / gate.columns as f32 - 0.5);
        let pitch = gate.pitch.max(2.0 * (g.largest + gate.clearance));
        let desired = dot(sub(dest, gate.center), heading);
        let travel = (g.limits[0] * 0.9).clamp(0.65, 2.5);
        let mut look = (along + travel).min(desired);
        if !fully_out {
            if m_ahead != 0 {
                let ahead_pos = state.members[m_ahead as usize].pos;
                let front = dot(sub(ahead_pos, gate.center), heading);
                if front < clearance + pitch && front - pitch < look {
                    look = look.min((front - pitch).max(along));
                    if look - along < 0.07 {
                        hit = m_ahead;
                        status = STATUS_YIELDING;
                    }
                }
            }
            if gate.open == 0 && along < -half {
                look = look.min((-half - 0.24).max(along));
                status = STATUS_CLOSED;
            }
            if g.adaptive == 0 && g.columns > gate.columns && along < -half {
                look = look.min((-half - 0.24).max(along));
                status = STATUS_CLOSED;
            }
            let tolerance =
                ((gate.width / gate.columns as f32) * 0.5 - m_radius).max(0.03) * 0.85;
            if along < -half && (x - lane_x).abs() > tolerance {
                look = look.min((-half - 0.2).max(along));
            }
            if status == STATUS_MOVING {
                status = if along < -clearance {
                    STATUS_APPROACH
                } else {
                    STATUS_PASSAGE
                };
            }
        } else {
            status = STATUS_REGROUP;
        }
        // Expand from measured rear clearance, never from predicted lead.
        let a = if fully_out {
            smooth((along - clearance + 0.28) / (gate.approach * 0.7))
        } else {
            smooth((-look - clearance - 0.6) / (gate.approach - 0.6).max(0.7))
        };
        let at = lane_x * (1.0 - a) + lateral * a;
        target = add(gate.center, add(mul(heading, look), mul(right, at)));
        target[1] = m_pos[1];
        if along >= -stage && a < 0.995 {
            columns = gate.columns;
        }
    }
    if fully_out && m_crossed == 0 {
        crossed = true;
    }
    let m = &mut state.members[id];
    m.hit = hit;
    m.columns = columns;
    if crossed {
        m.crossed = state.tick;
        let lane = m.lane;
        state.groups[gi].crossings += 1;
        state.emit_event(id, 2, gate.id, lane);
    }
    (target, status)
}
