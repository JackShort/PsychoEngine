//! Maps of its own for a level of detail. Its triangles need no longer end at
//! the seams and folds of the finest level's textures, and what is too fine
//! for them is in the maps: one sheet for all that the level can bake.
use super::{explain, mesh::Read, skin::{self, Skin}, stash::Stash};
use crate::kernel::{
    bake::{self, Ask, Kin, Map, Source},
    compare::{Counts, Report, Surface},
    keep::{Keep, Pack, Unpack},
    levels::{Level, Maps, Want, reduce},
    mesh::{Joint, Mesh, Piece as Part, Set, UvSet},
};
use anyhow::{Context, Result};
use art::visual::{Imported, Piece};
use pe_importers::model::pipeline::prep::levels::Sheet;
use glam::DAffine3;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The smallest and the largest sheet. Below the first a texture is always in
/// memory anyway.
const EDGES: [usize; 2] = [512, 2048];
/// Share of a sheet that charts usually fill.
const FILLED: f64 = 0.55;
/// Texels for each pixel at the size that a level is good to. With one alone,
/// the rims of small charts blur.
const DENSE: f64 = 1.8;

/// Whether a piece can have maps of its own at a level.
fn open(p: &Piece, middle: bool) -> bool {
    // Blend shapes keep the finest vertices on the middle levels.
    skin::bound(p).is_none() && !(middle && p.detail_morph.is_some())
}
/// Pieces of the asset, which are the materials of the set.
fn free(model: &Imported, middle: bool) -> BTreeSet<u32> {
    model.model.pieces.iter().zip(0..).filter(|(p, _)| open(p, middle)).map(|(_, k)| k).collect()
}

/// The levels as asked for. Those with maps of their own ignore the texture
/// coordinates and colours of all that they can bake.
///
/// Neither taking edges away nor measuring what that did reads a colour or an
/// image, so a build that only changes those finds its levels in the stash.
/// Each level has only the parts of its report that a build tells. With it
/// comes whether it was there already.
pub fn levels(model: &Imported, set: &Set, wants: &[Want], stash: &Stash) -> Result<(Vec<Level>, bool)> {
    let last = wants.len().saturating_sub(1);
    let mut from = Pack::default();
    write(&mut from, set);
    from.text(&serde_json::to_string(wants)?);
    for middle in [false, true] {
        from.list(&free(model, middle).into_iter().collect::<Vec<_>>());
    }
    if let Some(kept) = stash.get("levels", &from.0).and_then(|b| recall(&b, wants.len())) {
        return Ok((kept, true));
    }
    // Each kind of level is one chain, made from the finest.
    let kind = |i: usize| wants[i].baked().then(|| free(model, i < last));
    let mut out: Vec<Option<Level>> = wants.iter().map(|_| None).collect();
    let mut kinds: Vec<_> = (0..wants.len()).map(kind).collect();
    kinds.sort();
    kinds.dedup();
    for own in kinds {
        let mine: Vec<usize> = (0..wants.len()).filter(|&i| kind(i) == own).collect();
        let chosen: Vec<Want> = mine.iter().map(|&i| wants[i]).collect();
        let made = match &own {
            Some(own) => reduce(&bare(set, own), &chosen),
            None => reduce(set, &chosen),
        };
        for (i, mut level) in mine.into_iter().zip(made.map_err(explain)?) {
            level.set.materials.clone_from(&set.materials);
            out[i] = Some(level);
        }
    }
    let out: Vec<Level> = out.into_iter().collect::<Option<_>>().context("a level is missing")?;
    stash.put("levels", &from.0, remember(&out));
    Ok((out, false))
}
fn remember(levels: &[Level]) -> Vec<u8> {
    let mut p = Pack::default();
    for l in levels {
        write(&mut p, &l.set);
        l.from.iter().for_each(|f| _ = p.list(f));
        let r = &l.report;
        p.list(&[r.surface.hausdorff, r.outline.gap]).text(&r.verdict);
        for n in [r.good_to as usize, r.low.triangles, r.low.vertices, r.low.bytes, usize::from(l.least)] {
            p.count(n);
        }
    }
    p.0
}
fn recall(bytes: &[u8], count: usize) -> Option<Vec<Level>> {
    let mut u = Unpack(bytes);
    let mut one = || {
        let set = read(&mut u)?;
        let from = set.pieces.iter().map(|_| u.list()).collect::<Option<_>>()?;
        let far: [f64; 2] = u.list()?.try_into().ok()?;
        let mut report = Report { verdict: u.text()?, surface: Surface { hausdorff: far[0], ..Surface::default() }, ..Report::default() };
        report.outline.gap = far[1];
        report.good_to = u.count()? as u32;
        report.low = Counts { triangles: u.count()?, vertices: u.count()?, bytes: u.count()?, ..Counts::default() };
        Some(Level { set, from, report, least: u.count()? == 1 })
    };
    (0..count).map(|_| one()).collect()
}
/// All that a set has.
fn write(p: &mut Pack, set: &Set) {
    p.count(set.pieces.len()).count(set.materials.len()).count(set.joints.len());
    for Part { name, place, mesh } in &set.pieces {
        let Mesh { positions, normals, tangents, uvs, colors, joints, weights, triangles, materials } = mesh;
        p.text(name).list(&place.to_cols_array()).list(positions).list(normals).list(tangents);
        p.list(colors).list(joints).list(weights).list(triangles).list(materials).count(uvs.len());
        uvs.iter().for_each(|u| _ = p.text(&u.name).list(&u.at));
    }
    set.materials.iter().for_each(|m| _ = p.text(m));
    for Joint { name, parent, head } in &set.joints {
        p.text(name).count(parent.map_or(0, |i| i + 1)).list(&head.to_array());
    }
}
fn read(u: &mut Unpack) -> Option<Set> {
    let [pieces, materials, joints] = [u.count()?, u.count()?, u.count()?];
    let mut out = Set::default();
    for _ in 0..pieces {
        let (name, place) = (u.text()?, DAffine3::from_cols_array(&u.list()?.try_into().ok()?));
        let mut mesh = Mesh { positions: u.list()?, normals: u.list()?, tangents: u.list()?, ..Mesh::default() };
        (mesh.colors, mesh.joints, mesh.weights, mesh.triangles, mesh.materials) = (u.list()?, u.list()?, u.list()?, u.list()?, u.list()?);
        for _ in 0..u.count()? {
            mesh.uvs.push(UvSet { name: u.text()?, at: u.list()? });
        }
        out.pieces.push(Part { name, place, mesh });
    }
    for _ in 0..materials {
        out.materials.push(u.text()?);
    }
    for _ in 0..joints {
        let (name, parent) = (u.text()?, u.count()?.checked_sub(1));
        out.joints.push(Joint { name, parent, head: u.list::<f64>()?.try_into().ok().map(glam::DVec3::from_array)? });
    }
    Some(out)
}
/// Without what the maps will hold. Borders between materials stay, as a small
/// part of another colour is usually a shape of its own: without them, number
/// plates and lamps lose their outline before anything else.
fn bare(set: &Set, own: &BTreeSet<u32>) -> Set {
    let mut out = set.clone();
    for p in &mut out.pieces {
        if p.mesh.materials.iter().all(|m| own.contains(m)) {
            p.mesh.uvs.clear();
            p.mesh.tangents.clear();
            p.mesh.colors.clear();
        }
    }
    out
}

pub struct Worn {
    pub sheet: Sheet,
    /// The pieces of the asset that wear it.
    pub pieces: BTreeSet<u32>,
    pub about: Value,
}
/// Bake what the finest level shows onto a level, which gets coordinates of
/// its own. None if it has nothing that can be baked.
pub fn wear(model: &Imported, high: &Read, theme: &Skin, level: &mut Level, want: &Want, middle: bool) -> Result<Option<Worn>> {
    let own = free(model, middle);
    let low = level.set.whole();
    let shown: Vec<usize> = (0..low.triangles.len()).filter(|&t| own.contains(&low.material(t))).collect();
    if shown.is_empty() {
        return Ok(None);
    }
    // One at the size that the level is good to.
    let pixel = low.bounds().map_or(1., |b| b.size().length()) / f64::from(level.report.good_to.max(1));
    let edge = match want.maps {
        Some(Maps::Texels(n)) => n,
        _ => {
            let area: f64 = shown.iter().map(|&t| low.cross(t).length() / 2.).sum();
            (((area / FILLED).sqrt() / pixel * DENSE) as usize).next_power_of_two().clamp(EDGES[0], EDGES[1])
        }
    };
    let old = bake::unfold(&mut level.set, &|m| own.contains(&m), edge).map_err(explain)?;
    for (from, old) in level.from.iter_mut().zip(old) {
        *from = old.iter().map(|&v| from[v as usize]).collect();
    }
    let (low, whole) = (level.set.whole(), high.set.whole());
    let pieces = &model.model.pieces;
    let same = |a: u32, b: u32| {
        let (p, q) = (&pieces[a as usize], &pieces[b as usize]);
        // What moves apart, or shines in a way that no map says, stays apart.
        own.contains(&b) && (p.node, p.skin) == (q.node, q.skin) && p.material.shading == q.material.shading
    };
    let kin: &Kin = &same;
    let bright = theme.bright(own.iter().copied());
    let paint = theme.paint(&whole, bright);
    let mut maps = vec![Map::Normal, Map::Albedo, Map::Roughness, Map::Metallic, Map::Occlusion];
    if bright > 0. {
        maps.push(Map::Emission);
    }
    // A texel of a small sheet covers more of the detail.
    let fine = if edge <= 512 { 4 } else { 2 };
    let ask = Ask { size: edge, maps, slots: own.iter().copied().collect(), fine, layers: pixel as f32, ..Ask::default() };
    let baked = bake::bake(&low, &[Source { mesh: &whole, paint: Some(&paint), kin: Some(kin) }], &ask).map_err(explain)?;
    let sheet = skin::sheet(&baked, edge, bright);
    let r = &baked.report;
    let share = |x: f32| (f64::from(x) * 1e4).round() / 1e4;
    let about = json!({"texels":edge,"texel":(f64::from(r.texel) * 1e5).round() / 1e5,"filled":share(r.filled),"missed":share(r.missed),"back":share(r.back)});
    Ok(Some(Worn { sheet, pieces: own, about }))
}
