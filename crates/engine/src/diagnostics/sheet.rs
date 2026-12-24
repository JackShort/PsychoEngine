//! Reusable image review. Pair metadata stays attached to every tile.
use super::*;
use ::image::{Rgba, RgbaImage, imageops};
use interface::{layout::Text, text::Fonts};

fn caption(sheet: &mut RgbaImage, fonts: &mut Fonts, label: &str, x: u32, y: u32, w: u32) -> bool {
    let mut size = (w as f32 / 24.).round().clamp(13., 18.);
    let text = loop {
        let style = Text {
            size,
            line: 22.,
            family: "system".to_string(),
            lang: "en".to_string(),
            ..Default::default()
        };
        let para = fonts.paragraph(label, &style, w as f32);
        if para.size[0] <= w as f32 || size == 11. {
            break para;
        }
        size -= 1.;
    };
    let Some(line) = text.lines.first() else {
        return false;
    };
    for glyph in &line.glyphs {
        let (m, alpha) = fonts.faces[glyph.font]
            .raster
            .rasterize_indexed(glyph.index, size);
        let left = x as i32 + glyph.pos[0].round() as i32 + m.xmin;
        let top = y as i32 + glyph.pos[1].round() as i32 - (m.height as i32 + m.ymin);
        for (i, a) in alpha.into_iter().enumerate().filter(|(_, a)| *a > 0) {
            let u = left + (i % m.width) as i32;
            let v = top + (i / m.width) as i32;
            if u < x as i32 || u >= (x + w) as i32 || v < 0 || v >= sheet.height() as i32 {
                continue;
            }
            let p = sheet.get_pixel_mut(u as u32, v as u32);
            for c in 0..3 {
                p[c] = mix([232, 237, 246][c], p[c], a)
            }
        }
    }
    text.missing.is_empty() && text.size[0] <= w as f32 && text.lines.len() == 1
}
fn mix(a: u8, b: u8, alpha: u8) -> u8 {
    let w = u32::from(alpha);
    ((u32::from(a) * w + u32::from(b) * (255 - w) + 127) / 255) as u8
}
fn drawable(img: Image) -> RgbaImage {
    let mut pixels = img.pixels;
    for p in &mut pixels {
        if p[3] == 255 {
            continue;
        }
        for c in 0..3 {
            p[c] = mix(p[c], [26, 31, 42][c], p[3])
        }
        p[3] = 255
    }
    RgbaImage::from_raw(img.w, img.h, bytemuck::cast_slice(&pixels).to_vec()).unwrap()
}

pub(super) fn assemble(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let op = "view.sheet";
    let key = store::request(a)?;
    if let Some(response) = store::receipt(&db.sql, &s.actor, op, key, a)? {
        return Ok(response);
    }
    let tiles = a["tiles"].as_array().context("expected tiles")?;
    let columns = a.int("columns", 3u32.min(tiles.len() as u32))?;
    let tw = a.int("tileWidth", 384)?;
    ensure!(
        (1..=256).contains(&tiles.len()) && (1..=32).contains(&columns) && (128..=4096).contains(&tw),
        "choose 1–256 images, 1–32 columns and a tileWidth of 128–4096"
    );
    let columns = columns.min(tiles.len() as u32);
    let rows = (tiles.len() as u32).div_ceil(columns);
    let mut fonts = Fonts::portable().map_err(anyhow::Error::msg)?;
    let mut sheet = None;
    let mut records = vec![];
    let mut th = 0;
    let mut revision = String::new();
    let mut total = 0u64;
    let mut size = 0u64;
    let mut warnings = Vec::new();
    for (i, tile) in tiles.iter().enumerate() {
        let id = tile.text("artifact")?;
        let item = descriptor(db, id)?;
        ensure!(
            item["kind"] == "image/png",
            "expected a retained PNG in tile {i}"
        );
        total = total.saturating_add(u64::from(item.int("bytes", 0)?));
        ensure!(total <= 1024 * 1024 * 1024, "source images exceed 1 GiB");
        let m = &item["metadata"];
        let label = tile.opt("label").or_else(|| m.opt("label")).unwrap_or(id);
        ensure!(
            label.chars().count() <= 128 && !label.chars().any(char::is_control),
            "labels use one line of at most 128 characters"
        );
        let image = Image::decode(&bytes(db, &item)?)?;
        size += u64::from(image.w) * u64::from(image.h);
        ensure!(size <= 1_000_000_000, "source images exceed 1 billion pixels");
        if i == 0 {
            revision = item.text("revision")?.to_string();
            th = ((image.h * tw + image.w / 2) / image.w).clamp(64, tw * 3 / 2);
            let (w, h) = (columns * (tw + 6) + 6, rows * (th + 34) + 6);
            ensure!(
                w <= 16384 && h <= 16384 && u64::from(w) * u64::from(h) <= 67_108_864,
                "review sheet too large, reduce tileWidth or split into groups"
            );
            sheet = Some(RgbaImage::from_pixel(w, h, Rgba([11, 15, 23, 255])));
        }
        let output = sheet.as_mut().unwrap();
        let x = (i as u32 % columns) * (tw + 6) + 6;
        let y = (i as u32 / columns) * (th + 34) + 6;
        let scale = (tw as f64 / image.w as f64).min(th as f64 / image.h as f64);
        let w = ((image.w as f64 * scale).round() as u32).clamp(1, tw);
        let h = ((image.h as f64 * scale).round() as u32).clamp(1, th);
        let img = drawable(image);
        let reduced = imageops::resize(&img, w, h, imageops::FilterType::Triangle);
        let u = x + (tw - w) / 2;
        let v = y + (th - h) / 2;
        imageops::replace(output, &reduced, i64::from(u), i64::from(v));
        if !caption(output, &mut fonts, label, x + 4, y + th + 4, tw - 8) {
            warnings.push(format!(
                "Tile {i} caption clipped or contains unsupported glyphs"
            ))
        }
        records.push(json!({"artifact":id,"sourceDigest":item["digest"],"revision":item["revision"],
            "label":label,"rect":[u,v,w,h],"build":m["build"],"tick":m["tick"],"scope":m["scope"],"channel":m["label"],
            "conditions":m["conditions"]}));
    }
    let sheet = sheet.unwrap();
    let (width, height) = sheet.dimensions();
    let meta = json!({"operation":op,"label":"review","width":width,"height":height,
        "columns":columns,"rows":rows,"tiles":records,"warnings":warnings});
    let blob = Blob::make(
        db,
        "image/png",
        &preview::png_bytes(width, height, sheet.as_raw())?,
        meta,
    )?;
    store::once(&db.sql, &s.actor, op, a, |sql| {
        store::check_active(sql, s)?;
        blob.save(sql, &revision)?;
        store::event(
            sql,
            "evidence.created",
            &s.actor,
            &json!({"operation":op,"image":blob.id,"revision":revision}),
        )?;
        Ok(
            json!({"image":blob.id,"width":width,"height":height,"columns":columns,"rows":rows,"tiles":records,"warnings":warnings}),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_labels_have_visible_pixels() {
        let mut canvas = RgbaImage::new(420, 32);
        let mut fonts = Fonts::portable().unwrap();
        assert!(caption(
            &mut canvas,
            &mut fonts,
            "Grazing light · 150 W",
            6,
            2,
            402
        ));
        assert!(canvas.pixels().filter(|p| p[1] > 40).count() > 100);
    }
}
