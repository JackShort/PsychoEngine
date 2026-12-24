//! Interaction points, fair priority/aging reservation queues, and physical occupancy tracking.
//!
//! Booking leases and physical occupancy maintain separate lifetimes; moving owner bodies
//! update seat and queue transforms directly from `world::Physics`.

use crate::math::{Row, V, add, cos_f32, dot, flat, fnv1a_key, length, mul, rotate, sub, unit};
use crate::schema::{
    STATUS_ASSIGNED, STATUS_EXPIRED, STATUS_OCCUPIED, STATUS_QUEUED, STATUS_UNAVAILABLE,
};
use crate::sim::{Ack, Booking, CrowdsState, Member};
use serde_json::{Value, json};
use world::Physics;

#[derive(Clone, Debug, PartialEq)]
pub struct InteractionPoint {
    pub capacity: u32,
    pub owner_entity: Option<String>,
    pub owner_key: u32,
    pub origin: V,
    pub offsets: [V; 8],
    pub direction: V,
    pub wait: V,
    pub step: V,
    pub tolerance: [f32; 2],
    pub closed: u32,
    pub tags: u32,
    pub aging: u32,
    pub pos: V,
    pub rotation: Row,
    pub owners: [u32; 8],
    pub blocked: u32,
    pub invalidations: u32,
    pub active: u32,
}

impl Default for InteractionPoint {
    fn default() -> Self {
        Self {
            capacity: 0,
            owner_entity: None,
            owner_key: 0,
            origin: [0.0; 3],
            offsets: [[0.0; 3]; 8],
            direction: [0.0, 0.0, 1.0],
            wait: [0.0, 0.0, -1.0],
            step: [0.0, 0.0, -1.0],
            tolerance: [0.12, 0.2],
            closed: 0,
            tags: 0,
            aging: 120,
            pos: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            owners: [0; 8],
            blocked: 0,
            invalidations: 0,
            active: 0,
        }
    }
}

impl InteractionPoint {
    pub fn seat(&self, j: usize) -> V {
        add(self.pos, rotate(self.offsets[j], self.rotation))
    }

    pub fn world_direction(&self) -> V {
        rotate(self.direction, self.rotation)
    }

    pub fn queue_pos(&self, rank: u32) -> V {
        add(
            self.pos,
            rotate(
                add(self.wait, mul(self.step, rank.saturating_sub(1) as f32)),
                self.rotation,
            ),
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub fn edit_point(
    state: &mut CrowdsState,
    physics: &Physics,
    point_id: usize,
    capacity: usize,
    owner_entity: Option<String>,
    origin: V,
    offsets: [V; 8],
    facing: [f32; 2],
    wait: V,
    step_vec: V,
    tolerances: [f32; 2],
    closed: u32,
    tags: u32,
    aging: u32,
) -> Ack {
    if point_id == 0 || point_id > state.max_points {
        return Err((10, point_id as u32));
    }
    if !(1..=8).contains(&capacity) {
        return Err((4, capacity as u32));
    }
    let direction = unit([facing[0], 0.0, facing[1]]);
    if length(direction) < 0.99 {
        return Err((4, point_id as u32));
    }
    for a in 0..capacity {
        for b in 0..a {
            if length(sub(offsets[a], offsets[b])) < 0.001 {
                return Err((8, (a + 1) as u32));
            }
        }
    }
    let owner_clean = owner_entity.filter(|s| !s.is_empty());
    let (pos, rotation, owner_key) = if let Some(ref owner_id) = owner_clean {
        let Some(pose) = physics.pose(owner_id) else {
            return Err((1, fnv1a_key(owner_id)));
        };
        (
            add(pose.translation, rotate(origin, pose.rotation)),
            pose.rotation,
            fnv1a_key(owner_id),
        )
    } else {
        (origin, [0.0, 0.0, 0.0, 1.0], 0)
    };
    state.ensure_point(point_id);
    let p = &mut state.points[point_id];
    p.capacity = capacity as u32;
    p.owner_entity = owner_clean;
    p.owner_key = owner_key;
    p.origin = origin;
    p.offsets = offsets;
    p.direction = direction;
    p.wait = wait;
    p.step = step_vec;
    p.tolerance = tolerances;
    p.closed = closed;
    p.tags = tags;
    p.aging = aging.max(1);
    p.pos = pos;
    p.rotation = rotation;
    p.active = 1;
    Ok(point_id as u32)
}

pub fn reserve(
    state: &mut CrowdsState,
    id: usize,
    generation: u32,
    point_id: usize,
    preferred_slot: u32,
    priority: u32,
    ttl: u32,
) -> Ack {
    state.check_member_active(id, generation)?;
    if point_id == 0 || point_id > state.max_points || point_id >= state.points.len() {
        return Err((10, point_id as u32));
    }
    let m = &state.members[id];
    let b = m.booking;
    let p = &state.points[point_id];
    if p.capacity == 0 || preferred_slot > p.capacity {
        return Err((10, point_id as u32));
    }
    if b.point != 0 {
        return if b.point == point_id as u32 && b.preferred == preferred_slot {
            Ok(b.token)
        } else {
            Err((12, b.point))
        };
    }
    if (p.tags & !m.tags) != 0 {
        return Err((13, p.tags));
    }
    let g = &state.groups[m.group as usize];
    let mut reachable = false;
    for j in 0..p.capacity as usize {
        if preferred_slot != 0 && preferred_slot != j as u32 + 1 {
            continue;
        }
        let y = p.seat(j)[1];
        if g.volume == 0 || (g.bounds[0] <= y && y <= g.bounds[1]) {
            reachable = true;
            break;
        }
    }
    if !reachable {
        return Err((14, point_id as u32));
    }
    state.members[id].booking = Booking {
        point: point_id as u32,
        preferred: preferred_slot,
        priority,
        requested: state.tick,
        ttl: ttl.max(1),
        ..Default::default()
    };
    Ok(0)
}

pub fn release_cmd(state: &mut CrowdsState, id: usize, generation: u32, token: u32) -> Ack {
    state.check_member_active(id, generation)?;
    let b = state.members[id].booking;
    if b.point == 0 || b.token != token || (b.expiry != 0 && state.tick >= b.expiry) {
        return Err((11, token));
    }
    release(state, id, 5);
    Ok(token)
}

pub fn release(state: &mut CrowdsState, id: usize, reason: u32) {
    let b = state.members[id].booking;
    if b.point == 0 {
        return;
    }
    if (b.point as usize) < state.points.len() {
        let p = &mut state.points[b.point as usize];
        if b.seat != 0 && (b.seat as usize) <= 8 {
            p.owners[b.seat as usize - 1] = 0;
        }
        if reason != 5 {
            p.invalidations += 1;
        }
    }
    let m = &mut state.members[id];
    m.booking = Booking::default();
    m.stall = 0;
    m.order = 0;
    state.emit_event(id, reason, b.point, b.token);
}

fn near(m: &Member, pos: V, ground: bool) -> f32 {
    let d = sub(m.pos, pos);
    length(if ground { flat(d) } else { d })
}

pub fn step(state: &mut CrowdsState, physics: &Physics) {
    let mut configured = false;
    for p in state.points.iter_mut().skip(1) {
        if p.capacity == 0 {
            continue;
        }
        configured = true;
        p.blocked = 0;
        if let Some(ref owner_id) = p.owner_entity {
            p.active = 0;
            if let Some(pose) = physics.pose(owner_id) {
                if pose.enabled {
                    p.pos = add(pose.translation, rotate(p.origin, pose.rotation));
                    p.rotation = pose.rotation;
                    p.active = 1;
                }
            }
        }
    }
    if !configured {
        return;
    }

    let mut pending: Vec<(u32, u32, u32, u32)> = Vec::new();
    let ids_len = state.ids.len();
    for k in 0..ids_len {
        let id = state.ids[k] as usize;
        let b = state.members[id].booking;
        if b.point == 0 {
            continue;
        }
        if b.expiry != 0 && state.tick >= b.expiry {
            release(state, id, 6);
            state.set_member_status(id, STATUS_EXPIRED);
            continue;
        }
        let point_idx = b.point as usize;
        if b.seat != 0 {
            let p_active = state.points[point_idx].active;
            let p_cap = state.points[point_idx].capacity;
            let p_closed = state.points[point_idx].closed;
            if p_active != 0 && b.seat <= p_cap && (p_closed & (1 << (b.seat - 1))) == 0 {
                let seat_pos = state.points[point_idx].seat(b.seat as usize - 1);
                let seat_dir = state.points[point_idx].world_direction();
                let tol = state.points[point_idx].tolerance;
                let m = &state.members[id];
                let ground = state.groups[m.group as usize].volume == 0;
                let inside = near(m, seat_pos, ground) <= tol[0];
                let facing = dot(m.facing, seat_dir)
                    >= cos_f32(tol[1].min(core::f32::consts::PI));
                let m_next = m.next;
                if inside && facing && b.occupied == 0 && m_next == 0 {
                    state.members[id].booking.occupied = 1;
                    state.emit_event(id, 7, b.point, b.token);
                } else if !inside && b.occupied != 0 {
                    state.members[id].booking.occupied = 0;
                    state.emit_event(id, 8, b.point, b.token);
                }
                continue;
            }
            // Invalidating a seat retains the original waiting timestamp.
            release(state, id, 9);
            state.members[id].booking = Booking {
                seat: 0,
                token: 0,
                expiry: 0,
                occupied: 0,
                ..b
            };
        }
        let aging = state.points[point_idx].aging.max(1);
        let score = b
            .priority
            .saturating_add(state.tick.saturating_sub(b.requested) / aging);
        pending.push((b.point, u32::MAX - score, b.requested, id as u32));
    }
    pending.sort_unstable();

    let mut ranks = vec![0u32; state.points.len()];
    for (point, _, _, id_u) in pending {
        let i = point as usize;
        let id = id_u as usize;
        if state.members[id].booking.requested == state.tick {
            state.emit_event(id, 3, point, 0);
        }
        let pref = state.members[id].booking.preferred;
        let m_radius = state.members[id].radius;
        let m_half = state.members[id].half;
        let m_pos = state.members[id].pos;

        let mut best = f32::MAX;
        let mut seat = 0usize;
        if state.points[i].active != 0 {
            let cap = state.points[i].capacity as usize;
            for j in 0..cap {
                if (pref != 0 && pref != j as u32 + 1)
                    || state.points[i].owners[j] != 0
                    || (state.points[i].closed & (1 << j)) != 0
                {
                    continue;
                }
                let goal = state.points[i].seat(j);
                let mut clear = true;
                for &other in &state.ids {
                    if other as usize == id {
                        continue;
                    }
                    let z = &state.members[other as usize];
                    if z.enabled == 0 {
                        continue;
                    }
                    let d = sub(z.pos, goal);
                    let gap = m_radius + z.radius + 0.015;
                    if d[1].abs() < m_half + z.half && d[0] * d[0] + d[2] * d[2] < gap * gap {
                        clear = false;
                        break;
                    }
                }
                if !clear {
                    state.points[i].blocked |= 1 << j;
                    continue;
                }
                let d = sub(m_pos, goal);
                let distance = length(d);
                if distance < best {
                    best = distance;
                    seat = j + 1;
                }
            }
        }
        if seat == 0 {
            ranks[i] += 1;
            state.members[id].booking.rank = ranks[i];
            continue;
        }
        state.points[i].owners[seat - 1] = id as u32;
        state.token = state.token.wrapping_add(1).max(1);
        let tok = state.token;
        let b = &mut state.members[id].booking;
        b.seat = seat as u32;
        b.token = tok;
        b.expiry = state.tick.saturating_add(b.ttl);
        b.rank = 0;
        state.emit_event(id, 4, point, tok);
    }
}

pub fn aim(state: &CrowdsState, id: usize) -> (V, u32) {
    let m = &state.members[id];
    let b = m.booking;
    let p = &state.points[b.point as usize];
    if p.active == 0 {
        return (m.pos, STATUS_UNAVAILABLE);
    }
    if b.seat == 0 {
        return (p.queue_pos(b.rank), STATUS_QUEUED);
    }
    (
        p.seat(b.seat as usize - 1),
        if b.occupied != 0 {
            STATUS_OCCUPIED
        } else {
            STATUS_ASSIGNED
        },
    )
}

pub fn face(state: &CrowdsState, id: usize) -> V {
    let b = state.members[id].booking;
    if (b.point as usize) < state.points.len() {
        state.points[b.point as usize].world_direction()
    } else {
        [0.0, 0.0, 1.0]
    }
}

pub fn inspect_queue(state: &CrowdsState, point_id: usize, offset: u32) -> Value {
    if point_id == 0 || point_id >= state.points.len() {
        let zero8 = [0u32; 8];
        let zero16 = [0u32; 16];
        return json!({
            "owners": zero8,
            "tokens": zero8,
            "occupied": 0u32,
            "blocked": 0u32,
            "capacity": 0u32,
            "closed": 0u32,
            "oldest": 0u32,
            "waiting": 0u32,
            "invalidations": 0u32,
            "ids": zero16,
            "ages": zero16,
        });
    }
    let p = &state.points[point_id];
    let mut ids = [0u32; 16];
    let mut ages = [0u32; 16];
    let mut tokens = [0u32; 8];
    let mut occupied = 0u32;
    let mut oldest = 0u32;
    let mut waiting = 0u32;
    for &id in &state.ids {
        let b = state.members[id as usize].booking;
        if b.point != point_id as u32 {
            continue;
        }
        if b.seat != 0 && b.seat <= 8 {
            tokens[b.seat as usize - 1] = b.token;
            occupied |= b.occupied << (b.seat - 1);
        } else {
            let age = state.tick.saturating_sub(b.requested);
            oldest = oldest.max(age);
            waiting += 1;
            if b.rank > offset && b.rank <= offset + 16 {
                let slot = (b.rank - offset - 1) as usize;
                ids[slot] = id;
                ages[slot] = age;
            }
        }
    }
    json!({
        "owners": p.owners,
        "tokens": tokens,
        "occupied": occupied,
        "blocked": p.blocked,
        "capacity": p.capacity,
        "closed": p.closed,
        "oldest": oldest,
        "waiting": waiting,
        "invalidations": p.invalidations,
        "ids": ids,
        "ages": ages,
    })
}
