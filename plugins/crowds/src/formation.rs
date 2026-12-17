//! Stable slot identities with independent approach, passage, and regroup targets.
use super::*;
fn delta(g: &Group, slot: u32, slots: &[Offset], gi: u32) -> V {
    let k = slot.saturating_sub(1);
    let c = g.columns.max(1);
    let n = g.count.max(1) as f32;
    let span = (c - 1) as f32 * 0.5;
    let [dx, dz] = g.spacing;
    let local_offset = match g.shape {
        0 => ZERO,
        1..=3 => [((k % c) as f32 - span) * dx, 0., -((k / c) as f32) * dz],
        4 | 5 => {
            let angle = if g.shape == 4 {
                k as f32 * core::f32::consts::TAU / n
            } else {
                g.arc * (k as f32 / (n - 1.).max(1.) - 0.5)
            };
            [sin(angle) * g.radius, 0., cos(angle) * g.radius]
        }
        6 => {
            let d = ((k + 1) / 2) as f32;
            [if k % 2 == 0 { d * dx } else { -d * dx }, 0., -d * dz]
        }
        7 => {
            // Seeded sunflower disc, rotated as a whole so central clearances survive rerolls.
            let angle = k as f32 * 2.3999631 + noise(g.seed) * core::f32::consts::TAU;
            let d = sqrt(k as f32 / n) * g.radius;
            [sin(angle) * d, 0., cos(angle) * d]
        }
        _ => slots
            .iter()
            .find(|x| x.group == gi && x.slot == slot)
            .map_or(ZERO, |x| x.point),
    };
    local(local_offset, g.heading)
}
fn custom(w: &mut World, gi: usize) -> Ack {
    let n = idx("count");
    let first = idx("first");
    let points: [V; 16] = input("points");
    let roles: [u32; 16] = input("roles");
    let mut found = [N; 16];
    let mut new = 0;
    if first + n > N + 1 {
        return Err((6, N as u32));
    }
    let min = (2. * w.group[gi].largest).max(0.001);
    for j in 0..n {
        for k in 0..j {
            if length(sub(points[k], points[j])) < min {
                return Err((8, (first + j) as u32));
            }
        }
        for (index, x) in w.offsets[..w.slots as usize].iter().enumerate() {
            if x.group != gi as u32 {
                continue;
            }
            let slot = x.slot as usize;
            if slot == first + j {
                found[j] = index
            }
            if (slot < first || slot >= first + n) && length(sub(points[j], x.point)) < min {
                return Err((8, (first + j) as u32));
            }
        }
        if found[j] == N {
            new += 1;
        }
    }
    if w.slots + new > N as u32 {
        return Err((6, N as u32));
    }
    for j in 0..n {
        let a = if found[j] != N {
            found[j]
        } else {
            w.slots += 1;
            (w.slots - 1) as usize
        };
        w.offsets[a] = Offset {
            group: gi as u32,
            slot: (first + j) as u32,
            point: points[j],
            role: roles[j],
        };
    }
    Ok(n as u32)
}
fn assign(w: &mut World, gi: usize) -> Ack {
    let g = &w.group[gi];
    let mut seats = [ZERO; N + 1];
    let mut roles = [0; N + 1];
    let mut count = 0;
    for row in &w.offsets[..w.slots as usize] {
        if row.group == gi as u32 {
            let j = row.slot as usize;
            roles[j] = row.role;
            seats[j] = add(g.goal, local(row.point, g.heading));
            count = count.max(j);
        }
    }
    if count < g.count as usize {
        return Err((9, count as u32));
    }
    let mut used = [false; N + 1];
    let mut choices = [0u32; N + 1];
    for row in &w.offsets[..w.slots as usize] {
        if row.group == gi as u32 {
            used[row.slot as usize] = true;
        }
    }
    let available = used.iter().filter(|x| **x).count() as u32;
    if available < g.count {
        return Err((9, available));
    }
    let mut changed = 0;
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.group != gi as u32 || m.enabled == 0 {
            continue;
        }
        let mut best = f32::MAX;
        let mut chosen = 0;
        // A rotating 16-candidate window plus vacant-slot scan bounds total distance tests.
        let mut visited = 0;
        let start = m.slot.saturating_sub(1) as usize;
        for k in 0..count {
            let j = (start + k) % count + 1;
            if !used[j] {
                continue;
            }
            let mut cost = length(sub(m.pos, seats[j]));
            if j != m.slot as usize {
                cost += g.switch_cost
            }
            if roles[j] != 0 && roles[j] != m.role {
                cost += 50000.
            }
            if cost < best {
                best = cost;
                chosen = j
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
            changed += 1
        }
    }
    let vacancy = available - g.count;
    for &id in &w.ids[..w.count as usize] {
        let j = choices[id as usize];
        if j != 0 {
            let m = &mut w.member[id as usize];
            if m.slot != j {
                m.slot = j;
                psy::set(m.actor, key("Member"), key("slot"), &j);
            }
        }
    }
    w.group[gi].vacant = vacancy;
    w.group[gi].reassigned = changed;
    Ok(changed)
}
pub fn edit(w: &mut World, t: u32) -> Ack {
    let gi = idx("group");
    if t == key("offsets") {
        return custom(w, gi);
    }
    if t == key("gate") {
        let g = &mut w.group[gi];
        g.gate = Gate {
            id: if u("enabled") != 0 { u("id") } else { 0 },
            center: v("center"),
            width: f("width"),
            thickness: f("thickness"),
            approach: f("approach"),
            clearance: f("clearance"),
            pitch: f("pitch"),
            open: u("open"),
            columns: 1,
        };
        recensus(w);
        return Ok(w.group[gi].gate.columns);
    }
    let facing: [f32; 2] = input("facing");
    let dir = unit([facing[0], 0., facing[1]]);
    if length(dir) < 0.99 {
        return Err((4, gi as u32));
    }
    let mut g = w.group[gi];
    g.shape = u("shape");
    g.heading = dir;
    g.spacing = input("spacing");
    g.leader = u("leader");
    g.radius = f("radius");
    g.arc = f("arc");
    g.policy = u("policy");
    g.quorum = f("quorum");
    g.adaptive = u("adaptive");
    g.switch_cost = f("switchCost");
    g.changed = w.tick;
    g.columns = match g.shape {
        2 => g.count.max(1),
        3 => 1,
        _ => u("columns"),
    };
    let min = 2. * g.largest;
    if (1..=3).contains(&g.shape)
        && ((g.columns > 1 && g.spacing[0] < min) || (g.count > g.columns && g.spacing[1] < min))
    {
        return Err((8, g.columns));
    }
    let old = w.group[gi];
    w.group[gi] = g;
    if g.shape == 8 || g.shape == 9 {
        if let Err(e) = assign(w, gi) {
            w.group[gi] = old;
            return Err(e);
        }
    }
    recensus(w);
    Ok(g.columns)
}
pub fn destination(w: &World, id: usize) -> V {
    let m = &w.member[id];
    let g = &w.group[m.group as usize];
    if m.personal != 0 {
        return m.goal;
    }
    add(
        g.goal,
        delta(g, m.slot, &w.offsets[..w.slots as usize], m.group),
    )
}
// Derive one predecessor per lane when the roster or the order changes.
// A central column alternates lanes each successive row.
pub fn schedule(w: &mut World) {
    let mut sorted = [(0u32, 0u32); N];
    let mut n = 0;
    for &id in &w.ids[..w.count as usize] {
        let m = &mut w.member[id as usize];
        let g = &w.group[m.group as usize];
        let gate = g.gate;
        m.ahead = 0;
        m.lane = 0;
        if g.active == 0
            || gate.id == 0
            || gate.columns == 0
            || m.enabled == 0
            || m.personal != 0
            || 2. * (m.radius + gate.clearance) > gate.width
        {
            continue;
        }
        let c = g.columns;
        let index = m.slot.saturating_sub(1);
        let row = index / c;
        let col = index % c;
        let scaled = (2 * col + 1) * gate.columns;
        let mut lane = scaled / (2 * c) + 1;
        if scaled % (2 * c) == 0 && row % 2 == 0 {
            lane -= 1
        }
        let distance = (2 * col + 1).abs_diff(c);
        m.lane = lane;
        sorted[n] = (((m.group * 257 + lane) * 257 + row) * 257 + distance, id);
        n += 1;
    }
    sorted[..n].sort_unstable();
    let mut last = 0;
    for &(_, id) in &sorted[..n] {
        if last != 0
            && w.member[last].group == w.member[id as usize].group
            && w.member[last].lane == w.member[id as usize].lane
        {
            w.member[id as usize].ahead = last as u32;
        }
        last = id as usize;
    }
}
pub fn aim(w: &mut World, id: usize, dest: V) -> (V, u32) {
    let gi = w.member[id].group as usize;
    let g = &w.group[gi];
    let gate = g.gate;
    let heading = g.heading;
    if gate.id == 0 {
        return (dest, MOVING);
    }
    let m = &w.member[id];
    if m.personal != 0 {
        return (dest, MOVING);
    }
    let side = side(heading);
    let offset = sub(m.pos, gate.center);
    let along = dot(heading, offset);
    let x = dot(side, offset);
    if m.lane == 0 || gate.columns == 0 {
        // Under the split policy, a wide outside file clears the approach laterally.
        // Interior members without a clear exit wait for an explicit personal goal.
        let half_width = 0.5 * g.columns.saturating_sub(1) as f32 * g.spacing[0];
        if g.policy == 1 && x.abs() + 0.05 >= half_width && along < -gate.thickness {
            let bay = (half_width + m.radius + g.largest + g.spacing[0] * 0.5)
                .max(gate.width * 0.5 + m.radius);
            let shift = if x < 0. { -1. } else { 1. } * (bay - x.abs()).max(0.);
            return (add(m.pos, mul(side, shift)), OVERSIZE);
        }
        return (m.pos, OVERSIZE);
    }
    let half = gate.thickness * 0.5 + g.largest + gate.clearance;
    let stage = half + gate.approach;
    let clearance = half + 0.2;
    let fully_out = along >= clearance;
    let mut hit = 0;
    let mut status = MOVING;
    let mut target = dest;
    let mut columns = g.columns;
    let mut crossed = false;
    if along < stage {
        let lateral = dot(sub(dest, gate.center), side);
        let lane = gate.width * ((m.lane as f32 - 0.5) / gate.columns as f32 - 0.5);
        let pitch = gate.pitch.max(2. * (g.largest + gate.clearance));
        let desired = dot(sub(dest, gate.center), heading);
        let travel = (g.limits[0] * 0.9).clamp(0.65, 2.5);
        let mut look = (along + travel).min(desired);
        if !fully_out {
            if m.ahead != 0 {
                let ahead = &w.member[m.ahead as usize];
                let front = dot(sub(ahead.pos, gate.center), heading);
                if front < clearance + pitch && front - pitch < look {
                    look = look.min((front - pitch).max(along));
                    if look - along < 0.07 {
                        hit = m.ahead;
                        status = YIELDING
                    }
                }
            }
            if gate.open == 0 && along < -half {
                look = look.min((-half - 0.24).max(along));
                status = CLOSED
            }
            if g.adaptive == 0 && g.columns > gate.columns && along < -half {
                look = look.min((-half - 0.24).max(along));
                status = CLOSED;
            }
            let tolerance = ((gate.width / gate.columns as f32) * 0.5 - m.radius).max(0.03) * 0.85;
            if along < -half && (x - lane).abs() > tolerance {
                look = look.min((-half - 0.2).max(along));
            }
            if status == MOVING {
                status = if along < -clearance {
                    APPROACH
                } else {
                    PASSAGE
                }
            }
        } else {
            status = REGROUP
        }
        // Expand from the measured rear clearance, never from the predicted lead.
        let a = if fully_out {
            smooth((along - clearance + 0.28) / (gate.approach * 0.7))
        } else {
            smooth((-look - clearance - 0.6) / (gate.approach - 0.6).max(0.7))
        };
        let at = lane * (1. - a) + lateral * a;
        target = add(gate.center, add(mul(heading, look), mul(side, at)));
        target[1] = m.pos[1];
        if along >= -stage && a < 0.995 {
            columns = gate.columns
        }
    }
    if fully_out && m.crossed == 0 {
        crossed = true
    }
    let m = &mut w.member[id];
    m.hit = hit;
    m.columns = columns;
    if crossed {
        m.crossed = w.tick;
        let lane = m.lane;
        w.group[gi].crossings += 1;
        emit(w, id, 2, gate.id, lane);
    }
    (target, status)
}
