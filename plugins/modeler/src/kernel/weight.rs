//! What the parts of a model weigh: what the recipe states, or else their
//! volume in the materials that they show.
use crate::kernel::{Solid, doc::Material, model::Model};
use glam::DVec3;
use std::collections::BTreeMap;

/// Kilograms per cubic metre, by what a preset or a material is called.
const TABLE: &[(&[&str], f64)] = &[
    (&["steel", "iron", "stainless", "gunmetal", "chrome", "rust", "metal"], 7800.),
    (&["aluminium", "aluminum", "alloy"], 2700.),
    (&["titanium"], 4500.),
    (&["brass", "bronze"], 8600.),
    (&["copper"], 8900.),
    (&["silver"], 10_500.),
    (&["gold"], 19_300.),
    (&["glass", "stone", "concrete", "marble", "ceramic", "porcelain"], 2400.),
    (&["brick", "rooftile", "tile", "tiles"], 2000.),
    (&["plaster", "bone"], 1700.),
    (&["carbon"], 1600.),
    (&["rubber", "plastic", "leather", "skin"], 1100.),
    (&["wood", "oak", "walnut", "pine", "timber"], 700.),
    (&["fabric", "cloth", "foam", "cushion", "paper"], 200.),
    (&["foliage"], 150.),
];
/// What nothing is known about. A preset that is only a coat, such as paint,
/// tells nothing either.
const PLAIN: f64 = 700.;

/// The first word of a name that says what a thing is made of. `darkSteel_2`
/// has three words, and `mousetrap` is not a mouse.
pub fn known(name: &str) -> Option<(String, f64)> {
    let mut words = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        if !c.is_alphabetic() || c.is_uppercase() && low {
            words.push(String::new());
        }
        if c.is_alphabetic() {
            words.last_mut()?.extend(c.to_lowercase());
        }
        low = c.is_lowercase();
    }
    words.into_iter().find_map(|w| TABLE.iter().find(|(of, _)| of.contains(&w.as_str())).map(|(_, d)| (w, *d)))
}
/// What one material weighs, and the word that told. The project's own
/// material goes before the preset, and that before the name in the recipe.
fn material(m: &Material) -> (String, f64) {
    let told = [m.shared.as_deref(), m.preset.as_deref(), Some(&m.name)].into_iter().flatten().find_map(known);
    told.unwrap_or_else(|| (format!("`{}` as wood", m.name), PLAIN))
}
/// What the materials of a part are, their kilograms per cubic metre, and the
/// share of its surface that each covers.
pub fn shares(model: &Model, part: usize) -> Vec<(String, f64, f64)> {
    let p = &model.parts[part];
    let mut shares: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    for (t, &s) in p.solid.owner.iter().enumerate() {
        let [a, b, c] = p.solid.corners(t);
        *shares.entry(p.solid.surfaces[s as usize].material.or(p.material)).or_default() += (b - a).cross(c - a).length();
    }
    let whole: f64 = shares.values().sum();
    if whole <= 0. {
        return vec![];
    }
    let row = |(m, area): (Option<u32>, f64)| {
        let (word, d) = m.and_then(|m| model.materials.get(m as usize)).map_or(("no material, as wood".into(), PLAIN), material);
        (word, d, area / whole)
    };
    shares.into_iter().map(row).collect()
}
/// Kilograms per cubic metre of a part. Its materials count by the area that
/// they cover.
pub fn density(model: &Model, part: usize) -> f64 {
    let all = shares(model, part);
    if all.is_empty() { PLAIN } else { all.iter().map(|s| s.1 * s.2).sum() }
}
/// Kilograms of a part at the size it was modelled.
pub fn kilograms(model: &Model, part: usize) -> f64 {
    let p = &model.parts[part];
    p.mass.unwrap_or_else(|| p.solid.volume().abs() * density(model, part))
}
/// The middle of the mass of a solid, or of its box if it holds nothing.
pub fn centre(solid: &Solid) -> DVec3 {
    let (mut six, mut sum) = (0., DVec3::ZERO);
    for t in 0..solid.triangles.len() {
        let [a, b, c] = solid.corners(t);
        let v = a.dot(b.cross(c));
        six += v;
        sum += (a + b + c) * v / 4.;
    }
    if six.abs() > 1e-15 { sum / six } else { solid.bounds().map_or(DVec3::ZERO, |b| b.center()) }
}

/// What the weight of some parts comes from, in a few words, heaviest first.
pub fn told(model: &Model, parts: impl Iterator<Item = usize>) -> String {
    let (stated, parts): (Vec<usize>, Vec<usize>) = parts.partition(|&i| model.parts[i].mass.is_some());
    if parts.is_empty() {
        return "stated".into();
    }
    let mut all: BTreeMap<String, f64> = BTreeMap::new();
    for i in parts {
        let volume = model.parts[i].solid.volume().abs();
        for (word, d, share) in shares(model, i) {
            *all.entry(format!("{word} {d}")).or_default() += d * share * volume;
        }
    }
    let mut all: Vec<(String, f64)> = all.into_iter().collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let more = all.len().saturating_sub(3);
    let first: Vec<String> = all.into_iter().take(3).map(|r| r.0).collect();
    let stated = match stated.as_slice() {
        [] => String::new(),
        [one] => format!("stated for `{}`, else ", model.parts[*one].name),
        [one, rest @ ..] => format!("stated for `{}` and {} more, else ", model.parts[*one].name, rest.len()),
    };
    format!("{stated}{} kg/m³{}", first.join(", "), if more > 0 { format!(", and {more} more") } else { String::new() })
}
