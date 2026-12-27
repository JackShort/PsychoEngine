//! A flat bounding volume hierarchy over the triangles of one mesh, in the
//! mesh's local frame. Every node covers one contiguous run of a single
//! triangle order, and a walk visits leaves in that order, so a cast picks
//! the same winner among equal hits however many nodes it skips. The build
//! splits at the median along the widest axis, with ties broken by index,
//! so it is the same on every platform. The largest accepted mesh has 15
//! levels, so the walk needs no allocation.
use super::super::geometry::Bounds;
use super::super::*;
use std::sync::Arc;
use std::f64::consts::FRAC_PI_2;

/// Triangles per leaf.
const LEAF: usize = 8;
/// Solids per leaf of the tree over a body of many. Each has a box of its own below that.
const FEW: usize = 2;
/// A walk holds at most one entry per level plus one. There are at most 15 levels.
const STACK: usize = 32;
const EDGE_EPS: f64 = 1.0e-10;
/// Angular tolerance (radians, ~0.057 deg) for treating adjacent triangles as coplanar.
const FLAT_TOL: f64 = 1.0e-3;
/// Cosine threshold matching `FLAT_TOL` for vertex coplanarity tests.
const COS_FLAT_TOL: f64 = 0.999_999_5;

/// Precomputed dihedral bounds for one directed edge of a triangle in the
/// 2D plane `(u_1, n_t)` perpendicular to the edge, where the triangle itself
/// lies along `-u_1` (angle `±π`) and its face normal `+n_t` is at `+π/2`.
///
/// - `upper`: maximum neighbor angle `θ ∈ (-π, π)` bounding the `+n_t` sector `(upper, π)`.
/// - `lower`: minimum neighbor angle `θ ∈ (-π, π)` bounding the `-n_t` sector `(-π, lower)`.
/// - `NaN` in `upper` marks an open boundary edge (0 valid neighbors).
#[derive(Clone, Copy, Debug)]
struct EdgeData {
    upper: f64,
    lower: f64,
}

impl EdgeData {
    const BOUNDARY: Self = Self {
        upper: f64::NAN,
        lower: f64::NAN,
    };
    #[inline]
    fn has_neighbor(self) -> bool {
        !self.upper.is_nan()
    }
}

#[derive(Clone, Copy, Debug)]
enum EdgeFilter {
    /// Open boundary edge: completely unconstrained.
    Boundary,
    /// Flat or concave internal edge on the active side; only `face_n` is valid.
    FlatOrConcave { face_n: V, valid: bool },
    /// Convex internal edge whose Voronoi cone already contains the candidate normal.
    ConvexValid,
    /// Convex internal edge whose Voronoi cone clamped the candidate normal.
    ConvexClamped(V),
}

#[derive(Debug)]
pub(in crate::physics) struct MeshTree {
    nodes: Vec<Node>,
    /// Triangle indices in leaf order.
    order: Vec<u32>,
    /// Unit face normal per triangle in mesh local space.
    tri_normals: Vec<V>,
    /// Precomputed edge dihedral metadata per triangle (`[edge0, edge1, edge2]`).
    tri_edges: Vec<[EdgeData; 3]>,
    /// Canonical welded vertex ID per original vertex index (welds exact and
    /// sub-10 µm UV-seam / hard-normal split vertices deterministically).
    canon: Vec<u32>,
    /// Unit plane normal for closed interior flat canonical vertices, or
    /// `V::ZERO` for boundary / crease / corner / non-flat vertices.
    vertex_flat: Vec<V>,
    /// Greatest distance of a vertex from the local origin. A turning
    /// kinematic mesh moves no point further than its spin times this.
    pub radius: f64,
    /// Where the mesh consists of solids, `order` names these, and all about triangles is theirs.
    solids: Vec<Placed>,
}

/// A solid of a mesh, and the numbers of its first vertex and triangle there.
#[derive(Debug)]
struct Placed {
    solid: Arc<Solid>,
    vertex: u16,
    triangle: u32,
}

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Bounds,
    /// A leaf holds order[first..first + count]. A branch has no count. Its
    /// first child follows it and its second child is at `first`.
    first: u32,
    count: u32,
}

fn quantize_vertex(v: [f32; 3]) -> [i64; 3] {
    v.map(|c| (f64::from(c) * 1.0e5).round() as i64)
}

fn build_adjacency(
    vertices: &[[f32; 3]],
    triangles: &[[u16; 3]],
) -> (Vec<V>, Vec<[EdgeData; 3]>, Vec<u32>, Vec<V>) {
    // 1. Deterministically weld coincident vertices (handles UV-seam / hard-normal splits).
    let mut keyed: Vec<([i64; 3], u32)> = vertices
        .iter()
        .enumerate()
        .map(|(i, &v)| (quantize_vertex(v), i as u32))
        .collect();
    keyed.sort_unstable();
    let mut canon = vec![0u32; vertices.len()];
    let mut num_canon = 0usize;
    if !keyed.is_empty() {
        let mut prev_key = keyed[0].0;
        let mut cur_id = 0u32;
        canon[keyed[0].1 as usize] = 0;
        num_canon = 1;
        for &(key, orig) in &keyed[1..] {
            if key != prev_key {
                prev_key = key;
                cur_id += 1;
                num_canon += 1;
            }
            canon[orig as usize] = cur_id;
        }
    }

    // 2. Unit face normals per triangle.
    let tri_normals: Vec<V> = triangles
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|k| vec(vertices[usize::from(k)]));
            (b - a).cross(c - a).normalize_or_zero()
        })
        .collect();

    // 3. Build sorted half-edge list keyed by canonical undirected vertex pair.
    #[derive(Clone, Copy)]
    struct HalfEdge {
        key: (u32, u32),
        tri: u32,
        edge: u8,
        opp_vertex: u16,
    }
    let mut half_edges = Vec::with_capacity(triangles.len() * 3);
    for (t_idx, &tri) in triangles.iter().enumerate() {
        for e in 0..3 {
            let va = tri[e];
            let vb = tri[(e + 1) % 3];
            let vc = tri[(e + 2) % 3];
            let ca = canon[usize::from(va)];
            let cb = canon[usize::from(vb)];
            if ca == cb {
                continue;
            }
            half_edges.push(HalfEdge {
                key: (ca.min(cb), ca.max(cb)),
                tri: t_idx as u32,
                edge: e as u8,
                opp_vertex: vc,
            });
        }
    }
    half_edges.sort_unstable_by_key(|h| (h.key, h.tri, h.edge));

    // 4. Compute per-edge dihedral angles (upper_theta, lower_theta) and mark boundary vertices.
    let mut tri_edges = vec![[EdgeData::BOUNDARY; 3]; triangles.len()];
    let mut boundary_vertex = vec![false; num_canon];
    let mut start = 0;
    while start < half_edges.len() {
        let key = half_edges[start].key;
        let mut end = start + 1;
        while end < half_edges.len() && half_edges[end].key == key {
            end += 1;
        }
        let run = &half_edges[start..end];
        if run.len() == 1 {
            boundary_vertex[key.0 as usize] = true;
            boundary_vertex[key.1 as usize] = true;
        } else {
            let mut any_boundary = false;
            for i in 0..run.len() {
                let h = run[i];
                let t = h.tri as usize;
                let e = usize::from(h.edge);
                let n_t = tri_normals[t];
                if n_t == V::ZERO {
                    continue;
                }
                let tri = triangles[t];
                let p_a = vec(vertices[usize::from(tri[e])]);
                let p_b = vec(vertices[usize::from(tri[(e + 1) % 3])]);
                let e_vec = p_b - p_a;
                let e_len = e_vec.length();
                if e_len <= EDGE_EPS {
                    continue;
                }
                let e_hat = e_vec / e_len;
                let u_1 = e_hat.cross(n_t).normalize_or_zero();
                if u_1 == V::ZERO {
                    continue;
                }
                let mut upper = f64::NEG_INFINITY;
                let mut lower = f64::INFINITY;
                for (j, other) in run.iter().enumerate() {
                    if j == i || other.tri == h.tri {
                        continue;
                    }
                    let p_c2 = vec(vertices[usize::from(other.opp_vertex)]);
                    let d = p_c2 - p_a;
                    let w2 = d - e_hat * d.dot(e_hat);
                    let w2_len = w2.length();
                    if w2_len <= 1.0e-9 * e_len {
                        continue;
                    }
                    let inward_2 = w2 / w2_len;
                    let x2 = inward_2.dot(u_1);
                    let y2 = inward_2.dot(n_t);
                    // Ignore folded-back duplicate triangles (0-thickness double-sided cards).
                    if x2 < -1.0 + 1.0e-4 && y2.abs() < 1.5e-2 {
                        continue;
                    }
                    let theta = angle(y2, x2);
                    upper = upper.max(theta);
                    lower = lower.min(theta);
                }
                if upper.is_finite() {
                    tri_edges[t][e] = EdgeData { upper, lower };
                } else {
                    any_boundary = true;
                }
            }
            if any_boundary {
                boundary_vertex[key.0 as usize] = true;
                boundary_vertex[key.1 as usize] = true;
            }
        }
        start = end;
    }

    // 5. Identify closed interior flat canonical vertices (all incident triangles coplanar,
    //    no incident boundary edges).
    let mut vertex_flat = vec![V::ZERO; num_canon];
    let mut is_flat = vec![true; num_canon];
    for cv in 0..num_canon {
        if boundary_vertex[cv] {
            is_flat[cv] = false;
        }
    }
    for (t_idx, &tri) in triangles.iter().enumerate() {
        let n_t = tri_normals[t_idx];
        for v_orig in tri {
            let cv = canon[usize::from(v_orig)] as usize;
            if !is_flat[cv] {
                continue;
            }
            if n_t == V::ZERO {
                is_flat[cv] = false;
                vertex_flat[cv] = V::ZERO;
                continue;
            }
            if vertex_flat[cv] == V::ZERO {
                vertex_flat[cv] = n_t;
            } else if vertex_flat[cv].dot(n_t).abs() < COS_FLAT_TOL {
                is_flat[cv] = false;
                vertex_flat[cv] = V::ZERO;
            }
        }
    }

    (tri_normals, tri_edges, canon, vertex_flat)
}

/// The angle of a direction. The standard library's functions of angles round
/// differently in the browser and on each system, but those of `glam` do not.
fn angle(y: f64, x: f64) -> f64 {
    glam::DVec2::new(x, y).to_angle()
}

fn filter_single_edge(
    edge: EdgeData,
    p_a: V,
    p_b: V,
    n_t: V,
    q_ref: V,
    n_local: V,
    ref_local: V,
) -> (EdgeFilter, V, V) {
    let e_hat = (p_b - p_a).normalize_or_zero();
    let u_1 = e_hat.cross(n_t).normalize_or_zero();
    if !edge.has_neighbor() || e_hat == V::ZERO || u_1 == V::ZERO {
        return (EdgeFilter::Boundary, e_hat, u_1);
    }

    let upper = edge.upper;
    let lower = edge.lower;

    let ref_dir = ref_local - q_ref;
    let rx = ref_dir.dot(u_1);
    let ry = ref_dir.dot(n_t);
    let nx = n_local.dot(u_1);
    let ny = n_local.dot(n_t);

    let has_ref = rx * rx + ry * ry > 1.0e-12;
    let has_n = nx * nx + ny * ny > 1.0e-12;
    let alpha_ref = if has_ref { angle(ry, rx) } else { 0.0 };
    let alpha_n = if has_n { angle(ny, nx) } else { 0.0 };

    // Identify whether the collider sits in the Upper Sector `(upper, +π)`
    // (`+n_t` side) or Lower Sector `(-π, lower)` (`-n_t` side).
    let is_upper = if has_ref && alpha_ref > upper + 1.0e-6 {
        true
    } else if has_ref && alpha_ref < lower - 1.0e-6 {
        false
    } else if has_n && alpha_n > upper + 1.0e-6 {
        true
    } else if has_n && alpha_n < lower - 1.0e-6 {
        false
    } else if ry.abs() > 1.0e-12 {
        ry >= 0.0
    } else {
        ny >= 0.0
    };

    if is_upper {
        if upper >= -FLAT_TOL {
            let valid = n_local.dot(n_t) > 1.0 - 1.0e-9;
            return (EdgeFilter::FlatOrConcave { face_n: n_t, valid }, e_hat, u_1);
        }
        // Convex edge on the `+n_t` side: valid cone is `[upper + π/2, +π/2]`.
        let cone_lo = upper + FRAC_PI_2;
        let cone_hi = FRAC_PI_2;
        if has_n && alpha_n >= cone_lo - 1.0e-5 && alpha_n <= cone_hi + 1.0e-5 {
            return (EdgeFilter::ConvexValid, e_hat, u_1);
        }
        let (cos, sin) = glam::DVec2::from_angle(upper).into();
        let neighbor_n = (-sin * u_1 + cos * n_t).normalize();
        let clamped = if has_n {
            let n_2d = (u_1 * nx + n_t * ny).normalize();
            if n_2d.dot(neighbor_n) > n_2d.dot(n_t) {
                neighbor_n
            } else {
                n_t
            }
        } else {
            n_t
        };
        (EdgeFilter::ConvexClamped(clamped), e_hat, u_1)
    } else {
        let face_n = -n_t;
        if lower <= FLAT_TOL {
            let valid = n_local.dot(face_n) > 1.0 - 1.0e-9;
            return (EdgeFilter::FlatOrConcave { face_n, valid }, e_hat, u_1);
        }
        // Convex edge on the `-n_t` side: valid cone is `[-π/2, lower - π/2]`.
        let cone_lo = -FRAC_PI_2;
        let cone_hi = lower - FRAC_PI_2;
        if has_n && alpha_n >= cone_lo - 1.0e-5 && alpha_n <= cone_hi + 1.0e-5 {
            return (EdgeFilter::ConvexValid, e_hat, u_1);
        }
        let (cos, sin) = glam::DVec2::from_angle(lower).into();
        let neighbor_n = (sin * u_1 - cos * n_t).normalize();
        let clamped = if has_n {
            let n_2d = (u_1 * nx + n_t * ny).normalize();
            if n_2d.dot(neighbor_n) > n_2d.dot(face_n) {
                neighbor_n
            } else {
                face_n
            }
        } else {
            face_n
        };
        (EdgeFilter::ConvexClamped(clamped), e_hat, u_1)
    }
}

impl MeshTree {
    pub fn new(vertices: &[[f32; 3]], triangles: &[[u16; 3]]) -> Self {
        let (tri_normals, tri_edges, canon, vertex_flat) = build_adjacency(vertices, triangles);
        let mut items = triangles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let [a, b, c] = t.map(|k| vec(vertices[usize::from(k)]));
                let bounds = Bounds {
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                };
                (i, bounds)
            })
            .collect::<Vec<_>>();
        let radius = vertices
            .iter()
            .map(|&v| vec(v).length_squared())
            .fold(0., f64::max)
            .sqrt();
        let mut tree = Self {
            nodes: Vec::with_capacity(2 * items.len().div_ceil(LEAF)),
            order: Vec::with_capacity(items.len()),
            tri_normals,
            tri_edges,
            canon,
            vertex_flat,
            radius,
            solids: vec![],
        };
        tree.build(&mut items, LEAF);
        tree
    }
    /// A tree over the trees of solids whose vertices and triangles follow each other.
    pub fn of(solids: Vec<Arc<Solid>>) -> Self {
        let (mut vertex, mut triangle) = (0, 0);
        let mut items = solids.iter().map(|s| s.tree.bounds()).enumerate().collect::<Vec<_>>();
        let mut tree = Self {
            nodes: Vec::with_capacity(2 * items.len().div_ceil(FEW)),
            order: Vec::with_capacity(items.len()),
            tri_normals: vec![],
            tri_edges: vec![],
            canon: vec![],
            vertex_flat: vec![],
            radius: solids.iter().map(|s| s.tree.radius).fold(0., f64::max),
            solids: solids
                .into_iter()
                .map(|solid| {
                    let at = Placed { vertex: vertex as u16, triangle, solid };
                    vertex += at.solid.vertices.len();
                    triangle += at.solid.triangles.len() as u32;
                    at
                })
                .collect(),
        };
        tree.build(&mut items, FEW);
        tree
    }

    /// Filter a local-space contact normal on triangle `tri` against precomputed
    /// internal-edge and interior-vertex Voronoi normal cones.
    ///
    /// - `n_local`: unit contact normal in mesh local space pointing outward from
    ///   the mesh toward the other collider.
    /// - `ref_local`: reference point on the other collider in mesh local space
    ///   (closest spine point for sphere/capsule, centroid for box/hull/curved).
    ///
    /// Returns `Some(clamped)` if `n_local` lies outside the valid Voronoi cone,
    /// or `None` if `n_local` is already valid and should remain unchanged.
    pub(in crate::physics) fn filter_normal(
        &self,
        tri: usize,
        tri_verts: [u16; 3],
        tri_local: [V; 3],
        q_local: V,
        n_local: V,
        ref_local: V,
    ) -> Option<V> {
        if !self.solids.is_empty() {
            let at = &self.solids[self.solids.partition_point(|p| p.triangle as usize <= tri) - 1];
            let own = tri_verts.map(|v| v - at.vertex);
            return at.solid.tree.filter_normal(tri - at.triangle as usize, own, tri_local, q_local, n_local, ref_local);
        }
        let n_t = self.tri_normals[tri];
        if n_t == V::ZERO {
            return None;
        }

        // Compute squared distances from `q_local` to each edge and vertex of `tri_local`.
        let mut edge_d2 = [0.0; 3];
        let mut edge_len = [0.0; 3];
        for e in 0..3 {
            let a = tri_local[e];
            let b = tri_local[(e + 1) % 3];
            let ab = b - a;
            let len2 = ab.length_squared();
            edge_len[e] = len2.sqrt();
            let t = if len2 > EDGE_EPS * EDGE_EPS {
                ((q_local - a).dot(ab) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            edge_d2[e] = q_local.distance_squared(a + ab * t);
        }

        let min_edge = edge_len[0].min(edge_len[1]).min(edge_len[2]);
        let tol = 1.0e-4_f64.min(0.05 * min_edge).max(1.0e-9);
        let tol2 = tol * tol;

        let near_edge = [edge_d2[0] <= tol2, edge_d2[1] <= tol2, edge_d2[2] <= tol2];

        // Check vertex proximity first (near a vertex, or near both adjacent edges).
        let mut best_vertex: Option<(usize, f64)> = None;
        for k in 0..3 {
            let vd2 = q_local.distance_squared(tri_local[k]);
            let prev = (k + 2) % 3;
            if (vd2 <= tol2 || (near_edge[prev] && near_edge[k]))
                && best_vertex.is_none_or(|(_, d)| vd2 < d)
            {
                best_vertex = Some((k, vd2));
            }
        }
        if let Some((k, _)) = best_vertex {
            return self.filter_vertex(tri, tri_verts, tri_local, k, tri_local[k], n_local, ref_local);
        }

        // Check edge interior proximity.
        let mut best_edge: Option<(usize, f64)> = None;
        for e in 0..3 {
            if near_edge[e] && best_edge.is_none_or(|(_, d)| edge_d2[e] < d) {
                best_edge = Some((e, edge_d2[e]));
            }
        }
        if let Some((e, _)) = best_edge {
            return self.filter_edge(tri, tri_local, e, q_local, n_local, ref_local);
        }

        // `q_local` is in the triangle interior. If `n_local` already matches `±n_t`,
        // it is an exact face-interior contact.
        if n_local.dot(n_t).abs() >= 1.0 - 1.0e-6 {
            return None;
        }

        // Fallback for non-face contacts whose witness was placed off-edge (e.g. an
        // unclipped speculative box-face witness): identify the supporting vertex or
        // edge of `tri_local` in direction `+n_local`.
        let dots = [
            tri_local[0].dot(n_local),
            tri_local[1].dot(n_local),
            tri_local[2].dot(n_local),
        ];
        let max_dot = dots[0].max(dots[1]).max(dots[2]);
        let max_edge = edge_len[0].max(edge_len[1]).max(edge_len[2]);
        let sup_tol = 1.0e-4 * max_edge.max(1.0e-3);
        let in_sup = [
            max_dot - dots[0] <= sup_tol,
            max_dot - dots[1] <= sup_tol,
            max_dot - dots[2] <= sup_tol,
        ];
        let count = usize::from(in_sup[0]) + usize::from(in_sup[1]) + usize::from(in_sup[2]);
        if count == 2 {
            for e in 0..3 {
                if in_sup[e] && in_sup[(e + 1) % 3] {
                    let mid = (tri_local[e] + tri_local[(e + 1) % 3]) * 0.5;
                    return self.filter_edge(tri, tri_local, e, mid, n_local, ref_local);
                }
            }
        } else if count == 1 {
            for k in 0..3 {
                if in_sup[k] {
                    return self.filter_vertex(
                        tri,
                        tri_verts,
                        tri_local,
                        k,
                        tri_local[k],
                        n_local,
                        ref_local,
                    );
                }
            }
        }
        None
    }

    fn filter_edge(
        &self,
        tri: usize,
        tri_local: [V; 3],
        e: usize,
        q_ref: V,
        n_local: V,
        ref_local: V,
    ) -> Option<V> {
        let (outcome, _, _) = filter_single_edge(
            self.tri_edges[tri][e],
            tri_local[e],
            tri_local[(e + 1) % 3],
            self.tri_normals[tri],
            q_ref,
            n_local,
            ref_local,
        );
        match outcome {
            EdgeFilter::Boundary | EdgeFilter::ConvexValid => None,
            EdgeFilter::FlatOrConcave { valid: true, .. } => None,
            EdgeFilter::FlatOrConcave {
                face_n,
                valid: false,
            } => Some(face_n),
            EdgeFilter::ConvexClamped(c) => {
                if c.dot(n_local) > 1.0 - 1.0e-9 {
                    None
                } else {
                    Some(c)
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn filter_vertex(
        &self,
        tri: usize,
        tri_verts: [u16; 3],
        tri_local: [V; 3],
        k: usize,
        q_ref: V,
        n_local: V,
        ref_local: V,
    ) -> Option<V> {
        // Fast path: closed interior flat vertex (surrounded 360 deg by coplanar faces).
        let cv = self.canon[usize::from(tri_verts[k])] as usize;
        let flat_n = self.vertex_flat[cv];
        if flat_n != V::ZERO {
            let d = (ref_local - q_ref).dot(flat_n);
            let side_n = if d.abs() > 1.0e-9 {
                if d >= 0.0 { flat_n } else { -flat_n }
            } else if n_local.dot(flat_n) >= 0.0 {
                flat_n
            } else {
                -flat_n
            };
            return if n_local.dot(side_n) > 1.0 - 1.0e-9 {
                None
            } else {
                Some(side_n)
            };
        }

        // General vertex (crease, corner, bumpy terrain, or boundary): intersect the
        // Voronoi constraints of the two edges of `tri` meeting at vertex `k`.
        let e_prev = (k + 2) % 3;
        let e_next = k;
        let n_t = self.tri_normals[tri];
        let (f_prev, _, u_prev) = filter_single_edge(
            self.tri_edges[tri][e_prev],
            tri_local[e_prev],
            tri_local[(e_prev + 1) % 3],
            n_t,
            q_ref,
            n_local,
            ref_local,
        );
        let (f_next, _, u_next) = filter_single_edge(
            self.tri_edges[tri][e_next],
            tri_local[e_next],
            tri_local[(e_next + 1) % 3],
            n_t,
            q_ref,
            n_local,
            ref_local,
        );

        match (f_prev, f_next) {
            (EdgeFilter::Boundary, EdgeFilter::Boundary) => None,
            (
                EdgeFilter::FlatOrConcave { face_n, valid: v1 },
                EdgeFilter::FlatOrConcave { valid: v2, .. },
            ) => {
                if v1 && v2 {
                    None
                } else {
                    Some(face_n)
                }
            }
            (EdgeFilter::FlatOrConcave { face_n, valid }, open) => self.filter_mixed_vertex(
                tri,
                tri_local,
                e_next,
                q_ref,
                n_local,
                ref_local,
                face_n,
                valid,
                u_prev,
                u_next,
                open,
            ),
            (open, EdgeFilter::FlatOrConcave { face_n, valid }) => self.filter_mixed_vertex(
                tri,
                tri_local,
                e_prev,
                q_ref,
                n_local,
                ref_local,
                face_n,
                valid,
                u_next,
                u_prev,
                open,
            ),
            (EdgeFilter::ConvexValid | EdgeFilter::Boundary, EdgeFilter::ConvexValid | EdgeFilter::Boundary) => {
                None
            }
            (EdgeFilter::ConvexClamped(c), EdgeFilter::Boundary | EdgeFilter::ConvexValid) => {
                let (recheck, _, _) = filter_single_edge(
                    self.tri_edges[tri][e_next],
                    tri_local[e_next],
                    tri_local[(e_next + 1) % 3],
                    n_t,
                    q_ref,
                    c,
                    ref_local,
                );
                let out = match recheck {
                    EdgeFilter::ConvexClamped(c2) => c2,
                    _ => c,
                };
                (out.dot(n_local) <= 1.0 - 1.0e-9).then_some(out)
            }
            (EdgeFilter::Boundary | EdgeFilter::ConvexValid, EdgeFilter::ConvexClamped(c)) => {
                let (recheck, _, _) = filter_single_edge(
                    self.tri_edges[tri][e_prev],
                    tri_local[e_prev],
                    tri_local[(e_prev + 1) % 3],
                    n_t,
                    q_ref,
                    c,
                    ref_local,
                );
                let out = match recheck {
                    EdgeFilter::ConvexClamped(c2) => c2,
                    _ => c,
                };
                (out.dot(n_local) <= 1.0 - 1.0e-9).then_some(out)
            }
            (EdgeFilter::ConvexClamped(c1), EdgeFilter::ConvexClamped(c2)) => {
                let out = if c1.dot(n_local) >= c2.dot(n_local) {
                    c1
                } else {
                    c2
                };
                (out.dot(n_local) <= 1.0 - 1.0e-9).then_some(out)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn filter_mixed_vertex(
        &self,
        tri: usize,
        tri_local: [V; 3],
        e_open: usize,
        q_ref: V,
        n_local: V,
        ref_local: V,
        face_n: V,
        fc_valid: bool,
        u_fc: V,
        u_open: V,
        open: EdgeFilter,
    ) -> Option<V> {
        let out_fc = n_local.dot(u_fc);
        let out_open = n_local.dot(u_open);
        if out_fc <= 1.0e-4 {
            // Normal does not lean across the flat/concave edge; defer to the open/convex edge.
            return match open {
                EdgeFilter::ConvexClamped(c) if c.dot(n_local) <= 1.0 - 1.0e-9 => Some(c),
                _ => None,
            };
        }
        if out_open <= 1.0e-4 {
            // Normal leans across the flat/concave edge only.
            return (!fc_valid).then_some(face_n);
        }
        // Normal leans diagonally across both edges (e.g. a stitched seam meeting an
        // outer boundary or convex step): remove the forbidden cross-seam component
        // along `u_fc` while preserving the valid tilt across `e_open`.
        let proj = (n_local - u_fc * out_fc).normalize_or_zero();
        let proj = if proj == V::ZERO { face_n } else { proj };
        let (recheck, _, _) = filter_single_edge(
            self.tri_edges[tri][e_open],
            tri_local[e_open],
            tri_local[(e_open + 1) % 3],
            self.tri_normals[tri],
            q_ref,
            proj,
            ref_local,
        );
        let out = match recheck {
            EdgeFilter::ConvexClamped(c) => c,
            EdgeFilter::FlatOrConcave {
                face_n: fn2,
                valid: false,
            } => fn2,
            _ => proj,
        };
        (out.dot(n_local) <= 1.0 - 1.0e-9).then_some(out)
    }
    fn build(&mut self, items: &mut [(usize, Bounds)], leaf: usize) {
        let bounds = items.iter().fold(items[0].1, |b, (_, v)| b.union(*v));
        let at = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            first: 0,
            count: 0,
        });
        if items.len() <= leaf {
            self.nodes[at].first = self.order.len() as u32;
            self.nodes[at].count = items.len() as u32;
            self.order.extend(items.iter().map(|&(i, _)| i as u32));
            return;
        }
        let span = bounds.max - bounds.min;
        let axis = if span.y > span.x && span.y > span.z {
            1
        } else if span.z > span.x {
            2
        } else {
            0
        };
        let key = |b: Bounds| b.min[axis] + b.max[axis];
        items.sort_unstable_by(|a, b| key(a.1).total_cmp(&key(b.1)).then(a.0.cmp(&b.0)));
        let (a, b) = items.split_at_mut(items.len() / 2);
        self.build(a, leaf);
        self.nodes[at].first = self.nodes.len() as u32;
        self.build(b, leaf);
    }
    pub fn bounds(&self) -> Bounds {
        self.nodes[0].bounds
    }
    /// Depth-first, first child first, entering only nodes that pass.
    pub fn walk(&self, enter: impl FnMut(Bounds) -> bool, visit: &mut impl FnMut(usize)) {
        self.walk_leaves(enter, |_, base, run| {
            run.iter().for_each(|&i| visit(base + i as usize));
        });
    }

    /// Each leaf's local bounds and triangle indices, in the same order as a
    /// single cast. A mesh assembled from solids has a different base for each.
    pub fn walk_leaves(
        &self,
        mut enter: impl FnMut(Bounds) -> bool,
        mut visit: impl FnMut(Bounds, usize, &[u32]),
    ) {
        if self.solids.is_empty() {
            return self.leaves(&mut enter, &mut |_, bounds, run| visit(bounds, 0, run));
        }
        self.leaves(&mut enter, &mut |enter, _, run| {
            for &i in run {
                let at = &self.solids[i as usize];
                at.solid.tree.leaves(enter, &mut |_, bounds, triangles| {
                    visit(bounds, at.triangle as usize, triangles);
                });
            }
        });
    }
    fn leaves<E: FnMut(Bounds) -> bool>(
        &self,
        enter: &mut E,
        each: &mut impl FnMut(&mut E, Bounds, &[u32]),
    ) {
        let mut stack = [0u32; STACK];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth] as usize;
            let node = self.nodes[index];
            if !enter(node.bounds) {
                continue;
            }
            if node.count > 0 {
                let run = node.first as usize..(node.first + node.count) as usize;
                each(enter, node.bounds, &self.order[run]);
            } else {
                stack[depth] = node.first;
                stack[depth + 1] = index as u32 + 1;
                depth += 2;
            }
        }
    }
    /// Triangles of every leaf whose box meets a local box.
    pub fn visit(&self, bounds: Bounds, visit: &mut impl FnMut(usize)) {
        self.walk(|b| b.intersects(bounds), visit)
    }
    /// Triangle indices in leaf order, the order every walk keeps.
    #[cfg(test)]
    pub fn order(&self) -> impl Iterator<Item = usize> + '_ {
        self.order.iter().map(|&i| i as usize)
    }
    #[cfg(test)]
    pub fn depth(&self) -> usize {
        fn below(t: &MeshTree, i: usize) -> usize {
            let n = t.nodes[i];
            if n.count > 0 {
                1
            } else {
                1 + below(t, i + 1).max(below(t, n.first as usize))
            }
        }
        below(self, 0)
    }
}

/// The first fraction in [0, 1] at which a segment is inside a box.
pub(in crate::physics) fn slab(origin: V, travel: V, lo: V, hi: V) -> Option<f64> {
    let (mut enter, mut exit) = (0f64, 1f64);
    for i in 0..3 {
        if travel[i] == 0. {
            if origin[i] < lo[i] || origin[i] > hi[i] {
                return None;
            }
            continue;
        }
        // Division rather than a reciprocal: a subnormal component then
        // gives an infinite bound rather than an overflow and a NaN.
        let (a, b) = ((lo[i] - origin[i]) / travel[i], (hi[i] - origin[i]) / travel[i]);
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter > exit {
            return None;
        }
    }
    Some(enter)
}

#[cfg(test)]
#[path = "large_mesh_tests.rs"]
mod tests;

#[cfg(test)]
mod adjacency_tests {
    use super::*;

    /// These bits are the same on every system and in the browser. With the
    /// standard library's functions of angles they are not, and a world with a
    /// mesh then takes another course on each.
    #[test]
    fn normals_at_edges_are_the_same_on_every_platform() {
        let mut bits = 0u64;
        let mut note = |x: f64| bits = bits.rotate_left(7).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ x.to_bits();
        let mut clamped = 0;
        for k in 1..2000 {
            let k = f64::from(k);
            let (y, x) = (-0.001 * k, 1. - 0.0009 * k);
            let upper = angle(y, x);
            note(upper);
            let edge = EdgeData { upper, lower: -upper };
            for side in [1., -1.] {
                let away = V::new(0.3 * side, side, 0.);
                let (found, ..) = filter_single_edge(edge, V::ZERO, V::Z, V::Y, V::ZERO, V::new(side, -side, 0.), away);
                if let EdgeFilter::ConvexClamped(n) = found {
                    clamped += 1;
                    n.to_array().into_iter().for_each(&mut note);
                }
            }
        }
        assert!(clamped > 500, "{clamped}");
        assert_eq!(bits, 0xEA47_8881_1C8D_B61A, "{bits:#x}");
    }
    use std::f64::consts::FRAC_PI_2;

    fn tri_pts(vertices: &[[f32; 3]], tri: [u16; 3]) -> [V; 3] {
        tri.map(|i| vec(vertices[usize::from(i)]))
    }

    #[test]
    fn flat_stitched_quad_shared_and_split_uv_vertices() {
        // Shared-index flat quad on y = 0 (two CCW triangles sharing diagonal (0,0)-(1,1)).
        let shared_verts = [
            [0.0_f32, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
        ];
        let shared_tris = [[0u16, 1, 2], [0, 2, 3]];

        // Split-vertex (UV seam) flat quad: 6 distinct vertex indices with duplicate seam coords,
        // including a sub-micrometre f32 jitter on one vertex.
        let split_verts = [
            [0.0_f32, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
            [1.0 + 1.0e-6, 0.0, 1.0],
            [1.0, 0.0, 0.0],
        ];
        let split_tris = [[0u16, 1, 2], [3, 4, 5]];

        for (label, verts, tris) in [
            ("shared", &shared_verts[..], &shared_tris[..]),
            ("split-uv", &split_verts[..], &split_tris[..]),
        ] {
            let tree = MeshTree::new(verts, tris);
            // Edge 2 of tri 0 is (v2, v0) = diagonal; edge 0 of tri 1 is (v0, v2) = diagonal.
            assert!(tree.tri_edges[0][2].has_neighbor(), "{label}: diagonal must be internal");
            assert!(tree.tri_edges[1][0].has_neighbor(), "{label}: diagonal must be internal");
            assert!(tree.tri_edges[0][2].upper.abs() < 1e-4, "{label}: flat dihedral");
            assert!(tree.tri_edges[0][2].lower.abs() < 1e-4, "{label}: flat dihedral");
            // Exterior boundary edges must remain unconstrained.
            assert!(!tree.tri_edges[0][0].has_neighbor(), "{label}: boundary edge");
            assert!(!tree.tri_edges[0][1].has_neighbor(), "{label}: boundary edge");
            assert!(!tree.tri_edges[1][1].has_neighbor(), "{label}: boundary edge");
            assert!(!tree.tri_edges[1][2].has_neighbor(), "{label}: boundary edge");

            // Tilted normal on interior diagonal clamps to exact +Y on top side and -Y on bottom side.
            let mid = dvec3(0.5, 0.0, 0.5);
            let tilted_top = dvec3(-0.3, 0.95, 0.1).normalize();
            let clamped_top = tree
                .filter_normal(0, tris[0], tri_pts(verts, tris[0]), mid, tilted_top, dvec3(0.4, 0.2, 0.6))
                .expect("tilted internal edge normal should clamp");
            assert!(clamped_top.distance(V::Y) < 1e-9, "{label}: got {clamped_top:?}");

            let tilted_bot = dvec3(-0.3, -0.95, 0.1).normalize();
            let clamped_bot = tree
                .filter_normal(0, tris[0], tri_pts(verts, tris[0]), mid, tilted_bot, dvec3(0.4, -0.2, 0.6))
                .expect("tilted underside internal edge normal should clamp");
            assert!(clamped_bot.distance(-V::Y) < 1e-9, "{label}: got {clamped_bot:?}");

            // Open boundary edge (x = 0, z = 0.5) must stay completely unconstrained.
            let boundary_pt = dvec3(0.0, 0.0, 0.5);
            let boundary_n = dvec3(-0.6, 0.8, 0.0);
            assert!(
                tree.filter_normal(0, tris[0], tri_pts(verts, tris[0]), boundary_pt, boundary_n, dvec3(-0.2, 0.2, 0.5))
                    .is_none(),
                "{label}: open boundary edge must not be clamped"
            );
        }
    }

    #[test]
    fn concave_floor_wall_l_mesh_clamps_interior_and_preserves_exterior_convex() {
        // Floor: x in [-1, 0], y = 0, z in [-1, 1], normal +Y.
        // Wall:  x = 0, y in [0, 1], z in [-1, 1], normal -X.
        let verts = [
            [-1.0_f32, 0.0, -1.0], // 0
            [-1.0, 0.0, 1.0],      // 1
            [0.0, 0.0, 1.0],       // 2
            [0.0, 0.0, -1.0],      // 3
            [0.0, 1.0, 1.0],       // 4
            [0.0, 1.0, -1.0],      // 5
        ];
        // Floor tri 0 = [0, 1, 2], tri 1 = [0, 2, 3] (edge 1 of tri 1 is (2, 3) along x=0, y=0)
        // Wall  tri 2 = [3, 2, 4], tri 3 = [3, 4, 5] (edge 0 of tri 2 is (3, 2) along x=0, y=0)
        let tris = [[0u16, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]];
        let tree = MeshTree::new(&verts, &tris);

        assert!((tree.tri_normals[1] - V::Y).length() < 1e-9);
        assert!((tree.tri_normals[2] - (-V::X)).length() < 1e-9);
        // Shared seam edge on floor tri 1 (edge 1) and wall tri 2 (edge 0) has +90 deg concave angle.
        assert!((tree.tri_edges[1][1].upper - FRAC_PI_2).abs() < 1e-9);
        assert!((tree.tri_edges[2][0].upper - FRAC_PI_2).abs() < 1e-9);

        let seam = dvec3(0.0, 0.0, 0.0);
        // Inside room (x < 0, y > 0): floor clamps tilted edge normal to +Y; wall clamps to -X.
        let ref_inside = dvec3(-0.2, 0.2, 0.0);
        let tilted = dvec3(-0.4, 0.9, 0.0).normalize();
        let floor_n = tree
            .filter_normal(1, tris[1], tri_pts(&verts, tris[1]), seam, tilted, ref_inside)
            .expect("floor concave edge should clamp to +Y");
        assert!(floor_n.distance(V::Y) < 1e-9, "got {floor_n:?}");

        let wall_n = tree
            .filter_normal(2, tris[2], tri_pts(&verts, tris[2]), seam, tilted, ref_inside)
            .expect("wall concave edge should clamp to -X");
        assert!(wall_n.distance(-V::X) < 1e-9, "got {wall_n:?}");

        // Pure wall normal -X stays unchanged on wall.
        assert!(
            tree.filter_normal(2, tris[2], tri_pts(&verts, tris[2]), seam, -V::X, ref_inside)
                .is_none()
        );

        // Outside the L-corner (x > 0, y < 0): the same crease is 90 deg CONVEX (`[+X, -Y]`).
        let ref_outside = dvec3(0.2, -0.2, 0.0);
        let corner_n = dvec3(0.7, -0.7, 0.0).normalize();
        assert!(
            tree.filter_normal(1, tris[1], tri_pts(&verts, tris[1]), seam, corner_n, ref_outside)
                .is_none(),
            "exterior convex normal should be preserved"
        );
    }

    #[test]
    fn convex_stair_ledge_preserves_voronoi_cone_and_clamps_backwards_ghosts() {
        // Tread: x in [-1, 0], y = 0, normal +Y.
        // Riser: x = 0, y in [-1, 0], normal +X.
        let verts = [
            [-1.0_f32, 0.0, -1.0], // 0
            [-1.0, 0.0, 1.0],      // 1
            [0.0, 0.0, 1.0],       // 2
            [0.0, 0.0, -1.0],      // 3
            [0.0, -1.0, 1.0],      // 4
            [0.0, -1.0, -1.0],     // 5
        ];
        // Tread tri 1 = [0, 2, 3] (edge 1 = (2, 3) along ledge)
        // Riser tri 2 = [3, 2, 4] (edge 0 = (3, 2) along ledge), normal = (2-3)x(4-3) = (0,0,2)x(0,-1,2) = (+2,0,0) -> +X!
        let tris = [[0u16, 1, 2], [0, 2, 3], [3, 2, 4], [3, 4, 5]];
        let tree = MeshTree::new(&verts, &tris);

        assert!((tree.tri_normals[1] - V::Y).length() < 1e-9);
        assert!((tree.tri_normals[2] - V::X).length() < 1e-9);
        // Convex 90 deg dihedral: upper == lower == -pi/2.
        assert!((tree.tri_edges[1][1].upper + FRAC_PI_2).abs() < 1e-9);
        assert!((tree.tri_edges[2][0].upper + FRAC_PI_2).abs() < 1e-9);

        let ledge = dvec3(0.0, 0.0, 0.0);
        // 1. Angled corner normal in [+Y, +X] cone is preserved on BOTH tread and riser.
        let diag = dvec3(0.6, 0.8, 0.0).normalize();
        let ref_over = dvec3(0.1, 0.2, 0.0);
        assert!(
            tree.filter_normal(1, tris[1], tri_pts(&verts, tris[1]), ledge, diag, ref_over)
                .is_none()
        );
        assert!(
            tree.filter_normal(2, tris[2], tri_pts(&verts, tris[2]), ledge, diag, ref_over)
                .is_none()
        );

        // 2. Sphere rolling on top tread before ledge (`x = -0.05, y = 0.2`) hitting riser:
        //    backward-tilted normal `(-0.24, +0.97, 0)` must clamp to `+Y` (not `-X`!).
        let ref_before = dvec3(-0.05, 0.2, 0.0);
        let backward = dvec3(-0.05, 0.2, 0.0).normalize();
        let clamped = tree
            .filter_normal(2, tris[2], tri_pts(&verts, tris[2]), ledge, backward, ref_before)
            .expect("backward riser edge normal must clamp to +Y");
        assert!(clamped.distance(V::Y) < 1e-9, "got {clamped:?}");

        // 3. Box sliding on top tread hitting riser's backface `-X` must also clamp to `+Y`.
        let backface = tree
            .filter_normal(2, tris[2], tri_pts(&verts, tris[2]), ledge, -V::X, dvec3(-0.2, 0.2, 0.0))
            .expect("riser backface from top tread must clamp to +Y");
        assert!(backface.distance(V::Y) < 1e-9, "got {backface:?}");

        // 4. Body genuinely inside the hollow stair step (`x < 0, y < 0`) hitting riser backface `-X`
        //    stays unchanged (`-X`).
        assert!(
            tree.filter_normal(2, tris[2], tri_pts(&verts, tris[2]), ledge, -V::X, dvec3(-0.3, -0.3, 0.0))
                .is_none()
        );
    }

    #[test]
    fn interior_four_triangle_flat_vertex_clamps_to_plane_normal() {
        // 4 triangles meeting at interior center vertex 0 = (0, 0, 0) on y = 0.
        let verts = [
            [0.0_f32, 0.0, 0.0], // 0: interior flat vertex
            [-1.0, 0.0, -1.0],   // 1
            [-1.0, 0.0, 1.0],    // 2
            [1.0, 0.0, 1.0],     // 3
            [1.0, 0.0, -1.0],    // 4
        ];
        let tris = [[0u16, 1, 2], [0, 2, 3], [0, 3, 4], [0, 4, 1]];
        let tree = MeshTree::new(&verts, &tris);

        let cv0 = tree.canon[0] as usize;
        assert!(
            tree.vertex_flat[cv0].distance(V::Y) < 1e-9,
            "center vertex must be marked flat +Y, got {:?}",
            tree.vertex_flat[cv0]
        );
        // Outer corners are boundary vertices, so they must NOT be marked closed-flat.
        for v in 1..5 {
            assert_eq!(tree.vertex_flat[tree.canon[v] as usize], V::ZERO);
        }

        // Approaching vertex 0 diagonally on tri 2 (`x >= 0, z <= 0`): must clamp to exact +Y.
        let diag = dvec3(-0.2, 0.95, 0.2).normalize();
        let clamped = tree
            .filter_normal(2, tris[2], tri_pts(&verts, tris[2]), V::ZERO, diag, dvec3(-0.05, 0.2, 0.05))
            .expect("interior flat vertex must clamp tilted normal");
        assert!(clamped.distance(V::Y) < 1e-9, "got {clamped:?}");
    }

    #[test]
    fn non_manifold_t_junction_and_folded_thin_card() {
        // 1. T-junction: flat floor x in [-1, 0] + x in [0, 1] + vertical wall x = 0, y in [0, 1].
        let verts = [
            [-1.0_f32, 0.0, -1.0], // 0
            [-1.0, 0.0, 1.0],      // 1
            [0.0, 0.0, 1.0],       // 2
            [0.0, 0.0, -1.0],      // 3
            [1.0, 0.0, 1.0],       // 4
            [1.0, 0.0, -1.0],      // 5
            [0.0, 1.0, 1.0],       // 6
            [0.0, 1.0, -1.0],      // 7
        ];
        let tris = [
            [0u16, 1, 2],
            [0, 2, 3], // tri 1: left floor, edge 1 = (2, 3)
            [3, 2, 4], // tri 2: right floor, edge 0 = (3, 2)
            [3, 4, 5],
            [3, 2, 6], // tri 4: wall, edge 0 = (3, 2)
            [3, 6, 7],
        ];
        let tree = MeshTree::new(&verts, &tris);
        let seam = dvec3(0.0, 0.0, 0.0);
        // Left room floor clamps tilted normal to +Y; underside of floor clamps to -Y; wall keeps -X/+X.
        let left_n = tree
            .filter_normal(1, tris[1], tri_pts(&verts, tris[1]), seam, dvec3(-0.3, 0.95, 0.0).normalize(), dvec3(-0.2, 0.2, 0.0))
            .expect("left floor at T-junction clamps to +Y");
        assert!(left_n.distance(V::Y) < 1e-9);
        let under_n = tree
            .filter_normal(1, tris[1], tri_pts(&verts, tris[1]), seam, dvec3(0.3, -0.95, 0.0).normalize(), dvec3(-0.2, -0.2, 0.0))
            .expect("underside of floor at T-junction clamps to -Y");
        assert!(under_n.distance(-V::Y) < 1e-9);
        assert!(
            tree.filter_normal(4, tris[4], tri_pts(&verts, tris[4]), seam, -V::X, dvec3(-0.2, 0.2, 0.0))
                .is_none()
        );
        assert!(
            tree.filter_normal(4, tris[4], tri_pts(&verts, tris[4]), seam, V::X, dvec3(0.2, 0.2, 0.0))
                .is_none()
        );

        // 2. Folded-back 0-thickness double-sided card: duplicate triangles with opposite winding.
        //    Its outer edges must stay treated as open boundary edges!
        let card_v = [
            [0.0_f32, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
        ];
        let card_t = [[0u16, 1, 2], [0, 2, 1]];
        let card_tree = MeshTree::new(&card_v, &card_t);
        for e in 0..3 {
            assert!(!card_tree.tri_edges[0][e].has_neighbor(), "folded card edge {e} must be boundary");
        }
    }
}
