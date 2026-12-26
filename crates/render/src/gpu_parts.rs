//! What each named pass takes of a frame on the graphics card.
//!
//! Passes can overlap: a pass "begins" while the one before still runs. So each is
//! charged from the end of those before it, and the parts and what no part covers
//! come to the time of the frame exactly. A pass without a timer shows up as unnamed.
use crate::timing::{PASS_NAMES, Timer};

/// Passes with a timer besides the core ones. Screen programs share one name, as
/// do the faces of lamp shadows.
const OTHERS: [&str; 19] = [
    "interface",
    "screenPrograms",
    "particles",
    "fogLight",
    "depthPrepass",
    "lampShadows",
    "occlusion",
    "occlusionFilter",
    "shadowDistant0",
    "shadowDistant1",
    "transparent",
    "skin",
    "tileRequests",
    "shadowDetail",
    "cloudShadow",
    "cloudTrace",
    "cloudResolve",
    "geometryUnpack",
    "reflectionRays",
];
const CASTERS: &str = "sunCasters";
/// Names of the parts in the order of a [`Row`].
pub const NAMES: [&str; COUNT] = {
    let mut names = [CASTERS; COUNT];
    let mut i = 0;
    while i < PASS_NAMES.len() {
        names[i] = PASS_NAMES[i];
        i += 1;
    }
    while i < COUNT - 1 {
        names[i] = OTHERS[i - PASS_NAMES.len()];
        i += 1;
    }
    names
};
const COUNT: usize = PASS_NAMES.len() + OTHERS.len() + 1;

/// One frame, all times in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub frame: u32,
    pub span: f32,
    /// What no named pass covers.
    pub unnamed: f32,
    /// `None` for a pass that did not run.
    pub parts: [Option<f32>; COUNT],
}

/// The place in [`NAMES`] of a pair of timestamps. The marks at the start and the end of a frame have none.
pub(crate) fn part(pair: usize) -> Option<usize> {
    let core = PASS_NAMES.len();
    let lighting = Timer::lighting_pair(0) as usize;
    let screen = |i: usize| Timer::screen_pass_pair(i).map(|p| p as usize);
    Some(match pair {
        p if p <= core => p,
        15..=17 => core + 2 + pair - 15,
        p if (18..18 + crate::shadows::UPDATES).contains(&p) => core + 5,
        p if (lighting..lighting + crate::timing::LIGHTING_PAIRS).contains(&p) => core + 6 + p - lighting,
        p if (0..world::graphics::MAX_SCREEN_PASSES).any(|i| screen(i) == Some(p)) => core + 1,
        _ => return None,
    })
}

/// Split a frame between `start` and `end`, in device ticks, among the passes that ran in it.
pub(crate) fn split(frame: u32, [start, end]: [u64; 2], passes: &mut [(u64, u64, usize)], ms: f32) -> Row {
    passes.sort_unstable();
    let mut row = Row { frame, span: end.saturating_sub(start) as f32 * ms, unnamed: 0., parts: [None; COUNT] };
    let (mut done, mut unnamed) = (start, 0);
    for &mut (from, to, part) in passes {
        let (from, to) = (from.clamp(start, end.max(start)), to.min(end));
        unnamed += from.saturating_sub(done);
        *row.parts[part].get_or_insert(0.) += to.saturating_sub(from.max(done)) as f32 * ms;
        done = done.max(to);
    }
    row.unnamed = (unnamed + end.saturating_sub(done)) as f32 * ms;
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_timer_has_a_name_of_its_own() {
        let distinct = NAMES.iter().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(distinct.len(), COUNT);
        let name = |pair: u32| part(pair as usize).map(|p| NAMES[p]);
        assert_eq!([0, 9, 10, 15, 16, 17, 18, 20].map(name), ["culling", "transfer", "interface", "particles", "fogLight", "depthPrepass", "lampShadows", "lampShadows"].map(Some));
        let lighting = [(0, "occlusion"), (2, "shadowDistant0"), (4, "transparent"), (5, "skin"), (6, "tileRequests"), (7, "shadowDetail"),
            (crate::clouds::RESOLVE_TIMING_PAIR, "cloudResolve"), (crate::visbuffer::VIS_TIMING_PAIR, "geometryUnpack"), (12, "reflectionRays"), (13, "sunCasters")];
        for (i, wanted) in lighting {
            assert_eq!(name(Timer::lighting_pair(i)), Some(wanted));
        }
        for i in 0..world::graphics::MAX_SCREEN_PASSES {
            assert_eq!(name(Timer::screen_pass_pair(i).unwrap()), Some("screenPrograms"));
        }
        // All but the marks at the start of a frame and at the end of the one before.
        assert_eq!((0..crate::timing::PAIR_COUNT).filter(|&p| part(p).is_none()).count(), 2);
    }

    #[test]
    fn parts_and_the_rest_come_to_the_whole_frame() {
        let sum = |r: &Row| r.parts.iter().flatten().sum::<f32>() + r.unnamed;
        // A gap at the start, one between passes, one at the end.
        let row = split(7, [100, 200], &mut [(150, 180, 4), (110, 140, 0)], 1.);
        assert_eq!((row.frame, row.span, row.unnamed, row.parts[0], row.parts[4], row.parts[1]), (7, 100., 40., Some(30.), Some(30.), None));
        // One that begins inside another pays from the end of that, and one wholly inside pays nothing.
        let row = split(1, [0, 100], &mut [(0, 60, 0), (20, 40, 1), (50, 100, 2)], 1.);
        assert_eq!((row.unnamed, row.parts[0], row.parts[1], row.parts[2]), (0., Some(60.), Some(0.), Some(40.)));
        // Passes of one name add up. What the frame before still drew is not of this one.
        let row = split(1, [10, 100], &mut [(0, 30, 5), (40, 50, 5), (120, 130, 6)], 0.5);
        assert_eq!((row.span, row.unnamed, row.parts[5], row.parts[6]), (45., 30., Some(15.), Some(0.)));
        for passes in [&mut [(5, 9, 1), (7, 30, 2), (29, 31, 3)][..], &mut [], &mut [(0, 500, 1)], &mut [(90, 95, 1), (0, 3, 2)]] {
            let row = split(1, [4, 100], passes, 1.);
            assert_eq!((sum(&row), row.span), (96., 96.));
        }
        // A frame that the one before covers wholly.
        assert_eq!(sum(&split(1, [50, 40], &mut [(20, 40, 1)], 1.)), 0.);
    }
}
