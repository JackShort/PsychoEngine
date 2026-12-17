//! Conservative model-local occluders for the DDGI acceleration structure.
//! Splitting an arch or a room at cook time keeps its openings permeable to
//! indirect light. Rigid parts can move without voxelizing again at runtime.
use super::*;

const RES: usize = 6;
const CELLS: usize = RES * RES * RES;
type Box3 = [[f32; 3]; 2];

#[derive(Clone, Copy)]
struct Cell {
    lo: Vec3,
    hi: Vec3,
}
impl Cell {
    const EMPTY: Self = Self {
        lo: Vec3::splat(f32::INFINITY),
        hi: Vec3::splat(f32::NEG_INFINITY),
    };
    fn active(self) -> bool {
        self.lo.x <= self.hi.x
    }
    fn union(&mut self, b: Self) {
        self.lo = self.lo.min(b.lo);
        self.hi = self.hi.max(b.hi);
    }
}
fn index([x, y, z]: [usize; 3]) -> usize {
    x + RES * (y + RES * z)
}
fn grid(lo: [usize; 3], hi: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (lo[2]..hi[2])
        .flat_map(move |z| (lo[1]..hi[1]).flat_map(move |y| (lo[0]..hi[0]).map(move |x| [x, y, z])))
}

/// AABB axes are implicit in the loop bounds. The remaining separating
/// axes are the triangle normal and its edges crossed with the grid axes.
fn raster(cells: &mut [Cell; CELLS], dims: [usize; 3], points: [Vec3; 3]) {
    let [a, b, c] = points;
    let lo = a.min(b).min(c);
    let hi = a.max(b).max(c);
    let cell = |v: Vec3| std::array::from_fn(|i| (v[i].floor() as usize).min(dims[i] - 1));
    let first = cell(lo);
    let end = cell(hi).map(|i| i + 1);
    let mut axes = [Vec3::ZERO; 10];
    axes[0] = (b - a).cross(c - a);
    for (i, e) in [b - a, c - b, a - c].into_iter().enumerate() {
        axes[1 + i * 3] = e.cross(Vec3::X);
        axes[2 + i * 3] = e.cross(Vec3::Y);
        axes[3 + i * 3] = e.cross(Vec3::Z);
    }
    let intervals = axes.map(|n| {
        let p = n.dot(a);
        let q = n.dot(b);
        let r = n.dot(c);
        let radius = n.abs().element_sum() * 0.5 + 0.00001;
        (n, p.min(q).min(r) - radius, p.max(q).max(r) + radius)
    });
    for xyz in grid(first, end) {
        let origin = Vec3::from_array(xyz.map(|n| n as f32));
        let center = origin + Vec3::splat(0.5);
        if intervals.iter().all(|&(n, min, max)| {
            let d = n.dot(center);
            d >= min && d <= max
        }) {
            cells[index(xyz)].union(Cell {
                lo: lo.max(origin),
                hi: hi.min(origin + Vec3::ONE),
            });
        }
    }
}

/// Merge adjacent occupied cells into boxes and tighten each box to the
/// clipped triangle extents. Reject excessively fragmented approximations.
fn boxes(
    mut cells: [Cell; CELLS],
    dims: [usize; 3],
    origin: Vec3,
    upper: Vec3,
    size: Vec3,
) -> Vec<Box3> {
    let limit = Vec3::from_array(dims.map(|n| n as f32));
    let unproject = |p: Vec3| {
        let point = (origin + size * p).clamp(origin, upper);
        Vec3::select(p.cmpeq(limit), upper, point).to_array()
    };
    let mut out = vec![];
    for start in grid([0; 3], dims) {
        if !cells[index(start)].active() {
            continue;
        }
        if out.len() == MAX_PROXY_BOXES {
            return vec![];
        }
        let mut end = start.map(|n| n + 1);
        for axis in 0..3 {
            while end[axis] < dims[axis] {
                let mut slice = start;
                slice[axis] = end[axis];
                let mut next = end;
                next[axis] += 1;
                if !grid(slice, next).all(|i| cells[index(i)].active()) {
                    break;
                }
                end = next;
            }
        }
        let mut box3 = Cell::EMPTY;
        for i in grid(start, end) {
            let cell = &mut cells[index(i)];
            box3.union(*cell);
            *cell = Cell::EMPTY;
        }
        out.push([unproject(box3.lo), unproject(box3.hi)]);
    }
    if out.len() == 1 {
        out.clear();
    }
    out
}
pub(super) fn build(piece: &Piece, g: &Stream, [first, count]: [u32; 2]) -> Vec<Box3> {
    if count < 6 || piece.skin.is_some() || piece.material.blend {
        return vec![];
    }
    let lo = Vec3::from_array(piece.min);
    let upper = Vec3::from_array(piece.max);
    let extent = upper - lo;
    let largest = extent.max_element();
    if largest < 1e-7 {
        return vec![];
    }
    let dims = extent
        .to_array()
        .map(|n| ((n / largest * RES as f32).ceil() as usize).clamp(1, RES));
    let limit = Vec3::from_array(dims.map(|n| n as f32));
    let size = extent / limit;
    let inv = Vec3::ONE / size.max(Vec3::splat(1e-12));
    let mut cells = [Cell::EMPTY; CELLS];
    for tri in g.indices[first as usize..][..count as usize].chunks_exact(3) {
        // A reciprocal can place a maximum one ULP outside the last cell.
        // Preserve the exact grid boundary in both directions, including
        // flat faces and zero-width axes. Clip before testing occupancy.
        let points = [tri[0], tri[1], tri[2]].map(|k| {
            let p = Vec3::from_array(g.vertices[k as usize].pos);
            let projected = ((p - lo) * inv).clamp(Vec3::ZERO, limit);
            Vec3::select(p.cmpeq(upper) & extent.cmpgt(Vec3::ZERO), limit, projected)
        });
        raster(&mut cells, dims, points);
    }
    let merged = boxes(cells, dims, lo, upper, size);
    if merged.is_empty() && largest.is_finite() && piece.morph.is_none() {
        let indices = &g.indices[first as usize..][..count as usize];
        return sections(lo, upper, g, indices);
    }
    merged
}

/// A thin, curved part can occupy every cell in a 6×1×1 grid even though
/// rays can pass through most of its bounds. For a single merged box,
/// measure the actual cross sections and keep the split only when it
/// removes substantial empty volume. The fixed slab count also bounds the
/// work for triangles that span the entire length.
fn sections(lo: Vec3, hi: Vec3, g: &Stream, indices: &[u32]) -> Vec<Box3> {
    const N: usize = 8;
    let d = hi - lo;
    let axis = d.max_position();
    let extent = d[axis];
    let short = [d[(axis + 1) % 3], d[(axis + 2) % 3]];
    if short[0].max(short[1]) > 0.5 * extent || short[0].min(short[1]) > 0.25 * extent {
        return vec![];
    }
    let cuts: [f32; N + 1] = std::array::from_fn(|i| match i {
        0 => lo[axis],
        N => hi[axis],
        _ => (lo[axis] + extent * (i as f32 / N as f32)).clamp(lo[axis], hi[axis]),
    });
    let mut bins = [Cell::EMPTY; N];
    for tri in indices.chunks_exact(3) {
        let points = [tri[0], tri[1], tri[2]]
            .map(|j| Vec3::from_array(g.vertices[j as usize].pos).clamp(lo, hi));
        for (i, p) in points.into_iter().enumerate() {
            let k = (cuts.partition_point(|&edge| edge <= p[axis]) - 1).min(N - 1);
            bins[k].union(Cell { lo: p, hi: p });
            let q = points[(i + 1) % 3];
            let (a, b) = if p[axis] < q[axis] { (p, q) } else { (q, p) };
            if a[axis] == b[axis] {
                continue;
            }
            let begin = cuts.partition_point(|&cut| cut < a[axis]).max(1);
            let end = cuts.partition_point(|&cut| cut <= b[axis]).min(N);
            // Extrema of a triangle clipped to a slab are its original
            // vertices and the intersections of its edges with each plane.
            for j in begin..end {
                let x = cuts[j];
                let t = (x - a[axis]) / (b[axis] - a[axis]);
                let mut p = if x == a[axis] {
                    a
                } else if x == b[axis] {
                    b
                } else {
                    a.lerp(b, t).clamp(lo, hi)
                };
                p[axis] = x;
                let at = Cell { lo: p, hi: p };
                bins[j - 1].union(at);
                bins[j].union(at);
            }
        }
    }
    // The thin-axis floor makes this a projected area test for flat
    // ribbons and prevents splitting uniform flat boards and beams.
    let weight = |d: Vec3| (d / extent).max(Vec3::splat(0.002)).element_product();
    let volume: f32 = bins
        .iter()
        .filter(|s| s.active())
        .map(|s| weight(s.hi - s.lo))
        .sum();
    if volume >= 0.55 * weight(d) {
        return vec![];
    }
    let mut out: Vec<_> = bins
        .iter()
        .filter(|s| s.active())
        .map(|s| [s.lo.to_array(), s.hi.to_array()])
        .collect();
    if out.len() < 2 {
        out.clear();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bent_strips_keep_their_interior_open_to_light() {
        // The whole curved strip fills a 6 x 1 x 1 grid. There are no
        // authored vertices near most of the internal cut planes.
        for axis in 0..3 {
            let mut stream = Stream::default();
            let pose = |x, y, z| {
                let mut p = [x, y, z];
                p.swap(0, axis);
                Vec3::from_array(p)
            };
            for (x, y, z) in [(-8., 1.5, 0.1), (0.375, 0., 2.), (8., 1.5, 0.1)] {
                for offset in [0., 0.24] {
                    stream.vertices.push(ModelVertex {
                        pos: pose(x, y + offset, z).to_array(),
                        ..Default::default()
                    });
                }
            }
            stream.indices.extend([0, 2, 1, 1, 2, 3, 2, 4, 3, 3, 4, 5]);
            let piece = Piece::measure(&stream, 0).unwrap();
            let boxes = build(&piece, &stream, [0, 12]);
            assert!((2..=MAX_PROXY_BOXES).contains(&boxes.len()));
            let contains = |point: Vec3, epsilon: f32| {
                boxes.iter().any(|&[lo, hi]| {
                    point
                        .cmpge(Vec3::from_array(lo) - Vec3::splat(epsilon))
                        .all()
                        && point
                            .cmple(Vec3::from_array(hi) + Vec3::splat(epsilon))
                            .all()
                })
            };
            for (k, edge) in [(0, 2), (2, 4)] {
                for step in 0..=256 {
                    let f = step as f32 / 256.;
                    for side in 0..=1 {
                        let point = |i: usize| Vec3::from_array(stream.vertices[i + side].pos);
                        assert!(contains(point(k).lerp(point(edge), f), 1e-5));
                    }
                }
            }
            for i in 0..=10 {
                assert!(!contains(pose(0., 1. + 0.06 * i as f32, 0.3), 0.));
            }
            stream.indices.reverse();
            assert_eq!(boxes, build(&piece, &stream, [0, 12]));
        }
    }

    #[test]
    fn uniformly_filled_long_faces_keep_the_one_box_path() {
        for height in [0., 0.15] {
            let mut stream = Stream::default();
            for x in [-6., 6.] {
                for z in [-0.25, 0.25] {
                    stream.vertices.push(ModelVertex {
                        pos: [x, if z < 0. { 0. } else { height }, z],
                        ..Default::default()
                    });
                }
            }
            stream.indices.extend([0, 2, 1, 1, 2, 3]);
            let piece = Piece::measure(&stream, 0).unwrap();
            assert!(build(&piece, &stream, [0, 6]).is_empty());
        }
    }

    #[test]
    fn opposing_planar_faces_on_grid_limits_have_ordered_bounds() {
        // The 0.65 m span multiplied by the reciprocal of its third
        // rounds to 3.000000238. A flat face at that limit should keep
        // exactly the model's upper endpoint on any axis.
        for axis in 0..3 {
            let mut stream = Stream::default();
            for height in [-0.325, 0.325] {
                for mut pos in [
                    [-0.68, height, -0.2],
                    [0.68, height, -0.2],
                    [0., height, 0.2],
                ] {
                    pos.swap(1, axis);
                    stream.indices.push(stream.vertices.len() as u32);
                    stream.vertices.push(ModelVertex {
                        pos,
                        ..Default::default()
                    });
                }
            }
            let piece = Piece::measure(&stream, 0).unwrap();
            let cells = build(&piece, &stream, [0, 6]);
            assert!(!cells.is_empty());
            for [lo, hi] in &cells {
                for i in 0..3 {
                    assert!(
                        piece.min[i] <= lo[i] && lo[i] <= hi[i] && hi[i] <= piece.max[i],
                        "axis {axis} at {i}: {lo:?}–{hi:?}"
                    );
                }
            }
            for plane in [piece.min[axis], piece.max[axis]] {
                assert!(
                    cells
                        .iter()
                        .any(|[lo, hi]| lo[axis] == plane && hi[axis] == plane),
                    "missing face at {axis}={plane}, boxes {cells:?}"
                );
            }
        }
    }
}
