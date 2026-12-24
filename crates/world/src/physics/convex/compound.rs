//! Nonrecursive sets of disjoint convex solids in one body-local frame.
//! Each leaf keeps its own support planes. Whole-body measurements combine
//! volume moments and never manufacture a hull across a gap or a doorway.
use super::*;

pub const MAX_PARTS: usize = 256;
pub const MAX_VERTICES: usize = 16_384;
pub const MAX_TRIANGLES: usize = 32_768;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompoundProperties {
    #[serde(flatten)]
    pub aggregate: ConvexProperties,
    pub parts: Vec<PartProperties>,
    pub vertices: usize,
    pub triangles: usize,
    /// Maximum linear tolerance used for any one pair of leaves.
    pub contact_tolerance: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartProperties {
    pub index: usize,
    pub first_vertex: usize,
    pub first_triangle: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub volume: f64,
    pub centroid: [f64; 3],
    pub mass: f64,
}

impl Shape {
    /// Authored local indexed pieces, in ABI order. Each slice of indices
    /// is relative to its own vertex slice. Primitives have no indexed data.
    /// A cylinder or cone inside a compound yields one empty piece.
    pub fn indexed_parts(&self) -> impl Iterator<Item = (&[[f32; 3]], &[[u16; 3]])> {
        let parts = if let Self::Compound { parts } = self {
            parts.as_slice()
        } else {
            std::slice::from_ref(self)
        };
        let nested = matches!(self, Self::Compound { .. });
        parts.iter().filter_map(move |p| match p {
            Self::Convex {
                vertices,
                triangles,
            }
            | Self::Mesh {
                vertices,
                triangles,
            } => Some((vertices.as_slice(), triangles.as_slice())),
            // Keep one row per part. A cylinder or cone has no buffers.
            Self::Cylinder { .. } | Self::Cone { .. } if nested => Some((&[][..], &[][..])),
            _ => None,
        })
    }
    pub fn indexed_counts(&self) -> (usize, usize) {
        self.indexed_parts()
            .fold((0, 0), |(nv, nt), (v, t)| (nv + v.len(), nt + t.len()))
    }

    pub fn compound_properties(
        &self,
        mass: f32,
        center_of_mass: [f32; 3],
    ) -> Result<CompoundProperties> {
        let Self::Compound { parts } = self else {
            return Err("Expected shape.type compound".into());
        };
        let (group, contact_tolerance) = Hull::compound(parts)?;
        let aggregate = group.properties(mass, center_of_mass)?;
        let (mut vertices, mut triangles) = (0, 0);
        let parts = group
            .members
            .iter()
            .enumerate()
            .map(|(index, h)| {
                // A cylinder or cone part has no indexed buffers.
                let indexed = h.curve.is_none();
                let item = PartProperties {
                    index,
                    first_vertex: vertices,
                    first_triangle: triangles,
                    vertices: if indexed { h.points.len() } else { 0 },
                    triangles: if indexed { h.triangles.len() } else { 0 },
                    volume: h.volume(),
                    centroid: h.centroid().to_array(),
                    mass: f64::from(mass) * (h.volume() / group.volume()),
                };
                vertices += item.vertices;
                triangles += item.triangles;
                item
            })
            .collect();
        Ok(CompoundProperties {
            aggregate,
            parts,
            vertices,
            triangles,
            contact_tolerance,
        })
    }
}

struct Scale {
    min: V,
    max: V,
    resolution: f64,
    depth: f64,
}
impl Scale {
    fn of(h: &Hull) -> Self {
        if let Some(f) = h.curve {
            let (min, max) = f.bounds();
            let magnitude = min.abs().max(max.abs()).max_element();
            let span = (max - min).max_element();
            return Self {
                min,
                max,
                resolution: (f64::from(f32::EPSILON) * (2. * magnitude).max(4. * span)).max(1e-10),
                depth: f.depth(),
            };
        }
        let min = h
            .points
            .iter()
            .copied()
            .fold(V::splat(f64::INFINITY), V::min);
        let max = h
            .points
            .iter()
            .copied()
            .fold(V::splat(f64::NEG_INFINITY), V::max);
        let magnitude = min.abs().max(max.abs()).max_element();
        let span = (max - min).max_element();
        let resolution = (f64::from(f32::EPSILON) * (2. * magnitude).max(4. * span)).max(1e-10);
        let depth = h
            .faces
            .iter()
            .map(|f| (h.points[f.ring[0]] - h.centroid()).dot(f.normal))
            .fold(f64::INFINITY, f64::min);
        Self {
            min,
            max,
            resolution,
            depth,
        }
    }
    fn tolerance(&self, other: &Self) -> f64 {
        // A handful of local f32 ulps, capped by the smaller solid's
        // clearance to a supporting plane. An offset thin piece may not
        // hide a deep overlap by residing far from the body origin.
        self.resolution
            .max(other.resolution)
            .min(1e-4 * self.depth.min(other.depth))
    }
}

impl Hull {
    pub(in crate::physics) fn leaves(&self) -> &[Self] {
        if self.members.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.members
        }
    }
    pub(in crate::physics) fn volume(&self) -> f64 {
        self.integral.volume
    }

    // A surface at a seam is exposed only along directions supported by
    // every solid meeting there. This suppresses the diagonal edge normal
    // on a tessellated floor while preserving the common face normal.
    pub(in crate::physics) fn exposed(&self, part: usize, point: V, outward: V) -> bool {
        self.members[part].neighbors.iter().all(|&(neighbor, tol)| {
            let other = &self.members[neighbor];
            if let Some(f) = other.curve {
                return f.outside(point).0 > tol || f.extent(outward) - outward.dot(point) <= 2. * tol;
            }
            other
                .faces
                .iter()
                .any(|f| f.normal.dot(point - other.points[f.ring[0]]) > tol)
                || !other
                    .points
                    .iter()
                    .any(|&v| outward.dot(v - point) > 2. * tol)
        })
    }
    pub(super) fn compound(parts: &[Shape]) -> Result<(Self, f64)> {
        if !(1..=MAX_PARTS).contains(&parts.len()) {
            return Err(format!("Compound requires 1–{MAX_PARTS} convex, cylinder or cone parts"));
        }
        let (mut nv, mut nt) = (0, 0);
        let mut members = Vec::<Hull>::with_capacity(parts.len());
        let mut scales = Vec::<Scale>::with_capacity(parts.len());
        let mut tolerance = 0f64;
        for (i, shape) in parts.iter().enumerate() {
            let mut h = match shape {
                Shape::Convex {
                    vertices,
                    triangles,
                } => {
                    nv += vertices.len();
                    nt += triangles.len();
                    if nv > MAX_VERTICES || nt > MAX_TRIANGLES {
                        return Err(format!(
                            "Compound requires at most {MAX_VERTICES} vertices and {MAX_TRIANGLES} triangles in total"
                        ));
                    }
                    Hull::new(vertices, triangles)
                }
                Shape::Cylinder { .. } | Shape::Cone { .. } => {
                    curved::check(shape).map(Hull::revolved)
                }
                _ => {
                    return Err(format!(
                        "Compound parts[{i}] must be a convex solid, cylinder or cone. Nesting is unsupported"
                    ));
                }
            }
            .map_err(|e| format!("Compound parts[{i}]: {e}"))?;
            let scale = Scale::of(&h);
            for (j, other) in scales.iter().enumerate() {
                let tol = scale.tolerance(other);
                tolerance = tolerance.max(tol);
                if (scale.max.min(other.max) - scale.min.max(other.min)).min_element() < -tol {
                    continue;
                }
                let overlap = -geometry::part_gap(&members[j], &h);
                if overlap > tol {
                    return Err(format!(
                        "Compound parts[{j}] and parts[{i}] have overlapping interiors by {overlap:.9e} m (tolerance {tol:.9e} m)"
                    ));
                }
                if overlap >= -tol {
                    h.neighbors.push((j, tol));
                    members[j].neighbors.push((i, tol));
                }
            }
            scales.push(scale);
            members.push(h);
        }
        let integral = Integral::combine(&members);
        // This root carries no faces or support points. Collision routines
        // traverse leaves and evaluate their individual closed solids.
        Ok((
            Self {
                points: vec![],
                faces: vec![],
                edges: vec![],
                triangles: vec![],
                integral,
                members,
                neighbors: Vec::new(),
                curve: None,
            },
            tolerance,
        ))
    }
}
