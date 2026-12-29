//! Contact and sweep dispatch for a set of convex pieces. The common
//! body frame, pivot and velocities make pure rotation around an offset
//! centre identical to rotating the entire assembly rigidly.
use super::*;
use std::cell::Cell;

impl<'a> Collider<'a> {
    fn exposes(self, i: usize, c: Contact) -> bool {
        if !matches!(self.shape, Shape::Compound { .. }) {
            return true;
        }
        let inverse = self.q.conjugate();
        self.hull
            .unwrap()
            .exposed(i, inverse * (c.on_b() - self.p), inverse * c.n)
    }
    pub(super) fn members(self) -> impl Iterator<Item = Self> {
        let pieces = if let Shape::Compound { parts } = self.shape {
            Some((parts.as_slice(), self.hull.unwrap().leaves()))
        } else {
            None
        };
        (0..pieces.map_or(1, |(s, _)| s.len())).map(move |i| match pieces {
            Some((parts, hulls)) => Self {
                shape: &parts[i],
                hull: Some(&hulls[i]),
                ..self
            },
            None => self,
        })
    }
}

// A navigation column can have several floors owned by the same static
// assembly. Keep each part's upper surface while excluding interior joins.
pub(super) fn vertical(c: Collider, bounds: Bounds, mut visit: impl FnMut(V, V)) {
    let shape = Shape::Sphere { radius: 0. };
    let point = Collider {
        shape: &shape,
        tree: None,
        hull: None,
        p: dvec3(
            bounds.min.x * 0.5 + bounds.max.x * 0.5,
            bounds.max.y,
            bounds.min.z * 0.5 + bounds.max.z * 0.5,
        ),
        q: Q::IDENTITY,
    };
    let mut ray = Motion::still(point);
    ray.travel = V::Y * (bounds.min.y - bounds.max.y);
    for (i, member) in c.members().enumerate() {
        if member.bounds().intersects(bounds)
            && let Some(h) = match member.shape {
                Shape::Convex { .. } => solid::ray(ray, Motion::still(member)),
                _ => ray_curved(ray, Motion::still(member)),
            }
            && c.exposes(i, h.contact)
        {
            visit(h.contact.on_b(), h.contact.n)
        }
    }
}

pub(super) fn contacts(a: Collider, b: Collider, margin: f64) -> Patch {
    let mut patch = Patch::default();
    let source_compound = matches!(a.shape, Shape::Compound { .. });
    let target_compound = matches!(b.shape, Shape::Compound { .. });
    let right = b.members().map(|v| (v, v.bounds())).collect::<Vec<_>>();
    let mut interior = None;
    for (i, x) in a.members().enumerate() {
        let bounds = x.bounds().grow(margin);
        for (j, &(y, bb)) in right.iter().enumerate() {
            if !bounds.intersects(bb) {
                continue;
            }
            let sub = super::contacts(x, y, margin);
            for (&c, &base) in sub.contacts().iter().zip(sub.features()) {
                let mut feature = if target_compound {
                    base.with_part(j)
                } else {
                    base
                };
                if source_compound {
                    feature = feature.with_part_a(i);
                }
                if a.exposes(i, c.flipped()) && b.exposes(j, c) {
                    patch.add_feature(c, feature)
                } else if c.gap <= EPS
                    && interior.is_none_or(|(h, _): (Contact, Feature)| c.gap < h.gap)
                {
                    interior = Some((c, feature));
                }
            }
        }
    }
    // Penetration or an initial overlap may be entirely internal.
    if patch.contacts().is_empty()
        && let Some((c, feature)) = interior
    {
        patch.add_feature(c, feature);
    }
    patch
}

pub(super) fn cast(
    a: Motion,
    b: Motion,
    solved: Option<Feature>,
    accept: &impl Fn(Cast) -> bool,
) -> Option<Cast> {
    let mut best = None;
    let point_ray = matches!(a.collider.shape, Shape::Sphere { radius: 0. });
    let source_compound = matches!(a.collider.shape, Shape::Compound { .. });
    let target_compound = matches!(b.collider.shape, Shape::Compound { .. });
    let interior = Cell::new(None);
    let exposed_start = Cell::new(false);
    let right = b
        .collider
        .members()
        .map(|collider| {
            let m = Motion { collider, ..b };
            (m, m.bounds())
        })
        .collect::<Vec<_>>();
    for (i, collider) in a.collider.members().enumerate() {
        let x = Motion { collider, ..a };
        let bounds = x.bounds().grow(CAST_EPS);
        for (j, &(y, bb)) in right.iter().enumerate() {
            let tag = |mut hit: Cast| {
                if target_compound {
                    hit.feature = hit.feature.with_part(j);
                }
                if source_compound {
                    hit.feature = hit.feature.with_part_a(i);
                }
                hit
            };
            let keep = |hit: Cast| {
                let hit = tag(hit);
                if a.at(hit.fraction).exposes(i, hit.contact.flipped())
                    && b.at(hit.fraction).exposes(j, hit.contact)
                {
                    if hit.fraction == 0. {
                        exposed_start.set(true);
                    }
                    return accept(hit);
                }
                if (point_ray || hit.fraction == 0. && hit.contact.gap <= EPS)
                    && accept(hit)
                    && interior.get().is_none_or(|c: Cast| {
                        hit.fraction < c.fraction
                            || hit.fraction == c.fraction && hit.contact.gap < c.contact.gap
                    })
                {
                    interior.set(Some(hit))
                }
                false
            };
            let same = solved.is_some_and(|f| {
                (!source_compound || f.part_a() == Some(i as u32))
                    && (!target_compound || f.part() == Some(j as u32))
            });
            if bounds.intersects(bb)
                && let Some(hit) = super::cast_one(x, y, same, &keep).map(tag)
                && best.is_none_or(|old: Cast| {
                    hit.fraction < old.fraction
                        || hit.fraction == old.fraction && hit.contact.gap < old.contact.gap
                })
            {
                best = Some(hit)
            }
        }
    }
    // A point ray has no response impulse. Preserve an exact touch at
    // a shared edge even if every candidate normal belongs to a seam.
    if !exposed_start.get()
        && let Some(hit) = interior.get()
        && best.is_none_or(|b| hit.fraction < b.fraction)
    {
        return Some(hit);
    }
    best
}
