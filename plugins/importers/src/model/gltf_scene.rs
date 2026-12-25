use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use gltf::{
    self as gl, Semantic as S,
    accessor::{DataType as T, Dimensions as D},
    animation::{Interpolation, Property, util::ReadOutputs},
};
use image::RgbaImage;
#[path = "gltf_expand.rs"]
mod expand;
pub(super) use expand::{guard as check_document, required as needs_expansion};

fn external(files: &Files, file: &str, uri: &str) -> Result<Vec<u8>> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (mime, body) = data.split_once(',').context("invalid data URI")?;
        ensure!(
            mime.ends_with(";base64") && body.len() <= 512 * 1024 * 1024,
            "expected a bounded Base64 URI"
        );
        return Ok(STANDARD.decode(body)?);
    }
    Ok(lookup(files, file, uri)
        .context("missing glTF resource in archive. Embed files or import a local ZIP")?
        .to_vec())
}
fn unpack(files: &Files, file: &str) -> Result<(gl::Document, Vec<Vec<u8>>)> {
    let expanded = expand::expand(files, file)?;
    let bytes = expanded.as_deref().unwrap_or(&files[file]);
    expand::guard(bytes)?;
    let gl::Gltf {
        document: doc,
        mut blob,
    } = gl::Gltf::from_slice(bytes)?;
    ensure!(
        doc.nodes().len() <= MAX_NODES
            && doc.meshes().len() <= MAX_NODES
            && doc.images().len() <= 4096
            && doc.accessors().len() <= 262_144
            && doc.animations().len() <= MAX_CLIPS
            && doc.skins().len() <= MAX_NODES,
        "model metadata budget exceeded"
    );
    let mut buffers = vec![];
    let mut total = 0;
    for b in doc.buffers() {
        let bytes = match b.source() {
            gl::buffer::Source::Bin => blob.take().context("missing GLB buffer")?,
            gl::buffer::Source::Uri(uri) => external(files, file, uri)?,
        };
        total += bytes.len();
        ensure!(
            total <= 1024 * 1024 * 1024 && bytes.len() >= b.length(),
            "invalid glTF buffer length"
        );
        buffers.push(bytes);
    }
    for view in doc.views() {
        ensure!(
            view.offset()
                .checked_add(view.length())
                .is_some_and(|n| n <= view.buffer().length()),
            "invalid glTF buffer view"
        );
    }
    for a in doc.accessors() {
        ensure!(
            (1..=9_000_000).contains(&a.count()),
            "invalid accessor count"
        );
        if let Some(v) = a.view() {
            let stride = v.stride().unwrap_or(a.size());
            ensure!(
                (a.size()..=252).contains(&stride)
                    && a.offset()
                        .checked_add((a.count() - 1) * stride + a.size())
                        .is_some_and(|n| n <= v.length()),
                "invalid glTF accessor stride or range"
            );
        } else {
            ensure!(a.sparse().is_some(), "missing accessor data")
        }
        if let Some(s) = a.sparse() {
            let i = s.indices();
            let v = s.values();
            ensure!(
                s.count() > 0
                    && s.count() <= a.count()
                    && i.view().stride().is_none()
                    && v.view().stride().is_none()
                    && i.offset()
                        .checked_add(s.count() * i.index_type().size())
                        .is_some_and(|n| n <= i.view().length())
                    && v.offset()
                        .checked_add(s.count() * a.size())
                        .is_some_and(|n| n <= v.view().length()),
                "invalid sparse accessor"
            );
            let start = i.view().offset() + i.offset();
            let width = i.index_type().size();
            let bytes = &buffers[i.view().buffer().index()][start..start + s.count() * width];
            let mut next = 0;
            for item in bytes.chunks_exact(width) {
                let mut raw = [0u8; 4];
                raw[..width].copy_from_slice(item);
                let index = u32::from_le_bytes(raw) as usize;
                ensure!(
                    (next..a.count()).contains(&index),
                    "unordered or out-of-range sparse indices"
                );
                next = index + 1;
            }
        }
    }
    Ok((doc, buffers))
}
fn image(
    source: &mut Source,
    tex: gl::Texture,
    files: &Files,
    file: &str,
    buffers: &[Vec<u8>],
) -> Result<RgbaImage> {
    match tex.source().source() {
        gl::image::Source::View { view, .. } => source
            .decode(&buffers[view.buffer().index()][view.offset()..view.offset() + view.length()]),
        gl::image::Source::Uri { uri, .. } => source.decode(&external(files, file, uri)?),
    }
}
/// The images inside the file that more than one material wears, unless the
/// settings have a say in what a material wears.
fn shared<'a>(doc: &gl::Document, buffers: &'a [Vec<u8>], settings: &Value) -> Vec<&'a [u8]> {
    if !settings["maps"].is_null() || !settings["materials"].is_null() {
        return vec![];
    }
    let mut worn = BTreeMap::<usize, BTreeSet<Option<usize>>>::new();
    for m in doc.materials() {
        let pbr = m.pbr_metallic_roughness();
        let maps = [
            pbr.base_color_texture().map(|t| t.texture()),
            pbr.metallic_roughness_texture().map(|t| t.texture()),
            m.normal_texture().map(|t| t.texture()),
            m.occlusion_texture().map(|t| t.texture()),
            m.emissive_texture().map(|t| t.texture()),
        ];
        for t in maps.into_iter().flatten() {
            worn.entry(t.source().index()).or_default().insert(m.index());
        }
    }
    let inside = |i: usize| match doc.images().nth(i)?.source() {
        gl::image::Source::View { view, .. } => buffers.get(view.buffer().index())?.get(view.offset()..view.offset() + view.length()),
        gl::image::Source::Uri { .. } => None,
    };
    worn.iter().filter(|(_, m)| m.len() > 1).filter_map(|(&i, _)| inside(i)).collect()
}
fn material_name(m: &gl::Material) -> String {
    m.name()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("material-{}", m.index().unwrap_or(0)))
}

struct Materials<'a> {
    doc: &'a gl::Document,
    files: &'a Files,
    file: &'a str,
    settings: &'a Value,
    cache: BTreeMap<(Option<usize>, Option<(usize, usize)>), Finish>,
    budget: lightmap::Budget,
    /// Per image, the triangles that sample it as a base colour.
    usage: BTreeMap<usize, std::sync::Arc<usage::Usage>>,
}

/// Gather where each base colour image is sampled before any material is
/// cooked, with the coordinate set and transform `primitive` will apply.
fn map_usage(
    doc: &gl::Document,
    buffers: &[Vec<u8>],
    mapping: &BTreeMap<usize, usize>,
    settings: &Value,
) -> BTreeMap<usize, std::sync::Arc<usage::Usage>> {
    let mut all = BTreeMap::<usize, usage::Usage>::new();
    let mut seen = BTreeSet::new();
    for n in doc.nodes() {
        let Some(mesh) = n.mesh() else { continue };
        if !mapping.contains_key(&n.index())
            || !include_node(settings, n.name().unwrap_or(""), n.index())
        {
            continue;
        }
        for p in mesh.primitives() {
            let mat = p.material();
            let Some(tex) = mat.pbr_metallic_roughness().base_color_texture() else {
                continue;
            };
            let entry = all.entry(tex.texture().source().index()).or_default();
            if !seen.insert((mesh.index(), p.index())) {
                continue;
            }
            let transform = tex.texture_transform();
            let set = transform
                .as_ref()
                .and_then(|v| v.tex_coord())
                .unwrap_or_else(|| tex.tex_coord());
            let read = p.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
            // A lightmapped material is drawn with its second set, and a
            // strip or fan with triangles this pass does not rebuild.
            let baked = lightmap::Layout::selected(&mat, settings, &material_name(&mat))
                .map_or(true, |layout| layout.is_some());
            let coordinates = read
                .read_tex_coords(set)
                .filter(|_| !baked && p.mode() == gl::mesh::Mode::Triangles);
            let Some(coordinates) = coordinates else {
                entry.all();
                continue;
            };
            let mut uv = coordinates
                .into_f32()
                .map(Vec2::from_array)
                .collect::<Vec<_>>();
            if let Some(t) = transform {
                let scale = Vec2::from_array(t.scale());
                let offset = Vec2::from_array(t.offset());
                let rot = glam::Mat2::from_angle(t.rotation());
                for p in &mut uv {
                    *p = offset + rot * (*p * scale)
                }
            }
            let indices = match read.read_indices() {
                Some(list) => list.into_u32().collect::<Vec<_>>(),
                None => (0..uv.len() as u32).collect(),
            };
            entry.add(&uv, &indices);
        }
    }
    all.into_iter()
        .map(|(image, usage)| (image, std::sync::Arc::new(usage)))
        .collect()
}

fn material(
    source: &mut Source,
    m: gl::Material,
    textures: &mut Materials,
    buffers: &[Vec<u8>],
    atlas: Option<&lightmap::Atlas>,
) -> Result<Finish> {
    let (files, file, settings) = (textures.files, textures.file, textures.settings);
    let usage = &textures.usage;
    let pbr = m.pbr_metallic_roughness();
    let mode = m.alpha_mode();
    let mut finish = Finish {
        color: pbr.base_color_factor(),
        metallic: pbr.metallic_factor(),
        roughness: pbr.roughness_factor(),
        glow: m
            .emissive_factor()
            .map(|x| x * m.emissive_strength().unwrap_or(1.)),
        blend: mode == gl::material::AlphaMode::Blend,
        cutoff: if mode == gl::material::AlphaMode::Mask {
            m.alpha_cutoff().unwrap_or(0.5)
        } else {
            0.
        },
        ..Default::default()
    };
    // Preserve the supported one-lobe material model and disclose any
    // simplifications. Surface response still uses the underlying PBR maps.
    let coat = m.extension_value("KHR_materials_clearcoat");
    let ior = m.ior().unwrap_or(1.5);
    let label = m.name().unwrap_or("material");
    let glass = m.transmission().filter(|v| v.transmission_factor() > 0.);
    if let Some(transmission) = glass {
        if transmission.transmission_texture().is_some() {
            source.warnings.insert(format!(
                "{label} uses the scalar transmission factor. Spatial transmission is unavailable."
            ));
        }
        if coat.is_some() {
            source.warnings.insert(format!(
                "{label} uses transmission in preference to its second clearcoat lobe."
            ));
        }
        finish.shading = Some(world::shading::Shading {
            family: world::shading::Family::Glass,
            weight: transmission.transmission_factor(),
            roughness: finish.roughness,
            ior: ior.clamp(1., 2.5),
            ..Default::default()
        });
    } else if let Some(coat) = coat {
        let factor = |field: &str| coat[field].as_f64().unwrap_or(0.) as f32;
        if [
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ]
        .iter()
        .any(|k| coat.get(k).is_some())
        {
            source.warnings.insert(format!(
                "{label} uses scalar clearcoat factors. Separate layer textures are unavailable."
            ));
        }
        let weight = factor("clearcoatFactor");
        if weight > 0. {
            finish.shading = Some(world::shading::Shading {
                family: world::shading::Family::Clearcoat,
                weight,
                roughness: factor("clearcoatRoughnessFactor"),
                ior: ior.clamp(1., 2.5),
                ..Default::default()
            });
        }
    }
    if finish.shading.is_some() && ior > 2.5 {
        source
            .warnings
            .insert(format!("{label} index of refraction clamped to 2.5."));
    }
    let opaque = mode == gl::material::AlphaMode::Opaque
        || mode == gl::material::AlphaMode::Mask && finish.cutoff == 0.;
    if opaque {
        finish.color[3] = 1.;
    }
    let name = material_name(&m);
    // KHR_materials_anisotropy, and a height map the file carries.
    let texture = |index: Option<u64>| index.and_then(|i| textures.doc.textures().nth(i as usize));
    let anisotropy = m.extension_value("KHR_materials_anisotropy").map(|a| {
        let factor = |key: &str, or: f64| a[key].as_f64().unwrap_or(or) as f32;
        let map = texture(a["anisotropyTexture"]["index"].as_u64());
        (factor("anisotropyStrength", 0.).clamp(0., 1.), factor("anisotropyRotation", 0.), map)
    });
    let height = texture(carried_texture(&m, "height")?);
    let layer = carried_value(&m, "layer")?;
    let (scattering, cavity) = (texture(carried_texture(&m, "scattering")?), texture(carried_texture(&m, "cavity")?));
    let wrinkles = carried_value(&m, "wrinkles")?;
    let (maps, base) = maps::load(source, settings, &name, |source| {
        let mut maps = maps::Textures::default();
        maps.alpha = !opaque;
        let mut get = |tex| image(source, tex, files, file, buffers);
        let replaced = |key: &str| {
            settings["maps"].get(key).is_some()
                || settings["materials"]
                    .get(&name)
                    .and_then(|v| v.get(key))
                    .is_some()
        };
        if let Some(tex) = pbr.base_color_texture().filter(|_| !replaced("color")) {
            maps.usage = usage.get(&tex.texture().source().index()).cloned();
            maps.data.color = Some(get(tex.texture())?)
        }
        if let Some(tex) = m.normal_texture().filter(|_| !replaced("normal")) {
            let mut normal = get(tex.texture())?;
            if tex.scale() != 1. {
                for p in normal.pixels_mut() {
                    for c in 0..2 {
                        p[c] = ((p[c] as f32 - 128.) * tex.scale() + 128.)
                            .round()
                            .clamp(0., 255.) as u8;
                    }
                }
            }
            maps.data.normal = Some(normal);
        }
        if let Some(tex) = pbr
            .metallic_roughness_texture()
            .filter(|_| !replaced("orm"))
        {
            let mut mr = get(tex.texture())?;
            // glTF uses red for occlusion only if linked from occlusionTexture.
            for p in mr.pixels_mut() {
                p[0] = 255;
            }
            maps.data.orm = Some(mr);
        }
        if let Some(tex) = m.occlusion_texture().filter(|_| !replaced("occlusion")) {
            let mut img = get(tex.texture())?;
            for p in img.pixels_mut() {
                p[0] = (255. - (255. - p[0] as f32) * tex.strength())
                    .round()
                    .clamp(0., 255.) as u8;
            }
            maps.data.ao = Some(img);
        }
        if let Some(tex) = m.emissive_texture().filter(|_| !replaced("emissive")) {
            maps.emissive = Some(get(tex.texture())?)
        }
        if let Some(tex) = height.clone().filter(|_| !replaced("height")) {
            maps.height = Some(get(tex)?)
        }
        if let Some(tex) = scattering.clone().filter(|_| !replaced("scattering")) {
            maps.scattering = Some(get(tex)?)
        }
        if let Some(tex) = cavity.clone().filter(|_| !replaced("cavity")) {
            maps.cavity = Some(get(tex)?)
        }
        if let Some((strength, rotation, map)) = anisotropy.clone().filter(|a| a.0 > 0. && !replaced("anisotropy")) {
            let map = map.map(&mut get).transpose()?;
            maps.anisotropy = Some(maps::Anisotropy { strength, rotation, map });
        }
        if let Some(value) = layer.as_ref().filter(|_| !replaced("layer")) {
            maps.layer = maps::Second::parse(value, |v| {
                let index = v["index"].as_u64().context("extras.psychoengine.layer maps must be {\"index\":N}")?;
                get(texture(Some(index)).with_context(|| format!("missing texture {index}"))?)
            })?;
        }
        if let Some(value) = wrinkles.as_ref().filter(|_| !replaced("wrinkles")) {
            maps.wrinkles = maps::Wrinkles::parse(value, |v| {
                let index = v["index"].as_u64().context("extras.psychoengine.wrinkles maps must be {\"index\":N}")?;
                get(texture(Some(index)).with_context(|| format!("missing texture {index}"))?)
            })?;
        }
        maps.override_maps(source, files, file, settings, &name)?;
        if let Some(atlas) = atlas {
            atlas.bake(
                &mut maps,
                source.image_edge,
                settings.flag("flipGreen"),
                &mut textures.budget,
            )?;
            maps.lightmap = atlas.layout.emissive;
            maps.atlas = true;
        }
        Ok(maps)
    })?;
    let merged = carried(&m, &name, settings)?;
    if merged.is_some() {
        source.carried.insert(name.clone());
    }
    let settings = merged.as_ref().unwrap_or(settings);
    let mut finish = maps.cook(source, finish, settings, &name, base)?;
    if let Some(skin) = finish.shading.as_mut()
        && skin.family == world::shading::Family::Skin
        && skin.weight > 0.
    {
        // Only the selected layer can override the glTF optical defaults.
        // Keep the Fresnel curve (ior) separate from its overall strength.
        let layer = maps::material_option(settings, &name, "shading");
        if layer.and_then(|v| v.get("ior")).is_none() {
            skin.ior = ior.clamp(1., 2.5);
            if ior != skin.ior {
                source.warnings.insert(format!(
                    "{label} index of refraction clamped to {}.", skin.ior
                ));
            }
        }
        if let Some(spec) = m.specular() {
            if spec.specular_texture().is_some()
                || spec.specular_color_texture().is_some()
                || spec.specular_color_factor() != [1.; 3]
            {
                source.warnings.insert(format!(
                    "{label} uses scalar skin specular strength. Specular textures and tint are unavailable."
                ));
            }
            let factor = spec.specular_factor();
            ensure!(
                (0.0..=1.).contains(&factor),
                "{label} specularFactor must be in [0,1]"
            );
            skin.skin_specular.get_or_insert(factor);
        }
    }
    Ok(finish)
}
/// A texture a material carries in `extras.psychoengine`, as `{"index":N}`.
fn carried_texture(m: &gl::Material, key: &str) -> Result<Option<u64>> {
    match carried_value(m, key)? {
        None => Ok(None),
        Some(v) => Ok(Some(v["index"].as_u64().with_context(|| format!("extras.psychoengine.{key} must be {{\"index\":N}}"))?)),
    }
}
/// A value a material carries in `extras.psychoengine`, null as none.
fn carried_value(m: &gl::Material, key: &str) -> Result<Option<Value>> {
    let Some(raw) = m.extras() else { return Ok(None) };
    let extras: Value = serde_json::from_str(raw.get()).context("Material extras are not JSON")?;
    Ok(extras.get("psychoengine").and_then(|p| p.get(key)).filter(|v| !v.is_null()).cloned())
}
/// The import settings with those a file carries for one material:
/// `extras.psychoengine` on the glTF material, in version 1 its `shading`,
/// `groom`, `wind`, `wetness`, `loadEarly`, `relief` and `heightMm`, `height`,
/// `scattering` and `cavity` textures, and a second `layer` and skin's `wrinkles`, whose
/// maps are textures of the file. A setting given
/// for the material at import wins, and a carried one wins over a setting
/// for the whole model.
fn carried(m: &gl::Material, name: &str, settings: &Value) -> Result<Option<Value>> {
    let Some(raw) = m.extras() else { return Ok(None) };
    let extras: Value = serde_json::from_str(raw.get()).context("Material extras are not JSON")?;
    let Some(payload) = extras.get("psychoengine") else { return Ok(None) };
    let fields = payload
        .as_object()
        .with_context(|| format!("extras.psychoengine on material {name} must be an object"))?;
    ensure!(
        fields.get("version").and_then(Value::as_u64) == Some(CARRIED),
        "Material {name} carries settings of version {}. This importer reads version {CARRIED}",
        fields.get("version").unwrap_or(&Value::Null)
    );
    let mut merged = settings.clone();
    for (key, value) in fields {
        match key.as_str() {
            "version" | "height" | "layer" | "scattering" | "cavity" | "wrinkles" => {}
            "shading" | "groom" | "wind" | "wetness" | "loadEarly" | "relief" | "heightMm" | "material" => {
                if settings["materials"].get(name).and_then(|m| m.get(key)).is_none() {
                    merged["materials"][name][key] = value.clone();
                }
            }
            _ => bail!("Material {name} carries an unknown setting {key}"),
        }
    }
    Ok(Some(merged))
}
fn nodes(
    rig: &mut Rig,
    node: gl::Node,
    parent: Option<usize>,
    mapping: &mut BTreeMap<usize, usize>,
    depth: usize,
) -> Result<()> {
    let index = rig.nodes.len();
    ensure!(
        depth <= 96 && mapping.insert(node.index(), index).is_none(),
        "cycle, repeated or overly deep glTF node"
    );
    let mut next = Node {
        name: node.name().unwrap_or("").into(),
        parent,
        ..Default::default()
    };
    match node.transform() {
        gl::scene::Transform::Decomposed {
            translation,
            rotation,
            scale,
        } => {
            let q = Quat::from_array(rotation);
            ensure!(
                q.is_finite() && q.length() > 0.0001,
                "invalid node quaternion"
            );
            next.rest = Local {
                translation,
                rotation: q.normalize().to_array(),
                scale,
            };
        }
        gl::scene::Transform::Matrix { matrix } => {
            next.matrix = Some(Mat4::from_cols_array_2d(&matrix).to_cols_array());
        }
    }
    rig.nodes.push(next);
    for child in node.children() {
        nodes(rig, child, Some(index), mapping, depth + 1)?;
    }
    Ok(())
}
fn skin(s: gl::Skin, buffers: &[Vec<u8>], mapping: &BTreeMap<usize, usize>) -> Result<Skin> {
    let joints = s
        .joints()
        .map(|j| {
            mapping
                .get(&j.index())
                .copied()
                .context("joint outside selected scene")
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !joints.is_empty() && joints.len() <= MAX_NODES,
        "invalid skin size"
    );
    let inverse = if let Some(b) = s.inverse_bind_matrices() {
        ensure!(
            b.dimensions() == D::Mat4 && b.data_type() == T::F32 && b.count() == joints.len(),
            "invalid inverse bind matrices"
        );
        let reader = s.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
        reader
            .read_inverse_bind_matrices()
            .context("missing inverse bind matrices")?
            .map(|m| Mat4::from_cols_array_2d(&m).to_cols_array())
            .collect()
    } else {
        vec![Mat4::IDENTITY.to_cols_array(); joints.len()]
    };
    Ok(Skin { joints, inverse })
}
fn read_clip(
    source: &mut Source,
    animation: gl::Animation,
    buffers: &[Vec<u8>],
    mapping: &BTreeMap<usize, usize>,
) -> Result<()> {
    let mut clip = Clip {
        name: source.clip_name(animation.name().unwrap_or("")),
        length: 0.,
        channels: vec![],
    };
    for channel in animation.channels() {
        let Some(&node) = mapping.get(&channel.target().node().index()) else {
            continue;
        };
        let sampler = channel.sampler();
        let input = sampler.input();
        let output = sampler.output();
        let curve = match sampler.interpolation() {
            Interpolation::Linear => Curve::Linear,
            Interpolation::Step => Curve::Step,
            Interpolation::CubicSpline => Curve::Cubic,
        };
        let stride = if curve == Curve::Cubic { 3 } else { 1 };
        let path = match channel.target().property() {
            Property::Translation => Path::Translation,
            Property::Rotation => Path::Rotation,
            Property::Scale => Path::Scale,
            Property::MorphTargetWeights => {
                if !source.rig.morphs.contains_key(&node) {
                    // The node was filtered out, or the user requested a static shape.
                    continue;
                }
                let samples = source.weight_budget(node, input.count(), curve)?;
                ensure!(
                    input.dimensions() == D::Scalar
                        && input.data_type() == T::F32
                        && output.dimensions() == D::Scalar
                        && output.count() == samples
                        && (output.data_type() == T::F32
                            || output.normalized()
                                && matches!(output.data_type(), T::I8 | T::U8 | T::I16 | T::U16)),
                    "invalid morph weight sampler"
                );
                let reader = channel.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
                let times = reader
                    .read_inputs()
                    .context("missing weight sampler times")?
                    .collect::<Vec<_>>();
                let Some(ReadOutputs::MorphTargetWeights(values)) = reader.read_outputs() else {
                    bail!("missing weight samples")
                };
                let values = values.into_f32().collect::<Vec<_>>();
                ensure!(
                    times.len() == input.count() && values.len() == samples,
                    "incomplete morph samples"
                );
                source.weight_track(&mut clip, node, curve, &times, &values)?;
                continue;
            }
        };
        let valid = if path == Path::Rotation {
            output.dimensions() == D::Vec4
                && matches!(output.data_type(), T::I8 | T::U8 | T::I16 | T::U16 | T::F32)
        } else {
            output.dimensions() == D::Vec3 && output.data_type() == T::F32
        };
        ensure!(
            input.dimensions() == D::Scalar
                && input.data_type() == T::F32
                && valid
                && output.count() == input.count() * stride
                && source.keys.len() + output.count() <= NATIVE_MAX_KEYS,
            "invalid or excessive animation samples"
        );
        let reader = channel.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
        let times = reader
            .read_inputs()
            .context("missing channel times")?
            .collect::<Vec<_>>();
        let values = match reader.read_outputs().context("missing channel samples")? {
            ReadOutputs::Translations(v) | ReadOutputs::Scales(v) => {
                v.map(|[x, y, z]| [x, y, z, 0.]).collect::<Vec<_>>()
            }
            ReadOutputs::Rotations(v) => v.into_f32().collect(),
            _ => bail!("unexpected curve type"),
        };
        ensure!(
            times.len() == input.count() && values.len() == output.count(),
            "mismatched key counts"
        );
        clip.channels.push(Channel {
            node,
            path,
            curve,
            first: source.keys.len() as u32,
            count: times.len() as u32,
        });
        for (i, mut value) in values.into_iter().enumerate() {
            let time = times[i / stride];
            if path == Path::Rotation && i % stride == stride / 2 {
                let q = Quat::from_array(value);
                ensure!(
                    q.length_squared() > 1e-12 && q.is_finite(),
                    "invalid rotation key"
                );
                value = q.normalize().to_array();
            }
            source.keys.push(Key { time, value });
            clip.length = clip.length.max(time);
        }
    }
    if !clip.channels.is_empty() {
        source.rig.clips.push(clip)
    }
    Ok(())
}
fn primitive(
    p: gl::Primitive,
    buffers: &[Vec<u8>],
    node: usize,
    skin: Option<usize>,
    mesh: usize,
    materials: &mut Materials,
    source: &mut Source,
) -> Result<()> {
    use gl::mesh::Mode;
    let positions = p
        .get(&S::Positions)
        .context("mesh is missing vertex positions")?;
    let count = positions.count();
    ensure!(
        count <= MAX_VERTICES - source.vertices,
        "too many input vertices"
    );
    for (sem, a) in p.attributes() {
        let proper = match sem {
            S::Positions | S::Normals => a.dimensions() == D::Vec3 && a.data_type() == T::F32,
            S::Colors(0) => {
                matches!(a.dimensions(), D::Vec3 | D::Vec4)
                    && matches!(a.data_type(), T::U8 | T::U16 | T::F32)
            }
            S::Weights(_) => {
                a.dimensions() == D::Vec4 && matches!(a.data_type(), T::U8 | T::U16 | T::F32)
            }
            S::Joints(_) => a.dimensions() == D::Vec4 && matches!(a.data_type(), T::U8 | T::U16),
            S::TexCoords(_) => {
                a.dimensions() == D::Vec2 && matches!(a.data_type(), T::U8 | T::U16 | T::F32)
            }
            _ => true,
        };
        ensure!(proper && a.count() == count, "invalid {:?} layout", sem)
    }
    if let Some(a) = p.indices() {
        ensure!(
            a.dimensions() == D::Scalar && matches!(a.data_type(), T::U8 | T::U16 | T::U32),
            "invalid triangle indices"
        )
    }
    let read = p.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
    let list = if p.indices().is_some() {
        read.read_indices()
            .context("missing indices")?
            .into_u32()
            .collect::<Vec<u32>>()
    } else {
        (0..count as u32).collect()
    };
    let indices = match p.mode() {
        Mode::Triangles => list,
        Mode::TriangleStrip => list
            .windows(3)
            .enumerate()
            .flat_map(|(i, t)| {
                if i % 2 == 0 {
                    [t[0], t[1], t[2]]
                } else {
                    [t[1], t[0], t[2]]
                }
            })
            .collect(),
        Mode::TriangleFan => list
            .windows(3)
            .map(|t| [list[0], t[1], t[2]])
            .flatten()
            .collect(),
        _ => {
            source
                .warnings
                .insert("Line and point primitives omitted".into());
            return Ok(());
        }
    };
    ensure!(
        indices.len() % 3 == 0
            && indices.len() / 3 <= MAX_TRIANGLES - source.triangles
            && indices.iter().all(|i| (*i as usize) < count),
        "invalid triangle count or index"
    );
    let points = read
        .read_positions()
        .context("invalid position accessor")?
        .map(Vec3::from_array)
        .collect::<Vec<_>>();
    ensure!(points.len() == count, "position count mismatch");
    let normals = if let Some(values) = read.read_normals() {
        values.map(Vec3::from_array).collect::<Vec<_>>()
    } else {
        let mut sum = vec![Vec3::ZERO; count];
        for tri in indices.chunks_exact(3) {
            let [a, b, c] = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            let n = (points[b] - points[a]).cross(points[c] - points[a]);
            for i in [a, b, c] {
                sum[i] += n
            }
        }
        sum
    };
    ensure!(
        normals.len() == count && normals.iter().all(|v| v.is_finite()),
        "invalid normal attribute"
    );
    let mat = p.material();
    let name = material_name(&mat);
    let raw_material_name = mat.name().filter(|s| !s.is_empty()).map(str::to_owned);
    let layout = lightmap::Layout::selected(&mat, materials.settings, &name)?;
    // UV0 -> UV1 depends on this primitive's geometry. Reuse the bake across
    // instances of it, never across unrelated primitives sharing a material.
    let key = (mat.index(), layout.as_ref().map(|_| (mesh, p.index())));
    // Authored tangents describe the authored coordinates. A lightmap or a
    // texture transform draws in others, whose tangents are generated.
    let mut authored_frame = layout.is_none();
    let (mut material, uv) = if let Some(layout) = layout {
        let coords = |set| {
            read.read_tex_coords(set)
                .map(|v| v.into_f32().map(Vec2::from_array).collect::<Vec<_>>())
        };
        let uv1 = coords(1).context("missing TEXCOORD_1 lightmap UVs")?;
        let material = if let Some(finish) = materials.cache.get(&key) {
            finish.clone()
        } else {
            let uv0 = coords(0);
            let atlas = lightmap::Atlas {
                layout,
                positions: &points,
                indices: &indices,
                uv0: uv0.as_deref(),
                uv1: &uv1,
            };
            atlas.validate(&mut materials.budget)?;
            let finish = material(source, mat, materials, buffers, Some(&atlas))?;
            source
                .lightmaps
                .push(atlas.layout.report(&name, mesh, p.index()));
            materials.cache.insert(key, finish.clone());
            finish
        };
        (material, uv1)
    } else {
        let material = if let Some(finish) = materials.cache.get(&key) {
            finish.clone()
        } else {
            let finish = material(source, mat.clone(), materials, buffers, None)?;
            materials.cache.insert(key, finish.clone());
            finish
        };
        // One UV stream is shared by the packed response channels. Select the
        // first authored texture even when this material has no color texture.
        let pbr = mat.pbr_metallic_roughness();
        let maps = [
            pbr.base_color_texture(),
            pbr.metallic_roughness_texture(),
            mat.emissive_texture(),
        ];
        let primary = maps.iter().flatten().next();
        let transform = primary.and_then(|t| t.texture_transform());
        let coordinates = maps
            .iter()
            .flatten()
            .map(|t| {
                t.texture_transform()
                    .and_then(|v| v.tex_coord())
                    .unwrap_or_else(|| t.tex_coord())
            })
            .chain(mat.normal_texture().map(|t| t.tex_coord()))
            .chain(mat.occlusion_texture().map(|t| t.tex_coord()))
            .collect::<Vec<_>>();
        let set = coordinates.first().copied().unwrap_or(0);
        if coordinates.iter().any(|&coord| coord != set) {
            source.warnings.insert(format!(
                "Node {node} has multiple UV sets in one material. All channels use TEXCOORD_{set}."
            ));
        }
        let mut uv = read
            .read_tex_coords(set)
            .map(|v| v.into_f32().map(Vec2::from_array).collect::<Vec<_>>())
            .unwrap_or_else(|| vec![Vec2::ZERO; count]);
        if (material.texture.is_some() || material.emissive_map.is_some())
            && p.get(&S::TexCoords(set)).is_none()
        {
            source.warnings.insert(format!(
                "Node {node} is missing TEXCOORD_{set}. Material evaluation uses the origin."
            ));
        }
        if let Some(t) = transform {
            authored_frame = false;
            let scale = Vec2::from_array(t.scale());
            let offset = Vec2::from_array(t.offset());
            let rot = glam::Mat2::from_angle(t.rotation());
            for p in &mut uv {
                *p = offset + rot * (*p * scale)
            }
        }
        (material, uv)
    };
    ensure!(uv.len() == count, "UV count mismatch");
    let mut vertices = points
        .into_iter()
        .zip(normals)
        .zip(uv)
        .map(|((p, n), uv)| ModelVertex::new(p, n, uv))
        .collect::<Vec<_>>();
    // Stored as glTF has it: the bitangent, cross(normal, tangent) times W,
    // runs up the image. Vertices without a usable tangent get one when stored.
    if let Some(tangents) = read.read_tangents().filter(|_| authored_frame) {
        for (v, t) in vertices.iter_mut().zip(tangents) {
            if t.iter().all(|x| x.is_finite()) {
                v.tangent = art::visual::tangent::encode(Vec3::new(t[0], t[1], t[2]), t[3]);
            }
        }
    }
    // One spare byte per vertex holds what the piece's family reads there:
    // hair its direction, skin its depth, foliage its wind bend weight.
    // Another family leaves it clear.
    let family = material.shading.as_ref().map(|s| s.family);
    let wind_compatible = matches!(
        family,
        None | Some(world::shading::Family::Standard | world::shading::Family::Foliage)
    );
    let wind_disabled = source.is_wind_disabled(&material);
    let wind_spec = source.wind_spec_for(&material);
    let mut wind_authored = false;
    // An authored root to tip direction for hair, in the mesh's own space.
    // Vertices without one take the direction of V when the piece is stored.
    if let Some(a) = p.get(&S::Extras("FLOW".into())) {
        ensure!(
            a.dimensions() == D::Vec3 && a.data_type() == T::F32,
            "_FLOW holds three floats per vertex"
        );
        let values = gl::accessor::Iter::<[f32; 3]>::new(a, |b| {
            buffers.get(b.index()).map(Vec::as_slice)
        })
        .context("invalid _FLOW accessor")?;
        for (v, d) in vertices.iter_mut().zip(values) {
            ensure!(d.iter().all(|x| x.is_finite()), "invalid _FLOW direction");
            if family == Some(world::shading::Family::Hair) {
                v.normal[3] = flow::encode(v.normal, Vec3::from_array(d));
            }
        }
    }
    // An authored depth of body under skin, in metres whatever the node's
    // scale. Zero leaves a vertex to be measured when the piece is stored.
    if let Some(a) = p.get(&S::Extras("THICKNESS".into())) {
        ensure!(
            a.dimensions() == D::Scalar && a.data_type() == T::F32,
            "_THICKNESS holds one float per vertex"
        );
        let values = gl::accessor::Iter::<f32>::new(a, |b| {
            buffers.get(b.index()).map(Vec::as_slice)
        })
        .context("invalid _THICKNESS accessor")?;
        for (v, d) in vertices.iter_mut().zip(values) {
            ensure!(d.is_finite() && d >= 0., "invalid _THICKNESS depth");
            if family == Some(world::shading::Family::Skin) && d > 0. {
                v.normal[3] = art::visual::skin::encode(d);
            }
        }
    }
    // An authored bend weight for imported foliage, 0 (anchored root/trunk) to 1 (tip).
    if let Some(a) = p.get(&S::Extras("WIND_WEIGHT".into())) {
        ensure!(
            a.dimensions() == D::Scalar && a.data_type() == T::F32,
            "_WIND_WEIGHT holds one float per vertex"
        );
        let values = gl::accessor::Iter::<f32>::new(a, |b| {
            buffers.get(b.index()).map(Vec::as_slice)
        })
        .context("invalid _WIND_WEIGHT accessor")?;
        let use_attr = wind_compatible
            && !wind_disabled
            && wind_spec.is_none_or(|s| {
                matches!(
                    s.source,
                    maps::WindSource::Auto | maps::WindSource::Attribute
                )
            });
        let mut any_nonzero = false;
        for (v, w) in vertices.iter_mut().zip(values) {
            ensure!(
                w.is_finite() && (0.0..=1.0).contains(&w),
                "invalid _WIND_WEIGHT value (expected 0..1)"
            );
            if use_attr {
                v.normal[3] = art::visual::wind::encode_weight(w);
                any_nonzero |= v.normal[3] > 0;
            }
        }
        if use_attr {
            wind_authored = true;
            if material.wind.is_none() && any_nonzero {
                material.wind = Some(
                    wind_spec
                        .map(|s| s.config)
                        .unwrap_or_default(),
                );
            }
        }
    }
    if let Some(colors) = read.read_colors(0) {
        let color_channel = if wind_compatible && !wind_disabled {
            wind_spec.and_then(|s| match s.source {
                maps::WindSource::ColorRed => Some(0usize),
                maps::WindSource::ColorGreen => Some(1),
                maps::WindSource::ColorBlue => Some(2),
                maps::WindSource::ColorAlpha => Some(3),
                _ => None,
            })
        } else {
            None
        };
        for (v, c) in vertices.iter_mut().zip(colors.into_rgba_f32()) {
            ensure!(c.iter().all(|x| x.is_finite()), "invalid vertex color");
            if let Some(ch) = color_channel {
                v.normal[3] = art::visual::wind::encode_weight(c[ch]);
                wind_authored = true;
            }
            // Preserve glTF's linear vertex tint in the renderer's gamma-2 RGB packing.
            v.color = c.map(|x| (x.clamp(0., 1.) * 255.).round() as u8);
            for i in 0..3 {
                v.color[i] = (c[i].clamp(0., 1.).sqrt() * 255.).round() as u8;
            }
            // glTF draws an opaque surface without its alpha. A custom material
            // may keep a mask there, which `rgba` leaves alone.
            if !material.blend && material.cutoff == 0. && materials.settings["vertexColors"] != "rgba" {
                v.color[3] = 255
            }
        }
    }
    if let Some(i) = skin {
        let n = source.rig.skins[i].joints.len();
        let mut joint_sets = vec![];
        let mut weight_sets = vec![];
        for layer in 0..4 {
            match (read.read_joints(layer), read.read_weights(layer)) {
                (Some(j), Some(w)) => {
                    joint_sets.push(j.into_u16().collect::<Vec<_>>());
                    weight_sets.push(w.into_f32().collect::<Vec<_>>());
                }
                (None, None) => break,
                _ => bail!("unpaired JOINTS/WEIGHTS attributes"),
            }
        }
        ensure!(
            !joint_sets.is_empty()
                && joint_sets.iter().all(|j| j.len() == count)
                && weight_sets.iter().all(|w| w.len() == count),
            "missing joint data"
        );
        for (i, v) in vertices.iter_mut().enumerate() {
            weights(
                v,
                joint_sets
                    .iter()
                    .zip(&weight_sets)
                    .flat_map(|(j, w)| j[i].into_iter().zip(w[i])),
                n,
            )?;
        }
    }
    let mut targets = Vec::new();
    if let Some(width) = source.rig.morphs.get(&node).map(Vec::len) {
        source.check_morph_budget(width, count)?;
        ensure!(
            p.morph_targets().len() == width,
            "inconsistent morph target count"
        );
        for meta in p.morph_targets() {
            let attributes = [meta.positions(), meta.normals(), meta.tangents()];
            ensure!(
                attributes.iter().any(Option::is_some)
                    && attributes
                        .iter()
                        .flatten()
                        .all(|a| a.dimensions() == D::Vec3
                            && a.data_type() == T::F32
                            && a.count() == count),
                "invalid blend shape displacement layout"
            );
        }
        for (meta, (positions, normals, _)) in p.morph_targets().zip(read.read_morph_targets()) {
            let mut shape = vec![RawDelta::default(); count];
            if meta.positions().is_some() {
                let values = positions.context("missing blend shape positions")?;
                ensure!(values.len() == count, "incomplete blend shape positions");
                for (delta, x) in shape.iter_mut().zip(values) {
                    delta.position = Vec3::from_array(x);
                }
            }
            if meta.normals().is_some() {
                let values = normals.context("missing blend shape normals")?;
                ensure!(values.len() == count, "incomplete blend shape normals");
                for (delta, x) in shape.iter_mut().zip(values) {
                    delta.normal = Vec3::from_array(x);
                }
            } else if p.get(&S::Normals).is_none() {
                morph::generate_normals(&vertices, &indices, &mut shape);
            }
            if meta.tangents().is_some() {
                source
                    .warnings
                    .insert("Morph tangents are derived from deformed geometry and UVs.".into());
            }
            targets.push(shape);
        }
        ensure!(targets.len() == width, "missing blend shape data");
    }
    let piece_index = source.pieces.len();
    source.add(RawPiece {
        tress: None,
        vertices,
        targets,
        indices,
        node: Some(node),
        skin,
        material,
        material_name: raw_material_name,
    })?;
    if wind_authored {
        source.wind_authored.insert(piece_index);
    }
    Ok(())
}
impl Source {
    pub(super) fn read_gltf(&mut self, files: &Files, file: &str, settings: &Value) -> Result<()> {
        let (doc, buffers) = unpack(files, file)?;
        let selected =
            Source::select_clips(settings, doc.animations().map(|a| a.name().unwrap_or("")))?;
        let scene = if let Some(n) = settings["scene"].as_u64() {
            doc.scenes().nth(n as usize)
        } else {
            doc.default_scene().or_else(|| doc.scenes().next())
        }
        .context("missing glTF scene")?;
        let variants = variants::Variants::scene(&doc, scene.clone(), settings)?;
        if let Some(warning) = variants.warning() {
            self.warnings.insert(warning);
        }
        let mut mapping = BTreeMap::new();
        for node in scene.nodes() {
            nodes(&mut self.rig, node, None, &mut mapping, 0)?;
        }
        let mut materials = Materials {
            doc: &doc,
            files,
            file,
            settings,
            cache: BTreeMap::new(),
            budget: lightmap::Budget::default(),
            usage: map_usage(&doc, &buffers, &mapping, settings),
        };
        if let Ok(limit) = surfaces::texture_edge(settings) {
            self.read_ahead(&shared(&doc, &buffers, settings), limit);
        }
        let mut skins = BTreeMap::new();
        for n in doc.nodes() {
            let Some(&index) = mapping.get(&n.index()) else {
                continue;
            };
            let Some(mesh) = n.mesh() else { continue };
            if !include_node(settings, n.name().unwrap_or(""), n.index()) {
                continue;
            }
            let width = mesh
                .primitives()
                .next()
                .map_or(0, |p| p.morph_targets().len());
            ensure!(
                mesh.primitives().all(|p| p.morph_targets().len() == width),
                "inconsistent blend shape count within a mesh"
            );
            if width > 0 && settings["morphs"].as_bool() != Some(false) {
                self.check_morph_budget(width, 0)?;
                ensure!(
                    mesh.weights().is_none_or(|w| w.len() == width)
                        && n.weights().is_none_or(|w| w.len() == width),
                    "mismatched mesh or node morph defaults"
                );
                let weights = n.weights().or_else(|| mesh.weights());
                let extras = mesh
                    .extras()
                    .as_ref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
                    .unwrap_or_default();
                self.register_morphs(
                    index,
                    (0..width).map(|t| {
                        (
                            extras["targetNames"][t].as_str().unwrap_or_default(),
                            weights.map_or(0., |w| w[t]),
                        )
                    }),
                )?;
            } else if width > 0 {
                self.warnings
                    .insert("Morphs disabled by settings. Geometry uses the base shape.".into());
            }
            let binding = if let Some(s) = n.skin() {
                if let Some(&i) = skins.get(&s.index()) {
                    Some(i)
                } else {
                    let i = self.rig.skins.len();
                    skins.insert(s.index(), i);
                    self.rig.skins.push(skin(s, &buffers, &mapping)?);
                    Some(i)
                }
            } else {
                None
            };
            for p in mesh.primitives() {
                primitive(
                    p,
                    &buffers,
                    index,
                    binding,
                    mesh.index(),
                    &mut materials,
                    self,
                )?;
            }
        }
        for a in doc.animations() {
            if selected[a.index()] {
                read_clip(self, a, &buffers, &mapping)?;
            }
        }
        Ok(())
    }
}
