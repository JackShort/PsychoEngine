//! Keys that aim a bone, turn its front to a place, or reach a place with it.
//!
//! A turn is relative to the parent, so bones are solved from the root outward
//! and each reads where the ones before it are at that moment. Between two such
//! keys the place itself moves in a straight line, and the bones are solved
//! again often enough to follow it. A foot stays where it is put while the hips
//! above it move.
use super::{Ease, NEAR, Turned, build, eased, ordered, target, track};
use crate::kernel::{
    doc::{self, PoseKey},
    fault::{Fault, Result},
    model::{Bone, Part, Skeleton, Target, Track},
    organic::skin::{self, goal::{self, Fields, Goal, Held}},
};
use glam::{DAffine3, DQuat, DVec3};
use std::collections::BTreeMap;

/// How often a moving goal is solved again, per second.
const RATE: f64 = 30.;
/// Solved turns this close to a plain turn between two keys are left out, in
/// degrees.
const CLOSE: f64 = 0.2;

pub(super) fn has(clip: &doc::Clip) -> bool {
    clip.tracks.iter().flat_map(|t| &t.keys).any(any)
}
pub(super) fn any(k: &PoseKey) -> bool {
    k.aim.is_some() || k.look.is_some() || k.reach.is_some() || k.pole.is_some() || k.roll.is_some()
}

#[derive(Clone, Copy)]
enum Step {
    Turn(DQuat),
    Goal(Goal),
}
type Plan = Vec<(f64, Step, Ease)>;
/// One moment of a bone: the turn of its parent, if a reach sets it, and its
/// own.
type Solved = (f64, Option<DQuat>, DQuat, Ease);

/// Every track of a clip with goals. Tracks for parents that only a reach moves
/// come last.
pub(super) fn tracks(clip: &doc::Clip, parts: &[Part], skeleton: Option<&Skeleton>) -> Result<Vec<Track>> {
    let bones = skeleton.map_or(&[][..], |s| &s.bones);
    let mut own: BTreeMap<usize, &doc::Track> = BTreeMap::new();
    let mut plans: BTreeMap<usize, Plan> = BTreeMap::new();
    let mut out: Vec<Option<Track>> = vec![];
    for t in &clip.tracks {
        let named = |e: Box<Fault>| e.part(&t.part);
        match target(clip, t, parts, bones).map_err(named)? {
            Target::Bone(i) => {
                own.insert(i, t);
                plans.insert(i, plan(clip, t).map_err(named)?);
                out.push(None);
            }
            Target::Part(_) if t.keys.iter().any(any) => {
                return Err(named(Fault::new("bone_goal", format!("Clip `{}` aims `{}`, which is a part. Only bones can aim, look and reach.", clip.name, t.part))
                    .fix("Use the joint's value, or `rotate`.")));
            }
            Target::Part(_) => out.push(Some(track(clip, t, parts, skeleton, None).map_err(named)?)),
        }
    }
    let mut done: BTreeMap<usize, Track> = BTreeMap::new();
    let mut solved: BTreeMap<usize, Vec<Turned>> = BTreeMap::new();
    for (i, bone) in bones.iter().enumerate() {
        let named = |e: Box<Fault>| if e.part.is_none() { e.part(&bone.name) } else { e };
        let above = |time: f64| bone.parent.map_or(DAffine3::IDENTITY, |p| world(bones, &done, p, time));
        let moved = |time: f64| {
            let still = bone.head - bone.parent.map_or(DVec3::ZERO, |p| bones[p].head);
            own.get(&i).map_or(still, |t| still + shift(clip, t, time))
        };
        let held = |time: f64| Held::by(above(time), moved(time));
        let mut turns = solved.remove(&i);
        if let Some(plan) = plans.get(&i).filter(|p| turns.is_none() && !p.is_empty()) {
            let one = |time: f64, to: &Goal, _: bool| match to {
                Goal::Aim { at, roll } => Ok([None, Some(goal::aim(bone, *at, *roll, held(time)))]),
                Goal::Look(at) => Ok([None, Some(goal::look(*at, held(time)))]),
                Goal::Reach { .. } => Err(goal::alone(bone)),
            };
            turns = Some(solve(plan, &one).map_err(named)?.into_iter().map(|(t, _, turn, ease)| (t, turn, ease)).collect());
        }
        let below = plans.iter().filter(|(k, p)| bones[**k].parent == Some(i) && p.iter().any(|s| reaches(&s.1)));
        for (n, (&k, plan)) in below.enumerate() {
            let lower = &bones[k];
            let named = |e: Box<Fault>| e.part(&lower.name);
            if n > 0 || plans.get(&i).is_some_and(|p| clashes(p, plan)) {
                return Err(named(goal::taken(bone, lower)));
            }
            let two = |time: f64, to: &Goal, strict: bool| match to {
                Goal::Reach { to: place, pole, roll } => {
                    let [first, second] = goal::reach(bone, lower, *place, *pole, held(time), strict)?;
                    Ok([Some(first), Some(second * goal::rolled((lower.tail - lower.head).normalize(), *roll))])
                }
                // The parent's own keys decide where it is by then.
                Goal::Aim { at, .. } | Goal::Look(at) => {
                    let head = lower.head - bone.head;
                    let turn = turns.as_ref().map_or(DQuat::IDENTITY, |t: &Vec<Turned>| turned(t, time));
                    let held = Held::by(above(time) * DAffine3::from_rotation_translation(turn, moved(time)), head);
                    Ok([None, Some(if let Goal::Aim { roll, .. } = to { goal::aim(lower, *at, *roll, held) } else { goal::look(*at, held) })])
                }
            };
            let both = solve(plan, &two).map_err(named)?;
            let alone = turns.is_none();
            let mut mine = turns.take().unwrap_or_default();
            mine.extend(both.iter().filter_map(|(t, first, _, ease)| Some((*t, first.or(alone.then_some(DQuat::IDENTITY))?, *ease))));
            mine.sort_by(|a, b| a.0.total_cmp(&b.0));
            turns = Some(mine);
            solved.insert(k, both.into_iter().map(|(t, _, second, ease)| (t, second, ease)).collect());
        }
        let made = match own.get(&i) {
            Some(t) => track(clip, t, parts, skeleton, turns).map_err(named)?,
            None => match turns {
                Some(turns) => build(clip, &bone.name, Target::Bone(i), (parts, skeleton), Default::default(), turns).map_err(named)?,
                None => continue,
            },
        };
        done.insert(i, made);
    }
    let mut order = clip.tracks.iter().map(|t| bones.iter().position(|b| b.name == t.part));
    for slot in &mut out {
        let bone = order.next().flatten();
        if slot.is_none() {
            *slot = bone.and_then(|b| done.remove(&b));
        }
    }
    Ok(out.into_iter().flatten().chain(done.into_values()).collect())
}

fn reaches(s: &Step) -> bool {
    matches!(s, Step::Goal(Goal::Reach { .. }))
}
/// The turning keys of a track. A goal holds from the start and to the end of
/// the clip.
fn plan(clip: &doc::Clip, t: &doc::Track) -> Result<Plan> {
    let mut out: Plan = vec![];
    for (time, k, ease) in ordered(clip, t)? {
        let fields = Fields { aim: k.aim, look: k.look, reach: k.reach, pole: k.pole, roll: k.roll };
        let step = match (fields.goal()?, k.rotate) {
            (Some(_), Some(_)) => {
                return Err(Fault::new("bone_goal", format!("The key for `{}` at {time} s both turns the bone and gives it a goal.", t.part)).fix("Leave out `rotate`."));
            }
            (Some(goal), None) => Step::Goal(goal),
            (None, Some(degrees)) => Step::Turn(skin::turn(degrees)),
            (None, None) => continue,
        };
        out.push((time, step, ease));
    }
    let (Some(&first), Some(&last)) = (out.first(), out.last()) else { return Ok(out) };
    if last.0 < clip.seconds && (clip.looping || matches!(last.1, Step::Goal(_))) {
        out.push((clip.seconds, if clip.looping { first.1 } else { last.1 }, Ease::Linear));
    }
    if first.0 > 0. && matches!(first.1, Step::Goal(_)) {
        out.insert(0, (0., first.1, Ease::Linear));
    }
    Ok(out)
}
/// Whether the parent turns by itself while a reach of its child turns it.
fn clashes(parent: &Plan, child: &Plan) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < NEAR;
    parent.iter().any(|p| reaches(&p.1))
        || child.iter().filter(|c| reaches(&c.1)).any(|c| parent.iter().any(|p| near(p.0, c.0)))
        || child.windows(2).any(|w| reaches(&w[0].1) && reaches(&w[1].1) && parent.iter().any(|p| p.0 > w[0].0 && p.0 < w[1].0))
}

type Solver<'a> = dyn Fn(f64, &Goal, bool) -> Result<[Option<DQuat>; 2]> + 'a;

fn solve(plan: &Plan, solver: &Solver) -> Result<Vec<Solved>> {
    let at = |time: f64, step: &Step, ease: Ease, strict: bool| -> Result<Solved> {
        Ok(match step {
            Step::Turn(q) => (time, None, *q, ease),
            Step::Goal(g) => {
                let [first, own] = solver(time, g, strict)?;
                (time, first, own.unwrap_or(DQuat::IDENTITY), ease)
            }
        })
    };
    let mut out: Vec<Solved> = vec![];
    for (j, (time, step, ease)) in plan.iter().enumerate() {
        let mut from = at(*time, step, *ease, true)?;
        let Some((next, goal, _)) = plan.get(j + 1) else {
            out.push(from);
            break;
        };
        let to = at(*next, goal, Ease::Linear, true)?;
        let n = ((next - time) * RATE).ceil().clamp(1., 3600.) as usize;
        let mut between = vec![];
        if let (Step::Goal(a), Step::Goal(b)) = (step, goal)
            && *ease != Ease::Step
        {
            for i in 1..n {
                let x = i as f64 / n as f64;
                let Some(goal) = mixed(a, b, eased(*ease, x)) else { break };
                between.push((x, at(time + (next - time) * x, &Step::Goal(goal), Ease::Linear, false)?));
            }
        }
        let off = |a: DQuat, b: DQuat, x: f64, c: DQuat| crate::kernel::model::slerp(a, b, x).angle_between(c).to_degrees() > CLOSE;
        let curved = between.iter().any(|(x, s)| {
            let x = eased(*ease, *x);
            off(from.2, to.2, x, s.2) || matches!((from.1, to.1, s.1), (Some(a), Some(b), Some(c)) if off(a, b, x, c))
        });
        if curved {
            from.3 = Ease::Linear;
        }
        out.push(from);
        out.extend(between.into_iter().filter(|_| curved).map(|(_, s)| s));
    }
    Ok(out)
}
/// A goal between two of one kind.
fn mixed(a: &Goal, b: &Goal, x: f64) -> Option<Goal> {
    Some(match (a, b) {
        (Goal::Aim { at: a, roll: r }, Goal::Aim { at: b, roll: s }) => Goal::Aim { at: a.lerp(*b, x), roll: r + (s - r) * x },
        (Goal::Look(a), Goal::Look(b)) => Goal::Look(a.lerp(*b, x)),
        (Goal::Reach { to: a, pole: p, roll: r }, Goal::Reach { to: b, pole: q, roll: s }) => {
            let pole = match (p, q) {
                (Some(p), Some(q)) => Some(p.normalize_or_zero().lerp(q.normalize_or_zero(), x)),
                _ => p.or(*q),
            };
            Goal::Reach { to: a.lerp(*b, x), pole, roll: r + (s - r) * x }
        }
        _ => return None,
    })
}

/// Where a bone is in the model at a moment.
fn world(bones: &[Bone], done: &BTreeMap<usize, Track>, i: usize, time: f64) -> DAffine3 {
    let b = &bones[i];
    let above = b.parent.map_or(DAffine3::IDENTITY, |p| world(bones, done, p, time));
    let still = b.head - b.parent.map_or(DVec3::ZERO, |p| bones[p].head);
    above * done.get(&i).map_or(DAffine3::from_translation(still), |t| t.at(time))
}
/// How far a track's `move` keys have carried a bone.
fn shift(clip: &doc::Clip, t: &doc::Track, time: f64) -> DVec3 {
    super::moves(clip, t).ok().and_then(|c| c.at(time)).unwrap_or_default()
}
fn turned(turns: &[Turned], time: f64) -> DQuat {
    super::turn_at(turns, time).unwrap_or(DQuat::IDENTITY)
}
