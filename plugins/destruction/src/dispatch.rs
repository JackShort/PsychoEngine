//! Two-phase topology handoff (`before` / `pre_physics`) and contact/lifecycle observation
//! (`after` / `post_physics`) directly over `world::Physics`.

use crate::contact;
use crate::damage;
use crate::events::{self, Event, Observations};
use crate::graph::{Flags, Graph, Layout, Poses, take};
use crate::schema::NodeComponent;
use crate::sim::CollectionRuntime;
use crate::timeline;
use crate::{AUTHORITY, CONFLICT, MALFORMED, MISSING, N, RANGE, STALE, entity_key};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{BodyAction, BodyKind, ContactEvent, ContactPhase};
use world::plugin::services::WaterField;
use world::{Physics, Terrain};

fn same_owner_bits(owners: &[Option<String>; N], actor: &str) -> u32 {
    let mut bits = 0u32;
    for (i, o) in owners.iter().enumerate() {
        if o.as_deref() == Some(actor) {
            bits |= 1u32 << i;
        }
    }
    bits
}

fn check_body(
    collection_id: &str,
    body_id: &str,
    mask: u32,
    dynamic: bool,
    active: bool,
    physics: &Physics,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    let body = physics.body(body_id).ok_or(MISSING)?;
    let pose = physics.pose(body_id).ok_or(MISSING)?;
    if pose.enabled != active {
        return Err(CONFLICT);
    }
    let expected_kind = if dynamic {
        BodyKind::Dynamic
    } else {
        BodyKind::Kinematic
    };
    if body.kind != expected_kind {
        return Err(MALFORMED);
    }
    let node = nodes.get(body_id).ok_or(AUTHORITY)?;
    if node.owner.as_deref() != Some(collection_id) || node.members != mask {
        return Err(AUTHORITY);
    }
    Ok(())
}

fn verify(
    rt: &CollectionRuntime,
    g: &Graph,
    owners: &[Option<String>; N],
    physics: &Physics,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    for i in 0..g.len {
        let Some(ref pool_id) = g.pool[i] else {
            return Err(MALFORMED);
        };
        let mask = same_owner_bits(owners, pool_id);
        if mask != 0 && mask != g.masks[i] {
            return Err(CONFLICT);
        }
        check_body(&rt.id, pool_id, g.masks[i], true, mask != 0, physics, nodes)?;
    }
    for i in 0..g.n {
        if let Some(ref hold_id) = g.hold[i] {
            check_body(
                &rt.id,
                hold_id,
                1u32 << i,
                false,
                owners[i].as_deref() == Some(hold_id.as_str()),
                physics,
                nodes,
            )?;
        }
    }
    Ok(())
}

fn announce(
    rt: &mut CollectionRuntime,
    g: &Graph,
    tick: u32,
    next: &Layout,
    plan: Flags,
    pins: u32,
    physics: &Physics,
) {
    let previous = rt.now_owners();
    let failed = Flags(rt.links.failed);
    let positions = Poses::read(rt, &next.owners, physics);
    let mut detached = 0u32;
    let mut moved = 0u32;
    let mut origin = [0u32; N];
    let pin_causes = rt.dispatch.plan_pin_cause.clone();

    for k in 0..g.b {
        if plan.has(k) == failed.has(k) {
            continue;
        }
        let mut edge = g.edge[k];
        let i = take(&mut edge);
        let j = take(&mut edge);
        let broken = plan.has(k);
        let cause = rt.links.cause.get(k).copied().unwrap_or(0);
        let inp = rt.links.input.get(k).copied().unwrap_or(0.0);
        let w = rt.links.weight.get(k).copied().unwrap_or(0.0);
        let centre = rt.links.centre.get(k).copied().unwrap_or([0.0; 3]);
        let mat = rt.links.material.get(k).copied().unwrap_or(0);
        events::push_regular(
            &mut rt.history,
            tick,
            Event {
                kind: if broken { events::BREAK } else { events::REPAIR },
                part: g.part_ids[i],
                bond: g.bonds[k],
                point: positions.world(i, centre),
                cause,
                material: mat,
                input: inp,
                applied: inp * w,
            },
        );
        if broken {
            origin[i] = cause;
            origin[j] = cause;
        }
    }

    let previous_pins = rt.dispatch.pins;
    let restoring = rt.dispatch.restoring;
    for i in 0..g.n {
        let bit = 1u32 << i;
        let local = rt.collection.local.get(i).copied().unwrap_or([0.0; 3]);
        let point = positions.world(i, local);
        let mat = rt.collection.material.get(i).copied().unwrap_or(0);
        let base_event = Event {
            part: g.part_ids[i],
            point,
            material: mat,
            ..Default::default()
        };
        if restoring & bit != 0 {
            events::push_regular(
                &mut rt.history,
                tick,
                Event {
                    kind: events::RESTORE,
                    ..base_event
                },
            );
        } else if (previous_pins ^ pins) & bit != 0 {
            let pc = pin_causes.get(i).copied().unwrap_or(0);
            origin[i] = pc;
            events::push_regular(
                &mut rt.history,
                tick,
                Event {
                    kind: events::ANCHOR,
                    cause: pc,
                    applied: if pins & bit != 0 { 1.0 } else { 0.0 },
                    ..base_event
                },
            );
        }
        if previous[i] == next.owners[i] {
            continue;
        }
        moved |= bit;
        if next.supported & bit != 0 || detached & bit != 0 {
            continue;
        }
        let Some(ref next_actor) = next.owners[i] else {
            continue;
        };
        let members = same_owner_bits(&next.owners, next_actor);
        detached |= members;
        let cause = (0..g.n)
            .find_map(|k| {
                if members & (1u32 << k) != 0 && origin[k] != 0 {
                    Some(origin[k])
                } else {
                    None
                }
            })
            .unwrap_or(0);
        events::push_regular(
            &mut rt.history,
            tick,
            Event {
                kind: events::DETACH,
                cause,
                ..base_event
            },
        );
    }

    rt.dispatch.sleep &= !moved;
    rt.dispatch.landed &= !moved;
    rt.submerged &= !moved;
    rt.dispatch.moved = moved;
}

fn accept(
    rt: &mut CollectionRuntime,
    g: &Graph,
    tick: u32,
    physics: &Physics,
    terrain: &Terrain,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    if rt.dispatch.commit != tick {
        return Err(MISSING);
    }
    let cancelled = rt.dispatch.abort;
    let restoring = rt.dispatch.restoring;
    if cancelled != 0 {
        if restoring == 0 {
            return Err(CONFLICT);
        }
        let owners = rt.now_owners();
        verify(rt, g, &owners, physics, nodes)?;
        let failed = rt.links.failed;
        let pins = rt.dispatch.pins;
        rt.links.goal = failed;
        rt.dispatch.plan = failed;
        rt.dispatch.next = owners.to_vec();
        rt.dispatch.next_supported = rt.dispatch.supported;
        rt.dispatch.goal_pins = pins;
        rt.dispatch.plan_pins = pins;
        rt.dispatch.status = cancelled;
        rt.dispatch.last_code = cancelled;
        rt.dispatch.moved = 0;
        rt.dispatch.commit = 0;
        rt.dispatch.effective = 0;
        rt.dispatch.restoring = 0;
        rt.dispatch.abort = 0;
        rt.dispatch.last_affected = 0;
        rt.dispatch.last_tick = 0;
        return Ok(());
    }
    let failed = Flags(rt.dispatch.plan);
    let pins = rt.dispatch.plan_pins;
    let next = g.solve(failed, pins)?;
    if next.owners != rt.next_owners() || next.supported != rt.dispatch.next_supported {
        return Err(CONFLICT);
    }
    verify(rt, g, &next.owners, physics, nodes)?;
    if restoring != 0 {
        damage::finish_restore(rt, g, restoring, tick, physics, terrain)?;
    }
    announce(rt, g, tick, &next, failed, pins, physics);
    rt.links.failed = failed.0;
    rt.dispatch.now = next.owners.to_vec();
    rt.dispatch.load = next.count;
    rt.dispatch.supported = next.supported;
    rt.dispatch.pins = pins;
    rt.dispatch.topology = rt.dispatch.topology.wrapping_add(1);
    rt.dispatch.restoring = 0;
    rt.dispatch.effective = 0;
    rt.dispatch.commit = 0;
    Ok(())
}

fn propose(rt: &mut CollectionRuntime, g: &Graph, tick: u32) -> Result<(), u32> {
    let failed = Flags(rt.links.failed);
    let goal = Flags(rt.links.goal);
    let pins = rt.dispatch.goal_pins;
    let changing = pins ^ rt.dispatch.pins;
    let restore = rt.dispatch.restoring != 0;
    let pending = failed.changed(goal).count() + changing.count_ones();
    rt.dispatch.pending = pending;
    if pending == 0 && !restore {
        return Ok(());
    }
    let step = if restore { goal } else { g.next(failed, goal) };
    let next = g.solve(step, pins)?;
    rt.dispatch.next = next.owners.to_vec();
    rt.dispatch.next_supported = next.supported;
    rt.dispatch.plan = step.0;
    rt.dispatch.plan_pins = pins;
    rt.dispatch.plan_pin_cause = rt.dispatch.pin_cause.clone();
    rt.dispatch.effective = tick + 1;
    Ok(())
}

/// Pre-physics step: validate/commit handoffs, apply queued impulses, tick scheduled fields,
/// and propose the next rate-bounded topology transition.
pub fn before(
    rt: &mut CollectionRuntime,
    tick: u32,
    physics: &mut Physics,
    terrain: &Terrain,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    rt.normalize();
    let g = Graph::from_runtime(rt);
    let waiting = rt.dispatch.effective;
    if rt.dispatch.state_tick == 0 {
        g.validate()?;
        let initial = g.solve(Flags(rt.links.failed), rt.dispatch.pins)?;
        if initial.owners != rt.now_owners() || initial.supported != rt.dispatch.supported {
            return Err(CONFLICT);
        }
        verify(rt, &g, &initial.owners, physics, nodes)?;
        rt.dispatch.load = initial.count;
    }
    if waiting != 0 {
        if waiting != tick {
            return Err(STALE);
        }
        accept(rt, &g, tick, physics, terrain, nodes)?;
    } else if rt.dispatch.moved != 0 {
        rt.dispatch.moved = 0;
    }

    let impulse = rt.dispatch.impulse_part;
    if impulse != 0 {
        if !g.valid(impulse) || impulse.count_ones() != 1 {
            return Err(RANGE);
        }
        let owners = rt.now_owners();
        if let Some(ref actor) = owners[impulse.trailing_zeros() as usize] {
            let value = rt.dispatch.impulse;
            let point = rt.dispatch.impulse_point;
            physics
                .apply(
                    actor,
                    BodyAction::ImpulseAt {
                        impulse: value,
                        point,
                    },
                )
                .map_err(|_| RANGE)?;
        }
        rt.dispatch.impulse_part = 0;
    }

    if let Some(ref parent) = rt.collection.support
        && !physics.pose(parent).is_some_and(|x| x.enabled)
    {
        g.preflight(rt, Flags(rt.links.goal), 0, false)?;
        rt.dispatch.goal_pins = 0;
    }

    if rt.dispatch.restoring == 0 {
        timeline::schedule(rt, &g, tick);
    }
    propose(rt, &g, tick)?;
    rt.dispatch.state_tick = tick;
    Ok(())
}

/// Post-physics step: observe sleep/wake transitions, rank contacts, emit CONTACT/LAND/ENTER
/// events, and accumulate normal contact impulses onto incident structural bonds.
pub fn after(
    rt: &mut CollectionRuntime,
    tick: u32,
    physics: &Physics,
    water_field: Option<&dyn WaterField>,
    couple_ocean: bool,
    min_impact_floor: f32,
) -> Result<(), u32> {
    rt.normalize();
    let g = Graph::from_runtime(rt);
    let owners = rt.now_owners();
    let mut log = Observations::new(tick, g.n);
    let mut landed = rt.dispatch.landed;
    let mut asleep = rt.dispatch.sleep;
    let mut submerged = rt.submerged;
    let mut count = 0u32;
    let mut dropped = 0u32;
    let mut loads = contact::Impacts::new(rt, &g, min_impact_floor);
    let mut seen = 0u32;
    let mut overflow = 0u32;
    let all_events = physics.events();
    let splash_enabled = couple_ocean
        && water_field.is_some()
        && rt.debris.as_ref().is_some_and(|d| d.splash);
    let seconds = tick as f32 / world::HZ as f32;

    let mut actor_contacts: Vec<(&ContactEvent, bool)> = Vec::with_capacity(contact::PAGE);

    for i in 0..g.n {
        if seen & (1u32 << i) != 0 {
            continue;
        }
        let Some(ref actor) = owners[i] else {
            return Err(MISSING);
        };
        let members = same_owner_bits(&owners, actor);
        seen |= members;

        let body = physics.body(actor).ok_or(MISSING)?;
        let pose = physics.pose(actor).ok_or(MISSING)?;
        if !pose.enabled {
            return Err(CONFLICT);
        }
        let dynamic = body.kind == BodyKind::Dynamic;
        let sleeping = pose.sleeping;
        let part_i = g.part_ids[i];
        let mat_i = rt.collection.material.get(i).copied().unwrap_or(0);
        let base_event = Event {
            part: part_i,
            material: mat_i,
            point: pose.translation,
            ..Default::default()
        };

        if dynamic && sleeping != (asleep & members != 0) {
            if sleeping {
                asleep |= members;
            } else {
                asleep &= !members;
            }
            log.push(
                &mut rt.history,
                Event {
                    kind: if sleeping { events::SLEEP } else { events::WAKE },
                    ..base_event
                },
            );
        }

        // Optional Ocean WaterField splash entry detection for dynamic fragments.
        if dynamic && splash_enabled {
            if let Some(wf) = water_field {
                let pt = Vec3::from(pose.translation);
                let in_water = wf
                    .sample(pt, seconds)
                    .is_some_and(|s| pt.y <= s.height);
                if in_water && (submerged & members == 0) {
                    submerged |= members;
                    log.push(
                        &mut rt.history,
                        Event {
                            kind: events::ENTER,
                            ..base_event
                        },
                    );
                } else if !in_water && (submerged & members != 0) {
                    submerged &= !members;
                }
            }
        }

        actor_contacts.clear();
        let mut total_for_actor = 0usize;
        for c in all_events {
            if c.a == *actor || c.b == *actor {
                total_for_actor += 1;
                if actor_contacts.len() < contact::PAGE {
                    let other = if c.a == *actor { &c.b } else { &c.a };
                    let sibling_ignore =
                        !dynamic && contact::find_owner_part(&owners[..g.n], other).is_some();
                    actor_contacts.push((c, sibling_ignore));
                }
            }
        }
        if total_for_actor > contact::PAGE {
            overflow += 1;
        }

        let (mut chosen, omitted) = contact::choose(&actor_contacts);
        dropped += omitted;
        while chosen != 0 {
            let k = chosen.trailing_zeros() as usize;
            chosen &= chosen - 1;
            let (contact_ev, _) = actor_contacts[k];
            let other = if contact_ev.a == *actor {
                contact_ev.b.as_str()
            } else {
                contact_ev.a.as_str()
            };
            let sibling = contact::find_owner_part(&owners[..g.n], other);
            if !dynamic && sibling.is_some() {
                continue;
            }
            let first = sibling.is_none_or(|j| owners[j] == g.hold[j] || i < j);
            if first {
                count += 1;
            }
            let begin = contact_ev.phase == ContactPhase::Begin && first;
            let landing = dynamic
                && landed & members == 0
                && contact_ev.normal[1].abs() >= 0.55
                && contact_ev.point[1] <= pose.translation[1]
                && contact_ev.impulse > 0.0;
            if !begin && !landing {
                continue;
            }
            let member = loads.member(rt, &owners, members, contact_ev.point, physics);
            let hit = Event {
                point: contact_ev.point,
                input: contact_ev.impulse,
                cause: entity_key(other),
                part: g.part_ids[member],
                material: rt.collection.material.get(member).copied().unwrap_or(0),
                ..base_event
            };
            if begin {
                log.push(
                    &mut rt.history,
                    Event {
                        kind: events::CONTACT,
                        ..hit
                    },
                );
                loads.add(
                    rt,
                    &g,
                    &owners,
                    i,
                    sibling,
                    contact_ev.point,
                    contact_ev.impulse,
                    physics,
                );
            }
            if landing {
                log.push(
                    &mut rt.history,
                    Event {
                        kind: events::LAND,
                        ..hit
                    },
                );
                landed |= members;
            }
        }
    }

    loads.finish(rt, &g, tick);
    let appended = log.finish(&mut rt.history, &mut rt.contact_tail);
    rt.dispatch.contact_count = count;
    rt.dispatch.truncated = dropped;
    rt.dispatch.extra_contacts = appended;
    rt.dispatch.overflow_bodies = overflow;
    rt.dispatch.landed = landed;
    rt.dispatch.sleep = asleep;
    rt.submerged = submerged;
    Ok(())
}
