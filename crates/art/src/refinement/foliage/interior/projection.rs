//! Generate deterministic model-local views and rasterize only the central strip.
use super::{Alpha, SIDE, WIDTH};
use crate::{Mat4, Mesh, TAU, Vec3, Vertex};
// A low-discrepancy product over orientation, scale, wind and range.
// All dimensions derive from the prototype's local sphere. No camera
// tracks or scene placement data are inputs.
pub(super) struct View {
    matrix: Mat4,
    eye: Vec3,
    target: Vec3,
    fov: f32,
    wind: f32,
    seconds: f32,
}
fn sample(mut k: usize, p: usize) -> f32 {
    let div = (p as f32).recip();
    let mut step = div;
    let mut y = 0.;
    while k > 0 {
        y += (k % p) as f32 * step;
        k /= p;
        step *= div
    }
    y
}
pub(super) fn view(k: usize, [x, y, z, r]: [f32; 4]) -> View {
    let unit = |p| sample(1 + k, p);
    let s = 0.82 + 0.24 * unit(7);
    let scale = Vec3::new(s, 1., s);
    let phase = TAU * unit(11);
    let shift = unit(13) - 0.25;
    let matrix = Mat4::from_translation(shift * Vec3::Y)
        * Mat4::from_rotation_y(phase)
        * Mat4::from_scale(scale);
    let center = matrix.transform_point3(Vec3::new(x, y, z));
    let (si, co) = (TAU * unit(2) + phase).sin_cos();
    let up = if k < super::VIEWS {
        0.50 * unit(3) - 0.055
    } else if k >= super::OVERHEAD {
        // A uniform spherical cap over the crown. Stay off the exact
        // pole so the camera tangent remains defined.
        0.72 + 0.279 * unit(3)
    } else {
        0.445 + 0.45 * unit(3)
    };
    let side = (1. - up * up).sqrt();
    let away = Vec3::new(side * co, up, -side * si);
    let dist = 2. + 2.5 * unit(5);
    let fov = (2. * (1.125f32 / dist).atan()).to_degrees();
    View {
        matrix,
        eye: center + away * (dist * r),
        target: center,
        fov,
        wind: 2. * unit(17),
        seconds: 5. * unit(23),
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Point {
    x: f32,
    y: f32,
    w: f32,
    u: f32,
    v: f32,
}

pub(super) fn project(m: &[Vertex], c: &View, kind: u8, points: &mut Vec<Point>) {
    let [width, height] = [SIDE; 2];
    let eye = c.eye;
    let fwd = (c.target - eye).normalize();
    let side = fwd.cross(Vec3::Y).normalize();
    let dy = side.cross(fwd);
    let scale = height as f32 * 0.5 / (0.5 * c.fov.to_radians()).tan();
    let cx = width as f32 * 0.5 - 0.5;
    let cy = height as f32 * 0.5 - 0.5;
    let a = c.matrix.to_cols_array_2d();
    let row = |v: Vec3| [v.x, v.y, v.z, -eye.dot(v)];
    let [sx, sy, sz, sc] = row(side * scale);
    let [tx, ty, tz, tc] = row(dy * (-scale));
    let [wx, wy, wz, wc] = row(fwd);
    let t = c.seconds * 1.3;
    // Fixed material wind classes, shared with main.wgsl sway(). Other slots stand still.
    let moves = matches!(kind, 45 | 51 | 53 | 54);
    points.clear();
    for v in m {
        let [i, j, k] = v.pos;
        let mut x = i * a[0][0] + k * a[2][0] + a[3][0];
        let mut y = j * a[1][1] + a[3][1];
        let mut z = i * a[0][2] + k * a[2][2] + a[3][2];
        if moves && v.finish[2] == kind && c.wind != 0. {
            let s =
                (t + x * 0.49 - z * 0.341 + y * 0.28).sin() * c.wind * (y * 0.012).clamp(0., 0.076);
            x += s;
            y += s * 0.14;
            z -= s * 0.33;
        }
        let w = (wx * x + wy * y + wz * z + wc).recip();
        let d = f32::from(v.finish[3].max(1)) * (1. / 65535.) * w;
        points.push(Point {
            x: cx + (sx * x + sy * y + sz * z + sc) * w,
            y: cy + (tx * x + ty * y + tz * z + tc) * w,
            w,
            u: v.uv[0] as f32 * d,
            v: v.uv[1] as f32 * d,
        });
    }
}

// Conservative raster spans for broad boxes. Keep both boundary columns as
// a guard against interpolation precision. Ill-conditioned projections
// stay on the original box.
#[derive(Clone, Copy)]
struct Span {
    first: Point,
    mid: Point,
    last: Point,
    slopes: [f32; 3],
}
impl Span {
    #[inline]
    fn new(mut a: Point, mut b: Point, mut c: Point, area: f32) -> Option<Self> {
        if b.y < a.y {
            std::mem::swap(&mut a, &mut b)
        }
        if c.y < b.y {
            std::mem::swap(&mut b, &mut c)
        }
        if b.y < a.y {
            std::mem::swap(&mut a, &mut b)
        }
        let max = (a.x - b.x)
            .abs()
            .max((a.x - c.x).abs())
            .max((b.x - c.x).abs());
        if !(area.abs() > 0.001 * max * (c.y - a.y) && max < 4096. && c.y - a.y < 4096.) {
            return None;
        }
        let slope = |a: Point, b: Point| {
            if b.y - a.y > 0. {
                (b.x - a.x) / (b.y - a.y)
            } else {
                0.
            }
        };
        let slopes = [slope(a, c), slope(a, b), slope(b, c)];
        slopes.iter().all(|x| x.abs() < 4096.).then_some(Self {
            first: a,
            mid: b,
            last: c,
            slopes,
        })
    }
    #[inline(always)]
    fn clip(&self, y: f32, left: usize, right: usize) -> (usize, usize) {
        let [ac, ab, bc] = self.slopes;
        let a = self.first.x + (y - self.first.y) * ac;
        let b = if y < self.mid.y {
            self.first.x + (y - self.first.y) * ab
        } else if self.last.y == self.mid.y {
            self.mid.x
        } else {
            self.mid.x + (y - self.mid.y) * bc
        };
        let lo = (a.min(b) as usize).max(left).min(right);
        let hi = ((a.max(b) + 2.) as usize).min(right).max(lo);
        (lo, hi)
    }
}

// Keep the original per-pass bounding-box limit as an eligibility
// guard. Both passes together also share one actual pixel budget.
pub(super) struct Meter {
    pub boxes: usize,
    pub samples: usize,
}

// The callback receives a probe before texture work, then a commit only
// if the triangle covers the cell. A committed false stops the cook.
#[inline(always)]
fn draw(
    [a, b, c]: [Point; 3],
    work: &mut Meter,
    texture: Option<&Alpha>,
    mut put: impl FnMut(usize, bool) -> bool,
) -> Option<()> {
    let [w, h] = [SIDE; 2];
    let minx = a.x.min(b.x).min(c.x).ceil();
    let maxx = a.x.max(b.x).max(c.x).floor() + 1.;
    let left = (minx as usize).max((w - WIDTH) / 2);
    let right = (maxx as usize).min((w + WIDTH) / 2);
    if left >= right {
        return Some(());
    }
    let top = a.y.min(b.y).min(c.y).ceil() as usize;
    let bottom = ((a.y.max(b.y).max(c.y).floor() + 1.) as usize).min(h);
    if top >= bottom {
        return Some(());
    }
    work.boxes = work.boxes.checked_sub((right - left) * (bottom - top))?;
    let bx = b.x - a.x;
    let by = b.y - a.y;
    let cx = c.x - a.x;
    let cy = c.y - a.y;
    let area = bx * cy - cx * by;
    if area.abs() < 1e-8 {
        return Some(());
    }
    let inv = 1. / area;
    let (jx, jy, kx, ky) = (cy * inv, -cx * inv, -by * inv, bx * inv);
    let (bu, bv, bw) = (b.u - a.u, b.v - a.v, b.w - a.w);
    let (cu, cv, cw) = (c.u - a.u, c.v - a.v, c.w - a.w);
    let grad = |i: f32, k: f32| (bu * i + cu * k, bv * i + cv * k, bw * i + cw * k);
    let (ux, vx, wx) = grad(jx, kx);
    let (uy, vy, wy) = grad(jy, ky);
    let span = if right - left >= 6 && bottom - top >= 3 {
        Span::new(a, b, c, area)
    } else {
        None
    };
    for y in top..bottom {
        let (left, right) = if let Some(s) = &span {
            s.clip(y as f32, left, right)
        } else {
            (left, right)
        };
        work.samples = work.samples.checked_sub(right - left)?;
        let dy = y as f32 - a.y;
        for x in left..right {
            let dx = x as f32 - a.x;
            let j = dx * jx + dy * jy;
            let k = dx * kx + dy * ky;
            if j < 0. || k < 0. || j + k > 1. {
                continue;
            }
            let i = y * w + x;
            if put(i, false) {
                continue;
            }
            if let Some(texture) = texture {
                let q = (a.w + j * bw + k * cw).recip();
                let u = (a.u + j * bu + k * cu) * q;
                let v = (a.v + j * bv + k * cv) * q;
                let span = |a: f32, b: f32| a * a + b * b;
                let sx = span(ux - wx * u, vx - wx * v);
                let sy = span(uy - wy * u, vy - wy * v);
                if !texture.accepts(u, v, sx.max(sy), q) {
                    continue;
                }
            }
            if !put(i, true) {
                return None;
            }
        }
    }
    Some(())
}

pub(super) struct Surface<'a> {
    pub(super) vertices: &'a [Vertex],
    indices: &'a [u32],
    offset: usize,
}
impl<'a> Surface<'a> {
    pub(super) fn from(mesh: &'a Mesh, start: usize) -> Option<Self> {
        let indices = mesh.indices.get(start..)?;
        let offset = (*indices.iter().min()?) as usize;
        let last = (*indices.iter().max()?) as usize;
        let vertices = mesh.verts.get(offset..=last)?;
        (vertices.len() <= 196608 && vertices.iter().all(|v| v.pos.iter().all(|x| x.is_finite())))
            .then_some(Self {
                vertices,
                indices,
                offset,
            })
    }
    #[inline]
    pub(super) fn raster(
        &self,
        kind: u8,
        texture: &Alpha,
        points: &[Point],
        work: &mut Meter,
        mut hit: impl FnMut(usize, usize, bool) -> bool,
    ) -> Option<()> {
        for (face, t) in self.indices.chunks_exact(3).enumerate() {
            let a = t[0] as usize - self.offset;
            let y = t[1] as usize - self.offset;
            let z = t[2] as usize - self.offset;
            let cut = (self.vertices[a].finish[2] == kind).then_some(texture);
            draw([points[a], points[y], points[z]], work, cut, |q, commit| {
                hit(face, q, commit)
            })?;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conservative_spans_preserve_pixel_centers_across_winding_and_flat_edges() {
        let mut state = 0x8b9d71acu32;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) as f32 * (1. / 16777216.)
        };
        let (left, right) = ((SIDE - WIDTH) / 2, (SIDE + WIDTH) / 2);
        for i in 0..384 {
            let [a, mut b, mut c] = [0, 1, 2].map(|_| Point {
                x: next() * 160. + 64.,
                y: next() * 352. - 32.,
                ..Point::default()
            });
            match i % 5 {
                0 => b.y = a.y,
                1 => c.y = b.y,
                2 => c.x = a.x,
                3 => b.y = a.y + 0.0001,
                _ => {}
            }
            let bx = b.x - a.x;
            let by = b.y - a.y;
            let cx = c.x - a.x;
            let cy = c.y - a.y;
            let area = bx * cy - cx * by;
            if area.abs() < 1e-8 {
                continue;
            }
            let Some(span) = Span::new(a, b, c, area) else {
                continue;
            };
            let inv = 1. / area;
            let (jx, jy, kx, ky) = (cy * inv, -cx * inv, -by * inv, bx * inv);
            let top = (a.y.min(b.y).min(c.y)).ceil() as usize;
            let bottom = (((a.y.max(b.y).max(c.y)).floor() + 1.) as usize).min(SIDE);
            for y in top..bottom {
                let (l, h) = span.clip(y as f32, left, right);
                assert!(left <= l && l <= h && h <= right);
                let dy = y as f32 - a.y;
                for x in (left..l).chain(h..right) {
                    let dx = x as f32 - a.x;
                    let j = dx * jx + dy * jy;
                    let k = dx * kx + dy * ky;
                    assert!(j < 0. || k < 0. || j + k > 1.);
                }
            }
        }
        let a = Point::default();
        let b = Point { x: 4., y: 32., ..a };
        let c = Point {
            x: 100_000.,
            y: 12.,
            ..a
        };
        assert!(Span::new(a, b, c, 1.).is_none());
    }

    #[test]
    fn views_are_repeatable_and_only_sway_declared_foliage() {
        let c = view(43, [0., 1., 0., 1.2]);
        let mut a = Vec::new();
        let mut b = Vec::new();
        let mut moving = Vec::new();
        let v = Vertex {
            pos: [0.25, 1.5, 0.25],
            finish: [0, 0, 51, 1],
            uv: [0, 65535],
            ..Default::default()
        };
        project(&[v], &c, 52, &mut a);
        project(&[v], &c, 51, &mut moving);
        project(&[v], &view(43, [0., 1., 0., 1.2]), 51, &mut b);
        assert_eq!(b[0].x, moving[0].x);
        assert_ne!(a[0].x, moving[0].x);
        let immobile = Vertex {
            finish: [0, 0, 34, 1],
            ..v
        };
        project(&[immobile], &c, 34, &mut b);
        assert_eq!((a[0].x, a[0].y), (b[0].x, b[0].y));
    }
    #[test]
    fn oversized_boxes_and_exhausted_records_abandon_the_estimate() {
        let tri = [(0., 0.), (144., 288.), (288., 0.)].map(|(x, y)| Point {
            x,
            y,
            w: 1.,
            u: 0.,
            v: 0.,
        });
        let mut budget = Meter {
            boxes: 8,
            samples: SIDE * SIDE,
        };
        assert!(
            draw(tri, &mut budget, None, |_, _| panic!(
                "overdraw gate missed"
            ))
            .is_none()
        );
        let mut budget = Meter {
            boxes: SIDE * SIDE,
            samples: 8,
        };
        assert!(
            draw(tri, &mut budget, None, |_, _| panic!(
                "shared sample gate missed"
            ))
            .is_none()
        );
        let mut budget = Meter {
            boxes: SIDE * SIDE,
            samples: SIDE * SIDE,
        };
        assert!(draw(tri, &mut budget, None, |_, _| false).is_none());
        assert!(budget.samples < SIDE * SIDE);
    }
}
