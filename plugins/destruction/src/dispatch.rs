//! A proposal for the next script step becomes authoritative only alongside
//! the exact actor switch. A mismatch rolls back the physics and script tick.
use super::*;
use events::Event;
use graph::{take, Poses};

fn same(owners: &[u32; N], id: u32) -> u32 {
    let mut bits = 0;
    for i in 0..N {
        if owners[i] == id {
            bits |= 1 << i
        }
    }
    bits
}
fn check_body(
    collection: u32,
    body: u32,
    mask: u32,
    dynamic: bool,
    active: bool,
) -> Result<(), u32> {
    let x = psy::body(body).ok_or(MISSING)?;
    if (x.flags & psy::ENABLED != 0) != active {
        return Err(CONFLICT);
    }
    if x.kind
        != if dynamic {
            psy::DYNAMIC
        } else {
            psy::KINEMATIC
        }
    {
        return Err(MALFORMED);
    }
    if read(body, NODE, key("owner")) != collection || read(body, NODE, key("members")) != mask {
        return Err(AUTHORITY);
    }
    Ok(())
}

fn verify(g: &Graph, owners: &[u32; N]) -> Result<(), u32> {
    for i in 0..g.len {
        let mask = same(owners, g.pool[i]);
        if mask != 0 && mask != g.masks[i] {
            return Err(CONFLICT);
        }
        check_body(g.id, g.pool[i], g.masks[i], true, mask != 0)?;
    }
    for i in 0..g.n {
        if g.hold[i] != 0 {
            check_body(g.id, g.hold[i], 1 << i, false, owners[i] == g.hold[i])?;
        }
    }
    Ok(())
}

#[inline(never)]
fn announce(g: &Graph, tick: u32, next: &graph::Layout, plan: Flags, pins: u32) {
    let id = g.id;
    let previous = g.owners();
    let failed = Flags::load(id, key("failed"));
    let mut log = History::new(id, tick);
    let positions = Poses::read(g, next.owners);
    let part_ids: [u32; N] = rows(id, COLLECTION, key("part"));
    let local: [V; N] = rows(id, COLLECTION, key("local"));
    let materials: [u32; N] = rows(id, COLLECTION, key("material"));
    let centres: [V; B] = rows(id, LINKS, key("centre"));
    let kinds: [u32; B] = rows(id, LINKS, key("material"));
    let input: [f32; B] = rows(id, LINKS, key("input"));
    let weight: [f32; B] = rows(id, LINKS, key("weight"));
    let causes: [u32; B] = rows(id, LINKS, key("cause"));
    let mut detached = 0;
    let mut moved = 0;
    let mut origin = [0; N];
    let pin_causes: [u32; N] = rows(id, STATE, key("planPinCause"));
    for k in 0..g.b {
        if plan.has(k) == failed.has(k) {
            continue;
        }
        let mut edge = g.edge[k];
        let i = take(&mut edge);
        let j = take(&mut edge);
        let broken = plan.has(k);
        log.push(Event {
            kind: if broken {
                events::BREAK
            } else {
                events::REPAIR
            },
            part: part_ids[i],
            bond: g.bonds[k],
            point: positions.world(i, centres[k]),
            cause: causes[k],
            material: kinds[k],
            input: input[k],
            applied: input[k] * weight[k],
        });
        if broken {
            origin[i] = causes[k];
            origin[j] = causes[k];
        }
    }
    let previous_pins = read(id, STATE, key("pins"));
    let restoring = read(id, STATE, key("restoring"));
    for i in 0..g.n {
        let bit = 1 << i;
        let point = positions.world(i, local[i]);
        let event = Event {
            part: part_ids[i],
            point,
            material: materials[i],
            ..Default::default()
        };
        if restoring & bit != 0 {
            log.push(Event {
                kind: events::RESTORE,
                ..event
            });
        } else if (previous_pins ^ pins) & bit != 0 {
            origin[i] = pin_causes[i];
            log.push(Event {
                kind: events::ANCHOR,
                cause: pin_causes[i],
                applied: if pins & bit != 0 { 1. } else { 0. },
                ..event
            });
        }
        if previous[i] == next.owners[i] {
            continue;
        }
        moved |= bit;
        if next.supported & bit != 0 || detached & bit != 0 {
            continue;
        }
        let members = same(&next.owners, next.owners[i]);
        detached |= members;
        let cause = (0..g.n)
            .find_map(|k| {
                if members & (1 << k) != 0 && origin[k] != 0 {
                    Some(origin[k])
                } else {
                    None
                }
            })
            .unwrap_or(0);
        log.push(Event {
            kind: events::DETACH,
            cause,
            ..event
        });
    }
    put_u(
        id,
        STATE,
        key("sleep"),
        read(id, STATE, key("sleep")) & !moved,
    );
    put_u(
        id,
        STATE,
        key("landed"),
        read(id, STATE, key("landed")) & !moved,
    );
    put_u(id, STATE, key("moved"), moved);
    log.save();
}

fn accept(g: &Graph, tick: u32) -> Result<(), u32> {
    let id = g.id;
    if read(id, STATE, key("commit")) != tick {
        return Err(MISSING);
    }
    let cancelled = read(id, STATE, key("abort"));
    let restoring = read(id, STATE, key("restoring"));
    if cancelled != 0 {
        if restoring == 0 {
            return Err(CONFLICT);
        }
        let owners = g.owners();
        verify(g, &owners)?;
        let failed = Flags::load(id, key("failed"));
        let pins = read(id, STATE, key("pins"));
        failed.save(id, key("goal"));
        put(id, STATE, key("plan"), &failed.0);
        put(id, STATE, key("next"), &owners);
        put_u(
            id,
            STATE,
            key("nextSupported"),
            read(id, STATE, key("supported")),
        );
        put_u(id, STATE, key("goalPins"), pins);
        put_u(id, STATE, key("planPins"), pins);
        put_u(id, STATE, key("status"), cancelled);
        put_u(id, STATE, key("lastCode"), cancelled);
        for k in [
            key("moved"),
            key("commit"),
            key("effective"),
            key("restoring"),
            key("abort"),
            key("lastAffected"),
            key("lastTick"),
        ] {
            put_u(id, STATE, k, 0);
        }
        return Ok(());
    }
    let failed = Flags(rows(id, STATE, key("plan")));
    let pins = read(id, STATE, key("planPins"));
    let next = g.solve(failed, pins)?;
    if next.owners != g.planned() || next.supported != read(id, STATE, key("nextSupported")) {
        return Err(CONFLICT);
    }
    verify(g, &next.owners)?;
    if restoring != 0 {
        damage::finish_restore(g, restoring, tick)?
    }
    announce(g, tick, &next, failed, pins);
    failed.save(id, key("failed"));
    put(id, STATE, key("now"), &next.owners);
    put_u(id, STATE, key("load"), next.count);
    put_u(id, STATE, key("supported"), next.supported);
    put_u(id, STATE, key("pins"), pins);
    put_u(
        id,
        STATE,
        key("topology"),
        read(id, STATE, key("topology")) + 1,
    );
    put_u(id, STATE, key("restoring"), 0);
    put_u(id, STATE, key("effective"), 0);
    put_u(id, STATE, key("commit"), 0);
    Ok(())
}

fn propose(g: &Graph, tick: u32) -> Result<(), u32> {
    let id = g.id;
    let failed = Flags::load(id, key("failed"));
    let goal = Flags::load(id, key("goal"));
    let pins = read(id, STATE, key("goalPins"));
    let changing = pins ^ read(id, STATE, key("pins"));
    let restore = read(id, STATE, key("restoring")) != 0;
    let pending = failed.changed(goal).count() + changing.count_ones();
    put_u(id, STATE, key("pending"), pending);
    if pending == 0 && !restore {
        return Ok(());
    }
    let step = if restore { goal } else { g.next(failed, goal) };
    let next = g.solve(step, pins)?;
    put(id, STATE, key("next"), &next.owners);
    put_u(id, STATE, key("nextSupported"), next.supported);
    put(id, STATE, key("plan"), &step.0);
    put_u(id, STATE, key("planPins"), pins);
    put(
        id,
        STATE,
        key("planPinCause"),
        &rows::<u32, N>(id, STATE, key("pinCause")),
    );
    put_u(id, STATE, key("effective"), tick + 1);
    Ok(())
}

#[inline(never)]
pub fn before(id: u32, tick: u32) -> Result<(), u32> {
    let g = Graph::load(id);
    let waiting = read(id, STATE, key("effective"));
    if read(id, STATE, key("stateTick")) == 0 {
        g.validate()?;
        let initial = g.solve(Flags::load(id, key("failed")), read(id, STATE, key("pins")))?;
        if initial.owners != g.owners() || initial.supported != read(id, STATE, key("supported")) {
            return Err(CONFLICT);
        }
        verify(&g, &initial.owners)?;
        put_u(id, STATE, key("load"), initial.count);
    }
    if waiting != 0 {
        if waiting != tick {
            return Err(STALE);
        }
        accept(&g, tick)?;
    } else if read(id, STATE, key("moved")) != 0 {
        put_u(id, STATE, key("moved"), 0);
    }
    let impulse = read(id, STATE, key("impulsePart"));
    if impulse != 0 {
        if !g.valid(impulse) || impulse.count_ones() != 1 {
            return Err(RANGE);
        }
        let actor = g.owners()[impulse.trailing_zeros() as usize];
        let value = scalar(id, STATE, key("impulse"));
        let point = scalar(id, STATE, key("impulsePoint"));
        psy::impulse_at(actor, value, point);
        put_u(id, STATE, key("impulsePart"), 0);
    }
    let parent = read(id, COLLECTION, key("support"));
    if parent != 0 && !psy::body(parent).is_some_and(|x| x.flags & psy::ENABLED != 0) {
        g.preflight(Flags::load(id, key("goal")), 0, false)?;
        put_u(id, STATE, key("goalPins"), 0);
    }
    if read(id, STATE, key("restoring")) == 0 {
        timeline::schedule(&g, tick);
    }
    propose(&g, tick)?;
    put_u(id, STATE, key("stateTick"), tick);
    Ok(())
}

#[inline(never)]
pub fn after(id: u32, tick: u32) -> Result<(), u32> {
    let g = Graph::load(id);
    let owners = g.owners();
    let mut log = events::Observations::new(id, tick, g.n);
    let mut landed = read(id, STATE, key("landed"));
    let mut asleep = read(id, STATE, key("sleep"));
    let part: [u32; N] = rows(id, COLLECTION, key("part"));
    let material: [u32; N] = rows(id, COLLECTION, key("material"));
    let mut count = 0;
    let mut dropped = 0;
    let mut loads = contact::Impacts::new(&g);
    let mut seen = 0;
    let mut overflow = 0;
    let table = contact::OwnerMap::new(&owners[..g.n]);
    let mut contacts = [psy::Contact::default(); contact::PAGE];
    for i in 0..g.n {
        if seen & 1 << i != 0 {
            continue;
        }
        let actor = owners[i];
        let members = same(&owners, actor);
        seen |= members;
        let body = psy::body(actor).ok_or(MISSING)?;
        if body.flags & psy::ENABLED == 0 {
            return Err(CONFLICT);
        }
        let dynamic = body.kind == psy::DYNAMIC;
        let sleeping = body.flags & psy::SLEEPING != 0;
        let event = Event {
            part: part[i],
            material: material[i],
            point: body.translation,
            ..Default::default()
        };
        if dynamic && sleeping != (asleep & members != 0) {
            if sleeping {
                asleep |= members
            } else {
                asleep &= !members
            }
            log.push(Event {
                kind: if sleeping {
                    events::SLEEP
                } else {
                    events::WAKE
                },
                ..event
            });
        }
        let n = psy::contacts(actor, 0, &mut contacts);
        if n == contact::PAGE {
            let mut extra = [psy::Contact::default(); 1];
            overflow += (psy::contacts(actor, contact::PAGE, &mut extra) > 0) as u32;
        }
        if !dynamic {
            // Supported neighbours do not compete with external impacts.
            for c in &mut contacts[..n] {
                let other = if c.a == actor { c.b } else { c.a };
                if table.owner(&owners, other).is_some() {
                    c.sensor = 1
                }
            }
        }
        let (mut chosen, omitted) = contact::choose(&contacts[..n]);
        dropped += omitted;
        while chosen != 0 {
            let k = chosen.trailing_zeros() as usize;
            chosen &= chosen - 1;
            let contact = &contacts[k];
            let other = if contact.a == actor {
                contact.b
            } else {
                contact.a
            };
            let sibling = table.owner(&owners, other);
            // Adjacent supported leaves already touch at their structural
            // boundary. A kinematic contact between them is not an impact.
            if !dynamic && sibling.is_some() {
                continue;
            }
            let first = sibling.is_none_or(|j| owners[j] == g.hold[j] || i < j);
            if first {
                count += 1
            }
            let begin = contact.phase == psy::BEGIN && first;
            let landing = dynamic
                && landed & members == 0
                && contact.normal[1].abs() >= 0.55
                && contact.point[1] <= body.translation[1]
                && contact.impulse > 0.;
            if !begin && !landing {
                continue;
            }
            let member = loads.member(&g, &owners, members, contact.point);
            let hit = Event {
                point: contact.point,
                input: contact.impulse,
                cause: other,
                part: part[member],
                material: material[member],
                ..event
            };
            if begin {
                log.push(Event {
                    kind: events::CONTACT,
                    ..hit
                });
                loads.add(&g, &owners, i, sibling, contact.point, contact.impulse);
            }
            if landing {
                log.push(Event {
                    kind: events::LAND,
                    ..hit
                });
                landed |= members;
            }
        }
    }
    loads.finish(&g, tick);
    let appended = log.save();
    put_u(id, STATE, key("contactCount"), count);
    put_u(id, STATE, key("truncated"), dropped);
    put_u(id, STATE, key("extraContacts"), appended);
    put_u(id, STATE, key("overflowBodies"), overflow);
    put_u(id, STATE, key("landed"), landed);
    put_u(id, STATE, key("sleep"), asleep);
    Ok(())
}
