//! A bounded specialization for common world-space emitters. Pre-resolve
//! constant acceleration, a collision candidate plane and a linear alpha
//! curve once per emitter. The general path handles actual hits, attachment
//! space, user programs, nonlinear curves and other forces.
use super::*;
use plan::op;

struct Coefficients {
    dv: Vec3,
    plane: f32,
    alpha: f32,
    slope: f32,
    end: f32,
}
fn coefficients(p: &Plan, e: &Emitter, frame: Vec3) -> Option<Coefficients> {
    if e.flags & LOCAL != 0 || e.width_param != 0 || e.tint_param != 0 {
        return None;
    }
    let mut k = Coefficients {
        dv: [0.; 3],
        plane: f32::NEG_INFINITY,
        alpha: 1.,
        slope: 0.,
        end: 1.,
    };
    let mut force = false;
    let mut opacity = false;
    for m in &e.modules[..e.module_count as usize] {
        if m.param != 0 {
            return None;
        }
        match m.op {
            op::GRAVITY if !force => {
                force = true;
                k.dv = scale(xyz(m.a), DT)
            }
            op::COLLIDE if m.mode & (WATER | TERRAIN | plan::SCENE | plan::SDF) == 0 => {
                k.plane = k.plane.max(m.a[0] + frame[1] + m.a[1].max(0.))
            }
            op::OPACITY if !opacity => {
                opacity = true;
                if m.curve == 0 {
                    k.alpha = m.a[0];
                    k.end = k.alpha;
                    continue;
                }
                if p.magic==plan::CHOICE_MAGIC&&p.choices.curves[m.curve as usize-1]!=0{return None}
                let c = &p.curves[m.curve as usize - 1];
                if c.count != 2 || c.mode != 0 || c.x[0] != 0. || c.x[1] != 1. {
                    return None;
                }
                k.alpha = c.y[0][0];
                k.end = c.y[1][0];
                k.slope = k.end - k.alpha;
            }
            _ => return None,
        }
    }
    Some(k)
}

impl State {
    // A particle that hits a plane resumes the shared response and event
    // path, with the same within-step contact point as any other emitter.
    #[inline(never)]
    fn hit_or_retire(
        &mut self,
        p: &Plan,
        ei: usize,
        e: &Emitter,
        src: usize,
        stages: update::Stages,
        env: &mut impl Environment,
    ) -> bool {
        let mut a = self.particles[src];
        if stages.contacts != 0 && !self.contacts(p, ei, e, &mut a, stages, env)
            || a.body.age >= a.body.life
        {
            inc(&mut self.emitters[ei].deaths, 1);
            if e.event_count != 0 {
                self.signal(e, ei, &a, 2, [0.; 3])
            }
            false
        } else {
            self.particles[src] = a;
            true
        }
    }

    pub(super) fn linear(
        &mut self,
        p: &Plan,
        ei: usize,
        e: &Emitter,
        stages: update::Stages,
        env: &mut impl Environment,
    ) -> bool {
        let Some(k) = coefficients(p, e, self.frame) else {
            return false;
        };
        let live = self.emitters[ei].live;
        let head = self.heads[ei];
        let mut kept = 0;
        for j in 0..live {
            let src = slot(e, head, j);
            let a = &mut self.particles[src];
            let v = &self.instances[index(a.handle)];
            if v.paused == 0 {
                if a.flags & (STUCK | FOLLOWING) != 0 {
                    if !self.standard(p, ei, e, src, stages, env) {
                        continue;
                    }
                } else {
                    a.ticks = a.ticks.saturating_add(1);
                    let b = &mut a.body;
                    b.age = a.ticks as f32 * DT;
                    b.previous = b.position;
                    b.velocity = add(b.velocity, k.dv);
                    b.position = add(b.position, scale(b.velocity, DT));
                    let t = (b.age / b.life).clamp(0., 1.);
                    let alpha = if t == 1. {
                        k.end
                    } else {
                        k.alpha + k.slope * t
                    };
                    a.tint[3] = (b.tint[3] * alpha * v.fade()).clamp(0., 1.);
                    if !finite(b.position) || !finite(b.velocity) {
                        inc(&mut self.emitters[ei].invalid_particles, 1);
                        inc(&mut self.emitters[ei].deaths, 1);
                        continue;
                    }
                    if (b.age >= b.life || b.position[1] <= k.plane)
                        && !self.hit_or_retire(p, ei, e, src, stages, env)
                    {
                        continue;
                    }
                }
            }
            self.relocate(src, slot(e, head, kept));
            kept += 1;
        }
        self.emitters[ei].live = kept;
        true
    }
}
