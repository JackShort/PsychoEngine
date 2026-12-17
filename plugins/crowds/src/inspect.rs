//! Read-only world observations stamped with their committed tick.
use super::*;
pub fn run(w: &World, t: u32) -> bool {
    if t == key("crossing") || t == key("population") || t == key("pedestrians") {
        w.district.query(t, w.tick)
    } else if t == key("flowCell")
        || t == key("planner")
        || t == key("edge")
        || t == key("surfaceInfo")
    {
        w.planner.inspect(w, t)
    } else if t == key("controller") {
        controller::inspect(w, idx("id"))
    } else if t == key("trace") {
        trace(w, idx("id"))
    } else if t == key("inspect") {
        group(w, idx("group"))
    } else if t == key("queue") {
        service::inspect(w)
    } else if t == key("density") {
        density(w)
    } else if t == key("page") {
        page(w)
    } else if t == key("events") {
        let after = u("after");
        let next = after.saturating_add(1);
        let earliest = w.sequence.saturating_sub(RING as u32 - 1).max(1);
        let item = if next > w.sequence {
            Event::default()
        } else {
            w.events[((next.max(earliest) - 1) as usize) % RING]
        };
        output("sequence", item.sequence);
        output("tick", item.tick);
        output("id", item.id);
        output("generation", item.generation);
        output("kind", item.kind);
        output("source", item.source);
        output("value", item.value);
        output("latest", w.sequence);
        output("lost", earliest.saturating_sub(next))
    } else {
        return false;
    }
    true
}
fn trace(w: &World, id: usize) {
    let m = &w.member[id];
    let b = m.booking;
    output("id", if m.actor != 0 { id as u32 } else { 0 });
    output("generation", m.generation);
    output("group", m.group);
    output("slot", m.slot);
    output("status", m.status);
    output("since", m.since);
    output("position", m.pos);
    output("velocity", m.velocity);
    output("wish", m.wish);
    output("requested", m.request);
    output("accepted", m.accepted);
    output("facing", m.facing);
    output("phase", m.phase);
    output("target", m.target);
    output("correction", m.correction);
    output("error", m.error);
    output("remaining", m.remaining);
    output("neighbours", m.near);
    output("truncated", m.lost);
    output("conflicts", m.conflicts);
    output("blockedBy", m.hit);
    output("progress", m.progress);
    output("reversals", m.reversals);
    output("stalled", m.stall);
    output("crossed", m.crossed);
    output("lane", m.lane);
    output("columns", m.columns);
    output("tier", m.tier);
    output("age", m.age);
    output("field", m.field);
    output("cell", m.cell);
    output("next", m.next);
    output("order", m.order);
    output("point", b.point);
    output("rank", b.rank);
    output("seat", b.seat);
    output("token", b.token);
    output("expiry", b.expiry);
    output("occupied", b.occupied);
    output("tick", w.tick);
}
fn page(w: &World) {
    let first = idx("first");
    let mut ids = [0u32; 32];
    let mut points = [ZERO; 32];
    let mut velocities = [[0f32; 4]; 32];
    let mut poses = velocities;
    let mut detail = velocities;
    let mut services = velocities;
    for j in 0..32 {
        if first + j > N {
            break;
        }
        let m = &w.member[first + j];
        if m.actor == 0 {
            continue;
        }
        ids[j] = (first + j) as u32;
        points[j] = m.pos;
        velocities[j] = row(m.velocity, m.status as f32);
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
    output("ids", ids);
    output("positions", points);
    output("motions", velocities);
    output("poses", poses);
    output("detail", detail);
    output("services", services);
    output("tick", w.tick)
}
fn waiting(s: u32) -> bool {
    matches!(
        s,
        PLANNING | INVALIDATED | QUEUED | YIELDING | CLOSED | UNAVAILABLE
    )
}
fn density(w: &World) {
    let center = v("center");
    let r = v("radii");
    let group = u("group");
    let volume = u("volume");
    let mut count = 0u32;
    let mut wait = 0u32;
    let mut age = 0u32;
    let mut velocity = ZERO;
    let mut speed = 0.;
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.enabled == 0 || group != 0 && m.group != group {
            continue;
        }
        let d = sub(m.pos, center);
        if d[0].abs() > r[0] || d[1].abs() > r[1] || d[2].abs() > r[2] {
            continue;
        }
        count += 1;
        velocity = add(velocity, m.velocity);
        speed += length(m.velocity);
        if waiting(m.status) {
            wait += 1;
            age = age.max(w.tick - m.since)
        }
    }
    let scale = 1. / count.max(1) as f32;
    let area = 4. * r[0] * r[2] * if volume == 0 { 1. } else { 2. * r[1] };
    output("count", count);
    output("density", count as f32 / area);
    output("velocity", mul(velocity, scale));
    output("speed", speed * scale);
    output("waiting", wait);
    output("age", age);
}
fn group(w: &World, gi: usize) {
    let g = &w.group[gi];
    let mut total = 0u32;
    let mut n = [0u32; 20];
    let mut center = ZERO;
    let mut heading = ZERO;
    let mut spread = 0f32;
    let mut error = 0.;
    let mut earliest = f32::MAX;
    let mut latest = 0f32;
    let mut age = 0u32;
    let mut wait = 0u32;
    let mut blocker = 0;
    let mut columns = g.columns;
    let mut restored = 0u32;
    let mut neighbours = 0u32;
    let mut conflicts = 0u32;
    let mut lost = 0u32;
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.group as usize != gi || m.enabled == 0 {
            continue;
        }
        total += 1;
        n[m.status as usize] += 1;
        center = add(center, m.pos);
        heading = add(heading, m.facing);
        let eta = m.remaining / g.limits[0].max(0.001);
        earliest = earliest.min(eta);
        latest = latest.max(eta);
        error += m.error;
        if waiting(m.status) {
            wait += 1;
        }
        if blocker == 0 && m.status != ARRIVED && m.status != OCCUPIED {
            blocker = id;
        }
        if m.columns != 0 {
            columns = columns.min(m.columns)
        }
        if m.crossed != 0 && m.columns == g.columns {
            restored += 1
        }
        age = age.max(m.age);
        neighbours += m.near.iter().filter(|x| **x != 0).count() as u32;
        conflicts += m.conflicts;
        lost += m.lost;
    }
    let inv = 1. / total.max(1) as f32;
    center = mul(center, inv);
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.group as usize == gi && m.enabled != 0 {
            spread = spread.max(length(sub(m.pos, center)))
        }
    }
    let arrived = n[ARRIVED as usize] + n[OCCUPIED as usize];
    let denied = n[UNREACHABLE as usize] + n[OVERSIZE as usize];
    let eligible = if g.policy == 1 { total - denied } else { total };
    let met = if g.policy == 2 {
        g.leader != 0 && w.member[g.leader as usize].status == ARRIVED
    } else {
        arrived as f32 >= g.quorum * eligible as f32
    };
    output("tick", w.tick);
    output("members", total);
    output("arrived", arrived);
    output("waiting", wait);
    output("unreachable", denied);
    output("states", n);
    output("crossings", g.crossings);
    output("columns", columns);
    output("restored", restored);
    output("blocking", blocker);
    output("center", center);
    output("heading", unit(heading));
    output("spread", spread);
    output("meanError", error * inv);
    output("cohesion", length(heading) * inv);
    output("eta", [earliest.min(latest), latest]);
    output("done", (met && eligible > 0) as u32);
    output("reassigned", g.reassigned);
    output("vacant", g.vacant);
    output("leader", g.leader);
    output("order", g.order);
    output("field", g.field);
    output("neighbours", neighbours);
    output("checks", g.checks);
    output("truncated", lost);
    output("conflicts", conflicts);
    output("updates", g.updates);
    output("oldest", age);
    output("overlap", g.overlap);
    output("overlapTicks", g.overlap_ticks);
    output("spacing", g.soft);
    output("events", w.sequence)
}
