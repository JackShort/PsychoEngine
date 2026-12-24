//! Materials of the project on a built model. The recipe names one, the
//! importer binds its slot, and the engine draws it. Nothing of it is kept in
//! the model, so a change of the material needs no new build.
use super::record::Record;
use anyhow::Result;
use engine::error::fault;
use crate::kernel::{
    check::{Finding, Level},
    fault::nearest,
    finish::shared,
    model::Model,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{
    Project,
    materials::{BlendMode, ParamKind, ParamValue},
};

/// Names in the recipe and the project's IDs.
pub type Slots = BTreeMap<String, String>;

/// Give pictures something to draw for each of the project's materials.
/// Returns the ones that the project does not have.
pub fn settle(p: &Project, model: &mut Model) -> Slots {
    let worn = shared::worn(model);
    for m in &mut model.materials {
        if let Some(look) = m.shared.as_deref().and_then(|id| stand_in(p, id)) {
            m.stand_in = Some(look);
        }
    }
    worn.into_iter().filter(|(_, id)| world::materials::resolve(p, id).is_none()).collect()
}
/// How the quick pictures show a material of the project.
pub fn stand_in(p: &Project, id: &str) -> Option<crate::kernel::preview::Look> {
    let found = world::materials::resolve(p, id)?;
    // A shader often takes its colour from a parameter.
    let param = || {
        found.master.params.iter().filter(|(_, spec)| spec.kind == ParamKind::Color).find_map(|(k, _)| match found.params.get(k) {
            Some(ParamValue::Text(c)) => Some(c.as_str()),
            _ => None,
        })
    };
    let clear = found.opacity.filter(|_| found.blend == BlendMode::Translucent);
    Some(shared::look(found.color.or_else(param), found.roughness, found.metallic, clear, found.emission))
}

/// Refuse an ID that never was. One that the last build had is gone since,
/// and the model still works without it.
pub fn require(p: &Project, gone: Slots, before: Option<&Record>) -> Result<Vec<Finding>> {
    let had = |id: &String| before.is_some_and(|r| r.shared.values().any(|x| x == id));
    let Some((name, id)) = gone.iter().find(|(_, id)| !had(id)) else { return Ok(findings(p, &gone)) };
    let known = known(p);
    let near = nearest(id, known.iter().copied());
    let (message, fix) = if p.assets.get(id).is_some_and(|a| a.format == "surface") {
        (format!("`{name}` names `{id}`, which is a surface and not a material."), format!("Make a material with baseSurface: \"{id}\" in material.set, and name that one."))
    } else if known.is_empty() {
        (format!("`{name}` names the project's material `{id}`, but the project has no materials yet."), "Make it with material.set, or leave `shared` out and let the recipe say how it looks.".into())
    } else {
        (
            format!("`{name}` names the project's material `{id}`, which does not exist. The project has {}.", list(&known)),
            near.map_or_else(|| "Name one of these, or make it with material.set.".into(), |n| format!("material(\"{name}\", {{ shared: \"{n}\" }})")),
        )
    };
    fault("unknown_shared_material", &message, json!({"known":known.iter().take(24).collect::<Vec<_>>(),"fix":fix}))
}
fn known(p: &Project) -> Vec<&str> {
    p.materials.keys().chain(p.material_instances.keys()).map(String::as_str).collect()
}
fn list(names: &[&str]) -> String {
    let more = names.len().saturating_sub(24);
    names[..names.len() - more].join(", ") + &if more > 0 { format!(" and {more} more") } else { String::new() }
}
/// What to say about materials that were there once.
pub fn findings(p: &Project, gone: &Slots) -> Vec<Finding> {
    gone.iter()
        .map(|(name, id)| {
            let near = nearest(id, known(p)).map_or_else(String::new, |n| format!(" `{n}` comes nearest."));
            let mut f = Finding::new(
                Level::Problem,
                "shared_material_missing",
                format!("The project no longer has the material `{id}` that `{name}` names. The game draws those faces plain white."),
            );
            f.fix = format!("Make `{id}` again with material.set, or name another one in the recipe.{near}");
            f
        })
        .collect()
}

/// Bind the slots in the settings of the importer.
pub fn bind(model: &Model, settings: &mut Value) {
    for (name, id) in shared::worn(model) {
        settings["materials"][name]["material"] = json!(id);
    }
}

/// Told with pictures.
pub fn notice(model: &Model) -> Option<String> {
    named(model).map(|l| format!("{l}. These pictures show only a plain stand-in with its colour, roughness and metallic. `look: \"game\"` on model.inspect draws them as the game does, with textures and shader."))
}
/// Told with a file for other programs.
pub fn plain(model: &Model) -> Option<String> {
    named(model).map(|l| format!("{l}. Other programs do not have it, so the file holds a plain version with its colour, roughness and metallic, without textures or shader. Use material.bake and a recipe material if it has to look the same there."))
}
fn named(model: &Model) -> Option<String> {
    let worn = shared::worn(model);
    let list = worn.iter().map(|(name, id)| format!("`{name}` is the project's material `{id}`")).collect::<Vec<_>>();
    (!list.is_empty()).then(|| list.join(", "))
}
