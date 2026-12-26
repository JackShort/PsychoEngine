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
const NAMES: [&str; COUNT] = {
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

/// Who took the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    Pass(&'static str),
    /// A plugin and the stage it recorded in.
    Plugin(&'static str, &'static str),
}
impl std::fmt::Display for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pass(name) => f.write_str(name),
            Self::Plugin(id, stage) => write!(f, "plugin.{id}.{stage}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub name: Name,
    /// From the start of the frame. Below zero for work ahead of it.
    pub at: f32,
    pub ms: f32,
}
/// One frame, all times in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub frame: u32,
    /// When it began, by the clock of the graphics card.
    pub start: f64,
    pub span: f32,
    /// What was submitted on its own before the frame, and is not in `span`.
    pub ahead: f32,
    /// What no part covers.
    pub unnamed: f32,
    /// Those that ran, in the order they began. They and `unnamed` come to `span` and `ahead`.
    pub parts: Vec<Part>,
    /// Whether the parts go around all work, and not only around passes with a timer.
    pub whole: bool,
}

/// The name of a pair of timestamps. The marks at the start and the end of a frame have none.
pub(crate) fn name(pair: usize) -> Option<Name> {
    Some(Name::Pass(NAMES[part(pair)?]))
}
fn part(pair: usize) -> Option<usize> {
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

/// Split a frame between `start` and `end`, in device ticks, among the parts that ran in it.
pub(crate) fn split(frame: u32, [start, end]: [u64; 2], passes: &mut [(u64, u64, Name)], ms: f32) -> Row {
    passes.sort_unstable();
    let mut row = Row { frame, start: start as f64 * ms as f64, span: end.saturating_sub(start) as f32 * ms, ahead: 0., unnamed: 0., parts: vec![], whole: false };
    let (mut done, mut unnamed) = (start, 0);
    for &mut (from, to, name) in passes {
        let (from, to) = (from.clamp(start, end.max(start)), to.min(end));
        unnamed += from.saturating_sub(done);
        let from = from.max(done);
        row.parts.push(Part { name, at: (from - start) as f32 * ms, ms: to.saturating_sub(from) as f32 * ms });
        done = done.max(to);
    }
    row.unnamed = (unnamed + end.saturating_sub(done)) as f32 * ms;
    row
}

impl Row {
    /// Work that was submitted before the frame.
    pub(crate) fn before(&mut self, part: Part) {
        self.ahead += part.ms;
        self.parts.insert(0, part);
    }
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
        let [a, b, c] = ["a", "b", "c"].map(Name::Pass);
        let list = |r: &Row| r.parts.iter().map(|p| (p.name, p.at, p.ms)).collect::<Vec<_>>();
        let sum = |r: &Row| r.parts.iter().map(|p| p.ms).sum::<f32>() + r.unnamed;
        // A gap at the start, one between passes, one at the end.
        let row = split(7, [100, 200], &mut [(150, 180, b), (110, 140, a)], 1.);
        assert_eq!((row.frame, row.start, row.span, row.unnamed, list(&row)), (7, 100., 100., 40., vec![(a, 10., 30.), (b, 50., 30.)]));
        // One that begins inside another pays from the end of that, and one wholly inside pays nothing.
        let row = split(1, [0, 100], &mut [(0, 60, a), (20, 40, b), (50, 100, c)], 1.);
        assert_eq!((row.unnamed, list(&row)), (0., vec![(a, 0., 60.), (b, 60., 0.), (c, 60., 40.)]));
        // What the frame before still drew is not of this one.
        let mut row = split(1, [10, 100], &mut [(0, 30, a), (40, 50, a), (120, 130, b)], 0.5);
        assert_eq!((row.span, row.unnamed, list(&row)), (45., 30., vec![(a, 0., 10.), (a, 15., 5.), (b, 45., 0.)]));
        // Work before the frame is on top.
        row.before(Part { name: c, at: -4., ms: 2. });
        row.before(Part { name: a, at: -9., ms: 1. });
        assert_eq!((row.span, row.ahead, sum(&row)), (45., 3., 48.));
        for passes in [&mut [(5, 9, a), (7, 30, b), (29, 31, c)][..], &mut [], &mut [(0, 500, a)], &mut [(90, 95, a), (0, 3, b)]] {
            let row = split(1, [4, 100], passes, 1.);
            assert_eq!((sum(&row), row.span), (96., 96.));
        }
        // A frame that the one before covers wholly.
        assert_eq!(sum(&split(1, [50, 40], &mut [(20, 40, a)], 1.)), 0.);
        assert_eq!([a, Name::Plugin("ocean", "water")].map(|n| n.to_string()), ["a", "plugin.ocean.water"]);
    }
}
