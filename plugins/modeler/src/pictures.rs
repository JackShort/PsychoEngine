//! Views, poses and before-and-after sheets. Pictures are private evidence,
//! stored and delivered like the ones from `render.capture`.
use super::{build, cache, changes::metres, dress, game::Subject, graft::unknown, record::{Record, turns}};
use engine::{
    error::Args,
    evidence::{self, layers}, project,
    store::{Db, Session},
};
use anyhow::{Context, Result, ensure};
use glam::{DQuat, DVec3};
use crate::kernel::{
    Fault,
    check::Finding,
    doc::Axis,
    finish::Quality,
    follow,
    model::Model,
    organic::skin::goal,
    photo::{Camera, LENS},
    preview::{self, At, Close, Format, Lens, Picture, Shot},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Cursor};

const MAX_SHOTS: usize = 16;
/// Artifacts travel over MCP in one 256 KiB read.
const MAX_THUMBNAIL: usize = 262_144;
pub const VIEWS: &[&str] = &["hero", "front", "back", "left", "right", "top", "bottom"];

type Fallible<T> = crate::kernel::Result<T>;

fn lens(name: &str) -> Fallible<Lens> {
    Ok(match name {
        "hero" => Lens::Hero,
        "front" => Lens::Front,
        "back" => Lens::Back,
        "left" => Lens::Left,
        "right" => Lens::Right,
        "top" => Lens::Top,
        "bottom" => Lens::Bottom,
        _ => return Err(unknown("view", name, VIEWS)),
    })
}
fn bad(field: &str, want: &str) -> Box<Fault> {
    Fault::new("bad_view", format!("`{field}` in a view is not usable.")).fix(want)
}

/// Joint values and turned bones.
pub type Pose = (BTreeMap<String, f64>, BTreeMap<String, DQuat>);

/// Joint values in recipe units, by part name. A bone takes its turn about
/// each axis, as `rotate` in a clip, or a goal such as `{"reach":[x,y,z]}`.
pub fn pose(model: &Model, value: &Value) -> Fallible<Pose> {
    let Some(map) = value.as_object() else {
        return Err(Fault::new("bad_pose", "A pose maps part names to joint values.").fix("{\"door\": 90}"));
    };
    let bones: Vec<&str> = model.skeleton.iter().flat_map(|s| &s.bones).map(|b| b.name.as_str()).collect();
    if let Some(p) = map.keys().find_map(|k| model.find(k)).map(|i| &model.parts[i]).filter(|p| p.reach.is_some()) {
        let fix = p.parent.map_or("Pose the joints of its two ends.".into(), |up| format!("Pose the joints between `{}` and `{}`.", model.parts[up].name, p.reach.as_ref().map_or("", |r| &model.parts[r.to].name)));
        return Err(Fault::new("bad_pose", format!("`{}` reaches between two parts and has no value of its own. It follows them.", p.name)).fix(fix));
    }
    if let Some((name, i)) = map.keys().find_map(|k| model.find(k).filter(|&i| follow::of(&model.parts[i]).is_some()).map(|i| (k, i))) {
        let unit = |i: usize, x: f64| if model.parts[i].joint.as_ref().is_some_and(|j| turns(j.kind)) { x.to_degrees() } else { x };
        let goal = map[name].as_f64().filter(|x| x.is_finite()).unwrap_or(0.);
        let goal = goal / unit(i, 1.);
        let found = follow::back(&model.parts, i, goal);
        let head = &model.parts[follow::head(&model.parts, i)].name;
        let fix = found.map_or_else(|| format!("Pose `{head}`."), |(h, x)| format!("{{\"{head}\": {}}}", metres(unit(h, x))));
        return Err(Fault::new("bad_pose", format!("The joint of `{name}` follows `{head}` and has no value of its own.")).fix(fix));
    }
    let mut known: Vec<&str> = model.parts.iter().filter(|p| p.joint.is_some() && follow::of(p).is_none()).map(|p| p.name.as_str()).collect();
    known.extend(&bones);
    let (mut out, mut bent) = (BTreeMap::new(), BTreeMap::new());
    for (name, value) in map {
        let Some(joint) = model.find(name).and_then(|i| model.parts[i].joint.as_ref()) else {
            if !bones.contains(&name.as_str()) {
                return Err(unknown("joint", name, &known));
            }
            let Ok(bend) = serde_json::from_value::<goal::Bend>(value.clone()) else {
                return Err(Fault::new("bad_pose", format!("`{name}` is a bone, which turns about three axes. Give degrees about x, y and z, or a place to `aim`, `look` or `reach` at."))
                    .fix(format!("{{\"{name}\": [0, 0, {}]}}", value.as_f64().unwrap_or(90.))));
            };
            bent.insert(name.clone(), bend);
            continue;
        };
        let Some(x) = value.as_f64().filter(|x| x.is_finite()) else {
            return Err(Fault::new("bad_pose", format!("The value for `{name}` is not a number.")).fix("{\"door\": 90}"));
        };
        out.insert(name.clone(), if turns(joint.kind) { x.to_radians() } else { x });
    }
    Ok((out, goal::bends(model.skeleton.as_ref().map_or(&[][..], |s| &s.bones), &bent)?))
}
/// What a request poses further than its joints go. It is drawn all the same.
pub fn past(model: &Model, a: &Value) -> Option<String> {
    let views = ["poses", "views"].iter().flat_map(|k| a[*k].as_array().into_iter().flatten());
    let poses = views.map(|v| v.get("pose").unwrap_or(v)).chain(a.get("pose"));
    let mut told: Vec<String> = vec![];
    for (name, value) in poses.filter_map(Value::as_object).flatten() {
        let joint = model.find(name).and_then(|i| model.parts[i].joint.as_ref());
        let Some((j, x, [lo, hi])) = joint.and_then(|j| Some((j, value.as_f64()?, j.limits?))) else { continue };
        let [lo, hi] = [lo, hi].map(|l| if turns(j.kind) { l.to_degrees() } else { l });
        let text = format!("`{name}` at {} ({} to {})", metres(x), metres(lo), metres(hi));
        if (x < lo - 1e-6 || x > hi + 1e-6) && !told.contains(&text) {
            told.push(text);
        }
    }
    (!told.is_empty()).then(|| format!("Posed past the joint's limits: {}. In a game the joint stops there.", told.join(", ")))
}
fn pose_label(value: &Value) -> String {
    let map = value.as_object().into_iter().flatten();
    let one = |v: &Value| match v.as_array() {
        Some(list) => list.iter().map(|x| metres(x.as_f64().unwrap_or(0.))).collect::<Vec<_>>().join("/"),
        None if v.is_object() => v.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(" "),
        None => metres(v.as_f64().unwrap_or(0.)),
    };
    map.map(|(k, v)| format!("{k} {}", one(v))).collect::<Vec<_>>().join(", ")
}
/// `{axis:"x", at:0.1}` or `{point:[…], normal:[…]}`. The side the normal
/// points to is removed.
pub fn plane(value: &Value) -> Fallible<([f64; 3], [f64; 3])> {
    let want = "{\"axis\":\"x\",\"at\":0} or {\"point\":[0,0,0],\"normal\":[1,0,0]}";
    let triple = |v: &Value| serde_json::from_value::<[f64; 3]>(v.clone()).ok().filter(|v| v.iter().all(|x| x.is_finite()));
    if let Some(name) = value.get("axis") {
        let axis: Axis = serde_json::from_value(name.clone()).map_err(|_| bad("section", want))?;
        let at = value.get("at").map_or(Some(0.), Value::as_f64).ok_or_else(|| bad("section", want))?;
        let n = axis.vector();
        return Ok(((n * at).to_array(), n.to_array()));
    }
    let point = value.get("point").map_or(Some([0.; 3]), triple);
    let normal = triple(&value["normal"]).filter(|n| n.iter().any(|x| x.abs() > 1e-9));
    point.zip(normal).ok_or_else(|| bad("section", want))
}

/// What says where a camera stands.
pub const CAMERA: &[&str] = &["eye", "target", "fov", "roll"];
/// `{eye, target, fov, roll}`, as `model.camera` gives it.
pub fn camera(value: &Value) -> Fallible<Camera> {
    let want = "{\"eye\": [0, 1.2, -3], \"target\": [0, 0.5, 0], \"fov\": 35}";
    let place = |k: &str| serde_json::from_value::<[f64; 3]>(value[k].clone()).ok().map(DVec3::from).filter(|p| p.is_finite() && p.abs().max_element() < 1e5).ok_or_else(|| bad(k, want));
    let number = |k: &str, or: Option<f64>| value.get(k).map_or(or, Value::as_f64).filter(|x| x.is_finite());
    let (eye, target) = (place("eye")?, place("target")?);
    if eye.distance(target) < 1e-4 {
        return Err(bad("target", "a place in front of the eye, not the eye itself"));
    }
    let fov = number("fov", Some(35.)).filter(|f| (LENS[0]..=LENS[1]).contains(f)).ok_or_else(|| bad("fov", "5 to 155, in degrees from the top of the picture to the bottom"))?;
    let roll = number("roll", Some(0.)).filter(|r| r.abs() <= 360.).ok_or_else(|| bad("roll", "degrees, where a positive number turns the picture clockwise"))?;
    Ok(Camera { eye, target, fov, roll })
}
/// Width over height, or both in pixels.
fn format(object: &Value) -> Fallible<Option<Format>> {
    let aspect = object.get("aspect").map(|v| v.as_f64().filter(|a| (0.2..=5.).contains(a)).ok_or_else(|| bad("aspect", "width over height, 0.2 to 5, such as 1.5"))).transpose()?;
    let pixels = object.get("size").map(|v| {
        serde_json::from_value::<[u32; 2]>(v.clone()).ok().filter(|s| s.iter().all(|x| (64..=2048).contains(x))).ok_or_else(|| bad("size", "[width, height] of the picture, 64 to 2048 pixels each, such as [1024, 768]. How many metres a close view shows is `focus: {at, size}`"))
    }).transpose()?;
    Ok(pixels.map(Format::Pixels).or(aspect.map(Format::Aspect)))
}

/// `{at: [x, y, z] or a name, size}` looks at one place.
fn close(value: &Value) -> Fallible<Close> {
    const FIELDS: &[&str] = &["at", "size"];
    let want = "{\"at\": [0, 0.5, 0], \"size\": 0.2} or {\"at\": \"muzzle\"}";
    if let Some(k) = value.as_object().into_iter().flatten().map(|(k, _)| k).find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(unknown("focus_field", k, FIELDS));
    }
    let at = match &value["at"] {
        Value::String(name) => At::Named(name.clone()),
        v => At::Point(serde_json::from_value(v.clone()).map_err(|_| bad("focus", want))?),
    };
    let size = value.get("size").map(|v| v.as_f64().ok_or_else(|| bad("focus", want))).transpose()?;
    Ok(Close { at, size })
}

fn shot(model: &Model, value: &Value) -> Fallible<Shot> {
    let object = match value {
        Value::String(name) => json!({"view":name}),
        Value::Object(_) => value.clone(),
        _ => return Err(bad("view", "a name such as \"front\" or an object such as {\"view\":\"front\"}")),
    };
    const FIELDS: &[&str] = &["view", "azimuth", "elevation", "eye", "target", "fov", "roll", "aspect", "size", "focus", "pose", "clip", "time", "section", "wireframe", "label"];
    if let Some(k) = object.as_object().unwrap().keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(unknown("view_field", k, FIELDS));
    }
    let mut out = Shot::default();
    let number = |k: &str| object.get(k).map(|v| v.as_f64().ok_or_else(|| bad(k, "a number of degrees"))).transpose();
    let (azimuth, elevation) = (number("azimuth")?, number("elevation")?);
    let mut label = object.opt("view").unwrap_or("hero").to_owned();
    out.format = format(&object)?;
    if CAMERA.iter().any(|k| object.get(*k).is_some()) {
        if let Some(k) = ["view", "azimuth", "elevation"].into_iter().find(|k| object.get(*k).is_some()) {
            return Err(Fault::new("bad_view", format!("`{k}` and `eye` both say where the camera stands.")).fix(format!("Leave `{k}` out.")));
        }
        if object.get("focus").is_some_and(Value::is_object) {
            return Err(Fault::new("bad_view", "`focus: {at, size}` and `eye` both say where the camera stands.").fix("Leave `focus` out, or give it instead of `eye` and `target`."));
        }
        let known = camera(&object)?;
        out.lens = Lens::Camera(known);
        label = format!("camera, {}°", metres((known.fov * 10.).round() / 10.));
    } else if azimuth.is_some() || elevation.is_some() {
        let (azimuth, elevation) = (azimuth.unwrap_or(0.), elevation.unwrap_or(15.));
        out.lens = Lens::Orbit { azimuth, elevation };
        label = format!("{}° / {}°", metres(azimuth), metres(elevation));
    } else {
        out.lens = lens(&label)?;
    }
    if let Some(v @ Value::Object(_)) = object.get("focus") {
        let near = close(v)?;
        label += &match &near.at {
            At::Named(name) => format!(", {name}"),
            At::Point(p) => format!(", near {}", p.map(metres).join(" ")),
        };
        if let Some(size) = near.size {
            label += &format!(", {} m wide", metres(size));
        }
        out.close = Some(near);
    } else if let Some(v) = object.get("focus") {
        let list = if v.is_string() { json!([v]) } else { v.clone() };
        out.focus = serde_json::from_value(list).map_err(|_| bad("focus", "[\"seat\"]"))?;
        let bones = model.skeleton.iter().flat_map(|s| &s.bones).map(|b| b.name.as_str());
        let known: Vec<&str> = model.parts.iter().map(|p| p.name.as_str()).chain(bones).collect();
        if let Some(name) = out.focus.iter().find(|n| !known.contains(&n.as_str())) {
            return Err(unknown("part", name, &known));
        }
        label += &format!(", {}", out.focus.join(", "));
    }
    if let Some(v) = object.get("pose") {
        (out.pose, out.bones) = pose(model, v)?;
        label += &format!(", {}", pose_label(v));
    }
    if let Some(clip) = object.opt("clip") {
        let time = object.get("time").map_or(Some(0.), Value::as_f64).ok_or_else(|| bad("time", "a number of seconds"))?;
        label += &format!(", {clip} {} s", metres(time));
        out.clip = Some((clip.to_owned(), time));
    }
    if let Some(v) = object.get("section") {
        out.section = Some(plane(v)?);
        label += ", section";
    }
    out.wireframe = object.flag("wireframe");
    out.label = object.opt("label").map_or(label, |s| s.chars().take(60).collect());
    Ok(out)
}
/// Every jointed part at the far end of its travel, in recipe units.
fn opened(model: &Model) -> Value {
    let mut out = serde_json::Map::new();
    for p in &model.parts {
        if let Some(j) = &p.joint
            && j.follows.is_none()
            && let Some([lo, hi]) = j.limits
        {
            let far = if hi.abs() >= lo.abs() { hi } else { lo };
            out.insert(p.name.clone(), json!(if turns(j.kind) { far.to_degrees() } else { far }));
        }
    }
    Value::Object(out)
}

/// The caller's views and poses, or a set that shows any model well enough to
/// judge it: three-quarter, front, side and top, then the back and one with
/// everything open.
pub fn shots(model: &Model, a: &Value, standard: &[&str]) -> Fallible<Vec<Shot>> {
    let mut out = vec![];
    match a.get("views").and_then(Value::as_array) {
        Some(list) => {
            for v in list {
                out.push(shot(model, v)?);
            }
        }
        None if a.get("poses").is_none() => {
            for v in standard {
                out.push(shot(model, &json!(v))?);
            }
            let open = opened(model);
            if standard.len() > 1 && !open.as_object().unwrap().is_empty() {
                // Six tiles fill the sheet, so the back comes along for free.
                out.push(shot(model, &json!("back"))?);
                out.push(shot(model, &json!({"view":"hero","pose":open,"label":"joints open"}))?);
            }
        }
        None => {}
    }
    for v in a["poses"].as_array().into_iter().flatten() {
        out.push(shot(model, &json!({"view":"hero","pose":v}))?);
    }
    if out.len() > MAX_SHOTS {
        return Err(Fault::new("too_many_views", format!("{} pictures in one request. The limit is {MAX_SHOTS}.", out.len()))
            .fix("Ask for the rest in a second model.inspect."));
    }
    Ok(out)
}
/// Agents pay for pixels. Fewer tiles may each be larger.
pub fn edge(tiles: usize) -> u32 {
    match tiles {
        0..=1 => 768,
        2..=4 => 480,
        5..=9 => 400,
        _ => 320,
    }
}
/// The size of each picture on the sheet. One sheet has one.
pub fn tile(shots: &[Shot], count: usize) -> Fallible<[u32; 2]> {
    let edge = edge(count);
    let mut all = shots.iter().filter_map(|s| s.format);
    let Some(first) = all.next() else { return Ok([edge; 2]) };
    let ratio = |f: Format| match f {
        Format::Aspect(a) => a,
        Format::Pixels([w, h]) => f64::from(w) / f64::from(h),
    };
    if all.any(|f| f != first && ((ratio(f) / ratio(first) - 1.).abs() > 0.002 || matches!((f, first), (Format::Pixels(_), Format::Pixels(_))))) {
        return Err(Fault::new("mixed_sizes", "The pictures of one sheet have one size, and these views ask for several.").fix("Give all views the same `size` or `aspect`, or ask in two requests."));
    }
    let given = shots.iter().find_map(|s| match s.format { Some(Format::Pixels(p)) => Some(p), _ => None });
    if let Some([w, h]) = given {
        const MOST: u64 = 24 << 20;
        let all = u64::from(w) * u64::from(h) * count as u64;
        if all > MOST {
            return Err(Fault::new("too_many_pictures", format!("{count} pictures of {w} by {h} pixels are {} megapixels. One sheet holds {}.", all >> 20, MOST >> 20)).fix("Ask for fewer views or smaller ones."));
        }
        return Ok([w, h]);
    }
    // The same area as a square one, in even numbers.
    let wide = f64::from(edge) * ratio(first).sqrt();
    Ok([wide, wide / ratio(first)].map(|x| ((x / 2.).round() as u32 * 2).max(64)))
}
/// Whether the quick preview draws this pass itself.
pub fn quick(pass: &str) -> bool {
    pass == "beauty" || layers::SURFACE.contains(&pass)
}
/// How many pictures these are, if one sheet holds them.
pub fn count(shots: &[Shot], passes: &[String]) -> Fallible<usize> {
    const MOST: usize = 36;
    let count = shots.len() * passes.len().max(1);
    if count > MOST {
        return Err(Fault::new("too_many_pictures", format!("{} views with {} passes are {count} pictures. One sheet holds {MOST}.", shots.len(), passes.len()))
            .fix("Ask for fewer views, or for the passes in two requests."));
    }
    Ok(count)
}
/// What each pass shows.
pub fn legend(passes: &[String]) -> Value {
    passes.iter().map(|p| (p.clone(), json!(layers::description(p)))).collect()
}
/// The quick pictures of a model as it is, or these passes of them.
pub fn draw(model: &Model, shots: &[Shot], marks: &[Finding], passes: &[String]) -> Fallible<Picture> {
    let tile = tile(shots, count(shots, passes)?)?;
    if passes.is_empty() { preview::sheet(model, shots, tile, marks) } else { preview::passes(model, shots, tile, marks, passes, &layers::colours) }
}
/// The same of a stored model, with textures. Passes show those of the asset,
/// texel for texel, where a glance at the model is content with small ones.
pub fn made(db: &Db, s: &Session, of: &mut Subject, shots: &[Shot], passes: &[String], out: &mut Value) -> Result<Picture> {
    let (quality, edge) = grade(of.record, passes)?;
    dress(&cache(db, s), of.made, quality, edge)?;
    if !passes.is_empty() {
        out["passes"] = legend(passes);
    }
    draw(&of.made.model, shots, &[], passes).map_err(super::explain)
}
pub fn grade(record: &Record, passes: &[String]) -> Result<(Quality, u32)> {
    Ok(if passes.is_empty() { (Quality::Preview, 1024) } else { (Quality::Final, build::quality(&record.quality)?.texture) })
}

fn canvas(p: &Picture) -> Result<image::RgbaImage> {
    image::RgbaImage::from_raw(p.width, p.height, p.rgba.clone()).context("a preview has the wrong size")
}
fn picture(p: image::RgbaImage) -> Picture {
    Picture { width: p.width(), height: p.height(), rgba: p.into_raw() }
}
/// Put sheets side by side, or above each other when they are wide.
pub fn join(list: &[Picture]) -> Result<Picture> {
    const GAP: u32 = 8;
    ensure!(!list.is_empty(), "no pictures to join");
    let wide = list.iter().all(|p| p.width > p.height * 5 / 4);
    let (w, h) = list.iter().fold((0, 0), |(w, h), p| {
        if wide { (w.max(p.width), h + p.height + GAP) } else { (w + p.width + GAP, h.max(p.height)) }
    });
    let (w, h) = if wide { (w, h - GAP) } else { (w - GAP, h) };
    let mut out = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    let (mut x, mut y) = (0i64, 0i64);
    for p in list {
        image::imageops::replace(&mut out, &canvas(p)?, x, y);
        if wide { y += i64::from(p.height + GAP) } else { x += i64::from(p.width + GAP) }
    }
    Ok(picture(out))
}
/// Small pictures in rows.
pub fn grid(list: &[Picture], columns: usize) -> Result<Picture> {
    let (w, h) = list.iter().fold((0, 0), |(w, h), p| (w.max(p.width), h.max(p.height)));
    let columns = columns.min(list.len()).max(1);
    let rows = list.len().div_ceil(columns);
    let mut out = image::RgbaImage::from_pixel(w * columns as u32, h * rows as u32, image::Rgba([255, 255, 255, 255]));
    for (i, p) in list.iter().enumerate() {
        image::imageops::replace(&mut out, &canvas(p)?, (i % columns) as i64 * i64::from(w), (i / columns) as i64 * i64::from(h));
    }
    Ok(picture(out))
}
fn jpeg(p: &Picture) -> Result<Vec<u8>> {
    let mut image = image::DynamicImage::ImageRgba8(canvas(p)?).to_rgb8();
    loop {
        for quality in [88, 76] {
            let mut out = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), quality).encode_image(&image)?;
            if out.len() <= MAX_THUMBNAIL {
                return Ok(out);
            }
        }
        let (w, h) = (image.width() * 3 / 4, image.height() * 3 / 4);
        ensure!(w > 64 && h > 64, "the preview cannot be made small enough to send");
        image = image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle);
    }
}

/// Keep a picture and hand it over the way `render.capture` does: a file for
/// people at a terminal and a thumbnail that MCP attaches as an image.
pub fn keep(db: &Db, s: &Session, picture: &Picture, about: Value, out: &mut Value) -> Result<()> {
    let png = picture.png().map_err(super::explain)?;
    let item = evidence::retain(db, &s.head, "image/png", &png, about)?;
    let file = format!(".engine/previews/{}.png", item.text("id")?);
    let file = project::local(&db.root, &file)?;
    project::atomic(&file, &png)?;
    let small = evidence::retain(db, &s.head, "image/jpeg", &jpeg(picture)?, json!({"previewOf":item["id"]}))?;
    for (key, value) in [("previews", json!(file)), ("thumbnails", small["id"].clone())] {
        if !out[key].is_array() {
            out[key] = json!([]);
        }
        out[key].as_array_mut().unwrap().push(value);
    }
    Ok(())
}
