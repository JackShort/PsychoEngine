//! Modular propulsion, aerofoils, submerged control surfaces, and hover cushions.
//!
//! Supports all 6 part kinds (`THRUSTER`, `WING`, `AIR_PROP`, `SCREW`, `RUDDER`,
//! `HOVER`) with propwash linking, native `AtmosphereField` wind sampling, native
//! `WaterField` automatic marine coupling (with explicit `setMedium` precedence),
//! and direct `world::Physics` hover probes + reaction forces.

use crate::contact::Road;
use crate::ground::{sample_atmosphere, sample_water};
use crate::math::{
    BodySnapshot, Motion, Q, StepFrame, V, angle, approach, norm_f32, norm_q, norm_v, reject,
    sin_cos, sqrt_f32, unit_safe,
};
use crate::schema::{
    DEFAULT_SLOTS, PartsEntry, RoadComponent, VehicleEntry, VehiclesConfig, medium_provider,
    part_kind, part_limit,
};
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::physics::{PhysicsQuery, QueryFilter};
use world::plugin::TickCtx;
use world::{BodyAction, Shape};

type Pair = [f32; 2];

fn is_water_part(kind: u32) -> bool {
    kind == part_kind::SCREW || kind == part_kind::RUDDER
}

pub fn slot_index(parts: &PartsEntry, part_id: u32) -> Option<usize> {
    let n = (parts.config.count as usize).min(parts.config.ids.len());
    parts.config.ids[..n].iter().position(|&k| k == part_id)
}

pub fn reset(entry: &mut VehicleEntry) {
    let Some(p) = &mut entry.parts else {
        return;
    };
    if p.config.count > 0 {
        p.config.controls.fill([0.0; 2]);
        p.runtime.applied.fill([0.0; 2]);
        p.runtime.motion.fill([0.0; 4]);
        p.runtime.provider.fill(0);
        p.runtime.input_tick.fill(0);
    }
}

pub fn cmd_set_channels(
    entry: &mut VehicleEntry,
    tick: u32,
    owner: u32,
    mask: u32,
    values: &[Pair],
) -> u32 {
    let Some(p) = &mut entry.parts else {
        return 1;
    };
    let count = p.config.count as usize;
    if owner != p.config.owner {
        return 2;
    }
    if mask == 0 || (count < 32 && (mask >> count) != 0) {
        return 3;
    }
    let active_bits = count.min(32);
    for i in 0..active_bits {
        if (mask & (1u32 << i)) != 0 {
            if !p.is_slot_active(i) {
                return 3;
            }
            let Some(&pair) = values.get(i) else {
                return 6;
            };
            if !pair.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)) {
                return 6;
            }
        }
    }
    p.config.ensure_len();
    p.runtime.ensure_len(count);
    for i in 0..active_bits {
        if (mask & (1u32 << i)) != 0 {
            let [a, b] = values[i];
            p.config.controls[i] = [norm_f32(a), norm_f32(b)];
            p.runtime.input_tick[i] = tick;
        }
    }
    0
}

pub fn cmd_set_inputs(
    entry: &mut VehicleEntry,
    tick: u32,
    part_id: u32,
    owner: u32,
    value: Pair,
) -> u32 {
    if !value.iter().all(|v| v.is_finite() && (-1.0..=1.0).contains(v)) {
        return 6;
    }
    let Some(p) = &mut entry.parts else {
        return 1;
    };
    let Some(j) = slot_index(p, part_id) else {
        return 1;
    };
    if owner != p.config.owner {
        return 2;
    }
    if !p.is_slot_active(j) {
        return 3;
    }
    let count = p.config.count as usize;
    p.config.ensure_len();
    p.runtime.ensure_len(count);
    p.config.controls[j] = [norm_f32(value[0]), norm_f32(value[1])];
    p.runtime.input_tick[j] = tick;
    0
}

#[allow(clippy::too_many_arguments)]
pub fn cmd_set_medium(
    entry: &mut VehicleEntry,
    tick: u32,
    part_id: u32,
    provider: u32,
    stamp: u32,
    height: f32,
    velocity: V,
    wetness: f32,
    water_sample: bool,
) -> u32 {
    if !height.is_finite()
        || !(-100_000.0..=100_000.0).contains(&height)
        || !velocity.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
        || !wetness.is_finite()
        || !(0.0..=1.0).contains(&wetness)
        || provider > medium_provider::VACUUM
    {
        return 6;
    }
    if stamp > tick
        || (water_sample && matches!(provider, medium_provider::ATMOSPHERE | medium_provider::VACUUM))
        || (!water_sample && matches!(provider, medium_provider::WATER | medium_provider::OCEAN))
    {
        return 4;
    }
    let Some(p) = &mut entry.parts else {
        return 1;
    };
    let count = p.config.count as usize;
    p.config.ensure_len();
    p.runtime.ensure_len(count);
    let mut kinds_out = p.runtime.provider.clone();
    let mut stamps = p.runtime.stamp.clone();
    let mut heights = p.runtime.height.clone();
    let mut flows = p.runtime.flow.clone();
    let mut wet = p.runtime.wetness.clone();
    let mut changed = false;
    for j in 0..count {
        if (part_id == 0 || p.config.ids[j] == part_id)
            && is_water_part(p.config.kind[j]) == water_sample
        {
            if stamp < stamps[j] && kinds_out[j] != 0 {
                return 4;
            }
            changed = true;
            kinds_out[j] = provider;
            stamps[j] = stamp;
            heights[j] = norm_f32(height);
            flows[j] = norm_v(velocity);
            wet[j] = norm_f32(wetness);
        }
    }
    if !changed {
        return 1;
    }
    p.runtime.provider = kinds_out;
    p.runtime.stamp = stamps;
    p.runtime.height = heights;
    p.runtime.flow = flows;
    p.runtime.wetness = wet;
    0
}

/// Build the full 25-field `part` query JSON response.
pub fn part_query_json(entry: &VehicleEntry, part_id: u32) -> Value {
    let Some(p) = &entry.parts else {
        return missing_part_json(part_id, 0);
    };
    let Some(i) = slot_index(p, part_id) else {
        return missing_part_json(part_id, p.runtime.tick);
    };
    let active = p.is_slot_active(i);
    let [angle_v, speed, immersion_v, spin] = p.runtime.motion[i];
    let [attack, stall, thrust, clearance] = p.runtime.state[i];
    json!({
        "found": true,
        "id": part_id,
        "kind": p.config.kind[i],
        "active": active,
        "available": p.runtime.available[i] != 0,
        "provider": p.runtime.source[i],
        "stamp": p.runtime.source_tick[i],
        "tick": p.runtime.tick,
        "force": p.runtime.force[i],
        "point": p.runtime.point[i],
        "moment": p.runtime.moment[i],
        "velocity": p.runtime.velocity[i],
        "relative": p.runtime.relative[i],
        "control": p.runtime.applied[i],
        "requested": p.config.controls[i],
        "angle": angle_v,
        "speed": speed,
        "immersion": immersion_v,
        "attack": attack,
        "stall": stall != 0.0,
        "thrust": thrust,
        "spin": spin,
        "limit": p.runtime.limit[i],
        "support": p.runtime.body[i],
        "clearance": clearance,
    })
}

fn missing_part_json(part_id: u32, tick: u32) -> Value {
    json!({
        "found": false,
        "id": part_id,
        "kind": 0u32,
        "active": false,
        "available": false,
        "provider": 0u32,
        "stamp": 0u32,
        "tick": tick,
        "force": [0.0, 0.0, 0.0],
        "point": [0.0, 0.0, 0.0],
        "moment": [0.0, 0.0, 0.0],
        "velocity": [0.0, 0.0, 0.0],
        "relative": [0.0, 0.0, 0.0],
        "control": [0.0, 0.0],
        "requested": [0.0, 0.0],
        "angle": 0.0f32,
        "speed": 0.0f32,
        "immersion": 0.0f32,
        "attack": 0.0f32,
        "stall": false,
        "thrust": 0.0f32,
        "spin": 0.0f32,
        "limit": 0u32,
        "support": 0u32,
        "clearance": 0.0f32,
    })
}

struct FrameData {
    applied: Vec<Pair>,
    motion: Vec<Q>,
    state: Vec<Q>,
    force: Vec<Vec3>,
    point: Vec<Vec3>,
    moment: Vec<Vec3>,
    velocity: Vec<Vec3>,
    relative: Vec<Vec3>,
    limit: Vec<u32>,
    body: Vec<u32>,
    source: Vec<u32>,
    stamp: Vec<u32>,
    available: Vec<u32>,
    axis: Vec<Vec3>,
    normal: Vec<Vec3>,
}

impl FrameData {
    fn for_count(count: usize) -> Self {
        let n = count.max(DEFAULT_SLOTS);
        Self {
            applied: vec![[0.0; 2]; n],
            motion: vec![[0.0; 4]; n],
            state: vec![[0.0; 4]; n],
            force: vec![Vec3::ZERO; n],
            point: vec![Vec3::ZERO; n],
            moment: vec![Vec3::ZERO; n],
            velocity: vec![Vec3::ZERO; n],
            relative: vec![Vec3::ZERO; n],
            limit: vec![0; n],
            body: vec![0; n],
            source: vec![0; n],
            stamp: vec![0; n],
            available: vec![0; n],
            axis: vec![Vec3::ZERO; n],
            normal: vec![Vec3::ZERO; n],
        }
    }

    fn store_into(&self, p: &mut PartsEntry, tick: u32) {
        p.runtime.tick = tick;
        p.runtime.applied = self
            .applied
            .iter()
            .map(|&[a, b]| [norm_f32(a), norm_f32(b)])
            .collect();
        p.runtime.force = self.force.iter().map(|v| norm_v(v.to_array())).collect();
        p.runtime.point = self.point.iter().map(|v| norm_v(v.to_array())).collect();
        p.runtime.moment = self.moment.iter().map(|v| norm_v(v.to_array())).collect();
        p.runtime.velocity = self.velocity.iter().map(|v| norm_v(v.to_array())).collect();
        p.runtime.relative = self.relative.iter().map(|v| norm_v(v.to_array())).collect();
        p.runtime.motion = self.motion.iter().copied().map(norm_q).collect();
        p.runtime.state = self.state.iter().copied().map(norm_q).collect();
        p.runtime.limit = self.limit.clone();
        p.runtime.body = self.body.clone();
        p.runtime.source = self.source.clone();
        p.runtime.source_tick = self.stamp.clone();
        p.runtime.available = self.available.clone();
    }
}

fn immersion(depth: f32, radius: f32) -> f32 {
    let x = (depth / radius.max(0.001)).clamp(-1.0, 1.0);
    if x.abs() >= 1.0 {
        return if x < 0.0 { 0.0 } else { 1.0 };
    }
    let h = sqrt_f32(1.0 - x * x);
    0.5 + (angle(x, h) + x * h) / std::f32::consts::PI
}

fn curve(q: Q, alpha: f32, stall: f32) -> f32 {
    let a = alpha.abs().min(std::f32::consts::FRAC_PI_2);
    let (idx, u) = if a < stall {
        (0, a / stall)
    } else if a < 2.0 * stall {
        (1, a / stall - 1.0)
    } else {
        (
            2,
            (a - 2.0 * stall) / (std::f32::consts::FRAC_PI_2 - 2.0 * stall),
        )
    };
    q[idx] + u * (q[idx + 1] - q[idx])
}

fn limit_speed(old: f32, requested: f32, rate: f32, dt: f32) -> f32 {
    if rate <= 0.0 {
        requested
    } else {
        approach(old, requested, rate * dt)
    }
}

#[allow(clippy::too_many_arguments)]
fn hover_probe(
    i: usize,
    ctx: &TickCtx<'_>,
    cfg: &VehiclesConfig,
    road_components: &BTreeMap<String, RoadComponent>,
    b: &BodySnapshot,
    car: &Motion,
    f: &StepFrame,
    out: &mut FrameData,
    k: Q,
    p: Q,
    count: f32,
    mask: u32,
    reactions: &mut Vec<(String, Vec3, Vec3)>,
) {
    let point = out.point[i];
    let axis = out.axis[i];
    let [target, stiffness, damping, cap] = k;
    let range = p[0];
    let radius = p[1];
    out.source[i] = 0;
    out.stamp[i] = f.tick;
    out.available[i] = 0;

    let query_mask = mask & b.mask;
    if query_mask == 0 {
        out.limit[i] |= part_limit::NO_SUPPORT;
        return;
    }
    let filter = QueryFilter {
        layer: b.layer,
        mask: query_mask,
        ignore: Some(b.id.clone()),
        sensors: false,
        terrain: true,
        limit: 8,
        hit_regions: false,
        subtick: None,
    };
    let query = if radius > 0.0 {
        PhysicsQuery::Sweep {
            shape: Shape::Sphere { radius },
            translation: point.to_array(),
            rotation: [0.0, 0.0, 0.0, 1.0],
            displacement: (-axis * range).to_array(),
            filter,
        }
    } else {
        PhysicsQuery::Ray {
            origin: point.to_array(),
            direction: unit_safe(-axis).to_array(),
            distance: range,
            filter,
        }
    };

    let Ok(hits) = ctx.physics.query(&ctx.stage.terrain, &query) else {
        out.limit[i] |= part_limit::NO_SUPPORT;
        return;
    };

    for h in hits {
        let normal = Vec3::from_array(h.normal);
        let incidence = normal.dot(axis);
        if incidence < 0.35 || h.sensor {
            continue;
        }
        let gap = h.distance + (radius - h.penetration) / incidence;
        if gap > range {
            continue;
        }
        let road = Road::from_hit(&h, ctx.physics, road_components, cfg, [1.0, 0.015]);
        let hit_pt = Vec3::from_array(h.point);
        let speed = road.motion.at(hit_pt);
        let relative = car.at(hit_pt) - speed;
        let weight = (-b.mass * b.gravity_scale * f.gravity.dot(axis) / count).max(0.0);
        let mass = (b.mass / count).min(
            1.0 / (car.inverse(point, axis, axis) + road.motion.inverse(hit_pt, axis, axis))
                .max(1e-8),
        );
        let stiff = stiffness.min(0.35 * mass / (f.dt * f.dt));
        let damp = damping.min(0.75 * mass / f.dt);
        let closing = -relative.dot(normal) / incidence;
        let push = (weight + stiff * (target - gap) + damp * closing) * out.applied[i][0].max(0.0);
        let load = push.clamp(0.0, cap);
        if push > cap {
            out.limit[i] |= part_limit::CAPPED;
        }
        out.body[i] = road.key;
        out.velocity[i] = speed;
        out.relative[i] = relative;
        out.state[i] = [0.0, 0.0, load, gap];
        out.motion[i] = [0.0, -closing, 0.0, 0.0];
        out.available[i] = 1;
        out.force[i] = axis * load;
        if road.motion.inv_mass > 0.0 {
            if let Some(target_id) = road.entity_id {
                reactions.push((target_id, -axis * load, hit_pt));
            }
        } else if road.dynamic_without_reaction {
            out.limit[i] |= part_limit::NO_REACTION;
        }
        return;
    }

    out.limit[i] |= part_limit::NO_SUPPORT;
}

/// Evaluate all modular parts on `entry` and apply forces directly to `ctx.physics`.
pub fn update(
    ctx: &mut TickCtx<'_>,
    cfg: &VehiclesConfig,
    road_components: &BTreeMap<String, RoadComponent>,
    b: &BodySnapshot,
    car: &Motion,
    entry: &mut VehicleEntry,
    frame: &StepFrame,
) -> world::Result<()> {
    let Some(p) = &mut entry.parts else {
        return Ok(());
    };
    let n = p.config.count as usize;
    if n == 0 {
        return Ok(());
    }
    p.config.ensure_len();
    p.runtime.ensure_len(n);
    let hover_count = p.config.hover_count();
    let ids = &p.config.ids;
    let kinds = &p.config.kind;
    let points = &p.config.mounts;
    let axes = &p.config.axes;
    let ups = &p.config.up;
    let tuning = &p.config.tuning;
    let extra = &p.config.extra;
    let lift = &p.config.lift;
    let drag = &p.config.drag;
    let old_motion = &p.runtime.motion;
    let old_values = &p.runtime.applied;
    let values = &p.config.controls;
    let inputs = &p.runtime.input_tick;
    let max_hold = p.config.hold;
    let mask = p.config.mask;
    let enabled: Vec<bool> = (0..n).map(|i| p.is_slot_active(i)).collect();
    let detached = &p.runtime.detached;
    let provider = &p.runtime.provider;
    let stamp = &p.runtime.stamp;
    let heights = &p.runtime.height;
    let flows = &p.runtime.flow;
    let wind = Vec3::from_array(p.config.wind);

    let mut out = FrameData::for_count(n);
    let mut reactions: Vec<(String, Vec3, Vec3)> = Vec::new();
    let mut self_forces: Vec<(Vec3, Vec3)> = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for i in 0..n {
        let ax_local = Vec3::from_array(axes[i]);
        if ids[i] == 0
            || !seen_ids.insert(ids[i])
            || !(part_kind::THRUSTER..=part_kind::HOVER).contains(&kinds[i])
            || sqrt_f32(ax_local.length_squared()) < 1e-5
        {
            return Err(format!("vehicles.parts(21): invalid part header at slot {i}"));
        }
        out.point[i] = b.translation + car.axes.world(Vec3::from_array(points[i]));
        out.axis[i] = unit_safe(car.axes.world(ax_local));
        out.normal[i] = unit_safe(reject(
            car.axes.world(Vec3::from_array(ups[i])),
            out.axis[i],
        ));
    }

    // Pass 1: Resolve propulsion and hover actuators before foils so propwash is order-independent.
    for i in 0..n {
        if !enabled[i] {
            out.limit[i] = if detached[i] > 0 {
                part_limit::DETACHED
            } else {
                part_limit::INACTIVE
            };
            continue;
        }
        let kind = kinds[i];
        let k = tuning[i];
        let ex = extra[i];
        let target = if max_hold > 0 && frame.tick.saturating_sub(inputs[i]) > max_hold {
            out.limit[i] |= part_limit::EXPIRED;
            [0.0; 2]
        } else {
            values[i]
        };
        let foil = matches!(kind, part_kind::WING | part_kind::RUDDER);
        let rate = if foil {
            ex[3]
        } else if kind == part_kind::HOVER {
            0.0
        } else {
            k[1]
        };
        for j in 0..2 {
            out.applied[i][j] = limit_speed(old_values[i][j], target[j], rate, frame.dt);
        }
        if kind == part_kind::HOVER {
            if k[0] <= 0.0 || k[1] < 0.0 || k[2] < 0.0 || k[3] <= 0.0 || ex[0] <= k[0] || ex[1] < 0.0
            {
                return Err(format!("vehicles.parts(23): invalid hover parameters at slot {i}"));
            }
            hover_probe(
                i,
                ctx,
                cfg,
                road_components,
                b,
                car,
                frame,
                &mut out,
                k,
                ex,
                hover_count as f32,
                mask,
                &mut reactions,
            );
            continue;
        }
        if foil && sqrt_f32(out.normal[i].length_squared()) < 0.99 {
            return Err(format!("vehicles.parts(22): foil up vector parallel to axis at slot {i}"));
        }

        let fresh = provider[i] != 0 && stamp[i] <= frame.tick && frame.tick - stamp[i] <= 3;
        let mut resolved_medium = Vec3::ZERO;
        let resolved_source;
        let mut resolved_stamp = frame.tick;

        if is_water_part(kind) {
            let radius = if foil { ex[0] } else { ex[2] };
            if radius <= 0.0 {
                return Err(format!("vehicles.parts(24): water part requires positive radius at slot {i}"));
            }
            if fresh {
                let cover = immersion(heights[i] - out.point[i].y, radius);
                out.motion[i][2] = cover;
                if cover == 0.0 {
                    out.limit[i] |= part_limit::DRY;
                }
                resolved_source = provider[i];
                resolved_stamp = stamp[i];
                resolved_medium = Vec3::from_array(flows[i]);
            } else if cfg.water_coupling.auto_water_parts
                && let Some((ws, wf_provider)) = sample_water(ctx, out.point[i])
            {
                let cover = immersion(ws.height - out.point[i].y, radius);
                out.motion[i][2] = cover;
                if cover == 0.0 {
                    out.limit[i] |= part_limit::DRY;
                }
                resolved_source = wf_provider;
                resolved_stamp = frame.tick;
                resolved_medium = ws.velocity;
            } else {
                out.limit[i] |= part_limit::MISSING_MEDIUM;
                if provider[i] != 0 {
                    out.limit[i] |= part_limit::EXPIRED;
                }
                continue;
            }
        } else if kind == part_kind::THRUSTER {
            out.motion[i][2] = 1.0;
            resolved_source = medium_provider::VACUUM;
        } else if fresh && provider[i] == medium_provider::VACUUM {
            out.limit[i] |= part_limit::MISSING_MEDIUM;
            continue;
        } else {
            out.motion[i][2] = 1.0;
            if fresh {
                resolved_source = provider[i];
                resolved_stamp = stamp[i];
                resolved_medium = Vec3::from_array(flows[i]);
            } else {
                let (atmo_wind, _) = sample_atmosphere(ctx, cfg, out.point[i]);
                resolved_source = if cfg.wind_coupling.auto_atmosphere && ctx.atmosphere().is_some()
                {
                    medium_provider::ATMOSPHERE
                } else {
                    medium_provider::PROJECT
                };
                resolved_medium = wind + atmo_wind;
            }
        }

        out.available[i] = 1;
        out.source[i] = resolved_source;
        out.stamp[i] = resolved_stamp;
        out.velocity[i] = resolved_medium;
        out.relative[i] = car.at(out.point[i]) - resolved_medium;

        if foil {
            continue;
        }
        if k[0] <= 0.0
            || k[1] < 0.0
            || !(0.0..=1.0).contains(&k[2])
            || !(0.0..=1.4).contains(&k[3])
            || (k[3] > 0.0 && sqrt_f32(out.normal[i].length_squared()) < 0.99)
        {
            return Err(format!("vehicles.parts(25): invalid propulsion tuning at slot {i}"));
        }

        let demand = out.applied[i][0];
        let fraction = if demand < 0.0 { demand * k[2] } else { demand };
        let steer = k[3] * out.applied[i][1];
        let (s, c) = sin_cos(steer);
        let dir = out.axis[i] * c + out.axis[i].cross(out.normal[i]) * s;
        out.axis[i] = dir;
        let speed = out.relative[i].dot(dir);
        let advance = if ex[0] > 0.0 {
            (1.0 - speed * fraction.signum() / ex[0]).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let thrust = k[0] * fraction * advance * out.motion[i][2];
        let spin = (old_motion[i][3] + fraction * ex[1] * std::f32::consts::TAU * frame.dt / 60.0)
            % std::f32::consts::TAU;
        out.force[i] = dir * thrust;
        out.state[i][2] = thrust;
        out.motion[i] = [steer, speed, out.motion[i][2], spin];
    }

    // Pass 2: Evaluate aerofoils/rudders (with propwash) and collect wrenches.
    for i in 0..n {
        if out.available[i] == 0 {
            continue;
        }
        let kind = kinds[i];
        if matches!(kind, part_kind::WING | part_kind::RUDDER) {
            let [area, stall, range, offset] = tuning[i];
            let [_radius, wash, induced, _response] = extra[i];
            if area <= 0.0 || !(0.01..=0.78).contains(&stall) || range < 0.0 || induced < 0.0 {
                return Err(format!("vehicles.parts(26): invalid foil parameters at slot {i}"));
            }
            if wash != 0.0 {
                let Some(j) = ids[..n].iter().position(|&id| id as f32 == wash) else {
                    return Err(format!("vehicles.parts(27): unknown wash source at slot {i}"));
                };
                if (kind == part_kind::WING && kinds[j] != part_kind::AIR_PROP)
                    || (kind == part_kind::RUDDER && kinds[j] != part_kind::SCREW)
                {
                    return Err(format!("vehicles.parts(27): mismatched wash medium at slot {i}"));
                }
                let power = out.state[j][2] / tuning[j][0].max(1e-6);
                let jet = out.axis[j] * (extra[j][3] * power.signum() * sqrt_f32(power.abs()));
                out.velocity[i] -= jet;
                out.relative[i] += jet;
            }
            let deflect = range * out.applied[i][0];
            let tangent = out.axis[i];
            let normal = out.normal[i];
            let axial = out.relative[i].dot(tangent);
            let vertical = out.relative[i].dot(normal);
            let speed = sqrt_f32(axial * axial + vertical * vertical);
            let alpha = if axial < 0.0 {
                std::f32::consts::FRAC_PI_2
            } else {
                angle(-vertical, axial) + offset + deflect
            };
            let cl_raw = curve(lift[i], alpha, stall);
            let cl = if alpha < 0.0 {
                2.0 * lift[i][0] - cl_raw
            } else {
                cl_raw
            };
            let cd = curve(drag[i], alpha, stall) + induced * cl * cl;
            let density = if kind == part_kind::RUDDER {
                1000.0
            } else {
                1.225
            };
            let q = 0.5 * density * area * speed * speed * out.motion[i][2];
            let stream = unit_safe(tangent * axial + normal * vertical);
            let lift_dir = unit_safe(normal * axial - tangent * vertical);
            let raw = lift_dir * (q * cl) - stream * (q * cd);
            let u = unit_safe(raw);
            let inverse = car.inverse(out.point[i], u, u).max(1e-8);
            let cap = 0.5 * speed / (frame.dt * inverse);
            let raw_len = sqrt_f32(raw.length_squared());
            out.force[i] = if raw_len > cap {
                out.limit[i] |= part_limit::CAPPED;
                u * cap
            } else {
                raw
            };
            if alpha.abs() >= stall && speed > 0.01 {
                out.limit[i] |= part_limit::STALL;
            }
            out.motion[i][0] = deflect;
            out.motion[i][1] = speed;
            out.state[i][0] = alpha;
            out.state[i][1] = if (out.limit[i] & part_limit::STALL) != 0 {
                1.0
            } else {
                0.0
            };
        }

        let force = out.force[i];
        if sqrt_f32(force.length_squared()) > 0.0 {
            out.moment[i] = (out.point[i] - car.x).cross(force);
            self_forces.push((force, out.point[i]));
        }
    }

    // Apply collected forces directly to `ctx.physics`.
    for (force, point) in self_forces {
        ctx.physics.apply(
            &b.id,
            BodyAction::ForceAt {
                force: force.to_array(),
                point: point.to_array(),
            },
        )?;
    }
    for (target_id, force, point) in reactions {
        ctx.physics.apply(
            &target_id,
            BodyAction::ForceAt {
                force: force.to_array(),
                point: point.to_array(),
            },
        )?;
    }

    out.store_into(p, frame.tick);
    Ok(())
}
