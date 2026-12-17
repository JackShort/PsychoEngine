// Two forward-moving supports can push one face in sequence. A second
// projection changes the endpoint used by the first, including contacts
// on a neighbouring triangle. When both supports sweep onto the same
// side of the panel, finish with a common separating direction.
use super::{Contact, Motion, Sheet, Surface, Work, World, record, rotation};
use crate::{Config, indexed::VERTS, math::*, psy};

pub(super) fn begin(world: &mut World, panel: &mut Sheet) {
    let [_, a, b] = world.shapes;
    if a.body.shape != psy::CAPSULE || b.body.shape != psy::CAPSULE {
        return;
    }
    let x = a.body.center - a.before;
    let y = b.body.center - b.before;
    let v = x + y;
    if x.dot(y) <= 0. || v.sq() < 1e-10 {
        return;
    }
    let n = v * (1. / v.len());
    if n.dot(x) <= a.body.half.0 || n.dot(y) <= b.body.half.0 {
        return;
    }
    let far = a.body.half.0 + a.body.half.1 + b.body.half.0 + b.body.half.1;
    if (a.before - b.before)
        .sq()
        .min((a.body.center - b.body.center).sq())
        > far * far
    {
        return;
    }
    let n0 = n.dot(a.before).max(n.dot(b.before));
    let count = panel.n as usize;
    // A sheet which already straddles a support uses individual local
    // contacts. A common front plane is safe only from one side.
    if panel.x[..count].iter().any(|&q| n.dot(q) <= n0) {
        return;
    }
    // Report a bad start before solving. This diagnostic is independent
    // of whether the correction budget later saturates.
    panel.stats.initial_tests = 2 * panel.n;
    for probe in [a, b] {
        let axis = V(0., 1., 0.).rotate(rotation(probe.rotation, probe.rotation, 0.));
        let half = probe.body.half.1;
        let r = probe.body.half.0;
        for &point in &panel.x[..count] {
            let arm = point - probe.before;
            let radial = arm - axis * arm.dot(axis).clamp(-half, half);
            if radial.sq() < r * r {
                panel.stats.initial_overlaps += 1;
                panel.stats.initial_depth = panel.stats.initial_depth.max(r - radial.len());
            }
        }
    }
    world.initial[..count].copy_from_slice(&panel.x[..count]);
    world.group_normal = n;
}

#[inline(always)]
fn excluded(a: f32, b: f32, reach: f32) -> u32 {
    u32::from(a.min(b) > reach) | (u32::from(a.max(b) < -reach) << 1)
}

// Positive front components make these additional separating directions
// safe to use alongside the transverse masks. Any later motion along n
// only increases the established separation, including the other contact.
#[inline(always)]
fn slanted(a: f32, b: f32, x: f32, y: f32, t: [f32; 2], pad: f32) -> u32 {
    u32::from((a + x).min(b + y) > t[0] + pad) | (u32::from((a - x).min(b - y) > t[1] + pad) << 1)
}

pub(super) fn finish(w: &mut Work, panel: &mut Sheet, s: &Surface, c: &Config, h: f32) {
    let n = w.collisions.group_normal;
    let mut mask = [0u32; VERTS];
    let mut needs = [false; VERTS];
    let count = panel.n as usize;
    // A strip overlap is only a broad phase test. A pair correction
    // repairs the motion of a touched vertex and its immediate faces.
    // Untouched components and open holes must not acquire an artificial
    // contact just because a triangle overlaps the support bounding box.
    for k in 1..3 {
        let Motion {
            body,
            rotation: from,
            before,
        } = w.collisions.shapes[k];
        let radius = body.half.0;
        let half = body.half.1;
        let from = rotation(from, from, 0.);
        let to = rotation(body.q, body.q, 0.);
        let spine = V(0., 1., 0.).rotate(from);
        let tangent = spine - n * n.dot(spine);
        let u = if tangent.sq() > 1e-8 {
            tangent * (1. / tangent.len())
        } else {
            let basis = if n.0.abs() < 0.8 {
                V(1., 0., 0.)
            } else {
                V(0., 1., 0.)
            };
            let tangent = n.cross(basis);
            tangent * (1. / tangent.len())
        };
        let v = n.cross(u);
        let first = spine * half;
        let axis = V(0., half, 0.);
        let last = axis.rotate(to);
        let mid = axis.rotate(rotation(from, to, 0.5));
        // A shortest-arc normalized quaternion chord has squared norm
        // between (1+|q0.q1|)/2 and one. The rotated axis before this
        // division is quadratic. Its three Bernstein controls bound the
        // projected spine over every subframe, including turning supports.
        let dot: f32 = (0..4).map(|j| from[j] * to[j]).sum();
        let least = (1. + dot.abs().min(1.)) * 0.5;
        let reach = |dir: V| {
            let a = dir.dot(first);
            let z = dir.dot(last);
            let b = 2. * least * dir.dot(mid) - 0.5 * (a + z);
            (a.abs().max(z.abs()).max(b.abs()) / least).min(half) + radius + 1e-5
        };
        let height = reach(n);
        let side = reach(v);
        let cap = half + radius + 1e-5;
        let flank = [reach(n * 0.8 + v * 0.6), reach(n * 0.8 - v * 0.6)];
        let tip = [reach(n * 0.6 + u * 0.8), reach(n * 0.6 - u * 0.8)];
        let mut candidates = 0;
        for i in 0..count {
            let a = w.collisions.initial[i] - before;
            let b = w.x[i] - body.center;
            let pad = w.materials[i][1];
            let (av, bv, au, bu, an, bn) =
                (a.dot(v), b.dot(v), a.dot(u), b.dot(u), a.dot(n), b.dot(n));
            let flag = excluded(av, bv, side + pad)
                | excluded(au, bu, cap + pad) << 2
                | slanted(an * 0.8, bn * 0.8, av * 0.6, bv * 0.6, flank, pad) << 5
                | slanted(an * 0.6, bn * 0.6, au * 0.8, bu * 0.8, tip, pad) << 7;
            mask[i] = flag | (u32::from(!w.collisions.paired[i]) << 4);
            needs[i] = false;
            candidates += u32::from(bn < height + pad);
        }
        if candidates == 0 {
            continue;
        }
        // The two transverse strip coordinates of every point in a
        // moving triangle lie in the hull of its six endpoint values.
        // Projection along n preserves both strips and pushes away
        // from each qualifying slanted plane.
        panel.stats.checks += s.triangles;
        for face in s.faces[..s.triangles as usize * 3].chunks_exact(3) {
            let (i, j, l) = (face[0] as usize, face[1] as usize, face[2] as usize);
            if mask[i] & mask[j] & mask[l] == 0 {
                needs[i] = true;
                needs[j] = true;
                needs[l] = true;
            }
        }
        let id = c.supports[k - 1];
        let feedback = s.return_impulse > 0.
            && panel.authority != 0
            && crate::surface::authorized(panel.owner, id);
        let mut reaction = 0.;
        let mut mass = 0.;
        for i in 0..count {
            if !needs[i] {
                continue;
            }
            let arm = w.x[i] - body.center;
            let depth = height + w.materials[i][1] - n.dot(arm);
            // Do not turn a bound's own numerical guard into a second
            // correction. Each material has at least 0.1 mm of thickness.
            if depth <= 2e-5 {
                continue;
            }
            if w.inverse[i] == 0. {
                panel.stats.residual = panel.stats.residual.max(depth);
                continue;
            }
            let hit = Contact {
                normal: n,
                depth,
                motion: body.linear + body.angular.cross(arm),
            };
            if !record(w, panel, i, hit) {
                break;
            }
            panel.stats.coupled_hits += 1;
            panel.stats.sweeps += 1;
            w.x[i] += n * depth;
            if feedback {
                let m = panel.masses[i];
                mass += m;
                reaction += m * (depth / h);
            }
        }
        if feedback && mass > 0. {
            let body = psy::body(id).unwrap().mass;
            let delta = n * (-reaction * s.return_impulse * body / (body + mass));
            psy::impulse(id, delta.limit(150.).xyz());
        }
        if panel.stats.exhausted != 0 {
            break;
        }
    }
}
