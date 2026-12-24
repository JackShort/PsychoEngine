//! Random access for independent births. This is the closed form of the
//! stepper's kick then drift sequence. It never allocates a particle slot,
//! advances a clock, consumes an ordinal or walks previous simulation ticks.
use super::*;
use plan::op;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SampleError {
    Emitter,
    Space,
    Dynamic,
    Event,
    Module(usize),
    Expired,
    Nonfinite,
}

pub fn sample_motion(
    p: &Plan,
    ei: usize,
    seed: u32,
    ordinal: u32,
    anchor: Vec3,
    ticks: u32,
) -> Result<Particle, SampleError> {
    let emitters = emitters(p);
    let e = emitters.get(ei).ok_or(SampleError::Emitter)?;
    if e.flags & LOCAL != 0 {
        return Err(SampleError::Space);
    }
    if e.inherit != 0. || e.width_param != 0 || e.tint_param != 0 || e.shape_scale_param != 0 || e.flags & 0xff00 != 0
        || p.magic==plan::CHOICE_MAGIC && p.choices.shapes[ei]!=0 {
        return Err(SampleError::Dynamic);
    }
    let mut dv = [0.; 3];
    for (i, m) in e.modules[..e.module_count as usize].iter().enumerate() {
        if m.param != 0 || p.magic==plan::CHOICE_MAGIC&&m.curve!=0&&p.choices.curves[m.curve as usize-1]!=0 {
            return Err(SampleError::Module(i));
        }
        match m.op {
            op::GRAVITY => dv = add(dv, scale(xyz(m.a), DT)),
            op::STRETCH | op::OPACITY | op::SIZE | op::ROTATION | op::COLOR | op::TEMPERATURE => {}
            _ => return Err(SampleError::Module(i)),
        }
    }
    if e.event_count != 0
        || emitters.iter().any(|src| {
            src.events[..src.event_count as usize]
                .iter()
                .any(|ev| ev.target as usize == ei)
        })
    {
        return Err(SampleError::Event);
    }
    let n = ticks as f32;
    if n * DT >= e.life {
        return Err(SampleError::Expired);
    }
    let first = p.members[..emitters.len()]
        .iter()
        .position(|&k| k == p.members[ei])
        .ok_or(SampleError::Emitter)?;
    let salt = spawn::salt(p, ei, control::instance_seed(p, first, seed));
    let birth = hash(salt ^ ordinal);
    let instance=Instance::default();
    let origin = add(anchor, spawn::shape(p, ei, e, birth,&instance));
    let velocity = spawn::velocity(e, birth);
    let at = |t: f32| {
        add(
            origin,
            scale(add(velocity, scale(dv, 0.5 * (t + 1.))), t * DT),
        )
    };
    let mut a = Particle {
        body: ir::Particle {
            life: e.life,
            age: n * DT,
            size: e.width,
            tint: e.tint,
            attrs: e.attributes,
            position: at(n),
            previous: at((n - 1.).max(0.)),
            velocity: add(velocity, scale(dv, n)),
            ..ir::Particle::default()
        },
        ordinal,
        origin,
        ticks,
        ..Particle::default()
    };
    if !finite(a.body.previous)
        || !output::appearance(p, e, &instance, &mut a, update::Stages::new(e))
    {
        return Err(SampleError::Nonfinite);
    }
    Ok(a)
}
