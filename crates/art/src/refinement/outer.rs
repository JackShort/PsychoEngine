//! What of a whole level can be seen, and in which order a renderer wants it.
//! A level is drawn from afar, where one of its errors is a pixel or less. Half
//! the triangles of a house are then rooms, the backs of beams and what one wall
//! hides of the next, and no view shows them. Here a level is looked at from all
//! around, and what never shows goes. The rest is laid out so that a renderer
//! can tell it apart into runs and leave out those that face away or stand
//! behind something else.
use super::builder::Vertex;
use super::*;

/// Pixels across the largest side of a view.
const WIDE: f32 = 768.;
/// Threads that look at one level. Models are cooked side by side as well.
const EYES: usize = 4;

type Face = [Vec3; 3];

/// Directions to look from, about 20 degrees apart, with the two that span the
/// picture.
fn views() -> Vec<[Vec3; 3]> {
    let mut out = vec![];
    for (ring, turns) in [1, 8, 12, 16, 18, 16, 12, 8, 1].into_iter().enumerate() {
        let tilt = ring as f32 * std::f32::consts::PI / 8.;
        for k in 0..turns {
            // No ring looks along the axes that walls follow.
            let turn = (k as f32 + 0.31 + ring as f32 * 0.17) * std::f32::consts::TAU / turns as f32;
            let to = Vec3::new(tilt.sin() * turn.cos(), tilt.cos(), tilt.sin() * turn.sin());
            let right = Vec3::new(-turn.sin(), 0., turn.cos());
            out.push([right, to.cross(right), to]);
        }
    }
    out
}

/// What all views have of a triangle: the pixels that its front and its back
/// win, those that it covers, and the views in which the front or the back of
/// its middle is not behind anything.
#[derive(Clone, Copy, Default)]
struct Seen {
    won: [u32; 2],
    covered: u32,
    near: [u32; 2],
}
impl Seen {
    /// Views of its front and of its back. A splinter that hardly ever covers
    /// the middle of a pixel goes by its own middle.
    fn sides(&self) -> [u32; 2] {
        if self.covered < 16 { [0, 1].map(|k| self.won[k] + self.near[k]) } else { self.won }
    }
}
fn look(faces: &[Face], [right, up, to]: [Vec3; 3], step: f32, seen: &mut [Seen]) {
    let flat = faces.iter().map(|f| f.map(|p| Vec3::new(p.dot(right) / step, p.dot(up) / step, p.dot(to)))).collect::<Vec<_>>();
    let (lo, hi) = flat.iter().flatten().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
    let (w, h) = ((hi.x - lo.x) as usize + 2, (hi.y - lo.y) as usize + 2);
    let mut pixels = vec![(f32::NEG_INFINITY, u32::MAX); w * h];
    for (n, f) in flat.iter().enumerate() {
        let [a, b, c] = f.map(|p| Vec3::new(p.x - lo.x, p.y - lo.y, p.z));
        let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
        if area.abs() < 1e-12 {
            continue;
        }
        let (least, most) = (a.min(b).min(c), a.max(b).max(c));
        // Rows and columns whose middle lies within.
        let (left, right) = ((least.x - 0.5).ceil().max(0.) as usize, (most.x + 0.5) as usize);
        for y in (least.y - 0.5).ceil().max(0.) as usize..((most.y + 0.5) as usize).min(h) {
            for x in left..right.min(w) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let u = ((b.x - px) * (c.y - py) - (c.x - px) * (b.y - py)) / area;
                let v = ((c.x - px) * (a.y - py) - (a.x - px) * (c.y - py)) / area;
                if u < 0. || v < 0. || u + v > 1. {
                    continue;
                }
                let depth = a.z * u + b.z * v + c.z * (1. - u - v);
                seen[n].covered += 1;
                let own = &mut pixels[y * w + x];
                if depth > own.0 {
                    *own = (depth, n as u32);
                }
            }
        }
    }
    let backs = faces.iter().map(|[a, b, c]| usize::from((*b - *a).cross(*c - *a).dot(to) <= 0.)).collect::<Vec<_>>();
    for ((f, own), &back) in flat.iter().zip(seen.iter_mut()).zip(&backs) {
        let mid = (f[0] + f[1] + f[2]) / 3.;
        let there = pixels[(mid.y - lo.y) as usize * w + (mid.x - lo.x) as usize].0;
        own.near[back] += u32::from(mid.z + step >= there);
    }
    for (_, n) in pixels.into_iter().filter(|p| p.1 != u32::MAX) {
        seen[n as usize].won[backs[n as usize]] += 1;
    }
}
/// The same from all around.
fn seen(faces: &[Face], step: f32) -> Vec<Seen> {
    let views = views();
    // A few triangles are looked at before threads would have started.
    let eyes = if faces.len() < 2000 { 1 } else { EYES };
    let shares = std::thread::scope(|s| {
        let run = (0..eyes)
            .map(|k| {
                let views = &views;
                s.spawn(move || {
                    let mut seen = vec![Seen::default(); faces.len()];
                    views.iter().skip(k).step_by(eyes).for_each(|v| look(faces, *v, step, &mut seen));
                    seen
                })
            })
            .collect::<Vec<_>>();
        run.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect::<Vec<_>>()
    });
    shares.into_iter().reduce(|mut a, b| {
        for (a, b) in a.iter_mut().zip(b) {
            a.covered += b.covered;
            (0..2).for_each(|k| (a.won[k], a.near[k]) = (a.won[k] + b.won[k], a.near[k] + b.near[k]));
        }
        a
    }).unwrap_or_default()
}

struct Laid {
    at: [u32; 3],
    /// Whether its back may show, the part that carries it and where it faces.
    key: (bool, u32, u32),
    mid: Vec3,
    ordinal: usize,
}
/// Halve along the longest side until each piece is one run.
fn split(faces: &mut [Laid]) {
    let runs = faces.len().div_ceil(CLUMP);
    if runs < 2 {
        return;
    }
    let (lo, hi) = faces.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, f| (b.0.min(f.mid), b.1.max(f.mid)));
    let size = hi - lo;
    let axis = if size.x >= size.y.max(size.z) { 0 } else if size.y >= size.z { 1 } else { 2 };
    let count = runs / 2 * CLUMP;
    faces.select_nth_unstable_by(count, |a, b| a.mid[axis].total_cmp(&b.mid[axis]).then(a.ordinal.cmp(&b.ordinal)));
    let (left, right) = faces.split_at_mut(count);
    split(left);
    split(right);
}

/// The triangles of a level with this error that can show, in runs of `CLUMP`
/// that belong to one part, face about the same way and lie together. How many
/// indices at the front are of triangles whose back never shows. `hides` says
/// that the level hides what is behind it and holds still, but for its parts
/// where `parts` do not: then each is looked at alone, as they may come apart.
pub(super) fn arrange<V: Vertex>(vertices: &[V], ids: &[u32], error: f32, hides: bool) -> (Vec<u32>, u32) {
    let place = |i: u32| vertices[i as usize].position();
    let mut faces = ids
        .chunks_exact(3)
        .enumerate()
        .map(|(ordinal, t)| {
            let at = [t[0], t[1], t[2]];
            let [a, b, c] = at.map(|i| vertices[i as usize].part());
            let corners = at.map(place);
            Laid { at, key: (true, if a == b && a == c { a } else { 0 }, facing(corners)), mid: (corners[0] + corners[1] + corners[2]) / 3., ordinal }
        })
        .collect::<Vec<_>>();
    faces.sort_by_key(|f| (f.key.1, f.ordinal));
    if hides {
        let mut kept = Vec::with_capacity(faces.len());
        for part in faces.chunk_by_mut(|a, b| a.key.1 == b.key.1) {
            let corners = part.iter().map(|f| f.at.map(place)).collect::<Vec<_>>();
            let (lo, hi) = corners.iter().flatten().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
            let size = (hi - lo).length();
            // A pixel is no larger than half the error, unless that made too many.
            let step = (error * 0.5).min(size / 48.).max(size / WIDE);
            if !(step > 0.) {
                kept.extend(part.iter().map(|f| (f.at, f.key, f.mid, f.ordinal)));
                continue;
            }
            for (f, seen) in part.iter().zip(seen(&corners, step)) {
                let [front, back] = seen.sides();
                if front + back > 0 {
                    // Along its rim even the back of a closed box wins a pixel.
                    kept.push((f.at, (back > 1 + (front + back) / 32, f.key.1, f.key.2), f.mid, f.ordinal));
                }
            }
        }
        if !kept.is_empty() {
            faces = kept.into_iter().map(|(at, key, mid, ordinal)| Laid { at, key, mid, ordinal }).collect();
        }
    }
    faces.sort_by_key(|f| (f.key, f.ordinal));
    let closed = faces.iter().take_while(|f| !f.key.0).count() as u32 * 3;
    let mut out = Vec::with_capacity(faces.len() * 3);
    for own in faces.chunk_by_mut(|a, b| a.key == b.key) {
        split(own);
        for run in own.chunks(CLUMP) {
            let (mut short, mut long) = (BTreeMap::new(), vec![]);
            let local = run
                .iter()
                .flat_map(|f| f.at)
                .map(|i| {
                    *short.entry(i).or_insert_with(|| {
                        long.push(i);
                        long.len() as u32 - 1
                    })
                })
                .collect::<Vec<_>>();
            out.extend(meshopt::optimize_vertex_cache(&local, long.len()).into_iter().map(|i| long[i as usize]));
        }
    }
    (out, closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::ModelVertex;

    fn vertex(p: Vec3, joint: u16) -> ModelVertex {
        ModelVertex { pos: p.to_array(), joints: [joint, 0, 0, 0], weights: [255, 0, 0, 0], ..bytemuck::Zeroable::zeroed() }
    }
    /// A box of 12 triangles that face outward.
    fn cube(out: &mut (Vec<ModelVertex>, Vec<u32>), mid: Vec3, half: f32, joint: u16) {
        for axis in 0..3 {
            for sign in [-1f32, 1.] {
                let mut n = Vec3::ZERO;
                n[axis] = sign;
                let mut u = Vec3::ZERO;
                u[(axis + 1) % 3] = 1.;
                let v = n.cross(u);
                let first = out.0.len() as u32;
                for (a, b) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                    out.0.push(vertex(mid + (n + u * a + v * b) * half, joint));
                }
                out.1.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
            }
        }
    }
    fn triangles(ids: &[u32]) -> Vec<[u32; 3]> {
        // Winding counts, the corner that comes first does not.
        let mut out = ids.chunks_exact(3).map(|t| {
            let k = (0..3).min_by_key(|&k| t[k]).unwrap();
            [t[k], t[(k + 1) % 3], t[(k + 2) % 3]]
        }).collect::<Vec<_>>();
        out.sort_unstable();
        out
    }

    #[test]
    fn what_no_view_shows_goes() {
        let mut mesh = Default::default();
        cube(&mut mesh, Vec3::ZERO, 10., 0);
        cube(&mut mesh, Vec3::ZERO, 4., 0);
        let (kept, closed) = arrange(&mesh.0, &mesh.1, 0.5, true);
        assert_eq!(triangles(&kept), triangles(&mesh.1[..36]));
        assert_eq!(closed, 36);
        // What may be seen through keeps all of it, and no word about backs.
        let (kept, closed) = arrange(&mesh.0, &mesh.1, 0.5, false);
        assert_eq!(triangles(&kept), triangles(&mesh.1));
        assert_eq!(closed, 0);
        // The lid is off: the inner box and the inside of the walls show.
        let open = mesh.1.chunks_exact(3).filter(|t| t.iter().any(|&i| mesh.0[i as usize].pos[1] != 10.)).flatten().copied().collect::<Vec<_>>();
        let (kept, closed) = arrange(&mesh.0, &open, 0.5, true);
        let left = triangles(&kept);
        assert!(left.len() >= 10 + 10, "{}", left.len());
        assert_eq!(triangles(&kept[..closed as usize]).iter().filter(|t| mesh.0[t[0] as usize].pos.iter().all(|v| v.abs() < 5.)).count() * 3, closed as usize, "the walls show their backs, the inner box does not");
    }
    #[test]
    fn parts_that_come_apart_keep_what_they_hide_of_each_other() {
        let mut mesh = Default::default();
        cube(&mut mesh, Vec3::ZERO, 10., 1);
        cube(&mut mesh, Vec3::ZERO, 4., 2);
        let (kept, closed) = arrange(&mesh.0, &mesh.1, 0.5, true);
        assert_eq!(triangles(&kept), triangles(&mesh.1));
        assert_eq!(closed, 72);
    }
    #[test]
    fn runs_face_one_way_and_lie_together() {
        // A wall of 40 by 40 squares, and one across.
        let mut mesh: (Vec<ModelVertex>, Vec<u32>) = Default::default();
        for i in (0..1600u32).map(|i| i * 7 % 1600) {
            let (x, y) = ((i % 40) as f32, (i / 40) as f32);
            let first = mesh.0.len() as u32;
            for (a, b) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
                mesh.0.push(vertex(if i % 2 == 0 { Vec3::new(x + a, y + b, 0.) } else { Vec3::new(0., y + a, x + b) }, 0));
            }
            mesh.1.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
        let (out, _) = arrange(&mesh.0, &mesh.1, 0.1, false);
        assert_eq!(triangles(&out), triangles(&mesh.1));
        let faces = out.chunks_exact(3).map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.0[i as usize].pos))).collect::<Vec<_>>();
        let ways = faces.chunk_by(|a, b| facing(*a) == facing(*b)).collect::<Vec<_>>();
        assert_eq!(ways.iter().map(|w| w.len()).collect::<Vec<_>>(), [1600, 1600]);
        for run in ways.iter().flat_map(|w| w.chunks(CLUMP)) {
            let (lo, hi) = run.iter().flatten().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
            assert!((hi - lo).max_element() <= 21., "{lo} {hi}");
        }
    }
}
