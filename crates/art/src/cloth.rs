//! Metric textile panels shared by the static wardrobe cooker and the cast.
//! The top edge is the pinned selvage. Local +X crosses the panel, -Y
//! follows gravity and -Z is the outer face of a hanging back panel.
use crate::{Mat4, PI, TAU, Vec3, vec3};

#[derive(Debug, Clone, Copy)]
pub struct Pattern {
    pub width: f32,
    pub hem: f32,
    pub length: f32,
    pub wrap: f32,
    pub trail: f32,
    pub pleats: f32,
    pub depth: f32,
}

impl Pattern {
    /// Pleats fan from the collar and drift in phase down the grain. Their
    /// broad central section leaves room for an embroidered design.
    pub fn point(&self, u: f32, v: f32) -> Vec3 {
        let side = u * 2. - 1.;
        let edge = side * side;
        let span = self.width + (self.hem - self.width) * v * (1.27 - 0.27 * v);
        let sweep = self.trail * v * (0.47 + 0.53 * v);
        let fold = side * PI * self.pleats - 0.48 * (side * 4.1 - 1.73 * v).sin() + 0.55 * v;
        let valley = (fold + 0.37 * (fold + 0.7).sin()).cos();
        let bundling = 0.46 + 0.54 * v * (2. - v);
        let ripples = self.depth * bundling * (valley + 0.24 * (fold * 1.66 - v * 4.15).sin());
        let gather = self.wrap * edge * (1. - 0.44 * v);
        let line = self.length * (v + (0.036 - v * 0.112) * edge);
        let scallop = self.depth * v * (0.38 * valley + 0.39 * (side * 4.3 + 0.7).sin());
        let collar = 0.46 * (0.37 * 0.7f32.sin()).cos();
        vec3(
            0.5 * side * span,
            -line + scallop,
            -sweep + gather - ripples + self.depth * collar,
        )
    }
}

/// Differentiate the folded *surface*, independent of its triangulation.
/// The stencil scales with the sampling pitch so unresolved folds average
/// out on coarser levels. UVs are clamped at the four bound edges.
pub fn frame(f: impl Fn(f32, f32) -> Vec3, u: f32, v: f32, du: f32, dv: f32) -> Vec3 {
    let a = f((u + du).min(1.), v) - f((u - du).max(0.), v);
    let b = f(u, (v + dv).min(1.)) - f(u, (v - dv).max(0.));
    a.cross(b).normalize_or(Vec3::NEG_Z)
}

#[derive(Clone, Copy)]
pub struct Drive {
    pub seconds: f32,
    pub seed: f32,
    pub cycle: f32,
    pub speed: f32,
    pub heading: f32,
    pub wind: f32,
    pub bend: f32,
}

/// Secondary poses are functions of *current* presentation inputs. No
/// integrator state can leak through a cut, a reset or a film sample.
impl Drive {
    pub fn panels(self, root: Mat4, saddle: bool) -> [Mat4; 2] {
        let run = (self.speed / 4.6).clamp(0., 1.);
        let wind = self.wind.clamp(0., 2.);
        let phase = self.seed * TAU + self.seconds * 3.87;
        let stride = self.cycle * TAU;
        let (across, along) = (1.17 - self.heading).sin_cos();
        let breeze = wind * (0.69 + 0.31 * (phase * 0.59).sin());
        let (bob, beat) = stride.sin_cos();
        let sway = (across * breeze * 0.066 + run * bob * 0.029)
            + (phase * 0.77).sin() * (wind * 0.029 + run * 0.018);
        std::array::from_fn(|i| {
            let side = i as f32 * 2. - 1.;
            let wave = (phase + 0.93 * side).sin();
            let ripple = (phase * 1.69 + side * 1.37).cos();
            let flap = (wave + 0.49 * ripple) * wind + run * (0.68 * beat + 0.41 * bob * side);
            let (offset, pitch, twist) = if saddle {
                // The girth arrests the middle of the blanket. Free corners
                // lift outward, never through the barrel of the mount.
                let lift = 0.016 * (wind + run + 0.68 * flap).max(0.);
                (
                    vec3(lift * side, 0.65 * lift, -0.36 * lift),
                    0.,
                    0.028 * side * flap,
                )
            } else {
                let lift = (0.048 * flap + 0.041 * breeze * along).clamp(-0.071, 0.12);
                (
                    vec3(sway, 0.29 * lift, -0.31 * lift),
                    self.bend + 0.83 * lift,
                    (0.032 * flap + sway * 0.41).clamp(-0.097, 0.097),
                )
            };
            root * Mat4::from_translation(offset)
                * Mat4::from_rotation_x(pitch)
                * Mat4::from_rotation_y(twist)
        })
    }
}

// A human uses 30 imported joints from index 16. A fitted quadruped
// reserves 4..9 for reins and 12..15 for the four foot contacts.
pub const BACK_DRIVERS: usize = 46;
pub const SIDE_DRIVERS: usize = 10;
pub const BACK: u8 = 15;

/// Match the three-way skin in main.wgsl, including its nonuniform notch
/// around a tied belt. Both wings use one continuous downstream falloff.
pub fn point(m: &[Mat4], bone: u8, position: Vec3, u: f32, v: f32) -> Vec3 {
    let p = m[bone as usize].transform_point3(position);
    let (first, blend, free) = if bone == BACK {
        (BACK_DRIVERS, u, v)
    } else {
        let edge = u * 2. - 1.;
        (
            SIDE_DRIVERS,
            if position.x > 0. { 1. } else { 0. },
            v * v * edge * edge,
        )
    };
    let a = m[first].transform_point3(position);
    let b = m[first + 1].transform_point3(position);
    p.lerp(a.lerp(b, blend), free)
}

/// Interactive presentation-only sphere or capsule collider for cloth and hair strands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClothCollider {
    Sphere { center: Vec3, radius: f32 },
    Capsule { a: Vec3, b: Vec3, radius: f32 },
}

impl ClothCollider {
    /// Return endpoints `(a, b)` and radius (spheres have `a == b`).
    pub fn endpoints_radius(self) -> (Vec3, Vec3, f32) {
        match self {
            Self::Sphere { center, radius } => (center, center, radius.max(1e-4)),
            Self::Capsule { a, b, radius } => (a, b, radius.max(1e-4)),
        }
    }

    /// Transform this collider by a rigid/uniformly-scaled transform matrix.
    pub fn transform(self, m: Mat4) -> Self {
        let scale = m.x_axis.truncate().length().max(
            m.y_axis
                .truncate()
                .length()
                .max(m.z_axis.truncate().length()),
        );
        let s = if scale.is_finite() && scale > 1e-6 {
            scale
        } else {
            1.0
        };
        match self {
            Self::Sphere { center, radius } => Self::Sphere {
                center: m.transform_point3(center),
                radius: radius * s,
            },
            Self::Capsule { a, b, radius } => Self::Capsule {
                a: m.transform_point3(a),
                b: m.transform_point3(b),
                radius: radius * s,
            },
        }
    }

    /// Closest point on the collider spine (sphere center or capsule segment).
    pub fn closest_spine_point(self, p: Vec3) -> (Vec3, f32) {
        match self {
            Self::Sphere { center, radius } => (center, radius.max(1e-4)),
            Self::Capsule { a, b, radius } => {
                let ab = b - a;
                let len_sq = ab.length_squared();
                let t = if len_sq > 1e-12 {
                    ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (a + ab * t, radius.max(1e-4))
            }
        }
    }

    /// If `pos` penetrates the collider (expanded by `margin`), return
    /// `Some((pushed_pos, unit_normal, penetration_depth))`.
    pub fn push_out(self, pos: Vec3, margin: f32) -> Option<(Vec3, Vec3, f32)> {
        let (spine, r) = self.closest_spine_point(pos);
        let target_r = r + margin.max(0.0);
        let delta = pos - spine;
        let dist_sq = delta.length_squared();
        if dist_sq >= target_r * target_r {
            return None;
        }
        let dist = dist_sq.sqrt();
        let normal = if dist > 1e-6 {
            delta / dist
        } else {
            Vec3::NEG_Z
        };
        let depth = target_r - dist;
        Some((spine + normal * target_r, normal, depth))
    }
}

/// Interactive presentation XPBD cloth parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothParams {
    pub gravity: Vec3,
    pub wind: Vec3,
    pub drag_coeff: f32,
    pub lift_coeff: f32,
    pub damping: f32,
    pub stretch_compliance: f32,
    pub shear_compliance: f32,
    pub bend_compliance: f32,
    pub friction: f32,
    pub thickness: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Optional tensile strain limit (`length / rest_length`). When exceeded,
    /// the edge tears cleanly without NaNs or exploding vertices.
    pub max_stretch_ratio: Option<f32>,
}

impl Default for ClothParams {
    fn default() -> Self {
        Self {
            gravity: vec3(0.0, -9.81, 0.0),
            wind: Vec3::ZERO,
            drag_coeff: 0.45,
            lift_coeff: 0.12,
            damping: 1.8,
            stretch_compliance: 1.0e-5,
            shear_compliance: 8.0e-5,
            bend_compliance: 2.5e-3,
            friction: 0.35,
            thickness: 0.004,
            substeps: 4,
            iterations: 4,
            max_stretch_ratio: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DistanceConstraint {
    pub a: u32,
    pub b: u32,
    pub rest_length: f32,
    pub compliance: f32,
    pub is_shear: bool,
    pub torn: bool,
}

/// Isometric dihedral bending constraint across two triangles `(p0, p1, p2)`
/// and `(p0, p1, p3)` sharing edge `(p0, p1)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DihedralBendConstraint {
    pub p0: u32,
    pub p1: u32,
    pub p2: u32,
    pub p3: u32,
    pub rest_angle: f32,
    pub compliance: f32,
    pub active: bool,
}

/// Contiguous slice of graph-colored constraints sharing no common vertices,
/// allowing race-free parallel GPU XPBD execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstraintBatch {
    pub start: usize,
    pub count: usize,
}

/// Signed dihedral angle in `[0, PI]` between two triangles sharing `(p0, p1)`.
pub fn dihedral_angle(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3) -> f32 {
    let e = p1 - p0;
    let n1 = e.cross(p2 - p0).normalize_or(Vec3::Y);
    let n2 = (p3 - p0).cross(e).normalize_or(Vec3::Y);
    n1.dot(n2).clamp(-1.0, 1.0).acos()
}

/// Prebuilt cloth mesh topology with graph-colored XPBD stretch & dihedral bend batches.
#[derive(Debug, Clone)]
pub struct ClothTopology {
    pub positions: Vec<Vec3>,
    pub inv_masses: Vec<f32>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    pub distance_constraints: Vec<DistanceConstraint>,
    pub distance_batches: Vec<ConstraintBatch>,
    pub bend_constraints: Vec<DihedralBendConstraint>,
    pub bend_batches: Vec<ConstraintBatch>,
}

fn color_batches<T: Copy>(
    items: Vec<T>,
    vertex_count: usize,
    vertices_of: impl Fn(&T) -> [u32; 4],
    arity: usize,
) -> (Vec<T>, Vec<ConstraintBatch>) {
    if items.is_empty() {
        return (items, Vec::new());
    }
    let mut color_groups: Vec<Vec<T>> = Vec::new();
    let mut used_in_color: Vec<Vec<u32>> = Vec::new();
    let mut stamp = 0u32;
    for item in items {
        stamp = stamp.wrapping_add(1);
        let verts = vertices_of(&item);
        let mut placed = false;
        for (c_idx, used) in used_in_color.iter_mut().enumerate() {
            let conflict = (0..arity).any(|k| {
                let v = verts[k] as usize;
                v < vertex_count && used[v] == 1
            });
            if !conflict {
                for &v in verts.iter().take(arity) {
                    if (v as usize) < vertex_count {
                        used[v as usize] = 1;
                    }
                }
                color_groups[c_idx].push(item);
                placed = true;
                break;
            }
        }
        if !placed {
            let mut used = vec![0u32; vertex_count];
            for &v in verts.iter().take(arity) {
                if (v as usize) < vertex_count {
                    used[v as usize] = 1;
                }
            }
            used_in_color.push(used);
            color_groups.push(vec![item]);
        }
        let _ = stamp;
    }
    let mut ordered = Vec::new();
    let mut batches = Vec::with_capacity(color_groups.len());
    for group in color_groups {
        let start = ordered.len();
        let count = group.len();
        ordered.extend(group);
        batches.push(ConstraintBatch { start, count });
    }
    (ordered, batches)
}

impl ClothTopology {
    /// Build a rectangular pleated cloth panel with the entire top row (`y == 0`) pinned.
    pub fn from_pattern(pattern: Pattern, cols: usize, rows: usize, params: &ClothParams) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        let w = cols + 1;
        let mut positions = Vec::with_capacity(w * (rows + 1));
        let mut uvs = Vec::with_capacity(w * (rows + 1));
        let mut pinned = Vec::with_capacity(w * (rows + 1));
        let mut triangles = Vec::with_capacity(cols * rows * 2);
        for y in 0..=rows {
            for x in 0..=cols {
                let u = x as f32 / cols as f32;
                let v = y as f32 / rows as f32;
                positions.push(pattern.point(u, v));
                uvs.push([u, v]);
                pinned.push(y == 0);
                if x > 0 && y > 0 {
                    let i = (y * w + x) as u32;
                    let s = w as u32;
                    if (x + y) % 2 == 0 {
                        triangles.push([i - s - 1, i - s, i]);
                        triangles.push([i - s - 1, i, i - 1]);
                    } else {
                        triangles.push([i - s - 1, i - s, i - 1]);
                        triangles.push([i - s, i, i - 1]);
                    }
                }
            }
        }
        let mut topo = Self::from_mesh(positions, triangles, &pinned, params);
        topo.uvs = uvs;
        topo
    }

    /// Build graph-colored distance + dihedral bending topology from any indexed triangle mesh.
    pub fn from_mesh(
        positions: Vec<Vec3>,
        triangles: Vec<[u32; 3]>,
        pinned: &[bool],
        params: &ClothParams,
    ) -> Self {
        let n = positions.len();
        let mut masses = vec![0.0f32; n];
        // Map unordered edge (lo, hi) -> list of opposite vertices (for dihedral bending).
        let mut edge_wings: std::collections::BTreeMap<(u32, u32), Vec<u32>> =
            std::collections::BTreeMap::new();
        for &[i0, i1, i2] in &triangles {
            if (i0 as usize) >= n || (i1 as usize) >= n || (i2 as usize) >= n {
                continue;
            }
            let area = (positions[i1 as usize] - positions[i0 as usize])
                .cross(positions[i2 as usize] - positions[i0 as usize])
                .length()
                * 0.5;
            let tri_mass = (area * 0.25).max(1e-4); // ~0.25 kg/m² areal density
            masses[i0 as usize] += tri_mass / 3.0;
            masses[i1 as usize] += tri_mass / 3.0;
            masses[i2 as usize] += tri_mass / 3.0;
            for (u, v, opp) in [(i0, i1, i2), (i1, i2, i0), (i2, i0, i1)] {
                let key = if u < v { (u, v) } else { (v, u) };
                edge_wings.entry(key).or_default().push(opp);
            }
        }
        let inv_masses: Vec<f32> = (0..n)
            .map(|i| {
                if pinned.get(i).copied().unwrap_or(false) {
                    0.0
                } else {
                    1.0 / masses[i].max(1e-3)
                }
            })
            .collect();

        let mut raw_dist = Vec::with_capacity(edge_wings.len());
        let mut raw_bend = Vec::new();
        for (&(a, b), wings) in &edge_wings {
            if inv_masses[a as usize] == 0.0 && inv_masses[b as usize] == 0.0 {
                continue;
            }
            let rest = positions[a as usize].distance(positions[b as usize]);
            if rest > 1e-6 {
                raw_dist.push(DistanceConstraint {
                    a,
                    b,
                    rest_length: rest,
                    compliance: params.stretch_compliance.max(0.0),
                    is_shear: false,
                    torn: false,
                });
            }
            if wings.len() == 2 {
                let p2 = wings[0];
                let p3 = wings[1];
                if p2 != p3 {
                    let rest_angle = dihedral_angle(
                        positions[a as usize],
                        positions[b as usize],
                        positions[p2 as usize],
                        positions[p3 as usize],
                    );
                    raw_bend.push(DihedralBendConstraint {
                        p0: a,
                        p1: b,
                        p2,
                        p3,
                        rest_angle,
                        compliance: params.bend_compliance.max(0.0),
                        active: true,
                    });
                }
            }
        }
        let (distance_constraints, distance_batches) =
            color_batches(raw_dist, n, |c| [c.a, c.b, 0, 0], 2);
        let (bend_constraints, bend_batches) =
            color_batches(raw_bend, n, |c| [c.p0, c.p1, c.p2, c.p3], 4);
        Self {
            positions,
            inv_masses,
            uvs: vec![[0.0, 0.0]; n],
            triangles,
            distance_constraints,
            distance_batches,
            bend_constraints,
            bend_batches,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_and_belt_remain_in_material_coordinates() {
        let root = Mat4::from_rotation_y(0.71) * Mat4::from_translation(vec3(0.1, 1.5, -1.));
        let p = vec3(-0.2, -0.91, -0.32);
        let rest = root.transform_point3(p);
        let mut peak = [0.0f32; 2];
        for frame in 0..480 {
            let seconds = frame as f32 / 60.;
            let driver = Drive {
                seconds,
                seed: 0.8,
                cycle: (seconds * 2.1).fract(),
                speed: 6.,
                heading: seconds,
                wind: 2.,
                bend: 0.,
            };
            for (i, (bone, first)) in [(BACK, BACK_DRIVERS), (0, SIDE_DRIVERS)]
                .into_iter()
                .enumerate()
            {
                let mut m = [root; 48];
                let sample = driver.panels(root, i == 1);
                assert_eq!(sample, driver.panels(root, i == 1));
                m[first..first + 2].copy_from_slice(&sample);
                assert_eq!(point(&m, bone, p, 0.21, 0.), rest);
                if i == 1 {
                    assert_eq!(point(&m, bone, p, 0.5, 1.), rest);
                }
                let hem = point(&m, bone, p, 0., 1.);
                peak[i] = peak[i].max(hem.distance(rest));
            }
        }
        assert!(peak[0] > 0.05 && peak[0] < 0.33);
        assert!(peak[1] > 0.01 && peak[1] < 0.16);
    }

    #[test]
    fn cloth_topology_batches_are_vertex_disjoint_and_colliders_push_out() {
        let pat = Pattern {
            width: 0.6,
            hem: 0.8,
            length: 1.0,
            wrap: 0.02,
            trail: 0.1,
            pleats: 2.0,
            depth: 0.015,
        };
        let params = ClothParams::default();
        let topo = ClothTopology::from_pattern(pat, 6, 5, &params);
        assert_eq!(topo.positions.len(), 7 * 6);
        assert_eq!(topo.inv_masses[..7], [0.0; 7]);
        assert!(topo.inv_masses[7..].iter().all(|&w| w > 0.0));
        assert!(!topo.distance_constraints.is_empty());
        assert!(!topo.bend_constraints.is_empty());

        // Every distance batch must have strictly vertex-disjoint edges (race-free GPU dispatch).
        for batch in &topo.distance_batches {
            let mut seen = std::collections::BTreeSet::new();
            for c in &topo.distance_constraints[batch.start..batch.start + batch.count] {
                assert!(seen.insert(c.a), "vertex {} collided in distance batch", c.a);
                assert!(seen.insert(c.b), "vertex {} collided in distance batch", c.b);
            }
        }
        for batch in &topo.bend_batches {
            let mut seen = std::collections::BTreeSet::new();
            for c in &topo.bend_constraints[batch.start..batch.start + batch.count] {
                for v in [c.p0, c.p1, c.p2, c.p3] {
                    assert!(seen.insert(v), "vertex {v} collided in bend batch");
                }
            }
        }

        // Sphere & capsule push-out preserve exact surface clearance.
        let sphere = ClothCollider::Sphere {
            center: vec3(0.0, 1.0, 0.0),
            radius: 0.25,
        };
        let (pushed, n, depth) = sphere.push_out(vec3(0.1, 1.0, 0.0), 0.01).unwrap();
        assert!((n - Vec3::X).length() < 1e-5);
        assert!((depth - 0.16).abs() < 1e-5);
        assert!((pushed.distance(vec3(0.0, 1.0, 0.0)) - 0.26).abs() < 1e-5);
        assert!(sphere.push_out(vec3(0.5, 1.0, 0.0), 0.01).is_none());

        let cap = ClothCollider::Capsule {
            a: vec3(0.0, 0.0, 0.0),
            b: vec3(0.0, 1.0, 0.0),
            radius: 0.2,
        };
        let (cp, cn, cd) = cap.push_out(vec3(0.05, 0.5, 0.0), 0.0).unwrap();
        assert!((cn - Vec3::X).length() < 1e-5);
        assert!((cd - 0.15).abs() < 1e-5);
        assert!((cp - vec3(0.2, 0.5, 0.0)).length() < 1e-5);
    }
}
