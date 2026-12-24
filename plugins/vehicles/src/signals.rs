//! Vehicle ownership, event ring buffer, post-physics kinematics, telemetry,
//! runtime tuning/detach/activate edits, fleet batching, and budget queries.

use crate::ground::StepReport;
use crate::math::{Axes, BodySnapshot, Q, StepFrame, norm_f32, norm_q, norm_v, sqrt_f32};
use crate::schema::{
    MAX_EVENTS, MAX_FLEET_BATCH, VehicleEntry, VehiclesConfig, event_kind, part_kind,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Append one event into the vehicle's dynamic ring buffer (retaining up to `MAX_EVENTS`).
pub fn push_event(entry: &mut VehicleEntry, kind: u32, part: u32, tick: u32) {
    let seq = entry.runtime.sequence.wrapping_add(1);
    let row = [seq as f32, kind as f32, part as f32, tick as f32];
    if entry.runtime.events.len() >= MAX_EVENTS {
        entry.runtime.events.remove(0);
    }
    entry.runtime.events.push(row);
    entry.runtime.sequence = seq;
}

/// Page one event after `after` cursor from the vehicle's event ring buffer.
pub fn events_query_json(entry: &VehicleEntry, after: u32) -> Value {
    let top = entry.runtime.sequence;
    let retained = entry.runtime.events.len() as u32;
    let floor = top.saturating_sub(retained);
    let next = after.max(floor);
    let found = next < top;
    let [seq, kind, part, tick] = if found {
        entry
            .runtime
            .events
            .get((next - floor) as usize)
            .copied()
            .unwrap_or([0.0; 4])
    } else {
        [0.0; 4]
    };
    json!({
        "found": found,
        "sequence": seq as u32,
        "id": part as u32,
        "kind": kind as u32,
        "tick": tick as u32,
        "more": found && next + 1 < top,
        "truncated": after < floor,
    })
}

/// Compute aggregate demand and configured budget bounds across all active vehicles.
pub fn budget_query_json(
    vehicles: &BTreeMap<String, VehicleEntry>,
    cfg: &VehiclesConfig,
    tick: u32,
) -> Value {
    let n = vehicles.len();
    let (mut wheels, mut parts, mut probes) = (0usize, 0usize, 0usize);
    for entry in vehicles.values() {
        let count = entry.vehicle.count as usize;
        let (mounted, hover) = entry
            .parts
            .as_ref()
            .map_or((0, 0), |p| (p.config.count as usize, p.config.hover_count()));
        wheels += count;
        parts += mounted;
        probes += count + hover;
    }
    let fuel = (n as u64) * 22_500 + (wheels as u64) * 12_500 + (parts as u64) * 4_200;
    let b = &cfg.budgets;
    let within = n <= b.max_vehicles && probes <= b.max_probes && fuel <= b.max_fuel;
    json!({
        "tick": tick,
        "vehicles": n as u32,
        "parts": parts as u32,
        "wheels": wheels as u32,
        "probes": probes as u32,
        "maxVehicles": b.max_vehicles as u32,
        "maxParts": b.max_parts as u32,
        "maxWheels": b.max_wheels as u32,
        "maxProbes": b.max_probes as u32,
        "estimatedFuel": fuel as u32,
        "withinBounds": within,
    })
}

/// Record pre-physics airtime/touchdown/contact-loss events and baseline velocity.
pub fn pre(entry: &mut VehicleEntry, b: &BodySnapshot, frame: &StepFrame, out: &StepReport, ids: &[u32]) {
    let ready = entry.runtime.ready;
    let old_contacts = entry.runtime.contacts;
    let mut air = if !ready {
        [0.0; 4]
    } else {
        entry.runtime.landing
    };
    air[1] = 0.0;
    if out.contacts == 0 {
        air[0] += frame.dt;
    } else {
        if ready && old_contacts == 0 {
            air[1] = out.forces.iter().map(|r| r[2]).sum::<f32>() * frame.dt;
            air[2] = air[0];
            air[3] = air[1];
            push_event(entry, event_kind::TOUCHDOWN, 0, frame.tick);
        }
        air[0] = 0.0;
    }
    if ready && old_contacts != 0 {
        let count = (entry.vehicle.count as usize)
            .min(entry.runtime.support.len())
            .min(out.support.len())
            .min(ids.len());
        let last_support = entry.runtime.support[..count].to_vec();
        for i in 0..count {
            if last_support[i] != 0 && out.support[i] == 0 && (out.contact_limit[i] & 1 == 0) {
                push_event(entry, event_kind::CONTACT_LOST, ids[i], frame.tick);
            }
        }
    }
    let wet0 = out.wet.first().copied().unwrap_or(0.0);
    entry.runtime.previous = norm_q([b.velocity.x, b.velocity.y, b.velocity.z, wet0]);
    entry.runtime.tick = frame.tick;
    entry.runtime.assisted = norm_q(out.assisted);
    entry.runtime.landing = norm_q(air);
}

/// Derive post-integration local accelerations, proper-G, angular rates, and turn radius.
pub fn post(entry: &mut VehicleEntry, b: &BodySnapshot, frame: &StepFrame) {
    let axes = Axes::of(b.rotation);
    let [px, py, pz, _] = entry.runtime.previous;
    let prev_v = glam::Vec3::new(px, py, pz);
    let a = (b.velocity - prev_v) / frame.dt;
    let proper = (a - frame.gravity * b.gravity_scale) / 9.81;
    let rates = axes.local(b.angular_velocity);
    let v = axes.local(b.velocity);
    let radius = if rates.y.abs() > 0.0001 {
        v.z / rates.y
    } else {
        0.0
    };
    entry.runtime.result_tick = frame.tick;
    entry.runtime.acceleration = norm_v(axes.local(a).to_array());
    entry.runtime.proper_g = norm_v(axes.local(proper).to_array());
    entry.runtime.rates = norm_v(rates.to_array());
    entry.runtime.kinematics = norm_q([-v.z, sqrt_f32(v.length_squared()), radius, v.x]);
}

/// Build the full 35-field `telemetry` query JSON response.
pub fn telemetry_query_json(entry: &VehicleEntry) -> Value {
    let rt = &entry.runtime;
    let motion = rt.kinematics;
    let landing = rt.landing;
    let rates = rt.rates;
    let count = (entry.vehicle.count as usize).min(entry.vehicle.roles.len());
    let has_motor = entry.vehicle.roles[..count].iter().any(|r| r[1] > 0.0);

    let (
        model,
        automatic,
        gear,
        pending_gear,
        shift_phase,
        clutch_slip,
        shaft,
        engagement,
        engine_torque,
        axle_torque,
    ) = match &entry.drive {
        Some(d) => (
            d.config.model,
            d.config.automatic,
            d.config.gear,
            d.config.pending_gear,
            d.runtime.phase,
            d.runtime.slip,
            d.runtime.shaft,
            d.runtime.engagement,
            d.runtime.engine_torque,
            d.runtime.axle_torque,
        ),
        None => (0, false, 0, 0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
    };

    json!({
        "speed": rt.speed,
        "lateralSpeed": rt.lateral_speed,
        "yawRate": rt.yaw_rate,
        "rack": rt.rack,
        "contacts": rt.contacts,
        "motorRPM": rt.motor_rpm,
        "driveKW": rt.drive_kw,
        "downforce": rt.downforce,
        "drag": rt.drag,
        "tick": rt.tick,
        "resultTick": rt.result_tick,
        "magnitude": motion[1],
        "signedSpeed": motion[0],
        "acceleration": rt.acceleration,
        "properG": rt.proper_g,
        "rates": rates,
        "radius": motion[2],
        "turning": rates[1].abs() > 0.0001,
        "airtime": landing[0],
        "landingImpulse": landing[1],
        "owner": entry.vehicle.owner,
        "requested": entry.vehicle.controls,
        "assisted": rt.assisted,
        "rpmAvailable": has_motor && model != 3,
        "gear": gear,
        "pendingGear": pending_gear,
        "shiftPhase": shift_phase,
        "clutchSlip": clutch_slip,
        "shaft": shaft,
        "engagement": engagement,
        "engineTorque": engine_torque,
        "axleTorque": axle_torque,
        "model": model,
        "automatic": automatic,
        "sequence": rt.sequence,
    })
}

/// Expire stale controls when `hold > 0` and commit any scheduled ownership transfer.
pub fn advance_owner(entry: &mut VehicleEntry, tick: u32) {
    let transfer = entry.runtime.handover_tick;
    let hold = entry.vehicle.hold;
    let stale = hold > 0 && tick.saturating_sub(entry.runtime.input_tick) > hold;
    let change = transfer != 0 && tick >= transfer;
    if stale || change {
        entry.vehicle.controls = [0.0; 4];
        if let Some(g) = &mut entry.ground {
            g.config.group_inputs = [0.0; 3];
        }
    }
    if change {
        let new_owner = entry.runtime.pending_owner;
        entry.vehicle.owner = new_owner;
        entry.runtime.pending_owner = 0;
        entry.runtime.handover_tick = 0;
        if let Some(p) = &mut entry.parts {
            p.config.owner = new_owner;
            p.config.controls.fill([0.0; 2]);
            p.runtime.applied.fill([0.0; 2]);
        }
        push_event(entry, event_kind::OWNER_CHANGED, new_owner, tick);
    }
}

/// Schedule an ownership transfer (`handover` command).
pub fn cmd_handover(entry: &mut VehicleEntry, tick: u32, to: u32, at: u32) -> u32 {
    if !(1..=16_777_215).contains(&to) {
        return 6;
    }
    if at < tick || entry.runtime.handover_tick != 0 {
        return 5;
    }
    entry.runtime.pending_owner = to;
    entry.runtime.handover_tick = at;
    advance_owner(entry, tick);
    0
}

/// Update optional driver assist strengths (`setAssists` command).
pub fn cmd_set_assists(entry: &mut VehicleEntry, abs: f32, traction: f32, stability: f32) -> u32 {
    if !abs.is_finite() || !traction.is_finite() || !stability.is_finite() {
        return 6;
    }
    if abs > 1.0 || traction > 1.0 || stability > 1.0 {
        return 6;
    }
    if abs >= 0.0 {
        entry.vehicle.abs = norm_f32(abs);
    }
    if traction >= 0.0 {
        entry.vehicle.traction = norm_f32(traction);
    }
    if stability >= 0.0 {
        entry.vehicle.stability = norm_f32(stability);
    }
    0
}

/// Set a secondary steering group's input (`setGroup` command).
pub fn cmd_set_group(entry: &mut VehicleEntry, tick: u32, group: u32, steer: f32) -> u32 {
    if !(1..=3).contains(&group) || !steer.is_finite() || !(-1.0..=1.0).contains(&steer) {
        return 6;
    }
    let Some(g) = &mut entry.ground else {
        return 1;
    };
    g.config.group_inputs[group as usize - 1] = norm_f32(steer);
    entry.runtime.input_tick = tick;
    0
}

/// Toggle wheel or module activation (`detach` / `activate` commands).
pub fn cmd_toggle_part(
    entry: &mut VehicleEntry,
    tick: u32,
    part_id: u32,
    wheel: bool,
    detach: bool,
) -> u32 {
    if part_id == 0 {
        return 1;
    }
    if wheel {
        let count = entry.vehicle.count as usize;
        let Some(g) = &mut entry.ground else {
            return 1;
        };
        g.config.ensure_len(count);
        g.runtime.ensure_len(count);
        let Some(i) = g.config.ids[..count]
            .iter()
            .position(|&k| k == part_id && k != 0)
        else {
            return 1;
        };
        let currently_active = g.is_slot_active(i);
        if detach != currently_active {
            return 3;
        }
        g.set_slot_active(i, !detach, count);
        g.runtime.detached[i] = if detach { tick } else { 0 };
        entry.runtime.ensure_len(count);
        entry.runtime.wheels[i] = [0.0; 4];
        push_event(
            entry,
            if detach {
                event_kind::DETACHED
            } else {
                event_kind::ACTIVATED
            },
            part_id,
            tick,
        );
        0
    } else {
        let Some(p) = &mut entry.parts else {
            return 1;
        };
        let count = p.config.count as usize;
        p.config.ensure_len();
        p.runtime.ensure_len(count);
        let Some(i) = p.config.ids[..count]
            .iter()
            .position(|&k| k == part_id && k != 0)
        else {
            return 1;
        };
        let currently_active = p.is_slot_active(i);
        if detach != currently_active {
            return 3;
        }
        p.set_slot_active(i, !detach, count);
        p.runtime.detached[i] = if detach { tick } else { 0 };
        p.config.controls[i] = [0.0; 2];
        p.runtime.applied[i] = [0.0; 2];
        push_event(
            entry,
            if detach {
                event_kind::DETACHED
            } else {
                event_kind::ACTIVATED
            },
            part_id,
            tick,
        );
        0
    }
}

/// Live-retune one mutable 4-vector on an active wheel or module (`tune` command).
pub fn cmd_tune(
    entry: &mut VehicleEntry,
    part_id: u32,
    wheel: bool,
    field: u32,
    v: Q,
) -> u32 {
    if part_id == 0 || !v.iter().all(|x| x.is_finite()) {
        return if part_id == 0 { 1 } else { 6 };
    }
    if wheel {
        let count = entry.vehicle.count as usize;
        entry.vehicle.ensure_len();
        let Some(g) = &mut entry.ground else {
            return 1;
        };
        g.config.ensure_len(count);
        let Some(i) = g.config.ids[..count]
            .iter()
            .position(|&k| k == part_id && k != 0)
        else {
            return 1;
        };
        if !g.is_slot_active(i) {
            return 3;
        }
        let valid = match field {
            1 => {
                v[0] >= 0.02
                    && v[0] <= 4.0
                    && v[1] >= 0.0
                    && v[1] <= v[0]
                    && v[2] > 0.0
                    && v[3] >= 0.0
                    && v.iter().all(|&x| x <= 500_000.0)
            }
            2 => v[0] >= 0.01 && v.iter().all(|&x| (0.0..=300.0).contains(&x)),
            3 => v.iter().all(|&x| x.abs() <= 4.0),
            _ => false,
        };
        if !valid {
            return 6;
        }
        let v = norm_q(v);
        match field {
            1 => entry.vehicle.struts[i] = v,
            2 => entry.vehicle.rubber[i] = v,
            3 => entry.vehicle.roles[i] = v,
            _ => return 6,
        }
        0
    } else {
        let Some(p) = &mut entry.parts else {
            return 1;
        };
        let count = p.config.count as usize;
        p.config.ensure_len();
        let Some(i) = p.config.ids[..count]
            .iter()
            .position(|&k| k == part_id && k != 0)
        else {
            return 1;
        };
        if !p.is_slot_active(i) {
            return 3;
        }
        let kind = p.config.kind[i];
        let valid = match field {
            1 if kind == part_kind::WING || kind == part_kind::RUDDER => {
                v[0] > 0.0
                    && v[0] <= 1e5
                    && (0.01..=0.78).contains(&v[1])
                    && (0.0..=1.4).contains(&v[2])
                    && v[3].abs() <= 1.4
            }
            1 if kind == part_kind::HOVER => {
                v[0] > 0.0
                    && v[0] < p.config.extra[i][0]
                    && v[3] > 0.0
                    && v.iter().all(|&x| (0.0..=1e7).contains(&x))
            }
            1 => {
                v[0] > 0.0
                    && v[0] <= 1e7
                    && (0.0..=1e7).contains(&v[1])
                    && (0.0..=1.0).contains(&v[2])
                    && (0.0..=1.4).contains(&v[3])
            }
            2 => v.iter().all(|&x| x.abs() <= 8.0),
            3 => v.iter().all(|&x| (0.0..=10.0).contains(&x)),
            _ => false,
        };
        if !valid {
            return 6;
        }
        let v = norm_q(v);
        match field {
            1 => p.config.tuning[i] = v,
            2 => p.config.lift[i] = v,
            3 => p.config.drag[i] = v,
            _ => return 6,
        }
        0
    }
}

/// Atomic preflighted fleet driving command (up to `MAX_FLEET_BATCH` unique targets).
pub fn cmd_fleet(
    vehicles: &mut BTreeMap<String, VehicleEntry>,
    tick: u32,
    count: usize,
    targets: &[Option<String>],
    inputs: &[Q],
    owner: u32,
) -> u32 {
    if count == 0 || count > MAX_FLEET_BATCH || count > targets.len() || count > inputs.len() {
        return 6;
    }
    // Preflight every target before mutating any vehicle.
    let mut seen_targets = BTreeSet::new();
    for i in 0..count {
        let Some(id) = targets[i].as_deref() else {
            return 1;
        };
        if id.is_empty() || !seen_targets.insert(id) {
            return 1;
        }
        let Some(entry) = vehicles.get(id) else {
            return 1;
        };
        let at = entry.runtime.handover_tick;
        let effective_owner = if at != 0 && tick >= at {
            entry.runtime.pending_owner
        } else {
            entry.vehicle.owner
        };
        if effective_owner != owner {
            return 2;
        }
        let inp = inputs[i];
        if !inp.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)) {
            return 6;
        }
        if inp[0] < 0.0 && entry.drive.is_some() {
            return 7;
        }
        if inp[2] < 0.0 || inp[3] < 0.0 {
            return 6;
        }
    }
    for i in 0..count {
        let id = targets[i].as_deref().unwrap();
        let entry = vehicles.get_mut(id).unwrap();
        advance_owner(entry, tick);
        entry.runtime.input_tick = tick;
        entry.vehicle.controls = norm_q(inputs[i]);
    }
    0
}
