//! Packed MetaHuman texture unpacking (SRMF / SRM / ORM) and wrinkle-map slot discovery.
//!
//! Unreal Engine 5 MetaHuman exports pack specular, roughness, metallic and
//! peach-fuzz masks into a single `SRMF` texture (or `ORM`/`ARM` for standard
//! PBR occlusion/roughness/metallic). This module decodes those maps in memory
//! and extracts grayscale single-channel PNGs into the virtual archive so
//! PsychoEngine's material cooker binds exact roughness, metallic and skin
//! cavity/occlusion channels instead of discarding the packed texture.
use super::*;
use image::ImageEncoder;
use names::{Part, Role, WrinkleRole};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PackedLayout {
    /// UE5 MetaHuman SRMF: R = Specular, G = Roughness, B = Metallic, A = Fuzz.
    Srmf,
    /// UE5 3-channel SRM: R = Specular, G = Roughness, B = Metallic.
    Srm,
    /// Standard PBR ORM/ARM: R = Occlusion/Cavity, G = Roughness, B = Metallic.
    Orm,
}

impl PackedLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Srmf => "SRMF",
            Self::Srm => "SRM",
            Self::Orm => "ORM",
        }
    }
}

/// Extracted single-channel PNG images and exact channel mapping report for one
/// packed UE5 texture.
pub(super) struct UnpackedTexture {
    pub source: String,
    pub part: Part,
    pub layout: PackedLayout,
    pub width: u32,
    pub height: u32,
    pub roughness: Option<(String, Vec<u8>)>,
    pub metallic: Option<(String, Vec<u8>)>,
    pub cavity: Option<(String, Vec<u8>)>,
    pub occlusion: Option<(String, Vec<u8>)>,
    pub channels: Value,
}

/// Which channels already have standalone textures or explicit user overrides.
#[derive(Clone, Copy, Default)]
pub(super) struct ChannelMask {
    pub roughness: bool,
    pub metallic: bool,
    pub cavity: bool,
    pub occlusion: bool,
}

fn encode_l8_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // Unpacked channels stay ephemeral in memory for immediate material cooking,
    // so skip expensive adaptive PNG filtering and deep deflate passes.
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::NoFilter,
    )
    .write_image(pixels, width, height, image::ExtendedColorType::L8)
    .context("could not encode unpacked grayscale PNG channel")?;
    Ok(out)
}

fn channel_stats(pixels: &[u8]) -> (u8, u8, f64) {
    if pixels.is_empty() {
        return (0, 0, 0.);
    }
    let mut lo = u8::MAX;
    let mut hi = 0u8;
    let mut sum = 0u64;
    for &p in pixels {
        lo = lo.min(p);
        hi = hi.max(p);
        sum += p as u64;
    }
    let mean = ((sum as f64 / (pixels.len() as f64 * 255.)) * 1000.).round() / 1000.;
    (lo, hi, mean)
}

fn virtual_path(part: Part, layout: PackedLayout, source: &str, channel: &str) -> String {
    let hash = world::digest(source.as_bytes());
    let short = &hash[..hash.len().min(10)];
    format!(
        "__metahuman_unpacked__/{}_{}_{}_{}.png",
        part.label(),
        layout.label().to_ascii_lowercase(),
        short,
        channel
    )
}

/// Decode a packed UE5 texture (`SRMF`, `SRM`, `ORM`) and extract single-channel
/// PNG buffers for channels not already provided by standalone maps or overrides.
pub(super) fn unpack(
    source: &str,
    bytes: &[u8],
    part: Part,
    layout: PackedLayout,
    is_skin: bool,
    occupied: ChannelMask,
) -> Result<UnpackedTexture> {
    let img = crate::surfaces::rgba(bytes)
        .with_context(|| format!("could not decode packed {} texture {source}", layout.label()))?;
    let (width, height) = (img.width(), img.height());
    let n = (width as usize).saturating_mul(height as usize);
    let mut r_plane = Vec::with_capacity(n);
    let mut g_plane = Vec::with_capacity(n);
    let mut b_plane = Vec::with_capacity(n);
    let mut a_plane = Vec::with_capacity(n);
    for p in img.pixels() {
        r_plane.push(p[0]);
        g_plane.push(p[1]);
        b_plane.push(p[2]);
        a_plane.push(p[3]);
    }
    let (r_lo, r_hi, r_mean) = channel_stats(&r_plane);
    let (g_lo, g_hi, g_mean) = channel_stats(&g_plane);
    let (b_lo, b_hi, b_mean) = channel_stats(&b_plane);
    let (a_lo, a_hi, a_mean) = channel_stats(&a_plane);

    let mut roughness = None;
    let mut metallic = None;
    let mut cavity = None;
    let mut occlusion = None;
    let mut channels = serde_json::Map::new();

    // R channel: Specular (SRMF/SRM) or Occlusion/Cavity (ORM).
    match layout {
        PackedLayout::Srmf | PackedLayout::Srm => {
            if is_skin && !occupied.cavity {
                let path = virtual_path(part, layout, source, "cavity");
                let png = encode_l8_png(width, height, &r_plane)?;
                cavity = Some((path, png));
                channels.insert(
                    "R".into(),
                    json!({
                        "source": "specular",
                        "target": "cavity",
                        "range": [r_lo, r_hi],
                        "mean": r_mean,
                    }),
                );
            } else {
                let reason = if occupied.cavity {
                    "unused (dedicated cavity map takes priority)"
                } else {
                    "unused (specular channel only maps to skin cavity)"
                };
                channels.insert(
                    "R".into(),
                    json!({
                        "source": "specular",
                        "target": reason,
                        "range": [r_lo, r_hi],
                        "mean": r_mean,
                    }),
                );
            }
        }
        PackedLayout::Orm => {
            let mut mapped_r = Vec::new();
            if is_skin && !occupied.cavity {
                let path = virtual_path(part, layout, source, "cavity");
                let png = encode_l8_png(width, height, &r_plane)?;
                cavity = Some((path, png));
                mapped_r.push("cavity");
            }
            if !occupied.occlusion {
                let path = virtual_path(part, layout, source, "occlusion");
                let png = encode_l8_png(width, height, &r_plane)?;
                occlusion = Some((path, png));
                mapped_r.push("occlusion");
            }
            let target_str = if mapped_r.is_empty() {
                "unused (dedicated occlusion/cavity map takes priority)".to_string()
            } else {
                mapped_r.join("+")
            };
            channels.insert(
                "R".into(),
                json!({
                    "source": "occlusion",
                    "target": target_str,
                    "range": [r_lo, r_hi],
                    "mean": r_mean,
                }),
            );
        }
    }

    // G channel: Roughness (all packed layouts).
    if !occupied.roughness {
        let path = virtual_path(part, layout, source, "roughness");
        let png = encode_l8_png(width, height, &g_plane)?;
        roughness = Some((path, png));
        channels.insert(
            "G".into(),
            json!({
                "source": "roughness",
                "target": "roughness",
                "range": [g_lo, g_hi],
                "mean": g_mean,
            }),
        );
    } else {
        channels.insert(
            "G".into(),
            json!({
                "source": "roughness",
                "target": "unused (dedicated roughness map takes priority)",
                "range": [g_lo, g_hi],
                "mean": g_mean,
            }),
        );
    }

    // B channel: Metallic (all packed layouts).
    if !occupied.metallic {
        let path = virtual_path(part, layout, source, "metallic");
        let png = encode_l8_png(width, height, &b_plane)?;
        metallic = Some((path, png));
        channels.insert(
            "B".into(),
            json!({
                "source": "metallic",
                "target": "metallic",
                "range": [b_lo, b_hi],
                "mean": b_mean,
            }),
        );
    } else {
        channels.insert(
            "B".into(),
            json!({
                "source": "metallic",
                "target": "unused (dedicated metallic map takes priority)",
                "range": [b_lo, b_hi],
                "mean": b_mean,
            }),
        );
    }

    // A channel: Fuzz (SRMF only).
    if layout == PackedLayout::Srmf {
        channels.insert(
            "A".into(),
            json!({
                "source": "fuzz",
                "target": "dropped (no peach-fuzz shader channel)",
                "range": [a_lo, a_hi],
                "mean": a_mean,
            }),
        );
    }

    Ok(UnpackedTexture {
        source: source.to_string(),
        part,
        layout,
        width,
        height,
        roughness,
        metallic,
        cavity,
        occlusion,
        channels: Value::Object(channels),
    })
}

/// Discovered wrinkle normal & region textures for a MetaHuman skin part.
#[derive(Clone, Debug, Default)]
pub(super) struct WrinkleSlots {
    pub compressed: Option<String>,
    pub stretched: Option<String>,
    pub regions: Option<String>,
    pub slots: BTreeMap<String, String>,
}

impl WrinkleSlots {
    pub fn discover(textures: &[String], part: Part) -> Self {
        let mut out = Self::default();
        let mut by_role: BTreeMap<WrinkleRole, Vec<&str>> = BTreeMap::new();
        for path in textures {
            if let names::Texture::Wrinkle(p, role) = names::texture(path) {
                if p == part {
                    by_role.entry(role).or_default().push(path.as_str());
                }
            }
        }
        for list in by_role.values_mut() {
            list.sort_by_key(|p| (p.len(), *p));
        }
        for (role, list) in &by_role {
            if let Some(&first) = list.first() {
                out.slots.insert(role.key().to_string(), first.to_string());
            }
        }
        // PsychoEngine's skin shader reads `compressed` and `stretched` wrinkle
        // normal maps plus optional 4-channel `regions`.
        out.compressed = by_role
            .get(&WrinkleRole::Compressed)
            .or_else(|| by_role.get(&WrinkleRole::Wm1))
            .or_else(|| by_role.get(&WrinkleRole::Wm2))
            .or_else(|| by_role.get(&WrinkleRole::Wm3))
            .and_then(|v| v.first().map(|s| (*s).to_string()));
        out.stretched = by_role
            .get(&WrinkleRole::Stretched)
            .or_else(|| {
                // If multiple WM maps exist (e.g. wm1 + wm2) and no explicit stretched
                // map was provided, bind the second wrinkle map only when distinct.
                by_role.get(&WrinkleRole::Wm2).filter(|v| {
                    v.first().map(|s| *s) != out.compressed.as_deref()
                })
            })
            .and_then(|v| v.first().map(|s| (*s).to_string()));
        out.regions = by_role
            .get(&WrinkleRole::Regions)
            .and_then(|v| v.first().map(|s| (*s).to_string()));
        out
    }

    pub fn has_maps(&self) -> bool {
        self.compressed.is_some() || self.stretched.is_some()
    }

    pub fn report_json(&self) -> Value {
        json!({
            "compressed": self.compressed,
            "stretched": self.stretched,
            "regions": self.regions,
            "discoveredSlots": self.slots,
        })
    }
}

/// Summary of DCC-style texture matches for structured diagnostics.
pub(super) fn is_dcc_texture_name(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    let stem = file.rsplit_once('.').map_or(file, |x| x.0);
    stem.ends_with("_map")
        || stem.contains("_color_map")
        || stem.contains("_normal_map")
        || stem.contains("_cavity_map")
        || stem.contains("_roughness_map")
        || stem.contains("_srmf")
        || stem.contains("_wm1")
        || stem.contains("_wm2")
        || stem.contains("_wm3")
        || stem.contains("_cm1")
        || stem.contains("_cm2")
        || stem.contains("_cm3")
        || matches!(
            names::texture(path),
            names::Texture::Map(_, Role::Color | Role::Normal | Role::Roughness | Role::Cavity | Role::Metallic)
                if path.contains('/') && !file.starts_with("t_")
        )
}
