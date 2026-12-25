//! `model.camera`: where a photograph was taken from, so that pictures of the
//! model can be taken from there too.
use super::{explain, graft::unknown, pictures, reference, stored};
use crate::kernel::{
    fault::Fault,
    model::Model,
    photo::{self, Coords, Length, Problem, Rim, Spot},
    preview::{self, Mark, Picture},
};
use anyhow::{Context, Result, ensure};
use engine::{
    error::{self, Args},
    store::{self, Db, Session},
};
use glam::{DVec2, DVec3};
use serde_json::{Value, json};

/// The longest side of the picture that comes back.
const SHOWN: f64 = 1024.;

fn bad(message: String, fix: &str) -> anyhow::Error {
    explain(Fault::new("bad_photo", message).fix(fix))
}
fn fields(value: &Value, what: &str, known: &[&str]) -> Result<()> {
    let object = value.as_object().with_context(|| format!("each entry of {what} must be an object"))?;
    object.keys().find(|k| !known.contains(&k.as_str())).map_or(Ok(()), |k| Err(explain(unknown("field", k, known))))
}
fn pixel(value: &Value, what: &str) -> Result<DVec2> {
    serde_json::from_value::<[f64; 2]>(value.clone()).map(DVec2::from).map_err(|_| bad(format!("{what} has no usable place in the picture."), "[x, y] in pixels from the top left corner, such as [412, 96]."))
}
fn round(x: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    let x = (x * k).round() / k;
    if x == 0. { 0. } else { x }
}
fn place(v: DVec3) -> Value {
    json!(v.to_array().map(|x| round(x, 6)))
}

/// The camera as `views` and `reference` take it.
fn shown(c: &photo::Camera, size: DVec2) -> Value {
    json!({"eye":place(c.eye),"target":place(c.target),"fov":round(c.fov, 4),"roll":round(c.roll, 4),"aspect":round(size.x / size.y, 5)})
}

pub fn camera(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let photo = if a.get("path").is_some() || a.get("artifact").is_some() { Some(reference::read(db, a)?) } else { None };
    let given = match a.get("size") {
        Some(v) => Some(serde_json::from_value::<[u32; 2]>(v.clone()).map(|s| DVec2::from(s.map(f64::from))).map_err(|_| bad("`size` is not usable.".into(), "[width, height] of the picture in which the pixels were counted, such as [1024, 768]."))?),
        None => None,
    };
    let size = match (&photo, given) {
        (None, Some(size)) => size,
        (Some(p), None) => DVec2::new(p.width().into(), p.height().into()),
        (Some(p), Some(size)) => {
            // Somebody may have looked at a smaller copy.
            let own = f64::from(p.width()) / f64::from(p.height());
            let off = size.x / size.y / own - 1.;
            if !(off.abs() <= 0.01) {
                return Err(bad(
                    format!("`size` has other proportions than the photograph, which is {} by {} pixels.", p.width(), p.height()),
                    "Give the size at which the pixels were counted, of the whole photograph, or leave `size` out if it was the original.",
                ));
            }
            size
        }
        (None, None) => return Err(bad("There is no photograph.".into(), "Give `path`, a picture inside the project, or `size`, its width and height in pixels.")),
    };
    let model = a.opt("id").map(|id| known(db, s, a, error::id(id)?)).transpose()?;
    let coords = |v: &Value, what: &str| -> Result<Coords> {
        if let Some(name) = v.as_str() {
            let model = model.as_ref().ok_or_else(|| bad(format!("{what} is at `{name}`, but no model was named."), "Give `id`, the model that has this socket, part or surface, or write [x, y, z] in metres."))?;
            return Ok(preview::place(model, name).map_err(explain)?.to_array().map(Some));
        }
        serde_json::from_value::<Coords>(v.clone()).map_err(|_| bad(format!("{what} has no usable place on the model."), "`at` is [x, y, z] in metres, where null stands for a number to be found, or the name of a socket, part or surface with `id`."))
    };
    let list = |k: &str| -> Result<Vec<Value>> { a.get(k).map_or(Ok(vec![]), |v| v.as_array().cloned().with_context(|| format!("{k} must be a list"))) };

    let mut names = vec![];
    let mut problem = Problem { size, fov: a.get("fov").map(|v| v.as_f64().context("fov must be a number of degrees")).transpose()?, ..Problem::default() };
    for (i, v) in list("points")?.iter().enumerate() {
        fields(v, "points", &["pixel", "at", "name"])?;
        let name = v.opt("name").or_else(|| v.opt("at")).map_or_else(|| (i + 1).to_string(), str::to_owned);
        let what = format!("Point {name}");
        problem.spots.push(Spot { pixel: pixel(&v["pixel"], &what)?, at: coords(&v["at"], &what)? });
        names.push(name);
    }
    for (i, v) in list("circles")?.iter().enumerate() {
        fields(v, "circles", &["center", "axis", "radius", "on"])?;
        let what = format!("Circle {}", i + 1);
        let axis = match v["axis"].as_str() {
            Some("x") => DVec3::X,
            Some("z") => DVec3::Z,
            None if v["axis"].is_null() => DVec3::Y,
            Some("y") => DVec3::Y,
            _ => serde_json::from_value::<[f64; 3]>(v["axis"].clone()).map(DVec3::from).map_err(|_| bad(format!("{what} has no usable axis."), "\"x\", \"y\", \"z\" or a direction such as [0, 1, 0.2]."))?,
        };
        let radius = match &v["radius"] {
            Value::Null => None,
            r => Some(r.as_f64().ok_or_else(|| bad(format!("{what} has a radius that is no number."), "Metres, or leave it out to have it found."))?),
        };
        let on = v["on"].as_array().ok_or_else(|| bad(format!("{what} has no points in the picture."), "Give `on`, five or more [x, y] along the rim."))?;
        problem.rims.push(Rim { center: coords(&v["center"], &what)?, axis, radius, on: on.iter().map(|p| pixel(p, &what)).collect::<Result<_>>()? });
    }
    for v in list("lengths")? {
        fields(&v, "lengths", &["between", "length"])?;
        let ends = v["between"].as_array().filter(|e| e.len() == 2).ok_or_else(|| bad("A length needs the two points it lies between.".into(), "{\"between\": [\"foot\", \"top\"], \"length\": 0.8}"))?;
        let find = |e: &Value| {
            let name = e.as_str().map(str::to_owned).or_else(|| e.as_u64().map(|n| n.to_string())).unwrap_or_default();
            let at = names.iter().position(|n| *n == name).or_else(|| name.parse::<usize>().ok().filter(|n| (1..=names.len()).contains(n)).map(|n| n - 1));
            at.ok_or_else(|| bad(format!("A length names the point {e}, and there is none."), "Use the `name` of a point, or its number in the list, from 1."))
        };
        problem.lengths.push(Length { between: [find(&ends[0])?, find(&ends[1])?], metres: v["length"].as_f64().context("length must be a number of metres")? });
    }
    if problem.spots.is_empty() && problem.rims.is_empty() {
        return Err(bad("Nothing says what is where in the picture.".into(), "Give `points: [{pixel: [412, 96], at: [0, 0.5, 0]}, …]`, six or more that do not lie in one plane, or circles."));
    }
    let found = photo::solve(&problem).map_err(explain)?;
    answer(db, s, photo, &problem, &names, &found)
}

fn known(db: &Db, s: &Session, a: &Value, id: &str) -> Result<Model> {
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    Ok(super::rebuild(db, s, &stored(&p, id, rev)?)?.model)
}

fn answer(db: &Db, s: &Session, photo: Option<image::RgbaImage>, p: &Problem, names: &[String], found: &photo::Solution) -> Result<Value> {
    let free = |c: &Coords| c.iter().any(Option::is_none);
    let points: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut row = json!({"name":name,"off":round(found.spots[i], 2)});
            if free(&p.spots[i].at) {
                row["at"] = place(found.places[i]);
            }
            row
        })
        .collect();
    let mut out = json!({
        "camera":shown(&found.camera, p.size),
        "settled":found.open.is_none(),
        "off":round(found.mean, 2),
        "points":points,
        // A slip of a pixel in each point moves the answer this far.
        "mayBeOff":{"eye":round(found.play[0].min(1e3) * found.camera.eye.distance(found.camera.target), 4),"fov":round(found.play[1].min(150.), 2)},
    });
    if let Some(why) = &found.open {
        out["why"] = json!(why);
    }
    if let Some(r) = &found.rival {
        out["rival"] = shown(r, p.size);
    }
    if !p.rims.is_empty() {
        out["circles"] = p
            .rims
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut row = json!({"off":round(found.rims[i][0], 2),"worst":round(found.rims[i][1], 2)});
                if free(&r.center) {
                    row["center"] = place(found.centers[i].0);
                }
                if r.radius.is_none() {
                    row["radius"] = json!(round(found.centers[i].1, 6));
                }
                row
            })
            .collect();
    }
    if !p.lengths.is_empty() {
        out["lengths"] = found.lengths.iter().map(|l| json!({"off":round(*l, 5)})).collect();
    }
    let mut hints = vec![];
    if let Some((i, rest)) = found.odd {
        hints.push(format!("Point {} does not go with the others. Without it they are {rest:.1} pixels off. Check its pixel and its place.", names[i]));
    }
    if found.turned {
        hints.push("Circles on one axis look the same from all around, so the camera was put in front of them. Add one point beside the axis if the thing has a side.".into());
    }
    if !hints.is_empty() {
        out["hints"] = json!(hints);
    }
    if let Some(photo) = photo {
        let own = DVec2::new(photo.width().into(), photo.height().into());
        let to = own * (SHOWN / own.max_element()).min(1.);
        let small = preview::resize(&Picture { width: photo.width(), height: photo.height(), rgba: photo.into_raw() }, to.x.round().max(1.) as u32, to.y.round().max(1.) as u32);
        let k = to / p.size;
        let mut marks: Vec<Mark> = p.spots.iter().zip(names).zip(&found.seen).map(|((s, n), q)| Mark { label: n.clone(), given: s.pixel * k, seen: Some(*q * k) }).collect();
        marks.extend(p.rims.iter().flat_map(|r| &r.on).map(|q| Mark { label: String::new(), given: *q * k, seen: None }));
        let curves: Vec<Vec<DVec2>> = found.ellipses.iter().map(|e| e.iter().map(|q| *q * k).collect()).collect();
        pictures::keep(db, s, &preview::marked(&small, &marks, &curves), json!({"camera":out["camera"]}), &mut out)?;
        out["picture"] = json!("orange crosses: what was given. Blue rings and curves: where the camera sees them");
    }
    ensure!(found.camera.eye.is_finite() && found.camera.fov.is_finite(), "the camera could not be found");
    Ok(out)
}
