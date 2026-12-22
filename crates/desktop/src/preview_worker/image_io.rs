//! PNG encoding, grid & labeled sweep contact sheet compositing, built-in
//! crisp ASCII bitmap font rendering, and adaptive bilinear JPEG thumbnails.
use crate::bundle::Res;
use image::{
    ExtendedColorType, ImageBuffer, RgbaImage,
    codecs::jpeg::JpegEncoder,
    imageops::{FilterType, resize},
};

/// Maximum byte size allowed for `thumb.jpg` by `crates/engine/src/preview.rs`.
pub const MAX_THUMB_BYTES: usize = 262_144;

/// Footer height in pixels for labeled `render.sweep` contact sheet tiles.
pub const SWEEP_FOOTER_HEIGHT: u32 = 32;

/// Background color `#101b22` matching `tools/preview.mjs`.
pub const SWEEP_BG_RGBA: [u8; 4] = [0x10, 0x1b, 0x22, 0xff];

/// Label foreground color `#d3eeeb` matching `tools/preview.mjs`.
pub const SWEEP_FG_RGBA: [u8; 4] = [0xd3, 0xee, 0xeb, 0xff];

/// Encode tightly packed RGBA8 pixels into PNG bytes.
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Res<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("Image dimensions overflow")?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(format!(
            "Invalid RGBA buffer length {} for {width}x{height}",
            rgba.len()
        ));
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Composite 1..N equal-sized RGBA tiles into a `ceil(sqrt(N))`-column grid,
/// matching `tools/preview.mjs` multi-view layout.
pub fn compose_grid(tiles: &[&[u8]], tile_w: u32, tile_h: u32) -> Res<(u32, u32, Vec<u8>)> {
    if tiles.is_empty() {
        return Err("No tiles to compose".into());
    }
    let n = tiles.len() as u32;
    let cols = (n as f64).sqrt().ceil() as u32;
    let rows = n.div_ceil(cols);
    let sheet_w = cols.checked_mul(tile_w).ok_or("Grid width overflow")?;
    let sheet_h = rows.checked_mul(tile_h).ok_or("Grid height overflow")?;
    let mut out = vec![0u8; (sheet_w as usize) * (sheet_h as usize) * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    for (i, tile) in tiles.iter().enumerate() {
        let i = i as u32;
        let ox = (i % cols) * tile_w;
        let oy = (i / cols) * tile_h;
        blit_rgba(&mut out, [sheet_w, sheet_h], tile, [tile_w, tile_h], [ox, oy])?;
    }
    Ok((sheet_w, sheet_h, out))
}

/// Composite labeled `render.sweep` tiles onto `#101b22` background with a
/// 32px footer strip and `#d3eeeb` crisp ASCII bitmap text labels.
pub fn compose_sweep_sheet(
    tiles: &[(&[u8], &str)],
    tile_w: u32,
    tile_h: u32,
    columns: u32,
) -> Res<(u32, u32, Vec<u8>)> {
    if tiles.is_empty() {
        return Err("No sweep tiles to compose".into());
    }
    let cols = (tiles.len() as u32).min(columns.max(1));
    let rows = (tiles.len() as u32).div_ceil(cols);
    let cell_h = tile_h
        .checked_add(SWEEP_FOOTER_HEIGHT)
        .ok_or("Sweep cell height overflow")?;
    let sheet_w = cols.checked_mul(tile_w).ok_or("Sweep sheet width overflow")?;
    let sheet_h = rows
        .checked_mul(cell_h)
        .ok_or("Sweep sheet height overflow")?;

    let mut out = vec![0u8; (sheet_w as usize) * (sheet_h as usize) * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&SWEEP_BG_RGBA);
    }

    for (i, &(tile, label)) in tiles.iter().enumerate() {
        let i = i as u32;
        let ox = (i % cols) * tile_w;
        let oy = (i / cols) * cell_h;
        blit_rgba(&mut out, [sheet_w, sheet_h], tile, [tile_w, tile_h], [ox, oy])?;
        let max_text_w = tile_w.saturating_sub(20);
        if max_text_w > 0 && !label.is_empty() {
            // Use crisp 2x scaled 5x7 glyphs (10x14, 12px advance) when the
            // label fits comfortably; fall back to 1x (5x7, 6px advance) for long labels.
            let scale = if (label.chars().count() as u32) * 12 <= max_text_w {
                2
            } else {
                1
            };
            let text_y = if scale == 2 {
                oy + tile_h + 9
            } else {
                oy + tile_h + 12
            };
            draw_ascii_text(
                &mut out,
                sheet_w,
                sheet_h,
                ox + 10,
                text_y,
                max_text_w,
                scale,
                label,
                SWEEP_FG_RGBA,
            );
        }
    }
    Ok((sheet_w, sheet_h, out))
}

/// Bilinear downscale within `(max_w, max_h)` preserving aspect ratio and
/// encode as JPEG guaranteed `<= MAX_THUMB_BYTES` (262,144 bytes).
pub fn encode_thumbnail(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_w: u32,
    max_h: u32,
    initial_quality: u8,
) -> Res<Vec<u8>> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("Thumbnail source dimensions overflow")?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err("Invalid thumbnail source image".into());
    }
    let scale = 1.0f64
        .min(f64::from(max_w) / f64::from(width))
        .min(f64::from(max_h) / f64::from(height));
    let mut tw = ((f64::from(width) * scale).round() as u32).max(1);
    let mut th = ((f64::from(height) * scale).round() as u32).max(1);

    let src: RgbaImage = ImageBuffer::from_raw(width, height, rgba.to_vec())
        .ok_or("Failed to construct thumbnail image buffer")?;

    for _shrink in 0..5 {
        let resized = if tw == width && th == height {
            src.clone()
        } else {
            resize(&src, tw, th, FilterType::Triangle)
        };
        let mut rgb = Vec::with_capacity((tw as usize) * (th as usize) * 3);
        for px in resized.as_raw().as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
        }
        let qualities = [
            initial_quality.clamp(15, 95),
            72,
            60,
            48,
            36,
            24,
            15,
        ];
        let mut last_q = u8::MAX;
        for q in qualities {
            if q >= last_q {
                continue;
            }
            last_q = q;
            let mut buf = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut buf, q);
            enc.encode(&rgb, tw, th, ExtendedColorType::Rgb8)
                .map_err(|e| format!("JPEG encode failed: {e}"))?;
            if buf.len() <= MAX_THUMB_BYTES {
                return Ok(buf);
            }
        }
        tw = ((tw * 3) / 4).max(1);
        th = ((th * 3) / 4).max(1);
    }
    Err("Failed to fit JPEG thumbnail within 262144 bytes".into())
}

fn blit_rgba(
    dst: &mut [u8],
    [dst_w, dst_h]: [u32; 2],
    src: &[u8],
    [src_w, src_h]: [u32; 2],
    [ox, oy]: [u32; 2],
) -> Res<()> {
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or("Tile dimensions overflow")?;
    if src.len() != expected {
        return Err(format!(
            "Tile RGBA size {} does not match {src_w}x{src_h}",
            src.len()
        ));
    }
    if ox + src_w > dst_w || oy + src_h > dst_h {
        return Err("Tile blit out of bounds".into());
    }
    let row_bytes = (src_w as usize) * 4;
    for y in 0..src_h {
        let src_start = (y as usize) * row_bytes;
        let dst_start = (((oy + y) as usize) * (dst_w as usize) + (ox as usize)) * 4;
        dst[dst_start..dst_start + row_bytes]
            .copy_from_slice(&src[src_start..src_start + row_bytes]);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn draw_ascii_text(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    x0: u32,
    y0: u32,
    max_w: u32,
    scale: u32,
    text: &str,
    color: [u8; 4],
) {
    let glyph_w = 5 * scale;
    let advance = 6 * scale;
    let limit_x = (x0 + max_w).min(dst_w);
    let mut cx = x0;
    for ch in text.chars() {
        if cx + glyph_w > limit_x {
            break;
        }
        let rows = glyph_5x7(ch);
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits & (1 << (4 - rx))) != 0 {
                    for sy in 0..scale {
                        let py = y0 + (ry as u32) * scale + sy;
                        if py >= dst_h {
                            continue;
                        }
                        for sx in 0..scale {
                            let px = cx + rx * scale + sx;
                            if px >= limit_x {
                                continue;
                            }
                            let idx = ((py as usize) * (dst_w as usize) + (px as usize)) * 4;
                            dst[idx..idx + 4].copy_from_slice(&color);
                        }
                    }
                }
            }
        }
        cx += advance;
    }
}

/// Crisp 5x7 monochrome bitmap font for printable ASCII (0x20..=0x7E).
/// Each entry holds 7 rows top-to-bottom; bit 4 is the leftmost column and bit 0 is rightmost.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0A, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00],
        ';' => [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        '\\' => [0x10, 0x08, 0x08, 0x04, 0x02, 0x02, 0x01],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x11, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x08, 0x1E, 0x08, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15],
        'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1E, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '~' => [0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_tile(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            out.extend_from_slice(&rgba);
        }
        out
    }

    #[test]
    fn grid_compositing_places_tiles_in_ceil_sqrt_columns() {
        let red = solid_tile(8, 6, [255, 0, 0, 255]);
        let green = solid_tile(8, 6, [0, 255, 0, 255]);
        let blue = solid_tile(8, 6, [0, 0, 255, 255]);
        let (w, h, rgba) = compose_grid(&[&red, &green, &blue], 8, 6).unwrap();
        assert_eq!((w, h), (16, 12));
        // Tile 0 at (0,0) = red
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255]);
        // Tile 1 at (8,0) = green
        let t1 = (8 * 4) as usize;
        assert_eq!(&rgba[t1..t1 + 4], &[0, 255, 0, 255]);
        // Tile 2 at (0,6) = blue
        let t2 = (6 * 16 * 4) as usize;
        assert_eq!(&rgba[t2..t2 + 4], &[0, 0, 255, 255]);
        let png = encode_png(w, h, &rgba).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn labeled_sweep_sheet_uses_exact_colors_footer_and_renders_text() {
        let tile_a = solid_tile(120, 80, [40, 80, 120, 255]);
        let tile_b = solid_tile(120, 80, [200, 100, 50, 255]);
        let (w, h, rgba) =
            compose_sweep_sheet(&[(&tile_a, "tick 0"), (&tile_b, "tick 60")], 120, 80, 2).unwrap();
        assert_eq!((w, h), (240, 80 + SWEEP_FOOTER_HEIGHT));
        // Footer background pixel at (0, 80) is #101b22
        let bg_idx = (80 * w as usize) * 4;
        assert_eq!(&rgba[bg_idx..bg_idx + 4], &SWEEP_BG_RGBA);
        // At least some pixels in the footer strip received the #d3eeeb foreground text color
        let mut fg_count = 0usize;
        for y in 80..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if rgba[i..i + 4] == SWEEP_FG_RGBA {
                    fg_count += 1;
                }
            }
        }
        assert!(fg_count > 50, "expected rendered bitmap label pixels, got {fg_count}");
    }

    #[test]
    fn jpeg_thumbnail_stays_under_262144_bytes_even_for_high_entropy_input() {
        // Pseudo-random high-frequency noise at 1920x1080 stresses JPEG size.
        let (w, h) = (1920u32, 1080u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        let mut seed = 0x1234_5678u32;
        for px in rgba.as_chunks_mut::<4>().0 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            px[0] = (seed >> 24) as u8;
            px[1] = (seed >> 16) as u8;
            px[2] = (seed >> 8) as u8;
            px[3] = 255;
        }
        let jpg = encode_thumbnail(w, h, &rgba, 768, 512, 82).unwrap();
        assert!(jpg.starts_with(&[0xff, 0xd8, 0xff]), "valid JPEG SOI header");
        assert!(
            jpg.len() <= MAX_THUMB_BYTES,
            "thumbnail exceeded cap: {} bytes",
            jpg.len()
        );
    }
}
