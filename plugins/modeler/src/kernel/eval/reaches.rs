//! What a part that reaches needs from the whole model: ends that move against
//! each other, as many pieces as the longest way takes, and a track in every
//! clip that moves an end.
use super::{Hash, hash, line};
use crate::kernel::{
    doc::Doc,
    fault::{Fault, Result},
    model::{Clip, Key, Part, Skeleton, Target, Track, slerp},
    reach::{self, PIECES, Run},
};
use blake3::Hasher;
use glam::{DQuat, DVec3};

/// How far a clip may stray from the true pose between two keys, in metres.
const STRAY: f64 = 3e-5;
/// The shortest time between two keys. Still distinct as a 32-bit float.
const JUMP: f64 = 1e-4;
/// Samples of one part in one clip, before the needless ones go.
const SAMPLES: usize = 40_000;

/// Complete the parts that reach. Pieces of one that stretches come after all
/// other parts, so no index changes.
pub(super) fn settle(doc: &Doc, parts: &mut Vec<Part>, clips: &mut [Clip], skeleton: Option<&Skeleton>) -> Result<()> {
    if parts.iter().all(|p| p.reach.is_none()) {
        return Ok(());
    }
    let source = |name: &str| doc.parts.iter().find(|p| p.name == name);
    let blame = |name: &str, e: Box<Fault>| e.part(name).line(source(name).and_then(|p| line(doc, p.node)));
    for i in 0..parts.len() {
        let name = parts[i].name.clone();
        bodies(parts, i, skeleton).map_err(|e| blame(&name, e))?;
    }
    for i in 0..parts.len() {
        let name = parts[i].name.clone();
        let Some(r) = parts[i].reach.clone() else { continue };
        let pitch = source(&name).and_then(|p| p.reach.as_ref()).and_then(|r| r.stretch);
        alone(parts, clips, i).map_err(|e| blame(&name, e))?;
        let mut h = Hasher::new_derive_key("modeler part that reaches");
        h.update(parts[i].digest.as_bytes());
        [r.from, r.at, r.way].iter().flat_map(|v| v.to_array()).chain([pitch.unwrap_or(-1.)]).for_each(|x| hash::number(&mut h, x));
        hash::text(&mut h, &parts[r.to].name);
        let digest: Hash = *h.finalize().as_bytes();
        parts[i].digest = blake3::Hash::from(digest).to_hex().to_string();
        if let Some(pitch) = pitch {
            let more = pieces(parts, clips, i, pitch).map_err(|e| blame(&name, e))?;
            parts.extend(more);
        }
    }
    for c in clips {
        let moved = |parts: &[Part], i: usize| -> bool {
            let r = parts[i].reach.as_ref();
            r.is_some_and(|r| [parts[i].parent, Some(r.to)].into_iter().flatten().any(|end| carried(parts, c, end)))
        };
        if let Some(t) = c.tracks.iter().find_map(|t| matches!(t.target, Target::Part(i) if parts[i].reach.is_some()).then_some(t.target)) {
            let Target::Part(i) = t else { continue };
            let name = parts[i].name.clone();
            return Err(blame(&name, Fault::new("clip_reach", format!("Clip `{}` moves `{name}`, which reaches between two other parts and gets its motion from them.", c.name))
                .fix(format!("Leave `{name}` out of the clip. It follows by itself."))));
        }
        let tracks: Vec<Track> = (0..parts.len()).filter(|&i| moved(parts, i)).filter_map(|i| track(parts, c, i)).collect();
        c.tracks.extend(tracks);
    }
    Ok(())
}
/// Whether a clip moves this part or anything that it hangs on.
fn carried(parts: &[Part], c: &Clip, i: usize) -> bool {
    let own = c.tracks.iter().any(|t| t.target == Target::Part(i));
    let above = [parts[i].parent, parts[i].reach.as_ref().map(|r| r.to)];
    own || above.into_iter().flatten().any(|k| carried(parts, c, k))
}

/// Refuse what nothing can carry out.
fn bodies(parts: &[Part], i: usize, skeleton: Option<&Skeleton>) -> Result<()> {
    let p = &parts[i];
    let above = std::iter::successors(p.parent, |&k| parts[k].parent);
    if p.joint.is_some() {
        let mut fixed = std::iter::successors(p.parent, |&k| parts[k].parent.filter(|_| parts[k].joint.is_none()));
        if let Some(k) = fixed.find(|&k| parts[k].reach.is_some()) {
            return Err(Fault::new("joint_on_reach", format!("`{}` has a joint on `{}`, which reaches between two other parts. Physics has no body there that could hold it.", p.name, parts[k].name))
                .fix(format!("Hang `{}` on one of the parts that `{}` reaches between.", p.name, parts[k].name)));
        }
    }
    let Some(r) = &p.reach else { return Ok(()) };
    let skinned = |k: usize| skeleton.is_some_and(|s| s.weights.contains_key(&k));
    if let Some(k) = above.chain([r.to]).chain(std::iter::successors(parts[r.to].parent, |&k| parts[k].parent)).find(|&k| skinned(k)) {
        return Err(Fault::new("reach_bone", format!("`{}` reaches to a place on `{}`, which bones carry. It can only follow joints and clips that move whole parts.", p.name, parts[k].name))
            .fix(format!("Give `{}` a joint instead of a bone, or give `{}` a bone of its own.", parts[k].name, p.name)));
    }
    Ok(())
}
/// Both places on one stiff body are a mistake: the part would never move.
fn alone(parts: &[Part], clips: &[Clip], i: usize) -> Result<()> {
    let (Some(r), Some(up)) = (&parts[i].reach, parts[i].parent) else { return Ok(()) };
    let paths = reach::paths(parts);
    let moves = !reach::between(&paths[up], &paths[r.to]).is_empty() || clips.iter().any(|c| carried(parts, c, up) || carried(parts, c, r.to));
    if moves && up != r.to {
        return Ok(());
    }
    let (a, b) = (&parts[up].name, &parts[r.to].name);
    let place = if up == r.to { format!("Both places are on `{a}`") } else { format!("Nothing moves `{a}` and `{b}` against each other") };
    Err(Fault::new("reach_still", format!("{place}, so `{}` has nothing to follow.", parts[i].name))
        .fix(if up == r.to {
            "Put one of the places on another part, or leave out `reach`.".to_owned()
        } else {
            format!("Give `{b}` or `{a}` a joint, or leave out `reach` and place the part with .on().")
        }))
}

fn metres(x: f64) -> f64 {
    (x * 1e4).round() / 1e4 + 0.
}
/// Make a part that stretches the first of as many equal pieces as it needs at
/// most, and give the others.
fn pieces(parts: &mut [Part], clips: &[Clip], i: usize, pitch: f64) -> Result<Vec<Part>> {
    let name = parts[i].name.clone();
    let (Some(up), Some(to)) = (parts[i].parent, parts[i].reach.as_ref().map(|r| r.to)) else { return Ok(vec![]) };
    let long = reach::extent(&parts[i])[1];
    if long < 1e-4 {
        return Err(Fault::new("reach_shape", format!("`{name}` has nothing above its origin. A part that reaches is modelled upright: y = 0 goes to `from`, and up points to `to`."))
            .fix("cylinder(0.02, 0.4).at([0, 0.2, 0]) stands on y = 0"));
    }
    let length = if pitch > 0. { (long / pitch).round() * pitch } else { long };
    if length <= 0. {
        return Err(Fault::new("reach_shape", format!("The pattern of `{name}` repeats every {pitch} m, and the part is only {} m long. It must have at least one whole repeat.", metres(long)))
            .fix("Model a longer piece, such as 10 links with .row(10, [0, pitch, 0])"));
    }
    let (far, whole) = reach::poses(parts, clips, up, to, |at, _| Some(reach::distance(parts, i, at)));
    if !whole {
        return Err(Fault::new("reach_endless", format!("A slider between the two ends of `{name}` has no limits, so nobody can say how long it must get.")).fix("limits: [0, 1.2] on that slider"));
    }
    let (near, far) = far.into_iter().fold((f64::INFINITY, 0f64), |(a, b), x| (a.min(x), b.max(x)));
    let count = (((far - 1e-5) / length).ceil().max(1.)) as usize;
    if count > PIECES {
        let least = metres(far / PIECES as f64 + 5e-5);
        return Err(Fault::new("reach_pieces", format!("`{name}` is {} m long and has to cover up to {} m, which takes {count} pieces of it. {PIECES} is the most.", metres(length), metres(far)))
            .fix(format!("Model it at least {least} m long, and no longer than {} m, the least distance between its two ends.", metres(near))));
    }
    let run = |piece: usize| Run { first: i, piece, count, length, pitch };
    let first = {
        let p = &mut parts[i];
        if let Some(r) = &mut p.reach {
            r.run = Some(run(0));
        }
        p.clone()
    };
    let mut out = vec![];
    for k in 1..count {
        let called = format!("{name}_{}", k + 1);
        if parts.iter().any(|p| p.name == called) {
            return Err(Fault::new("reach_name", format!("`{name}` stretches and needs {count} pieces, called `{name}_2` and so on, but the recipe has a part `{called}` already."))
                .fix(format!("Give `{called}` another name.")));
        }
        let mut p = Part { name: called, sockets: vec![], colliders: vec![], mass: None, ..first.clone() };
        if let Some(r) = &mut p.reach {
            r.run = Some(run(k));
            p.origin = r.from + r.way.normalize_or_zero() * run(k).start(r.way.length());
        }
        let mut h = Hasher::new_derive_key("modeler piece of a part that stretches");
        h.update(first.digest.as_bytes()).update(&(k as u64).to_le_bytes());
        p.digest = h.finalize().to_hex().to_string();
        out.push(p);
    }
    Ok(out)
}

/// A clip in the file has no link between parts, so the way of this one is
/// sampled, as often as it takes to follow the true one.
fn track(parts: &[Part], c: &Clip, i: usize) -> Option<Track> {
    let (r, up) = (parts[i].reach.as_ref()?, parts[i].parent?);
    let mut times: Vec<f64> = c.tracks.iter().flat_map(|t| &t.keys).map(|k| k.time).chain([0., c.seconds]).collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|b, a| *b - *a < JUMP * 0.5);
    let pose = |time: f64| -> Key {
        let at = reach::during(parts, c, time);
        let local = r.local(&at[up], &at[r.to]);
        Key { time, translation: local.translation, rotation: DQuat::from_mat3(&local.matrix3).normalize(), scale: DVec3::ONE }
    };
    let tip = r.way.normalize_or_zero() * reach::extent(&parts[i])[1];
    // Close enough that no step of a pattern is missed.
    let steps = |from: f64, to: f64| match r.run {
        Some(run) => {
            let far: Vec<f64> = (0..=16).map(|k| reach::distance(parts, i, &reach::during(parts, c, from + (to - from) * f64::from(k) / 16.))).collect();
            let way: f64 = far.windows(2).map(|d| (d[1] - d[0]).abs()).sum();
            let step = if run.pitch > 0. { run.pitch.min(run.length) } else { run.length };
            (way / step * 4.).ceil().clamp(4., 4000.)
        }
        None => 4.,
    };
    let keys = sampled(&times, steps, pose, tip, STRAY * 0.5);
    let rest = Key { time: 0., translation: parts[i].origin, rotation: DQuat::IDENTITY, scale: DVec3::ONE };
    keys.iter().any(|k| apart(tip, k, &rest) > 1e-7).then_some(Track { target: Target::Part(i), keys })
}

fn apart(tip: DVec3, a: &Key, b: &Key) -> f64 {
    let end = |k: &Key| k.translation + k.rotation * tip;
    a.translation.distance(b.translation).max(end(a).distance(end(b)))
}
/// Keys that follow `pose` as closely as `stray` metres at `tip`, a place that
/// moves with it. `times` in order, and the least steps between two of them.
pub(super) fn sampled(times: &[f64], steps: impl Fn(f64, f64) -> f64, pose: impl Fn(f64) -> Key, tip: DVec3, stray: f64) -> Vec<Key> {
    let apart = |a: &Key, b: &Key| apart(tip, a, b);
    let mix = |a: &Key, b: &Key, time: f64| {
        let x = ((time - a.time) / (b.time - a.time)).clamp(0., 1.);
        Key { time, translation: a.translation.lerp(b.translation, x), rotation: slerp(a.rotation, b.rotation, x), scale: DVec3::ONE }
    };
    let mut all = vec![pose(times[0])];
    for w in times.windows(2) {
        let steps = steps(w[0], w[1]);
        let steps = steps.min(((w[1] - w[0]) / JUMP).ceil().max(1.)) as usize;
        for k in 1..=steps {
            let to = pose(if k == steps { w[1] } else { w[0] + (w[1] - w[0]) * k as f64 / steps as f64 });
            let mut open = vec![to];
            while let (Some(b), Some(a)) = (open.last().copied(), all.last().copied()) {
                let middle = pose((a.time + b.time) * 0.5);
                if b.time - a.time > JUMP * 1.5 && all.len() + open.len() < SAMPLES && apart(&middle, &mix(&a, &b, middle.time)) > stray {
                    open.push(middle);
                } else {
                    all.push(b);
                    open.pop();
                }
            }
        }
    }
    // Straight stretches need only their ends.
    let mut keys = vec![all[0]];
    let mut from = 0;
    while from + 1 < all.len() {
        let mut to = from + 1;
        let mut reach = 1;
        // Longer and longer, then back to the last that fits.
        let fits = |to: usize| (from + 1..to).all(|k| apart(&all[k], &mix(&all[from], &all[to], all[k].time)) <= stray);
        while to + 1 < all.len() {
            let next = (to + reach).min(all.len() - 1);
            if fits(next) {
                to = next;
                reach *= 2;
            } else if reach > 1 {
                reach = 1;
            } else {
                break;
            }
        }
        keys.push(all[to]);
        from = to;
    }
    // Following samples never flip sign.
    for k in 1..keys.len() {
        if keys[k].rotation.dot(keys[k - 1].rotation) < 0. {
            keys[k].rotation = -keys[k].rotation;
        }
    }
    keys
}
