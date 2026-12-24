//! Draw every recipe in `recipes`, for a person or an agent to look at:
//! `LOOK=/some/folder cargo test -p pe-modeler --test look -- --ignored --nocapture`.
//! `ONLY=name` draws one, and `RECIPES=/other/folder` reads another folder.
use pe_modeler::kernel::{
    eval::{Cache, evaluate},
    model::Model,
    preview::{By, Lens, Shot, named, sheet, strip, views},
    recipe,
};

fn models() -> Vec<(String, Model)> {
    let only = std::env::var("ONLY").unwrap_or_default();
    let folder = std::env::var("RECIPES").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/recipes").into());
    let mut paths: Vec<_> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).collect();
    paths.sort();
    let recipes = paths.into_iter().filter(|p| p.extension().is_some_and(|e| e == "psy"));
    recipes
        .map(|p| (p.file_stem().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
        .filter(|(name, _)| only.is_empty() || *name == only)
        .filter_map(|(name, source)| {
            let doc = recipe::run(&source, &serde_json::Map::new());
            match doc.and_then(|d| evaluate(&d, &mut Cache::default())) {
                Ok((model, _)) => Some((name, model)),
                Err(e) => {
                    println!("{name}: {e}");
                    None
                }
            }
        })
        .collect()
}

#[test]
#[ignore = "writes pictures"]
fn recipes() {
    let folder = std::env::var("LOOK").expect("set LOOK to a folder");
    for (name, m) in models() {
        let save = |kind: &str, p: pe_modeler::kernel::preview::Picture| {
            std::fs::write(format!("{folder}/{name}-{kind}.png"), p.png().unwrap()).unwrap();
        };
        let start = std::time::Instant::now();
        save("views", views(&m, [512, 512], &[]).unwrap());
        println!("{name}: {} triangles, {:?}", m.triangles(), start.elapsed());
        let c = m.bounds().unwrap().center().to_array();
        let shots = [
            Shot { section: Some((c, [1., 0., 0.])), ..Shot::default() },
            Shot { wireframe: true, ..Shot::default() },
            Shot { lens: Lens::Orbit { azimuth: 215., elevation: 35. }, ..Shot::default() },
            Shot { lens: Lens::Orbit { azimuth: 30., elevation: -25. }, ..Shot::default() },
        ];
        save("more", sheet(&m, &shots, [512, 512], &[]).unwrap());
        save("parts", named(&m, &Shot::default(), [512, 512], By::Part).unwrap());
        save("surfaces", named(&m, &Shot::default(), [512, 512], By::Surface).unwrap());
        for p in m.parts.iter().filter(|p| p.joint.is_some()).take(2) {
            if let Ok(s) = strip(&m, &p.name, 4, &Shot::default(), [320, 320]) {
                save(&p.name, s);
            }
        }
    }
}
