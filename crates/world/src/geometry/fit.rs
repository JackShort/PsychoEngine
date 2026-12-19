//! Reusable collision preparation. The output is ordinary Body data with an
//! explicit placement transform. Fitting never rewrites the source vertices.
use super::*;
use crate::{Body, BodyKind, Physics, Shape};
use std::f64::consts::PI;

mod hull;
mod split;
mod stats;
pub use stats::{FitInfo, QueryCost, Residuals};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FitKind {
    #[default]
    Box,
    Sphere,
    Capsule,
    Hull,
    /// One filled polyhedron for static, kinematic or dynamic bodies.
    Convex,
    /// A single moving solid assembled from a checked decomposition.
    Compound,
    Decompose,
    Mesh,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FitSettings {
    pub kind: FitKind,
    /// Upper bound for greedy decomposition.
    pub max_shapes: usize,
    /// A split must remove at least this fraction of its parent's volume.
    pub tolerance: f64,
    /// Full thickness for planar hulls and flat primitive dimensions.
    pub thickness: f64,
    /// Optional custom capsule axis. Otherwise minimize volume over the
    /// Cartesian and principal axes.
    pub axis: Option<[f32; 3]>,
    /// Optional world orientation for an oriented bounding box.
    pub rotation: Option<[f32; 4]>,
}

impl Default for FitSettings {
    fn default() -> Self {
        Self {
            kind: FitKind::Box,
            max_shapes: 8,
            tolerance: 0.025,
            thickness: 0.01,
            axis: None,
            rotation: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FittedCollider {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub shape: Shape,
    pub volume: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CollisionFit {
    pub shapes: Vec<FittedCollider>,
    pub info: FitInfo,
}

struct Budget(usize);
impl Budget {
    fn take(&mut self, n: usize) -> Result<()> {
        self.0 = self.0.checked_sub(n).ok_or(
            "Collision fitting work limit reached. Select a lower LOD, fewer shapes or a primitive",
        )?;
        Ok(())
    }
}

const IDENTITY: [f32; 4] = [0., 0., 0., 1.];
fn region(points: &[DVec3]) -> (DVec3, DVec3) {
    points.iter().fold((points[0], points[0]), |(lo, hi), &p| {
        (lo.min(p), hi.max(p))
    })
}
fn center(points: &[DVec3]) -> DVec3 {
    let (lo, hi) = region(points);
    (lo + hi) * 0.5
}
fn rotation(raw: [f32; 4]) -> DQuat {
    DQuat::from_array(raw.map(f64::from)).normalize()
}
fn outward(value: f64) -> f32 {
    let f = value as f32;
    if f64::from(f) < value {
        f.next_up()
    } else {
        canonical(f)
    }
}

fn bounding_box(points: &[DVec3], q: [f32; 4], thickness: f64) -> FittedCollider {
    let r = rotation(q);
    let local = points
        .iter()
        .map(|&p| r.conjugate() * p)
        .collect::<Vec<_>>();
    let c = xyz(r * center(&local));
    let base = r.conjugate() * vector(c);
    let half = local
        .iter()
        .fold(DVec3::splat(0.5 * thickness), |h, &p| {
            h.max((p - base).abs())
        })
        .to_array()
        .map(outward);
    FittedCollider {
        translation: c,
        rotation: q,
        shape: Shape::Box { half_extents: half },
        volume: Some(8. * half.into_iter().map(f64::from).product::<f64>()),
    }
}

fn radius(points: &[DVec3], p: DVec3) -> f64 {
    points
        .iter()
        .map(|&v| v.distance_squared(p))
        .fold(0., f64::max)
        .sqrt()
}
fn sphere(points: &[DVec3], thickness: f64) -> FittedCollider {
    // Ritter expansion and a centered alternative. Recheck the quantized
    // output center before rounding the radius towards positive infinity.
    let far = |p: DVec3| {
        *points
            .iter()
            .max_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))
            .unwrap()
    };
    let a = far(points[0]);
    let b = far(a);
    let mut c = (a + b) * 0.5;
    let mut r = a.distance(b) * 0.5;
    for &p in points {
        let d = p.distance(c);
        if d > r {
            r = 0.5 * (d + r);
            c += (p - c) * ((d - r) / d);
        }
    }
    let options = [c, center(points)].map(|v| vector(xyz(v)));
    let c = options
        .into_iter()
        .min_by(|&a, &b| radius(points, a).total_cmp(&radius(points, b)))
        .unwrap();
    let radius = outward(radius(points, c).max(0.5 * thickness));
    let r = f64::from(radius);
    FittedCollider {
        translation: xyz(c),
        rotation: IDENTITY,
        shape: Shape::Sphere { radius },
        volume: Some(4. * PI * r * r * r / 3.),
    }
}

fn capsule(points: &[DVec3], axis: DVec3, thickness: f64) -> FittedCollider {
    let rot = DQuat::from_rotation_arc(DVec3::Y, axis)
        .to_array()
        .map(|v| canonical(v as f32));
    let direction = rotation(rot) * DVec3::Y;
    let c = xyz(center(points));
    let offset = vector(c);
    let mut radius2 = (thickness * 0.5) * (thickness * 0.5);
    let projection = |p: DVec3| {
        let v = p - offset;
        let h = direction.dot(v);
        (h, (v - direction * h).length_squared())
    };
    for &p in points {
        radius2 = radius2.max(projection(p).1);
    }
    let radius = outward(radius2.sqrt());
    let r = f64::from(radius);
    let mut span = 0f64;
    for &p in points {
        let (h, rho2) = projection(p);
        span = span.max(h.abs() - (r * r - rho2).max(0.).sqrt());
    }
    let half_height = outward(span);
    FittedCollider {
        translation: c,
        rotation: rot,
        shape: Shape::Capsule {
            radius,
            half_height,
        },
        volume: Some(PI * r * r * (2. * f64::from(half_height) + 4. * r / 3.)),
    }
}

fn best_capsule(points: &[DVec3], opts: &FitSettings) -> Result<FittedCollider> {
    if let Some(dir) = opts.axis {
        let axis = vector(dir)
            .try_normalize()
            .ok_or("Capsule axis must be finite and nonzero")?;
        return Ok(capsule(points, axis, opts.thickness));
    }
    let mean = points.iter().copied().sum::<DVec3>() / points.len() as f64;
    let mut cov = glam::DMat3::ZERO;
    for &p in points {
        let d = p - mean;
        cov += glam::DMat3::from_cols(d * d.x, d * d.y, d * d.z);
    }
    let axes = [DVec3::X, DVec3::Y, DVec3::Z];
    let mut v = *axes
        .iter()
        .max_by(|&&a, &&b| {
            (cov * a)
                .length_squared()
                .total_cmp(&(cov * b).length_squared())
        })
        .unwrap();
    for _ in 0..24 {
        if let Some(next) = (cov * v).try_normalize() {
            v = next
        } else {
            break;
        }
    }
    [DVec3::Y, DVec3::X, DVec3::Z, v]
        .into_iter()
        .map(|axis| capsule(points, axis, opts.thickness))
        .filter(|c| c.shape.validate().is_ok())
        .min_by(|a, b| a.volume.unwrap().total_cmp(&b.volume.unwrap()))
        .ok_or_else(|| "No capsule fit within physical limits".into())
}

fn mesh_shape(points: &[DVec3], triangles: Vec<[u16; 3]>, volume: Option<f64>) -> FittedCollider {
    let c = xyz(center(points));
    let vertices = points.iter().map(|&p| xyz(p - vector(c))).collect();
    FittedCollider {
        translation: c,
        rotation: IDENTITY,
        shape: Shape::Mesh {
            vertices,
            triangles,
        },
        volume,
    }
}
fn triangles(mesh: &Mesh, p: &[DVec3]) -> Result<(usize, Vec<[usize; 3]>)> {
    let n = if mesh.indices.is_empty() {
        p.len()
    } else {
        mesh.indices.len()
    };
    if n == 0 || n % 3 != 0 {
        return Err("Expected indexed triangles or a triangle list".into());
    }
    let mut result = Vec::with_capacity(n / 3);
    for base in (0..n).step_by(3) {
        let tri = [base, base + 1, base + 2].map(|i| {
            if mesh.indices.is_empty() {
                i
            } else {
                mesh.indices[i] as usize
            }
        });
        if tri.iter().any(|&i| i >= p.len()) {
            return Err("Collision index out of bounds".into());
        }
        let [a, b, c] = tri.map(|i| p[i]);
        if (b - a).cross(c - a).length_squared() >= 1e-16 {
            result.push(tri)
        }
    }
    if result.is_empty() {
        return Err("No nondegenerate source triangles".into());
    }
    Ok((n / 3, result))
}

impl FitSettings {
    /// Fit a point cloud (primitive or hull) or an indexed mesh (all modes).
    /// UVs and normals are intentionally independent of collision topology.
    pub fn fit(&self, mesh: &Mesh) -> Result<CollisionFit> {
        if !(1..=32).contains(&self.max_shapes)
            || !(0.0..=1.0).contains(&self.tolerance)
            || !(0.002..=100.).contains(&self.thickness)
        {
            return Err("Expected maxShapes 1–32, tolerance 0–1 and thickness 0.002–100 m".into());
        }
        if self.kind==FitKind::Compound && self.max_shapes>16 {
            return Err("Compound cooking expects maxShapes 1–16".into());
        }
        if self.rotation.is_some_and(|q| {
            self.kind != FitKind::Box
                || !(0.999..=1.001).contains(&DQuat::from_array(q.map(f64::from)).length_squared())
        }) || (self.axis.is_some() && self.kind != FitKind::Capsule)
        {
            return Err(
                "Only a box accepts unit XYZW rotation. Only a capsule accepts axis".into(),
            );
        }
        if mesh.positions.len() > MAX_VERTICES
            || mesh.indices.len() > MAX_INDICES
            || !mesh.indices.len().is_multiple_of(3)
            || mesh
                .indices
                .iter()
                .any(|&i| i as usize >= mesh.positions.len())
        {
            return Err("Collision input exceeds mesh capacity or has invalid indices".into());
        }
        let bounds = Bounds::measure(&mesh.positions)?;
        let mut points = mesh
            .positions
            .iter()
            .map(|&v| vector(v.map(canonical)))
            .collect::<Vec<_>>();
        let mut budget = Budget(48_000_000);
        let mut padded = 0;
        let mut source_triangles = mesh.indices.len() / 3;
        let mut dropped = 0;
        let shapes = match self.kind {
            FitKind::Box => vec![bounding_box(
                &points,
                self.rotation.unwrap_or(IDENTITY),
                self.thickness,
            )],
            FitKind::Sphere | FitKind::Capsule => {
                points.sort_unstable_by(|a, b| {
                    a.x.total_cmp(&b.x)
                        .then(a.y.total_cmp(&b.y))
                        .then(a.z.total_cmp(&b.z))
                });
                if self.kind == FitKind::Sphere {
                    vec![sphere(&points, self.thickness)]
                } else {
                    vec![best_capsule(&points, self)?]
                }
            }
            kind => {
                let hulls = if matches!(kind,FitKind::Hull | FitKind::Convex) {
                    vec![hull::build(points.clone(), self.thickness, &mut budget)?]
                } else {
                    let (count, tris) = triangles(mesh, &points)?;
                    source_triangles = count;
                    dropped = count - tris.len();
                    if kind == FitKind::Mesh {
                        use crate::physics::{MAX_MESH_TRIANGLES, MAX_MESH_VERTICES};
                        if points.len() > MAX_MESH_VERTICES || tris.len() > MAX_MESH_TRIANGLES {
                            return Err("Exact collision requires at most 65,536 vertices and 131,072 triangles. Use a lower LOD or hull".into());
                        }
                        let triangles = tris.into_iter().map(|t| t.map(|i| i as u16)).collect();
                        let shapes = vec![mesh_shape(&points, triangles, None)];
                        return stats::report(
                            kind,
                            shapes,
                            &points,
                            bounds,
                            source_triangles,
                            dropped,
                            0,
                        );
                    }
                    let soup = tris.iter().map(|t| t.map(|i| points[i])).collect();
                    split::decompose(soup, self, &mut budget)?
                };
                padded = hulls.iter().filter(|h| h.padded).count();
                if kind==FitKind::Compound {
                    let translation=xyz(center(&points));
                    let parts=hulls.into_iter().map(|h|Shape::Convex{
                        vertices:h.vertices.iter().map(|v|xyz(*v-vector(translation))).collect(),
                        triangles:h.triangles,
                    }).collect();
                    let shape=Shape::Compound{parts};
                    let volume=Some(shape.compound_properties(1.,[0.;3])?.aggregate.volume);
                    return stats::report(kind,vec![FittedCollider{
                        translation,rotation:IDENTITY,shape,volume
                    }],&points,bounds,source_triangles,dropped,padded)
                }
                hulls
                    .into_iter()
                    .map(|h| {
                        let mut fit = mesh_shape(&h.vertices, h.triangles, Some(h.volume));
                        if kind == FitKind::Convex {
                            let Shape::Mesh { vertices, triangles } = fit.shape else { unreachable!() };
                            if vertices.len() > 64 || triangles.len() > 124 {
                                return Err(format!(
                                    "Convex fit produced {} hull vertices and {} triangles, above 64/124. Select a lower LOD or supply a simplified collision source",
                                    vertices.len(), triangles.len()
                                ));
                            }
                            fit.shape = Shape::Convex { vertices, triangles };
                            // Measure the actual local f32 vertices that ship.
                            fit.volume = Some(fit.shape.convex_properties(1., [0.;3])?.volume);
                        }
                        Ok(fit)
                    })
                    .collect::<Result<Vec<_>>>()?
            }
        };
        stats::report(
            self.kind,
            shapes,
            &points,
            bounds,
            source_triangles,
            dropped,
            padded,
        )
    }
}
