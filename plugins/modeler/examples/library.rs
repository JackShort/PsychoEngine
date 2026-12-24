//! Draw every entry of a library, or a few of them:
//!
//! `cargo run -p pe-modeler --example library -- library/stock.psy out/ [door wheel] [--open] [--set name=value]`
use pe_modeler::kernel::{
    check, eval, finish,
    preview::{self, Lens, Shot},
    recipe::library::{self, Library},
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut plain = vec![];
    let mut values = Map::new();
    let mut open = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--open" {
            open = true;
        } else if a == "--set" {
            let pair = args.next().unwrap_or_default();
            let (k, v) = pair.split_once('=').ok_or("--set takes name=value")?;
            values.insert(k.into(), serde_json::from_str(v).unwrap_or(Value::from(v)));
        } else {
            plain.push(a);
        }
    }
    let [file, out, wanted @ ..] = plain.as_slice() else { return Err("Usage: library file.psy out/ [entry...]".into()) };
    std::fs::create_dir_all(out)?;
    let source = std::fs::read_to_string(file)?;
    let found = library::catalog(&source, &[])?;
    let own = Library { id: found.header.id.clone(), version: found.header.version.clone(), source };
    for name in found.entries.keys().filter(|n| wanted.is_empty() || wanted.contains(n)) {
        let clock = std::time::Instant::now();
        let made = library::sample(&own, &[], name, &values).and_then(|doc| Ok((eval::evaluate(&doc, &mut Default::default())?.0, doc)));
        let (mut model, doc) = match made {
            Ok(m) => m,
            Err(f) => {
                println!("{name}: {f}");
                continue;
            }
        };
        let size = model.bounds().map(|b| b.size()).unwrap_or_default();
        println!("{name}: {} parts, {} triangles, {:.3} x {:.3} x {:.3}, {:.0?}", model.parts.len(), model.triangles(), size.x, size.y, size.z, clock.elapsed());
        for f in check::check(&model, &doc).findings {
            println!("  {:?} {}: {}", f.level, f.code, f.message);
        }
        finish::finish(&mut model, &doc.finish, &finish::Options { quality: finish::Quality::Preview, ..Default::default() }, &mut Default::default())?;
        let pose: BTreeMap<String, f64> = model.parts.iter().filter_map(|p| {
            let [lo, hi] = p.joint.as_ref()?.limits?;
            Some((p.name.clone(), if hi.abs() >= lo.abs() { hi } else { lo }))
        }).filter(|_| open).collect();
        let shot = |lens, label: &str| Shot { lens, label: label.into(), pose: pose.clone(), ..Shot::default() };
        let shots = [shot(Lens::Hero, name), shot(Lens::Orbit { azimuth: 145., elevation: 25. }, "behind"), shot(Lens::Orbit { azimuth: -35., elevation: -20. }, "below"), shot(Lens::Front, "front")];
        std::fs::write(format!("{out}/{name}.png"), preview::sheet(&model, &shots, [420, 420], &[])?.png()?)?;
    }
    Ok(())
}
