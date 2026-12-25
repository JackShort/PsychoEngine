//! A model with a floor of its own on a scene that has ground already.
use crate::kernel::model::Model;
use glam::{DAffine3, DVec3};

/// Grass and stones of the ground reach this far up, in metres.
const NEAR: f64 = 0.05;
/// A smaller surface is a step or a plate, and the ground around it is meant.
const WIDE: f64 = 4.;

/// How many square metres of the model lie in the ground's surface. `place` is
/// how it stands, with the height counted from the ground.
fn within(model: &Model, place: DAffine3) -> f64 {
    let mut area = 0.;
    for (part, at) in model.parts.iter().zip(model.world(&Default::default())) {
        let at = place * at;
        for t in 0..part.solid.triangles.len() {
            let [a, b, c] = part.solid.corners(t).map(|p| at.transform_point3(p));
            let up = (b - a).cross(c - a) / 2.;
            if up.y > 0.99 * up.length() && [a, b, c].iter().all(|p| p.y.abs() < NEAR) {
                area += up.y;
            }
        }
    }
    area
}
/// What to do about a floor that the ground shows through. Lowering the ground
/// is what one tries first, and the model goes down with it.
pub(super) fn notice(name: &str, model: &Model, place: DAffine3) -> Option<String> {
    let area = within(model, place);
    (area >= WIDE).then(|| format!(
        "`{name}` has a floor of {area:.0} m² in the surface of the ground, which shows through it. If the floor replaces the ground, take that away: terrain.configure {{\"value\":{{\"form\":\"void\"}}}}. Another `elevation` does not help, because heights in the scene count from the ground. Or raise the floor by {:.2} with `at`.",
        NEAR + 0.01
    ))
}
/// How a model stands, with its height counted from the ground.
pub(super) fn stood(at: [f32; 3], turn: glam::DQuat, scale: DVec3) -> DAffine3 {
    DAffine3::from_scale_rotation_translation(scale, turn, DVec3::from(at.map(f64::from)))
}
