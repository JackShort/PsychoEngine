//! Find triangles that pass through each other, so that a bevel is refused
//! rather than returned broken.
use crate::kernel::solid::{Bounds, Solid};
use glam::DVec3;
use std::collections::HashMap;

/// Distances below this count as touching.
const TOUCH: f64 = 2e-8;
/// A triangle turned a little past square to where it should face still belongs
/// to a scoop, whose rim stands square to the faces.
const BEHIND: f64 = -0.1;
/// Neighbours that meet at less than 37 degrees are folded.
const FOLD: f64 = -0.8;
/// The largest fold a corner may have, in squared widths. Where edges of both
/// turns meet, some patches keep a dimple of a tenth of that.
pub const FOLDED: f64 = 0.25;
/// Height of the thinnest triangle that counts, as a share of the width.
const SLIVER: f64 = 2e-3;

/// The first place where a triangle with `fresh` set crosses any other.
pub fn crossing(s: &Solid, fresh: &[bool]) -> Option<DVec3> {
    let boxes: Vec<Bounds> = (0..s.triangles.len()).map(|t| Bounds::of(s.corners(t)).unwrap_or(Bounds { min: DVec3::ZERO, max: DVec3::ZERO })).collect();
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut tree = vec![];
    if order.is_empty() {
        return None;
    }
    grow(&boxes, &mut order, 0, &mut tree);
    let mut stack = vec![];
    for t in (0..boxes.len()).filter(|&t| fresh[t]) {
        stack.push(0);
        while let Some(i) = stack.pop() {
            let node: &Branch = &tree[i];
            if apart(&node.bounds, &boxes[t]) {
                continue;
            }
            if node.count == 0 {
                stack.extend([i + 1, node.first]);
                continue;
            }
            for &o in &order[node.first..node.first + node.count] {
                let o = o as usize;
                if o == t || (fresh[o] && o < t) || apart(&boxes[o], &boxes[t]) {
                    continue;
                }
                if let Some(p) = meet(s, t, o) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// Whether a triangle faces away from every one of `out`, the ways the surface
/// may face there. Its size is `width`, below which a sliver has no direction.
pub fn behind(corners: [DVec3; 3], out: &[DVec3], width: f64) -> Option<DVec3> {
    let n = facing(corners, width)?;
    (!out.is_empty() && out.iter().all(|m| n.dot(*m) < BEHIND)).then(|| corners.iter().sum::<DVec3>() / 3.)
}
/// The first place where two neighbours fold back onto each other. `made` marks
/// the triangles of the bevel itself. Around the `knives` of the solid as it
/// was, faces may meet as sharply as they like.
pub fn fold(s: &Solid, made: &[bool], knives: &[[DVec3; 2]], width: f64) -> Option<DVec3> {
    let near = |p: DVec3| {
        knives.iter().any(|&[a, b]| {
            let d = b - a;
            p.distance(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.)) < 3. * width
        })
    };
    let large = |t: usize| s.cross(t).length() / 2. > FOLDED * width * width;
    let mut sides: HashMap<(u32, u32), usize> = HashMap::new();
    for (t, c) in s.triangles.iter().enumerate() {
        sides.extend((0..3).map(|k| ((c[k], c[(k + 1) % 3]), t)));
    }
    (0..s.triangles.len()).filter(|&t| made[t]).find_map(|t| {
        let n = facing(s.corners(t), width).filter(|_| large(t))?;
        (0..3).find_map(|k| {
            let (a, b) = (s.triangles[t][k], s.triangles[t][(k + 1) % 3]);
            let &u = sides.get(&(b, a))?;
            let m = facing(s.corners(u), width).filter(|_| large(u))?;
            let middle = (s.points[a as usize] + s.points[b as usize]) / 2.;
            (n.dot(m) < FOLD && !near(middle)).then_some(middle)
        })
    })
}
/// The normal of a triangle that is more than a sliver.
pub fn facing([a, b, c]: [DVec3; 3], width: f64) -> Option<DVec3> {
    let cross = (b - a).cross(c - a);
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    (cross.length() > SLIVER * width * longest).then(|| cross.normalize())
}

struct Branch {
    bounds: Bounds,
    /// First triangle of a leaf, or the second child.
    first: usize,
    count: usize,
}
fn grow(boxes: &[Bounds], order: &mut [u32], offset: usize, tree: &mut Vec<Branch>) {
    let bounds = order.iter().map(|&i| boxes[i as usize]).reduce(Bounds::union).unwrap_or(boxes[0]);
    let at = tree.len();
    tree.push(Branch { bounds, first: offset, count: order.len() });
    if order.len() <= 6 {
        return;
    }
    let size = bounds.size();
    let axis = (0..3).max_by(|&a, &b| size[a].total_cmp(&size[b])).unwrap_or(0);
    let middle = order.len() / 2;
    order.select_nth_unstable_by(middle, |&a, &b| {
        boxes[a as usize].center()[axis].total_cmp(&boxes[b as usize].center()[axis]).then(a.cmp(&b))
    });
    let (left, right) = order.split_at_mut(middle);
    grow(boxes, left, offset, tree);
    tree[at].first = tree.len();
    tree[at].count = 0;
    grow(boxes, right, offset + middle, tree);
}
fn apart(a: &Bounds, b: &Bounds) -> bool {
    a.min.cmpgt(b.max).any() || b.min.cmpgt(a.max).any()
}

fn meet(s: &Solid, a: usize, b: usize) -> Option<DVec3> {
    let (ia, ib) = (s.triangles[a], s.triangles[b]);
    let (pa, pb) = (s.corners(a), s.corners(b));
    let (na, nb) = (s.normal(a), s.normal(b));
    let shared = ia.iter().filter(|i| ib.contains(i)).count();
    let height = |p: &[DVec3; 3], o: DVec3, n: DVec3| p.map(|q| (q - o).dot(n));
    let (hb, ha) = (height(&pb, pa[0], na), height(&pa, pb[0], nb));
    let level = |h: &[f64; 3]| h.iter().all(|x| x.abs() < TOUCH);
    if level(&hb) || level(&ha) {
        // Two faces in one plane. Neighbours are fine unless one folds back.
        let n = if level(&hb) { na } else { nb };
        return stacked(&pa, &pb, n);
    }
    let split = |h: &[f64; 3]| h.iter().any(|&x| x > TOUCH) && h.iter().any(|&x| x < -TOUCH);
    if shared == 2 || !split(&hb) && !split(&ha) {
        return None;
    }
    let pierce = |p: &[DVec3; 3], ip: &[u32; 3], h: &[f64; 3], q: &[DVec3; 3], iq: &[u32; 3], n: DVec3| {
        (0..3).find_map(|k| {
            let l = (k + 1) % 3;
            if iq.contains(&ip[k]) || iq.contains(&ip[l]) || h[k].abs() < TOUCH || h[l].abs() < TOUCH || h[k] * h[l] > 0. {
                return None;
            }
            let x = p[k] + (p[l] - p[k]) * (h[k] / (h[k] - h[l]));
            let within = (0..3).all(|j| {
                let (u, v) = (q[j], q[(j + 1) % 3]);
                n.cross((v - u).normalize_or_zero()).dot(x - u) > TOUCH
            });
            within.then_some(x)
        })
    };
    pierce(&pa, &ia, &ha, &pb, &ib, nb).or_else(|| pierce(&pb, &ib, &hb, &pa, &ia, na))
}
/// Shared area of two triangles in one plane.
fn stacked(a: &[DVec3; 3], b: &[DVec3; 3], n: DVec3) -> Option<DVec3> {
    let turn = (a[1] - a[0]).cross(a[2] - a[0]).dot(n).signum();
    let mut poly = b.to_vec();
    for k in 0..3 {
        let (u, v) = (a[k], a[(k + 1) % 3]);
        let into = n.cross((v - u).normalize_or_zero()) * turn;
        // Shrink by the touching distance, so shared sides do not count.
        let side = |p: DVec3| into.dot(p - u) - TOUCH;
        let mut next = vec![];
        for i in 0..poly.len() {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            let (dp, dq) = (side(p), side(q));
            if dp >= 0. {
                next.push(p);
            }
            if dp * dq < 0. {
                next.push(p + (q - p) * (dp / (dp - dq)));
            }
        }
        poly = next;
    }
    let (first, rest) = poly.split_first()?;
    let area = rest.windows(2).map(|w| (w[0] - *first).cross(w[1] - *first)).sum::<DVec3>().length();
    let longest = (0..3).map(|k| a[k].distance(a[(k + 1) % 3])).fold(0., f64::max);
    (area > 4. * TOUCH * longest).then(|| poly.iter().sum::<DVec3>() / poly.len() as f64)
}
