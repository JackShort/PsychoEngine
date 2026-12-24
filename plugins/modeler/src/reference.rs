//! Compare a model with a picture of the real thing. Both outlines are drawn
//! equally tall, so the numbers speak about proportion, not about how large
//! the object is in the photograph.
use super::{explain, graft::unknown, pictures};
use engine::{
    error::Args,
    evidence, project,
    store::{Db, Session},
};
use anyhow::{Context, Result, ensure};
use glam::{DVec2, DVec3};
use crate::kernel::{
    model::Model,
    preview::{Lens, Picture},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const EDGE: usize = 256;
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

/// Find the object in a picture: by transparency, or by an even background.
fn photographed(image: &image::RgbaImage) -> Option<(Outline, bool)> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let at = |x: usize, y: usize| image.get_pixel(x as u32, y as u32).0;
    let clear = image.pixels().filter(|p| p.0[3] < 128).count();
    if clear * 100 > w * h {
        return Outline::crop(w, h, |x, y| at(x, y)[3] >= 128).map(|o| (o, true));
    }
    let mut border = vec![];
    for x in 0..w {
        border.extend([at(x, 0), at(x, h - 1)]);
    }
    for y in 0..h {
        border.extend([at(0, y), at(w - 1, y)]);
    }
    let middle: [u8; 3] = std::array::from_fn(|c| {
        let mut v: Vec<u8> = border.iter().map(|p| p[c]).collect();
        v.sort_unstable();
        v[v.len() / 2]
    });
    let far = |p: [u8; 4]| (0..3).map(|c| p[c].abs_diff(middle[c])).max().unwrap_or(0);
    let even = border.iter().filter(|p| far(**p) < 24).count() * 10 >= border.len() * 9;
    Outline::crop(w, h, |x, y| far(at(x, y)) > 30).map(|o| (o, even))
}

fn read(db: &Db, a: &Value) -> Result<image::RgbaImage> {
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
        _ => anyhow::bail!("reference needs path, a PNG, JPEG or WebP inside the project, or artifact, an evidence ID"),
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    Ok(reader.decode().context("the reference is not a readable PNG, JPEG or WebP")?.to_rgba8())
}

/// Score the outline and keep a sheet with the reference, the same view of
/// the model, and both outlines over each other.
pub fn compare(db: &Db, s: &Session, model: &Model, a: &Value, out: &mut Value) -> Result<Value> {
    const FIELDS: &[&str] = &["path", "artifact", "view", "azimuth", "elevation", "pose"];
    if let Some(k) = a.as_object().context("reference must be an object")?.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(explain(unknown("reference_field", k, FIELDS)));
    }
    let photo = read(db, a)?;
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
    if !clean {
        hints.push("The reference has a busy background, so the score is unreliable. Use a picture on a plain or transparent background.".into());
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
    let look = crate::kernel::preview::sheet(model, &shots, [tall, tall], &[]).map_err(explain)?;
    // Orange is missing from the model, blue is too much of it.
    const MARGIN: f64 = 24.;
    let scale = (f64::from(tall) - 2. * MARGIN).min(912. / theirs.aspect.max(ours.aspect));
    let wide = (scale * theirs.aspect.max(ours.aspect) + 2. * MARGIN) as u32;
    let lap = image::RgbaImage::from_fn(wide, tall, |x, y| {
        let x = (f64::from(x) + 0.5 - f64::from(wide) / 2.) / scale;
        let y = (f64::from(y) + 0.5 - f64::from(tall) / 2.) / scale + 0.5;
        image::Rgba(match (ours.holds(x, y), theirs.holds(x, y)) {
            (true, true) => [150, 150, 150, 255],
            (true, false) => [40, 110, 230, 255],
            (false, true) => [240, 130, 20, 255],
            _ => [255, 255, 255, 255],
        })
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
