//! A last load check as a large section loses its footing. Only the release
//! impulse and the choice of joins belong here. Gravity and contacts remain
//! the responsibility of the ordinary loose bodies.
use super::{Def, Table, Wreck, support};
use glam::Vec3;

fn center(t: &Table, parts: &[u32]) -> Vec3 {
    let mut sum = glam::DVec3::ZERO;
    let mut mass = 0.;
    for &i in parts {
        let m = f64::from(t.mass[i as usize]);
        sum += t.parts[i as usize].center.as_dvec3() * m;
        mass += m;
    }
    (sum / mass).as_vec3()
}

/// Angular impulse about the last bearing edge. Approximate the time it
/// resists collapse by a free fall through one course of the material.
/// Use each part's box inertia plus the parallel-axis term about the edge.
fn spin(t: &Table, parts: &[u32], foot: Vec3, gravity: Vec3) -> Vec3 {
    let torque = (center(t, parts) - foot).cross(gravity);
    let Some(axis) = torque.try_normalize() else { return Vec3::ZERO };
    let mut inertia = 0.;
    let mut mass = 0.;
    for &id in parts {
        let i = id as usize;
        let p = &t.parts[i];
        let offset = (p.center - foot).cross(axis).length_squared();
        let own = (p.half * p.half).dot(Vec3::ONE - axis * axis) / 3.;
        inertia += t.mass[i] * (offset + own);
        mass += t.mass[i];
    }
    let dt = (2. * t.pitch / gravity.length()).sqrt();
    axis * (torque.length() * mass * dt / inertia.max(1e-6)).min(0.4)
}

impl Wreck {
    /// `loose` is the sorted set of all pieces losing support in this pass.
    /// Exclude them even if another disconnected group has not been released yet.
    pub(super) fn fracture(&mut self, def: &Def, loose: &[u32], parts: &[u32], gravity: Vec3) -> Option<Vec<(Vec<u32>, Vec3)>> {
        let t = &def.table;
        let down = gravity.try_normalize()?;
        let mut member = vec![false; t.parts.len()];
        let mut bearing = vec![false; t.parts.len()];
        let (mut foot, mut area) = (Vec3::ZERO, 0.);
        for &id in parts {
            let i = id as usize;
            member[i] = true;
            let here = t.parts[i].center;
            for &k in &t.touch[i] {
                let join = &t.joins[k as usize];
                let j = join.other(i);
                if !self.stands(j) || loose.binary_search(&(j as u32)).is_ok() {
                    continue;
                }
                let below = t.parts[j].center;
                if (below - here).dot(down) > 0. {
                    foot += (here + below) * (0.5 * join.area);
                    area += join.area;
                    bearing[i] = true;
                }
            }
        }
        if area <= 0. {
            return None;
        }
        let foot = foot / area;
        let axis = (center(t, parts) - foot).cross(down).try_normalize()?;
        // Reconstruct the last load paths inside this section. The normal
        // support pass gives every disconnected piece a load of zero.
        let load = support::carry_anchored(t, |i| member[i], |k| !self.cut.contains(&(k as u32)), |i| bearing[i]);
        // Sweep a 45-degree shear plane up and away from the remaining
        // footing. Each join enters and leaves the section totals once.
        let normal = down.cross(axis) - down;
        let height = |i: u32| t.parts[i as usize].center.dot(normal);
        let mut order = parts.to_vec();
        order.sort_unstable_by(|&a, &b| height(a).total_cmp(&height(b)).then(a.cmp(&b)));
        let last = order.iter().rposition(|&i| bearing[i as usize])?;
        let total: f64 = parts.iter().map(|&i| f64::from(t.mass[i as usize])).sum();
        let mut near = vec![false; t.parts.len()];
        let (mut force, mut strength, mut mass) = (0f64, 0f64, 0f64);
        let (mut weak, mut best, mut split) = (0i32, 1., 0);
        let min = (parts.len() / 6).max(8);
        for (at, &id) in order.iter().enumerate() {
            let i = id as usize;
            mass += f64::from(t.mass[i]);
            near[i] = true;
            for &k in &t.touch[i] {
                let j = k as usize;
                let other = t.joins[j].other(i);
                if !member[other] {
                    continue;
                }
                let sign = if near[other] { -1 } else { 1 };
                let firm = self.firm(t, j);
                let cut = self.cut.contains(&k);
                if cut || firm < 0.95 || t.joins[j].strength < 1. {
                    weak += sign;
                }
                if !cut {
                    force += f64::from(sign) * f64::from(load.force[j]);
                    strength += f64::from(sign) * f64::from(support::strength(t, j, def.traits.reserve, firm, def.traits.cluster_strength));
                }
            }
            let n = at + 1;
            if at < last || n.min(parts.len() - n) < min || mass.min(total - mass) < 0.2 * total || weak == 0 || height(id) == height(order[n]) {
                continue;
            }
            let ratio = force / strength.max(1e-6);
            if ratio > best {
                (best, split) = (ratio, n);
            }
        }
        let falling = |piece: Vec<u32>| {
            let turn = spin(t, &piece, foot, gravity);
            (piece, turn)
        };
        if split != 0 {
            let mut far = order.split_off(split);
            order.sort_unstable();
            far.sort_unstable();
            // Do not leave islands, even on a very irregular or hollow mesh.
            if self.lumps(t, &order).len() == 1 && self.lumps(t, &far).len() == 1 {
                for &i in &order {
                    for &k in &t.touch[i as usize] {
                        let other = t.joins[k as usize].other(i as usize) as u32;
                        if far.binary_search(&other).is_ok() {
                            self.cut.insert(k);
                        }
                    }
                }
                return Some(vec![falling(order), falling(far)]);
            }
        }
        Some(vec![falling(parts.to_vec())])
    }
}
