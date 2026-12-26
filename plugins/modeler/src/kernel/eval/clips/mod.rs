//! Keyed joint values and free motion become local transforms.
//!
//! Players interpolate between transforms along the shortest way, so a turn is
//! sampled at least every 60 degrees, and eased motion often enough to follow
//! its curve. A loop ends in the pose it started from.
mod goals;

use super::{line, reaches};
use crate::kernel::{
    doc::{self, Doc, JointKind, PoseKey},
    fault::{Fault, Result, nearest},
    follow,
    model::{Bone, Clip, Joint, Key, Part, Skeleton, Target, Track, slerp},
    place::sin_cos,
};
use glam::{DQuat, DVec3};
use std::collections::BTreeSet;

pub const MAX_KEYS: usize = 20_000;
/// Keys closer than this are one moment.
const NEAR: f64 = 1e-3;
/// How long a held value takes to jump. Still distinct as a 32-bit float.
const JUMP: f64 = 1e-4;
/// Largest turn between two samples in degrees. Two of these add up to less
/// than half a turn, for a joint that turns while its part does too.
const TURN: f64 = 60.;
/// How far an eased turn may stray from its curve, in degrees.
const STRAY: f64 = 0.25;
/// How far a joint that follows another may stray from it, in metres.
const FOLLOWS: f64 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ease {
    Linear,
    Smooth,
    Step,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Unit {
    #[default]
    Metres,
    Degrees,
    Factor,
}
/// One animated quantity. A joint value uses only X.
#[derive(Default)]
struct Channel {
    unit: Unit,
    keys: Vec<(f64, DVec3, Ease)>,
}
/// A whole turn at a moment. Between two of them a bone takes the short way.
type Turned = (f64, DQuat, Ease);

pub(super) fn resolve(doc: &Doc, parts: &[Part], skeleton: Option<&Skeleton>) -> Result<Vec<Clip>> {
    let mut names = BTreeSet::new();
    let mut out = vec![];
    for clip in &doc.clips {
        if clip.name.is_empty() || !names.insert(&clip.name) {
            return Err(Fault::new("clip_name", format!("Every clip needs its own name. `{}` is empty or used twice.", clip.name))
                .fix("\"open\""));
        }
        if !(clip.seconds > NEAR && clip.seconds <= 3600.) {
            return Err(Fault::new("clip_length", format!("Clip `{}` lasts {} seconds. It needs more than 0 and up to 3600.", clip.name, clip.seconds))
                .fix("seconds: 1"));
        }
        if clip.tracks.is_empty() {
            return Err(Fault::new("clip_empty", format!("Clip `{}` moves nothing.", clip.name)).fix("Give it a track for at least one part."));
        }
        let mut seen = BTreeSet::new();
        let mut tracks = vec![];
        let goals = goals::has(clip);
        for t in &clip.tracks {
            let source = doc.parts.iter().find(|p| p.name == t.part).and_then(|p| line(doc, p.node));
            let at = |e: Box<Fault>| e.part(&t.part).line(source);
            if !seen.insert(&t.part) {
                return Err(at(Fault::new("clip_track", format!("Clip `{}` has two tracks for `{}`.", clip.name, t.part))
                    .fix("Put all of its keys in one track.")));
            }
            if !goals {
                tracks.push(track(clip, t, parts, skeleton, None).map_err(at)?);
            }
        }
        if goals {
            tracks = goals::tracks(clip, parts, skeleton)?;
        }
        led(doc, clip, parts, &mut tracks)?;
        out.push(Clip { name: clip.name.clone(), seconds: clip.seconds, looping: clip.looping, tracks });
    }
    Ok(out)
}

/// Joints that follow others move along with what the clip gives those.
fn led(doc: &Doc, clip: &doc::Clip, parts: &[Part], tracks: &mut Vec<Track>) -> Result<()> {
    let at = |i: usize, e: Box<Fault>| e.part(&parts[i].name).line(doc.parts.iter().find(|p| p.name == parts[i].name).and_then(|p| line(doc, p.node)));
    for t in tracks.iter() {
        if let Target::Part(i) = t.target
            && follow::of(&parts[i]).is_some()
        {
            let (name, head) = (&parts[i].name, &parts[follow::head(parts, i)].name);
            return Err(at(i, Fault::new("clip_follows", format!("Clip `{}` moves `{name}`, whose joint follows `{head}` and has no value of its own.", clip.name))
                .fix(format!("Leave `{name}` out and move `{head}`. The other goes along by itself."))));
        }
    }
    // Nothing in a clip can be further away than this.
    let far = parts.iter().map(|p| p.origin.length() + p.solid.points.iter().map(|q| q.length()).fold(0., f64::max)).fold(0.05, f64::max);
    for i in (0..parts.len()).filter(|&i| follow::of(&parts[i]).is_some()) {
        let head = follow::head(parts, i);
        let (Some(j), Some(lead)) = (&parts[i].joint, &parts[head].joint) else { continue };
        let (Some(led), Some(source)) = (tracks.iter().find(|t| t.target == Target::Part(head)), clip.tracks.iter().find(|t| t.part == parts[head].name)) else { continue };
        let slides = lead.kind == JointKind::Slider;
        let mut value = pick(&ordered(clip, source)?, if slides { Unit::Metres } else { Unit::Degrees }, &|k| k.value.map(|x| DVec3::new(x, 0., 0.)));
        if value.keys.is_empty() {
            return Err(at(head, Fault::new("clip_follows", format!("Clip `{}` moves `{}` freely, but `{}` follows its joint, and that has no value here.", clip.name, parts[head].name, parts[i].name))
                .fix("Give the keys a value of the joint, such as [0.5, 45].")));
        }
        if clip.looping {
            close(&mut value, clip, &source.part, lead.kind == JointKind::Screw)?;
        }
        let times: Vec<f64> = led.keys.iter().map(|k| k.time).collect();
        // What a player shows of the leader, which goes straight between keys.
        let leads: Vec<f64> = times.iter().map(|&t| value.at(t).map_or(0., |v| if slides { v.x } else { v.x.to_radians() })).collect();
        let own = |time: f64| {
            let k = times.partition_point(|t| *t <= time).clamp(1, times.len().max(2) - 1);
            let x = match (times.get(k - 1), times.get(k)) {
                (Some(a), Some(b)) => leads[k - 1] + (leads[k] - leads[k - 1]) * (time - a) / (b - a),
                _ => leads[0],
            };
            follow::values(parts, |p| if p == head { x } else { 0. })[i]
        };
        let pose = |time: f64| {
            let y = own(time);
            let (translation, rotation) = if j.kind == JointKind::Slider { (j.axis * y, DQuat::IDENTITY) } else { (DVec3::ZERO, turn(j.axis, y.to_degrees())) };
            Key { time, translation: parts[i].origin + translation, rotation, scale: DVec3::ONE }
        };
        let steep: f64 = std::iter::successors(follow::of(&parts[i]), |f| follow::of(&parts[f.leader])).map(|f| f.steepest()).product();
        let lead_at = |time: f64| times.iter().position(|t| *t >= time).map_or(0., |k| leads[k]);
        let steps = |from: f64, to: f64| {
            let turn = if j.kind == JointKind::Slider { 0. } else { ((lead_at(to) - lead_at(from)).abs() * steep).to_degrees() };
            (turn / TURN).ceil().clamp(1., MAX_KEYS as f64)
        };
        let tip = crate::kernel::solid::basis(j.axis).x_axis * far;
        let keys = reaches::sampled(&times, steps, pose, tip, FOLLOWS);
        if keys.len() > MAX_KEYS {
            return Err(at(i, Fault::new("clip_keys", format!("Clip `{}` needs more than {MAX_KEYS} samples for `{}`, which is the limit.", clip.name, parts[i].name)).fix("Loop a shorter clip, or turn less between its keys.")));
        }
        if clip.looping
            && let (Some(a), Some(b)) = (keys.first(), keys.last())
            && a.translation.distance(b.translation) + a.rotation.angle_between(b.rotation) > 1e-3
        {
            let back = |y: f64| if j.kind == JointKind::Slider { y } else { y.to_degrees() };
            return Err(at(i, Fault::new("clip_open_loop", format!("Clip `{}` loops, but `{}`, which follows `{}`, starts at {:.2} and ends at {:.2}, so it would jump.", clip.name, parts[i].name, parts[head].name, back(own(0.)), back(own(clip.seconds))))
                .fix(format!("Let `{}` turn as often as it takes for both to be back.", parts[head].name))));
        }
        tracks.push(Track { target: Target::Part(i), keys });
    }
    Ok(())
}

fn target(clip: &doc::Clip, t: &doc::Track, parts: &[Part], bones: &[Bone]) -> Result<Target> {
    if let Some(i) = parts.iter().position(|p| p.name == t.part) {
        return Ok(Target::Part(i));
    }
    if let Some(i) = bones.iter().position(|b| b.name == t.part) {
        return Ok(Target::Bone(i));
    }
    let names = || parts.iter().map(|p| p.name.as_str()).chain(bones.iter().map(|b| b.name.as_str()));
    let list = names().take(16).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    Err(Fault::new("unknown_part", format!("Clip `{}` moves `{}`, but there is no such part. Parts: {list}.", clip.name, t.part))
        .fix(nearest(&t.part, names()).map_or("Use a name from the list.".into(), |n| format!("`{n}`"))))
}
/// `turns` replaces the track's own `rotate` keys.
fn track(clip: &doc::Clip, t: &doc::Track, parts: &[Part], skeleton: Option<&Skeleton>, turns: Option<Vec<Turned>>) -> Result<Track> {
    let target = target(clip, t, parts, skeleton.map_or(&[][..], |s| &s.bones))?;
    let joint = if let Target::Part(i) = target { parts[i].joint.as_ref() } else { None };
    let keys = ordered(clip, t)?;
    if joint.is_none() && keys.iter().any(|(_, k, _)| k.value.is_some()) {
        return Err(Fault::new("clip_no_joint", format!("Clip `{}` sets a joint value on `{}`, which has no joint.", clip.name, t.part))
            .fix("Give the part a hinge or slider, or animate `move` and `rotate` instead."));
    }
    let slides = joint.is_some_and(|j| j.kind == JointKind::Slider);
    let mut channels = [
        pick(&keys, if slides { Unit::Metres } else { Unit::Degrees }, &|k| k.value.map(|x| DVec3::new(x, 0., 0.))),
        pick(&keys, Unit::Metres, &|k| k.move_by.map(DVec3::from_array)),
        pick(&keys, Unit::Degrees, &|k| k.rotate.map(DVec3::from_array).filter(|_| turns.is_none())),
        pick(&keys, Unit::Factor, &|k| k.scale.map(DVec3::from_array)),
    ];
    if clip.looping {
        let climbs = joint.is_some_and(|j| j.kind == JointKind::Screw);
        for (k, c) in channels.iter_mut().enumerate() {
            close(c, clip, &t.part, k == 0 && climbs)?;
        }
    }
    build(clip, &t.part, target, (parts, skeleton), channels, turns.unwrap_or_default())
}
fn pick(keys: &[(f64, &PoseKey, Ease)], unit: Unit, get: &dyn Fn(&PoseKey) -> Option<DVec3>) -> Channel {
    Channel { unit, keys: keys.iter().filter_map(|(time, k, ease)| Some((*time, get(k)?, *ease))).collect() }
}
/// The `move` keys of a track, on their own.
fn moves(clip: &doc::Clip, t: &doc::Track) -> Result<Channel> {
    let mut c = pick(&ordered(clip, t)?, Unit::Metres, &|k| k.move_by.map(DVec3::from_array));
    if clip.looping {
        close(&mut c, clip, &t.part, false)?;
    }
    Ok(c)
}
fn build(
    clip: &doc::Clip,
    name: &str,
    target: Target,
    (parts, skeleton): (&[Part], Option<&Skeleton>),
    channels: [Channel; 4],
    turns: Vec<Turned>,
) -> Result<Track> {
    let bones = skeleton.map_or(&[][..], |s| &s.bones);
    let (rest, joint) = match target {
        Target::Part(i) => (parts[i].origin, parts[i].joint.as_ref()),
        Target::Bone(i) => (bones[i].head - bones[i].parent.map_or(DVec3::ZERO, |p| bones[p].head), None),
    };
    if clip.looping
        && let (Some(a), Some(b)) = (turns.first(), turns.last())
        && b.0 >= clip.seconds
        && a.1.angle_between(b.1).to_degrees() > 0.01
    {
        return Err(Fault::new("clip_open_loop", format!("Clip `{}` loops, but `{name}` ends in another pose than it starts in, so it would jump.", clip.name))
            .fix("End with the first key, or end the keys earlier and the loop returns by itself."));
    }
    let Some(times) = times(&channels, &turns, clip.seconds) else {
        return Err(Fault::new("clip_keys", format!("Clip `{}` needs more than {MAX_KEYS} samples for `{name}`, which is the limit.", clip.name))
            .fix("Loop a shorter clip, or turn less between its keys."));
    };
    let keys = times.into_iter().map(|time| pose(&channels, &turns, rest, joint, time)).collect();
    Ok(Track { target, keys })
}

fn ordered<'a>(clip: &doc::Clip, t: &'a doc::Track) -> Result<Vec<(f64, &'a PoseKey, Ease)>> {
    let (name, part) = (&clip.name, &t.part);
    if t.keys.is_empty() {
        return Err(Fault::new("clip_track", format!("The track for `{part}` in clip `{name}` has no keys.")).fix("keys: [{ time: 0, value: 0 }, { time: 1, value: 90 }]"));
    }
    let mut out = vec![];
    for k in &t.keys {
        let time = if (k.time - clip.seconds).abs() < NEAR {
            clip.seconds
        } else if k.time.abs() < NEAR {
            0.
        } else {
            k.time
        };
        if !(0. ..=clip.seconds).contains(&time) {
            return Err(Fault::new("clip_time", format!("Clip `{name}` has a key for `{part}` at {} s, but it lasts {} s.", k.time, clip.seconds))
                .fix(format!("Move the key, or use `seconds: {}`.", k.time.abs())));
        }
        let all = [k.value.map(|v| [v; 3]), k.move_by, k.rotate, k.scale];
        if all.iter().all(Option::is_none) && !goals::any(k) {
            return Err(Fault::new("clip_key", format!("The key for `{part}` at {} s in clip `{name}` changes nothing.", k.time))
                .fix("Give it a `value`, `move`, `rotate` or `scale`."));
        }
        if all.iter().flatten().flatten().any(|x| !x.is_finite() || x.abs() > 1e6) || k.scale.is_some_and(|s| s.iter().any(|x| *x < 0.)) {
            return Err(Fault::new("clip_key", format!("The key for `{part}` at {} s in clip `{name}` is out of range. Scales cannot be negative.", k.time))
                .fix("Use ordinary degrees, metres and scales."));
        }
        let ease = match k.ease.as_str() {
            "" | "linear" => Ease::Linear,
            "smooth" => Ease::Smooth,
            "step" => Ease::Step,
            other => {
                let options = ["linear", "smooth", "step"];
                return Err(Fault::new("clip_ease", format!("`{other}` is not an ease. Use `linear`, `smooth` or `step`."))
                    .fix(format!("`{}`", nearest(other, options).unwrap_or("smooth"))));
            }
        };
        out.push((time, k, ease));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    if let Some(w) = out.windows(2).find(|w| w[1].0 - w[0].0 < NEAR) {
        return Err(Fault::new("clip_time", format!("Clip `{name}` has two keys for `{part}` at {} s.", w[1].0))
            .fix("Put everything that happens at one time in one key, or use `ease: \"step\"` to jump."));
    }
    Ok(out)
}

/// Lead a loop back to its first pose, or refuse if it already ended elsewhere.
/// What `climbs` as it turns is not back after a full turn.
fn close(c: &mut Channel, clip: &doc::Clip, part: &str, climbs: bool) -> Result<()> {
    let (Some(&(_, first, _)), Some(&(time, last, _))) = (c.keys.first(), c.keys.last()) else { return Ok(()) };
    // A full turn is the same pose, so go to whichever one is closest.
    let goal = match c.unit {
        Unit::Degrees if !climbs => first + ((last - first) / 360.).round() * 360.,
        _ => first,
    };
    if time < clip.seconds {
        c.keys.push((clip.seconds, goal, Ease::Linear));
        return Ok(());
    }
    if (last - goal).abs().max_element() <= 1e-6 {
        return Ok(());
    }
    Err(Fault::new(
        "clip_open_loop",
        format!("Clip `{}` loops, but `{part}` starts at {} and ends at {}, so it would jump.", clip.name, show(first), show(last)),
    )
    .fix(format!("End with {}, or end the keys earlier and the loop returns by itself.", show(goal))))
}
fn show(v: DVec3) -> String {
    if v.y == 0. && v.z == 0. { format!("{}", v.x) } else { format!("{:?}", v.to_array()) }
}

/// The moments to sample, or None when they are over `MAX_KEYS`.
fn times(channels: &[Channel], turns: &[Turned], seconds: f64) -> Option<Vec<f64>> {
    let tidy = |list: &mut Vec<f64>| {
        list.sort_by(f64::total_cmp);
        list.dedup_by(|b, a| *b - *a < JUMP * 0.5);
    };
    // Keys first, then the end of each hold. Samples between them give way.
    let mut fixed = vec![0., seconds];
    for c in channels {
        fixed.extend(c.keys.iter().map(|k| k.0));
        fixed.extend(c.keys.windows(2).filter(|w| w[0].2 == Ease::Step).map(|w| w[1].0 - JUMP));
    }
    fixed.extend(turns.iter().map(|t| t.0));
    fixed.extend(turns.windows(2).filter(|w| w[0].2 == Ease::Step).map(|w| w[1].0 - JUMP));
    tidy(&mut fixed);
    let mut between = vec![];
    for c in channels {
        let spans = c.keys.windows(2).map(|w| (w[0].0, w[1].0, c.samples(&w[0], &w[1])));
        fill(&mut between, &fixed, spans)?;
    }
    let spans = turns.windows(2).map(|w| {
        let smooth = (0.75 * w[0].1.angle_between(w[1].1).to_degrees() / STRAY).sqrt().ceil();
        (w[0].0, w[1].0, if w[0].2 == Ease::Smooth { smooth } else { 1. })
    });
    fill(&mut between, &fixed, spans)?;
    tidy(&mut between);
    fixed.append(&mut between);
    fixed.sort_by(f64::total_cmp);
    (fixed.len() <= MAX_KEYS).then_some(fixed)
}
/// Add the samples of one channel: spans with the steps in each. None as soon
/// as they are too many. The other channels can only add to them, so nothing
/// that would fit is refused.
fn fill(out: &mut Vec<f64>, fixed: &[f64], spans: impl Iterator<Item = (f64, f64, f64)>) -> Option<()> {
    let room = MAX_KEYS.checked_sub(fixed.len())?;
    let (start, mut last) = (out.len(), f64::NEG_INFINITY);
    for (from, to, steps) in spans {
        let n = steps.clamp(1., MAX_KEYS as f64 + 1.) as usize;
        for t in (1..n).map(|i| from + (to - from) * i as f64 / n as f64) {
            // Samples this close are one.
            if t - last < JUMP * 0.5 {
                continue;
            }
            let i = fixed.partition_point(|f| *f < t);
            if fixed.get(i).is_none_or(|f| f - t > JUMP * 0.5) && (i == 0 || t - fixed[i - 1] > JUMP * 0.5) {
                if out.len() - start == room {
                    return None;
                }
                out.push(t);
                last = t;
            }
        }
    }
    Some(())
}

impl Channel {
    /// The steps between two keys that follow the way from one to the other.
    fn samples(&self, &(_, a, ease): &(f64, DVec3, Ease), &(_, b, _): &(f64, DVec3, Ease)) -> f64 {
        let change = (b - a).abs();
        match ease {
            Ease::Step => 1.,
            _ if self.unit == Unit::Degrees => {
                let turn = change.element_sum();
                let mut n = (turn / TURN).ceil();
                if ease == Ease::Smooth {
                    // Smoothstep curves most at its ends: 6 d / t^2.
                    n = n.max((0.75 * turn / STRAY).sqrt().ceil());
                }
                let axes = [a.x != 0. || b.x != 0., a.y != 0. || b.y != 0., a.z != 0. || b.z != 0.];
                if axes.iter().filter(|x| **x).count() > 1 {
                    n = n.max((turn / 10.).ceil());
                }
                n
            }
            Ease::Smooth if change != DVec3::ZERO => 12.,
            _ => 1.,
        }
    }
    fn at(&self, time: f64) -> Option<DVec3> {
        let i = self.keys.partition_point(|k| k.0 <= time);
        let (Some(&(from, a, ease)), next) = (self.keys.get(i.saturating_sub(1)), self.keys.get(i)) else { return None };
        let Some(&(to, b, _)) = next.filter(|_| i > 0) else { return Some(a) };
        let x = (time - from) / (to - from);
        Some(a + (b - a) * eased(ease, x))
    }
}
fn eased(ease: Ease, x: f64) -> f64 {
    match ease {
        Ease::Step => 0.,
        Ease::Linear => x,
        Ease::Smooth => x * x * (3. - 2. * x),
    }
}
fn turn_at(turns: &[Turned], time: f64) -> Option<DQuat> {
    let i = turns.partition_point(|k| k.0 <= time);
    let &(from, a, ease) = turns.get(i.saturating_sub(1))?;
    let Some(&(to, b, _)) = turns.get(i).filter(|_| i > 0) else { return Some(a) };
    Some(slerp(a, b, eased(ease, (time - from) / (to - from))))
}
/// The rest pose, then the free motion, then the joint's.
fn pose(channels: &[Channel; 4], turns: &[Turned], rest: DVec3, joint: Option<&Joint>, time: f64) -> Key {
    let [value, moved, turned, scaled] = channels;
    let mut translation = rest + moved.at(time).unwrap_or_default();
    let mut rotation = turn_at(turns, time).or_else(|| {
        let r = turned.at(time)?;
        Some(turn(DVec3::Z, r.z) * turn(DVec3::Y, r.y) * turn(DVec3::X, r.x))
    }).unwrap_or(DQuat::IDENTITY);
    if let (Some(j), Some(v)) = (joint, value.at(time)) {
        match j.kind {
            JointKind::Slider => translation += rotation * (j.axis * v.x),
            _ => {
                translation += rotation * (j.axis * j.climb(v.x.to_radians()));
                rotation *= turn(j.about(), v.x);
            }
        }
    }
    Key { time, translation, rotation, scale: scaled.at(time).unwrap_or(DVec3::ONE) }
}
/// Not wrapped, so that following samples never flip sign.
fn turn(axis: DVec3, degrees: f64) -> DQuat {
    let half = degrees * 0.5;
    let (s, c) = sin_cos(half);
    DQuat::from_xyzw(axis.x * s, axis.y * s, axis.z * s, c)
}
