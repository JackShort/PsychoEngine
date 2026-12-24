//! Wheel geometry, suspension casts (`PhysicsQuery::Sweep`/`Ray`), surface grip
//! lookup (`vehicles.Road` + `VehiclesConfig::surfaces`), anti-roll transfer,
//! and native `WaterField` wading drag/wetness coupling.

use crate::ground::{GroundView, StepReport, sample_atmosphere, sample_water};
use crate::math::{
    BodySnapshot, GROUND_KEY, Motion, Q, StepFrame, angle, approach, entity_key, reject, sin_cos,
    sqrt_f32, unit_safe,
};
use crate::schema::{RoadComponent, VehicleEntry, VehiclesConfig, wheel_limit};
use glam::Vec3;
use std::collections::BTreeMap;
use world::physics::{Hit, PhysicsQuery, QueryFilter};
use world::plugin::TickCtx;
use world::{BodyKind, Physics, Shape};

#[derive(Clone, Debug, Default)]
pub struct Road {
    pub entity_id: Option<String>,
    pub key: u32,
    pub motion: Motion,
    pub grip: f32,
    pub rolling: f32,
    pub wet_loss_override: Option<f32>,
    pub material: u32,
    pub gravity_scale: f32,
    pub dynamic_without_reaction: bool,
}

impl Road {
    pub fn terrain(grip: f32, rolling: f32, material: u32, wet_loss_override: Option<f32>) -> Self {
        Self {
            entity_id: None,
            key: GROUND_KEY,
            motion: Motion::default(),
            grip,
            rolling,
            wet_loss_override,
            material,
            gravity_scale: 0.0,
            dynamic_without_reaction: false,
        }
    }

    pub fn from_hit(
        hit: &Hit,
        physics: &Physics,
        roads: &BTreeMap<String, RoadComponent>,
        cfg: &VehiclesConfig,
        default_terrain: [f32; 2],
    ) -> Self {
        if hit.id == world::physics::GROUND_ID {
            if let Some(surf) = hit.surface.as_deref().and_then(|s| cfg.surfaces.get(s)) {
                return Self::terrain(surf.grip, surf.rolling, surf.material, surf.wet_loss);
            }
            return Self::terrain(default_terrain[0], default_terrain[1], 0, None);
        }

        let Some(body) = physics.body(&hit.id) else {
            return Self::terrain(default_terrain[0], default_terrain[1], 0, None);
        };
        let pose = physics.pose(&hit.id);
        let enabled = pose.is_some_and(|p| p.enabled);

        let mut grip = (body.friction / 0.6).clamp(0.0, 4.0);
        let mut rolling = 0.015f32;
        let mut material = 0u32;
        let mut reaction = false;
        let mut belt = Vec3::ZERO;
        let mut wet_loss_override = None;

        if let Some(rc) = roads.get(&hit.id) {
            grip = rc.grip;
            rolling = rc.rolling;
            material = rc.material;
            reaction = rc.reaction;
            belt = Vec3::from_array(rc.belt);
        } else if let Some(surf) = hit.surface.as_deref().and_then(|s| cfg.surfaces.get(s)) {
            grip = surf.grip;
            rolling = surf.rolling;
            material = surf.material;
            wet_loss_override = surf.wet_loss;
        }

        let active_reaction = reaction && body.kind == BodyKind::Dynamic && enabled;
        let mut motion = Motion::from_physics(physics, &hit.id, active_reaction).unwrap_or_default();
        motion.v += belt;

        Self {
            entity_id: Some(hit.id.clone()),
            key: entity_key(&hit.id),
            motion,
            grip,
            rolling,
            wet_loss_override,
            material,
            gravity_scale: body.gravity_scale,
            dynamic_without_reaction: !active_reaction && body.kind == BodyKind::Dynamic,
        }
    }
}

#[derive(Default, Copy, Clone, Debug)]
pub struct Wheel {
    pub road: usize,
    pub point: Vec3,
    pub normal: Vec3,
    pub fwd: Vec3,
    pub right: Vec3,
    pub radius: f32,
    pub inertia: f32,
    pub omega: f32,
    pub phase: f32,
    pub load: f32,
    pub limit: f32,
    pub resistance: f32,
    pub drive: f32,
    pub brake: f32,
    pub jx: f32,
    pub jy: f32,
    pub xx: f32,
    pub yy: f32,
    pub cx: f32,
    pub cy: f32,
    pub compression: f32,
    pub cap: f32,
}

fn sample_suspension(
    ctx: &TickCtx<'_>,
    b: &BodySnapshot,
    vehicle_mask: u32,
    sweep: bool,
    origin: Vec3,
    up: Vec3,
    radius: f32,
    rest: f32,
) -> Option<(Hit, f32, f32)> {
    let mask = b.mask & vehicle_mask;
    if mask == 0 {
        return None;
    }
    let margin = (0.25 * radius).max(0.05);
    let offset = if sweep { 0.0 } else { radius / 0.35 };
    let dist = rest + offset + margin + 0.001;
    let start = origin + up * margin;
    let filter = QueryFilter {
        layer: b.layer,
        mask,
        ignore: Some(b.id.clone()),
        sensors: false,
        terrain: true,
        limit: 8,
        hit_regions: false,
        subtick: None,
    };
    let query = if sweep {
        PhysicsQuery::Sweep {
            shape: Shape::Sphere { radius },
            translation: start.to_array(),
            rotation: [0.0, 0.0, 0.0, 1.0],
            displacement: (-up * dist).to_array(),
            filter,
        }
    } else {
        PhysicsQuery::Ray {
            origin: start.to_array(),
            direction: unit_safe(-up).to_array(),
            distance: dist,
            filter,
        }
    };
    let hits = ctx.physics.query(&ctx.stage.terrain, &query).ok()?;
    for h in hits {
        let normal = Vec3::from_array(h.normal);
        let incidence = normal.dot(up);
        if incidence < 0.35 || h.sensor {
            continue;
        }
        let length = h.distance
            - margin
            - h.penetration / incidence
            - if sweep { 0.0 } else { radius / incidence };
        if length < rest {
            return Some((h, length, incidence));
        }
    }
    None
}

/// Probe all wheel slots, build contact roads, apply anti-roll load transfer,
/// evaluate surface wetness & wading water drag, and compute tire friction limits.
/// Returns `(wheels, roads, water_drag_forces)`.
#[allow(clippy::too_many_arguments)]
pub fn probe(
    ctx: &TickCtx<'_>,
    cfg: &VehiclesConfig,
    road_components: &BTreeMap<String, RoadComponent>,
    b: &BodySnapshot,
    car: &Motion,
    entry: &VehicleEntry,
    ground: &GroundView,
    roles: &[Q],
    frame: &StepFrame,
    out: &mut StepReport,
    body_wet: f32,
) -> (Vec<Wheel>, Vec<Road>, Vec<(Vec3, Vec3)>) {
    let vcfg = &entry.vehicle;
    let count = vcfg.count as usize;
    let mut all = vec![Wheel::default(); count];
    let mut roads = Vec::with_capacity(count + 1);
    roads.push(Road::terrain(vcfg.terrain[0], vcfg.terrain[1], 0, None));
    let mut water_drags: Vec<(Vec3, Vec3)> = Vec::new();
    if count == 0 {
        return (all, roads, water_drags);
    }

    let ready = entry.runtime.ready;
    let saved = &entry.runtime.wheels;
    let (mut min_z, mut max_z) = (vcfg.mounts[0][2], vcfg.mounts[0][2]);
    for m in &vcfg.mounts[..count] {
        min_z = min_z.min(m[2]);
        max_z = max_z.max(m[2]);
    }
    let wheelbase = (max_z - min_z).max(0.2);
    let quarter_mass = b.mass / count.max(1) as f32;
    let mut hub_centers = vec![Vec3::ZERO; count];

    for i in 0..count {
        let w = &mut all[i];
        if !ground.active[i] {
            w.inertia = 1.0;
            out.contact_limit[i] = wheel_limit::INACTIVE;
            continue;
        }
        let up = car.axes.world(unit_safe(-Vec3::from_array(ground.axes[i])));
        let [x, y, z, r] = vcfg.mounts[i];
        w.radius = r;
        w.inertia = vcfg.rubber[i][0];
        if ready {
            w.omega = saved[i][2];
            w.phase = saved[i][3];
        }
        let [rest, travel, rate, bump] = vcfg.struts[i];
        let group = ground.groups[i] as usize;
        let desired = if group == 0 {
            out.rack * roles[i][0]
        } else {
            let prev = if ready { saved[i][1] } else { 0.0 };
            approach(
                prev,
                ground.inputs[group - 1] * vcfg.steer_limit * roles[i][0],
                vcfg.steer_rate * frame.dt,
            )
        }
        .clamp(-1.25, 1.25);
        let (s, cos) = sin_cos(desired);
        // A wheel that steers against the others still has the centre of the turn
        // on the same side.
        let side = x * roles[i][0].signum();
        let t = (cos - vcfg.ackermann * side * s / wheelbase).max(0.15);
        let steer = angle(s, t);
        out.wheels[i] = [rest, steer, w.omega, w.phase];

        let mount_world = b.translation + car.axes.world(Vec3::new(x, y, z));
        let mut origin = mount_world;
        let mut probe_radius = r;
        if vcfg.sweep && ground.present {
            probe_radius = (0.5 * ground.width[i]).min(r);
            origin -= up * (r - probe_radius);
        }
        hub_centers[i] = mount_world - up * rest;

        let Some((hit, length, incidence)) = sample_suspension(
            ctx,
            b,
            vcfg.mask,
            vcfg.sweep,
            origin,
            up,
            probe_radius,
            rest,
        ) else {
            continue;
        };

        let clamped_len = length.clamp(rest - travel, rest);
        hub_centers[i] = mount_world - up * clamped_len;

        // Reuse existing Road slot for same entity & surface, or push a new one.
        let hit_is_terrain = hit.id == world::physics::GROUND_ID;
        let hit_key = entity_key(&hit.id);
        let idx = if hit_is_terrain && hit.surface.is_none() {
            0
        } else if let Some(k) = roads.iter().position(|road| {
            road.key == hit_key
                && (!hit_is_terrain || hit.surface.is_none())
                && road.entity_id.as_deref()
                    == if hit_is_terrain {
                        None
                    } else {
                        Some(hit.id.as_str())
                    }
        }) {
            k
        } else {
            roads.push(Road::from_hit(
                &hit,
                ctx.physics,
                road_components,
                cfg,
                vcfg.terrain,
            ));
            roads.len() - 1
        };

        let road = &roads[idx];
        if road.dynamic_without_reaction {
            out.contact_limit[i] |= wheel_limit::NO_REACTION;
        }
        w.road = idx;
        w.normal = Vec3::from_array(hit.normal);
        w.point = Vec3::from_array(hit.point);
        w.fwd = unit_safe(reject(car.axes.world(Vec3::new(s, 0.0, -t)), w.normal));
        w.right = w.fwd.cross(w.normal);

        let support_vel = road.motion.at(w.point);
        let relative = car.at(w.point) - support_vel;
        if !ready {
            w.omega = relative.dot(w.fwd) / r;
        }
        w.compression = rest - length;

        let speed = -relative.dot(w.normal) / incidence;
        let corner_inv = car.inverse(w.point, w.normal, w.normal)
            + road.motion.inverse(w.point, w.normal, w.normal);
        let mass = quarter_mass.min(1.0 / corner_inv.max(1e-8));
        let k = rate.min(0.35 * mass / (frame.dt * frame.dt));
        let damper = if speed >= 0.0 {
            bump
        } else {
            bump * vcfg.rebound
        };
        let damp = damper.min(0.78 * mass / frame.dt);
        let over = (w.compression - travel).max(0.0);
        let spring = k * (w.compression + vcfg.bump_stop * over);
        w.cap = (10.0 * quarter_mass * frame.gravity.y.abs().max(9.81)).min(2_000_000.0);
        w.load = ((spring + damp * speed) / incidence).clamp(0.0, w.cap);

        out.wheels[i][0] = clamped_len;
        out.normals[i] = w.normal.to_array();
        out.points[i] = w.point.to_array();
        out.support[i] = road.key;
        out.material[i] = road.material;
        out.road_speed[i] = support_vel.to_array();
        out.contacts += 1;
    }

    // Sample per-wheel atmosphere wetness and optional WaterField wading wetness/drag.
    for i in 0..count {
        let explicit_fresh =
            ground.source[i] != 0 && frame.tick.saturating_sub(ground.stamp[i]) <= 3;
        out.wet[i] = if explicit_fresh {
            ground.wet[i]
        } else if ground.present && out.support[i] != 0 {
            sample_atmosphere(ctx, cfg, Vec3::from_array(out.points[i])).1
        } else {
            body_wet
        };

        if ground.active[i]
            && (cfg.water_coupling.wheel_water_wetness || cfg.water_coupling.wheel_water_drag > 0.0)
        {
            let hub = hub_centers[i];
            let r = vcfg.mounts[i][3];
            if let Some((ws, _)) = sample_water(ctx, hub) {
                let bottom_y = hub.y - r;
                if ws.height > bottom_y {
                    let sub = ((ws.height - bottom_y) / (2.0 * r).max(0.01)).clamp(0.0, 1.0);
                    if cfg.water_coupling.wheel_water_wetness && !explicit_fresh {
                        out.wet[i] = out.wet[i].max(sub);
                    }
                    if cfg.water_coupling.wheel_water_drag > 0.0 {
                        let v_rel = car.at(hub) - ws.velocity;
                        let v_mag = sqrt_f32(v_rel.length_squared());
                        if v_mag > 1e-4 {
                            let width = if ground.present {
                                ground.width[i]
                            } else {
                                0.22
                            };
                            let area = 2.0 * r * width * sub;
                            let rho = (ws.density * 1000.0).max(1.0);
                            let raw = -v_rel
                                * (0.5
                                    * rho
                                    * 0.8
                                    * cfg.water_coupling.wheel_water_drag
                                    * area
                                    * v_mag);
                            let cap = (0.5 * quarter_mass * v_mag / frame.dt).min(1.0e6);
                            let mag = sqrt_f32(raw.length_squared());
                            let force = if mag > cap { raw * (cap / mag) } else { raw };
                            water_drags.push((hub, force));
                        }
                    }
                }
            }
        }
    }

    for road in &mut roads {
        if road.motion.inv_mass > 0.0 {
            road.motion.v += frame.gravity * (road.gravity_scale * frame.dt);
        }
    }

    // Equal and opposite anti-roll bar transfer across paired axles.
    let max_axle = ground.axle[..count].iter().copied().max().unwrap_or(0) as usize;
    for pair in 0..max_axle {
        let mut group = (0..count).filter(|&i| ground.axle[i] as usize == pair + 1);
        let (Some(i), Some(j)) = (group.next(), group.next()) else {
            continue;
        };
        let a = all[i];
        let b_w = all[j];
        if a.cap > 0.0 && b_w.cap > 0.0 {
            let stiffness = vcfg.anti_roll.get(pair).copied().unwrap_or(4500.0);
            let shift = (stiffness * (a.compression - b_w.compression))
                .clamp(-a.load.min(b_w.cap - b_w.load), b_w.load.min(a.cap - a.load));
            all[i].load += shift;
            all[j].load -= shift;
        }
    }

    for (i, w) in all[..count].iter_mut().enumerate() {
        let road = &roads[w.road];
        if w.load <= 0.0 {
            continue;
        }
        let weight = quarter_mass * frame.gravity.y.abs().max(1.0);
        let [peak, slide, tail, bias] = ground.curve[i];
        let sensitivity = (1.0 + bias * (1.0 - w.load / weight)).clamp(0.5, 1.5);
        let v = car.at(w.point) - road.motion.at(w.point);
        let u = v.dot(w.fwd);
        let rim = w.omega * w.radius;
        let s = (rim - u).abs() / u.abs().max(rim.abs()).max(0.5);
        let loss = ((s - peak) / (slide - peak)).clamp(0.0, 1.0);
        let falloff = 1.0 - loss * (1.0 - tail);
        let wet_loss = road.wet_loss_override.unwrap_or(vcfg.wet_loss);
        let friction =
            (road.grip * vcfg.rubber[i][1] * sensitivity * falloff * (1.0 - out.wet[i] * wet_loss))
                .min(4.0);
        w.limit = friction * w.load;
        w.resistance = road.rolling * w.load * w.radius;
    }

    (all, roads, water_drags)
}
