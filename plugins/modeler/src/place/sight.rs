//! A camera that shows a model in a scene whose own camera nobody has set.
use super::tidy;
use crate::kernel::{model::Model, preview::Lens};
use glam::{DAffine3, DVec3};
use serde_json::{Value, json};
use world::{Components, Project};

/// Degrees from the bottom of the picture to the top.
const FOV: f64 = 40.;

/// The camera of the scene if it still stands where a new project puts it, and
/// nothing else says from where the game is seen.
fn untouched(p: &Project) -> Option<&str> {
    let new = world::fixtures::example();
    let first = new.scene.entities.iter().find(|e| e.components.camera.is_some())?;
    let mut all = p.scene.entities.iter().filter(|e| e.components.camera.is_some());
    let (own, other) = (all.next()?, all.next());
    let same = |a: &Components, b: &Components| a.camera == b.camera && a.transform == b.transform;
    let moved = world::levels::config(p).is_some() || p.scripts.values().any(|s| s.contains("camera"));
    (other.is_none() && !moved && own.parent.is_none() && same(&own.components, &first.components)).then_some(&own.id)
}
/// The edits that point it at the model, which stands `at` a place.
pub(super) fn sight(p: &Project, model: &Model, at: DAffine3) -> Option<Vec<Value>> {
    let id = untouched(p)?;
    let bounds = model.bounds()?;
    let (middle, reach) = ((bounds.min + bounds.max) / 2., bounds.size().length() / 2.);
    let [azimuth, elevation] = Lens::Hero.angles().map(f64::to_radians);
    let ((sa, ca), (se, ce)) = (libm::sincos(azimuth), libm::sincos(elevation));
    let size = [at.matrix3.x_axis, at.matrix3.y_axis, at.matrix3.z_axis].map(DVec3::length).into_iter().fold(0., f64::max);
    // The ball around the model just fits, with a little air.
    let away = 1.05 * reach * size / libm::sin(FOV.to_radians() / 2.);
    let target = at.transform_point3(middle);
    let eye = target + at.transform_vector3(DVec3::new(sa * ce, se, -ca * ce)).normalize_or(DVec3::NEG_Z) * away.max(0.1);
    let row = |v: DVec3| v.to_array().map(tidy);
    let set = |component: &str, field: &str, value: Value| json!({"op":"set","entity":id,"component":component,"field":field,"value":value});
    Some(vec![set("Transform", "translation", json!(row(eye))), set("Camera", "target", json!(row(target))), set("Camera", "fov", json!(FOV))])
}
