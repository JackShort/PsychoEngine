//! Special pictures: standard views, a joint through its range, an outline, a
//! map of names, and a comparison with a reference image.
use super::{
    Lens, Picture, Shot,
    canvas::{DARK, LINE, WHITE, width},
    columns, grid,
    overlay::{self, Callout},
    paint::{Style, distinct},
    pictures,
    raster::EMPTY,
    studio::draw,
};
use crate::kernel::{
    check::Finding,
    doc::JointKind,
    fault::{Fault, Result},
    follow,
    model::Model,
};
use glam::{DQuat, DVec2};
use std::{collections::BTreeMap, f64::consts::TAU};

/// Hero, front, right and top in one sheet. Front and top line up, because the
/// front is at the bottom of the top view.
pub fn views(model: &Model, tile: [u32; 2], marks: &[Finding]) -> Result<Picture> {
    let shots = [Lens::Hero, Lens::Front, Lens::Right, Lens::Top].map(|lens| Shot { lens, ..Shot::default() });
    super::sheet(model, &shots, tile, marks)
}

/// The shot that shows a finding best: its parts up close, in the pose that
/// causes it. Findings give joint values in recipe units, so turn them.
pub fn closeup(model: &Model, finding: &Finding) -> Shot {
    let turned = |(name, &value): (&String, &f64)| {
        let joint = model.parts[model.find(name)?].joint.as_ref()?;
        Some((name.clone(), if joint.kind == JointKind::Slider { value } else { value.to_radians() }))
    };
    Shot {
        focus: finding
            .parts
            .iter()
            .filter(|n| model.find(n).is_some_and(|i| !model.parts[i].solid.is_empty()))
            .cloned()
            .collect(),
        pose: finding.pose.iter().filter_map(turned).collect(),
        label: finding.code.replace('_', " "),
        ..Shot::default()
    }
}

/// One joint at `steps` values through its range, all in the same frame.
/// `shot` gives the lens, focus and the values of other joints. A bone goes
/// from rest to the turn it has in `shot.bones`.
pub fn strip(model: &Model, part: &str, steps: usize, shot: &Shot, tile: [u32; 2]) -> Result<Picture> {
    if let Some(&far) = shot.bones.get(part) {
        let steps = steps.clamp(2, 16);
        let shots: Vec<Shot> = (0..steps)
            .map(|i| {
                let t = i as f64 / (steps - 1) as f64;
                let mut bones = shot.bones.clone();
                bones.insert(part.into(), DQuat::IDENTITY.slerp(far, t));
                Shot { bones, label: format!("{part} {:.0}%", t * 100.), ..shot.clone() }
            })
            .collect();
        let tiles = pictures(draw(model, &shots, tile, &[], Style::Studio, &[], true)?);
        return Ok(grid(&tiles, if steps <= 6 { steps } else { columns(steps) }));
    }
    let jointed: Vec<&str> = model.parts.iter().filter(|p| p.joint.is_some()).map(|p| p.name.as_str()).collect();
    let Some(joint) = model.find(part).and_then(|i| model.parts[i].joint.as_ref()) else {
        let list = if jointed.is_empty() { "none".into() } else { jointed.join(", ") };
        return Err(Fault::new("no_joint", format!("`{part}` has no joint. Parts with a joint: {list}."))
            .fix("Name a part with a joint."));
    };
    // One that follows another moves when that one does.
    let head = &model.parts[follow::head(&model.parts, model.find(part).unwrap_or(0))];
    let (part, joint) = (head.name.as_str(), head.joint.as_ref().unwrap_or(joint));
    let steps = steps.clamp(2, 16);
    let (range, whole) = match (joint.limits, joint.kind) {
        (Some(l), _) => (l, false),
        (None, JointKind::Slider) => {
            return Err(Fault::new(
                "no_limits",
                format!("The slider `{part}` has no limits, so its range is unknown."),
            )
            .fix("Give the joint limits in metres, such as `limits: [0, 0.1]`."));
        }
        (None, _) => ([0., TAU], true),
    };
    let shots: Vec<Shot> = (0..steps)
        .map(|i| {
            // A full turn would repeat its first picture at the end.
            let t = i as f64 / if whole { steps } else { steps - 1 } as f64;
            let value = range[0] + (range[1] - range[0]) * t;
            let text = match joint.kind {
                JointKind::Slider => overlay::metres(value),
                _ => format!("{:.0}\u{b0}", value.to_degrees()),
            };
            let mut pose: BTreeMap<String, f64> = shot.pose.clone();
            pose.insert(part.into(), value);
            Shot { pose, label: format!("{part} {text}"), ..shot.clone() }
        })
        .collect();
    let tiles = pictures(draw(model, &shots, tile, &[], Style::Studio, &[], true)?);
    Ok(grid(&tiles, if steps <= 6 { steps } else { columns(steps) }))
}

/// The model in black on white, with nothing else in the picture.
pub fn silhouette(model: &Model, shot: &Shot, tile: [u32; 2]) -> Result<Picture> {
    let mut tiles = pictures(draw(model, std::slice::from_ref(shot), tile, &[], Style::Silhouette, &[], false)?);
    Ok(tiles.remove(0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Part,
    Surface,
}

/// Every part or surface in its own flat colour and numbered, with a list of
/// names beside the picture. Surfaces are listed as `part / surface`.
pub fn named(model: &Model, shot: &Shot, tile: [u32; 2], by: By) -> Result<Picture> {
    let style = if by == By::Part { Style::Parts } else { Style::Surfaces };
    let all: Vec<String> = match by {
        By::Part => model.parts.iter().map(|p| p.name.clone()).collect(),
        By::Surface => model
            .parts
            .iter()
            .flat_map(|p| p.solid.surfaces.iter().map(|s| format!("{} / {}", p.name, s.name)))
            .collect(),
    };
    // Surfaces with one name are one entry, because a recipe selects them so.
    let mut numbers: BTreeMap<&str, u32> = BTreeMap::new();
    let mut names: Vec<&str> = vec![];
    let groups: Vec<u32> = all
        .iter()
        .map(|name| {
            *numbers.entry(name).or_insert_with(|| {
                names.push(name);
                names.len() as u32 - 1
            })
        })
        .collect();
    let taken = draw(model, std::slice::from_ref(shot), tile, &[], style, &groups, false)?.remove(0);
    let mut picture = taken.picture;
    let spots = spots(&taken.shown, tile[0] as usize, names.len());
    // Largest first, so what matters most has the lowest number.
    let mut order: Vec<usize> = (0..names.len()).filter(|&i| spots[i].pixels > 0).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(spots[i].pixels), i));
    let hidden: Vec<usize> = (0..names.len()).filter(|&i| spots[i].pixels == 0).collect();

    let s = overlay::letters(tile);
    let row = (LINE + 4) * s;
    let rows = ((tile[1] as i32 - 4 * s) / row).max(2) as usize;
    let room = rows * 2;
    let mut lines: Vec<(Option<(usize, usize)>, String)> =
        order.iter().enumerate().map(|(n, &i)| (Some((n + 1, i)), short(names[i]))).collect();
    lines.extend(hidden.iter().map(|&i| (None, format!("not seen: {}", short(names[i])))));
    if lines.len() > room {
        let more = lines.len() - (room - 1);
        lines.truncate(room - 1);
        lines.push((None, format!("and {more} more")));
    }

    // Numbers sit on their region where it has room and beside it otherwise.
    let unit = s as f32;
    let small: Vec<Callout> = order
        .iter()
        .enumerate()
        .filter(|(n, i)| *n < room && spots[**i].inside < 8 * s && spots[**i].pixels >= 6)
        .take(30)
        .map(|(n, &i)| Callout { number: n + 1, at: spots[i].at, ink: DARK, ring: false, hidden: false })
        .collect();
    let mut taken: Vec<[i32; 4]> = vec![[0, 0, tile[0] as i32 / 2, (LINE + 3) * s]];
    for (n, &i) in order.iter().enumerate().filter(|(_, i)| spots[**i].inside >= 8 * s) {
        let half = [(width(&(n + 1).to_string(), s) as f32 * 0.5 + 3. * unit).max(6. * unit), 6. * unit];
        overlay::badge(&mut picture, n + 1, spots[i].at, half, DARK);
        let [x, y] = spots[i].at;
        taken.push([x - half[0], y - half[1], half[0] * 2., half[1] * 2.].map(|v| v as i32));
    }
    overlay::callouts(&mut picture, &small, &taken);

    let columns: Vec<&[_]> = lines.chunks(rows).collect();
    let wide = |c: &[(Option<(usize, usize)>, String)]| c.iter().map(|l| width(&l.1, s)).max().unwrap_or(0) + 34 * s;
    let mut out =
        Picture::blank(tile[0] + columns.iter().map(|c| wide(c)).sum::<i32>() as u32, tile[1], [246, 247, 248]);
    out.place(0, 0, &picture);
    let mut x = tile[0] as i32;
    for column in columns {
        for (k, (entry, text)) in column.iter().enumerate() {
            let y = 3 * s + k as i32 * row;
            if let Some((number, i)) = entry {
                let n = number.to_string();
                out.text(x + 4 * s, y + 2 * s, s, &n, DARK);
                out.fill([x + 19 * s, y, 9 * s, 9 * s], DARK, 1.);
                out.fill([x + 20 * s, y + s, 7 * s, 7 * s], distinct(*i), 1.);
                out.text(x + 31 * s, y + 2 * s, s, text, DARK);
            } else {
                out.text(x + 4 * s, y + 2 * s, s, text, [120, 126, 134]);
            }
        }
        x += wide(column);
    }
    Ok(out)
}
/// Long names keep both ends, which carry the part and the last segment.
fn short(name: &str) -> String {
    const MOST: usize = 34;
    let c: Vec<char> = name.chars().collect();
    if c.len() <= MOST {
        return name.into();
    }
    let half = (MOST - 2) / 2;
    c[..half].iter().chain(&['.', '.']).chain(&c[c.len() - half..]).collect()
}

#[derive(Clone, Copy, Default)]
struct Spot {
    pixels: usize,
    /// The pixel deepest inside the region and its distance to the border.
    at: [f32; 2],
    inside: i32,
}
/// Where to write each region's number: a two-pass distance to the border.
fn spots(shown: &[u32], width: usize, count: usize) -> Vec<Spot> {
    let height = shown.len() / width;
    let mut far = vec![0i32; shown.len()];
    let same = |i: usize, j: usize| shown[i] == shown[j];
    for i in 0..shown.len() {
        let (x, y) = (i % width, i / width);
        if x > 0 && y > 0 && same(i, i - 1) && same(i, i - width) {
            far[i] = 1 + far[i - 1].min(far[i - width]);
        }
    }
    let mut out = vec![Spot::default(); count];
    for i in (0..shown.len()).rev() {
        let (x, y) = (i % width, i / width);
        let inner = x + 1 < width && y + 1 < height && same(i, i + 1) && same(i, i + width);
        far[i] = if inner { far[i].min(1 + far[i + 1].min(far[i + width])) } else { 0 };
        if shown[i] == EMPTY {
            continue;
        }
        let spot = &mut out[shown[i] as usize];
        spot.pixels += 1;
        if far[i] > spot.inside || spot.pixels == 1 {
            (spot.inside, spot.at) = (far[i], [x as f32 + 0.5, y as f32 + 0.5]);
        }
    }
    out
}

/// A picture beside a reference image, both at the picture's size. The
/// reference keeps its proportions and gets plain bars where it does not fit.
pub fn compare(picture: &Picture, reference: &Picture) -> Picture {
    let size = [picture.width, picture.height];
    let mut right = Picture::blank(size[0], size[1], [128, 132, 137]);
    let k = (f64::from(size[0]) / f64::from(reference.width)).min(f64::from(size[1]) / f64::from(reference.height));
    let fit = |x: u32, most: u32| ((f64::from(x) * k).round() as u32).clamp(1, most);
    let scaled = resize(reference, fit(reference.width, size[0]), fit(reference.height, size[1]));
    right.place((size[0] - scaled.width) / 2, (size[1] - scaled.height) / 2, &scaled);
    let s = overlay::letters(size);
    right.plate(size[0] as i32 - width("reference", s) - 6 * s, 0, s, "reference");
    let left = Picture { width: size[0], height: size[1], rgba: picture.rgba.clone() };
    grid(&[left, right], 2)
}
/// A place that was pointed at in a picture and where the camera has it.
pub struct Mark {
    pub label: String,
    pub given: DVec2,
    pub seen: Option<DVec2>,
}
/// The picture with every given place as an orange cross, and where the camera
/// sees it as a blue ring. `curves` are drawn in blue too.
pub fn marked(picture: &Picture, marks: &[Mark], curves: &[Vec<DVec2>]) -> Picture {
    const GIVEN: [u8; 3] = [240, 110, 10];
    const SEEN: [u8; 3] = [30, 100, 235];
    let mut out = Picture { width: picture.width, height: picture.height, rgba: picture.rgba.clone() };
    let s = overlay::letters([out.width, out.height]);
    let unit = s as f32;
    let at = |p: DVec2| p.as_vec2().to_array();
    // Far outside of the picture there is nothing to draw.
    let near = |p: &DVec2| p.is_finite() && p.abs().max_element() < 1e5;
    for c in curves {
        for w in c.windows(2).filter(|w| w.iter().all(near)) {
            out.line(at(w[0]), at(w[1]), 0.6 * unit, SEEN, 0.85);
        }
    }
    for m in marks {
        let [x, y] = at(m.given);
        if let Some(q) = m.seen.filter(near) {
            out.line([x, y], at(q), 0.4 * unit, SEEN, 0.9);
            out.ring(at(q), 5. * unit, 1.2 * unit, false, SEEN);
        }
        let r = 4. * unit;
        out.line([x - r, y], [x + r, y], 0.5 * unit, GIVEN, 1.);
        out.line([x, y - r], [x, y + r], 0.5 * unit, GIVEN, 1.);
        if !m.label.is_empty() {
            let wide = width(&m.label, s) + 6 * s;
            let left = (x as i32 + 7 * s).min(out.width as i32 - wide).max(0);
            out.plate(left, (y as i32 - 14 * s).max(0), s, &m.label);
        }
    }
    out
}
/// Average what each new pixel covers, or blend between pixels when enlarging.
pub fn resize(from: &Picture, width: u32, height: u32) -> Picture {
    // For each new row or column: the old ones it draws on, with weights.
    let taps = |new: u32, old: u32| -> Vec<Vec<(usize, f32)>> {
        let step = old as f32 / new as f32;
        let reach = step.max(1.);
        (0..new)
            .map(|i| {
                let c = (i as f32 + 0.5) * step;
                let (lo, hi) = ((c - reach).floor().max(0.) as usize, ((c + reach).ceil() as usize).min(old as usize));
                let w = |j: usize| (1. - (j as f32 + 0.5 - c).abs() / reach).max(0.);
                let sum: f32 = (lo..hi).map(w).sum();
                (lo..hi).map(|j| (j, w(j) / sum)).filter(|t| t.1 > 0.).collect()
            })
            .collect()
    };
    let (across, down) = (taps(width, from.width), taps(height, from.height));
    let mut out = Picture::blank(width, height, WHITE);
    let mut rows = vec![0f32; width as usize * from.height as usize * 3];
    for y in 0..from.height as usize {
        for (x, taps) in across.iter().enumerate() {
            for c in 0..3 {
                let v = taps.iter().map(|&(j, w)| f32::from(from.rgba[(y * from.width as usize + j) * 4 + c]) * w);
                rows[(y * width as usize + x) * 3 + c] = v.sum();
            }
        }
    }
    for (y, taps) in down.iter().enumerate() {
        for x in 0..width as usize {
            for c in 0..3 {
                let v: f32 = taps.iter().map(|&(j, w)| rows[(j * width as usize + x) * 3 + c] * w).sum();
                out.rgba[(y * width as usize + x) * 4 + c] = v.round() as u8;
            }
        }
    }
    out
}

pub fn read(bytes: &[u8]) -> Result<Picture> {
    const MOST: usize = 64 << 20;
    let bad = |e: String| Fault::new("png", format!("The image could not be read: {e}.")).fix("Use a PNG file.");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| bad(e.to_string()))?;
    let size = reader.output_buffer_size().filter(|&n| n <= MOST).ok_or_else(|| bad("it is too large".into()))?;
    let mut data = vec![0; size];
    let info = reader.next_frame(&mut data).map_err(|e| bad(e.to_string()))?;
    let channels = info.color_type.samples();
    let mut rgba = Vec::with_capacity(info.width as usize * info.height as usize * 4);
    for p in data[..info.buffer_size()].chunks_exact(channels) {
        let (c, alpha) = match *p {
            [v] => ([v; 3], 255),
            [v, a] => ([v; 3], a),
            [r, g, b] => ([r, g, b], 255),
            [r, g, b, a, ..] => ([r, g, b], a),
            [] => continue,
        };
        rgba.extend(c.map(|v| 255 - ((255 - u32::from(v)) * u32::from(alpha) / 255) as u8));
        rgba.push(255);
    }
    Ok(Picture { width: info.width, height: info.height, rgba })
}
