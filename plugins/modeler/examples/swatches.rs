//! Draw every material preset on the same object, side by side:
//! `cargo run -p pe-modeler --example swatches -- out.png [--only wood,brass]
//! [--tile 300] [--with "wear: 0.6"] [--fine]`
use pe_modeler::kernel::{
    eval,
    finish::{self, FAMILIES, Quality},
    preview::{self, Lens, Picture, Shot},
    recipe,
};
use rayon::prelude::*;

const OBJECT: &str = r#"
const k = SIZE
const it = material("it", "PRESET", { WITH })
const foot = box(0.30 * k, 0.05 * k, 0.24 * k).bevel("all", 0.006 * k, { segments: 3 }).on([0, 0, 0])
const block = box(0.15 * k, 0.13 * k, 0.14 * k).cut(box(0.2 * k, 0.02 * k, 0.02 * k).at([0, 0.035 * k, -0.07 * k]), "groove").bevel("convex", 0.004 * k, { segments: 2 })
const post = cylinder(0.05 * k, 0.17 * k).cut(torus(0.052 * k, 0.008 * k), "ring").bevel("top", 0.008 * k, { segments: 3 })
const ball = sphere(0.045 * k)
part("a", union(foot, block.on(foot, { offset: [-0.06 * k, 0], gap: -0.001 * k }).turn("y", 0), post.on(foot, { offset: [0.085 * k, 0.03 * k], gap: -0.001 * k }), ball.on(foot, { offset: [0.09 * k, -0.07 * k], gap: -0.004 * k })), { material: it })
"#;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut out, mut only, mut tile, mut with, mut quality) = (String::from("swatches.png"), vec![], 300, String::new(), Quality::Preview);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--only" => only = args.next().unwrap().split(',').map(str::to_owned).collect(),
            "--tile" => tile = args.next().unwrap().parse().unwrap(),
            "--with" => with = args.next().unwrap(),
            "--fine" => quality = Quality::Final,
            _ => out = a,
        }
    }
    let names: Vec<&str> = FAMILIES.iter().map(|f| f.0).filter(|n| only.is_empty() || only.iter().any(|o| o == n)).collect();
    let tiles: Vec<Picture> = names
        .par_iter()
        .map(|name| {
            let size = if ["concrete", "stone", "brick", "plaster", "rooftile", "foliage"].contains(name) { "3" } else { "1" };
            let text = OBJECT.replace("SIZE", size).replace("PRESET", name).replace("WITH", &with);
            let run = recipe::program(&text, &serde_json::Map::new()).unwrap_or_else(|f| panic!("{f}"));
            let (mut model, _) = eval::evaluate(&run.doc, &mut eval::Cache::default()).unwrap_or_else(|f| panic!("{f}"));
            let options = finish::Options { quality, ..Default::default() };
            finish::finish(&mut model, &run.doc.finish, &options, &mut finish::Cache::default()).unwrap_or_else(|f| panic!("{f}"));
            let lens = Lens::Orbit { azimuth: 28., elevation: 32. };
            preview::sheet(&model, &[Shot { lens, label: (*name).into(), ..Shot::default() }], [tile, tile], &[]).unwrap()
        })
        .collect();
    let across = (tiles.len() as f64).sqrt().ceil().max(1.) as u32;
    let down = (tiles.len() as u32).div_ceil(across);
    let mut all = Picture { width: across * tile, height: down * tile, rgba: vec![255; (across * tile * down * tile * 4) as usize] };
    for (i, t) in tiles.iter().enumerate() {
        let (x, y) = (i as u32 % across * tile, i as u32 / across * tile);
        for row in 0..tile {
            let from = (row * tile * 4) as usize;
            let to = (((y + row) * all.width + x) * 4) as usize;
            all.rgba[to..to + (tile * 4) as usize].copy_from_slice(&t.rgba[from..from + (tile * 4) as usize]);
        }
    }
    std::fs::write(out, all.png().unwrap()).unwrap();
}
