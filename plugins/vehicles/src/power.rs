//! Powertrain solver: fixed electric (model 0), combustion engine + clutch +
//! gearbox (model 1), geared electric (model 2), and arcade (model 3), plus
//! open / locked / limited-slip axle differentials.

use crate::contact::Wheel;
use crate::ground::{GroundView, StepReport};
use crate::math::{Q, norm_f32, norm_q};
use crate::schema::{DEFAULT_AXLES, VehicleEntry, event_kind};
use crate::signals;

const RPM: f32 = 30.0 / std::f32::consts::PI;

pub fn valid(entry: &VehicleEntry) -> bool {
    let Some(d) = &entry.drive else {
        return true;
    };
    let n = d.config.gear_count as i32;
    if d.config.gear > n || d.config.pending_gear > n {
        return false;
    }
    if d.config.up_rpm <= d.config.down_rpm {
        return false;
    }
    if d.config.model == 1 {
        if d.config.curve.len() < 2
            || !d.config.curve.windows(2).all(|pair| pair[1][0] > pair[0][0])
        {
            return false;
        }
        if d.config.idle_rpm >= d.config.redline {
            return false;
        }
    }
    if d.config.ratios.len() < d.config.gear_count as usize {
        return false;
    }
    true
}

pub fn reset(entry: &mut VehicleEntry) {
    let Some(d) = &mut entry.drive else {
        return;
    };
    d.runtime.remaining = 0;
    d.runtime.next_shift = 0;
    d.runtime.phase = 0.0;
    d.runtime.crank = 0.0;
    d.config.pending_gear = d.config.gear;
}

/// Initiate a manual or automatic gear shift (returns status code `0`, `1`, `6`, or `8`).
pub fn shift(entry: &mut VehicleEntry, tick: u32, gear: i32) -> u32 {
    let Some(d) = &mut entry.drive else {
        return 1;
    };
    if gear < -1 || gear > d.config.gear_count as i32 {
        return 6;
    }
    if d.runtime.remaining > 0 {
        return 8;
    }
    if gear == d.config.gear {
        return 0;
    }
    let steps = d.config.shift_ticks;
    d.config.pending_gear = gear;
    d.runtime.remaining = steps;
    d.runtime.next_shift = tick.saturating_add(steps).saturating_add(d.config.lockout);
    if steps == 0 {
        d.config.gear = gear;
        signals::push_event(entry, event_kind::GEAR_COMMITTED, (gear + 1) as u32, tick);
    }
    0
}

fn combustion_torque(rpm: f32, curve: &[[f32; 2]]) -> f32 {
    if curve.is_empty() {
        return 0.0;
    }
    if rpm <= curve[0][0] {
        return curve[0][1];
    }
    for pair in curve.windows(2) {
        let [[a, va], [b, vb]] = [pair[0], pair[1]];
        if rpm <= b {
            return va + (rpm - a) / (b - a) * (vb - va);
        }
    }
    curve[curve.len() - 1][1]
}

fn electric(entry: &VehicleEntry, shaft: f32, ratio: f32, out: &mut StepReport) -> f32 {
    let speed = (shaft * ratio).abs();
    out.rpm = speed * RPM;
    let taper = ((1.0 - out.rpm / entry.vehicle.rpm_limit) * 12.0).clamp(0.0, 1.0);
    (entry.vehicle.power_kw * 1000.0 / speed.max(0.01)).min(entry.vehicle.motor_torque)
        * taper
        * entry.vehicle.controls[0]
}

#[derive(Clone, Copy, Debug)]
pub struct Axle {
    pub model: u32,
    pub torque: f32,
    pub differential: u32,
    pub bias: f32,
}

pub fn run(
    entry: &mut VehicleEntry,
    tick: u32,
    shaft: f32,
    rotor: f32,
    dt: f32,
    out: &mut StepReport,
) -> Axle {
    if entry.drive.is_none() {
        let ratio = entry.vehicle.reduction;
        let eff = entry.vehicle.efficiency;
        let torque = electric(entry, shaft, ratio, out) * ratio * eff;
        return Axle {
            model: 0,
            torque,
            differential: 0,
            bias: 1.0,
        };
    }

    let eff = entry.vehicle.efficiency;
    let controls_throttle = entry.vehicle.controls[0];
    let motor_torque_cfg = entry.vehicle.motor_torque;
    let reduction_cfg = entry.vehicle.reduction;

    let mut commit_gear: Option<i32> = None;
    let mut auto_next: Option<i32> = None;

    let axle = {
        let d = entry.drive.as_mut().unwrap();
        let model = d.config.model;
        let mut gear = d.config.gear;
        let mut remaining = d.runtime.remaining;
        let mut clutch = d.config.clutch;
        let mut phase = 0.0f32;

        if remaining > 0 {
            let total = d.config.shift_ticks.max(1);
            phase = 1.0 - (remaining - 1) as f32 / total as f32;
            remaining -= 1;
            clutch = 0.0;
            if remaining == 0 {
                gear = d.config.pending_gear;
                d.config.gear = gear;
                commit_gear = Some(gear);
            }
            d.runtime.remaining = remaining;
        }

        let final_drive = d.config.final_drive;
        let ratio = final_drive
            * match gear {
                -1 => -d.config.reverse,
                0 => 0.0,
                g => d
                    .config
                    .ratios
                    .get(g as usize - 1)
                    .copied()
                    .unwrap_or(1.0),
            };
        if gear == 0 {
            clutch = 0.0;
        }

        let throttle = controls_throttle.max(0.0);
        let mut slip = 0.0f32;
        let motor;
        let torque;

        if model == 1 {
            let idle = d.config.idle_rpm / RPM;
            let limit = d.config.redline / RPM;
            let inertia = d.config.inertia;
            let crank = d.runtime.crank.max(idle);
            let mapped = combustion_torque(crank * RPM, &d.config.curve);
            let braking =
                d.config.engine_brake * (1.0 - throttle) * ((crank - idle) / idle).clamp(0.0, 1.0);
            motor = mapped * throttle * (10.0 * (1.0 - crank / limit)).clamp(0.0, 1.0) - braking;
            let free = crank + motor * dt / inertia;
            let driven = shaft * ratio;
            slip = free - driven;
            clutch *=
                ((driven / idle).abs().max(throttle * 0.47) + (crank / idle - 1.0).max(0.0) * 0.4)
                    .min(1.0);
            let cap = d.config.capacity * clutch;
            let coupled =
                (slip / (dt * (1.0 / inertia + ratio * ratio / rotor.max(0.001)))).clamp(-cap, cap);
            let speed = (free - dt * coupled / inertia).clamp(idle, limit * 1.2);
            d.runtime.crank = norm_f32(speed);
            out.rpm = speed * RPM;
            torque = coupled * ratio * eff;
        } else if model == 2 {
            // Geared electric uses the vehicle's electric motor envelope through the active gear ratio.
            let speed = (shaft * ratio).abs();
            out.rpm = speed * RPM;
            let taper = ((1.0 - out.rpm / entry.vehicle.rpm_limit) * 12.0).clamp(0.0, 1.0);
            motor = (entry.vehicle.power_kw * 1000.0 / speed.max(0.01))
                .min(motor_torque_cfg)
                * taper
                * controls_throttle;
            torque = motor * ratio * clutch * eff;
        } else {
            let normalized = (out.speed.abs() / d.config.top_speed).min(1.0);
            motor = 0.0;
            torque = throttle
                * motor_torque_cfg
                * reduction_cfg
                * (1.0 - normalized * normalized)
                * ratio.signum()
                * clutch;
        }

        if model != 3
            && gear > 0
            && d.config.automatic
            && remaining == 0
            && tick >= d.runtime.next_shift
        {
            let next = if out.rpm >= d.config.up_rpm && gear < d.config.gear_count as i32 {
                gear + 1
            } else if out.rpm <= d.config.down_rpm && gear > 1 {
                gear - 1
            } else {
                gear
            };
            if next != gear {
                auto_next = Some(next);
            }
        }

        d.runtime.slip = norm_f32(slip);
        d.runtime.shaft = norm_f32(shaft);
        d.runtime.engine_torque = norm_f32(motor);
        d.runtime.engagement = norm_f32(clutch);
        d.runtime.phase = norm_f32(phase);

        Axle {
            model,
            torque,
            differential: d.config.differential,
            bias: d.config.bias,
        }
    };

    if let Some(g) = commit_gear {
        signals::push_event(entry, event_kind::GEAR_COMMITTED, (g + 1) as u32, tick);
    }
    if let Some(next) = auto_next {
        let _ = shift(entry, tick, next);
    }
    axle
}

pub fn transfer(
    entry: &VehicleEntry,
    ground: &GroundView,
    roles: &[Q],
    axle: &Axle,
    ws: &[Wheel],
    total: f32,
    dt: f32,
) -> Vec<f32> {
    let count = (entry.vehicle.count as usize).min(ws.len());
    let mut torques = vec![0.0; count];
    for i in 0..count {
        torques[i] = axle.torque * roles[i][1].max(0.0) / total.max(1e-6) * ground.drive[i];
    }
    if axle.model == 0 || axle.differential == 0 {
        return torques;
    }
    let max_axle = ground.axle[..count].iter().copied().max().unwrap_or(0) as usize;
    for group in 1..=max_axle {
        let mut slots = (0..count).filter(|&i| ground.axle[i] as usize == group && roles[i][1] > 0.0);
        let (Some(a), Some(b)) = (slots.next(), slots.next()) else {
            continue;
        };
        let delta = ws[b].omega - ws[a].omega;
        let inertia = 1.0 / (1.0 / ws[a].inertia + 1.0 / ws[b].inertia);
        let locked = 0.88 * delta * inertia / dt;
        let capacity =
            (torques[a].abs() + torques[b].abs()) * 0.5 * (axle.bias - 1.0) / (axle.bias + 1.0);
        let shift = if axle.differential == 1 {
            locked
        } else {
            (delta * entry.vehicle.coupling)
                .clamp(-capacity.min(locked.abs()), capacity.min(locked.abs()))
        };
        torques[a] += shift;
        torques[b] -= shift;
    }
    torques
}

pub fn record(entry: &mut VehicleEntry, ground: &GroundView, ws: &[Wheel]) {
    let count = (entry.vehicle.count as usize).min(ws.len());
    let max_axle = ground.axle[..count].iter().copied().max().unwrap_or(0) as usize;
    let axle_slots = max_axle.max(DEFAULT_AXLES);
    let mut pairs = vec![[0.0; 4]; axle_slots];
    let mut torque = 0.0f32;
    for (i, w) in ws[..count].iter().enumerate() {
        let group = ground.axle[i];
        torque += w.drive;
        if group == 0 {
            continue;
        }
        let row = &mut pairs[group as usize - 1];
        let k = if entry.vehicle.mounts[i][0] < 0.0 {
            0
        } else {
            1
        };
        row[k] = w.drive;
        row[k + 2] = w.omega;
    }
    if let Some(d) = &mut entry.drive {
        d.runtime.axle_torque = norm_f32(torque);
        d.runtime.axles = pairs.into_iter().map(norm_q).collect();
    }
}
