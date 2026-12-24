//! Composite rigid-body mass frame and energy-conserving physical separation.
//!
//! Resolves the retained solid assembly in deterministic slot order, verifies
//! passive child releases against the incoming center-of-mass velocity field
//! and rotational kinetic energy, and publishes a single atomic
//! `BodyAction::MassProperties` edit directly on `world::Physics`.

use crate::math::{Axes, BodySnapshot, MassFrameData, Q, V, norm_q, norm_v};
use crate::principal;
use crate::schema::{MassComponent, VehicleEntry};
use glam::Vec3;
use std::collections::BTreeSet;
use world::{BodyAction, BodyKind, Physics};

fn point(row: Q) -> Vec3 {
    Vec3::new(row[1], row[2], row[3])
}

fn close(x: f32, y: f32) -> bool {
    (x - y).abs() <= 2e-5 * (1.0 + x.abs().max(y.abs()))
}

fn same(a: Vec3, b: Vec3) -> bool {
    close(a.x, b.x) && close(a.y, b.y) && close(a.z, b.z)
}

/// Host poses use single precision. At distant origins permit a few ULPs while
/// keeping velocity and angular checks origin-independent.
fn same_origin(a: Vec3, b: Vec3) -> bool {
    let a = a.to_array();
    let b = b.to_array();
    (0..3).all(|i| (a[i] - b[i]).abs() <= 2e-5 + 3.0 * f32::EPSILON * a[i].abs().max(b[i].abs()))
}

fn spin_energy(b: &BodySnapshot, frame: &MassFrameData) -> f64 {
    let w = Axes::of(frame.inertia_orientation)
        .local(Axes::of(b.rotation).local(b.angular_velocity))
        .to_array();
    let mut value = 0.0f64;
    for (i, x) in w.into_iter().enumerate() {
        let rate = f64::from(x);
        value += 0.5 * f64::from(frame.inertia[i]) * rate * rate;
    }
    value
}

fn drift_energy(mass: f32, relative: Vec3) -> f64 {
    let v = relative.to_array().map(f64::from);
    0.5 * f64::from(mass) * (v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}

/// Body-space inertia tensor in double precision so successive detachments do
/// not accumulate rounding error from rounded principal moments.
#[derive(Clone, Copy)]
struct Tensor {
    diag: [f64; 3],
    off: [f64; 3],
}

impl Tensor {
    fn empty() -> Self {
        Self {
            diag: [0.0; 3],
            off: [0.0; 3],
        }
    }

    fn add(&mut self, solid: Q, principal_diag: V, off: V, center: [f64; 3]) {
        let p = [solid[1], solid[2], solid[3]];
        for i in 0..3 {
            let j = (i + 1) % 3;
            let k = (i + 2) % 3;
            let x = f64::from(p[j]) - center[j];
            let y = f64::from(p[k]) - center[k];
            self.diag[i] += f64::from(principal_diag[i]) + f64::from(solid[0]) * (x * x + y * y);
            self.off[i] += f64::from(off[i]) - f64::from(solid[0]) * x * y;
        }
    }

    fn project(moments: V, axes: Axes) -> Self {
        let mut t = Self::empty();
        let cols = [
            axes.x_axis().to_array().map(f64::from),
            axes.y_axis().to_array().map(f64::from),
            axes.z_axis().to_array().map(f64::from),
        ];
        for i in 0..3 {
            for k in 0..3 {
                let m = f64::from(moments[k]);
                let axis = cols[k];
                t.diag[i] += m * axis[i] * axis[i];
                t.off[i] += m * axis[(i + 1) % 3] * axis[(i + 2) % 3];
            }
        }
        t
    }

    fn matches(&self, other: &Self) -> bool {
        let scale = self.diag.into_iter().fold(0.0f64, f64::max);
        let tolerance = 8e-6 * scale + 1e-12;
        (0..3).all(|i| {
            (other.diag[i] - self.diag[i]).abs() <= tolerance
                && (other.off[i] - self.off[i]).abs() <= tolerance
        })
    }
}

fn aggregate(cfg: &MassComponent, attached: &[bool]) -> Result<(f32, V, Tensor), u32> {
    let count = (cfg.count as usize).min(attached.len());
    let mut mass = f64::from(cfg.base[0]);
    let mut center = [
        mass * f64::from(cfg.base[1]),
        mass * f64::from(cfg.base[2]),
        mass * f64::from(cfg.base[3]),
    ];
    for i in 0..count {
        if !attached[i] {
            continue;
        }
        let solid = cfg.solids[i];
        let kg = f64::from(solid[0]);
        mass += kg;
        for k in 0..3 {
            center[k] += f64::from(solid[1 + k]) * kg;
        }
    }
    if cfg.base[0] < 0.001 || !(0.001..=1e6).contains(&mass) {
        return Err(45);
    }
    for c in &mut center {
        *c /= mass;
    }
    let mut tensor = Tensor::empty();
    tensor.add(cfg.base, cfg.inertia, cfg.fixed_products, center);
    for i in 0..count {
        if attached[i] {
            tensor.add(cfg.solids[i], cfg.moments[i], cfg.products[i], center);
        }
    }
    Ok((mass as f32, center.map(|x| x as f32), tensor))
}

fn released_frame(
    cfg: &MassComponent,
    i: usize,
    parent: &BodySnapshot,
    child: &BodySnapshot,
    physics: &Physics,
) -> Result<f64, u32> {
    let frame = MassFrameData::from_physics(physics, &child.id).ok_or(46u32)?;
    if !same(Vec3::from_array(frame.center_of_mass), Vec3::ZERO)
        || !close(frame.mass, cfg.solids[i][0])
    {
        return Err(46);
    }
    let destination = Axes::of(parent.rotation);
    let child_space = Axes::of(child.rotation);
    let principal_axes = Axes::of(frame.inertia_orientation);
    let axes = Axes(destination.0.transpose() * child_space.0 * principal_axes.0);
    let desired = Tensor {
        diag: cfg.moments[i].map(f64::from),
        off: cfg.products[i].map(f64::from),
    };
    if !desired.matches(&Tensor::project(frame.inertia, axes)) {
        return Err(46);
    }
    Ok(spin_energy(child, &frame) + drift_energy(frame.mass, child.velocity - parent.velocity))
}

/// Reconcile the enabled part/wheel mask and prepared free bodies as one atomic
/// transaction on `physics`. Returns the effective `MassFrameData` for this tick.
pub fn prepare(
    entry: &mut VehicleEntry,
    body: &mut BodySnapshot,
    tick: u32,
    physics: &mut Physics,
) -> Result<MassFrameData, String> {
    let previous = MassFrameData::from_physics(physics, &body.id)
        .ok_or_else(|| format!("vehicles.mass(40): missing mass frame on {}", body.id))?;
    let Some(mass_ref) = &entry.mass else {
        return Ok(previous);
    };
    let count = mass_ref.config.count as usize;
    let wheel_offset = mass_ref.config.wheel_slot_offset.max(1) as usize;
    let wheel_count = entry.vehicle.count as usize;
    let current_attached: Vec<bool> = (0..count)
        .map(|i| {
            let slot = mass_ref.config.slots.get(i).copied().unwrap_or(0) as usize;
            if slot < wheel_offset {
                entry
                    .parts
                    .as_ref()
                    .is_some_and(|p| slot < p.config.count as usize && p.is_slot_active(slot))
            } else {
                let w = slot - wheel_offset;
                entry
                    .ground
                    .as_ref()
                    .is_some_and(|g| w < wheel_count && g.is_slot_active(w))
            }
        })
        .collect();
    let mut low_mask = 0u32;
    for (i, &on) in current_attached.iter().enumerate() {
        let slot = mass_ref.config.slots.get(i).copied().unwrap_or(0);
        if on && slot < 32 {
            low_mask |= 1u32 << slot;
        }
    }

    let Some(mass_entry) = &mut entry.mass else {
        return Ok(previous);
    };
    mass_entry.config.ensure_len();

    let first = mass_entry.runtime.updated == 0;
    let old: Vec<bool> = if first {
        vec![true; count]
    } else if mass_entry.runtime.attached.len() == count {
        mass_entry.runtime.attached.clone()
    } else {
        (0..count)
            .map(|i| {
                let slot = mass_entry.config.slots[i];
                slot < 32 && (mass_entry.runtime.mask & (1u32 << slot)) != 0
            })
            .collect()
    };
    if !first && old == current_attached {
        return Ok(previous);
    }

    let cfg = &mass_entry.config;
    let axes = Axes::of(body.rotation);
    let mut departing_j = 0.0f64;
    let mut release = false;
    let mut attached = false;
    let mut seen_slots = BTreeSet::new();
    let mut seen_free = BTreeSet::new();

    for i in 0..count {
        let slot = cfg.slots[i];
        let solid = cfg.solids[i];
        let Some(child_id) = cfg.free[i].as_deref() else {
            return Err(format!("vehicles.mass(41): missing free body at slot {i}"));
        };
        if solid[0] < 0.001
            || child_id == body.id
            || !seen_free.insert(child_id)
            || !seen_slots.insert(slot)
        {
            return Err(format!("vehicles.mass(41): invalid detachable solid config at slot {i}"));
        }
        let is_attached = current_attached[i];
        if !first && old[i] == is_attached {
            continue;
        }
        let Some(child) = BodySnapshot::from_physics(physics, child_id) else {
            return Err(format!("vehicles.mass(42): unknown release body {child_id}"));
        };
        let live = child.enabled;
        if (!is_attached) != live
            || child.kind != BodyKind::Dynamic
            || !close(child.mass, solid[0])
        {
            return Err(format!(
                "vehicles.mass(43): release body {child_id} enabled/dynamic/mass mismatch"
            ));
        }
        if live {
            let mount = body.world_point(point(solid));
            let lever = axes.world(point(solid) - Vec3::from_array(previous.center_of_mass));
            let expected_v = body.velocity + body.angular_velocity.cross(lever);
            if !same_origin(child.translation, mount)
                || !same(child.velocity, expected_v)
                || !same(child.angular_velocity, body.angular_velocity)
            {
                return Err(format!(
                    "vehicles.mass(44): release body {child_id} pose or velocity handoff mismatch"
                ));
            }
            departing_j += released_frame(cfg, i, body, &child, physics)
                .map_err(|code| format!("vehicles.mass({code}): release body {child_id} tensor mismatch"))?;
            release = true;
        } else if !first {
            attached = true;
        }
    }

    if release && attached {
        return Err("vehicles.mass(47): cannot combine attach and release in the same tick".into());
    }

    let previous_tensor = Tensor::project(previous.inertia, Axes::of(previous.inertia_orientation));
    if release {
        let (mass, center, expected) =
            aggregate(cfg, &old).map_err(|c| format!("vehicles.mass({c}): invalid prior assembly"))?;
        if !close(previous.mass, mass)
            || !same(
                Vec3::from_array(previous.center_of_mass),
                Vec3::from_array(center),
            )
            || !expected.matches(&previous_tensor)
        {
            return Err("vehicles.mass(46): incoming root mass frame does not match assembly".into());
        }
    }

    let (mass, center, tensor) = aggregate(cfg, &current_attached)
        .map_err(|c| format!("vehicles.mass({c}): invalid retained assembly"))?;
    let update = release
        || attached
        || !close(previous.mass, mass)
        || !same(
            Vec3::from_array(previous.center_of_mass),
            Vec3::from_array(center),
        )
        || !tensor.matches(&previous_tensor);

    let frame = if update {
        let (principal_diag, q) = principal::axes(tensor.diag, tensor.off)
            .ok_or_else(|| "vehicles.mass(48): non-positive-definite principal inertia".to_string())?;
        let props = MassFrameData {
            mass,
            center_of_mass: norm_v(center),
            inertia: norm_v(principal_diag.map(|x| x as f32)),
            inertia_orientation: norm_q(q.map(|x| x as f32)),
            auto_inertia: false,
        };
        if !tensor.matches(&Tensor::project(
            props.inertia,
            Axes::of(props.inertia_orientation),
        )) {
            return Err("vehicles.mass(48): principal frame reconstruction error".into());
        }
        let shift = body.angular_velocity.cross(
            axes.world(
                Vec3::from_array(center) - Vec3::from_array(previous.center_of_mass),
            ),
        );
        if release {
            let before = spin_energy(body, &previous);
            let after = departing_j + spin_energy(body, &props) + drift_energy(props.mass, shift);
            let delta = after - before;
            let limit = 1e-4 + 1e-3 * before;
            if !delta.is_finite() || delta.abs() > limit {
                return Err(format!(
                    "vehicles.mass(49): passive release energy drift {delta} exceeds limit {limit}"
                ));
            }
            mass_entry.runtime.handoff_energy =
                norm_q([before as f32, after as f32, delta as f32, limit as f32]);
            mass_entry.runtime.handoff_tick = tick;
        }
        let edit = world::physics::MassProperties {
            mass: Some(props.mass),
            inertia: Some(props.inertia),
            inertia_orientation: Some(props.inertia_orientation),
            center_of_mass: Some(props.center_of_mass),
            auto_inertia: false,
            keep: world::physics::Keep::Velocity,
        };
        physics.apply(&body.id, BodyAction::MassProperties(edit))?;
        body.mass = props.mass;
        body.axis_inertia = norm_v(tensor.diag.map(|x| x as f32));
        body.velocity += shift;
        props
    } else {
        previous
    };

    let c = frame.center_of_mass;
    mass_entry.runtime.updated = tick;
    mass_entry.runtime.mask = low_mask;
    mass_entry.runtime.attached = current_attached;
    mass_entry.runtime.current = norm_q([frame.mass, c[0], c[1], c[2]]);
    mass_entry.runtime.current_inertia = norm_v(body.axis_inertia);
    mass_entry.runtime.current_principal = norm_v(frame.inertia);
    mass_entry.runtime.current_orientation = norm_q(frame.inertia_orientation);
    Ok(frame)
}
