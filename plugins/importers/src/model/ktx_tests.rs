//! KTX2 images reach the model pipeline from glTF, from archives and as
//! named surfaces. The UASTC fixture decodes to exactly `picture`, so a PNG of
//! the same pixels must produce the same package byte for byte.
use super::*;

const UASTC: &[u8] = include_bytes!("../ktx/uastc.ktx2");
const ETC1S: &[u8] = include_bytes!("../ktx/etc1s.ktx2");

fn picture() -> Vec<u8> {
    let mut out = vec![];
    for y in 0..16 {
        for x in 0..16 {
            out.extend(match (x < 8, y < 8) {
                (true, true) => [220, 40, 40, 255],
                (false, true) => [40, 200, 60, 255],
                (true, false) => [40, 60, 220, 255],
                (false, false) => [230, 230, 230, 255],
            });
        }
    }
    out
}
fn encoded(pixels: &[u8]) -> Vec<u8> {
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(pixels, 16, 16, image::ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}
/// A textured quad. `images` are embedded in order and `texture` is the one
/// texture the material samples.
fn quad(images: &[(&[u8], &str)], texture: Value, required: bool) -> (Value, Vec<u8>) {
    let mut f = Document::default();
    let pos = f.add(
        "VEC3",
        5126,
        &[[0f32, 0., 0.], [2., 0., 0.], [0., 1., 0.], [2., 1., 0.]],
    );
    f.accessors[pos]["min"] = json!([0, 0, 0]);
    f.accessors[pos]["max"] = json!([2, 1, 0]);
    let uv = f.add("VEC2", 5126, &[[0f32, 1.], [1., 1.], [0., 0.], [1., 0.]]);
    let indices = f.add("SCALAR", 5123, &[0u16, 1, 2, 2, 1, 3]);
    let images: Vec<Value> = images
        .iter()
        .map(|(bytes, mime)| json!({"bufferView":f.bytes(bytes),"mimeType":mime}))
        .collect();
    let mut doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"sign"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":pos,"TEXCOORD_0":uv},"indices":indices,"material":0}]}],
        "materials":[{"name":"paint","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "images":images,"textures":[texture],
        "buffers":[{"byteLength":f.data.len()}],"bufferViews":f.views,"accessors":f.accessors
    });
    if texture_uses_basis(&doc) {
        doc["extensionsUsed"] = json!(["KHR_texture_basisu"]);
        if required {
            doc["extensionsRequired"] = json!(["KHR_texture_basisu"]);
        }
    }
    (doc, f.data)
}
fn texture_uses_basis(doc: &Value) -> bool {
    doc["textures"][0]["extensions"]["KHR_texture_basisu"].is_object()
}
fn zip(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (name, bytes) in members {
        zip.start_file(*name, config).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn package(file: &str, bytes: &[u8]) -> Vec<u8> {
    convert(file, bytes, &Value::Null).unwrap().encode().unwrap()
}
fn message(file: &str, bytes: &[u8]) -> String {
    format!(
        "{:#}",
        convert(file, bytes, &Value::Null).err().expect("a malformed file was accepted")
    )
}

#[test]
fn gltf_basisu_textures_match_the_same_picture_as_png() {
    let source = encoded(&picture());
    let other = encoded(&[9, 9, 9, 255].repeat(256));
    let plain = package(
        "sign.glb",
        &glb(quad(&[(&source, "image/png")], json!({"source":0}), false)),
    );
    let model = convert(
        "sign.glb",
        &glb(quad(&[(&source, "image/png")], json!({"source":0}), false)),
        &Value::Null,
    )
    .unwrap();
    assert_eq!(model.report["textureLayers"], 1);

    let basis = json!({"extensions":{"KHR_texture_basisu":{"source":0}}});
    // The extension is required and the texture has no other image.
    let required = glb(quad(&[(UASTC, "image/ktx2")], basis.clone(), true));
    assert!(compressed_gltf(&required));
    assert_eq!(package("sign.glb", &required), plain);
    // With a fallback image the KTX2 source is still the one that is read.
    let fallback = json!({"source":0,"extensions":{"KHR_texture_basisu":{"source":1}}});
    let both = glb(quad(&[(&other, "image/png"), (UASTC, "image/ktx2")], fallback, false));
    assert_eq!(package("sign.glb", &both), plain);
    // An archive member is found through its relative URI.
    let (mut doc, data) = quad(&[], basis, true);
    doc["images"] = json!([{"uri":"maps/paint.ktx2"}]);
    doc["buffers"][0]["uri"] = json!("sign.bin");
    let archive = zip(&[
        ("sign.gltf", &serde_json::to_vec(&doc).unwrap()),
        ("sign.bin", &data),
        ("maps/paint.ktx2", UASTC),
    ]);
    assert_eq!(package("sign.zip", &archive), plain);
    // ETC1S is lossy, so only the shape of the result is compared.
    let lossy = glb(quad(&[(ETC1S, "image/ktx2")], json!({"extensions":{"KHR_texture_basisu":{"source":0}}}), true));
    let model = convert("sign.glb", &lossy, &Value::Null).unwrap();
    assert_eq!(model.report["textureLayers"], 1);
    assert_eq!(model.maps.len(), convert("sign.glb", &required, &Value::Null).unwrap().maps.len());
}

#[test]
fn obj_materials_and_named_archives_read_ktx2_maps() {
    let obj = "mtllib sign.mtl\nv 0 0 0\nv 2 0 0\nv 2 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl paint\nf 1/1 2/2 3/3 4/4\n";
    let source = encoded(&picture());
    let with = |map: &str, bytes: &[u8]| {
        let mtl = format!("newmtl paint\nmap_Kd {map}\n");
        package(
            "sign.zip",
            &zip(&[("sign.obj", obj.as_bytes()), ("sign.mtl", mtl.as_bytes()), (map, bytes)]),
        )
    };
    assert_eq!(with("paint.ktx2", UASTC), with("paint.png", &source));
    // Without a material library the archive name selects the map.
    let bare = "v 0 0 0\nv 2 0 0\nv 2 1 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n";
    let named = |name: &str, bytes: &[u8]| {
        convert("sign.zip", &zip(&[("sign.obj", bare.as_bytes()), (name, bytes)]), &Value::Null)
            .unwrap()
    };
    let model = named("sign_basecolor.ktx2", UASTC);
    assert_eq!(model.report["textureLayers"], 1);
    assert_eq!(model.maps, named("sign_basecolor.png", &source).maps);
}

#[test]
fn malformed_ktx2_images_fail_the_import_with_a_reason() {
    let basis = json!({"extensions":{"KHR_texture_basisu":{"source":0}}});
    let mut cut = UASTC.to_vec();
    cut.truncate(UASTC.len() - 40);
    let text = message("sign.glb", &glb(quad(&[(&cut, "image/ktx2")], basis.clone(), true)));
    assert!(text.contains("KTX2 level lies outside the file"), "{text}");
    let mut cube = UASTC.to_vec();
    cube[36] = 6;
    let text = message("sign.glb", &glb(quad(&[(&cube, "image/ktx2")], basis.clone(), true)));
    assert!(text.contains("cube maps are not supported"), "{text}");
    for (source, expected) in [
        (json!("0"), "source must be a non-negative integer"),
        (json!(-1), "source must be a non-negative integer"),
        (Value::Null, "source"),
        (json!(7), ""),
    ] {
        let texture = json!({"extensions":{"KHR_texture_basisu":{"source":source}}});
        let text = message("sign.glb", &glb(quad(&[(UASTC, "image/ktx2")], texture, true)));
        assert!(text.contains(expected), "{expected}: {text}");
    }
    let (mut doc, data) = quad(&[(UASTC, "image/ktx2")], basis, true);
    doc["textures"] = json!((0..65_537).map(|_| json!({"source":0})).collect::<Vec<_>>());
    doc["extensionsUsed"] = json!(["KHR_texture_basisu"]);
    assert!(message("sign.glb", &glb((doc, data))).contains("too many glTF textures"));
}

#[test]
fn public_asset_import_cooks_a_ktx2_surface_and_model() {
    let base = std::env::temp_dir().join(format!(
        "engine-ktx-test-{}-{}",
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
    fs::write(base.join("assets/paint.ktx2"), UASTC).unwrap();
    fs::write(base.join("assets/paint.png"), encoded(&picture())).unwrap();
    let basis = json!({"extensions":{"KHR_texture_basisu":{"source":0}}});
    fs::write(base.join("assets/sign.glb"), glb(quad(&[(UASTC, "image/ktx2")], basis, true))).unwrap();
    let mut p = project::template("blank").unwrap();
    let mut surface = |id: &str, path: &str| {
        assets::import(&base, &mut p, &json!({"id":id,"path":path,"author":"Test",
            "license":"Test fixture","distribute":true,"settings":{"kind":"surface"}}))
        .unwrap()
    };
    let ktx = surface("paint", "assets/paint.ktx2");
    assert_eq!(ktx["asset"]["format"], "surface");
    assert_eq!(ktx["report"]["sourceSize"], json!([16, 16]));
    let png = surface("painted", "assets/paint.png");
    assert_eq!(ktx["report"]["levels"], png["report"]["levels"]);
    assert_eq!(ktx["report"]["channels"], png["report"]["channels"]);
    // A glTF that needs the texture extension takes the model path unasked.
    let sign = assets::import(&base, &mut p, &json!({"id":"sign","path":"assets/sign.glb",
        "author":"Test","license":"Test fixture","distribute":true}))
    .unwrap();
    assert_eq!(sign["asset"]["format"], "model");
    assert_eq!(sign["report"]["textureLayers"], 1);
}
