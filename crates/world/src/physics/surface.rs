//! Height-field contacts use the exact height and normals sampled by the world.
//! Casts against a flat plane are analytic. For non-flat fields, bracket the
//! first crossing along the horizontal footprint, then bisect it.
use super::*;
use crate::Landform;

/// How far the ground may rise into the middle of a face that rests on its
/// corners, in metres.
const BULGE: f64 = 0.00025;

/// The scene loader validates all authored heights once. Check indexing and
/// noise preconditions here too so an ad-hoc malformed query cannot panic.
pub(in crate::physics) fn check(t: &Terrain) -> Result<()> {
    if !(1.0..=10_000.).contains(&t.wavelength)
        || !(0.0..=10_000.).contains(&t.relief)
        || !(-10_000.0..=10_000.).contains(&t.elevation)
        || !(1.0..=10_000.).contains(&t.shore)
        || !t.center.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
        || !t.radius.iter().all(|x| (1.0..=100_000.).contains(x))
        || t.brushes.len() > 4096
        || t.brushes.iter().any(|b| {
            !b.center.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
                || !(0.5..=100_000.).contains(&b.radius)
                || !(0.0..=0.99).contains(&b.core)
                || !(-10_000.0..=10_000.).contains(&b.add)
                || b.level.is_some_and(|y| !(-10_000.0..=10_000.).contains(&y))
        })
        || t.field.as_ref().is_some_and(|f| {
            !(2..=4097).contains(&f.columns)
                || !(2..=4097).contains(&f.rows)
                || f.columns.checked_mul(f.rows) != Some(f.cm.len())
                || !(0.25..=128.).contains(&f.spacing)
                || !t.placed(f, 100_000.)
        })
    {
        return Err("Invalid terrain sampling dimensions".into());
    }
    Ok(())
}

pub(in crate::physics) fn plane(t: &Terrain) -> bool {
    t.form == Landform::Flat && t.field.is_none() && t.brushes.is_empty()
}

/// Ground with holes is a thin sheet with two sides. A body whose centre lies
/// well under it belongs to the space below, where the sheet is a ceiling.
/// Half a body may sink through from either side before it changes over.
pub(in crate::physics) fn under(c: Collider, t: &Terrain) -> bool {
    if !t.has_holes() {
        return false;
    }
    let b = c.bounds();
    c.p.y + (b.max.y - b.min.y) * 0.25 < f64::from(t.height(c.p.x as f32, c.p.z as f32))
}

/// Calls `visit` with each point of the shape over the ground, and whether it is
/// the middle of a face whose corners came before.
fn sample(c: Collider, t: &Terrain, under: bool, mut visit: impl FnMut(Contact, bool)) {
    let flat = plane(t);
    let holes = t.has_holes();
    let mut check = |p: V, r: f64, middle: bool| {
        if holes && t.hole(p.x as f32, p.z as f32) {
            return;
        }
        let (h, mut n) = if flat {
            (f64::from(t.elevation), V::Y)
        } else {
            let (x, z) = (p.x as f32, p.z as f32);
            (
                f64::from(t.height(x, z)),
                t.normal(x, z).as_dvec3().normalize(),
            )
        };
        if under {
            n = -n;
        }
        let gap = (p.y - h) * n.y - r;
        let p = p - n * (r + gap * 0.5);
        visit(Contact { n, gap, p }, middle);
    };
    match *c.shape {
        Shape::Sphere { radius } => check(c.p, f64::from(radius), false),
        Shape::Capsule {
            radius,
            half_height,
        } => {
            let v = c.q * V::Y * f64::from(half_height);
            let r = f64::from(radius);
            check(c.p - v, r, false);
            check(c.p + v, r, false);
            if !flat && v.x * v.x + v.z * v.z > 0.01 {
                check(c.p, r, false);
            }
        }
        Shape::Box { half_extents } => {
            let h = vec(half_extents);
            for i in 0..8 {
                let corner = dvec3(
                    if i & 1 == 0 { h.x } else { -h.x },
                    if i & 2 == 0 { h.y } else { -h.y },
                    if i & 4 == 0 { h.z } else { -h.z },
                );
                check(c.p + c.q * corner, 0., false);
            }
            if !flat {
                // Lower face centres cover bumps between corners.
                for i in 0..3 {
                    let axis = c.q * [V::X, V::Y, V::Z][i];
                    let face = axis * (axis.y.signum() * h[i]);
                    check(if under { c.p + face } else { c.p - face }, 0., true);
                }
            }
        }
        Shape::Convex { .. }
        | Shape::Compound { .. }
        | Shape::Cylinder { .. }
        | Shape::Cone { .. } => {
            let leaves = c.hull.unwrap().leaves();
            let alone = leaves.len() == 1;
            for h in leaves {
                if let Some(f) = h.curve() {
                    f.placed(c.q, c.p).samples(!flat, |p| check(p, 0., false));
                    continue;
                }
                for &v in &h.points {
                    check(c.p + c.q * v, 0., false);
                }
                if !flat {
                    for f in &h.faces {
                        if ((c.q * f.normal).y < 0.) != under {
                            let center = f.ring.iter().map(|&i| h.points[i]).sum::<V>()
                                / (f.ring.len() as f64);
                            check(c.p + c.q * center, 0., alone);
                        }
                    }
                }
            }
        }
        Shape::Mesh { .. } => {}
    }
}

pub(in crate::physics) fn contacts(c: Collider, t: &Terrain, margin: f64) -> Patch {
    let mut patch = Patch::default();
    if t.form != Landform::Void {
        sample(c, t, under(c, t), |v, middle| {
            if v.gap > margin {
                return;
            }
            if middle {
                patch.add_middle(v, BULGE);
            } else {
                patch.add(v);
            }
        });
    }
    patch
}

fn closest(c: Collider, t: &Terrain, under: bool) -> Contact {
    let mut best = Contact {
        gap: f64::INFINITY,
        ..Default::default()
    };
    sample(c, t, under, |v, _| {
        if v.gap < best.gap {
            best = v;
        }
    });
    best
}

pub(in crate::physics) fn cast(
    m: Motion,
    t: &Terrain,
    accept: impl Fn(Cast) -> bool,
) -> Option<Cast> {
    let top = t.max_height_bound();
    if t.form == Landform::Void || m.bounds().min.y > top + CAST_EPS {
        return None;
    }
    // A sweep changes sides only while it passes through a hole.
    let holes = t.has_holes();
    let mut below = under(m.collider, t);
    let initial = closest(m.collider, t, below);
    let mut threshold = CAST_EPS;
    if initial.gap <= threshold {
        let start = Cast {
            fraction: 0.,
            contact: initial,
            feature: Feature::NONE,
        };
        if accept(start) {
            return Some(start);
        }
        // Leaving a support or moving tangent to it can still lead into a
        // second feature on the same height field. Look for a fresh crossing.
        if plane(t) && m.angular_bound() == 0. {
            return None;
        }
        threshold = initial.gap.min(0.) - 0.00006;
    }
    if plane(t) && m.angular_bound() == 0. {
        let dy = m.travel.y;
        if dy >= 0. || initial.gap + dy > CAST_EPS {
            return None;
        }
        let fraction = (initial.gap / -dy).min(1.);
        let hit = Cast {
            fraction,
            contact: closest(m.at(fraction), t, below),
            feature: Feature::NONE,
        };
        return accept(hit).then_some(hit);
    }
    let horizontal = (m.travel.x * m.travel.x + m.travel.z * m.travel.z).sqrt();
    let steps = (((horizontal + m.angular_bound()) / 0.10).ceil() as usize).clamp(1, 16384);
    let mut lo = 0.;
    for i in 1..=steps {
        let end = i as f64 / steps as f64;
        let mut hi = end;
        let now = m.at(hi);
        if holes && t.hole(now.p.x as f32, now.p.z as f32) {
            below = under(now, t);
        }
        let mut contact = closest(now, t, below);
        if contact.gap <= threshold {
            for _ in 0..28 {
                let mid = (hi + lo) * 0.5;
                let c = closest(m.at(mid), t, below);
                if c.gap <= threshold {
                    hi = mid;
                    contact = c;
                } else {
                    lo = mid;
                }
            }
            let hit = Cast {
                fraction: hi,
                contact,
                feature: Feature::NONE,
            };
            if accept(hit) {
                return Some(hit);
            }
            threshold = contact.gap.min(0.) - 0.00006;
        } else if contact.gap > CAST_EPS {
            threshold = CAST_EPS;
        }
        lo = end;
    }
    None
}

/// The shader intersects a level plane. Its ripples affect reflected light,
/// never the volume of displaced water.
pub(in crate::physics) fn immersion(c: Collider, t: &Terrain, level: f64) -> f64 {
    // The ground above a room is no bank of the water in it.
    let below = under(c, t);
    let wet = |center: V| {
        let (x, z) = (center.x as f32, center.z as f32);
        t.water_at(x, z) && (below || t.ground(x, z).is_none_or(|h| f64::from(h) < level))
    };
    if let Some(group) = c.hull {
        // A split hull can straddle a bank with either its origin or
        // aggregate centroid outside the water footprint.
        let normal = c.q.conjugate() * V::Y;
        let mut fraction = 0.;
        for part in group.leaves() {
            if wet(c.p + c.q * part.centroid()) {
                let displaced = part.submerged(normal, level - c.p.y).0;
                fraction += displaced * (part.volume() / group.volume());
            }
        }
        return fraction.min(1.);
    }
    if !wet(c.p) {
        return 0.;
    }
    let b = c.bounds();
    let h = ((level - b.min.y) / (b.max.y - b.min.y)).clamp(0., 1.);
    if matches!(c.shape, Shape::Sphere { .. }) {
        // Volume of a spherical cap divided by the full sphere.
        h * h * (3. - 2. * h)
    } else {
        h
    }
}
