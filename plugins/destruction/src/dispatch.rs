//! Two-phase topology handoff (`before` / `pre_physics`) and contact/lifecycle observation
//! (`after` / `post_physics`) directly over `world::Physics`.

use crate::contact;
use crate::damage;
use crate::events::{self, Event, Observations};
use crate::graph::{Graph, Layout, NONE, Owners, Poses};
use crate::schema::NodeComponent;
use crate::sets::{Flags, PartSet, Size};
use crate::sim::CollectionRuntime;
use crate::{AUTHORITY, CONFLICT, MALFORMED, MISSING, RANGE, STALE, entity_key};
use crate::{rank, timeline};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{BodyAction, BodyKind, ContactPhase};
use world::plugin::services::WaterField;
use world::{Physics, Terrain};

fn check_body(
    collection_id: &str,
    body_id: &str,
    mask: &PartSet,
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
    owners: &Owners,
    physics: &Physics,
    nodes: &BTreeMap<String, NodeComponent>,
) -> Result<(), u32> {
    for (row, mask) in g.masks.iter().enumerate() {
        let Some(id) = &g.pool[row] else {
            return Err(MALFORMED);
        };
        let slot = (g.n + row) as u32;
        let mut carried = 0;
        for part in owners.parts(slot) {
            if !mask.has(part) {
                return Err(CONFLICT);
            }
            carried += 1;
        }
        if carried != 0 && carried != mask.count() {
            return Err(CONFLICT);
        }
        check_body(&rt.id, id, mask, true, carried != 0, physics, nodes)?;
    }
    let mut own = PartSet::sized(g.n);
    for (i, id) in g.hold.iter().enumerate() {
        if let Some(id) = id {
            own.mark(i, true);
            check_body(
                &rt.id,
                id,
                &own,
                false,
                owners.slot[i] == i as u32,
                physics,
                nodes,
            )?;
            own.mark(i, false);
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
    pins: &PartSet,
    physics: &Physics,
) {
    let previous = g.owners(&rt.dispatch.now);
    let positions = Poses::read(rt, g, &next.owners, physics);
    let mut moved = PartSet::sized(g.n);
    let mut origin = vec![0u32; g.n];

    for k in plan
        .changed(&rt.links.failed)
        .iter()
        .take_while(|k| *k < g.b)
    {
        let Some([i, j]) = g.edge[k].map(|ends| ends.map(|i| i as usize)) else {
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
                kind: if broken {
                    events::BREAK
                } else {
                    events::REPAIR
                },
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
    for i in 0..g.n {
        let (before, body) = (previous.slot[i], next.owners.slot[i]);
        let anchored = previous_pins.has(i) != pins.has(i);
        if before == body && !anchored && !restoring.has(i) {
            continue;
        }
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
        } else if anchored {
            let pc = rt.dispatch.plan_pin_cause.get(i).copied().unwrap_or(0);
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
        if before == body {
            continue;
        }
        moved.mark(i, true);
        // One event for a loose body, from its lowest part.
        if body == NONE || next.supported.has(i) || next.owners.first(body) != Some(i) {
            continue;
        }
        let cause = next
            .owners
            .parts(body)
            .map(|k| origin[k])
            .find(|cause| *cause != 0)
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

    rt.dispatch.sleep.remove(&moved);
    rt.dispatch.landed.remove(&moved);
    rt.submerged.remove(&moved);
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
        verify(rt, g, &g.owners(&rt.dispatch.now), physics, nodes)?;
        rt.links.goal.clone_from(&rt.links.failed);
        let d = &mut rt.dispatch;
        d.plan.clone_from(&rt.links.failed);
        d.next.clone_from(&d.now);
        d.next_supported.clone_from(&d.supported);
        d.goal_pins.clone_from(&d.pins);
        d.plan_pins.clone_from(&d.pins);
        d.status = cancelled;
        d.last_code = cancelled;
        d.moved.clear();
        d.commit = 0;
        d.effective = 0;
        d.restoring.clear();
        d.abort = 0;
        d.last_affected = 0;
        d.last_tick = 0;
        return Ok(());
    }
    let failed = rt.dispatch.plan.clone();
    let pins = rt.dispatch.plan_pins.clone();
    let next = g.solve(&failed, &pins)?;
    if next.owners != g.owners(&rt.dispatch.next)
        || next.supported != rt.dispatch.next_supported
        || !next.cuts.is_empty()
    {
        return Err(CONFLICT);
    }
    verify(rt, g, &next.owners, physics, nodes)?;
    if !restoring.is_empty() {
        damage::finish_restore(rt, g, &restoring, tick, physics, terrain)?;
    }
    announce(rt, g, tick, &next, &failed, &pins, physics);
    rt.links.failed = failed;
    g.name(&next.owners, &mut rt.dispatch.now);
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
    let restore = !rt.dispatch.restoring.is_empty();
    let pending = rt.links.failed.difference_count(&rt.links.goal)
        + rt.dispatch.goal_pins.difference_count(&rt.dispatch.pins);
    rt.dispatch.pending = pending;
    if pending == 0 && !restore {
        return Ok(());
    }
    let mut step = if restore {
        rt.links.goal.clone()
    } else {
        g.next(&rt.links.failed, &rt.links.goal)
    };
    let next = g.solve(&step, &rt.dispatch.goal_pins)?;
    if !next.cuts.is_empty() {
        divide(rt, g, &next, &step, tick);
        for k in &next.cuts {
            step.mark(*k as usize, true);
            rt.links.goal.mark(*k as usize, true);
        }
        rt.dispatch.pending += next.cuts.len() as u32;
    }
    let d = &mut rt.dispatch;
    g.name(&next.owners, &mut d.next);
    d.next_supported = next.supported;
    d.plan = step;
    d.plan_pins.clone_from(&d.goal_pins);
    d.plan_pin_cause.clone_from(&d.pin_cause);
    d.effective = tick + 1;
    Ok(())
}

/// Record why the bonds between the bodies of a divided group break: for the same cause as the
/// first bond of this change, or else the first released anchor, that touched the group.
fn divide(rt: &mut CollectionRuntime, g: &Graph, next: &Layout, step: &Flags, tick: u32) {
    let mut cause = vec![0u32; g.n];
    let mut note = |part: usize, from: u32| {
        let group = next.group[part];
        if group != NONE && cause[group as usize] == 0 {
            cause[group as usize] = from;
        }
    };
    for k in step
        .changed(&rt.links.failed)
        .iter()
        .filter(|k| *k < g.b && step.has(*k))
    {
        g.edge[k]
            .into_iter()
            .flatten()
            .for_each(|part| note(part as usize, rt.links.cause[k]));
    }
    for part in rt
        .dispatch
        .pins
        .changed(&rt.dispatch.goal_pins)
        .iter()
        .take_while(|i| *i < g.n)
    {
        note(part, rt.dispatch.pin_cause[part]);
    }
    for k in next.cuts.iter().map(|k| *k as usize) {
        let Some([part, _]) = g.edge[k] else { continue };
        rt.links.at[k] = tick;
        rt.links.input[k] = 0.0;
        rt.links.weight[k] = 1.0;
        rt.links.cause[k] = cause[next.group[part as usize] as usize];
    }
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
    let g = rt.graph();
    let g = &*g;
    let waiting = rt.dispatch.effective;
    if rt.dispatch.state_tick == 0 {
        g.validate(&rt.links.threshold)?;
        let initial = g.solve(&rt.links.failed, &rt.dispatch.pins)?;
        if initial.owners != g.owners(&rt.dispatch.now)
            || initial.supported != rt.dispatch.supported
            || !initial.cuts.is_empty()
        {
            return Err(CONFLICT);
        }
        verify(rt, g, &initial.owners, physics, nodes)?;
        rt.dispatch.load = initial.count;
    }
    if waiting != 0 {
        if waiting != tick {
            return Err(STALE);
        }
        accept(rt, g, tick, physics, terrain, nodes)?;
    } else if !rt.dispatch.moved.is_empty() {
        rt.dispatch.moved.clear();
    }

    if !rt.dispatch.impulse_part.is_empty() {
        let target = &rt.dispatch.impulse_part;
        if !g.valid(target) || target.count() != 1 {
            return Err(RANGE);
        }
        if let Some(actor) = target.first().and_then(|i| rt.dispatch.now[i].as_ref()) {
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
        g.preflight(rt, &rt.links.goal, &PartSet::sized(g.n), false)?;
        rt.dispatch.goal_pins.clear();
    }

    if rt.dispatch.restoring.is_empty() {
        timeline::schedule(rt, g, tick);
    }
    propose(rt, g, tick)?;
    rt.dispatch.state_tick = tick;
    Ok(())
}

/// Post-physics step: observe sleep/wake transitions, rank contacts, emit CONTACT/LAND/ENTER
/// events, and accumulate normal contact impulses onto incident structural bonds.
pub fn after(
    rt: &mut CollectionRuntime,
    tick: u32,
    physics: &Physics,
    contacts: &contact::Index<'_>,
    water_field: Option<&dyn WaterField>,
    couple_ocean: bool,
    min_impact_floor: f32,
) -> Result<(), u32> {
    rt.normalize();
    let g = rt.graph();
    let g = &*g;
    let owners = g.owners(&rt.dispatch.now);
    let mut log = Observations::new(tick, Size::of(&rt.collection));
    let mut count = 0u32;
    let mut dropped = 0u32;
    let mut loads = contact::Impacts::new(rt, g, min_impact_floor);
    let mut overflow = 0u32;
    let splash_enabled =
        couple_ocean && water_field.is_some() && rt.debris.as_ref().is_some_and(|d| d.splash);
    let seconds = tick as f32 / world::HZ as f32;
    let any = |set: &PartSet, slot: u32| owners.parts(slot).any(|part| set.has(part));
    let mark = |set: &mut PartSet, slot: u32, yes: bool| {
        owners.parts(slot).for_each(|part| set.mark(part, yes));
    };

    for i in 0..g.n {
        let slot = owners.slot[i];
        if slot == NONE {
            return Err(MISSING);
        }
        if owners.first(slot) != Some(i) {
            continue;
        }
        let actor = g.body(slot).ok_or(MISSING)?;
        let body = physics.body(actor).ok_or(MISSING)?;
        let pose = physics.pose(actor).ok_or(MISSING)?;
        if !pose.enabled {
            return Err(CONFLICT);
        }
        let dynamic = body.kind == BodyKind::Dynamic;
        let base_event = Event {
            part: g.part_ids[i],
            material: rt.collection.material.get(i).copied().unwrap_or(0),
            point: pose.translation,
            ..Default::default()
        };

        if dynamic && pose.sleeping != any(&rt.dispatch.sleep, slot) {
            mark(&mut rt.dispatch.sleep, slot, pose.sleeping);
            let kind = if pose.sleeping {
                events::SLEEP
            } else {
                events::WAKE
            };
            log.push(&mut rt.history, Event { kind, ..base_event });
        }

        // Optional Ocean WaterField splash entry detection for dynamic fragments.
        if dynamic
            && splash_enabled
            && let Some(wf) = water_field
        {
            let pt = Vec3::from(pose.translation);
            let in_water = wf.sample(pt, seconds).is_some_and(|s| pt.y <= s.height);
            if in_water != any(&rt.submerged, slot) {
                mark(&mut rt.submerged, slot, in_water);
                if in_water {
                    log.push(
                        &mut rt.history,
                        Event {
                            kind: events::ENTER,
                            ..base_event
                        },
                    );
                }
            }
        }

        let Some(rows) = contacts.of(actor) else {
            continue;
        };
        let peer = |other: &str| g.slot(other).and_then(|slot| owners.first(slot));
        let mut total_for_actor = 0usize;
        let mut actor_contacts = Vec::with_capacity(rank::KEEP);
        for (event, other) in rows {
            total_for_actor += 1;
            if actor_contacts.len() < contact::PAGE {
                let sibling = peer(other);
                actor_contacts.push((event, other, sibling));
            }
        }
        if total_for_actor > contact::PAGE {
            overflow += 1;
        }

        let (mut chosen, omitted) = contact::choose(
            actor_contacts
                .iter()
                .map(|(event, _, sibling)| (*event, !dynamic && sibling.is_some())),
        );
        dropped += omitted;
        while chosen != 0 {
            let (contact_ev, other, sibling) = actor_contacts[chosen.trailing_zeros() as usize];
            chosen &= chosen - 1;
            if !dynamic && sibling.is_some() {
                continue;
            }
            let first = sibling.is_none_or(|j| owners.slot[j] == j as u32 || i < j);
            if first {
                count += 1;
            }
            let begin = contact_ev.phase == ContactPhase::Begin && first;
            let landing = dynamic
                && contact_ev.normal[1].abs() >= 0.55
                && contact_ev.point[1] <= pose.translation[1]
                && contact_ev.impulse > 0.0
                && !any(&rt.dispatch.landed, slot);
            if !begin && !landing {
                continue;
            }
            let member = loads.member(rt, g, &owners, slot, contact_ev.point, physics);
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
                let other = sibling
                    .map(|j| owners.slot[j])
                    .filter(|other| *other != slot);
                loads.add(
                    rt,
                    g,
                    &owners,
                    [Some(slot), other],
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
                mark(&mut rt.dispatch.landed, slot, true);
            }
        }
    }

    loads.finish(rt, g, tick);
    let appended = log.finish(&mut rt.history, &mut rt.contact_tail);
    rt.dispatch.contact_count = count;
    rt.dispatch.truncated = dropped;
    rt.dispatch.extra_contacts = appended;
    rt.dispatch.overflow_bodies = overflow;
    Ok(())
}
