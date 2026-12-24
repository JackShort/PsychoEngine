//! Files that nest as deep as a reader allows, and far deeper. Whatever a file holds, reading it ends
//! in a model or a reason, never in an overflow of the stack.
use super::super::metahuman::fbx_writer::{Document, Mesh};
use super::*;

/// A thread with next to nothing, the main thread of a program on Windows, and a thread that Rust starts.
const STACKS: [usize; 3] = [96 << 10, 1 << 20, 2 << 20];
fn on_each_stack(work: impl Fn() + Sync) {
    std::thread::scope(|scope| {
        for size in STACKS {
            std::thread::Builder::new().stack_size(size).spawn_scoped(scope, &work).unwrap();
        }
    });
}

/// A model below `depth` nodes, the first of which moves.
fn fbx_chain(depth: usize) -> Vec<u8> {
    let mut doc = Document::new();
    let mut parent = 0;
    let mut first = None;
    for i in 1..depth {
        parent = doc.joint(&format!("n{i}"), parent, [0., 0., 0.01], [0.; 3]);
        first.get_or_insert(parent);
    }
    let layer = doc.stack("Move", 1.);
    doc.animate(layer, first.unwrap(), "Lcl Translation", &[(0., [0.; 3]), (1., [1., 0., 0.])]);
    let mut mesh = Mesh::default();
    mesh.add_box([0.; 3], [10.; 3], 1, |_| Vec::new());
    doc.mesh("box", parent, &mesh, &[], &[]);
    doc.finish()
}
/// Blocks inside blocks, as text and as records of the binary container.
fn fbx_blocks(depth: usize) -> Vec<u8> {
    format!("; FBX 7.4.0 project file\nObjects: {{\n{}{}}}\n", "a: {\n".repeat(depth), "}\n".repeat(depth)).into_bytes()
}
fn fbx_records(depth: usize) -> Vec<u8> {
    const HEAD: usize = 27;
    const RECORD: usize = 14;
    const END: usize = 13;
    let mut out = b"Kaydara FBX Binary  \0\x1a\0".to_vec();
    out.extend(7400u32.to_le_bytes());
    let size = HEAD + depth * (RECORD + END);
    for i in 0..depth {
        out.extend(((size - i * END) as u32).to_le_bytes());
        out.extend([0; 8]);
        out.extend(*b"\x01a");
    }
    out.resize(size + END, 0);
    out
}
fn gltf_chain(depth: usize) -> Vec<u8> {
    let (mut doc, data) = animated_panel(false);
    doc["nodes"] = (0..depth).map(|i| if i + 1 < depth { json!({"children":[i + 1]}) } else { json!({"mesh":0}) }).collect();
    doc["scenes"] = json!([{"nodes":[0]}]);
    // The reader of static models takes no strips. The first triangle is enough.
    let part = &mut doc["meshes"][0]["primitives"][0];
    part["mode"] = json!(4);
    let indices = part["indices"].as_u64().unwrap() as usize;
    doc["accessors"][indices]["count"] = json!(3);
    let doc = doc.as_object_mut().unwrap();
    doc.remove("skins");
    doc.remove("animations");
    glb((json!(doc), data))
}
/// Values inside the free-form `extras` of a material, which the importer reads.
fn gltf_material(depth: usize) -> Vec<u8> {
    let (mut doc, data) = animated_panel(true);
    doc["materials"][0]["extras"] = json!("here");
    let text = serde_json::to_string(&doc).unwrap().replace("\"here\"", &format!("{}1{}", "[".repeat(depth), "]".repeat(depth)));
    glb_of(text, data)
}
/// Values inside the free-form `extras` of a glTF.
fn gltf_extras(depth: usize) -> Vec<u8> {
    let (doc, data) = animated_panel(false);
    let text = serde_json::to_string(&doc).unwrap();
    glb_of(format!("{{\"extras\":{}1{},{}", "[".repeat(depth), "]".repeat(depth), &text[1..]), data)
}
/// A GLB with JSON that serde_json could not write.
fn glb_of(json: String, data: Vec<u8>) -> Vec<u8> {
    let mut out = glb((json!(0), data));
    let mut json = json.into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    // The placeholder document took one word.
    let size = u32::from_le_bytes(out[8..12].try_into().unwrap()) as usize - 4 + json.len();
    out[8..12].copy_from_slice(&(size as u32).to_le_bytes());
    out[12..16].copy_from_slice(&(json.len() as u32).to_le_bytes());
    out.splice(20..24, json);
    out
}
fn usd_prims(depth: usize) -> Vec<u8> {
    let mesh = "def Mesh \"m\" {\n point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]\n int[] faceVertexCounts = [3]\n int[] faceVertexIndices = [0, 1, 2]\n}\n";
    let open = (0..depth).map(|i| format!("def Xform \"p{i}\" {{\n")).collect::<String>();
    format!("#usda 1.0\n{open}{mesh}{}", "}\n".repeat(depth)).into_bytes()
}
fn usd_values(depth: usize) -> Vec<u8> {
    let (open, close) = ("dictionary d = {\n".repeat(depth), "}\n".repeat(depth));
    let stage = String::from_utf8(usd_prims(1)).unwrap();
    format!("#usda 1.0\n(\n customLayerData = {{\n{open}int leaf = 1\n{close}}}\n)\n{}", &stage[10..]).into_bytes()
}
/// Groups inside groups of an Alembic container.
fn abc_groups(depth: usize) -> Vec<u8> {
    let mut out = b"Ogawa\xff\0\x01".to_vec();
    out.extend(16u64.to_le_bytes());
    for i in 0..depth {
        out.extend(1u64.to_le_bytes());
        out.extend((if i + 1 < depth { 32 + i as u64 * 16 } else { 0 }).to_le_bytes());
    }
    out
}

type Case = (&'static str, &'static str, Vec<u8>, std::result::Result<(), &'static str>);
fn cases() -> Vec<Case> {
    vec![
        ("fbx nodes at the limit", "a.fbx", fbx_chain(512), Ok(())),
        ("fbx nodes past it", "a.fbx", fbx_chain(513), Err("Node depth limit exceeded")),
        ("fbx nodes far past it", "a.fbx", fbx_chain(8000), Err("Node depth limit exceeded")),
        ("fbx blocks", "a.fbx", fbx_blocks(1_000_000), Err("FBX load failed")),
        ("fbx records", "a.fbx", fbx_records(1_000_000), Err("FBX load failed")),
        ("gltf nodes at the limit", "a.glb", gltf_chain(97), Ok(())),
        ("gltf nodes past it", "a.glb", gltf_chain(98), Err("node hierarchy")),
        ("gltf nodes far past it", "a.glb", gltf_chain(8000), Err("node hierarchy")),
        ("gltf values", "a.glb", gltf_extras(120), Ok(())),
        ("gltf values nobody reads", "a.glb", gltf_extras(1_000_000), Ok(())),
        ("gltf material values", "a.glb", gltf_material(120), Ok(())),
        ("gltf material values far past the limit", "a.glb", gltf_material(1_000_000), Err("Material extras are not JSON")),
        ("usd prims at the limit", "a.usda", usd_prims(254), Ok(())),
        ("usd prims past it", "a.usda", usd_prims(260), Err("more than 256 deep")),
        ("usd prims far past it", "a.usda", usd_prims(100_000), Err("nested more than 256 deep")),
        ("usd values", "a.usda", usd_values(200), Ok(())),
        ("usd values far past the limit", "a.usda", usd_values(100_000), Err("nested more than 256 deep")),
    ]
}
#[test]
fn nested_models_are_read_or_refused_on_any_stack() {
    let cases = cases();
    on_each_stack(|| {
        for (name, file, bytes, expected) in &cases {
            match (convert(file, bytes, &json!({})), expected) {
                (Ok(package), Ok(())) => assert!(package.report["inputTriangles"].as_u64().unwrap() > 0, "{name}"),
                (Err(error), Err(reason)) => assert!(format!("{error:#}").contains(reason), "{name}: {error:#}"),
                (Ok(_), Err(reason)) => panic!("{name} was read, expected: {reason}"),
                (Err(error), Ok(())) => panic!("{name}: {error:#}"),
            }
        }
    });
}
#[test]
fn nested_files_of_the_other_readers_are_read_or_refused_on_any_stack() {
    let (groups, nodes, prop) = (abc_groups(100_000), gltf_chain(4096), fbx_chain(513));
    let (deepest_nodes, deepest_prop) = (gltf_chain(256), fbx_chain(512));
    let (blocks, records) = (fbx_blocks(1_000_000), fbx_records(1_000_000));
    on_each_stack(|| {
        // Groups past the limit of 64 are left out.
        assert_eq!(super::super::strands::inspect_alembic("a.abc", &groups).object_count, 65);
        let refused = crate::model::parse(&nodes, &json!({})).err().unwrap();
        assert!(format!("{refused:#}").contains("too-deep glTF node"), "{refused:#}");
        assert!(!crate::model::parse(&deepest_nodes, &json!({})).unwrap().indices.is_empty());
        assert_eq!(crate::fbx::inspect(&deepest_prop).unwrap()["meshes"][0]["name"], "box");
        for bytes in [&prop, &blocks, &records] {
            assert!(format!("{:#}", crate::fbx::inspect(bytes).unwrap_err()).contains("FBX load failed"));
        }
    });
}
