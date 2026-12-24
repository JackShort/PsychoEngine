//! How many pieces a model is drawn in, and fewer when it is too many.
use super::groups;
use anyhow::Result;
use glam::{DAffine3, DVec3};
use crate::kernel::{Solid, coat, model::Model};
use pe_importers::model::pipeline::prep;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use world::Asset;

/// How many pieces the importer will make, one per part and material.
pub fn pieces(model: &Model) -> usize {
    let coats = |i: usize| model.finish.as_ref().and_then(|f| f.coats.get(i)).filter(|c| !c.of.is_empty());
    let kinds = |(i, p): (usize, &crate::kernel::model::Part)| {
        let coat = coats(i);
        let one = |(t, &s): (usize, &u32)| (p.solid.surfaces[s as usize].material.or(p.material), coat.map_or(0, |c| c.of[t]));
        p.solid.owner.iter().enumerate().map(one).collect::<BTreeSet<_>>().len() + p.pelts.len()
    };
    model.parts.iter().enumerate().map(kinds).sum()
}
/// The part that each piece of the stored asset belongs to.
pub fn owners(model: &Model, asset: &Asset, bytes: &[u8]) -> Result<Vec<Option<usize>>> {
    Ok(prep::piece_nodes(asset, bytes)?.iter().map(|chain| chain.iter().find_map(|n| model.find(n))).collect())
}
/// A clip and the part it moves that keep the fixed parts from being joined.
pub(super) fn stuck<'a>(model: &'a Model, list: &[super::Group], of: &[usize]) -> Option<(&'a str, usize)> {
    let fixed = |t: &crate::kernel::model::Track| match t.target {
        crate::kernel::model::Target::Part(i) if list[of[i]].lead != i => Some(i),
        _ => None,
    };
    model.clips.iter().find_map(|c| Some((c.name.as_str(), c.tracks.iter().find_map(fixed)?)))
}
/// Melt fixed parts into the part that carries them, so that a detailed model
/// still has few enough pieces to be shown body by body.
pub fn condense(model: &Model) -> Option<Model> {
    let (list, of) = groups(model);
    if model.skeleton.is_some() || list.len() < 2 {
        return None;
    }
    if stuck(model, &list, &of).is_some() {
        return None;
    }
    let world = model.world(&BTreeMap::new());
    let mut out = Model { materials: model.materials.clone(), clips: model.clips.clone(), ..Model::default() };
    for g in &list {
        let mut lead = model.parts[g.lead].clone();
        let (mut solid, mut pelts) = (Solid::default(), vec![]);
        for &i in &g.parts {
            let mut piece = (*model.parts[i].solid).clone();
            for s in &mut piece.surfaces {
                s.material = s.material.or(model.parts[i].material);
            }
            let shift = world[i].translation - world[g.lead].translation;
            piece.transform(DAffine3::from_translation(shift));
            for c in &model.parts[i].pelts {
                let mut c = coat::Pelt::moved(c, |_| DAffine3::from_translation(shift));
                c.shift(solid.triangles.len() as u32);
                pelts.push(Arc::new(c));
            }
            solid.append(&piece);
            if i != g.lead {
                for s in &model.parts[i].sockets {
                    let mut s = s.clone();
                    s.frame = DAffine3::from_translation(shift) * s.frame;
                    lead.sockets.push(s);
                }
            }
        }
        lead.solid = solid.into();
        lead.pelts = pelts;
        let carrier = model.parts[g.lead].parent.map(|p| of[p]);
        lead.parent = carrier;
        lead.origin = world[g.lead].translation - carrier.map_or(DVec3::ZERO, |c| world[list[c].lead].translation);
        out.parts.push(lead);
    }
    let order: Vec<Vec<usize>> = list.iter().map(|g| g.parts.clone()).collect();
    out.finish = model.finish.as_ref().map(|f| Arc::new(f.joined(model, &order)));
    for c in &mut out.clips {
        for t in &mut c.tracks {
            if let crate::kernel::model::Target::Part(i) = &mut t.target {
                *i = of[*i];
            }
        }
    }
    Some(out)
}
