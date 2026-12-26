//! `model.inspect`: read a built model at any revision, measure it, look at
//! it, compare it with an earlier one or get it ready for a scene.
use super::{
    Made, cache, changes, dress_only, explain, game, graft,
    graft::unknown,
    pictures, place, rebuild,
    record::{Record, tidy},
    reference, shared, shelf, stored,
};
use engine::{
    assets,
    error::{self, Args, page, page_query},
    jobs::{self, NewJob},
    store::{self, Db, Session},
};
use anyhow::{Context, Result};
use glam::{DQuat, DVec3};
use crate::kernel::{
    Solid, SurfaceKind,
    check::{
        self,
        measure::{self, Pose},
    },
    edges,
    finish::Only,
    model::Model,
    organic::skin,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const VIEWS: &[&str] = &["parts", "part", "surfaces", "distance", "section", "walls", "recipe", "compare", "place", "pictures"];

pub fn inspect(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    if a.flag("background") {
        // What is wrong with the request is said now, not by the job.
        game::wanted(a)?;
        let rev = a.opt("revision").unwrap_or(&s.head);
        stored(&store::read(&db.sql, rev)?, error::id(a.text("id")?)?, rev)?;
        let mut request = a.clone();
        request["revision"] = json!(rev);
        let mut out = jobs::submit(db, s, a, NewJob { operation: "model.inspect", revision: rev, args: json!({"request":request}), answer: json!({}), check: &|_| Ok(()) })?;
        out["job"] = out["id"].take();
        out["id"] = a["id"].clone();
        return Ok(out);
    }
    look(db, s, a, &mut |_| Ok(()))
}
/// The answer itself. `watch` hears how far slow pictures are.
pub fn look(db: &Db, s: &Session, a: &Value, watch: game::Watch) -> Result<Value> {
    let id = error::id(a.text("id")?)?;
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    let record = stored(&p, id, rev)?;
    let real = game::wanted(a)?;
    let passes = if real.is_none() { game::quick(a)? } else { vec![] };
    let only = match (a.opt("layer"), a.opt("mask")) {
        (Some(_), Some(_)) => anyhow::bail!("Give layer or mask, not both. mask shows where a layer lies, layer what it looks like."),
        (Some(l), None) => Some(Only::Layer(l.to_owned())),
        (None, m) => m.map(|m| Only::Mask(m.to_owned())),
    };
    if real.is_some() && only.is_some() {
        return Err(explain(crate::kernel::fault::Fault::new("quick_only", "The game never shows a layer or a mask alone, so its renderer cannot draw it.")
            .fix("Leave `look` out. The quick preview draws it.")));
    }
    let pictured = ["views", "poses", "reference", "layer", "mask", "look", "pass", "passes"].iter().any(|k| a.get(*k).is_some());
    let what = a.opt("what").unwrap_or(if a.get("from").is_some() {
        "compare"
    } else if a.get("to").is_some() {
        "distance"
    } else if a.get("section").is_some() {
        "section"
    } else if a.get("part").is_some() {
        "part"
    } else if pictured {
        "pictures"
    } else {
        "parts"
    });
    let mut out = json!({"id":id,"revision":rev,"what":what,"digest":record.digest});
    let mut merge = |v: Value| {
        if let (Some(out), Value::Object(v)) = (out.as_object_mut(), v) {
            out.extend(v);
        }
    };
    // Reading the stored table is instant. Everything else builds the model.
    if what == "parts" && !pictured {
        merge(parts(&record, rev, a)?);
        return Ok(out);
    }
    if what == "recipe" && !pictured {
        merge(recipe(&record, a)?);
        return Ok(out);
    }
    let mut made = rebuild(db, s, &record)?;
    if Record::describe(&made.model)?.digest != record.digest {
        merge(json!({"notice":"This engine version builds the stored recipe slightly differently than when it was saved. Build it again to store the new result."}));
    }
    let gone = shared::settle(&p, &mut made.model);
    if !gone.is_empty() {
        merge(json!({"findings":shared::findings(&p, &gone)}));
    }
    if real.is_none() && (pictured || matches!(what, "pictures" | "section")) || a.get("reference").is_some() {
        let (quality, edge) = pictures::grade(&record, if only.is_some() { &[] } else { &passes })?;
        dress_only(&cache(db, s), &mut made, quality, edge, only)?;
    }
    let (pose, bones) = match a.get("pose") {
        Some(v) => pictures::pose(&made.model, v).map_err(explain)?,
        None => Default::default(),
    };
    let bent = (!bones.is_empty()).then(|| skin::pose(&made.model, &bones));
    let posed = bent.as_ref().unwrap_or(&made.model);
    match what {
        "parts" => merge(parts(&record, rev, a)?),
        "recipe" => merge(recipe(&record, a)?),
        "part" => merge(part(&record, &made, a.text("part")?)?),
        "surfaces" => merge(surfaces(&made.model, a, rev)?),
        "distance" => merge(distance(posed, a, &pose)?),
        "section" => merge(section(posed, a, &pose)?),
        "walls" => merge(walls(&made.model, a)?),
        "compare" => {
            let from = a.text("from").context("compare needs from, the earlier revision")?;
            let then = store::read(&db.sql, from)?;
            let old = stored(&then, id, from)?;
            merge(json!({"from":from,"changes":changes::compare(&old, &record)}));
            if a["views"].as_array().is_none_or(|v| !v.is_empty()) {
                let mut before = rebuild(db, s, &old)?;
                shared::settle(&then, &mut before.model);
                let sides = [
                    game::Subject { project: &then, id, record: &old, made: &mut before },
                    game::Subject { project: &p, id, record: &record, made: &mut made },
                ];
                merge(beside(db, s, sides, a, real.as_ref(), watch)?);
                stand_in(&made.model, &mut out);
            }
            return Ok(out);
        }
        "place" => {
            let asset = &p.assets[id];
            let empty = json!({});
            let placed = place::place(db, s, rev, &p, id, &record, &made.model, asset, &assets::bytes(&db.root, asset)?, a.get("place").unwrap_or(&empty))?;
            merge(json!({"ops":placed.ops,"bodies":placed.bodies,"joints":placed.joints,"notices":placed.notices,"drives":placed.drives,"script":placed.script,
                "next":"Send ops to scene.patch, or let model.build do it with place."}));
        }
        "pictures" => {}
        other => return Err(explain(unknown("view", other, VIEWS))),
    }
    if pictured || what == "pictures" || what == "section" {
        let mut request = a.clone();
        if what == "section" && a.get("views").is_none() && a.get("poses").is_none() {
            request["views"] = json!([{"view":facing(&a["section"]),"section":a["section"],"pose":a.get("pose").cloned().unwrap_or_else(|| json!({}))}]);
        }
        if a.get("reference").is_none() || a.get("views").is_some() || a.get("poses").is_some() {
            let shots = pictures::shots(&made.model, &request, &["hero", "front", "right", "top"]).map_err(explain)?;
            merge(json!({"views":shots.iter().map(|s| &s.label).collect::<Vec<_>>()}));
            let sheet = if let Some(look) = &real {
                game::draw(db, s, &mut game::Subject { project: &p, id, record: &record, made: &mut made }, &shots, look, watch, &mut out)?
            } else {
                if !passes.is_empty() {
                    out["passes"] = pictures::legend(&passes);
                }
                pictures::draw(&made.model, &shots, &[], &passes).map_err(explain)?
            };
            pictures::keep(db, s, &sheet, json!({"model":id,"digest":record.digest,"look":out["look"]}), &mut out)?;
        }
        if let Some(want) = a.get("reference") {
            // The slow renderers draw it through the same camera.
            let through = if real.is_some() { reference::through(db, &made.model, want)? } else { None };
            let look = match (&real, through) {
                (Some(look), Some(shot)) => Some(game::draw(db, s, &mut game::Subject { project: &p, id, record: &record, made: &mut made }, &[shot], look, watch, &mut out)?),
                _ => None,
            };
            out["reference"] = reference::compare(db, s, &made.model, want, look, &mut out)?;
        }
    }
    if let Some(text) = pictures::past(&made.model, a) {
        tell(&mut out, text);
    }
    stand_in(&made.model, &mut out);
    Ok(out)
}
fn tell(out: &mut Value, text: String) {
    match out["notices"].as_array_mut() {
        Some(list) => list.push(json!(text)),
        None => out["notices"] = json!([text]),
    }
}
/// The quick pictures cannot draw a material of the project.
fn stand_in(model: &Model, out: &mut Value) {
    if !out["previews"].is_null() && out["look"].as_str().is_none_or(|l| l == "quick") {
        shared::notice(model).into_iter().for_each(|text| tell(out, text));
    }
}

/// The side a cut opens toward.
fn facing(section: &Value) -> &'static str {
    match pictures::plane(section) {
        Ok((_, n)) if n[0].abs() >= n[1].abs() && n[0].abs() >= n[2].abs() => if n[0] > 0. { "right" } else { "left" },
        Ok((_, n)) if n[1].abs() >= n[2].abs() => if n[1] > 0. { "top" } else { "bottom" },
        Ok((_, n)) => if n[2] > 0. { "back" } else { "front" },
        _ => "hero",
    }
}

fn parts(record: &Record, rev: &str, a: &Value) -> Result<Value> {
    let rows = record
        .parts
        .iter()
        // The further pieces of one that stretches say nothing new.
        .filter(|p| p.reach.as_ref().and_then(|r| r.pieces).is_none_or(|[_, piece]| piece == 0))
        .map(|p| {
            let mut row = json!({"name":p.name,"size":p.size().map(tidy),"center":p.center().map(tidy),"triangles":p.triangles,"material":p.materials.join("+")});
            if let Some(v) = &p.parent {
                row["parent"] = json!(v);
            }
            if p.joint.is_some() {
                row["joint"] = json!(changes::joint(p));
            }
            if let Some(v) = changes::reach(p) {
                row["reach"] = json!(v);
            }
            if !p.sockets.is_empty() {
                row["sockets"] = json!(p.sockets.iter().map(|s| &s.name).collect::<Vec<_>>());
            }
            if let Some(k) = record.kept.get(&p.name) {
                row["restored"] = json!(k.revision);
            }
            row
        })
        .collect();
    let bind = world::fingerprint(&(rev, &record.digest, page_query(a, &["limit", "session", "revision"])));
    let mut out = page(rows, &bind, a)?;
    out["size"] = json!(record.size);
    out["triangles"] = json!(record.triangles);
    out["materials"] = json!(record.materials.keys().collect::<Vec<_>>());
    if !record.shared.is_empty() {
        out["shared"] = json!(record.shared);
    }
    if !record.clips.is_empty() {
        out["clips"] = json!(record.clips);
    }
    Ok(out)
}
fn recipe(record: &Record, a: &Value) -> Result<Value> {
    let doc = crate::kernel::recipe::library::program_with(&record.source, &record.params, &shelf::kept(&record.libraries)).map_err(explain)?.doc;
    let mut source = record.source.clone();
    let mut out = json!({"params":doc.params,"quality":record.quality,
        "restored":record.kept.iter().map(|(k, v)| (k.clone(), json!(v.from()))).collect::<Map<_, _>>()});
    if !record.kept.is_empty() {
        out["note"] = json!("What `restored` lists does not follow the recipe. It is stored as it was at the revision named. Write it into the recipe to edit it there.");
    }
    if !record.libraries.is_empty() {
        out["libraries"] = json!(record.libraries.iter().map(|(k, v)| (k.clone(), json!({"version":v.version,"license":v.license}))).collect::<Map<_, _>>());
    }
    if let Some(name) = a.opt("part") {
        let known: Vec<&str> = doc.parts.iter().map(|p| p.name.as_str()).collect();
        ensure_part(&known, name)?;
        // Only the lines that make this part.
        if let Some([first, last]) = graft::lines(&doc, name) {
            source = source.lines().skip(first.saturating_sub(1) as usize).take((last - first + 1) as usize).collect::<Vec<_>>().join("\n");
            out["lines"] = json!([first, last]);
        }
    }
    out["source"] = json!(source);
    Ok(out)
}
fn ensure_part(known: &[&str], name: &str) -> Result<()> {
    if known.contains(&name) { Ok(()) } else { Err(explain(unknown("part", name, known))) }
}
fn index(model: &Model, name: &str) -> Result<usize> {
    let known: Vec<&str> = model.parts.iter().map(|p| p.name.as_str()).collect();
    ensure_part(&known, name)?;
    Ok(model.find(name).unwrap())
}

fn part(record: &Record, made: &Made, name: &str) -> Result<Value> {
    let i = index(&made.model, name)?;
    let p = &made.model.parts[i];
    let mut row = serde_json::to_value(record.find(name).context("the stored part table is out of date. Build the model again")?)?;
    let known = record.find(name).unwrap();
    for key in ["digest", "shape", "fits", "materials", "min", "max"] {
        row.as_object_mut().unwrap().remove(key);
    }
    let report = check::check(&made.model, &made.doc);
    if let (Some(row), Some(measured)) = (row.as_object_mut(), report.parts[i].as_object()) {
        row.extend(measured.clone());
    }
    row["area"] = json!(tidy(p.solid.area()));
    if p.joint.is_some() {
        row["joint"] = json!(changes::joint(known));
        if let Some(j) = known.joint.as_ref().filter(|j| !j.physics.is_empty()) {
            row["physics"] = json!(j.physics);
        }
        row["axis"] = json!(known.joint.as_ref().map(|j| j.axis));
    }
    if let Some(v) = changes::reach(known) {
        row["reach"] = json!(v);
    }
    if !known.sockets.is_empty() {
        // Model space, like every other place in this answer.
        row["sockets"] = known
            .sockets
            .iter()
            .map(|s| {
                let at: [f64; 3] = std::array::from_fn(|i| tidy(known.origin[i] + s.translation[i]));
                let out = DQuat::from_array(s.rotation) * DVec3::Y;
                json!({"name":s.name,"at":at,"normal":out.to_array().map(tidy),"accepts":s.accepts})
            })
            .collect();
    }
    if let Some(fits) = &known.fits {
        row["collidersMade"] = fits.iter().map(|f| json!({"type":f.shape["type"],"error":f.error})).collect();
    }
    row["children"] = json!(made.model.parts.iter().filter(|c| c.parent == Some(i)).map(|c| &c.name).collect::<Vec<_>>());
    row["surfaces"] = json!(used(&p.solid).len());
    if let Some(l) = graft::lines(&made.own, name) {
        row["lines"] = json!(l);
    }
    if let Some(k) = record.kept.get(name) {
        row["restored"] = json!(k.revision);
    }
    let about: Vec<_> = report.findings.iter().filter(|f| f.parts.iter().any(|n| n == name)).collect();
    if !about.is_empty() {
        row["findings"] = json!(about);
    }
    Ok(json!({"part":row}))
}

/// Surface indices that still own a triangle, with area, centre and normal.
fn used(solid: &Solid) -> BTreeMap<u32, (usize, f64, DVec3, DVec3)> {
    let mut out: BTreeMap<u32, (usize, f64, DVec3, DVec3)> = BTreeMap::new();
    for (t, &o) in solid.owner.iter().enumerate() {
        let cross = solid.cross(t);
        let area = cross.length() * 0.5;
        let middle = solid.corners(t).iter().sum::<DVec3>() / 3.;
        let e = out.entry(o).or_default();
        e.0 += 1;
        e.1 += area;
        e.2 += middle * area;
        e.3 += cross * 0.5;
    }
    out
}
/// Names a recipe can select by, so an agent never has to guess one.
fn surfaces(model: &Model, a: &Value, rev: &str) -> Result<Value> {
    let i = index(model, a.text("part").context("surfaces needs part")?)?;
    let p = &model.parts[i];
    let shift = model.world(&BTreeMap::new())[i];
    let mut rows = vec![];
    for (o, (triangles, area, middle, normal)) in used(&p.solid) {
        let s = &p.solid.surfaces[o as usize];
        let flat = normal.length() > area * 0.999;
        let mut row = json!({"surface":s.name,"triangles":triangles,"area":tidy(area),
            "center":shift.transform_point3(middle / area.max(1e-12)).to_array().map(tidy)});
        if flat {
            row["normal"] = json!(normal.normalize_or_zero().to_array().map(tidy));
        } else if s.kind != SurfaceKind::default() {
            row["kind"] = json!(format!("{:?}", s.kind).split(['{', '(', ' ']).next().unwrap_or_default().to_lowercase());
        }
        rows.push(row);
    }
    // Several chains may run between the same two surfaces.
    let mut lines: BTreeMap<String, (usize, f64, f64, bool, bool, DVec3)> = BTreeMap::new();
    for c in edges::chains(&p.solid) {
        let points = c.points();
        let middle = points.iter().map(|&i| p.solid.points[i as usize]).sum::<DVec3>() / points.len().max(1) as f64;
        let e = lines.entry(c.label(&p.solid)).or_insert((0, 0., c.angle(), c.convex, c.closed, middle));
        e.0 += 1;
        e.1 += c.length(&p.solid);
    }
    for (label, (count, length, angle, convex, closed, middle)) in lines {
        let mut row = json!({"edge":label,"length":tidy(length),"angle":(angle.to_degrees() * 10.).round() / 10.,"convex":convex,
            "center":shift.transform_point3(middle).to_array().map(tidy)});
        if closed {
            row["loop"] = json!(true);
        }
        if count > 1 {
            row["count"] = json!(count);
        }
        rows.push(row);
    }
    let bind = world::fingerprint(&(rev, &p.digest, page_query(a, &["limit", "session", "revision"])));
    let mut out = page(rows, &bind, a)?;
    out["part"] = json!(p.name);
    out["use"] = json!("Edges: bevel(shape, {edges: {between: [\"a\", \"b\"]}, …}). See guide model edges.");
    Ok(out)
}

fn distance(model: &Model, a: &Value, pose: &Pose) -> Result<Value> {
    let (one, two) = (a.text("part").context("distance needs part and to")?, a.text("to").context("distance needs part and to")?);
    let found = measure::distance(model, one, two, pose).map_err(explain)?;
    Ok(json!({"part":one,"distance":tidy(found.distance),"from":found.from,"to":found.to,"depth":found.depth.map(tidy),"message":found.message}))
}

/// What a plane cuts, part by part. Outlines are long, so only one part's
/// come along.
fn section(model: &Model, a: &Value, pose: &Pose) -> Result<Value> {
    let (point, normal) = pictures::plane(a.get("section").context("section needs a plane, such as {\"axis\":\"x\",\"at\":0}")?).map_err(explain)?;
    let cut = measure::section(model, point.into(), normal.into(), pose).map_err(explain)?;
    let detail = a.opt("part").map(|name| index(model, name).map(|_| name)).transpose()?;
    let rows: Vec<Value> = cut
        .parts
        .iter()
        .filter(|p| detail.is_none_or(|d| d == p.part))
        .map(|p| {
            let [lo, hi] = p.bounds;
            let mut row = json!({"part":p.part,"area":tidy(p.area),"size":[tidy(hi[0] - lo[0]), tidy(hi[1] - lo[1])],"loops":p.loops.len()});
            if detail.is_some() {
                row["loops"] = json!(p.loops);
            }
            row
        })
        .collect();
    Ok(json!({"plane":{"origin":cut.origin,"u":cut.u,"v":cut.v},"area":tidy(cut.area),"cut":rows}))
}

/// The thinnest wall of every part, or the thickness at one point.
fn walls(model: &Model, a: &Value) -> Result<Value> {
    const ROWS: usize = 24;
    if let Some(at) = a.get("at") {
        let name = a.text("part").context("a thickness at a point needs part")?;
        let at: [f64; 3] = serde_json::from_value(at.clone()).context("at must be [x, y, z] in metres")?;
        return Ok(json!({"part":name,"wall":measure::thickness(model, name, at.into()).map_err(explain)?}));
    }
    if let Some(name) = a.opt("part") {
        index(model, name)?;
    }
    let table = measure::table(model);
    let mut rows: Vec<Value> = table
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| a.opt("part").is_none_or(|n| r["name"] == n) && r["thinnest"].is_f64())
        .map(|r| json!({"part":r["name"],"thinnest":r["thinnest"]}))
        .collect();
    rows.sort_by(|a, b| a["thinnest"].as_f64().unwrap_or_default().total_cmp(&b["thinnest"].as_f64().unwrap_or_default()));
    let total = rows.len();
    rows.truncate(ROWS);
    Ok(json!({"walls":rows,"total":total}))
}

/// The same views of two builds, earlier first.
fn beside(db: &Db, s: &Session, [before, after]: [game::Subject; 2], a: &Value, real: Option<&game::Look>, watch: game::Watch) -> Result<Value> {
    let mut out = json!({});
    let standard = &["hero", "front"][..];
    let mut sheets = vec![];
    let id = after.id;
    for (mut of, word) in [(before, "before"), (after, "after")] {
        let mut request = a.clone();
        // A pose or focus may name a part that only one of them has.
        if a.get("views").is_none() && a.get("poses").is_none() {
            request["views"] = json!(standard);
        }
        let mut shots = pictures::shots(&of.made.model, &request, standard).map_err(explain)?;
        for shot in &mut shots {
            shot.label = format!("{word}: {}", shot.label);
        }
        sheets.push(if let Some(look) = real {
            game::draw(db, s, &mut of, &shots, look, watch, &mut out)?
        } else {
            pictures::made(db, s, &mut of, &shots, &game::quick(a)?, &mut out)?
        });
    }
    let sheet = pictures::join(&sheets)?;
    pictures::keep(db, s, &sheet, json!({"model":id,"compare":true,"look":out["look"]}), &mut out)?;
    Ok(out)
}
