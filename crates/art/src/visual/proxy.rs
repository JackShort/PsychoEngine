//! Conservative model-local occluders for the DDGI acceleration structure.
//! Splitting an arch or a room at cook time keeps its openings permeable to
//! indirect light. Rigid parts can move without voxelizing again at runtime.
use super::*;
use glam::{Vec3Swizzles, vec2};

/// Cells along the longest side, or half as many where a mesh fills too many.
const RES: usize = 16;
const MOST_CELLS: usize = 640;
/// Metres of ground below the surface of mesh terrain that count as solid.
const SKIN: f32 = 1.5;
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
fn index([x, y, z]: [usize; 3], dims: [usize; 3]) -> usize {
    x + dims[0] * (y + dims[1] * z)
}
fn grid(lo: [usize; 3], hi: [usize; 3]) -> impl Iterator<Item = [usize; 3]> {
    (lo[2]..hi[2])
        .flat_map(move |z| (lo[1]..hi[1]).flat_map(move |y| (lo[0]..hi[0]).map(move |x| [x, y, z])))
}

/// AABB axes are implicit in the loop bounds. The remaining separating
/// axes are the triangle normal and its edges crossed with the grid axes.
fn raster(
    cells: &mut [Cell],
    dims: [usize; 3],
    points: [Vec3; 3],
    mut seen: impl FnMut(usize, f32),
) {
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
            seen(index(xyz, dims), lo.y.max(origin.y));
            cells[index(xyz, dims)].union(Cell {
                lo: lo.max(origin),
                hi: hi.min(origin + Vec3::ONE),
            });
        }
    }
}

/// A box on the way to a join, with the area of the ground it stands for and
/// that area times the ground's height and its square.
#[derive(Clone, Copy)]
struct Part {
    cell: Cell,
    ground: Vec3,
}
impl Part {
    fn join(mut self, other: Self) -> Self {
        self.cell.union(other.cell);
        self.ground += other.ground;
        self
    }
    /// What it takes away from the light: the volume it fills, some of its
    /// surface for flat boxes, how deep it buries ground, and what it covers
    /// that is no ground.
    fn cost(&self, [thin, open]: [f32; 2]) -> f32 {
        let d = self.cell.hi - self.cell.lo;
        let top = self.cell.hi.y;
        let buried = self.ground.dot(Vec3::new(top * top, -2. * top, 1.));
        d.element_product()
            + thin * (d.x * d.y + d.y * d.z + d.z * d.x)
            + buried.max(0.)
            + open * (d.x * d.z - self.ground.x).max(0.)
    }
}
/// Join boxes until they fit the budget, always the pair whose common box
/// costs the least more. Past that, only joins that cost next to nothing go
/// on, so a wall stays as thin as it is and an opening stays open.
fn join(mut parts: Vec<Part>, whole: Cell, ground: bool) -> Vec<Cell> {
    let extent = whole.hi - whole.lo;
    // Ground that a box adds where there is none counts as four metres
    // deep, so it doesn't put a lid on a cave or fill a room.
    let weights = [extent.max_element() * 0.02, if ground { 16. } else { 0. }];
    let most = Part {
        cell: whole,
        ground: Vec3::ZERO,
    }
    .cost(weights);
    let slack = most * 0.004;
    let mut costs: Vec<f32> = parts.iter().map(|p| p.cost(weights)).collect();
    let nearest = |parts: &[Part], costs: &[f32], i: usize| {
        let mut best = (f32::INFINITY, i);
        for j in 0..parts.len() {
            if j != i {
                let adds = parts[i].join(parts[j]).cost(weights) - costs[i] - costs[j];
                if adds < best.0 {
                    best = (adds, j);
                }
            }
        }
        best
    };
    let mut best: Vec<(f32, usize)> = (0..parts.len())
        .map(|i| nearest(&parts, &costs, i))
        .collect();
    while parts.len() > 1 {
        let i = (0..parts.len())
            .min_by(|&a, &b| best[a].0.total_cmp(&best[b].0))
            .unwrap_or(0);
        let (adds, j) = best[i];
        if parts.len() <= MAX_PROXY_BOXES && adds > slack {
            break;
        }
        let (i, j) = (i.min(j), i.max(j));
        parts[i] = parts[i].join(parts[j]);
        costs[i] = parts[i].cost(weights);
        let last = parts.len() - 1;
        parts.swap_remove(j);
        costs.swap_remove(j);
        best.swap_remove(j);
        for k in 0..parts.len() {
            if k == i || best[k].1 == i || best[k].1 == j {
                best[k] = nearest(&parts, &costs, k);
                continue;
            }
            if best[k].1 == last {
                best[k].1 = j;
            }
            let adds = parts[k].join(parts[i]).cost(weights) - costs[k] - costs[i];
            if adds < best[k].0 {
                best[k] = (adds, i);
            }
        }
    }
    // Boxes that together save nearly nothing aren't worth their nodes.
    if !ground && (parts.len() == 1 || costs.iter().sum::<f32>() > most * 0.9) {
        parts.clear();
    }
    parts.into_iter().map(|p| p.cell).collect()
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
    let indices = &g.indices[first as usize..][..count as usize];
    let mut merged = vec![];
    let ground = piece.material.vertex_layers.is_some();
    for res in [RES, RES / 2] {
        let cells = occupied(g, indices, lo, upper, res, ground);
        if cells.len() <= MOST_CELLS {
            merged = join(cells, Cell { lo, hi: upper }, ground);
            break;
        }
    }
    if merged.is_empty() && largest.is_finite() && piece.morph.is_none() {
        return sections(lo, upper, g, indices);
    }
    merged
        .into_iter()
        .map(|b| [b.lo.to_array(), b.hi.to_array()])
        .collect()
}
/// The cells of a grid over a mesh that hold some of it, each as the box of
/// its triangles' extents. Below `ground` is solid down to the next surface.
fn occupied(
    g: &Stream,
    indices: &[u32],
    lo: Vec3,
    upper: Vec3,
    res: usize,
    ground: bool,
) -> Vec<Part> {
    let extent = upper - lo;
    let dims = extent
        .to_array()
        .map(|n| ((n / extent.max_element() * res as f32).ceil() as usize).clamp(1, res));
    let limit = Vec3::from_array(dims.map(|n| n as f32));
    let size = extent / limit;
    let inv = Vec3::ONE / size.max(Vec3::splat(1e-12));
    // A floor and the wall beside it often share a cell. Each axis that
    // triangles face has cells of its own, so both stay flat.
    let layer = dims[0] * dims[1] * dims[2];
    let mut cells = vec![Cell::EMPTY; layer * 3];
    // Lowest surface of a cell, whether it faces up, and which of 4×4 points
    // seen from above it covers.
    let mut feet = vec![(f32::MAX, false, 0u16); if ground { layer } else { 0 }];
    for tri in indices.chunks_exact(3) {
        // A reciprocal can place a maximum one ULP outside the last cell.
        // Preserve the exact grid boundary in both directions, including
        // flat faces and zero-width axes. Clip before testing occupancy.
        let points = [tri[0], tri[1], tri[2]].map(|k| {
            let p = Vec3::from_array(g.vertices[k as usize].pos);
            let projected = ((p - lo) * inv).clamp(Vec3::ZERO, limit);
            Vec3::select(p.cmpeq(upper) & extent.cmpgt(Vec3::ZERO), limit, projected)
        });
        let [a, b, c] =
            [tri[0], tri[1], tri[2]].map(|k| Vec3::from_array(g.vertices[k as usize].pos));
        let facing = (b - a).cross(c - a).abs();
        // Slopes up to 45 degrees count as ground.
        let axis = if facing.y >= facing.x.max(facing.z) {
            0
        } else if facing.x >= facing.z {
            1
        } else {
            2
        };
        raster(
            &mut cells[axis * layer..][..layer],
            dims,
            points,
            |i, foot| {
                let normal = tri
                    .iter()
                    .map(|&k| g.vertices[k as usize].normal[1] as i32)
                    .sum::<i32>();
                if ground && axis == 0 {
                    if foot < feet[i].0 {
                        (feet[i].0, feet[i].1) = (foot, normal > 0);
                    }
                    let corner = vec2((i % dims[0]) as f32, (i / dims[0] / dims[1]) as f32);
                    let [a, b, c] = points.map(|p| p.xz() - corner);
                    for k in 0..16 {
                        let p = vec2((k % 4) as f32 + 0.5, (k / 4) as f32 + 0.5) / 4.;
                        let side = [(a, b), (b, c), (c, a)].map(|(a, b)| (b - a).perp_dot(p - a));
                        if side.iter().all(|&s| s >= 0.) || side.iter().all(|&s| s <= 0.) {
                            feet[i].2 |= 1 << k;
                        }
                    }
                }
            },
        );
    }
    let unproject = |p: Vec3| Vec3::select(p.cmpeq(limit), upper, (lo + size * p).clamp(lo, upper));
    let (mut out, mut layers) = (vec![], vec![]);
    for (i, cell) in cells.iter().enumerate().filter(|(_, c)| c.active()) {
        let mut b = Cell {
            lo: unproject(cell.lo),
            hi: unproject(cell.hi),
        };
        let mut open = Vec3::ZERO;
        if feet.get(i).is_some_and(|f| f.1) {
            let (d, y) = (b.hi - b.lo, (b.hi.y + b.lo.y) * 0.5);
            let share = feet[i].2.count_ones();
            // A narrow lip around a hole would close it.
            if share < 3 {
                continue;
            }
            open = (size.x * size.z * share as f32 / 16.).min(d.x * d.z) * Vec3::new(1., y, y * y);
            // The next surface of the column below, such as a cave's ceiling.
            let below = (0..i / dims[0] % dims[1])
                .rev()
                .map(|y| cells[i % dims[0] + dims[0] * (y + dims[1] * (i / dims[0] / dims[1]))])
                .find(|c| c.active());
            b.lo.y = (b.lo.y - SKIN)
                .max(below.map_or(f32::MIN, |c| unproject(c.hi).y))
                .min(b.lo.y);
        }
        out.push(Part {
            cell: b,
            ground: open,
        });
        layers.push(i / layer);
    }
    if !ground {
        // The top of a wall lies within the cells of its sides. On its own it
        // would be joined into a sheet that juts out over the room.
        let mut k = 0;
        while k < out.len() {
            let Cell { lo, hi } = out[k].cell;
            let covered = grid([0; 3], [4; 3]).filter(|at| {
                let p = lo + (hi - lo) * (Vec3::from_array(at.map(|n| n as f32)) + 0.5) / 4.;
                out.iter().zip(&layers).any(|(o, &l)| {
                    l != layers[k] && p.cmpge(o.cell.lo).all() && p.cmple(o.cell.hi).all()
                })
            });
            if covered.count() >= 48 {
                out.swap_remove(k);
                layers.swap_remove(k);
            } else {
                k += 1;
            }
        }
    }
    out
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
    fn ground_keeps_its_holes_open_to_light() {
        // A piece of terrain of 64 m with a hole that ends a little past the
        // borders of the cells, its sides and its floor.
        let mut stream = Stream::default();
        let mut quad = |p: [[f32; 3]; 4], normal| {
            let k = stream.vertices.len() as u32;
            stream.vertices.extend(p.map(|pos| ModelVertex {
                pos,
                normal,
                ..Default::default()
            }));
            stream.indices.extend([k, k + 1, k + 2, k, k + 2, k + 3]);
        };
        let up = [0, 127, 0, 0];
        let flat = |x0, x1, z0, z1, y| [[x0, y, z0], [x0, y, z1], [x1, y, z1], [x1, y, z0]];
        let (a, b) = (-11.85, -4.15);
        for (x0, x1, z0, z1) in [
            (-32., 32., -32., a),
            (-32., 32., b, 32.),
            (-32., a, a, b),
            (b, 32., a, b),
        ] {
            quad(flat(x0, x1, z0, z1, 0.), up);
        }
        quad(flat(a, b, a, b, -5.), up);
        for (p, q) in [
            ([a, a], [a, b]),
            ([b, a], [b, b]),
            ([a, a], [b, a]),
            ([a, b], [b, b]),
        ] {
            quad(
                [
                    [p[0], 0., p[1]],
                    [q[0], 0., q[1]],
                    [q[0], -5., q[1]],
                    [p[0], -5., p[1]],
                ],
                [127, 0, 0, 0],
            );
        }
        let mut piece = Piece {
            min: [-32., -5., -32.],
            max: [32., 0., 32.],
            ..Default::default()
        };
        piece.material.vertex_layers = Some(Default::default());
        let boxes = build(&piece, &stream, [0, stream.indices.len() as u32]);
        let solid = |p: [f32; 3]| {
            boxes
                .iter()
                .any(|b| (0..3).all(|i| b[0][i] <= p[i] && p[i] <= b[1][i]))
        };
        assert!(boxes.len() <= MAX_PROXY_BOXES);
        for (x, z) in [(-8., -8.), (-11., -11.), (-5., -9.)] {
            assert!(
                ![0.1, -0.1, -1., -3., -4.9]
                    .iter()
                    .any(|&y| solid([x, y, z])),
                "{boxes:?}"
            );
            assert!(solid([x, -5.5, z]));
        }
        assert!(solid([20., -1., 20.]) && solid([-20., -1., -8.]) && !solid([20., 0.1, 20.]));
    }
    #[test]
    fn walls_of_a_room_stay_as_thin_as_they_are() {
        // Four walls 35 cm thick without an underside.
        let mut stream = Stream::default();
        let mut quad = |p: [[f32; 3]; 4]| {
            let k = stream.vertices.len() as u32;
            stream.vertices.extend(p.map(|pos| ModelVertex {
                pos,
                ..Default::default()
            }));
            stream.indices.extend([k, k + 1, k + 2, k, k + 2, k + 3]);
        };
        let corners = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
        for i in 0..4 {
            let at = |c: [f32; 2], r: f32, y| [c[0] * r, y, c[1] * r];
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            quad([
                at(a, 3.65, -4.),
                at(b, 3.65, -4.),
                at(b, 3.65, 0.8),
                at(a, 3.65, 0.8),
            ]);
            quad([
                at(b, 4., -4.),
                at(a, 4., -4.),
                at(a, 4., 0.8),
                at(b, 4., 0.8),
            ]);
            quad([
                at(a, 3.65, 0.8),
                at(b, 3.65, 0.8),
                at(b, 4., 0.8),
                at(a, 4., 0.8),
            ]);
        }
        let piece = Piece {
            min: [-4.; 3],
            max: [4., 0.8, 4.],
            ..Default::default()
        };
        let boxes = build(&piece, &stream, [0, stream.indices.len() as u32]);
        assert!((4..=8).contains(&boxes.len()), "{boxes:?}");
        let solid = |p: [f32; 3]| {
            boxes
                .iter()
                .any(|b| (0..3).all(|i| b[0][i] <= p[i] && p[i] <= b[1][i]))
        };
        for k in -7..=7 {
            let t = k as f32 * 0.5;
            for y in [-3.9, -2., 0.7, 0.8] {
                assert!(solid([t, y, 3.8]) && solid([-3.8, y, t]));
                assert!(
                    !solid([t * 0.95, y, 3.45]) && !solid([-3.45, y, t * 0.95]),
                    "{boxes:?}"
                );
            }
        }
    }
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
