//! Draw where every chart of a recipe lies in its texture:
//! `cargo run -p pe-modeler --example unwrap -- chest.psy uv.png`
use pe_modeler::kernel::{eval, recipe, unwrap};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let run = recipe::program(&std::fs::read_to_string(&args[1]).unwrap(), &serde_json::Map::new()).unwrap();
    let (model, _) = eval::evaluate(&run.doc, &mut eval::Cache::default()).unwrap();
    let start = std::time::Instant::now();
    let l = unwrap::unwrap(&model, &|_| true, &[]).unwrap();
    let ms = start.elapsed().as_millis();
    let charts: usize = l.charts.iter().map(Vec::len).sum();
    println!("{ms} ms, {} triangles, {charts} charts, {:.0}% filled, {:.2} mm for a texel at 1024", model.triangles(), l.filled * 100., 1000. / (l.density * 1024.));
    const N: usize = 1024;
    let mut rgb = vec![30u8; N * N * 3];
    let mut n = 0u32;
    for (i, list) in l.charts.iter().enumerate() {
        for c in list {
            n += 1;
            let ink = [0, 8, 16].map(|s| (n.wrapping_mul(0x9e37_79b1) >> s) as u8 / 2 + 110);
            for &t in &c.triangles {
                let p = l.uvs[i][t as usize].map(|p| p.map(|x| x * N as f32));
                let span = |k: usize| {
                    let v = p.map(|q| q[k]);
                    (v[0].min(v[1]).min(v[2]) as usize, (v[0].max(v[1]).max(v[2]).ceil() as usize).min(N))
                };
                let ((x0, x1), (y0, y1)) = (span(0), span(1));
                for y in y0..y1 {
                    for x in x0..x1 {
                        let q = [x as f32 + 0.5, y as f32 + 0.5];
                        let d = (0..3).map(|k| {
                            let (a, b) = (p[k], p[(k + 1) % 3]);
                            -((b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0])) / (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-6)
                        }).fold(f32::INFINITY, f32::min);
                        if d >= 0. {
                            let shade = if d < 0.7 { 2 } else { 1 };
                            (0..3).for_each(|k| rgb[(y * N + x) * 3 + k] = ink[k] / shade);
                        }
                    }
                }
            }
        }
    }
    let mut e = png::Encoder::new(std::fs::File::create(&args[2]).unwrap(), N as u32, N as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&rgb).unwrap();
}
