//! Materials the engine draws. Colour, metal, roughness and glow come from the
//! same reading as the previews, so an agent gets what it saw.
use super::{
    Dressing, Maps,
    file::{File, number, numbers},
};
use crate::kernel::{
    doc::Material,
    shading::Family,
    fault::{Fault, Result},
    model::Model,
    preview::material::{Look, linear},
};
use serde_json::{Map, Value, json};

/// The version of `extras.psychoengine` that the engine's importer reads.
const CARRIED: u32 = 1;

/// A blended material less solid than this casts no shadow. A shadow map holds
/// all or nothing, so a faint one would be a pattern of dots. The engine itself
/// gives glass the shadow that its colour asks for, and clear glass none.
const SHADED: f64 = 0.6;

pub struct Paint<'a> {
    model: &'a Model,
    dressing: &'a Dressing,
    /// Materials in use, in order of first use.
    used: Vec<(Option<u32>, u16)>,
}
impl<'a> Paint<'a> {
    pub fn new(model: &'a Model, dressing: &'a Dressing) -> Self {
        Self { model, dressing, used: vec![] }
    }
    /// `coat` is zero, or says which repeating images to use.
    pub fn index(&mut self, material: Option<u32>, coat: u16) -> Result<usize> {
        if let Some(m) = material.filter(|&m| m as usize >= self.model.materials.len()) {
            return Err(Fault::new(
                "unknown_material",
                format!("A surface uses material {m}, but the model has {}.", self.model.materials.len()),
            ));
        }
        Ok(self.used.iter().position(|u| *u == (material, coat)).unwrap_or_else(|| {
            self.used.push((material, coat));
            self.used.len() - 1
        }))
    }
    /// Write the materials and textures that are in use.
    pub fn finish(self, out: &mut File) -> Result<()> {
        let mut textures: Vec<usize> = vec![];
        // Import settings find a material by its name, so no two share one.
        let mut plain = Material { name: "default".into(), ..Material::default() };
        while self.model.materials.iter().any(|m| m.name == plain.name) {
            plain.name.push('_');
        }
        for &(m, coat) in &self.used {
            if let Some(fur) = (coat as usize).checked_sub(self.dressing.repeats.len() + 1).map(|k| &self.dressing.furs[k]) {
                let value = fur.material(|t| slot(&mut textures, t));
                out.materials.push(value);
                continue;
            }
            let source = m.map_or(&plain, |m| &self.model.materials[m as usize]);
            let maps = m.and_then(|m| self.dressing.maps.get(&m)).copied().unwrap_or_default();
            let again = (coat as usize).checked_sub(1).map(|k| (k, &self.dressing.repeats[k]));
            let mut value = self::write(out, source, again.map_or(maps, |r| r.1.maps), &mut textures);
            if let Some((k, r)) = again {
                value["name"] = json!(self.dressing.repeat_name(self.model, k));
                let [red, green, blue] = r.color.map(|x| number(f64::from(x)));
                value["pbrMetallicRoughness"]["baseColorFactor"] = json!([red, green, blue, 1]);
                value["extras"]["modeler"]["repeats"] = json!(r.size.map(|x| number(f64::from(x))));
                if let Some(o) = value.as_object_mut() {
                    o.remove("occlusionTexture");
                }
            }
            out.materials.push(value);
        }
        for t in textures {
            let png = self.dressing.textures.get(t).ok_or_else(|| {
                Fault::new("export_mismatch", format!("A material uses texture {t}, but there are {}.", self.dressing.textures.len()))
            })?;
            let image = out.image(png);
            out.textures.push(json!({"source": image}));
        }
        Ok(())
    }
}

/// What a recipe material sets for its slot, as the engine's import settings
/// would under `materials.<name>`. This is the only place that decides it.
/// `metal` says that some of the surface is metal, which then keeps no matte
/// light. Anisotropy travels as the standard extension, which means the same.
pub fn settings(m: &Material, metal: bool) -> Map<String, Value> {
    let family = m.family();
    let glass = family == Family::Glass;
    let solid = match &m.shading {
        Some(s) if glass => 1. - s.weight.unwrap_or(1.),
        _ => opacity(m),
    };
    let shadow = m.settings.get("shadow").and_then(Value::as_bool).unwrap_or(glass || solid >= SHADED);
    let conductor = metal && family == Family::Standard;
    if m.shading.is_none() && shadow && !conductor && !glass {
        return Map::new();
    }
    let mut shading = m.shading.as_ref().map_or_else(
        || {
            let pane = json!({"family": "glass", "weight": number(1. - solid), "roughness": number(f64::from(Look::of(m).roughness))});
            if glass { pane } else { json!({"family": family}) }
        },
        |s| s.value(),
    );
    if conductor {
        shading["conductor"] = json!(true);
    }
    if !shadow {
        shading["castsShadow"] = json!(false);
    }
    Map::from_iter([("shading".to_owned(), shading)])
}
fn opacity(m: &Material) -> f64 {
    let pane = m.family() == Family::Glass && m.preset.as_deref() == Some("glass");
    let given = m.settings.get("opacity").and_then(Value::as_f64).map(|x| x.clamp(0., 1.));
    given.unwrap_or(if pane { 0.1 } else { 1. })
}

fn slot(textures: &mut Vec<usize>, t: usize) -> Value {
    json!({"index": textures.iter().position(|x| *x == t).unwrap_or_else(|| {
        textures.push(t);
        textures.len() - 1
    })})
}
fn write(out: &mut File, m: &Material, maps: Maps, textures: &mut Vec<usize>) -> Value {
    let mut slot = |map: Option<usize>| map.map(|t| self::slot(textures, t));
    let (color, normal, orm, emissive) = (slot(maps.color), slot(maps.normal), slot(maps.orm), slot(maps.emissive));
    let masks = slot(maps.masks);
    // The engine reads one image of directions under each colour image, so
    // everything that shares the colours names it. Skin and hair have none.
    let brush = slot(maps.brush.filter(|_| !matches!(m.family(), Family::Skin | Family::Hair)));
    // A material of the project takes from here what it leaves open. The look
    // it has today goes only into a file for other programs.
    let look = if m.shared.is_some() && !out.portable { crate::kernel::finish::shared::OPEN } else { Look::of(m) };
    let glass = m.family() == Family::Glass;
    let opacity = if m.shared.is_some() { f64::from(look.opacity) } else { opacity(m) };
    // A texture holds the whole value, so its factor is one.
    let factor = |map: &Option<Value>, x: f32| if map.is_some() { 1. } else { f64::from(x) };
    let mut base = [look.color.x, look.color.y, look.color.z].map(|x| factor(&color, x)).to_vec();
    base.push(if glass { 1. } else { opacity });
    let mut pbr = json!({
        "baseColorFactor": base.into_iter().map(number).collect::<Value>(),
        "metallicFactor": number(factor(&orm, look.metal)),
        "roughnessFactor": number(if m.family() == Family::Eye && !m.settings.contains_key("roughness") { crate::kernel::eye::ROUGHNESS } else { factor(&orm, look.roughness) }),
    });
    if let Some(t) = color {
        pbr["baseColorTexture"] = t;
    }
    if let Some(t) = &orm {
        pbr["metallicRoughnessTexture"] = t.clone();
    }
    let mut value = json!({"name": m.name, "pbrMetallicRoughness": pbr});
    if let Some(t) = orm {
        value["occlusionTexture"] = t;
    }
    if let Some(t) = normal {
        value["normalTexture"] = t;
    }
    // The factor stops at one, and an extension carries what is brighter.
    let glow = glow(m).unwrap_or(look.glow.to_array().map(f64::from));
    let most = glow.iter().fold(0f64, |a, &b| a.max(b));
    if let Some(t) = &emissive {
        value["emissiveTexture"] = t.clone();
    }
    if most > 0. || emissive.is_some() {
        // A glow texture holds everything, with white as bright as this.
        let scale = if emissive.is_some() { f64::from(maps.strength).max(1.) } else { most.max(1.) };
        value["emissiveFactor"] = if emissive.is_some() { json!([1, 1, 1]) } else { numbers(glow.map(|x| x / scale)) };
        if scale > 1. {
            out.extension("KHR_materials_emissive_strength");
            value["extensions"]["KHR_materials_emissive_strength"] = json!({"emissiveStrength": number(scale)});
        }
    }
    if glass {
        let through = m.shading.as_ref().map_or(1. - opacity, |s| s.weight.unwrap_or(1.));
        out.extension("KHR_materials_transmission");
        value["extensions"]["KHR_materials_transmission"] = json!({"transmissionFactor": number(through)});
    } else if opacity < 1. {
        value["alphaMode"] = json!("BLEND");
    }
    layers(out, m, brush, &mut value);
    if m.preset.is_some() || !m.settings.is_empty() {
        value["extras"] = json!({"modeler": {"preset": m.preset, "settings": m.settings}});
    }
    if let Some(id) = &m.shared {
        value["extras"]["modeler"]["shared"] = json!(id);
    }
    if let Some(mut t) = masks {
        t["channels"] = json!(crate::kernel::finish::MASKS);
        value["extras"]["modeler"]["masks"] = t;
    }
    let metal = look.metal > 0. || maps.orm.is_some();
    let carried = settings(m, metal);
    if !carried.is_empty() {
        value["extras"]["psychoengine"] = carried.into();
        value["extras"]["psychoengine"]["version"] = json!(CARRIED);
    }
    value
}
/// The part of a surface that other programs can draw too. The engine reads it
/// as well, and then what `settings` says in full.
fn layers(out: &mut File, m: &Material, brush: Option<Value>, value: &mut Value) {
    if let Some(s) = &m.shading {
        let slab = s.coat.as_ref().map(|c| (c.weight, c.roughness.unwrap_or(0.12), c.ior));
        let coat = if s.family == Family::Clearcoat { Some((s.weight, s.roughness.unwrap_or(0.18), s.ior)) } else { slab };
        let mut ior = None;
        if s.family == Family::Glass {
            ior = s.ior;
        } else if let Some((weight, roughness, bend)) = coat {
            out.extension("KHR_materials_clearcoat");
            value["extensions"]["KHR_materials_clearcoat"] =
                json!({"clearcoatFactor": number(weight.unwrap_or(1.)), "clearcoatRoughnessFactor": number(roughness)});
            ior = bend.filter(|_| s.family == Family::Clearcoat);
        }
        if let Some(ior) = ior {
            out.extension("KHR_materials_ior");
            value["extensions"]["KHR_materials_ior"] = json!({"ior": number(ior)});
        }
    }
    if let Some(t) = brush {
        // Turn and strength are in the image.
        out.extension("KHR_materials_anisotropy");
        value["extensions"]["KHR_materials_anisotropy"] = json!({"anisotropyStrength": 1, "anisotropyTexture": t});
    } else if let Some(a) = &m.anisotropy {
        out.extension("KHR_materials_anisotropy");
        value["extensions"]["KHR_materials_anisotropy"] =
            json!({"anisotropyStrength": number(a.strength.unwrap_or(1.)), "anisotropyRotation": number(a.rotation.unwrap_or(0.))});
    }
}
/// The glow a recipe sets, at its full strength.
fn glow(m: &Material) -> Option<[f64; 3]> {
    let hex = m.settings.get("glow")?.as_str()?.strip_prefix('#').filter(|h| h.len() == 6)?;
    let c = u32::from_str_radix(hex, 16).ok()?;
    let strength = m.settings.get("strength").and_then(Value::as_f64).unwrap_or(1.).max(0.);
    Some([c >> 16 & 255, c >> 8 & 255, c & 255].map(|x| f64::from(linear(x as f32 / 255.)) * strength))
}
