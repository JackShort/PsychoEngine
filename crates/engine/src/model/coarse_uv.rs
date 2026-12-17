//! A permissive collapse may join distant atlas charts through a shared
//! position. Detect new, severe stretching before accepting the startup mesh.
use super::{ModelVertex, MorphDelta, RawPiece};
use glam::{DVec2, DVec3};

#[derive(Default)]
pub(super) struct Coverage {
    pub(super) area: f64,
    stretched: f64,
}
impl Coverage {
    pub(super) fn measure(v: &[ModelVertex], indices: &[u32]) -> Self {
        let mut total = Self::default();
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| &v[i as usize]);
            let [p, q, r] = [a, b, c].map(|v| DVec3::from(v.pos.map(f64::from)));
            let [s, t, u] = [a, b, c].map(|v| DVec2::from(v.uv.map(f64::from)));
            let (x, y) = (q - p, r - p);
            let (a, b) = (t - s, u - s);
            let area = x.cross(y).length();
            total.area += area;
            // The tangent-to-UV Jacobian has singular-value ratio k. Its
            // squared Frobenius norm divided by |det| is k + 1/k. Cancel
            // the common area factor, so scale, mirroring and tiling don't
            // matter. A flat UV triangle counts as collapsed on a real face.
            let trace = x.length_squared() * b.length_squared()
                + y.length_squared() * a.length_squared()
                - 2. * x.dot(y) * a.dot(b);
            let det = area * a.perp_dot(b).abs();
            if det == 0. || trace > 10.1 * det {
                total.stretched += area;
            }
        }
        total
    }
    pub(super) fn ratio(&self) -> f64 {
        if self.area == 0. {
            0.
        } else {
            self.stretched / self.area
        }
    }
}

/// Keep the original path for healthy, untextured or intentionally stretched
/// sources. Only retry if reduction damaged at least half a percent of the
/// surface. The conservative pass respects split vertices and retains islands.
pub(super) fn guard(
    piece: &RawPiece,
    old: Vec<u32>,
    budget: usize,
    retry: impl FnOnce() -> Vec<u32>,
) -> Vec<u32> {
    const MARGIN: f64 = 0.005;
    let v = &piece.vertices;
    let previous = Coverage::measure(v, &old);
    if previous.ratio() < MARGIN {
        return old;
    }
    let source = Coverage::measure(v, &piece.indices);
    if previous.ratio() < source.ratio() + MARGIN {
        return old;
    }
    let next = retry();
    // A fragmented input can prevent any seam-safe collapse. Retain the
    // streaming split, cap startup bytes and never inflate triangle targets.
    if next.is_empty() || next.len() > budget || next.len() >= piece.indices.len() {
        return old;
    }
    let quality = Coverage::measure(v, &next);
    if quality.area == 0.
        || quality.ratio() + MARGIN > previous.ratio()
        || (quality.area - source.area).abs()
            > (previous.area - source.area).abs() + 0.01 * source.area
    {
        return old;
    }
    let stride = size_of::<ModelVertex>() + piece.targets.len() * size_of::<MorphDelta>();
    let bytes = |indices: &[u32]| {
        let mut used = vec![false; v.len()];
        for &id in indices {
            used[id as usize] = true;
        }
        let vertices = used.into_iter().filter(|used| *used).count();
        vertices * stride + size_of_val(indices)
    };
    // Bound additional vertex, morph and index payload to 25% before compression.
    if bytes(&next) * 4 > bytes(&old) * 5 {
        old
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::super::reduce;
    use super::*;
    use glam::{Vec2, Vec3};

    // The square has a centre vertex. A second copy of its first corner
    // starts another chart, allowing a synthetic seam-crossing reduction.
    fn square() -> RawPiece {
        let mut p = RawPiece::default();
        p.material.texture = Some(0);
        for (x, y) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.), (0.5, 0.5)] {
            p.vertices.push(ModelVertex::new(
                Vec3::new(x, y, 0.),
                Vec3::Z,
                Vec2::new(x, y),
            ));
        }
        let mut other = p.vertices[0];
        other.uv = [50., 50.];
        p.vertices.push(other);
        p.indices = vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4];
        p
    }

    #[test]
    fn scale_mirror_and_area_weighting() {
        let mut p = square();
        let damaged = vec![5, 1, 2, 0, 2, 3];
        assert_eq!(Coverage::measure(&p.vertices, &damaged).ratio(), 0.5);
        for vertex in &mut p.vertices {
            vertex.uv = [vertex.uv[0] * -8. + 17., vertex.uv[1] * 8. + 3.];
            vertex.pos = vertex.pos.map(|x| x * 0.001);
        }
        assert_eq!(Coverage::measure(&p.vertices, &p.indices).ratio(), 0.);
        assert_eq!(Coverage::measure(&p.vertices, &damaged).ratio(), 0.5);
        p.vertices[5].uv = p.vertices[1].uv;
        assert_eq!(Coverage::measure(&p.vertices, &damaged).ratio(), 0.5);
        assert_eq!(Coverage::measure(&p.vertices, &[0, 0, 0]).ratio(), 0.);
    }
    #[test]
    fn keep_authored_mapping_and_preserve_healthy_results() {
        let mut p = square();
        let healthy = vec![0, 1, 2, 0, 2, 3];
        assert_eq!(guard(&p, healthy.clone(), 6, || panic!("healthy")), healthy);
        for vertex in &mut p.vertices {
            vertex.uv[0] *= 32.;
        }
        assert_eq!(
            guard(&p, healthy.clone(), 6, || panic!("authored")),
            healthy
        );
    }
    #[test]
    fn refuse_holes_unreduced_and_overbudget_variants() {
        let p = square();
        let bad = vec![5, 1, 2, 0, 2, 3];
        let good = vec![0, 1, 2, 0, 2, 3];
        assert_eq!(guard(&p, bad.clone(), 6, || good.clone()), good);
        for refused in [
            vec![],
            vec![0, 1, 2],
            p.indices.clone(),
            vec![0, 1, 4, 1, 2, 4, 0, 2, 3],
            bad.clone(),
        ] {
            assert_eq!(guard(&p, bad.clone(), 6, || refused), bad);
        }
    }

    #[test]
    fn retain_page_split_and_startup_payload_budget() {
        let mut p = square();
        let bad = vec![5, 1, 2, 5, 2, 3];
        // Retaining the full-resolution array would suppress the detail page.
        assert_eq!(guard(&p, bad.clone(), 12, || p.indices.clone()), bad);
        // A second UV chart covers the same area with six unique vertices
        // instead of four, exceeding the byte budget at the same face count.
        p.vertices.extend([p.vertices[0], p.vertices[2]]);
        let split = vec![0, 1, 2, 6, 7, 3];
        assert_eq!(Coverage::measure(&p.vertices, &split).ratio(), 0.);
        assert_eq!(guard(&p, bad.clone(), 6, || split), bad);
    }

    #[test]
    fn textured_coarse_strip_preserves_chart_boundaries() {
        // Repeated, discontinuous texture charts on a connected curved strip.
        // The strict pass can still meet its triangle budget without splitting
        // the detailed version or changing UVs, normals or vertex bindings.
        let mut p = RawPiece::default();
        for band in 0..8 {
            let start = p.vertices.len() as u32;
            for row in 0..=12 {
                for col in 0..=4 {
                    let u = (band * 4 + col) as f32 / 32.;
                    let v = row as f32 / 12.;
                    let h = (u * 16.).sin() * (v * 4.).cos() * 0.025;
                    let uv =
                        Vec2::new(col as f32 / 32. + if band % 2 == 0 { 0. } else { 0.875 }, v);
                    p.vertices
                        .push(ModelVertex::new(Vec3::new(u, v, h), Vec3::Z, uv));
                    if row > 0 && col > 0 {
                        let i = start + row * 5 + col;
                        p.indices.extend([i - 6, i - 5, i, i - 6, i, i - 1]);
                    }
                }
            }
        }
        let ordinary = reduce(&p, 128, true).unwrap();
        let baseline = Coverage::measure(&ordinary.vertices, &ordinary.indices).ratio();
        p.material.texture = Some(0);
        let guarded = reduce(&p, 128, true).unwrap();
        let quality = Coverage::measure(&guarded.vertices, &guarded.indices).ratio();
        assert!(
            baseline > 0.005 && quality < 0.005,
            "{baseline} -> {quality}"
        );
        assert!(guarded.indices.len() <= 128 * 3 && guarded.indices.len() < p.indices.len());
        assert_eq!(guarded.material, p.material);
        for vertex in &guarded.vertices {
            assert!(
                p.vertices
                    .iter()
                    .any(|v| bytemuck::bytes_of(v) == bytemuck::bytes_of(vertex))
            );
        }
        let fine = reduce(&p, 128, false).unwrap();
        p.material.texture = None;
        assert_eq!(fine.indices, reduce(&p, 128, false).unwrap().indices);
        p.material.emissive_map = Some(1);
        assert_eq!(guarded.indices, reduce(&p, 128, true).unwrap().indices);
    }
}
