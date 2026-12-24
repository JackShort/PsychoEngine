//! What the metal of a new model mirrors.
use super::tidy;
use glam::DVec3;
use crate::kernel::model::Model;
use serde_json::{Value, json};
use world::Project;

/// A scene with nothing in it but cameras.
pub(super) fn bare(p: &Project) -> bool {
    let idle = |e: &world::Entity| {
        let c = &e.components;
        c.camera.is_some() && *c == world::Components { transform: c.transform.clone(), camera: c.camera.clone(), ..Default::default() }
    };
    p.scene.entities.iter().all(idle) && world::levels::config(p).is_none()
}
/// A reflection probe for a model with metal that is new to a scene without
/// a probe or a sky image. All that such a scene mirrors is a blur, in which
/// metal looks like paint.
pub(super) fn shine(p: &Project, name: &str, model: &Model, at: DVec3) -> Option<Value> {
    let sky = &p.game.environment;
    let mirrors = !sky.reflection_probes.is_empty() || sky.sky.as_ref().is_some_and(|s| s.asset.is_some());
    if mirrors || p.by_id(name).is_some() {
        return None;
    }
    mirrored(name, model, at)
}
/// The probe for a model with metal that stands at a place.
pub fn mirrored(name: &str, model: &Model, at: DVec3) -> Option<Value> {
    if !model.materials.iter().any(crate::kernel::preview::metallic) {
        return None;
    }
    let bounds = model.bounds()?;
    let size = bounds.size();
    // Wide enough for any turn of the model, with its floor under the fade.
    let reach = DVec3::new(size.x, 0., size.z).length() / 2. + 3.;
    let (low, top) = (bounds.min.y - 0.5, bounds.max.y);
    let high = top + reach;
    let put = |y: f64| [at.x, at.y + y, at.z].map(tidy);
    let half = [reach, (high - low) / 2., reach].map(tidy);
    Some(json!({"id":name,"center":put((low + high) / 2.),"halfExtents":half,
        "capture":put(top + 0.3 * size.max_element().clamp(0.3, 3.))}))
}
