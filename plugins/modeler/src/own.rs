//! Maps of its own for a level of detail. Its triangles need no longer end at
//! the seams and folds of the finest level's textures, and what is too fine
//! for them is in the maps: one sheet for all that the level can bake.
use super::{explain, mesh::Read, skin::{self, Behind, Skin}, stash::Stash};
use crate::kernel::{
    bake::{self, Ask, Kin, Map, Source},
    compare::{Counts, High, Report, Surface},
    keep::{Keep, Pack, Unpack},
    glb,
    levels::{Cover, Level, Maps, Want, Wrapped, check, reduce},
    mesh::{Joint, Mesh, Piece as Part, Set, UvSet},
};
use anyhow::{Context, Result};
use art::visual::{Imported, Piece};
use pe_importers::model::pipeline::prep::levels::Sheet;
use glam::DAffine3;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The smallest and the largest sheet. Below the first a texture is always in
/// memory anyway.
const EDGES: [usize; 2] = [512, 2048];
/// Share of a sheet that charts usually fill.
const FILLED: f64 = 0.55;
/// A level that is good to fewer pixels than this hardly ever shows.
pub const TORN: u32 = 60;
/// Of layers within so many pixels the outermost shows. A little more than the
/// pixel up to which a hidden place may lie bare, see `compare`.
const LAYERS: f32 = 1.25;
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

/// What a shell may stand for, body by body. `moves` names the nodes that turn
/// or slide on their own; those that a clip or a skeleton moves are known.
pub fn cover(model: &Imported, set: &Set, moves: &BTreeSet<String>, middle: bool) -> Cover {
    #[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
    enum Body {
        Still,
        Node(usize),
        Skin(usize),
    }
    let (rig, pieces) = (&model.model.rig, &model.model.pieces);
    let mut driven: Vec<bool> = rig.nodes.iter().map(|n| moves.contains(&n.name)).collect();
    for n in rig.clips.iter().flat_map(|c| &c.channels).map(|c| c.node).chain(rig.skins.iter().flat_map(|s| s.joints.iter().copied())) {
        if let Some(d) = driven.get_mut(n) {
            *d = true;
        }
    }
    // Skins with the same joints are one.
    let one = |s: usize| (0..s).find(|&o| rig.skins[o].joints == rig.skins[s].joints).unwrap_or(s);
    let glass = panes(set, pieces, middle);
    let shown = |k: usize| open(&pieces[k], middle) || glass[k];
    let skins: BTreeSet<usize> = pieces.iter().filter(|p| open(p, middle)).filter_map(|p| p.skin).map(one).collect();
    let mut out = Cover { body: vec![None; pieces.len()], fill: vec![false; pieces.len()], glass: glass.clone(), hangs: vec![None; pieces.len()], ..Cover::default() };
    let mut areas: Vec<f64> = vec![0.; pieces.len()];
    for p in &set.pieces {
        let mesh = p.mesh.moved(&p.place);
        (0..mesh.triangles.len()).for_each(|t| areas[mesh.material(t) as usize] += mesh.cross(t).length());
    }
    let mut bodies: BTreeMap<Body, Vec<usize>> = BTreeMap::new();
    for (k, p) in pieces.iter().enumerate().filter(|(k, _)| shown(*k) && areas[*k] > 0.) {
        let body = match p.skin {
            Some(s) => Body::Skin(one(s)),
            None => {
                let mut at = p.node;
                while let Some(n) = at.filter(|&n| !driven.get(n).copied().unwrap_or(true)) {
                    at = rig.nodes[n].parent;
                }
                let skin = at.and_then(|n| skins.iter().copied().find(|&s| rig.skins[s].joints.contains(&n)));
                out.hangs[k] = skin.and(at).map(|n| n as u16);
                skin.map(Body::Skin).or(at.map(Body::Node)).unwrap_or(Body::Still)
            }
        };
        bodies.entry(body).or_default().push(k);
        out.fill[k] = p.material_name.as_deref().is_some_and(glb::is_coat);
    }
    for list in bodies.into_values() {
        // The way to shine that covers most, and of its pieces the largest.
        let own = |k: usize| pieces[k].skin.is_some() || out.hangs[k].is_none();
        let shape = |k: usize| pieces[k].detail_morph.is_some() || pieces[k].morph.is_some();
        let kin = |k: usize| list.iter().filter(|&&o| pieces[o].material.shading == pieces[k].material.shading).map(|&o| areas[o]).sum::<f64>();
        let best = list.iter().copied().filter(|&k| own(k) && !out.fill[k] && !glass[k]).max_by(|&a, &b| (!shape(a)).cmp(&!shape(b)).then(kin(a).total_cmp(&kin(b))).then(areas[a].total_cmp(&areas[b])).then(b.cmp(&a)));
        // A coat without a body stays what it is.
        let Some(best) = best else { continue };
        list.iter().for_each(|&k| out.body[k] = Some(out.wears.len() as u32));
        out.wears.push(best as u32);
    }
    out
}

/// Which pieces are glass that a map can stand for. A pane with a room behind
/// it is, and one that stands alone is not: most of what one sees through it
/// from outside must be something.
fn panes(set: &Set, pieces: &[Piece], middle: bool) -> Vec<bool> {
    const BACKED: f64 = 0.7;
    let glass = |k: u32| pieces.get(k as usize).is_some_and(|p| skin::clear(p) && !(middle && p.detail_morph.is_some()));
    if !(0..pieces.len() as u32).any(glass) {
        return vec![false; pieces.len()];
    }
    let whole = set.whole();
    let behind = Behind::new(&whole, |k| pieces.get(k as usize).is_some_and(|p| open(p, false)));
    let mut areas = vec![[0f64; 2]; pieces.len()];
    for t in (0..whole.triangles.len()).filter(|&t| glass(whole.material(t))) {
        if let Some(backed) = behind.backs(&whole, t) {
            let (own, area) = (&mut areas[whole.material(t) as usize], whole.cross(t).length());
            *own = [own[0] + area, own[1] + area * f64::from(backed)];
        }
    }
    areas.into_iter().map(|[all, backed]| all > 0. && backed >= BACKED * all).collect()
}

/// The levels as asked for. Those with maps of their own ignore the texture
/// coordinates and colours of all that they can bake.
///
/// Each has only the parts of its report that a build tells. With them comes
/// whether they were there already.
pub fn levels(model: &Imported, set: &Set, wants: &[Want], covers: &[Cover; 2], stash: &Stash) -> Result<(Vec<Level>, bool)> {
    check(set, wants).map_err(explain)?;
    let mut out: Vec<Option<Level>> = wants.iter().map(|_| None).collect();
    let mut kept = true;
    // A colour of a vertex decides where a level without maps may lose it. The
    // others find theirs in the maps, and stay as they are when it changes.
    for baked in [false, true] {
        let mine: Vec<usize> = (0..wants.len()).filter(|&i| wants[i].baked() == baked).collect();
        if mine.is_empty() {
            continue;
        }
        let middle: Vec<bool> = mine.iter().map(|i| i + 1 < wants.len()).collect();
        let chosen: Vec<Want> = mine.iter().map(|&i| wants[i]).collect();
        let (made, known) = if baked { chain(model, &plain_white(set, &free(model, true)), &chosen, &middle, covers, stash)? } else { chain(model, set, &chosen, &middle, covers, stash)? };
        kept &= known;
        mine.into_iter().zip(made).for_each(|(i, l)| out[i] = Some(l));
    }
    Ok((out.into_iter().collect::<Option<_>>().context("a level is missing")?, kept))
}
/// Without the colours of the vertices that only these materials have.
fn plain_white(set: &Set, own: &BTreeSet<u32>) -> Set {
    let mut out = set.clone();
    for mesh in out.pieces.iter_mut().map(|p| &mut p.mesh).filter(|m| !m.colors.is_empty()) {
        let mut others = vec![false; mesh.colors.len()];
        for t in (0..mesh.triangles.len()).filter(|&t| !own.contains(&mesh.material(t))) {
            mesh.triangles[t].iter().for_each(|&v| others[v as usize] = true);
        }
        mesh.colors.iter_mut().zip(others).filter(|c| !c.1).for_each(|c| *c.0 = [1.; 4]);
    }
    out
}
/// Neither taking edges away nor measuring what that did reads an image, so a
/// build that only changes those finds its levels in the stash. `middle` says
/// which of them are not the last one of the model.
fn chain(model: &Imported, set: &Set, wants: &[Want], middle: &[bool], covers: &[Cover; 2], stash: &Stash) -> Result<(Vec<Level>, bool)> {
    let mut from = Pack::default();
    write(&mut from, set);
    from.text(&serde_json::to_string(wants)?).text(&format!("{middle:?}"));
    for middle in [false, true] {
        from.list(&free(model, middle).into_iter().collect::<Vec<_>>());
    }
    from.text(&format!("{covers:?}"));
    if let Some(kept) = stash.get("levels", &from.0).and_then(|b| recall(&b, wants.len())) {
        return Ok((kept, true));
    }
    // Each kind of level is one chain, made from the finest.
    let alone = |i: usize| wants[i].shell == Some(true) && !covers[usize::from(middle[i])].wears.is_empty();
    let kind = |i: usize| wants[i].baked().then(|| free(model, middle[i]));
    let mut out: Vec<Option<Level>> = wants.iter().map(|_| None).collect();
    let mut kinds: Vec<_> = (0..wants.len()).filter(|&i| !alone(i)).map(kind).collect();
    kinds.sort();
    kinds.dedup();
    for own in kinds {
        let mine: Vec<usize> = (0..wants.len()).filter(|&i| !alone(i) && kind(i) == own).collect();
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
    let whole = set.whole();
    let high = High::new(set, &whole).map_err(explain)?;
    let mut wrapped: Option<(&Cover, Wrapped)> = None;
    // From afar a coat goes, and then a shell around it is no better.
    let coated = set.materials.iter().any(|m| glb::is_coat(m));
    for (i, (want, slot)) in wants.iter().zip(&mut out).enumerate() {
        let cover = &covers[usize::from(middle[i])];
        // A level that wears the textures of the model needs no memory for its
        // own, so it is only given up where it is hardly good for anything.
        let torn = |l: &Level| want.maps.is_none() && !coated && l.report.good_to < TORN;
        let try_it = match want.shell {
            Some(yes) => yes,
            None => slot.as_ref().is_some_and(|l| want.baked() || torn(l)),
        };
        if !try_it || cover.wears.is_empty() {
            continue;
        }
        let Some(most) = want.triangles.or(slot.as_ref().map(|l| l.report.low.triangles)) else { continue };
        // They get coarser from level to level, so one surface does for all.
        if wrapped.as_ref().is_none_or(|(of, _)| *of != cover) {
            wrapped = Wrapped::new(set, cover, most).map(|w| (cover, w));
        }
        let Some((_, wrapped)) = &mut wrapped else { continue };
        let mut made = wrapped.level(&high, most).map_err(explain)?;
        let fits = want.error.is_none_or(|e| made.report.surface.hausdorff <= e);
        match slot {
            Some(old) if want.shell.is_none() && !(fits && made.report.good_to > old.report.good_to) => old.other = Some(made.report.good_to),
            _ => {
                made.other = slot.as_ref().map(|l| l.report.good_to);
                *slot = Some(made);
            }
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
        for n in [r.good_to as usize, r.low.triangles, r.low.vertices, r.low.bytes, usize::from(l.least), usize::from(l.shell), l.other.map_or(0, |n| n as usize + 1)] {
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
        Some(Level { set, from, report, least: u.count()? == 1, shell: u.count()? == 1, other: u.count()?.checked_sub(1).map(|n| n as u32) })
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
pub fn wear(model: &Imported, high: &Read, theme: &Skin, level: &mut Level, want: &Want, cover: &Cover, middle: bool) -> Result<Option<Worn>> {
    let own = if level.shell { cover.wears.iter().copied().collect() } else { free(model, middle) };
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
        if level.shell {
            return cover.body[a as usize] == cover.body[b as usize];
        }
        let (p, q) = (&pieces[a as usize], &pieces[b as usize]);
        // What moves apart, or shines in a way that no map says, stays apart.
        own.contains(&b) && (p.node, p.skin) == (q.node, q.skin) && p.material.shading == q.material.shading
    };
    let kin: &Kin = &same;
    // A shell shows all that it stands for.
    let shows: BTreeSet<u32> = if level.shell { (0..).zip(&cover.body).filter(|(_, b)| b.is_some()).map(|(k, _)| k).collect() } else { own.clone() };
    let bright = theme.bright(shows.into_iter());
    // Only a shell stands for glass.
    let behind = Behind::new(&whole, |k| level.shell && cover.glass.contains(&true) && !cover.glass[k as usize] && open(&pieces[k as usize], false));
    let paint = theme.glazed(&whole, bright, &behind);
    let mut maps = vec![Map::Normal, Map::Albedo, Map::Roughness, Map::Metallic, Map::Occlusion];
    if bright > 0. {
        maps.push(Map::Emission);
    }
    // A texel of a small sheet covers more of the detail.
    let fine = if edge <= 512 { 4 } else { 2 };
    // How far the level lies from what it stands for is known. The nearest
    // detail that faces its way may be a wall in the inside, far away.
    let near = Some((level.report.surface.hausdorff * 1.25).max(pixel) as f32);
    let ask = Ask { size: edge, maps, slots: own.iter().copied().collect(), fine, layers: LAYERS * pixel as f32, extrude: near, reach: near, ..Ask::default() };
    let baked = bake::bake(&low, &[Source { mesh: &whole, paint: Some(&paint), kin: Some(kin) }], &ask).map_err(explain)?;
    let sheet = skin::sheet(&baked, edge, bright);
    let r = &baked.report;
    let share = |x: f32| (f64::from(x) * 1e4).round() / 1e4;
    let about = json!({"texels":edge,"texel":(f64::from(r.texel) * 1e5).round() / 1e5,"filled":share(r.filled),"missed":share(r.missed),"back":share(r.back)});
    Ok(Some(Worn { sheet, pieces: own, about }))
}
