//! Indexed metre-space triangles. UVs and normals have one value per
//! position. Splitting a position creates a seam without changing topology.
use super::*;
use world::{Shape, Transform};

pub const MAX_VERTICES: usize = 4_194_304;
pub const MAX_INDICES: usize = 12_582_912;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}
impl Bounds {
    pub fn measure(points: &[[f32; 3]]) -> Result<Self> {
        if points.is_empty() || points.iter().any(|&p| !checked_point(p)) {
            return Err("Expected points within ±4096 m".into());
        }
        let mut lo = Vec3::splat(f32::INFINITY);
        let mut hi = Vec3::splat(f32::NEG_INFINITY);
        for &p in points {
            lo = lo.min(Vec3::from_array(p));
            hi = hi.max(Vec3::from_array(p));
        }
        Ok(Self {
            min: lo.to_array(),
            max: hi.to_array(),
        })
    }
    pub fn center(self) -> [f32; 3] {
        xyz((vector(self.min) + vector(self.max)) * 0.5)
    }
    pub fn xz(self) -> [f32; 4] {
        [self.min[0], self.min[2], self.max[0], self.max[2]]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    #[serde(default)]
    pub indices: Vec<u32>,
    #[serde(default)]
    pub normals: Vec<[f32; 3]>,
    #[serde(default)]
    pub uv: Vec<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshInfo {
    pub bounds: Bounds,
    pub vertices: usize,
    pub triangles: usize,
    pub area: f64,
    /// Integral of oriented tetrahedra. Represents physical volume only
    /// for a consistently wound watertight surface.
    pub signed_volume: f64,
    pub bytes: usize,
}

impl Mesh {
    pub fn info(&self) -> Result<MeshInfo> {
        let vertices = self.positions.len();
        let n = self.indices.len();
        if !(3..=MAX_VERTICES).contains(&vertices)
            || !(3..=MAX_INDICES).contains(&n)
            || !n.is_multiple_of(3)
            || self.indices.iter().any(|&i| i as usize >= vertices)
        {
            return Err(format!(
                "Expected 3–{MAX_VERTICES} vertices and 1–{} indexed triangles",
                MAX_INDICES / 3
            ));
        }
        let bounds = Bounds::measure(&self.positions)?;
        if (!self.uv.is_empty() && self.uv.len() != vertices)
            || self
                .uv
                .iter()
                .flatten()
                .any(|v| v.abs() > 1024. || !v.is_finite())
        {
            return Err(
                "Expected one UV per vertex within ±1024. Increase texture repeat distance".into(),
            );
        }
        if (!self.normals.is_empty() && self.normals.len() != vertices)
            || self
                .normals
                .iter()
                .any(|&v| !(1e-12..=1e12).contains(&vector(v).length_squared()))
        {
            return Err("Expected one finite nonzero normal per vertex".into());
        }
        let origin = vector(bounds.center());
        let mut area = 0.;
        let mut signed_volume = 0.;
        for (i, tri) in self.indices.as_chunks::<3>().0.iter().enumerate() {
            let [a, b, c] = [0, 1, 2].map(|j| vector(self.positions[tri[j] as usize]) - origin);
            let cross = (b - a).cross(c - a);
            if cross.length_squared() < 1e-24 {
                return Err(format!("Degenerate triangle {i}"));
            }
            area += cross.length() * 0.5;
            signed_volume += a.dot(b.cross(c)) / 6.;
        }
        Ok(MeshInfo {
            bounds,
            vertices,
            triangles: n / 3,
            area,
            signed_volume,
            bytes: 12 * (vertices + self.normals.len()) + 8 * self.uv.len() + 4 * n,
        })
    }

    /// Fill sequential indices, area-weighted normals and planar UVs when
    /// omitted. Authored UVs and split normal seams remain intact.
    pub fn build(mut self) -> Result<Self> {
        let n = self.positions.len();
        if self.indices.is_empty() && n <= MAX_VERTICES {
            self.indices = (0..n as u32).collect();
        }
        let info = self.info()?;
        if self.normals.is_empty() {
            let mut normals = vec![DVec3::ZERO; n];
            let mut fallback = vec![DVec3::ZERO; n];
            for tri in self.indices.as_chunks::<3>().0 {
                let [a, b, c] = [0, 1, 2].map(|i| vector(self.positions[tri[i] as usize]));
                let normal = (b - a).cross(c - a);
                for &idx in tri {
                    normals[idx as usize] += normal;
                    fallback[idx as usize] = normal;
                }
            }
            self.normals = normals
                .into_iter()
                .zip(fallback)
                .enumerate()
                .map(|(i, (v, f))| {
                    v.try_normalize()
                        .or_else(|| f.try_normalize())
                        .map(xyz)
                        .ok_or_else(|| format!("Unreferenced vertex {i}"))
                })
                .collect::<Result<Vec<_>>>()?;
        } else {
            for v in &mut self.normals {
                *v = xyz(vector(*v).normalize())
            }
        }
        if self.uv.is_empty() {
            let lo = vector(info.bounds.min);
            let span = vector(info.bounds.max) - lo;
            let mut axes = [0, 1, 2];
            axes.sort_by(|&a, &b| span[b].total_cmp(&span[a]));
            self.uv = self
                .positions
                .iter()
                .map(|&p| {
                    let d = vector(p) - lo;
                    [axes[0], axes[1]].map(|a| canonical((d[a] / span[a].max(1e-12)) as f32))
                })
                .collect()
        }
        Ok(self)
    }

    /// Negative scale mirrors geometry and reverses winding. The normal
    /// transform is inverse-transpose even when scale is nonuniform.
    pub fn transformed(mut self, transform: &Transform) -> Result<Self> {
        self.info()?;
        let t = vector(transform.translation);
        let s = vector(transform.scale);
        let q = DQuat::from_array(transform.rotation.map(f64::from));
        if !checked_point(transform.translation)
            || !s.is_finite()
            || s.abs().min_element() < 1e-5
            || s.abs().max_element() > 4096.
            || !(0.999..=1.001).contains(&q.length_squared())
        {
            return Err(
                "Expected a finite mesh transform with nonzero scale and unit XYZW rotation".into(),
            );
        }
        let q = q.normalize();
        for p in &mut self.positions {
            *p = xyz(t + q * (s * vector(*p)))
        }
        for n in &mut self.normals {
            *n = xyz(q * (vector(*n) / s).normalize())
        }
        if s.x * s.y * s.z < 0. {
            for tri in self.indices.as_chunks_mut::<3>().0 {
                tri.swap(1, 2)
            }
        }
        self.info()?;
        Ok(self)
    }

    /// Static collision geometry with the same vertices as the visual mesh.
    /// The returned coordinates are relative to the specified world anchor.
    pub fn collider(&self, anchor: [f32; 3]) -> Result<Shape> {
        let info = self.info()?;
        use world::physics::{MAX_MESH_TRIANGLES, MAX_MESH_VERTICES};
        if info.vertices > MAX_MESH_VERTICES || info.triangles > MAX_MESH_TRIANGLES {
            return Err("Collision mesh exceeds 65,536 vertices or 131,072 triangles. Select a coarser collision LOD or a fitted shape".into());
        }
        let shape = Shape::Mesh {
            vertices: self
                .positions
                .iter()
                .map(|&p| xyz(vector(p) - vector(anchor)))
                .collect(),
            triangles: self
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|tri| [0, 1, 2].map(|i| tri[i] as u16))
                .collect(),
        };
        shape.validate()?;
        Ok(shape)
    }

    pub(super) fn smooth_seam(&mut self, a: usize, b: usize) {
        let sum = vector(self.normals[a]) + vector(self.normals[b]);
        if let Some(n) = sum.try_normalize() {
            self.normals[a] = xyz(n);
            self.normals[b] = xyz(n);
        }
    }
}
