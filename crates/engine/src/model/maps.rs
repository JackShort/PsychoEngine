use super::*;
use image::{Rgba, RgbaImage, imageops::FilterType};
use surfaces::Maps;

/// Downsample while the source is local. At most one full-resolution decode
/// per input is kept alive, independent of the number of model materials.
pub(super) fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    decode_at(bytes, 512)
}
fn decode_at(bytes: &[u8], n: u32) -> Result<RgbaImage> {
    let image = surfaces::rgba(bytes)?;
    if image.width().max(image.height()) > n {
        Ok(image::imageops::resize(&image, n, n, FilterType::Triangle))
    } else {
        Ok(image)
    }
}

pub(super) use surfaces::average;

pub(super) fn edge(settings: &Value, name: &str) -> Result<u32> {
    let options = settings["materials"]
        .get(name)
        .filter(|m| m.get("textureEdge").is_some())
        .unwrap_or(settings);
    surfaces::texture_edge(options)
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
        ensure!(
            bytes <= art::material::detail::DETAIL_LIMIT,
            "model detail exceeds 64 MiB. Set textureEdge on individual materials"
        );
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
#[derive(Clone)]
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
}
impl Relief {
    /// One tile per conventional edge, as for a colour map without opacity.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        for n in art::material::EDGES {
            let (rgb, response, extra) = self.planes(n);
            out.extend(surfaces::encode(n, 0, art::material::MODEL, &rgb, &response, &extra)?);
        }
        Ok(out)
    }
    /// The levels above the 512 array as virtual pages, at the edge of the
    /// colour map the relief lies under, so height and colour agree tile by
    /// tile. Each level is resampled from the source as the packets are.
    pub fn encode_virtual(&self, edge: u32) -> Result<Vec<u8>> {
        surfaces::tile_pages(edge, art::material::MODEL, true, |n| Ok(self.planes(n)))
    }
    /// The widest source map.
    pub fn edge(&self) -> u32 {
        let maps = [self.occlusion.as_ref(), self.height.as_ref(), self.anisotropy.as_ref().and_then(|a| a.map.as_ref())];
        maps.into_iter().flatten().map(|m| m.width().max(m.height())).max().unwrap_or(0)
    }
    /// Colour, response and extra bytes at `n` square. See relief::texel.
    fn planes(&self, n: u32) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (sin, cos) = self.anisotropy.as_ref().map_or((0., 1.), |a| a.rotation.sin_cos());
        let resize = |img: Option<&RgbaImage>| img.map(|img| image::imageops::resize(img, n, n, FilterType::Triangle));
        let occlusion = resize(self.occlusion.as_ref());
        let height = resize(self.height.as_ref());
        let direction = resize(self.anisotropy.as_ref().and_then(|a| a.map.as_ref()));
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
                let (color, params) = art::material::relief::texel(red(&occlusion), 0., red(&height), along, strength);
                rgb.extend_from_slice(&color[..3]);
                response.extend_from_slice(&params[..3]);
                extra.extend([color[3], params[3]]);
            }
        }
        (rgb, response, extra)
    }
}

#[derive(Default)]
pub(super) struct Textures {
    pub data: Maps,
    pub emissive: Option<RgbaImage>,
    /// Height for parallax, white at the top. Red is read.
    pub height: Option<RgbaImage>,
    pub anisotropy: Option<Anisotropy>,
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
        let option = |key: &str| {
            settings["materials"]
                .get(name)
                .and_then(|v| v.get(key))
                .or_else(|| settings.get(key))
        };
        if let Some(value) = option("shading") {
            finish.shading = serde_json::from_value(value.clone())
                .context("Expected a shading layer or null")?;
            ensure!(
                finish.shading.is_none_or(|s| s.valid()),
                "Expected shading weight and roughness in [0,1] and ior in [1,2.5]"
            );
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
        if let Some(value) = settings["roughness"].as_f64() {
            finish.roughness = value as f32;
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
        if living && (self.height.is_some() || self.anisotropy.is_some()) {
            source.warnings.insert(format!(
                "{name} is skin or hair, which draw without relief. Its height and anisotropy are not used."
            ));
        }
        // A lightmapped material is drawn in the lightmap's coordinates,
        // where its occlusion already lies in its colour.
        if self.atlas && (self.height.is_some() || self.anisotropy.is_some()) {
            source.warnings.insert(format!("{name} is lightmapped. Its height and anisotropy are not used."));
        }
        let mapped = m.color.is_some()
            || m.normal.is_some()
            || m.orm.is_some()
            || m.roughness.is_some()
            || m.metallic.is_some()
            || m.ao.is_some()
            || m.alpha.is_some();
        let relief = (mapped || self.height.is_some() || self.anisotropy.is_some())
            && wanted
            && !living
            && !self.atlas
            && (m.ao.is_some() || self.height.is_some() || self.anisotropy.is_some());
        let relief = relief.then(|| {
            // Relief packets keep the conventional edges, so prefer the
            // reading made at that size when a larger one was also made. The
            // larger reading follows a virtual colour map into tiles.
            let (occlusion, height, anisotropy) = (m.ao.take(), self.height.take(), self.anisotropy.take());
            match fallback.as_mut() {
                Some(f) => {
                    let small = Relief {
                        occlusion: f.data.ao.take().or(occlusion.clone()),
                        height: f.height.take().or(height.clone()),
                        anisotropy: f.anisotropy.take().or(anisotropy.clone()),
                    };
                    (small, Some(Relief { occlusion, height, anisotropy }))
                }
                None => (Relief { occlusion, height, anisotropy }, None),
            }
        });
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
            let raw = encode(
                m,
                fallback.as_ref().map(|t| &t.data),
                flags,
                &options,
                source.image_edge,
            )?;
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
                let mut bytes = relief.encode()?;
                // Under a virtual colour map the relief streams as tiles too,
                // at the colour's edge or its own if smaller, so parallax
                // and colour agree tile by tile.
                if let (Some(colour), Some(large)) = (colour_edge, large.as_ref()) {
                    let limit = large.edge().min(colour);
                    if let Some(edge) = art::material::tiled::VIRTUAL_EDGES.into_iter().rev().find(|e| *e <= limit) {
                        bytes.extend(large.encode_virtual(edge)?);
                    }
                }
                finish.relief_map = Some(source.texture(bytes)?);
                let height = relief.height.is_some().then_some(height_mm).filter(|mm| *mm > 0.);
                finish.height = height.map_or(0., |mm| (mm * 1e-3) as f32);
                let anisotropy = relief
                    .anisotropy
                    .as_ref()
                    .map(|a| json!({"strength":a.strength,"rotation":a.rotation,"map":a.map.is_some()}));
                source.relief.insert(
                    name.to_string(),
                    json!({"occlusion":relief.occlusion.is_some(),"heightMm":height,"anisotropy":anisotropy}),
                );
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
            source.grooms.push((finish, setting));
        }
        Ok(finish)
    }
}
impl Source {
    /// Reuse downsampled maps across a model's materials. Archive references,
    /// embedded FBX data and GLB buffer views all share this content cache.
    pub(super) fn decode(&mut self, bytes: &[u8]) -> Result<RgbaImage> {
        let key = format!("{}-{}", self.image_edge, world::digest(bytes));
        if let Some(image) = self.images.get(&key) {
            return Ok(image.clone());
        }
        let image = if self.image_edge > 512 {
            decode_at(bytes, self.image_edge)?
        } else {
            decode(bytes)?
        };
        let cached: usize = self.images.values().map(|v| v.as_raw().len()).sum();
        if self.images.len() < 32 && cached + image.as_raw().len() <= 32 * 1024 * 1024 {
            self.images.insert(key, image.clone());
        }
        Ok(image)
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
