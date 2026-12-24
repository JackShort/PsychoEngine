//! Display transforms only. Measurements always retain their numeric inputs.
use super::*;
use buffer::{Kind, counts};

pub(super) fn png_bytes(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        rgba.len() == w as usize * h as usize * 4,
        "bad preview length"
    );
    let mut bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut file = encoder.write_header()?;
        file.write_image_data(rgba)?;
        file.finish()?;
    }
    Ok(bytes)
}
fn byte(x: f32) -> u8 {
    (x.clamp(0., 1.) * 255.).round() as u8
}
fn srgb(x: f32) -> u8 {
    byte(if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    })
}
fn curve(x: f32) -> f32 {
    let v = x.max(0.);
    v * (2.51 * v + 0.03) / (v * (2.43 * v + 0.59) + 0.14)
}

/// Stable across captures. The precise integer key remains in sight.
pub(super) fn palette(tag: u32) -> [u8; 3] {
    let a = tag.wrapping_mul(0x9e3779b9) as f64 / (u32::MAX as f64);
    let phase = std::f64::consts::TAU * a;
    std::array::from_fn(|i| {
        (140. + 106. * (phase - std::f64::consts::TAU * (i as f64 / 3.)).cos()).round() as u8
    })
}
// Unit direction projected onto three axes. The fixed log curve keeps
// subpixel motion readable while retaining a neutral gray rest value.
fn velocity(x: f32, y: f32) -> [u8; 3] {
    let magnitude = x.hypot(y);
    let strength = (1. + 4. * magnitude).log2().min(5.) * 0.2;
    let axes = [x, -0.5 * x + 0.8660254 * y, -0.5 * x - 0.8660254 * y];
    axes.map(|d| byte(0.29 + strength * (0.27 + 0.43 * d / magnitude.max(1e-5))))
}
fn heat(t: f32) -> [u8; 3] {
    let anchors = [
        [16., 21., 40.],
        [51., 55., 159.],
        [20., 158., 194.],
        [105., 221., 157.],
        [255., 215., 83.],
        [248., 81., 36.],
        [255., 232., 240.],
    ];
    let x = t.clamp(0., 1.) * 6.;
    let i = (x as usize).min(5);
    std::array::from_fn(|k| {
        (anchors[i][k] + (anchors[i + 1][k] - anchors[i][k]) * (x - i as f32)).round() as u8
    })
}

pub(super) fn description(key: &str) -> &'static str {
    match key {
        "color" | "direct" | "indirect" | "specular" | "localRadiance" | "emission" | "bounce" | "fog" => {
            "Nearest surface. Player filmic curve on linear RGB × exposure × 0.87, sRGB transfer. Uncovered transparent. No temporal or screen effects."
        }
        "material" => "Display channels roughness, metallic, ambient occlusion",
        "normals" => "World XYZ × 0.5 + 0.5",
        "velocity" => {
            "Direction hue, gray at rest, +X red, +Y green, −X cyan, −Y violet. Strength log2(1 + 4 × pixel magnitude) / 5."
        }
        "ids" | "materialIds" => {
            "Stable cyclic palette. See coverage or materials table for exact tags and RGB."
        }
        "depth" => "Inverse logarithmic axial metres in the shared depthRange. Near is white.",
        "deviceDepth" => "device depth to the quarter power",
        "cost" => "Fixed heat ramp on log2(1 + raster fragments) / 5",
        "albedo" => "Linear base color with sRGB transfer",
        "shadow" => "Linear direct light visibility",
        "airVisibility" => "Linear RGB. R is geometric light visibility, G is cloud transmission, B is clear air transmission to the camera.",
        "cloud" => "Volumetric clouds. Filmic cloud luminance in R/G/B tinted by transmittance and weighted depth; uncovered clear/occluded pixels are transparent.",
        "skin" => "Linear RGB on skin, black elsewhere. R is thinness of the body under the surface, G is the share of scattering left to the screen filter, B is the scattering radius in pixels over 8.",
        _ if views::description(key).is_some() => views::description(key).unwrap(),
        _ => "WebGPU stroke coverage over a dimmed presentation or isolated nearest color",
    }
}

/// The picture of a view, from the buffer that [`views::buffer_of`] names.
#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    key: &str,
    raw: &[u8],
    kind: Kind,
    width: u32,
    exposure: f32,
    [near, far]: [f32; 2],
    shown: &dyn Fn(usize) -> bool,
    background: Option<&[u8]>,
) -> Vec<u8> {
    let stride = kind.stride();
    let extent = if key == "position" { views::extent(raw, kind, shown) } else { [[0., 1.]; 3] };
    let checker = if key == "uvChecker" {
        views::checker(|i| kind.float(&raw[i * stride..]), width as usize, raw.len() / stride)
    } else {
        vec![]
    };
    let mut result = vec![0u8; raw.len() / stride * 4];
    for (i, (src, out)) in raw
        .chunks_exact(stride)
        .zip(result.chunks_exact_mut(4))
        .enumerate()
    {
        let rgb = match key {
            "ids" | "materialIds" | "depth" | "deviceDepth" => {
                let [tag, kind, z, device] = counts(src);
                if kind == 0 {
                    continue;
                }
                match key {
                    "ids" => palette(tag),
                    "materialIds" => palette(kind - 1),
                    "depth" => [byte(1. - (f32::from_bits(z) / near).ln() / (far / near).ln()); 3],
                    _ => [byte(f32::from_bits(device).max(0.).sqrt().sqrt()); 3],
                }
            }
            "cost" => heat((1. + counts(src)[0] as f32).log2() / 5.),
            _ if matches!(kind, Kind::Float | Kind::Exact) => {
                let [x, y, z, m] = kind.float(src);
                if m == 0. {
                    continue;
                }
                match key {
                    "normals" | "geomNormals" | "tangents" | "bitangents" => [x, y, z].map(|v| byte(0.5 + 0.5 * v)),
                    "roughness" => [byte(x); 3],
                    "metallic" => [byte(y); 3],
                    "ao" => [byte(z); 3],
                    "tangentSign" => views::sign([x, y, z]),
                    "backfaces" => views::facing(x),
                    "uv" => views::coordinates([x, y]).map(byte),
                    "uvChecker" => checker[i].map(srgb),
                    "matcap" => [x, y, z].map(srgb),
                    "position" => std::array::from_fn(|k| byte(([x, y, z][k] - extent[k][0]) / (extent[k][1] - extent[k][0]))),
                    "material" | "shadow" | "airVisibility" | "skin" => [x, y, z].map(byte),
                    "cloud" => {
                        let lum = srgb(curve(x * exposure * 0.87));
                        let t_byte = byte(1.0 - y);
                        let depth_tint = byte((z / 25.0).clamp(0.0, 1.0));
                        [lum, lum.max(t_byte / 3), lum.max(depth_tint / 2)]
                    }
                    "velocity" => velocity(x, y),
                    "albedo" => [x, y, z].map(srgb),
                    _ => [x, y, z].map(|v| srgb(curve(v * exposure * 0.87))),
                }
            }
            _ => {
                let a = src[3] as f32 / 255.;
                let bg = background
                    .and_then(|b| b.get(i * 4..i * 4 + 4))
                    .filter(|p| p[3] > 0);
                std::array::from_fn(|c| {
                    let low = bg.map_or([13, 18, 28][c] as f32, |p| p[c] as f32 * 0.48);
                    (src[c] as f32 * a + low * (1. - a)).round() as u8
                })
            }
        };
        out[..3].copy_from_slice(&rgb);
        out[3] = 255;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn velocity_preview_has_neutral_rest_and_directional_subpixel_contrast() {
        let rest = velocity(0., 0.);
        assert_eq!(rest, [rest[0]; 3]);
        let [red, green, blue] = velocity(0.5, 0.);
        assert!(red > green + 40 && green == blue);
        let [red, green, blue] = velocity(0., 1.);
        assert!(green > red && red > blue);
    }

    #[test]
    fn uncovered_is_distinct_from_surface_zero() {
        let mut bytes = vec![0u8; 32];
        bytes[20] = 1;
        let image = render("ids", &bytes, Kind::Sight, 2, 1., [0.07, 490.], &|_| true, None);
        assert_eq!(image[3], 0);
        assert_eq!(image[7], 255);
        assert_eq!(&image[4..7], &palette(0));
        let png = png_bytes(2, 1, &image).unwrap();
        assert_eq!(Image::decode(&png).unwrap().pixels[1][3], 255);
    }
}
