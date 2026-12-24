//! USD stages written inline as text. The binary and packaged forms are made
//! from the same text with the `openusd` writer, so no fixture files are kept.
use super::*;
use openusd::sdf;

fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    // A USDZ package stores its members without compression.
    let config = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in members {
        zip.start_file(*name, config).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
/// The binary crate form of a text layer.
fn binary(text: &str) -> Vec<u8> {
    let layer = sdf::Layer::from_bytes("scene.usda", text.as_bytes().to_vec()).unwrap();
    let mut bytes = Vec::new();
    sdf::LayerRegistry::find_by_id("usdc")
        .unwrap()
        .write(layer.data(), &mut Cursor::new(&mut bytes))
        .unwrap();
    assert!(bytes.starts_with(b"PXR-USDC"));
    bytes
}
fn fine(package: &Package) -> &Stream {
    if package.imported.model.detail.is_some() {
        &package.imported.detail
    } else {
        &package.imported.stream
    }
}
fn message(file: &str, bytes: &[u8]) -> String {
    format!(
        "{:#}",
        convert(file, bytes, &json!({"mergeStatic":false}))
            .err()
            .expect("a malformed stage was accepted")
    )
}
fn warned(package: &Package, start: &str) -> bool {
    package.report["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().starts_with(start))
}

/// A Z-up stage in centimetres: a wall panel with a preview surface, a face
/// subset with a second material, an unshaded cap and prims that are skipped.
const KIOSK: &str = r#"#usda 1.0
(
    defaultPrim = "Kiosk"
    metersPerUnit = 0.01
    upAxis = "Z"
)
def Xform "Kiosk"
{
    double3 xformOp:translate = (100, 0, 0)
    uniform token[] xformOpOrder = ["xformOp:translate"]

    def Mesh "Wall" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    )
    {
        int[] faceVertexCounts = [4, 4]
        int[] faceVertexIndices = [0, 1, 2, 3, 1, 4, 5, 2]
        point3f[] points = [(0, 0, 0), (100, 0, 0), (100, 0, 200), (0, 0, 200), (200, 0, 0), (200, 0, 200)]
        normal3f[] normals = [(0, -1, 0)] (
            interpolation = "constant"
        )
        texCoord2f[] primvars:uvs = [(0, 0), (1, 0), (1, 1), (0, 1)] (
            interpolation = "faceVarying"
        )
        int[] primvars:uvs:indices = [0, 1, 2, 3, 0, 1, 2, 3]
        uniform token subdivisionScheme = "none"
        rel material:binding = </Kiosk/Looks/Paint>

        def GeomSubset "Trim"
        {
            uniform token elementType = "face"
            uniform token familyName = "materialBind"
            int[] indices = [1]
            rel material:binding = </Kiosk/Looks/Lamp>
        }
    }

    def Xform "Top"
    {
        float xformOp:rotateZ = 90
        float3 xformOp:scale = (2, 1, 1)
        double3 xformOp:translate = (0, 0, 200)
        uniform token[] xformOpOrder = ["xformOp:translate", "xformOp:rotateZ", "xformOp:scale"]

        def Mesh "Cap"
        {
            uniform token orientation = "leftHanded"
            int[] faceVertexCounts = [3]
            int[] faceVertexIndices = [0, 2, 1]
            point3f[] points = [(0, 0, 0), (50, 0, 0), (0, 100, 0)]
            color3f[] primvars:displayColor = [(1, 0, 0), (0, 1, 0), (0, 0, 1)] (
                interpolation = "vertex"
            )
            uniform token subdivisionScheme = "none"
        }
    }

    def Sphere "Ball"
    {
        double radius = 10
    }

    def Mesh "Hidden"
    {
        token visibility = "invisible"
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (900, 0, 0), (0, 900, 0)]
    }

    def Scope "Looks"
    {
        def Material "Paint"
        {
            token outputs:surface.connect = </Kiosk/Looks/Paint/Surface.outputs:surface>
            float inputs:rough = 0.4

            def Shader "Surface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor.connect = </Kiosk/Looks/Paint/Color.outputs:rgb>
                float inputs:roughness.connect = </Kiosk/Looks/Paint.inputs:rough>
                float inputs:metallic = 0.25
                token outputs:surface
            }

            def Shader "Color"
            {
                uniform token info:id = "UsdUVTexture"
                asset inputs:file = @./maps/paint.png@
                float2 inputs:st.connect = </Kiosk/Looks/Paint/Move.outputs:result>
                float3 outputs:rgb
            }

            def Shader "Move"
            {
                uniform token info:id = "UsdTransform2d"
                float2 inputs:in.connect = </Kiosk/Looks/Paint/Reader.outputs:result>
                float2 inputs:scale = (2, 2)
                float2 inputs:translation = (0.25, 0)
                float2 outputs:result
            }

            def Shader "Reader"
            {
                uniform token info:id = "UsdPrimvarReader_float2"
                string inputs:varname = "uvs"
                float2 outputs:result
            }
        }

        def Material "Lamp"
        {
            token outputs:surface.connect = </Kiosk/Looks/Lamp/Surface.outputs:surface>

            def Shader "Surface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (0.5, 0.5, 0.5)
                color3f inputs:emissiveColor = (0, 0, 2)
                float inputs:opacity = 0.75
                float inputs:roughness = 0.25
                token outputs:surface
            }
        }
    }
}
"#;

/// A skinned panel and a flag on a two joint skeleton with one animation.
const RIG: &str = r#"#usda 1.0
(
    endTimeCode = 24
    metersPerUnit = 1
    startTimeCode = 0
    timeCodesPerSecond = 24
    upAxis = "Y"
)
def SkelRoot "Rig" (
    customData = {
        int[] sizes = [1, 2, 3]
        dictionary nested = {
            string note = "kept"
        }
    }
    prepend apiSchemas = ["SkelBindingAPI"]
)
{
    rel skel:animationSource = </Rig/Wave>
    rel skel:skeleton = </Rig/Skel>

    def Mesh "Panel"
    {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
        int[] primvars:skel:jointIndices = [0, 1, 0, 1, 0, 1, 0, 1] (
            elementSize = 2
            interpolation = "vertex"
        )
        float[] primvars:skel:jointWeights = [0.75, 0.25, 0.75, 0.25, 0.75, 0.25, 0.75, 0.25] (
            elementSize = 2
            interpolation = "vertex"
        )
        uniform token subdivisionScheme = "none"
    }

    def Mesh "Flag"
    {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
        matrix4d primvars:skel:geomBindTransform = ( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 1, 0, 1) )
        int[] primvars:skel:jointIndices = [0] (
            elementSize = 1
            interpolation = "constant"
        )
        float[] primvars:skel:jointWeights = [1] (
            elementSize = 1
            interpolation = "constant"
        )
        uniform token[] skel:joints = ["hip/knee"]
        uniform token subdivisionScheme = "none"
    }

    def Skeleton "Skel"
    {
        uniform matrix4d[] bindTransforms = [( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1) ), ( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 1, 0, 1) )]
        uniform token[] joints = ["hip", "hip/knee"]
        uniform matrix4d[] restTransforms = [( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1) ), ( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 1, 0, 1) )]
    }

    def SkelAnimation "Wave"
    {
        uniform token[] joints = ["hip/knee"]
        quatf[] rotations.timeSamples = {
            0: [(1, 0, 0, 0)],
            24: [(0.70710677, 0, 0, 0.70710677)],
        }
        half3[] scales = [(1, 1, 1)]
        float3[] translations.timeSamples = {
            0: [(0, 1, 0)],
            24: [(0, 3, 0)],
        }
    }
}
"#;

/// A root layer that instances a referenced part twice and picks a variant.
const SET: &str = r#"#usda 1.0
(
    metersPerUnit = 1
    upAxis = "Y"
)
def Xform "Set"
{
    def "A" (
        instanceable = true
        references = @./parts/panel.usda@
    )
    {
    }

    def "B" (
        instanceable = true
        references = @./parts/panel.usda@
    )
    {
        double3 xformOp:translate = (5, 0, 0)
        uniform token[] xformOpOrder = ["xformOp:translate"]
    }

    def Xform "Choice" (
        variants = {
            string size = "big"
        }
        prepend variantSets = "size"
    )
    {
        variantSet "size" = {
            "big" {
                def Mesh "Big"
                {
                    int[] faceVertexCounts = [3]
                    int[] faceVertexIndices = [0, 1, 2]
                    point3f[] points = [(0, 0, 0), (8, 0, 0), (0, 8, 0)]
                    uniform token subdivisionScheme = "none"
                }
            }
            "small" {
                def Mesh "Small"
                {
                    int[] faceVertexCounts = [3]
                    int[] faceVertexIndices = [0, 1, 2]
                    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
                    uniform token subdivisionScheme = "none"
                }
            }
        }
    }
}
"#;
const PART: &str = r#"#usda 1.0
(
    defaultPrim = "Panel"
)
def Xform "Panel"
{
    def Mesh "Quad"
    {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
        texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1)] (
            interpolation = "vertex"
        )
        rel material:binding = </Panel/Looks/Paint>
    }

    def Scope "Looks"
    {
        def Material "Paint"
        {
            token outputs:surface.connect = </Panel/Looks/Paint/Surface.outputs:surface>

            def Shader "Surface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor.connect = </Panel/Looks/Paint/Color.outputs:rgb>
                float inputs:opacity.connect = </Panel/Looks/Paint/Color.outputs:a>
                float inputs:opacityThreshold = 0.5
                float inputs:roughness.connect = </Panel/Looks/Paint/Rough.outputs:g>
                token outputs:surface
            }

            def Shader "Color"
            {
                uniform token info:id = "UsdUVTexture"
                asset inputs:file = @./maps/paint.png@
                float3 outputs:rgb
                float outputs:a
            }

            def Shader "Rough"
            {
                uniform token info:id = "UsdUVTexture"
                asset inputs:file = @./maps/rough.png@
                float outputs:g
            }
        }
    }
}
"#;

#[test]
fn stage_units_transforms_subsets_and_preview_surfaces() {
    let paint = png([200, 100, 50, 255]);
    let bytes = archive(&[("kiosk.usda", KIOSK.as_bytes()), ("maps/paint.png", &paint)]);
    let package = convert("kiosk.zip", &bytes, &json!({"mergeStatic":false})).unwrap();
    let report = &package.report;
    // The sphere is omitted and the invisible mesh is skipped.
    assert_eq!(report["inputTriangles"], 5);
    assert_eq!(report["nodeNames"], json!(["Kiosk", "Wall", "Top", "Cap"]));
    assert_eq!(report["materials"], json!(["Lamp", "Paint", "default"]));
    assert_eq!(report["textureLayers"], 1);
    assert!(warned(&package, "Sphere prims are omitted"));
    assert!(warned(&package, "Lamp uses solid base color"));
    assert!(!warned(&package, "Subdivision surfaces"));
    // Centimetres with Z up become metres with Y up. The cap is scaled, then
    // turned, then moved, in the reverse of its op order.
    let near = |key: &str, expected: [f32; 3]| {
        let value: [f32; 3] = serde_json::from_value(report[key].clone()).unwrap();
        assert!(
            Vec3::from_array(value).abs_diff_eq(Vec3::from_array(expected), 1e-5),
            "{key} {value:?}"
        );
    };
    near("min", [0., 0., -1.]);
    near("max", [3., 2., 0.]);
    let model = &package.imported.model;
    let stream = fine(&package);
    let vertices = |piece: &Piece| {
        stream.indices[piece.first as usize..][..piece.count as usize]
            .iter()
            .map(|&i| stream.vertices[i as usize])
            .collect::<Vec<_>>()
    };
    let piece = |f: &dyn Fn(&Finish) -> bool| model.pieces.iter().find(|p| f(&p.material)).unwrap();
    let painted = piece(&|m| m.texture.is_some());
    assert_eq!(painted.material.color, [1.; 4]);
    // Roughness comes through the material's interface input.
    assert_eq!(painted.material.roughness, 0.4);
    assert_eq!(painted.material.metallic, 0.25);
    let wall = vertices(painted);
    assert_eq!(wall.len(), 6);
    for v in &wall {
        assert_eq!(v.normal, [0, -127, 0, 0]);
        // u' = 2u + 0.25 and v' = 1 - 2v, from the 2D transform and the
        // flipped V axis, read from the primvar the reader names.
        assert_eq!(v.uv[0], 2. * v.pos[0] / 100. + 0.25);
        assert_eq!(v.uv[1], 1. - 2. * v.pos[2] / 200.);
    }
    let lamp = piece(&|m| m.blend);
    assert_eq!(lamp.material.color, [0.5, 0.5, 0.5, 0.75]);
    assert_eq!(lamp.material.roughness, 0.25);
    assert_eq!(lamp.material.glow, [0., 0., 2.]);
    assert!(vertices(lamp).iter().all(|v| v.pos[0] >= 100.));
    // The unshaded cap shows its display color. Its left-handed face is
    // turned to the counterclockwise winding used everywhere else.
    let cap = vertices(piece(&|m| m.texture.is_none() && !m.blend));
    assert_eq!(
        cap.iter().map(|v| v.color).collect::<Vec<_>>(),
        [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
    );
    for tri in [&wall[..3], &wall[3..], &cap[..]] {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|v| Vec3::from_array(v.pos));
        let facet = (b - a).cross(c - a).normalize();
        let normal = Vec3::new(tri[0].normal[0] as f32, tri[0].normal[1] as f32, tri[0].normal[2] as f32);
        assert!(facet.dot(normal) > 126.);
    }
    let top = &model.rig.nodes[2];
    assert_eq!(top.rest.translation, [0., 0., 200.]);
    assert_eq!(top.rest.scale, [2., 1., 1.]);
    assert!(Quat::from_array(top.rest.rotation).abs_diff_eq(Quat::from_rotation_z(art::FRAC_PI_2), 1e-6));
    let tile = material::parse(&package.maps[0]).unwrap()[0].decode().unwrap();
    assert!(tile.color[0].abs_diff(200) < 6 && tile.color[2].abs_diff(50) < 6);
    let only = convert("kiosk.zip", &bytes, &json!({"nodes":["Cap"]})).unwrap();
    assert_eq!(only.report["inputTriangles"], 1);
    assert!(convert("kiosk.zip", &bytes, &json!({"nodes":["absent"]})).is_err());
    assert!(convert("kiosk.zip", &bytes, &json!({"lightmap":true})).is_err());
    let encoded = package.encode().unwrap();
    assert_eq!(Package::read(&encoded).unwrap().encode().unwrap(), encoded);
    // A bare layer imports too, and names the map it could not reach.
    let bare = convert("kiosk.usda", KIOSK.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    assert_eq!(bare.report["inputTriangles"], 5);
    assert_eq!(bare.report["textureLayers"], 0);
    assert!(warned(&bare, "Paint has an unresolved color map ./maps/paint.png"));
}

/// Everything but the name of the layer that was read.
fn same(a: &Package, b: &Package) {
    let strip = |p: &Package| {
        let mut report = p.report.clone();
        report.as_object_mut().unwrap().remove("file");
        report
    };
    assert_eq!(strip(a), strip(b));
    assert_eq!(a.maps, b.maps);
    assert_eq!(fine(a).indices, fine(b).indices);
    assert_eq!(format!("{:?}", fine(a).vertices), format!("{:?}", fine(b).vertices));
    assert_eq!(
        serde_json::to_value(&a.imported.model.rig).unwrap(),
        serde_json::to_value(&b.imported.model.rig).unwrap()
    );
}

#[test]
fn text_binary_and_packaged_layers_read_the_same_stage() {
    let paint = png([200, 100, 50, 255]);
    let options = json!({"mergeStatic":false});
    let text = convert(
        "kiosk.zip",
        &archive(&[("kiosk.usda", KIOSK.as_bytes()), ("maps/paint.png", &paint)]),
        &options,
    )
    .unwrap();
    let crate_bytes = binary(KIOSK);
    // A package names its own root: its first member, whatever else it holds.
    let package = archive(&[
        ("kiosk.usdc", &crate_bytes),
        ("maps/paint.png", &paint),
        ("extra.usda", b"#usda 1.0\n"),
    ]);
    let packaged = convert("kiosk.usdz", &package, &options).unwrap();
    assert_eq!(packaged.report["file"], "kiosk.usdc");
    same(&text, &packaged);
    // The same members as a plain ZIP need the choice spelled out.
    let text = format!("{:#}", convert("kiosk.zip", &package, &options).err().unwrap());
    assert!(text.contains("choose settings.file"), "{text}");
    let chosen = convert("kiosk.zip", &package, &json!({"mergeStatic":false,"file":"kiosk.usdc"})).unwrap();
    same(&packaged, &chosen);
    // `.usd` holds either encoding.
    let rig = convert("rig.usda", RIG.as_bytes(), &options).unwrap();
    for (name, bytes) in [
        ("rig.usdc", binary(RIG)),
        ("rig.usd", binary(RIG)),
        ("rig.usd", RIG.as_bytes().to_vec()),
    ] {
        same(&rig, &convert(name, &bytes, &options).unwrap());
    }
}

#[test]
fn skeleton_skin_bindings_and_animation() {
    let package = convert("rig.usda", RIG.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    let report = &package.report;
    assert_eq!(report["inputTriangles"], 3);
    assert_eq!(report["skins"], 2);
    assert_eq!(report["joints"], 3);
    assert_eq!(
        report["nodeNames"],
        json!(["Rig", "Panel", "Flag", "Skel", "hip", "knee"])
    );
    assert!(!warned(&package, "Time-sampled attributes"));
    let model = &package.imported.model;
    let stream = &package.imported.stream;
    assert_eq!(model.rig.nodes[5].parent, Some(4));
    assert_eq!(model.rig.nodes[4].parent, Some(3));
    assert_eq!(model.rig.nodes[5].rest.translation, [0., 1., 0.]);
    // The panel uses both joints. The flag names one and brings its own
    // bind transform, which cancels the joint's.
    assert_eq!(model.rig.skins[0].joints, [4, 5]);
    assert_eq!(model.rig.skins[1].joints, [5]);
    assert_eq!(
        Mat4::from_cols_array(&model.rig.skins[0].inverse[1]),
        Mat4::from_translation(-Vec3::Y)
    );
    assert_eq!(Mat4::from_cols_array(&model.rig.skins[1].inverse[0]), Mat4::IDENTITY);
    let clip = &model.rig.clips[0];
    assert_eq!((clip.name.as_str(), clip.length), ("Wave", 1.));
    // The constant scale equals the rest pose and needs no track.
    assert_eq!(
        clip.channels.iter().map(|c| (c.node, c.path, c.count)).collect::<Vec<_>>(),
        [(5, Path::Translation, 2), (5, Path::Rotation, 2)]
    );
    let mut pose = Pose::default();
    model.rig.sample(&stream.keys, Some(0), 0.5, false, &mut pose);
    assert!(pose.world[5].transform_point3(Vec3::ZERO).abs_diff_eq(Vec3::new(0., 2., 0.), 1e-5));
    // Halfway the knee is at y = 2 and turned an eighth about Z, which
    // swings the panel's bind origin, one unit below it, out to the side.
    let s = std::f32::consts::FRAC_1_SQRT_2;
    assert!(pose.joints[1].transform_point3(Vec3::ZERO).abs_diff_eq(Vec3::new(s, 2. - s, 0.), 1e-5));
    assert!(pose.joints[2].transform_point3(Vec3::ZERO).abs_diff_eq(Vec3::new(0., 2., 0.), 1e-5));
    model.rig.sample(&stream.keys, Some(0), 1., false, &mut pose);
    // A quarter turn about Z at the end carries +X to +Y.
    assert!(pose.world[5].transform_vector3(Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
    let stream = fine(&package);
    let skinned = |skin: usize| {
        let piece = model.pieces.iter().find(|p| p.skin == Some(skin)).unwrap();
        stream.indices[piece.first as usize..][..piece.count as usize]
            .iter()
            .map(|&i| stream.vertices[i as usize])
            .collect::<Vec<_>>()
    };
    for v in skinned(0) {
        assert_eq!((v.joints, v.weights), ([0, 1, 0, 0], [191, 64, 0, 0]));
    }
    for v in skinned(1) {
        assert_eq!((v.joints[0], v.weights), (0, [255, 0, 0, 0]));
    }
    let chosen = convert("rig.usda", RIG.as_bytes(), &json!({"clips":["Wave"]})).unwrap();
    assert_eq!(chosen.report["clips"].as_array().unwrap().len(), 1);
    assert!(convert("rig.usda", RIG.as_bytes(), &json!({"clips":["absent"]})).is_err());
    let none = convert("rig.usda", RIG.as_bytes(), &json!({"clips":[]})).unwrap();
    assert!(none.imported.model.rig.clips.is_empty());
    let encoded = package.encode().unwrap();
    assert_eq!(Package::read(&encoded).unwrap().encode().unwrap(), encoded);
    // A skeleton with only bind transforms derives its rest pose from them.
    let start = RIG.find("        uniform matrix4d[] restTransforms").unwrap();
    let end = start + RIG[start..].find('\n').unwrap() + 1;
    let derived = format!("{}{}", &RIG[..start], &RIG[end..]);
    let derived = convert("rig.usda", derived.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    assert_eq!(
        serde_json::to_value(&derived.imported.model.rig).unwrap(),
        serde_json::to_value(&model.rig).unwrap()
    );
    // And one with only rest transforms accumulates them into the bind pose.
    let start = RIG.find("        uniform matrix4d[] bindTransforms").unwrap();
    let end = start + RIG[start..].find('\n').unwrap() + 1;
    let derived = format!("{}{}", &RIG[..start], &RIG[end..]);
    let derived = convert("rig.usda", derived.as_bytes(), &json!({"mergeStatic":false})).unwrap();
    assert_eq!(
        serde_json::to_value(&derived.imported.model.rig).unwrap(),
        serde_json::to_value(&model.rig).unwrap()
    );
}

#[test]
fn references_instances_variants_and_layer_relative_maps() {
    let paint = png([200, 100, 50, 255]);
    let rough = png([0, 128, 0, 255]);
    let members: [(&str, &[u8]); 4] = [
        ("stage/set.usda", SET.as_bytes()),
        ("stage/parts/panel.usda", PART.as_bytes()),
        ("stage/parts/maps/paint.png", &paint),
        ("stage/parts/maps/rough.png", &rough),
    ];
    let options = json!({"mergeStatic":false,"file":"stage/set.usda"});
    let package = convert("set.zip", &archive(&members), &options).unwrap();
    let report = &package.report;
    // Two instances of the referenced quad and the selected variant.
    assert_eq!(report["inputTriangles"], 5);
    assert_eq!(
        report["nodeNames"],
        json!(["Set", "A", "Quad", "B", "Quad", "Choice", "Big"])
    );
    assert_eq!(report["size"], json!([8., 8., 0.]));
    assert_eq!(report["materials"], json!(["Paint", "default"]));
    // Both instances share one cooked material, found beside the part layer.
    assert_eq!(report["textureLayers"], 1);
    assert!(warned(&package, "Subdivision surfaces import as their control mesh"));
    let model = &package.imported.model;
    assert_eq!(model.rig.nodes[3].rest.translation, [5., 0., 0.]);
    let painted = &model.pieces.iter().find(|p| p.material.texture.is_some()).unwrap().material;
    // Opacity from the color map's alpha with a threshold is a cutout, and
    // the green channel of the second map is the roughness.
    assert_eq!((painted.cutoff, painted.blend, painted.roughness), (0.5, false, 1.));
    let tile = material::parse(&package.maps[0]).unwrap()[0].decode().unwrap();
    assert!(tile.response[1].abs_diff(128) < 6, "{:?}", tile.response);
    // A subdivision cage without authored normals is smooth.
    let stream = fine(&package);
    assert!(stream.vertices.iter().all(|v| v.normal == [0, 0, 127, 0]));
    // The same stage as a package whose root layer comes first.
    let ordered = [members[0], members[2], members[1], members[3]];
    let packaged = convert("set.usdz", &archive(&ordered), &json!({"mergeStatic":false})).unwrap();
    same(&package, &packaged);
    // Without the part layer the reference cannot be composed.
    let text = format!(
        "{:#}",
        convert("set.usdz", &archive(&members[..1]), &json!({})).err().unwrap()
    );
    assert!(text.contains("missing from the archive"), "{text}");
    // References that loop are reported and the rest of the stage imports.
    let looped = format!(
        "{SET}def \"Loop\" (\n    references = </Other>\n)\n{{\n}}\ndef \"Other\" (\n    references = </Loop>\n)\n{{\n}}\n"
    );
    let mut cyclic = members;
    cyclic[0].1 = looped.as_bytes();
    let package = convert("set.zip", &archive(&cyclic), &options).unwrap();
    assert_eq!(package.report["inputTriangles"], 5);
    assert!(warned(&package, "USD composition reported"));
}

#[test]
fn malformed_stages_are_rejected_with_reasons() {
    let edit = |source: &str, from: &str, to: &str| {
        assert!(source.contains(from), "{from}");
        source.replace(from, to)
    };
    let text = |source: String| message("stage.usda", source.as_bytes());
    for (source, from, to, reason) in [
        (KIOSK, "1, 4, 5, 2]", "1, 4, 9, 2]", "a face corner outside its points"),
        (KIOSK, "1, 4, 5, 2]", "1, 4, -1, 2]", "a face corner outside its points"),
        (KIOSK, "faceVertexCounts = [4, 4]", "faceVertexCounts = [4, 5]", "its face counts need 9"),
        (KIOSK, "faceVertexCounts = [4, 4]", "faceVertexCounts = [4, -4]", "a face with -4 corners"),
        (KIOSK, "xformOp:rotateZ", "xformOp:twist", "unsupported transform op xformOp:twist"),
        (KIOSK, "float xformOp:rotateZ = 90", "string xformOp:rotateZ = \"far\"", "of the wrong type"),
        (KIOSK, "upAxis = \"Z\"", "upAxis = \"X\"", "upAxis must be Y or Z"),
        (KIOSK, "metersPerUnit = 0.01", "metersPerUnit = 0", "metersPerUnit is out of range"),
        (KIOSK, "float inputs:rough = 0.4", "float inputs:rough.connect = </Kiosk/Looks/Paint.inputs:rough>", "more than 8 links or in a loop"),
        (RIG, "[\"hip\", \"hip/knee\"]", "[\"hip/knee\", \"hip\"]", "before its parent"),
        (RIG, "[\"hip\", \"hip/knee\"]", "[\"hip\", \"hip\"]", "lists joint hip twice"),
        (RIG, "[0.75, 0.25, 0.75, 0.25, 0.75, 0.25, 0.75, 0.25]", "[0.75, 0.25]", "do not match its points"),
        (RIG, "[0, 1, 0, 1, 0, 1, 0, 1]", "[0, 1, 0, 7, 0, 1, 0, 1]", "invalid joint index or influence"),
        (RIG, "skel:joints = [\"hip/knee\"]", "skel:joints = [\"elbow\"]", "joint elbow, which its skeleton lacks"),
        (RIG, "24: [(0, 3, 0)],", "24: [(0, 3, 0), (0, 4, 0)],", "do not match its 1 joints"),
        (RIG, "24: [(0.70710677, 0, 0, 0.70710677)],", "24: [(0, 0, 0, 0)],", "a zero or nonfinite rotation"),
    ] {
        let found = text(edit(source, from, to));
        assert!(found.contains(reason), "{reason}: {found}");
    }
    // Parse errors keep one line and no excerpt of the file.
    let broken = text("#usda 1.0\ndef Mesh \"A\" {\n    int[] secret = [1, 2\n}\n".into());
    assert!(broken.starts_with("USD: ") && !broken.contains('\n') && broken.len() < 300, "{broken}");
    assert!(text("not a stage".into()).starts_with("USD: "));
    // Prims nested past the importer's depth, then past the parser's own.
    let nest = |depth: usize| {
        let mut source = "#usda 1.0\n".to_string();
        for i in 0..depth {
            source.push_str(&format!("def Xform \"p{i}\" {{\n"));
        }
        source.push_str(&"}\n".repeat(depth));
        source
    };
    assert!(text(nest(260)).contains("more than 256 deep"));
    assert!(text(nest(4000)).contains("nested more than 256 deep"));
    // Nesting inside the parser's limit is read on the importer's own stack,
    // whatever thread calls it. So is everything after the parser.
    let deep = format!(
        "#usda 1.0\n(\n    customLayerData = {{\n{}int leaf = 1\n{}    }}\n)\n{}",
        "dictionary d = {\n".repeat(200),
        "}\n".repeat(200),
        &RIG[RIG.find("def SkelRoot").unwrap()..]
    );
    let small = std::thread::Builder::new()
        .stack_size(96 << 10)
        .spawn(move || convert("deep.usda", deep.as_bytes(), &json!({})).map(|p| p.report["inputTriangles"].clone()))
        .unwrap();
    assert_eq!(small.join().unwrap().unwrap(), 3);
    // A stage with no mesh has nothing to import.
    assert!(text("#usda 1.0\ndef Xform \"Empty\" {\n}\n".into()).contains("no triangle geometry"));

    let crate_bytes = binary(KIOSK);
    assert!(message("stage.usdc", &crate_bytes[..crate_bytes.len() / 2]).contains("USD layer stage.usdc"));
    assert!(message("stage.usdc", &crate_bytes[..40]).contains("the USD crate is truncated"));
    let mut newer = crate_bytes.clone();
    newer[9] = 99;
    assert!(message("stage.usdc", &newer).contains("USD crate version 0.99.0 is not supported"));
    let mut tabled = crate_bytes.clone();
    let toc = u64::from_le_bytes(tabled[16..24].try_into().unwrap()) as usize;
    // The first section is the token table. Claim four billion tokens.
    let start = u64::from_le_bytes(tabled[toc + 24..toc + 32].try_into().unwrap()) as usize;
    assert_eq!(&tabled[toc + 8..toc + 14], b"TOKENS");
    tabled[start..start + 8].copy_from_slice(&(1u64 << 32).to_le_bytes());
    assert!(message("stage.usdc", &tabled).contains("exceeds the import budget"));
    // An array that claims a trillion elements is refused before any
    // attempt to decode it.
    let values = (0..1234).map(|i| format!("{i}.5")).collect::<Vec<_>>().join(", ");
    let marked = binary(&format!(
        "#usda 1.0\ndef Mesh \"M\"\n{{\n    custom float[] marker = [{values}]\n}}\n"
    ));
    let needle = 1234u64.to_le_bytes();
    let found = marked
        .windows(8)
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(found.len(), 1);
    let mut huge = marked.clone();
    huge[found[0]..found[0] + 8].copy_from_slice(&(1u64 << 40).to_le_bytes());
    assert!(message("stage.usdc", &huge).contains("exceeds the 2 GiB import budget"));
    // Only USD layers count as the root.
    let members = archive(&[("a.usda", KIOSK.as_bytes()), ("b.usda", RIG.as_bytes())]);
    assert!(message("pair.zip", &members).contains("choose settings.file"));
}

/// The remaining composition arcs, transform ops and mesh details.
const DETAIL: &str = r#"#usda 1.0
(
    metersPerUnit = 1
    subLayers = [
        @./extra.usda@
    ]
    upAxis = "Y"
)
class "_tinted"
{
    color3f[] primvars:displayColor = [(0, 1, 0)]
}

def Mesh "Tinted" (
    inherits = </_tinted>
)
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    float[] primvars:displayOpacity = [0.5]
    uniform token subdivisionScheme = "none"
}

def Xform "Root" (
    prepend apiSchemas = ["MaterialBindingAPI"]
)
{
    rel material:binding = </Root/Looks/Plain>

    def Xform "Turned"
    {
        quatf xformOp:orient = (0.70710677, 0, 0.70710677, 0)
        float3 xformOp:rotateXYZ = (90, 0, 90)
        matrix4d xformOp:transform = ( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 7, 1) )
        double3 xformOp:translate:pivot = (1, 2, 3)
        uniform token[] xformOpOrder = ["xformOp:translate:pivot", "xformOp:rotateXYZ", "xformOp:orient", "xformOp:transform", "!invert!xformOp:translate:pivot"]

        def Mesh "Holed"
        {
            int[] faceVertexCounts = [4, 4]
            int[] faceVertexIndices = [0, 1, 2, 3, 4, 5, 6, 7]
            int[] holeIndices = [1]
            point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 9), (9, 0, 9), (9, 9, 9), (0, 9, 9)]
            uniform token subdivisionScheme = "none"
        }
    }

    def Mesh "Guide"
    {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0, 1, 2]
        point3f[] points = [(0, 0, 0), (50, 0, 0), (0, 50, 0)]
        uniform token purpose = "guide"
    }

    def "Loaded" (
        payload = @./parts/panel.usda@
    )
    {
    }

    def Scope "Looks"
    {
        def Material "Plain"
        {
            token outputs:surface.connect = </Root/Looks/Plain/Surface.outputs:surface>

            def Shader "Surface"
            {
                uniform token info:id = "UsdPreviewSurface"
                color3f inputs:diffuseColor = (0.2, 0.4, 0.6)
                color3f inputs:emissiveColor.connect = </Root/Looks/Plain/Glow.outputs:rgb>
                normal3f inputs:normal.connect = </Root/Looks/Plain/Bump.outputs:rgb>
                float inputs:occlusion.connect = </Root/Looks/Plain/Bump.outputs:b>
                int inputs:useSpecularWorkflow = 1
                token outputs:surface
            }

            def Shader "Glow"
            {
                uniform token info:id = "UsdUVTexture"
                asset inputs:file = @maps/glow.png@
                float3 outputs:rgb
            }

            def Shader "Bump"
            {
                uniform token info:id = "UsdUVTexture"
                asset inputs:file = @maps/bump.png@
                float3 outputs:rgb
                float outputs:b
            }
        }
    }
}
"#;
const EXTRA: &str = r#"#usda 1.0
def Mesh "Added"
{
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    uniform token subdivisionScheme = "none"
}
"#;

#[test]
fn sublayers_payloads_inherits_ops_holes_and_texture_inputs() {
    let paint = png([200, 100, 50, 255]);
    let rough = png([0, 128, 0, 255]);
    let glow = png([20, 50, 80, 255]);
    let bump = png([128, 128, 255, 255]);
    let bytes = archive(&[
        ("detail.usda", DETAIL.as_bytes()),
        ("extra.usda", EXTRA.as_bytes()),
        ("parts/panel.usda", PART.as_bytes()),
        ("parts/maps/paint.png", &paint),
        ("parts/maps/rough.png", &rough),
        ("maps/glow.png", &glow),
        ("maps/bump.png", &bump),
    ]);
    let options = json!({"mergeStatic":false,"file":"detail.usda"});
    let package = convert("detail.zip", &bytes, &options).unwrap();
    let report = &package.report;
    // The hole and the guide are left out. The payload and the sublayer
    // are composed in, and USD orders the weaker layer's prims first.
    assert_eq!(report["inputTriangles"], 6);
    assert_eq!(
        report["nodeNames"],
        json!(["Added", "Tinted", "Root", "Turned", "Holed", "Loaded", "Quad"])
    );
    assert_eq!(report["materials"], json!(["Paint", "Plain", "default"]));
    assert!(warned(&package, "Plain uses the specular workflow"));
    assert!(warned(&package, "Plain uses solid base color"));
    let model = &package.imported.model;
    // Ops apply right to left: the pivot is undone last, and the rotation
    // about X comes before the one about Z.
    let quarter = art::FRAC_PI_2;
    let pivot = Vec3::new(1., 2., 3.);
    let expected = Mat4::from_translation(pivot)
        * Mat4::from_rotation_z(quarter)
        * Mat4::from_rotation_x(quarter)
        * Mat4::from_rotation_y(quarter)
        * Mat4::from_translation(Vec3::new(0., 0., 7.))
        * Mat4::from_translation(-pivot);
    let turned = &model.rig.nodes[3];
    assert!(turned.matrix.is_none());
    assert!(turned.rest.matrix().abs_diff_eq(expected, 1e-5), "{:?}", turned.rest);
    let stream = fine(&package);
    let vertices = |piece: &Piece| {
        stream.indices[piece.first as usize..][..piece.count as usize]
            .iter()
            .map(|&i| stream.vertices[i as usize])
            .collect::<Vec<_>>()
    };
    let holed = model.pieces.iter().find(|p| p.node == Some(4)).unwrap();
    assert!(vertices(holed).iter().all(|v| v.pos[2] == 0.));
    // The binding on Root reaches the mesh two levels down.
    let plain = &holed.material;
    assert_eq!(&plain.color[..3], &[0.2, 0.4, 0.6]);
    assert!(plain.emissive_map.is_some());
    assert_eq!(plain.glow, [1.; 3]);
    // The inherited class supplies the display color of the unbound mesh.
    let tinted = model.pieces.iter().find(|p| p.node == Some(1)).unwrap();
    assert!(vertices(tinted).iter().all(|v| v.color == [0, 255, 0, 128]));
    let added = model.pieces.iter().find(|p| p.node == Some(0)).unwrap();
    assert!(vertices(added).iter().all(|v| v.color == [255; 4]));
    assert_eq!(
        convert("detail.zip", &bytes, &json!({"file":"detail.usda","allNodes":true}))
            .unwrap()
            .report["inputTriangles"],
        6
    );
}

#[test]
fn damaged_layers_never_panic() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let noise = [0u8, 1, 0x7f, 0x80, 0xff, b'(', b')', b'{', b'}', b'[', b']', b'"', b'<', b'@'];
    for (name, source) in [
        ("fuzz.usda", KIOSK.as_bytes().to_vec()),
        ("fuzz.usda", RIG.as_bytes().to_vec()),
        ("fuzz.usdc", binary(KIOSK)),
        ("fuzz.usdc", binary(RIG)),
    ] {
        for round in 0..700 {
            let mut damaged = source.clone();
            match round % 5 {
                0 => {
                    let at = next() as usize % damaged.len();
                    damaged[at] = next() as u8;
                }
                1 => {
                    for _ in 0..1 + next() % 6 {
                        let at = next() as usize % damaged.len();
                        damaged[at] ^= 1 << (next() % 8);
                    }
                }
                2 => damaged.truncate(next() as usize % damaged.len()),
                3 => {
                    let at = next() as usize % damaged.len();
                    damaged[at] = noise[next() as usize % noise.len()];
                }
                _ => {
                    let (a, b) = (next() as usize % damaged.len(), next() as usize % damaged.len());
                    let count = (next() as usize % 64).min(damaged.len() - a.max(b));
                    let piece = damaged[a..a + count].to_vec();
                    damaged[b..b + count].copy_from_slice(&piece);
                }
            }
            // The importer runs on its own thread, so a panic there arrives as
            // this error rather than failing the test. A release build aborts.
            if let Err(error) = convert(name, &damaged, &json!({"allNodes":true})) {
                assert!(!format!("{error:#}").contains("stopped unexpectedly"), "{name}: {error:#}");
            }
        }
    }
}

/// The composer expands a shared sublayer once for every path that reaches
/// it. A few small layers that share sublayers would expand without end, so
/// each layer stack is measured before the stage is composed.
#[test]
fn shared_sublayers_are_measured_before_composition() {
    let mesh = "def Mesh \"Tri\" {\n    int[] faceVertexCounts = [3]\n    int[] faceVertexIndices = [0, 1, 2]\n    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]\n    uniform token subdivisionScheme = \"none\"\n}\n";
    let layer = |subs: &[String], body: &str| {
        let list = subs.iter().map(|s| format!("@{s}@")).collect::<Vec<_>>().join(", ");
        format!("#usda 1.0\n(\n    subLayers = [{list}]\n)\n{body}")
    };
    let open = |members: &[(String, String)], root: &str| {
        let members = members.iter().map(|(n, t)| (n.as_str(), t.as_bytes())).collect::<Vec<_>>();
        convert("stack.zip", &archive(&members), &json!({"file":root}))
    };
    // Two layers per level, each sublayering both of the next: 2^30 paths.
    let mut ladder = vec![];
    for i in 0..31 {
        for side in ["a", "b"] {
            let subs = if i < 30 { vec![format!("a{}.usda", i + 1), format!("b{}.usda", i + 1)] } else { vec![] };
            ladder.push((format!("{side}{i}.usda"), layer(&subs, if i == 30 { mesh } else { "" })));
        }
    }
    let error = format!("{:#}", open(&ladder, "a0.usda").err().unwrap());
    assert!(error.contains("expand to more than 4096 layers"), "{error}");
    // Every layer sublayering every other one: cycles are cut, paths are not.
    let names = (0..12).map(|i| format!("l{i}.usda")).collect::<Vec<_>>();
    let mesh_of = names
        .iter()
        .map(|n| (n.clone(), layer(&names.iter().filter(|m| *m != n).cloned().collect::<Vec<_>>(), mesh)))
        .collect::<Vec<_>>();
    let error = format!("{:#}", open(&mesh_of, "l0.usda").err().unwrap());
    assert!(error.contains("expand to more than 4096 layers"), "{error}");
    // An ordinary diamond and a cycle back to the root still compose.
    let diamond = [
        ("top.usda".to_string(), layer(&["left.usda".into(), "right.usda".into()], "")),
        ("left.usda".to_string(), layer(&["base.usda".into(), "top.usda".into()], "")),
        ("right.usda".to_string(), layer(&["base.usda".into()], "")),
        ("base.usda".to_string(), layer(&[], mesh)),
    ];
    assert_eq!(open(&diamond, "top.usda").unwrap().report["inputTriangles"], 1);
}

#[test]
fn public_asset_import_converts_a_usdz_package() {
    let base = std::env::temp_dir().join(format!(
        "engine-usd-test-{}-{}",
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
    let paint = png([200, 100, 50, 255]);
    let package = archive(&[("kiosk.usdc", &binary(KIOSK)), ("maps/paint.png", &paint)]);
    fs::write(base.join("assets/kiosk.usdz"), &package).unwrap();
    fs::write(base.join("assets/rig.usda"), RIG).unwrap();
    let mut p = project::template("blank").unwrap();
    let r = assets::import(&base, &mut p, &json!({"id":"kiosk","path":"assets/kiosk.usdz",
        "author":"Test","license":"Test fixture","distribute":true,"settings":{"fitWidth":6}}))
    .unwrap();
    assert_eq!(r["asset"]["format"], "model");
    assert_eq!(r["report"]["file"], "kiosk.usdc");
    let size: [f32; 3] = serde_json::from_value(r["report"]["size"].clone()).unwrap();
    assert!(Vec3::from_array(size).abs_diff_eq(Vec3::new(6., 4., 2.), 1e-4));
    assert_eq!(r["asset"]["settings"]["sourceDigest"], world::digest(&package));
    let r = assets::import(&base, &mut p, &json!({"id":"rig","path":"assets/rig.usda",
        "author":"Test","license":"Test fixture","distribute":true}))
    .unwrap();
    assert_eq!(r["asset"]["format"], "model");
    assert_eq!(r["report"]["clips"].as_array().unwrap().len(), 1);
}

/// A face mesh with dense and sparse `BlendShape` targets, `normalOffsets`,
/// an in-between target (`inbetweens:half` at weight 0.5), and animated
/// `SkelAnimation.blendShapeWeights` (no skeleton required).
const FACE_BLENDS: &str = r#"#usda 1.0
(
    endTimeCode = 24
    metersPerUnit = 1
    startTimeCode = 0
    timeCodesPerSecond = 24
    upAxis = "Y"
)
def SkelRoot "HeadRoot" (
    prepend apiSchemas = ["SkelBindingAPI"]
)
{
    rel skel:animationSource = </HeadRoot/Talk>

    def Mesh "Face" (
        prepend apiSchemas = ["SkelBindingAPI"]
    )
    {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
        normal3f[] normals = [(0, 0, 1), (0, 0, 1), (0, 0, 1), (0, 0, 1)] (
            interpolation = "vertex"
        )
        uniform token subdivisionScheme = "none"
        uniform token[] skel:blendShapes = ["smile", "blink"]
        rel skel:blendShapeTargets = [</HeadRoot/Face/Smile>, </HeadRoot/Face/Blink>]

        def BlendShape "Smile"
        {
            uniform vector3f[] offsets = [(0, 0, 0), (0, 0.5, 0), (0, 1.0, 0), (0, 0, 0)]
            uniform vector3f[] normalOffsets = [(0, 0, 0), (0, 1, 0), (0, 1, 0), (0, 0, 0)]
            point3f[] inbetweens:half = [(0, 0, 0), (0, 0.1, 0.2), (0, 0.2, 0.2), (0, 0, 0)] (
                weight = 0.5
            )
        }

        def BlendShape "Blink"
        {
            uniform int[] pointIndices = [2, 3]
            uniform vector3f[] offsets = [(0, -0.4, 0), (0, -0.4, 0)]
        }
    }

    def SkelAnimation "Talk"
    {
        uniform token[] blendShapes = ["smile", "blink"]
        float[] blendShapeWeights.timeSamples = {
            0: [0, 0],
            24: [1, 0.5],
        }
    }
}
"#;

#[test]
fn blend_shapes_inbetweens_sparse_indices_and_animated_weights() {
    let options = json!({"mergeStatic": false});
    let package = convert("face.usda", FACE_BLENDS.as_bytes(), &options).unwrap();
    assert!(!warned(&package, "Blend shapes are omitted"));
    // Binary `.usdc` crate matches `.usda` identically.
    let bin = convert("face.usdc", &binary(FACE_BLENDS), &options).unwrap();
    same(&package, &bin);

    let model = &package.imported.model;
    let stream = fine(&package);
    let face_node = model.rig.node_index("Face").unwrap();
    let names: Vec<&str> = model.rig.morphs[&face_node]
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(names, ["smile:half", "smile", "blink"]);

    // Verify cooked delta positions on the vertex at (1, 1, 0) (point 2).
    let piece = model.pieces.iter().find(|p| p.node == Some(face_node)).unwrap();
    let span = piece.morph.as_ref().expect("cooked morph span");
    assert_eq!(span.scales.len(), 3);
    let mut pose = Pose::default();
    let eval_point2 = |seconds: f32, pose: &mut Pose| -> (Vec3, Vec<f32>) {
        model
            .rig
            .sample(&package.imported.stream.keys, Some(0), seconds, false, pose);
        let weights = pose.weights(Some(face_node)).to_vec();
        let v_idx = (0..span.vertices as usize)
            .find(|&i| {
                let p = Vec3::from_array(stream.vertices[span.vertex as usize + i].pos);
                p.abs_diff_eq(Vec3::new(1., 1., 0.), 1e-4)
            })
            .unwrap();
        let mut pos = Vec3::from_array(stream.vertices[span.vertex as usize + v_idx].pos);
        for (ti, &w) in weights.iter().enumerate() {
            let delta = stream.deltas[span.first as usize + ti * span.vertices as usize + v_idx];
            pos += delta.displacement(span.scales[ti]) * w;
        }
        (pos, weights)
    };

    // At t = 0: rest pose.
    let (p0, w0) = eval_point2(0.0, &mut pose);
    assert_eq!(w0, [0., 0., 0.]);
    assert!(p0.abs_diff_eq(Vec3::new(1., 1., 0.), 1e-3), "{p0:?}");

    // At t = 0.5 (exact inbetween threshold crossing smile=0.5, blink=0.25):
    // smile:half = 1.0 (+(0, 0.2, 0.2)), smile = 0.0, blink = 0.25 (+(0, -0.1, 0)).
    let (p_mid, w_mid) = eval_point2(0.5, &mut pose);
    assert!(
        (w_mid[0] - 1.0).abs() < 1e-4
            && w_mid[1].abs() < 1e-4
            && (w_mid[2] - 0.25).abs() < 1e-4,
        "mid weights {w_mid:?}"
    );
    assert!(p_mid.abs_diff_eq(Vec3::new(1., 1.1, 0.2), 1e-3), "{p_mid:?}");

    // At t = 0.75 (smile=0.75 => 0.5*half + 0.5*full, blink=0.375):
    let (p_3q, w_3q) = eval_point2(0.75, &mut pose);
    assert!(
        (w_3q[0] - 0.5).abs() < 1e-4
            && (w_3q[1] - 0.5).abs() < 1e-4
            && (w_3q[2] - 0.375).abs() < 1e-4,
        "3q weights {w_3q:?}"
    );
    assert!(
        p_3q.abs_diff_eq(Vec3::new(1., 1.0 + 0.1 + 0.5 - 0.15, 0.1), 1e-3),
        "{p_3q:?}"
    );

    // At t = 1.0 (smile=1.0 => full, blink=0.5 => -0.2):
    let (p1, w1) = eval_point2(1.0, &mut pose);
    assert!(
        w1[0].abs() < 1e-4 && (w1[1] - 1.0).abs() < 1e-4 && (w1[2] - 0.5).abs() < 1e-4,
        "end weights {w1:?}"
    );
    assert!(p1.abs_diff_eq(Vec3::new(1., 1.8, 0.0), 1e-3), "{p1:?}");

    // settings.morphs = false disables blend shapes cleanly with a warning.
    let off = convert(
        "face.usda",
        FACE_BLENDS.as_bytes(),
        &json!({"mergeStatic": false, "morphs": false}),
    )
    .unwrap();
    assert!(off.imported.model.rig.morphs.is_empty());
    assert!(warned(&off, "Morphs disabled by settings"));

    // Malformed BlendShape targets and weight counts are rejected cleanly.
    for (from, to, reason) in [
        (
            "uniform int[] pointIndices = [2, 3]",
            "uniform int[] pointIndices = [2, 99]",
            "pointIndex outside the mesh",
        ),
        (
            "uniform vector3f[] offsets = [(0, -0.4, 0), (0, -0.4, 0)]",
            "uniform vector3f[] offsets = [(0, -0.4, 0)]",
            "has 1 offsets, expected 2",
        ),
        (
            "weight = 0.5",
            "weight = 0",
            "has an invalid weight",
        ),
        (
            "24: [1, 0.5],",
            "24: [1, 0.5, 0.2],",
            "do not match its 2 blendShapes",
        ),
        (
            "24: [1, 0.5],",
            "24: [99, 0.5],",
            "out-of-range blendShapeWeight",
        ),
    ] {
        let bad = FACE_BLENDS.replace(from, to);
        let err = message("face.usda", bad.as_bytes());
        assert!(err.contains(reason), "{reason}: {err}");
    }
}

#[test]
fn usd_accepts_deep_prim_hierarchies_above_64() {
    // 96 nested Xform prims ending in a leaf triangle mesh (previously rejected at depth > 64).
    let mut text = String::from("#usda 1.0\n(\n    metersPerUnit = 1\n    upAxis = \"Y\"\n)\n");
    let depth = 96usize;
    for i in 0..depth {
        text.push_str(&format!("def Xform \"N{i}\" {{\n"));
    }
    text.push_str(
        "def Mesh \"Leaf\" {\n\
            int[] faceVertexCounts = [3]\n\
            int[] faceVertexIndices = [0, 1, 2]\n\
            point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]\n\
            uniform token subdivisionScheme = \"none\"\n\
        }\n",
    );
    for _ in 0..depth {
        text.push_str("}\n");
    }
    let pkg = convert("deep.usda", text.as_bytes(), &json!({})).unwrap();
    assert_eq!(pkg.report["inputTriangles"], 1);
}
