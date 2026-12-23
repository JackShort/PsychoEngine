//! Query work is measured in collider candidates and narrow-phase tests, so
//! profiles replay identically on fast and slow authoring machines.
use super::*;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueryCost {
    pub rays: usize,
    pub body_checks: usize,
    pub intersecting_bodies: usize,
    pub narrow_phase_tests: usize,
    pub peak_tests: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Residuals {
    pub samples: usize,
    pub rms_gap: f64,
    pub max_gap: f64,
    pub max_outside: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FitInfo {
    pub kind: FitKind,
    pub bounds: Bounds,
    pub source_vertices: usize,
    pub source_triangles: usize,
    pub dropped_triangles: usize,
    pub shape_count: usize,
    pub volume: Option<f64>,
    pub padded_hulls: usize,
    pub collision_vertices: usize,
    pub collision_triangles: usize,
    pub query_cost: QueryCost,
    pub residuals: Option<Residuals>,
}

fn profile(shapes: &[FittedCollider], bounds: Bounds) -> Result<QueryCost> {
    let mut physics = Physics::new(Default::default())?;
    for (i, c) in shapes.iter().enumerate() {
        let body = Body {
            kind: BodyKind::Static,
            shape: c.shape.clone(),
            ..Default::default()
        };
        physics.insert(&format!("fit{i}"), &body, c.translation, c.rotation)?;
    }
    let mut cost = QueryCost::default();
    let lo = vector(bounds.min);
    let hi = vector(bounds.max);
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for i in 0..9 {
            for j in 0..9 {
                let mut start = lo;
                start[u] += (hi[u] - lo[u]) * (i as f64 + 0.5) / 9.;
                start[v] += (hi[v] - lo[v]) * (j as f64 + 0.5) / 9.;
                start[axis] -= 1.;
                let mut end = start;
                end[axis] = hi[axis] + 1.;
                let (candidates, tests) = physics.ray_candidates(start, end);
                cost.rays += 1;
                cost.body_checks += shapes.len();
                cost.intersecting_bodies += candidates;
                cost.narrow_phase_tests += tests;
                cost.peak_tests = cost.peak_tests.max(tests);
            }
        }
    }
    Ok(cost)
}

struct Distance<'a> {
    shape: &'a Shape,
    offset: DVec3,
    inverse: DQuat,
    planes: Vec<Vec<(DVec3, f64)>>,
}
impl<'a> Distance<'a> {
    fn from(c: &'a FittedCollider) -> Self {
        let mut planes = vec![];
        for (vertices,triangles) in c.shape.indexed_parts(){
            let mut member=vec![];
            for tri in triangles {
                let [a, b, c] = tri.map(|i| vector(vertices[i as usize]));
                let normal = (b - a).cross(c - a).normalize();
                member.push((normal, a.dot(normal)));
            }
            planes.push(member);
        }
        Self {
            shape: &c.shape,
            offset: vector(c.translation),
            inverse: rotation(c.rotation).conjugate(),
            planes,
        }
    }
    fn signed(&self, p: DVec3) -> f64 {
        let p = self.inverse * (p - self.offset);
        match self.shape {
            Shape::Sphere { radius } => p.length() - f64::from(*radius),
            Shape::Box { half_extents } => {
                let d = p.abs() - vector(*half_extents);
                d.max(DVec3::ZERO).length() + d.max_element().min(0.)
            }
            Shape::Capsule {
                half_height,
                radius,
            } => {
                let h = f64::from(*half_height);
                (p - DVec3::Y * p.y.clamp(-h, h)).length() - f64::from(*radius)
            }
            Shape::Cylinder { .. } | Shape::Cone { .. } => self
                .shape
                .revolved_distance(p.to_array())
                .unwrap_or(f64::INFINITY),
            Shape::Convex { .. } | Shape::Mesh { .. } | Shape::Compound{..} => self.planes.iter()
                .map(|member|member.iter().map(|(n,w)|p.dot(*n)-w).fold(f64::NEG_INFINITY,f64::max))
                .fold(f64::INFINITY,f64::min),
        }
    }
}

fn residuals(shapes: &[FittedCollider], points: &[DVec3], faces: usize) -> Residuals {
    let distances = shapes.iter().map(Distance::from).collect::<Vec<_>>();
    let samples = points.len().min(8192).min(4_000_000 / faces.max(1));
    let mut total = 0.;
    let mut max_gap = 0f64;
    let mut max_outside = 0f64;
    for i in 0..samples {
        let p = points[i * points.len() / samples];
        let gap = distances
            .iter()
            .map(|s| s.signed(p))
            .fold(f64::INFINITY, f64::min);
        max_gap = max_gap.max(gap.abs());
        max_outside = max_outside.max(gap);
        total += gap * gap;
    }
    Residuals {
        samples,
        rms_gap: (total / samples as f64).sqrt(),
        max_gap,
        max_outside,
    }
}

pub(super) fn report(
    kind: FitKind,
    shapes: Vec<FittedCollider>,
    points: &[DVec3],
    bounds: Bounds,
    source_triangles: usize,
    dropped_triangles: usize,
    padded_hulls: usize,
) -> Result<CollisionFit> {
    let query_cost = profile(&shapes, bounds)?;
    let mut collision_vertices = 0;
    let mut collision_triangles = 0;
    for s in &shapes {
        for (vertices,triangles) in s.shape.indexed_parts(){
            collision_vertices += vertices.len();
            collision_triangles += triangles.len();
        }
    }
    let info = FitInfo {
        kind,
        bounds,
        source_vertices: points.len(),
        source_triangles,
        dropped_triangles,
        shape_count: shapes.len(),
        volume: shapes.iter().map(|s| s.volume).sum(),
        padded_hulls,
        collision_vertices,
        collision_triangles,
        query_cost,
        residuals: (kind != FitKind::Mesh).then(|| residuals(&shapes, points, collision_triangles)),
    };
    Ok(CollisionFit { shapes, info })
}
