//! Build a recipe the way the engine does, one timed step after another:
//!
//! `cargo run -p pe-modeler --example build -- lamp.psy out/ [--set arm=0.6]
//! [--pose arm=30] [--focus shade] [--tile 480]
//! [--at muzzle=0.1] [--view right] [--view 40,15] [--section z=0] [--clean]
//! [--plain] [--fine] [--draft] [--atlas 512] [--bend elbow=0,90,0]
//! [--clip wave=0.5]`
//!
//! `--view` draws the views you name instead of the usual six: a name, or the
//! azimuth and elevation in degrees, or `x,y,z>x,y,z` to stand at one point and
//! look at another. `--clean` leaves the marks out.
//! `--section z=0` removes everything beyond z = 0, `--section=-z=0` the rest.
//! `--draft` leaves out fine relief. `--bend` turns bones by degrees about X, Y
//! and Z and draws `bent.png`. It also takes `'{"reach":[x,y,z],"pole":[x,y,z]}'`,
//! `aim` and `look`. `--clip` draws `clip.png`, every view at that
//! time. `--focus` takes parts and bones.
//! `--at muzzle` or `--at 0,1,0.2` looks at one place, and `--at muzzle=0.1` says
//! how many metres the picture shows across. `--layer coat` draws one layer of a
//! material alone, `--mask coat` where it lies in white, and `--mask edges` a
//! mask of the shape.
//! Writes `document.json`, `sheet.png` and `model.glb` to the folder.
use pe_modeler::kernel::{
    Fault, check,
    doc::{Doc, JointKind, Op},
    eval::{self, Cache},
    finish::{self, Only, Quality},
    glb,
    model::Model,
    organic::skin::goal::{self, Bend},
    preview::{self, At, Close, Lens, Shot},
    recipe,
};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, path::PathBuf, process::ExitCode, time::Instant};

#[derive(Default)]
struct Args {
    /// Textures as sharp as the exported file's.
    fine: bool,
    atlas: Option<u32>,
    recipe: PathBuf,
    out: PathBuf,
    params: Map<String, Value>,
    /// In the recipe's units.
    pose: BTreeMap<String, f64>,
    focus: Vec<String>,
    close: Option<Close>,
    bend: BTreeMap<String, Bend>,
    /// Clips and the times to draw them at.
    clips: Vec<(String, f64)>,
    tile: u32,
    views: Vec<(String, Lens)>,
    section: Option<([f64; 3], [f64; 3])>,
    /// Draw no marks on the pictures.
    clean: bool,
    /// Leave bevels out when the model does not build with them.
    plain: bool,
    draft: bool,
    /// Show one layer or one mask alone.
    only: Option<Only>,
}
fn options() -> Result<Args, String> {
    let mut o = Args { tile: 480, ..Args::default() };
    let mut plain = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut next = || args.next().ok_or(format!("{a} needs a value"));
        let pair = |s: String| s.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())).ok_or(format!("{a} takes name=value, not {s}"));
        match a.as_str() {
            "--set" => {
                let (k, v) = pair(next()?)?;
                o.params.insert(k, serde_json::from_str(&v).unwrap_or(Value::String(v)));
            }
            "--pose" => {
                let (k, v) = pair(next()?)?;
                o.pose.insert(k, v.parse().map_err(|_| format!("--pose needs a number, not {v}"))?);
            }
            "--bend" => {
                let (k, v) = pair(next()?)?;
                let json = if v.starts_with('{') { v.clone() } else { format!("[{v}]") };
                o.bend.insert(k, serde_json::from_str(&json).map_err(|_| format!("--bend needs three angles, or a goal such as {{\"reach\":[0,1,0]}}, not {v}"))?);
            }
            "--clip" => {
                let (k, v) = pair(next()?)?;
                o.clips.push((k, v.parse().map_err(|_| format!("--clip needs seconds, not {v}"))?));
            }
            "--view" => {
                let v = next()?;
                let lens = lens(&v).ok_or(format!("--view needs hero, front, back, left, right, top, bottom, azimuth,elevation or x,y,z>x,y,z, not {v}"))?;
                o.views.push((v, lens));
            }
            "--clean" => o.clean = true,
            "--plain" => o.plain = true,
            "--draft" => o.draft = true,
            "--fine" => o.fine = true,
            "--atlas" => o.atlas = Some(next()?.parse().map_err(|_| "--atlas needs a size in texels")?),
            "--layer" => o.only = Some(Only::Layer(next()?)),
            "--mask" => o.only = Some(Only::Mask(next()?)),
            "--focus" => o.focus.push(next()?),
            "--at" => {
                let v = next()?;
                let (at, size) = v.split_once('=').map_or((v.as_str(), None), |(a, s)| (a, Some(s)));
                let size = size.map(|s| s.parse().map_err(|_| format!("--at needs a size in metres after =, not {s}"))).transpose()?;
                let point: Vec<f64> = at.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                o.close = Some(Close { at: point.try_into().map_or(At::Named(at.into()), At::Point), size });
            }
            _ if a.starts_with("--section") => {
                let v = match a.strip_prefix("--section=") {
                    Some(v) => v.to_owned(),
                    None => next()?,
                };
                let (axis, at) = pair(v.clone())?;
                let i = "xyz".find(axis.trim_start_matches('-')).filter(|_| axis.trim_start_matches('-').len() == 1);
                let (Some(i), Ok(at)) = (i, at.parse::<f64>()) else { return Err(format!("--section needs an axis and a place such as z=0.5, not {v}")) };
                let (mut point, mut normal) = ([0.; 3], [0.; 3]);
                (point[i], normal[i]) = (at, if axis.starts_with('-') { -1. } else { 1. });
                o.section = Some((point, normal));
            }
            "--tile" => o.tile = next()?.parse().map_err(|_| "--tile needs a size in pixels")?,
            _ if a.starts_with("--") => return Err(format!("Unknown option {a}")),
            _ => plain.push(a),
        }
    }
    let [recipe, out] = plain.as_slice() else {
        return Err("Usage: build recipe.psy out/ [--set name=value] [--pose part=value] [--bend bone=x,y,z] [--clip name=seconds] [--focus part] [--at place=size] [--view name] [--section axis=place] [--clean] [--tile pixels] [--plain] [--fine] [--draft] [--atlas texels] [--layer name] [--mask name]".into());
    };
    (o.recipe, o.out) = (recipe.into(), out.into());
    Ok(o)
}

fn lens(name: &str) -> Option<Lens> {
    Some(match name {
        "hero" => Lens::Hero,
        "front" => Lens::Front,
        "back" => Lens::Back,
        "left" => Lens::Left,
        "right" => Lens::Right,
        "top" => Lens::Top,
        "bottom" => Lens::Bottom,
        _ if name.contains('>') => {
            let (from, to) = name.split_once('>')?;
            let point = |s: &str| s.split(',').map(|x| x.trim().parse().ok()).collect::<Option<Vec<f64>>>()?.try_into().ok();
            Lens::Stand { from: point(from)?, to: point(to)? }
        }
        _ => {
            let (a, e) = name.split_once(',')?;
            Lens::Orbit { azimuth: a.trim().parse().ok()?, elevation: e.trim().parse().ok()? }
        }
    })
}

fn main() -> ExitCode {
    match options().and_then(run) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// Run one step, print its time, and print its fault if it has one.
fn step<T>(name: &str, work: impl FnOnce() -> Result<T, Box<Fault>>) -> Option<T> {
    let start = Instant::now();
    let result = work();
    let ms = start.elapsed().as_secs_f64() * 1000.;
    match result {
        Ok(v) => {
            println!("{name:<9} {ms:8.1} ms");
            Some(v)
        }
        Err(f) if f.code == "not_built" => {
            println!("{name:<9} not available: {}", f.message);
            None
        }
        Err(f) => {
            let part = f.part.as_ref().map_or(String::new(), |p| format!(" in part {p}"));
            let line = f.line.map_or(String::new(), |l| format!(" on line {l}"));
            println!("{name:<9} failed{line}{part}\n  {}: {}\n  Try: {}", f.code, f.message, f.fix);
            None
        }
    }
}

fn run(o: Args) -> Result<bool, String> {
    let io = |e: std::io::Error| e.to_string();
    let source = std::fs::read_to_string(&o.recipe).map_err(|e| format!("{}: {e}", o.recipe.display()))?;
    std::fs::create_dir_all(&o.out).map_err(io)?;
    let Some(mut run) = step("recipe", || recipe::program(&source, &o.params)) else { return Ok(false) };
    for l in &run.logs {
        println!("  log: {l}");
    }
    for n in &run.notes {
        println!("  {}: {} {}", n.code, n.message, n.fix);
    }
    let doc = serde_json::to_string_pretty(&run.doc).map_err(|e| e.to_string())?;
    std::fs::write(o.out.join("document.json"), doc).map_err(io)?;
    let mut cache = Cache::default();
    let doc = &mut run.doc;
    if o.draft {
        doc.draft();
    }
    let mut built = step("evaluate", || eval::evaluate(doc, &mut cache));
    if built.is_none() && o.plain {
        println!("  Trying again without bevels.");
        for n in &mut doc.nodes {
            if let Op::Bevel { of, .. } = n.op {
                n.op = Op::Transform { of, move_by: [0.; 3], rotate: [0.; 3], scale: [1.; 3], pivot: [0.; 3] };
            }
        }
        built = step("evaluate", || eval::evaluate(doc, &mut cache));
    }
    let Some((mut model, stats)) = built else { return Ok(false) };
    let size = model.bounds().map(|b| b.size()).unwrap_or_default();
    println!(
        "  {} parts, {} triangles, {:.3} x {:.3} x {:.3} m, {} nodes",
        model.parts.len(), model.triangles(), size.x, size.y, size.z, stats.nodes
    );
    let Some(report) = step("check", || Ok(check::check(&model, &run.doc))) else { return Ok(false) };
    for f in &report.findings {
        let at = f.at.map_or(String::new(), |p| format!(" At [{:.3}, {:.3}, {:.3}].", p[0], p[1], p[2]));
        println!("  {:?} {}: {} {}{at}", f.level, f.code, f.message, f.fix);
    }
    let mut looks = finish::Cache::default();
    let draft = finish::Options { quality: if o.fine { Quality::Final } else { Quality::Preview }, limit: o.atlas, images: pictures(&run.doc, &o.recipe), only: o.only.clone() };
    step("finish", || finish::finish(&mut model, &run.doc.finish, &draft, &mut looks));
    if let Some(f) = &model.finish {
        println!("  {} texels a side, {:.2} mm each", f.size(), f.texel * 1000.);
        if let Some(a) = f.advice() {
            println!("  {a}");
        }
    }
    if let Some(sheet) = step("draw", || preview::sheet(&model, &shots(&model, &o), [o.tile, o.tile], if o.clean { &[] } else { &report.findings })) {
        let png = sheet.png().map_err(|f| f.to_string())?;
        std::fs::write(o.out.join("sheet.png"), png).map_err(io)?;
    }
    if !o.bend.is_empty() {
        let bones = model.skeleton.as_ref().map_or(&[][..], |s| &s.bones);
        if let Some(sheet) = step("bend", || {
            let bones = goal::bends(bones, &o.bend)?;
            let bent: Vec<Shot> = shots(&model, &o).into_iter().map(|s| Shot { bones: bones.clone(), ..s }).collect();
            preview::sheet(&model, &bent, [o.tile, o.tile], &[])
        }) {
            std::fs::write(o.out.join("bent.png"), sheet.png().map_err(|f| f.to_string())?).map_err(io)?;
        }
    }
    if !o.clips.is_empty() {
        let at = |(name, time): &(String, f64)| {
            shots(&model, &o).into_iter().map(|s| Shot { label: format!("{name} {time} s, {}", s.label), clip: Some((name.clone(), *time)), ..s }).collect::<Vec<_>>()
        };
        let seen: Vec<Shot> = o.clips.iter().flat_map(at).collect();
        if let Some(sheet) = step("clip", || preview::sheet(&model, &seen, [o.tile, o.tile], &[])) {
            std::fs::write(o.out.join("clip.png"), sheet.png().map_err(|f| f.to_string())?).map_err(io)?;
        }
    }
    if let Some(bytes) = step("export", || glb::write(&model)) {
        println!("  {} bytes", bytes.len());
        std::fs::write(o.out.join("model.glb"), bytes).map_err(io)?;
    }
    Ok(true)
}

fn shots(model: &Model, o: &Args) -> Vec<Shot> {
    let pose: BTreeMap<String, f64> = o.pose.iter().map(|(name, &v)| {
        let joint = model.find(name).and_then(|i| model.parts[i].joint.as_ref());
        let turns = joint.is_none_or(|j| j.kind != JointKind::Slider);
        (name.clone(), if turns { v.to_radians() } else { v })
    }).collect();
    let usual = [
        ("hero", Lens::Hero),
        ("behind", Lens::Orbit { azimuth: 145., elevation: 25. }),
        ("low", Lens::Orbit { azimuth: -40., elevation: 5. }),
        ("front", Lens::Front),
        ("right", Lens::Right),
        ("top", Lens::Top),
    ];
    let views = if o.views.is_empty() { usual.map(|(label, lens)| (label.to_owned(), lens)).to_vec() } else { o.views.clone() };
    views.into_iter().map(|(label, lens)| Shot { lens, focus: o.focus.clone(), close: o.close.clone(), pose: pose.clone(), label, section: o.section, ..Shot::default() }).collect()
}

/// Pictures that decals name, from beside the recipe.
fn pictures(doc: &Doc, recipe: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let names = doc.parts.iter().flat_map(|p| &p.decals).filter_map(|d| d.image.clone());
    names.filter_map(|n| Some((n.clone(), std::fs::read(recipe.with_file_name(&n)).ok()?))).collect()
}
