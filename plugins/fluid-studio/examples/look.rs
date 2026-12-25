//! Simulate a recipe and draw it without the engine, the same way that the
//! authoring player does:
//!
//! ```sh
//! cargo run -p pe-fluid-studio --features worker --example look -- plugins/fluid-studio/recipes/chimney.psy /tmp/out \
//!     [--at 1,2,3] [--from azimuth,elevation,zoom] [--show beauty,slice] [--size 480] [--scale 2] [--set wind=2]
//! ```
//!
//! The pictures of one channel go side by side into `out/beauty.png`.
use pe_fluid_studio::{
    gpu::Gpu,
    order::{CHANNELS, Camera, ORDER, Order, Shot, Word},
    recipe, worker,
};
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(path), Some(out)) = (args.next(), args.next().map(PathBuf::from)) else { return Err("a recipe and a folder for the pictures".into()) };
    let (mut at, mut from, mut show, mut size, mut scale, mut set) = (vec![1f32], vec![38f32, 10., 1.], "beauty".to_owned(), 480u32, 1f32, serde_json::Map::new());
    let list = |v: &str| v.split(',').map(str::parse).collect::<Result<Vec<f32>, _>>();
    while let (Some(key), Some(v)) = (args.next(), args.next()) {
        match key.as_str() {
            "--at" => at = list(&v)?,
            "--from" => from = list(&v)?,
            "--show" => show = v,
            "--size" => size = v.parse()?,
            "--scale" => scale = v.parse()?,
            "--set" => {
                let (k, v) = v.split_once('=').ok_or("--set name=value")?;
                set.insert(k.into(), serde_json::from_str(v)?);
            }
            _ => return Err(format!("unknown option {key}").into()),
        }
    }
    let doc = recipe::scaled(&fs::read_to_string(path)?, &set, scale)?.doc;
    let camera = Camera { azimuth: from[0], elevation: from[1], zoom: from[2], at: None, span: None, hide: false, right: false, width: size, height: size };
    let channels: Vec<_> = show.split(',').filter_map(|n| CHANNELS.iter().find(|c| c.0 == n)).collect();
    let shots = channels.iter().flat_map(|c| at.iter().map(|t| Shot { frame: (t * doc.fps).round() as u32, channel: c.1, camera: camera.clone() })).collect();
    fs::create_dir_all(&out)?;
    let order = Order { doc, run: out.join("run"), keep: vec![], shots, passing: false };
    fs::write(out.join(ORDER), serde_json::to_vec(&order)?)?;
    // A new recipe or a new simulator starts over.
    let _ = fs::remove_file(out.join("run").join(pe_fluid_studio::order::RUN));
    let gpu = Gpu::open()?;
    worker::work(&gpu, &out, &mut |word| {
        match word {
            Word::Done { run, tops } => println!("{}\nseam {:?} limited {:?} tops {tops:?}\n{:?}", serde_json::to_string(&run.tally).unwrap_or_default(), run.seam, run.limited, run.moments.last()),
            word => eprintln!("{word:?}"),
        }
        Ok(())
    })?;
    for (n, c) in channels.iter().enumerate() {
        let mut sheet = image::RgbaImage::new(size * at.len() as u32, size);
        for i in 0..at.len() {
            let Ok(pixels) = fs::read(out.join(Order::picture(n * at.len() + i))) else { continue };
            let tile = image::RgbaImage::from_raw(size, size, pixels).ok_or("a picture has the wrong size")?;
            image::imageops::replace(&mut sheet, &tile, i64::from(size) * i as i64, 0);
        }
        sheet.save(out.join(format!("{}.png", c.0)))?;
    }
    Ok(())
}
