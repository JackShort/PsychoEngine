//! The two that `model.compare` looks at, and their pictures: both from the
//! same places in one sheet, with a map of the distance between them.
use super::{
    explain, game,
    game::Look as By,
    mesh, pictures, shared,
};
use anyhow::{Context, Result, ensure};
use art::visual::{Finish, Imported};
use crate::kernel::{
    compare::Report,
    fault::Fault,
    mesh::{Mesh, Piece, Set},
    preview::{self, Figure, Heat, Look, Picture, Plan, Shot, Skin},
};
use engine::{
    assets,
    image::{Image, measure},
    preview::stills,
    project,
    store::{Db, Session, check_active, token},
};
use glam::{DAffine3, DVec3, Vec2, Vec3};
use pe_importers::model::pipeline::prep;
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Instant};
use world::{Asset, Project};

/// Where a model that is stored comes from.
pub struct Stored {
    pub project: Project,
    pub id: String,
    pub asset: Asset,
    pub bytes: Vec<u8>,
    pub level: usize,
    /// The project's materials that it wears.
    worn: BTreeSet<String>,
}
pub struct Side {
    pub name: String,
    pub set: Set,
    skin: Skin,
    /// It wears maps that were baked for it.
    pub baked: bool,
    /// None for lists of numbers.
    pub stored: Option<Stored>,
}
impl Side {
    pub fn stored(project: Project, id: &str, level: usize, asset: Asset, bytes: Vec<u8>, model: &Imported) -> Result<Self> {
        let list: Vec<Finish> = model.model.pieces.iter().map(|p| p.material_at(level).clone()).collect();
        let baked = level > 0 && model.model.pieces.iter().any(|p| p.level_materials.get(level - 1).is_some_and(Option::is_some));
        let worn = list.iter().filter_map(|f| f.material_ref.clone()).collect();
        let skin = skin(&project, list, prep::Swatches::read(&asset, &bytes)?);
        let set = mesh::read(model, level)?.set;
        let name = if level > 0 { format!("{id} level {level}") } else { id.to_owned() };
        Ok(Self { name, set, skin, baked, stored: Some(Stored { project, id: id.to_owned(), asset, bytes, level, worn }) })
    }
    pub fn numbers(name: &str, mesh: Mesh) -> Self {
        let count = mesh.materials.iter().max().map_or(1, |m| m + 1);
        let set = Set { materials: (0..count).map(|m| format!("material {m}")).collect(), pieces: vec![Piece { name: "mesh".into(), place: Default::default(), mesh }], joints: vec![] };
        let clay = Look { color: Vec3::splat(0.45), metal: 0., roughness: 0.6, glow: Vec3::ZERO, opacity: 1. };
        Self { name: name.into(), set, skin: Arc::new(move |_, _, [r, g, b, _]| Look { color: clay.color * Vec3::new(r, g, b), ..clay }), baked: false, stored: None }
    }
}
impl Side {
    /// Several as one, each with its own materials.
    pub fn joined(mut list: Vec<Self>) -> Self {
        if list.len() == 1 {
            return list.remove(0);
        }
        let mut set = Set::default();
        let mut first = vec![];
        for s in &list {
            let from = set.materials.len() as u32;
            first.push(from);
            set.materials.extend(s.set.materials.iter().cloned());
            // Weights name the joints of their own model, and at rest nothing
            // depends on them.
            let mut pieces = s.set.pieces.clone();
            for m in pieces.iter_mut().map(|p| &mut p.mesh) {
                m.materials = (0..m.triangles.len()).map(|t| m.material(t) + from).collect();
                m.joints.clear();
                m.weights.clear();
            }
            set.pieces.extend(pieces);
        }
        let name = list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" + ");
        let skins: Vec<Skin> = list.into_iter().map(|s| s.skin).collect();
        let skin: Skin = Arc::new(move |m, uv, tint| {
            let k = first.partition_point(|f| *f <= m) - 1;
            skins[k](m - first[k], uv, tint)
        });
        Self { name, set, skin, baked: false, stored: None }
    }
}
/// A look for every place from small copies of the textures.
fn skin(p: &Project, list: Vec<Finish>, swatches: Option<prep::Swatches>) -> Skin {
    let theirs: Vec<Option<Look>> = list.iter().map(|f| shared::stand_in(p, f.material_ref.as_deref()?)).collect();
    // As the shaders read colours.
    let square = |x: [f32; 3]| Vec3::from_array(x.map(|c| c * c));
    Arc::new(move |m, uv: Vec2, tint| {
        let m = m as usize;
        let Some(f) = list.get(m) else { return Look { color: Vec3::ONE, metal: 0., roughness: 0.55, glow: Vec3::ZERO, opacity: 1. } };
        let tint = square([tint[0], tint[1], tint[2]]);
        if let Some(look) = theirs[m] {
            return Look { color: look.color * tint, ..look };
        }
        let mut out = Look {
            color: Vec3::new(f.color[0], f.color[1], f.color[2]) * tint,
            metal: f.metallic,
            roughness: f.roughness,
            glow: Vec3::from_array(f.glow) * f.emissive_average.map_or(Vec3::ONE, Vec3::from_array),
            // Glass keeps its edges in sight.
            opacity: if f.blend { f.color[3].clamp(0.1, 1.) } else { 1. },
        };
        if let (Some(maps), Some(slot)) = (&swatches, f.texture) {
            let (color, response) = maps.at(slot, (uv * f.repeat).to_array());
            let part = |c: u8| f32::from(c) / 255.;
            out.color *= square([part(color[0]), part(color[1]), part(color[2])]);
            out.roughness *= part(response[2]);
            out.metal *= part(response[3]);
        }
        out
    })
}

/// Rows without `views`: a quick turn, and the place that is worst.
const STANDARD: &[&str] = &["hero", "front", "right"];
const MOST: usize = 8;
fn edge(rows: usize) -> u32 {
    if rows <= 1 { 480 } else if rows <= 4 { 400 } else { 320 }
}

/// Draw both. Nothing if `views` is an empty list.
pub fn draw(db: &Db, s: &Session, sides: [&Side; 2], report: &Report, a: &Value, watch: game::Watch, out: &mut Value) -> Result<()> {
    let look = game::wanted(a)?;
    if a["views"].as_array().is_some_and(Vec::is_empty) {
        return Ok(());
    }
    let clock = Instant::now();
    let [high, low] = sides.map(|s| Figure::new(s.name.clone(), &s.set, s.skin.clone()));
    let mut shots = pictures::shots(&high.model, a, STANDARD).map_err(explain)?;
    // The worst place that shows, or the worst of all if none shows.
    let far = &report.surface;
    let (worst, most) = if far.visible.max > 0. { (&far.visible_worst, far.visible.max) } else { (&far.worst, far.hausdorff) };
    let size = high.model.bounds().map_or(1., |b| b.size().length());
    if a.get("views").is_none() && most > size * 1e-5 {
        shots.push(preview::worst_place([&high, &low], worst));
    }
    ensure!(shots.len() <= MOST, "{} views in one comparison. The limit is {MOST}, each with three pictures", shots.len());
    let top = match a.get("heatTo") {
        Some(v) => v.as_f64().filter(|x| (1e-6..=1e4).contains(x)).context("heatTo is the distance in metres at the dark end of the map, such as 0.01")?,
        // What nearly all places stay below. The few beyond it are as dark.
        None => Heat::up_to(far.visible.p99.max(far.visible.max * 0.1), None).top,
    };
    let heat = Heat { top, worst: (most > size * 1e-5).then_some(worst.at) };
    let tile = [edge(shots.len()); 2];
    let mut used = "quick";
    let quick = || preview::pair([&high, &low], &shots, tile, &heat).map_err(explain);
    let sheet = match &look {
        None => quick()?,
        Some(by) => {
            let plan = preview::plan(&high.model, &shots, tile).map_err(explain)?;
            let mut stopped = false;
            let mut heard = |v: &Value| watch(v).inspect_err(|_| stopped = true);
            match real(db, s, sides, &plan, by, &mut heard) {
                Ok((tiles, mut about)) => {
                    used = by.name();
                    about["ms"] = json!(clock.elapsed().as_millis() as u64);
                    out["differences"] = differences([&high, &low], &shots, &plan, &tiles)?;
                    out[used] = about;
                    preview::real_pair([&high, &low], &shots, &plan, tiles, &heat).map_err(explain)?
                }
                Err(e) if stopped || check_active(&db.sql, s).is_err() => return Err(e),
                Err(e) => {
                    out[by.name()] = game::missing(&e, "These are the quick pictures. The native player drew nothing.");
                    quick()?
                }
            }
        }
    };
    if look.is_some() {
        out["look"] = json!(used);
    }
    out["heat"] = json!({"from":0,"to":top,"unit":"m","marks":if heat.worst.is_some() { json!("1 is the worst place") } else { Value::Null }});
    let about = json!({"operation":"model.compare","high":sides[0].name,"low":sides[1].name,"look":used,"views":shots.iter().map(|s| &s.label).collect::<Vec<_>>()});
    pictures::keep(db, s, &sheet, about, out)
}
/// Only the pixels that count, in one row.
fn picked(p: &Image, shown: &[bool]) -> Image {
    let pixels: Vec<[u8; 4]> = p.pixels.iter().zip(shown).filter(|(_, s)| **s).map(|(p, _)| *p).collect();
    Image { w: pixels.len() as u32, h: 1, pixels }
}
/// What changed in each picture, only where a model is.
fn differences(figures: [&Figure; 2], shots: &[Shot], plan: &Plan, tiles: &[Vec<Picture>; 2]) -> Result<Value> {
    let image = |p: &Picture| Image { w: p.width, h: p.height, pixels: p.rgba.as_chunks::<4>().0.to_vec() };
    let round = |v: Option<f64>, d: i32| v.map(|x| (x * 10f64.powi(d)).round() / 10f64.powi(d));
    let mut out = vec![];
    for (i, shot) in shots.iter().enumerate() {
        let (a, b) = (image(&tiles[0][i]), image(&tiles[1][i]));
        let shown = preview::covered(figures, shot, plan, i).map_err(explain)?;
        let (x, y) = (picked(&a, &shown), picked(&b, &shown));
        ensure!(x.w > 0, "nothing of the model is in the picture");
        let codes = measure::codes(&x, &y, measure::all(&x));
        let (p, q) = (measure::tone(&x, measure::all(&x)), measure::tone(&y, measure::all(&y)));
        let stops = (p.light > 1e-5 && q.light > 1e-5).then(|| (q.light / p.light).log2());
        out.push(json!({"view":shot.label,"ssim":round(measure::ssim(&a, &b, measure::all(&a), Some(&shown)), 4),"psnr":round(codes.psnr(), 1),"p99":codes.p99,"exposureStops":round(stops, 3)}));
    }
    Ok(json!(out))
}

/// Each of the two alone on the stage, through the same cameras.
fn real(db: &Db, s: &Session, sides: [&Side; 2], plan: &Plan, by: &By, watch: game::Watch) -> Result<([Vec<Picture>; 2], Value)> {
    let trace = game::ready(by)?;
    let mut both = vec![];
    let (mut traces, mut done, all) = (vec![], 0, plan.eyes.len() * 2);
    for side in sides {
        let Some(from) = &side.stored else {
            return Err(explain(Fault::new("not_stored", format!("`{}` is a list of numbers, and the game draws only models that the project has.", side.name)).fix("Make an asset of it with model.mesh first, or leave `look` out.")));
        };
        let scratch = game::Scratch::new(project::local(&db.root, &format!(".engine/work/{}", token(&db.sql, "look")?))?)?;
        // One level alone, or the distance would choose.
        let bytes = prep::levels::only(&from.asset, &from.bytes, from.level)?;
        let digest = world::digest(&bytes);
        let mut asset = Asset { digest: digest.clone(), format: "model".into(), source: assets::source_name(&digest, "model"), bytes: bytes.len(), ..from.asset.clone() };
        asset.settings["clustered"] = json!(false);
        assets::persist(&scratch.0, &digest, &bytes)?;
        for (_, surface) in game::surfaces(&from.project, &from.worn) {
            assets::persist(&scratch.0, &surface.digest, &assets::bytes(&db.root, surface)?)?;
        }
        let bounds = plan.stands[0].bounds;
        let (low, middle) = (bounds.min, bounds.center());
        let mut tiles: Vec<Option<Picture>> = plan.eyes.iter().map(|_| None).collect();
        for under in [false, true] {
            let seen: Vec<usize> = (0..plan.eyes.len()).filter(|&i| plan.eyes[i].under() == under).collect();
            if seen.is_empty() {
                continue;
            }
            let at = DVec3::new(-middle.x, if under { game::ALOFT } else { 0. } - low.y, -middle.z);
            let stage = game::bare(&from.project, &from.id, &asset, &from.worn, &[(DAffine3::IDENTITY, u32::MAX)], None, at)?;
            let cameras: Vec<Value> = seen.iter().map(|&i| game::camera(&plan.eyes[i], at)).collect();
            let mut heard = |progress: &Value| {
                let mut told = progress.clone();
                told["pictures"] = json!({"done":done,"of":all});
                watch(&told)
            };
            let drawn = stills(db, s, &stage, &scratch.0, plan.tile, &cameras, trace, &[], &mut heard)?;
            done += cameras.len();
            traces.extend(drawn.about["pathTrace"].as_array().into_iter().flatten().cloned());
            for (i, p) in seen.into_iter().zip(drawn.images) {
                tiles[i] = Some(Picture { width: p.width(), height: p.height(), rgba: p.into_raw() });
            }
        }
        both.push(tiles.into_iter().flatten().collect::<Vec<_>>());
    }
    let mut about = json!({"renderer":if trace.is_some() { "path tracer of the native player" } else { "native player" }});
    if let Some(options) = trace {
        ensure!(traces.len() == all, "this player cannot trace pictures. Build one as new as the engine");
        game::report(&mut about, &traces, options);
    }
    let [a, b] = <[Vec<Picture>; 2]>::try_from(both).ok().context("two sides")?;
    Ok(([a, b], about))
}
/// Poses and parts apart would each need a stage of their own.
pub fn still(a: &Value) -> Result<()> {
    let moved = a["views"].as_array().into_iter().flatten().any(|v| ["pose", "clip", "focus"].iter().any(|k| v.get(*k).is_some_and(|v| !v.is_object() || *k != "focus")));
    if game::wanted(a)?.is_some() && moved {
        return Err(explain(Fault::new("quick_only", "`look` in a comparison shows both models whole and at rest.").fix("Leave `look` out for poses and single parts, or focus on a place: {\"focus\": {\"at\": [0, 0.5, 0], \"size\": 0.2}}.")));
    }
    Ok(())
}

/// Structural similarity and signal to noise in decibels of both from the
/// `views`, where they are so many pixels from corner to corner. The quick
/// pictures say it on any machine.
#[cfg(test)]
pub fn alike(sides: [&Side; 2], views: &[crate::kernel::preview::Lens], pixels: f64) -> Vec<[f64; 2]> {
    const TILE: usize = 900;
    let figures = sides.map(|s| Figure::new("one", &s.set, s.skin.clone()));
    let both = [&figures[0], &figures[1]];
    let bounds = sides[0].set.whole().bounds().unwrap();
    let mut out = vec![];
    for lens in views {
        let shot = Shot { lens: lens.clone(), ..Shot::default() };
        let plan = preview::plan(&figures[0].model, std::slice::from_ref(&shot), [TILE as u32; 2]).unwrap();
        let shown = preview::covered(both, &shot, &plan, 0).unwrap();
        let rows: Vec<usize> = (0..TILE).filter(|y| shown[y * TILE..][..TILE].contains(&true)).collect();
        // Pixels here for one there.
        let step = (rows[rows.len() - 1] - rows[0] + 1) as f64 / bounds.size().y * bounds.size().length() / pixels;
        let n = (TILE as f64 / step) as usize;
        let sheet = preview::pair(both, std::slice::from_ref(&shot), [TILE as u32; 2], &Heat { top: 1., worst: None }).unwrap();
        let cell = |x: usize, y: usize| {
            let part = |v: usize| (v as f64 * step) as usize..((v + 1) as f64 * step).ceil().min(TILE as f64) as usize;
            part(y).flat_map(move |j| part(x).map(move |i| (i, j)))
        };
        let small = |left: usize| {
            let pixels = (0..n * n).map(|k| {
                let mut sum = [0f64; 4];
                let mut count = 0.;
                for (i, j) in cell(k % n, k / n) {
                    let at = (j * sheet.width as usize + left + i) * 4;
                    (0..4).for_each(|c| sum[c] += f64::from(sheet.rgba[at + c]));
                    count += 1.;
                }
                sum.map(|v| (v / count).round() as u8)
            });
            Image { w: n as u32, h: n as u32, pixels: pixels.collect() }
        };
        let (a, b) = (small(0), small(TILE + 2));
        if let Ok(folder) = std::env::var("LOOK") {
            std::fs::write(format!("{folder}/{} {pixels} {}.png", sides[1].name, lens.name()), sheet.png().unwrap()).unwrap();
        }
        let shown: Vec<bool> = (0..n * n).map(|k| cell(k % n, k / n).any(|(i, j)| shown[j * TILE + i])).collect();
        let [x, y] = [&a, &b].map(|p| picked(p, &shown));
        out.push([measure::ssim(&a, &b, measure::all(&a), Some(&shown)).unwrap(), measure::codes(&x, &y, measure::all(&x)).psnr().unwrap_or(99.)]);
    }
    out
}
