//! Uniform volume moments from a disjoint tetrahedralization around an
//! interior reference point. Translation only enters after integration.
use super::*;
use glam::DMat3 as M;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvexProperties {
    /// Positive enclosed volume in cubic metres.
    pub volume: f64,
    pub centroid: [f64; 3],
    pub faces: usize,
    pub edges: usize,
    pub mass: f32,
    /// Tensor around the requested body-local pivot (default local origin).
    pub frame: MassFrame,
    /// Tensor around the actual geometry centroid.
    pub centered: MassFrame,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MassFrame {
    pub center_of_mass: [f32; 3],
    pub inertia: [f32; 3],
    pub inertia_orientation: [f32; 4],
    /// Symmetric 3×3 inertia tensor in local axes, kg m².
    pub tensor: [[f64; 3]; 3],
}

impl Shape {
    pub fn convex_properties(
        &self,
        mass: f32,
        center_of_mass: [f32; 3],
    ) -> Result<ConvexProperties> {
        match self {
            Self::Convex {
                vertices,
                triangles,
            } => Hull::new(vertices, triangles)?.properties(mass, center_of_mass),
            // Closed-form volume and moments. A curved solid reports no
            // faces or edges.
            Self::Cylinder { .. } | Self::Cone { .. } => {
                Hull::revolved(curved::check(self)?).properties(mass, center_of_mass)
            }
            _ => Err("Expected shape.type convex, cylinder or cone".into()),
        }
    }
}

impl Hull {
    pub(super) fn properties(
        &self,
        mass: f32,
        center_of_mass: [f32; 3],
    ) -> Result<ConvexProperties> {
        MassProperties {
            mass: Some(mass),
            center_of_mass: Some(center_of_mass),
            ..Default::default()
        }
        .validate()?;
        let i = self.integral;
        Ok(ConvexProperties {
            volume: i.volume,
            centroid: i.centroid.to_array(),
            faces: self.leaves().iter().map(|h| h.faces.len()).sum(),
            edges: self.leaves().iter().map(|h| h.edges.len()).sum(),
            mass,
            frame: i.report(mass, center_of_mass),
            centered: i.report(mass, arr(i.centroid)),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Integral {
    pub(super) volume: f64,
    centroid: V,
    covariance: M,
}

fn outer(v: V) -> M {
    M::from_cols(v * v.x, v * v.y, v * v.z)
}

impl Integral {
    /// Parallel-axis combination in the common body frame. A single
    /// density is used throughout, including disconnected components.
    pub(super) fn combine(members: &[Hull]) -> Self {
        let volume = members.iter().map(Hull::volume).sum::<f64>();
        let centroid = members.iter().map(|h| h.centroid() * h.volume()).sum::<V>() / volume;
        let covariance = members.iter().fold(M::ZERO, |sum, h| {
            sum + (h.integral.covariance + outer(h.centroid() - centroid)) * (h.volume() / volume)
        });
        Self {
            volume,
            centroid,
            covariance,
        }
    }

    /// Closed-form moments of a cylinder or cone. An axis along a local
    /// coordinate axis leaves the covariance exactly diagonal.
    pub(super) fn revolved(f: curved::Frustum) -> Self {
        let (along, across) = f.variances();
        Self {
            volume: f.volume(),
            centroid: f.centroid(),
            covariance: M::from_diagonal(V::splat(across)) + outer(f.a) * (along - across),
        }
    }

    pub(super) fn new(reference: V, points: &[V], triangles: &[[usize; 3]]) -> Self {
        let mut weight = 0.;
        let mut first = V::ZERO;
        let mut second = M::ZERO;
        for tri in triangles {
            let [a, b, c] = tri.map(|i| points[i] - reference);
            let triple = a.dot(b.cross(c));
            let sum = a + b + c;
            weight += triple;
            first += triple * sum;
            second += (outer(a) + outer(b) + outer(c) + outer(sum)) * triple;
        }
        let offset = first / (weight * 4.);
        let covariance = second * (1. / (20. * weight)) - outer(offset);
        Self {
            volume: weight / 6.,
            centroid: reference + offset,
            covariance,
        }
    }

    fn tensor(self, mass: f32, pivot: V) -> M {
        let m = self.covariance + outer(self.centroid - pivot);
        let (x, y, z) = (m.x_axis, m.y_axis, m.z_axis);
        M::from_cols(
            dvec3(y.y + z.z, -x.y, -x.z),
            dvec3(-x.y, x.x + z.z, -y.z),
            dvec3(-x.z, -y.z, x.x + y.y),
        ) * f64::from(mass)
    }

    pub(super) fn frame(self, mass: f32, pivot: V) -> (V, Option<[f32; 4]>) {
        decompose(self.tensor(mass, pivot))
    }
    fn report(self, mass: f32, center_of_mass: [f32; 3]) -> MassFrame {
        let tensor = self.tensor(mass, vec(center_of_mass));
        let (d, q) = decompose(tensor);
        MassFrame {
            center_of_mass,
            inertia: arr(d),
            inertia_orientation: q.unwrap_or(IDENTITY),
            tensor: tensor.to_cols_array_2d(),
        }
    }
}

// Jacobi rotations preserve a right-handed basis. No eigenvalue sorting,
// so a diagonal tensor always remains in authored axis order. Choices use
// fixed tie breaks and elementary operations on native and wasm32.
fn decompose(m: M) -> (V, Option<[f32; 4]>) {
    let mut a = m.to_cols_array_2d();
    let mut basis = [V::X, V::Y, V::Z];
    let target = (a[0][0] + a[1][1] + a[2][2]) * 1e-15;
    for _ in 0..32 {
        let mut pair = (0, 1);
        for (p, q) in [(0usize, 2usize), (1, 2)] {
            if a[p][q].abs() > a[pair.0][pair.1].abs() {
                pair = (p, q);
            }
        }
        let (p, q) = pair;
        let pq = a[p][q];
        if pq.abs() <= target {
            break;
        }
        let t0 = (a[q][q] - a[p][p]) / (2. * pq);
        let t = if t0 < 0. { -1. } else { 1. } / (t0.abs() + (1. + t0 * t0).sqrt());
        let c = 1. / (1. + t * t).sqrt();
        let s = t * c;
        a[p][p] -= t * pq;
        a[q][q] += t * pq;
        a[p][q] = 0.;
        a[q][p] = 0.;
        let k = 3 - p - q;
        let (x, y) = (a[p][k], a[q][k]);
        a[p][k] = c * x - s * y;
        a[q][k] = s * x + c * y;
        a[k][p] = a[p][k];
        a[k][q] = a[q][k];
        let (x, y) = (basis[p], basis[q]);
        basis[p] = c * x - s * y;
        basis[q] = s * x + c * y;
    }
    let q = Q::from_mat3(&M::from_cols(basis[0], basis[1], basis[2])).normalize();
    (
        dvec3(a[0][0], a[1][1], a[2][2]),
        inertia_frame::canonical(Some(q.to_array().map(|f| f as f32))),
    )
}

impl Hull {
    pub(in crate::physics) fn centroid(&self) -> V {
        self.integral.centroid
    }

    /// Fraction and first moment below a liquid tangent plane in local
    /// coordinates. All face triangles are clipped to the wet half-space.
    /// The reference lies on the cut plane, so a closing cap would have
    /// zero signed tetrahedral volume and need not be triangulated.
    pub(in crate::physics) fn submerged(&self, n: V, level: f64) -> (f64, V) {
        if !self.members.is_empty() {
            let mut wet = 0.;
            let mut first = V::ZERO;
            for h in &self.members {
                let (fraction, centroid) = h.submerged(n, level);
                let v = fraction * h.volume();
                first += centroid * v;
                wet += v;
            }
            return if wet > 0. {
                ((wet / self.volume()).min(1.), first / wet)
            } else {
                (0., V::ZERO)
            };
        }
        let mut depths = [0.; 64];
        let mut wet = 0;
        let mut anchor = V::ZERO;
        let mut depth = f64::INFINITY;
        for (i, &p) in self.points.iter().enumerate() {
            let d = level - n.dot(p);
            depths[i] = d;
            if d > 0. {
                wet += 1;
                if d < depth {
                    anchor = p;
                    depth = d;
                }
            }
        }
        if wet == 0 {
            return (0., V::ZERO);
        }
        if wet == self.points.len() {
            return (1., self.centroid());
        }
        let reference = anchor + n * (depth / n.length_squared());
        let mut six = 0.;
        let mut first = V::ZERO;
        for tri in &self.triangles {
            let mut clipped = [V::ZERO; 4];
            let mut size = 0;
            let mut i = tri[2];
            for &j in tri {
                let (a, b) = (depths[i], depths[j]);
                if (a > 0.) != (b > 0.) {
                    clipped[size] = self.points[i].lerp(self.points[j], a / (a - b)) - reference;
                    size += 1;
                }
                if b > 0. {
                    clipped[size] = self.points[j] - reference;
                    size += 1
                }
                i = j;
            }
            for k in 2..size {
                let (a, b, c) = (clipped[0], clipped[k - 1], clipped[k]);
                let det = a.dot(b.cross(c));
                six += det;
                first += det * (a + b + c);
            }
        }
        let fraction = six / (6. * self.integral.volume);
        if fraction <= 1e-12 {
            return (0., V::ZERO);
        }
        (fraction.min(1.), reference + first / (4. * six))
    }
}
