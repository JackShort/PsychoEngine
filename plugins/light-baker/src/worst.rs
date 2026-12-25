//! Where a level with its new light is farthest from the traced picture.
//!
//! The level is looked at from where it opens and from places that a person
//! could stand at, all around it. Those are the probes of the bake at eye
//! height. Each view is drawn as the game draws it and traced.
use anyhow::Result;
use art::visual::{kept::Kept, light::{Air, PROBE}};
use engine::{evidence, path_trace, preview, project, store::{Db, Session}};
use image::{Rgba, RgbaImage, imageops};
use serde_json::{Value, json};
use world::Project;

/// Places beside the opening camera.
const PLACES: usize = 8;
const SMALL: [u32; 2] = [240, 136];
const LARGE: [u32; 2] = [640, 360];
/// Differences are told for squares of this many to a picture's width.
const ACROSS: u32 = 12;
/// The difference, in steps of 255, from which the map is white.
const WHITE: f32 = 48.;

/// A free spot about as high above the ground as eyes are, and how far it is
/// to the next wall towards +x, -x, +z and -z.
struct Spot {
    at: [f32; 3],
    far: [f32; 4],
}
/// A probe knows how far a wall is only up to the next few probes, so the way
/// is followed from one to the next.
fn spots(air: &Air, probes: &[u32]) -> Vec<Spot> {
    let halves = |w: u32| [w & 0xffff, w >> 16].map(|h| half::f16::from_bits(h as u16).to_f32());
    let probe = |i: usize| &probes[i * PROBE..][..PROBE];
    let valid = |i: usize| probe(i)[3] & 1 == 1;
    let [w, h, d] = air.dims.map(|d| d as usize);
    let strides = [1, w * d, w];
    let far = |mut i: usize, axis: usize, ahead: bool| {
        let mut way = 0.;
        loop {
            let near = halves(probe(i)[10 + (axis + if ahead { 0 } else { 3 }) / 2])[(axis + if ahead { 0 } else { 3 }) % 2];
            let cell = i / strides[axis] % [w, h, d][axis];
            let next = if ahead { (cell + 1 < [w, h, d][axis]).then(|| i + strides[axis]) } else { (cell > 0).then(|| i - strides[axis]) };
            match next.filter(|n| near >= air.step[axis] && valid(*n)) {
                Some(n) => (i, way) = (n, way + air.step[axis]),
                None => return way + near,
            }
        }
    };
    let read = |i: usize| {
        let p = probe(i);
        (valid(i) && (1.0..2.6).contains(&far(i, 1, false))).then(|| Spot { at: [p[0], p[1], p[2]].map(f32::from_bits), far: [far(i, 0, true), far(i, 0, false), far(i, 2, true), far(i, 2, false)] })
    };
    (0..air.count().min(probes.len() / PROBE)).filter_map(read).collect()
}
/// Cameras spread over the level: each next one stands farthest from all
/// before it and looks where it sees farthest.
fn cameras(spots: &[Spot]) -> Vec<Value> {
    let mut out = vec![];
    let mut gap = vec![f32::MAX; spots.len()];
    let middle = [0, 1, 2].map(|k| spots.iter().map(|s| s.at[k]).sum::<f32>() / spots.len().max(1) as f32);
    let between = |a: [f32; 3], b: [f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
    let mut next = (0..spots.len()).min_by(|&a, &b| between(spots[a].at, middle).total_cmp(&between(spots[b].at, middle)));
    while let Some(i) = next.filter(|_| out.len() < PLACES) {
        let Spot { at, far } = spots[i];
        let way = (0..4).max_by(|&a, &b| far[a].total_cmp(&far[b])).unwrap_or(0);
        let mut to = at;
        to[1] -= 0.2;
        to[way / 2 * 2] += if way % 2 == 0 { 1. } else { -1. };
        out.push(json!({"eye":at,"target":to,"fov":80}));
        gap.iter_mut().zip(spots).for_each(|(g, s)| *g = g.min(between(s.at, at)));
        next = (0..spots.len()).max_by(|&a, &b| gap[a].total_cmp(&gap[b])).filter(|&i| gap[i] > 1.);
    }
    out
}
fn apart(a: &Rgba<u8>, b: &Rgba<u8>) -> f32 {
    (0..3).map(|k| f32::from(a[k].abs_diff(b[k]))).sum::<f32>() / 3.
}
/// The square with the greatest mean difference, that difference, and the
/// mean over the whole picture.
fn worst(a: &RgbaImage, b: &RgbaImage) -> ([u32; 4], f32, f32) {
    let side = (a.width() / ACROSS).max(1);
    let mean = |[x, y, w, h]: [u32; 4]| {
        let sum: f32 = (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))).map(|(x, y)| apart(a.get_pixel(x, y), b.get_pixel(x, y))).sum();
        sum / (w * h) as f32
    };
    let squares = (0..a.height() / side).flat_map(|y| (0..a.width() / side).map(move |x| [x * side, y * side, side, side]));
    let (at, most) = squares.map(|s| (s, mean(s))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or(([0; 4], 0.));
    (at, most, mean([0, 0, a.width(), a.height()]))
}
/// Black where both are the same, over blue and yellow to white.
fn heat(d: f32) -> Rgba<u8> {
    const RAMP: [[f32; 3]; 5] = [[0., 0., 0.], [30., 50., 160.], [200., 60., 90.], [250., 190., 60.], [255., 255., 255.]];
    let t = (d / WHITE).clamp(0., 1.) * 4.;
    let i = (t as usize).min(3);
    let c = [0, 1, 2].map(|k| (RAMP[i][k] + (RAMP[i + 1][k] - RAMP[i][k]) * (t - i as f32)) as u8);
    Rgba([c[0], c[1], c[2], 255])
}
/// The game, the traced picture and their difference, with the worst square
/// framed in each.
fn sheet(game: &RgbaImage, traced: &RgbaImage, [x, y, w, h]: [u32; 4]) -> RgbaImage {
    let (width, height) = game.dimensions();
    let map = RgbaImage::from_fn(width, height, |x, y| heat(apart(game.get_pixel(x, y), traced.get_pixel(x, y))));
    let mut out = RgbaImage::from_pixel(width * 3 + 16, height, Rgba([24, 24, 24, 255]));
    for (k, picture) in [game, traced, &map].into_iter().enumerate() {
        let left = k as u32 * (width + 8);
        imageops::replace(&mut out, picture, i64::from(left), 0);
        for i in 0..w {
            for y in [y, y + h - 1] {
                out.put_pixel(left + x + i, y, Rgba([255, 255, 255, 255]));
            }
        }
        for i in 0..h {
            for x in [x, x + w - 1] {
                out.put_pixel(left + x, y + i, Rgba([255, 255, 255, 255]));
            }
        }
    }
    out
}

/// Look through the level and add the worst place to a bake's answer, with a
/// picture that is handed over as those of `render.capture` are.
pub fn find(db: &Db, s: &Session, scene: &Project, kept: &Kept, watch: &mut dyn FnMut(&Value) -> Result<()>, out: &mut Value) -> Result<()> {
    let mut views = vec![Value::Null];
    views.extend(kept.air.iter().flat_map(|air| cameras(&spots(air, &kept.probes))));
    let mut look = |views: &[Value], size: [u32; 2], samples: Option<u32>| -> Result<Vec<RgbaImage>> {
        let trace = samples.map(|samples| path_trace::Options { samples, denoise: true, ..Default::default() });
        let mut heard = |p: &Value| {
            let mut told = p.clone();
            told["phase"] = json!("compare");
            watch(&told)
        };
        Ok(preview::stills(db, s, scene, &db.root, size, views, trace.as_ref(), &[], &mut heard)?.images)
    };
    let (games, traces) = (look(&views, SMALL, None)?, look(&views, SMALL, Some(64))?);
    let found: Vec<_> = games.iter().zip(&traces).map(|(a, b)| worst(a, b)).collect();
    let Some(i) = (0..found.len()).max_by(|&a, &b| found[a].1.total_cmp(&found[b].1)) else { return Ok(()) };
    let view = &views[i..=i];
    let (game, traced) = (look(view, LARGE, None)?.remove(0), look(view, LARGE, Some(256))?.remove(0));
    let (at, off, whole) = worst(&game, &traced);
    let sheet = sheet(&game, &traced, at);
    let round = |v: f32| (f64::from(v) * 100.).round() / 100.;
    out["worst"] = json!({
        "camera": views[i], "off": round(off), "picture": round(whole),
        "square": at.map(|v| round(v as f32 / LARGE[0] as f32)), "views": views.len(),
        "mean": round(found.iter().map(|f| f.2).sum::<f32>() / found.len() as f32),
        "note": format!("Left the game, in the middle the traced picture, right how far apart they are: black is the same, white {WHITE} of 255 or more. A frame marks the worst square. off, picture and mean are such steps for the square, the picture and all views"),
    });
    let mut png = vec![];
    sheet.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
    let item = evidence::retain(db, &s.head, "image/png", &png, json!({"bake":out["asset"],"worst":out["worst"]}))?;
    let file = project::local(&db.root, &format!(".engine/previews/{}.png", item["id"].as_str().unwrap_or_default()))?;
    project::atomic(&file, &png)?;
    let small = imageops::resize(&sheet, sheet.width() * 2 / 3, sheet.height() * 2 / 3, imageops::FilterType::Triangle);
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82).encode_image(&image::DynamicImage::ImageRgba8(small).to_rgb8())?;
    let small = evidence::retain(db, &s.head, "image/jpeg", &jpeg, json!({"previewOf":item["id"]}))?;
    (out["previews"], out["thumbnails"]) = (json!([file]), json!([small["id"]]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cameras_stand_apart_and_look_where_there_is_room() {
        let spots: Vec<_> = (0..50).map(|i| Spot { at: [(i % 10) as f32 * 2., 1.6, (i / 10) as f32 * 2.], far: [18. - (i % 10) as f32 * 2., (i % 10) as f32 * 2., 1., 1.] }).collect();
        let found = cameras(&spots);
        assert_eq!(found.len(), PLACES);
        let last = &found[1];
        // The farthest from the middle is a corner, and it looks along the hall.
        let (eye, to) = (last["eye"][0].as_f64().unwrap(), last["target"][0].as_f64().unwrap());
        assert!(eye == 0. && to > eye || eye == 18. && to < eye, "{last}");
        assert!(cameras(&[]).is_empty());
    }
    #[test]
    fn ways_are_followed_from_probe_to_probe() {
        // A hall of 6 x 3 x 2 m whose probes see 0.75 m far, with a wall of
        // no valid probes at 4 m.
        let air = Air { dims: [13, 7, 5], origin: [0.; 3], step: [0.5; 3] };
        let near = |v: f32| u32::from(half::f16::from_f32(v.clamp(0.02, 0.75)).to_bits());
        let two = |a: f32, b: f32| near(b) << 16 | near(a);
        let probes: Vec<u32> = (0..air.count())
            .flat_map(|i| {
                let [x, y, z] = air.place(i);
                let mut p = [0; PROBE];
                (p[0], p[1], p[2], p[3]) = (x.to_bits(), y.to_bits(), z.to_bits(), u32::from(x != 4.));
                (p[10], p[11], p[12]) = (two(if x < 4. { 3.9 - x } else { 6. - x }, 3. - y), two(2. - z, if x < 4. { x } else { x - 4.1 }), two(y, z));
                p
            })
            .collect();
        let found = spots(&air, &probes);
        let one = found.iter().find(|s| s.at == [1., 1.5, 0.5]).unwrap();
        assert!(one.far.iter().zip([2.9, 1., 1.5, 0.5]).all(|(a, b)| (a - b).abs() < 0.05), "{:?}", one.far);
        assert!(found.iter().all(|s| (1. ..2.6).contains(&s.at[1]) && s.at[0] != 4.));
        assert_eq!(cameras(&found).len(), PLACES);
    }
    #[test]
    fn the_worst_square_is_found_and_framed() {
        let game = RgbaImage::from_pixel(120, 68, Rgba([100, 100, 100, 255]));
        let mut traced = game.clone();
        (0..100).for_each(|i| traced.put_pixel(50 + i % 10, 20 + i / 10, Rgba([160, 100, 100, 255])));
        let (at, off, whole) = worst(&game, &traced);
        assert_eq!((at, off), ([50, 20, 10, 10], 20.));
        assert!(whole > 0. && whole < 1.);
        let sheet = sheet(&game, &traced, at);
        assert_eq!(sheet.dimensions(), (120 * 3 + 16, 68));
        assert_eq!((sheet.get_pixel(50, 20)[0], sheet.get_pixel(256, 0)[0]), (255, 0));
    }
}
