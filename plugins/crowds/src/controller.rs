//! Stage one kinematic intent per actor. Solver output and intentions remain distinct.
use super::*;

#[repr(C)]
#[derive(Default, Copy, Clone)]
pub struct Contact {
    pub tick: u32,
    pub flags: u32,
    pub normal: V,
    pub support: u32,
    pub blocker: u32,
    pub accepted: V,
    pub hits: u32,
    pub total: u32,
}
const WIDTH: usize = 32;
#[repr(C)]
struct Batch {
    ids: [u32; WIDTH],
    keys: [u32; WIDTH],
    moves: [psy::Move; WIDTH],
    result: [psy::Movement; WIDTH],
    hits: [psy::Hit; WIDTH * 16],
}
static mut BATCH: Batch = unsafe { core::mem::zeroed() };

pub fn submit(w: &World) -> i32 {
    let buf = unsafe { &mut *(&raw mut BATCH) };
    let mut count = 0;
    for &id in &w.ids[..w.count as usize] {
        let m = &w.member[id as usize];
        if m.enabled == 0 || m.group == 0 || m.kind != psy::KINEMATIC || m.owner != 0 {
            continue;
        }
        let g = &w.group[m.group as usize];
        let mut displacement = mul(m.request, DT);
        if g.volume == 0 {
            displacement[1] = -0.002;
        }
        let [step, snap, slope, slides] = g.motor;
        let mut intent = psy::Move::new(m.actor, displacement);
        intent.step_height = step;
        intent.snap_distance = if g.volume == 0 { snap } else { 0. };
        intent.max_slope_degrees = slope;
        intent.max_slides = slides as u32;
        intent.flags = if g.carry != 0 { psy::MOVE_CARRY } else { 0 };
        buf.moves[count] = intent;
        count += 1;
        if count == WIDTH {
            if psy::move_batch(&buf.moves) != WIDTH {
                return 51;
            }
            count = 0
        }
    }
    if count > 0 && psy::move_batch(&buf.moves[..count]) != count {
        return 51;
    }
    0
}
fn receive(w: &mut World, buf: &mut Batch, n: usize) -> i32 {
    if psy::movement(
        &buf.keys[..n],
        &mut buf.result[..n],
        &mut buf.hits[..n * 16],
    ) != n
    {
        return 52;
    }
    for i in 0..n {
        let id = buf.ids[i] as usize;
        let result = &buf.result[i];
        if result.entity != buf.keys[i] || result.tick != w.tick {
            return 53;
        }
        let range = result.first_hit as usize..(result.first_hit + result.hit_count) as usize;
        let mut blocker = 0;
        for hit in &buf.hits[range] {
            if hit.id != result.support && hit.normal[1] < 0.66 && hit.sensor == 0 {
                blocker = hit.id;
                break;
            }
        }
        w.reports[id] = Contact {
            tick: result.tick,
            flags: result.flags,
            normal: result.normal,
            support: result.support,
            blocker,
            accepted: result.displacement,
            hits: result.hit_count,
            total: result.total_hits,
        };
        if blocker != 0 {
            w.member[id].hit = blocker
        }
    }
    0
}
pub fn collect(w: &mut World) -> i32 {
    let buf = unsafe { &mut *(&raw mut BATCH) };
    let mut n = 0;
    for i in 0..w.count as usize {
        let id = w.ids[i] as usize;
        let m = &w.member[id];
        if m.enabled == 0 || m.kind != psy::KINEMATIC {
            continue;
        }
        buf.ids[n] = id as u32;
        buf.keys[n] = m.actor;
        n += 1;
        if n == WIDTH {
            let code = receive(w, buf, n);
            if code != 0 {
                return code;
            }
            n = 0;
        }
    }
    if n == 0 { 0 } else { receive(w, buf, n) }
}
pub fn inspect(w: &World, id: usize) {
    let m = &w.member[id];
    let c = &w.reports[id];
    output("id", if m.actor == 0 { 0 } else { id as u32 });
    output("owner", m.owner);
    output("tick", c.tick);
    output("flags", c.flags);
    output("normal", c.normal);
    output("support", c.support);
    output("blocker", c.blocker);
    output("hits", c.hits);
    output("total", c.total);
    let mut requested = mul(m.request, DT);
    if m.owner == 0 && m.kind == psy::KINEMATIC && w.group[m.group as usize].volume == 0 {
        requested[1] = -0.002;
    }
    output("requested", requested);
    output("accepted", c.accepted)
}
