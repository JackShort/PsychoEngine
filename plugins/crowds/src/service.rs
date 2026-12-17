//! Booking and physical occupancy have separate lifetimes.
use super::*;
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Point {
    capacity: u32,
    owner: u32,
    origin: V,
    offsets: [V; 8],
    direction: V,
    wait: V,
    step: V,
    tolerance: [f32; 2],
    closed: u32,
    tags: u32,
    aging: u32,
    pos: V,
    rotation: Row,
    owners: [u32; 8],
    blocked: u32,
    invalidations: u32,
    active: u32,
}
impl Point {
    fn seat(&self, j: usize) -> V {
        add(self.pos, rotate(self.offsets[j], self.rotation))
    }
    fn direction(&self) -> V {
        rotate(self.direction, self.rotation)
    }
    fn queue(&self, rank: u32) -> V {
        add(
            self.pos,
            rotate(
                add(self.wait, mul(self.step, rank.saturating_sub(1) as f32)),
                self.rotation,
            ),
        )
    }
}
pub fn edit(w: &mut World, t: u32) -> Ack {
    if t == key("interactionPoint") {
        let i = idx("point");
        let p = &mut w.point[i];
        let n = idx("capacity");
        let offsets: [V; 8] = input("offsets");
        let facing: [f32; 2] = input("facing");
        let direction = unit([facing[0], 0., facing[1]]);
        if length(direction) < 0.99 {
            return Err((4, i as u32));
        }
        for a in 0..n {
            for b in 0..a {
                if length(sub(offsets[a], offsets[b])) < 0.001 {
                    return Err((8, (a + 1) as u32));
                }
            }
        }
        let owner = u("owner");
        let origin = v("origin");
        let (pos, rotation) = if owner != 0 {
            let Some(body) = psy::body(owner) else {
                return Err((1, owner));
            };
            (
                add(body.translation, rotate(origin, body.rotation)),
                body.rotation,
            )
        } else {
            (origin, [0., 0., 0., 1.])
        };
        *p = Point {
            capacity: n as u32,
            owner,
            origin,
            offsets,
            direction,
            wait: v("wait"),
            step: v("step"),
            tolerance: input("tolerances"),
            closed: u("closed"),
            tags: u("tags"),
            aging: u("aging"),
            pos,
            rotation,
            active: 1,
            ..*p
        };
        return Ok(i as u32);
    }
    let id = idx("id");
    check(w, id)?;
    let m = &w.member[id];
    let b = m.booking;
    if t == key("release") {
        let token = u("token");
        if b.point == 0 || b.token != token || b.expiry != 0 && w.tick >= b.expiry {
            return Err((11, token));
        }
        release(w, id, 5);
        return Ok(token);
    }
    let i = idx("point");
    let p = &w.point[i];
    let pref = u("slot");
    if p.capacity == 0 || pref > p.capacity {
        return Err((10, i as u32));
    }
    if b.point != 0 {
        return if b.point == i as u32 && b.preferred == pref {
            Ok(b.token)
        } else {
            Err((12, b.point))
        };
    }
    if p.tags & !m.tags != 0 {
        return Err((13, p.tags));
    }
    let g = &w.group[m.group as usize];
    let mut reachable = false;
    for j in 0..p.capacity as usize {
        if pref != 0 && pref != j as u32 + 1 {
            continue;
        }
        let y = p.seat(j)[1];
        if g.volume == 0 || g.bounds[0] <= y && y <= g.bounds[1] {
            reachable = true;
            break;
        }
    }
    if !reachable {
        return Err((14, i as u32));
    }
    w.member[id].booking = Booking {
        point: i as u32,
        preferred: pref,
        priority: u("priority"),
        requested: w.tick,
        ttl: u("ttl"),
        ..Default::default()
    };
    Ok(0)
}
pub fn release(w: &mut World, id: usize, reason: u32) {
    let m = &mut w.member[id];
    let b = m.booking;
    if b.point == 0 {
        return;
    }
    let p = &mut w.point[b.point as usize];
    if b.seat != 0 {
        p.owners[b.seat as usize - 1] = 0;
    }
    if reason != 5 {
        p.invalidations += 1
    }
    m.booking = Booking::default();
    m.stall = 0;
    m.order = 0;
    emit(w, id, reason, b.point, b.token)
}
fn near(m: &Member, pos: V, ground: bool) -> f32 {
    let d = sub(m.pos, pos);
    length(if ground { flat(d) } else { d })
}
pub fn step(w: &mut World) {
    let mut configured = false;
    for p in &mut w.point[1..] {
        if p.capacity == 0 {
            continue;
        }
        configured = true;
        p.blocked = 0;
        if p.owner != 0 {
            p.active = 0;
            if let Some(b) = psy::body(p.owner) {
                if b.flags & psy::ENABLED != 0 {
                    p.pos = add(b.translation, rotate(p.origin, b.rotation));
                    p.rotation = b.rotation;
                    p.active = 1
                }
            }
        }
    }
    // Reservations require an existing point with positive capacity.
    if !configured {
        return;
    }
    // Stable ordering after all simultaneous requests have been received.
    let mut pending = [(0u32, 0u32, 0u32, 0u32); N];
    let mut n = 0;
    for k in 0..w.count as usize {
        let id = w.ids[k] as usize;
        let m = &w.member[id];
        let b = m.booking;
        if b.point == 0 {
            continue;
        }
        if b.expiry != 0 && w.tick >= b.expiry {
            release(w, id, 6);
            state(w, id, EXPIRED);
            continue;
        }
        let p = &w.point[b.point as usize];
        if b.seat != 0 {
            if p.active != 0 && b.seat <= p.capacity && p.closed & (1 << (b.seat - 1)) == 0 {
                let pos = p.seat(b.seat as usize - 1);
                let inside = near(m, pos, w.group[m.group as usize].volume == 0) <= p.tolerance[0];
                let facing =
                    dot(m.facing, p.direction()) >= cos(p.tolerance[1].min(core::f32::consts::PI));
                if inside && facing && b.occupied == 0 && m.next == 0 {
                    w.member[id].booking.occupied = 1;
                    emit(w, id, 7, b.point, b.token)
                } else if !inside && b.occupied != 0 {
                    w.member[id].booking.occupied = 0;
                    emit(w, id, 8, b.point, b.token)
                }
                continue;
            }
            // Invalidating a seat retains the original waiting timestamp.
            release(w, id, 9);
            w.member[id].booking = Booking {
                seat: 0,
                token: 0,
                expiry: 0,
                occupied: 0,
                ..b
            };
        }
        let score = b.priority + (w.tick - b.requested) / w.point[b.point as usize].aging;
        pending[n] = (b.point, u32::MAX - score, b.requested, id as u32);
        n += 1;
    }
    pending[..n].sort_unstable();
    let mut ranks = [0u32; P + 1];
    for &(point, _, _, id) in &pending[..n] {
        let i = point as usize;
        let id = id as usize;
        if w.member[id].booking.requested == w.tick {
            emit(w, id, 3, point, 0)
        }
        let p = &mut w.point[i];
        let m = &w.member[id];
        let pref = m.booking.preferred;
        let mut best = f32::MAX;
        let mut seat = 0;
        if p.active != 0 {
            for j in 0..p.capacity as usize {
                if (pref != 0 && pref != j as u32 + 1)
                    || p.owners[j] != 0
                    || p.closed & (1 << j) != 0
                {
                    continue;
                }
                let goal = p.seat(j);
                let mut clear = true;
                for &other in &w.ids[..w.count as usize] {
                    if other as usize == id {
                        continue;
                    }
                    let z = &w.member[other as usize];
                    if z.enabled == 0 {
                        continue;
                    }
                    let d = sub(z.pos, goal);
                    let gap = m.radius + z.radius + 0.015;
                    if d[1].abs() < m.half + z.half && d[0] * d[0] + d[2] * d[2] < gap * gap {
                        clear = false;
                        break;
                    }
                }
                if !clear {
                    p.blocked |= 1 << j;
                    continue;
                }
                let distance = near(m, goal, false);
                if distance < best {
                    best = distance;
                    seat = j + 1
                }
            }
        }
        let b = &mut w.member[id].booking;
        if seat == 0 {
            ranks[i] += 1;
            b.rank = ranks[i];
            continue;
        }
        p.owners[seat - 1] = id as u32;
        w.token = w.token.wrapping_add(1).max(1);
        b.seat = seat as u32;
        b.token = w.token;
        b.expiry = w.tick.saturating_add(b.ttl);
        b.rank = 0;
        emit(w, id, 4, point, w.token)
    }
}
pub fn aim(w: &World, id: usize) -> (V, u32) {
    let m = &w.member[id];
    let b = m.booking;
    let p = &w.point[b.point as usize];
    if p.active == 0 {
        return (m.pos, UNAVAILABLE);
    }
    if b.seat == 0 {
        return (p.queue(b.rank), QUEUED);
    }
    (
        p.seat(b.seat as usize - 1),
        if b.occupied != 0 { OCCUPIED } else { ASSIGNED },
    )
}
pub fn face(w: &World, id: usize) -> V {
    let b = w.member[id].booking;
    w.point[b.point as usize].direction()
}
pub fn inspect(w: &World) {
    let i = idx("point");
    let p = &w.point[i];
    let mut ids = [0u32; 16];
    let mut ages = [0u32; 16];
    let off = u("offset");
    let mut tokens = [0u32; 8];
    let mut occupied = 0;
    let mut oldest = 0;
    let mut n = 0;
    for &id in &w.ids[..w.count as usize] {
        let b = w.member[id as usize].booking;
        if b.point != i as u32 {
            continue;
        }
        if b.seat != 0 {
            tokens[b.seat as usize - 1] = b.token;
            occupied |= b.occupied << (b.seat - 1)
        } else {
            let age = w.tick.saturating_sub(b.requested);
            oldest = oldest.max(age);
            n += 1u32;
            if b.rank > off && b.rank <= off + 16 {
                ids[(b.rank - off - 1) as usize] = id;
                ages[(b.rank - off - 1) as usize] = age
            }
        }
    }
    output("owners", p.owners);
    output("tokens", tokens);
    output("occupied", occupied);
    output("blocked", p.blocked);
    output("capacity", p.capacity);
    output("closed", p.closed);
    output("oldest", oldest);
    output("waiting", n);
    output("invalidations", p.invalidations);
    output("ids", ids);
    output("ages", ages)
}
