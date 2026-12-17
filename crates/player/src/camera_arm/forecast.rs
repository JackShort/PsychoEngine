//! Optional, causal pull-in for steady translations. A future contact is only
//! a hint. The present cast remains authoritative even if prediction fails.
use super::{Cast, Previous, geometry::Index};
use glam::Vec3;
use serde::Serialize;
use std::collections::VecDeque;

const INTERVAL: f64 = 0.05;
const MAX_LEAD: f32 = 1.25;
const MIN_TRAVEL: f32 = 0.05;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Preview {
    pub(super) reason: &'static str,
    pub(super) limit: Option<f32>,
    pub(super) applied: bool,
    entity: Option<String>,
    sampled: bool,
    tested_faces: usize,
}

struct Approach {
    start: Vec3,
    forward: Vec3,
    span: f32,
    from: f32,
    to: f32,
    expires: f64,
    entity: String,
}

pub(super) struct Predictor {
    moved: f64,
    target: Vec3,
    offset: Vec3,
    velocity: Vec3,
    settings: [f32; 4],
    ignore: Option<String>,
    next: f64,
    approaches: VecDeque<Approach>,
}

pub(super) fn preview(
    state: &mut Option<Predictor>,
    ray: &Cast,
    time: f64,
    reset: bool,
    previous: Option<&Previous>,
    geometry: Option<&Index>,
) -> Option<Preview> {
    let arm = ray.arm;
    let horizon = arm.look_ahead.unwrap_or_default();
    if horizon == 0. {
        *state = None;
        return None;
    }
    let mut out = Preview {
        reason: "reset",
        limit: None,
        applied: false,
        entity: None,
        sampled: false,
        tested_faces: 0,
    };
    let Some(index) = geometry else {
        *state = None;
        out.reason = "geometry";
        return Some(out);
    };
    let offset = ray.eye - ray.target;
    let settings = [horizon, arm.radius, arm.padding, arm.minimum];
    let prior = previous.filter(|p| !reset && (0.0..=0.125).contains(&(time - p.time)));
    if prior.is_none()
        || state.as_ref().is_none_or(|p| {
            p.settings != settings || p.ignore != arm.ignore || p.offset.distance(offset) > 0.01
        })
    {
        *state = Some(Predictor {
            moved: time,
            target: ray.target,
            offset,
            velocity: Vec3::ZERO,
            settings,
            ignore: arm.ignore.clone(),
            next: time,
            approaches: VecDeque::new(),
        });
        return Some(out);
    }
    let p = state.as_mut().unwrap();
    let previous = prior.unwrap();
    let movement = ray.target - p.target;
    let dt = (time - p.moved) as f32;
    if movement.length_squared() < 1e-6 {
        // Duplicate poses at a higher display cadence carry no new movement.
        if dt > 0.05 {
            p.velocity = Vec3::ZERO;
            p.approaches.clear();
        }
        out.reason = "stationary";
        return Some(out);
    }
    p.moved = time;
    p.target = ray.target;
    if time <= previous.time || !(0.001..=0.125).contains(&dt) || movement.length() > 0.75 {
        p.velocity = Vec3::ZERO;
        p.approaches.clear();
        return Some(out);
    }
    let velocity = movement / dt;
    let direction = velocity.normalize_or_zero();
    if p.velocity.normalize_or_zero().dot(direction) < 0.8 {
        // Seed the new heading. A reversal cannot spend an earlier forecast.
        p.velocity = velocity;
        p.approaches.clear();
        out.reason = "heading";
        return Some(out);
    }
    p.velocity = p.velocity.lerp(velocity, 1. - (-dt / 0.07).exp());
    let lead = (p.velocity * horizon).clamp_length_max(MAX_LEAD);
    if lead.length() < MIN_TRAVEL {
        p.approaches.clear();
        out.reason = "slow";
        return Some(out);
    }
    out.reason = "tracking";
    p.approaches.retain(|hint| {
        let travel = ray.target - hint.start;
        time <= hint.expires
            && direction.dot(hint.forward) >= 0.8
            && travel.cross(hint.forward).length() <= 0.15
            && travel.dot(hint.forward) <= hint.span
    });
    // Sample the extrapolated boom at 20 Hz or less during steady travel.
    // Never anticipate an approximate bounds-only hit.
    if time >= p.next {
        p.next = time + INTERVAL;
        // Allow at most half the distance between samples for a grazing
        // edge, with tight caps to limit false pull-ins on parallel paths.
        // Credit it back along the arm for direct, head-on contacts.
        let uncertainty = (p.velocity.length() * INTERVAL as f32 * 0.5)
            .min(arm.radius * 0.05)
            .min(MIN_TRAVEL * 0.5);
        let mut expanded = arm.clone();
        expanded.radius += uncertainty;
        let predicted = Cast {
            eye: ray.eye + lead,
            target: ray.target + lead,
            arm: &expanded,
            ..*ray
        };
        let mut hit = None;
        let coverage = index.preview(&predicted, &mut hit);
        out.sampled = true;
        out.tested_faces = coverage.tested_faces;
        if coverage.bounds_fallback {
            out.reason = "budget";
            p.approaches.clear();
        } else if let Some(contact) = hit.filter(|h| h.distance > 0.08) {
            let goal = (contact.distance + uncertainty - arm.padding).max(arm.minimum);
            if goal < previous.length {
                if p.approaches.len() == 8 {
                    p.approaches.pop_front();
                }
                p.approaches.push_back(Approach {
                    start: ray.target,
                    forward: lead.normalize(),
                    span: lead.length(),
                    from: previous.length,
                    to: goal,
                    expires: time + f64::from(horizon) * 1.25,
                    entity: contact.entity,
                });
            }
        }
    }
    // Advance by the observed forward travel. Use the first 65% of the
    // approach to allow for a first hit between sampled locations.
    for hint in &p.approaches {
        let travel = (ray.target - hint.start).dot(hint.forward);
        if travel <= 0. {
            continue;
        }
        let weight = (travel / (hint.span * 0.65)).min(1.);
        let limit = hint.from + (hint.to - hint.from) * weight;
        if limit < out.limit.unwrap_or(ray.length) {
            out.limit = Some(limit);
            out.entity = Some(hint.entity.clone());
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{Lens, resolve};
    use super::*;

    #[test]
    fn a_prediction_cannot_delay_recovery_at_the_cost_of_framing() {
        let lens: Lens = serde_json::from_value(serde_json::json!({
            "eye":[0,2,10],"target":[0,2,0],"fov":48,
            "arm":{"lookAhead":0.2,"subjects":[[0,2,0,1.8]]}
        }))
        .unwrap();
        let mut previous = Some(Previous {
            time: 0.,
            length: 5.,
            retracted: true,
            widened: 0.,
        });
        let hint = Preview {
            reason: "tracking",
            entity: Some("wall".into()),
            limit: Some(6.),
            applied: false,
            sampled: false,
            tested_faces: 0,
        };
        let ray = Cast::new(&lens).unwrap();
        let sample = resolve(
            &mut previous,
            &ray,
            &lens,
            None,
            1. / 60.,
            false,
            1.5,
            Some(hint),
        );
        assert!(sample.framing.fit && sample.length > 5.2);
        assert_eq!(sample.anticipation.unwrap().reason, "framing");
    }
}
