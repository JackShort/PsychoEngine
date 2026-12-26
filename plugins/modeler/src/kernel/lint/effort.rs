//! What a look at a scene may cost. A pair of things is weighed first, by a
//! walk that keeps nothing, and measured only if that is bounded.
use super::Placed;
use crate::kernel::{
    check::{body::Body, scene::{apart, moved}},
    solid::Bounds,
};
use glam::DAffine3;

/// Pairs of triangles that one pair of things may bring together. The search
/// for the depth keeps up to 200 bytes for each of them.
pub const PAIRS: usize = 2_000_000;
/// Pairs of things over this are measured one after the other, so that only
/// one of them needs much memory at a time.
pub const HEAVY: usize = 100_000;
/// Triangles that all shapes together may have. Each takes about 450 bytes.
pub const TRIANGLES: usize = 3_000_000;

/// Visit the pairs of shells whose boxes come within `reach`, with the sheets
/// of each as one more shell. `place` goes from the second thing to the first.
/// Returns false to stop.
pub(super) fn couples<'a>(a: &'a Placed, b: &'a Placed, reach: f64, sheets: bool, mut visit: impl FnMut(&'a Body, &'a Body, &DAffine3) -> bool) {
    let place = a.place.inverse() * b.place;
    let (Some(whole_a), Some(whole_b)) = (a.shape.bounds, b.shape.bounds) else { return };
    let (near, far) = (moved(whole_a, &place.inverse()), moved(whole_b, &place));
    let bodies = |p: &'a Placed| p.shape.shells.iter().map(|s| &s.body).chain(sheets.then_some(&p.shape.sheets)).filter_map(|b| Some((b, b.bounds()?)));
    let mine: Vec<(&Body, Bounds)> = bodies(a).filter(|m| apart(m.1, far) <= reach).collect();
    let mut theirs: Vec<(&Body, Bounds)> = bodies(b).filter(|n| apart(n.1, near) <= reach).map(|(n, b)| (n, moved(b, &place))).collect();
    theirs.sort_by(|x, y| x.1.min.x.total_cmp(&y.1.min.x));
    for (m, own) in mine {
        for (n, other) in theirs.iter().take_while(|n| n.1.min.x <= own.max.x + reach) {
            if apart(own, *other) <= reach && !visit(m, n, &place) {
                return;
            }
        }
    }
}

/// How many pairs of triangles lie within `reach` of each other. Stops at
/// `most`, and then says one more.
pub fn weigh(a: &Placed, b: &Placed, reach: f64, most: usize) -> usize {
    let mut count = 0;
    // Sheets have no inside, so that only a few of their points are looked at.
    couples(a, b, reach, false, |m, n, place| {
        // A look at two boxes costs less than one at two triangles, but not nothing.
        count += 1;
        m.pairs(n, place, reach, |_, _| true, |_, _| {
            count += 1;
            count <= most
        });
        count <= most
    });
    count.min(most + 1)
}
