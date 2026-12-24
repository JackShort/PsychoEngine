//! Two-phase topology handoff (`before` / `pre_physics`) and contact/lifecycle observation
//! (`after` / `post_physics`) directly over `world::Physics`.

use crate::contact;
use crate::damage;
use crate::events::{self, Event, Observations};
use crate::graph::{BitSet, Flags, Graph, Layout, Poses};
use crate::schema::NodeComponent;
use crate::sim::CollectionRuntime;
use crate::timeline;
use crate::{AUTHORITY, CONFLICT, MALFORMED, MISSING, RANGE, STALE, entity_key};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{BodyAction, BodyKind, ContactEvent, ContactPhase};
use world::plugin::services::WaterField;
use world::{Physics, Terrain};

fn same_owner_bits(owners: &[Option<String>], actor: &str) -> BitSet {
    let mut bits = BitSet::new();
    for (i, o) in owners.iter().enumerate() {
        if o.as_deref() == Some(actor) {
            bits.insert(i);
        }
    }
    bits
}

fn check_body(
    collection_id: &str,
    body_id: &str,
    mask: &BitSet,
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
    if node.owner.as_deref() != Some(collection_id) || node.members != *mask {
        return Err(AUTHORITY);
    }
    Ok(())
}

fn verify(
    rt: &CollectionRuntime,
    g: &Graph,
    owners: &[Option<String>],
    physics: &Physics,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    for i in 0..g.len {
        let Some(ref pool_id) = g.pool[i] else {
            return Err(MALFORMED);
        };
        let mask = same_owner_bits(owners, pool_id);
        if !mask.is_empty() && mask != g.masks[i] {
            return Err(CONFLICT);
        }
        check_body(
            &rt.id,
            pool_id,
            &g.masks[i],
            true,
            !mask.is_empty(),
            physics,
            nodes,
        )?;
    }
    for i in 0..g.n {
        if let Some(ref hold_id) = g.hold[i] {
            let bit = BitSet::from_bit(i);
            check_body(
                &rt.id,
                hold_id,
                &bit,
                false,
                owners.get(i).and_then(|o| o.as_deref()) == Some(hold_id.as_str()),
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
    plan: &Flags,
    pins: &BitSet,
    physics: &Physics,
) {
    let previous = rt.now_owners();
    let failed = &rt.links.failed;
    let positions = Poses::read(rt, &next.owners, physics);
    let mut detached = BitSet::new();
    let mut moved = BitSet::new();
    let mut origin = vec![0u32; g.n];
    let pin_causes = rt.dispatch.plan_pin_cause.clone();

    for k in 0..g.b {
        if plan.has(k) == failed.has(k) {
            continue;
        }
        let Some((i, j)) = g.edge[k].pair() else {
            continue;
        };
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

    let previous_pins = rt.dispatch.pins.clone();
    let restoring = rt.dispatch.restoring.clone();
    let pin_diff = previous_pins.symmetric_difference(pins);
    for i in 0..g.n {
        let local = rt.collection.local.get(i).copied().unwrap_or([0.0; 3]);
        let point = positions.world(i, local);
        let mat = rt.collection.material.get(i).copied().unwrap_or(0);
        let base_event = Event {
            part: g.part_ids[i],
            point,
            material: mat,
            ..Default::default()
        };
        if restoring.has(i) {
            events::push_regular(
                &mut rt.history,
                tick,
                Event {
                    kind: events::RESTORE,
                    ..base_event
                },
            );
        } else if pin_diff.has(i) {
            let pc = pin_causes.get(i).copied().unwrap_or(0);
            origin[i] = pc;
            events::push_regular(
                &mut rt.history,
                tick,
                Event {
                    kind: events::ANCHOR,
                    cause: pc,
                    applied: if pins.has(i) { 1.0 } else { 0.0 },
                    ..base_event
                },
            );
        }
        if previous[i] == next.owners[i] {
            continue;
        }
        moved.insert(i);
        if next.supported.has(i) || detached.has(i) {
            continue;
        }
        let Some(ref next_actor) = next.owners[i] else {
            continue;
        };
        let members = same_owner_bits(&next.owners, next_actor);
        detached.union_with(&members);
        let cause = members
            .iter()
            .find_map(|k| (origin[k] != 0).then_some(origin[k]))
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

    rt.dispatch.sleep.difference_with(&moved);
    rt.dispatch.landed.difference_with(&moved);
    rt.submerged.difference_with(&moved);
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
    let restoring = rt.dispatch.restoring.clone();
    if cancelled != 0 {
        if restoring.is_empty() {
            return Err(CONFLICT);
        }
        let owners = rt.now_owners();
        verify(rt, g, &owners, physics, nodes)?;
        let failed = rt.links.failed.clone();
        let pins = rt.dispatch.pins.clone();
        rt.links.goal = failed.clone();
        rt.dispatch.plan = failed;
        rt.dispatch.next = owners;
        rt.dispatch.next_supported = rt.dispatch.supported.clone();
        rt.dispatch.goal_pins = pins.clone();
        rt.dispatch.plan_pins = pins;
        rt.dispatch.status = cancelled;
        rt.dispatch.last_code = cancelled;
        rt.dispatch.moved.clear();
        rt.dispatch.commit = 0;
        rt.dispatch.effective = 0;
        rt.dispatch.restoring.clear();
        rt.dispatch.abort = 0;
        rt.dispatch.last_affected = 0;
        rt.dispatch.last_tick = 0;
        return Ok(());
    }
    let failed = rt.dispatch.plan.clone();
    let pins = rt.dispatch.plan_pins.clone();
    let next = g.solve(&failed, &pins)?;
    if next.owners != rt.next_owners() || next.supported != rt.dispatch.next_supported {
        return Err(CONFLICT);
    }
    verify(rt, g, &next.owners, physics, nodes)?;
    if !restoring.is_empty() {
        damage::finish_restore(rt, g, &restoring, tick, physics, terrain)?;
    }
    announce(rt, g, tick, &next, &failed, &pins, physics);
    rt.links.failed = failed;
    rt.dispatch.now = next.owners;
    rt.dispatch.load = next.count;
    rt.dispatch.supported = next.supported;
    rt.dispatch.pins = pins;
    rt.dispatch.topology = rt.dispatch.topology.wrapping_add(1);
    rt.dispatch.restoring.clear();
    rt.dispatch.effective = 0;
    rt.dispatch.commit = 0;
    Ok(())
}

fn propose(rt: &mut CollectionRuntime, g: &Graph, tick: u32) -> Result<(), u32> {
    let failed = &rt.links.failed;
    let goal = &rt.links.goal;
    let pins = &rt.dispatch.goal_pins;
    let changing = pins.symmetric_difference(&rt.dispatch.pins);
    let restore = !rt.dispatch.restoring.is_empty();
    let pending = failed.changed(goal).count() + changing.count();
    rt.dispatch.pending = pending;
    if pending == 0 && !restore {
        return Ok(());
    }
    let step = if restore {
        goal.clone()
    } else {
        g.next(failed, goal)
    };
    let next = g.solve(&step, pins)?;
    rt.dispatch.next = next.owners;
    rt.dispatch.next_supported = next.supported;
    rt.dispatch.plan = step;
    rt.dispatch.plan_pins = pins.clone();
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
        let initial = g.solve(&rt.links.failed, &rt.dispatch.pins)?;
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
    } else if !rt.dispatch.moved.is_empty() {
        rt.dispatch.moved.clear();
    }

    let impulse = rt.dispatch.impulse_part.clone();
    if !impulse.is_empty() {
        if !g.valid(&impulse) || impulse.count() != 1 {
            return Err(RANGE);
        }
        let owners = rt.now_owners();
        if let Some(idx) = impulse.first()
            && let Some(ref actor) = owners[idx]
        {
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
        rt.dispatch.impulse_part.clear();
    }

    if let Some(ref parent) = rt.collection.support
        && !physics.pose(parent).is_some_and(|x| x.enabled)
    {
        let goal = rt.links.goal.clone();
        let empty = BitSet::new();
        g.preflight(rt, &goal, &empty, false)?;
        rt.dispatch.goal_pins.clear();
    }

    if rt.dispatch.restoring.is_empty() {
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
    let mut landed = rt.dispatch.landed.clone();
    let mut asleep = rt.dispatch.sleep.clone();
    let mut submerged = rt.submerged.clone();
    let mut count = 0u32;
    let mut dropped = 0u32;
    let mut loads = contact::Impacts::new(rt, &g, min_impact_floor);
    let mut seen = vec![false; g.n];
    let mut overflow = 0u32;
    let all_events = physics.events();
    let splash_enabled = couple_ocean
        && water_field.is_some()
        && rt.debris.as_ref().is_some_and(|d| d.splash);
    let seconds = tick as f32 / world::HZ as f32;

    let mut actor_contacts: Vec<(&ContactEvent, bool)> = Vec::with_capacity(contact::PAGE);

    for i in 0..g.n {
        if seen[i] {
            continue;
        }
        let Some(ref actor) = owners[i] else {
            return Err(MISSING);
        };
        let members = same_owner_bits(&owners, actor);
        for m in members.iter() {
            seen[m] = true;
        }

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

        if dynamic && sleeping != asleep.intersects(&members) {
            if sleeping {
                asleep.union_with(&members);
            } else {
                asleep.difference_with(&members);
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
                let in_water = wf.sample(pt, seconds).is_some_and(|s| pt.y <= s.height);
                if in_water && !submerged.intersects(&members) {
                    submerged.union_with(&members);
                    log.push(
                        &mut rt.history,
                        Event {
                            kind: events::ENTER,
                            ..base_event
                        },
                    );
                } else if !in_water && submerged.intersects(&members) {
                    submerged.difference_with(&members);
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
                && !landed.intersects(&members)
                && contact_ev.normal[1].abs() >= 0.55
                && contact_ev.point[1] <= pose.translation[1]
                && contact_ev.impulse > 0.0;
            if !begin && !landing {
                continue;
            }
            let member = loads.member(rt, &owners, &members, contact_ev.point, physics);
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
                landed.union_with(&members);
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
