//! Bones that move nothing, and skin that no bone reaches. In a still picture
//! both look fine, and the first clip shows them.
use super::{Finding, Level, text::{count, names}};
use crate::kernel::model::Model;
use glam::DVec3;

/// A bone below this share everywhere does not visibly move anything.
const FELT: f32 = 0.05;
/// Fewer loose points than this share of a part are not worth a word.
const FEW: f64 = 0.01;

pub fn findings(model: &Model) -> Vec<Finding> {
    let Some(s) = &model.skeleton else { return vec![] };
    let mut most = vec![0f32; s.bones.len()];
    for &(bone, share) in s.weights.values().flatten().flatten() {
        most[bone as usize] = most[bone as usize].max(share);
    }
    let mut out = vec![];
    // A bone whose children do the work is a joint on purpose, such as a root.
    let idle: Vec<usize> = (0..most.len()).filter(|&b| most[b] < FELT && !s.bones.iter().any(|c| c.parent == Some(b))).collect();
    if let Some(&b) = idle.first() {
        let middle = (s.bones[b].head + s.bones[b].tail) * 0.5;
        let list = names(&idle.iter().map(|&b| &s.bones[b].name).collect::<Vec<_>>());
        let one = idle.len() == 1;
        out.push(
            Finding::new(Level::Warning, "idle_bone", format!("{} {list} {} no part of the skin.", if one { "Bone" } else { "Bones" }, if one { "moves" } else { "move" }))
                .fix(format!("Put `{}` inside the shape it should bend, raise its `radius`, or remove it.", s.bones[b].name))
                .at(Some(middle)),
        );
    }
    let rest = model.world(&Default::default());
    for (&i, loose) in &s.loose {
        let part = &model.parts[i];
        let all = part.solid.points.len();
        if (loose.len() as f64) < FEW * all as f64 {
            continue;
        }
        // The middle of the loose area, moved onto the nearest of its points.
        let at = |v: u32| rest[i].transform_point3(part.solid.points[v as usize]);
        let middle = loose.iter().map(|&v| at(v)).sum::<DVec3>() / loose.len() as f64;
        let Some(&v) = loose.iter().min_by(|a, b| at(**a).distance(middle).total_cmp(&at(**b).distance(middle))) else { continue };
        let Some(near) = s.weights.get(&i).and_then(|w| w.get(v as usize)).map(|w| &s.bones[w[0].0 as usize].name) else { continue };
        out.push(
            Finding::new(
                Level::Warning,
                "loose_skin",
                format!("{} of {} of `{}` have no bone inside them or near them. They follow `{near}` stiffly.", loose.len(), count(all, "point"), part.name),
            )
            .fix(format!("Add a bone through that place, or raise the `radius` of `{near}`."))
            .parts([part.name.as_str()])
            .at(Some(at(v))),
        );
    }
    out
}
