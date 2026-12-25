//! How much of a box the leaves inside it fill.
//!
//! In bounced light a crown is a few boxes, and a ray that meets one goes on with some chance. That
//! chance follows from how the leaves lie: a wall is one layer everywhere, while in a crown the
//! leaves of one twig hide each other and leave gaps between twigs. So a small grid over each side
//! of the box counts the layers.
use super::Bounds;
use glam::Vec3;

/// Squares along each side of a box.
const SIDE: usize = 4;
/// Triangles that are looked at. Of a finer mesh each one stands for its neighbours.
const TRIANGLES: usize = 8192;
/// Points on all of them together, more or less.
const POINTS: usize = 32768;

/// The share of the rays from all around that a box stops, while a quarter, half, three quarters
/// and all of the texture on its surfaces are opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fill([f32; 4]);
impl Fill {
    /// One closed layer.
    pub const WALL: Self = Self([0.25, 0.5, 0.75, 1.]);
    /// The share for a texture of which `opaque` is there.
    pub fn at(self, opaque: f32) -> f32 {
        let place = opaque.clamp(0., 1.) * 4.;
        let i = (place as usize).min(3);
        let low = i.checked_sub(1).map_or(0., |i| self.0[i]);
        low + (self.0[i] - low) * (place - i as f32)
    }
    /// Measure how `triangles` fill each of some boxes. What lies in several is shared among them.
    pub fn measure(boxes: &[Bounds], triangles: impl ExactSizeIterator<Item = [Vec3; 3]>) -> Vec<Self> {
        let mut around = Bounds::default();
        boxes.iter().for_each(|b| around.union(*b));
        let extent = (around.hi - around.lo).max_element();
        let near = Vec3::splat(extent * 1e-3);
        let mut found = vec![Layers::default(); boxes.len()];
        let mut inside = Vec::with_capacity(boxes.len());
        let step = triangles.len().div_ceil(TRIANGLES).max(1);
        let most = ((POINTS * step / triangles.len().max(1)) as f32).sqrt().clamp(1., 8.);
        for [a, b, c] in triangles.step_by(step) {
            let (u, v) = (b - a, c - a);
            // Points closer to each other than the squares of a small box are wide.
            let size = u.abs().max(v.abs()).max((v - u).abs()).max_element();
            let n = (size / extent * 32.).ceil().clamp(1., most) as usize;
            let area = u.cross(v).abs() * (0.5 * step as f32 / (n * n) as f32);
            let mut add = |x: f32, y: f32| {
                let p = a + (u * x + v * y) / n as f32;
                inside.clear();
                inside.extend(boxes.iter().enumerate().filter(|(_, b)| p.cmpge(b.lo - near).all() && p.cmple(b.hi + near).all()).map(|(i, _)| i));
                for &i in &inside {
                    found[i].add(&boxes[i], p, area / inside.len() as f32);
                }
            };
            for i in 0..n {
                for j in 0..n - i {
                    let (x, y) = (i as f32, j as f32);
                    add(x + 1. / 3., y + 1. / 3.);
                    if i + j + 1 < n {
                        add(x + 2. / 3., y + 2. / 3.);
                    }
                }
            }
        }
        found.iter().zip(boxes).map(|(l, b)| l.fill(b)).collect()
    }
}

/// The surfaces in a box: how large they are, and that as seen along each axis, square by square.
#[derive(Clone, Copy, Default)]
struct Layers {
    area: f32,
    seen: [[f32; SIDE * SIDE]; 3],
}
impl Layers {
    /// Add a bit of surface at `p`. `area` is what it looks like along each axis.
    fn add(&mut self, b: &Bounds, p: Vec3, area: Vec3) {
        self.area += area.length();
        let at = ((p - b.lo) / (b.hi - b.lo).max(Vec3::splat(1e-9)) * SIDE as f32).clamp(Vec3::ZERO, Vec3::splat(SIDE as f32 - 1.));
        let at = at.to_array().map(|v| v as usize);
        for (axis, squares) in self.seen.iter_mut().enumerate() {
            squares[at[(axis + 1) % 3] * SIDE + at[(axis + 2) % 3]] += area[axis];
        }
    }
    fn fill(&self, b: &Bounds) -> Fill {
        let d = b.hi - b.lo;
        let faces = [d.y * d.z, d.z * d.x, d.x * d.y];
        let envelope: f32 = faces.iter().sum();
        let seen: f32 = self.seen.iter().flatten().sum();
        // Too small a surface for the points: as before, a wall.
        if envelope <= 0. || seen <= 0. {
            return Fill::WALL;
        }
        // Rays along the axes cross all of the box. Those from all around, which often clip only a
        // corner, meet as many layers as there is surface to that of the box. For a wall both are one.
        let slant = self.area / seen;
        Fill([0.25, 0.5, 0.75, 1.].map(|opaque: f32| {
            let mut stopped = 0.;
            for (squares, face) in self.seen.iter().zip(faces).filter(|(_, face)| *face > 0.) {
                let square = face / (SIDE * SIDE) as f32;
                let one = |seen: &f32| {
                    let layers = seen / square * slant;
                    // Part of a layer leaves the rest of the square open. More of them hide each other.
                    if layers < 1. { opaque * layers } else { 1. - (1. - opaque).powf(layers) }
                };
                stopped += square * squares.iter().map(one).sum::<f32>();
            }
            (stopped / envelope).min(1.)
        }))
    }
}
