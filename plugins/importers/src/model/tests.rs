//! Synthetic assets exercise the same path as a local or licensed archive.
//! No platform downloads or third-party fixture files are used by these tests.
use super::*;
use engine::{assets, project};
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
#[path = "nesting_tests.rs"]
mod nesting;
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
pub(super) fn animated_panel(textured: bool) -> (Value, Vec<u8>) {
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
pub(super) fn glb((doc, mut bytes): (Value, Vec<u8>)) -> Vec<u8> {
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
    // Colour, the relief map holding its occlusion, and emission.
    assert_eq!(package.report["textureLayers"], 3);
    assert_eq!(package.report["relief"]["materials"]["alloy"], json!({"occlusion":true,"heightMm":null,"anisotropy":null}));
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
    let m = &model.pieces[0].material;
    assert_eq!(m.cutoff, 0.43);
    assert_eq!(m.texture, Some(0));
    assert_eq!((m.relief_map, m.height), (Some(1), 0.));
    assert_eq!(m.emissive_map, Some(2));
    // Occlusion leaves the colour for the relief map: lossless height and
    // strength at their rest values, the occlusion's square root in red.
    let relief = material::parse(&package.maps[1]).unwrap();
    assert_eq!(relief.iter().map(|t| t.edge).collect::<Vec<_>>(), material::EDGES);
    let tile = relief[0].decode().unwrap();
    assert_eq!(tile.flags, material::MODEL);
    assert!(tile.color.chunks(4).all(|p| p[3] == 255 && p[2] == 255));
    assert!(tile.response.chunks(4).all(|p| p[2] == 0));
    assert_eq!(
        m.emissive_average,
        Some([20., 50., 80.].map(|x| x * x / 65025.))
    );
    assert_eq!(m.glow, [0.3, 0.6, 1.2]);
    let maps = material::parse(&package.maps[0]).unwrap();
    assert_eq!(maps.len(), 3);
    let tile = maps[0].decode().unwrap();
    // A mask keeps its own test level, so each mip holds the cover of the
    // full image at 0.43 and not at one half.
    assert_eq!(
        tile.flags,
        material::MODEL | material::ALPHA | material::cutout(m.cutoff / m.color[3])
    );
    assert_eq!(material::threshold(tile.flags), 110);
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
fn relief_maps_hold_occlusion_carried_height_and_khr_anisotropy() {
    let (mut doc, bin) = animated_panel(true);
    doc["extensionsUsed"] = json!(["KHR_texture_transform", "KHR_materials_emissive_strength", "KHR_materials_anisotropy"]);
    doc["materials"][0]["extensions"]["KHR_materials_anisotropy"] =
        json!({"anisotropyStrength":0.6,"anisotropyRotation":std::f64::consts::FRAC_PI_2});
    doc["materials"][0]["extras"] = json!({"psychoengine":{"version":1,"height":{"index":3},"heightMm":4}});
    let bytes = glb((doc, bin));
    let package = convert("panel.glb", &bytes, &json!({})).unwrap();
    let m = &package.imported.model.pieces[0].material;
    assert_eq!((m.relief_map, m.height), (Some(1), 0.004));
    assert_eq!(
        package.report["relief"]["materials"]["alloy"],
        json!({"occlusion":true,"heightMm":4.0,"anisotropy":{"strength":0.6000000238418579,"rotation":std::f32::consts::FRAC_PI_2,"map":false}})
    );
    let tile = material::parse(&package.maps[1]).unwrap()[0].decode().unwrap();
    // Height comes from the red of the fourth image, without loss. A
    // quarter turn takes the direction from the tangent to the bitangent.
    assert!(tile.color.chunks(4).all(|p| p[3] == 20));
    assert!(tile.color[0].abs_diff(175) < 4, "occlusion is stored as its square root");
    assert!(tile.response[0].abs_diff(128) < 4 && tile.response[1] > 250 && tile.response[2].abs_diff(153) < 4);
    // Settings win over the file, and relief:false keeps occlusion in the colour.
    let flat = convert("panel.glb", &bytes, &json!({"relief":false})).unwrap();
    let f = &flat.imported.model.pieces[0].material;
    assert_eq!((f.relief_map, f.height, flat.report["textureLayers"].as_u64()), (None, 0., Some(2)));
    let base = |p: &Package| material::parse(&p.maps[0]).unwrap()[0].decode().unwrap().color[1];
    assert!(base(&flat) < base(&package), "occlusion darkens the colour only without a relief map");
    let named = convert("panel.glb", &bytes, &json!({"materials":{"alloy":{"heightMm":0,"anisotropy":null}}})).unwrap();
    assert_eq!(named.report["relief"]["materials"]["alloy"], json!({"occlusion":true,"heightMm":null,"anisotropy":null}));
    assert!(convert("panel.glb", &bytes, &json!({"materials":{"alloy":{"heightMm":80}}})).is_err());
    assert!(convert("panel.glb", &bytes, &json!({"maps":{"anisotropy":{"strength":2}}})).is_err());
    // Skin keeps occlusion in its colour and says height goes unused.
    let skin = convert("panel.glb", &bytes, &json!({"shading":{"family":"skin","weight":0.5,"roughness":0.5,"ior":1.4}})).unwrap();
    assert_eq!(skin.imported.model.pieces[0].material.relief_map, None);
    assert!(skin.report["warnings"].to_string().contains("draw without relief"));
}

#[test]
fn a_second_layer_cooks_its_own_maps_and_a_mask_in_the_relief_map() {
    let (mut doc, bin) = animated_panel(true);
    doc["materials"][0]["extras"] = json!({"psychoengine":{"version":1,"height":{"index":3},"heightMm":4}});
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("panel.glb", glb((doc, bin))),
        ("moss.png", png([40, 120, 30, 255])),
        ("mask.png", png([64, 64, 64, 255])),
    ] {
        zip.start_file(name, config).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let layer = json!({"color":"moss.png","mask":"mask.png","roughness":0.9,"sharpness":1});
    let package = convert("panel.zip", &archive, &json!({"materials":{"alloy":{"layer":layer}}})).unwrap();
    let m = &package.imported.model.pieces[0].material;
    // Colour, relief, the second layer and emission.
    assert_eq!(package.report["textureLayers"], 4);
    assert_eq!((m.texture, m.relief_map), (Some(0), Some(1)));
    assert_eq!(m.layer_map, Some(2));
    // With a height to follow, the edge reaches into hollows by half.
    assert_eq!(m.layer_edge, [0.5, 1.]);
    assert_eq!(
        package.report["relief"]["materials"]["alloy"]["layer"],
        json!({"maps":["color"],"roughness":0.8999999761581421,"metallic":0.0,"height":0.5,"sharpness":1.0})
    );
    // The mask's square root lies in the relief map's green, beside the
    // occlusion and the lossless height.
    let relief = material::parse(&package.maps[1]).unwrap()[0].decode().unwrap();
    assert!(relief.color.chunks(4).all(|p| p[1] == 128 && p[3] == 20));
    // The layer is a colour pair of its own, at the constant roughness.
    let second = material::parse(&package.maps[2]).unwrap();
    assert_eq!(second.iter().map(|t| t.edge).collect::<Vec<_>>(), material::EDGES);
    let tile = second[0].decode().unwrap();
    assert_eq!(tile.flags, material::MODEL);
    assert!(tile.color.chunks(4).all(|p| p[1] > p[0] && p[1] > p[2]));
    assert!(tile.response.chunks(4).all(|p| p[2].abs_diff(229) <= 1 && p[3] == 0));
    // It survives the package round trip, and validation holds it to a mask.
    let mut loaded = Package::read(&package.encode().unwrap()).unwrap();
    assert_eq!(loaded.imported.model.pieces[0].material.layer_map, Some(2));
    let loose = &mut loaded.imported.model.pieces[0].material;
    (loose.relief_map, loose.height) = (None, 0.);
    assert!(loaded.encode().map_or(true, |bytes| Package::read(&bytes).is_err()));
    // Without a height, the edge follows the mask alone; a mask is required.
    let flat = convert("panel.zip", &archive, &json!({"materials":{"alloy":{"heightMm":0,"layer":layer}}})).unwrap();
    assert_eq!(flat.imported.model.pieces[0].material.layer_edge, [0., 1.]);
    assert!(convert("panel.zip", &archive, &json!({"materials":{"alloy":{"layer":{"color":"moss.png"}}}})).is_err());
    assert!(convert("panel.zip", &archive, &json!({"materials":{"alloy":{"layer":{"color":"moss.png","mask":"mask.png","sharpness":2}}}})).is_err());
    // relief:false and skin have no relief map to hold the mask.
    let off = convert("panel.zip", &archive, &json!({"relief":false,"materials":{"alloy":{"layer":layer}}})).unwrap();
    assert_eq!(off.imported.model.pieces[0].material.layer_map, None);
    assert!(off.report["warnings"].to_string().contains("second layer"));
    // A file can carry its second layer, naming its own textures.
    let (mut doc, bin) = animated_panel(true);
    doc["materials"][0]["extras"] = json!({"psychoengine":{"version":1,
        "layer":{"color":{"index":0},"mask":{"index":3},"metallic":0.25,"sharpness":0.2}}});
    let carried = convert("panel.glb", &glb((doc, bin)), &json!({})).unwrap();
    let c = &carried.imported.model.pieces[0].material;
    assert_eq!((c.layer_map, c.layer_edge), (Some(2), [0., 0.2]));
    assert_eq!(carried.report["relief"]["materials"]["alloy"]["layer"]["metallic"], 0.25);
}

#[test]
fn skin_keeps_its_scattering_and_cavity_in_a_relief_map_of_its_own() {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("panel.glb", glb(animated_panel(true))),
        ("reach.png", png([64, 0, 0, 255])),
        ("cavity.png", png([200, 0, 0, 255])),
    ] {
        zip.start_file(name, config).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let skin = json!({"family":"skin","weight":1,"roughness":0.5,"ior":1.4});
    let settings = json!({"shading":skin,"maps":{"scattering":"reach.png","cavity":"cavity.png"}});
    let package = convert("panel.zip", &archive, &settings).unwrap();
    let m = &package.imported.model.pieces[0].material;
    assert_eq!((m.relief_map, m.height, m.layer_map), (Some(1), 0., None));
    assert_eq!(
        package.report["relief"]["materials"]["alloy"],
        json!({"occlusion":false,"heightMm":null,"anisotropy":null,"scattering":true,"cavity":true})
    );
    // Scattering as its square root, beside no occlusion and no height.
    let tile = material::parse(&package.maps[1]).unwrap()[0].decode().unwrap();
    assert!(tile.color.chunks(4).all(|p| p[0] == 255 && p[2] == 128 && p[3] == 255));
    assert!(tile.response.chunks(4).all(|p| p[3] == 200));
    // Occlusion stays in skin's colour, as without the maps.
    let plain = convert("panel.zip", &archive, &json!({"shading":skin})).unwrap();
    let base = |p: &Package| material::parse(&p.maps[0]).unwrap()[0].decode().unwrap().color[1];
    assert_eq!(base(&package), base(&plain));
    assert_eq!(plain.imported.model.pieces[0].material.relief_map, None);
    // Other families say the maps go unused.
    let metal = convert("panel.zip", &archive, &json!({"maps":{"cavity":"cavity.png"}})).unwrap();
    assert!(metal.report["warnings"].to_string().contains("not skin"));
    assert!(metal.report["relief"]["materials"]["alloy"].get("cavity").is_none());
}

#[test]
fn skin_wrinkle_maps_cook_beside_their_regions_and_blend_shapes_carry_their_weights() {
    let (mut doc, bytes) = animated_panel(true);
    let mut f = Document {
        data: bytes,
        views: doc["bufferViews"].take().as_array().unwrap().clone(),
        accessors: doc["accessors"].take().as_array().unwrap().clone(),
    };
    let lift = f.add("VEC3", 5126, &[[0f32, 0., 0.001]; 4]);
    doc["meshes"][0]["extras"] = json!({"targetNames":["frown","raise"]});
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":lift},{"POSITION":lift}]);
    doc["buffers"] = json!([{"byteLength":f.data.len()}]);
    doc["bufferViews"] = json!(f.views);
    doc["accessors"] = json!(f.accessors);
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("panel.glb", glb((doc.clone(), f.data.clone()))),
        ("stretch.png", png([200, 128, 255, 255])),
        ("squeeze.png", png([56, 128, 255, 255])),
        ("regions.png", png([64, 255, 128, 32])),
    ] {
        zip.start_file(name, config).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let skin = json!({"family":"skin","weight":1,"roughness":0.5,"ior":1.4});
    let wrinkles = json!({"stretched":"stretch.png","compressed":"squeeze.png","regions":"regions.png",
        "shapes":{"frown":[0,-1],"raise":[1,0,0,0.5]}});
    let settings = json!({"shading":skin,"materials":{"alloy":{"wrinkles":wrinkles}}});
    let package = convert("panel.zip", &archive, &settings).unwrap();
    let m = &package.imported.model.pieces[0].material;
    assert_eq!((m.texture, m.relief_map, m.stretched_map, m.compressed_map), (Some(0), Some(1), Some(2), Some(3)));
    assert_eq!(
        package.report["relief"]["materials"]["alloy"]["wrinkles"],
        json!({"stretched":true,"compressed":true,"regions":true,"shapes":["frown","raise"]})
    );
    // The regions lie in the channels skin leaves free: red and green as
    // square roots, alpha and the response's blue as they are.
    let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
    let relief = material::parse(&package.maps[1]).unwrap()[0].decode().unwrap();
    assert!(relief.color.chunks(4).all(|p| near(p[0], 128) && near(p[1], 255) && near(p[3], 128)));
    assert!(relief.response.chunks(4).all(|p| near(p[2], 32)));
    // Each wrinkle map is a normal map at a slot of its own.
    let lean = |i: usize| material::parse(&package.maps[i]).unwrap()[0].decode().unwrap().response[0];
    assert!(lean(2) > 180 && lean(3) < 76, "{} {}", lean(2), lean(3));
    // The blend shapes carry their weights, through the package too.
    let weights = |p: &Package| {
        let mut out = p.imported.model.rig.morphs.values().flatten().map(|t| (t.name.clone(), t.wrinkle)).collect::<Vec<_>>();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let expected = vec![("frown".to_string(), [0., -1., 0., 0.]), ("raise".to_string(), [1., 0., 0., 0.5])];
    assert_eq!(weights(&package), expected);
    let mut loaded = Package::read(&package.encode().unwrap()).unwrap();
    assert_eq!(weights(&loaded), expected);
    assert_eq!(loaded.imported.model.pieces[0].material.compressed_map, Some(3));
    // Validation holds them to a relief map for their regions.
    loaded.imported.model.pieces[0].material.relief_map = None;
    assert!(loaded.encode().map_or(true, |bytes| Package::read(&bytes).is_err()));
    // A shape the model lacks, or a weight beyond one, is refused by name.
    let named = |shapes: Value| json!({"shading":skin,"materials":{"alloy":{"wrinkles":{"stretched":"stretch.png","shapes":shapes}}}});
    let missing = convert("panel.zip", &archive, &named(json!({"smile":[1]}))).err().unwrap();
    assert!(missing.to_string().contains("no blend shape"), "{missing}");
    assert!(convert("panel.zip", &archive, &named(json!({"frown":[2]}))).is_err());
    assert!(convert("panel.zip", &archive, &json!({"shading":skin,"materials":{"alloy":{"wrinkles":{"regions":"regions.png"}}}})).is_err());
    // Without regions, the first covers the whole surface.
    let whole = convert("panel.zip", &archive, &named(json!({"frown":[-1]}))).unwrap();
    let relief = material::parse(&whole.maps[1]).unwrap()[0].decode().unwrap();
    assert!(relief.color.chunks(4).all(|p| p[0] == 255 && p[1] == 0 && p[3] == 0));
    assert_eq!(whole.imported.model.pieces[0].material.compressed_map, None);
    // Other families say the maps go unused.
    let metal = convert("panel.zip", &archive, &json!({"materials":{"alloy":{"wrinkles":wrinkles}}})).unwrap();
    assert!(metal.report["warnings"].to_string().contains("wrinkle maps are not used"));
    assert_eq!(metal.imported.model.pieces[0].material.stretched_map, None);
    // A file can carry them, naming its own textures.
    doc["materials"][0]["extras"] = json!({"psychoengine":{"version":1,"shading":skin,
        "wrinkles":{"compressed":{"index":1},"shapes":{"raise":[0.5]}}}});
    let carried = convert("panel.glb", &glb((doc, f.data)), &json!({})).unwrap();
    let c = &carried.imported.model.pieces[0].material;
    assert_eq!((c.stretched_map, c.compressed_map), (None, Some(2)));
    assert!(carried.imported.model.rig.morphs.values().flatten().any(|t| t.name == "raise" && t.wrinkle == [0.5, 0., 0., 0.]));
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

/// Two quads facing +Z, the second mirrored in texture space, placed by
/// `nodes`, with an authored `TANGENT` for every vertex when given.
fn tangent_cards(tangent: Option<[f32; 4]>, nodes: Value) -> Vec<u8> {
    let mut f = Document::default();
    let points = [
        [0f32, 1., 0.], [1., 1., 0.], [1., 0., 0.], [0., 0., 0.],
        [2., 1., 0.], [3., 1., 0.], [3., 0., 0.], [2., 0., 0.],
    ];
    let pos = f.add("VEC3", 5126, &points);
    f.accessors[pos]["min"] = json!([0, 0, 0]);
    f.accessors[pos]["max"] = json!([3, 1, 0]);
    let normal = f.add("VEC3", 5126, &[[0f32, 0., 1.]; 8]);
    let uv = f.add(
        "VEC2",
        5126,
        &[[0f32, 0.], [1., 0.], [1., 1.], [0., 1.], [1., 0.], [0., 0.], [0., 1.], [1., 1.]],
    );
    let indices = f.add("SCALAR", 5123, &[0u16, 3, 2, 0, 2, 1, 4, 7, 6, 4, 6, 5]);
    let mut attributes = json!({"POSITION":pos,"NORMAL":normal,"TEXCOORD_0":uv});
    if let Some(t) = tangent {
        attributes["TANGENT"] = json!(f.add("VEC4", 5126, &[t; 8]));
    }
    let count = nodes.as_array().map_or(0, Vec::len);
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":(0..count).collect::<Vec<_>>()}],"nodes":nodes,
        "materials":[{"name":"panel"}],
        "meshes":[{"primitives":[{"attributes":attributes,"indices":indices,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

/// Every vertex's tangent runs along its triangles' +U, and the handedness
/// turns cross(normal, tangent) toward their -V, up the image.
fn assert_tangents_follow_texture(g: &Stream) {
    use art::visual::tangent::decode;
    for tri in g.indices.chunks_exact(3) {
        let v = [tri[0], tri[1], tri[2]].map(|k| g.vertices[k as usize]);
        let p = v.map(|v| Vec3::from_array(v.pos));
        let uv = v.map(|v| glam::Vec2::from_array(v.uv));
        let (e1, e2, d1, d2) = (p[1] - p[0], p[2] - p[0], uv[1] - uv[0], uv[2] - uv[0]);
        let r = d1.x * d2.y - d2.x * d1.y;
        let along_u = ((e1 * d2.y - e2 * d1.y) / r).normalize();
        let along_v = ((e2 * d1.x - e1 * d2.x) / r).normalize();
        for x in v {
            let (t, w) = decode(x.tangent).expect("a tangent on every vertex");
            let n = Vec3::new(x.normal[0] as f32, x.normal[1] as f32, x.normal[2] as f32).normalize();
            assert!(t.dot(along_u) > 0.99, "tangent {t} against +U {along_u}");
            assert!(n.cross(t).dot(along_v) * w < -0.99, "handedness {w} against +V {along_v}");
        }
    }
}

#[test]
fn tangents_are_generated_kept_when_authored_and_turn_with_mirrored_nodes() {
    use art::visual::tangent::decode;
    let one = json!([{"name":"cards","mesh":0}]);
    let plain = convert("cards.glb", &tangent_cards(None, one.clone()), &json!({})).unwrap();
    let g = &plain.imported.stream;
    assert_tangents_follow_texture(g);
    // The second card mirrors the first in texture space.
    let hand = |x: f32| g.vertices.iter().find(|v| v.pos[0] > x).map(|v| decode(v.tangent).unwrap().1).unwrap();
    assert_eq!(hand(-1.) * hand(1.5), -1.);
    // A mirrored node merges with the frame turned over.
    let pair = json!([{"name":"cards","mesh":0},{"name":"mirror","mesh":0,"scale":[-1,2,1],"translation":[8,0,0]}]);
    let merged = convert("cards.glb", &tangent_cards(None, pair), &json!({})).unwrap();
    assert_eq!(merged.imported.model.pieces.len(), 1);
    assert_tangents_follow_texture(&merged.imported.stream);
    // An authored tangent is kept as glTF has it, even one that does not
    // follow +U.
    let authored = convert("cards.glb", &tangent_cards(Some([0., 1., 0., -1.]), one), &json!({})).unwrap();
    for v in &authored.imported.stream.vertices {
        assert_eq!(decode(v.tangent), Some((Vec3::Y, -1.)));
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
    crate::register_host();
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
    // An import keeps live settings at the top level, a prepared model in its recipe.
    p.assets.get_mut("a").unwrap().settings["liveCloth"] = json!(false);
    p.assets.get_mut("b").unwrap().settings["recipe"] = json!({"liveCloth":{"wind":[0,0,-6]},"liveGroom":true,"triangles":900});
    let output = base.join("cooked");
    project::cook_for(&p, &base, &output).unwrap();
    let exported: world::Project = project::json_file(output.join("world.json")).unwrap();
    assert_eq!(exported.assets["a"].settings["liveCloth"], json!(false));
    assert_eq!(exported.assets["b"].settings["liveCloth"], json!({"wind":[0,0,-6]}));
    assert_eq!(exported.assets["b"].settings["liveGroom"], json!(true));
    assert!(exported.assets["b"].settings.get("recipe").is_none());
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
    assert_eq!(manifest.materials.len(), 3);
    // The colour layer links to its relief map.
    assert_eq!(manifest.materials[0].relief, Some(manifest.materials[1].slot));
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
    assert_eq!(assigned.materials.len(), 3);
    assert_eq!(assigned.materials[0].0.slot, 32);
    assert_eq!(assigned.materials[0].0.relief, Some(33));
    assert_eq!(
        assigned.models["b"].model.pieces[0].material.emissive_map,
        Some(34)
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

#[test]
fn skin_preserves_optics_and_textured_roughness_through_the_package() {
    let (mut doc, data) = animated_panel(true);
    let mat = &mut doc["materials"][0];
    mat["pbrMetallicRoughness"]["roughnessFactor"] = json!(0.49);
    mat["pbrMetallicRoughness"]["metallicFactor"] = json!(0.);
    mat["extensions"]["KHR_materials_specular"] = json!({"specularFactor":0.58});
    mat["extensions"]["KHR_materials_ior"] = json!({"ior":1.42});
    mat["extras"]["psychoengine"] = json!({"version":1,"shading":{"family":"skin"}});
    let bytes = glb((doc, data));
    let cook = |settings: Value| convert("panel.glb", &bytes, &settings).unwrap();
    let inherited = cook(json!({"shading":{"family":"hair"}}));
    let surface = &inherited.imported.model.pieces[0].material;
    let skin = surface.shading.unwrap();
    assert_eq!(surface.roughness, 0.49);
    assert_eq!((skin.ior, skin.skin_specular), (1.42, Some(0.58)));

    let override_layer = |layer: Value| cook(json!({"materials":{"alloy":{"shading":layer}}}));
    let authored = override_layer(json!({"family":"skin","roughness":0.58}));
    let decoded = Package::read(&authored.encode().unwrap()).unwrap();
    let surface = &decoded.imported.model.pieces[0].material;
    assert_eq!(surface.roughness, 0.58);
    assert_eq!(surface.shading.unwrap().skin_specular, Some(0.58));
    assert_eq!(decoded.maps, inherited.maps);
    let tile = material::parse(&decoded.maps[0]).unwrap()[0].decode().unwrap();
    assert!(tile.response[2].abs_diff(90) < 5);

    let custom = override_layer(json!({"family":"skin","ior":1.36,"skinSpecular":0.}));
    let skin = custom.imported.model.pieces[0].material.shading.unwrap();
    assert_eq!((skin.ior, skin.skin_specular), (1.36, Some(0.)));
    for layer in [
        Value::Null,
        json!({"family":"skin","weight":0.,"roughness":0.87}),
        json!({"family":"hair","roughness":0.87}),
    ] {
        let other = override_layer(layer).imported.model.pieces[0].material.clone();
        assert_eq!(other.roughness, 0.49);
        assert!(other.shading.and_then(|s| s.skin_specular).is_none());
    }
}

#[test]
fn skin_defaults_and_unsupported_specular_inputs_are_explicit() {
    let (mut doc, data) = animated_panel(true);
    let cook = |doc: &Value, layer: Value| {
        convert("panel.glb", &glb((doc.clone(), data.clone())), &json!({"shading":layer}))
    };
    let skin = json!({"family":"skin"});
    let plain = cook(&doc, skin.clone()).unwrap();
    let surface = &plain.imported.model.pieces[0].material;
    assert_eq!(surface.roughness, 0.8);
    assert_eq!(surface.shading.unwrap().skin_specular, None);
    let spec = "KHR_materials_specular";
    doc["materials"][0]["extensions"][spec] = json!({
        "specularFactor":0.,"specularTexture":{"index":2},"specularColorFactor":[0.7,0.8,0.9]
    });
    let tinted = cook(&doc, skin.clone()).unwrap();
    let surface = &tinted.imported.model.pieces[0].material;
    assert_eq!(surface.shading.unwrap().skin_specular, Some(0.));
    assert!(tinted.report["warnings"].to_string().contains("Specular textures"));
    assert!(cook(&doc, json!({"family":"skin","skinSpecular":1.1})).is_err());
    assert!(cook(&doc, json!({"family":"fabric","skinSpecular":0.6})).is_err());
    doc["materials"][0]["extensions"][spec]["specularFactor"] = json!(1.1);
    assert!(cook(&doc, skin).is_err());
}

/// A closed box of `size` units, four cells to a face, under a node that
/// scales it a hundredfold down: an ear lobe modelled in centimetres.
fn lobe(size: [f32; 3]) -> Vec<u8> {
    lobe_with(size, None)
}
/// The same box with a depth in metres authored on every vertex whose index
/// `given` accepts, and none on the rest.
fn lobe_with(size: [f32; 3], given: Option<(f32, fn(usize) -> bool)>) -> Vec<u8> {
    let mut f = Document::default();
    let (mut points, mut normals, mut indices) = (vec![], vec![], vec![]);
    for axis in 0..3 {
        for sign in [-1f32, 1.] {
            let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
            let mut normal = [0f32; 3];
            normal[axis] = sign;
            let base = points.len() as u16;
            for j in 0..5u16 {
                for i in 0..5u16 {
                    let mut p = [0f32; 3];
                    p[axis] = sign * size[axis] / 2.;
                    p[a] = (i as f32 / 2. - 1.) * size[a] / 2.;
                    p[b] = (j as f32 / 2. - 1.) * size[b] / 2.;
                    points.push(p);
                    normals.push(normal);
                }
            }
            for j in 0..4 {
                for i in 0..4 {
                    let k = base + i + j * 5;
                    indices.extend([k, k + 1, k + 5, k + 1, k + 6, k + 5]);
                }
            }
        }
    }
    let pos = f.add("VEC3", 5126, &points);
    f.accessors[pos]["min"] = json!(size.map(|v| -v / 2.));
    f.accessors[pos]["max"] = json!(size.map(|v| v / 2.));
    let normal = f.add("VEC3", 5126, &normals);
    let indices = f.add("SCALAR", 5123, &indices);
    let mut attributes = json!({"POSITION":pos,"NORMAL":normal});
    if let Some((metres, chosen)) = given {
        let depths = (0..points.len()).map(|i| if chosen(i) { metres } else { 0. }).collect::<Vec<f32>>();
        attributes["_THICKNESS"] = json!(f.add("SCALAR", 5126, &depths));
    }
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"lobe","scale":[0.01,0.01,0.01]}],
        "materials":[{"name":"flesh"}],
        "meshes":[{"primitives":[{"attributes":attributes,"indices":indices,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

#[test]
fn skin_vertices_carry_thickness_in_metres_and_other_materials_do_not() {
    use art::visual::skin;
    let flesh = json!({"materials":{"flesh":{"shading":{"family":"skin","weight":1.0}}}});
    let depths = |package: &Package| {
        package
            .imported
            .stream
            .vertices
            .iter()
            .map(|v| skin::decode(v.normal[3]))
            .collect::<Vec<_>>()
    };
    // Four millimetres thick once the node's scale applies. Vertices away
    // from the box's hard edges, where no ray starts outside, read just that.
    let ear = convert("lobe.glb", &lobe([5., 6., 0.4]), &flesh).unwrap();
    assert_eq!(ear.imported.stream.vertices.len(), 150);
    let mut faces = 0;
    for (v, d) in ear.imported.stream.vertices.iter().zip(depths(&ear)) {
        let d = d.unwrap();
        if v.normal[2] != 0 && v.pos[0].abs() < 0.02 && v.pos[1].abs() < 0.025 {
            assert!((0.0038..0.0042).contains(&d), "{d}");
            faces += 1;
        }
    }
    assert_eq!(faces, 18);
    assert_eq!(ear.report["skinThickness"]["vertices"], 150);
    assert!(ear.report["skinThickness"]["thinVertices"].as_u64().unwrap() >= 18);
    assert!(ear.report["skinThickness"]["thinnestMm"].as_f64().unwrap() <= 4.2);
    // A piece left under its node measures the same once scaled.
    let kept = convert("lobe.glb", &lobe([5., 6., 0.4]), &json!({"mergeStatic":false,"materials":flesh["materials"]})).unwrap();
    assert_eq!(depths(&kept), depths(&ear));
    // A block the size of a head passes nothing.
    let head = convert("lobe.glb", &lobe([16., 20., 18.]), &flesh).unwrap();
    assert!(depths(&head).iter().all(|d| d.unwrap() > 0.03));
    assert_eq!(head.report["skinThickness"]["thinVertices"], 0);
    // Without the skin family the byte stays clear, as in every model
    // cooked before it existed.
    let plain = convert("lobe.glb", &lobe([5., 6., 0.4]), &json!({})).unwrap();
    assert!(plain.imported.stream.vertices.iter().all(|v| v.normal[3] == 0));
    assert!(plain.report.get("skinThickness").is_none());
    // The stored model reads back with the same bytes.
    let again = Package::read(&ear.encode().unwrap()).unwrap();
    assert_eq!(depths(&again), depths(&ear));
    // A depth the model brings is kept, in metres whatever the node's scale.
    // Vertices it leaves at zero are measured as before. The last face in
    // the file is the one that looks along +Z.
    let face: fn(usize) -> bool = |i| i >= 125;
    let given = convert("lobe.glb", &lobe_with([5., 6., 0.4], Some((0.012, face))), &flesh).unwrap();
    assert_eq!(given.report["skinThickness"]["authored"], 25);
    assert_eq!(given.report["skinThickness"]["vertices"], 150);
    let key = |v: &art::visual::ModelVertex| (v.pos.map(f32::to_bits), [v.normal[0], v.normal[1], v.normal[2]]);
    let measured = ear.imported.stream.vertices.iter().map(key).zip(depths(&ear)).collect::<BTreeMap<_, _>>();
    assert_eq!(measured.len(), 150);
    for (v, d) in given.imported.stream.vertices.iter().zip(depths(&given)) {
        if v.normal[2] > 0 {
            assert!((d.unwrap() - 0.012).abs() < 0.012 * 0.02, "{d:?}");
        } else {
            assert_eq!(d, measured[&key(v)]);
        }
    }
    // It means nothing on another family, and neither does a fibre's
    // direction on skin.
    let all: fn(usize) -> bool = |_| true;
    let plain = convert("lobe.glb", &lobe_with([5., 6., 0.4], Some((0.012, all))), &json!({})).unwrap();
    assert!(plain.imported.stream.vertices.iter().all(|v| v.normal[3] == 0));
    let strands = json!({"materials":{"flesh":{"shading":{"family":"hair"}}}});
    let combed = convert("lobe.glb", &lobe_with([5., 6., 0.4], Some((0.012, all))), &strands).unwrap();
    assert!(combed.report.get("skinThickness").is_none());
    assert_eq!(combed.report["fibreFlow"]["authored"], 0);
    let error = convert("lobe.glb", &lobe_with([5., 6., 0.4], Some((-1., all))), &flesh).err().expect("a negative depth");
    assert!(format!("{error:#}").contains("_THICKNESS"), "{error:#}");
}

/// Two hair cards side by side. The second mirrors the first in texture
/// space, as one half of a symmetric beard does.
fn hair_cards(authored: Option<[f32; 3]>, rotation: Option<[f32; 4]>) -> Vec<u8> {
    hair_cards_with(authored, rotation, None)
}
/// The same cards, with `extras` on their material.
fn hair_cards_with(authored: Option<[f32; 3]>, rotation: Option<[f32; 4]>, extras: Option<Value>) -> Vec<u8> {
    let mut f = Document::default();
    let points = [
        [0f32, 1., 0.], [1., 1., 0.], [1., 0., 0.], [0., 0., 0.],
        [2., 1., 0.], [3., 1., 0.], [3., 0., 0.], [2., 0., 0.],
    ];
    let pos = f.add("VEC3", 5126, &points);
    f.accessors[pos]["min"] = json!([0, 0, 0]);
    f.accessors[pos]["max"] = json!([3, 1, 0]);
    let normal = f.add("VEC3", 5126, &[[0f32, 0., 1.]; 8]);
    // glTF's V runs down the image, so the root row holds V 0.
    let uv = f.add(
        "VEC2",
        5126,
        &[[0f32, 0.], [1., 0.], [1., 1.], [0., 1.], [1., 0.], [0., 0.], [0., 1.], [1., 1.]],
    );
    let indices = f.add("SCALAR", 5123, &[0u16, 3, 2, 0, 2, 1, 4, 7, 6, 4, 6, 5]);
    let mut attributes = json!({"POSITION":pos,"NORMAL":normal,"TEXCOORD_0":uv});
    if let Some(direction) = authored {
        attributes["_FLOW"] = json!(f.add("VEC3", 5126, &[direction; 8]));
    }
    let mut node = json!({"mesh":0,"name":"cards"});
    if let Some(q) = rotation {
        node["rotation"] = json!(q);
    }
    let mut material = json!({"name":"locks","doubleSided":true});
    if let Some(extras) = extras {
        material["extras"] = extras;
    }
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[node],
        "materials":[material],
        "meshes":[{"primitives":[{"attributes":attributes,"indices":indices,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

#[test]
fn a_material_can_carry_its_own_shading_and_groom() {
    use art::visual::Tress;
    use world::shading::Family;
    let carried = |payload: Value| hair_cards_with(None, None, Some(json!({"psychoengine":payload,"studio":{"anything":true}})));
    let groom = json!({"strands":40,"segments":4,"pixels":300});
    let file = carried(json!({"version":1,"shading":{"family":"hair","weight":0.6,"roughness":0.4},"groom":groom}));
    // With no settings at all the file's own apply.
    let own = convert("cards.glb", &file, &json!({})).unwrap();
    let shading = own.imported.model.pieces[0].material.shading.unwrap();
    assert_eq!((shading.family, shading.weight, shading.roughness), (Family::Hair, 0.6, 0.4));
    assert_eq!(own.imported.model.pieces.iter().map(|p| p.tress).collect::<Vec<_>>(), [Some(Tress::Cards), Some(Tress::Strands)]);
    assert_eq!(own.report["groom"]["strands"], 40);
    assert_eq!(own.report["carried"], json!({"version":1,"materials":["locks"]}));
    // A setting given for the material at import wins, key by key.
    let fewer = convert("cards.glb", &file, &json!({"materials":{"locks":{"groom":{"strands":12,"segments":4}}}})).unwrap();
    assert_eq!(fewer.report["groom"]["strands"], 12);
    assert_eq!(fewer.imported.model.pieces[0].material.shading.unwrap().weight, 0.6);
    let shorn = convert("cards.glb", &file, &json!({"materials":{"locks":{"groom":false}}})).unwrap();
    assert!(shorn.report.get("groom").is_none() && shorn.imported.model.pieces.len() == 1);
    // A carried setting wins over one for the whole model.
    let whole = convert("cards.glb", &file, &json!({"groom":{"strands":90,"segments":4}})).unwrap();
    assert_eq!(whole.report["groom"]["strands"], 40);
    // A file without the payload imports as before, and other extras pass.
    let plain = convert("cards.glb", &hair_cards_with(None, None, Some(json!({"studio":1}))), &json!({})).unwrap();
    assert!(plain.report.get("carried").is_none() && plain.imported.model.pieces[0].material.shading.is_none());
    // Mistakes are named.
    let fails = |payload: Value| format!("{:#}", convert("cards.glb", &carried(payload), &json!({})).err().unwrap());
    assert!(fails(json!({"version":2,"shading":{"family":"hair"}})).contains("reads version 1"));
    assert!(fails(json!({"shading":{"family":"hair"}})).contains("reads version 1"));
    assert!(fails(json!({"version":1,"shadng":{}})).contains("unknown setting shadng"));
    assert!(fails(json!({"version":1,"groom":true})).contains("hair family"));
    assert!(fails(json!(3)).contains("must be an object"));
}

#[test]
fn hair_grows_strands_beside_its_cards_only_when_asked() {
    use art::visual::{Tress, flow};
    let ask = |groom: Value| json!({"materials":{"locks":{"shading":{"family":"hair"},"groom":groom}}});
    let grown = convert("cards.glb", &hair_cards(None, None), &ask(json!({"strands":40,"segments":4,"widthMm":2,"cover":0,"depthMm":0,"pixels":300}))).unwrap();
    let model = &grown.imported.model;
    assert_eq!(model.pieces.iter().map(|p| p.tress).collect::<Vec<_>>(), [Some(Tress::Cards), Some(Tress::Strands)]);
    assert_eq!(model.strand_pixels, 300.);
    let report = &grown.report["groom"];
    assert_eq!(
        [&report["strands"], &report["cards"], &report["bare"], &report["vertices"], &report["triangles"]],
        [&json!(40), &json!(2), &json!(0), &json!(400), &json!(320)]
    );
    assert_eq!((&report["widthMm"], &report["pixels"]), (&json!(2.0), &json!(300.0)));
    // A metre of card, and a little more for the sway of a lock.
    assert!((1000.0..1010.0).contains(&report["meanLengthMm"].as_f64().unwrap()), "{report}");
    // The reduced level holds the cards and one point for the strands. The
    // detailed level holds both in full.
    let detail = model.detail.as_ref().unwrap();
    assert_eq!((model.pieces[0].count, model.pieces[1].count), (12, 3));
    assert_eq!((detail.ranges[0][1], detail.ranges[1][1]), (12, 960));
    let [first, count] = detail.ranges[1];
    let stream = &grown.imported.detail;
    for &i in &stream.indices[first as usize..(first + count) as usize] {
        let v = &stream.vertices[i as usize];
        // Root to tip down the card, leaning a little into its lock, a
        // millimetre to each side of the line.
        assert!(flow::decode(v.normal).unwrap().dot(Vec3::NEG_Y) > 0.95);
        assert!((v.uv[0].abs() - 0.001).abs() < 1e-6 || v.uv[1] > 0.5, "{:?}", v.uv);
        assert!((0.0..=1.0).contains(&v.uv[1]) && v.pos[1] > -0.01 && v.pos[1] < 1.01);
    }
    // Left to itself the width grows until the strands cover their cards:
    // forty across two metres of card, three and a half deep.
    let wide = convert("cards.glb", &hair_cards(None, None), &ask(json!({"strands":40,"widestMm":5}))).unwrap();
    assert_eq!(wide.report["groom"]["widthMm"], 5.0);
    let wider = convert("cards.glb", &hair_cards(None, None), &ask(json!({"strands":2000,"widestMm":5}))).unwrap();
    assert_eq!(wider.report["groom"]["widthMm"], 3.5);
    // With no number asked, two metres of card would take 36,000 strands.
    // A model grows 12,000 that way at most.
    let many = convert("cards.glb", &hair_cards(None, None), &ask(json!(true))).unwrap();
    assert_eq!(many.report["groom"]["strands"], 12000);
    assert_eq!(many.report["groom"]["widthMm"], 0.3);
    assert_eq!(grown.report["fibreFlow"], wide.report["fibreFlow"]);
    assert_eq!(grown.report["fibreFlow"]["fromUv"], 8);
    // Strands carry their own colour and pass no test. The cards keep theirs.
    let (cards, hair) = (&model.pieces[0].material, &model.pieces[1].material);
    assert_eq!((hair.texture, hair.cutoff, hair.shading), (None, 0., cards.shading));
    // The stored model reads back with both forms.
    let again = Package::read(&grown.encode().unwrap()).unwrap();
    assert_eq!(again.imported.model.strand_pixels, 300.);
    assert_eq!(again.imported.model.pieces[1].tress, Some(Tress::Strands));
    assert_eq!(again.imported.detail.vertices.len(), stream.vertices.len());
    // Hair not asked to grow is as it was.
    for settings in [ask(json!(false)), json!({"materials":{"locks":{"shading":{"family":"hair"}}}})] {
        let plain = convert("cards.glb", &hair_cards(None, None), &settings).unwrap();
        assert_eq!(plain.imported.model.pieces.len(), 1);
        assert_eq!((plain.imported.model.pieces[0].tress, plain.imported.model.strand_pixels), (None, 0.));
        assert!(plain.report.get("groom").is_none() && plain.imported.model.detail.is_none());
    }
    // A setting for the whole model skips what is not hair. One on a
    // material that is not hair is refused, as is a setting it cannot read.
    let cloth = convert("cards.glb", &hair_cards(None, None), &json!({"groom":true})).unwrap();
    assert!(cloth.report.get("groom").is_none());
    for (settings, word) in [
        (json!({"materials":{"locks":{"groom":true}}}), "hair family"),
        (ask(json!({"strand":40})), "unknown groom setting"),
        (ask(json!({"segments":0})), "groom.segments"),
        (ask(json!(3)), "groom must be"),
    ] {
        let error = convert("cards.glb", &hair_cards(None, None), &settings).err().expect(word);
        assert!(format!("{error:#}").contains(word), "{error:#}");
    }
}

#[test]
fn hair_vertices_carry_root_to_tip_and_other_materials_do_not() {
    use art::visual::flow;
    let hair = json!({"materials":{"locks":{"shading":{"family":"hair","weight":0.66,"roughness":0.47}}}});
    let directions = |package: &Package| {
        package
            .imported
            .stream
            .vertices
            .iter()
            .map(|v| flow::decode(v.normal))
            .collect::<Vec<_>>()
    };
    // From the texture: V grows down both cards, mirrored or not.
    let plain = convert("cards.glb", &hair_cards(None, None), &hair).unwrap();
    assert_eq!(plain.imported.stream.vertices.len(), 8);
    for d in directions(&plain) {
        assert!(d.unwrap().dot(Vec3::NEG_Y) > 0.999, "{d:?}");
    }
    assert_eq!(
        plain.report["fibreFlow"],
        json!({"authored":0,"fromUv":8,"perPixel":0,"collapsedTriangles":0,"mirroredTriangles":2})
    );
    // An authored direction wins over the texture.
    let drawn = convert("cards.glb", &hair_cards(Some([1., 0., 0.]), None), &hair).unwrap();
    for d in directions(&drawn) {
        assert!(d.unwrap().dot(Vec3::X) > 0.999, "{d:?}");
    }
    assert_eq!(drawn.report["fibreFlow"]["authored"], 8);
    // A static node's rotation turns it with the surface. A quarter turn
    // about Z takes the mesh's +X to the world's +Y.
    let s = std::f32::consts::FRAC_1_SQRT_2;
    let turned = convert("cards.glb", &hair_cards(Some([1., 0., 0.]), Some([0., 0., s, s])), &hair).unwrap();
    for d in directions(&turned) {
        assert!(d.unwrap().dot(Vec3::Y) > 0.999, "{d:?}");
    }
    // Without the hair family the byte stays clear, as in every model
    // cooked before it existed.
    let cloth = convert("cards.glb", &hair_cards(None, None), &json!({})).unwrap();
    assert!(cloth.imported.stream.vertices.iter().all(|v| v.normal[3] == 0));
    assert!(cloth.report.get("fibreFlow").is_none());
    // The stored model reads back with the same bytes.
    let again = Package::read(&plain.encode().unwrap()).unwrap();
    assert_eq!(
        again.imported.stream.vertices.iter().map(|v| v.normal).collect::<Vec<_>>(),
        plain.imported.stream.vertices.iter().map(|v| v.normal).collect::<Vec<_>>()
    );
}

/// Build an unindexed static GLB covering `span x span` metres with `nx x nz`
/// quads (`2 * nx * nz` triangles). The right half (`x >= nx / 2`) uses a
/// tilted hard normal and offset UV along the center ridge to verify seam
/// preservation under lossless vertex welding.
fn unindexed_terrain_glb(nx: usize, nz: usize, span: f32) -> Vec<u8> {
    let mut f = Document::default();
    let mut positions = Vec::with_capacity(nx * nz * 6);
    let mut normals = Vec::with_capacity(nx * nz * 6);
    let mut uvs = Vec::with_capacity(nx * nz * 6);
    let mut indices = Vec::with_capacity(nx * nz * 6);
    let mid = nx / 2;
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for z in 0..nz {
        for x in 0..nx {
            let right = x >= mid;
            let n = if right { [0.6f32, 0.8, 0.] } else { [0f32, 1., 0.] };
            let uv_shift = if right { 0.5f32 } else { 0. };
            let vtx = |ix: usize, iz: usize| {
                let fx = ix as f32 / nx as f32;
                let fz = iz as f32 / nz as f32;
                let p = [fx * span, if ix >= mid { (ix - mid) as f32 * 0.05 } else { 0. }, fz * span];
                ([p[0], p[1], p[2]], [fx * 0.5 + uv_shift, fz])
            };
            let corners = [vtx(x, z), vtx(x + 1, z), vtx(x, z + 1), vtx(x + 1, z + 1)];
            for tri in [[0, 2, 1], [1, 2, 3]] {
                for k in tri {
                    let (p, uv) = corners[k];
                    for a in 0..3 {
                        lo[a] = lo[a].min(p[a]);
                        hi[a] = hi[a].max(p[a]);
                    }
                    indices.push(positions.len() as u32);
                    positions.push(p);
                    normals.push(n);
                    uvs.push(uv);
                }
            }
        }
    }
    let pos = f.add("VEC3", 5126, &positions);
    f.accessors[pos]["min"] = json!(lo);
    f.accessors[pos]["max"] = json!(hi);
    let norm = f.add("VEC3", 5126, &normals);
    let uv = f.add("VEC2", 5126, &uvs);
    let idx = f.add("SCALAR", 5125, &indices);
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"ground"}],
        "materials":[{"name":"stone","pbrMetallicRoughness":{"baseColorFactor":[0.7,0.7,0.7,1.0]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"NORMAL":norm,"TEXCOORD_0":uv},"indices":idx,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

#[test]
fn large_static_glb_welds_losslessly_chunks_spatially_and_stays_deterministic() {
    // 64 x 64 quads = 8,192 unindexed triangles (24,576 soup vertices) across 120 m x 120 m.
    // Smooth welded vertices: left half 33 * 65 = 2,145 + right half 33 * 65 = 2,145 = 4,290.
    // The centre ridge has a hard normal & UV seam so its 65 vertices must stay doubled!
    let raw = unindexed_terrain_glb(64, 64, 120.);
    let full = json!({"triangles": 16_000, "coarseTriangles": 16_000});
    let first = convert("ground.glb", &raw, &full).unwrap();
    let second = convert("ground.glb", &raw, &full).unwrap();
    // Determinism: identical settings cook byte-identically.
    assert_eq!(first.encode().unwrap(), second.encode().unwrap());
    // Lossless vertex welding collapses soup vertices to exact welded count (preserving the hard seam)
    // AND spatial chunking shares vertices across boundaries with zero duplication!
    assert_eq!(first.imported.stream.vertices.len(), 4_290);
    assert_eq!(first.report["weldedVertices"], 24_576 - 4_290);
    assert_eq!(first.imported.stream.indices.len(), 8_192 * 3);
    assert!(first.imported.model.detail.is_none());
    // Spatial chunking splits the 120 m piece into tight <= 32 m chunks.
    let pieces = &first.imported.model.pieces;
    assert!(pieces.len() >= 16 && pieces.len() <= 32, "expected 16..=32 spatial chunks, got {}", pieces.len());
    assert_eq!(first.report["spatialChunks"]["chunks"], pieces.len());
    assert!(first.report["spatialChunks"]["maxSpanMetres"].as_f64().unwrap() <= 32.0);
    for p in pieces {
        let span = (Vec3::from_array(p.max) - Vec3::from_array(p.min)).max_element();
        assert!(span <= 32.0, "piece AABB span {span} m exceeded 32 m");
    }
    // Deferred coarse LOD mode also splits cleanly and validates both streams.
    let lod = convert("ground.glb", &raw, &json!({"triangles": 16_000, "coarseTriangles": 1_200})).unwrap();
    assert!(lod.imported.model.detail.is_some());
    assert_eq!(lod.imported.model.pieces.len(), pieces.len());
    assert_eq!(lod.imported.detail.vertices.len(), 4_290);
    assert!(lod.imported.stream.indices.len() / 3 <= 1_400);
    // mergeStatic:false and explicit clustered:true skip spatial chunking.
    let unmerged = convert("ground.glb", &raw, &json!({"mergeStatic": false, "triangles": 16_000, "coarseTriangles": 16_000})).unwrap();
    assert_eq!(unmerged.imported.model.pieces.len(), 1);
    assert!(unmerged.report.get("spatialChunks").is_none());
    let clustered = convert("ground.glb", &raw, &json!({"clustered": true, "triangles": 16_000, "coarseTriangles": 16_000})).unwrap();
    assert_eq!(clustered.imported.model.pieces.len(), 1);
    assert!(clustered.report.get("spatialChunks").is_none());
    // clustered:true still benefits from lossless vertex welding!
    assert_eq!(clustered.imported.stream.vertices.len(), 4_290);
}

#[test]
fn spatial_chunks_opt_out_preserves_welding_contact_poses_and_validates_settings() {
    fn sample_height(stream: &art::visual::Stream, x: f32, z: f32) -> Option<f32> {
        let target = Vec3::new(x, 0., z);
        for tri in stream.indices.chunks_exact(3) {
            let a = Vec3::from_array(stream.vertices[tri[0] as usize].pos);
            let b = Vec3::from_array(stream.vertices[tri[1] as usize].pos);
            let c = Vec3::from_array(stream.vertices[tri[2] as usize].pos);
            let p = Vec3::new(a.x, 0., a.z);
            let q = Vec3::new(b.x, 0., b.z);
            let r = Vec3::new(c.x, 0., c.z);
            let whole = (q - p).cross(r - p).y;
            if whole.abs() <= 1e-8 {
                continue;
            }
            let u = (r - q).cross(target - q).y / whole;
            let v = (p - r).cross(target - r).y / whole;
            let w = (q - p).cross(target - p).y / whole;
            if u >= -1e-4 && v >= -1e-4 && w >= -1e-4 {
                return Some(u * a.y + v * b.y + w * c.y);
            }
        }
        None
    }

    // Two adjacent unindexed primitives sharing material "road" across x = 60 m (32x64 each ->
    // 8,192 total road tris over 120 m x 120 m) plus one large "plaza" primitive (64x32 ->
    // 4,096 tris over 120 m x 60 m), carrying RGBA vertex colors.
    fn multi_material_ground_glb() -> Vec<u8> {
        let mut f = Document::default();
        let mut add_strip = |x0: usize, x1: usize, z0: usize, z1: usize, z_offset: f32, alpha: u8| {
            let nx = 64usize;
            let nz = 64usize;
            let span = 120.0f32;
            let mut positions = Vec::new();
            let mut normals = Vec::new();
            let mut uvs = Vec::new();
            let mut colors = Vec::new();
            let mut indices = Vec::new();
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for z in z0..z1 {
                for x in x0..x1 {
                    let vtx = |ix: usize, iz: usize| {
                        let fx = ix as f32 / nx as f32;
                        let fz = iz as f32 / nz as f32;
                        let y = if ix >= 32 { (ix - 32) as f32 * 0.05 } else { 0.0 };
                        let p = [fx * span, y, fz * span + z_offset];
                        let c = [200u8, 160u8, 120u8, alpha];
                        (p, [fx, fz], c)
                    };
                    let corners = [vtx(x, z), vtx(x + 1, z), vtx(x, z + 1), vtx(x + 1, z + 1)];
                    for tri in [[0, 2, 1], [1, 2, 3]] {
                        for k in tri {
                            let (p, uv, c) = corners[k];
                            for a in 0..3 {
                                lo[a] = lo[a].min(p[a]);
                                hi[a] = hi[a].max(p[a]);
                            }
                            indices.push(positions.len() as u32);
                            positions.push(p);
                            normals.push([0f32, 1., 0.]);
                            uvs.push(uv);
                            colors.push(c);
                        }
                    }
                }
            }
            let pos = f.add("VEC3", 5126, &positions);
            f.accessors[pos]["min"] = json!(lo);
            f.accessors[pos]["max"] = json!(hi);
            let norm = f.add("VEC3", 5126, &normals);
            let uv = f.add("VEC2", 5126, &uvs);
            let col = f.add("VEC4", 5121, &colors);
            f.accessors[col]["normalized"] = json!(true);
            let idx = f.add("SCALAR", 5125, &indices);
            json!({"attributes":{"POSITION":pos,"NORMAL":norm,"TEXCOORD_0":uv,"COLOR_0":col},"indices":idx})
        };
        let mut road_west = add_strip(0, 32, 0, 64, 0.0, 128);
        road_west["material"] = json!(0);
        let mut road_east = add_strip(32, 64, 0, 64, 0.0, 128);
        road_east["material"] = json!(0);
        let mut plaza = add_strip(0, 64, 0, 32, 125.0, 200);
        plaza["material"] = json!(1);
        let doc = json!({
            "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0,"name":"district"}],
            "materials":[
                {"name":"road","pbrMetallicRoughness":{"baseColorFactor":[0.6,0.6,0.6,1.0]}},
                {"name":"plaza","pbrMetallicRoughness":{"baseColorFactor":[0.8,0.75,0.7,1.0]}}
            ],
            "meshes":[{"primitives":[road_west, road_east, plaza]}],
            "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
        });
        glb((doc, f.data))
    }

    // 1. Default (omitted), spatialChunks:true, and spatialChunks:null stay byte-identical with
    //    the exact existing multi-piece spatial chunk partition count.
    let raw = unindexed_terrain_glb(64, 64, 120.);
    let default_settings = json!({
        "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 8_192,
        "threshold": 90, "clustered": false
    });
    let omitted = convert("ground.glb", &raw, &default_settings).unwrap();
    let explicit_true = convert(
        "ground.glb",
        &raw,
        &json!({
            "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 8_192,
            "threshold": 90, "clustered": false, "spatialChunks": true
        }),
    )
    .unwrap();
    let explicit_null = convert(
        "ground.glb",
        &raw,
        &json!({
            "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 8_192,
            "threshold": 90, "clustered": false, "spatialChunks": null
        }),
    )
    .unwrap();
    assert_eq!(omitted.imported.model.pieces.len(), 16);
    assert_eq!(omitted.report["spatialChunks"]["chunks"], 16);
    assert_eq!(omitted.encode().unwrap(), explicit_true.encode().unwrap());
    assert_eq!(omitted.encode().unwrap(), explicit_null.encode().unwrap());

    // 2. spatialChunks:false with mergeStatic:true & clustered:false keeps ONE continuous welded
    //    piece while preserving exact vertex welding and ground-contact surface heights.
    let one_piece = convert(
        "ground.glb",
        &raw,
        &json!({
            "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 8_192,
            "threshold": 90, "clustered": false, "mergeStatic": true, "spatialChunks": false
        }),
    )
    .unwrap();
    assert_eq!(one_piece.imported.model.pieces.len(), 1);
    assert_eq!(one_piece.report["parts"], 1);
    assert!(one_piece.report.get("spatialChunks").is_none());
    assert!(one_piece.imported.model.detail.is_none());
    assert_eq!(one_piece.imported.stream.vertices.len(), 4_290);
    assert_eq!(one_piece.report["weldedVertices"], 24_576 - 4_290);
    assert_eq!(one_piece.imported.stream.indices.len(), 8_192 * 3);
    assert_eq!(one_piece.imported.model.pieces[0].min, [0.0, 0.0, 0.0]);
    assert_eq!(one_piece.imported.model.pieces[0].max, [120.0, 1.6, 120.0]);
    // Verify ground contact poses across chunk seams and ridge match the default import exactly.
    for &(x, z) in &[
        (15.0f32, 15.0f32),
        (30.0, 30.0),
        (60.0, 45.0),
        (75.5, 60.0),
        (90.0, 90.0),
        (118.0, 112.0),
    ] {
        let a = sample_height(&omitted.imported.stream, x, z).expect("default sample");
        let b = sample_height(&one_piece.imported.stream, x, z).expect("one-piece sample");
        assert!((a - b).abs() < 1e-5, "contact height mismatch at ({x}, {z}): {a} vs {b}");
    }

    // Contrast: mergeStatic:false keeps 1 piece too, but loses exact vertex welding (24,576 soup verts).
    let unmerged = convert(
        "ground.glb",
        &raw,
        &json!({
            "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 8_192,
            "threshold": 90, "clustered": false, "mergeStatic": false
        }),
    )
    .unwrap();
    assert_eq!(unmerged.imported.model.pieces.len(), 1);
    assert_eq!(unmerged.imported.stream.vertices.len(), 24_576);
    assert!(unmerged.report.get("weldedVertices").is_none());

    // Deferred LOD mode with spatialChunks:false also keeps 1 continuous piece in both LODs.
    let one_piece_lod = convert(
        "ground.glb",
        &raw,
        &json!({
            "visual": true, "pivot": "source", "triangles": 8_192, "coarseTriangles": 1_200,
            "threshold": 90, "clustered": false, "spatialChunks": false
        }),
    )
    .unwrap();
    assert_eq!(one_piece_lod.imported.model.pieces.len(), 1);
    assert!(one_piece_lod.report.get("spatialChunks").is_none());
    let detail = one_piece_lod.imported.model.detail.as_ref().expect("detail stream");
    assert_eq!(detail.ranges.len(), 1);
    assert_eq!(one_piece_lod.imported.detail.vertices.len(), 4_290);
    assert!(one_piece_lod.imported.stream.indices.len() / 3 <= 1_400);

    // 3. Multi-material / multi-primitive static GLB with RGBA vertex colors:
    //    default splits both material batches into many spatial pieces; spatialChunks:false
    //    produces one continuous welded piece per source material (2 pieces) with RGBA preserved.
    let district = multi_material_ground_glb();
    let district_default = convert(
        "district.glb",
        &district,
        &json!({
            "visual": true, "pivot": "source", "vertexColors": "rgba",
            "triangles": 12_288, "coarseTriangles": 12_288, "threshold": 90, "clustered": false
        }),
    )
    .unwrap();
    assert!(district_default.imported.model.pieces.len() > 2);
    assert_eq!(district_default.report["spatialChunks"]["batches"], 2);

    let district_welded = convert(
        "district.glb",
        &district,
        &json!({
            "visual": true, "pivot": "source", "vertexColors": "rgba",
            "triangles": 12_288, "coarseTriangles": 12_288, "threshold": 90,
            "clustered": false, "mergeStatic": true, "spatialChunks": false
        }),
    )
    .unwrap();
    assert_eq!(district_welded.imported.model.pieces.len(), 2);
    assert_eq!(district_welded.report["parts"], 2);
    assert!(district_welded.report.get("spatialChunks").is_none());
    // Road: 65 * 65 = 4,225 welded verts across both merged halves; Plaza: 65 * 33 = 2,145 verts.
    assert_eq!(district_welded.imported.stream.vertices.len(), 65 * 65 + 65 * 33);
    assert_eq!(
        district_welded.report["weldedVertices"],
        (12_288 * 3) - (65 * 65 + 65 * 33)
    );
    let mut names: Vec<_> = district_welded
        .imported
        .model
        .pieces
        .iter()
        .map(|p| p.material_name.as_deref().unwrap_or(""))
        .collect();
    names.sort_unstable();
    assert_eq!(names, vec!["plaza", "road"]);
    // Verify RGBA vertex alpha was preserved on both source materials (128 on road, 200 on plaza).
    for part in &district_welded.imported.model.pieces {
        let want_alpha = if part.material_name.as_deref() == Some("road") { 128 } else { 200 };
        let ids = &district_welded.imported.stream.indices
            [part.first as usize..(part.first + part.count) as usize];
        assert!(ids
            .iter()
            .all(|&i| district_welded.imported.stream.vertices[i as usize].color[3] == want_alpha));
    }

    // 4. End-to-end `asset.import` + `models.prepare`: re-preparing an already-chunked model
    //    with spatialChunks:false re-welds into 1 continuous piece, and invalid spatialChunks
    //    is rejected in models.prepare as well.
    let base = std::env::temp_dir().join(format!(
        "engine-spatial-chunks-test-{}-{}",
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
    fs::write(base.join("assets/ground.glb"), &raw).unwrap();
    let mut p = project::template("blank").unwrap();
    let imported = assets::import(
        &base,
        &mut p,
        &json!({
            "id": "ground_chunked", "path": "assets/ground.glb",
            "author": "Test", "license": "Test fixture", "distribute": true,
            "settings": {
                "visual": true, "pivot": "source", "triangles": 8_192,
                "coarseTriangles": 8_192, "threshold": 90, "clustered": false
            }
        }),
    )
    .unwrap();
    assert_eq!(imported["report"]["parts"], 16);
    assert_eq!(imported["report"]["spatialChunks"]["chunks"], 16);
    let prepared = prep::prepare(
        &base,
        &mut p,
        &json!({
            "id": "ground_welded",
            "source": "ground_chunked",
            "settings": {"triangles": 8_192, "coarseTriangles": 8_192, "spatialChunks": false}
        }),
    )
    .unwrap();
    assert_eq!(prepared["report"]["parts"], 1);
    assert_eq!(prepared["report"]["vertices"], 4_290);
    assert!(prepared["report"].get("spatialChunks").is_none());
    let bad_prep = prep::prepare(
        &base,
        &mut p,
        &json!({
            "id": "ground_bad",
            "source": "ground_chunked",
            "settings": {"spatialChunks": "yes"}
        }),
    )
    .err()
    .expect("models.prepare accepted invalid spatialChunks")
    .to_string();
    assert!(bad_prep.contains("spatialChunks must be true or false"), "{bad_prep}");

    // 5. Invalid non-boolean spatialChunks settings are rejected cleanly in every mode.
    let small = terrain_tile(4, 4.);
    for bad in [json!("yes"), json!("false"), json!(123), json!(0), json!({}), json!([])] {
        for (label, bytes, extra) in [
            ("large", raw.as_slice(), json!({"triangles": 8_192, "coarseTriangles": 8_192})),
            ("unmerged", raw.as_slice(), json!({"mergeStatic": false})),
            ("clustered", raw.as_slice(), json!({"clustered": true})),
            ("small", small.as_slice(), json!({})),
        ] {
            let mut opts = extra;
            opts["spatialChunks"] = bad.clone();
            let err = convert("tile.glb", bytes, &opts)
                .err()
                .unwrap_or_else(|| panic!("{label} accepted invalid spatialChunks={bad}"))
                .to_string();
            assert!(
                err.contains("spatialChunks must be true or false"),
                "{label} ({bad}): {err}"
            );
        }
    }

    // 6. Schema exposes spatialChunks with boolean type and default true.
    let mut schema = json!({"type": "object", "properties": {"settings": {"type": "object"}}});
    prep::guide::schema("models.prepare", &mut schema);
    let sp = &schema["properties"]["settings"]["properties"]["spatialChunks"];
    assert_eq!(sp["type"], json!("boolean"));
    assert_eq!(sp["default"], json!(true));
    assert!(sp["description"].as_str().unwrap().contains("continuous welded piece"));
    assert!(schema["properties"]["settings"]["properties"]["mergeStatic"]["description"]
        .as_str()
        .unwrap()
        .contains("spatialChunks"));
}

/// A flat square of `n` by `n` quads.
fn dense(n: usize) -> Vec<u8> {
    let mut f = Document::default();
    let mut positions = Vec::with_capacity((n + 1) * (n + 1));
    let mut normals = Vec::with_capacity((n + 1) * (n + 1));
    let mut uvs = Vec::with_capacity((n + 1) * (n + 1));
    for z in 0..=n {
        for x in 0..=n {
            let fx = x as f32 / n as f32;
            let fz = z as f32 / n as f32;
            positions.push([fx * 10., 0., fz * 10.]);
            normals.push([0f32, 1., 0.]);
            uvs.push([fx, fz]);
        }
    }
    let mut indices = Vec::with_capacity(n * n * 6);
    let row = (n + 1) as u32;
    for z in 0..n as u32 {
        for x in 0..n as u32 {
            let a = z * row + x;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    let pos = f.add("VEC3", 5126, &positions);
    f.accessors[pos]["min"] = json!([0., 0., 0.]);
    f.accessors[pos]["max"] = json!([10., 0., 10.]);
    let norm = f.add("VEC3", 5126, &normals);
    let uv = f.add("VEC2", 5126, &uvs);
    let idx = f.add("SCALAR", 5125, &indices);
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"dense"}],
        "materials":[{"name":"mat","pbrMetallicRoughness":{"baseColorFactor":[0.5,0.5,0.5,1.0]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"NORMAL":norm,"TEXCOORD_0":uv},"indices":idx,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

#[test]
fn a_detailed_level_keeps_every_triangle_of_a_large_model() {
    // Two triangles a quad: more than the 500,000 that every model was once cut down to.
    let raw = dense(512);
    let whole = convert("dense.glb", &raw, &json!({"triangles": 600_000, "coarseTriangles": 2_000, "clustered": true})).unwrap();
    assert_eq!(whole.report["triangles"], json!(524_288));
    let refused = convert("dense.glb", &raw, &json!({"triangles": 100_000_001})).err().unwrap().to_string();
    assert!(refused.contains("100000000"), "{refused}");
}

#[test]
fn dense_non_clustered_static_import_emits_cluster_advisory_warning() {
    // 182 x 182 quads = 66,248 triangles >= ADVICE_MODEL_TRIANGLES (65,536).
    let raw = dense(182);
    let omitted = convert("dense.glb", &raw, &json!({"triangles": 80_000, "coarseTriangles": 80_000})).unwrap();
    let warnings = omitted.report["warnings"].to_string();
    assert!(warnings.contains("65536") && warnings.contains("settings.clustered"), "{warnings}");
    for mode in [json!(false), json!(true), json!("auto")] {
        let explicit = convert("dense.glb", &raw, &json!({"triangles": 80_000, "coarseTriangles": 80_000, "clustered": mode})).unwrap();
        assert!(!explicit.report["warnings"].to_string().contains("settings.clustered"), "{mode}: {}", explicit.report["warnings"]);
    }
}

#[test]
fn geometry_budget_diagnostics_report_totals_and_honor_project_overrides() {
    let dir = std::env::temp_dir().join(format!("pe-geom-budget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let base = dir.join("proj");
    std::fs::create_dir_all(base.join("assets")).unwrap();
    let mut f = Document::default();
    let n = 16usize;
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            positions.push([x as f32, ((x * z) % 3) as f32 * 0.1, z as f32]);
            normals.push([0f32, 1., 0.]);
            uvs.push([x as f32 / n as f32, z as f32 / n as f32]);
        }
    }
    let mut indices = Vec::new();
    let row = (n + 1) as u32;
    for z in 0..n as u32 {
        for x in 0..n as u32 {
            let a = z * row + x;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    let pos = f.add("VEC3", 5126, &positions);
    f.accessors[pos]["min"] = json!([0., 0., 0.]);
    f.accessors[pos]["max"] = json!([16., 0.2, 16.]);
    let norm = f.add("VEC3", 5126, &normals);
    let uv = f.add("VEC2", 5126, &uvs);
    let idx = f.add("SCALAR", 5125, &indices);
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"grid"}],
        "materials":[{"name":"mat","pbrMetallicRoughness":{"baseColorFactor":[0.5,0.5,0.5,1.0]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"NORMAL":norm,"TEXCOORD_0":uv},"indices":idx,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    let raw = glb((doc, f.data));
    let (pkg_bytes, _) = import_local("grid.glb", &raw, &json!({"triangles": 1000, "coarseTriangles": 100})).unwrap();
    let digest = world::digest(&pkg_bytes);
    std::fs::write(base.join("assets/grid.vmd"), &pkg_bytes).unwrap();

    let mut p = world::fixtures::example();
    p.assets.insert(
        "terrain_half".into(),
        world::Asset {
            digest,
            format: "model".into(),
            source: "assets/grid.vmd".into(),
            license: "CC0".into(),
            author: String::new(),
            distribute: true,
            bytes: pkg_bytes.len(),
            settings: json!({}),
        },
    );
    p.scene.entities.push(serde_json::from_value(json!({
        "id": "ground",
        "name": "Ground",
        "components": { "Visual": { "kind": "model", "asset": "terrain_half" } }
    })).unwrap());

    let usage = geometry_usage(&base, &p).unwrap();
    let total_v = usage["total"]["vertices"].as_u64().unwrap() as usize;
    let total_i = usage["total"]["indices"].as_u64().unwrap() as usize;
    assert!(total_v > 0 && total_i > 0);
    assert_eq!(usage["topContributors"][0]["asset"], "terrain_half");

    // Failing vertex budget reports exact observed count, limit, and contributor.
    p.game.budgets = Some(world::Budgets {
        geometry: Some(world::GeometryBudgets { vertices: Some(total_v - 1), indices: None }),
        ..Default::default()
    });
    let err_v = for_project(&base, &p).err().unwrap().to_string();
    assert!(
        err_v.contains("geometry.vertices") && err_v.contains("terrain_half") && err_v.contains(&total_v.to_string()),
        "{err_v}"
    );

    // Failing index budget reports geometry.indices and contributor.
    p.game.budgets = Some(world::Budgets {
        geometry: Some(world::GeometryBudgets { vertices: Some(total_v + 10), indices: Some(total_i - 1) }),
        ..Default::default()
    });
    let err_i = for_project(&base, &p).err().unwrap().to_string();
    assert!(err_i.contains("geometry.indices") && err_i.contains("terrain_half"), "{err_i}");

    // Exact limits pass and emit >=85% near-capacity warnings.
    p.game.budgets = Some(world::Budgets {
        geometry: Some(world::GeometryBudgets { vertices: Some(total_v), indices: Some(total_i) }),
        ..Default::default()
    });
    let ok = for_project(&base, &p).unwrap();
    assert_eq!(ok.usage["warnings"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

fn terrain_tile(n: usize, extent: f32) -> Vec<u8> {
    let mut f = Document::default();
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            let fx = x as f32 / n as f32;
            let fz = z as f32 / n as f32;
            // Curved hills along the outer border + interior ridges.
            let y = (fx * std::f32::consts::PI).sin() * 1.5 + (fz * std::f32::consts::PI).sin() * 1.5;
            positions.push([fx * extent, y, fz * extent]);
            normals.push([0f32, 1., 0.]);
            uvs.push([fx, fz]);
        }
    }
    let mut indices = Vec::new();
    let row = (n + 1) as u32;
    for z in 0..n as u32 {
        for x in 0..n as u32 {
            let a = z * row + x;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    let pos = f.add("VEC3", 5126, &positions);
    f.accessors[pos]["min"] = json!([0., 0., 0.]);
    f.accessors[pos]["max"] = json!([extent, 3., extent]);
    let norm = f.add("VEC3", 5126, &normals);
    let uv = f.add("VEC2", 5126, &uvs);
    let idx = f.add("SCALAR", 5125, &indices);
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"terrain_tile"}],
        "materials":[{"name":"mat","pbrMetallicRoughness":{"baseColorFactor":[0.4,0.6,0.3,1.0]}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"NORMAL":norm,"TEXCOORD_0":uv},"indices":idx,"material":0}]}],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    glb((doc, f.data))
}

#[test]
fn coarse_lock_borders_and_error_bound_preserve_open_terrain_boundary() {
    let raw = terrain_tile(12, 10.);
    // Aggressive coarse cap (8 tris) with lockBorders + maxCoarseError must keep all 4*n border vertices intact.
    let locked = convert(
        "tile.glb",
        &raw,
        &json!({"triangles": 500, "coarseTriangles": 8, "lockBorders": true, "maxCoarseError": 0.02}),
    )
    .unwrap();
    assert_eq!(locked.report["coarsePolicy"]["lockBorders"], true);
    let fine_verts = &locked.imported.detail.vertices;
    let coarse_verts = &locked.imported.stream.vertices;
    let border_count = fine_verts
        .iter()
        .filter(|v| v.pos[0].abs() < 1e-3 || (v.pos[0] - 10.).abs() < 1e-3 || v.pos[2].abs() < 1e-3 || (v.pos[2] - 10.).abs() < 1e-3)
        .count();
    let kept_border = fine_verts
        .iter()
        .filter(|v| v.pos[0].abs() < 1e-3 || (v.pos[0] - 10.).abs() < 1e-3 || v.pos[2].abs() < 1e-3 || (v.pos[2] - 10.).abs() < 1e-3)
        .filter(|fv| coarse_verts.iter().any(|cv| Vec3::from_array(cv.pos).distance(Vec3::from_array(fv.pos)) < 1e-3))
        .count();
    assert_eq!(kept_border, border_count, "locked border vertices were collapsed in coarse LOD");
    // Invalid settings are rejected.
    assert!(convert("tile.glb", &raw, &json!({"lockBorders": "yes"})).is_err());
    assert!(convert("tile.glb", &raw, &json!({"maxCoarseError": 0.0})).is_err());
    assert!(convert("tile.glb", &raw, &json!({"maxCoarseError": 1.5})).is_err());
}

#[test]
fn preserve_shells_is_optional_validated_and_reported() {
    let raw = terrain_tile(12, 10.);
    let settings = json!({"triangles": 500, "coarseTriangles": 8, "preserveShells": true});
    let made = convert("tile.glb", &raw, &settings).unwrap();
    assert_eq!(made.report["coarsePolicy"]["preserveShells"], true);
    assert!(convert("tile.glb", &raw, &json!({"preserveShells": "yes"})).is_err());
    let regular = convert("tile.glb", &raw, &json!({})).unwrap();
    let off = convert("tile.glb", &raw, &json!({"preserveShells": false})).unwrap();
    assert_eq!(regular.imported.stream.indices, off.imported.stream.indices);
    assert!(regular.report.get("coarsePolicy").is_none());
}

fn terrain_boundary(
    stream: &art::visual::Stream,
    first: u32,
    count: u32,
) -> std::collections::BTreeSet<[[u32; 3]; 2]> {
    let mut edges = std::collections::BTreeSet::new();
    for tri in stream.indices[first as usize..(first + count) as usize].chunks_exact(3) {
        for i in 0..3 {
            let mut edge = [tri[i], tri[(i + 1) % 3]]
                .map(|j| stream.vertices[j as usize].pos.map(f32::to_bits));
            edge.sort_unstable();
            if !edges.insert(edge) {
                edges.remove(&edge);
            }
        }
    }
    edges
}

#[test]
fn multi_level_chunks_preserve_each_cut_across_coarse_and_intermediate_lods() {
    let raw = terrain_tile(80, 160.);
    let mut settings = json!({
        "triangles": 12800, "coarseTriangles": 400, "threshold": 90,
        "levels": [{"triangles": 5200, "below": 200}], "pivot": "source"
    });
    let made = convert("tile.glb", &raw, &settings).unwrap();
    let pack = &made.imported;
    let fine = &pack.model.detail.as_ref().unwrap().ranges;
    let mid = &pack.model.steps[0].ranges;
    assert!(fine.len() > 1);
    let middle: usize = mid.iter().map(|r| r[1] as usize).sum();
    assert!(pack.stream.indices.len() < middle && middle < 12800 * 3);
    for (i, part) in pack.model.pieces.iter().enumerate() {
        let outline = terrain_boundary(&pack.detail, fine[i][0], fine[i][1]);
        assert!(!outline.is_empty());
        assert_eq!(terrain_boundary(&pack.stream, part.first, part.count), outline, "coarse {i}");
        assert_eq!(terrain_boundary(&pack.detail, mid[i][0], mid[i][1]), outline, "middle {i}");
    }
    // Explicitly free borders still permit the aggressive independent reduction.
    settings["lockBorders"] = json!(false);
    let free = convert("tile.glb", &raw, &settings).unwrap();
    assert!(free.imported.stream.indices.len() < pack.stream.indices.len());
}

#[test]
fn locked_terrain_preserves_boundaries_after_spatial_chunking() {
    // An entire strip of a larger terrain tile can be visible at its coarse LOD.
    // Check both sides of internal seams, even when the adjacent chunk is detailed.
    let raw = terrain_tile(80, 160.);
    let locked = convert(
        "tile.glb",
        &raw,
        &json!({
            "triangles": 15000, "coarseTriangles": 400,
            "mergeStatic": true, "clustered": false, "pivot": "source",
            "lockBorders": true, "maxCoarseError": 0.2
        }),
    )
    .unwrap();
    let pack = &locked.imported;
    let ranges = &pack.model.detail.as_ref().unwrap().ranges;
    assert!(ranges.len() > 1);
    assert_eq!(ranges.len(), pack.model.pieces.len());
    assert!(pack.stream.indices.len() < pack.detail.indices.len());
    for (i, (part, &[first, count])) in pack.model.pieces.iter().zip(ranges).enumerate() {
        let fine = terrain_boundary(&pack.detail, first, count);
        let lite = terrain_boundary(&pack.stream, part.first, part.count);
        assert!(!fine.is_empty());
        assert_eq!(fine.symmetric_difference(&lite).count(), 0, "chunk {i}");
    }

    // Relative to the span of a smaller chunk, a tight error cap can prevent
    // any simplification. Such a tile should need just one geometry page.
    let strict = convert(
        "tile.glb",
        &raw,
        &json!({
            "triangles": 15000, "coarseTriangles": 400,
            "mergeStatic": true, "clustered": false, "pivot": "source",
            "lockBorders": true, "maxCoarseError": 0.01
        }),
    )
    .unwrap();
    assert!(strict.imported.model.pieces.len() > 1);
    assert!(strict.imported.model.detail.is_none());
    assert_eq!(strict.imported.stream.indices.len(), 80 * 80 * 6);
}

#[test]
fn foliage_wind_weights_support_gltf_attribute_height_fallback_and_anchored_roots() {
    fn tree_glb(
        crown_weights: Option<&[f32]>,
        trunk_weights: Option<&[f32]>,
        crown_extras: Option<Value>,
    ) -> Vec<u8> {
        let mut f = Document::default();
        // Trunk quad (Y = 0..4, opaque bark)
        let trunk_pos = [
            [-0.2f32, 0., 0.],
            [0.2, 0., 0.],
            [0.2, 4., 0.],
            [-0.2, 4., 0.],
        ];
        let trunk_nrm = [[0f32, 0., 1.]; 4];
        let trunk_uv = [[0f32, 0.], [1., 0.], [1., 1.], [0., 1.]];
        let quad_idx = [0u32, 1, 2, 0, 2, 3];
        let tp = f.add("VEC3", 5126, &trunk_pos);
        f.accessors[tp]["min"] = json!([-0.2, 0., 0.]);
        f.accessors[tp]["max"] = json!([0.2, 4., 0.]);
        let tn = f.add("VEC3", 5126, &trunk_nrm);
        let tu = f.add("VEC2", 5126, &trunk_uv);
        let ti = f.add("SCALAR", 5125, &quad_idx);

        // Crown quad (Y = 2..8, masked tree-foliage)
        let crown_pos = [
            [-1.5f32, 2., 0.],
            [1.5, 2., 0.],
            [1.5, 8., 0.],
            [-1.5, 8., 0.],
        ];
        let cp = f.add("VEC3", 5126, &crown_pos);
        f.accessors[cp]["min"] = json!([-1.5, 2., 0.]);
        f.accessors[cp]["max"] = json!([1.5, 8., 0.]);
        let cn = f.add("VEC3", 5126, &trunk_nrm);
        let cu = f.add("VEC2", 5126, &trunk_uv);
        let ci = f.add("SCALAR", 5125, &quad_idx);

        let mut trunk_attrs = json!({"POSITION":tp,"NORMAL":tn,"TEXCOORD_0":tu});
        if let Some(w) = trunk_weights {
            trunk_attrs["_WIND_WEIGHT"] = json!(f.add("SCALAR", 5126, w));
        }
        let mut crown_attrs = json!({"POSITION":cp,"NORMAL":cn,"TEXCOORD_0":cu});
        if let Some(w) = crown_weights {
            crown_attrs["_WIND_WEIGHT"] = json!(f.add("SCALAR", 5126, w));
        }
        let mut crown_mat = json!({
            "name": "tree-foliage",
            "alphaMode": "MASK",
            "alphaCutoff": 0.5,
            "pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.5, 0.2, 1.0]}
        });
        if let Some(ex) = crown_extras {
            crown_mat["extras"] = ex;
        }
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0, 1]}],
            "nodes": [
                {"name": "trunk", "mesh": 0},
                {"name": "crown", "mesh": 1}
            ],
            "materials": [
                {"name": "bark", "pbrMetallicRoughness": {"baseColorFactor": [0.3, 0.2, 0.1, 1.0]}},
                crown_mat
            ],
            "meshes": [
                {"primitives": [{"attributes": trunk_attrs, "indices": ti, "material": 0}]},
                {"primitives": [{"attributes": crown_attrs, "indices": ci, "material": 1}]}
            ],
            "buffers": [{"byteLength": f.data.len()}],
            "bufferViews": f.views,
            "accessors": f.accessors
        });
        glb((doc, f.data))
    }

    // 1. Default import without opt-in keeps both pieces completely rigid and unchanged.
    let plain = convert("tree.glb", &tree_glb(None, None, None), &json!({"pivot": "floor"})).unwrap();
    assert!(plain.imported.model.pieces.iter().all(|p| p.material.wind.is_none()));
    assert!(plain.imported.stream.vertices.iter().all(|v| v.normal[3] == 0));
    assert!(plain.report.get("wind").is_none());

    // 2. Explicit _WIND_WEIGHT attribute enables wind on crown while zero-weighted trunk stays rigid,
    //    even across mergeStatic + rotation bake.
    let authored_glb = tree_glb(
        Some(&[0.0, 0.0, 1.0, 1.0]),
        Some(&[0.0, 0.0, 0.0, 0.0]),
        None,
    );
    let authored = convert(
        "tree.glb",
        &authored_glb,
        &json!({
            "pivot": "floor",
            "mergeStatic": true,
            "rotation": [0.0, 0.7, 0.0],
            "wind": {"amplitude": 0.25, "flutter": 0.05, "frequency": 1.5}
        }),
    )
    .unwrap();
    assert_eq!(authored.imported.model.pieces.len(), 2);
    let rigid_pieces = authored.imported.model.pieces.iter().filter(|p| p.material.wind.is_none()).count();
    let wind_pieces: Vec<_> = authored.imported.model.pieces.iter().filter(|p| p.material.wind.is_some()).collect();
    assert_eq!(rigid_pieces, 1, "zero-weighted trunk must stay rigid");
    assert_eq!(wind_pieces.len(), 1, "weighted crown must carry wind parameters");
    let cfg = wind_pieces[0].material.wind.unwrap();
    assert!((cfg.amplitude - 0.25).abs() < 1e-6 && (cfg.flutter - 0.05).abs() < 1e-6 && (cfg.frequency - 1.5).abs() < 1e-6);
    let p_wind = wind_pieces[0];
    let crown_verts: Vec<_> = authored.imported.stream.indices[p_wind.first as usize..(p_wind.first + p_wind.count) as usize]
        .iter()
        .map(|&idx| authored.imported.stream.vertices[idx as usize])
        .collect();
    // Bottom vertices (anchored) have exact weight 0; top vertices have full weight 127.
    assert!(crown_verts.iter().any(|v| v.pos[1] < 3.0 && v.normal[3] == 0));
    assert!(crown_verts.iter().any(|v| v.pos[1] > 7.0 && v.normal[3] == 127));
    assert_eq!(authored.report["wind"]["pieces"], 1);
    assert_eq!(authored.report["wind"]["authored"], 4);

    // 3. Explicit wind:false suppresses even an authored _WIND_WEIGHT attribute.
    let disabled = convert("tree.glb", &authored_glb, &json!({"pivot": "floor", "wind": false})).unwrap();
    assert!(disabled.imported.model.pieces.iter().all(|p| p.material.wind.is_none()));
    assert!(disabled.imported.stream.vertices.iter().all(|v| v.normal[3] == 0));

    // 4. Height-from-root fallback when model-wide wind:true is set on a tree without _WIND_WEIGHT:
    //    trunk (non-foliage) stays rigid; tree-foliage gets anchored height-from-root weights.
    let height_wind = convert(
        "tree.glb",
        &tree_glb(None, None, None),
        &json!({"pivot": "floor", "wind": {"amplitude": 0.18, "rootHeight": 2.0}}),
    )
    .unwrap();
    assert_eq!(height_wind.imported.model.pieces.iter().filter(|p| p.material.wind.is_none()).count(), 1);
    let p_h = height_wind.imported.model.pieces.iter().find(|p| p.material.wind.is_some()).unwrap();
    for &idx in &height_wind.imported.stream.indices[p_h.first as usize..(p_h.first + p_h.count) as usize] {
        let v = height_wind.imported.stream.vertices[idx as usize];
        if v.pos[1] <= 2.01 {
            assert_eq!(v.normal[3], 0, "vertex at rootHeight must be anchored (0)");
        } else {
            assert_eq!(v.normal[3], 127, "vertex at top of crown must reach full bend weight");
        }
    }

    // 5. Carried extras.psychoengine.wind + shading:foliage works out of the box.
    let carried = convert(
        "tree.glb",
        &tree_glb(
            Some(&[0.0, 0.0, 0.8, 0.8]),
            None,
            Some(json!({"psychoengine": {"version": 1, "shading": {"family": "foliage"}, "wind": {"amplitude": 0.2}}})),
        ),
        &json!({"pivot": "floor"}),
    )
    .unwrap();
    let carried_crown = carried.imported.model.pieces.iter().find(|p| p.material.wind.is_some()).unwrap();
    assert_eq!(carried_crown.material.shading.map(|s| s.family), Some(world::shading::Family::Foliage));
    assert!((carried_crown.material.wind.unwrap().amplitude - 0.2).abs() < 1e-6);

    // A crown of one card is no canopy to thin out, so keepFoliage says so and cooks the same bytes.
    let kept = convert("tree.glb", &authored_glb, &json!({"pivot": "floor", "keepFoliage": true})).unwrap();
    let usual = convert("tree.glb", &authored_glb, &json!({"pivot": "floor"})).unwrap();
    assert_eq!(kept.encode().unwrap(), usual.encode().unwrap());
    assert!(kept.report.get("foliage").is_none() && kept.report["warnings"].to_string().contains("keepFoliage"));
    for settings in [
        json!({"keepFoliage": "yes"}),
        json!({"keepFoliage": true, "mergeStatic": false}),
        json!({"keepFoliage": true, "lockBorders": true}),
    ] {
        assert!(convert("tree.glb", &authored_glb, &settings).is_err());
    }

    // 6. Validation rejects invalid wind parameters and incompatible families.
    assert!(convert("tree.glb", &tree_glb(None, None, None), &json!({"wind": {"amplitude": 0.0}})).is_err());
    assert!(convert("tree.glb", &tree_glb(None, None, None), &json!({"wind": {"amplitude": 5.0}})).is_err());
    assert!(convert(
        "tree.glb",
        &tree_glb(None, None, None),
        &json!({"materials": {"bark": {"shading": {"family": "skin"}, "wind": true}}})
    ).is_err());
}

#[test]
fn imported_material_wetness_supports_defaults_overrides_carried_extras_and_validation() {
    let build_glb = |bark_extras: Option<Value>| {
        let mut bin = Vec::new();
        let mut push_f32 = |data: &[f32]| {
            let offset = bin.len();
            for &v in data {
                bin.extend_from_slice(&v.to_le_bytes());
            }
            (offset, bin.len() - offset)
        };
        let pos_a = push_f32(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        let pos_b = push_f32(&[2., 0., 0., 3., 0., 0., 2., 1., 0.]);
        let norm = push_f32(&[0., 0., 1., 0., 0., 1., 0., 0., 1.]);
        let uv = push_f32(&[0., 0., 1., 0., 0., 1.]);
        let mut bark_mat = json!({
            "name": "bark",
            "pbrMetallicRoughness": {"baseColorFactor": [0.4, 0.3, 0.2, 1.0], "roughnessFactor": 0.9, "metallicFactor": 0.0}
        });
        if let Some(ex) = bark_extras {
            bark_mat["extras"] = ex;
        }
        let doc = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "prop", "mesh": 0}],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 0},
                {"attributes": {"POSITION": 1, "NORMAL": 2, "TEXCOORD_0": 3}, "material": 1}
            ]}],
            "materials": [
                bark_mat,
                {"name": "metal", "pbrMetallicRoughness": {"baseColorFactor": [0.4, 0.3, 0.2, 1.0], "roughnessFactor": 0.9, "metallicFactor": 0.0}}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2, 0, 0], "max": [3, 1, 0]},
                {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC2"}
            ],
            "bufferViews": [
                {"buffer": 0, "byteOffset": pos_a.0, "byteLength": pos_a.1},
                {"buffer": 0, "byteOffset": pos_b.0, "byteLength": pos_b.1},
                {"buffer": 0, "byteOffset": norm.0, "byteLength": norm.1},
                {"buffer": 0, "byteOffset": uv.0, "byteLength": uv.1}
            ],
            "buffers": [{"byteLength": bin.len()}]
        });
        glb((doc, bin))
    };

    // 1. Default wetness is 1.0 and omitted from serialized Finish JSON. Materials of different
    //    names stay apart even when they look the same, so each slot can be assigned on its own.
    let plain = convert("prop.glb", &build_glb(None), &json!({})).unwrap();
    assert_eq!(plain.imported.model.pieces.len(), 2);
    assert_eq!(plain.imported.model.pieces[0].material.wetness, 1.0);
    let json_text = serde_json::to_string(&plain.imported.model.pieces[0].material).unwrap();
    assert!(!json_text.contains("wetness"), "default wetness must be omitted: {json_text}");

    // 2. Per-material wetness overrides model-wide wetness and prevents merging disparate materials.
    let split = convert(
        "prop.glb",
        &build_glb(None),
        &json!({"wetness": 0.4, "materials": {"bark": {"wetness": 0.0}}}),
    )
    .unwrap();
    assert_eq!(split.imported.model.pieces.len(), 2);
    let mut values: Vec<f32> = split
        .imported
        .model
        .pieces
        .iter()
        .map(|p| p.material.wetness)
        .collect();
    values.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(values, vec![0.0, 0.4]);

    // 3. Carried extras.psychoengine.wetness works, is overridden by per-material setting, and resets with null.
    let carried_glb = build_glb(Some(json!({"psychoengine": {"version": 1, "wetness": 0.25}})));
    let carried = convert("prop.glb", &carried_glb, &json!({})).unwrap();
    assert_eq!(carried.imported.model.pieces.len(), 2);
    assert!(carried.imported.model.pieces.iter().any(|p| (p.material.wetness - 0.25).abs() < 1e-6));
    assert!(carried.imported.model.pieces.iter().any(|p| (p.material.wetness - 1.0).abs() < 1e-6));

    let reset = convert(
        "prop.glb",
        &carried_glb,
        &json!({"materials": {"bark": {"wetness": null}}}),
    )
    .unwrap();
    assert_eq!(reset.imported.model.pieces.len(), 2);
    assert!(reset.imported.model.pieces.iter().all(|p| p.material.wetness == 1.0));

    // 4. Out-of-range and non-numeric wetness settings are rejected.
    assert!(convert("prop.glb", &build_glb(None), &json!({"wetness": -0.1})).is_err());
    assert!(convert("prop.glb", &build_glb(None), &json!({"wetness": 1.2})).is_err());
    assert!(convert("prop.glb", &build_glb(None), &json!({"materials": {"bark": {"wetness": "dry"}}})).is_err());

    // 5. world::Visual validation accepts [0,1] on geometry and rejects invalid values or groups.
    let p = world::fixtures::example();
    let ok = world::Visual { kind: "box".into(), wetness: Some(0.0), ..Default::default() };
    ok.validate(&p).unwrap();
    assert!(world::Visual { kind: "box".into(), wetness: Some(-0.01), ..Default::default() }.validate(&p).is_err());
    assert!(world::Visual { kind: "box".into(), wetness: Some(1.01), ..Default::default() }.validate(&p).is_err());
    assert!(world::Visual {
        kind: "group".into(),
        wetness: Some(0.5),
        parts: vec![world::Visual { kind: "box".into(), ..Default::default() }],
        ..Default::default()
    }.validate(&p).is_err());
}

#[test]
fn gltf_import_preserves_piece_material_names_through_bundle_roundtrip() {
    let mut bin = Vec::new();
    let mut push_f32 = |data: &[f32]| {
        let offset = bin.len();
        for &v in data {
            bin.extend_from_slice(&v.to_le_bytes());
        }
        (offset, bin.len() - offset)
    };
    let pos_a = push_f32(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
    let pos_b = push_f32(&[2., 0., 0., 3., 0., 0., 2., 1., 0.]);
    let pos_c = push_f32(&[4., 0., 0., 5., 0., 0., 4., 1., 0.]);
    let norm = push_f32(&[0., 0., 1., 0., 0., 1., 0., 0., 1.]);
    let uv = push_f32(&[0., 0., 1., 0., 0., 1.]);
    let doc = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "actor", "mesh": 0}],
        "meshes": [{"primitives": [
            {"attributes": {"POSITION": 0, "NORMAL": 3, "TEXCOORD_0": 4}, "material": 0},
            {"attributes": {"POSITION": 1, "NORMAL": 3, "TEXCOORD_0": 4}, "material": 1},
            {"attributes": {"POSITION": 2, "NORMAL": 3, "TEXCOORD_0": 4}, "material": 2}
        ]}],
        "materials": [
            {"name": "hands", "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.6, 0.5, 1.0], "roughnessFactor": 0.55}},
            {"name": "cloth", "pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.3, 0.4, 1.0], "roughnessFactor": 0.85}},
            {"pbrMetallicRoughness": {"baseColorFactor": [0.1, 0.1, 0.1, 1.0], "roughnessFactor": 0.25}}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [2, 0, 0], "max": [3, 1, 0]},
            {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3", "min": [4, 0, 0], "max": [5, 1, 0]},
            {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC3"},
            {"bufferView": 4, "componentType": 5126, "count": 3, "type": "VEC2"}
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": pos_a.0, "byteLength": pos_a.1},
            {"buffer": 0, "byteOffset": pos_b.0, "byteLength": pos_b.1},
            {"buffer": 0, "byteOffset": pos_c.0, "byteLength": pos_c.1},
            {"buffer": 0, "byteOffset": norm.0, "byteLength": norm.1},
            {"buffer": 0, "byteOffset": uv.0, "byteLength": uv.1}
        ],
        "buffers": [{"byteLength": bin.len()}]
    });
    let bytes = glb((doc, bin));
    let pkg = convert("actor.glb", &bytes, &json!({})).unwrap();
    let names: Vec<Option<&str>> = pkg
        .imported
        .model
        .pieces
        .iter()
        .map(|p| p.material_name.as_deref())
        .collect();
    assert_eq!(names, vec![Some("hands"), Some("cloth"), None]);

    // VMD1 bundle encode/read preserves material_name cleanly.
    let encoded = pkg.encode().unwrap();
    let decoded = Package::read(&encoded).unwrap();
    let decoded_names: Vec<Option<&str>> = decoded
        .imported
        .model
        .pieces
        .iter()
        .map(|p| p.material_name.as_deref())
        .collect();
    assert_eq!(decoded_names, vec![Some("hands"), Some("cloth"), None]);
}

#[test]
fn pipeline_accepts_lifted_coarse_triangles_and_threshold_settings() {
    let raw = glb(animated_panel(false));
    let pkg = convert(
        "panel.glb",
        &raw,
        &json!({"triangles": 1_000_000, "coarseTriangles": 600_000, "threshold": 16_384}),
    )
    .expect("coarseTriangles > 500_000 and threshold > 8192 should be accepted");
    assert_eq!(pkg.report["inputTriangles"], 2);
}

/// A flat square of 64 × 64 fields, 100 m wide, with a bright road painted along z.
fn painted_ground() -> Vec<u8> {
    let n = 65u32;
    let at = |i: u32| i as f32 * 100. / 64. - 50.;
    let road = |x: f32| x.abs() < 8.;
    let mut data = Vec::new();
    let points: Vec<(f32, f32)> = (0..n).flat_map(|z| (0..n).map(move |x| (at(x), at(z)))).collect();
    points.iter().for_each(|&(x, z)| [x, 0., z].iter().for_each(|v| data.extend(v.to_le_bytes())));
    points.iter().for_each(|_| [0f32, 1., 0.].iter().for_each(|v| data.extend(v.to_le_bytes())));
    points.iter().for_each(|&(x, _)| data.extend([if road(x) { 255u8 } else { 0 }, 40, 40, 255]));
    let start = data.len();
    for z in 0..n - 1 {
        for x in 0..n - 1 {
            let i = z * n + x;
            [i, i + n, i + 1, i + 1, i + n, i + n + 1].iter().for_each(|v| data.extend(v.to_le_bytes()));
        }
    }
    let count = points.len();
    let doc = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "materials":[{"name":"ground"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"COLOR_0":2},"indices":3,"material":0}]}],
        "buffers":[{"byteLength":data.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":count*12},{"buffer":0,"byteOffset":count*12,"byteLength":count*12},
            {"buffer":0,"byteOffset":count*24,"byteLength":count*4},{"buffer":0,"byteOffset":start,"byteLength":data.len()-start}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":count,"type":"VEC3","min":[-50,0,-50],"max":[50,0,50]},
            {"bufferView":1,"componentType":5126,"count":count,"type":"VEC3"},
            {"bufferView":2,"componentType":5121,"normalized":true,"count":count,"type":"VEC4"},
            {"bufferView":3,"componentType":5125,"count":(data.len()-start)/4,"type":"SCALAR"}]});
    glb((doc, data))
}

#[test]
fn levels_go_between_the_finest_and_the_coarse_one_and_keep_the_paint() {
    let settings = |levels: Value| json!({"vertexColors":"rgba","triangles":8192,"coarseTriangles":60,"threshold":100,"levels":levels});
    let source = painted_ground();
    let asked = json!([{"triangles":1600,"below":700},{"triangles":300,"below":240}]);
    let made = convert("ground.glb", &source, &settings(asked)).unwrap();
    let (model, page) = (&made.imported.model, &made.imported.detail);
    model.validate_detail(page).unwrap();
    assert_eq!(model.steps.iter().map(|s| s.below).collect::<Vec<_>>(), [700., 240.]);
    assert_eq!((made.report["triangles"].as_u64(), made.report["levels"][1]["below"].as_f64()), (Some(8192), Some(240.)));
    // How far the paint of a level is off that of the finest one, on average over the ground.
    let off = |vertices: &[ModelVertex], indices: &[u32]| {
        let mut sum = 0f32;
        for k in 0..2500 {
            let at = Vec3::new((k % 50) as f32 * 2. - 48.9, 0., (k / 50) as f32 * 2. - 48.7);
            let paint = |t: &[u32]| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| &vertices[i as usize]);
                let [p, q, r] = [a, b, c].map(|v| Vec3::from(v.pos));
                let side = |u: Vec3, v: Vec3| (v - u).cross(at - u).y;
                let w = [side(q, r), side(r, p), side(p, q)];
                let whole = (q - p).cross(r - p).y;
                let inside = whole != 0. && w.iter().all(|x| x / whole >= -1e-3);
                inside.then(|| (w[0] * a.color[0] as f32 + w[1] * b.color[0] as f32 + w[2] * c.color[0] as f32) / whole / 255.)
            };
            // The edge of the road lies between two rows of points.
            let want = ((9.375 - at.x.abs()) / 1.5625).clamp(0., 1.);
            sum += (indices.chunks(3).find_map(paint).expect("no hole in the ground") - want).abs();
        }
        sum / 2500.
    };
    let count = |r: &[[u32; 2]]| r.iter().map(|r| r[1] as usize / 3).sum::<usize>();
    let mut last = 8192;
    for (step, most) in model.steps.iter().zip([1600, 300]) {
        let n = count(&step.ranges);
        assert!(n <= most + most / 10 && n * 2 < last, "{n} of {most}");
        last = n;
        let ids: Vec<u32> = step.ranges.iter().flat_map(|r| page.indices[r[0] as usize..(r[0] + r[1]) as usize].to_vec()).collect();
        assert!(off(&page.vertices, &ids) < 1e-4, "{n} triangles are off by {}", off(&page.vertices, &ids));
    }
    // The last level has room for 60 triangles. Which ones it keeps depends on the processor: 59 that
    // are off by 0.075 on ARM, 56 by 0.099 on x86.
    let coarse = off(&made.imported.stream.vertices, &made.imported.stream.indices);
    let n = made.imported.stream.indices.len() / 3;
    assert!(coarse < 0.12, "{n} coarse triangles are off by {coarse}");
    // Nothing changes for a model that asks for none.
    let plain = settings(Value::Null);
    let mut without = plain.clone();
    without.as_object_mut().unwrap().remove("levels");
    let [a, b] = [plain, without].map(|s| convert("ground.glb", &source, &s).unwrap());
    assert_eq!(a.encode().unwrap(), b.encode().unwrap());
    assert!(a.imported.model.steps.is_empty() && a.report.get("levels").is_none());
    for bad in [
        json!({"triangles":1600,"below":700}),
        json!([{"triangles":1600}]),
        json!([{"triangles":1600,"below":700,"size":1}]),
        json!([{"triangles":9000,"below":700}]),
        json!([{"triangles":50,"below":700}]),
        json!([{"triangles":1600,"below":90}]),
        json!([{"triangles":1600,"below":300},{"triangles":300,"below":300}]),
        json!([{"triangles":300,"below":700},{"triangles":1600,"below":300}]),
    ] {
        let error = convert("ground.glb", &source, &settings(bad.clone())).err().unwrap_or_else(|| panic!("took {bad}"));
        assert!(format!("{error:#}").contains("levels"), "{error:#}");
    }
}

/// Two models from one file, each a clustered square, in a project of their own.
fn twins(base: &std::path::Path) -> world::Project {
    crate::register_host();
    fs::create_dir(base.join("assets")).unwrap();
    fs::write(base.join("assets/dense.glb"), dense(96)).unwrap();
    let mut p = project::template("blank").unwrap();
    let settings = json!({"visual": true, "triangles": 30_000, "clustered": {"pageKiB": 32}});
    assets::import(base, &mut p, &json!({"id": "left", "path": "assets/dense.glb", "author": "Test", "license": "Test fixture",
        "distribute": true, "settings": settings})).unwrap();
    p.assets.insert("right".into(), p.assets["left"].clone());
    for (id, x) in [("left", -6.), ("right", 6.)] {
        p.scene.entities.push(serde_json::from_value(json!({"id": format!("at-{id}"), "name": id,
            "components": {"Transform": {"translation": [x, 0., 0.]}, "Visual": {"kind": "model", "asset": id}}})).unwrap());
    }
    p
}

#[test]
fn models_with_the_same_contents_share_the_files_of_their_pages() {
    let base = std::env::temp_dir().join(format!("engine-twins-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let _workspace = Workspace(base.clone());
    let mut p = twins(&base);
    // Without an interface a build needs no player that was made for one.
    p.ui = Value::Null;
    let build = |p: &world::Project, name: &str| {
        let out = base.join(name);
        let page = include_str!("../../../../web/arcade.html");
        let files = ["arcade.html", "arcade.mjs", "arcade.css", "runtime.mjs", "player.js", "player_bg.wasm", "THIRD-PARTY-NOTICES.txt"];
        let files = files.map(|name| (name.to_owned(), if name == "arcade.html" { page } else { name }.as_bytes().to_vec())).into();
        let made = engine::pack::export_with(p, &base, &out, files).unwrap();
        let app = out.join(format!("app-{}", made["build"].as_str().unwrap()));
        let index: art::scene::Manifest = project::json_file(app.join("scenery.json")).unwrap();
        let on_disk = fs::read_dir(app.join("scenery")).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "mesh")).count();
        let sealed: Value = project::json_file(app.join("manifest.json")).unwrap();
        let named = sealed["files"].as_object().unwrap().keys().filter(|k| k.starts_with("scenery/")).count();
        assert_eq!((on_disk, named), (index.page_names().len(), index.page_names().len()));
        for page in &index.pages {
            art::scene::Geometry::decode(page, &fs::read(app.join(format!("scenery/{}.mesh", page.name))).unwrap()).unwrap();
        }
        index
    };
    let names = |index: &art::scene::Manifest| index.pages[1..].iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    // Each has pages with numbers of its own, and both lead to the same files.
    let both = names(&build(&p, "both"));
    let half = both.len() / 2;
    assert!(half > 1 && both[..half] == both[half..], "{both:?}");
    // When one of them goes, the other keeps every page.
    let mut one = p.clone();
    one.scene.entities.retain(|e| e.id != "at-left");
    assert_eq!(names(&build(&one, "one")), both[half..]);
    // The same when one changes: its own pages are new.
    fs::write(base.join("assets/dense.glb"), dense(100)).unwrap();
    assets::import(&base, &mut p, &json!({"id": "left", "path": "assets/dense.glb", "author": "Test", "license": "Test fixture",
        "distribute": true, "replace": true, "settings": {"visual": true, "triangles": 30_000, "clustered": {"pageKiB": 32}}})).unwrap();
    let changed = names(&build(&p, "changed"));
    assert_eq!(changed[changed.len() - half..], both[half..]);
    assert!(changed[..changed.len() - half].iter().all(|name| !both.contains(name)));
}

#[test]
fn previews_share_one_folder_for_their_pages_and_make_lost_ones_again() {
    use std::{collections::BTreeSet, path::Path, time::{Duration, SystemTime}};
    let base = std::env::temp_dir().join(format!("engine-page-folder-{}", std::process::id()));
    fs::create_dir(&base).unwrap();
    let _workspace = Workspace(base.clone());
    let p = twins(&base);
    project::write(&base, &p).unwrap();
    let db = engine::store::Db::open(&base, "ada").unwrap();
    let state = base.join(".engine");
    let folder = state.join("preview-pages");
    let there = || fs::read_dir(&folder).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect::<BTreeSet<_>>();
    // What the manifest of the preview lists as shared. Each has to be whole.
    let show = |p: &world::Project| {
        let (dir, cooked) = engine::preview::prepare_files(&db, p).unwrap();
        let manifest: Value = project::json_file(dir.join("manifest.json")).unwrap();
        assert_eq!((&manifest["schema"], &manifest["pages"]), (&json!(2), &json!("preview-pages")));
        let index: art::scene::Manifest = project::json_file(dir.join("scenery.json")).unwrap();
        for page in &index.pages {
            let file = &manifest["files"][format!("scenery/{}.mesh", page.name)];
            let at = if file["shared"] == true { &folder } else { &dir.join("scenery") };
            assert_eq!(file["shared"] == true, page.id >= 32);
            let data = fs::read(at.join(format!("{}.mesh", page.name))).unwrap();
            assert_eq!(file["sha256"], engine::pack::sha(&data));
            art::scene::Geometry::decode(page, &data).unwrap();
        }
        (cooked, index.pages.iter().filter(|p| p.id >= 32).map(|p| format!("{}.mesh", p.name)).collect::<BTreeSet<_>>())
    };
    let (cooked, both) = show(&p);
    assert!(cooked && both.len() > 1);
    assert_eq!(there(), both);
    assert!(!show(&p).0, "nothing changed");

    // One of the two models goes. No page is new, and the other shows the ones there are.
    let when = |name: &str| fs::metadata(folder.join(name)).unwrap().created().ok();
    let made = both.iter().map(|name| when(name)).collect::<Vec<_>>();
    let mut one = p.clone();
    one.scene.entities.retain(|e| e.id != "at-left");
    assert_eq!(show(&one), (true, both.clone()));
    assert_eq!(both.iter().map(|name| when(name)).collect::<Vec<_>>(), made);

    // Lost and damaged pages lead to a new cook, also when the preview itself is still there.
    let page = folder.join(both.first().unwrap());
    let whole = fs::read(&page).unwrap();
    let turned = whole.iter().map(|b| !b).collect::<Vec<_>>();
    let harm: [&dyn Fn(); 4] = [
        &|| fs::remove_file(&page).unwrap(),
        &|| fs::write(&page, &whole[..40]).unwrap(),
        &|| fs::write(&page, &turned).unwrap(),
        &|| fs::remove_dir_all(&folder).unwrap(),
    ];
    for harm in harm {
        harm();
        assert_eq!(show(&p), (true, both.clone()));
        assert_eq!(fs::read(&page).unwrap(), whole);
    }

    // However previews and cooks go, the pages stay.
    for gone in ["preview-looks", "preview-cache"] {
        fs::remove_dir_all(state.join(gone)).unwrap();
        assert_eq!(there(), both);
        // Only on Windows do the files of a preview lead to those of its cook.
        assert_eq!(show(&p), (gone == "preview-cache" && cfg!(windows), both.clone()));
    }

    // Old pages go once no cook lists them, and only then.
    let age = |dir: &Path| {
        for file in fs::read_dir(dir).unwrap().flatten() {
            let time = SystemTime::now() - Duration::from_secs(48 * 3600);
            fs::File::options().write(true).open(file.path()).unwrap().set_modified(time).unwrap();
        }
    };
    let mut empty = p.clone();
    empty.scene.entities.retain(|e| !e.id.starts_with("at-"));
    age(&folder);
    assert_eq!(show(&empty), (true, BTreeSet::new()));
    assert_eq!(there(), both, "the cook from before lists them");
    for gone in ["preview-looks", "preview-cache"] {
        fs::remove_dir_all(state.join(gone)).unwrap();
    }
    show(&empty);
    assert!(there().is_empty());
}

// A capped pipe with a long neck and a bend. The permissive collapse can
// erase the entire elbow while reporting a small positional error.
fn thin_pipe() -> RawPiece {
    let mut pipe = RawPiece::default();
    let stops = [
        (0., 0., 0., 1., 0.20),
        (0.2, 0., 0., 1., 0.20),
        (0.4, 0., 0., 1., 0.10),
        (6.6, 0., 0., 1., 0.09),
        (7., 0.06, 0.25, 0.97, 0.08),
        (7.3, 0.18, 0.5, 0.87, 0.08),
        (7.55, 0.38, 0.71, 0.71, 0.07),
        (7.78, 0.7, 0.87, 0.5, 0.07),
        (7.9, 1., 0.97, 0.25, 0.06),
        (7.95, 1.35, 1., 0., 0.06),
        (7.95, 1.5, 1., 0., 0.06),
        (7.95, 1.65, 1., 0., 0.16),
        (7.95, 2.3, 1., 0., 0.16),
        (7.95, 2.4, 1., 0., 0.08),
    ];
    let k = std::f32::consts::FRAC_1_SQRT_2;
    for (y, z, s, c, r) in stops {
        let start = pipe.vertices.len() as u32;
        for (x, t) in [
            (1., 0.),
            (k, k),
            (0., 1.),
            (-k, k),
            (-1., 0.),
            (-k, -k),
            (0., -1.),
            (k, -k),
        ] {
            let n = Vec3::new(x, t * s, -t * c);
            pipe.vertices
                .push(ModelVertex::new(Vec3::new(0., y, z) + n * r, n, Vec2::ZERO));
        }
        if start != 0 {
            for i in 0..8 {
                let a = start - 8 + i;
                let b = start - 8 + (i + 1) % 8;
                pipe.indices.extend([a, b, b + 8, a, b + 8, a + 8]);
            }
        }
    }
    for i in 1..7 {
        pipe.indices.extend([0, i + 1, i, 104, 104 + i, 105 + i]);
    }
    pipe
}

#[test]
fn closed_shell_survives_low_error_coarse_reduction() {
    let pipe = thin_pipe();
    assert_eq!(pipe.indices.len(), 220 * 3);
    for budget in [60, 64] {
        let low = reduce(&pipe, budget, true).unwrap();
        assert!(low.indices.len() <= budget * 3);
        let mut faces = std::collections::HashSet::new();
        let mut points = std::collections::HashSet::new();
        for t in low.indices.chunks_exact(3) {
            for i in 0..3 {
                points.insert(t[i]);
                assert!(faces.insert((t[i], t[(i + 1) % 3])), "pinched coarse edge");
            }
        }
        assert!(faces.iter().all(|&(a, b)| faces.contains(&(b, a))));
        assert_eq!(
            points.len(),
            low.indices.len() / 6 + 2,
            "one sphere-topology surface"
        );
        assert!(low.vertices.iter().any(|v| v.pos[1] < 0.3));
        assert!(low.vertices.iter().any(|v| v.pos[2] > 2.2));
    }
}
