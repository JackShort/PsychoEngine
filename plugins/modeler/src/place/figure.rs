//! A model with bones stands as a character.
use glam::DVec3;
use crate::kernel::model::Model;
use std::collections::BTreeMap;
use world::Shape;

/// A standing capsule around the trunk of a model with bones, in model space.
/// Arms, hair and what the hands carry stay outside it.
pub(super) fn capsule(model: &Model) -> Option<(Shape, DVec3)> {
    let skeleton = model.skeleton.as_ref().filter(|s| !s.bones.is_empty())?;
    let bounds = model.bounds()?;
    let (size, mut center) = (bounds.size(), bounds.center());
    let root = skeleton.bones.iter().find(|b| b.parent.is_none())?;
    let near = |p: DVec3| ((p - root.head) * DVec3::new(1., 0., 1.)).length() < 0.12 * size.y;
    let trunk: Vec<bool> = skeleton.bones.iter().map(|b| near(b.head) && near(b.tail)).collect();
    let world = model.world(&BTreeMap::new());
    let mut out: Vec<f64> = vec![];
    for (&part, weights) in &skeleton.weights {
        for (p, w) in model.parts[part].solid.points.iter().zip(weights) {
            let held: f32 = w.iter().filter(|(b, _)| trunk.get(usize::from(*b)) == Some(&true)).map(|(_, w)| w).sum();
            if held > 0.5 {
                let p = world[part].transform_point3(*p) - root.head;
                out.push(p.x.hypot(p.z));
            }
        }
    }
    out.sort_by(f64::total_cmp);
    // A tenth may stand out, such as the point of a hood.
    let radius = out.get(out.len() * 9 / 10).copied().unwrap_or(size.x.min(size.z) / 2.).clamp(0.01, (size.y / 2.).max(0.01));
    (center.x, center.z) = (root.head.x, root.head.z);
    Some((Shape::Capsule { radius: radius as f32, half_height: (size.y / 2. - radius).max(0.) as f32 }, center))
}
