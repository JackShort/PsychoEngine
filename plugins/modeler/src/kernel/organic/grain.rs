//! Which way a surface runs. Around a limb the normals turn and along it they
//! stay, so the direction in which they vary least is the limb's own. That is
//! the normal tensor of Medioni, Tang and Lee, "Tensor Voting" (2000), and it
//! needs no knowledge of how the shape was made. Where nothing shows a
//! direction, the surface takes it over from its surroundings.
use super::{contour::eigen, displace, web::Web};
use crate::kernel::solid::{Solid, WELD};
use glam::{DMat3, DVec3};
use rayon::prelude::*;

/// A symmetric matrix: xx, yy, zz, xy, xz, yz.
pub(in crate::kernel) type Tensor = [f64; 6];
pub(in crate::kernel) fn square(v: DVec3, w: f64) -> Tensor {
    [v.x * v.x * w, v.y * v.y * w, v.z * v.z * w, v.x * v.y * w, v.x * v.z * w, v.y * v.z * w]
}
/// Eigenvalues from small to large, with their vectors.
pub(in crate::kernel) fn sorted(t: &Tensor) -> [(f64, DVec3); 3] {
    let m = DMat3::from_cols_array(&[t[0], t[3], t[4], t[3], t[1], t[5], t[4], t[5], t[2]]);
    let (values, axes) = eigen(m);
    let mut out = [0, 1, 2].map(|k| (values[k], axes.col(k)));
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}
/// Blur over the surface. Spreads by about the root of `rounds` edges.
fn spread(web: &Web, mut x: Vec<Tensor>, rounds: usize) -> Vec<Tensor> {
    for _ in 0..rounds {
        x = (0..x.len() as u32)
            .into_par_iter()
            .with_min_len(1024)
            .map(|v| {
                let (mut sum, mut n) = (x[v as usize], 1.);
                for h in web.around(v) {
                    let o = &x[web.to(h) as usize];
                    (0..6).for_each(|k| sum[k] += o[k]);
                    n += 1.;
                }
                sum.map(|s| s / n)
            })
            .collect();
    }
    x
}

/// For every point a direction along the surface, up to sign. It is shorter
/// than one where the direction is in doubt, and zero where there is none.
/// `across` is how many triangle edges one bump spans.
pub fn grain(web: &Web, normals: &[DVec3], across: f64) -> Vec<DVec3> {
    let rounds = (0.5 * across * across).ceil().clamp(4., 40.) as usize;
    let turning = spread(web, normals.iter().map(|&n| square(n, 1.)).collect(), rounds);
    let ways = turning
        .par_iter()
        .map(|t| {
            let [low, middle, _] = sorted(t);
            square(low.1, middle.0 - low.0)
        })
        .collect();
    spread(web, ways, rounds)
        .par_iter()
        .zip(normals)
        .map(|(t, n)| {
            let [_, middle, high] = sorted(t);
            let clear = if high.0 > 1e-12 { (high.0 - middle.0) / (high.0 + middle.0) } else { 0. };
            // At the tip of a limb its direction points out of the surface.
            high.1.reject_from_normalized(*n) * clear
        })
        .collect()
}

/// Points that say together which way they fall.
struct Lock {
    /// The next one up, and whether that one runs the other way.
    up: usize,
    turned: bool,
    count: f64,
    /// Sum of the vertical directions.
    y: f64,
}
/// The top of a point's lock, and whether the point runs against it.
fn top(locks: &[Lock], mut i: usize) -> (usize, bool) {
    let mut turned = false;
    while locks[i].up != i {
        turned ^= locks[i].turned;
        i = locks[i].up;
    }
    (i, turned)
}
/// Choose a sign for every direction. Neighbours that agree best are joined
/// first, so each lock is whole before it meets the next one. Where two locks
/// meet both already know which way they fall, and the place where they are
/// melted together, which runs across them, has no say.
fn fall(web: &Web, ways: &mut [DVec3]) {
    let mut locks: Vec<Lock> = ways.iter().enumerate().map(|(i, w)| Lock { up: i, turned: false, count: 1., y: w.y }).collect();
    let mut pairs: Vec<(f64, usize, usize)> = (0..ways.len())
        .filter(|&v| web.uses(v as u32))
        .flat_map(|v| web.around(v as u32).map(move |h| (v, web.to(h) as usize)))
        .filter(|(v, o)| v < o)
        .map(|(v, o)| (ways[v].dot(ways[o]).abs(), v, o))
        .collect();
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let sure = |l: &Lock| l.count > 12. && l.y.abs() > 0.4 * l.count;
    for (_, v, o) in pairs {
        let ((a, va), (b, ob)) = (top(&locks, v), top(&locks, o));
        if a == b {
            continue;
        }
        let against = (ways[v].dot(ways[o]) < 0.) ^ va ^ ob;
        let turned = if sure(&locks[a]) && sure(&locks[b]) { locks[a].y * locks[b].y < 0. } else { against };
        // The larger one stays on top, which keeps the way up short.
        let (big, small) = if locks[a].count >= locks[b].count { (a, b) } else { (b, a) };
        let (count, y) = (locks[small].count, if turned { -locks[small].y } else { locks[small].y });
        locks[big].count += count;
        locks[big].y += y;
        (locks[small].up, locks[small].turned) = (big, turned);
    }
    for v in 0..ways.len() {
        let (t, turned) = top(&locks, v);
        if turned != (locks[t].y > 0.) {
            ways[v] = -ways[v];
        }
    }
    // A point without a direction takes a neighbour's.
    for v in 0..ways.len() {
        if ways[v].length_squared() < 1e-12 && web.uses(v as u32) {
            ways[v] = web.around(v as u32).map(|h| ways[web.to(h) as usize]).find(|w| w.length_squared() > 1e-12).unwrap_or_default();
        }
    }
}
/// Which way hair on this solid lies, from root to tip, for every point. It runs
/// along the locks and, since the shape does not say which end is the root,
/// falls rather than rises. None if parts of the solid only touch.
pub fn flow(solid: &Solid) -> Option<Vec<DVec3>> {
    let mut clean = solid.clone();
    clean.weld(WELD);
    let web = Web::new(clean.points.clone(), clean.triangles.clone())?;
    let mut ways = grain(&web, &displace::normals(&web), 4.);
    fall(&web, &mut ways);
    // Welding may have moved points together. Look them up by place.
    let bits = |p: DVec3| p.to_array().map(|x| (x + 0.).to_bits());
    let at: std::collections::HashMap<[u64; 3], u32> = web.points.iter().zip(0..).map(|(p, i)| (bits(*p), i)).collect();
    Some(solid.points.iter().map(|p| at.get(&bits(*p)).map_or(DVec3::ZERO, |&i| ways[i as usize].normalize_or_zero())).collect())
}

#[cfg(test)]
mod tests {
    use crate::kernel::{
        doc::Axis,
        organic::{blend, displace, tests::rod},
    };
    use glam::DVec3;

    #[test]
    fn hair_lies_along_its_locks_and_falls() {
        let lock = |x: f64| rod(0.02, 0.6, Axis::Y, [x, 0., 0.]);
        let s = blend(&[&lock(0.), &lock(0.2)], &[], 0.01, Some(0.006)).unwrap();
        let ways = super::flow(&s).unwrap();
        assert_eq!(ways.len(), s.points.len());
        for (p, d) in s.points.iter().zip(&ways).filter(|(p, _)| p.y.abs() < 0.25) {
            assert!(d.y < -0.9, "{p}: {d}");
        }
    }
    /// Six locks melted into one at their roots, as in a fringe.
    #[test]
    fn every_lock_falls_although_they_share_a_root() {
        let bar = rod(0.02, 0.36, Axis::X, [0.15, 0.3, 0.]);
        let locks: Vec<_> = (0..6).map(|i| rod(0.014, 0.6, Axis::Y, [0.06 * f64::from(i), 0., 0.])).collect();
        let all: Vec<_> = locks.iter().chain([&bar]).collect();
        let s = blend(&all, &[], 0.02, Some(0.006)).unwrap();
        let ways = super::flow(&s).unwrap();
        for (p, d) in s.points.iter().zip(&ways).filter(|(p, _)| p.y > -0.27 && p.y < 0.2) {
            assert!(d.y < -0.9, "{p}: {d}");
        }
    }
    #[test]
    fn the_grain_runs_along_every_limb() {
        // Two limbs at a right angle, melted together.
        let (up, side) = (rod(0.05, 1., Axis::Y, [0.; 3]), rod(0.04, 0.8, Axis::X, [0.4, 0., 0.]));
        let s = blend(&[&up, &side], &[], 0.04, Some(0.012)).unwrap();
        let web = crate::kernel::organic::reduce::open(&s, "displace").unwrap();
        let normals = displace::normals(&web);
        let ways = super::grain(&web, &normals, 4.);
        let mut seen = [0, 0];
        for (p, d) in web.points.iter().zip(&ways) {
            let (limb, along) = if p.y.abs() > 0.15 && p.y.abs() < 0.4 {
                (0, DVec3::Y)
            } else if p.x > 0.2 && p.x < 0.7 {
                (1, DVec3::X)
            } else {
                continue;
            };
            seen[limb] += 1;
            assert!(d.dot(along).abs() > 0.9, "{p}: {d}");
        }
        assert!(seen.iter().all(|&n| n > 100), "{seen:?}");
    }
}
