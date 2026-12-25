use super::*;
use art::visual::wind::Wind;
use image::{Rgba, RgbaImage, imageops::FilterType};
use surfaces::Maps;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum WindSource {
    #[default]
    Auto,
    Attribute,
    Height,
    ColorRed,
    ColorGreen,
    ColorBlue,
    ColorAlpha,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WindSpec {
    pub enabled: bool,
    pub config: Wind,
    pub source: WindSource,
    pub root_height: Option<f32>,
    pub tip_height: Option<f32>,
    pub exponent: f32,
}

impl Default for WindSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            config: Wind::default(),
            source: WindSource::Auto,
            root_height: None,
            tip_height: None,
            exponent: 1.5,
        }
    }
}

impl WindSpec {
    pub(super) fn parse(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(false) => Ok(Self {
                enabled: false,
                ..Default::default()
            }),
            Value::Bool(true) => Ok(Self::default()),
            Value::Object(map) => {
                let mut spec = Self::default();
                for (k, v) in map {
                    match k.as_str() {
                        "amplitude" => {
                            spec.config.amplitude = v
                                .as_f64()
                                .context("wind.amplitude must be a number in (0, 2]")?
                                as f32;
                        }
                        "flutter" => {
                            spec.config.flutter = v
                                .as_f64()
                                .context("wind.flutter must be a number in [0, 0.5]")?
                                as f32;
                        }
                        "frequency" => {
                            spec.config.frequency = v
                                .as_f64()
                                .context("wind.frequency must be a number in [0.5, 4]")?
                                as f32;
                        }
                        "source" => {
                            spec.source = match v.as_str() {
                                Some("auto") => WindSource::Auto,
                                Some("attribute") => WindSource::Attribute,
                                Some("height") => WindSource::Height,
                                Some("colorRed") => WindSource::ColorRed,
                                Some("colorGreen") => WindSource::ColorGreen,
                                Some("colorBlue") => WindSource::ColorBlue,
                                Some("colorAlpha") => WindSource::ColorAlpha,
                                _ => bail!(
                                    "wind.source must be auto, attribute, height, colorRed, colorGreen, colorBlue or colorAlpha"
                                ),
                            };
                        }
                        "rootHeight" => {
                            let h = v.as_f64().context("wind.rootHeight must be a finite number")? as f32;
                            ensure!(h.is_finite(), "wind.rootHeight must be finite");
                            spec.root_height = Some(h);
                        }
                        "tipHeight" => {
                            let h = v.as_f64().context("wind.tipHeight must be a finite number")? as f32;
                            ensure!(h.is_finite(), "wind.tipHeight must be finite");
                            spec.tip_height = Some(h);
                        }
                        "exponent" => {
                            let e = v.as_f64().context("wind.exponent must be a number in [0.25, 6]")? as f32;
                            ensure!(e.is_finite() && (0.25..=6.0).contains(&e), "wind.exponent must be in [0.25, 6]");
                            spec.exponent = e;
                        }
                        other => bail!("unknown wind option {other:?}"),
                    }
                }
                ensure!(
                    spec.config.valid(),
                    "wind requires amplitude in (0, 2], flutter in [0, 0.5] and frequency in [0.5, 4]"
                );
                if let (Some(lo), Some(hi)) = (spec.root_height, spec.tip_height) {
                    ensure!(hi > lo, "wind.tipHeight must exceed wind.rootHeight");
                }
                Ok(spec)
            }
            _ => bail!("wind must be a boolean or an object"),
        }
    }
}

/// Downsample while the source is local. At most one full-resolution decode
/// per input is kept alive, independent of the number of model materials.
pub(super) fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    decode_at(bytes, 512)
}
fn decode_at(bytes: &[u8], n: u32) -> Result<RgbaImage> {
    let image = crate::decode_rgba(bytes)?;
    Ok(shrunk(&image, n).unwrap_or(image))
}
/// The image at `n` texels a side, if it is larger.
fn shrunk(image: &RgbaImage, n: u32) -> Option<RgbaImage> {
    (image.width().max(image.height()) > n).then(|| image::imageops::resize(image, n, n, FilterType::Triangle))
}

pub(super) use surfaces::average;

pub(super) fn material_option<'a>(settings: &'a Value, name: &str, key: &str) -> Option<&'a Value> {
    settings["materials"]
        .get(name)
        .and_then(|v| v.get(key))
        .or_else(|| settings.get(key))
}

pub(super) fn edge(settings: &Value, name: &str) -> Result<u32> {
    let options = settings["materials"]
        .get(name)
        .filter(|m| m.get("textureEdge").is_some())
        .unwrap_or(settings);
    surfaces::texture_edge(options)
}

/// Widest edge skin's scattering and cavity maps may stream at.
pub(super) fn skin_map_edge(settings: &Value, name: &str) -> Result<u32> {
    let edge = material_option(settings, name, "skinMapEdge").map_or(Some(512), Value::as_u64);
    match edge {
        Some(edge @ (512 | 1024 | 2048 | 4096 | 8192)) => Ok(edge as u32),
        _ => bail!("skinMapEdge must be 512, 1024, 2048, 4096 or 8192"),
    }
}

pub(super) fn report_detail(maps: &[Vec<u8>], report: &mut Value) -> Result<()> {
    let mut levels = vec![];
    let mut bytes = 0;
    let mut tiled = vec![];
    for (index, map) in maps.iter().enumerate() {
        let tiles = art::material::parse(map).map_err(anyhow::Error::msg)?;
        let pages = art::material::tiled::stream_pages(map).map_err(anyhow::Error::msg)?;
        if let Some(n) = art::material::tiled::check_pages(&pages, tiles[0].flags).map_err(anyhow::Error::msg)? {
            // Tiles share the player's fixed cache, so they add no GPU bytes here.
            let encoded = pages.iter().map(|p| p.bytes.len()).sum::<usize>();
            levels.push(json!({"layer":index,"edge":n,"virtual":true,"bytes":encoded,"gpuBytes":0,
                "pages":pages.len(),"tiles":art::material::tiled::total_tiles(n)}));
            tiled.push(json!({"layer":index,"edge":n,"pages":pages.len(),"bytes":encoded}));
        }
        if let Some(n) = art::material::detail::stack(&tiles).map_err(anyhow::Error::msg)? {
            let storage = art::material::detail::paired_bytes(n);
            levels.push(json!({"layer":index,"edge":n,"bytes":tiles.last().unwrap().bytes.len(),"gpuBytes":storage}));
            bytes += storage;
        }
    }
    if !levels.is_empty() {
        report["textureDetail"] = json!({"layers":levels,"gpuBytes":bytes});
    }
    if !tiled.is_empty() {
        let tile = art::material::tiled::TILE;
        report["virtualTexture"] = json!({"layers":tiled,"tile":tile,"border":art::material::tiled::BORDER});
    }
    Ok(())
}

/// Run source transforms at the conventional size independently of the
/// selected detail edge. In particular, 4096 -> 1024 -> 512 can change
/// low mips and even the thresholded coverage of a cutout. The default
/// still performs a single read per material and requires no second copy.
pub(super) fn load(
    source: &mut Source,
    settings: &Value,
    name: &str,
    mut read: impl FnMut(&mut Source) -> Result<Textures>,
) -> Result<(Textures, Option<Textures>)> {
    let limit = edge(settings, name)?;
    source.image_edge = 512;
    let fallback = read(source)?;
    if limit == 512 {
        return Ok((fallback, None));
    }
    source.image_edge = limit;
    Ok((read(source)?, Some(fallback)))
}

fn encode(
    maps: &Maps,
    base: Option<&Maps>,
    flags: u32,
    settings: &Value,
    limit: u32,
) -> Result<Vec<u8>> {
    let Some(base) = base else {
        return maps.encode(0, flags, settings);
    };
    let mut options = settings.clone();
    options["textureEdge"] = json!(limit);
    maps.encode_with(0, flags, &options, base)
}
/// The last colour set, relief and relief tiles that were encoded, each under
/// a digest of all that it was made from. The images themselves would take
/// hundreds of megabytes.
#[derive(Default)]
pub(super) struct Packed([Option<(blake3::Hash, Vec<u8>)>; 3]);
impl Packed {
    fn last(&mut self, kind: usize, key: blake3::Hash, make: impl FnOnce() -> Result<Vec<u8>>) -> Result<Vec<u8>> {
        if let Some((_, bytes)) = self.0[kind].as_ref().filter(|p| p.0 == key) {
            return Ok(bytes.clone());
        }
        self.0[kind] = None;
        let bytes = make()?;
        self.0[kind] = Some((key, bytes.clone()));
        Ok(bytes)
    }
    /// `encode`, or its last result when everything it reads is the same.
    fn encode(&mut self, maps: Maps, base: Option<Maps>, flags: u32, settings: Value, limit: u32) -> Result<Vec<u8>> {
        let images = |m: &Maps| digest([&m.color, &m.normal, &m.orm, &m.roughness, &m.metallic, &m.ao, &m.alpha].map(Option::as_ref));
        let key = format!("{} {:?} {flags} {settings} {limit}", images(&maps), base.as_ref().map(images));
        self.last(0, blake3::hash(key.as_bytes()), || encode(&maps, base.as_ref(), flags, &settings, limit))
    }
    fn relief(&mut self, relief: &Relief) -> Result<Vec<u8>> {
        self.last(1, relief.digest(0), || relief.encode())
    }
    fn relief_tiles(&mut self, relief: &Relief, edge: u32) -> Result<Vec<u8>> {
        self.last(2, relief.digest(edge), || relief.encode_virtual(edge))
    }
}
fn joined<T>(thread: std::thread::ScopedJoinHandle<T>) -> T {
    thread.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}
/// Every image with its size, in this order.
fn digest<const N: usize>(images: [Option<&RgbaImage>; N]) -> blake3::Hash {
    // Each is up to 256 megabytes, and a material often has one that is far
    // larger than the others.
    const PART: usize = 1 << 20;
    let sizes = images.map(|i| i.map(RgbaImage::dimensions));
    let parts: Vec<&[u8]> = images.into_iter().flatten().flat_map(|i| i.as_raw().chunks(PART)).collect();
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let parts = std::thread::scope(|s| {
        let work = parts.chunks(parts.len().div_ceil(threads).max(1));
        let work: Vec<_> = work.map(|some| s.spawn(|| some.iter().map(|part| blake3::hash(part)).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(joined).collect::<Vec<_>>()
    });
    blake3::hash(format!("{sizes:?} {parts:?}").as_bytes())
}
fn prepare_color(maps: &mut Maps, alpha: bool) {
    let color = maps
        .color
        .get_or_insert_with(|| RgbaImage::from_pixel(1, 1, Rgba([255; 4])));
    if !alpha {
        for p in color.pixels_mut() {
            p[3] = 255;
        }
    }
}

/// `KHR_materials_anisotropy`, or the `anisotropy` setting of a material.
#[derive(Clone, PartialEq)]
pub(super) struct Anisotropy {
    /// 0 to 1. Roughness along the direction grows towards 1 by its square.
    pub strength: f32,
    /// Radians counter-clockwise from the tangent.
    pub rotation: f32,
    /// Direction in red and green, strength in blue.
    pub map: Option<RgbaImage>,
}
impl Anisotropy {
    pub fn parse(value: &Value, mut read: impl FnMut(&str) -> Result<RgbaImage>) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let fields = value.as_object().context("anisotropy must be an object or null")?;
        for key in fields.keys() {
            ensure!(matches!(key.as_str(), "strength" | "rotation" | "map"), "anisotropy has no setting {key}");
        }
        let strength = value.get("strength").map_or(Some(1.), Value::as_f64).filter(|v| (0.0..=1.).contains(v));
        let strength = strength.context("anisotropy.strength must be in 0..1")?;
        let rotation = value.get("rotation").map_or(Some(0.), Value::as_f64).filter(|v| v.is_finite());
        let rotation = rotation.context("anisotropy.rotation must be a number of radians")?;
        let map = match value.get("map") {
            None | Some(Value::Null) => None,
            Some(v) => Some(read(v.as_str().context("anisotropy.map must name an image")?)?),
        };
        Ok(Some(Self { strength: strength as f32, rotation: rotation as f32, map }))
    }
}
/// Height range when a material has a height map and no `heightMm`.
pub(super) const HEIGHT_MM: f64 = 10.;
/// Occlusion, height and anisotropy that leave the colour map for a
/// relief map of their own. See art::material::relief.
pub(super) struct Relief {
    pub occlusion: Option<RgbaImage>,
    pub height: Option<RgbaImage>,
    pub anisotropy: Option<Anisotropy>,
    /// Where a second layer covers the material. Red is read.
    pub mask: Option<RgbaImage>,
    /// Skin's scattering share and cavity. Red is read.
    pub scattering: Option<RgbaImage>,
    pub cavity: Option<RgbaImage>,
    /// Skin's wrinkle regions, one in each channel, when it has wrinkle
    /// maps. With no image the first region covers the whole surface.
    pub regions: Option<Option<RgbaImage>>,
}
impl Relief {
    /// Of all that it is encoded from, for tiles of `edge`.
    fn digest(&self, edge: u32) -> blake3::Hash {
        let Self { occlusion, height, anisotropy, mask, scattering, cavity, regions } = self;
        let direction = anisotropy.as_ref().and_then(|a| a.map.as_ref());
        let images = digest([occlusion.as_ref(), height.as_ref(), direction, mask.as_ref(), scattering.as_ref(), cavity.as_ref(), regions.as_ref().and_then(Option::as_ref)]);
        let turn = anisotropy.as_ref().map(|a| [a.strength, a.rotation].map(f32::to_bits));
        blake3::hash(format!("{images} {turn:?} {} {edge}", regions.is_some()).as_bytes())
    }
    /// One tile per conventional edge, as for a colour map without opacity.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        for n in art::material::EDGES {
            let (rgb, response, extra) = self.planes(n);
            out.extend(surfaces::encode(n, 0, art::material::MODEL, &rgb, &response, &extra)?);
        }
        Ok(out)
    }
    /// One more packet above the conventional edges, for skin's scattering
    /// and cavity: the largest the source fills, at most `limit`.
    pub fn encode_skin(&self, limit: u32) -> Result<Option<(u32, Vec<u8>)>> {
        let maps = [self.scattering.as_ref(), self.cavity.as_ref()];
        let source = maps.into_iter().flatten().map(|m| m.width().max(m.height())).max().unwrap_or(0);
        let edges = art::material::detail::DETAIL_EDGES;
        let Some(n) = edges.into_iter().rev().find(|n| *n <= limit.min(source)) else { return Ok(None) };
        let (rgb, response, extra) = self.planes(n);
        Ok(Some((n, surfaces::encode(n, 0, art::material::MODEL, &rgb, &response, &extra)?)))
    }
    /// The levels above the 512 array as virtual pages, at the edge of the
    /// colour map the relief lies under, so height and colour agree tile by
    /// tile. Each level is resampled from the source as the packets are.
    pub fn encode_virtual(&self, edge: u32) -> Result<Vec<u8>> {
        surfaces::tile_pages(edge, art::material::MODEL, true, |n| Ok(self.planes(n)))
    }
    /// The widest source map. A second layer's mask counts: where the layer
    /// ends is close-up detail as much as the height is.
    pub fn edge(&self) -> u32 {
        let maps = [
            self.occlusion.as_ref(),
            self.height.as_ref(),
            self.anisotropy.as_ref().and_then(|a| a.map.as_ref()),
            self.mask.as_ref(),
        ];
        maps.into_iter().flatten().map(|m| m.width().max(m.height())).max().unwrap_or(0)
    }
    /// Colour, response and extra bytes at `n` square. See relief::texel.
    fn planes(&self, n: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (sin, cos) = self.anisotropy.as_ref().map_or((0., 1.), |a| a.rotation.sin_cos());
        let resize = |img: Option<&RgbaImage>| img.map(|img| image::imageops::resize(img, n, n, FilterType::Triangle));
        let (occlusion, height) = std::thread::scope(|s| {
            let height = s.spawn(|| resize(self.height.as_ref()));
            (resize(self.occlusion.as_ref()), joined(height))
        });
        let direction = resize(self.anisotropy.as_ref().and_then(|a| a.map.as_ref()));
        let mask = resize(self.mask.as_ref());
        let (scattering, cavity) = (resize(self.scattering.as_ref()), resize(self.cavity.as_ref()));
        let regions = self.regions.as_ref().map(|r| resize(r.as_ref()));
        let count = (n * n) as usize;
        let mut rgb = Vec::with_capacity(3 * count);
        let mut response = Vec::with_capacity(3 * count);
        let mut extra = Vec::with_capacity(2 * count);
        for y in 0..n {
            for x in 0..n {
                let red = |img: &Option<RgbaImage>| img.as_ref().map_or(1., |i| i.get_pixel(x, y)[0] as f32 / 255.);
                let (along, strength) = match &self.anisotropy {
                    None => ([1., 0.], 0.),
                    Some(a) => {
                        let ([dx, dy], s) = direction.as_ref().map_or(([1., 0.], 1.), |i| {
                            let p = i.get_pixel(x, y);
                            ([p[0] as f32 / 127.5 - 1., p[1] as f32 / 127.5 - 1.], p[2] as f32 / 255.)
                        });
                        ([dx * cos - dy * sin, dx * sin + dy * cos], a.strength * s)
                    }
                };
                let cover = mask.as_ref().map_or(0., |i| i.get_pixel(x, y)[0] as f32 / 255.);
                let (mut color, mut params) = art::material::relief::texel(red(&occlusion), cover, red(&height), along, strength);
                if scattering.is_some() || cavity.is_some() {
                    (color[2], params[3]) = art::material::relief::skin(red(&scattering), red(&cavity));
                }
                if let Some(image) = &regions {
                    let share = image.as_ref().map_or([1., 0., 0., 0.], |i| i.get_pixel(x, y).0.map(|c| c as f32 / 255.));
                    art::material::relief::regions(&mut color, &mut params, share);
                }
                rgb.extend_from_slice(&color[..3]);
                response.extend_from_slice(&params[..3]);
                extra.extend([color[3], params[3]]);
            }
        }
        (rgb, response, extra)
    }
}

/// A second layer over a material, from the `layer` setting: its own maps,
/// the mask that places it, and how its edge follows the height.
pub(super) struct Second {
    pub maps: Maps,
    pub roughness: f32,
    pub metallic: f32,
    pub mask: RgbaImage,
    /// How far the height draws the layer into hollows first. None takes
    /// the default, which depends on whether the material has a height.
    pub height: Option<f32>,
    pub sharpness: f32,
}
/// A second layer's edge with no `height`: half, when there is a height map.
pub(super) const LAYER_HEIGHT: f32 = 0.5;
impl Second {
    /// `read` loads an image named by a setting's path or a carried
    /// texture's `{"index":N}`.
    pub fn parse(value: &Value, mut read: impl FnMut(&Value) -> Result<RgbaImage>) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let fields = value.as_object().context("layer must be an object or null")?;
        for key in fields.keys() {
            ensure!(
                matches!(key.as_str(), "color" | "normal" | "roughness" | "metallic" | "mask" | "height" | "sharpness"),
                "layer has no setting {key}"
            );
        }
        let mut image = |key: &str, required: bool| -> Result<Option<RgbaImage>> {
            match fields.get(key) {
                None if required => anyhow::bail!("layer.{key} must name an image"),
                Some(v @ (Value::String(_) | Value::Object(_))) => Ok(Some(read(v)?)),
                Some(v) if !v.is_number() => anyhow::bail!("layer.{key} must name an image"),
                _ => Ok(None),
            }
        };
        let color = image("color", true)?;
        let normal = image("normal", false)?;
        let mask = image("mask", true)?.context("layer.mask must name an image")?;
        let roughness_map = image("roughness", false)?;
        let metallic_map = image("metallic", false)?;
        let unit = |key: &str, default: f32| -> Result<f32> {
            match fields.get(key) {
                None | Some(Value::String(_) | Value::Object(_)) => Ok(default),
                Some(v) => v
                    .as_f64()
                    .filter(|v| (0.0..=1.).contains(v))
                    .map(|v| v as f32)
                    .with_context(|| format!("layer.{key} must be in 0..1")),
            }
        };
        let height = match fields.get("height") {
            None => None,
            Some(_) => Some(unit("height", 0.)?),
        };
        Ok(Some(Self {
            roughness: unit("roughness", 1.)?,
            metallic: unit("metallic", 0.)?,
            sharpness: unit("sharpness", 0.5)?,
            height,
            mask,
            maps: Maps { color, normal, roughness: roughness_map, metallic: metallic_map, ..Default::default() },
        }))
    }
}

/// Skin's wrinkle maps, from the `wrinkles` setting: its normal map with the
/// face stretched and with it compressed, the regions they cover, one in
/// each channel of `regions`, and how far each blend shape at full weight
/// stretches (above zero) or compresses (below) each region.
pub(super) struct Wrinkles {
    pub stretched: Option<RgbaImage>,
    pub compressed: Option<RgbaImage>,
    pub regions: Option<RgbaImage>,
    pub shapes: BTreeMap<String, [f32; 4]>,
}
impl Wrinkles {
    /// `read` loads an image named by a setting's path or a carried
    /// texture's `{"index":N}`.
    pub fn parse(value: &Value, mut read: impl FnMut(&Value) -> Result<RgbaImage>) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let fields = value.as_object().context("wrinkles must be an object or null")?;
        for key in fields.keys() {
            ensure!(
                matches!(key.as_str(), "stretched" | "compressed" | "regions" | "shapes"),
                "wrinkles has no setting {key}"
            );
        }
        let mut image = |key: &str| -> Result<Option<RgbaImage>> {
            match fields.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(v @ (Value::String(_) | Value::Object(_))) => Ok(Some(read(v)?)),
                Some(_) => anyhow::bail!("wrinkles.{key} must name an image"),
            }
        };
        let (stretched, compressed, regions) = (image("stretched")?, image("compressed")?, image("regions")?);
        ensure!(stretched.is_some() || compressed.is_some(), "wrinkles needs a stretched or a compressed map");
        let mut shapes = BTreeMap::new();
        if let Some(value) = fields.get("shapes").filter(|v| !v.is_null()) {
            let named = value.as_object().context("wrinkles.shapes must map blend shape names to region weights")?;
            for (shape, weights) in named {
                let list = weights.as_array().filter(|l| (1..=4).contains(&l.len()));
                let list = list.with_context(|| format!("wrinkles.shapes.{shape} must list one to four region weights"))?;
                let mut out = [0f32; 4];
                for (slot, w) in out.iter_mut().zip(list) {
                    let w = w.as_f64().filter(|w| (-1.0..=1.).contains(w));
                    *slot = w.with_context(|| format!("wrinkles.shapes.{shape} weights must be in -1..1"))? as f32;
                }
                shapes.insert(shape.clone(), out);
            }
        }
        Ok(Some(Self { stretched, compressed, regions, shapes }))
    }
}

#[derive(Default)]
pub(super) struct Textures {
    pub data: Maps,
    pub emissive: Option<RgbaImage>,
    /// Height for parallax, white at the top. Red is read.
    pub height: Option<RgbaImage>,
    pub anisotropy: Option<Anisotropy>,
    /// A second layer from the `layer` setting.
    pub layer: Option<Second>,
    /// Skin only: how far light scatters under each texel as a share of
    /// the family's distance, and how much of the highlight its pores and
    /// creases keep. Red is read.
    pub scattering: Option<RgbaImage>,
    pub cavity: Option<RgbaImage>,
    /// Skin only: wrinkle maps from the `wrinkles` setting.
    pub wrinkles: Option<Wrinkles>,
    pub alpha: bool,
    pub lightmap: bool,
    /// Every map was redrawn in the lightmap's coordinates.
    pub atlas: bool,
    /// Where the model's triangles sample these maps, when the reader knows.
    pub usage: Option<std::sync::Arc<super::usage::Usage>>,
}
impl Textures {
    pub fn override_maps(
        &mut self,
        source: &mut Source,
        files: &Files,
        file: &str,
        settings: &Value,
        name: &str,
    ) -> Result<()> {
        let named = settings.get("materials").and_then(|v| v.get(name));
        let global = settings.get("maps");
        let mut read = |field: &str, out: &mut Option<RgbaImage>| -> Result<()> {
            let value = named
                .and_then(|v| v.get(field))
                .or_else(|| global.and_then(|v| v.get(field)));
            if let Some(v) = value {
                *out = if v.is_null() {
                    None
                } else {
                    let path = v
                        .as_str()
                        .context("expected a filename or null for a texture")?;
                    let bytes = files
                        .get(path)
                        .map(Vec::as_slice)
                        .or_else(|| lookup(files, file, path))
                        .with_context(|| format!("missing {field} map {path}"))?;
                    Some(source.decode(bytes)?)
                };
            }
            Ok(())
        };
        let m = &mut self.data;
        read("color", &mut m.color)?;
        read("normal", &mut m.normal)?;
        read("orm", &mut m.orm)?;
        read("occlusion", &mut m.ao)?;
        read("roughness", &mut m.roughness)?;
        read("metallic", &mut m.metallic)?;
        read("alpha", &mut m.alpha)?;
        read("emissive", &mut self.emissive)?;
        read("height", &mut self.height)?;
        read("scattering", &mut self.scattering)?;
        read("cavity", &mut self.cavity)?;
        if m.alpha.is_some() {
            self.alpha = true
        }
        let setting = named.and_then(|v| v.get("anisotropy")).or_else(|| global.and_then(|v| v.get("anisotropy")));
        if let Some(value) = setting {
            self.anisotropy = Anisotropy::parse(value, |path| {
                let bytes = files
                    .get(path)
                    .map(Vec::as_slice)
                    .or_else(|| lookup(files, file, path))
                    .with_context(|| format!("missing anisotropy map {path}"))?;
                source.decode(bytes)
            })?;
        }
        let setting = named.and_then(|v| v.get("wrinkles")).or_else(|| global.and_then(|v| v.get("wrinkles")));
        if let Some(value) = setting {
            self.wrinkles = Wrinkles::parse(value, |path| {
                let path = path.as_str().context("wrinkle maps are named by filename")?;
                let bytes = files
                    .get(path)
                    .map(Vec::as_slice)
                    .or_else(|| lookup(files, file, path))
                    .with_context(|| format!("missing wrinkle map {path}"))?;
                source.decode(bytes)
            })?;
        }
        let setting = named.and_then(|v| v.get("layer")).or_else(|| global.and_then(|v| v.get("layer")));
        if let Some(value) = setting {
            self.layer = Second::parse(value, |path| {
                let path = path.as_str().context("layer maps are named by filename")?;
                let bytes = files
                    .get(path)
                    .map(Vec::as_slice)
                    .or_else(|| lookup(files, file, path))
                    .with_context(|| format!("missing layer map {path}"))?;
                source.decode(bytes)
            })?;
        }
        Ok(())
    }
    pub fn cook(
        mut self,
        source: &mut Source,
        mut finish: Finish,
        settings: &Value,
        name: &str,
        mut fallback: Option<Self>,
    ) -> Result<Finish> {
        source.material_names.insert(name.to_string());
        let m = &mut self.data;
        let option = |key: &str| material_option(settings, name, key);
        if let Some(value) = settings["roughness"].as_f64() {
            finish.roughness = value as f32;
        }
        if let Some(value) = option("shading") {
            finish.shading = serde_json::from_value(value.clone())
                .context("Expected a shading layer or null")?;
            ensure!(
                finish.shading.is_none_or(|s| s.valid()),
                "Expected shading weight and roughness in [0,1], ior in [1,2.5] and skinSpecular in [0,1] on skin only"
            );
            // Both skin lobes use the surface factor times the roughness map.
            // Never substitute the generic layer default for an omitted factor.
            if let Some(s) = finish.shading
                && s.family == world::shading::Family::Skin
                && s.weight > 0.
                && value.get("roughness").is_some()
            {
                finish.roughness = s.roughness;
            }
        }
        // Strands grow on hair. A model-wide setting skips other materials,
        // one on a material that is not hair is a mistake.
        let hair = finish.shading.is_some_and(|s| s.family == world::shading::Family::Hair);
        let groom = match option("groom") {
            Some(value) => strands::Setting::parse(value)?,
            None => None,
        };
        ensure!(
            hair || groom.is_none() || settings["materials"].get(name).and_then(|m| m.get("groom")).is_none(),
            "groom grows on a material of the hair family"
        );
        let groom = groom.filter(|_| hair);
        let explicit_wind = settings["materials"]
            .get(name)
            .and_then(|m| m.get("wind"))
            .is_some();
        let wind_setting = match option("wind") {
            Some(value) => Some(WindSpec::parse(value)?),
            None => None,
        };
        let wind_compatible = finish.shading.is_none_or(|s| {
            matches!(
                s.family,
                world::shading::Family::Standard | world::shading::Family::Foliage
            )
        });
        ensure!(
            wind_compatible || !explicit_wind || !wind_setting.is_some_and(|w| w.enabled),
            "wind applies to standard or foliage materials"
        );
        let is_foliage_named = match option("foliage") {
            Some(v) => v.as_bool().context("foliage must be a boolean")?,
            None => {
                self.alpha
                    && name.split(|c: char| !c.is_ascii_alphabetic()).any(|v| {
                        matches!(
                            v.to_ascii_lowercase().as_str(),
                            "leaves" | "leaf" | "foliage" | "fronds" | "grass"
                        )
                    })
            }
        };
        let is_foliage_material = is_foliage_named
            || finish
                .shading
                .is_some_and(|s| s.family == world::shading::Family::Foliage);
        if let Some(spec) = wind_setting
            && spec.enabled
            && wind_compatible
            && (explicit_wind || is_foliage_material)
        {
            finish.wind = Some(spec.config);
        }
        if let Some(value) = option("wetness") {
            finish.wetness = if value.is_null() {
                1.
            } else {
                value
                    .as_f64()
                    .filter(|v| (0.0..=1.0).contains(v))
                    .context("wetness must be in 0..1 or null")? as f32
            };
        }
        if let Some(value) = option("loadEarly") {
            finish.load_early = value.as_bool().context("loadEarly must be a boolean")?;
        }
        if let Some(value) = option("material") {
            if value.is_null() {
                finish.material_ref = None;
                source.material_refs.remove(name);
            } else {
                let mat_id = value
                    .as_str()
                    .filter(|s| world::valid_id(s))
                    .with_context(|| {
                        format!(
                            "materials.{name}.material must be a valid material or surface ID, or null"
                        )
                    })?;
                finish.material_ref = Some(mat_id.to_owned());
                source
                    .material_refs
                    .insert(name.to_string(), mat_id.to_owned());
            }
        }
        if let Some(value) = option("cutoff") {
            let value = value
                .as_f64()
                .filter(|v| (0.0..=1.0).contains(v))
                .context("cutoff must be in 0..1")?;
            finish.cutoff = value as f32;
            self.alpha = value > 0.;
            finish.blend = false;
            if value == 0. {
                finish.color[3] = 1.;
                m.alpha = None;
                if let Some(base) = &mut fallback {
                    base.data.alpha = None;
                }
            }
        }
        if self.alpha && !finish.blend && finish.cutoff == 0. {
            finish.cutoff = 0.5
        }
        if let Some(value) = settings["metallic"].as_f64() {
            finish.metallic = value as f32;
        }
        if let Some(value) = settings["emission"].as_f64() {
            finish.glow = [value as f32; 3];
        }
        // Occlusion, height and anisotropy move to a relief map, read by
        // the forward program for detailed surfaces. Skin and hair draw with
        // a program of their own that reads none, so occlusion stays in
        // their colour as it always was, and so it does with `relief:false`.
        let living = finish
            .shading
            .is_some_and(|s| matches!(s.family, world::shading::Family::Skin | world::shading::Family::Hair));
        let wanted = match option("relief") {
            Some(v) => v.as_bool().context("relief must be a boolean")?,
            None => true,
        };
        let most = art::material::relief::MAX_HEIGHT_M as f64 * 1e3;
        let height_mm = match option("heightMm") {
            Some(v) => v
                .as_f64()
                .filter(|v| (0.0..=most).contains(v))
                .with_context(|| format!("heightMm must be in 0..{most}"))?,
            None => HEIGHT_MM,
        };
        let skin = finish.shading.is_some_and(|s| s.family == world::shading::Family::Skin);
        if !skin && (self.scattering.is_some() || self.cavity.is_some()) {
            source.warnings.insert(format!("{name} is not skin. Its scattering and cavity maps are not used."));
            (self.scattering, self.cavity) = (None, None);
        }
        let wrinkles = self.wrinkles.take().or_else(|| fallback.as_mut().and_then(|f| f.wrinkles.take()));
        if !skin && wrinkles.is_some() {
            source.warnings.insert(format!("{name} is not skin. Its wrinkle maps are not used."));
        }
        if skin && wrinkles.is_some() && (!wanted || self.atlas) {
            source.warnings.insert(format!("{name} has no relief map to hold its wrinkle regions. Its wrinkle maps are not used."));
        }
        // Skin's own maps lie in a relief map of their own, read by the
        // program for skin and hair.
        let skin_maps = skin
            && wanted
            && !self.atlas
            && (self.scattering.is_some() || self.cavity.is_some() || wrinkles.is_some());
        let mut wrinkles = wrinkles.filter(|_| skin_maps);
        if living && (self.height.is_some() || self.anisotropy.is_some() || self.layer.is_some()) {
            source.warnings.insert(format!(
                "{name} is skin or hair, which draw without relief. Its height, anisotropy and second layer are not used."
            ));
        }
        // A lightmapped material is drawn in the lightmap's coordinates,
        // where its occlusion already lies in its colour.
        if self.atlas && (self.height.is_some() || self.anisotropy.is_some() || self.layer.is_some()) {
            source.warnings.insert(format!(
                "{name} is lightmapped. Its height, anisotropy and second layer are not used."
            ));
        }
        if !wanted && self.layer.is_some() {
            source.warnings.insert(format!("{name} has relief:false. Its second layer, masked by the relief map, is not used."));
        }
        let mapped = m.color.is_some()
            || m.normal.is_some()
            || m.orm.is_some()
            || m.roughness.is_some()
            || m.metallic.is_some()
            || m.ao.is_some()
            || m.alpha.is_some();
        let relief = (mapped || self.height.is_some() || self.anisotropy.is_some() || self.layer.is_some())
            && wanted
            && !living
            && !self.atlas
            && (m.ao.is_some() || self.height.is_some() || self.anisotropy.is_some() || self.layer.is_some());
        // The second layer's mask lies in the relief map.
        let mut second = self.layer.take().or_else(|| fallback.as_mut().and_then(|f| f.layer.take())).filter(|_| relief);
        let skin_relief = skin_maps.then(|| Relief {
            occlusion: None,
            height: None,
            anisotropy: None,
            mask: None,
            scattering: self.scattering.take(),
            cavity: self.cavity.take(),
            regions: wrinkles.as_mut().map(|w| w.regions.take()),
        });
        let relief = relief.then(|| {
            // Relief packets keep the conventional edges, so prefer the
            // reading made at that size when a larger one was also made. The
            // larger reading follows a virtual colour map into tiles.
            let (occlusion, height, anisotropy) = (m.ao.take(), self.height.take(), self.anisotropy.take());
            let mask = second.as_mut().map(|s| std::mem::take(&mut s.mask));
            match fallback.as_mut() {
                Some(f) => {
                    let small = Relief {
                        occlusion: f.data.ao.take().or(occlusion.clone()),
                        height: f.height.take().or(height.clone()),
                        anisotropy: f.anisotropy.take().or(anisotropy.clone()),
                        mask: mask.clone(),
                        scattering: None,
                        cavity: None,
                        regions: None,
                    };
                    let large = Relief { occlusion, height, anisotropy, mask, scattering: None, cavity: None, regions: None };
                    (small, Some(large))
                }
                None => (Relief { occlusion, height, anisotropy, mask, scattering: None, cavity: None, regions: None }, None),
            }
        }).or(skin_relief.map(|skin| (skin, None)));
        // Skin's own maps stay at the conventional edges unless asked. They
        // are read at the colour's edge, so they never pass it.
        let skin_edge = skin_map_edge(settings, name)?;
        if skin_edge > 512 {
            let own = settings["materials"].get(name).is_some_and(|m| m.get("skinMapEdge").is_some());
            let held = relief.as_ref().is_some_and(|(r, _)| r.scattering.is_some() || r.cavity.is_some());
            if own && !held {
                source.warnings.insert(format!("{name} is not skin with a scattering or cavity map. Its skinMapEdge is not used."));
            } else if held && skin_edge > source.image_edge {
                source.warnings.insert(format!(
                    "{name} has textureEdge {}, which its scattering and cavity maps cannot pass. Its skinMapEdge {skin_edge} is lowered to match.",
                    source.image_edge
                ));
            }
        }
        // The edge relief and emissive tiles follow, when the colour map
        // streams as tiles.
        let mut colour_edge = None;
        if mapped || relief.is_some() {
            prepare_color(m, self.alpha);
            if let Some(base) = &mut fallback {
                prepare_color(&mut base.data, self.alpha);
            }
            let foliage = match option("foliage") {
                Some(v) => v.as_bool().context("foliage must be a boolean")?,
                None => {
                    self.alpha
                        && name.split(|c: char| !c.is_ascii_alphabetic()).any(|v| {
                            matches!(
                                v.to_ascii_lowercase().as_str(),
                                "leaves" | "leaf" | "foliage" | "fronds" | "grass"
                            )
                        })
                }
            };
            let mut flags = art::material::MODEL;
            if self.alpha {
                flags |= art::material::ALPHA;
            }
            if foliage {
                flags |= art::material::LEAVES;
            }
            if self.alpha && !finish.blend && finish.cutoff > 0. {
                // The shader tests texture alpha against the cutoff divided
                // by the material's own opacity. Every mip keeps the cover
                // of the full image at that value.
                flags |= art::material::cutout(finish.cutoff / finish.color[3].max(1e-8));
                // A card's border is part of its outline. Mips must not
                // blend it with ground no triangle samples.
                if let Some(usage) = self.usage.as_deref() {
                    let sets = [Some(&mut *m), fallback.as_mut().map(|f| &mut f.data)];
                    for maps in sets.into_iter().flatten() {
                        let Maps { color, normal, orm, roughness, metallic, ao, alpha } = maps;
                        for image in [color, normal, orm, roughness, metallic, ao, alpha].into_iter().flatten() {
                            usage.carry(image);
                        }
                    }
                }
            }
            let options = json!({"roughness":1.,"metallic":1.,"flipGreen":settings.flag("flipGreen"),
                "gain":settings["gain"].as_f64().unwrap_or(1.),
                "virtual":option("virtual").is_some_and(|v| v == true)});
            let base = fallback.as_mut().map(|t| std::mem::take(&mut t.data));
            let raw = source.packed.encode(std::mem::take(m), base, flags, options, source.image_edge)?;
            // Include AO, gain and separate opacity maps in the proxy color.
            let tile = art::material::parse(&raw).map_err(anyhow::Error::msg)?[0]
                .decode()
                .map_err(anyhow::Error::msg)?;
            finish.average = average(&tile.color, true);
            colour_edge = art::material::tiled::check_pages(
                &art::material::tiled::stream_pages(&raw).map_err(anyhow::Error::msg)?,
                flags,
            )
            .map_err(anyhow::Error::msg)?;
            let layer = source.texture(raw)?;
            finish.texture = Some(layer);
            if let Some((relief, large)) = relief {
                let mut bytes = source.packed.relief(&relief)?;
                // Under a virtual colour map the relief streams as tiles too,
                // at the colour's edge or its own if smaller, so parallax
                // and colour agree tile by tile.
                if let (Some(colour), Some(large)) = (colour_edge, large.as_ref()) {
                    let limit = large.edge().min(colour);
                    if let Some(edge) = art::material::tiled::VIRTUAL_EDGES.into_iter().rev().find(|e| *e <= limit) {
                        bytes.extend(source.packed.relief_tiles(large, edge)?);
                    }
                }
                let sharp = relief.encode_skin(skin_edge.min(source.image_edge))?;
                let detail = sharp.as_ref().map(|(edge, packet)| {
                    json!({"edge":edge,"bytes":packet.len(),"gpuBytes":art::material::detail::paired_bytes(*edge)})
                });
                bytes.extend(sharp.into_iter().flat_map(|(_, packet)| packet));
                finish.relief_map = Some(source.texture(bytes)?);
                let height = relief.height.is_some().then_some(height_mm).filter(|mm| *mm > 0.);
                finish.height = height.map_or(0., |mm| (mm * 1e-3) as f32);
                let anisotropy = relief
                    .anisotropy
                    .as_ref()
                    .map(|a| json!({"strength":a.strength,"rotation":a.rotation,"map":a.map.is_some()}));
                let layer = match second {
                    Some(mut s) => {
                        // The height draws the layer into hollows only where
                        // there is a height to follow.
                        let follow = match (s.height, height.is_some()) {
                            (Some(h), true) => h,
                            (None, true) => LAYER_HEIGHT,
                            (Some(h), false) if h > 0. => {
                                source.warnings.insert(format!(
                                    "{name} has no height map. Its second layer's edge follows the mask alone."
                                ));
                                0.
                            }
                            _ => 0.,
                        };
                        prepare_color(&mut s.maps, false);
                        let options = json!({"roughness":s.roughness,"metallic":s.metallic,
                            "flipGreen":settings.flag("flipGreen")});
                        let raw = encode(&s.maps, None, art::material::MODEL, &options, source.image_edge)?;
                        finish.layer_map = Some(source.texture(raw)?);
                        finish.layer_edge = [follow, s.sharpness];
                        let maps: Vec<_> = [("color", s.maps.color.is_some()), ("normal", s.maps.normal.is_some()),
                            ("roughness", s.maps.roughness.is_some()), ("metallic", s.maps.metallic.is_some())]
                            .into_iter().filter(|(_, present)| *present).map(|(k, _)| k).collect();
                        Some(json!({"maps":maps,"roughness":s.roughness,"metallic":s.metallic,
                            "height":follow,"sharpness":s.sharpness}))
                    }
                    None => None,
                };
                let mut held = json!({"occlusion":relief.occlusion.is_some(),"heightMm":height,"anisotropy":anisotropy});
                if let Some(layer) = layer {
                    held["layer"] = layer;
                }
                if skin {
                    held["scattering"] = json!(relief.scattering.is_some());
                    held["cavity"] = json!(relief.cavity.is_some());
                    if let Some(detail) = detail {
                        held["detail"] = detail;
                    }
                }
                // Skin's wrinkle maps are normal maps at slots of their own.
                if let Some(w) = wrinkles.take() {
                    let options = json!({"roughness":1.,"metallic":1.,"flipGreen":settings.flag("flipGreen")});
                    let mut slot = |image: Option<RgbaImage>| -> Result<Option<u32>> {
                        let Some(normal) = image else { return Ok(None) };
                        let mut maps = Maps { normal: Some(normal), ..Default::default() };
                        prepare_color(&mut maps, false);
                        Ok(Some(source.texture(encode(&maps, None, art::material::MODEL, &options, source.image_edge)?)?))
                    };
                    finish.stretched_map = slot(w.stretched)?;
                    finish.compressed_map = slot(w.compressed)?;
                    held["wrinkles"] = json!({"stretched":finish.stretched_map.is_some(),"compressed":finish.compressed_map.is_some(),
                        "regions":relief.regions.as_ref().is_some_and(Option::is_some),"shapes":w.shapes.keys().collect::<Vec<_>>()});
                    for (shape, weights) in w.shapes {
                        let prior = source.wrinkles.insert(shape.clone(), weights);
                        ensure!(prior.is_none_or(|p| p == weights), "Two materials give blend shape {shape} different wrinkle weights");
                    }
                }
                source.relief.insert(name.to_string(), held);
            }
            if groom.is_some() {
                let edge = ((tile.color.len() / 4) as f64).sqrt() as u32;
                if let Some(pigment) = art::visual::groom::Pigment::reduce(&tile.color, edge, 128) {
                    source.pigments.insert(layer, pigment);
                }
            }
        }
        if let Some(image) = self.emissive {
            let proxy = fallback
                .as_ref()
                .and_then(|f| f.emissive.as_ref())
                .unwrap_or(&image);
            finish.emissive_average = Some(average(proxy.as_raw(), false));
            let legacy = fallback.and_then(|f| f.emissive).map(|m| Maps {
                color: Some(m),
                ..Default::default()
            });
            let maps = Maps {
                color: Some(image),
                ..Default::default()
            };
            let emissive_flags = art::material::MODEL
                | if self.lightmap {
                    art::material::LIGHTMAP
                } else {
                    0
                };
            // An emissive map streams as tiles when its colour map does, and
            // otherwise keeps the array path: 4096 leaves it at 512, 1024
            // and 2048 keep their whole-pyramid packets.
            let (limit, options) = match colour_edge {
                Some(_) => (source.image_edge, json!({"virtual":true})),
                None => (if source.image_edge > 2048 { 512 } else { source.image_edge }, Value::Null),
            };
            finish.emissive_map = Some(source.texture(encode(
                &maps,
                legacy.as_ref(),
                emissive_flags,
                &options,
                limit,
            )?)?);
        }
        if let Some(setting) = groom {
            source.grooms.push((finish.clone(), setting));
        }
        if let Some(spec) = wind_setting {
            if !spec.enabled {
                source.wind_disabled.push(finish.clone());
            } else if finish.wind.is_some() {
                source.wind_specs.push((finish.clone(), spec));
            } else if wind_compatible {
                source.wind_fallback = Some(spec);
            }
        }
        Ok(finish)
    }
}
/// Colour, normal and material maps at 2048, with their smaller copies.
const KEPT_IMAGES: usize = 64 * 1024 * 1024;
/// Or as many as one material has, however large they are read. Otherwise a
/// model whose materials share a set reads it again for each of them.
const KEPT_SET: usize = 4;
/// Images are read at the conventional size and at the chosen one, and each
/// size has this room for itself.
fn room(edge: u32) -> usize {
    KEPT_IMAGES.max(KEPT_SET * 4 * (edge as usize).pow(2))
}
impl Source {
    /// Reuse downsampled maps across a model's materials. Archive references,
    /// embedded FBX data and GLB buffer views all share this content cache.
    pub(super) fn decode(&mut self, bytes: &[u8]) -> Result<RgbaImage> {
        let size = format!("{}-", self.image_edge);
        let key = format!("{size}{}", world::digest(bytes));
        if let Some(image) = self.images.get(&key) {
            return Ok(image.clone());
        }
        let image = if self.image_edge > 512 {
            decode_at(bytes, self.image_edge)?
        } else {
            decode(bytes)?
        };
        let cached: usize = self.images.iter().filter(|(k, _)| k.starts_with(&size)).map(|(_, v)| v.as_raw().len()).sum();
        if self.images.len() < 32 && cached + image.as_raw().len() <= room(self.image_edge) {
            self.images.insert(key, image.clone());
        }
        Ok(image)
    }
    /// Read the images that several materials share side by side, once for
    /// both sizes, before the first material asks for them. What cannot be
    /// read is left for the material that uses it, which says so.
    pub(super) fn read_ahead(&mut self, images: &[&[u8]], limit: u32) {
        // The rest are read one after the other, as each needs much memory.
        const LARGEST: u32 = 2048;
        let small = |bytes: &[u8]| {
            let size = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok().and_then(|r| r.into_dimensions().ok());
            size.is_some_and(|(w, h)| w.max(h) <= LARGEST)
        };
        if images.len() < 2 || images.len() > KEPT_SET || !images.iter().all(|b| small(b)) {
            return;
        }
        let read = |bytes: &[u8]| {
            let whole = crate::decode_rgba(bytes).ok()?;
            let (hash, low) = (world::digest(bytes), shrunk(&whole, 512).unwrap_or_else(|| whole.clone()));
            let high = (limit > 512).then(|| shrunk(&whole, limit).unwrap_or(whole));
            Some((hash, low, high))
        };
        let done: Vec<_> = std::thread::scope(|s| {
            let work: Vec<_> = images.iter().map(|bytes| s.spawn(|| read(bytes))).collect();
            work.into_iter().filter_map(joined).collect()
        });
        for (hash, low, high) in done {
            self.images.insert(format!("512-{hash}"), low);
            if let Some(high) = high {
                self.images.insert(format!("{limit}-{hash}"), high);
            }
        }
    }
    pub(super) fn texture(&mut self, bytes: Vec<u8>) -> Result<u32> {
        if let Some(i) = self.maps.iter().position(|t| t == &bytes) {
            return Ok(i as u32);
        }
        ensure!(
            self.maps.len() < MAX_TEXTURES,
            "model exceeds {MAX_TEXTURES} unique material layers"
        );
        let i = self.maps.len();
        self.maps.push(bytes);
        if self.image_edge > 512 {
            report_detail(&self.maps, &mut Value::Null)?;
        }
        Ok(i as u32)
    }
}
