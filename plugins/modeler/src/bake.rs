//! `model.bake`: what detailed models show, on the surface of a cheap one.
//!
//! The answer is an ordinary model with an ordinary material. It keeps the
//! rig, clips and parts of the cheap one, and nothing in it needs the baker.
use super::{explain, game, levels::{self, metres}, mesh::{self, Read}, raw, record::FIELD, sides::{self, Side}, skin::{self, Skin}};
use crate::kernel::{
    bake::{self, Ask, Baked, Kin, Map, Report, Source},
    compare::{self, compare as measure},
    mesh::Mesh,
};
use anyhow::{Context, Result, ensure};
use art::visual::{Finish, Imported};
use engine::{
    assets,
    error::{self, Args, fault},
    evidence, project,
    store::{Db, Session},
};
use pe_importers::model::pipeline::prep::{self, levels::Level};
use serde_json::{Map as Object, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::{Asset, Project};

/// The maps that a material holds.
const WORN: [Map; 7] = [Map::Normal, Map::Albedo, Map::Roughness, Map::Metallic, Map::Emission, Map::Occlusion, Map::Ao];
/// Where the settings of an asset say what was baked.
const BAKED: &str = "bake";
const SIZES: [u32; 4] = [512, 1024, 2048, 4096];

pub fn bake(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let real = game::wanted(a)?.is_some();
    let mut out = levels::lean(&mut db.edit(s, "model.bake", a, |p| apply(db, s, p, a, !real))?);
    let drawn = a["views"].as_array().is_none_or(|v| !v.is_empty());
    if real && drawn && !a.flag("dryRun") && !a.flag("stage") {
        // Drawn from what was saved, once the project is free again.
        let high = a["high"].as_array().filter(|l| l.len() == 1).map_or(&a["high"], |l| &l[0]);
        let mut ask = json!({"high":high,"low":a["id"],"look":a["look"],"views":out["views"].take()});
        if let Some(v) = out.opt("revision") {
            ask["revision"] = json!(v);
        }
        for key in ["trace", "background"].into_iter().filter(|k| a.get(*k).is_some()) {
            ask[key] = a[key].clone();
        }
        if let Some(key) = a.opt("requestKey") {
            ask["requestKey"] = json!(format!("{key}/look"));
        }
        // The model is saved by now, so a picture that fails is no error.
        let name = a["look"].as_str().unwrap_or("game").to_owned();
        let shown = levels::compare(db, s, &ask).unwrap_or_else(|e| json!({name.as_str():game::missing(&e, "The model is saved. Its pictures could not be drawn.")}));
        for key in ["look", &name, "differences", "heat", "previews", "thumbnails", "job"] {
            if let Some(v) = shown.get(key) {
                out[key] = v.clone();
            }
        }
    }
    if let Some(o) = out.as_object_mut() {
        o.remove("views");
    }
    Ok(out)
}

/// Names of maps from a request.
fn maps(a: &Value, key: &str, known: &[Map]) -> Result<Option<Vec<Map>>> {
    let Some(v) = a.get(key) else { return Ok(None) };
    let names: Vec<&str> = known.iter().map(|m| m.name()).collect();
    let one = |v: &Value| match known.iter().find(|m| Some(m.name()) == v.as_str()) {
        Some(m) => Ok(*m),
        None => fault("unknown_map", &format!("{key} does not have {v}."), json!({"known":names,"fix":format!("{key}: [\"{}\"]", names[0])})),
    };
    v.as_array().with_context(|| format!("{key} is a list such as [\"{}\"]", names[0]))?.iter().map(one).collect::<Result<_>>().map(Some)
}
fn number(a: &Value, key: &str) -> Result<Option<f32>> {
    a.get(key).map(|v| v.as_f64().filter(|x| (0. ..1e4).contains(x)).map(|x| x as f32).with_context(|| format!("{key} is a distance in metres, such as 0.02"))).transpose()
}

/// The cheap model as an asset of one level.
struct Low {
    asset: Asset,
    bytes: Vec<u8>,
    model: Imported,
    read: Read,
}
fn low(db: &Db, s: &Session, p: &Project, a: &Value) -> Result<Low> {
    let v = a.get("low").context("low is the cheap model that gets the maps")?;
    let (mut asset, bytes, level) = if v.get("mesh").is_some() || v.get("pieces").is_some() {
        let made = raw::make(p, s, v, a.text("id")?)?;
        (made.asset, made.bytes, 0)
    } else {
        let side = levels::side(db, s, a, "low", v)?;
        let stored = side.stored.context("low is a model of the project")?;
        (stored.asset, stored.bytes, stored.level)
    };
    let bytes = prep::levels::only(&asset, &bytes, level)?;
    if let Some(o) = asset.settings.as_object_mut() {
        [FIELD, levels::LEVELS, BAKED, "sourceDigest", "report"].iter().for_each(|k| drop(o.remove(*k)));
    }
    let model = prep::imported(&asset, &bytes)?;
    let read = mesh::read(&model, 0)?;
    Ok(Low { asset, bytes, model, read })
}

/// The names of the parts that each piece of a model hangs on.
fn parts(model: &Imported) -> Vec<Option<&str>> {
    let nodes = &model.model.rig.nodes;
    model.model.pieces.iter().map(|p| p.node.filter(|_| p.skin.is_none()).and_then(|n| nodes.get(n)).map(|n| n.name.as_str()).filter(|n| !n.is_empty())).collect()
}
/// A detailed model.
struct High {
    side: Side,
    whole: Mesh,
    skin: Skin,
    /// The part of each material number, where the model has parts.
    parts: Vec<Option<String>>,
}
fn high(side: Side) -> Result<High> {
    let whole = side.set.whole();
    let (skin, parts) = match &side.stored {
        Some(st) => {
            let model = prep::imported(&st.asset, &st.bytes)?;
            (Skin::read(&st.asset, &st.bytes, &model, st.level)?, parts(&model).into_iter().map(|n| n.map(str::to_owned)).collect())
        }
        None => (Skin::plain(), vec![]),
    };
    Ok(High { side, whole, skin, parts })
}

/// The pieces of the cheap model that get maps, by the names of their
/// materials, and why the others do not.
fn chosen(model: &Imported, slots: Option<&Value>) -> Result<(BTreeSet<u32>, Vec<String>)> {
    let pieces = &model.model.pieces;
    let name = |k: usize| pieces[k].material_name.clone().unwrap_or_else(|| "default".into());
    let known: BTreeSet<String> = (0..pieces.len()).map(name).collect();
    let asked: Option<Vec<String>> = slots.map(|v| serde_json::from_value(v.clone())).transpose().context("slots is a list of material names")?;
    if let Some(odd) = asked.iter().flatten().find(|n| !known.contains(*n)) {
        return fault("unknown_material", &format!("The cheap model has no material `{odd}`."), json!({"known":known,"fix":"Name materials of the cheap model, or leave slots out for all."}));
    }
    let (mut own, mut told) = (BTreeSet::new(), BTreeSet::new());
    for (k, p) in pieces.iter().enumerate().filter(|(k, _)| asked.as_ref().is_none_or(|l| l.contains(&name(*k)))) {
        match skin::bound(p) {
            None => drop(own.insert(k as u32)),
            Some(why) if asked.is_some() => return fault("cannot_bake", &format!("`{}` cannot have baked maps: {why}.", name(k)), json!({"fix":"Leave it out of slots."})),
            Some(why) => drop(told.insert(format!("`{}` keeps its maps: {why}.", name(k)))),
        }
    }
    if own.is_empty() {
        return fault("cannot_bake", "No material of the cheap model can have baked maps.", json!({"materials":told,"fix":"Give it a plain opaque material."}));
    }
    Ok((own, told.into_iter().collect()))
}

/// Which pieces share a sheet, and whether they lie anew.
fn layout(low: &Low, own: &BTreeSet<u32>, asked: Option<&str>) -> Result<(bool, Vec<BTreeSet<u32>>)> {
    let whole = low.read.set.whole();
    let slots = |g: &BTreeSet<u32>| g.iter().copied().collect::<Vec<_>>();
    // Nothing leaves the image, lies over another place or wastes most of it.
    let good = |g: &BTreeSet<u32>| bake::room(&whole, None, &slots(g), 256).is_ok_and(|r| r.outside == 0. && r.shared < 0.02 && r.filled > 0.1);
    let mut groups: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for &k in own {
        groups.entry(low.model.model.pieces[k as usize].material_name.as_deref().unwrap_or("")).or_default().insert(k);
    }
    let groups: Vec<_> = groups.into_values().collect();
    let all = || vec![own.clone()];
    Ok(match asked {
        Some("new") => (true, all()),
        None | Some("keep") if good(own) => (false, all()),
        None if groups.len() <= 4 && groups.iter().all(good) => (false, groups),
        None => (true, all()),
        Some("keep") => {
            if whole.uvs.is_empty() {
                return fault("bake_uvs", "The cheap model has no texture coordinates to keep.", json!({"fix":"uv: \"new\", or leave uv out"}));
            }
            (false, groups)
        }
        Some(other) => return fault("bake_uvs", &format!("uv does not take \"{other}\"."), json!({"known":["new", "keep"],"fix":"uv: \"new\" lays the cheap model out again, uv: \"keep\" uses what it has. A set of a mesh in lists is low: {mesh, uv: \"name\"}."})),
    })
}

fn apply(db: &Db, s: &Session, p: &mut Project, a: &Value, draw: bool) -> Result<Value> {
    let id = error::id(a.text("id")?)?;
    if p.assets.get(id).is_some_and(|old| old.settings.get(FIELD).is_some()) {
        return fault("recipe_model", &format!("`{id}` is built from a recipe, which this would replace."), json!({"fix":"Choose another id."}));
    }
    let given = a.get("high").context("high is the detailed model, or a list of them")?;
    let list = given.as_array().cloned().unwrap_or_else(|| vec![given.clone()]);
    ensure!((1..=8).contains(&list.len()), "high names from 1 to 8 models");
    let highs = list.iter().map(|v| high(levels::side(db, s, a, "high", v)?)).collect::<Result<Vec<_>>>()?;
    let low = low(db, s, p, a)?;
    let triangles = low.read.set.triangles();
    let edge = a.int("size", 1024)?;
    if !SIZES.contains(&edge) {
        return fault("bake_size", &format!("A sheet of {edge} texels along a side cannot be made."), json!({"known":SIZES,"fix":"size: 1024"}));
    }
    let edge = edge as usize;
    let corners = match a.opt("to") {
        None | Some("maps") => false,
        Some("vertices") => true,
        Some(other) => return fault("bake_target", &format!("to does not take \"{other}\"."), json!({"known":["maps", "vertices"],"fix":"to: \"vertices\" colours the corners of the mesh instead of a texture."})),
    };
    let (own, mut notices) = chosen(&low.model, a.get("slots"))?;
    let ask = Ask {
        size: edge,
        extrude: number(a, "extrude")?,
        reach: number(a, "reach")?,
        rays: a.int("rays", 64)?.clamp(8, 1024) as u32,
        far: number(a, "far")?,
        fine: if edge <= 512 { 4 } else { 2 },
        ..Ask::default()
    };
    let bright = highs.iter().map(|h| h.skin.bright(0..h.parts.len() as u32)).fold(0., f32::max);
    // Colours come from the detailed side if it has any.
    let bare = highs.iter().all(|h| h.skin.is_plain() && h.whole.colors.is_empty());
    let wanted = maps(a, "maps", &WORN)?.unwrap_or_else(|| {
        if corners { return vec![if bare { Map::Ao } else { Map::Albedo }]; }
        WORN[..if bare { 1 } else { 6 }].to_vec()
    });
    let files = maps(a, "files", &Map::ALL.map(|m| m.1))?.unwrap_or_default();

    // A part with a name of its own only takes from the part of that name.
    let theirs: BTreeSet<&str> = highs.iter().flat_map(|h| h.parts.iter().flatten()).map(String::as_str).collect();
    let mine = parts(&low.model);
    let names: BTreeSet<&str> = own.iter().filter_map(|&k| mine[k as usize]).collect();
    let apart = theirs.len() > 1 && own.iter().all(|&k| mine[k as usize].is_some_and(|n| theirs.contains(n))) && a.get("match") != Some(&json!(false));
    let kin: Vec<_> = highs.iter().map(|h| {
        let mine = &mine;
        move |k: u32, m: u32| mine[k as usize] == h.parts.get(m as usize).and_then(Option::as_deref)
    }).collect();
    let paints: Vec<_> = highs.iter().map(|h| h.skin.paint(&h.whole, bright)).collect();
    let sources: Vec<Source> = highs.iter().zip(&paints).zip(&kin).map(|((h, paint), kin)| Source { mesh: &h.whole, paint: Some(paint), kin: apart.then_some(kin as &Kin) }).collect();

    let before = low.read.set.whole();
    let theme = Skin::read(&low.asset, &low.bytes, &low.model, 0)?;
    let mut set = low.read.set.clone();
    let mut from: Vec<Vec<u32>> = set.pieces.iter().map(|p| (0..p.mesh.positions.len() as u32).collect()).collect();
    let mut sheets = vec![];
    let mut wears: BTreeMap<u32, Option<usize>> = BTreeMap::new();
    let mut plain = None;
    let mut reports: Vec<Report> = vec![];
    let mut kept: Object<String, Value> = Object::new();
    let mut fresh = false;
    if corners {
        if let Some(m) = wanted.iter().chain(&files).find(|m| ![Map::Albedo, Map::Ao].contains(m)) {
            return fault("bake_target", &format!("Vertices hold colours only, not {}.", m.name()), json!({"fix":"maps: [\"albedo\"], [\"ao\"] or both, or leave `to` out for textures"}));
        }
        let (finish, report) = colours(&mut set, &sources, &ask, &wanted, &own)?;
        (plain, reports) = (finish, vec![report]);
        wears.extend(own.iter().map(|&k| (k, None)));
    } else {
        let (new, groups) = layout(&low, &own, a.opt("uv"))?;
        fresh = new;
        if new {
            from = bake::unfold(&mut set, &|m| own.contains(&m), edge).map_err(explain)?;
        } else {
            bake::frames(&mut set, &|m| own.contains(&m)).map_err(explain)?;
        }
        let whole = set.whole();
        for (i, group) in groups.iter().enumerate() {
            let slots: Vec<u32> = group.iter().copied().collect();
            let every: Vec<Map> = wanted.iter().chain(&files).copied().filter(|m| *m != Map::Emission || bright > 0.).collect();
            let mut baked = bake::bake(&whole, &sources, &Ask { maps: every, slots: slots.clone(), ..ask.clone() }).map_err(explain)?;
            let mut light = if wanted.contains(&Map::Emission) { bright } else { 0. };
            // What was not asked for stays as the cheap model has it.
            let missing: Vec<Map> = WORN[..6].iter().copied().filter(|m| !wanted.contains(m)).collect();
            if missing.iter().any(|m| *m != Map::Normal) {
                let own_light = theme.bright(slots.iter().copied());
                if missing.contains(&Map::Emission) {
                    light = own_light;
                }
                let paint = theme.paint(&before, own_light);
                let same = |a: u32, b: u32| a == b;
                let Baked { maps, .. } = bake::bake(&whole, &[Source { mesh: &before, paint: Some(&paint), kin: Some(&same) }], &Ask { maps: missing, slots, extrude: None, reach: None, ..ask.clone() }).map_err(explain)?;
                for (m, picture) in maps {
                    baked.maps.entry(m).or_insert(picture);
                }
            }
            for m in &files {
                let Some(picture) = baked.maps.get(m) else { continue };
                let png = picture.png();
                let item = evidence::retain(db, &s.head, "image/png", &png, json!({"model":id,"map":m.name(),"range":picture.range}))?;
                let file = project::local(&db.root, &format!(".engine/previews/{}.png", item.text("id")?))?;
                project::atomic(&file, &png)?;
                let mut row = json!({"file":file,"artifact":item["id"]});
                if let Some(range) = picture.range {
                    row["range"] = json!(range);
                }
                kept.insert(if groups.len() > 1 { format!("{}_{}", m.name(), i + 1) } else { m.name().into() }, row);
            }
            // An unasked map that only a file wants must not get into the
            // material.
            baked.maps.retain(|m, _| wanted.contains(m) || WORN[..6].contains(m));
            sheets.push(skin::sheet(&baked, edge, light));
            wears.extend(group.iter().map(|&k| (k, Some(i))));
            reports.push(baked.report);
        }
    }
    drop(sources);
    drop((paints, kin));
    let mut pieces = mesh::write(&low.model, &low.read, &set, &from, &wears, &[]);
    if corners {
        for &k in &own {
            if let Some(piece) = &mut pieces[k as usize] {
                piece.finish = plain.clone();
            }
        }
    }
    let bytes = prep::levels::worn(&low.asset, &low.bytes, &Level { below: 0., pieces, sheets })?;
    let limit = p.budgets().assets.max_file_bytes;
    ensure!(bytes.len() as u64 <= limit, "with these maps the model takes {} bytes. This project allows {limit} for one. Lower size", bytes.len());

    let digest = world::digest(&bytes);
    let old = p.assets.get(id);
    let mut asset = Asset { digest: digest.clone(), format: "model".into(), source: assets::source_name(&digest, "model"), bytes: bytes.len(), ..low.asset };
    credits(a, &highs, old, &mut asset);
    asset.settings[BAKED] = json!({"high":given.as_array().map_or_else(|| brief(given), |l| l.iter().map(brief).collect()),"low":brief(&a["low"]),"size":edge});
    let done = Side::stored(p.clone(), id, 0, asset.clone(), bytes.clone(), &prep::imported(&asset, &bytes)?)?;
    let report = joined(&reports);
    let size = done.set.whole().bounds().map_or(1., |b| b.size().length());
    let pixels = size / f64::from(report.texel.max(1e-9));
    let share = |x: f32| (f64::from(x) * 1e4).round() / 1e4;
    let mut out = json!({"id":id,"digest":digest,"bytes":bytes.len(),"triangles":triangles,
        "rays":{"missed":share(report.missed),"back":share(report.back),"beyond":share(report.beyond),"steep":share(report.steep),
            "extrude":metres(f64::from(report.extrude)),"reach":metres(f64::from(report.reach))}});
    if !corners {
        out["maps"] = json!({"size":edge,"sheets":reports.len(),"uv":if fresh { "new" } else { "kept" },"filled":share(report.filled),"texel":metres(f64::from(report.texel)),"sharpTo":pixels as u64});
    }
    if !kept.is_empty() {
        out["files"] = kept.into();
    }
    if apart {
        out["matched"] = json!(names);
    }
    let advice = advice(&report, a, edge, size, pixels, fresh, corners);
    if !advice.is_empty() {
        out["advice"] = json!(advice);
    }
    let all = Side::joined(highs.into_iter().map(|h| h.side).collect());
    let far = measure(&all.set, &done.set, &compare::Ask { baked: true, ..compare::Ask::default() }).map_err(explain)?;
    (out["goodTo"], out["verdict"], out["saved"]) = (json!(far.good_to), json!(far.verdict), serde_json::to_value(far.saved)?);
    // Two sides, and close by where the rays went wrong.
    let views = a.get("views").cloned().unwrap_or_else(|| spots(&report, size));
    out["worst"] = json!(report.worst.iter().map(|w| json!({"at":w.at.to_array().map(|x| metres(f64::from(x))),"share":share(w.share)})).collect::<Vec<_>>());
    if draw {
        let ask = json!({"views":views});
        sides::draw(db, s, [&all, &done], &far, &ask, &mut |_| Ok(()), &mut out)?;
    } else {
        out["views"] = views;
    }
    if !notices.is_empty() {
        notices.sort();
        out["notices"] = json!(notices);
    }
    p.assets.insert(id.to_owned(), asset);
    assets::validate(p)?;
    if !a.flag("dryRun") {
        assets::persist(&db.root, &digest, &bytes)?;
    }
    Ok(out)
}

/// Colour the vertices of the chosen materials. Returns what they wear if the
/// colour now comes from the vertices alone.
fn colours(set: &mut crate::kernel::mesh::Set, sources: &[Source], ask: &Ask, wanted: &[Map], own: &BTreeSet<u32>) -> Result<(Option<Finish>, Report)> {
    let whole = set.whole();
    let slots: Vec<u32> = own.iter().copied().collect();
    let color = wanted.contains(&Map::Albedo);
    let mut maps = wanted.to_vec();
    if color {
        maps.extend([Map::Roughness, Map::Metallic]);
    }
    let made = bake::vertices(&whole, sources, &Ask { maps, slots, ..ask.clone() }).map_err(explain)?;
    let mut first = 0;
    let mut mean = [0f64; 3];
    for piece in &mut set.pieces {
        let mesh = &mut piece.mesh;
        let n = mesh.positions.len();
        let old = if mesh.colors.is_empty() { vec![[1.; 4]; n] } else { std::mem::take(&mut mesh.colors) };
        mesh.colors = (0..n)
            .map(|i| {
                let get = |m: Map| made.maps.get(&m).and_then(|l| l[first + i]);
                let mut c = if color { get(Map::Albedo).map_or(old[i], |c| [c[0], c[1], c[2], old[i][3]]) } else { old[i] };
                if let Some(ao) = get(Map::Ao) {
                    // The player squares colours.
                    (0..3).for_each(|k| c[k] *= ao[0].sqrt());
                }
                if let (Some(r), Some(m)) = (get(Map::Roughness), get(Map::Metallic)) {
                    mean = [mean[0] + f64::from(r[0]), mean[1] + f64::from(m[0]), mean[2] + 1.];
                }
                c
            })
            .collect();
        first += n;
    }
    let finish = color.then(|| Finish { roughness: (mean[0] / mean[2].max(1.)) as f32, metallic: (mean[1] / mean[2].max(1.)) as f32, ..Finish::default() });
    Ok((finish, made.report))
}

/// What the answer says about a source, without its lists of numbers.
fn brief(v: &Value) -> Value {
    if v.get("mesh").is_some() || v.get("pieces").is_some() { json!("lists") } else { v.clone() }
}
/// Who made the parts is told with the whole.
fn credits(a: &Value, highs: &[High], old: Option<&Asset>, new: &mut Asset) {
    let from: Vec<&Asset> = highs.iter().filter_map(|h| h.side.stored.as_ref()).map(|st| &st.asset).collect();
    let join = |first: &str, more: Vec<&str>| {
        let mut all = vec![first];
        more.into_iter().for_each(|m| if !m.is_empty() && !all.contains(&m) { all.push(m) });
        all.join("; ")
    };
    new.license = a.opt("license").map_or_else(|| join(&new.license, from.iter().map(|h| h.license.as_str()).collect()), str::to_owned);
    new.author = a.opt("author").map_or_else(|| join(&new.author, from.iter().map(|h| h.author.as_str()).collect()), str::to_owned);
    let free = new.distribute && from.iter().all(|h| h.distribute);
    new.distribute = free && a.get("distribute").and_then(Value::as_bool).or(old.map(|o| o.distribute)).unwrap_or(true);
}
/// The reports of several sheets as one.
fn joined(list: &[Report]) -> Report {
    let mut out = list[0].clone();
    let n = list.len() as f32;
    let mean = |f: fn(&Report) -> f32| list.iter().map(f).sum::<f32>() / n;
    let most = |f: fn(&Report) -> f32| list.iter().map(f).fold(0., f32::max);
    (out.filled, out.missed, out.back, out.steep, out.shared) = (mean(|r| r.filled), mean(|r| r.missed), mean(|r| r.back), mean(|r| r.steep), mean(|r| r.shared));
    (out.outside, out.away, out.beyond, out.extrude, out.reach, out.texel) = (most(|r| r.outside), most(|r| r.away), most(|r| r.beyond), most(|r| r.extrude), most(|r| r.reach), most(|r| r.texel));
    out.worst = list.iter().flat_map(|r| r.worst.iter().copied()).take(3).collect();
    out
}

/// What went wrong and what to change.
fn advice(r: &Report, a: &Value, edge: usize, size: f64, pixels: f64, fresh: bool, corners: bool) -> Vec<Value> {
    let part = |x: f32| format!("{:.1}%", x * 100.);
    let more = |x: f32| metres(f64::from(x) * 2.);
    let mut out = vec![];
    let mut say = |code: &str, problem: String, fix: String| out.push(json!({"code":code,"problem":problem,"fix":fix}));
    if r.beyond > 0.01 {
        say("beyond", format!("{} of the detailed surface lies outside the reach of the rays, so no map shows it.", part(r.beyond)),
            format!("extrude: {}, reach: {}, or give the cheap model triangles there", more(r.extrude), more(r.reach)));
    }
    if r.missed > 0.01 {
        let near = f64::from(r.away) < size * 0.1;
        let need = metres(f64::from(r.away) * 1.2);
        say("missed", format!("{} of the rays met nothing, and the nearest surface stands in, up to {} m away.", part(r.missed), metres(f64::from(r.away))),
            if near { format!("extrude: {need}, reach: {need}. If the detailed model has nothing there, remove those triangles of the cheap one. `worst` says where.") }
            else { "The detailed model has nothing there. Remove those triangles of the cheap one, or lay the two over each other. `worst` says where.".into() });
    }
    if r.back > 0.01 {
        say("back", format!("{} of the rays only met the inner side of a surface.", part(r.back)),
            if a.get("extrude").is_some() { format!("extrude: {}, or turn the faces of the detailed model outward", more(r.extrude)) } else { "Turn the faces of the detailed model outward, or close its holes.".into() });
    }
    if r.steep > 0.02 && !corners {
        say("steep", format!("On {} of the texels the detailed surface leans too far from the cheap one for a normal map.", part(r.steep)),
            "Give the cheap model a hard edge or more triangles at those corners.".into());
    }
    if corners {
        return out;
    }
    if r.shared > 0.01 || r.outside > 0. {
        say("layout", format!("{} of the texels show two places of the cheap model, and {} of its triangles leave the image.", part(r.shared), part(r.outside)), "uv: \"new\"".into());
    }
    if r.unsplit > 0.01 && !fresh {
        say("unsplit", format!("{} m of hard edges have no seam in the texture coordinates, so the light bleeds over them.", metres(f64::from(r.unsplit))), "uv: \"new\", or smooth normals".into());
    }
    if pixels < 700. && edge < 4096 {
        say("texels", format!("A texel is {} m wide, so the maps are sharp up to {pixels:.0} pixels across the model.", metres(f64::from(r.texel))), format!("size: {}", edge * 2));
    }
    out
}
/// Views for the answer: the whole, and the places where most rays failed.
fn spots(r: &Report, size: f64) -> Value {
    let mut out = vec![json!("hero"), json!("front")];
    let bad = r.missed + r.back > 0.01;
    for w in r.worst.iter().filter(|_| bad).take(2) {
        let way = (w.out.as_dvec3() + glam::DVec3::Y * 0.3).normalize_or(glam::DVec3::NEG_Z);
        out.push(json!({"azimuth":way.x.atan2(-way.z).to_degrees(),"elevation":way.y.clamp(-1., 1.).asin().to_degrees(),
            "focus":{"at":w.at.to_array(),"size":size * 0.2},"label":format!("{:.0}% of rays lost", w.share * 100.)}));
    }
    json!(out)
}
