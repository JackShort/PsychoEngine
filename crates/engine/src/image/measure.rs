//! Numbers for one picture and between two. `view.compare`, `film.compare`,
//! `material.measure` and the comparisons of plugins share them.
//!
//! Pictures hold display sRGB codes. What is said about light is worked out
//! in linear light, and what is said about how alike two pictures look on
//! luma, as the papers do.
use super::Image;
use serde_json::{Value, json};

/// `[x, y, width, height]` inside a picture.
pub type Region = [u32; 4];

/// The whole of a picture.
pub fn all(image: &Image) -> Region {
    [0, 0, image.w, image.h]
}
pub fn pixels(image: &Image, [x, y, w, h]: Region) -> impl Iterator<Item = [u8; 4]> + '_ {
    (y..y + h).flat_map(move |y| {
        let i = (x + y * image.w) as usize;
        image.pixels[i..i + w as usize].iter().copied()
    })
}
fn linear(code: u8) -> f64 {
    let x = f64::from(code) / 255.;
    if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}
fn weigh([r, g, b]: [f64; 3]) -> f64 {
    r * 0.2126 + g * 0.7152 + b * 0.0722
}
fn luma(p: [u8; 4]) -> f64 {
    weigh([p[0], p[1], p[2]].map(f64::from))
}

/// How bright, how strong and of what colour a picture is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tone {
    /// Mean display luma, 0 to 1, and how far it strays from the mean.
    pub luma: f64,
    pub contrast: f64,
    /// Mean display codes.
    pub rgb: [f64; 3],
    /// Mean luminance in linear light, 0 to 1.
    pub light: f64,
    /// The luma that 1, 50 and 99 of 100 pixels stay below.
    pub steps: [f64; 3],
    /// Shares of pixels with a channel at its end, and of black ones.
    pub clipped: f64,
    pub black: f64,
    /// The mean colour in CIELAB a* and b*: red over green, yellow over blue.
    /// It is worked out at one brightness, so exposure does not change it.
    pub cast: [f64; 2],
}
pub fn tone(image: &Image, region: Region) -> Tone {
    let n = f64::from(region[2]) * f64::from(region[3]);
    let curve: Vec<f64> = (0..=255).map(linear).collect();
    let (mut out, mut sum, mut square, mut rgb) = (Tone::default(), 0., 0., [0.; 3]);
    let mut count = [0u64; 256];
    for p in pixels(image, region) {
        let y = luma(p) / 255.;
        sum += y;
        square += y * y;
        count[(y * 255.).round() as usize] += 1;
        for c in 0..3 {
            out.rgb[c] += f64::from(p[c]) / n;
            rgb[c] += curve[usize::from(p[c])] / n;
        }
        let most = p[0].max(p[1]).max(p[2]);
        out.clipped += f64::from(u8::from(most >= 254)) / n;
        out.black += f64::from(u8::from(most < 2)) / n;
    }
    out.luma = sum / n;
    out.contrast = (square / n - out.luma * out.luma).max(0.).sqrt();
    out.light = weigh(rgb);
    out.steps = [0.01, 0.5, 0.99].map(|share| {
        let mut left = share * n;
        let at = count.iter().position(|&c| { left -= c as f64; left <= 0. });
        at.unwrap_or(255) as f64 / 255.
    });
    out.cast = cast(rgb);
    out
}
/// a* and b* of a linear colour, scaled to the luminance of a mid grey.
fn cast(rgb: [f64; 3]) -> [f64; 2] {
    let y = weigh(rgb);
    if y < 1e-5 {
        return [0.; 2];
    }
    let [r, g, b] = rgb.map(|c| c / y * 0.18);
    // sRGB to XYZ over the white of D65.
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.9505;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.089;
    let f = |t: f64| if t > 0.008_856 { t.cbrt() } else { t * 7.787 + 16. / 116. };
    [500. * (f(x) - f(0.18)), 200. * (f(0.18) - f(z))]
}
impl Tone {
    pub fn json(&self) -> Value {
        json!({"luma":self.luma,"rmsContrast":self.contrast,"rgb":self.rgb,"light":self.light,"lumaSteps":self.steps,
            "clippedFraction":self.clipped,"blackFraction":self.black,"colorCast":{"a":self.cast[0],"b":self.cast[1]}})
    }
}

/// Differences of the red, green and blue codes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Codes {
    pub mean: f64,
    pub p99: u8,
    pub max: u8,
    /// Mean of the squares.
    pub square: f64,
    pub samples: u64,
}
impl Codes {
    /// Peak signal to noise ratio in decibels. None for equal pictures, where
    /// it has no end. 40 and more is hard to see.
    pub fn psnr(&self) -> Option<f64> {
        (self.square > 0.).then(|| 10. * (255. * 255. / self.square).log10())
    }
}
/// Both pictures have the same size.
pub fn codes(a: &Image, b: &Image, region: Region) -> Codes {
    let mut count = [0u64; 256];
    for (p, q) in pixels(a, region).zip(pixels(b, region)) {
        (0..3).for_each(|c| count[usize::from(p[c].abs_diff(q[c]))] += 1);
    }
    let samples: u64 = count.iter().sum();
    let sum = |f: fn(f64) -> f64| count.iter().enumerate().map(|(d, &c)| f(d as f64) * c as f64).sum::<f64>() / samples.max(1) as f64;
    let mut seen = 0;
    let p99 = count.iter().position(|&c| { seen += c; seen * 100 >= samples * 99 }).unwrap_or(255) as u8;
    Codes { mean: sum(|d| d), p99, max: count.iter().rposition(|&c| c > 0).unwrap_or(0) as u8, square: sum(|d| d * d), samples }
}

/// Structural similarity: 1 for equal pictures, near 0 for unrelated ones.
/// Wang, Bovik, Sheikh and Simoncelli, "Image Quality Assessment: From Error
/// Visibility to Structural Similarity" (2004), with their window of 11
/// pixels. `counts` says which pixels of the region count, all without it.
/// None where no window fits.
pub fn ssim(a: &Image, b: &Image, region: Region, counts: Option<&[bool]>) -> Option<f64> {
    const SIDE: usize = 11;
    let [x0, y0, w, h] = region.map(|v| v as usize);
    if w < SIDE || h < SIDE {
        return None;
    }
    let mut window = [0f64; SIDE];
    for (i, v) in window.iter_mut().enumerate() {
        *v = (-(i as f64 - 5.).powi(2) / (2. * 1.5 * 1.5)).exp();
    }
    let sum: f64 = window.iter().sum();
    window.iter_mut().for_each(|v| *v /= sum);
    // Means of both, of their squares and of their product, first along rows.
    let wide = w - SIDE + 1;
    let row = |y: usize| -> Vec<[f64; 5]> {
        let one: Vec<[f64; 5]> = (0..w)
            .map(|x| {
                let i = (y0 + y) * a.w as usize + x0 + x;
                let (p, q) = (luma(a.pixels[i]), luma(b.pixels[i]));
                [p, q, p * p, q * q, p * q]
            })
            .collect();
        (0..wide).map(|x| std::array::from_fn(|k| (0..SIDE).map(|i| one[x + i][k] * window[i]).sum())).collect()
    };
    let mut rows: std::collections::VecDeque<Vec<[f64; 5]>> = (0..SIDE - 1).map(row).collect();
    let (c1, c2) = ((0.01f64 * 255.).powi(2), (0.03f64 * 255.).powi(2));
    let (mut total, mut n) = (0., 0u64);
    for y in 0..=h - SIDE {
        rows.push_back(row(y + SIDE - 1));
        for x in 0..wide {
            if counts.is_some_and(|c| !c[(y + SIDE / 2) * w + x + SIDE / 2]) {
                continue;
            }
            let [ma, mb, aa, bb, ab]: [f64; 5] = std::array::from_fn(|k| (0..SIDE).map(|i| rows[i][x][k] * window[i]).sum());
            let (va, vb, both) = (aa - ma * ma, bb - mb * mb, ab - ma * mb);
            total += (2. * ma * mb + c1) * (2. * both + c2) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            n += 1;
        }
        rows.pop_front();
    }
    (n > 0).then(|| total / n as f64)
}

/// How far the picture moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shift {
    /// Pixels by which the content of the first lies right of and below the
    /// second.
    pub x: f64,
    pub y: f64,
    /// How clear it is, 0 to 1.
    pub sure: f64,
}
/// Phase correlation: Kuglin and Hines, "The Phase Correlation Image Alignment
/// Method" (1975). Exposure and contrast do not disturb it. None for pictures
/// without anything to hold on to, or that have nothing in common.
pub fn shift(a: &Image, b: &Image, region: Region) -> Option<Shift> {
    const SIDE: usize = 256;
    /// A peak below this is what two unrelated pictures give.
    const LEAST: f64 = 0.03;
    let [x0, y0, w, h] = region.map(|v| v as usize);
    if w < 16 || h < 16 {
        return None;
    }
    let read = |image: &Image| -> Option<Vec<[f64; 2]>> {
        // Means over cells, or the nearest pixel where cells are smaller.
        let cells = |i: usize, n: usize| (i * n / SIDE, ((i + 1) * n / SIDE).max(i * n / SIDE + 1));
        let mut out: Vec<f64> = Vec::with_capacity(SIDE * SIDE);
        for j in 0..SIDE {
            for i in 0..SIDE {
                let ((l, r), (t, d)) = (cells(i, w), cells(j, h));
                let sum: f64 = (t..d).flat_map(|y| (l..r).map(move |x| (x, y))).map(|(x, y)| luma(image.pixels[(y0 + y) * image.w as usize + x0 + x])).sum();
                out.push(sum / ((r - l) * (d - t)) as f64);
            }
        }
        let mean = out.iter().sum::<f64>() / out.len() as f64;
        let spread = out.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / out.len() as f64;
        // The frame itself would tie both pictures to one place.
        let fade = |i: usize| (std::f64::consts::PI * (i as f64 + 0.5) / SIDE as f64).sin().powi(2);
        let faded = |(i, v): (usize, f64)| [(v - mean) * fade(i % SIDE) * fade(i / SIDE), 0.];
        (spread > 0.25).then(|| out.into_iter().enumerate().map(faded).collect())
    };
    let (mut p, mut q) = (read(a)?, read(b)?);
    transform(&mut p, SIDE, false);
    transform(&mut q, SIDE, false);
    let most = p.iter().zip(&q).map(|(p, q)| ((p[0] * p[0] + p[1] * p[1]) * (q[0] * q[0] + q[1] * q[1])).sqrt()).fold(0., f64::max);
    for (p, q) in p.iter_mut().zip(&q) {
        let [re, im] = [p[0] * q[0] + p[1] * q[1], p[1] * q[0] - p[0] * q[1]];
        // Waves that neither picture has say nothing.
        let size = (re * re + im * im).sqrt().max(most * 1e-9);
        *p = [re / size, im / size];
    }
    transform(&mut p, SIDE, true);
    let best = (0..p.len()).max_by(|&i, &j| p[i][0].total_cmp(&p[j][0]))?;
    let at = |x: isize, y: isize| {
        let wrap = |v: isize| v.rem_euclid(SIDE as isize) as usize;
        p[wrap(y) * SIDE + wrap(x)][0].max(0.)
    };
    let (bx, by) = ((best % SIDE) as isize, (best / SIDE) as isize);
    // The peak of a part of a cell lies on two of them.
    let near = |i: isize| (-1..=1).map(move |j| (i, j));
    let share = |line: [f64; 3]| (line[2] - line[0]) / line.iter().sum::<f64>().max(1e-300);
    let across = [-1, 0, 1].map(|i| near(i).map(|(i, j)| at(bx + i, by + j)).sum::<f64>());
    let down = [-1, 0, 1].map(|i| near(i).map(|(i, j)| at(bx + j, by + i)).sum::<f64>());
    let sure = across.iter().sum::<f64>().min(1.);
    let signed = |i: isize| if i > SIDE as isize / 2 { i - SIDE as isize } else { i } as f64;
    let x = (signed(bx) + share(across)) * w as f64 / SIDE as f64;
    let y = (signed(by) + share(down)) * h as f64 / SIDE as f64;
    (at(bx, by) > LEAST).then_some(Shift { x, y, sure })
}
/// Fourier transform of a square, rows and then columns (Cooley and Tukey,
/// 1965). `back` turns it round again.
fn transform(data: &mut [[f64; 2]], side: usize, back: bool) {
    let line = |v: &mut Vec<[f64; 2]>| {
        let bits = side.trailing_zeros();
        for i in 0..side {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if i < j {
                v.swap(i, j);
            }
        }
        let mut half = 1;
        while half < side {
            let turn = std::f64::consts::PI / half as f64 * if back { 1. } else { -1. };
            for k in 0..half {
                let (s, c) = (turn * k as f64).sin_cos();
                for i in (k..side).step_by(half * 2) {
                    let (p, q) = (v[i], v[i + half]);
                    let r = [q[0] * c - q[1] * s, q[0] * s + q[1] * c];
                    (v[i], v[i + half]) = ([p[0] + r[0], p[1] + r[1]], [p[0] - r[0], p[1] - r[1]]);
                }
            }
            half *= 2;
        }
    };
    for row in data.chunks_mut(side) {
        let mut own = row.to_vec();
        line(&mut own);
        row.copy_from_slice(&own);
    }
    for x in 0..side {
        let mut own: Vec<[f64; 2]> = (0..side).map(|y| data[y * side + x]).collect();
        line(&mut own);
        own.into_iter().enumerate().for_each(|(y, v)| data[y * side + x] = v);
    }
    if back {
        let n = (side * side) as f64;
        data.iter_mut().for_each(|v| *v = v.map(|x| x / n));
    }
}

/// How the first picture differs from the second, as numbers and in a line.
pub fn difference(a: &Image, b: &Image, region: Region) -> Value {
    let (p, q, codes) = (tone(a, region), tone(b, region), codes(a, b, region));
    let stops = (p.light > 1e-5 && q.light > 1e-5).then(|| (p.light / q.light).log2());
    let contrast = (q.contrast > 1e-6).then(|| p.contrast / q.contrast);
    let cast = [p.cast[0] - q.cast[0], p.cast[1] - q.cast[1]];
    let (alike, moved) = (ssim(a, b, region, None), shift(a, b, region));
    let mut said: Vec<String> = vec![];
    if codes.max == 0 {
        said.push("The pictures are equal".into());
    } else {
        if let Some(s) = stops.filter(|s| s.abs() >= 0.05) {
            said.push(format!("{} by {:.2} stops", if s > 0. { "brighter" } else { "darker" }, s.abs()));
        }
        if let Some(c) = contrast.filter(|c| (c - 1.).abs() >= 0.05) {
            said.push(format!("{:.0}% {} contrast", (c - 1.).abs() * 100., if c > 1. { "more" } else { "less" }));
        }
        // About what an eye tells apart side by side.
        for (x, [up, down]) in cast.into_iter().zip([["redder", "greener"], ["yellower", "bluer"]]) {
            if x.abs() >= 2. {
                said.push(format!("{} by {:.0}", if x > 0. { up } else { down }, x.abs()));
            }
        }
        if let Some(m) = moved.filter(|m| m.x.abs().max(m.y.abs()) >= 0.75) {
            let part = |x: f64, [more, less]: [&str; 2]| (x.abs() >= 0.5).then(|| format!("{:.0} px {}", x.abs(), if x > 0. { more } else { less }));
            let ways: Vec<String> = [part(m.x, ["right", "left"]), part(m.y, ["down", "up"])].into_iter().flatten().collect();
            said.push(format!("moved {}", ways.join(" and ")));
        }
        if said.is_empty() {
            said.push("light, colour and place agree".into());
        }
    }
    let mut text = said.join(", ");
    if let (Some(s), true) = (alike, codes.max > 0) {
        text += &format!(". SSIM {s:.3}");
    }
    let mut first = text.chars();
    let text: String = first.next().into_iter().flat_map(char::to_uppercase).chain(first).chain(".".chars()).collect();
    json!({"summary":text,"psnr":codes.psnr(),"ssim":alike,"p99":codes.p99,"exposureStops":stops,"contrastRatio":contrast,
        "colorCast":{"a":cast[0],"b":cast[1]},"channelBias":[p.rgb[0]-q.rgb[0],p.rgb[1]-q.rgb[1],p.rgb[2]-q.rgb[2]],
        "shift":moved.map(|m| json!({"x":m.x,"y":m.y,"sure":m.sure})),"left":p.json(),"right":q.json()})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Soft blobs, which no two places share.
    fn scene(w: u32, h: u32, [dx, dy]: [f64; 2], paint: impl Fn(f64) -> [f64; 3]) -> Image {
        let blobs: Vec<[f64; 4]> = (0..40u32).map(|i| { let r = |k: u32| f64::from((i * 7919 + k * 104_729) % 1009) / 1009.; [r(1) * f64::from(w), r(2) * f64::from(h), 4. + r(3) * 14., r(4)] }).collect();
        let at = |x: f64, y: f64| (0.15 + blobs.iter().map(|b| b[3] * 0.5 * (-((x - b[0] - dx).powi(2) + (y - b[1] - dy).powi(2)) / (2. * b[2] * b[2])).exp()).sum::<f64>()).min(0.45);
        let pixels = (0..w * h).map(|i| { let [r, g, b] = paint(at(f64::from(i % w), f64::from(i / w))).map(|c| encode(c)); [r, g, b, 255] }).collect();
        Image { w, h, pixels }
    }
    fn encode(x: f64) -> u8 {
        let x = x.clamp(0., 1.);
        ((if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1. / 2.4) - 0.055 }) * 255.).round() as u8
    }
    fn grey(x: f64) -> [f64; 3] {
        [x; 3]
    }

    #[test]
    fn equal_pictures_are_equal_in_every_number() {
        let a = scene(320, 200, [0.; 2], grey);
        let d = difference(&a, &a, all(&a));
        assert_eq!((&d["psnr"], &d["summary"]), (&Value::Null, &json!("The pictures are equal.")));
        assert!((d["ssim"].as_f64().unwrap() - 1.).abs() < 1e-9 && d["exposureStops"] == 0.);
    }

    #[test]
    fn one_stop_of_light_is_one_stop_and_nothing_else() {
        let (a, b) = (scene(320, 200, [0.; 2], |x| [x * 2.; 3]), scene(320, 200, [0.; 2], grey));
        let d = difference(&a, &b, all(&a));
        assert!((d["exposureStops"].as_f64().unwrap() - 1.).abs() < 0.02, "{d}");
        assert!(d["colorCast"]["a"].as_f64().unwrap().abs() < 0.3 && d["shift"]["x"].as_f64().unwrap().abs() < 0.1, "{d}");
        assert!(d["summary"].as_str().unwrap().starts_with("Brighter by 1.00 stops"), "{d}");
    }

    #[test]
    fn a_warm_light_is_a_cast_and_no_exposure() {
        let b = scene(320, 200, [0.; 2], grey);
        let a = scene(320, 200, [0.; 2], |x| [x * 1.25, x * 0.963, x * 0.63]);
        let d = difference(&a, &b, all(&a));
        assert!(d["exposureStops"].as_f64().unwrap().abs() < 0.03, "{d}");
        assert!(d["colorCast"]["b"].as_f64().unwrap() > 5. && d["colorCast"]["a"].as_f64().unwrap() > 2., "{d}");
    }

    #[test]
    fn a_moved_picture_says_how_far_even_when_it_is_darker() {
        for by in [[9., -5.], [2.5, 0.], [-31., 17.]] {
            let (a, b) = (scene(400, 300, by, |x| [x * 0.6; 3]), scene(400, 300, [0.; 2], grey));
            let m = shift(&a, &b, all(&a)).unwrap();
            assert!((m.x - by[0]).abs() < 0.8 && (m.y - by[1]).abs() < 0.8, "{by:?} {m:?}");
        }
        let flat = Image { w: 64, h: 64, pixels: vec![[90, 90, 90, 255]; 4096] };
        assert_eq!(shift(&flat, &flat, all(&flat)), None);
    }

    #[test]
    fn known_noise_gives_its_known_ratio_and_a_mask_leaves_things_out() {
        let a = scene(256, 256, [0.; 2], grey);
        // Every code is off by exactly 8 in the left half.
        let mut b = Image { pixels: a.pixels.clone(), ..a };
        for (i, p) in b.pixels.iter_mut().enumerate().filter(|(i, _)| i % 256 < 128) {
            let by = if (i ^ (i >> 8)) & 1 == 0 { 8i16 } else { -8 };
            (0..3).for_each(|c| p[c] = (i16::from(p[c]) + by).clamp(0, 255) as u8);
        }
        let c = codes(&a, &b, [0, 0, 128, 256]);
        assert_eq!((c.mean, c.max, c.p99), (8., 8, 8));
        assert!((c.psnr().unwrap() - 20. * (255f64 / 8.).log10()).abs() < 1e-9);
        let right: Vec<bool> = (0..65536).map(|i| i % 256 > 140).collect();
        let left: Vec<bool> = right.iter().map(|r| !r).collect();
        let of = |m: &[bool]| ssim(&a, &b, all(&a), Some(m)).unwrap();
        assert!((of(&right) - 1.).abs() < 1e-9 && of(&left) < 0.95, "{} {}", of(&right), of(&left));
    }
}
