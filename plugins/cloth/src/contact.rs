// Project cloth nodes onto solver geometry obtained from the public ABI.
// Collision partners are explicit. We never scan the entire scene per panel.
use crate::{Config, math::*, pattern::*, psy};
#[derive(Clone, Copy, Default)]
pub struct Contact {
    pub normal: V,
    pub motion: V,
    pub depth: f32,
}
#[derive(Clone, Copy, Default)]
pub struct Obstacle {
    pub center: V,
    pub q: Quat,
    pub half: V,
    pub linear: V,
    pub angular: V,
    pub shape: u32,
}
impl Obstacle {
    fn read(id: u32) -> Self {
        Self::filtered(id, 0, 0)
    }
    pub fn filtered(id: u32, layer: u32, mask: u32) -> Self {
        if id != 0 {
            if let Some(b) = psy::body(id) {
                if b.flags & (psy::ENABLED | psy::SENSOR) == psy::ENABLED
                    && (layer == 0 || (layer & b.mask != 0 && mask & b.layer != 0))
                    && matches!(b.shape, psy::SPHERE | psy::CAPSULE | psy::BOX)
                {
                    return Self {
                        center: V::from(b.translation),
                        q: b.rotation,
                        half: V::from(b.dimensions),
                        linear: V::from(b.velocity),
                        angular: V::from(b.angular_velocity),
                        shape: b.shape,
                    };
                }
            }
        }
        Self::default()
    }
    #[inline(always)]
    pub fn project(&self, x: V, margin: f32) -> Contact {
        let r = x - self.center;
        self.project_local(r, r.unrotate(self.q), margin)
    }
    #[inline(always)]
    pub fn project_local(&self, r: V, p: V, margin: f32) -> Contact {
        let h = self.half;
        let (normal, depth) = if self.shape == psy::BOX {
            let d = p - V(
                p.0.clamp(-h.0, h.0),
                p.1.clamp(-h.1, h.1),
                p.2.clamp(-h.2, h.2),
            );
            if d.sq() >= margin * margin {
                return Contact::default();
            }
            if d.sq() > 1e-12 {
                let l = d.len();
                (d * (1. / l), margin - l)
            } else {
                let a = h.0 - p.0.abs();
                let b = h.1 - p.1.abs();
                let c = h.2 - p.2.abs();
                if a <= b && a <= c {
                    (V(1f32.copysign(p.0), 0., 0.), a + margin)
                } else if b < c {
                    (V(0., 1f32.copysign(p.1), 0.), b + margin)
                } else {
                    (V(0., 0., 1f32.copysign(p.2)), c + margin)
                }
            }
        } else {
            let half = if self.shape == psy::CAPSULE { h.1 } else { 0. };
            let d = p - V(0., p.1.clamp(-half, half), 0.);
            let radius = h.0 + margin;
            if d.sq() >= radius * radius {
                return Contact::default();
            }
            let l = d.len();
            (
                if l > 1e-6 {
                    d * (1. / l)
                } else {
                    V(0., 0., 1.)
                },
                radius - l,
            )
        };
        Contact {
            normal: normal.rotate(self.q),
            motion: self.linear + self.angular.cross(r),
            depth,
        }
    }
}
pub struct Environment {
    objects: [Obstacle; 3],
    count: usize,
    ground: [psy::Surface; N],
}
impl Environment {
    pub fn load(c: &Config, owner: u32, x: &[V; N]) -> Self {
        let mut ground = [psy::Surface::default(); N];
        if c.terrain != 0 {
            let mut p = [[0f32; 2]; N];
            for i in 0..N {
                p[i] = [x[i].0, x[i].2];
            }
            psy::surface(&p, &mut ground);
        }
        let this = if c.collide_owner != 0 { owner } else { 0 };
        // Cull empty slots once per panel, preserving contact order.
        let mut objects = [Obstacle::default(); 3];
        let mut count = 0;
        for id in [this, c.supports[0], c.supports[1]] {
            let obstacle = Obstacle::read(id);
            if obstacle.shape != 0 {
                objects[count] = obstacle;
                count += 1;
            }
        }
        Self {
            objects,
            count,
            ground,
        }
    }
    #[inline(always)]
    pub fn project(&self, q: &mut V, i: usize, c: &Config) -> Contact {
        let mut hit = Contact::default();
        let floor = self.ground[i];
        if floor.ground != 0 && q.1 < floor.height + c.clearance {
            hit = Contact {
                normal: V::from(floor.normal),
                motion: ZERO,
                depth: floor.height + c.clearance - q.1,
            };
            q.1 = floor.height + c.clearance;
        }
        for o in &self.objects[..self.count] {
            let next = o.project(*q, c.clearance);
            if next.depth > 0. {
                *q += next.normal * next.depth;
                if next.depth > hit.depth {
                    hit = next;
                }
            }
        }
        hit
    }
}
