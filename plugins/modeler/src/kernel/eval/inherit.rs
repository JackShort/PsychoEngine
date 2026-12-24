//! What a cut lays bare is made of what was cut.
//!
//! The faces a tool leaves behind carry the tool's materials. A face of a tool
//! that nobody painted takes the material it touches most, so a slot through a
//! painted rail is painted and a hole in oak is oak.
use crate::kernel::solid::Solid;
use std::{borrow::Cow, collections::{BTreeMap, HashMap}};

/// Stands for "not decided yet" while a cut runs. No document has this many
/// materials.
const OPEN: u32 = u32::MAX;

/// The tool, with its unpainted faces marked. Nothing changes for a solid
/// without paint, which takes its material from the part.
pub(super) fn open<'a>(from: &Solid, tool: &'a Solid) -> Cow<'a, Solid> {
    let painted = from.surfaces.iter().any(|s| s.material.is_some());
    if !painted || tool.surfaces.iter().all(|s| s.material.is_some()) {
        return Cow::Borrowed(tool);
    }
    let mut out = tool.clone();
    out.surfaces.iter_mut().for_each(|s| s.material = s.material.or(Some(OPEN)));
    Cow::Owned(out)
}
/// Whether several cuts give the same materials at once as one after another.
/// Borders between two materials move with each cut, so there they may not.
pub(super) fn any_order<'a>(from: &Solid, tools: impl Iterator<Item = &'a Solid> + Clone) -> bool {
    let paint = |s: &'a Solid| s.surfaces.iter().map(|s| s.material);
    let first = from.surfaces.first().and_then(|s| s.material);
    let one = from.surfaces.iter().all(|s| s.material == first) && tools.clone().flat_map(paint).all(|m| m.is_none() || m == first);
    one || tools.flat_map(paint).all(|m| m.is_some())
}
/// Mark the faces that a slice has added.
pub(super) fn open_new(from: &Solid, out: &mut Solid) {
    if from.surfaces.iter().all(|s| s.material.is_none()) {
        return;
    }
    let had = |name: &str| from.surfaces.iter().any(|s| s.material.is_none() && s.name == name);
    out.surfaces.iter_mut().filter(|s| s.material.is_none() && !had(&s.name)).for_each(|s| s.material = Some(OPEN));
}

/// Give every marked face the material along most of its border. The floor of
/// a blind hole touches only its walls, so it comes after them.
pub(super) fn close(solid: &mut Solid) {
    if solid.surfaces.iter().all(|s| s.material != Some(OPEN)) {
        return;
    }
    let mut sides: HashMap<(u32, u32), u32> = HashMap::with_capacity(solid.triangles.len() * 3);
    for (t, o) in solid.triangles.iter().zip(&solid.owner) {
        for k in 0..3 {
            sides.insert((t[k], t[(k + 1) % 3]), *o);
        }
    }
    // Length shared by each marked surface with every other.
    let mut shared: BTreeMap<(u32, u32), f64> = BTreeMap::new();
    let marked = |s: &Solid, o: u32| s.surfaces[o as usize].material == Some(OPEN);
    for (t, &o) in solid.triangles.iter().zip(&solid.owner).filter(|(_, o)| marked(solid, **o)) {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if let Some(&other) = sides.get(&(b, a)).filter(|x| **x != o) {
                *shared.entry((o, other)).or_default() += solid.points[a as usize].distance(solid.points[b as usize]);
            }
        }
    }
    loop {
        let mut votes: BTreeMap<u32, BTreeMap<Option<u32>, f64>> = BTreeMap::new();
        for (&(o, other), length) in shared.iter().filter(|((o, other), _)| marked(solid, *o) && !marked(solid, *other)) {
            *votes.entry(o).or_default().entry(solid.surfaces[other as usize].material).or_default() += length;
        }
        if votes.is_empty() {
            break;
        }
        for (o, list) in votes {
            let most = list.into_iter().fold((None, -1.), |best, next| if next.1 > best.1 { next } else { best });
            solid.surfaces[o as usize].material = most.0;
        }
    }
    // A hollow that touches nothing takes what most of the outside has.
    let mut area: BTreeMap<Option<u32>, f64> = BTreeMap::new();
    for (t, &o) in solid.owner.iter().enumerate().filter(|(_, o)| !marked(solid, **o)) {
        *area.entry(solid.surfaces[o as usize].material).or_default() += solid.cross(t).length();
    }
    let most = area.into_iter().fold((None, -1.), |best, next| if next.1 > best.1 { next } else { best }).0;
    solid.surfaces.iter_mut().filter(|s| s.material == Some(OPEN)).for_each(|s| s.material = most);
}
