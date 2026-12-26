//! Findings about motion, one for each joint.
use super::{BUDGET, Cause, Drive, Hit, Untested, find};
use crate::kernel::{
    check::{
        Finding, Level,
        rest::Contacts,
        scene::Scene,
        text::{group, length, names, point, short},
    },
    doc::JointKind,
};

/// The code of the note about poses that were not tried.
pub const NOT_TESTED: &str = "motion_not_tested";

pub fn findings(scene: &Scene, contacts: &Contacts) -> Vec<Finding> {
    within(scene, contacts, BUDGET)
}
pub fn within(scene: &Scene, contacts: &Contacts, budget: u64) -> Vec<Finding> {
    let drives = Drive::all(scene);
    let (hits, missed) = find(scene, contacts, &drives, budget);
    let mut out = vec![];
    let (joints, clips): (Vec<Hit>, Vec<Hit>) = hits.into_iter().partition(|h| matches!(h.cause, Cause::Joints(_)));
    let (one, more): (Vec<Hit>, Vec<Hit>) = joints.into_iter().partition(|h| values(h).len() == 1);
    for family in group(one, |h| drives[values(h)[0].0].joint) {
        out.push(single(scene, &drives, family));
    }
    for family in group(more, |h| values(h).iter().map(|v| drives[v.0].joint).collect::<Vec<_>>()) {
        out.push(several(scene, &drives, &family));
    }
    for family in group(clips, |h| if let Cause::Clip { clip, .. } = h.cause { clip } else { 0 }) {
        out.extend(clip(scene, &family));
    }
    out.extend(untested(scene, &missed));
    out
}
/// What there was no budget for. Silence would read as "it all clears".
fn untested(scene: &Scene, missed: &Untested) -> Option<Finding> {
    let [a, b] = missed.example?.map(|i| scene.name(i));
    let mut list: Vec<String> = [
        (missed.one, "through the whole range of each joint"),
        (missed.two, "with every two joints moving"),
        (missed.all, "with all joints moving"),
    ]
    .into_iter()
    .filter(|m| m.0 > 0)
    .map(|(n, how)| format!("{n} of {} pairs of parts {how}", missed.pairs))
    .collect();
    let clips = &missed.clips;
    list.extend(clips.iter().take(3).map(|&(c, n)| format!("{n} pairs through clip `{}`", scene.model.clips[c].name)));
    if clips.len() > 3 {
        list.push(format!("pairs in {} more clips", clips.len() - 3));
    }
    Some(
        Finding::new(
            Level::Note,
            NOT_TESTED,
            format!("There are too many ways to move this model to try them all, so the likeliest collisions came first. Not tested: {}. One such pair is `{a}` and `{b}`.", list.join(", ")),
        )
        .fix(format!("Join parts that never move on their own, or pose `{a}` and `{b}` where they come close and look."))
        .parts([a, b]),
    )
}
fn values(h: &Hit) -> &[(usize, f64)] {
    if let Cause::Joints(v) = &h.cause { v } else { &[] }
}
/// A joint value in recipe units, with its unit.
fn value(scene: &Scene, d: &Drive, x: f64) -> String {
    if d.slide { length(x) } else { format!("{}\u{b0}", short(tidy(scene.units(d.joint, x)))) }
}
fn tidy(x: f64) -> f64 {
    (x * 10.).round() / 10.
}
/// The mover first, then what it runs into.
fn sides(scene: &Scene, d: &Drive, h: &Hit) -> [usize; 2] {
    let [a, b] = h.parts;
    let has = |i: usize| d.joints().any(|j| scene.items[i].joints.contains(&j));
    let [a, b] = if has(a) && !(has(b) && scene.reaches(b)) { [a, b] } else { [b, a] };
    [a, b].map(|i| scene.first(i))
}
fn intended(scene: &Scene, h: &Hit) -> bool {
    scene.intended(h.parts[0], h.parts[1])
}

fn single(scene: &Scene, drives: &[Drive], mut family: Vec<Hit>) -> Finding {
    let start = |h: &Hit| {
        let (d, x) = values(h)[0];
        (x - drives[d].rest()).abs()
    };
    family.sort_by(|a, b| intended(scene, a).cmp(&intended(scene, b)).then(start(a).total_cmp(&start(b))));
    let first = &family[0];
    let (d, x) = values(first)[0];
    let drive = &drives[d];
    let kind = scene.part(drive.joint).joint.as_ref().map(|j| j.kind);
    let [mover, other] = sides(scene, drive, first).map(|i| scene.name(i));
    let joint = scene.name(drive.joint);
    let total = (drive.range[1] - drive.range[0]).max(1e-9);
    let at_once = start(first) < total * 0.02;
    let (verb, noun) = match kind {
        Some(JointKind::Slider) => ("Sliding", "slides"),
        Some(JointKind::Ball) => ("Leaning", "leans"),
        _ => ("Turning", "turns"),
    };
    let own = if mover == joint { "it".to_string() } else { format!("`{mover}`") };
    let toward = if drive.ball { format!(" about {}", point(drive.axis)) } else { String::new() };
    let mut message = if at_once {
        format!("`{mover}` runs into `{other}` as soon as `{joint}` {noun}{toward} {} zero", if x < drive.rest() { "below" } else { "above" })
    } else {
        format!("{verb} `{joint}` to {}{toward} pushes {own} into `{other}`", value(scene, drive, x))
    };
    message += &format!(", up to {} deep", length(first.depth));
    if (first.worst[0] - x).abs() > total * 0.02 {
        message += &format!(" at {}", value(scene, drive, first.worst[0]));
    }
    message.push('.');
    let mut also: Vec<String> = vec![];
    for h in &family[1..] {
        let [_, o] = sides(scene, drive, h);
        let (e, x) = values(h)[0];
        if scene.name(o) != other || e != d || (x - values(first)[0].1).signum() * (x - drive.rest()).signum() < 0. {
            let line = format!("`{}` at {}", scene.name(o), value(scene, &drives[e], x));
            if !also.contains(&line) && also.len() < 3 {
                also.push(line);
            }
        }
    }
    if !also.is_empty() {
        message += &format!(" It also meets {}.", also.join(", "));
    }
    let level = if intended(scene, first) { Level::Warning } else { Level::Problem };
    let parts = family.iter().flat_map(|h| sides(scene, drive, h)).map(|i| scene.name(i));
    let mut finding = Finding::new(level, "joint_collision", message)
        .fix(fix(scene, drives, &family, d, at_once, other))
        .parts([joint].into_iter().chain(parts))
        .at(Some(first.at));
    if !drive.ball {
        finding = finding.pose([(joint.to_string(), scene.units(drive.joint, x))]);
    }
    finding
}

fn fix(scene: &Scene, drives: &[Drive], family: &[Hit], d: usize, at_once: bool, other: &str) -> String {
    let drive = &drives[d];
    let joint = scene.name(drive.joint);
    let moving = [drive.range[0], drive.range[1]];
    // The free range on either side of rest.
    let mut free = moving;
    for h in family.iter().filter(|h| !intended(scene, h) || intended(scene, &family[0])) {
        let (e, x) = values(h)[0];
        if e == d {
            if x >= drive.rest() { free[1] = free[1].min(x) } else { free[0] = free[0].max(x) }
        }
    }
    // Stop a little early, on a round number.
    let round = |x: f64, up: bool| {
        let u = scene.units(drive.joint, x);
        if u == 0. {
            return 0.;
        }
        let step = if drive.slide { 1e-3 } else { 1. };
        let u = if moving.contains(&x) { return u } else if up { (u / step).ceil() * step } else { (u / step).floor() * step };
        (u * 1e4).round() / 1e4 + 0.
    };
    let limits = [round(free[0], true), round(free[1], false)];
    let span = free[1] - free[0];
    if drive.endless {
        return format!("Make `{other}` clear the whole turn of `{joint}`, or move the pivot to the centre of what turns.");
    }
    if drive.ball {
        let lean = scene.units(drive.joint, free[1].min(-free[0])).floor().max(0.);
        return format!("Lower the lean limit of `{joint}` to {}, or shape `{other}` so it clears.", short(lean));
    }
    if at_once && span < (moving[1] - moving[0]) * 0.1 {
        let mirrored = family.iter().all(|h| (values(h)[0].1 > drive.rest()) == (values(&family[0])[0].1 > drive.rest()));
        let turn = if drive.slide { "Slide" } else { "Turn" };
        return if mirrored {
            format!("{turn} `{joint}` the other way by reversing its axis, or move its pivot to the outer edge that faces the opening.")
        } else {
            format!("Move the pivot of `{joint}` so it clears `{other}`, or leave a wider gap.")
        };
    }
    format!("Set the limits of `{joint}` to [{}, {}], or make room in `{other}`.", trim(limits[0]), trim(limits[1]))
}
fn trim(x: f64) -> String {
    format!("{}", (x * 1e4).round() / 1e4 + 0.)
}

fn several(scene: &Scene, drives: &[Drive], family: &[Hit]) -> Finding {
    let first = &family[0];
    let v: Vec<(&Drive, f64)> = values(first).iter().map(|v| (&drives[v.0], v.1)).collect();
    let last = v.last().map(|v| v.0).unwrap_or(&drives[0]);
    let [mover, other] = sides(scene, last, first).map(|i| scene.name(i));
    let at: Vec<String> = v.iter().map(|(d, x)| format!("`{}` at {}", scene.name(d.joint), value(scene, d, *x))).collect();
    let (head, tail) = at.split_at(at.len() - 1);
    let more = match family.len() {
        1 => String::new(),
        n => format!(" {} more pairs of parts meet the same way.", n - 1),
    };
    let alone = if v.len() == 2 { "Neither joint does this alone." } else { "No joint does this alone." };
    // Hinges that fold onto each other are common, and the game may never do it.
    let mut finding = Finding::new(
        Level::Note,
        "joints_collide",
        format!(
            "With {} and {}, `{mover}` runs into `{other}`, up to {} deep. {alone}{more}",
            head.join(", "),
            tail[0],
            length(first.depth)
        ),
    )
    .fix(format!("Tighten one joint's limits, or leave it if the game never moves {} that far.", if v.len() == 2 { "both" } else { "them all" }))
    .parts(v.iter().map(|v| v.0.joint).chain(family.iter().flat_map(|h| h.parts)).map(|i| scene.name(i)))
    .at(Some(first.at));
    // A ball leans two ways and has no single value.
    if v.iter().all(|(d, _)| !d.ball) || v.len() == 2 {
        finding = finding.pose(v.iter().filter(|(d, _)| !d.ball).map(|(d, x)| (scene.name(d.joint).to_string(), scene.units(d.joint, *x))));
    }
    finding
}

fn clip(scene: &Scene, family: &[Hit]) -> Option<Finding> {
    let when = |h: &Hit| if let Cause::Clip { time, .. } = h.cause { time } else { 0. };
    let first = family.iter().min_by(|a, b| when(a).total_cmp(&when(b)))?;
    let Cause::Clip { clip, time } = first.cause else { return None };
    let clip = &scene.model.clips[clip];
    let [a, b] = first.parts.map(|i| scene.name(i));
    let mut others: Vec<&str> = family.iter().flat_map(|h| h.parts).map(|i| scene.name(i)).collect();
    others.sort_unstable();
    others.dedup();
    let more = if family.len() > 1 { format!(" {} are involved over the whole clip.", names(&others)) } else { String::new() };
    Some(
        Finding::new(
            if family.iter().all(|h| intended(scene, h)) { Level::Note } else { Level::Warning },
            "clip_collision",
            format!(
                "At {} s of clip `{}`, `{a}` and `{b}` are {} into each other.{more}",
                short(time),
                clip.name,
                length(first.depth)
            ),
        )
        .fix("Change the keys around that time, or let one part finish before the other starts.")
        .parts([a, b].into_iter().chain(others))
        .at(Some(first.at)),
    )
}
