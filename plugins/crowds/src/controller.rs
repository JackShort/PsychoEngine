//! Native kinematic character-controller intent submission (`BodyAction::MoveAndSlide`)
//! and post-physics movement/contact report collection (`pose.movement`).

use crate::math::{DT, V, fnv1a_key, mul};
use crate::schema::{
    MOVEMENT_BLOCKED, MOVEMENT_GROUNDED, MOVEMENT_READY, MOVEMENT_STEPPED,
};
use crate::sim::CrowdsState;
use serde_json::{Value, json};
use world::physics::{BodyAction, BodyKind, CharacterMove, Physics};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContactReport {
    pub tick: u32,
    pub flags: u32,
    pub normal: V,
    pub support: u32,
    pub blocker: u32,
    pub accepted: V,
    pub hits: u32,
    pub total: u32,
}

/// Stage one `BodyAction::MoveAndSlide` per active owned kinematic member before physics.
pub fn submit(state: &CrowdsState, physics: &mut Physics) -> world::Result<()> {
    for &id in &state.ids {
        let m = &state.members[id as usize];
        if m.enabled == 0 || m.group == 0 || m.owner != 0 || m.body_kind != 2 {
            continue;
        }
        let Some(body) = physics.body(&m.entity_id) else {
            continue;
        };
        if body.kind != BodyKind::Kinematic || body.sensor {
            continue;
        }
        if !physics.pose(&m.entity_id).is_some_and(|p| p.enabled) {
            continue;
        }
        let g = &state.groups[m.group as usize];
        let mut displacement = mul(m.request, DT);
        if g.volume == 0 {
            displacement[1] = -0.002;
        }
        let [step_height, snap_distance, max_slope_degrees, slides] = g.motor;
        let move_cmd = CharacterMove {
            displacement,
            step_height: step_height.clamp(0.0, 2.0),
            snap_distance: if g.volume == 0 {
                snap_distance.clamp(0.0, 2.0)
            } else {
                0.0
            },
            max_slope_degrees: max_slope_degrees.clamp(0.0, 89.0),
            carry: g.carry != 0,
            max_slides: (slides as u8).clamp(1, 8),
            ..Default::default()
        };
        physics.apply(&m.entity_id, BodyAction::MoveAndSlide(move_cmd))?;
    }
    Ok(())
}

/// Collect committed kinematic movement/contact reports from `physics.pose().movement`.
pub fn collect(state: &mut CrowdsState, physics: &Physics) {
    for idx in 0..state.ids.len() {
        let id = state.ids[idx] as usize;
        let m = &state.members[id];
        if m.enabled == 0 || m.body_kind != 2 {
            continue;
        }
        let Some(pose) = physics.pose(&m.entity_id) else {
            continue;
        };
        let mut report = ContactReport {
            tick: state.tick,
            ..Default::default()
        };
        if pose.enabled {
            if let Some(mov) = &pose.movement {
                let mut flags = MOVEMENT_READY;
                if mov.grounded {
                    flags |= MOVEMENT_GROUNDED;
                }
                if mov.blocked {
                    flags |= MOVEMENT_BLOCKED;
                }
                if mov.stepped {
                    flags |= MOVEMENT_STEPPED;
                }
                let support = mov.support.as_deref().map_or(0, fnv1a_key);
                let mut blocker = 0u32;
                for hit in &mov.hits {
                    let hit_key = fnv1a_key(&hit.id);
                    if hit_key != support && hit.normal[1] < 0.66 && !hit.sensor {
                        blocker = hit_key;
                        break;
                    }
                }
                report = ContactReport {
                    tick: state.tick,
                    flags,
                    normal: mov.normal,
                    support,
                    blocker,
                    accepted: mov.displacement,
                    hits: mov.hits.len() as u32,
                    total: mov.hits.len() as u32,
                };
                if blocker != 0 {
                    state.members[id].hit = blocker;
                }
            }
        }
        state.reports[id] = report;
    }
}

/// Build the `controller({id})` read-only query response.
pub fn inspect(state: &CrowdsState, id: usize) -> Value {
    if id == 0 || id >= state.members.len() {
        return json!({
            "id": 0u32,
            "owner": 0u32,
            "tick": 0u32,
            "flags": 0u32,
            "normal": [0.0, 0.0, 0.0],
            "support": 0u32,
            "blocker": 0u32,
            "hits": 0u32,
            "total": 0u32,
            "requested": [0.0, 0.0, 0.0],
            "accepted": [0.0, 0.0, 0.0],
        });
    }
    let m = &state.members[id];
    let c = &state.reports[id];
    let mut requested = mul(m.request, DT);
    if m.owner == 0
        && m.body_kind == 2
        && (m.group as usize) < state.groups.len()
        && state.groups[m.group as usize].volume == 0
    {
        requested[1] = -0.002;
    }
    json!({
        "id": if m.actor_key == 0 { 0u32 } else { id as u32 },
        "owner": m.owner,
        "tick": c.tick,
        "flags": c.flags,
        "normal": c.normal,
        "support": c.support,
        "blocker": c.blocker,
        "hits": c.hits,
        "total": c.total,
        "requested": requested,
        "accepted": c.accepted,
    })
}
