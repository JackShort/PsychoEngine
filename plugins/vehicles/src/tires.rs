//! Drivetrain distribution, selective braking and an implicit combined-slip solve.
use crate::{
    Frame, N, Report, Setup,
    contact::{Road, Wheel},
    math::*,
};

#[inline(always)]
fn relative(car: &Motion, road: &Motion, w: &Wheel) -> (f32, f32) {
    let v = sub(car.at(w.point), road.at(w.point));
    (dot(v, w.fwd), dot(v, w.right))
}

fn drive(
    car: &Motion,
    ws: &mut [Wheel; N],
    roads: &[Road; N + 1],
    c: &Setup,
    dt: f32,
    out: &mut Report,
) {
    let [_, _, brake, park] = c.controls;
    let mut shaft = 0.;
    let mut rotor = 0.;
    let mut weights = [0f32; 3];
    let mut coupling = c.coupling;
    for (i, w) in ws[..c.count].iter().enumerate() {
        for j in 0..3 {
            weights[j] += c.roles[i][j + 1].max(0.);
        }
        let driven = c.roles[i][1].max(0.);
        shaft += w.omega * driven;
        if driven > 0. {
            rotor += w.inertia;
            coupling = coupling.min(0.72 * w.inertia / dt);
        }
    }
    shaft /= weights[0].max(1e-6);
    let axle = crate::power::run(c, shaft, rotor, dt, out);
    let torques = crate::power::transfer(c, &axle, ws, weights[0], dt);
    let (mut lo, mut hi) = (c.mounts[0][2], c.mounts[0][2]);
    for m in &c.mounts[..c.count] {
        lo = lo.min(m[2]);
        hi = hi.max(m[2]);
    }
    let (s, cos) = sin_cos(out.rack);
    let max_yaw = 9.81 / out.speed.abs().max(1.);
    let aim = (-s * out.speed / (cos * (hi - lo).max(0.3))).clamp(-max_yaw, max_yaw);
    let error = aim - out.yaw;
    let intervention =
        (error.abs() - 0.09).clamp(0., 1.) * c.stability * (out.speed.abs() - 1.).clamp(0., 1.);
    out.assisted[2] = intervention;
    if axle.model == 3 && out.contacts > 0 {
        let lateral = crate::signals::power::<f32>(c.id, crate::key("lateralAid"));
        let yaw = crate::signals::power::<f32>(c.id, crate::key("yawAid"));
        let force = (-3. * out.lateral).clamp(-8., 8.) * lateral / car.inv_mass;
        crate::psy::force(c.id, mul(car.axes.0[0], force));
        crate::psy::torque(
            c.id,
            mul(
                car.axes.0[1],
                (3. * error).clamp(-4., 4.) * yaw / car.inv_mass,
            ),
        );
        out.assisted[3] = lateral.max(yaw);
    }
    for (i, w) in ws[..c.count].iter_mut().enumerate() {
        let role = c.roles[i];
        let driven = role[1].max(0.);
        let mut applied = torques[i];
        let mut service = c.brakes * brake.max(0.) * role[2].max(0.) / weights[1].max(1e-6);
        let parking = c.park * park.max(0.) * role[3].max(0.) / weights[2].max(1e-6);
        if w.load > 0. {
            let (u, _) = relative(car, &roads[w.road].motion, w);
            // Torque headroom to the target slip in one step. Parking torque
            // remains independent so a parked wheel can intentionally lock.
            if c.mounts[i][0] * error * out.speed < 0. {
                service += c.brakes * intervention * role[2].max(0.) / weights[1].max(1e-6);
            }
            let requested = applied;
            let braking = service;
            let free_speed = u.abs().max(0.75) / w.radius;
            let available = w.limit * w.radius;
            let headroom = (1.12 * free_speed - w.omega * applied.signum()) * w.inertia / dt;
            let controlled = applied.abs().min((0.97 * available + headroom).max(0.));
            applied += c.traction * (controlled * applied.signum() - applied);
            let abs_blend = c.abs * (u.abs() - 1.).clamp(0., 1.);
            let unlocked = (w.omega * u.signum() - 0.88 * free_speed) * w.inertia / dt;
            service += abs_blend * (service.min((0.93 * available + unlocked).max(0.)) - service);
            let abs = 1. - service / braking.max(1e-6);
            let tc = 1. - applied.abs() / requested.abs().max(1e-6);
            out.aids[i] = [
                if braking > 1e-6 { abs.max(0.) } else { 0. },
                if requested.abs() > 1e-6 {
                    tc.max(0.)
                } else {
                    0.
                },
            ];
            out.assisted[0] = out.assisted[0].max(out.aids[i][0]);
            out.assisted[1] = out.assisted[1].max(out.aids[i][1]);
        }
        // The weighted viscous coupling sums to zero axle torque.
        w.drive = applied
            + if axle.model == 0 {
                coupling * driven / weights[0].max(1e-6) * (shaft - w.omega)
            } else {
                0.
            };
        w.brake = service + parking + w.resistance;
        out.kw += w.omega * applied * 0.001;
        w.omega += w.drive * dt / w.inertia;
    }
    if axle.model != 0 {
        crate::power::record(c, ws);
    }
}

/// Per-contact two-axis inverse effective mass plus compliance in impulse
/// units. A stationary patch can stick. At speed, stiffness is proportional
/// to normal load, with slip ratio and lateral slip as the elastic inputs.
fn prepare(car: &Motion, road: &Motion, w: &mut Wheel, rubber: Q, dt: f32) {
    let (u, v) = relative(car, road, w);
    let speed = sqrt(u * u + v * v).max(0.02);
    let flex = speed / (w.load * dt).max(1e-5);
    w.cx = flex / rubber[2].max(0.01);
    w.cy = flex / rubber[3].max(0.01);
    let k = |a, b| car.inverse(w.point, a, b) + road.inverse(w.point, a, b);
    w.xx = k(w.fwd, w.fwd);
    w.yy = k(w.right, w.right);
}

/// Solve the locked rotor first. If its required brake impulse exceeds the
/// available brake torque, solve the rolling branch including wheel inertia.
/// Project the combined impulse onto one friction disk and update both bodies.
#[inline(always)]
fn patch(car: &Motion, road: &Motion, w: &mut Wheel, dt: f32) -> V {
    let (u, v) = relative(car, road, w);
    let u0 = u - w.xx * w.jx;
    let v0 = v - w.yy * w.jy;
    let ky = w.yy + w.cy;
    let kx = (w.xx + w.cx).max(1e-9);
    let locked = -u0 / kx;
    let residual = approach(
        w.omega - locked * w.radius / w.inertia,
        0.,
        dt * w.brake / w.inertia,
    );
    let mut jx = locked + residual * w.radius / (kx + w.radius * w.radius / w.inertia);
    let mut jy = -v0 / ky;
    let magnitude = sqrt(jx * jx + jy * jy);
    if magnitude > w.limit * dt {
        let scale = w.limit * dt / magnitude;
        jx *= scale;
        jy *= scale;
    }
    let dx = (jx - w.jx) * 0.8;
    let dy = (jy - w.jy) * 0.8;
    w.jx += dx;
    w.jy += dy;
    add(mul(w.fwd, dx), mul(w.right, dy))
}

pub fn solve(
    car: &mut Motion,
    ws: &mut [Wheel; N],
    roads: &mut [Road; N + 1],
    c: &Setup,
    frame: &Frame,
    out: &mut Report,
) {
    let dt = frame.dt;
    drive(car, ws, roads, c, dt, out);
    for w in &ws[..c.count] {
        if w.load > 0. {
            let j = mul(w.normal, w.load * dt);
            car.impulse(j, w.point);
            let road = &mut roads[w.road].motion;
            if road.inv_mass > 0. {
                road.impulse(mul(j, -1.), w.point);
            }
        }
    }
    for (i, w) in ws[..c.count].iter_mut().enumerate() {
        if w.limit > 0. {
            prepare(car, &roads[w.road].motion, w, c.rubber[i], dt);
        }
    }
    // Evaluate both sides of each axle at the same predicted velocity.
    // Damped block iteration prevents traversal order from steering the car.
    let axles = c.count.div_ceil(2);
    for pass in 0..5 {
        for pair in 0..axles {
            let start = 2 * if pass & 1 == 0 {
                pair
            } else {
                axles - 1 - pair
            };
            let wheels = &mut ws[start..(start + 2).min(c.count)];
            let mut delta = [[0.; 3]; 2];
            for (i, w) in wheels.iter_mut().enumerate() {
                if w.limit > 0. {
                    delta[i] = patch(car, &roads[w.road].motion, w, dt);
                }
            }
            for (i, w) in wheels.iter().enumerate() {
                if w.limit <= 0. {
                    continue;
                }
                car.impulse(delta[i], w.point);
                let road = &mut roads[w.road].motion;
                if road.inv_mass > 0. {
                    road.impulse(mul(delta[i], -1.), w.point);
                }
            }
        }
    }
    for (i, w) in ws[..c.count].iter().enumerate() {
        let before = w.omega - w.jx * w.radius / w.inertia;
        let spin = approach(before, 0., dt * w.brake / w.inertia);
        out.wheels[i][2] = spin;
        out.wheels[i][3] = (w.phase + spin * dt) % core::f32::consts::TAU;
        let fx = w.jx / dt;
        let fy = w.jy / dt;
        let utilization = if w.limit > 0. {
            sqrt(fx * fx + fy * fy) / w.limit
        } else {
            0.
        };
        out.forces[i] = [fx, fy, w.load, w.limit];
        out.torques[i] = [
            w.drive,
            (before - spin) * w.inertia / dt,
            w.resistance,
            utilization,
        ];
        if w.load > 0. {
            let (u, v) = relative(car, &roads[w.road].motion, w);
            let rim = spin * w.radius;
            let ratio = (rim - u) / u.abs().max(rim.abs()).max(0.5);
            out.slip[i] = [ratio, angle(v, u.abs().max(0.3)), u, v];
        }
    }
}
