//! Drivetrain distribution, selective ABS/TC/ESC braking, arcade handling aids,
//! and the 5-pass damped implicit combined-slip tire impulse solver.

use crate::contact::{Road, Wheel};
use crate::ground::{GroundView, StepReport};
use crate::math::{Motion, Q, StepFrame, angle, approach, sin_cos, sqrt_f32};
use crate::power;
use crate::schema::VehicleEntry;
use glam::Vec3;

#[inline(always)]
fn relative(car: &Motion, road: &Motion, w: &Wheel) -> (f32, f32) {
    let v = car.at(w.point) - road.at(w.point);
    (v.dot(w.fwd), v.dot(w.right))
}

/// Optional arcade lateral-damping force and yaw-tracking torque to apply to the chassis.
#[derive(Clone, Copy, Debug, Default)]
pub struct ArcadeWrench {
    pub force: Option<Vec3>,
    pub torque: Option<Vec3>,
}

#[allow(clippy::too_many_arguments)]
fn drive(
    car: &Motion,
    ws: &mut [Wheel],
    roads: &[Road],
    entry: &mut VehicleEntry,
    ground: &GroundView,
    roles: &[Q],
    frame: &StepFrame,
    out: &mut StepReport,
) -> ArcadeWrench {
    let count = (entry.vehicle.count as usize).min(ws.len());
    if count == 0 {
        return ArcadeWrench::default();
    }
    let dt = frame.dt;
    let [_, _, brake, park] = entry.vehicle.controls;
    let mut shaft = 0.0f32;
    let mut rotor = 0.0f32;
    let mut weights = [0.0f32; 3];
    let mut coupling = entry.vehicle.coupling;
    for (i, w) in ws[..count].iter().enumerate() {
        for j in 0..3 {
            weights[j] += roles[i][j + 1].max(0.0);
        }
        let driven = roles[i][1].max(0.0);
        shaft += w.omega * driven;
        if driven > 0.0 {
            rotor += w.inertia;
            coupling = coupling.min(0.72 * w.inertia / dt);
        }
    }
    shaft /= weights[0].max(1e-6);

    let axle = power::run(entry, frame.tick, shaft, rotor, dt, out);
    let torques = power::transfer(entry, ground, roles, &axle, ws, weights[0], dt);

    let (mut lo, mut hi) = (entry.vehicle.mounts[0][2], entry.vehicle.mounts[0][2]);
    for m in &entry.vehicle.mounts[..count] {
        lo = lo.min(m[2]);
        hi = hi.max(m[2]);
    }
    let (s, cos) = sin_cos(out.rack);
    let max_yaw = 9.81 / out.speed.abs().max(1.0);
    let aim = (-s * out.speed / (cos * (hi - lo).max(0.3))).clamp(-max_yaw, max_yaw);
    let error = aim - out.yaw;
    let intervention = (error.abs() - 0.09).clamp(0.0, 1.0)
        * entry.vehicle.stability
        * (out.speed.abs() - 1.0).clamp(0.0, 1.0);
    out.assisted[2] = intervention;

    let mut arcade_wrench = ArcadeWrench::default();
    if axle.model == 3 && out.contacts > 0 {
        let (lateral, yaw) = entry
            .drive
            .as_ref()
            .map_or((0.0, 0.0), |d| (d.config.lateral_aid, d.config.yaw_aid));
        let force_mag = (-3.0 * out.lateral).clamp(-8.0, 8.0) * lateral / car.inv_mass;
        arcade_wrench.force = Some(car.axes.x_axis() * force_mag);
        arcade_wrench.torque =
            Some(car.axes.y_axis() * ((3.0 * error).clamp(-4.0, 4.0) * yaw / car.inv_mass));
        out.assisted[3] = lateral.max(yaw);
    }

    let vcfg = &entry.vehicle;
    for (i, w) in ws[..count].iter_mut().enumerate() {
        let role = roles[i];
        let driven = role[1].max(0.0);
        let mut applied = torques[i];
        let mut service = vcfg.brake_torque * brake.max(0.0) * role[2].max(0.0) / weights[1].max(1e-6);
        let parking = vcfg.park_torque * park.max(0.0) * role[3].max(0.0) / weights[2].max(1e-6);
        if w.load > 0.0 {
            let (u, _) = relative(car, &roads[w.road].motion, w);
            if vcfg.mounts[i][0] * error * out.speed < 0.0 {
                service += vcfg.brake_torque * intervention * role[2].max(0.0) / weights[1].max(1e-6);
            }
            let requested = applied;
            let braking = service;
            let free_speed = u.abs().max(0.75) / w.radius;
            let available = w.limit * w.radius;
            let headroom = (1.12 * free_speed - w.omega * applied.signum()) * w.inertia / dt;
            let controlled = applied.abs().min((0.97 * available + headroom).max(0.0));
            applied += vcfg.traction * (controlled * applied.signum() - applied);
            let abs_blend = vcfg.abs * (u.abs() - 1.0).clamp(0.0, 1.0);
            let unlocked = (w.omega * u.signum() - 0.88 * free_speed) * w.inertia / dt;
            service += abs_blend * (service.min((0.93 * available + unlocked).max(0.0)) - service);
            let abs_ratio = 1.0 - service / braking.max(1e-6);
            let tc_ratio = 1.0 - applied.abs() / requested.abs().max(1e-6);
            out.aids[i] = [
                if braking > 1e-6 {
                    abs_ratio.max(0.0)
                } else {
                    0.0
                },
                if requested.abs() > 1e-6 {
                    tc_ratio.max(0.0)
                } else {
                    0.0
                },
            ];
            out.assisted[0] = out.assisted[0].max(out.aids[i][0]);
            out.assisted[1] = out.assisted[1].max(out.aids[i][1]);
        }
        w.drive = applied
            + if axle.model == 0 {
                coupling * driven / weights[0].max(1e-6) * (shaft - w.omega)
            } else {
                0.0
            };
        w.brake = service + parking + w.resistance;
        out.kw += w.omega * applied * 0.001;
        w.omega += w.drive * dt / w.inertia;
    }

    if axle.model != 0 {
        power::record(entry, ground, ws);
    }
    arcade_wrench
}

fn prepare(car: &Motion, road: &Motion, w: &mut Wheel, rubber: Q, dt: f32) {
    let (u, v) = relative(car, road, w);
    let speed = sqrt_f32(u * u + v * v).max(0.02);
    let flex = speed / (w.load * dt).max(1e-5);
    w.cx = flex / rubber[2].max(0.01);
    w.cy = flex / rubber[3].max(0.01);
    let k = |a, b| car.inverse(w.point, a, b) + road.inverse(w.point, a, b);
    w.xx = k(w.fwd, w.fwd);
    w.yy = k(w.right, w.right);
}

#[inline(always)]
fn patch(car: &Motion, road: &Motion, w: &mut Wheel, dt: f32) -> Vec3 {
    let (u, v) = relative(car, road, w);
    let u0 = u - w.xx * w.jx;
    let v0 = v - w.yy * w.jy;
    let ky = w.yy + w.cy;
    let kx = (w.xx + w.cx).max(1e-9);
    let locked = -u0 / kx;
    let residual = approach(
        w.omega - locked * w.radius / w.inertia,
        0.0,
        dt * w.brake / w.inertia,
    );
    let mut jx = locked + residual * w.radius / (kx + w.radius * w.radius / w.inertia);
    let mut jy = -v0 / ky;
    let magnitude = sqrt_f32(jx * jx + jy * jy);
    if magnitude > w.limit * dt {
        let scale = w.limit * dt / magnitude;
        jx *= scale;
        jy *= scale;
    }
    let dx = (jx - w.jx) * 0.8;
    let dy = (jy - w.jy) * 0.8;
    w.jx += dx;
    w.jy += dy;
    w.fwd * dx + w.right * dy
}

#[allow(clippy::too_many_arguments)]
pub fn solve(
    car: &mut Motion,
    ws: &mut [Wheel],
    roads: &mut [Road],
    entry: &mut VehicleEntry,
    ground: &GroundView,
    roles: &[Q],
    frame: &StepFrame,
    out: &mut StepReport,
) -> ArcadeWrench {
    let count = (entry.vehicle.count as usize).min(ws.len());
    if count == 0 {
        return ArcadeWrench::default();
    }
    let dt = frame.dt;
    let arcade = drive(car, ws, roads, entry, ground, roles, frame, out);

    for w in &ws[..count] {
        if w.load > 0.0 {
            let j = w.normal * (w.load * dt);
            car.impulse(j, w.point);
            let road = &mut roads[w.road].motion;
            if road.inv_mass > 0.0 {
                road.impulse(-j, w.point);
            }
        }
    }
    for (i, w) in ws[..count].iter_mut().enumerate() {
        if w.limit > 0.0 {
            prepare(car, &roads[w.road].motion, w, entry.vehicle.rubber[i], dt);
        }
    }

    // Damped symmetric axle-pair passes prevent traversal order from steering the chassis.
    let axles = count.div_ceil(2);
    for pass in 0..5 {
        for pair in 0..axles {
            let start = 2 * if (pass & 1) == 0 {
                pair
            } else {
                axles - 1 - pair
            };
            let end = (start + 2).min(count);
            let wheels = &mut ws[start..end];
            let mut delta = [Vec3::ZERO; 2];
            for (i, w) in wheels.iter_mut().enumerate() {
                if w.limit > 0.0 {
                    delta[i] = patch(car, &roads[w.road].motion, w, dt);
                }
            }
            for (i, w) in wheels.iter().enumerate() {
                if w.limit <= 0.0 {
                    continue;
                }
                car.impulse(delta[i], w.point);
                let road = &mut roads[w.road].motion;
                if road.inv_mass > 0.0 {
                    road.impulse(-delta[i], w.point);
                }
            }
        }
    }

    for (i, w) in ws[..count].iter().enumerate() {
        let before = w.omega - w.jx * w.radius / w.inertia;
        let spin = approach(before, 0.0, dt * w.brake / w.inertia);
        out.wheels[i][2] = spin;
        out.wheels[i][3] = (w.phase + spin * dt) % std::f32::consts::TAU;
        let fx = w.jx / dt;
        let fy = w.jy / dt;
        let utilization = if w.limit > 0.0 {
            sqrt_f32(fx * fx + fy * fy) / w.limit
        } else {
            0.0
        };
        out.forces[i] = [fx, fy, w.load, w.limit];
        out.torques[i] = [
            w.drive,
            (before - spin) * w.inertia / dt,
            w.resistance,
            utilization,
        ];
        if w.load > 0.0 {
            let (u, v) = relative(car, &roads[w.road].motion, w);
            let rim = spin * w.radius;
            let ratio = (rim - u) / u.abs().max(rim.abs()).max(0.5);
            out.slip[i] = [ratio, angle(v, u.abs().max(0.3)), u, v];
        }
    }

    arcade
}
