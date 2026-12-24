//! Coupled dual-capsule front-plane separation for continuous swept cloth collision.

use crate::collision::{Motion, Sheet, World, record};
use crate::contact::{Contact, ObstacleShape};
use crate::records::{EntityClothRecords, Surface};
use crate::schema::{PanelFabric, quat_nlerp, rotate_xyzw, vec_len, vec_limit};
use crate::surface::{Work, authorized};
use glam::Vec3;
use std::collections::BTreeMap;
use world::Physics;
use world::physics::BodyAction;

pub(crate) fn begin(world: &mut World, panel: &mut Sheet) {
    let [_, a, b] = world.shapes;
    if a.body.shape != ObstacleShape::Capsule || b.body.shape != ObstacleShape::Capsule {
        return;
    }
    let x = a.body.center - a.before;
    let y = b.body.center - b.before;
    let v = x + y;
    if x.dot(y) <= 0.0 || v.length_squared() < 1e-10 {
        return;
    }
    let n = v * (1.0 / vec_len(v));
    if n.dot(x) <= a.body.half.x || n.dot(y) <= b.body.half.x {
        return;
    }
    let far = a.body.half.x + a.body.half.y + b.body.half.x + b.body.half.y;
    if (a.before - b.before)
        .length_squared()
        .min((a.body.center - b.body.center).length_squared())
        > far * far
    {
        return;
    }
    let n0 = n.dot(a.before).max(n.dot(b.before));
    let count = panel.n as usize;
    if panel.x[..count].iter().any(|&q| n.dot(q) <= n0) {
        return;
    }
    panel.stats.initial_tests = 2 * panel.n;
    for probe in [a, b] {
        let axis = rotate_xyzw(Vec3::Y, quat_nlerp(probe.rotation, probe.rotation, 0.0));
        let half = probe.body.half.y;
        let r = probe.body.half.x;
        for &point in &panel.x[..count] {
            let arm = point - probe.before;
            let radial = arm - axis * arm.dot(axis).clamp(-half, half);
            if radial.length_squared() < r * r {
                panel.stats.initial_overlaps += 1;
                panel.stats.initial_depth = panel.stats.initial_depth.max(r - vec_len(radial));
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

#[inline(always)]
fn slanted(a: f32, b: f32, x: f32, y: f32, t: [f32; 2], pad: f32) -> u32 {
    u32::from((a + x).min(b + y) > t[0] + pad) | (u32::from((a - x).min(b - y) > t[1] + pad) << 1)
}

pub(crate) fn finish(
    w: &mut Work,
    panel: &mut Sheet,
    s: &Surface,
    c: &PanelFabric,
    h: f32,
    records: &BTreeMap<String, EntityClothRecords>,
    physics: &mut Physics,
) {
    let n = w.collisions.group_normal;
    let count = panel.n as usize;
    let mut mask = vec![0u32; count];
    let mut needs = vec![false; count];
    for k in 1..3 {
        let Motion {
            body,
            rotation: from,
            before,
        } = w.collisions.shapes[k];
        let radius = body.half.x;
        let half = body.half.y;
        let from = quat_nlerp(from, from, 0.0);
        let to = quat_nlerp(body.q, body.q, 0.0);
        let spine = rotate_xyzw(Vec3::Y, from);
        let tangent = spine - n * n.dot(spine);
        let u = if tangent.length_squared() > 1e-8 {
            tangent * (1.0 / vec_len(tangent))
        } else {
            let basis = if n.x.abs() < 0.8 { Vec3::X } else { Vec3::Y };
            let tangent = n.cross(basis);
            tangent * (1.0 / vec_len(tangent))
        };
        let v = n.cross(u);
        let first = spine * half;
        let axis = Vec3::new(0.0, half, 0.0);
        let last = rotate_xyzw(axis, to);
        let mid = rotate_xyzw(axis, quat_nlerp(from, to, 0.5));
        let dot: f32 = (0..4).map(|j| from[j] * to[j]).sum();
        let least = (1.0 + dot.abs().min(1.0)) * 0.5;
        let reach = |dir: Vec3| {
            let a = dir.dot(first);
            let z = dir.dot(last);
            let b = 2.0 * least * dir.dot(mid) - 0.5 * (a + z);
            (a.abs().max(z.abs()).max(b.abs()) / least).min(half) + radius + 1e-5
        };
        let height = reach(n);
        let side = reach(v);
        let cap = half + radius + 1e-5;
        let flank = [reach(n * 0.8 + v * 0.6), reach(n * 0.8 - v * 0.6)];
        let tip = [reach(n * 0.6 + u * 0.8), reach(n * 0.6 - u * 0.8)];
        let mut candidates = 0u32;
        for i in 0..count {
            let a = w.collisions.initial[i] - before;
            let b = w.x[i] - body.center;
            let pad = w.materials[i][1];
            let (av, bv, au, bu, an, bn) =
                (a.dot(v), b.dot(v), a.dot(u), b.dot(u), a.dot(n), b.dot(n));
            let flag = excluded(av, bv, side + pad)
                | (excluded(au, bu, cap + pad) << 2)
                | (slanted(an * 0.8, bn * 0.8, av * 0.6, bv * 0.6, flank, pad) << 5)
                | (slanted(an * 0.6, bn * 0.6, au * 0.8, bu * 0.8, tip, pad) << 7);
            mask[i] = flag | (u32::from(!w.collisions.paired[i]) << 4);
            needs[i] = false;
            candidates += u32::from(bn < height + pad);
        }
        if candidates == 0 {
            continue;
        }
        panel.stats.checks += s.triangles;
        for face in s.faces[..s.triangles as usize * 3].chunks_exact(3) {
            let (i, j, l) = (face[0] as usize, face[1] as usize, face[2] as usize);
            if mask[i] & mask[j] & mask[l] == 0 {
                needs[i] = true;
                needs[j] = true;
                needs[l] = true;
            }
        }
        let support_id = c.supports[k - 1].as_deref();
        let feedback = s.return_impulse > 0.0
            && panel.authority
            && support_id.is_some_and(|id| authorized(&panel.owner, id, records, physics));
        let mut reaction = 0.0f32;
        let mut mass = 0.0f32;
        for i in 0..count {
            if !needs[i] {
                continue;
            }
            let arm = w.x[i] - body.center;
            let depth = height + w.materials[i][1] - n.dot(arm);
            if depth <= 2e-5 {
                continue;
            }
            if w.inverse[i] == 0.0 {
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
        if feedback
            && mass > 0.0
            && let Some(id) = support_id
            && let Some(rigid) = physics.body(id)
        {
            let bm = rigid.mass;
            let delta = vec_limit(n * (-reaction * s.return_impulse * bm / (bm + mass)), 150.0);
            let _ = physics.apply(id, BodyAction::Impulse(delta.to_array()));
        }
        if panel.stats.exhausted != 0 {
            break;
        }
    }
}
