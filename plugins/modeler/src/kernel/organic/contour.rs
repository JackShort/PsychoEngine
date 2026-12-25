//! The surface where a sampled field is zero, as a closed manifold mesh.
//!
//! This is dual contouring: one vertex in every cell the surface passes
//! through and one quad around every grid edge it crosses, after Ju et al.,
//! "Dual Contouring of Hermite Data" (2002). Placing the vertex where the
//! tangent planes meet keeps sharp edges and corners of the source shapes.
//!
//! A cell that the surface passes through twice gets a vertex for each sheet,
//! after Nielson, "Dual Marching Cubes" (2004). One case of his would still
//! give an edge with four faces: two sheets that meet across one face of the
//! grid on both sides of it. Joining the corners of that face the other way
//! splits the sheets on both sides, so it is repaired by doing just that.
use super::{
    field::{Distance, Scratch, Value},
    grid::{Grid, SIDE},
};
use glam::{DMat3, DVec3, IVec3};
use rayon::prelude::*;
use std::collections::HashSet;

/// Corner `k` of a cell sits at the bits of `k`.
fn corner(k: usize) -> IVec3 {
    IVec3::new(k as i32 & 1, k as i32 >> 1 & 1, k as i32 >> 2)
}
/// Corners of each face, counter-clockwise from outside the cell: -X, +X, -Y,
/// +Y, -Z, +Z.
const FACES: [[usize; 4]; 6] = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
/// The number of the edge between two corners: its axis times four, plus the
/// other two bits of its place.
fn edge(a: usize, b: usize) -> usize {
    let (lo, axis) = (a.min(b), (a ^ b).trailing_zeros() as usize);
    axis * 4 + [(lo >> 1), (lo & 1) | (lo >> 1 & 2), lo & 3][axis]
}

const NONE: u32 = u32::MAX;

pub struct Cell {
    pub at: IVec3,
    pub block: u32,
    /// Its first vertex. Each loop has one.
    pub first: u32,
    pub loops: u8,
    /// Which loop passes through each of the twelve edges.
    pub sheet: [u8; 12],
}
/// Where the surface crosses a grid edge.
#[derive(Clone, Copy)]
pub struct Crossing {
    pub point: DVec3,
    pub value: Value,
}

pub struct Contour<'a> {
    pub field: &'a dyn Distance,
    pub grid: &'a Grid,
    pub cells: Vec<Cell>,
    pub vertices: usize,
    /// Three edges for each cell, those that leave its lowest corner.
    pub crossings: Vec<Option<Crossing>>,
    /// Number of each cell of each block.
    numbers: Vec<[u32; SIDE.pow(3) as usize]>,
}

fn slot(at: IVec3) -> usize {
    ((at.z * SIDE + at.y) * SIDE + at.x) as usize
}

impl<'a> Contour<'a> {
    pub fn new(field: &'a dyn Distance, grid: &'a Grid) -> Self {
        let mut out = Self { field, grid, cells: vec![], vertices: 0, crossings: vec![], numbers: vec![] };
        for (b, block) in grid.blocks.iter().enumerate() {
            let mut numbers = [NONE; SIDE.pow(3) as usize];
            for z in 0..SIDE {
                for y in 0..SIDE {
                    for x in 0..SIDE {
                        let at = IVec3::new(x, y, z);
                        let inside = (0..8).filter(|&k| block.value(at + corner(k)) < 0.).count();
                        if inside == 0 || inside == 8 {
                            continue;
                        }
                        numbers[slot(at)] = out.cells.len() as u32;
                        out.cells.push(Cell { at: block.at + at, block: b as u32, first: 0, loops: 0, sheet: [u8::MAX; 12] });
                    }
                }
            }
            out.numbers.push(numbers);
        }
        out.trace();
        for c in &mut out.cells {
            c.first = out.vertices as u32;
            out.vertices += usize::from(c.loops);
        }
        out.crossings = (0..out.cells.len() * 3).into_par_iter().map(|i| out.cross(i / 3, i % 3)).collect();
        out
    }
    pub fn cell(&self, at: IVec3) -> Option<u32> {
        let home = Grid::home(at);
        let n = self.numbers[self.grid.index(home)? as usize][slot(at - home)];
        (n != NONE).then_some(n)
    }
    fn values(&self, cell: &Cell) -> [f64; 8] {
        let block = &self.grid.blocks[cell.block as usize];
        std::array::from_fn(|k| block.value(cell.at - block.at + corner(k)))
    }

    fn trace(&mut self) {
        let mut turned: HashSet<(IVec3, usize)> = HashSet::new();
        let trace = |cell: &Cell, v: &[f64; 8], turned: &HashSet<(IVec3, usize)>| {
            loops(v, |face| turned.contains(&(cell.at + corner([0, 1, 0, 2, 0, 4][face]), face / 2)))
        };
        let traced: Vec<_> = self.cells.par_iter().map(|c| trace(c, &self.values(c), &turned)).collect();
        // Faces whose corners alternate, each listed once from its upper side.
        let mut doubtful = vec![];
        for (i, (c, (count, sheet))) in self.cells.iter_mut().zip(traced).enumerate() {
            (c.loops, c.sheet) = (count, sheet);
            for face in [0, 2, 4] {
                if (0..4).all(|k| sheet[edge(FACES[face][k], FACES[face][(k + 1) % 4])] != u8::MAX) {
                    doubtful.push((i, face));
                }
            }
        }
        loop {
            let mut again = false;
            for &(i, face) in &doubtful {
                let c = &self.cells[i];
                let axis = face / 2;
                let step = corner(1 << axis);
                let Some(j) = self.cell(c.at - step) else { continue };
                // One loop through all four edges on both sides.
                let one = |c: &Cell, face: usize| {
                    let s = |k: usize| c.sheet[edge(FACES[face][k], FACES[face][(k + 1) % 4])];
                    (1..4).all(|k| s(k) == s(0))
                };
                if !(one(c, face) && one(&self.cells[j as usize], face + 1)) {
                    continue;
                }
                turned.insert((c.at, axis));
                again = true;
                for n in [i, j as usize] {
                    let c = &self.cells[n];
                    let (count, sheet) = trace(c, &self.values(c), &turned);
                    (self.cells[n].loops, self.cells[n].sheet) = (count, sheet);
                }
            }
            if !again {
                break;
            }
        }
    }

    /// Where the surface crosses the edge along `axis` from a cell's lowest
    /// corner.
    fn cross(&self, cell: usize, axis: usize) -> Option<Crossing> {
        let c = &self.cells[cell];
        let block = &self.grid.blocks[c.block as usize];
        let (a, b) = (block.value(c.at - block.at), block.value(c.at - block.at + corner(1 << axis)));
        if (a < 0.) == (b < 0.) {
            return None;
        }
        let mut scratch = Scratch::default();
        let start = c.at.as_dvec3();
        let along = corner(1 << axis).as_dvec3();
        let mut read = |t: f64| {
            let point = self.grid.point(start + along * t);
            Crossing { point, value: self.field.at(point, &block.items, &mut scratch) }
        };
        // Regula falsi. Two steps are plenty for a field this close to linear.
        let (mut lo, mut hi, mut at) = ((0., a), (1., b), a / (a - b));
        let mut found = read(at);
        for _ in 0..2 {
            let v = found.value.distance;
            if v.abs() < 1e-4 * self.grid.cell {
                break;
            }
            if (v < 0.) == (lo.1 < 0.) {
                lo = (at, v);
            } else {
                hi = (at, v);
            }
            at = lo.0 + (hi.0 - lo.0) * lo.1 / (lo.1 - hi.1);
            found = read(at);
        }
        Some(found)
    }
    /// The crossing on one of a cell's twelve edges.
    pub fn crossing(&self, cell: &Cell, e: usize) -> Option<Crossing> {
        let (axis, rest) = (e / 4, e as i32 % 4);
        let step = match axis {
            0 => IVec3::new(0, rest & 1, rest >> 1),
            1 => IVec3::new(rest & 1, 0, rest >> 1),
            _ => IVec3::new(rest & 1, rest >> 1, 0),
        };
        self.crossings[self.cell(cell.at + step)? as usize * 3 + axis]
    }
    /// The crossings of every vertex.
    pub fn rings(&self) -> Vec<(&Cell, Vec<Crossing>)> {
        let one = |c: &'_ Cell, l: u8| (0..12).filter(|&e| c.sheet[e] == l).filter_map(|e| self.crossing(c, e)).collect();
        self.cells.par_iter().flat_map_iter(|c| (0..c.loops).map(move |l| (c, one(c, l)))).collect()
    }
    /// The four vertices around every crossed edge, counter-clockwise from
    /// outside, with the surface normal at the crossing.
    pub fn quads(&self) -> Vec<([u32; 4], Crossing)> {
        let mut out = vec![];
        for (i, c) in self.cells.iter().enumerate() {
            for axis in 0..3 {
                let Some(crossing) = self.crossings[i * 3 + axis] else { continue };
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut quad = [0; 4];
                // Around the axis, counter-clockwise from its far end.
                for (slot, (du, dv)) in [(0, 0), (1, 0), (1, 1), (0, 1)].into_iter().enumerate() {
                    let at = c.at - corner(1 << u) * du - corner(1 << v) * dv;
                    let Some(n) = self.cell(at) else { continue };
                    let cell = &self.cells[n as usize];
                    let low = (du as usize) << u | (dv as usize) << v;
                    quad[slot] = cell.first + u32::from(cell.sheet[edge(low, low | 1 << axis)]);
                }
                let block = &self.grid.blocks[c.block as usize];
                if block.value(c.at - block.at) >= 0. {
                    quad.swap(1, 3);
                }
                out.push((quad, crossing));
            }
        }
        out
    }
    /// Points and triangles.
    pub fn mesh(&self) -> (Vec<DVec3>, Vec<[u32; 3]>) {
        self.mesh_by(|ring, low| place(ring, low, self.grid.cell))
    }
    /// The same, with every point put where `place` says. It gets the crossings
    /// around the point and the lowest corner of its cell.
    pub fn mesh_by(&self, place: impl Fn(&[Crossing], DVec3) -> DVec3 + Sync) -> (Vec<DVec3>, Vec<[u32; 3]>) {
        let points: Vec<DVec3> = self
            .rings()
            .par_iter()
            .map(|(c, ring)| {
                let low = self.grid.point(c.at.as_dvec3());
                place(ring, low)
            })
            .collect();
        let mut triangles = vec![];
        for (q, crossing) in self.quads() {
            triangles.extend(halve(q, &points, crossing.value.normal));
        }
        (points, triangles)
    }
}

/// Cut a quad along the diagonal that follows the surface better.
fn halve(q: [u32; 4], points: &[DVec3], normal: DVec3) -> [[u32; 3]; 2] {
    let p = q.map(|i| points[i as usize]);
    let ways = [[[0, 1, 2], [0, 2, 3]], [[1, 2, 3], [1, 3, 0]]];
    let fit = |way: [[usize; 3]; 2]| {
        let n = way.map(|[a, b, c]| (p[b] - p[a]).cross(p[c] - p[a]).normalize_or_zero());
        (n[0].dot(normal).min(n[1].dot(normal)) * 0.5 + n[0].dot(n[1])) + 0.1 * {
            let [a, _, c] = way[0];
            -(p[a].distance(p[c]) / (p[0].distance(p[2]) + p[1].distance(p[3])).max(1e-300))
        }
    };
    let way = if fit(ways[1]) > fit(ways[0]) + 1e-9 { ways[1] } else { ways[0] };
    way.map(|t| t.map(|k| q[k]))
}

/// The point closest to every tangent plane, kept inside its cell. Flat and
/// gently curved places use the middle of the crossings.
fn place(ring: &[Crossing], low: DVec3, cell: f64) -> DVec3 {
    let n = ring.len().max(1) as f64;
    let middle = ring.iter().map(|c| c.point).sum::<DVec3>() / n;
    let sharp = ring.iter().enumerate().any(|(i, a)| ring[..i].iter().any(|b| a.value.normal.dot(b.value.normal) < 0.85));
    if !sharp {
        return middle;
    }
    let (mut m, mut r) = (DMat3::ZERO, DVec3::ZERO);
    for c in ring {
        let n = c.value.normal;
        m += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
        r += n * n.dot(c.point - middle);
    }
    let (values, axes) = eigen(m);
    let most = values.max_element();
    let mut step = DVec3::ZERO;
    for k in 0..3 {
        // Directions along an edge have no say in where the vertex goes.
        if values[k] > 0.05 * most {
            step += axes.col(k) * (axes.col(k).dot(r) / values[k]);
        }
    }
    (middle + step).clamp(low, low + cell)
}

/// Eigenvalues and vectors of a symmetric matrix by Jacobi rotations.
pub fn eigen(mut m: DMat3) -> (DVec3, DMat3) {
    let mut axes = DMat3::IDENTITY;
    for _ in 0..12 {
        let off = m.y_axis.x.abs() + m.z_axis.x.abs() + m.z_axis.y.abs();
        if off <= 1e-17 * (m.x_axis.x.abs() + m.y_axis.y.abs() + m.z_axis.z.abs()) {
            break;
        }
        for (p, q) in [(0, 1), (0, 2), (1, 2)] {
            let off = m.col(q)[p];
            if off.abs() < 1e-300 {
                continue;
            }
            let theta = (m.col(q)[q] - m.col(p)[p]) / (2. * off);
            let t = theta.signum() / (theta.abs() + (theta * theta + 1.).sqrt());
            let c = 1. / (t * t + 1.).sqrt();
            let s = t * c;
            let mut turn = DMat3::IDENTITY;
            turn.col_mut(p)[p] = c;
            turn.col_mut(q)[q] = c;
            turn.col_mut(q)[p] = s;
            turn.col_mut(p)[q] = -s;
            m = turn.transpose() * m * turn;
            axes *= turn;
        }
    }
    (DVec3::new(m.x_axis.x, m.y_axis.y, m.z_axis.z), axes)
}

/// Follow the surface around the faces of one cell. Every loop leaves an edge
/// where a face runs from inside to outside and arrives where it returns.
fn loops(v: &[f64; 8], turned: impl Fn(usize) -> bool) -> (u8, [u8; 12]) {
    let mut next = [usize::MAX; 12];
    for (f, face) in FACES.iter().enumerate() {
        let inside = |k: usize| v[face[k % 4]] < 0.;
        let e = |k: usize| edge(face[k % 4], face[(k + 1) % 4]);
        let leave: Vec<usize> = (0..4).filter(|&k| inside(k) && !inside(k + 1)).collect();
        match leave.as_slice() {
            [k] => {
                let back = (1..4).map(|i| k + i).find(|&i| !inside(i) && inside(i + 1)).unwrap_or(*k);
                next[e(*k)] = e(back);
            }
            [a, b] => {
                // Join the two inside corners if the middle of the face is
                // inside, by the bilinear surface through its corners.
                let joined = v[face[*a]] * v[face[*b]] > v[face[(a + 1) % 4]] * v[face[(b + 1) % 4]];
                for k in [*a, *b] {
                    next[e(k)] = if joined != turned(f) { e(k + 1) } else { e(k + 3) };
                }
            }
            _ => {}
        }
    }
    let (mut count, mut sheet) = (0, [u8::MAX; 12]);
    for start in 0..12 {
        if next[start] == usize::MAX || sheet[start] != u8::MAX {
            continue;
        }
        let mut at = start;
        while sheet[at] == u8::MAX {
            sheet[at] = count;
            at = next[at];
        }
        count += 1;
    }
    (count, sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_have_their_own_numbers() {
        let mut seen = HashSet::new();
        for a in 0..8usize {
            for axis in 0..3 {
                if a >> axis & 1 == 0 {
                    assert!(seen.insert(edge(a, a | 1 << axis)));
                }
            }
        }
        assert_eq!(seen.len(), 12);
        assert!(seen.iter().all(|&e| e < 12));
    }
    #[test]
    fn eigenvectors_rebuild_the_matrix() {
        let m = DMat3::from_cols(DVec3::new(2., 1., 0.5), DVec3::new(1., 3., -1.), DVec3::new(0.5, -1., 4.));
        let (v, a) = eigen(m);
        let back = a * DMat3::from_diagonal(v) * a.transpose();
        assert!((back - m).to_cols_array().iter().all(|x| x.abs() < 1e-9));
    }
}
