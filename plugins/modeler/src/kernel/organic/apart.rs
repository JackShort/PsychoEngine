//! Which triangles of a surface run through each other. A closed surface
//! without such a place never shows its inner side, and one that loses its
//! triangles step by step stays so if no step makes one.
use glam::DVec3;
use std::collections::{BTreeSet, HashMap, hash_map::Entry};

type Corners = [DVec3; 3];

/// Where triangles are, in cubes of one size.
#[derive(Clone)]
pub struct Room {
    cell: f64,
    cubes: HashMap<[i32; 3], Vec<u32>>,
}
impl Room {
    pub fn new(cell: f64) -> Self {
        Self { cell: cell.max(1e-9), cubes: HashMap::new() }
    }
    /// The cubes that a triangle may touch.
    fn each(&self, c: &Corners, mut take: impl FnMut([i32; 3])) {
        let lo = c[0].min(c[1]).min(c[2]) / self.cell;
        let hi = c[0].max(c[1]).max(c[2]) / self.cell;
        let (lo, hi) = (lo.floor().as_ivec3(), hi.floor().as_ivec3());
        let n = (c[1] - c[0]).cross(c[2] - c[0]).normalize_or_zero();
        // Half a cube's way along the normal.
        let reach = n.abs().element_sum() * 0.5 + 1e-6;
        let at = n.dot(c[0] / self.cell);
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    if (n.dot(DVec3::new(f64::from(x), f64::from(y), f64::from(z)) + 0.5) - at).abs() <= reach {
                        take([x, y, z]);
                    }
                }
            }
        }
    }
    /// A triangle that moved is put in again. Its old cubes name it still, which
    /// costs a look and changes nothing.
    pub fn put(&mut self, t: u32, c: &Corners) {
        let mut all = vec![];
        self.each(c, |k| all.push(k));
        for k in all {
            match self.cubes.entry(k) {
                Entry::Occupied(mut l) => {
                    if !l.get().contains(&t) {
                        l.get_mut().push(t);
                    }
                }
                Entry::Vacant(l) => {
                    l.insert(vec![t]);
                }
            }
        }
    }
    /// Triangles that may be near one, in order.
    pub fn near(&self, c: &Corners) -> Vec<u32> {
        let mut out = vec![];
        self.each(c, |k| out.extend(self.cubes.get(&k).into_iter().flatten()));
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn pierces(p: DVec3, q: DVec3, [a, b, c]: &Corners) -> bool {
    let n = (*b - *a).cross(*c - *a);
    let (x, y) = (n.dot(p - *a), n.dot(q - *a));
    if x * y >= 0. {
        return false;
    }
    let way = q - p;
    let side = |u: DVec3, v: DVec3| way.dot((u - p).cross(v - p));
    let s = [side(*a, *b), side(*b, *c), side(*c, *a)];
    s.iter().all(|x| *x > 0.) || s.iter().all(|x| *x < 0.)
}
/// Whether two triangles run through each other. Those that share an edge do
/// not, and of those that share a point only the sides across from it can.
pub fn crossed(a: [u32; 3], pa: &Corners, b: [u32; 3], pb: &Corners) -> bool {
    let shared = a.iter().filter(|p| b.contains(p)).count();
    if shared >= 2 {
        return false;
    }
    let one = |ids: [u32; 3], p: &Corners, other: [u32; 3], q: &Corners| {
        (0..3).any(|k| {
            let l = (k + 1) % 3;
            !other.contains(&ids[k]) && !other.contains(&ids[l]) && pierces(p[k], p[l], q)
        })
    };
    one(a, pa, b, pb) || one(b, pb, a, pa)
}
/// Whether two triangles at an edge leave a slit between them that is sharper
/// than a right angle by some. A thin part that turns inside out does so where
/// all its triangles share edges, and this is what shows it.
pub fn slit(a: [u32; 3], pa: &Corners, b: [u32; 3], pb: &Corners) -> bool {
    const SHARP: f64 = -0.3;
    let Some(k) = (0..3).find(|&k| !b.contains(&a[k])) else { return false };
    let Some(l) = (0..3).find(|&l| !a.contains(&b[l])) else { return false };
    if a.iter().filter(|p| b.contains(p)).count() != 2 {
        return false;
    }
    let n = |c: &Corners| (c[1] - c[0]).cross(c[2] - c[0]).normalize_or_zero();
    let (x, y) = (n(pa), n(pb));
    x.dot(y) < SHARP && x.dot(pb[l] - pa[(k + 1) % 3]) > 0.
}
/// Pairs of triangles that run through each other.
pub fn pairs(points: &[DVec3], triangles: &[[u32; 3]]) -> Vec<[u32; 2]> {
    find(points, triangles).0
}
fn find(points: &[DVec3], triangles: &[[u32; 3]]) -> (Vec<[u32; 2]>, Room) {
    let place = |t: u32| triangles[t as usize].map(|i| points[i as usize]);
    let area: f64 = (0..triangles.len() as u32).map(|t| { let [a, b, c] = place(t); (b - a).cross(c - a).length() }).sum();
    let mut room = Room::new((area / triangles.len().max(1) as f64).sqrt() * 1.5);
    let mut out = vec![];
    for t in 0..triangles.len() as u32 {
        let c = place(t);
        out.extend(room.near(&c).into_iter().filter(|&o| crossed(triangles[t as usize], &c, triangles[o as usize], &place(o))).map(|o| [o, t]));
        room.put(t, &c);
    }
    (out, room)
}
/// Smooth a closed surface where it runs through itself, until it does so no
/// more or as little as it can be brought to.
pub fn untie((mut points, triangles): (Vec<DVec3>, Vec<[u32; 3]>)) -> (Vec<DVec3>, Vec<[u32; 3]>) {
    /// Rounds in all, and those after which the surroundings move as well.
    const ROUNDS: usize = 24;
    const WIDER: usize = 6;
    let (mut list, mut room) = find(&points, &triangles);
    if list.is_empty() {
        return (points, triangles);
    }
    let mut around: Vec<Vec<u32>> = vec![vec![]; points.len()];
    triangles.iter().zip(0..).for_each(|(t, i)| t.iter().for_each(|&p| around[p as usize].push(i)));
    let mut best = (list.len(), points.clone());
    for round in 0..ROUNDS {
        let mut hot: BTreeSet<u32> = list.iter().flatten().flat_map(|&t| triangles[t as usize]).collect();
        for _ in 0..round / WIDER {
            hot = hot.iter().flat_map(|&p| &around[p as usize]).flat_map(|&t| triangles[t as usize]).collect();
        }
        let to: Vec<(u32, DVec3)> = hot.iter().map(|&p| {
            // Each neighbour is there twice, once for each side of its edge.
            let ring: Vec<DVec3> = around[p as usize].iter().flat_map(|&t| triangles[t as usize]).filter(|&q| q != p).map(|q| points[q as usize]).collect();
            let old = points[p as usize];
            (p, old.lerp(ring.iter().sum::<DVec3>() / ring.len().max(1) as f64, if ring.is_empty() { 0. } else { 0.5 }))
        }).collect();
        to.into_iter().for_each(|(p, at)| points[p as usize] = at);
        let near: BTreeSet<u32> = hot.iter().flat_map(|&p| &around[p as usize]).copied().collect();
        let place = |t: u32| triangles[t as usize].map(|i| points[i as usize]);
        near.iter().for_each(|&t| room.put(t, &place(t)));
        list.retain(|p| !p.iter().any(|t| near.contains(t)));
        for &t in &near {
            let c = place(t);
            let others = room.near(&c).into_iter().filter(|o| *o != t && !(near.contains(o) && *o > t));
            list.extend(others.filter(|&o| crossed(triangles[t as usize], &c, triangles[o as usize], &place(o))).map(|o| [o, t]));
        }
        if list.len() < best.0 {
            best = (list.len(), points.clone());
        }
        if list.is_empty() {
            break;
        }
    }
    (best.1, triangles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ball_with_a_point_pushed_through_its_other_side_is_healed() {
        let b = crate::kernel::organic::tests::ball(1., [0.; 3]);
        let mut points = b.points.clone();
        points[0] *= -1.3;
        assert!(!pairs(&points, &b.triangles).is_empty());
        let (healed, triangles) = untie((points.clone(), b.triangles.clone()));
        assert!(pairs(&healed, &triangles).is_empty());
        assert_eq!(triangles, b.triangles);
        // Far from there nothing moved.
        let still = healed.iter().zip(&points).filter(|(a, b)| a == b).count();
        assert!(still * 2 > points.len(), "{still} of {}", points.len());
    }
    #[test]
    fn a_slit_is_not_a_blade() {
        let points = [[0., 0., 0.], [1., 0., 0.], [0.5, 1., 0.1], [0.5, 1., -0.1]].map(DVec3::from_array);
        let at = |t: [u32; 3]| t.map(|i| points[i as usize]);
        // The same two triangles from outside and from inside.
        let (front, back) = ([0, 1, 2], [1, 0, 3]);
        assert!(!slit(front, &at(front), back, &at(back)));
        let turn = |[a, b, c]: [u32; 3]| [a, c, b];
        assert!(slit(turn(front), &at(turn(front)), turn(back), &at(turn(back))));
        assert!(slit(turn(back), &at(turn(back)), turn(front), &at(turn(front))));
    }
    #[test]
    fn a_blade_through_a_sheet_is_found_and_one_beside_it_is_not() {
        let sheet = [[0., 0., 0.], [1., 0., 0.], [0., 0., 1.]].map(DVec3::from_array);
        let blade = |x: f64, y: f64| [[x, y - 0.1, 0.2], [x, y + 0.1, 0.2], [x, y + 0.1, 0.3]].map(DVec3::from_array);
        let count = |b: Corners| pairs(&[sheet, b].concat(), &[[0, 1, 2], [3, 4, 5]]).len();
        assert_eq!(count(blade(0.2, 0.)), 1);
        assert_eq!(count(blade(0.2, 0.2)), 0);
        assert_eq!(count(blade(0.9, 0.)), 0);
        // Neighbours at an edge and at a point only touch.
        let fan = [sheet[0], sheet[1], sheet[2], DVec3::new(-1., 0.3, 0.), DVec3::new(-1., -0.3, 0.2)];
        assert!(pairs(&fan, &[[0, 1, 2], [0, 2, 3], [0, 3, 4]]).is_empty());
        // One that comes back through its neighbour at a point.
        let bent = [sheet[0], sheet[1], sheet[2], DVec3::new(0.3, 0.2, 0.2), DVec3::new(0.3, -0.2, 0.2)];
        assert_eq!(pairs(&bent, &[[0, 1, 2], [0, 3, 4]]), [[0, 1]]);
    }
}
