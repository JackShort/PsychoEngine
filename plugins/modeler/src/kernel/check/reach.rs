//! Parts that reach between two places: whether what lies between the two
//! covers the whole way in every pose, and does not come out behind them.
use super::{Finding, Level, scene::Scene, text::{length, names, short}};
use crate::kernel::{
    doc::JointKind,
    reach::{self, Moment},
};
use std::collections::BTreeSet;

pub const APART: &str = "reach_apart";
pub const TOO_LONG: &str = "reach_too_long";
/// A gap or an overhang below this is no mistake, in metres.
const SLACK: f64 = 1e-3;

/// One way between two places, with the parts along it: first those that begin
/// at the near end, then those that begin at the far one.
struct Way {
    near: Vec<usize>,
    far: Vec<usize>,
}
fn ways(scene: &Scene) -> Vec<Way> {
    let parts = &scene.model.parts;
    let mut out: Vec<Way> = vec![];
    for i in scene.solid().filter(|&i| scene.reaches(i)) {
        let same = |k: usize| {
            let (Some(p), Some(q)) = (&parts[i].reach, &parts[k].reach) else { return false };
            parts[i].parent == parts[k].parent && p.to == q.to && p.from.distance(q.from) < 1e-4 && p.at.distance(q.at) < 1e-4
        };
        if let Some(w) = out.iter_mut().find(|w| same(w.near[0])) {
            w.near.push(i);
        } else if let Some(w) = out.iter_mut().find(|w| reach::halves(parts, i, w.near[0])) {
            w.far.push(i);
        } else {
            out.push(Way { near: vec![i], far: vec![] });
        }
    }
    out
}
/// How a joint value is written in a recipe.
fn told(scene: &Scene, m: &Moment) -> String {
    match m {
        Moment::Clip { name, time } => format!("at {} s of clip `{name}`", short(*time)),
        Moment::Joints(all) => {
            let one = |&(j, x): &(usize, f64)| {
                let slides = scene.part(j).joint.as_ref().is_some_and(|j| j.kind == JointKind::Slider);
                format!("`{}` at {}", scene.name(j), if slides { length(x) } else { format!("{}\u{b0}", short(scene.units(j, x))) })
            };
            format!("with {}", all.iter().map(one).collect::<Vec<_>>().join(" and "))
        }
    }
}
/// The values that joints start from.
fn off(m: &Moment) -> f64 {
    match m {
        Moment::Joints(all) => all.iter().map(|x| x.1.abs()).sum(),
        Moment::Clip { .. } => f64::MAX,
    }
}

pub fn findings(scene: &Scene) -> Vec<Finding> {
    ways(scene).iter().flat_map(|w| one(scene, w)).collect()
}
fn one(scene: &Scene, w: &Way) -> Vec<Finding> {
    let parts = &scene.model.parts;
    let lead = w.near[0];
    let (Some(r), Some(up)) = (&parts[lead].reach, parts[lead].parent) else { return vec![] };
    let grown = |i: &usize| (reach::extent(&parts[*i]), parts[*i].reach.as_ref().and_then(|r| r.run));
    let (near, far): (Vec<_>, Vec<_>) = (w.near.iter().map(grown).collect(), w.far.iter().map(grown).collect());
    let way = r.way.normalize_or_zero();
    // An eye around its pin comes out behind it by its own width.
    let thick = |i: &usize| parts[*i].solid.points.iter().map(|q| q.reject_from_normalized(way).length()).fold(0., f64::max);
    let eye = w.near.iter().chain(&w.far).map(thick).fold(0., f64::max) * 1.5 + SLACK;
    // The widest gap, and how far something comes out at either end.
    let look = |d: f64| -> (f64, f64) {
        let mut covered: Vec<[f64; 2]> = near
            .iter()
            .map(|&([lo, hi], run)| [lo, if run.is_some() { hi.max(d) } else { hi }])
            .chain(far.iter().map(|&([lo, hi], run)| [d - if run.is_some() { hi.max(d) } else { hi }, d - lo]))
            .collect();
        covered.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let (mut at, mut gap) = (0., 0f64);
        for [lo, hi] in &covered {
            gap = gap.max(lo - at);
            at = hi.max(at);
        }
        let tail = |ends: &[([f64; 2], _)]| ends.iter().map(|e: &([f64; 2], Option<reach::Run>)| -e.0[0]).fold(0., f64::max);
        // Whatever the other side already has there hides it, and what stretches
        // has no eye.
        let past = |own: &[([f64; 2], Option<reach::Run>)], other: f64| {
            own.iter().map(|e| e.0[1] - d - other.max(e.1.map_or(eye, |r| r.pitch))).fold(0., f64::max)
        };
        (gap.max(d - at), past(&near, tail(&far)).max(past(&far, tail(&near))))
    };
    let (seen, _) = reach::poses(parts, &scene.model.clips, up, r.to, |at, m| {
        let d = reach::distance(parts, lead, at);
        Some((d, look(d), m))
    });
    let all: Vec<usize> = w.near.iter().chain(&w.far).copied().collect();
    let called = names(&all.iter().map(|&i| scene.name(i)).collect::<Vec<_>>());
    let several = all.len() > 1;
    let mut out = vec![];
    let mut tell = |pick: &dyn Fn(&(f64, f64)) -> f64, make: &dyn Fn(f64, f64, &Moment, &Moment, f64) -> Finding| {
        let bad = || seen.iter().filter(|s| pick(&s.1) > SLACK);
        let Some(worst) = bad().max_by(|a, b| pick(&a.1).total_cmp(&pick(&b.1))) else { return };
        let first = bad().min_by(|a, b| off(&a.2).total_cmp(&off(&b.2))).unwrap_or(worst);
        let mut found = make(pick(&worst.1), worst.0, &worst.2, &first.2, first.0).parts(all.iter().map(|&i| scene.name(i)));
        if let Moment::Joints(m) = &worst.2 {
            found = found.pose(m.iter().map(|&(j, x)| (scene.name(j).to_owned(), scene.units(j, x))));
        }
        out.push(found);
    };
    let limit = |first: &Moment| match first {
        Moment::Joints(m) if off(first) > 1e-6 => {
            let list: BTreeSet<&str> = m.iter().map(|x| scene.name(x.0)).collect();
            format!(", or keep {} short of that", names(&list.into_iter().collect::<Vec<_>>()))
        }
        _ => String::new(),
    };
    let start = |first: &Moment, worst: &Moment| if first == worst { String::new() } else { format!(" It begins {}.", told(scene, first)) };
    tell(&|x| x.0, &|gap, d, worst, first, _| {
        let what = if several {
            format!("{called} come apart by {} {}, where their two places are {} from each other.", length(gap), told(scene, worst), length(d))
        } else {
            format!("{called} ends {} short of `{}` {}, where its two places are {} from each other.", length(gap), scene.name(r.to), told(scene, worst), length(d))
        };
        let fix = if several {
            format!("Make one of them {} longer{}.", length(gap + SLACK), limit(first))
        } else {
            format!("Add `stretch: true`, or a second part that reaches back from the other place, as the rod of a ram does{}.", limit(first))
        };
        Finding::new(Level::Problem, APART, what + &start(first, worst)).fix(fix)
    });
    tell(&|x| x.1, &|past, d, worst, first, _| {
        let what = format!("{called} {} out {} behind the far place {}, where the two places are only {} from each other.",
            if several { "come" } else { "comes" }, length(past), told(scene, worst), length(d));
        Finding::new(Level::Warning, TOO_LONG, what + &start(first, worst)).fix(format!("Make {} {} shorter{}.", if several { "the longer one" } else { "it" }, length(past), limit(first)))
    });
    out
}
