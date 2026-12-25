//! Compare a model with a picture of the real thing. Both outlines are drawn
//! equally tall, so the numbers speak about proportion, not about how large
//! the object is in the photograph.
use super::{
    explain,
    graft::unknown,
    outline::{self, Mask},
    pictures,
};
use engine::{
    error::Args,
    evidence, project,
    store::{Db, Session},
};
use anyhow::{Context, Result, ensure};
use glam::{DVec2, DVec3};
use crate::kernel::{
    fault::Fault,
    model::Model,
    photo::Camera,
    preview::{self, Format, Lens, Picture, Shot},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const EDGE: usize = 256;
/// The longer side of each picture that lies over a photograph.
const TILE: u32 = 768;
const MAX_FILE: u64 = 32 * 1024 * 1024;

/// A filled outline cropped to its bounds.
struct Outline {
    /// Width over height.
    aspect: f64,
    /// Row by row from the top, scaled to fill the square both ways.
    fill: Vec<bool>,
}
impl Outline {
    fn crop(width: usize, height: usize, inside: impl Fn(usize, usize) -> bool) -> Option<Self> {
        let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
        for y in 0..height {
            for x in 0..width {
                if inside(x, y) {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                }
            }
        }
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let fill = (0..EDGE * EDGE)
            .map(|i| inside(x0 + (i % EDGE * 2 + 1) * w / (2 * EDGE), y0 + (i / EDGE * 2 + 1) * h / (2 * EDGE)))
            .collect();
        Some(Self { aspect: w as f64 / h as f64, fill })
    }
    /// Filled width at a height, where 1 is the whole object's height.
    fn width(&self, from_top: f64) -> f64 {
        let row = ((from_top * EDGE as f64) as usize).min(EDGE - 1);
        self.fill[row * EDGE..(row + 1) * EDGE].iter().filter(|x| **x).count() as f64 / EDGE as f64 * self.aspect
    }
    /// Height runs from 0 at the top to 1. Across, 0 is the middle.
    fn holds(&self, across: f64, down: f64) -> bool {
        let x = across / self.aspect + 0.5;
        (0. ..1.).contains(&x) && (0. ..1.).contains(&down) && self.fill[(down * EDGE as f64) as usize * EDGE + (x * EDGE as f64) as usize]
    }
}

/// The way right and up on the picture point in model space, as previews
/// draw it.
fn axes(lens: &Lens) -> [DVec3; 2] {
    let [azimuth, elevation] = lens.angles().map(f64::to_radians);
    let ((sa, ca), (se, ce)) = (azimuth.sin_cos(), elevation.sin_cos());
    let up = DVec3::new(-sa * se, ce, ca * se);
    [up.cross(DVec3::new(sa * ce, se, -ca * ce)), up]
}
fn drawn(model: &Model, lens: &Lens, pose: &BTreeMap<String, f64>) -> Option<Outline> {
    const SIDE: usize = 512;
    let [right, up] = axes(lens);
    let mut flat = vec![];
    for (p, m) in model.parts.iter().zip(model.world(pose)) {
        for t in 0..p.solid.triangles.len() {
            flat.push(p.solid.corners(t).map(|c| {
                let c = m.transform_point3(c);
                DVec2::new(c.dot(right), -c.dot(up))
            }));
        }
    }
    let lo = flat.iter().flatten().copied().reduce(DVec2::min)?;
    let hi = flat.iter().flatten().copied().reduce(DVec2::max)?;
    let scale = (SIDE - 1) as f64 / (hi - lo).max_element().max(1e-9);
    let mut fill = vec![false; SIDE * SIDE];
    for t in flat {
        let [a, b, c] = t.map(|p| (p - lo) * scale);
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-9 {
            continue;
        }
        let (min, max) = (a.min(b).min(c), a.max(b).max(c));
        for y in min.y as usize..=(max.y as usize).min(SIDE - 1) {
            for x in min.x as usize..=(max.x as usize).min(SIDE - 1) {
                let p = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                let side = |a: DVec2, b: DVec2| (b - a).perp_dot(p - a) / area;
                // A little slack closes the seams between triangles.
                if side(a, b) >= -0.01 && side(b, c) >= -0.01 && side(c, a) >= -0.01 {
                    fill[y * SIDE + x] = true;
                }
            }
        }
    }
    Outline::crop(SIDE, SIDE, |x, y| fill[y * SIDE + x])
}

/// The outline of the thing in a photograph, and whether it is one to trust:
/// it stands before an even background and does not leave the picture.
fn photographed(image: &image::RgbaImage) -> Option<(Outline, Clean)> {
    let small = shrunk(image, 1024);
    let (w, h) = (small.width() as usize, small.height() as usize);
    let crop = |m: &Mask| Outline::crop(m.width, m.height, |x, y| m.holds(x, y));
    match outline::find(&small, None) {
        Some(m) => {
            let sides = (0..w).filter(|&x| m.holds(x, 0) || m.holds(x, h - 1)).count() + (0..h).filter(|&y| m.holds(0, y) || m.holds(w - 1, y)).count();
            crop(&m).map(|o| (o, if sides * 50 > w + h { Clean::Cut } else { Clean::Yes }))
        }
        // Better a poor outline than none. The answer says what it is worth.
        None => crop(&Mask::new(w, h, |_, _| true)).map(|o| (o, Clean::Busy)),
    }
}
#[derive(PartialEq)]
enum Clean {
    Yes,
    /// The thing leaves the picture.
    Cut,
    Busy,
}
/// At most this many pixels along the longer side.
fn shrunk(image: &image::RgbaImage, most: u32) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    let long = w.max(h);
    if long <= most {
        return image.clone();
    }
    let to = |x: u32| ((f64::from(x) * f64::from(most) / f64::from(long)).round() as u32).max(1);
    image::imageops::resize(image, to(w), to(h), image::imageops::FilterType::Triangle)
}

pub fn read(db: &Db, a: &Value) -> Result<image::RgbaImage> {
    let bytes = match (a.opt("path"), a.opt("artifact")) {
        (Some(path), None) => {
            let given = std::path::Path::new(path);
            let relative = if given.is_absolute() {
                given.strip_prefix(&db.root).ok().and_then(std::path::Path::to_str).context("the reference picture must be inside the project")?
            } else {
                path
            };
            let file = project::local(&db.root, relative)?;
            let size = std::fs::metadata(&file).with_context(|| format!("no reference picture at {relative}"))?.len();
            ensure!(size <= MAX_FILE, "a reference picture may be at most 32 MiB");
            std::fs::read(file)?
        }
        (None, Some(id)) => evidence::bytes(db, &evidence::descriptor(db, id)?)?,
        _ => anyhow::bail!("a photograph needs path, a PNG, JPEG or WebP inside the project, or artifact, an evidence ID"),
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    Ok(reader.decode().context("the reference is not a readable PNG, JPEG or WebP")?.to_rgba8())
}

/// What a reference with a camera asks to be drawn: the view, at the size of
/// the photograph. None without a camera.
pub fn through(db: &Db, model: &Model, a: &Value) -> Result<Option<Shot>> {
    if a.get("camera").is_none() {
        return Ok(None);
    }
    check(a)?;
    let photo = read(db, a)?;
    shot(model, a, &photo).map(Some)
}
fn check(a: &Value) -> Result<()> {
    const FIELDS: &[&str] = &["path", "artifact", "camera", "view", "azimuth", "elevation", "pose"];
    match a.as_object().context("reference must be an object")?.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        Some(k) => Err(explain(unknown("reference_field", k, FIELDS))),
        None => Ok(()),
    }
}
fn shot(model: &Model, a: &Value, photo: &image::RgbaImage) -> Result<Shot> {
    if let Some(k) = ["view", "azimuth", "elevation"].into_iter().find(|k| a.get(*k).is_some()) {
        return Err(explain(Fault::new("bad_view", format!("`{k}` and `camera` both say where the photograph was taken from.")).fix(format!("Leave `{k}` out."))));
    }
    let mut view = a["camera"].clone();
    let own = f64::from(photo.width()) / f64::from(photo.height());
    if let Some(o) = view.as_object_mut() {
        const KNOWN: &[&str] = &["eye", "target", "fov", "roll", "aspect"];
        if let Some(k) = o.keys().find(|k| !KNOWN.contains(&k.as_str())) {
            return Err(explain(unknown("camera_field", k, KNOWN)));
        }
        if let Some(given) = o.get("aspect").and_then(Value::as_f64).filter(|g| !((g / own - 1.).abs() <= 0.01)) {
            return Err(explain(Fault::new("bad_view", format!("The camera belongs to a picture {given:.3} times as wide as it is high, and this photograph is {own:.3} times."))
                .fix("Use the photograph that the camera was found from, or find the camera of this one with model.camera.")));
        }
        let long = photo.width().max(photo.height()).clamp(64, TILE);
        let to = |x: u32| ((f64::from(x) * f64::from(long) / f64::from(photo.width().max(photo.height()))).round() as u32).max(64);
        o.remove("aspect");
        o.insert("size".into(), json!([to(photo.width()), to(photo.height())]));
        if let Some(pose) = a.get("pose") {
            o.insert("pose".into(), pose.clone());
        }
    }
    let mut shots = pictures::shots(model, &json!({"views":[view]}), &[]).map_err(explain)?;
    let mut shot = shots.remove(0);
    shot.label = "model".into();
    Ok(shot)
}

/// The photograph, the model through the same camera, both half and half, and
/// the two outlines, each at the frame of the photograph. `look` is the model
/// as another renderer has it.
fn over(db: &Db, s: &Session, model: &Model, a: &Value, photo: &image::RgbaImage, look: Option<Picture>, out: &mut Value) -> Result<Value> {
    let shot = shot(model, a, photo)?;
    let Some(Format::Pixels(tile)) = shot.format else { anyhow::bail!("the photograph has no size") };
    let quick = || preview::sheet(model, std::slice::from_ref(&shot), tile, &[]).map_err(explain);
    let look = match look {
        Some(p) if [p.width, p.height] == tile => p,
        _ => quick()?,
    };
    let black = preview::silhouette(model, &shot, tile).map_err(explain)?;
    let (w, h) = (tile[0] as usize, tile[1] as usize);
    let ours = Mask::new(w, h, |x, y| black.rgba[(y * w + x) * 4] < 128);
    let own = |x: f64, y: f64| [x / tile[0] as f64 * f64::from(photo.width()), y / tile[1] as f64 * f64::from(photo.height())].map(|v| v.round());
    let small = image::imageops::resize(photo, tile[0], tile[1], image::imageops::FilterType::Triangle);
    let theirs = outline::find(&small, Some(&ours));
    let to = |x: f64, digits: i32| (x * 10f64.powi(digits)).round() / 10f64.powi(digits);
    let round = |x: f64| to(x, 3);
    let mut hints = vec![];
    let mut answer = json!({"view":"camera"});
    let area = ours.count();
    if area == 0 {
        hints.push("The model is not in the frame at all. Check the camera: `target` lies in the middle of the picture, and the model's front is at -Z.".to_owned());
    }
    let (mine, yours) = (ours.edge(), theirs.as_ref().map(Mask::edge).unwrap_or_default());
    if let Some(theirs) = theirs.as_ref().filter(|_| area > 0) {
        answer["overlap"] = json!(round(ours.overlap(theirs)));
        // Pixels of the photograph, and metres at the distance of the target.
        let pixels = f64::from(photo.height()) / f64::from(tile[1]);
        let Lens::Camera(c) = &shot.lens else { anyhow::bail!("the reference has no camera") };
        let metres = 2. * c.eye.distance(c.target) * (c.fov.to_radians() * 0.5).tan() / f64::from(tile[1]);
        if !yours.is_empty() {
            // The outline of the model may go on just outside of the frame.
            // Where that of the photograph does is not known, so nothing is
            // further from it than the frame.
            let there = outline::distances(&yours, &around(model, &shot, c, tile)?);
            let frame = |p: &glam::DVec2| p.x.min(p.y).min(tile[0] as f64 - p.x).min(tile[1] as f64 - p.y);
            let here: Vec<f64> = outline::distances(&mine, &yours).into_iter().zip(&mine).map(|(d, p)| d.min(frame(p))).collect();
            let mean = (there.iter().sum::<f64>() + here.iter().sum::<f64>()) / (there.len() + here.len()) as f64;
            answer["outline"] = json!({"off":to(mean * pixels, 2),"metres":to(mean * metres, 5)});
            let mut all: Vec<(f64, glam::DVec2, bool)> = there.into_iter().zip(&yours).map(|(d, p)| (d, *p, true)).chain(here.into_iter().zip(&mine).map(|(d, p)| (d, *p, false))).collect();
            all.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut worst: Vec<(f64, glam::DVec2, bool)> = vec![];
            let wide = w as f64;
            for one in all.into_iter().filter(|o| o.0 > 1.5) {
                if worst.len() == 3 {
                    break;
                }
                if worst.iter().all(|w| w.1.distance(one.1) > w.0.max(wide * 0.12)) {
                    worst.push(one);
                }
            }
            answer["worst"] = worst
                .iter()
                .map(|(d, p, photo)| {
                    // On the photograph's outline inside the model there is
                    // too much model, and outside of it too little.
                    let inside = if *photo { ours.holds(p.x as usize, p.y as usize) } else { !theirs.holds(p.x as usize, p.y as usize) };
                    json!({"pixel":own(p.x, p.y),"off":to(d * pixels, 1),"metres":to(d * metres, 4),"model":if inside { "too much" } else { "too little" }})
                })
                .collect();
        }
    } else if area > 0 {
        hints.push("The photograph has no even background, so there is no outline to score. Compare the two in the picture that is half and half.".into());
    }

    let plain = |i: image::RgbaImage| Picture { width: i.width(), height: i.height(), rgba: i.into_raw() };
    let picture = plain(small);
    let mut half = Picture { rgba: picture.rgba.iter().zip(&look.rgba).map(|(a, b)| ((u16::from(*a) + u16::from(*b)) / 2) as u8).collect(), ..tiled(&look) };
    let mut ink = |list: &[glam::DVec2], c: [u8; 3]| {
        for p in list {
            let i = (p.y as usize * w + p.x as usize) * 4;
            half.rgba[i..i + 3].copy_from_slice(&c);
        }
    };
    ink(&yours, [240, 130, 20]);
    ink(&mine, [40, 110, 230]);
    let mut tiles = vec![picture, look, half];
    if let Some(theirs) = &theirs {
        let mut lap = tiled(&tiles[0]);
        lap.rgba = ours.fill.iter().zip(&theirs.fill).flat_map(|p| lapped(*p.0, *p.1)).collect();
        tiles.push(lap);
    }
    // Two rows, or one if they are tall and narrow.
    let columns = if tiles.len() == 4 && tile[0] * 2 >= tile[1] { 2 } else { tiles.len() };
    pictures::keep(db, s, &pictures::grid(&tiles, columns)?, json!({"reference":a}), out)?;
    answer["hints"] = json!(hints);
    answer["picture"] = json!(if theirs.is_some() {
        "photograph, model, both half and half with their outlines (orange the photograph's, blue the model's), outlines filled (orange is missing, blue is extra)"
    } else {
        "photograph, model, both half and half with the model's outline"
    });
    Ok(answer)
}
/// The model's outline in the frame and as far again as half of it on every
/// side, in the pixels of the frame.
fn around(model: &Model, shot: &Shot, camera: &Camera, tile: [u32; 2]) -> Result<Vec<glam::DVec2>> {
    let fov = 2. * (2. * (camera.fov.to_radians() * 0.5).tan()).atan().to_degrees();
    let shot = Shot { lens: Lens::Camera(Camera { fov, ..*camera }), ..shot.clone() };
    let wide = tile.map(|x| x * 2);
    let black = preview::silhouette(model, &shot, wide).map_err(explain)?;
    let all = Mask::new(wide[0] as usize, wide[1] as usize, |x, y| black.rgba[(y * wide[0] as usize + x) * 4] < 128);
    let aside = glam::DVec2::new(f64::from(tile[0]), f64::from(tile[1])) * 0.5;
    Ok(all.edge().into_iter().map(|p| p - aside).collect())
}
fn tiled(p: &Picture) -> Picture {
    Picture { width: p.width, height: p.height, rgba: vec![] }
}
/// Orange is missing from the model, blue is too much of it.
fn lapped(ours: bool, theirs: bool) -> [u8; 4] {
    match (ours, theirs) {
        (true, true) => [150, 150, 150, 255],
        (true, false) => [40, 110, 230, 255],
        (false, true) => [240, 130, 20, 255],
        _ => [255, 255, 255, 255],
    }
}

/// Score the outline and keep a sheet with the reference, the same view of
/// the model, and both outlines over each other.
pub fn compare(db: &Db, s: &Session, model: &Model, a: &Value, look: Option<Picture>, out: &mut Value) -> Result<Value> {
    check(a)?;
    let photo = read(db, a)?;
    if a.get("camera").is_some() {
        return over(db, s, model, a, &photo, look, out);
    }
    let mut view = json!({"view":a.opt("view").unwrap_or("front")});
    for key in ["azimuth", "elevation", "pose"] {
        if let Some(v) = a.get(key) {
            view[key] = v.clone();
        }
    }
    let shots = pictures::shots(model, &json!({"views":[view]}), &[]).map_err(explain)?;
    let (theirs, clean) = photographed(&photo).context("the reference picture is empty")?;
    let ours = drawn(model, &shots[0].lens, &shots[0].pose).context("the model has nothing to compare")?;

    let overlap = overlap(&ours, &theirs);
    let round = |x: f64| (x * 1000.).round() / 1000.;
    let mut hints = vec![];
    let off = ours.aspect / theirs.aspect - 1.;
    if off.abs() > 0.04 {
        hints.push(format!(
            "The model is {:.0}% too {} for its height.",
            off.abs() * 100.,
            if off > 0. { "wide" } else { "narrow" }
        ));
    }
    let mut widths = vec![];
    for i in 0..5 {
        let from_top = 0.1 + 0.2 * f64::from(i);
        let (o, t) = (ours.width(from_top), theirs.width(from_top));
        widths.push(json!([round(1. - from_top), round(o), round(t)]));
        if (o - t).abs() > 0.04 * theirs.aspect.max(1.) {
            hints.push(format!("At {:.0}% of its height the model is {:.2} wide, the reference {:.2}.", (1. - from_top) * 100., o, t));
        }
    }
    if clean != Clean::Yes {
        // Proportions of an outline that is not whole mislead.
        hints.clear();
    }
    match clean {
        Clean::Yes => {}
        Clean::Cut => hints.push("The photograph does not show all of the thing, so this score says little. Find where it was taken from with model.camera and give that as `camera`: then only what the frame shows is compared.".into()),
        Clean::Busy => hints.push("The photograph has no even background, so there is no outline and the score says nothing. Give `camera`, from model.camera, to see both over each other, or use a picture on a plain or transparent background.".into()),
    }

    let tall = 480u32;
    let shrink = image::imageops::resize(
        &photo,
        (u64::from(photo.width()) * u64::from(tall) / u64::from(photo.height().max(1))).clamp(1, 960) as u32,
        tall,
        image::imageops::FilterType::Triangle,
    );
    let mut card = image::RgbaImage::from_pixel(shrink.width(), tall, image::Rgba([255, 255, 255, 255]));
    image::imageops::overlay(&mut card, &shrink, 0, 0);
    let look = preview::sheet(model, &shots, [tall, tall], &[]).map_err(explain)?;
    const MARGIN: f64 = 24.;
    let scale = (f64::from(tall) - 2. * MARGIN).min(912. / theirs.aspect.max(ours.aspect));
    let wide = (scale * theirs.aspect.max(ours.aspect) + 2. * MARGIN) as u32;
    let lap = image::RgbaImage::from_fn(wide, tall, |x, y| {
        let x = (f64::from(x) + 0.5 - f64::from(wide) / 2.) / scale;
        let y = (f64::from(y) + 0.5 - f64::from(tall) / 2.) / scale + 0.5;
        image::Rgba(lapped(ours.holds(x, y), theirs.holds(x, y)))
    });
    let plain = |i: image::RgbaImage| Picture { width: i.width(), height: i.height(), rgba: i.into_raw() };
    let sheet = pictures::join(&[plain(card), look, plain(lap)])?;
    pictures::keep(db, s, &sheet, json!({"reference":a}), out)?;
    Ok(json!({"view":shots[0].label,"overlap":round(overlap),
        "aspect":{"model":round(ours.aspect),"reference":round(theirs.aspect)},
        "widths":{"columns":["height","model","reference"],"unit":"object height","rows":widths},"hints":hints,
        "picture":"reference, model, outlines (orange is missing, blue is extra)"}))
}
/// Shared area over covered area, 1 for the same outline.
fn overlap(a: &Outline, b: &Outline) -> f64 {
    const ROWS: usize = 200;
    let across = a.aspect.max(b.aspect);
    let columns = ((across * ROWS as f64) as usize).clamp(8, 4000);
    let (mut both, mut either) = (0usize, 0usize);
    for y in 0..ROWS {
        for x in 0..columns {
            let at = (((x as f64 + 0.5) / columns as f64 - 0.5) * across, (y as f64 + 0.5) / ROWS as f64);
            let (p, q) = (a.holds(at.0, at.1), b.holds(at.0, at.1));
            both += usize::from(p && q);
            either += usize::from(p || q);
        }
    }
    both as f64 / either.max(1) as f64
}
