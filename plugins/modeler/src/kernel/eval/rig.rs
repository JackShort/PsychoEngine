//! The skeleton, and the weights that tie skinned parts to it.
use super::{Hash, hash, store::{Cache, Item}, unknown_part};
use crate::kernel::{
    doc::{self, Doc},
    fault::{Fault, Result, nearest},
    model::{Bone, Model, Part, Skeleton},
    organic::skin,
    solid::Solid,
};
use blake3::Hasher;
use glam::DVec3;
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn skeleton(rig: &doc::Rig, doc: &Doc) -> Result<Skeleton> {
    let mut bones: Vec<Bone> = vec![];
    for b in &rig.bones {
        if b.name.is_empty() || bones.iter().any(|o| o.name == b.name) {
            return Err(Fault::new("bone_name", format!("Every bone needs its own name. `{}` is empty or used twice.", b.name)));
        }
        if doc.parts.iter().any(|p| p.name == b.name) {
            return Err(Fault::new("bone_name", format!("There is a part and a bone called `{}`. Clips and poses name both, so they could not tell which one moves.", b.name))
                .fix(format!("part(\"{0}_skin\", ...), and keep `{0}` for the bone", b.name)));
        }
        let parent = match &b.parent {
            None => None,
            Some(name) => Some(bones.iter().position(|o| o.name == *name).ok_or_else(|| {
                let known = nearest(name, rig.bones.iter().map(|b| b.name.as_str()));
                Fault::new("unknown_bone", format!("Bone `{}` hangs from `{name}`, which is not listed before it.", b.name))
                    .fix(known.map_or("List parents before their children.".into(), |n| format!("`{n}`, listed before `{}`", b.name)))
            })?),
        };
        let (head, tail) = (DVec3::from_array(b.head), DVec3::from_array(b.tail));
        if !(head.is_finite() && tail.is_finite() && head.distance(tail) > 1e-6) {
            return Err(Fault::new("bone_length", format!("Bone `{}` needs a head and a tail in different places.", b.name)));
        }
        bones.push(Bone { name: b.name.clone(), parent, head, tail });
    }
    if let Some(name) = rig.skin.iter().find(|n| !doc.parts.iter().any(|p| p.name == **n)) {
        return Err(unknown_part(doc, name, "The rig deforms"));
    }
    for (part, bone) in &rig.rigid {
        let Some(p) = doc.parts.iter().find(|p| p.name == *part) else {
            return Err(unknown_part(doc, part, "The rig carries"));
        };
        if p.joint.is_some() {
            return Err(Fault::new("part_is_jointed", format!("`{part}` has a joint and a bone. Only one of them can move it.")).fix("Leave out the joint, or leave out `bone`."));
        }
        if held(&bones, bone).is_none() {
            let known = nearest(bone, bones.iter().map(|b| b.name.as_str()));
            return Err(Fault::new("unknown_bone", format!("`{part}` goes with bone `{bone}`, which rig() does not have."))
                .fix(known.map_or("Name a bone of rig().".into(), |n| format!("bone: \"{n}\""))));
        }
    }
    Ok(Skeleton { bones, ..Skeleton::default() })
}

/// The bones right and left that carry a hard part, the same one twice unless
/// `name` is a pair.
fn held(bones: &[Bone], name: &str) -> Option<[usize; 2]> {
    let find = |n: &str| bones.iter().position(|b| b.name == n);
    find(name).map(|b| [b, b]).or_else(|| Some([find(&format!("{name}_right"))?, find(&format!("{name}_left"))?]))
}

/// Weights for the bones that bend skin. One with a radius of zero only
/// carries whole parts and children, so its neighbours share what is near it.
fn bend(solids: &[Solid], bones: &[Bone], radii: &[Option<f64>]) -> Vec<skin::Bound> {
    let soft: Vec<usize> = (0..bones.len()).filter(|&b| radii[b] != Some(0.)).collect();
    let above = |b: usize| std::iter::successors(bones[b].parent, |&p| bones[p].parent).find_map(|p| soft.binary_search(&p).ok());
    let list: Vec<Bone> = soft.iter().map(|&b| Bone { parent: above(b), ..bones[b].clone() }).collect();
    let mut out = skin::skin(solids, &list, &soft.iter().map(|&b| radii[b]).collect::<Vec<_>>());
    for w in out.iter_mut().flat_map(|b| &mut b.weights).flatten().filter(|w| w.1 > 0.) {
        w.0 = soft[w.0 as usize] as u16;
    }
    out
}

/// Fill in the weights of every skinned part. Its digest then also covers how
/// it is bound.
pub(super) fn bind(rig: &doc::Rig, skeleton: &mut Skeleton, parts: &mut [Part], cache: &mut Cache) {
    let chosen = |p: &Part| p.reach.is_none() && !rig.rigid.contains_key(&p.name) && if rig.skin.is_empty() { p.joint.is_none() } else { rig.skin.contains(&p.name) };
    let list: Vec<usize> = (0..parts.len()).filter(|&i| chosen(&parts[i])).collect();
    let still = Model { parts: parts.to_vec(), ..Model::default() };
    let world = still.world(&BTreeMap::new());
    let radii: Vec<Option<f64>> = rig.bones.iter().map(|b| b.radius).collect();
    let mut h = Hasher::new_derive_key("modeler skin");
    let point = |h: &mut Hasher, p: DVec3| p.to_array().iter().for_each(|&x| hash::number(h, x));
    // Which bones are joined decides who shares the skin at a joint.
    let parent = |b: &Bone| b.parent.map_or(0, |p| p as u64 + 1).to_le_bytes();
    h.update(&(skeleton.bones.len() as u64).to_le_bytes());
    for (b, r) in skeleton.bones.iter().zip(&radii) {
        point(&mut h, b.head);
        point(&mut h, b.tail);
        h.update(&parent(b));
        hash::number(&mut h, r.unwrap_or(-1.));
    }
    for &i in &list {
        point(&mut h, world[i].translation);
        h.update(&hash::solid(&parts[i].solid));
    }
    let key: Hash = *h.finalize().as_bytes();
    let bound = match cache.get(&key) {
        Some(Item::Skin(s)) => s,
        _ => {
            let solids: Vec<Solid> = list
                .iter()
                .map(|&i| {
                    let mut s = (*parts[i].solid).clone();
                    s.transform(world[i]);
                    s
                })
                .collect();
            let s = Arc::new(bend(&solids, &skeleton.bones, &radii));
            cache.put(key, Item::Skin(s.clone()));
            s
        }
    };
    for (i, part) in parts.iter_mut().enumerate() {
        let Some([right, left]) = rig.rigid.get(&part.name).and_then(|b| held(&skeleton.bones, b)) else { continue };
        let at = world[i].translation.x;
        let weights = part.solid.points.iter().map(|p| [(if p.x + at >= 0. { right } else { left } as u16, 1.), (0, 0.), (0, 0.), (0, 0.)]);
        skeleton.weights.insert(i, weights.collect());
        let mut h = Hasher::new_derive_key("modeler rigid part");
        h.update(part.digest.as_bytes());
        for bone in [right, left] {
            // The part turns about this bone, and about every one it hangs from.
            for b in std::iter::successors(Some(bone), |&b| skeleton.bones[b].parent) {
                h.update(&(b as u64).to_le_bytes());
                point(&mut h, skeleton.bones[b].head);
            }
            h.update(&u64::MAX.to_le_bytes());
        }
        part.digest = h.finalize().to_hex().to_string();
    }
    for (&i, b) in list.iter().zip(bound.iter()) {
        let mut h = Hasher::new_derive_key("modeler skinned part");
        h.update(parts[i].digest.as_bytes()).update(&key);
        parts[i].digest = h.finalize().to_hex().to_string();
        skeleton.weights.insert(i, b.weights.clone());
        if !b.loose.is_empty() {
            skeleton.loose.insert(i, b.loose.clone());
        }
    }
}
