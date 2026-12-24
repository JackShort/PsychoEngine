//! OBJ and MTL text written inline. The archive form is the same ZIP a user
//! imports, so material libraries and maps resolve through the bounded lookup.
use super::*;

fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let config = zip::write::SimpleFileOptions::default();
    for (name, bytes) in members {
        zip.start_file(*name, config).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn fine(package: &Package) -> &Stream {
    if package.imported.model.detail.is_some() {
        &package.imported.detail
    } else {
        &package.imported.stream
    }
}

const CRATE: &str = "\
# A unit quad, a triangle with relative indices and a concave pentagon.
mtllib parts/crate set.mtl
o panel
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
usemtl painted
f 1/1/1 2/2/1 3/3/1 4/4/1
g wedge
v 2 0 0
v 3 0 0
v 2 1 0
usemtl plain
s 1
f -3 -2 -1
o ucx_panel
v 0 0 5
v 4 0 5
v 4 4 5
v 2 1 5
v 0 4 5
s off
f 8 9 10 11 12
l 1 2
";
const LIBRARY: &str = "\
newmtl painted
Kd 0.2 0.4 0.6
Ns 250
d 1.0
map_Kd -s 2 2 -o 0.25 0 maps/paint color.png
map_Bump -bm 0.5 maps/paint_n.png
newmtl plain
Kd 0.5
Ke 0 0 2
Pr 0.25
Pm 1
Tr 0.25
";

#[test]
fn obj_with_mtl_maps_polygons_and_relative_indices() {
    let color = png([200, 100, 50, 255]);
    let normal = png([128, 128, 255, 255]);
    let bytes = archive(&[
        ("model/crate.obj", CRATE.as_bytes()),
        ("model/parts/crate set.mtl", LIBRARY.as_bytes()),
        ("model/parts/maps/paint color.png", &color),
        ("model/parts/maps/paint_n.png", &normal),
    ]);
    let package = convert("crate.zip", &bytes, &json!({"mergeStatic":false})).unwrap();
    let report = &package.report;
    // The collision-prefixed object is skipped by the shared node rule.
    assert_eq!(report["inputTriangles"], 3);
    assert_eq!(report["nodeNames"], json!(["panel", "wedge"]));
    assert_eq!(report["materials"], json!(["painted", "plain"]));
    assert_eq!(report["textureLayers"], 1);
    assert_eq!(report["size"], json!([3., 1., 0.]));
    assert!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().starts_with("Line elements omitted"))
    );
    let model = &package.imported.model;
    let stream = fine(&package);
    let painted = model
        .pieces
        .iter()
        .find(|p| p.material.texture.is_some())
        .unwrap();
    assert_eq!(painted.material.color, [1.; 4]);
    // Ns 250 is roughness 0.5 in the Blender convention.
    assert_eq!(painted.material.roughness, 0.5);
    let plain = model
        .pieces
        .iter()
        .find(|p| p.material.texture.is_none())
        .unwrap();
    assert_eq!(plain.material.color, [0.5, 0.5, 0.5, 0.75]);
    assert!(plain.material.blend);
    assert_eq!(plain.material.roughness, 0.25);
    assert_eq!(plain.material.metallic, 1.);
    assert_eq!(plain.material.glow, [0., 0., 2.]);
    let vertices = |piece: &Piece| {
        stream.indices[piece.first as usize..][..piece.count as usize]
            .iter()
            .map(|&i| stream.vertices[i as usize])
            .collect::<Vec<_>>()
    };
    let quad = vertices(painted);
    assert_eq!(quad.len(), 6);
    for v in &quad {
        assert_eq!(v.normal, [0, 0, 127, 0]);
        // u' = 2u + 0.25 and v' = 1 - 2v, from -s, -o and the flipped V axis.
        assert_eq!(v.uv[0], 2. * v.pos[0] + 0.25);
        assert_eq!(v.uv[1], 1. - 2. * v.pos[1]);
    }
    let wedge = vertices(plain);
    assert_eq!(wedge.len(), 3);
    assert!(wedge.iter().all(|v| v.normal == [0, 0, 127, 0]));
    // Counterclockwise faces keep their winding.
    for tri in quad.chunks_exact(3).chain(wedge.chunks_exact(3)) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|v| Vec3::from_array(v.pos));
        assert!((b - a).cross(c - a).z > 0.);
    }
    let tile = material::parse(&package.maps[0]).unwrap()[0].decode().unwrap();
    assert!(tile.color[0].abs_diff(200) < 6 && tile.color[2].abs_diff(50) < 6);
    let all = convert("crate.zip", &bytes, &json!({"allNodes":true,"mergeStatic":false})).unwrap();
    assert_eq!(all.report["inputTriangles"], 6);
    assert_eq!(all.report["nodeNames"], json!(["panel", "wedge", "ucx_panel"]));
    let only = convert("crate.zip", &bytes, &json!({"nodes":["wedge"]})).unwrap();
    assert_eq!(only.report["inputTriangles"], 1);
    assert!(convert("crate.zip", &bytes, &json!({"nodes":["absent"]})).is_err());
    assert!(convert("crate.zip", &bytes, &json!({"lightmap":true})).is_err());
    let encoded = package.encode().unwrap();
    assert_eq!(Package::read(&encoded).unwrap().encode().unwrap(), encoded);
}

#[test]
fn concave_polygons_are_ear_clipped_inside_the_outline() {
    // The reflex corner at (2,1) makes a fan from the first corner leave the outline.
    let text = "v 0 0 0\nv 4 0 0\nv 4 4 0\nv 2 1 0\nv 0 4 0\nf 1 2 3 4 5\n";
    let package = convert("arrow.obj", text.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    let stream = fine(&package);
    assert_eq!(stream.indices.len(), 9);
    let mut area = 0.;
    for tri in stream.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec3::from_array(stream.vertices[i as usize].pos));
        let z = (b - a).cross(c - a).z;
        assert!(z > 0., "triangle is flipped or degenerate");
        area += z * 0.5;
    }
    // Shoelace area of the outline. A fan would overlap and sum to more.
    assert!((area - 10.0f32).abs() < 1e-4, "{area}");
    // The same outline facing -Z keeps its orientation.
    let back = "v 0 0 0\nv 0 4 0\nv 2 1 0\nv 4 4 0\nv 4 0 0\nf 1 2 3 4 5\n";
    let package = convert("arrow.obj", back.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    let stream = fine(&package);
    for tri in stream.indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| Vec3::from_array(stream.vertices[i as usize].pos));
        assert!((b - a).cross(c - a).z < 0.);
    }
}

#[test]
fn generated_normals_follow_smoothing_groups_and_vertex_colors_survive() {
    // Two faces of a ridge share an edge. `s 1` averages across it; `s off` does not.
    let ridge = |smoothing: &str| {
        format!(
            "v -1 0 0 1 0 0\nv 0 1 0 0 1 0\nv 0 1 1 0 0 1\nv -1 0 1\nv 1 0 0\nv 1 0 1\n{smoothing}\nf 4 3 2 1\nf 3 6 5 2\n"
        )
    };
    let read = |text: String| {
        let package = convert("ridge.obj", text.as_bytes(), &json!({"mergeStatic":false})).unwrap();
        fine(&package).vertices.clone()
    };
    let smooth = read(ridge("s 1"));
    assert_eq!(smooth.len(), 6);
    let top = smooth.iter().find(|v| v.pos == [0., 1., 0.]).unwrap();
    assert_eq!(top.normal, [0, 127, 0, 0]);
    assert_eq!(top.color, [0, 255, 0, 255]);
    assert_eq!(smooth.iter().find(|v| v.pos == [-1., 0., 1.]).unwrap().color, [255; 4]);
    let flat = read(ridge("s off"));
    assert_eq!(flat.len(), 12);
    assert!(flat.iter().all(|v| v.normal[1] == 90 && v.normal[0].abs() == 90));
    assert_eq!(read(ridge("")).len(), 12);
}

#[test]
fn bare_obj_reports_missing_library_and_archive_prefers_established_formats() {
    let text = "mtllib lost.mtl\nusemtl red\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let package = convert("bare.obj", text.as_bytes(), &Value::Null).unwrap();
    let warnings = package.report["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("lost.mtl")));
    assert_eq!(package.report["materials"], json!(["red"]));
    // A GLB beside an OBJ copy is still chosen without settings.file.
    let both = archive(&[
        ("a/panel.glb", &glb(animated_panel(false))),
        ("a/panel.obj", text.as_bytes()),
    ]);
    assert_eq!(convert("both.zip", &both, &Value::Null).unwrap().report["file"], "a/panel.glb");
    let chosen = convert("both.zip", &both, &json!({"file":"a/panel.obj"})).unwrap();
    assert_eq!(chosen.report["inputTriangles"], 1);
    let two = archive(&[("a.obj", text.as_bytes()), ("b.obj", text.as_bytes())]);
    assert!(convert("two.zip", &two, &Value::Null).is_err());
}

#[test]
fn malformed_obj_is_rejected_with_the_line_and_never_panics() {
    let base = "v 0 0 0\nv 1 0 0\nv 0 1 0\n";
    for (bad, reason) in [
        ("f 1 2 4\n", "outside"),
        ("f 1 2 0\n", "outside"),
        ("f 1 2 -4\n", "outside"),
        ("f 1 2\n", "three corners"),
        ("f 1/1 2 3\n", "outside"),
        ("f 1//1 2 3\n", "outside"),
        ("f 1/1/1/1 2 3\n", "outside"),
        ("f 1 2 x\n", "invalid face index"),
        ("f 1 2 99999999999999999999\n", "invalid face index"),
        ("v 1 nan 0\n", "invalid number"),
        ("v 1 1e99 0\n", "invalid number"),
        ("v 1 2\n", "expected 3 numbers"),
        ("vn 1\n", "expected 3 numbers"),
        ("s many\n", "smoothing"),
    ] {
        let text = format!("{base}{bad}f 1 2 3\n");
        let error = format!("{:#}", convert("bad.obj", text.as_bytes(), &Value::Null).err().unwrap());
        assert!(error.contains("OBJ line 4") && error.contains(reason), "{bad:?}: {error}");
    }
    assert!(convert("empty.obj", b"", &Value::Null).is_err());
    assert!(convert("points.obj", b"v 0 0 0\np 1\n", &Value::Null).is_err());
    // Coordinates outside the shared geometry range fail after parsing.
    assert!(convert("far.obj", b"v 0 0 0\nv 1e30 0 0\nv 0 1 0\nf 1 2 3\n", &Value::Null).is_err());
    let wide = format!("{base}f 1 2 3{}\n", " 1".repeat(65_540));
    assert!(format!("{:#}", convert("wide.obj", wide.as_bytes(), &Value::Null).err().unwrap()).contains("corners"));
    let long = format!("{base}# {}\nf 1 2 3\n", "x".repeat((1 << 20) + 1));
    assert!(format!("{:#}", convert("long.obj", long.as_bytes(), &Value::Null).err().unwrap()).contains("longer than"));
    let mtl = |body: &str| {
        archive(&[
            ("m.obj", format!("mtllib m.mtl\nusemtl a\n{base}f 1 2 3\n").as_bytes()),
            ("m.mtl", body.as_bytes()),
        ])
    };
    assert!(convert("m.zip", &mtl("newmtl a\nKd 1 x 0\n"), &Value::Null).is_err());
    assert!(convert("m.zip", &mtl("newmtl a\nmap_Kd -s 1\n"), &Value::Null).is_err());
    assert!(convert("m.zip", &mtl("newmtl a\nmap_Kd -bm 1e9 a.png\n"), &Value::Null).is_err());
    assert!(convert("m.zip", &mtl("newmtl\n"), &Value::Null).is_err());
    // A library is read once however often it is named, and the distinct
    // names a file lists are counted after splitting, not per statement.
    let library = "newmtl a\nKd 1 0 0\n".repeat(64);
    let repeated = format!("{}usemtl a\n{base}f 1 2 3\n", format!("mtllib{}\n", " m.mtl ./m.mtl".repeat(140)).repeat(16));
    let package = convert(
        "m.zip",
        &archive(&[("m.obj", repeated.as_bytes()), ("m.mtl", library.as_bytes())]),
        &Value::Null,
    )
    .unwrap();
    assert_eq!(package.report["materials"], json!(["a"]));
    let many = format!("mtllib {}\n{base}f 1 2 3\n", (0..257).map(|i| format!("l{i}.mtl")).collect::<Vec<_>>().join(" "));
    let error = format!("{:#}", convert("many.obj", many.as_bytes(), &Value::Null).err().unwrap());
    assert!(error.contains("more than 256 material libraries"), "{error}");
    // Unlinked maps, spectral colours and unknown statements degrade to warnings.
    let lenient = convert(
        "m.zip",
        &mtl("Kd 1 0 0\nnewmtl a\nKd spectral curve.rfl\nmap_Kd ../../outside.png\nillum 2\nrefl -type sphere sky.png\n"),
        &Value::Null,
    )
    .unwrap();
    assert!(lenient.report["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("unresolved color map")));
    // Deterministic byte damage over a valid file returns Ok or Err, never a panic.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let valid = CRATE.as_bytes();
    for _ in 0..400 {
        let mut damaged = valid.to_vec();
        for _ in 0..1 + next() % 4 {
            let at = (next() % damaged.len() as u64) as usize;
            match next() % 3 {
                0 => damaged[at] = (next() % 256) as u8,
                1 => damaged.truncate(at.max(1)),
                _ => damaged.insert(at, b"-/9 \n\\#"[(next() % 7) as usize]),
            }
        }
        let _ = convert("fuzz.obj", &damaged, &json!({"allNodes":true}));
    }
}

#[test]
fn public_asset_import_converts_a_local_obj() {
    let base = std::env::temp_dir().join(format!(
        "engine-obj-test-{}-{}",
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
    fs::write(base.join("assets/crate.obj"), CRATE).unwrap();
    let mut p = project::template("blank").unwrap();
    let r = assets::import(&base, &mut p, &json!({"id":"crate","path":"assets/crate.obj",
        "author":"Test","license":"Test fixture","distribute":true,"settings":{"fitWidth":6}}))
    .unwrap();
    assert_eq!(r["asset"]["format"], "model");
    assert_eq!(r["report"]["file"], "crate.obj");
    assert_eq!(r["report"]["size"], json!([6., 2., 0.]));
    assert_eq!(r["asset"]["settings"]["sourceDigest"], world::digest(CRATE.as_bytes()));
}

#[test]
fn obj_accepts_more_than_16_material_libraries_and_large_material_tables() {
    let mut obj = String::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..24 {
        let name = format!("lib_{i}.mtl");
        obj.push_str(&format!("mtllib {name}\n"));
        files.push((name, format!("newmtl mat_{i}\nKd 0.5 0.6 0.7\n").into_bytes()));
    }
    obj.push_str("v 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl mat_23\nf 1 2 3\n");
    let mut members: Vec<(&str, &[u8])> = vec![("scene.obj", obj.as_bytes())];
    for (name, bytes) in &files {
        members.push((name.as_str(), bytes.as_slice()));
    }
    let zip = archive(&members);
    let pkg = convert("scene.zip", &zip, &json!({})).unwrap();
    assert_eq!(pkg.report["inputTriangles"], 1);
}
