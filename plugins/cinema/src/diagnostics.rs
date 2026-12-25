//! Read-only review of committed frames, including interrupted renders.
//! A matching compressed-file digest proves exact identity. A differing
//! digest requires decoding before measuring the pinned pixel tolerance.
use super::*;
use exr::prelude::{
    AnyChannels, FlatSamples, Image, Layer, MetaData, read_first_flat_layer_from_file,
};
use engine::image::measure;
use std::collections::BTreeSet;
type Flat = Image<Layer<AnyChannels<FlatSamples>>>;

struct Film {
    id: String,
    plan: Plan,
    dir: PathBuf,
}
impl Film {
    fn open(db: &Db, id: &str) -> Result<Self> {
        Ok(Self {
            id: id.into(),
            plan: plan::read(db, id)?,
            dir: plan::folder(db, id)?,
        })
    }
    fn receipt(&self, frame: u32) -> Result<Value> {
        ensure!(
            self.plan.settings.frames.binary_search(&frame).is_ok(),
            "frame {frame} is outside plan {}",
            self.id
        );
        let item = records::saved(&self.dir, &self.id, frame);
        ensure!(
            item["sample"]["frame"] == frame
                && item["timecode"] == sheet::timecode(frame, self.plan.sequence.fps),
            "no complete receipt or invalid timestamp for frame {frame} in {}",
            self.id
        );
        Ok(item)
    }
    fn device(&self) -> Option<Value> {
        let path = project::local(&self.dir, "manifest.json").ok()?;
        let manifest: Value = project::json_file(path).ok()?;
        if manifest["plan"] != self.id || manifest["buildSeal"] != self.plan.seal {
            return None;
        }
        let info = &manifest["device"];
        // A traced film was drawn by the native player.
        let host = ["browser", "player"].into_iter().find(|k| !info[k].is_null())?;
        if info["device"].is_null() {
            return None;
        }
        Some(json!({host:info[host],"adapter":info["device"]}))
    }
    fn files(&self) -> Vec<String> {
        let s = &self.plan.settings;
        let mut names = Vec::new();
        if s.has("png") {
            names.push("png".into());
        }
        if s.has("exr") {
            names.push("beauty".into());
        }
        names.extend(s.passes.clone());
        names
    }
    fn validate(&self, row: &Value, frame: u32, plane: &str) -> Result<(String, String)> {
        let name = match plane {
            "png" => format!("png/{frame:06}.png"),
            "beauty" => format!("exr/{frame:06}.exr"),
            _ => {
                clock::pass(plane)?;
                format!("passes/{plane}/{frame:06}.exr")
            }
        };
        let file = &row["files"][&name];
        records::check(&self.dir, &name, file)
            .with_context(|| format!("uncertified {name} in {}", self.id))?;
        Ok((name, file.text("sha256")?.into()))
    }
    fn select(&self, a: &Value, other: Option<&Self>) -> Result<Vec<u32>> {
        let frames = if ["frames", "frame", "shot", "range", "stride"]
            .iter()
            .any(|k| a.get(k).is_some())
        {
            plan::select(&self.plan.sequence, a, true)?.1
        } else {
            self.plan
                .settings
                .frames
                .iter()
                .copied()
                .filter(|i| other.is_none_or(|x| x.plan.settings.frames.binary_search(i).is_ok()))
                .collect()
        };
        ensure!(
            !frames.is_empty() && frames.len() <= 64,
            "choose 1–64 common frames, or split the review into batches"
        );
        Ok(frames)
    }
    fn png(&self, file: &str) -> Result<engine::image::Image> {
        let path = project::local(&self.dir, file)?;
        ensure!(
            fs::metadata(&path)?.len() <= 64 * 1024 * 1024,
            "oversized PNG"
        );
        let img = engine::image::Image::decode(&fs::read(path)?)?;
        let s = &self.plan.settings;
        ensure!(img.w == s.width && img.h == s.height, "invalid PNG extent");
        Ok(img)
    }
    fn linear(&self, file: &str, kind: &str) -> Result<Flat> {
        let path = project::local(&self.dir, file)?;
        let s = &self.plan.settings;
        ensure!(
            fs::metadata(&path)?.len() <= 192 * 1024 * 1024,
            "oversized OpenEXR"
        );
        let info = MetaData::read_from_file(&path, true)?;
        let header = info.headers.first().context("empty EXR")?;
        ensure!(
            info.headers.len() == 1
                && !header.deep
                && header.layer_size.width() == s.width as usize
                && header.layer_size.height() == s.height as usize
                && header.channels.list.len() <= 4,
            "unexpected OpenEXR extent or layers"
        );
        let img = read_first_flat_layer_from_file(path)?;
        let layer = &img.layer_data;
        if !matches!(
            kind,
            "materialId" | "objectId" | "normal" | "depth" | "motion"
        ) {
            use exr::meta::attribute::Chromaticities;
            use exr::prelude::Vec2;
            ensure!(
                img.attributes.chromaticities
                    == Some(Chromaticities {
                        red: Vec2(0.64, 0.33),
                        green: Vec2(0.3, 0.6),
                        blue: Vec2(0.15, 0.06),
                        white: Vec2(0.3127, 0.329)
                    }),
                "unsupported EXR primaries"
            );
        }
        let names = match kind {
            "objectId" | "materialId" => vec!["ID"],
            "depth" => vec!["Z"],
            "motion" => vec!["X", "Y"],
            "normal" => vec!["X", "Y", "Z"],
            "beauty" => vec!["A", "B", "G", "R"],
            _ => vec!["B", "G", "R"],
        };
        let [p, q] = self.plan.sequence.fps;
        let frame = Path::new(file)
            .file_stem()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse::<i32>().ok())
            .context("invalid frame filename")?;
        let index = exr::prelude::Text::from("filmFrame");
        ensure!(
            matches!(layer.attributes.other.get(&index),Some(exr::meta::attribute::AttributeValue::I32(v)) if *v==frame),
            "wrong frame metadata in {file}"
        );
        ensure!(
            layer.attributes.frames_per_second == Some((p as i32, q))
                && layer.channel_data.list.len() == names.len(),
            "wrong rate or channels in {file}"
        );
        for (entry, name) in layer.channel_data.list.iter().zip(names) {
            let ty = match entry.sample_data {
                FlatSamples::F16(_) => !matches!(kind, "objectId" | "materialId" | "depth"),
                FlatSamples::U32(_) => matches!(kind, "objectId" | "materialId"),
                FlatSamples::F32(_) => kind == "depth",
            };
            ensure!(
                ty && entry.name.to_string() == name
                    && entry.sample_data.len() == s.width as usize * s.height as usize,
                "wrong channel type, name or sample count in {file}"
            );
        }
        Ok(img)
    }
}

fn compare_png(a: &engine::image::Image, b: &engine::image::Image, profile: &Value) -> Result<Value> {
    ensure!((a.w, a.h) == (b.w, b.h), "display extents differ");
    let whole = measure::all(a);
    let d = measure::codes(a, b, whole);
    let pass = d.mean
        <= profile["displayRgbMeanAbsolute8"]
            .as_f64()
            .context("missing display comparison rule")?
        && u64::from(d.p99)
            <= profile["displayRgbP99Absolute8"]
                .as_u64()
                .context("missing display percentile rule")?;
    let mut out = json!({"compared":"display RGB8","match":pass,"equalPixels":d.max==0,"meanAbsolute8":d.mean,"p99Absolute8":d.p99,
        "maxAbsolute8":d.max,"samples":d.samples});
    if d.max > 0 {
        // In words too, so that a shift is not taken for a change of light.
        let analysis = measure::difference(a, b, whole);
        for key in ["summary", "psnr", "ssim", "exposureStops", "contrastRatio", "colorCast", "shift"] {
            out[key] = analysis[key].clone();
        }
    }
    Ok(out)
}
fn compare_linear(a: &Flat, b: &Flat, kind: &str, profile: &Value) -> Result<Value> {
    let mut squared = 0f64;
    let mut max = 0f64;
    let mut count = 0u64;
    let mut exact = true;
    for (l, r) in a
        .layer_data
        .channel_data
        .list
        .iter()
        .zip(&b.layer_data.channel_data.list)
    {
        ensure!(
            l.name == r.name && l.sample_data.len() == r.sample_data.len(),
            "different OpenEXR channels"
        );
        let alpha = l.name.to_string() == "A";
        for (x, y) in l
            .sample_data
            .values_as_f32()
            .zip(r.sample_data.values_as_f32())
        {
            let d = (f64::from(x) - f64::from(y)).abs();
            ensure!(
                d.is_finite() && (!alpha || d == 0.),
                "nonfinite sample or differing alpha"
            );
            exact &= d == 0.;
            if !alpha {
                max = max.max(d);
                squared += d * d;
                count += 1;
            }
        }
    }
    let error = (squared / count as f64).sqrt();
    let discrete = matches!(
        kind,
        "objectId" | "materialId" | "depth" | "normal" | "motion"
    );
    let pass = if discrete {
        exact
    } else {
        error
            <= profile["linearRgbRmse"]
                .as_f64()
                .context("missing HDR comparison rule")?
    };
    Ok(
        json!({"compared":if discrete{"unfiltered values"}else{"linear RGB"},"match":pass,"equalPixels":exact,
        "rmse":error,"maximumAbsolute":max,"samples":count}),
    )
}

fn pose(row: &Value) -> Value {
    let sample = &row["sample"];
    let views=sample["views"].as_array().into_iter().flatten().map(|v|
        json!({"shot":v["shot"],"cut":v["cut"],"weight":v["weight"],"camera":v["camera"],"state":v["state"]})).collect::<Vec<_>>();
    json!({"views":views,"time":sample["time"],"samples":sample["samples"],"fps":sample["fps"],"take":sample["take"],
        "crop":sample["viewport"]["crop"],"sensorMm":sample["viewport"]["sensorMm"]})
}
pub(super) fn compare(db: &Db, a: &Value) -> Result<Value> {
    let left = Film::open(db, a.text("left")?)?;
    let right = Film::open(db, a.text("right")?)?;
    let selected = left.select(a, Some(&right))?;
    let mode = a.opt("mode").unwrap_or("pixels");
    ensure!(matches!(mode, "pose" | "pixels"), "compare pose or pixels");
    let profile = &left.plan.renderer["comparison"];
    let files = left.files();
    let other = right.files();
    let names: Vec<String> = if mode == "pose" {
        Vec::new()
    } else {
        let one = &left.plan.settings;
        let two = &right.plan.settings;
        ensure!(
            one.width == two.width && one.height == two.height,
            "compare pose when resolution differs"
        );
        ensure!(
            profile.is_object() && profile == &right.plan.renderer["comparison"],
            "plans do not pin the same tolerance"
        );
        let names: Vec<String> = a
            .get("channels")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_else(|| {
                files
                    .iter()
                    .filter(|n| other.contains(*n))
                    .cloned()
                    .collect()
            });
        ensure!(
            !names.is_empty()
                && names.len() <= files.len()
                && names.iter().all(|n| files.contains(n) && other.contains(n))
                && names.iter().collect::<BTreeSet<_>>().len() == names.len(),
            "choose common, distinct output channels"
        );
        names
    };
    let same_take = left.plan.build == right.plan.build
        && left.plan.seal == right.plan.seal
        && left.plan.state_hash == right.plan.state_hash
        && left.plan.event_hash == right.plan.event_hash
        && left.plan.recording.integrity == right.plan.recording.integrity;
    let same_renderer =
        left.plan.renderer == right.plan.renderer && left.plan.engine == right.plan.engine;
    let same_budget = left.plan.settings.rays == right.plan.settings.rays
        && left.plan.settings.shadows == right.plan.settings.shadows;
    let a_device = left.device();
    let b_device = right.device();
    let same_device = a_device
        .as_ref()
        .zip(b_device.as_ref())
        .map(|(l, r)| l == r);
    let mut rows = Vec::new();
    let mut pass =
        same_take && (mode == "pose" || same_renderer && same_budget && same_device != Some(false));
    for frame in selected {
        let l = left.receipt(frame)?;
        let r = right.receipt(frame)?;
        let matched_pose = pose(&l) == pose(&r);
        let mut ok = matched_pose;
        let mut channels = json!({});
        for name in &names {
            let (lf, lh) = left.validate(&l, frame, name)?;
            let (rf, rh) = right.validate(&r, frame, name)?;
            let key = if name == "png" { "beauty" } else { name };
            let schedule =
                l["schedule"][key].is_string() && l["schedule"][key] == r["schedule"][key];
            let mut delta = if lh == rh && !a.flag("decode") {
                json!({"match":true,"equalPixels":true,"compared":"SHA-256"})
            } else if name == "png" {
                compare_png(&left.png(&lf)?, &right.png(&rf)?, profile)?
            } else {
                compare_linear(
                    &left.linear(&lf, name)?,
                    &right.linear(&rf, name)?,
                    name,
                    profile,
                )?
            };
            ok &= schedule && delta["match"] == true;
            delta["equalFiles"] = json!(lh == rh);
            delta["sameSchedule"] = json!(schedule);
            delta["left"] = json!(format!("{}/{lf}", plan::root(&left.id)));
            delta["right"] = json!(format!("{}/{rf}", plan::root(&right.id)));
            channels[name] = delta;
        }
        pass &= ok;
        rows.push(
            json!({"frame":frame,"timecode":l["timecode"],"samePoseAndTime":matched_pose,
            "match":ok,"channels":channels}),
        );
    }
    let mut result = json!({"left":left.id,"right":right.id,"mode":mode,"match":pass,"sameTake":same_take,
        "sameRenderer":same_renderer,"sameLightingBudget":same_budget,"profile":profile,"rows":rows,
        "sameReportedDevice":same_device,"leftDevice":a_device,"rightDevice":b_device});
    if a.flag("sheet") {
        let pair = paired(
            db,
            &left,
            &right,
            &rows,
            a.int("tileWidth", 480)?,
            mode == "pixels",
        )?;
        result["artifact"] = pair["artifact"].clone();
        result["path"] = pair["path"].clone();
        result["pairs"] = pair["pairs"].clone();
    }
    Ok(result)
}

use ::image::{Rgb, RgbImage, imageops};
fn rgb_image(img: engine::image::Image) -> Result<RgbImage> {
    let rgb = img.pixels.iter().flat_map(|v| [v[0], v[1], v[2]]).collect();
    RgbImage::from_raw(img.w, img.h, rgb).context("malformed RGB data")
}
fn display_tile(img: engine::image::Image, tw: u32, th: u32) -> Result<(Value, RgbImage)> {
    let mut sum = 0f64;
    let mut clipped = 0u64;
    let mut black = 0u64;
    for p in &img.pixels {
        sum += f64::from(p[0]) * 0.2126 + f64::from(p[1]) * 0.7152 + f64::from(p[2]) * 0.0722;
        clipped += u64::from(p[..3].contains(&255));
        black += u64::from(p[..3] == [0, 0, 0]);
    }
    let n = img.pixels.len() as f64;
    let tile = imageops::resize(&rgb_image(img)?, tw, th, imageops::FilterType::Triangle);
    Ok((
        json!({"format":"sRGB8","displayLuma8":sum/n,"clippedFraction":clipped as f64/n,"blackFraction":black as f64/n}),
        tile,
    ))
}
fn linear_tile(
    img: &Flat,
    name: &str,
    look: media::Look,
    tw: u32,
    th: u32,
) -> Result<(Value, RgbImage)> {
    let layer = &img.layer_data;
    let mut stats = json!({});
    let w = layer.size.width();
    let h = layer.size.height();
    let pixels = w * h;
    let mut samples = vec![[0f32; 4]; (tw * th) as usize];
    let mut luminance = 0.;
    let mut peak = f32::MIN;
    let mut high = 0u64;
    let mut colors = BTreeSet::new();
    let id = matches!(name, "materialId" | "objectId");
    let scene_rgb = !matches!(
        name,
        "materialId" | "objectId" | "normal" | "depth" | "motion"
    );
    for (index, c) in layer.channel_data.list.iter().enumerate() {
        let label = c.name.to_string();
        let component = match label.as_str() {
            "R" | "X" => 0,
            "G" | "Y" => 1,
            "B" => 2,
            "Z" if name == "normal" => 2,
            _ => 0,
        };
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        let mut sum = 0.;
        let mut active = 0u64;
        let mut squared = 0.;
        for (i, value) in c.sample_data.values_as_f32().enumerate() {
            ensure!(value.is_finite(), "nonfinite {label} in {name}");
            min = min.min(value);
            max = max.max(value);
            active += u64::from(value != 0.);
            sum += f64::from(value);
            squared += f64::from(value).powi(2);
            let x = (i % w) * tw as usize / w;
            let y = (i / w) * th as usize / h;
            let sample = &mut samples[x + y * tw as usize];
            if index == 0 {
                sample[3] += 1.;
            }
            if label == "A" {
                continue;
            }
            if id {
                let tag = value as u32;
                ensure!(tag <= 0xffffff, "invalid semantic ID");
                colors.insert(tag);
                ensure!(colors.len() <= 262144, "excessive semantic IDs");
                // Center-point lookup for a discrete thumbnail. Never
                // interpolate the stored integer identifiers.
                if (i % w) == ((2 * x + 1) * w / (2 * tw as usize))
                    && (i / w) == ((2 * y + 1) * h / (2 * th as usize))
                {
                    let byte = world::mix(tag).to_le_bytes();
                    *sample = [byte[0] as f32, byte[1] as f32, byte[2] as f32, 1.];
                }
            } else {
                sample[component] += value;
                if scene_rgb {
                    peak = peak.max(value);
                    high += u64::from(value > 1.);
                }
            }
        }
        let mean = sum / pixels as f64;
        if scene_rgb && label != "A" {
            luminance += [0.2126, 0.7152, 0.0722][component] * mean;
        }
        if label == "A" {
            ensure!(min == 1. && max == 1., "beauty lost opaque alpha coverage");
        }
        stats[&label] = json!({"min":min,"max":max,"mean":mean,"rms":(squared/pixels as f64).sqrt(),"nonzero":active,
            "type":match c.sample_data{FlatSamples::F16(_)=>"half",FlatSamples::F32(_)=>"float",FlatSamples::U32(_)=>"uint"}});
    }
    if !id {
        for sample in &mut samples {
            let n = sample[3].max(1.);
            for v in &mut sample[..3] {
                *v /= n;
            }
            sample[3] = 1.;
        }
    }
    let mut result = json!({"format":"OpenEXR","compression":format!("{:?}",layer.encoding.compression),
        "channels":stats,"pixels":pixels,"primaries":img.attributes.chromaticities.map(|_|"sRGB D65")});
    let tile = if scene_rgb {
        result["meanLinearLuminance"] = json!(luminance);
        result["peak"] = json!(peak);
        result["componentsAboveOne"] = json!(high);
        result["thumbnail"] = json!("linear box average then display transform");
        let png = media::display(tw, th, &samples, look, None)?;
        rgb_image(engine::image::Image::decode(&png)?)?
    } else {
        result["thumbnail"] = json!(match name {
            "normal" => "XYZ signed to RGB",
            "depth" => "Z / (Z + 20m)",
            "motion" => "XY centered on 0.5, +/- 16px",
            _ => "integer ID palette, nearest",
        });
        if id {
            result["distinctIds"] = json!(colors.len());
        }
        RgbImage::from_fn(tw, th, |x, y| {
            let p = samples[(x + y * tw) as usize];
            let rgb = match name {
                "normal" => [p[0] * 0.5 + 0.5, p[1] * 0.5 + 0.5, p[2] * 0.5 + 0.5],
                "depth" => [p[0] / (p[0] + 20.); 3],
                "motion" => [p[0] / 32. + 0.5, p[1] / 32. + 0.5, 0.5],
                _ => [p[0] / 255., p[1] / 255., p[2] / 255.],
            };
            Rgb(rgb.map(|v| (255. * v).round().clamp(0., 255.) as u8))
        })
    };
    Ok((result, tile))
}
pub(super) fn inspect(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let film = Film::open(db, a.text("plan")?)?;
    let selected = film.select(a, None)?;
    let settings = &film.plan.settings;
    let available = film.files();
    let names: Vec<String> = a
        .get("channels")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or(available.clone());
    ensure!(
        !names.is_empty()
            && names.iter().all(|n| available.contains(n))
            && names.iter().collect::<BTreeSet<_>>().len() == names.len(),
        "choose distinct output planes from {available:?}"
    );
    let tw = a.int("tileWidth", 384.min(settings.width))?;
    ensure!(
        (64..=settings.width).contains(&tw),
        "tile width must fit the frame and be at least 64 pixels"
    );
    let th = ((settings.height as f64 * tw as f64 / settings.width as f64).round() as u32).max(1);
    let w = (tw + 6)
        .checked_mul(names.len() as u32)
        .and_then(|v| v.checked_add(6))
        .context("review sheet width overflow")?;
    let h = (th + 28)
        .checked_mul(selected.len() as u32)
        .and_then(|v| v.checked_add(6))
        .context("review sheet height overflow")?;
    let mut sheet = RgbImage::from_pixel(w, h, Rgb([15, 18, 22]));
    let mut rows = Vec::new();
    for (index, frame) in selected.iter().copied().enumerate() {
        let row = film.receipt(frame)?;
        let view = &row["sample"]["views"][0];
        let look = media::Look::from_sample(&row["sample"])?;
        let mut channels = json!({});
        for (column, name) in names.iter().enumerate() {
            store::check_active(&db.sql, s)?;
            let (file, digest) = film.validate(&row, frame, name)?;
            let (mut stats, tile) = if name == "png" {
                display_tile(film.png(&file)?, tw, th)?
            } else {
                linear_tile(&film.linear(&file, name)?, name, look, tw, th)?
            };
            let x = 6 + column as u32 * (tw + 6);
            let y = 6 + index as u32 * (th + 28);
            imageops::replace(&mut sheet, &tile, i64::from(x), i64::from(y));
            let label = format!("{frame:06} / {} / {name}", view.text("shot")?);
            sheet::text(&mut sheet, x, y + th + 5, tw, &label);
            stats["path"] = json!(format!("{}/{file}", plan::root(&film.id)));
            stats["sha256"] = json!(digest);
            stats["rect"] = json!([x, y, tw, th]);
            channels[name] = stats;
        }
        let b = &row["reports"]["beauty"];
        rows.push(json!({"frame":frame,"timecode":row["timecode"],"seconds":row["seconds"],"shot":view["shot"],
            "camera":view["camera"],"cut":view["cut"],"state":view["state"],"channels":channels,
            "timing":row["sample"]["time"],"lighting":b["lighting"],"irradiance":b["irradiance"],
            "samples":b["samples"],"draws":b["draws"],"cast":b["cast"],"clippedFraction":b["clippedFraction"]}));
    }
    let bytes = media::png_bytes(w, h, sheet.as_raw())?;
    let artifact = records::artifact(
        db,
        &film.plan.revision,
        "image/png",
        &bytes,
        json!({"plan":film.id,"kind":"film.channels","frames":selected,"channels":names}),
    )?;
    let path = format!("inspections/{artifact}.png");
    records::put(&film.dir, &path, &bytes)?;
    Ok(
        json!({"plan":film.id,"build":film.plan.build,"take":film.plan.recording.integrity,"revision":film.plan.revision,
        "stateHash":film.plan.state_hash,"source":"verified, decoded committed images","channels":names,
        "artifact":artifact,"path":format!("{}/{path}",plan::root(&film.id)),"rows":rows}),
    )
}

/// A review sheet is additional evidence. Numeric comparisons above always
/// operate on full-resolution decoded samples before any thumbnail filter.
fn paired(
    db: &Db,
    left: &Film,
    right: &Film,
    rows: &[Value],
    tw: u32,
    delta: bool,
) -> Result<Value> {
    let l = &left.plan.settings;
    let r = &right.plan.settings;
    ensure!(
        l.has("png") && r.has("png"),
        "a paired sheet requires both PNG outputs"
    );
    ensure!(
        l.width * r.height == r.width * l.height,
        "a paired sheet requires a common aspect ratio"
    );
    ensure!(
        (128..=768).contains(&tw),
        "paired tileWidth must be 128–768"
    );
    let th = (tw as f64 * l.height as f64 / l.width as f64)
        .round()
        .max(1.) as u32;
    let w = 6 + (tw + 6) * if delta { 3 } else { 2 };
    let h = 6 + (th + 28) * rows.len() as u32;
    ensure!(
        h <= 8192 && u64::from(w) * u64::from(h) <= 16_777_216,
        "split the paired review sheet into smaller groups"
    );
    let mut sheet = RgbImage::from_pixel(w, h, Rgb([15, 18, 22]));
    let mut pairs = Vec::new();
    let thumb = |img: &RgbImage| imageops::resize(img, tw, th, imageops::FilterType::Triangle);
    for (i, row) in rows.iter().enumerate() {
        let frame = row.int("frame", 0)?;
        let read = |film: &Film| -> Result<(String, RgbImage)> {
            let rec = film.receipt(frame)?;
            let (name, _) = film.validate(&rec, frame, "png")?;
            Ok((
                format!("{}/{name}", plan::root(&film.id)),
                rgb_image(film.png(&name)?)?,
            ))
        };
        let (lfile, a) = read(left)?;
        let (rfile, b) = read(right)?;
        let y = 6 + i as u32 * (th + 28);
        let mut add = |col: u32, tag: &str, tile: RgbImage| {
            let x = 6 + col * (tw + 6);
            imageops::replace(&mut sheet, &tile, i64::from(x), i64::from(y));
            sheet::text(
                &mut sheet,
                x,
                y + th + 5,
                tw,
                &format!("{frame:06} / {tag}"),
            );
            [x, y, tw, th]
        };
        let left_rect = add(0, "LEFT", thumb(&a));
        let right_rect = add(1, "RIGHT", thumb(&b));
        let mut pair = json!({"frame":frame,"left":lfile,"right":rfile,"leftRect":left_rect,"rightRect":right_rect});
        if delta {
            ensure!(a.dimensions() == b.dimensions(), "pair extents differ");
            // Max-pool absolute differences so sparse divergent pixels remain
            // visible even on a tiny proof. Amplify for visualization only.
            let mut peak = RgbImage::new(tw, th);
            for (x, y, p) in a.enumerate_pixels() {
                let q = b.get_pixel(x, y);
                let pixel = peak.get_pixel_mut(x * tw / l.width, y * th / l.height);
                for k in 0..3 {
                    pixel[k] = pixel[k].max(p[k].abs_diff(q[k]).saturating_mul(8));
                }
            }
            pair["differenceRect"] = json!(add(2, "MAX DELTA X8", peak));
            pair["difference"] =
                json!("per-channel max RGB8 absolute difference per tile pixel, multiplied by 8");
        }
        pairs.push(pair);
    }
    let png = media::png_bytes(w, h, sheet.as_raw())?;
    let artifact = records::artifact(
        db,
        &right.plan.revision,
        "image/png",
        &png,
        json!({"kind":"film.pairs","left":left.id,"right":right.id,"tiles":pairs.len()}),
    )?;
    let path = format!("inspections/{artifact}.png");
    records::put(&right.dir, &path, &png)?;
    Ok(json!({"artifact":artifact,"path":format!("{}/{path}",plan::root(&right.id)),"pairs":pairs}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_that_differs_says_how_and_the_plan_says_whether_it_matters() {
        let flat = |code: u8| engine::image::Image { w: 32, h: 32, pixels: vec![[code, code, code, 255]; 1024] };
        let rule = |mean: f64| json!({"displayRgbMeanAbsolute8":mean,"displayRgbP99Absolute8":8});
        let same = compare_png(&flat(90), &flat(90), &rule(0.5)).unwrap();
        assert_eq!((&same["match"], &same["equalPixels"], &same["maxAbsolute8"]), (&json!(true), &json!(true), &json!(0)));
        assert!(same.get("summary").is_none());
        let off = compare_png(&flat(96), &flat(90), &rule(0.5)).unwrap();
        assert_eq!((&off["match"], &off["meanAbsolute8"], &off["p99Absolute8"], &off["samples"]), (&json!(false), &json!(6.), &json!(6), &json!(3072)));
        assert!(off["summary"].as_str().unwrap().starts_with("Brighter by 0.19 stops"), "{off}");
        assert_eq!(compare_png(&flat(96), &flat(90), &rule(7.)).unwrap()["match"], true);
        assert!(compare_png(&flat(1), &engine::image::Image { w: 1, h: 1, pixels: vec![[0; 4]] }, &rule(1.)).is_err());
    }
}
