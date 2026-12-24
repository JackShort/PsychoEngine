use super::*;
use image::RgbaImage;
use std::collections::HashMap;
use ufbx as f;
#[path = "fbx_morph.rs"]
mod shapes;

fn allocation() -> f::AllocatorOpts {
    f::AllocatorOpts {
        memory_limit: 2usize.saturating_mul(1024 * 1024 * 1024),
        allocation_limit: 16_000_000,
        ..Default::default()
    }
}
fn vector(p: f::Vec3) -> Vec3 {
    Vec3::new(p.x as f32, p.y as f32, p.z as f32)
}
fn quat(q: f::Quat) -> Quat {
    Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32).normalize()
}
fn matrix(m: f::Matrix) -> Mat4 {
    Mat4::from_cols_array(&[
        m.m00 as f32,
        m.m10 as f32,
        m.m20 as f32,
        0.,
        m.m01 as f32,
        m.m11 as f32,
        m.m21 as f32,
        0.,
        m.m02 as f32,
        m.m12 as f32,
        m.m22 as f32,
        0.,
        m.m03 as f32,
        m.m13 as f32,
        m.m23 as f32,
        1.,
    ])
}
fn from_fbx(t: f::Transform) -> Local {
    Local {
        translation: vector(t.translation).to_array(),
        rotation: quat(t.rotation).to_array(),
        scale: vector(t.scale).to_array(),
    }
}
fn nodes(
    rig: &mut Rig,
    n: &f::Node,
    parent: Option<usize>,
    mapping: &mut BTreeMap<u32, usize>,
) -> Result<()> {
    let index = rig.nodes.len();
    ensure!(
        mapping.insert(n.element.typed_id, index).is_none(),
        "duplicate FBX node"
    );
    rig.nodes.push(Node {
        name: n.element.name.to_string(),
        parent,
        rest: from_fbx(n.local_transform),
        matrix: None,
    });
    for child in &n.children {
        nodes(rig, child, Some(index), mapping)?
    }
    Ok(())
}
pub(super) fn push_keys(
    source: &mut Source,
    clip: &mut Clip,
    node: usize,
    path: Path,
    keys: impl Iterator<Item = (f64, [f32; 4])>,
) -> Result<()> {
    let first = source.keys.len();
    for (time, value) in keys {
        let time = (time as f32).max(0.);
        ensure!(
            time.is_finite() && value.iter().all(|x| x.is_finite()),
            "nonfinite animation key"
        );
        if source.keys.len() > first && source.keys.last().unwrap().time == time {
            source.keys.pop();
        }
        ensure!(
            source.keys.len() < NATIVE_MAX_KEYS,
            "animation key budget exceeded"
        );
        source.keys.push(Key { time, value });
        clip.length = clip.length.max(time);
    }
    let n = source.keys.len() - first;
    if n > 0 {
        clip.channels.push(Channel {
            node,
            path,
            curve: Curve::Linear,
            first: first as u32,
            count: n as u32,
        });
    }
    Ok(())
}
fn animation(
    source: &mut Source,
    scene: &f::Scene,
    settings: &Value,
    mapping: &BTreeMap<u32, usize>,
) -> Result<()> {
    let rate = settings.int("fps", 30)?.clamp(1, 120);
    let selected = Source::select_clips(
        settings,
        scene.anim_stacks.iter().map(|s| s.element.name.as_ref()),
    )?;
    for (i, stack) in scene.anim_stacks.iter().enumerate() {
        if !selected[i] {
            continue;
        }
        let baked = f::bake_anim(
            scene,
            &stack.anim,
            f::BakeOpts {
                temp_allocator: allocation(),
                result_allocator: allocation(),
                trim_start_time: true,
                key_reduction_enabled: true,
                key_reduction_rotation: true,
                key_reduction_threshold: 0.00005,
                key_reduction_passes: 3,
                max_keyframe_segments: 4096,
                resample_rate: rate as f64,
                maximum_sample_rate: rate as f64,
                ..Default::default()
            },
        )
        .map_err(|e| anyhow::anyhow!("unable to bake FBX tracks: {e:?}"))?;
        let mut clip = Clip {
            name: source.clip_name(&stack.element.name),
            length: baked.playback_duration.max(0.) as f32,
            channels: vec![],
        };
        for n in &baked.nodes {
            let Some(&node) = mapping.get(&n.typed_id) else {
                continue;
            };
            push_keys(
                source,
                &mut clip,
                node,
                Path::Translation,
                n.translation_keys
                    .iter()
                    .map(|k| (k.time, vector(k.value).extend(0.).to_array())),
            )?;
            push_keys(
                source,
                &mut clip,
                node,
                Path::Rotation,
                n.rotation_keys
                    .iter()
                    .map(|k| (k.time, quat(k.value).to_array())),
            )?;
            push_keys(
                source,
                &mut clip,
                node,
                Path::Scale,
                n.scale_keys
                    .iter()
                    .map(|k| (k.time, vector(k.value).extend(0.).to_array())),
            )?;
        }
        shapes::animate(source, scene, stack, &baked, mapping, &mut clip, rate)?;
        if !clip.channels.is_empty() {
            source.rig.clips.push(clip);
        }
    }
    Ok(())
}
fn num(map: &f::MaterialMap, default: f32) -> f32 {
    if map.has_value {
        map.value_vec4.x as f32
    } else {
        default
    }
}
fn rgb(map: &f::MaterialMap, default: [f32; 3]) -> Vec3 {
    let v = map.value_vec4;
    if map.has_value {
        Vec3::new(v.x as f32, v.y as f32, v.z as f32)
    } else {
        Vec3::from_array(default)
    }
}
fn token(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}
/// If a DCC exporter stripped texture links, match named texture sets. Avoid
/// guessing between two equally plausible maps from different materials.
pub(super) fn fallback<'a>(
    files: &'a Files,
    name: &str,
    suffixes: &[&str],
    require_match: bool,
) -> Option<(&'a str, &'a [u8])> {
    let key = token(name);
    let mut candidates = vec![];
    for (path, bytes) in files {
        let file = FilePath::new(path);
        let Some(ext) = file.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !matches!(
            ext.to_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "tga" | "ktx2"
        ) {
            continue;
        }
        let mut stem = file.file_stem()?.to_str()?.to_lowercase();
        for post in [".1001", "_1001", "_8k", "_4k", "_2k", "_1k"] {
            stem = stem.trim_end_matches(post).to_string()
        }
        if let Some(suffix) = suffixes.iter().find(|s| stem.ends_with(**s)) {
            let id = token(stem.trim_end_matches(suffix));
            let rank = if id == key {
                5
            } else if !key.is_empty() && id.contains(&key) {
                4
            } else if !id.is_empty() && key.contains(&id) {
                3
            } else {
                0
            };
            candidates.push((rank, path.as_str(), bytes.as_slice()));
        }
    }
    candidates.sort_by_key(|x| std::cmp::Reverse(x.0));
    let &(n, p, b) = candidates.first()?;
    ((!require_match || n > 0) && (candidates.len() == 1 || n > candidates[1].0)).then_some((p, b))
}
/// Older FBX Lambert/Phong exporters connect an opacity image to
/// TransparentColor and roughness to ShininessExponent. The channel alone
/// cannot distinguish transparency from opacity (or gloss from roughness).
/// Require the *linked* image to identify the intended convention.
pub(super) fn role(path: &str, names: &[&str]) -> bool {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|v| names.contains(&v))
}
fn linked_as<'a>(
    primary: &'a f::MaterialMap,
    legacy: &[&'a f::MaterialMap],
    names: &[&str],
) -> &'a f::MaterialMap {
    if primary.texture.is_some() {
        return primary;
    }
    legacy
        .iter()
        .copied()
        .find(|m| {
            m.texture.as_ref().is_some_and(|t| {
                [&t.relative_filename, &t.filename, &t.absolute_filename]
                    .iter()
                    .any(|s| role(s, names))
            })
        })
        .unwrap_or(primary)
}
fn material(
    source: &mut Source,
    material: Option<&f::Material>,
    multiple: bool,
    files: &Files,
    file: &str,
    settings: &Value,
) -> Result<Finish> {
    let name = material
        .map(|m| m.element.name.to_string())
        .unwrap_or_else(|| "default".into());
    let p = material.map(|m| &m.pbr);
    let mut finish = Finish::default();
    if let Some(p) = p {
        finish.color = (rgb(&p.base_color, [0.8; 3]) * num(&p.base_factor, 1.))
            .clamp(Vec3::ZERO, Vec3::ONE)
            .extend(num(&p.opacity, 1.).clamp(0., 1.))
            .to_array();
        finish.roughness = num(&p.roughness, 0.65).clamp(0., 1.);
        finish.metallic = num(&p.metalness, 0.).clamp(0., 1.);
        finish.glow = (rgb(&p.emission_color, [0.; 3]) * num(&p.emission_factor, 1.))
            .clamp(Vec3::ZERO, Vec3::splat(128.))
            .to_array();
        finish.blend = finish.color[3] < 0.999;
    }
    let (mut maps, base) = maps::load(source, settings, &name, |source| {
        let mut get = |key: &str,
                       map: Option<&f::MaterialMap>,
                       suffixes: &[&str]|
         -> Result<Option<RgbaImage>> {
            if settings["maps"].get(key).is_some()
                || settings["materials"]
                    .get(&name)
                    .and_then(|v| v.get(key))
                    .is_some()
            {
                return Ok(None);
            }
            let link = map.and_then(|m| m.texture.as_deref());
            if let Some(tex) = link {
                if !tex.content.is_empty() {
                    return Ok(Some(source.decode(&tex.content)?));
                }
                for path in [
                    &tex.relative_filename,
                    &tex.filename,
                    &tex.absolute_filename,
                ] {
                    if !path.is_empty() {
                        if let Some(bytes) = lookup(files, file, path) {
                            return Ok(Some(source.decode(bytes)?));
                        }
                    }
                }
            }
            // A lone mask from a different material must not cut holes in
            // every untextured material in the archive.
            if let Some((_, bytes)) = fallback(files, &name, suffixes, key == "alpha" && multiple) {
                return Ok(Some(source.decode(bytes)?));
            }
            if link.is_some() {
                source.warnings.insert(format!(
                    "{name} has an unresolved {key} map. Supply settings.materials.{name}.{key}."
                ));
            }
            Ok(None)
        };
        let mut maps = maps::Textures::default();
        maps.data.color = get(
            "color",
            p.map(|m| &m.base_color),
            &[
                "_b",
                "_bc",
                "_d",
                "diffuse",
                "albedo",
                "basecolor",
                "base_color",
                "_color",
                "_col",
            ],
        )?;
        maps.data.orm = get(
            "orm",
            None,
            &[
                "_orm",
                "_arm",
                "_occlusionroughnessmetallic",
                "_occlusion_roughness_metallic",
            ],
        )?;
        maps.data.normal = get(
            "normal",
            p.map(|m| &m.normal_map),
            &[
                "_n",
                "_nor",
                "_norm",
                "normal",
                "normalgl",
                "normaldx",
                "normal_map",
            ],
        )?;
        maps.data.roughness = get(
            "roughness",
            material.map(|m| {
                linked_as(
                    &m.pbr.roughness,
                    &[&m.fbx.specular_exponent],
                    &["roughness", "rough"],
                )
            }),
            &["_r", "_rough", "roughness"],
        )?;
        maps.data.metallic = get(
            "metallic",
            p.map(|m| &m.metalness),
            &["_m", "metalness", "metallic", "_metal"],
        )?;
        maps.data.ao = get(
            "occlusion",
            p.map(|m| &m.ambient_occlusion),
            &["_ao", "occlusion"],
        )?;
        maps.data.alpha = get(
            "alpha",
            material.map(|m| {
                linked_as(
                    &m.pbr.opacity,
                    &[&m.fbx.transparency_color, &m.fbx.transparency_factor],
                    &["opacity", "alpha", "cutout", "mask"],
                )
            }),
            &["_opacity", "_alpha", "_mask"],
        )?;
        maps.emissive = get(
            "emissive",
            p.map(|m| &m.emission_color),
            &["_e", "_emission", "_emissive", "_glow"],
        )?;
        maps.override_maps(source, files, file, settings, &name)?;
        Ok(maps)
    })?;
    if let Some(image) = &base.as_ref().unwrap_or(&maps).data.color {
        finish.color[..3].fill(1.);
        maps.alpha =
            maps.alpha || (image.pixels().any(|c| c[3] < 64) && image.pixels().any(|c| c[3] > 192))
    }
    if maps.data.orm.is_some() || maps.data.roughness.is_some() {
        finish.roughness = 1.;
    }
    if maps.data.orm.is_some() || maps.data.metallic.is_some() {
        finish.metallic = 1.;
    }
    if maps.emissive.is_some() && Vec3::from_array(finish.glow).max_element() < 0.001 {
        finish.glow = [1.; 3];
    }
    if maps.data.color.is_none() {
        source
            .warnings
            .insert(format!("{name} uses solid base color"));
    }
    maps.cook(source, finish, settings, &name, base)
}
fn skin(
    rig: &mut Rig,
    deformer: &f::SkinDeformer,
    mapping: &BTreeMap<u32, usize>,
) -> Result<usize> {
    let mut skin = Skin {
        joints: vec![],
        inverse: vec![],
    };
    for cluster in &deformer.clusters {
        let j = cluster
            .bone_node
            .as_deref()
            .context("missing bone")?
            .element
            .typed_id;
        skin.joints
            .push(*mapping.get(&j).context("missing FBX joint")?);
        skin.inverse
            .push(matrix(cluster.geometry_to_bone).to_cols_array());
    }
    ensure!(
        !skin.joints.is_empty() && skin.joints.len() <= MAX_NODES,
        "invalid FBX skin"
    );
    let index = rig.skins.len();
    rig.skins.push(skin);
    Ok(index)
}
fn mesh(
    source: &mut Source,
    node: &f::Node,
    mesh: &f::Mesh,
    index: usize,
    skin: Option<usize>,
    materials: &[(Finish, Option<String>)],
) -> Result<()> {
    ensure!(
        mesh.max_face_triangles <= 16_384
            && mesh.num_triangles <= MAX_TRIANGLES - source.triangles
            && mesh.vertex_normal.exists,
        "invalid FBX topology"
    );
    let xf = if skin.is_some() {
        Mat4::IDENTITY
    } else {
        matrix(node.geometry_to_node)
    };
    ensure!(
        xf.is_finite() && xf.determinant().abs() > 1e-20,
        "degenerate FBX geometry transform"
    );
    let normal = xf.inverse().transpose();
    let mut triangles = vec![0; mesh.max_face_triangles * 3];
    let mut groups: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for (face_i, face) in mesh.faces.iter().enumerate() {
        if face.num_indices < 3 {
            continue;
        }
        let slot = mesh.face_material.get(face_i).copied().unwrap_or(0) as usize;
        let list = groups.entry(slot).or_default();
        if face.num_indices == 3 {
            list.extend([face.index_begin, face.index_begin + 1, face.index_begin + 2]);
        } else {
            let count = mesh.triangulate_face(&mut triangles, *face) as usize;
            list.extend_from_slice(&triangles[..count * 3]);
        }
    }
    for (slot, corners) in groups {
        let (material, material_name) = materials
            .get(slot)
            .or_else(|| materials.first())
            .context("missing FBX material")?;
        let material = material.clone();
        let mut remap = HashMap::new();
        let mut vertices = vec![];
        let mut origins = Vec::new();
        let width = source.rig.morphs.get(&index).map_or(0, Vec::len);
        let mut indices = Vec::with_capacity(corners.len());
        for corner in corners {
            let i = corner as usize;
            let vertex = mesh.vertex_indices[i];
            let key = (
                vertex,
                mesh.vertex_normal.indices[i],
                if mesh.vertex_uv.exists {
                    mesh.vertex_uv.indices[i]
                } else {
                    0
                },
                if mesh.vertex_color.exists {
                    mesh.vertex_color.indices[i]
                } else {
                    0
                },
            );
            if let Some(&k) = remap.get(&key) {
                indices.push(k);
                continue;
            }
            let p = xf.transform_point3(vector(mesh.vertex_position[i]));
            let n = normal.transform_vector3(vector(mesh.vertex_normal[i]));
            let uv = if mesh.vertex_uv.exists {
                let v = mesh.vertex_uv[i];
                Vec2::new(v.x as f32, 1. - v.y as f32)
            } else {
                Vec2::ZERO
            };
            let mut v = ModelVertex::new(p, n, uv);
            if mesh.vertex_color.exists {
                let c = mesh.vertex_color[i];
                v.color = [c.x, c.y, c.z, c.w].map(|x| (x.clamp(0., 1.) * 255.).round() as u8);
            }
            if let Some(k) = skin {
                let d = &mesh.skin_deformers[0];
                let w = d
                    .vertices
                    .get(vertex as usize)
                    .context("invalid FBX skin vertex")?;
                let first = w.weight_begin as usize;
                let list = d
                    .weights
                    .get(first..first + w.num_weights as usize)
                    .context("invalid FBX influence range")?;
                weights(
                    &mut v,
                    list.iter()
                        .map(|w| (w.cluster_index as u16, w.weight as f32)),
                    source.rig.skins[k].joints.len(),
                )?;
            }
            let k = vertices.len() as u32;
            remap.insert(key, k);
            indices.push(k);
            vertices.push(v);
            if width > 0 {
                origins.push(i);
            }
        }
        source.check_morph_budget(width, vertices.len())?;
        let targets = if width > 0 {
            shapes::displacements(mesh, &origins, &vertices, &indices, xf, source.morph_keep.as_ref())?
        } else {
            vec![]
        };
        source.add(RawPiece {
            tress: None,
            vertices,
            targets,
            indices,
            node: Some(index),
            skin,
            material,
            material_name: material_name.clone(),
        })?;
    }
    Ok(())
}
impl Source {
    pub(super) fn read_fbx(&mut self, files: &Files, file: &str, settings: &Value) -> Result<()> {
        let opts = f::LoadOpts {
            target_axes: f::axes_right_handed_y_up(),
            target_unit_meters: 1.,
            ignore_embedded: false,
            load_external_files: false,
            ignore_missing_external_files: true,
            generate_missing_normals: true,
            normalize_normals: true,
            clean_skin_weights: true,
            use_blender_pbr_material: true,
            inherit_mode_handling: f::InheritModeHandling::HelperNodes,
            node_depth_limit: 512,
            temp_allocator: allocation(),
            result_allocator: allocation(),
            file_format: f::FileFormat::Fbx,
            ..Default::default()
        };
        let scene = f::load_memory(&files[file], opts)
            .map_err(|e| anyhow::anyhow!("FBX load failed {e:?}"))?;
        ensure!(
            scene.nodes.len() <= MAX_NODES
                && scene.meshes.len() <= MAX_NODES
                && scene.anim_stacks.len() <= MAX_CLIPS,
            "FBX exceeds node or animation budget"
        );
        let mut mapping = BTreeMap::new();
        nodes(&mut self.rig, &scene.root_node, None, &mut mapping)?;
        let mut mats: BTreeMap<_, Finish> = BTreeMap::new();
        let mut skins = BTreeMap::new();
        for node in &scene.nodes {
            let Some(geometry) = node.mesh.as_deref() else {
                continue;
            };
            let id = node.element.typed_id;
            if !include_node(settings, &node.element.name, id as usize) {
                continue;
            }
            let index = *mapping.get(&id).context("disconnected FBX mesh")?;
            let mut materials = vec![];
            for i in 0..node.materials.len().max(1) {
                let mat = node.materials.get(i).map(|m| &**m);
                let key = mat.map(|m| m.element.typed_id);
                let mat_name = mat
                    .map(|m| m.element.name.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(m) = mats.get(&key) {
                    materials.push((m.clone(), mat_name));
                    continue;
                }
                let finish = material(self, mat, scene.materials.len() > 1, files, file, settings)?;
                mats.insert(key, finish.clone());
                materials.push((finish, mat_name));
            }
            let slot = if let Some(d) = geometry.skin_deformers.first() {
                let id = d.element.typed_id;
                if let Some(&i) = skins.get(&id) {
                    Some(i)
                } else {
                    let i = skin(&mut self.rig, d, &mapping)?;
                    skins.insert(id, i);
                    Some(i)
                }
            } else {
                None
            };
            shapes::register(self, geometry, index, settings)?;
            mesh(self, node, geometry, index, slot, &materials)?;
        }
        animation(self, &scene, settings, &mapping)?;
        Ok(())
    }
}
#[cfg(test)]
mod legacy_links {
    use super::*;
    #[test]
    fn exporter_postfixes_do_not_obscure_role_or_reassign_a_mask() {
        let names = ["opacity", "alpha"];
        assert!(role(r"..\tex\Material_Opacity_28.png", &names));
        assert!(role("maps/Leaves.ALPHA.1001.tga", &names));
        assert!(!role("opacity/Material_Base_color_71.png", &names));
        let files = Files::from([("maps/Beech_Leaves_opacity.png".into(), vec![1])]);
        assert!(fallback(&files, "_Beech_Leaves_", &["_opacity"], true).is_some());
        assert!(fallback(&files, "_Beech_Trunk_", &["_opacity"], true).is_none());
        assert!(fallback(&files, "Material", &["_opacity"], false).is_some());
    }
}
