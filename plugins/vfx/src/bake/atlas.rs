//! View-dependent atlas assembly for verified 8-bit PNG frame artifacts.
use super::*;
use png::{BitDepth, ColorType};
const MAX_PIXELS: u64 = 8192 * 8192;
const MAX_PNG_BYTES: usize = 64 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;

pub(crate) fn decode(bytes: &[u8], width: u32, height: u32, opaque: bool) -> Check<Vec<u8>> {
    if bytes.len() > MAX_PNG_BYTES {
        return Err("PNG exceeds 64 MiB".into());
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_limits(png::Limits {
        bytes: (MAX_PIXELS as usize) * 4 + 4 * 1024 * 1024,
    });
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let info = reader.info();
    if info.width != width || info.height != height || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!(
            "expected a {width} by {height} frame within bake limits"
        ));
    }
    if info.bit_depth != BitDepth::Eight
        || !matches!(info.color_type, ColorType::Rgb | ColorType::Rgba)
        || info.trns.is_some()
        || info.animation_control.is_some()
    {
        return Err("each frame must be static 8-bit display sRGB RGB or RGBA".into());
    }
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG frame buffer size overflow".to_string())?;
    let mut data = vec![0; buf_size];
    let output = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
    reader.finish().map_err(|e| e.to_string())?;
    if output.color_type == ColorType::Rgba {
        if opaque && data.chunks_exact(4).any(|px| px[3] != 255) {
            return Err("nonopaque frame requires straight alpha".into());
        }
        return Ok(data);
    }
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for px in data.chunks_exact(3) {
        rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
    }
    Ok(rgba)
}

fn encode(data: &[u8], width: u32, height: u32) -> Check<Vec<u8>> {
    let mut png = vec![];
    {
        let mut enc = png::Encoder::new(&mut png, width, height);
        enc.set_color(ColorType::Rgba);
        enc.set_depth(BitDepth::Eight);
        enc.set_source_srgb(png::SrgbRenderingIntent::RelativeColorimetric);
        enc.set_compression(png::Compression::Fast);
        enc.set_filter(png::Filter::Sub);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(data).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    Ok(png)
}

fn copy_extruded(target: &mut [u8], stride: u32, frame: &[u8], rect: [u32; 4], pad: u32) {
    let [x, y, width, height] = rect;
    for row in (y - pad)..(y + height + pad) {
        let source = (row.clamp(y, y + height - 1) - y) * width;
        let target_row = row * stride;
        for col in (x - pad)..(x + width + pad) {
            let src = ((source + col.clamp(x, x + width - 1) - x) * 4) as usize;
            let dst = ((target_row + col) * 4) as usize;
            target[dst..dst + 4].copy_from_slice(&frame[src..src + 4]);
        }
    }
}

pub(super) fn compose(
    v: &Value,
    files: &Files,
    source: &Value,
    products: &mut Vec<Product>,
) -> Check<Value> {
    fields(
        v,
        "camera width height padding fps anchor bounds columns frameCount images alpha firstCenter loop",
    )?;
    let images = arr(v, "images", 0, 256)?;
    let planned = images.is_empty();
    let count = uint(
        v,
        "frameCount",
        if planned { 24 } else { images.len() as u32 },
        1,
        256,
    )?;
    if !planned && images.len() != count as usize {
        return Err("frameCount must match images".into());
    }
    let width = uint(v, "width", 256, 1, MAX_EDGE)?;
    let height = uint(v, "height", 144, 1, MAX_EDGE)?;
    let padding = uint(v, "padding", 2, 0, 32)?;
    let columns = uint(v, "columns", (count as f32).sqrt().ceil() as u32, 1, count)?;
    let rows = count.div_ceil(columns);
    let stride = width + 2 * padding;
    let step = height + 2 * padding;
    let w = stride.checked_mul(columns).ok_or("atlas width overflow")?;
    let h = step.checked_mul(rows).ok_or("atlas height overflow")?;
    if w > MAX_EDGE || h > MAX_EDGE {
        return Err(format!("atlas exceeds {MAX_EDGE} pixels per edge"));
    }
    if !planned && u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("native bake exceeds 8192x8192 pixels. Use smaller frames, page the images or assemble the plan locally".into());
    }
    let fps = uint(v, "fps", 24, 1, 120)?;
    let alpha = text(v, "alpha", "opaque")?;
    if !matches!(alpha, "opaque" | "straight") {
        return Err("expected opaque or straight alpha".into());
    }
    let anchor = match v.get("anchor") {
        Some(x) => vector::<2>(x, "anchor")?,
        None => [0.5, 0.5],
    };
    let bounds = match v.get("bounds") {
        Some(x) => vector::<4>(x, "bounds")?,
        None => [0., 0., 1., 1.],
    };
    if !anchor.iter().chain(&bounds).all(|u| (0.0..=1.).contains(u))
        || bounds[0] >= bounds[2]
        || bounds[1] >= bounds[3]
    {
        return Err("expected normalized anchor and bounds [left,top,right,bottom]".into());
    }
    let interval = match v.get("loop") {
        Some(x) => {
            let [a, b] = vector::<2>(x, "loop")?;
            if a < 0. || a >= b || b > count as f32 || a.fract() != 0. || b.fract() != 0. {
                return Err("expected loop [first,stop) within frameCount".into());
            }
            [a as u32, b as u32]
        }
        None => [0, count],
    };
    let default = json!({});
    let c = v.get("camera").unwrap_or(&default);
    if !planned && v.get("camera").is_none() {
        return Err("supply the source camera for a rendered atlas".into());
    }
    fields(c, "eye target fov aperture focusMeters")?;
    let camera = clock::camera(c, width, height)?;
    let first = num(v, "firstCenter", 30. / fps as f32, 0., 5_184_000.)? as f64;
    let mut atlas = if planned {
        Vec::new()
    } else {
        vec![0; (w as usize) * (h as usize) * 4]
    };
    let mut frames = vec![];
    for i in 0..count {
        let rect = [
            i % columns * stride + padding,
            i / columns * step + padding,
            width,
            height,
        ];
        let mut row = json!({"index":i,"rect":rect,"takeTick":first+i as f64*60./fps as f64});
        if !planned {
            let id = images[i as usize]
                .as_str()
                .ok_or("images needs input PNG IDs")?;
            let data = files
                .get(id)
                .ok_or_else(|| format!("missing image input {id}"))?;
            let rgba = decode(data, width, height, alpha == "opaque")
                .map_err(|e| format!("images[{i}]: {e}"))?;
            copy_extruded(&mut atlas, w, &rgba, rect, padding);
            row["image"] = json!(id);
            row["sha256"] = json!(sha(data));
        }
        frames.push(row)
    }
    let mut meta = json!({"format":"vfx.atlas/1","source":source,"cameraDependent":true,
        "camera":camera,"sensorMm":36,"frameCount":count,"fps":[fps,1],
        "tile":[width,height],"size":[w,h],"grid":[columns,rows],"padding":padding,
        "gutter":"extrude","alpha":alpha,"colorSpace":"sRGB","anchor":anchor,
        "bounds":bounds,"coordinateSpace":"normalized tile, origin top left",
        "durationSeconds":count as f64/fps as f64,"loop":interval,"frames":frames,
        "status":if planned{"planned"}else{"baked"}});
    if !planned {
        let file = encode(&atlas, w, h)?;
        meta["bytes"] = json!(file.len());
        meta["sha256"] = json!(sha(&file));
        products.push(Product::new("atlas", "image/png", file));
    }
    Ok(meta)
}
