//! A source-triangle safety net for coarse silhouettes. Sample the
//! *interior* of the fine silhouette from multiple bearings. A coarse mesh
//! that drops a surface can retain a small suffix of the actual source faces
//! until its detail arrives. Positions and shading attributes are copied
//! exactly. No dilation, skirts, fabricated caps or camera-specific inputs.
use super::{Group, Point};
use crate::{Mesh, VERTEX_BYTES, Vec2, Vec3, scene::Geometry, vec2, vec3};
use std::collections::{BTreeMap, BTreeSet};
mod apertures;
mod near;

const MAIN: usize = 128;
const SCATTER: usize = 160;

// Budget in raw vertex and index bytes, independent of transport compression.
// Bound preprocessing as well as storage. Extreme scenes keep their ordinary
// levels once either budget runs out.
#[derive(Clone, Copy)]
pub(crate) struct Support {
    bytes: usize,
    candidates: usize,
    samples: usize,
    contour_samples: usize,
    near_checks: usize,
    near_bytes: usize,
    residual: usize,
    checks: usize,
}
impl Default for Support {
    fn default() -> Self {
        Self {
            bytes: 256 * 1024,
            candidates: 48,
            samples: 180_000_000,
            // A shared opt-in survey must never reduce the observations
            // available to later, ordinary interior or section samplers.
            contour_samples: 12_000_000,
            near_checks: 32_000_000,
            near_bytes: 0,
            // Additional model-space section work shared by all qualifying hierarchies.
            residual: 288_000_000,
            checks: 64_000_000,
        }
    }
}

struct Surface {
    points: Vec<Vec3>,
    faces: Vec<[u32; 3]>,
}
impl Surface {
    fn new<T: Point>(vertices: &[T], indices: &[u32]) -> Self {
        let mut points = vec![];
        let mut remap = BTreeMap::new();
        let mut map = |id: u32| {
            *remap.entry(id).or_insert_with(|| {
                let k = points.len() as u32;
                points.push(vertices[id as usize].position());
                k
            })
        };
        let faces = indices
            .chunks_exact(3)
            .map(|v| [map(v[0]), map(v[1]), map(v[2])])
            .collect();
        Self { points, faces }
    }
}

struct Probe {
    // Zero depth is empty. Higher inverse depth is nearer.
    inv: Vec<f32>,
    witness: Vec<usize>,
    covered: Vec<bool>,
    projected: Vec<Vec3>,
}
impl Probe {
    fn new<const SIDE: usize>() -> Self {
        let pixels = SIDE * SIDE;
        Self {
            inv: vec![0.; pixels],
            witness: vec![0; pixels],
            covered: vec![false; pixels],
            projected: vec![],
        }
    }
    fn draw<const SIDE: usize, const FINE: bool>(
        &mut self,
        s: &Surface,
        dir: Vec3,
        center: Vec3,
        size: f32,
        budget: &mut usize,
    ) -> Option<()> {
        let x = if dir.y.abs() < 0.98 {
            Vec3::Y.cross(dir).normalize()
        } else {
            Vec3::X
        };
        let y = dir.cross(x);
        let half = SIDE as f32 * 0.5;
        self.projected.clear();
        self.projected.extend(s.points.iter().map(|p| {
            let v = (*p - center) / size;
            let inv = 1. / (3.5 - dir.dot(v));
            let pixel = (half - 3.) * 3.28 * inv;
            vec3(x.dot(v) * pixel + half, y.dot(v) * pixel + half, inv)
        }));
        for (i, &ids) in s.faces.iter().enumerate() {
            let [a, b, c] = ids.map(|id| self.projected[id as usize]);
            let left = a.truncate();
            let u = b.truncate() - left;
            let v = c.truncate() - left;
            let det = u.perp_dot(v);
            if det.abs() < 1e-8 {
                continue;
            }
            let lo = (a.min(b).min(c).truncate() - Vec2::splat(0.5))
                .ceil()
                .max(Vec2::ZERO);
            let hi = (a.max(b).max(c).truncate() - Vec2::splat(0.5))
                .floor()
                .min(Vec2::splat((SIDE - 1) as f32));
            if lo.x > hi.x || lo.y > hi.y {
                continue;
            }
            let [x0, y0] = lo.as_uvec2().to_array().map(|x| x as usize);
            let [x1, y1] = hi.as_uvec2().to_array().map(|x| x as usize);
            *budget = budget.checked_sub((x1 + 1 - x0) * (y1 + 1 - y0))?;
            let inv = 1. / det;
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let p = vec2(x as f32 + 0.5, y as f32 + 0.5) - left;
                    let s = p.perp_dot(v) * inv;
                    let t = u.perp_dot(p) * inv;
                    if s < -1e-5 || t < -1e-5 || s + t > 1.00001 {
                        continue;
                    }
                    let k = y * SIDE + x;
                    if FINE {
                        let z = a.z + s * (b.z - a.z) + t * (c.z - a.z);
                        if z > self.inv[k] {
                            self.inv[k] = z;
                            self.witness[k] = i;
                        }
                    } else {
                        self.covered[k] = true
                    }
                }
            }
        }
        Some(())
    }

    fn inspect<const SIDE: usize, const ERODE: usize>(&mut self, scores: &mut [u32]) {
        for y in ERODE..SIDE - ERODE {
            for i in y * SIDE + ERODE..(y + 1) * SIDE - ERODE {
                if self.covered[i] || self.inv[i] == 0. {
                    continue;
                }
                if (i - ERODE * SIDE..=i + ERODE * SIDE)
                    .step_by(SIDE)
                    .all(|j| self.inv[j - ERODE..=j + ERODE].iter().all(|z| *z > 0.))
                {
                    scores[self.witness[i]] += if SIDE == SCATTER { 256 } else { 1 };
                } else if SIDE == SCATTER {
                    // Repeated placements can have touching silhouettes.
                    // An exterior point on one piece can become an interior
                    // point in a row of pieces. Prioritise the interior, then
                    // the most frequently sampled exterior faces.
                    scores[self.witness[i]] += 1;
                }
            }
        }
    }
}
fn bearings() -> impl Iterator<Item = Vec3> {
    // Interleaved horizontal and diagonal rings for the pilot and flat meshes.
    let rings: &[(f32, usize, f32)] = &[
        (0., 12, 0.),
        (0.40, 10, 0.25),
        (-0.40, 10, 0.75),
        (1.35, 5, 0.38),
        (-1.35, 5, 0.62),
    ];
    rings
        .iter()
        .copied()
        .flat_map(|(rise, n, phase)| {
            (0..n).map(move |i| {
                let (x, z) = (std::f32::consts::TAU * ((i as f32 + phase) / n as f32)).sin_cos();
                vec3(x, rise, z).normalize()
            })
        })
        .chain([Vec3::Y, Vec3::NEG_Y])
}

/// Rank original faces by how often they were the nearest visible face
/// through an interior omission. Sampling never changes a vertex or UV.
fn scores<const SIDE: usize, const ERODE: usize, T: Point>(
    low: &[T],
    base: &[u32],
    high: &[T],
    detail: &[u32],
    budget: &mut usize,
) -> Option<Vec<u32>> {
    let a = Surface::new(low, base);
    let b = Surface::new(high, detail);
    let min = b
        .points
        .iter()
        .copied()
        .fold(Vec3::splat(f32::MAX), Vec3::min);
    let max = b
        .points
        .iter()
        .copied()
        .fold(Vec3::splat(-f32::MAX), Vec3::max);
    let center = (min + max) * 0.5;
    let radius = b
        .points
        .iter()
        .chain(&a.points)
        .map(|v| v.distance_squared(center))
        .fold(0f32, f32::max)
        .sqrt();
    if !radius.is_finite() || radius < 1e-5 {
        return None;
    }
    let mut probe = Probe::new::<SIDE>();
    let mut scores = vec![0u32; b.faces.len()];
    for dir in bearings() {
        probe.inv.fill(0.);
        probe.covered.fill(false);
        probe.draw::<SIDE, false>(&a, dir, center, radius, budget)?;
        probe.draw::<SIDE, true>(&b, dir, center, radius, budget)?;
        probe.inspect::<SIDE, ERODE>(&mut scores);
    }
    Some(scores)
}

fn key<T: Point>(points: &[T], face: &[u32]) -> [[u32; 3]; 3] {
    let mut k = [face[0], face[1], face[2]].map(|v| {
        points[v as usize]
            .position()
            .to_array()
            .map(|x| if x == 0. { 0 } else { x.to_bits() })
    });
    k.sort_unstable();
    k
}
impl Support {
    /// Invoke immediately after adding an independently authored parent and
    /// before appending another object. The original range stays a prefix.
    pub(crate) fn protect(&mut self, base: &mut Geometry, high: &Mesh, scatter: bool) {
        let Some(cluster) = base.clusters.last_mut() else {
            return;
        };
        let start = cluster.coarse[0] as usize;
        let size = cluster.coarse[1] as usize;
        let fine = high.indices.len();
        if cluster.coarse[3] == 0
            || cluster.fine[2] & crate::scene::PARENT == 0
            || cluster.support_indices() != 0
            || start + size != base.mesh.indices.len()
            || fine <= size
            || fine > 3 * 65536
            || self.bytes < 256
            || self.candidates == 0
            || self.samples == 0
        {
            return;
        }
        self.candidates -= 1;
        let low = &base.mesh.indices[start..];
        let sample = if scatter {
            scores::<SCATTER, 1, crate::Vertex>
        } else {
            scores::<MAIN, 1, crate::Vertex>
        };
        let Some(votes) = sample(
            &base.mesh.verts,
            low,
            &high.verts,
            &high.indices,
            &mut self.samples,
        ) else {
            self.samples = 0;
            return;
        };
        let mut candidates = votes
            .into_iter()
            .enumerate()
            .filter(|(_, v)| *v >= if scatter { 4 } else { 1 })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable_by_key(|&(i, n)| (u32::MAX - n, i));
        let mut seen = low
            .chunks_exact(3)
            .map(|f| key(&base.mesh.verts, f))
            .collect::<BTreeSet<_>>();
        // Share only byte-identical vertices. Coincident UV, material and
        // normal seams remain distinct even when source indices differ.
        let packed = |v: crate::Vertex| bytemuck::cast::<_, [u8; VERTEX_BYTES]>(v);
        let mut vertices = low
            .iter()
            .map(|&i| (packed(base.mesh.verts[i as usize]), i))
            .collect::<BTreeMap<_, _>>();
        let mut added = 0usize;
        let mut available = self.bytes.min(48 * 1024);
        let cap = (fine - size).min(size * 2).min(fine / 3);
        for (i, _) in candidates {
            if added + 3 > cap || available < 12 {
                break;
            }
            let face = &high.indices[i * 3..][..3];
            if !seen.insert(key(&high.verts, face)) {
                continue;
            }
            let bytes = 12
                + face
                    .iter()
                    .filter(|&&v| !vertices.contains_key(&packed(high.verts[v as usize])))
                    .count()
                    * VERTEX_BYTES;
            if bytes > available {
                continue;
            }
            for &index in face {
                let v = *vertices
                    .entry(packed(high.verts[index as usize]))
                    .or_insert_with(|| {
                        let v = base.mesh.verts.len() as u32;
                        base.mesh.verts.push(high.verts[index as usize]);
                        v
                    });
                base.mesh.indices.push(v)
            }
            available -= bytes;
            self.bytes -= bytes;
            added += 3;
        }
        cluster.fine[2] |= (added as u32) << 8;
    }
}

impl Support {
    pub(super) fn start_asset(&mut self, requested: usize) {
        self.near_bytes = requested.min(32 * 1024);
    }
    pub(super) fn spare(&self) -> usize {
        self.bytes
    }
    // A small deviation along the outer silhouette can grow into a deep
    // omission when a camera approaches a large structure. Keep the most
    // frequently uncovered source faces from a second, finer pilot. This
    // runs only when the normal, interior-weighted path selected no work.
    fn contour<T: Point>(
        &mut self,
        vertices: &[T],
        low: &[u32],
        packed: &crate::refinement::Places,
        details: &[u32],
        assignments: &[usize],
        allowances: &mut [usize],
    ) -> Option<Vec<Vec<u32>>> {
        let limit = (low.len() / (3 * 16)).min(128);
        if limit == 0 || self.bytes < 12 || self.contour_samples == 0 {
            return None;
        }
        let Some(scores) =
            scores::<256, 0, _>(vertices, low, vertices, details, &mut self.contour_samples)
        else {
            self.contour_samples = 0;
            return None;
        };
        let mut ranked = scores
            .into_iter()
            .enumerate()
            .filter(|&(_, n)| n > 0)
            .collect::<Vec<_>>();
        ranked.sort_unstable_by_key(|&(i, n)| (u32::MAX - n, i));
        let mut spans = vec![vec![]; allowances.len()];
        let mut faces = low
            .chunks_exact(3)
            .map(|v| key(vertices, v))
            .collect::<BTreeSet<_>>();
        let mut added = BTreeSet::new();
        let mut bytes = self.bytes.min(8 * 1024);
        let mut count = 0;
        for (i, _) in ranked {
            if count >= limit || bytes < 12 {
                break;
            }
            let root = assignments[i];
            let tri = &details[3 * i..3 * i + 3];
            if allowances[root] < 3 || faces.contains(&key(vertices, tri)) {
                continue;
            }
            let new = tri
                .iter()
                .filter(|v| !packed.contains_key(*v) && !added.contains(*v))
                .count();
            let cost = 12 + new * std::mem::size_of::<T>();
            if cost > bytes {
                continue;
            }
            allowances[root] -= 3;
            faces.insert(key(vertices, tri));
            added.extend(tri.iter().copied());
            spans[root].extend_from_slice(tri);
            count += 1;
            self.bytes -= cost;
            bytes -= cost;
        }
        (count > 0).then_some(spans)
    }

    /// Partition witnesses by the exact node that supplied the triangle.
    /// Only the owning root can submit a face, and only on a page miss.
    /// The immutable regular cut and its directed edges do not change.
    pub(super) fn forest<T: Point>(
        &mut self,
        vertices: &[T],
        indices: &[Vec<u32>],
        group: &Group,
        packed: &crate::refinement::Places,
        contour: bool,
    ) -> Option<Vec<Vec<u32>>> {
        let roots = group.roots as usize;
        if self.candidates == 0
            || self.bytes < 256
            || self.samples == 0
            || group.capacity() > 3 * 65536
        {
            return None;
        }
        self.candidates -= 1;
        let mut allowances = group
            .nodes
            .iter()
            .take(roots)
            .enumerate()
            .map(|(i, n)| {
                // A fallback owns this branch's terminal storage. Also
                // cap work relative to the first fully resident split.
                // A small visible branch cannot spend the rest of a
                // large model's allowance at once.
                let next = n.child_range().map(|j| indices[j].len()).sum::<usize>();
                let terminal = group.terminal_indices(i) as usize;
                terminal
                    .min(next + next / 4)
                    .saturating_sub(indices[i].len())
            })
            .collect::<Vec<_>>();
        if !allowances.iter().any(|&v| v >= 3) {
            return None;
        }
        let mut owners = (0..indices.len()).collect::<Vec<_>>();
        let mut details = Vec::with_capacity(group.capacity());
        let mut assignments = Vec::with_capacity(group.capacity() / 3);
        for (i, node) in group.nodes.iter().enumerate() {
            if node.children[1] == 0 {
                details.extend_from_slice(&indices[i]);
                assignments.extend(std::iter::repeat_n(owners[i], indices[i].len() / 3));
            } else {
                for next in node.child_range() {
                    owners[next] = owners[i];
                }
            }
        }
        let low = indices[..roots].concat();
        let Some(pilot) =
            scores::<MAIN, 1, _>(vertices, &low, vertices, &details, &mut self.samples)
        else {
            self.samples = 0;
            return None;
        };
        if !pilot.iter().any(|&n| n > 0) {
            let prior = if contour {
                self.contour(
                    vertices,
                    &low,
                    packed,
                    &details,
                    &assignments,
                    &mut allowances,
                )
            } else {
                None
            };
            if self.near_bytes < 12 || self.near_checks == 0 || self.bytes < 12 {
                return prior;
            }
            let mut spans = prior.unwrap_or_else(|| vec![vec![]; roots]);
            near::Survey {
                vertices,
                low: &low,
                packed,
                details: &details,
                assignments: &assignments,
            }
            .extend(self, &mut allowances, &mut spans);
            return spans.iter().any(|f| !f.is_empty()).then_some(spans);
        }
        // A requested cut may contain a mix of intermediate and terminal
        // triangles. A simplification can fill a tiny opening present in
        // the terminal mesh. Allow the same owner's intermediate triangles
        // to represent these handoffs. Never fabricate a connecting cap.
        let terminal = details.len() / 3;
        let mut known = low
            .chunks_exact(3)
            .chain(details.chunks_exact(3))
            .map(|f| key(vertices, f))
            .collect::<BTreeSet<_>>();
        'append: for (i, node) in group.nodes.iter().enumerate().skip(roots) {
            if node.children[1] == 0 {
                continue;
            }
            for face in indices[i].chunks_exact(3) {
                if !known.insert(key(vertices, face)) {
                    continue;
                }
                if assignments.len() >= usize::from(u16::MAX) + 1 {
                    details.truncate(3 * terminal);
                    assignments.truncate(terminal);
                    break 'append;
                }
                details.extend_from_slice(face);
                assignments.push(owners[i]);
            }
        }
        drop(known);
        let mixed = assignments.len() > terminal;
        let (mut candidates, repeated) = apertures::sample(
            vertices,
            &low,
            &details,
            packed,
            &mut self.samples,
            mixed.then_some(&mut self.checks),
        )?;
        let mut seen = low
            .chunks_exact(3)
            .map(|f| key(vertices, f))
            .collect::<BTreeSet<_>>();

        // The raw-byte ceiling is local to this hierarchy. Other objects
        // still share the pass budget, even when transport uses compression.
        // Reserve up to six more KiB for repeated sharp corners. The
        // scene and per-root ceilings are shared with the regular pass.
        let available = self.bytes.min(if repeated {
            116 * 1024
        } else if mixed {
            110 * 1024
        } else {
            96 * 1024
        });
        let mut remaining = available;
        let mut limit = if repeated {
            low.len() / 3
        } else if mixed {
            low.len() * 8 / 25
        } else {
            low.len() / 4
        };
        let mut used = BTreeSet::new();
        while let Some(i) = candidates.next() {
            if remaining < 12 || limit < 3 {
                break;
            }
            let root = assignments[i];
            if allowances[root] < 3 {
                continue;
            }
            let face = &details[3 * i..][..3];
            if seen.contains(&key(vertices, face)) {
                continue;
            }
            let new = face
                .iter()
                .filter(|&v| !packed.contains_key(v) && !used.contains(v))
                .count();
            let bytes = 12 + new * std::mem::size_of::<T>();
            if bytes > remaining {
                continue;
            }
            candidates.cover(i);
            seen.insert(key(vertices, face));
            used.extend(face.iter().copied());
            allowances[root] -= 3;
            limit -= 3;
            remaining -= bytes;
        }
        // Keep one candidate per geometric triangle. Prefer the initial
        // winner so an exchange can never duplicate a coplanar face.
        let allowed = details
            .chunks_exact(3)
            .enumerate()
            .filter_map(|(i, face)| {
                (candidates.eligible(i)
                    && (candidates.selected(i) || seen.insert(key(vertices, face))))
                .then_some(i)
            })
            .collect::<Vec<_>>();
        candidates.improve(
            &details,
            &assignments,
            &allowed,
            packed,
            apertures::Limits {
                indices: &mut allowances,
                bytes: &mut remaining,
                stride: std::mem::size_of::<T>(),
                checks: &mut self.checks,
            },
        );
        self.bytes -= available - remaining;
        let mut extra = vec![vec![]; roots];
        // Seed the cache optimizer with neighboring triangles in source order.
        for i in allowed {
            if candidates.selected(i) {
                extra[assignments[i]].extend_from_slice(&details[3 * i..][..3]);
            }
        }
        if repeated && mixed && self.residual > 0 {
            let mut reserve = self.bytes.min(12 * 1024);
            let before = reserve;
            apertures::Remainder {
                vertices,
                low: &low,
                detail: &details[..3 * terminal],
                owners: &assignments[..terminal],
                packed,
            }
            .supplement(
                &candidates,
                &mut extra,
                apertures::Limits {
                    indices: &mut allowances,
                    bytes: &mut reserve,
                    stride: std::mem::size_of::<T>(),
                    checks: &mut self.residual,
                },
            );
            self.bytes -= before - reserve;
        }
        // Optimize each independently submitted span in a small, local
        // index space. The selected triangles and winding never change.
        for indices in extra.iter_mut().filter(|ids| ids.len() > 3) {
            let mut seen = BTreeMap::new();
            let mut original = Vec::new();
            for v in indices.iter_mut() {
                *v = *seen.entry(*v).or_insert_with(|| {
                    let local = original.len() as u32;
                    original.push(*v);
                    local
                });
            }
            *indices = meshopt::optimize_vertex_cache_fifo(indices, original.len(), 16);
            for v in indices {
                *v = original[*v as usize];
            }
        }
        extra.iter().any(|f| !f.is_empty()).then_some(extra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{CAST, PARENT};

    fn pair() -> (Mesh, Mesh) {
        let mut base = Mesh::default();
        base.cuboid(Vec3::NEG_X, Vec3::ONE, 0x338877);
        base.cuboid(Vec3::X, Vec3::ONE, 0x338877);
        let mut source = base.clone();
        source.cuboid(Vec3::ZERO, Vec3::splat(0.7), 0xf0eaaf);
        (base, source)
    }
    #[test]
    fn optional_contour_support_respects_owner_and_raw_limits() {
        use crate::refinement::{Node, Settings};
        let default = Settings::resolve(&serde_json::json!({})).unwrap().unwrap();
        assert!(!default.contour_support);
        let opt = Settings::resolve(&serde_json::json!({"clustered":{"contourSupport":true}}))
            .unwrap()
            .unwrap();
        assert!(opt.contour_support);
        let (low, _) = pair();
        let mut high = low.clone();
        high.cuboid(vec3(1.504, 0., 0.), vec3(0.008, 0.5, 0.5), 0xf0eaaf);
        let rows = vec![
            low.indices.clone(),
            low.indices.clone(),
            high.indices[low.indices.len()..].to_vec(),
        ];
        let nodes = rows
            .iter()
            .enumerate()
            .map(|(i, row)| Node {
                geometry: [u32::from(i > 0), 0, row.len() as u32],
                children: if i == 0 { [1, 2] } else { [0; 2] },
                ..Node::default()
            })
            .collect();
        let group = Group {
            roots: 1,
            nodes,
            ..Group::default()
        };
        let cook = |b: &mut Support, option: bool| {
            b.forest(&high.verts, &rows, &group, &Default::default(), option)
        };
        let mut ordinary = Support::default();
        assert!(cook(&mut ordinary, false).is_none());
        assert_eq!(ordinary.contour_samples, Support::default().contour_samples);
        let mut budget = Support::default();
        let chosen = cook(&mut budget, true).unwrap();
        assert_eq!(budget.samples, ordinary.samples);
        assert!(budget.contour_samples < ordinary.contour_samples);
        assert_eq!(chosen[0].len(), 3);
        assert!(rows[2].chunks_exact(3).any(|tri| tri == chosen[0]));
        assert_eq!(
            Support::default().bytes - budget.bytes,
            12 + 3 * VERTEX_BYTES
        );
        assert_eq!(chosen, cook(&mut Support::default(), true).unwrap());
        let mut exhausted = Support {
            contour_samples: 1,
            ..Support::default()
        };
        assert!(cook(&mut exhausted, true).is_none());
        assert_eq!(exhausted.bytes, Support::default().bytes);
        assert_eq!(exhausted.samples, ordinary.samples);
        assert_eq!(exhausted.contour_samples, 0);

        // The optional survey extends the committed contour in place.
        // Exhaustion, including a failed probe, cannot remove that prefix.
        let mut short = Support { near_checks: 1, ..Support::default() };
        short.start_asset(1024);
        assert_eq!(cook(&mut short, true).unwrap(), chosen);
        assert_eq!(short.near_checks, 0);
        assert_eq!(short.bytes, budget.bytes);
        let mut close = Support::default();
        close.start_asset(1024);
        let result = cook(&mut close, true).unwrap();
        assert!(result[0].starts_with(&chosen[0]));
        assert!(result[0].len() > chosen[0].len());
        assert!(result[0].len() - chosen[0].len() <= rows[0].len() / 5);
        assert_eq!(close.samples, budget.samples);
        assert_eq!(close.contour_samples, budget.contour_samples);
        let mut all = BTreeSet::new();
        for tri in result[0].chunks_exact(3) {
            assert!(rows[2].chunks_exact(3).any(|source| source == tri));
            assert!(all.insert(key(&high.verts, tri)));
        }
        let vertices = result[0].iter().copied().collect::<BTreeSet<_>>().len();
        assert_eq!(Support::default().spare() - close.spare(),
            vertices * VERTEX_BYTES + result[0].len() * 4);
        assert_eq!(budget.bytes - close.bytes, 1024 - close.near_bytes);
        let checks = close.near_checks;
        close.start_asset(0);
        assert_eq!(close.near_bytes, 0);
        assert_eq!(close.near_checks, checks);
        assert_eq!(close.contour_samples, budget.contour_samples);
    }

    #[test]
    fn actual_source_faces_only_with_an_unmodified_regular_range() {
        let (base, source) = pair();
        let build = || {
            let mut g = Geometry::default();
            g.add(&base, 4321, 4, PARENT | CAST, 100);
            Support::default().protect(&mut g, &source, false);
            g
        };
        let g = build();
        let c = g.clusters[0];
        assert!(c.support_indices() > 0);
        assert_eq!(c.coarse, [0, base.indices.len() as u32, 4321, 4]);
        assert_eq!(c.fine[2] & 255, PARENT | CAST);
        assert_eq!(c.fallback_indices() as usize, g.mesh.indices.len());
        assert!(g.mesh.indices.len() <= source.indices.len());
        assert_eq!(g.mesh.indices[..base.indices.len()], base.indices);
        let actual = |mesh: &Mesh, face: &[u32]| {
            let bytes = |i: u32| bytemuck::cast::<_, [u8; VERTEX_BYTES]>(mesh.verts[i as usize]);
            [bytes(face[0]), bytes(face[1]), bytes(face[2])]
        };
        for face in g.mesh.indices[base.indices.len()..].chunks_exact(3) {
            let triangle = actual(&g.mesh, face);
            assert!(
                source
                    .indices
                    .chunks_exact(3)
                    .any(|f| actual(&source, f) == triangle)
            );
            assert!(
                !base
                    .indices
                    .chunks_exact(3)
                    .any(|f| actual(&base, f) == triangle)
            );
        }
        let (p, data) = g.encode(0, "foundation", 0);
        assert_eq!(data, build().encode(0, "foundation", 0).1);
        Geometry::decode(&p, &data).unwrap();

        // An unrelated range further down the page must never draw the
        // optional source faces as part of its own ordinary geometry.
        let mut mixed = g;
        mixed.add(&base, 4322, 4, PARENT, 100);
        mixed.add(&base, 4323, 4, PARENT, 100);
        let (p, data) = mixed.encode(0, "foundation", 0);
        Geometry::decode(&p, &data).unwrap();
        mixed.clusters[2].coarse[0] = c.coarse[1];
        let (p, data) = mixed.encode(0, "foundation", 0);
        assert!(Geometry::decode(&p, &data).is_err());
    }
    #[test]
    fn only_the_root_that_owns_a_missing_leaf_can_submit_its_faces() {
        use crate::refinement::Node;
        let (low, high) = pair();
        // Two ordinary roots, only the second having a missing centre
        // surface in its children. The first root is already a leaf.
        let split = low.indices.len() / 2;
        let rows = vec![
            low.indices[..split].to_vec(),
            low.indices[split..].to_vec(),
            low.indices[split..].to_vec(),
            high.indices[low.indices.len()..].to_vec(),
        ];
        let nodes = rows
            .iter()
            .enumerate()
            .map(|(i, row)| Node {
                geometry: [u32::from(i >= 2), 0, row.len() as u32],
                children: if i == 1 { [2, 2] } else { [0; 2] },
                ..Node::default()
            })
            .collect();
        let group = Group {
            roots: 2,
            nodes,
            ..Group::default()
        };
        let output = Support::default()
            .forest(&high.verts, &rows, &group, &Default::default(), false)
            .unwrap();
        assert!(output[0].is_empty());
        assert!(!output[1].is_empty());
        assert!(output[1].len() <= rows[3].len().min(low.indices.len() / 4));
        for face in output[1].chunks_exact(3) {
            assert!(rows[3].chunks_exact(3).any(|candidate| face == candidate));
        }
    }
    #[test]
    fn empty_budgets_leave_the_original_draw_untouched() {
        let (low, high) = pair();
        let mut base = Geometry::default();
        base.add(&low, 4321, 4, PARENT | CAST, 100);
        for mut guard in [
            Support {
                bytes: 0,
                ..Support::default()
            },
            Support {
                samples: 1,
                ..Support::default()
            },
            Support {
                candidates: 0,
                ..Support::default()
            },
        ] {
            guard.protect(&mut base, &high, false);
            assert_eq!(base.clusters[0].support_indices(), 0);
            assert_eq!(base.mesh.indices, low.indices);
        }
    }

    #[test]
    fn a_mixed_cut_can_use_exact_intermediate_and_terminal_triangles() {
        use crate::refinement::Node;
        let (low, mut high) = pair();
        let first = low.indices.len();
        let middle = high.indices.len();
        high.cuboid(Vec3::Y, Vec3::splat(0.7), 0x87ffee);

        // Two children are the center addendum and an intermediate
        // simplification. The latter owns two terminal children and
        // shows a different lobe during the transition.
        let rows = vec![
            low.indices.clone(),
            high.indices[first..middle].to_vec(),
            high.indices[middle..].to_vec(),
            low.indices[..first / 2].to_vec(),
            low.indices[first / 2..].to_vec(),
        ];
        let nodes = rows
            .iter()
            .enumerate()
            .map(|(i, row)| Node {
                geometry: [
                    match i {
                        0 => 0,
                        1 | 2 => 1,
                        _ => 2,
                    },
                    0,
                    row.len() as u32,
                ],
                children: match i {
                    0 => [1, 2],
                    2 => [3, 2],
                    _ => [0; 2],
                },
                ..Node::default()
            })
            .collect();
        let g = Group {
            roots: 1,
            nodes,
            ..Group::default()
        };
        let out = Support::default()
            .forest(&high.verts, &rows, &g, &Default::default(), false)
            .unwrap();
        assert_eq!(out.len(), 1);
        assert!(out[0].len() + first <= g.capacity());
        for source in [&rows[1], &rows[2]] {
            assert!(
                out[0]
                    .chunks_exact(3)
                    .any(|f| source.chunks_exact(3).any(|t| t == f))
            );
        }
        for f in out[0].chunks_exact(3) {
            assert!(high.indices[first..].chunks_exact(3).any(|t| t == f));
        }
    }
}
