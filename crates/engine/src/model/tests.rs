//! Synthetic assets exercise the same path as a local or licensed archive.
//! No platform downloads or third-party fixture files are used by these tests.
use super::*;
use crate::{assets, project};
use art::material;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::ImageEncoder;
use std::{
    fs,
    io::{Cursor, Write},
    path::PathBuf,
};

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&color.repeat(4), 2, 2, image::ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}

#[test]
fn embedded_tga_and_alpha_weighted_albedo_have_stable_proxy_values() {
    // Two BGRA texels, with the second fully transparent.
    let bytes = [
        0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 32, 40, 30, 20, 10, 255, 90, 160, 230, 0,
    ];
    let image = maps::decode(&bytes).unwrap();
    assert_eq!(image.dimensions(), (2, 1));
    assert_eq!(
        maps::average(image.as_raw(), true),
        [10., 20., 30.].map(|x| x * x / 65025.)
    );
    assert!(maps::average(image.as_raw(), false)[0] > 0.4);
    assert!(maps::decode(&bytes[..20]).is_err());
}

#[path = "morph_tests.rs"]
mod shapes;
#[path = "lightmap_tests.rs"]
mod lightmaps;
#[path = "detail_tests.rs"]
mod texture_detail;
#[path = "obj_tests.rs"]
mod obj;
#[path = "gltf_expand_tests.rs"]
mod compressed;
#[path = "ktx_tests.rs"]
mod ktx2;
#[path = "usd_tests.rs"]
mod usd;

#[derive(Default)]
struct Document {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}
impl Document {
    fn bytes(&mut self, raw: &[u8]) -> usize {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        let slot = self.views.len();
        self.views
            .push(json!({"buffer":0,"byteOffset":self.data.len(),"byteLength":raw.len()}));
        self.data.extend(raw);
        slot
    }
    fn add<T: bytemuck::Pod>(&mut self, kind: &str, component: u32, src: &[T]) -> usize {
        let view = self.bytes(bytemuck::cast_slice(src));
        let slot = self.accessors.len();
        self.accessors.push(
            json!({"bufferView":view,"componentType":component,"count":src.len(),"type":kind}),
        );
        slot
    }
}
fn animated_panel(textured: bool) -> (Value, Vec<u8>) {
    let mut f = Document::default();
    let pos = f.add(
        "VEC3",
        5126,
        &[[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
    );
    f.accessors[pos]["min"] = json!([0, 0, 0]);
    f.accessors[pos]["max"] = json!([1, 1, 0]);
    let uv = f.add("VEC2", 5126, &[[0f32, 1.], [1., 1.], [0., 0.], [1., 0.]]);
    let color = f.add("VEC4", 5126, &[[0.25f32, 1., 1., 1.]; 4]);
    let indices = f.add("SCALAR", 5123, &[0u16, 1, 2, 3]);
    let joints = f.add("VEC4", 5121, &[[0u8, 1, 0, 0]; 4]);
    let weights = f.add("VEC4", 5126, &[[0.75f32, 0.25, 0., 0.]; 4]);
    let bind = f.add(
        "MAT4",
        5126,
        &[
            Mat4::IDENTITY.to_cols_array(),
            Mat4::from_translation(Vec3::NEG_Y).to_cols_array(),
        ],
    );
    let time = f.add("SCALAR", 5126, &[0f32, 1.]);
    f.accessors[time]["min"] = json!([0]);
    f.accessors[time]["max"] = json!([1]);
    let samples = f.add("VEC3", 5126, &[[0f32, 1., 0.], [0., 3., 0.]]);
    let mut document = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"name":"panel","skin":0},{"name":"root","children":[2]},{"name":"hatch","translation":[0,1,0]}],
        "skins":[{"joints":[1,2],"inverseBindMatrices":bind}],
        "animations":[{"name":"hover","samplers":[{"input":time,"output":samples,"interpolation":"LINEAR"}],"channels":[{"sampler":0,"target":{"node":2,"path":"translation"}}]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"TEXCOORD_0":uv,"COLOR_0":color,"JOINTS_0":joints,"WEIGHTS_0":weights},"mode":5,"indices":indices}]}]
    });
    if textured {
        let images = [
            [100, 200, 65, 173],
            [128, 128, 255, 255],
            [120, 90, 43, 255],
            [20, 50, 80, 255],
        ]
        .map(|c| json!({"bufferView":f.bytes(&png(c)),"mimeType":"image/png"}));
        document["images"] = json!(images);
        document["textures"] = json!([{"source":0},{"source":1},{"source":2},{"source":3}]);
        document["extensionsUsed"] =
            json!(["KHR_texture_transform", "KHR_materials_emissive_strength"]);
        document["materials"] = json!([{
            "name":"alloy","alphaMode":"MASK","alphaCutoff":0.43,
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.25],"scale":[2,2]}}},
                "metallicRoughnessTexture":{"index":2},"metallicFactor":0.9,"roughnessFactor":0.8},
            "normalTexture":{"index":1},"occlusionTexture":{"index":2},
            "emissiveTexture":{"index":3},"emissiveFactor":[0.1,0.2,0.4],"extensions":{"KHR_materials_emissive_strength":{"emissiveStrength":3}}
        }]);
        document["meshes"][0]["primitives"][0]["material"] = json!(0);
    }
    document["buffers"] = json!([{"byteLength":f.data.len()}]);
    document["bufferViews"] = json!(f.views);
    document["accessors"] = json!(f.accessors);
    (document, f.data)
}
fn glb((doc, mut bytes): (Value, Vec<u8>)) -> Vec<u8> {
    let mut json = serde_json::to_vec(&doc).unwrap();
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    let size = (28 + json.len() + bytes.len()) as u32;
    let mut out = vec![];
    out.extend_from_slice(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(json);
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bytes);
    out
}

#[test]
fn animated_glb_materials_inverse_bind_and_packets() {
    let bytes = glb(animated_panel(true));
    let package = convert(
        "panel.glb",
        &bytes,
        &json!({"fitHeight":4.,"pivot":"floor","coarseTriangles":1}),
    )
    .unwrap();
    let model = &package.imported.model;
    let stream = &package.imported.stream;
    assert_eq!(package.report["inputTriangles"], 2);
    assert_eq!(package.report["textureLayers"], 2);
    assert_eq!(package.report["size"], json!([4., 4., 0.]));
    assert_eq!(package.report["min"], json!([-2., 0., 0.]));
    assert_eq!(model.rig.joint_count(), 2);
    assert_eq!(model.rig.clips[0].name, "hover");
    let mut pose = Pose::default();
    model
        .rig
        .sample(&stream.keys, Some(0), 0.5, false, &mut pose);
    assert!(
        pose.joints[1]
            .transform_point3(Vec3::ZERO)
            .abs_diff_eq(Vec3::Y, 1e-5)
    );
    let fine = if model.detail.is_some() {
        &package.imported.detail
    } else {
        stream
    };
    assert_eq!(fine.indices.len(), 6);
    for v in &fine.vertices {
        assert_eq!(v.normal, [0, 0, 127, 0]);
        assert_eq!(v.weights, [191, 64, 0, 0]);
        assert_eq!(v.color, [128, 255, 255, 255]);
        assert!(v.uv.iter().all(|x| [0.25, 2.25].contains(x)));
    }
    let m = model.pieces[0].material;
    assert_eq!(m.cutoff, 0.43);
    assert_eq!(m.texture, Some(0));
    assert_eq!(m.emissive_map, Some(1));
    assert_eq!(
        m.emissive_average,
        Some([20., 50., 80.].map(|x| x * x / 65025.))
    );
    assert_eq!(m.glow, [0.3, 0.6, 1.2]);
    let maps = material::parse(&package.maps[0]).unwrap();
    assert_eq!(maps.len(), 3);
    let tile = maps[0].decode().unwrap();
    assert_eq!(tile.flags, material::MODEL | material::ALPHA);
    assert_eq!(tile.color[3], 173);
    assert_eq!(tile.response[3], 43);
    assert!(tile.response[2].abs_diff(90) < 5);
    let mut encoded = package.encode().unwrap();
    let decoded = Package::read(&encoded).unwrap();
    assert_eq!(decoded.encode().unwrap(), encoded);
    assert!(Package::read(&encoded[..encoded.len() - 1]).is_err());
    encoded.push(0);
    assert!(Package::read(&encoded).is_err());
    // Existing model packs carry the emissive layer without its mean.
    let mut older = decoded;
    older.imported.model.pieces[0].material.emissive_average = None;
    let restored = Package::read(&older.encode().unwrap()).unwrap();
    let average = restored.imported.model.pieces[0]
        .material
        .emissive_average
        .unwrap();
    assert!(
        Vec3::from_array(average).abs_diff_eq(Vec3::from_array(m.emissive_average.unwrap()), 0.01)
    );
}

#[test]
fn direct_import_preparation_is_identical_to_inspected_stream() {
    let bytes = glb(animated_panel(true));
    let package = convert(
        "panel.glb",
        &bytes,
        &json!({
            "uv":{"mode":"atlas","padding":4,"bake":true},"topology":"repair","measure":true
        }),
    )
    .unwrap();
    let prep = &package.report["preparation"];
    assert_eq!(prep["variants"]["fine"]["deformation"]["available"], true);
    assert_eq!(prep["variants"]["fine"]["bind"]["silhouetteError"], 0.);
    assert_eq!(package.report["textureLayers"], 2);
    let loaded = Package::read(&package.encode().unwrap()).unwrap();
    let p = &loaded.imported.model.pieces[0];
    assert_eq!(p.skin, Some(0));
    assert_eq!(p.material.emissive_map, Some(1));
    assert_eq!(
        p.material.emissive_average,
        Some([20., 50., 80.].map(|x| x * x / 65025.))
    );
    for raw in &loaded.maps {
        let tiles = material::parse(raw).unwrap();
        assert_eq!(
            tiles.iter().map(|l| l.edge).collect::<Vec<_>>(),
            material::EDGES
        );
    }
}

#[test]
fn archive_paths_are_local_and_clip_selection_is_checked() {
    let (mut doc, data) = animated_panel(false);
    doc["buffers"][0]["uri"] = json!("../shared/panel%20one.bin");
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    zip.start_file("model/panel.gltf", config).unwrap();
    zip.write_all(&serde_json::to_vec(&doc).unwrap()).unwrap();
    zip.start_file("shared/panel one.bin", config).unwrap();
    zip.write_all(&data).unwrap();
    let archive = zip.finish().unwrap().into_inner();
    let model = convert("fixture.zip", &archive, &json!({"clips":[0]})).unwrap();
    assert_eq!(model.imported.model.rig.clips.len(), 1);
    assert!(convert("fixture.zip", &archive, &json!({"clips":["unknown"]})).is_err());
    assert!(convert("fixture.zip", &archive, &json!({"nodes":["not-found"]})).is_err());
    assert!(
        convert(
            "fixture.zip",
            &archive,
            &json!({"fitHeight":1,"fitWidth":2})
        )
        .is_err()
    );
    assert!(convert("fixture.zip", &archive, &json!({"fitDepth":1})).is_err());
    let model = convert("fixture.zip", &archive, &json!({"clips":[]})).unwrap();
    assert!(model.imported.model.rig.clips.is_empty());
    assert!(model.imported.stream.keys.is_empty());
    doc["buffers"][0]["uri"] = json!("https://invalid.example/panel.bin");
    assert!(
        convert(
            "panel.gltf",
            &serde_json::to_vec(&doc).unwrap(),
            &Value::Null
        )
        .is_err()
    );
    doc["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(&data)
    ));
    assert!(
        convert(
            "panel.gltf",
            &serde_json::to_vec(&doc).unwrap(),
            &Value::Null
        )
        .is_ok()
    );
    doc["accessors"][0]["count"] = json!(999999);
    assert!(
        convert(
            "panel.gltf",
            &serde_json::to_vec(&doc).unwrap(),
            &Value::Null
        )
        .is_err()
    );
}

/// The inline mesh reader parses a plain GLB itself, so it checks first too.
#[test]
fn inline_mesh_reader_refuses_documents_the_validating_reader_would_panic_on() {
    let (mut doc, data) = animated_panel(false);
    doc.as_object_mut().unwrap().remove("accessors");
    let found = format!("{:#}", crate::model::parse(&glb((doc, data)), &json!({})).err().unwrap());
    assert!(found.contains("names POSITION accessor 0, which is missing"), "{found}");
}

#[test]
fn rigid_batching_keeps_mirrored_winding_normals_and_source_dimensions() {
    let (mut doc, data) = animated_panel(false);
    doc["nodes"] = json!([{"name":"wall","mesh":0},{"name":"other","mesh":0,"scale":[-1,2,1],"translation":[4,0,0]}]);
    let root = doc.as_object_mut().unwrap();
    root.remove("skins");
    root.remove("animations");
    let attrs = doc["meshes"][0]["primitives"][0]["attributes"]
        .as_object_mut()
        .unwrap();
    attrs.remove("JOINTS_0");
    attrs.remove("WEIGHTS_0");
    let bytes = glb((doc, data));
    let full = convert("pair.glb", &bytes, &json!({"mergeStatic":false})).unwrap();
    assert_eq!(full.imported.model.pieces.len(), 2);
    let merged = convert("pair.glb", &bytes, &Value::Null).unwrap();
    assert_eq!(merged.report["size"], json!([4., 2., 0.]));
    assert_eq!(merged.imported.model.pieces.len(), 1);
    assert!(merged.imported.model.rig.is_empty());
    let g = &merged.imported.stream;
    for tri in g.indices.chunks_exact(3) {
        let [a, b, c] =
            [tri[0], tri[1], tri[2]].map(|k| Vec3::from_array(g.vertices[k as usize].pos));
        assert!((b - a).cross(c - a).z > 0.);
        assert_eq!(g.vertices[tri[0] as usize].normal, [0, 0, 127, 0]);
    }
}

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn public_asset_import_compiles_and_deduplicates_model_maps() {
    let base = std::env::temp_dir().join(format!(
        "engine-model-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&base).unwrap();
    let _workspace = Workspace(base.clone());
    fs::create_dir(base.join("assets")).unwrap();
    let bytes = glb(animated_panel(true));
    fs::write(base.join("assets/test.glb"), &bytes).unwrap();
    let mut p = project::template("blank").unwrap();
    p.game.play = Some(world::Play::default());
    p.scripts.insert(
        "game".into(),
        "function step(f){return {}} return {step}".into(),
    );
    let r=assets::import(&base,&mut p,&json!({"id":"a","path":"assets/test.glb","author":"Test","license":"Test fixture","distribute":true,"settings":{"visual":true,"markers":{"hover":[{"name":"up","time":0.25}]}}})).unwrap();
    assert_eq!(r["asset"]["format"], "model");
    assert_eq!(
        r["asset"]["settings"]["sourceDigest"],
        world::digest(&bytes)
    );
    p.assets.insert("b".into(), p.assets["a"].clone());
    for id in ["a", "b"] {
        p.scene.entities.push(serde_json::from_value(json!({"id":format!("unit-{id}"),"name":"Unit","components":{"Driver":{},"Visual":{"kind":"model","asset":id,"clip":"hover"}}})).unwrap());
    }
    let output = base.join("cooked");
    project::cook_for(&p, &base, &output).unwrap();
    let exported: world::Project = project::json_file(output.join("world.json")).unwrap();
    assert_eq!(
        exported.assets["a"].settings["motion"],
        p.assets["a"].settings["motion"]
    );
    assert_eq!(
        exported.assets["a"].settings["motion"]["hover"]["markers"][0]["name"],
        "up"
    );
    assert!(exported.assets["a"].settings.get("report").is_none());
    assert_eq!(exported.simulation_id(), p.simulation_id());
    let manifest: art::scene::Manifest = project::json_file(output.join("scenery.json")).unwrap();
    assert_eq!(manifest.visuals.models.len(), 2);
    assert_eq!(manifest.materials.len(), 2);
    assert_eq!(manifest.labels[&2001], "unit-a");
    assert!(output.join("materials/1-512.mat").is_file());
    assert!(output.join("materials/coarse.mat").is_file());
    assert!(!output.join("assets/test.glb").exists());
    let g = art::scene::Geometry::decode(
        &manifest.pages[0],
        &fs::read(output.join(format!("scenery/{}.mesh", manifest.pages[0].name))).unwrap(),
    )
    .unwrap();
    manifest.visuals.validate(&g.visuals).unwrap();
    assert_eq!(g.visuals.keys.len(), 4);
    assert_eq!(manifest.visuals.models[1].rig.clips[0].channels[0].first, 2);
    assert_eq!(assets::users(&p, "a"), ["unit-a"]);
    p.assets.get_mut("a").unwrap().distribute = false;
    assert!(assets::check_rights(&p).is_err());
    // The automatic material allocator must coexist with reserved surface IDs.
    for n in 0..32 {
        let mut a = p.assets["a"].clone();
        a.format = "surface".into();
        a.settings = json!({"slot":n});
        p.assets.insert(format!("reserved-{n}"), a);
    }
    let assigned = for_project(&base, &p).unwrap();
    assert_eq!(assigned.materials.len(), 2);
    assert_eq!(assigned.materials[0].0.slot, 32);
    assert_eq!(
        assigned.models["b"].model.pieces[0].material.emissive_map,
        Some(33)
    );
}

/// One quad, translated on X over one second. The FBX is authored in cm.
const FBX: &[u8] = br#"; FBX 7.4.0 project file
FBXHeaderExtension: {
    FBXHeaderVersion: 1003
    FBXVersion: 7400
}
GlobalSettings: {
    Version: 1000
    Properties70: {
        P: "UpAxis", "int", "Integer", "",1
        P: "UpAxisSign", "int", "Integer", "",1
        P: "FrontAxis", "int", "Integer", "",2
        P: "FrontAxisSign", "int", "Integer", "",-1
        P: "CoordAxis", "int", "Integer", "",0
        P: "CoordAxisSign", "int", "Integer", "",1
        P: "UnitScaleFactor", "double", "Number", "",1
    }
}
Objects: {
    Geometry: 100, "Geometry::Panel", "Mesh" {
        Vertices: *12 { a: 0,0,0,100,0,0,100,100,0,0,100,0 }
        PolygonVertexIndex: *4 { a: 0,1,2,-4 }
        LayerElementUV: 0 {
            Version: 101
            Name: "uv"
            MappingInformationType: "ByPolygonVertex"
            ReferenceInformationType: "IndexToDirect"
            UV: *8 { a: 0,0,1,0,1,1,0,1 }
            UVIndex: *4 { a: 0,1,2,3 }
        }
        Layer: 0 {
            Version: 100
            LayerElement: {
                Type: "LayerElementUV"
                TypedIndex: 0
            }
        }
    }
    Model: 200, "Model::Panel", "Mesh" {
        Version: 232
        Properties70: {
            P: "Lcl Translation", "Lcl Translation", "", "A",0,0,0
        }
        Shading: T
        Culling: "CullingOff"
    }
    AnimationStack: 300, "AnimStack::Slide", "" {
        Properties70: {
            P: "LocalStart", "KTime", "Time", "",0
            P: "LocalStop", "KTime", "Time", "",46186158000
            P: "ReferenceStart", "KTime", "Time", "",0
            P: "ReferenceStop", "KTime", "Time", "",46186158000
        }
    }
    AnimationLayer: 301, "AnimLayer::Layer", "" {
    }
    AnimationCurveNode: 302, "AnimCurveNode::T", "" {
        Properties70: {
            P: "d|X", "Number", "", "A",0
            P: "d|Y", "Number", "", "A",0
            P: "d|Z", "Number", "", "A",0
        }
    }
    AnimationCurve: 303, "AnimCurve::X", "" {
        Default: 0
        KeyVer: 4008
        KeyTime: *2 { a: 0,46186158000 }
        KeyValueFloat: *2 { a: 0,200 }
        KeyAttrFlags: *2 { a: 4,4 }
        KeyAttrDataFloat: *8 { a: 0,0,0,0,0,0,0,0 }
        KeyAttrRefCount: *2 { a: 1,1 }
    }
}
Connections: {
    C: "OO",100,200
    C: "OO",200,0
    C: "OO",301,300
    C: "OO",302,301
    C: "OP",302,200,"Lcl Translation"
    C: "OP",303,302,"d|X"
}
"#;

#[test]
fn fbx_quad_triangulation_unit_conversion_and_baked_animation() {
    let package = convert("panel.fbx", FBX, &json!({"clips":["Slide"],"fps":24})).unwrap();
    assert_eq!(package.report["inputTriangles"], 2);
    let m = &package.imported.model;
    let g = &package.imported.stream;
    assert!(g.vertices.iter().any(|v| v.uv == [1., 1.]));
    assert_eq!(m.rig.clips[0].name, "Slide");
    assert!((m.rig.clips[0].length - 1.).abs() < 1e-5);
    assert!((package.report["size"][0].as_f64().unwrap() - 1.).abs() < 1e-5);
    let mut pose = Pose::default();
    m.rig.sample(&g.keys, Some(0), 0.5, false, &mut pose);
    let i = m.pieces[0].node.unwrap();
    assert!((pose.world[i].w_axis.x - 1.).abs() < 1e-5);
    let static_panel = convert("panel.fbx", FBX, &json!({"clips":[]})).unwrap();
    assert!(static_panel.imported.model.rig.is_empty());
    assert_eq!(static_panel.imported.stream.indices.len(), 6);
}

#[test]
fn root_track_extraction_preserves_unselected_axes_and_rejects_invalid_markers() {
    let bytes = glb(animated_panel(false));
    let settings = json!({"fitHeight":2,"rootMotion":{"node":"hatch","fps":10,"axes":[false,true,false]},
        "markers":{"hover":[{"time":0.75,"name":"land"},{"time":0.25,"name":"lift"}]}});
    let package = convert("panel.glb", &bytes, &settings).unwrap();
    let motion = &package.report["motion"]["hover"];
    assert_eq!(motion["root"].as_array().unwrap().len(), 11);
    assert_eq!(motion["root"][5], json!([0., 2., 0.]));
    assert_eq!(motion["root"][10], json!([0., 4., 0.]));
    assert_eq!(motion["markers"][0]["name"], "lift");
    let m = &package.imported.model;
    let mut pose = Pose::default();
    m.rig.sample(
        &package.imported.stream.keys,
        Some(0),
        0.5,
        false,
        &mut pose,
    );
    assert!(pose.joints[1].abs_diff_eq(Mat4::IDENTITY, 1e-6));
    let full = convert(
        "panel.glb",
        &bytes,
        &json!({"rootMotion":{"node":"#2","axes":[false,true,false],"strip":false}}),
    )
    .unwrap();
    full.imported
        .model
        .rig
        .sample(&full.imported.stream.keys, Some(0), 0.5, false, &mut pose);
    assert_eq!(pose.joints[1].w_axis.y, 1.);
    for invalid in [
        json!({"rootMotion":"unknown"}),
        json!({"rootMotion":{"node":"hatch","fps":0}}),
        json!({"markers":{"hover":[{"time":1.2,"name":"late"}]}}),
        json!({"markers":{"bad":[]}}),
    ] {
        assert!(convert("panel.glb", &bytes, &invalid).is_err());
    }
    let fbx = convert("panel.fbx", FBX, &json!({"rootMotion":"Panel"})).unwrap();
    assert_eq!(
        fbx.report["motion"]["Slide"]["root"][60],
        json!([2., 0., 0.])
    );
}
#[test]
fn material_layers_are_imported_with_per_piece_overrides() {
    use world::shading::Family;
    let (mut doc, data) = animated_panel(true);
    doc["materials"][0]["extensions"]["KHR_materials_clearcoat"] = json!({
        "clearcoatFactor":0.61,"clearcoatRoughnessFactor":0.18});
    doc["materials"][0]["extensions"]["KHR_materials_ior"] = json!({"ior":1.42});
    let bytes = glb((doc.clone(), data.clone()));
    let project = convert("panel.glb", &bytes, &json!({})).unwrap();
    let coat = project.imported.model.pieces[0].material.shading.unwrap();
    assert_eq!(coat.family, Family::Clearcoat);
    assert_eq!([coat.weight, coat.roughness, coat.ior], [0.61, 0.18, 1.42]);
    doc["materials"][0]["extensions"]["KHR_materials_transmission"] =
        json!({"transmissionFactor":0.9});
    let pane = glb((doc, data));
    let layered = convert("panel.glb", &pane, &json!({})).unwrap();
    assert_eq!(
        layered.imported.model.pieces[0]
            .material
            .shading
            .unwrap()
            .family,
        Family::Glass
    );
    assert!(layered.report["warnings"].to_string().contains("clearcoat"));
    let settings = json!({"materials":{"alloy":{"shading":{"family":"fabric","weight":0.45}}}});
    let forced = convert("panel.glb", &bytes, &settings).unwrap();
    assert_eq!(
        forced.imported.model.pieces[0]
            .material
            .shading
            .unwrap()
            .family,
        Family::Fabric
    );
    assert!(
        convert(
            "panel.glb",
            &bytes,
            &json!({"shading":{"family":"fabric","weight":1.7}})
        )
        .is_err()
    );
}
