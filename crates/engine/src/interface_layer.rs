//! The packaged interface over a captured or filmed picture. The player draws
//! it apart from the scene, so the clean picture never changes.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    /// In the picture, as the player shows it.
    Composite,
    /// Beside a clean picture, with alpha.
    Layer,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Interface {
    pub mode: Mode,
    /// What `ui.game.phase` reports.
    #[serde(default = "playing")]
    pub phase: String,
    /// The window in CSS pixels. The picture's own size when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// The player's `settings`, such as `captions`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    /// The viewport fields a player can choose, such as `textScale`.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub viewport: Map<String, Value>,
}
fn playing() -> String {
    "playing".into()
}
const VIEWPORT: [&str; 8] =
    ["scale", "textScale", "safeArea", "theme", "locale", "variables", "contrast", "reducedMotion"];

/// Read the `interface` option of a capture or film of `[width, height]`.
pub(crate) fn parse(raw: Option<&Value>, [width, height]: [u32; 2]) -> Result<Option<Interface>> {
    let given = match raw {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => json!({"mode":"composite"}),
        Some(Value::String(mode)) => json!({"mode":mode}),
        Some(v) => v.clone(),
    };
    let result: Interface = serde_json::from_value(given)
        .context("interface expects composite, layer or {mode,phase?,size?,settings?,viewport?}")?;
    ensure!(
        matches!(result.phase.as_str(), "playing" | "replay" | "paused" | "result"),
        "interface.phase must be playing, replay, paused or result"
    );
    if let Some([w, h]) = result.size {
        ensure!(
            (64..=8192).contains(&w) && (48..=8192).contains(&h),
            "interface.size is a window in CSS pixels, from 64x48 to 8192x8192"
        );
        let error = (f64::from(w) * f64::from(height) / f64::from(h) - f64::from(width)).abs();
        ensure!(error <= 2., "interface.size {w}x{h} must have the picture's shape, {width}x{height}");
    }
    ensure!(
        result.settings.len() <= 32 && result.settings.values().all(|v| v.is_boolean() || v.is_number() || v.is_string()),
        "interface.settings takes up to 32 plain values"
    );
    if let Some(key) = result.viewport.keys().find(|k| !VIEWPORT.contains(&k.as_str())) {
        anyhow::bail!("interface.viewport has no {key}. It takes {}", VIEWPORT.join(", "));
    }
    Ok(Some(result))
}

/// A PNG of a layer whose colour is multiplied by its alpha, both 0 to 255.
/// PNG stores colour undivided, in 16 bits here so nothing is lost.
pub(crate) fn png(width: u32, height: u32, layer: impl Iterator<Item = [u8; 4]>) -> Result<Vec<u8>> {
    let mut data = Vec::with_capacity((width * height * 8) as usize);
    for [r, g, b, a] in layer {
        for c in [r, g, b] {
            let straight = if a == 0 { 0 } else { (u32::from(c.min(a)) * 65535 + u32::from(a) / 2) / u32::from(a) };
            data.extend_from_slice(&(straight as u16).to_be_bytes());
        }
        data.extend_from_slice(&(u16::from(a) * 257).to_be_bytes());
    }
    let mut out = vec![];
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_depth(png::BitDepth::Sixteen);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&data)?;
    Ok(out)
}

/// Lay such a PNG over the encoded RGB pixels of a picture of the same size.
pub(crate) fn blend(rgb: &mut [u8], layer: &[u8]) -> Result<()> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(layer)).read_info()?;
    let mut data = vec![0; reader.output_buffer_size().context("oversized interface layer")?];
    let info = reader.next_frame(&mut data)?;
    ensure!(
        info.bit_depth == png::BitDepth::Sixteen && info.color_type == png::ColorType::Rgba && data.len() / 8 == rgb.len() / 3,
        "interface layer does not match the picture"
    );
    for (out, p) in rgb.chunks_exact_mut(3).zip(data.chunks_exact(8)) {
        let v = |i: usize| f32::from(u16::from_be_bytes([p[i], p[i + 1]])) / 65535.;
        let a = v(6);
        if a == 0. {
            continue;
        }
        for (c, out) in out.iter_mut().enumerate() {
            *out = (v(2 * c) * a * 255. + f32::from(*out) * (1. - a)).round() as u8;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_survives_its_png_and_covers_a_picture() {
        let every = (0..=255u8).flat_map(|a| [[0, 0, 0, a], [a / 2, a / 3, a, a]]).collect::<Vec<_>>();
        let file = png(2, 256, every.iter().copied()).unwrap();
        let mut black = vec![0u8; 512 * 3];
        blend(&mut black, &file).unwrap();
        for (p, q) in black.chunks_exact(3).zip(&every) {
            assert_eq!(p, &q[..3]);
        }
        let mut white = vec![255u8; 512 * 3];
        blend(&mut white, &file).unwrap();
        for (p, q) in white.chunks_exact(3).zip(&every) {
            for c in 0..3 {
                assert_eq!(p[c], q[c] + (255 - q[3]));
            }
        }
        assert!(blend(&mut [0; 3], &file).is_err());
    }
    #[test]
    fn the_option_has_short_forms_and_names_what_it_refuses() {
        let read = |v: Value| parse(Some(&v), [960, 540]);
        assert!(read(json!(false)).unwrap().is_none() && parse(None, [64, 64]).unwrap().is_none());
        assert!(read(json!(true)).unwrap().unwrap().mode == Mode::Composite);
        assert!(read(json!("layer")).unwrap().unwrap().mode == Mode::Layer);
        assert!(read(json!({"mode":"layer","size":[1920,1080],"viewport":{"textScale":1.5}})).is_ok());
        for (bad, reason) in [
            (json!({"mode":"layer","size":[1000,1000]}), "shape"),
            (json!({"mode":"layer","viewport":{"pixelRatio":2}}), "pixelRatio"),
            (json!({"mode":"layer","phase":"menu"}), "phase"),
        ] {
            assert!(read(bad).err().unwrap().to_string().contains(reason));
        }
    }
}
