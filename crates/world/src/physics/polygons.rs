//! Separating-axis test and clipped face manifolds for OBBs and two-sided
//! static triangles. Face normals win near-equal ties over edge axes.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Obb {
    p: V,
    axes: [V; 3],
    pub half: V,
}

impl Obb {
    pub fn new(p: V, q: Q, half: V) -> Self {
        Self {
            p,
            axes: [q * V::X, q * V::Y, q * V::Z],
            half,
        }
    }
    pub fn local(self, p: V) -> V {
        V::from_array(self.axes.map(|n| (p - self.p).dot(n)))
    }
    pub fn vector(self, d: V) -> V {
        self.axes[0] * d.x + self.axes[1] * d.y + self.axes[2] * d.z
    }
    pub fn world(self, p: V) -> V {
        self.p + self.vector(p)
    }
    pub fn shifted(self, d: V) -> Self {
        Self {
            p: self.p + d,
            ..self
        }
    }
    pub fn axes(self) -> [V; 3] {
        self.axes
    }
    /// The corner furthest along d.
    pub fn support(self, d: V) -> V {
        let mut corner = self.p;
        for i in 0..3 {
            let reach = self.axes[i] * self.half[i];
            corner += if d.dot(self.axes[i]) < 0. { -reach } else { reach };
        }
        corner
    }
    fn radius(self, n: V) -> f64 {
        self.half
            .dot(V::from_array(self.axes.map(|u| u.dot(n).abs())))
    }
    fn face(self, normal: V) -> Polygon {
        let mut i = 0;
        for j in 1..3 {
            if normal.dot(self.axes[j]).abs() > normal.dot(self.axes[i]).abs() {
                i = j;
            }
        }
        let u = (i + 1) % 3;
        let v = (i + 2) % 3;
        let p = self.p + self.axes[i] * (self.half[i] * normal.dot(self.axes[i]).signum());
        let d = self.axes[u] * self.half[u];
        let e = self.axes[v] * self.half[v];
        Polygon::from_points(&[p - d - e, p + d - e, p + d + e, p - d + e])
    }
    fn edge(self, index: usize, n: V) -> (V, V) {
        let mut center = self.p;
        for i in 0..3 {
            if i != index {
                center += self.axes[i] * (self.half[i] * n.dot(self.axes[i]).signum());
            }
        }
        let delta = self.axes[index] * self.half[index];
        (center - delta, center + delta)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Poly {
    Box(Obb),
    Tri([V; 3]),
}
impl Poly {
    fn interval(self, n: V) -> (f64, f64) {
        match self {
            Self::Box(b) => {
                let p = b.p.dot(n);
                let h = b.radius(n);
                (p - h, p + h)
            }
            Self::Tri(v) => {
                let d = v.map(|p| p.dot(n));
                (d[0].min(d[1]).min(d[2]), d[0].max(d[1]).max(d[2]))
            }
        }
    }
    fn face(self, n: V) -> Polygon {
        match self {
            Self::Box(b) => b.face(n),
            Self::Tri(p) => Polygon::from_points(&p),
        }
    }
    fn edge(self, index: usize, n: V) -> (V, V) {
        match self {
            Self::Box(b) => b.edge(index, n),
            Self::Tri(t) => (t[index], t[(index + 1) % 3]),
        }
    }
    fn edges(self) -> [V; 3] {
        match self {
            Self::Box(b) => b.axes,
            Self::Tri([a, b, c]) => [b - a, c - b, a - c],
        }
    }
    fn normals(self, mut visit: impl FnMut(V)) {
        match self {
            Self::Box(b) => {
                for axis in b.axes {
                    visit(axis);
                }
            }
            Self::Tri([a, b, c]) => visit((b - a).cross(c - a)),
        }
    }
}

#[derive(Clone, Copy)]
struct Polygon {
    points: [V; 12],
    count: usize,
}

impl Polygon {
    fn from_points(points: &[V]) -> Self {
        let mut p = Self {
            points: [V::ZERO; 12],
            count: points.len(),
        };
        p.points[..p.count].copy_from_slice(points);
        p
    }
    fn center(&self) -> V {
        self.points[..self.count].iter().copied().sum::<V>() / self.count as f64
    }
    fn push(&mut self, p: V) {
        if self.count > 0 && self.points[self.count - 1].distance_squared(p) < EPS * EPS {
            return;
        }
        self.points[self.count] = p;
        self.count += 1;
    }
    fn clip(self, point: V, n: V) -> Self {
        if self.count == 0 {
            return self;
        }
        let mut out = Self::from_points(&[]);
        let mut last = self.points[self.count - 1];
        let mut d0 = (last - point).dot(n);
        for &current in &self.points[..self.count] {
            let d1 = (current - point).dot(n);
            if (d0 > EPS) != (d1 > EPS) {
                let t = ((d0 - EPS) / (d0 - d1)).clamp(0., 1.);
                out.push(last + (current - last) * t);
            }
            if d1 <= EPS {
                out.push(current);
            }
            d0 = d1;
            last = current;
        }
        out
    }
    fn trim(mut self, reference: Self, normal: V) -> Self {
        let center = reference.center();
        for i in 0..reference.count {
            let a = reference.points[i];
            let b = reference.points[(i + 1) % reference.count];
            let axis = (b - a).cross(normal).normalize_or_zero();
            let n = if (a - center).dot(axis) < 0. {
                -axis
            } else {
                axis
            };
            self = self.clip(a, n);
            if self.count == 0 {
                break;
            }
        }
        self
    }
}

#[derive(Clone, Copy)]
enum Feature {
    FaceA,
    FaceB,
    Edge(usize, usize),
}

const FACE_REL_BIAS: f64 = 0.98;
const FACE_ABS_BIAS: f64 = 1e-5;

/// The axis of least overlap or widest gap, pointing from b to a.
fn separating_axis(a: Poly, b: Poly) -> (V, f64, Feature) {
    let mut n = V::X;
    let mut gap = f64::NEG_INFINITY;
    let mut feature = Feature::FaceA;
    let mut test_face = |axis: V, kind: Feature| {
        if axis.length_squared() < EPS * EPS {
            return;
        }
        let axis = axis.normalize();
        let (amin, amax) = a.interval(axis);
        let (bmin, bmax) = b.interval(axis);
        let pos = amin - bmax;
        let neg = bmin - amax;
        let distance = pos.max(neg);
        if distance > gap + EPS {
            n = if pos >= neg { axis } else { -axis };
            gap = distance;
            feature = kind;
        }
    };
    a.normals(|axis| test_face(axis, Feature::FaceA));
    b.normals(|axis| test_face(axis, Feature::FaceB));
    let best_face_gap = gap;
    let face_threshold = FACE_REL_BIAS * best_face_gap + FACE_ABS_BIAS;
    for (i, ea) in a.edges().into_iter().enumerate() {
        for (j, eb) in b.edges().into_iter().enumerate() {
            let axis = ea.cross(eb);
            if axis.length_squared() < EPS * EPS {
                continue;
            }
            let axis = axis.normalize();
            let (amin, amax) = a.interval(axis);
            let (bmin, bmax) = b.interval(axis);
            let pos = amin - bmax;
            let neg = bmin - amax;
            let distance = pos.max(neg);
            // When penetrating, bias toward face axes (Dirk Gregorius / Box3D SAT
            // bias) so slight relative tilts do not collapse a 4-point face patch
            // into a 1-point edge contact. Keep positive separations exact.
            let threshold = if best_face_gap <= 0.0 && distance <= 0.0 {
                (gap + EPS).max(face_threshold)
            } else {
                gap + EPS
            };
            if distance > threshold {
                n = if pos >= neg { axis } else { -axis };
                gap = distance;
                feature = Feature::Edge(i, j);
            }
        }
    }
    (n, gap, feature)
}

/// The deepest contact. Its point is unset when the shapes are apart.
pub(super) fn separate(a: Poly, b: Poly) -> Contact {
    let (n, gap, feature) = separating_axis(a, b);
    if gap > CAST_EPS {
        // During conservative advancement only the separating plane matters.
        return Contact { p: V::ZERO, n, gap };
    }
    witnesses(a, b, n, gap, feature, |_| {})
}

/// Report every contact no further apart than `margin`, or none when the
/// shapes themselves are further apart.
pub(super) fn manifold(a: Poly, b: Poly, margin: f64, mut add: impl FnMut(Contact)) {
    let (n, gap, feature) = separating_axis(a, b);
    if gap > CAST_EPS && gap > margin {
        return;
    }
    // A clipped polygon has at most twelve corners.
    let mut found = [Contact::default(); 13];
    let mut count = 0;
    let deepest = witnesses(a, b, n, gap, feature, |c| {
        found[count] = c;
        count += 1;
    });
    if gap <= CAST_EPS && deepest.gap > margin {
        return;
    }
    for &c in &found[..count] {
        if c.gap <= margin {
            add(c);
        }
    }
}

/// Box-vs-mesh-triangle manifold with internal-edge / interior-vertex Voronoi
/// normal filtering.
///
/// `filter(q_on_tri, n_from_tri_to_box)` returns `Some(clamped)` if `n` lies
/// outside the valid Voronoi cone at `q_on_tri`, or `None` if valid.
pub(super) fn manifold_mesh(
    a: Poly,
    b: Poly,
    margin: f64,
    mut filter: impl FnMut(V, V) -> Option<V>,
    mut add: impl FnMut(Contact),
) {
    let (n, gap, feature) = separating_axis(a, b);
    if gap > CAST_EPS && gap > margin {
        return;
    }
    let mut found = [Contact::default(); 13];
    let mut count = 0;
    let deepest = witnesses(a, b, n, gap, feature, |c| {
        found[count] = c;
        count += 1;
    });
    if gap <= CAST_EPS && deepest.gap > margin {
        return;
    }

    let mut clamped = None;
    for &c in &found[..count] {
        if c.gap <= margin
            && let Some(n_filt) = filter(c.on_b(), n)
        {
            clamped = Some(n_filt);
            break;
        }
    }
    let Some(n_filt) = clamped else {
        for &c in &found[..count] {
            if c.gap <= margin {
                add(c);
            }
        }
        return;
    };

    // Separated ghost speculative side/edge contact across an internal seam:
    // the neighboring triangle owns the real contact surface.
    if gap > 0.0 {
        return;
    }

    // Penetrating (`gap <= 0`): re-evaluate along the clamped valid normal.
    let Poly::Tri([t0, t1, t2]) = b else {
        unreachable!("manifold_mesh expects a triangle as b");
    };
    let tri_n = (t1 - t0).cross(t2 - t0).normalize();
    if n_filt.dot(tri_n).abs() > 1.0 - 1.0e-6 {
        let face_n = if n_filt.dot(tri_n) >= 0.0 {
            tri_n
        } else {
            -tri_n
        };
        let (amin, _) = a.interval(face_n);
        let (_, bmax) = b.interval(face_n);
        let face_gap = amin - bmax;
        if face_gap > margin {
            return;
        }
        witnesses(a, b, face_n, face_gap, Feature::FaceB, |c| {
            if c.gap <= margin {
                add(c);
            }
        });
    } else {
        let (amin, _) = a.interval(n_filt);
        let (_, bmax) = b.interval(n_filt);
        let sep = amin - bmax;
        if sep > margin {
            return;
        }
        for &c in &found[..count] {
            if c.gap <= margin {
                let q = c.on_b();
                add(Contact {
                    p: q + n_filt * (0.5 * sep),
                    n: n_filt,
                    gap: sep,
                });
            }
        }
    }
}

fn witnesses(a: Poly, b: Poly, n: V, gap: f64, feature: Feature, mut push: impl FnMut(Contact)) -> Contact {
    if let Feature::Edge(i, j) = feature {
        let (u, v) = a.edge(i, -n);
        let (r, s) = b.edge(j, n);
        let (p, q) = segments(u, v, r, s);
        let c = Contact {
            p: (p + q) * 0.5,
            n,
            gap,
        };
        push(c);
        return c;
    }
    let (reference, side, incident) = match feature {
        Feature::FaceA => (a.face(-n), -n, b.face(n)),
        Feature::FaceB => (b.face(n), n, a.face(-n)),
        Feature::Edge(..) => unreachable!(),
    };
    let clipped = incident.trim(reference, side);
    let mut deepest = Contact {
        p: (reference.center() + incident.center()) * 0.5,
        n,
        gap: f64::INFINITY,
    };
    for &v in &clipped.points[..clipped.count] {
        let distance = (v - reference.points[0]).dot(side);
        let c = Contact {
            p: v - side * (distance * 0.5),
            n,
            gap: distance,
        };
        if distance < deepest.gap {
            deepest = c;
        }
        push(c);
    }
    if clipped.count == 0 || deepest.gap > gap + CAST_EPS {
        // Near-parallel edge degeneracy. Retain the SAT witness as a fallback.
        deepest.gap = gap;
        push(deepest);
    }
    deepest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

    #[test]
    fn stacked_tilted_boxes_preserve_four_point_face_manifold() {
        let half = V::splat(0.5);
        for (depth, tilt_deg, margin) in [
            (0.002_f64, 0.001_f64, 0.0_f64),
            (0.002, 0.01, 0.0),
            (0.002, 1.0, 0.02),
            (0.025, 0.01, 0.0),
            (0.025, 1.0, 0.0),
            (0.025, 1.0, 0.02),
        ] {
            let tilt = tilt_deg.to_radians();
            // Orthogonal small tilts on the two boxes create an edge-edge cross
            // axis slightly shallower than the face normal; SAT face bias must
            // keep the stable 4-point face contact patch.
            let a = Poly::Box(Obb::new(
                dvec3(0.0, 1.0 - depth, 0.0),
                Q::from_rotation_x(tilt),
                half,
            ));
            let b = Poly::Box(Obb::new(V::ZERO, Q::from_rotation_z(tilt), half));

            let (n, gap, feature) = separating_axis(a, b);
            assert!(
                matches!(feature, Feature::FaceA | Feature::FaceB),
                "depth={depth} tilt={tilt_deg}deg collapsed to edge feature (gap={gap})"
            );
            assert!(n.y > 0.98, "depth={depth} tilt={tilt_deg}deg normal={n:?}");

            let mut raw_count = 0;
            let mut patch = Patch::default();
            manifold(a, b, margin, |c| {
                raw_count += 1;
                patch.add(c);
            });
            assert!(
                raw_count >= 4,
                "depth={depth} tilt={tilt_deg}deg margin={margin} raw_count={raw_count}"
            );
            assert_eq!(
                patch.contacts().len(),
                4,
                "depth={depth} tilt={tilt_deg}deg margin={margin} contacts={:?}",
                patch.contacts()
            );
            for c in patch.contacts() {
                assert!(c.n.y > 0.98, "unexpected normal {c:?}");
                assert!(c.gap <= margin + 1e-12, "gap exceeds margin: {c:?}");
            }
        }
    }

    #[test]
    fn genuine_skew_edge_contact_still_selects_edge_axis() {
        let qa = Q::from_rotation_x(FRAC_PI_4);
        let qb = Q::from_rotation_z(FRAC_PI_2) * Q::from_rotation_x(FRAC_PI_4);

        // Penetrating skew edges at both 1 m scale (5 mm overlap) and 4 cm scale (0.5 mm overlap).
        for (half_extent, penetration) in [(0.5, 0.005), (0.02, 0.0005)] {
            let half = V::splat(half_extent);
            let a = Poly::Box(Obb::new(dvec3(0.0, 0.0, -SQRT_2 * half_extent), qa, half));
            let b = Poly::Box(Obb::new(
                dvec3(0.0, 0.0, SQRT_2 * half_extent - penetration),
                qb,
                half,
            ));

            let (n, gap, feature) = separating_axis(a, b);
            assert!(
                matches!(feature, Feature::Edge(..)),
                "scale={half_extent} penetration={penetration} should select edge axis"
            );
            assert!(
                (gap + penetration).abs() < 1e-9,
                "scale={half_extent} expected gap=-{penetration}, got {gap}"
            );
            assert!(n.z < -0.999999, "expected -Z normal, got {n:?}");

            let mut contacts = Vec::new();
            manifold(a, b, 0.0, |c| contacts.push(c));
            assert_eq!(contacts.len(), 1);
        }

        // Positive separation on a skew-edge axis remains exact.
        let half = V::splat(0.5);
        let sep = 0.005;
        let a = Poly::Box(Obb::new(dvec3(0.0, 0.0, -SQRT_2 * 0.5), qa, half));
        let b = Poly::Box(Obb::new(dvec3(0.0, 0.0, SQRT_2 * 0.5 + sep), qb, half));
        let (n, gap, feature) = separating_axis(a, b);
        assert!(matches!(feature, Feature::Edge(..)));
        assert!((gap - sep).abs() < 1e-9, "expected exact gap={sep}, got {gap}");
        assert!(n.z < -0.999999, "expected -Z normal, got {n:?}");
    }
}
