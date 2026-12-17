//! Contact sheets are a review artifact. Labels and overlays never touch
//! clean media or enter the beauty accumulation pass.
use super::*;
use ::image::{Rgb, RgbImage, imageops};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Options {
    pub columns: u32,
    pub width: u32,
    pub labels: Vec<String>,
    pub overlays: Vec<String>,
    pub frames: Vec<u32>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            columns: 4,
            width: 400,
            labels: vec!["shot".into(), "frame".into(), "timecode".into()],
            overlays: Vec::new(),
            frames: Vec::new(),
        }
    }
}
impl Options {
    pub fn check(&self) -> Result<()> {
        ensure!(
            (1..=8).contains(&self.columns) && (128..=720).contains(&self.width),
            "contactSheet.columns 1–8 and width 128–720"
        );
        ensure!(
            self.labels.len() <= 5
                && self.labels.iter().all(|v| matches!(
                    v.as_str(),
                    "shot" | "frame" | "timecode" | "lens" | "index"
                )),
            "contact sheet labels are shot, frame, timecode, lens or index"
        );
        ensure!(
            self.overlays
                .iter()
                .all(|v| matches!(v.as_str(), "safe" | "bounds" | "anchors" | "thirds")),
            "unknown overlay"
        );
        ensure!(self.frames.len() <= 64, "at most 64 contact sheet tiles");
        Ok(())
    }
}
// Compact, legible bitmap capitals. Each row occupies five bits.
fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [15, 16, 16, 16, 16, 16, 15],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [15, 16, 16, 19, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        ':' => [0, 0, 4, 0, 0, 4, 0],
        '/' => [1, 1, 2, 4, 8, 16, 16],
        '-' => [0, 0, 0, 14, 0, 0, 0],
        '_' => [0, 0, 0, 0, 0, 0, 31],
        '.' => [0, 0, 0, 0, 0, 0, 4],
        _ => [0; 7],
    }
}
pub(super) fn text(img: &mut RgbImage, x: u32, y: u32, width: u32, label: &str) {
    let scale = if width >= 360 && label.chars().count() as u32 * 12 <= width {
        2
    } else {
        1
    };
    for (i, c) in label
        .chars()
        .take((width / (6 * scale)) as usize)
        .enumerate()
    {
        for (row, bits) in glyph(c).into_iter().enumerate() {
            for col in 0..5 {
                if bits & (16 >> col) == 0 {
                    continue;
                }
                for dx in 0..scale {
                    for dy in 0..scale {
                        img.put_pixel(
                            x + (i as u32 * 6 + col) * scale + dx,
                            y + row as u32 * scale + dy,
                            Rgb([217, 224, 230]),
                        );
                    }
                }
            }
        }
    }
}
pub(super) fn timecode(frame: u32, [p, q]: [u32; 2]) -> String {
    let nominal = (p as f64 / q as f64).round() as u32;
    let seconds = frame / nominal;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60,
        frame % nominal
    )
}
pub(super) fn tiles(seq: &Sequence, s: &Settings) -> Result<Vec<u32>> {
    if !s.sheet.frames.is_empty() {
        ensure!(
            s.sheet
                .frames
                .iter()
                .all(|i| s.frames.binary_search(i).is_ok()),
            "sheet frame not in plan"
        );
        return Ok(s.sheet.frames.clone());
    }
    if s.selection.len() <= 24 {
        return Ok(s.selection.clone());
    }
    let list = &s.frames;
    let mut chosen = std::collections::BTreeSet::new();
    for shot in &seq.shots {
        let [a, b] = shot.range;
        for frame in [a, (a + b) / 2, b - 1] {
            if list.binary_search(&frame).is_ok() {
                chosen.insert(frame);
            }
        }
    }
    for marker in &seq.markers {
        if list.binary_search(&marker.frame).is_ok() {
            chosen.insert(marker.frame);
        }
    }
    if chosen.len() > 24 {
        let frames = chosen.into_iter().collect::<Vec<_>>();
        chosen = (0..24)
            .map(|i| frames[i * (frames.len() - 1) / 23])
            .collect();
    } else {
        for i in 0..8 {
            if chosen.len() >= 24 {
                break;
            }
            chosen.insert(list[i * (list.len() - 1) / 7]);
        }
    }
    Ok(chosen.into_iter().collect())
}
fn overlay(img: &mut RgbImage, options: &Options, metrics: &Value) {
    let w = img.width();
    let h = img.height();
    let mut rect = |a: [f64; 4], c: [u8; 3]| {
        let x = |v: f64| (v * w as f64).round().clamp(0., w as f64 - 1.) as u32;
        let y = |v: f64| (v * h as f64).round().clamp(0., h as f64 - 1.) as u32;
        let [l, t, r, b] = a;
        for i in x(l)..=x(r) {
            for j in [y(t), y(b)] {
                img.put_pixel(i, j, Rgb(c));
            }
        }
        for j in y(t)..=y(b) {
            for i in [x(l), x(r)] {
                img.put_pixel(i, j, Rgb(c));
            }
        }
    };
    for name in &options.overlays {
        match name.as_str() {
            "safe" => rect(
                serde_json::from_value(metrics["safe"].clone()).unwrap_or([0.05, 0.05, 0.95, 0.95]),
                [229, 195, 109],
            ),
            "thirds" => rect([1. / 3., 1. / 3., 2. / 3., 2. / 3.], [173, 183, 195]),
            _ => {
                for subject in metrics["subjects"].as_array().into_iter().flatten() {
                    if name == "bounds" {
                        if let Ok(bounds) = serde_json::from_value(subject["bounds"].clone()) {
                            rect(bounds, [97, 220, 180]);
                        }
                    } else if let Ok([u, v]) =
                        serde_json::from_value::<[f64; 2]>(subject["anchor"].clone())
                    {
                        rect([u - 0.01, v - 0.016, u + 0.01, v + 0.016], [255, 175, 83]);
                    }
                }
            }
        }
    }
}
pub(super) fn contact(dir: &Path, plan: &Plan) -> Result<(Vec<u8>, Value)> {
    let s = &plan.settings;
    let seq = &plan.sequence;
    let chosen = tiles(seq, s)?;
    let columns = s.sheet.columns.min(chosen.len() as u32);
    let rows = (chosen.len() as u32).div_ceil(columns);
    let width = s.sheet.width.min((390 * s.width / s.height).max(1));
    let height = (width * s.height / s.width).max(1);
    let gap = if s.sheet.labels.is_empty() { 5 } else { 30 };
    let mut sheet = RgbImage::from_pixel(
        columns * (width + 6) + 6,
        rows * (height + gap) + 6,
        Rgb([15, 19, 23]),
    );
    let mut map = Vec::new();
    for (i, &frame) in chosen.iter().enumerate() {
        let clean = format!("png/{frame:06}.png");
        let receipt = format!("frames/{frame:06}.json");
        let info: Value = project::json_file(project::local(dir, &receipt)?)?;
        let cam = &info["sample"]["views"][0]["camera"];
        let shot = seq
            .views(frame)
            .iter()
            .map(|(s, _)| s.id.clone())
            .collect::<Vec<_>>()
            .join("/");
        let tc = timecode(frame, seq.fps);
        let labels = s
            .sheet
            .labels
            .iter()
            .map(|name| match name.as_str() {
                "frame" => format!("{frame:06}"),
                "index" => (i + 1).to_string(),
                "timecode" => tc.clone(),
                "lens" => format!("{:.0}MM", cam["focalMm"].as_f64().unwrap_or_default()),
                _ => shot.clone(),
            })
            .collect::<Vec<_>>();
        let img = ::image::open(project::local(dir, &clean)?)?.into_rgb8();
        let mut thumb = imageops::resize(&img, width, height, imageops::FilterType::Triangle);
        overlay(&mut thumb, &s.sheet, &info["sample"]["views"][0]);
        let x = (i as u32 % columns) * (width + 6) + 6;
        let y = (i as u32 / columns) * (height + gap) + 6;
        imageops::replace(&mut sheet, &thumb, x.into(), y.into());
        if !labels.is_empty() {
            text(
                &mut sheet,
                x + 2,
                y + height + 7,
                width.saturating_sub(4),
                &labels.join("  "),
            );
        }
        map.push(
            json!({"tile":i,"frame":frame,"shot":shot,"timecode":tc,"rect":[x,y,width,height],
            "image":clean,"measurements":receipt,"labels":labels}),
        );
    }
    Ok((
        media::png_bytes(sheet.width(), sheet.height(), sheet.as_raw())?,
        json!(map),
    ))
}
