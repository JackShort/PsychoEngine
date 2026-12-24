//! Compressed glTF fixtures are encoded in memory with the same codecs an
//! exporter uses: the vendored meshoptimizer encoder and the Draco encoder.
use super::*;
use draco_core::{
    DataType, EncoderBuffer, EncoderOptions, FaceIndex, GeometryAttributeType, Mesh as DracoMesh,
    MeshEncoder, PointAttribute,
};
use meshopt::ffi;

fn vertices(bytes: &[u8], stride: usize) -> Vec<u8> {
    let count = bytes.len() / stride;
    unsafe {
        let bound = ffi::meshopt_encodeVertexBufferBound(count, stride);
        let mut out = vec![0u8; bound];
        let size =
            ffi::meshopt_encodeVertexBuffer(out.as_mut_ptr(), bound, bytes.as_ptr().cast(), count, stride);
        out.truncate(size);
        out
    }
}
fn sequence(indices: &[u32]) -> Vec<u8> {
    unsafe {
        let bound = ffi::meshopt_encodeIndexSequenceBound(indices.len(), 1 << 16);
        let mut out = vec![0u8; bound];
        let size = ffi::meshopt_encodeIndexSequence(out.as_mut_ptr(), bound, indices.as_ptr(), indices.len());
        out.truncate(size);
        out
    }
}
/// Compress every accessor view the way gltfpack lays a file out: buffer 0
/// carries the streams and images, buffer 1 is a fallback with no bytes.
fn meshopt_document((mut doc, data): (Value, Vec<u8>)) -> (Value, Vec<u8>) {
    let indices = doc["meshes"][0]["primitives"][0]["indices"].as_u64().unwrap();
    let accessors = doc["accessors"].as_array().unwrap().clone();
    let mut packed = Vec::new();
    for (i, view) in doc["bufferViews"].as_array_mut().unwrap().iter_mut().enumerate() {
        let start = view["byteOffset"].as_u64().unwrap() as usize;
        let length = view["byteLength"].as_u64().unwrap() as usize;
        let raw = &data[start..start + length];
        while packed.len() % 4 != 0 {
            packed.push(0);
        }
        let offset = packed.len();
        let Some((slot, accessor)) = accessors
            .iter()
            .enumerate()
            .find(|(_, a)| a["bufferView"] == i)
        else {
            // An embedded image stays as it is, in the real buffer.
            packed.extend_from_slice(raw);
            view["byteOffset"] = json!(offset);
            continue;
        };
        let size = match accessor["componentType"].as_u64().unwrap() {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            _ => 4,
        };
        let width = match accessor["type"].as_str().unwrap() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            _ => 16,
        };
        let count = accessor["count"].as_u64().unwrap() as usize;
        let (mode, stride, stream) = if slot as u64 == indices {
            let list = raw
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]) as u32)
                .collect::<Vec<_>>();
            ("INDICES", 2, sequence(&list))
        } else {
            ("ATTRIBUTES", size * width, vertices(raw, size * width))
        };
        packed.extend_from_slice(&stream);
        view["buffer"] = json!(1);
        view["extensions"] = json!({"EXT_meshopt_compression":{"buffer":0,"byteOffset":offset,
            "byteLength":stream.len(),"byteStride":stride,"count":count,"mode":mode}});
    }
    doc["buffers"] = json!([{"byteLength":packed.len()},
        {"byteLength":data.len(),"extensions":{"EXT_meshopt_compression":{"fallback":true}}}]);
    let mut used = doc["extensionsUsed"].as_array().cloned().unwrap_or_default();
    used.push(json!("EXT_meshopt_compression"));
    doc["extensionsUsed"] = json!(used);
    doc["extensionsRequired"] = json!(["EXT_meshopt_compression"]);
    (doc, packed)
}

#[test]
fn meshopt_views_decode_to_the_same_package_as_the_plain_document() {
    for textured in [false, true] {
        let settings = json!({"fitHeight":4.,"pivot":"floor"});
        let plain = convert("panel.glb", &glb(animated_panel(textured)), &settings).unwrap();
        let (doc, packed) = meshopt_document(animated_panel(textured));
        let compressed = convert("panel.glb", &glb((doc.clone(), packed.clone())), &settings).unwrap();
        assert_eq!(compressed.report, plain.report);
        assert_eq!(compressed.encode().unwrap(), plain.encode().unwrap());
        // The same document as .gltf text with the stream in a data URI.
        let mut text = doc;
        text["buffers"][0]["uri"] = json!(format!(
            "data:application/octet-stream;base64,{}",
            STANDARD.encode(&packed)
        ));
        let external = convert("panel.gltf", &serde_json::to_vec(&text).unwrap(), &settings).unwrap();
        assert_eq!(external.encode().unwrap(), plain.encode().unwrap());
    }
}

/// A quad with gltfpack-style storage: quantized positions scaled by the node,
/// octahedral normals behind a filter and integer texture coordinates.
fn quantized_quad() -> (Value, Vec<u8>) {
    let mut f = Document::default();
    let positions = [[0u16, 0, 0, 0], [1000, 0, 0, 0], [0, 1000, 0, 0], [1000, 1000, 0, 0]];
    let normals = [[0f32, 0., 1., 0.]; 4];
    let mut octahedral = [[0i8; 4]; 4];
    unsafe {
        ffi::meshopt_encodeFilterOct(octahedral.as_mut_ptr().cast(), 4, 4, 8, normals.as_ptr().cast());
    }
    let uv = [[0u8, 0, 0, 0], [3, 0, 0, 0], [0, 3, 0, 0], [3, 3, 0, 0]];
    let triangles = [0u32, 1, 2, 2, 1, 3];
    let stream = |f: &mut Document, raw: &[u8], stride: usize, count: usize, mode: &str, filter: &str| {
        let encoded = if mode == "TRIANGLES" {
            meshopt::encode_index_buffer(&triangles, 4).unwrap()
        } else {
            vertices(raw, stride)
        };
        let view = f.bytes(&encoded);
        let source = f.views[view].clone();
        f.views[view] = json!({"buffer":1,"byteOffset":0,"byteLength":count * stride,
            "extensions":{"EXT_meshopt_compression":{"buffer":0,"byteOffset":source["byteOffset"],
            "byteLength":source["byteLength"],"byteStride":stride,"count":count,"mode":mode,"filter":filter}}});
        if mode == "ATTRIBUTES" {
            f.views[view]["byteStride"] = json!(stride);
        }
        view
    };
    let p = stream(&mut f, bytemuck::cast_slice(&positions), 8, 4, "ATTRIBUTES", "NONE");
    let n = stream(&mut f, bytemuck::cast_slice(&octahedral), 4, 4, "ATTRIBUTES", "OCTAHEDRAL");
    let t = stream(&mut f, bytemuck::cast_slice(&uv), 4, 4, "ATTRIBUTES", "NONE");
    let i = stream(&mut f, &[], 2, 6, "TRIANGLES", "NONE");
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "extensionsUsed":["KHR_mesh_quantization","EXT_meshopt_compression"],
        "extensionsRequired":["KHR_mesh_quantization","EXT_meshopt_compression"],
        "nodes":[{"mesh":0,"name":"quad","scale":[0.002,0.002,0.002],"translation":[1,0,0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2},"indices":3}]}],
        "accessors":[
            {"bufferView":p,"componentType":5123,"count":4,"type":"VEC3","min":[0,0,0],"max":[1000,1000,0]},
            {"bufferView":n,"componentType":5120,"normalized":true,"count":4,"type":"VEC3"},
            {"bufferView":t,"componentType":5121,"count":4,"type":"VEC2"},
            {"bufferView":i,"componentType":5123,"count":6,"type":"SCALAR"}],
        "bufferViews":f.views,
        "buffers":[{"byteLength":f.data.len()},{"byteLength":32,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}]
    });
    (doc, f.data)
}

#[test]
fn quantized_attributes_and_filters_become_float_geometry() {
    let package = convert("quad.glb", &glb(quantized_quad()), &Value::Null).unwrap();
    assert_eq!(package.report["inputTriangles"], 2);
    assert_eq!(package.report["min"], json!([1., 0., 0.]));
    assert_eq!(package.report["max"], json!([3., 2., 0.]));
    let stream = &package.imported.stream;
    assert_eq!(stream.vertices.len(), 4);
    for v in &stream.vertices {
        assert_eq!(v.normal, [0, 0, 127, 0]);
        // Non-normalized integer coordinates keep their integer values.
        assert_eq!(v.uv[0], (v.pos[0] - 1.) * 1.5);
        assert_eq!(v.uv[1], v.pos[1] * 1.5);
    }
    // Quantization alone, with no compression, takes the same path.
    let mut f = Document::default();
    let p = f.add("VEC3", 5122, &[[0i16, 0, 0, 0], [32767, 0, 0, 0], [0, -32767, 0, 0]]);
    f.views[p]["byteStride"] = json!(8);
    f.accessors[p]["normalized"] = json!(true);
    f.accessors[p]["min"] = json!([0, -32767, 0]);
    f.accessors[p]["max"] = json!([32767, 0, 0]);
    let doc = json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "extensionsUsed":["KHR_mesh_quantization"],"extensionsRequired":["KHR_mesh_quantization"],
        "meshes":[{"primitives":[{"attributes":{"POSITION":p}}]}],
        "accessors":f.accessors,"bufferViews":f.views,"buffers":[{"byteLength":f.data.len()}]});
    let package = convert("tri.glb", &glb((doc, f.data)), &Value::Null).unwrap();
    assert_eq!(package.report["min"], json!([0., -1., 0.]));
    assert_eq!(package.report["max"], json!([1., 0., 0.]));
}

const SIDE: usize = 9;
/// A curved grid with positions, normals, texture coordinates and a colour.
fn grid() -> (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u8; 4]>, Vec<u32>) {
    let (mut p, mut n, mut t, mut c, mut i) = (vec![], vec![], vec![], vec![], vec![]);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (u, v) = (x as f32 / (SIDE - 1) as f32, y as f32 / (SIDE - 1) as f32);
            let slope = (u * 3.).cos() * 0.6;
            p.push([u * 2., v, (u * 3.).sin() * 0.2]);
            n.push(Vec3::new(-slope * 0.5, 0., 1.).normalize().to_array());
            t.push([u, 1. - v]);
            c.push([(u * 255.) as u8, (v * 255.) as u8, 40, 255]);
        }
    }
    for y in 0..SIDE - 1 {
        for x in 0..SIDE - 1 {
            let a = (y * SIDE + x) as u32;
            let (b, d) = (a + 1, a + SIDE as u32);
            i.extend([a, b, d, b, d + 1, d]);
        }
    }
    (p, n, t, c, i)
}
fn draco_stream(speed: i32) -> Vec<u8> {
    let (p, n, t, c, i) = grid();
    let mut mesh = DracoMesh::new();
    let mut add = |kind, width: u8, data_type, normalized, bytes: &[u8]| {
        let mut attribute = PointAttribute::new();
        attribute.init(kind, width, data_type, normalized, SIDE * SIDE);
        attribute.buffer_mut().write(0, bytes);
        mesh.add_attribute(attribute)
    };
    use GeometryAttributeType as G;
    // Unique ids follow insertion order: 0 position, 1 normal, 2 uv, 3 colour.
    add(G::Position, 3, DataType::Float32, false, bytemuck::cast_slice(&p));
    add(G::Normal, 3, DataType::Float32, false, bytemuck::cast_slice(&n));
    add(G::TexCoord, 2, DataType::Float32, false, bytemuck::cast_slice(&t));
    add(G::Color, 4, DataType::Uint8, true, bytemuck::cast_slice(&c));
    mesh.set_num_faces(i.len() / 3);
    for (face, tri) in i.chunks_exact(3).enumerate() {
        mesh.set_face(FaceIndex(face as u32), [tri[0].into(), tri[1].into(), tri[2].into()]);
    }
    let mut options = EncoderOptions::new();
    options.set_global_int("encoding_speed", speed);
    options.set_global_int("decoding_speed", speed);
    options.set_attribute_int(0, "quantization_bits", 14);
    options.set_attribute_int(1, "quantization_bits", 10);
    options.set_attribute_int(2, "quantization_bits", 12);
    let mut encoder = MeshEncoder::new();
    encoder.set_mesh(mesh);
    let mut buffer = EncoderBuffer::new();
    encoder.encode(&options, &mut buffer).unwrap();
    buffer.data().to_vec()
}
/// Accessors carry no buffer view, as in an exporter's Draco output.
fn draco_document(stream: &[u8]) -> (Value, Vec<u8>) {
    let mut f = Document::default();
    let view = f.bytes(stream);
    let count = SIDE * SIDE;
    let doc = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "extensionsUsed":["KHR_draco_mesh_compression"],
        "extensionsRequired":["KHR_draco_mesh_compression"],
        "nodes":[{"mesh":0,"name":"grid"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"COLOR_0":3},"indices":4,"mode":4,
            "extensions":{"KHR_draco_mesh_compression":{"bufferView":view,
                "attributes":{"POSITION":0,"NORMAL":1,"TEXCOORD_0":2,"COLOR_0":3}}}}]}],
        "accessors":[
            {"componentType":5126,"count":count,"type":"VEC3","min":[0,0,0],"max":[2,1,0.2]},
            {"componentType":5126,"count":count,"type":"VEC3"},
            {"componentType":5126,"count":count,"type":"VEC2"},
            {"componentType":5121,"normalized":true,"count":count,"type":"VEC4"},
            {"componentType":5123,"count":(SIDE - 1) * (SIDE - 1) * 6,"type":"SCALAR"}],
        "bufferViews":f.views,"buffers":[{"byteLength":f.data.len()}]
    });
    (doc, f.data)
}
fn plain_grid() -> (Value, Vec<u8>) {
    let (p, n, t, c, i) = grid();
    let mut f = Document::default();
    let attributes = json!({"POSITION":f.add("VEC3", 5126, &p),"NORMAL":f.add("VEC3", 5126, &n),
        "TEXCOORD_0":f.add("VEC2", 5126, &t),"COLOR_0":f.add("VEC4", 5121, &c)});
    f.accessors[0]["min"] = json!([0, 0, 0]);
    f.accessors[0]["max"] = json!([2, 1, 0.2]);
    f.accessors[3]["normalized"] = json!(true);
    let indices = f.add("SCALAR", 5125, &i);
    let doc = json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0,"name":"grid"}],
        "meshes":[{"primitives":[{"attributes":attributes,"indices":indices}]}],
        "accessors":f.accessors,"bufferViews":f.views,"buffers":[{"byteLength":f.data.len()}]});
    (doc, f.data)
}

#[test]
fn draco_primitives_decode_through_both_connectivity_coders() {
    let settings = json!({"mergeStatic":false,"triangles":500_000});
    let plain = convert("grid.glb", &glb(plain_grid()), &settings).unwrap();
    let expected = &plain.imported.stream;
    // Speed 10 writes sequential connectivity and speed 0 valence EdgeBreaker.
    for speed in [0, 5, 10] {
        let stream = draco_stream(speed);
        let package = convert("grid.glb", &glb(draco_document(&stream)), &settings).unwrap();
        assert_eq!(package.report["inputTriangles"], plain.report["inputTriangles"]);
        let size = Vec3::from_array(serde_json::from_value(package.report["size"].clone()).unwrap());
        assert!(size.abs_diff_eq(Vec3::new(2., 1., 0.2), 0.002), "{size}");
        let decoded = &package.imported.stream;
        assert_eq!(decoded.vertices.len(), expected.vertices.len());
        // Draco reorders points. Match each decoded vertex to its source by position.
        for v in &decoded.vertices {
            let at = Vec3::from_array(v.pos);
            let source = expected
                .vertices
                .iter()
                .min_by(|a, b| {
                    Vec3::from_array(a.pos)
                        .distance(at)
                        .total_cmp(&Vec3::from_array(b.pos).distance(at))
                })
                .unwrap();
            assert!(Vec3::from_array(source.pos).distance(at) < 1e-3, "speed {speed}");
            assert!(Vec2::from_array(source.uv).distance(Vec2::from_array(v.uv)) < 2e-3);
            assert!(v.normal.iter().zip(source.normal).all(|(a, b)| a.abs_diff(b) <= 2));
            assert_eq!(v.color, source.color);
        }
        // Every triangle still faces +Z on this height field.
        for tri in decoded.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|k| Vec3::from_array(decoded.vertices[k as usize].pos));
            assert!((b - a).cross(c - a).z > 0.);
        }
    }
}

fn message(label: &str, doc: Value, data: Vec<u8>) -> String {
    match convert("bad.glb", &glb((doc, data)), &Value::Null) {
        Ok(_) => panic!("accepted a document with a damaged {label}"),
        Err(error) => format!("{error:#}"),
    }
}

#[test]
fn malformed_compressed_geometry_is_rejected_with_a_reason() {
    let stream = draco_stream(5);
    let (doc, data) = draco_document(&stream);
    let with = |pointer: &str, value: Value| {
        let mut changed = doc.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        message(pointer, changed, data.clone())
    };
    let ext = "/meshes/0/primitives/0/extensions/KHR_draco_mesh_compression";
    assert!(with("/meshes/0/primitives/0/mode", json!(5)).contains("triangle list"));
    assert!(with(&format!("{ext}/bufferView"), json!(9)).contains("missing glTF buffer view"));
    assert!(with(&format!("{ext}/attributes/NORMAL"), json!(7)).contains("no attribute 7"));
    assert!(with("/accessors/2/type", json!("VEC3")).contains("does not match"));
    assert!(with("/meshes/0/primitives/0/attributes/NORMAL", json!(40)).contains("missing accessor"));
    assert!(with("/bufferViews/0/byteLength", json!(stream.len() / 2)).contains("Draco stream rejected"));
    assert!(with("/bufferViews/0/byteLength", json!(1u64 << 30)).contains("invalid glTF buffer view"));
    let (doc, data) = quantized_quad();
    let with = |pointer: &str, value: Value| {
        let mut changed = doc.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        message(pointer, changed, data.clone())
    };
    let ext = "/bufferViews/0/extensions/EXT_meshopt_compression";
    assert!(with(&format!("{ext}/count"), json!(5)).contains("disagree"));
    assert!(with(&format!("{ext}/count"), json!(u64::MAX)).contains("budget"));
    assert!(with(&format!("{ext}/byteStride"), json!(0)).contains("disagree"));
    assert!(with(&format!("{ext}/mode"), json!("POINTS")).contains("unknown meshopt mode"));
    assert!(with("/bufferViews/2/extensions/EXT_meshopt_compression/filter", json!("QUATERNION")).contains("does not fit"));
    assert!(with("/bufferViews/3/extensions/EXT_meshopt_compression/filter", json!("OCTAHEDRAL")).contains("does not fit"));
    assert!(with(&format!("{ext}/filter"), json!("WAVELET")).contains("unknown meshopt filter"));
    assert!(with(&format!("{ext}/byteLength"), json!(3)).contains("corrupt meshopt"));
    assert!(with(&format!("{ext}/byteLength"), json!(1u64 << 40)).contains("invalid glTF buffer view"));
    assert!(with(&format!("{ext}/buffer"), json!(1)).contains("fallback buffer"));
    assert!(with("/bufferViews/3/extensions/EXT_meshopt_compression/byteStride", json!(3)).contains("disagree"));
    assert!(with("/buffers/1/extensions", json!({})).contains("no data"));
    let mut sparse = doc.clone();
    sparse["accessors"][0]["sparse"] = json!({"count":1});
    assert!(message("sparse", sparse, data.clone()).contains("sparse quantized"));
    assert!(with("/accessors/0/count", json!(400)).contains("stride or range"));
    // A view left pointing at the fallback buffer has nothing to read.
    let mut orphan = doc.clone();
    orphan["bufferViews"][2].as_object_mut().unwrap().remove("extensions");
    assert!(message("orphan view", orphan, data.clone()).contains("fallback buffer"));
    // A truncated container is an error before any JSON is parsed.
    let whole = glb(quantized_quad());
    for cut in [5, 12, 19, 24, whole.len() - 3] {
        assert!(convert("cut.glb", &whole[..cut], &Value::Null).is_err());
    }
}

#[test]
fn damaged_streams_return_errors_without_panicking() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let sources = [
        glb(draco_document(&draco_stream(0))),
        glb(draco_document(&draco_stream(10))),
        glb(quantized_quad()),
        glb(meshopt_document(animated_panel(false))),
    ];
    for source in &sources {
        // Damage only the binary chunk, so the JSON still describes a stream.
        let json = u32::from_le_bytes(source[12..16].try_into().unwrap()) as usize;
        let start = 20 + json + 8;
        for _ in 0..150 {
            let mut damaged = source.clone();
            for _ in 0..1 + next() % 6 {
                let at = start + (next() % (damaged.len() - start) as u64) as usize;
                damaged[at] = match next() % 3 {
                    0 => 0,
                    1 => 255,
                    _ => next() as u8,
                };
            }
            let _ = convert("fuzz.glb", &damaged, &Value::Null);
        }
    }
}

/// The validating glTF reader indexes the POSITION accessor before it reports
/// a bad index, and leaves animation targets unchecked for later unwraps. Such
/// documents, plain or compressed, are refused before the reader sees them.
#[test]
fn documents_the_validating_reader_would_panic_on_are_rejected() {
    for (label, (doc, data)) in [
        ("plain", animated_panel(false)),
        ("meshopt", meshopt_document(animated_panel(false))),
    ] {
        let with = |change: &dyn Fn(&mut Value)| {
            let mut changed = doc.clone();
            change(&mut changed);
            message(label, changed, data.clone())
        };
        let found = with(&|d| {
            d.as_object_mut().unwrap().remove("accessors");
        });
        assert!(found.contains("names POSITION accessor 0, which is missing"), "{label}: {found}");
        let found = with(&|d| d["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(99));
        assert!(found.contains("names POSITION accessor 99"), "{label}: {found}");
        let found = with(&|d| d["animations"][0]["channels"][0]["target"]["path"] = json!("twist"));
        assert!(found.contains("targets the unknown path twist"), "{label}: {found}");
        let found = with(&|d| d["animations"][0]["channels"][0]["target"]["node"] = json!(40));
        assert!(found.contains("targets node 40, which is missing"), "{label}: {found}");
    }
}

#[test]
fn public_asset_import_converts_compressed_gltf_without_the_visual_flag() {
    let base = std::env::temp_dir().join(format!(
        "engine-draco-test-{}-{}",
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
    fs::write(base.join("assets/grid.glb"), glb(draco_document(&draco_stream(5)))).unwrap();
    fs::write(base.join("assets/plain.glb"), glb(plain_grid())).unwrap();
    let mut p = project::template("blank").unwrap();
    let import = |p: &mut world::Project, id: &str| {
        assets::import(&base, p, &json!({"id":id,"path":format!("assets/{id}.glb"),
            "author":"Test","license":"Test fixture","distribute":true}))
        .unwrap()
    };
    let grid = import(&mut p, "grid");
    assert_eq!(grid["asset"]["format"], "model");
    assert_eq!(grid["report"]["inputTriangles"], 128);
    // A small plain GLB keeps its original unconverted form.
    assert_eq!(import(&mut p, "plain")["asset"]["format"], "glb");
}

#[test]
fn an_opaque_model_keeps_the_mask_in_its_vertex_alpha_on_request() {
    // A mask that changes from corner to corner, on a plain opaque material.
    let masked = || {
        let (mut doc, mut data) = plain_grid();
        let view = doc["accessors"][3]["bufferView"].as_u64().unwrap() as usize;
        let first = doc["bufferViews"][view]["byteOffset"].as_u64().unwrap_or(0) as usize;
        for i in 0..SIDE * SIDE {
            data[first + i * 4 + 3] = (i % 5 * 60) as u8;
        }
        doc["materials"] = json!([{"name":"stone","alphaMode":"OPAQUE"}]);
        doc["meshes"][0]["primitives"][0]["material"] = json!(0);
        glb((doc, data))
    };
    let base = json!({"mergeStatic":false,"triangles":500_000});
    let read = |mode: Option<&str>| {
        let mut settings = base.clone();
        if let Some(mode) = mode {
            settings["vertexColors"] = json!(mode);
        }
        let package = convert("grid.glb", &masked(), &settings).unwrap();
        let alphas = package.imported.stream.vertices.iter().map(|v| v.color[3]).collect::<std::collections::BTreeSet<_>>();
        (alphas.into_iter().collect::<Vec<_>>(), package.report["vertexColors"].clone())
    };
    assert_eq!(read(None), (vec![255], Value::Null));
    assert_eq!(read(Some("rgb")).0, [255]);
    let (alphas, report) = read(Some("rgba"));
    assert_eq!(alphas, [0, 60, 120, 180, 240]);
    assert_eq!(report["mode"], "rgba");
    let mut wrong = base.clone();
    wrong["vertexColors"] = json!("alpha");
    assert!(convert("grid.glb", &masked(), &wrong).is_err());
}
