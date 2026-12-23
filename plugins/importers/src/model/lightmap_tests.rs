//! Synthetic Blender-style glTF. The surface repeats twice and the lightmap
//! mirrors X, so sampling every map with either original UV set would fail.
use super::*;

fn split(left: [u8; 4], right: [u8; 4]) -> Value {
    let mut png = vec![];
    let row = [left.repeat(4), right.repeat(4)].concat();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&row.repeat(8), 8, 8, image::ExtendedColorType::Rgba8)
        .unwrap();
    json!({"uri":format!("data:image/png;base64,{}", STANDARD.encode(png))})
}

fn panel() -> (Value, Vec<u8>) {
    let (mut doc, mut data) = animated_panel(true);
    let offset = data.len().next_multiple_of(4);
    data.resize(offset, 0);
    let uv1 = [[1f32, 1.], [0., 1.], [1., 0.], [0., 0.]];
    data.extend_from_slice(bytemuck::cast_slice(&uv1));
    doc["buffers"][0]["byteLength"] = json!(data.len());
    let views = doc["bufferViews"].as_array_mut().unwrap();
    let view = views.len();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":32}));
    let attrs = doc["accessors"].as_array_mut().unwrap();
    let uv = attrs.len();
    attrs.push(json!({"bufferView":view,"componentType":5126,"count":4,"type":"VEC2"}));
    doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_1"] = json!(uv);
    doc["images"][0] = split([215, 20, 20, 189], [20, 215, 20, 173]);
    doc["images"][1] = split([192, 128, 238, 255], [192, 128, 238, 255]);
    doc["images"][2] = split([255, 90, 43, 255], [0, 90, 43, 255]);
    doc["images"][3] = split([224, 32, 32, 255], [32, 32, 224, 255]);
    doc["materials"][0]["emissiveTexture"]["texCoord"] = json!(1);
    doc["materials"][0]["occlusionTexture"]["texCoord"] = json!(1);
    (doc, data)
}

#[test]
fn mirrored_atlas_preserves_repeated_color_lighting_and_tangent_response() {
    let bytes = glb(panel());
    let package = convert("panel.glb", &bytes, &json!({"lightmap":true})).unwrap();
    let baked = &package.report["lightmaps"][0];
    assert_eq!(baked["material"], "alloy");
    assert_eq!(baked["emissive"], true);
    assert_eq!(baked["occlusion"], true);
    assert_eq!(baked["texCoord"], 1);
    assert!(
        !package.report["warnings"]
            .to_string()
            .contains("multiple UV sets")
    );
    let model = &package.imported.model;
    assert_eq!(model.rig.joint_count(), 2);
    let fine = if model.detail.is_some() {
        &package.imported.detail
    } else {
        &package.imported.stream
    };
    for v in &fine.vertices {
        assert_eq!(v.uv, [1. - v.pos[0], 1. - v.pos[1]]);
        assert_eq!(v.weights, [191, 64, 0, 0]);
    }
    let finish = &model.pieces[0].material;
    assert_eq!(finish.glow, [0.3, 0.6, 1.2]);
    let tiles = |slot: Option<u32>| {
        material::parse(&package.maps[slot.unwrap() as usize])
            .unwrap()
            .into_iter()
            .map(|t| t.decode().unwrap())
            .collect::<Vec<_>>()
    };
    for (base, light) in tiles(finish.texture)
        .into_iter()
        .zip(tiles(finish.emissive_map))
    {
        let n = base.edge as usize;
        let at = |x| (n * n / 2 + x) * 4;
        let left = at(n / 4);
        let middle = at(n / 2);
        let right = at(3 * n / 4);
        assert!(base.color[left + 1] > 190 && base.color[middle] > 100);
        assert!(base.color[right + 1] > 110 && base.color[right + 1] < 155);
        assert_eq!(base.color[left + 3], 173);
        assert_eq!(base.color[middle + 3], 189);
        assert!(base.response[left].abs_diff(64) < 6);
        assert!(base.response[left + 2].abs_diff(90) < 6);
        assert_eq!(base.response[left + 3], 43);
        assert!(light.color[left] > 200 && light.color[right + 2] > 200);
        assert_eq!(light.flags, material::MODEL | material::LIGHTMAP);
    }
    let legacy = convert("panel.glb", &bytes, &json!({})).unwrap();
    assert!(legacy.report.get("lightmaps").is_none());
    assert!(
        legacy.report["warnings"]
            .to_string()
            .contains("multiple UV sets")
    );
}

#[test]
fn embedded_gltf_named_occlusion_only_and_cache_by_primitive() {
    let (mut doc, data) = panel();
    doc["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(data)
    ));
    doc["materials"][0]["emissiveTexture"]["texCoord"] = json!(0);
    let mut second = doc["meshes"][0]["primitives"][0].clone();
    second["attributes"]["TEXCOORD_1"] = second["attributes"]["TEXCOORD_0"].clone();
    doc["meshes"][0]["primitives"]
        .as_array_mut()
        .unwrap()
        .push(second);
    let settings = json!({"materials":{"alloy":{"lightmap":true}}});
    let package = convert("panel.gltf", &serde_json::to_vec(&doc).unwrap(), &settings).unwrap();
    let bakes = package.report["lightmaps"].as_array().unwrap();
    assert_eq!(bakes.len(), 2);
    assert_eq!(bakes[0]["emissive"], false);
    assert_eq!(bakes[0]["occlusion"], true);
    let p = &package.imported.model.pieces;
    assert_ne!(p[0].material.texture, p[1].material.texture);
    assert_ne!(p[0].material.emissive_map, p[1].material.emissive_map);
    let emissive_tiles = material::parse(&package.maps[p[0].material.emissive_map.unwrap() as usize]).unwrap();
    assert_eq!(emissive_tiles[0].flags, material::MODEL);
}

#[test]
fn invalid_requested_atlases_fail_instead_of_using_the_primary_uvs() {
    let reject = |input, settings, why: &str| {
        let err = convert("panel.glb", &glb(input), &settings)
            .err()
            .expect("rejection");
        assert!(err.to_string().contains(why), "{err:#}");
    };
    let on = json!({"lightmap":true});
    reject(animated_panel(true), on.clone(), "requires an emissive");
    reject(panel(), json!({"lightmap":1}), "boolean");
    reject(
        panel(),
        json!({"materials":{"other":{"lightmap":true}}}),
        "missing lightmap on other",
    );
    for (attribute, why) in [
        ("TEXCOORD_0", "missing TEXCOORD_0"),
        ("TEXCOORD_1", "missing TEXCOORD_1"),
    ] {
        let (mut doc, data) = panel();
        doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove(attribute);
        reject((doc, data), on.clone(), why);
    }
    for (last, why) in [
        ([1f32, 1.], "overlapping"),
        ([1., 0.], "degenerate"),
        ([1.1, 1.], "within"),
        ([f32::NAN, 0.], "within"),
    ] {
        let (doc, mut data) = panel();
        let i = data.len() - 8;
        data[i..].copy_from_slice(bytemuck::cast_slice(&last));
        reject((doc, data), on.clone(), why);
    }
}

#[test]
fn asset_import_persists_uv1_and_stages_high_resolution_materials() {
    let base = std::env::temp_dir().join(format!(
        "engine-lightmap-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&base).unwrap();
    let _workspace = Workspace(base.clone());
    crate::register_host();
    fs::create_dir(base.join("assets")).unwrap();
    let (mut doc, data) = panel();
    doc["materials"][0]["occlusionTexture"]["texCoord"] = json!(0);
    fs::write(base.join("assets/panel.glb"), glb((doc, data))).unwrap();
    let mut project = project::template("blank").unwrap();
    let result = assets::import(&base, &mut project, &json!({
        "id":"panel","path":"assets/panel.glb","author":"Test","license":"Test fixture","distribute":true,
        "settings":{"visual":true,"lightmap":true,"textureEdge":1024}
    })).unwrap();
    let asset = &project.assets["panel"];
    assert_eq!(result["asset"]["format"], "model");
    let lighting = &asset.settings["report"]["lightmaps"][0];
    assert_eq!(lighting["emissive"], true);
    assert_eq!(lighting["occlusion"], false);
    let package = Package::read(&assets::bytes(&base, asset).unwrap()).unwrap();
    let finish = &package.imported.model.pieces[0].material;
    let tiles = material::parse(&package.maps[finish.texture.unwrap() as usize]).unwrap();
    assert_eq!(material::detail::stack(&tiles).unwrap(), Some(1024));
    for v in &package.imported.stream.vertices {
        assert_eq!(v.uv, [1. - v.pos[0], 1. - v.pos[1]]);
    }
}
