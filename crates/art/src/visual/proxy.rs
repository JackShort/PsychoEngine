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
    boxes(cells, dims, lo, upper, size)
}
#[cfg(test)]
mod tests {
    use super::*;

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
