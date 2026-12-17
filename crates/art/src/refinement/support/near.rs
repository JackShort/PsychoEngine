//! Local-space two-sided line queries. No world placements or gameplay inputs.
//! The question is whether a line through a source point can miss every
//! parent triangle in front of a nearby eye. A through-line obstructed
//! on both sides cannot cause this omission. A line open on just one
//! side can cause one if the eye fits on the obstructed side before the
//! first blocker. All distances are fractions of the largest mesh extent.
use super::{BTreeMap, BTreeSet, Point, Support, Vec3, key};
use std::f32::consts::TAU;
const SAMPLES: usize = 24;
use std::cmp::Ordering;

#[derive(Clone, Copy)]
struct Face {
    origin: Vec3,
    u: Vec3,
    v: Vec3,
    lo: Vec3,
    hi: Vec3,
    center: Vec3,
}
impl Face {
    fn new(a: Vec3, b: Vec3, c: Vec3) -> Self {
        Self {
            origin: a,
            u: b - a,
            v: c - a,
            lo: a.min(b).min(c),
            hi: a.max(b).max(c),
            center: (a + b + c) * (1. / 3.),
        }
    }
}
struct Cell {
    lo: Vec3,
    hi: Vec3,
    first: usize,
    end: usize,
    skip: usize,
}
struct Field {
    cells: Vec<Cell>,
    faces: Vec<Face>,
    left: usize,
}
impl Field {
    fn build(&mut self, first: usize, end: usize) {
        let part = &mut self.faces[first..end];
        let mut lo = part[0].lo;
        let mut hi = part[0].hi;
        for f in &*part {
            lo = lo.min(f.lo);
            hi = hi.max(f.hi)
        }
        let index = self.cells.len();
        self.cells.push(Cell {
            lo: lo - Vec3::splat(0.0000008),
            hi: hi + Vec3::splat(0.0000008),
            first,
            end,
            skip: 0,
        });
        if part.len() > 6 {
            let span = hi - lo;
            let axis = if span.x > span.y.max(span.z) {
                0
            } else if span.y > span.z {
                1
            } else {
                2
            };
            let mid = part.len() / 2;
            part.select_nth_unstable_by(mid, |a, b| {
                a.center[axis]
                    .partial_cmp(&b.center[axis])
                    .unwrap_or(Ordering::Equal)
            });
            self.build(first, first + mid);
            self.build(first + mid, end);
        }
        self.cells[index].skip = self.cells.len()
    }
    #[inline]
    fn clearance(&mut self, p: Vec3, dir: Vec3) -> Option<f32> {
        let inv = dir.map(|v| {
            if v.abs() < 1e-10 {
                1e10f32.copysign(v)
            } else {
                v.recip()
            }
        });
        let mut positive = 1e6f32;
        let mut negative = 1e6f32;
        let mut i = 0;
        while i < self.cells.len() {
            let c = &self.cells[i];
            self.left = self.left.checked_sub(1)?;
            let a = (c.lo - p) * inv;
            let b = (c.hi - p) * inv;
            let entry = a.min(b).max_element();
            let exit = a.max(b).min_element();
            if entry > exit || entry > positive || exit < -negative {
                i = c.skip;
                continue;
            }
            i += 1;
            if i != c.skip {
                continue;
            }
            self.left = self.left.checked_sub(c.end - c.first)?;
            for f in &self.faces[c.first..c.end] {
                let h = dir.cross(f.v);
                let det = f.u.dot(h);
                if det.abs() < 1e-12 {
                    continue;
                }
                let delta = p - f.origin;
                let x = h.dot(delta) / det;
                if !(-1e-5..=1.00001).contains(&x) {
                    continue;
                }
                let q = delta.cross(f.u);
                let y = dir.dot(q) / det;
                if y < -1e-5 || x + y > 1.00001 {
                    continue;
                }
                let t = f.v.dot(q) / det;
                if t >= -1e-6 {
                    positive = positive.min(t)
                }
                if t <= 1e-6 {
                    negative = negative.min(-t)
                }
                if positive < 1e6 && negative < 1e6 {
                    return Some(0.);
                }
            }
        }
        Some(positive.min(negative))
    }
}

fn probe<T: Point>(
    vertices: &[T],
    low: &[u32],
    detail: &[u32],
    max: usize,
) -> Option<(Vec<[f64; 2]>, usize)> {
    let samples = SAMPLES;
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = -lo;
    for &i in detail {
        let p = vertices[i as usize].position();
        lo = lo.min(p);
        hi = hi.max(p)
    }
    let diameter = (hi - lo).max_element();
    if !diameter.is_finite() || diameter < 1e-5 || low.is_empty() {
        return None;
    }
    let point = |i: u32| (vertices[i as usize].position() - lo) / diameter;
    let shape = |f: &[u32]| Face::new(point(f[0]), point(f[1]), point(f[2]));
    let mut field = Field {
        faces: low.chunks_exact(3).map(shape).collect(),
        cells: Vec::new(),
        left: max,
    };
    field.build(0, field.faces.len());
    let mut score = Vec::with_capacity(detail.len() / 3);
    for (i, ids) in detail.chunks_exact(3).enumerate() {
        let face = shape(ids);
        let cross = face.u.cross(face.v);
        let area = cross.length();
        let mut record = [0.; 2];
        if area > 1e-12 {
            let n = cross / area;
            let tangent = if face.u.length_squared() > face.v.length_squared() {
                face.u
            } else {
                face.v
            }
            .normalize();
            let y = n.cross(tangent);
            // Uniform area on the triangle. Stratify cos(theta) quadratically
            // and use a golden-angle turn to favor near-tangent directions.
            let phase = (i as u32).wrapping_mul(0x9e37_79b9);
            for j in 0..samples {
                let p = phase.wrapping_add((j as u32).wrapping_mul(0x6a09e667));
                let q = phase
                    .rotate_left(13)
                    .wrapping_add((j as u32).wrapping_mul(0x3c6ef35f));
                let a = ((p >> 8) as f32 * (1. / 16777216.)).sqrt();
                let b = (q >> 8) as f32 * (1. / 16777216.);
                let origin = face.origin + a * (face.u * (1. - b) + face.v * b);
                let d = (j as f32 + 0.5) / (samples as f32);
                let z = d * d;
                let angle = TAU
                    * ((phase.rotate_left(7) >> 8) as f32 * (1. / 16777216.)
                        + j as f32 * 0.61803398875)
                        .fract();
                let (s, c) = angle.sin_cos();
                let dir = n * z + (tangent * c + y * s) * (1. - z * z).sqrt();
                let length = field.clearance(origin, dir)?;
                // With z=d², the projected solid-angle factor is proportional
                // to z*d. Combine a close, area-weighted survey with a wider
                // unweighted count that retains grazing silhouettes.
                if length > 0.035 {
                    record[0] += f64::from(d * z)
                }
                if length > 0.1 {
                    record[1] += 1.
                }
            }
            let area = f64::from(area);
            record[0] *= area.sqrt() * area.sqrt().sqrt();
            record[1] *= area;
        }
        score.push(record)
    }
    Some((score, max - field.left))
}

pub(super) struct Survey<'a, T> {
    pub vertices: &'a [T],
    pub low: &'a [u32],
    pub packed: &'a BTreeMap<u32, u32>,
    pub details: &'a [u32],
    pub assignments: &'a [usize],
}
impl<T: Point> Survey<'_, T> {
    pub(super) fn extend(
        &self,
        budget: &mut Support,
        allowances: &mut [usize],
        spans: &mut [Vec<u32>],
    ) {
        let mut count = (self.low.len() / 15).min(512);
        if count == 0 || !allowances.iter().any(|&n| n >= 3) {
            return;
        }
        let mut parent = self.low.to_vec();
        for span in spans.iter() {
            parent.extend_from_slice(span)
        }
        let Some((scores, spent)) = probe(self.vertices, &parent, self.details, budget.near_checks)
        else {
            // Exhaustion is atomic. In particular a partly surveyed group
            // never receives extra faces in source iteration order.
            budget.near_checks = 0;
            return;
        };
        budget.near_checks -= spent;
        let mut seen = parent
            .chunks_exact(3)
            .map(|f| key(self.vertices, f))
            .collect::<BTreeSet<_>>();
        let mut used = parent.iter().copied().collect::<BTreeSet<_>>();
        let cost = |face: &[u32], cache: &BTreeSet<u32>| {
            let n = face
                .iter()
                .filter(|v| !self.packed.contains_key(*v) && !cache.contains(*v))
                .count();
            12 + n * std::mem::size_of::<T>()
        };
        let triangle = |i: usize| &self.details[3 * i..][..3];
        let mut direct = Vec::new();
        let mut tangent = Vec::new();
        for (i, [a, b]) in scores.into_iter().enumerate() {
            let face = triangle(i);
            if seen.contains(&key(self.vertices, face)) {
                continue;
            }
            // A square root penalty gives some preference to reusing
            // vertices without excluding completely separate features.
            if a > 0. {
                direct.push((a / (cost(face, &used) as f64).sqrt(), i))
            }
            if b > 0. {
                tangent.push((b, i))
            }
        }
        for list in [&mut direct, &mut tangent] {
            list.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        // Equal turns for direct views and silhouettes. Charge actual
        // vertex reuse, including the original contour suffix.
        for k in 0..direct.len().max(tangent.len()) {
            for &(_, i) in direct.get(k).into_iter().chain(tangent.get(k)) {
                if count == 0 || budget.bytes < 12 || budget.near_bytes < 12 {
                    return;
                }
                let root = self.assignments[i];
                let face = triangle(i);
                let bytes = cost(face, &used);
                if allowances[root] < 3
                    || budget.bytes < bytes
                    || budget.near_bytes < bytes
                    || !seen.insert(key(self.vertices, face))
                {
                    continue;
                }
                spans[root].extend_from_slice(face);
                used.extend(face.iter().copied());
                allowances[root] -= 3;
                count -= 1;
                budget.bytes -= bytes;
                budget.near_bytes -= bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(z: &[f32]) -> Field {
        let mut f = Field {
            faces: z
                .iter()
                .map(|&v| {
                    Face::new(
                        Vec3::new(0., 0., v),
                        Vec3::new(1., 0., v),
                        Vec3::new(0., 1., v),
                    )
                })
                .collect(),
            cells: vec![],
            left: 10000,
        };
        f.build(0, z.len());
        f
    }
    #[test]
    fn distance_to_nearest_blocker_or_covered_both_ways() {
        let p = Vec3::new(0.2, 0.2, 0.);
        let mut one = field(&[2., 3., 9., 7., 8., 1., 2., 10.]);
        assert_eq!(one.clearance(p, Vec3::Z), Some(1.));
        assert_eq!(one.clearance(p, Vec3::NEG_Z), Some(1.));
        assert!(one.clearance(p, Vec3::X).unwrap() > 10.);
        let mut both = field(&[2., 3., -9., 7., 8., 1., 2., 10.]);
        assert_eq!(both.clearance(p, Vec3::Z), Some(0.));
        both.left = 1;
        assert!(both.clearance(p, Vec3::Z).is_none());
    }
    #[test]
    fn package_overrides_local_and_fab_cutout_policy() {
        use super::super::super::surface_support;
        use serde_json::json;
        let local = json!({"recipe":{"clustered":{"nearSupportKiB":4}}});
        let fab = json!({"settings":{"clustered":{"nearSupportKiB":7}}});
        assert_eq!(surface_support(&local).unwrap(), 4096);
        assert_eq!(surface_support(&fab).unwrap(), 7168);
        let mut overridden = fab;
        overridden["clustered"] = json!(false);
        assert_eq!(surface_support(&overridden).unwrap(), 0);
        overridden["clustered"] = json!({"nearSupportKiB":0});
        assert_eq!(surface_support(&overridden).unwrap(), 0);
        overridden["clustered"] = json!({"nearSupportKiB":33});
        assert!(surface_support(&overridden).is_err());
        assert_eq!(surface_support(&json!({"clustered":"legacy"})).unwrap(), 0);
    }

    #[test]
    fn bounded_asset_option_is_explicit_and_integer_only() {
        use super::super::super::near_support;
        use serde_json::json;
        assert_eq!(near_support(&json!({})).unwrap(), 0);
        assert_eq!(near_support(&json!({"clustered":false})).unwrap(), 0);
        let settings = super::super::super::Settings::default();
        assert!(
            serde_json::to_value(settings)
                .unwrap()
                .get("nearSupportKiB")
                .is_none()
        );
        for value in [0, 1, 31, 32] {
            assert_eq!(
                near_support(&json!({"clustered":{"nearSupportKiB":value}})).unwrap(),
                value * 1024
            );
        }
        for v in [
            json!(-1),
            json!(33),
            json!(0.5),
            json!(true),
            json!("4"),
            json!(null),
        ] {
            assert!(near_support(&json!({"clustered":{"nearSupportKiB":v}})).is_err());
        }
    }
}
