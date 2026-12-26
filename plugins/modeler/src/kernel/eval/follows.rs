//! Joints that move with another one: which leads, by how much, and how far
//! each one gets.
//!
//! A linkage that keeps the length of a link closes a loop, and for that no
//! short formula fits every case. So the driver goes through its whole range
//! in small steps from rest, and at each one the follower is put where the link
//! has its length again, next to where it was. That stays on the side of the
//! loop on which the model was built, also through the places where both sides
//! meet. What comes out is kept as a smooth curve with few points.
use super::{line, unknown_part};
use crate::kernel::{
    doc::{self, Doc, JointKind},
    fault::{Fault, Result},
    follow::{self, Follow, Way, bend},
    model::Part,
    reach,
};
use blake3::Hasher;
use glam::DAffine3;
use std::f64::consts::{PI, TAU};

/// Values that count as the same, in degrees and in metres.
const SAME: [f64; 2] = [0.05, 1e-4];
/// Pairs that one recipe may list for a joint.
const PAIRS: usize = 256;
/// Metres by which the kept curve may miss the length of its link.
const MISS: f64 = 2e-5;
/// Points of a curve.
const POINTS: usize = 96;

fn slides(p: &Part) -> bool {
    p.joint.as_ref().is_some_and(|j| j.kind == JointKind::Slider)
}
/// Turns without end, or as good as that.
fn free(p: &Part) -> bool {
    p.joint.as_ref().is_some_and(|j| j.limits.is_none() && j.kind != JointKind::Slider)
}
/// Recipe units in the model's own.
fn unit(p: &Part) -> f64 {
    if slides(p) { 1. } else { PI / 180. }
}
fn same(p: &Part) -> f64 {
    SAME[usize::from(slides(p))]
}
fn show(p: &Part, x: f64) -> String {
    let x = (x / unit(p) * 1e4).round() / 1e4 + 0.;
    if slides(p) { format!("{x} m") } else { format!("{}\u{b0}", (x * 100.).round() / 100. + 0.) }
}
/// For a line to copy, rounded inward so that it still fits.
fn inward([lo, hi]: [f64; 2], p: &Part) -> String {
    let step = if slides(p) { 1e3 } else { 10. };
    let [lo, hi] = [lo, hi].map(|x| x / unit(p) * step);
    format!("limits: [{}, {}]", (lo - 1e-6).ceil() / step + 0., (hi + 1e-6).floor() / step + 0.)
}

pub(super) fn settle(doc: &Doc, parts: &mut [Part]) -> Result<()> {
    let source = |name: &str| doc.parts.iter().find(|p| p.name == name);
    let asks: Vec<Option<&doc::Follows>> = parts.iter().map(|p| source(&p.name)?.joint.as_ref()?.follows.as_ref()).collect();
    if asks.iter().all(Option::is_none) {
        return Ok(());
    }
    let place = |parts: &[Part], name: &str| parts.iter().position(|p| p.name == name);
    let mut order = vec![];
    for i in 0..parts.len() {
        let mut row = vec![i];
        while let Some(&k) = row.last().filter(|k| !order.contains(*k)) {
            let Some(ask) = asks[k] else { break };
            let at = |e: Box<Fault>| e.part(&parts[k].name).line(source(&parts[k].name).and_then(|p| line(doc, p.node)));
            let Some(to) = place(parts, &ask.joint) else {
                return Err(at(unknown_part(doc, &ask.joint, &format!("The joint of `{}` follows", parts[k].name))));
            };
            if row.contains(&to) {
                let names: Vec<String> = row.iter().chain([&to]).skip_while(|&&r| r != to).map(|&r| format!("`{}`", parts[r].name)).collect();
                return Err(at(Fault::new("follow_cycle", format!("These joints follow each other in a circle, so none of them leads: {}.", names.join(" to ")))
                    .fix(format!("Leave `follows` out for the one that a hand or a motor moves, such as `{}`.", parts[to].name))));
            }
            row.push(to);
        }
        order.extend(row.into_iter().rev().filter(|&k| asks[k].is_some()));
    }
    let mut done = vec![false; parts.len()];
    for i in order {
        if std::mem::replace(&mut done[i], true) {
            continue;
        }
        let Some(ask) = asks[i] else { continue };
        let Some(leader) = place(parts, &ask.joint) else { continue };
        let link = ask.keeps.as_ref().map(|name| {
            place(parts, name).map(|k| (k, source(name).and_then(|p| p.reach.as_ref()).is_some_and(|r| r.stretch.is_some())))
                .ok_or_else(|| unknown_part(doc, name, &format!("The joint of `{}` keeps the length of", parts[i].name)))
        });
        let made = link.transpose().and_then(|link| one(parts, i, leader, ask, link));
        let (follows, limits) = made.map_err(|e| e.part(&parts[i].name).line(source(&parts[i].name).and_then(|p| line(doc, p.node))))?;
        let mut h = Hasher::new_derive_key("modeler joint that follows");
        h.update(parts[i].digest.as_bytes()).update(parts[leader].name.as_bytes());
        h.update(format!("{:?}{limits:?}", follows.way).as_bytes());
        parts[i].digest = h.finalize().to_hex().to_string();
        if let Some(j) = &mut parts[i].joint {
            (j.follows, j.limits) = (Some(follows), limits);
        }
    }
    Ok(())
}

/// How part `i` follows `leader`, and how far that takes it.
fn one(parts: &[Part], i: usize, leader: usize, ask: &doc::Follows, link: Option<(usize, bool)>) -> Result<(Follow, Option<[f64; 2]>)> {
    let (p, l) = (&parts[i], &parts[leader]);
    let (Some(own), name, other) = (&p.joint, &p.name, &l.name) else { return Err(Fault::new("follow_joint", "Only a part with a joint can follow another.")) };
    if matches!(own.kind, JointKind::Ball | JointKind::Screw) {
        return Err(Fault::new("follow_joint", format!("`{name}` has a {}, which cannot follow another joint.", if own.kind == JointKind::Ball { "ball joint" } else { "screw" }))
            .fix("Use a hinge, a slider or a spin. For a screw: a spin, with a slider that follows it by its pitch / 360."));
    }
    match &l.joint {
        None => {
            let joints: Vec<String> = parts.iter().filter(|q| q.joint.is_some() && q.name != *name).take(12).map(|q| format!("`{}`", q.name)).collect();
            return Err(Fault::new("follow_joint", format!("The joint of `{name}` follows `{other}`, which has none.")).fix(format!("Name a part with a joint{}.", if joints.is_empty() { String::new() } else { format!(": {}", joints.join(", ")) })));
        }
        Some(j) if j.kind == JointKind::Ball => {
            return Err(Fault::new("follow_joint", format!("`{name}` follows `{other}`, whose ball joint leans every way and has no single value.")).fix("Follow a hinge, a slider, a spin or a screw."));
        }
        _ => {}
    }
    if [ask.times.is_some(), ask.values.is_some(), ask.keeps.is_some()].iter().filter(|x| **x).count() > 1 {
        return Err(Fault::new("follow_way", format!("`{name}` says in more than one way how it follows `{other}`.")).fix("Keep one of times, values and keeps."));
    }
    let (round, scale) = (free(l), unit(p) / unit(l));
    let whole = l.joint.as_ref().and_then(|j| j.limits).or(round.then_some([0., TAU]));
    let way = if let Some((k, stretches)) = link {
        solve(parts, i, leader, k, stretches, whole)?
    } else if let Some(pairs) = &ask.values {
        values(p, l, pairs, whole)?
    } else {
        if ask.times.is_none() && slides(p) != slides(l) {
            return Err(Fault::new("follow_way", format!("`{name}` {} and `{other}` {}, so say how far it goes for each {}.",
                if slides(p) { "slides" } else { "turns" }, if slides(l) { "slides" } else { "turns" }, if slides(l) { "metre" } else { "degree" }))
                .fix(if slides(p) { format!("follows: {{ joint: \"{other}\", times: 0.05 / 360 }} for 5 cm in one turn") } else { format!("follows: {{ joint: \"{other}\", times: 360 / 0.5 }} for one turn in 0.5 m") }));
        }
        let times = ask.times.unwrap_or(1.);
        if !times.is_finite() || times.abs() < 1e-9 || times.abs() > 1e6 {
            return Err(Fault::new("follow_way", format!("`{name}` follows `{other}` {times} times, so it {}.", if times == 0. { "never moves" } else { "cannot say where it is" })).fix("times: -1"));
        }
        Way::Times(times * scale)
    };
    let made = Follow { leader, way, round, keeps: link.map(|l| l.0) };
    let endless = if round { made.rise().abs() > 1e-6 } else { whole.is_none() && matches!(made.way, Way::Times(_)) };
    if endless {
        if round && slides(p) {
            return Err(Fault::new("follow_endless", format!("`{other}` turns without end, and `{name}` would slide on with every turn.")).fix(format!("Let `{other}` be a hinge with limits, or let `{name}` go there and back with values: [[0, 0], [180, 0.1], [360, 0]].")));
        }
        if let Some(l) = own.limits {
            return Err(Fault::new("follow_limits", format!("`{name}` follows `{other}`, which has no limits, but stops at {} and {}.", show(p, l[0]), show(p, l[1]))).fix(format!("Give `{other}` the limits and leave them out for `{name}`.")));
        }
        return Ok((made, None));
    }
    let range = made.range(whole.unwrap_or(match &made.way {
        Way::Values(v) => [v[0][0], v[v.len() - 1][0]],
        _ => [0., 0.],
    }));
    let slack = same(p) * unit(p);
    if let Some([lo, hi]) = own.limits
        && (range[0] < lo - slack || range[1] > hi + slack)
    {
        // How far the leader may go before this one is past its own limits.
        let fits = |x: f64| (lo - slack..=hi + slack).contains(&made.value(x));
        let end = |to: f64| (1..=720).map(|k| to * f64::from(k) / 720.).take_while(|&x| fits(x)).last().unwrap_or(0.);
        let [a, b] = whole.unwrap_or([-1., 1.]);
        return Err(Fault::new("follow_limits", format!("`{other}` takes `{name}` from {} to {}, but the limits of `{name}` are {} to {}.", show(p, range[0]), show(p, range[1]), show(p, lo), show(p, hi)))
            .fix(format!("Leave the limits of `{name}` out, because they follow from `{other}`, or give `{other}` {}.", inward([end(a), end(b)], l))));
    }
    if own.kind == JointKind::Hinge && range[1] - range[0] > TAU + 1e-6 {
        return Err(Fault::new("follow_turns", format!("`{other}` turns `{name}` from {} to {}. A hinge covers at most 360\u{b0} in all.", show(p, range[0]), show(p, range[1]))).fix(format!("Give `{name}` a spin({{ axis, at }}) instead.")));
    }
    Ok((made, Some(range)))
}

fn values(p: &Part, l: &Part, pairs: &[[f64; 2]], whole: Option<[f64; 2]>) -> Result<Way> {
    let (name, other) = (&p.name, &l.name);
    let wrong = |what: String, fix: String| Err(Fault::new("follow_values", what).fix(fix));
    if pairs.len() < 2 || pairs.len() > PAIRS || pairs.iter().flatten().any(|x| !x.is_finite() || x.abs() > 1e6) {
        return wrong(format!("The values of `{name}` need 2 to {PAIRS} pairs of ordinary numbers."), format!("values: [[0, 0], [90, 45]] puts `{name}` at 45 when `{other}` is at 90"));
    }
    let mut all: Vec<[f64; 2]> = pairs.iter().map(|&[x, y]| [x * unit(l), y * unit(p)]).collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if let Some(w) = all.windows(2).find(|w| w[1][0] - w[0][0] < 1e-9) {
        return wrong(format!("The values of `{name}` have two pairs for `{other}` at {}.", show(l, w[0][0])), "Give each value of the other joint once.".into());
    }
    let (first, last) = (all[0], all[all.len() - 1]);
    let slack = same(l) * unit(l);
    if whole.is_some() && free(l) {
        if (last[0] - first[0] - TAU).abs() > slack {
            return wrong(format!("`{other}` turns without end, so the values of `{name}` must cover one whole turn. They go from {} to {}.", show(l, first[0]), show(l, last[0])), "values: [[0, 0], [180, 0.1], [360, 0]]".into());
        }
        let rise = (last[1] - first[1]) / TAU;
        if (last[1] - first[1]).abs() > same(p) * unit(p) && (slides(p) || (rise - rise.round()).abs() > 1e-3) {
            return wrong(format!("After a whole turn of `{other}` the values of `{name}` end at {} and not where they began, at {}, so it would jump.", show(p, last[1]), show(p, first[1])), format!("End with [{}, {}]", (last[0] / unit(l) * 100.).round() / 100., first[1] / unit(p)));
        }
    } else if let Some([lo, hi]) = whole
        && (first[0] > lo + slack || last[0] < hi - slack)
    {
        let end = if first[0] > lo + slack { lo } else { hi };
        return wrong(format!("`{other}` goes from {} to {}, but the values of `{name}` only cover {} to {}.", show(l, lo), show(l, hi), show(l, first[0]), show(l, last[0])),
            format!("Add a pair for `{other}` at {}.", (end / unit(l) * 1e4).round() / 1e4));
    }
    let made = Way::Values(all);
    let rest = Follow { leader: 0, way: made.clone(), round: free(l), keeps: None }.value(0.);
    if rest.abs() > same(p) * unit(p) {
        return wrong(format!("The model is built with both joints at 0, but the values put `{name}` at {} when `{other}` is at 0.", show(p, rest)), "Include the pair [0, 0], and count both joints from the pose you model in.".into());
    }
    Ok(made)
}

/// Where one part is, from its parents alone.
fn at(parts: &[Part], i: usize, value: &dyn Fn(usize) -> f64) -> DAffine3 {
    let p = &parts[i];
    let above = p.parent.map_or(DAffine3::IDENTITY, |k| at(parts, k, value));
    if let Some(r) = &p.reach {
        return above * r.local(&above, &at(parts, r.to, value));
    }
    let rest = above * DAffine3::from_translation(p.origin);
    p.joint.as_ref().map_or(rest, |j| rest * j.motion(value(i)))
}
/// The loop of a link: how much longer than at rest the way between its two
/// places is, for a value of the driver and one of the follower.
struct Loop<'a> {
    parts: &'a [Part],
    follower: usize,
    driver: usize,
    link: usize,
    long: f64,
    /// A small and a large step of the follower.
    steps: [f64; 2],
}
impl Loop<'_> {
    fn off(&self, x: f64, y: f64) -> f64 {
        fn value(l: &Loop, i: usize, x: f64, y: f64) -> f64 {
            if i == l.driver {
                x
            } else if i == l.follower {
                y
            } else {
                follow::of(&l.parts[i]).map_or(0., |f| f.value(value(l, f.leader, x, y)))
            }
        }
        let p = &self.parts[self.link];
        let (Some(r), Some(up)) = (&p.reach, p.parent) else { return 0. };
        let value = |i: usize| value(self, i, x, y);
        at(self.parts, up, &value).transform_point3(r.from).distance(at(self.parts, r.to, &value).transform_point3(r.at)) - self.long
    }
    /// The follower's values near `guess` at which the link has its length: the
    /// next one above it and the next below, the nearer first.
    fn near(&self, x: f64, guess: f64) -> Vec<f64> {
        let [step, most] = self.steps;
        let count = (most / step).ceil() as i32;
        let tight = self.long * 1e-10;
        let mut out = vec![];
        let here = self.off(x, guess);
        if here.abs() <= tight {
            return vec![guess];
        }
        let mut close = (here.abs(), guess);
        for way in [1., -1.] {
            let mut last = (guess, here);
            for k in 1..=count {
                let y = guess + way * step * f64::from(k);
                let off = self.off(x, y);
                if off.abs() < close.0 {
                    close = (off.abs(), y);
                }
                if (off < 0.) != (last.1 < 0.) {
                    let (mut a, mut b) = (last.0, y);
                    for _ in 0..48 {
                        let middle = (a + b) * 0.5;
                        if (self.off(x, middle) < 0.) == (last.1 < 0.) { a = middle } else { b = middle }
                    }
                    out.push((a + b) * 0.5);
                    break;
                }
                last = (y, off);
            }
        }
        if out.is_empty() {
            // Where the two sides of the loop meet it only touches zero.
            let (mut a, mut b) = (close.1 - step, close.1 + step);
            for _ in 0..60 {
                let (p, q) = (a + (b - a) / 3., b - (b - a) / 3.);
                if self.off(x, p).abs() < self.off(x, q).abs() { b = q } else { a = p }
            }
            let y = (a + b) * 0.5;
            if self.off(x, y).abs() < self.long.max(0.01) * 2e-6 {
                out.push(y);
            }
        }
        out.sort_by(|a, b| (a - guess).abs().total_cmp(&(b - guess).abs()));
        out
    }
}

/// The curve on which the length of `link` stays what it is at rest.
fn solve(parts: &[Part], i: usize, leader: usize, link: usize, stretches: bool, whole: Option<[f64; 2]>) -> Result<Way> {
    let [name, other, rod] = [i, leader, link].map(|k| &parts[k].name);
    let (Some(r), Some(up)) = (&parts[link].reach, parts[link].parent) else {
        return Err(Fault::new("follow_link", format!("`{name}` keeps the length of `{rod}`, which does not reach between two places.")).fix("Name a part with reach: { from, to } and without a joint."));
    };
    if stretches {
        return Err(Fault::new("follow_link", format!("`{name}` keeps the length of `{rod}`, but `{rod}` stretches.")).fix(format!("Leave `stretch` out for `{rod}`, or say with `values` how `{name}` follows.")));
    }
    let Some([lo, hi]) = whole else {
        return Err(Fault::new("follow_endless", format!("`{other}` slides without limits, so nobody can say how far `{name}` must go.")).fix(format!("Give `{other}` limits.")));
    };
    let paths = reach::paths(parts);
    let between = reach::between(&paths[up], &paths[r.to]);
    if !between.contains(&i) {
        return Err(Fault::new("follow_loop", format!("Turning `{name}` does not change how far apart the two places of `{rod}` are.")).fix(format!("One end of `{rod}` must be on `{name}`, or on a part that hangs on it.")));
    }
    let led = |k: usize| std::iter::successors(Some(k), |&k| follow::of(&parts[k]).map(|f| f.leader)).any(|k| k == leader);
    if !between.iter().any(|&k| k != i && led(k)) {
        return Err(Fault::new("follow_loop", format!("Moving `{other}` does not change how far apart the two places of `{rod}` are, so `{name}` would never move.")).fix(format!("One end of `{rod}` must be on `{other}`, or on a part that hangs on it.")));
    }
    if let Some(&k) = between.iter().find(|&&k| k != i && !led(k)) {
        let k = &parts[k].name;
        return Err(Fault::new("follow_loop", format!("How far apart the two places of `{rod}` are also hangs on `{k}`, which does not move with `{other}`.")).fix(format!("Let `{k}` follow `{other}`, or let `{name}` follow `{k}` if that one leads.")));
    }
    let long = r.way.length();
    let steps = if slides(&parts[i]) { [long * 2e-3, long * 0.4] } else { [0.5f64, 45.].map(f64::to_radians) };
    let all = Loop { parts, follower: i, driver: leader, link, long, steps };
    let probe = [-1., 1.].map(|k| all.off(0., k * steps[0]).abs()).into_iter().fold(0., f64::max);
    if long < 1e-6 || probe < long * 1e-9 {
        return Err(Fault::new("follow_loop", format!("Moving `{name}` does not change the length of `{rod}`, because their places are in line with its axis.")).fix(format!("Put the place on `{name}` away from its axis.")));
    }

    let step = if slides(&parts[leader]) { (hi - lo) / 400. } else { 0.5f64.to_radians() };
    let stops = parts[i].joint.as_ref().and_then(|j| j.limits);
    let mut row = vec![[0., 0.]];
    for end in if free(&parts[leader]) { vec![TAU] } else { vec![hi, lo] } {
        let count = (end.abs() / step).ceil() as usize;
        let mut done = vec![[0., 0.]];
        for k in 1..=count {
            let x = end * k as f64 / count as f64;
            // On along the line of the last two.
            let guess = match done[..] {
                [.., a, b] => b[1] * 2. - a[1],
                _ => 0.,
            };
            let mut found = all.near(x, guess);
            if let (1, [a, b, ..]) = (k, &found[..])
                && a.abs() > 0.25 * b.abs()
            {
                // At rest both sides of the loop meet. Limits tell which is meant.
                let inside = |y: f64| stops.is_some_and(|[lo, hi]| (lo..=hi).contains(&y));
                match (inside(*a), inside(*b)) {
                    (true, false) => {}
                    (false, true) => found.swap(0, 1),
                    _ => {
                        return Err(Fault::new("follow_either", format!("At rest `{rod}` and its place on `{name}` are in line, so `{name}` could go either way when `{other}` moves."))
                            .fix(format!("Model it a little bent the way it should go, or give `{name}` limits to one side, such as [0, 90].")));
                    }
                }
            }
            let Some(&y) = found.first() else {
                let (mut a, mut b) = (done[done.len() - 1][0], x);
                for _ in 0..20 {
                    let middle = (a + b) * 0.5;
                    if all.near(middle, guess).is_empty() { b = middle } else { a = middle }
                }
                let far = if end > 0. { [if free(&parts[leader]) { 0. } else { lo }, a] } else { [a, hi] };
                let what = if free(&parts[leader]) { format!("`{other}` cannot turn all the way round, because") } else { format!("`{other}` goes on to {}, but", show(&parts[leader], end)) };
                return Err(Fault::new("follow_reach", format!("{what} past {} `{rod}` with its {} no longer gets from one place to the other, wherever `{name}` is.", show(&parts[leader], a), format_args!("{:.4} m", long)))
                    .fix(format!("Give `{other}` {}, or move the places so that `{rod}` is longer or its lever shorter.", inward(far, &parts[leader]))));
            };
            done.push([x, y]);
        }
        done.remove(0);
        if end > 0. {
            row.extend(done);
        } else {
            done.reverse();
            done.extend(row);
            row = done;
        }
    }
    if free(&parts[leader])
        && let Some(last) = row.last_mut()
    {
        let turns = if slides(&parts[i]) { 0. } else { (last[1] / TAU).round() * TAU };
        if (last[1] - turns).abs() < same(&parts[i]) * unit(&parts[i]) {
            last[1] = turns;
        } else {
            return Err(Fault::new("follow_reach", format!("After a whole turn of `{other}` `{name}` is at {} and not back where it began.", show(&parts[i], last[1]))).fix(format!("Give `{other}` limits, or say with `values` how `{name}` follows.")));
        }
    }
    Ok(Way::Curve(thin(&all, &row)))
}

/// As few points of the row as show the same motion.
fn thin(all: &Loop, row: &[[f64; 2]]) -> Vec<[f64; 3]> {
    let steep = |k: usize| -> f64 {
        // Through the three points around it, or the last three at an end.
        let m = k.clamp(1, row.len().max(3) - 2);
        let (Some(a), Some(b), Some(c)) = (row.get(m - 1), row.get(m), row.get(m + 1)) else {
            return if row.len() == 2 { (row[1][1] - row[0][1]) / (row[1][0] - row[0][0]) } else { 0. };
        };
        let (p, q) = ((b[1] - a[1]) / (b[0] - a[0]), (c[1] - b[1]) / (c[0] - b[0]));
        let second = (q - p) / (c[0] - a[0]);
        p + second * (2. * row[k][0] - a[0] - b[0])
    };
    let points: Vec<[f64; 3]> = row.iter().enumerate().map(|(k, &[x, y])| [x, y, steep(k)]).collect();
    // The tolerance on the follower itself matters where the link hardly tells.
    let fine = if slides(&all.parts[all.follower]) { MISS * 2. } else { 2e-4 };
    for loose in 0..8 {
        let k = f64::from(1u32 << loose);
        let mut out = vec![0];
        while out[out.len() - 1] + 1 < points.len() {
            let from = out[out.len() - 1];
            let fits = |to: usize| points[from + 1..to].iter().all(|p| {
                let y = bend(points[from], points[to], p[0]);
                (y - p[1]).abs() < fine * k && all.off(p[0], y).abs() < MISS * k
            });
            let (mut to, mut far) = (from + 1, 1);
            while to + 1 < points.len() {
                let next = (to + far).min(points.len() - 1);
                if fits(next) {
                    to = next;
                    far *= 2;
                } else if far > 1 {
                    far = 1;
                } else {
                    break;
                }
            }
            out.push(to);
        }
        // Rest is a point of its own, so that both are exactly 0 there.
        if let Some(rest) = points.iter().position(|p| p[0] == 0.)
            && !out.contains(&rest)
        {
            out.push(rest);
            out.sort_unstable();
        }
        if out.len() <= POINTS || loose == 7 {
            let round = |x: f64| (x * 1e9).round() / 1e9;
            return out.into_iter().map(|k| points[k].map(round)).collect();
        }
    }
    points
}
