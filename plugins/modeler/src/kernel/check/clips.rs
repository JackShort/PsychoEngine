//! Clips that push a joint past its limits. The clip plays all the same, so a
//! picture looks right, but physics stops the joint where the limits say.
use super::{Finding, Level, text::{length, short}};
use crate::kernel::{
    doc::{Clip, Doc, Joint, JointKind, PoseKey, Track},
    place::euler,
};
use glam::{DQuat, DVec3};

/// Turns come from angles in degrees, so the last digits are dust.
const SLACK: f64 = 0.01;

pub fn findings(doc: &Doc) -> Vec<Finding> {
    let mut out = vec![];
    for clip in &doc.clips {
        out.extend(left_behind(doc, clip));
        for track in &clip.tracks {
            let joint = doc.parts.iter().find(|p| p.name == track.part).and_then(|p| p.joint.as_ref());
            if let Some(joint) = joint {
                out.extend(beyond(clip, track, joint));
            }
        }
    }
    out
}

/// Parts that only the clip moves. A model with joints is several bodies when
/// it is placed, physics moves those, and no clip plays.
fn left_behind(doc: &Doc, clip: &Clip) -> Option<Finding> {
    if doc.parts.iter().all(|p| p.joint.is_none()) {
        return None;
    }
    let still = |t: &&Track| doc.parts.iter().any(|p| p.name == t.part && p.joint.is_none());
    let parts: Vec<&str> = clip.tracks.iter().filter(still).map(|t| t.part.as_str()).collect();
    let first = parts.first()?;
    let more = if parts.len() > 1 { format!(" and {} more", parts.len() - 1) } else { String::new() };
    Some(
        Finding::new(
            Level::Warning,
            "clip_left_behind",
            format!(
                "Only the clip `{}` moves `{first}`{more}, by no joint. Placed with physics this model plays no clip, \
                 so they stay where they are and may hang in the air when the parts around them leave.",
                clip.name
            ),
        )
        .fix(format!("Give `{first}` a joint, or make it a child of the part it goes with. A model that only plays its clips needs neither."))
        .parts(parts),
    )
}

fn beyond(clip: &Clip, track: &Track, joint: &Joint) -> Option<Finding> {
    let limits = joint.limits?;
    let [low, high] = if joint.kind == JointKind::Ball { [0., limits[1]] } else { limits };
    // The key that goes furthest out.
    let over = |x: f64| (low - x).max(x - high);
    let (value, time) = track
        .keys
        .iter()
        .filter_map(|k| Some((reach(joint, k)?, k.time)))
        .max_by(|a, b| over(a.0).total_cmp(&over(b.0)))?;
    let slack = if joint.kind == JointKind::Slider { SLACK * 1e-3 } else { SLACK };
    if over(value) <= slack {
        return None;
    }
    let slides = joint.kind == JointKind::Slider;
    let show = |x: f64| if slides { length(x) } else { format!("{}\u{b0}", short(x)) };
    let verb = match joint.kind {
        JointKind::Slider => "slides",
        JointKind::Ball => "leans",
        _ => "turns",
    };
    let part = &track.part;
    let keep = |x: f64| (x * 1e4).round() / 1e4 + 0.;
    let wider = if joint.kind == JointKind::Ball {
        format!("its lean to {}", keep(value))
    } else {
        format!("the limits to [{}, {}]", keep(low.min(value)), keep(high.max(value)))
    };
    let mut finding = Finding::new(
        Level::Warning,
        "clip_past_limits",
        format!(
            "Clip `{}` {verb} `{part}` to {} at {} s, but its joint stops at {}. A game that drives the joint cannot follow.",
            clip.name,
            show(value),
            short(time),
            show(if value > high { high } else { low })
        ),
    )
    .fix(format!("Keep `{part}` between {} and {}, or widen {wider}.", keep(low), keep(high)))
    .parts([part.as_str()]);
    if joint.kind != JointKind::Ball {
        finding = finding.pose([(part.clone(), value)]);
    }
    Some(finding)
}

/// How far a key moves the joint, in the units of its limits. None when it
/// does not move the joint at all.
fn reach(joint: &Joint, key: &PoseKey) -> Option<f64> {
    let axis = DVec3::from(joint.axis).try_normalize()?;
    let turned = key.rotate.map(|r| DQuat::from_mat3(&euler(r)));
    match joint.kind {
        JointKind::Slider => {
            let free = key.move_by.map(|m| DVec3::from(m).dot(axis));
            (key.value.is_some() || free.is_some()).then(|| key.value.unwrap_or(0.) + free.unwrap_or(0.))
        }
        JointKind::Ball => {
            // A value leans it about X and `rotate` any way, so ask how far
            // both of them take its axis.
            let own = key.value.map(|v| DQuat::from_axis_angle(crate::kernel::solid::basis(axis).x_axis, v.to_radians()));
            let both = turned.or(own.map(|_| DQuat::IDENTITY))? * own.unwrap_or(DQuat::IDENTITY);
            Some((both * axis).angle_between(axis).to_degrees())
        }
        _ => {
            // The share of the turn that goes about the joint's own axis.
            let own = turned.map(|q| {
                let q = if q.w < 0. { -q } else { q };
                (2. * libm::atan2(q.xyz().dot(axis), q.w)).to_degrees()
            });
            (key.value.is_some() || own.is_some()).then(|| key.value.unwrap_or(0.) + own.unwrap_or(0.))
        }
    }
}
