//! A project's scene as shapes in places, the way the game draws it.
use crate::kernel::{
    lint::{Placed, Shape, TRIANGLES, grain},
    solid::{Solid, Surface, SurfaceKind},
};
use crate::place::past;
use anyhow::{Context, Result, anyhow, ensure};
use engine::assets;
use art::visual::Imported;
use glam::{DAffine3, DMat3, DMat4, DQuat, DVec2, DVec3, Mat4};
use pe_importers::model::pipeline::prep;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, path::Path, sync::Arc};
use super::more::PULLED;
use world::{BodyKind, Entity, Project, Visual, illumination::Shadow, visual::{Form, placement}};

pub struct Thing {
    pub id: String,
    /// The placement that it is a part of. What one placement does with
    /// itself is the business of the model's own checks.
    pub group: String,
    /// The asset, or the kind of primitive.
    pub what: String,
    pub body: Option<BodyKind>,
    /// A script or physics may move it.
    pub moves: bool,
    /// Light passes through it, so that what is in it can be seen.
    pub clear: bool,
    /// What moves it in a running game, and where it is from there.
    pub anchor: Option<(String, Mat4)>,
    /// What its shape was stretched by.
    pub size: DMat3,
    pub placed: Placed,
    /// It throws shadows.
    pub shades: bool,
    /// It has bones, so that it rarely stands as it was modeled.
    pub skinned: bool,
    /// How the pictures lie on a model.
    pub skin: Option<Arc<Skin>>,
}
/// Of the surface that has a picture, all but the first as shares of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Skin {
    /// Texels for a metre of the model: half of it has more.
    pub texels: Option<f64>,
    /// Without texture coordinates.
    pub bare: f64,
    /// Pulled into streaks.
    pub pulled: f64,
}
pub struct Bulb {
    pub who: super::Who,
    /// Where a spot looks and half its angle in radians.
    pub beam: Option<(DVec3, f64)>,
    pub radius: f64,
}
#[derive(Default)]
pub struct Scene {
    pub things: Vec<Thing>,
    pub lamps: Vec<Bulb>,
    /// What was not measured, and why.
    pub left: Vec<(String, String)>,
}

/// A shape without the place where it stands. Equal keys share one.
struct Want<'a> {
    visual: &'a Visual,
    size: DMat3,
    key: String,
}

/// `hidden` also takes what a script shows only later.
pub fn gather(root: &Path, p: &Project, hidden: bool) -> Result<Scene> {
    within(root, p, hidden, TRIANGLES)
}
/// The same with another limit on the triangles of all shapes together.
pub fn within(root: &Path, p: &Project, hidden: bool, most: usize) -> Result<Scene> {
    let groups = groups(p);
    let mut out = Scene::default();
    let mut list = vec![];
    for e in &p.scene.entities {
        let later = !hidden && e.components.driver.as_ref().is_some_and(|d| d.hidden);
        if let Some(l) = e.components.light.as_ref().filter(|l| !later && l.lumens > 0. && l.shadow != Some(Shadow::None)) {
            let (place, _) = split(placement::Anchor::new(p, e).map_err(|e| anyhow!(e))?.fallback);
            let beam = l.spot.as_ref().map(|s| (place.transform_vector3(DVec3::from(s.direction.map(f64::from))).normalize_or(DVec3::NEG_Z), f64::from(s.outer).to_radians()));
            let who = super::Who { id: e.id.clone(), what: "light".into(), at: place.translation.to_array() };
            out.lamps.push(Bulb { who, beam, radius: f64::from(l.radius) });
        }
        let Some(v) = &e.components.visual else { continue };
        if !v.visible || v.viewmodel || v.opacity <= 0. || later {
            continue;
        }
        let anchor = placement::Anchor::new(p, e).map_err(|e| anyhow!(e))?;
        let (place, size) = split(anchor.fallback);
        // A millionth of a size is no other size.
        let near = size.to_cols_array().map(|x| (x * 1e6).round() / 1e6 + 0.);
        let key = json!([near, digests(p, v), v]).to_string();
        let hold = anchor.controller.map(|c| (c, anchor.relative));
        list.push((e, place, hold, Want { visual: v, size: DMat3::from_cols_array(&near), key }));
    }
    let wants: BTreeMap<&str, &Want> = list.iter().map(|(_, _, _, w)| (w.key.as_str(), w)).collect();
    let (sets, skins) = models(root, p, wants.values().map(|w| w.visual), most)?;
    // The small ones first, so that the limit leaves out as few as it can.
    let mut order: Vec<(usize, &str)> = wants.iter().map(|(key, w)| (count(w.visual, &sets), *key)).collect();
    order.sort_unstable();
    let mut sum = 0;
    let shapes: BTreeMap<&str, Result<Arc<Shape>, String>> = order
        .into_iter()
        .map(|(n, key)| {
            sum += n;
            (key, n, sum <= most)
        })
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|(key, n, fits)| {
            if !fits {
                return (key, Err(format!("its {n} triangles are more than the {most} that fit in one look")));
            }
            let w = wants[key];
            let mut solid = Solid::default();
            let made = add(&mut solid, w.visual, DAffine3::from_mat3(w.size), &sets, None);
            (key, made.map(|()| Arc::new(Shape::new(&solid))))
        })
        .collect();
    for (e, place, hold, want) in &list {
        match &shapes[want.key.as_str()] {
            Ok(shape) if shape.bounds.is_some() => out.things.push(Thing {
                id: e.id.clone(),
                group: groups[e.id.as_str()].clone(),
                what: e.components.visual.as_ref().and_then(first).unwrap_or_default(),
                body: e.components.body.as_ref().map(|b| b.kind.clone()),
                moves: art::visual::room::moves(p, e),
                clear: want.visual.opacity < 1.,
                anchor: hold.clone(),
                size: want.size,
                placed: Placed { shape: shape.clone(), place: *place },
                shades: want.visual.casts_shadow,
                skinned: want.visual.asset.as_ref().is_some_and(|a| skins.get(a).is_some_and(|s| s.1)),
                // One of the project's materials brings its own pictures.
                skin: want.visual.asset.as_ref().filter(|_| want.visual.material.is_none() && want.visual.materials.is_empty()).and_then(|a| skins.get(a)?.0.clone()),
            }),
            Ok(_) => {}
            Err(why) => out.left.push((e.id.clone(), why.clone())),
        }
    }
    Ok(out)
}

/// A turn and a move, and what is left: the size, and any shear.
pub fn split(m: Mat4) -> (DAffine3, DMat3) {
    let m = DAffine3::from_mat4(DMat4::from_cols_array(&m.to_cols_array().map(f64::from)));
    let (_, turn, _) = m.to_scale_rotation_translation();
    let turn = if turn.is_finite() { turn.normalize() } else { DQuat::IDENTITY };
    (DAffine3::from_rotation_translation(turn, m.translation), DMat3::from_quat(turn.inverse()) * m.matrix3)
}
fn first(v: &Visual) -> Option<String> {
    v.asset.clone().or_else(|| (v.kind != "group").then(|| v.kind.clone())).or_else(|| v.parts.iter().find_map(first))
}
fn all<'a>(v: &'a Visual, out: &mut Vec<&'a Visual>) {
    out.push(v);
    v.parts.iter().for_each(|p| all(p, out));
}
fn digests<'a>(p: &'a Project, v: &Visual) -> Vec<&'a str> {
    let mut list = vec![];
    all(v, &mut list);
    list.iter().filter_map(|v| Some(p.assets.get(v.asset.as_ref()?)?.digest.as_str())).collect()
}

/// Every model once, in its own metres. A surface names its piece as material.
type Models = BTreeMap<String, Result<Vec<Solid>, String>>;
fn models<'a>(root: &Path, p: &Project, visuals: impl Iterator<Item = &'a Visual>, most: usize) -> Result<(Models, Skins)> {
    let mut list = vec![];
    visuals.for_each(|v| all(v, &mut list));
    let ids: BTreeSet<&String> = list.iter().filter_map(|v| v.asset.as_ref()).collect();
    // From small to large and a few at a time, so that what does not fit is
    // not read at all.
    let mut order: Vec<(usize, &String)> = ids.into_iter().map(|id| (p.assets.get(id).map_or(0, |a| a.bytes), id)).collect();
    order.sort_unstable();
    let mut out = Models::new();
    let mut skins = Skins::new();
    let mut sum = 0;
    for some in order.chunks(8) {
        let read: Vec<(String, Result<(Vec<Solid>, SkinOf), String>)> = some
            .par_iter()
            .map(|(_, id)| {
                let read = || -> Result<_> {
                    ensure!(sum <= most, "the models before it have more than {most} triangles, which is all that fits in one look");
                    let asset = p.assets.get(*id).with_context(|| format!("`{id}` is no asset"))?;
                    let bytes = assets::bytes(root, asset)?;
                    let model = prep::imported(asset, &bytes)?;
                    let textured = model.model.pieces.iter().any(|p| p.material.texture.is_some());
                    let edges = if textured { prep::Textures::edges(asset, &bytes)? } else { vec![] };
                    let bones = model.model.pieces.iter().any(|p| p.skin.is_some());
                    Ok((crate::mesh::solids(&model)?, (textured.then(|| Arc::new(skin(&model, &edges))), bones)))
                };
                ((*id).clone(), read().map_err(|e| format!("{e:#}")))
            })
            .collect();
        for (id, made) in read {
            let made = made.map(|(solids, skin)| {
                sum += solids.iter().map(|s| s.triangles.len()).sum::<usize>();
                skins.insert(id.clone(), skin);
                solids
            });
            out.insert(id, made);
        }
    }
    Ok((out, skins))
}
/// How the pictures lie on a model's finest level.
fn skin(model: &Imported, edges: &[u32]) -> Skin {
    let (mut all, mut bare, mut pulled) = (0., 0., 0.);
    let mut dense: Vec<(f64, f64)> = vec![];
    for (k, piece) in model.model.pieces.iter().enumerate() {
        let Some(&edge) = piece.material.texture.and_then(|t| edges.get(t as usize)) else { continue };
        let (stream, list) = crate::mesh::piece(model, 0, k);
        let corner = |i: u32| &stream.vertices[i as usize];
        let none = list.iter().all(|&i| corner(i).uv == [0.; 2]);
        for t in list.as_chunks::<3>().0 {
            let at = t.map(|i| DVec3::from(corner(i).pos.map(f64::from)));
            let uv = t.map(|i| DVec2::from(corner(i).uv.map(f64::from)));
            let Some(g) = grain(at, uv, [f64::from(edge); 2]) else { continue };
            all += g.area;
            if none {
                bare += g.area;
            } else if g.span > 1. {
                // Many models take a whole face from one texel of a palette.
                dense.push((g.texels, g.area));
                pulled += if g.pulled > PULLED && g.span > 8. { g.area } else { 0. };
            }
        }
    }
    dense.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = dense.iter().map(|d| d.1).sum::<f64>() / 2.;
    let mut sum = 0.;
    let middle = dense.iter().find(|d| {
        sum += d.1;
        sum >= half
    });
    Skin { texels: middle.map(|d| d.0), bare: bare / f64::max(all, 1e-12), pulled: pulled / f64::max(all, 1e-12) }
}
/// How the pictures of each asset lie, and whether it has bones.
type SkinOf = (Option<Arc<Skin>>, bool);
type Skins = BTreeMap<String, SkinOf>;

/// How many triangles a visual has.
fn count(v: &Visual, models: &Models) -> usize {
    let own = match &v.asset {
        Some(id) => models.get(id).and_then(|m| m.as_ref().ok()).map_or(0, |m| m.iter().map(|s| s.triangles.len()).sum()),
        None if v.kind == "group" => 0,
        None => art::visual::primitive(v).ok().and_then(|m| crate::mesh::solids(&m).ok()).map_or(0, |m| m.iter().map(|s| s.triangles.len()).sum()),
    };
    own + v.parts.iter().map(|p| count(p, models)).sum::<usize>()
}
fn add(out: &mut Solid, v: &Visual, parent: DAffine3, models: &Models, form: Option<Form>) -> Result<(), String> {
    let form = v.form.or(form);
    if !v.visible || v.shadow_only || form == Some(Form::Broken) {
        return Ok(());
    }
    let three = |v: [f32; 3]| DVec3::from(v.map(f64::from));
    let own = DAffine3::from_scale_rotation_translation(three(v.scale), DQuat::from_array(v.rotation.map(f64::from)).normalize(), three(v.translation));
    let local = parent * own;
    let mut put = |solid: &Solid, mask: u32| {
        let mut solid = solid.clone();
        // Only the first 32 pieces of a model can be hidden.
        let shown: Vec<bool> = solid.surfaces.iter().map(|s| s.material.is_none_or(|k| k >= 32 || mask >> k & 1 == 1)).collect();
        if shown.contains(&false) {
            let owner = solid.owner.clone();
            solid.retain(|t, _| shown[owner[t] as usize]);
        }
        // Their names are of no more use, and there is one for every leaf.
        solid.surfaces = vec![Surface::new("skin", SurfaceKind::Free)];
        solid.owner.fill(0);
        solid.transform(local * DAffine3::from_scale(three(v.size)));
        out.append(&solid);
    };
    match &v.asset {
        Some(id) => {
            let solids = models.get(id).ok_or("the model is missing")?.as_ref().map_err(Clone::clone)?;
            solids.iter().for_each(|s| put(s, v.section_mask));
        }
        None if v.kind == "group" => {}
        None => crate::mesh::solids(&art::visual::primitive(v)?).map_err(|e| format!("{e:#}"))?.iter().for_each(|s| put(s, u32::MAX)),
    }
    v.parts.iter().try_for_each(|part| add(out, part, local, models, form))
}

/// Which entities were placed together: children with their parents, the
/// bodies of one model, and whatever joints hold.
fn groups(p: &Project) -> BTreeMap<&str, String> {
    fn top<'a>(p: &'a Project, mut e: &'a Entity) -> &'a str {
        while let Some(up) = e.parent.as_deref().and_then(|id| p.by_id(id)) {
            e = up;
        }
        &e.id
    }
    fn find(links: &BTreeMap<String, String>, id: &str) -> String {
        let mut id = id.to_owned();
        while let Some(up) = links.get(&id).filter(|up| **up != id) {
            id = up.clone();
        }
        id
    }
    let own = |e: &Entity| {
        let root = top(p, e);
        // `gate.left` belongs to `gate`.
        let stem = root.split('.').next().unwrap_or(root);
        stem.to_owned()
    };
    let named: BTreeMap<&str, String> = p.scene.entities.iter().map(|e| (e.id.as_str(), own(e))).collect();
    let mut links: BTreeMap<String, String> = BTreeMap::new();
    for j in past::joints(p) {
        let end = |k: &str| j[k].as_str().or_else(|| j[k]["body"].as_str()).and_then(|id| named.get(id));
        if let (Some(a), Some(b)) = (end("a"), end("b")) {
            let (a, b) = (find(&links, a), find(&links, b));
            if a != b {
                links.insert(a.clone().max(b.clone()), a.min(b));
            }
        }
    }
    named.into_iter().map(|(id, g)| (id, find(&links, &g))).collect()
}

/// The names of what was left out, shortened.
pub fn told(left: &[(String, String)]) -> Value {
    let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    left.iter().for_each(|(id, why)| by.entry(why).or_default().push(id));
    json!(by.iter().map(|(why, ids)| json!({"why":why,"count":ids.len(),"entities":ids.iter().take(6).collect::<Vec<_>>()})).collect::<Vec<_>>())
}
