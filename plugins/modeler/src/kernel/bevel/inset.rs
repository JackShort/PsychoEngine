//! Move the sides of a flat outline inwards by their own widths. A side that
//! shrinks to nothing on the way leaves, and its neighbours meet instead, as
//! in the wavefront of a weighted straight skeleton (Aichholzer and others,
//! 1995). A front that splits the outline is not followed. The caller finds
//! that case because the new outline crosses itself.
use glam::DVec2;

/// One side of an outline that turns counter-clockwise. The widths at its two
/// ends differ only where a bevel fades out.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub from: DVec2,
    pub to: DVec2,
    pub widths: [f64; 2],
}
impl Line {
    fn way(&self) -> DVec2 {
        (self.to - self.from).normalize_or_zero()
    }
    fn moved(&self, share: f64) -> [DVec2; 2] {
        let n = self.way().perp() * share;
        [self.from + n * self.widths[0], self.to + n * self.widths[1]]
    }
}

pub struct Inset {
    /// Where the start of each side went. Equal numbers are one corner.
    pub image: Vec<usize>,
    pub corners: Vec<DVec2>,
}

pub fn inset(lines: &[Line]) -> Option<Inset> {
    let n = lines.len();
    let after = |i: usize| (i + 1) % n;
    let mut next: Vec<usize> = (0..n).map(after).collect();
    let mut previous: Vec<usize> = (0..n).map(|i| (i + n - 1) % n).collect();
    let mut alive = vec![true; n];
    let mut count = n;
    let corner = |a: usize, b: usize, share: f64| meet(&lines[a], &lines[b], after(a) == b, share);
    // Shares of the full move at which each side vanishes, if it does.
    let vanish = |i: usize, p: usize, q: usize| -> Option<f64> {
        let way = lines[i].way();
        let span = |share: f64| Some((corner(i, q, share)? - corner(p, i, share)?).dot(way));
        let (start, end) = (span(0.).unwrap_or(0.), span(1.).unwrap_or(f64::MIN));
        (end <= 1e-9 && lines[i].from != lines[i].to || end < -1e-9).then(|| if start <= 0. { 0. } else { start / (start - end) })
    };
    let mut when: Vec<Option<f64>> = (0..n).map(|i| vanish(i, previous[i], next[i])).collect();
    while let Some((i, _)) =
        (0..n).filter(|&i| alive[i]).filter_map(|i| when[i].map(|w| (i, w))).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
    {
        if count <= 3 {
            return None;
        }
        let (p, q) = (previous[i], next[i]);
        alive[i] = false;
        count -= 1;
        next[p] = q;
        previous[q] = p;
        when[p] = vanish(p, previous[p], q);
        when[q] = vanish(q, p, next[q]);
    }
    let mut corners = vec![];
    let mut starts = vec![usize::MAX; n];
    for i in (0..n).filter(|&i| alive[i]) {
        starts[i] = corners.len();
        corners.push(corner(previous[i], i, 1.)?);
    }
    let image: Vec<usize> = (0..n)
        .map(|mut at| {
            while !alive[at] {
                at = after(at);
            }
            starts[at]
        })
        .collect();
    // The two sides of an arm no wider than their moves leave together, however
    // long it is. Only what is small beside the move may go that way.
    let most = 4. * lines.iter().flat_map(|l| l.widths).fold(0., f64::max);
    let lost = |i: usize| {
        let (l, to) = (&lines[i], corners[image[i]]);
        let passed = (to - l.from).dot(l.way().perp()) >= 0.9 * l.widths[0].max(l.widths[1]) - 1e-9;
        !passed && to.distance(l.from).max(to.distance(l.to)) > most
    };
    if (0..n).any(|i| !alive[i] && lost(i)) {
        return None;
    }
    Some(Inset { image, corners })
}

/// Where two moved sides meet.
fn meet(a: &Line, b: &Line, joined: bool, share: f64) -> Option<DVec2> {
    let (u, v) = (a.way(), b.way());
    let (m, n) = (u.perp(), v.perp());
    let turn = u.perp_dot(v);
    if joined {
        let (w, x) = (a.widths[1] * share, b.widths[0] * share);
        if w == 0. && x == 0. {
            return Some(b.from);
        }
        if turn.abs() < 1e-5 {
            // Both sides run on in one line.
            let mid = (m + n).normalize_or_zero();
            return (u.dot(v) > 0.).then(|| b.from + mid * ((w + x) / 2.));
        }
        // The point at height `w` over one side and `x` over the other.
        return Some(b.from + (v * w - u * x) / turn);
    }
    let ([p, q], [r, s]) = (a.moved(share), b.moved(share));
    let (d, e) = ((q - p).normalize_or(u), (s - r).normalize_or(v));
    let turn = d.perp_dot(e);
    if turn.abs() < 1e-5 {
        return (d.dot(e) > 0. && (r - q).perp_dot(d).abs() < 1e-3 * r.distance(q).max(1e-9)).then_some((q + r) / 2.);
    }
    Some(p + d * ((r - p).perp_dot(e) / turn))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn outline(points: &[[f64; 2]], widths: &[f64]) -> Vec<Line> {
        (0..points.len())
            .map(|i| Line {
                from: DVec2::from_array(points[i]),
                to: DVec2::from_array(points[(i + 1) % points.len()]),
                widths: [widths[i]; 2],
            })
            .collect()
    }
    #[test]
    fn a_square_shrinks_only_where_asked() {
        let s = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
        let r = inset(&outline(&s, &[0.1, 0., 0., 0.2])).unwrap();
        let p: Vec<DVec2> = r.image.iter().map(|&i| r.corners[i]).collect();
        for (p, q) in p.iter().zip([[0.2, 0.1], [1., 0.1], [1., 1.], [0.2, 1.]]) {
            assert!(p.distance(DVec2::from_array(q)) < 1e-12, "{p}");
        }
    }
    #[test]
    fn an_inner_corner_moves_into_the_shape() {
        let s = [[0., 0.], [2., 0.], [2., 1.], [1., 1.], [1., 2.], [0., 2.]];
        let r = inset(&outline(&s, &[0., 0., 0.1, 0.1, 0., 0.])).unwrap();
        assert!(r.corners[r.image[3]].distance(DVec2::new(0.9, 0.9)) < 1e-12);
        // One side alone runs on past the corner, in line with the other.
        let r = inset(&outline(&s, &[0., 0., 0.1, 0., 0., 0.])).unwrap();
        assert!(r.corners[r.image[3]].distance(DVec2::new(1., 0.9)) < 1e-12);
    }
    #[test]
    fn a_long_arm_does_not_vanish_as_a_small_side_does() {
        // A plate with an arm 0.1 wide, long or short.
        let arm = |length: f64| [[0., 0.], [2., 0.], [2., 1.], [0.1, 1.], [0.1, 1. + length], [0., 1. + length]];
        assert!(inset(&outline(&arm(1.), &[0.04; 6])).is_some());
        assert!(inset(&outline(&arm(1.), &[0.06; 6])).is_none());
        assert!(inset(&outline(&arm(1.), &[0.2; 6])).is_none());
        assert!(inset(&outline(&arm(0.05), &[0.2; 6])).is_some());
    }
    #[test]
    fn small_sides_vanish_into_one_corner() {
        // A square with one corner cut off, moved further than the cut.
        let s = [[0., 0.], [1., 0.], [1., 0.95], [0.95, 1.], [0., 1.]];
        let r = inset(&outline(&s, &[0.2; 5])).unwrap();
        assert_eq!(r.corners.len(), 4);
        assert_eq!(r.image[2], r.image[3]);
        assert!(r.corners[r.image[2]].distance(DVec2::new(0.8, 0.8)) < 1e-12);
        assert!(inset(&outline(&s, &[0.6; 5])).is_none());
    }
}
