use super::*;
use art::material;
use engine::{project, surfaces};
use image::ImageEncoder;
use serde_json::json;
use std::io::{Cursor, Write};

fn glb(external: bool) -> Vec<u8> {
    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &[178, 80, 60, 255].repeat(2048),
            1024,
            2,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    let image = if external {
        json!({"uri":"unused.png"})
    } else {
        json!({"bufferView":0,"mimeType":"image/png"})
    };
    let mut document = serde_json::to_vec(&json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":png.len()}],
        "bufferViews":[{"buffer":0,"byteLength":png.len()}],
        "images":[image],
        "textures":[{"source":0}],
        "materials":[{},
                      {"pbrMetallicRoughness":{"baseColorTexture":{"index":0},
                                              "metallicRoughnessTexture":{"index":0}},
                       "normalTexture":{"index":0}}]
    }))
    .unwrap();
    while document.len() % 4 > 0 {
        document.push(b' ')
    }
    while png.len() % 4 > 0 {
        png.push(0)
    }
    let mut glb = b"glTF".to_vec();
    for v in [
        2,
        (28 + document.len() + png.len()) as u32,
        document.len() as u32,
    ] {
        glb.extend(v.to_le_bytes());
    }
    glb.extend(b"JSON");
    glb.extend(document);
    glb.extend((png.len() as u32).to_le_bytes());
    glb.extend(b"BIN\0");
    glb.extend(png);
    glb
}

fn archive_of(names: &[&str]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
    for name in names {
        zip.start_file(name.to_string(), zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&glb(false)).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn detail_preserves_the_existing_actor_packets_and_named_slot() {
    crate::register_host();
    let source = glb(false);
    let project = project::template("blank").unwrap();
    let flags = material::ARMOUR;
    let options = json!({"material":1,"slot":14,"flags":flags,"kind":"surface","textureEdge":1024});
    let (out, report) =
        surfaces::import_local(&project, "plate", "glb", &source, &options).unwrap();
    let file = embedded(&source).unwrap();
    let fallback = material(&file, file.materials().nth(1).unwrap())
        .unwrap()
        .encode(14, flags, &json!({}))
        .unwrap();
    assert!(out.starts_with(&fallback));
    assert_eq!(report["levels"], json!([64, 256, 512, 1024]));
    assert_eq!(report["material"], 1);
    assert_eq!(report["slot"], 14);
    assert_eq!(report["flags"], flags);
    assert_eq!(report["sourceSize"], json!([1024, 2]));
    assert_eq!(report["channels"]["normal"], true);
    assert_eq!(report["channels"]["orm"], true);
    assert!(report.get("file").is_none());
}

#[test]
fn zip_records_the_resolved_member_without_external_texture_reads() {
    crate::register_host();
    let project = project::template("blank").unwrap();
    let payload = archive_of(&["Part/Mesh.GLB"]);
    let (out, report) =
        surfaces::import_local(&project, "plate", "zip", &payload, &json!({"material":1})).unwrap();
    assert_eq!(report["levels"], json!([64, 256, 512]));
    assert_eq!(report["flags"], material::MODEL);
    assert_eq!(report["file"], "Part/Mesh.GLB");
    let multi = archive_of(&["a.glb", "Part/Mesh.GLB"]);
    let (result, other) = surfaces::import_local(
        &project,
        "plate",
        "zip",
        &multi,
        &json!({"file":"Part/Mesh.GLB","material":1}),
    )
    .unwrap();
    assert_eq!(out, result);
    assert_eq!(report, other);
    assert!(select(&glb(true), &json!({"material":1})).is_err());
}

#[test]
fn invalid_sources_and_ambiguous_or_mixed_selections_are_refused() {
    let bytes = glb(false);
    for request in [
        json!({}),
        json!({"material":0}),
        json!({"material":2}),
        json!({"material":1.5}),
        json!({"material":-1}),
        json!({"material":false}),
        json!({"material":"1"}),
        json!({"material":1,"file":"a.glb"}),
        json!({"material":1,"maps":{"color":"other.png"}}),
        json!({"material":1,"textureEdge":128}),
        json!({"material":4294967296_u64}),
    ] {
        assert!(select(&bytes, &request).is_err(), "{request:?}");
    }
    let archive = archive_of(&["a.glb", "b.glb", "file.png"]);
    for request in [
        json!({"material":1}),
        json!({"material":1,"file":"file.png"}),
        json!({"material":1,"file":"missing.glb"}),
        json!({"material":1,"file":false}),
    ] {
        assert!(select(&archive, &request).is_err(), "{request:?}");
    }
    assert!(select(b"not a source", &json!({"material":1})).is_err());
    assert!(select(&archive_of(&["only.png"]), &json!({"material":1})).is_err());
}
#[test]
fn new_and_reused_local_and_fab_bindings_agree() {
    crate::register_host();
    let mut p = project::template("blank").unwrap();
    let fixture = glb(false);
    let digest = world::digest(&fixture);
    let tmp = std::env::temp_dir().join(format!(
        "pe-map-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let files = tmp.join(".engine/fab").join(&digest);
    std::fs::create_dir_all(&files).unwrap();
    let meta = json!({"digest":digest,"bytes":fixture.len(),"provider":"Fab","free":true,
        "uid":"local-fixture","seller":"Synthetic","license":"CC0"});
    std::fs::write(files.join("source"), &fixture).unwrap();
    std::fs::write(
        files.join("source.json"),
        serde_json::to_vec(&meta).unwrap(),
    )
    .unwrap();
    let request = json!({"kind":"surface","id":"panel","digest":digest,"dryRun":true,"settings":{"material":1}});
    let preview = surfaces::import(&tmp, &mut p, &request).unwrap();
    assert_eq!(preview["asset"]["settings"]["slot"], 0);
    assert_eq!(preview["asset"]["settings"]["flags"], material::MODEL);
    assert_eq!(preview["asset"]["settings"]["visualOnly"], true);
    let settings = json!({"material":1});
    let (bytes, _) = surfaces::import_local(&p, "panel", "glb", &fixture, &settings).unwrap();
    assert_eq!(preview["asset"]["digest"], world::digest(&bytes));
    let mut explicit = request.clone();
    explicit["id"] = json!("boots");
    explicit["slot"] = json!(14);
    explicit["settings"]["flags"] = json!(material::ARMOUR);
    let armour = surfaces::import(&tmp, &mut p, &explicit).unwrap();
    let mut detail = request.clone();
    detail["id"] = json!("boots");
    let reused = surfaces::import(&tmp, &mut p, &detail).unwrap();
    assert_eq!(reused["asset"]["digest"], armour["asset"]["digest"]);
    assert_eq!(reused["asset"]["settings"]["slot"], 14);
    assert_eq!(reused["asset"]["settings"]["flags"], material::ARMOUR);
    let (bytes, local) = surfaces::import_local(&p, "boots", "glb", &fixture, &settings).unwrap();
    assert_eq!(local["slot"], 14);
    assert_eq!(local["visualOnly"], false);
    assert_eq!(world::digest(&bytes), armour["asset"]["digest"]);
    let binding = |id: &str, args: Value| surfaces::binding(&p, id, &args, &args["settings"], 0);
    assert_eq!(binding("door", json!({})).unwrap(), (1, material::MODEL));
    assert_eq!(
        binding("panel", json!({"settings":{"flags":8}})).unwrap(),
        (0, material::MODEL | 8)
    );
    assert_eq!(binding("boots", json!({"slot":5})).unwrap(), (5, 0));
    assert!(binding("extra", json!({"slot":14})).is_err());
    assert!(binding("extra", json!({"slot":1,"settings":{"slot":2}})).is_err());
    assert_eq!(binding("extra", json!({"slot":128})).unwrap().0, 128);
    let last = material::MAX_LAYERS as u32 - 1;
    assert_eq!(binding("extra", json!({"slot":last})).unwrap().0, last);
    assert!(binding("extra", json!({"slot":last + 1})).is_err());
    std::fs::remove_dir_all(tmp).unwrap();
}

/// A GLB holding only its JSON chunk.
fn document_only(document: Value) -> Vec<u8> {
    let mut text = serde_json::to_vec(&document).unwrap();
    while text.len() % 4 > 0 {
        text.push(b' ')
    }
    let mut glb = b"glTF".to_vec();
    for v in [2, 20 + text.len() as u32, text.len() as u32] {
        glb.extend(v.to_le_bytes());
    }
    glb.extend(b"JSON");
    glb.extend(text);
    glb
}

#[test]
fn documents_the_gltf_reader_would_panic_on_are_refused() {
    crate::register_host();
    let project = project::template("blank").unwrap();
    let asset = json!({"version":"2.0"});
    for (document, expected) in [
        (
            json!({"asset":asset,"materials":[{}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}),
            "names POSITION accessor 0, which is missing",
        ),
        (
            json!({"asset":asset,"materials":[{}],"animations":[{"samplers":[],
                   "channels":[{"sampler":0,"target":{"node":7,"path":"rotation"}}]}]}),
            "targets node 7, which is missing",
        ),
    ] {
        let source = document_only(document);
        let found = format!("{:#}", embedded(&source).err().unwrap());
        assert!(found.contains(expected), "{found}");
        let options = json!({"material":0});
        let result = surfaces::import_local(&project, "plate", "glb", &source, &options);
        let found = format!("{:#}", result.err().unwrap());
        assert!(found.contains(expected), "{found}");
    }
}
