//! Which way light can reach a point, from the shape alone.
use glam::Vec3;
use rayon::prelude::*;

/// Four boxes side by side, so one step of a ray tests all of them (Wald,
/// Benthin and Boulos, "Getting Rid of Packets", 2008).
struct Node {
    lo: [[f32; 4]; 3],
    hi: [[f32; 4]; 3],
    /// A node, or a leaf when it has the `LEAF` bit.
    next: [u32; 4],
}
/// Four triangles: a corner and the two sides that leave it. A missing one has
/// no sides, which no ray hits.
#[derive(Default)]
struct Leaf {
    corner: [[f32; 4]; 3],
    sides: [[[f32; 4]; 3]; 2],
    /// Its place in the list that the tree was made from.
    of: [u32; 4],
}
/// Where a ray meets a triangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub distance: f32,
    pub triangle: u32,
    /// Shares of the second and the third corner.
    pub at: [f32; 2],
    /// Whether the ray meets the side from which the corners run
    /// counter-clockwise.
    pub front: bool,
}
const LEAF: u32 = 1 << 31;
/// Splits by cost go no deeper than this. Halves below it keep a stack short.
const DEEP: u32 = 24;
const STACK: usize = 192;

/// Triangles in a tree of boxes.
pub struct Scene {
    nodes: Vec<Node>,
    leaves: Vec<Leaf>,
}
impl Scene {
    pub fn new(list: &[[Vec3; 3]]) -> Self {
        let mut out = Self { nodes: vec![], leaves: vec![] };
        let mut order: Vec<u32> = (0..list.len() as u32).collect();
        if !list.is_empty() {
            let boxes: Vec<(Vec3, Vec3)> = list.iter().map(|t| (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]))).collect();
            out.build(list, &boxes, &mut order, 0);
        }
        out
    }
    fn build(&mut self, list: &[[Vec3; 3]], boxes: &[(Vec3, Vec3)], order: &mut [u32], depth: u32) -> u32 {
        let at = self.nodes.len();
        self.nodes.push(Node { lo: [[f32::INFINITY; 4]; 3], hi: [[f32::NEG_INFINITY; 4]; 3], next: [LEAF; 4] });
        // Open the costliest group until there are four.
        let mut groups = vec![order];
        while groups.len() < 4 {
            let cost = |g: &[u32]| if g.len() <= 4 { 0. } else { area(around(boxes, g)) * g.len() as f32 + 1e-30 };
            let costs: Vec<f32> = groups.iter().map(|g| cost(g)).collect();
            let most = (0..groups.len()).fold(0, |a, b| if costs[b] > costs[a] { b } else { a });
            if costs[most] <= 0. {
                break;
            }
            let group = groups.swap_remove(most);
            let half = part(boxes, group, depth);
            let (a, b) = group.split_at_mut(half);
            groups.extend([a, b]);
        }
        for (k, group) in groups.into_iter().enumerate() {
            let (lo, hi) = around(boxes, group);
            let next = if group.len() <= 4 {
                let mut leaf = Leaf::default();
                for (slot, &i) in group.iter().enumerate() {
                    let [a, b, c] = list[i as usize];
                    leaf.of[slot] = i;
                    for axis in 0..3 {
                        leaf.corner[axis][slot] = a[axis];
                        leaf.sides[0][axis][slot] = (b - a)[axis];
                        leaf.sides[1][axis][slot] = (c - a)[axis];
                    }
                }
                self.leaves.push(leaf);
                LEAF | (self.leaves.len() - 1) as u32
            } else {
                self.build(list, boxes, group, depth + 1)
            };
            let node = &mut self.nodes[at];
            node.next[k] = next;
            for axis in 0..3 {
                (node.lo[axis][k], node.hi[axis][k]) = (lo[axis], hi[axis]);
            }
        }
        at as u32
    }
    /// How far a ray gets before it hits something, at most `to`.
    pub fn reach(&self, origin: Vec3, way: Vec3, to: f32) -> f32 {
        self.walk(origin, way, to, |leaf, best| leaf.hit(origin, way, best))
    }
    /// The nearest triangle that a ray meets before `to` and that `take` wants.
    pub fn first(&self, origin: Vec3, way: Vec3, to: f32, take: impl Fn(u32, bool) -> bool) -> Option<Hit> {
        let mut found: Option<Hit> = None;
        self.walk(origin, way, to, |leaf, mut best| {
            for (k, (t, at, front)) in leaf.meet(origin, way).into_iter().enumerate() {
                let triangle = leaf.of[k];
                // Of two in one place the first in the list, whatever the tree.
                let before = t < best || t == best && found.is_some_and(|f| triangle < f.triangle);
                if before && take(triangle, front) {
                    best = t;
                    found = Some(Hit { distance: t, triangle, at, front });
                }
            }
            best
        });
        found
    }
    /// Look into the nearest box first, which rules out most of the others.
    /// `leaf` gets the shortest distance so far and returns its own.
    fn walk(&self, origin: Vec3, way: Vec3, to: f32, mut leaf: impl FnMut(&Leaf, f32) -> f32) -> f32 {
        if self.nodes.is_empty() {
            return to;
        }
        let inverse = way.recip();
        let mut best = to;
        let mut stack = [(0u32, 0f32); STACK];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (at, bound) = stack[top];
            if bound > best * 1.000_001 {
                continue;
            }
            if at & LEAF != 0 {
                best = leaf(&self.leaves[(at & !LEAF) as usize], best);
                continue;
            }
            let node = &self.nodes[at as usize];
            let (mut enter, mut leave) = ([0f32; 4], [best; 4]);
            for axis in 0..3 {
                let (o, i) = (origin[axis], inverse[axis]);
                for k in 0..4 {
                    let (a, b) = ((node.lo[axis][k] - o) * i, (node.hi[axis][k] - o) * i);
                    // A flat box seen edge on gives no numbers, which `min`
                    // and `max` leave out.
                    enter[k] = enter[k].max(a.min(b));
                    leave[k] = leave[k].min(a.max(b));
                }
            }
            let from = top;
            for k in 0..4 {
                // An unused slot is a box from plus to minus infinity.
                if node.lo[0][k] <= node.hi[0][k] && enter[k] <= leave[k] * 1.000_001 {
                    // Furthest first, so the nearest comes off the stack next.
                    let mut i = top;
                    while i > from && stack[i - 1].1 < enter[k] {
                        stack[i] = stack[i - 1];
                        i -= 1;
                    }
                    stack[i] = (node.next[k], enter[k]);
                    top += 1;
                }
            }
        }
        best
    }
}
/// How far apart two boxes along one axis are, squared.
fn away(lo: f32, hi: f32, p: f32) -> f32 {
    let d = (lo - p).max(p - hi).max(0.);
    d * d
}
/// The point of a triangle nearest to `p`: on its face when `p` lies over it,
/// else on one of its sides.
fn nearest(a: Vec3, e1: Vec3, e2: Vec3, p: Vec3) -> Vec3 {
    let n = e1.cross(e2);
    let size = n.length_squared();
    let q = p - a;
    if size > 1e-30 {
        let (v, w) = (q.cross(e2).dot(n) / size, e1.cross(q).dot(n) / size);
        if v >= 0. && w >= 0. && v + w <= 1. {
            return a + e1 * v + e2 * w;
        }
    }
    let side = |from: Vec3, way: Vec3| from + way * ((p - from).dot(way) / way.length_squared().max(1e-30)).clamp(0., 1.);
    let all = [side(a, e1), side(a, e2), side(a + e1, e2 - e1)];
    all.into_iter().fold(all[0], |m, x| if x.distance_squared(p) < m.distance_squared(p) { x } else { m })
}
impl Scene {
    /// How far the nearest triangle is, at most `most`.
    pub fn distance(&self, p: Vec3, most: f32) -> f32 {
        self.closest(p, most, |_| true).map_or(most, |c| c.0)
    }
    /// The nearest triangle that `take` wants: how far it is, which one, and
    /// its point.
    pub fn closest(&self, p: Vec3, most: f32, take: impl Fn(u32) -> bool) -> Option<(f32, u32, Vec3)> {
        let mut best = most * most;
        let mut found = None;
        if self.nodes.is_empty() {
            return None;
        }
        let mut stack = vec![(0u32, 0f32)];
        while let Some((at, bound)) = stack.pop() {
            if bound >= best {
                continue;
            }
            if at & LEAF != 0 {
                let l = &self.leaves[(at & !LEAF) as usize];
                for k in 0..4 {
                    let of = |v: &[[f32; 4]; 3]| Vec3::new(v[0][k], v[1][k], v[2][k]);
                    let (e1, e2) = (of(&l.sides[0]), of(&l.sides[1]));
                    if (e1 != Vec3::ZERO || e2 != Vec3::ZERO) && take(l.of[k]) {
                        let q = nearest(of(&l.corner), e1, e2, p);
                        let d = q.distance_squared(p);
                        if d < best {
                            (best, found) = (d, Some((l.of[k], q)));
                        }
                    }
                }
                continue;
            }
            let node = &self.nodes[at as usize];
            let from = stack.len();
            for k in (0..4).filter(|&k| node.lo[0][k] <= node.hi[0][k]) {
                let d = (0..3).map(|a| away(node.lo[a][k], node.hi[a][k], p[a])).sum::<f32>();
                if d < best {
                    stack.push((node.next[k], d));
                }
            }
            stack[from..].sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        found.map(|(t, q)| (best.sqrt(), t, q))
    }
}
impl Leaf {
    /// Every hit, endless for a miss: how far, where, and on which side.
    fn meet(&self, origin: Vec3, way: Vec3) -> [(f32, [f32; 2], bool); 4] {
        std::array::from_fn(|k| {
            let of = |v: &[[f32; 4]; 3]| Vec3::new(v[0][k], v[1][k], v[2][k]);
            let (e1, e2) = (of(&self.sides[0]), of(&self.sides[1]));
            let p = way.cross(e2);
            let det = e1.dot(p);
            let s = (origin - of(&self.corner)) / det;
            let (u, q) = (s.dot(p), s.cross(e1));
            let (v, t) = (way.dot(q), e2.dot(q));
            let hit = det != 0. && u >= -1e-6 && v >= -1e-6 && u + v <= 1. + 2e-6 && t > 0.;
            (if hit { t } else { f32::INFINITY }, [u, v], det > 0.)
        })
    }
    /// The nearest hit before `best`, or `best`. Moller and Trumbore (1997).
    fn hit(&self, origin: Vec3, way: Vec3, best: f32) -> f32 {
        let [e1, e2] = &self.sides;
        let mut far = [f32::INFINITY; 4];
        for k in 0..4 {
            let e1 = Vec3::new(e1[0][k], e1[1][k], e1[2][k]);
            let e2 = Vec3::new(e2[0][k], e2[1][k], e2[2][k]);
            let p = way.cross(e2);
            let det = e1.dot(p);
            let s = (origin - Vec3::new(self.corner[0][k], self.corner[1][k], self.corner[2][k])) / det;
            let u = s.dot(p);
            let q = s.cross(e1);
            let v = way.dot(q);
            let t = e2.dot(q);
            let hit = (det != 0.) & (u >= -1e-6) & (v >= -1e-6) & (u + v <= 1. + 2e-6) & (t > 0.);
            far[k] = if hit { t } else { f32::INFINITY };
        }
        far.into_iter().fold(best, |a, b| if b < a { b } else { a })
    }
}
fn around(boxes: &[(Vec3, Vec3)], order: &[u32]) -> (Vec3, Vec3) {
    order.iter().map(|&i| boxes[i as usize]).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), b| (lo.min(b.0), hi.max(b.1)))
}
fn area((lo, hi): (Vec3, Vec3)) -> f32 {
    let d = hi - lo;
    d.x * d.y + d.y * d.z + d.z * d.x
}
/// Sort a group into two where a ray is likely to meet the fewest triangles
/// (Wald, "On fast Construction of SAH-based Bounding Volume Hierarchies",
/// 2007). Returns the size of the first.
fn part(boxes: &[(Vec3, Vec3)], order: &mut [u32], depth: u32) -> usize {
    const BINS: usize = 12;
    let middle = |i: u32| boxes[i as usize].0 + boxes[i as usize].1;
    let (lo, hi) = order.iter().map(|&i| middle(i)).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), m| (a.min(m), b.max(m)));
    let size = hi - lo;
    let mut best = (f32::INFINITY, 0, 0);
    let bin = |i: u32, axis: usize| (((middle(i)[axis] - lo[axis]) / size[axis] * BINS as f32) as usize).min(BINS - 1);
    for axis in (0..3).filter(|&a| depth < DEEP && size[a] > 0.) {
        let mut bins = [(0usize, (Vec3::INFINITY, Vec3::NEG_INFINITY)); BINS];
        for &i in order.iter() {
            let (n, b) = &mut bins[bin(i, axis)];
            *n += 1;
            *b = (b.0.min(boxes[i as usize].0), b.1.max(boxes[i as usize].1));
        }
        let cost = |list: &[(usize, (Vec3, Vec3))]| {
            let (n, b) = list.iter().fold((0, (Vec3::INFINITY, Vec3::NEG_INFINITY)), |(n, b), x| (n + x.0, (b.0.min(x.1.0), b.1.max(x.1.1))));
            if n == 0 { f32::INFINITY } else { area(b) * n as f32 }
        };
        for cut in 1..BINS {
            let c = cost(&bins[..cut]) + cost(&bins[cut..]);
            if c < best.0 {
                best = (c, axis, cut);
            }
        }
    }
    let (cost, axis, cut) = best;
    if cost < f32::INFINITY {
        let mut n = 0;
        for i in 0..order.len() {
            if bin(order[i], axis) < cut {
                order.swap(i, n);
                n += 1;
            }
        }
        return n;
    }
    // Nothing to choose by, or deep enough. Halves of equal number.
    let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
    let half = order.len() / 2;
    order.select_nth_unstable_by(half, |&x, &y| middle(x)[axis].total_cmp(&middle(y)[axis]).then(x.cmp(&y)));
    half
}

/// Whether something lies within `near` of a point whichever way it looks.
pub fn covered(scene: &Scene, p: Vec3, n: Vec3, near: f32, lift: f32) -> bool {
    const WAYS: u32 = 16;
    let (u, v) = n.any_orthonormal_pair();
    (0..WAYS).all(|i| {
        let r = ((i as f32 + 0.5) / WAYS as f32).sqrt();
        let a = i as f32 * 2.399_963_2;
        let way = u * (r * libm::cosf(a)) + v * (r * libm::sinf(a)) + n * (1. - r * r).max(0.).sqrt().max(0.02);
        scene.reach(p + n * lift, way, near) < near
    })
}

/// The share of open sky over each point, weighted toward its normal. 1 is
/// fully open. Things further than `far` do not count, and near things count
/// most. The same directions serve every point, turned about the normal by an
/// amount that repeats over neighbours, and `blur` later removes the pattern.
pub fn open(scene: &Scene, points: &[(Vec3, Vec3)], rays: u32, far: f32, lift: f32) -> Vec<f32> {
    let ways: Vec<Vec3> = (0..rays)
        .map(|i| {
            // Evenly spread over the disc, then raised to the hemisphere.
            let r = ((i as f32 + 0.5) / rays as f32).sqrt();
            let a = i as f32 * 2.399_963_2;
            Vec3::new(r * libm::cosf(a), r * libm::sinf(a), (1. - r * r).max(0.).sqrt())
        })
        .collect();
    points
        .par_iter()
        .enumerate()
        .map(|(i, &(p, n))| {
            let (u, v) = n.any_orthonormal_pair();
            let turn = super::noise::random(i as u32, 11) * std::f32::consts::TAU;
            let (sin, cos) = (libm::sinf(turn), libm::cosf(turn));
            let (u, v) = (u * cos + v * sin, v * cos - u * sin);
            let from = p + n * lift;
            let shut: f32 = ways
                .iter()
                .map(|w| {
                    let way = u * w.x + v * w.y + n * w.z.max(0.02);
                    let near = 1. - scene.reach(from, way, far) / far;
                    near.max(0.).sqrt()
                })
                .sum();
            1. - shut / rays as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> [[Vec3; 3]; 2] {
        [[a, b, c], [a, c, d]]
    }
    #[test]
    fn the_tree_agrees_with_trying_every_triangle() {
        let spot = |i: u32| Vec3::new(super::super::noise::random(i, 1), super::super::noise::random(i, 2), super::super::noise::random(i, 3));
        let list: Vec<[Vec3; 3]> = (0..600).map(|i| {
            let p = spot(i) * 4.;
            // Some of them flat along an axis, and some in one place.
            let p = if i % 5 == 0 { Vec3::splat(2.) } else { p };
            [p, p + spot(i + 1000) * 0.4, p + spot(i + 2000) * if i % 3 == 0 { Vec3::new(0.4, 0., 0.4) } else { Vec3::splat(0.4) }]
        }).collect();
        let scene = Scene::new(&list);
        let alone: Vec<Scene> = list.iter().map(|t| Scene::new(&[*t])).collect();
        let mut met = 0;
        for i in 0..500 {
            let (from, way) = (spot(i + 5000) * 4., (spot(i + 6000) - 0.5).normalize());
            let want = alone.iter().map(|s| s.reach(from, way, 3.)).fold(3., f32::min);
            assert_eq!(scene.reach(from, way, 3.), want, "{i}");
            met += u32::from(want < 3.);
            let hit = scene.first(from, way, 3., |_, _| true);
            assert_eq!(hit.map_or(3., |h| h.distance), want);
            if let Some(h) = hit {
                let [a, b, c] = list[h.triangle as usize];
                assert!((a + (b - a) * h.at[0] + (c - a) * h.at[1]).distance(from + way * want) < 1e-4);
                assert_eq!(h.front, (b - a).cross(c - a).dot(way) < 0.);
                assert!(scene.first(from, way, 3., |t, _| t != h.triangle).is_none_or(|n| n.distance >= want));
            }
        }
        assert!(met > 100, "{met}");
    }
    #[test]
    fn a_wall_hides_half_the_sky_beside_it() {
        let floor = quad(Vec3::new(-9., 0., 9.), Vec3::new(9., 0., 9.), Vec3::new(9., 0., -9.), Vec3::new(-9., 0., -9.));
        let wall = quad(Vec3::new(0., 0., -9.), Vec3::new(0., 0., 9.), Vec3::new(0., 9., 9.), Vec3::new(0., 9., -9.));
        let scene = Scene::new(&[floor, wall].concat());
        let up = |x: f32| (Vec3::new(x, 0., 0.1), Vec3::Y);
        let sky = open(&scene, &[up(0.001), up(8.)], 256, 1e6, 1e-4);
        assert!((sky[0] - 0.5).abs() < 0.04, "{}", sky[0]);
        assert!(sky[1] > 0.85, "{}", sky[1]);
        let reach = |way: Vec3| scene.reach(Vec3::new(2., 1., 0.3), way, 10.);
        assert!((reach(-Vec3::X) - 2.).abs() < 1e-5 && (reach(-Vec3::Y) - 1.).abs() < 1e-5);
        assert_eq!(reach(Vec3::Y), 10.);
    }
}
