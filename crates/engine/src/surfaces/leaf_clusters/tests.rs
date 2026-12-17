use super::texture::{INITIAL_LIMIT, blade, prepare, raster};
use super::*;
use serde_json::json;
fn encode(tile: material::Tile) -> Result<Vec<u8>> {
    texture::encode(tile, &[])
}

fn quad_cloud(n: usize, scale: f32, kind: u8) -> Mesh {
    let mut mesh = Mesh::default();
    for j in 0..n {
        let start = mesh.verts.len() as u32;
        for [x, y] in [[0u16, 0], [1, 0], [0, 1], [1, 1]] {
            mesh.verts.push(Vertex {
                pos: [x as f32 * scale, y as f32 * scale, j as f32],
                normal: [0, 0, 127, 0],
                color: [255; 4],
                finish: [32, 0, kind, 0],
                uv: [x * 65000, 8000 + y * 49000],
                ..Default::default()
            });
        }
        mesh.indices.extend([0, 1, 2, 2, 1, 3].map(|i| start + i));
    }
    mesh
}
fn surface() -> material::Tile {
    let n = 512;
    let mut color = vec![0; n * n * 4];
    let mut response = color.clone();
    for j in 0..n {
        for i in 0..n {
            let x = (i as f32 + 0.5) / n as f32 - 0.5;
            let y = (j as f32 + 0.5) / n as f32 - 0.5;
            let visible = x * x / (0.27 * 0.27) + y * y / (0.36 * 0.36) < 1.;
            let start = 4 * (j * n + i);
            color[start..start + 4].copy_from_slice(&[70, 124, 12, if visible { 255 } else { 0 }]);
            response[start..start + 4].copy_from_slice(&[128, 128, 177, 0]);
        }
    }
    material::Tile {
        slot: 19,
        edge: n as u32,
        flags: material::ALPHA | material::LEAVES,
        color,
        response,
    }
}
#[test]
fn groups_only_repeated_enlarged_quads() {
    let mut low = quad_cloud(20, 3., 43);
    let high = quad_cloud(160, 1., 43);
    assert!(enlarged(&low, &high, 43));
    assert!(!enlarged(&low, &high, 55));
    assert!(!enlarged(&high, &high, 43));
    assert!(!enlarged(&low, &quad_cloud(160, 2., 43), 43));
    low.verts[0].uv[0] = 17768;
    assert!(!enlarged(&low, &high, 43));
    low.verts[0].uv[0] = 0;
    low.indices[1] = low.indices[2];
    assert!(!enlarged(&low, &high, 43));
}
#[test]
fn selective_immutable_markers() {
    let mut a = quad_cloud(1, 1., 46);
    a.join(&quad_cloud(1, 1., 54));
    let before = a.verts.clone();
    stamp(&mut a.verts, 54, 29);
    for (i, (v, b)) in a.verts.iter().zip(&before).enumerate() {
        assert_eq!(v.pos, b.pos);
        assert_eq!(v.color, b.color);
        assert_eq!(v.finish[2], b.finish[2]);
        assert_eq!(v.normal[3], if i < 4 { 0 } else { -29 });
        assert_eq!(v.uv, b.uv);
        assert_eq!(v.finish, b.finish);
    }
}
#[test]
fn explicit_metadata_and_shared_limits() {
    assert_eq!(enabled(&json!({"leaves":true})).unwrap(), Some(false));
    assert_eq!(
        enabled(&json!({"leaves":true,"leafClusters":false})).unwrap(),
        None
    );
    assert_eq!(
        enabled(&json!({"leaves":true,"leafClusters":true})).unwrap(),
        Some(true)
    );
    assert!(enabled(&json!({"leafClusters":true})).is_err());
    assert!(enabled(&json!({"leaves":true,"leafClusters":"automatic"})).is_err());
    let layers = (0..128)
        .map(|slot| {
            (
                Layer {
                    slot,
                    ..Default::default()
                },
                vec![],
            )
        })
        .collect::<Vec<_>>();
    let registry = BTreeMap::new();
    assert_eq!(free_slot(&registry, &layers), None);
    assert_eq!(free_slot(&registry, &layers[..29]), Some(29));
    assert_eq!(free_slot(&registry, &layers[..10]), None);
}
#[test]
fn refuses_ambiguous_art_and_keeps_all_opacity_bytes() {
    let source = surface();
    let alpha = source
        .color
        .chunks_exact(4)
        .map(|p| p[3])
        .collect::<Vec<_>>();
    assert!(blade(&alpha, 512));
    assert!(!blade(&vec![255; 512 * 512], 512));
    let mut split = alpha;
    for row in split.chunks_exact_mut(512) {
        row[250..262].fill(0)
    }
    assert!(!blade(&split, 512));
    let map = raster(&source, 29);
    assert!(
        map.color
            .iter()
            .skip(3)
            .step_by(4)
            .eq(source.color.iter().skip(3).step_by(4))
    );
    assert_ne!(source.color, map.color);
    assert_ne!(source.response, map.response);
    let bytes = encode(map).unwrap();
    let packets = material::parse(&bytes).unwrap();
    assert_eq!(packets.len(), 3);
    assert_eq!(material::detail::stack(&packets).unwrap(), None);
    for packet in packets {
        assert_eq!(packet.slot, 29);
        assert_eq!(material::initial_edge(29, packet.flags), 64);
        assert!(packet.decode().is_ok());
        if packet.edge == 64 {
            assert!(packet.bytes.len() <= INITIAL_LIMIT)
        }
    }
}
fn asset(format: &str, settings: Value) -> Asset {
    serde_json::from_value(json!({
       "format":format,"digest":"1".repeat(64),"author":"Cooker tests","license":"Synthetic",
       "source":"assets/fixture","distribute":true,"settings":settings
    }))
    .unwrap()
}
#[test]
fn distribution_denial_precedes_input_and_alias_creation() {
    for who in ["model", "source"] {
        let mut p = world::fixtures::example();
        p.assets = BTreeMap::from([
            (
                "model".into(),
                asset(
                    "prototype",
                    json!({"role":"tree","parts":[{"slot":19,"leaves":true,"leafClusters":true}]}),
                ),
            ),
            ("source".into(), asset("surface", json!({"slot":19}))),
            ("spare".into(), asset("surface", json!({"slot":28}))),
        ]);
        p.assets.get_mut(who).unwrap().distribute = false;
        let mut meshes = BTreeMap::from([
            ("model".into(), quad_cloud(160, 1., 51)),
            ("model~base".into(), quad_cloud(20, 3., 51)),
        ]);
        let mut layers = Vec::new();
        let result = apply(Path::new(""), &p, &mut meshes, &mut layers);
        assert!(result.unwrap_err().to_string().contains("distributable"));
        p.assets.get_mut("model").unwrap().settings["parts"][0]
            .as_object_mut()
            .unwrap()
            .remove("leafClusters");
        apply(Path::new(""), &p, &mut meshes, &mut layers).unwrap();
        assert!(layers.is_empty());
        assert!(meshes["model~base"].verts.iter().all(|v| v.normal[3] == 0));
    }
}

#[test]
fn derived_material_remaps_without_changing_identity() {
    let src = encode(surface()).unwrap();
    let (a, stack) = prepare(&src, 19, "maple", 29).unwrap().unwrap();
    let (b, other) = prepare(&src, 19, "maple", 31).unwrap().unwrap();
    assert_eq!(a.id, "maple/leaf-clusters");
    assert_eq!(a.digest, b.digest);
    assert_ne!(stack, other);
    assert!(a.digest.is_some());
    for (original, baked) in material::parse(&src)
        .unwrap()
        .iter()
        .zip(material::parse(&stack).unwrap())
    {
        assert_eq!(original.edge, baked.edge);
        let left = original.decode().unwrap();
        let right = baked.decode().unwrap();
        assert!(
            left.color
                .iter()
                .skip(3)
                .step_by(4)
                .eq(right.color.iter().skip(3).step_by(4))
        );
    }
}

#[test]
fn preserves_authored_masks_at_every_streaming_tier() -> Result<()> {
    let mut standard = surface();
    standard.flags |= material::CUTOUT;
    let hi = encode(standard)?;
    let mut alternate = surface();
    alternate.flags |= material::CUTOUT;
    for y in 170..195 {
        for x in 200..255 {
            alternate.color[(y * 512 + x) * 4 + 3] = 0;
        }
    }
    let lo = encode(alternate)?;
    let original = material::parse(&hi).unwrap();
    let alternate = material::parse(&lo).unwrap();
    let legacy = [alternate[0].bytes, alternate[1].bytes, original[2].bytes].concat();
    let (layer, data) = prepare(&legacy, 19, "legacy", 29)?.unwrap();
    assert_eq!(
        layer.flags,
        material::ALPHA | material::LEAVES | material::CUTOUT | material::MODEL
    );
    let actual = material::parse(&data).unwrap();
    for j in 0..2 {
        assert_ne!(original[j].extra, alternate[j].extra);
        assert_eq!(actual[j].extra, alternate[j].extra);
    }
    assert_eq!(actual[2].extra, original[2].extra);
    Ok(())
}

/// Packaging and licensing run without a real browser binary. The
/// integration test injects only the required frontend fixture names.
#[test]
fn standalone_preserves_credits_bindings_and_grants() -> Result<()> {
    use crate::{assets, pack, project};
    use art::scene::{Geometry, Manifest};
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let path = std::env::temp_dir().join(format!(
        "foliage-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&path)?;
    let temp = Scratch(path);
    let root = temp.0.canonicalize()?;
    let out = root.join("app");
    let mut p = project::template("blank")?;
    p.ui = Value::Null;
    let mut leaf = surface();
    leaf.slot = 24;
    let mut model = Geometry::default();
    model.add(&quad_cloud(20, 3., 56), 0, 0, 0, 0);
    model.add(&quad_cloud(160, 1., 56), 1, 0, 0, 0);
    let (page, geo) = model.encode(0, "model", 0);
    for (id, format, settings, data) in [
        (
            "maple",
            "surface",
            json!({"slot":24,"flags":leaf.flags}),
            encode(leaf)?,
        ),
        (
            "tree",
            "prototype",
            json!({"role":"tree","parts":[{"slot":24,"leaves":true,"leafClusters":true}],"page":page}),
            geo,
        ),
    ] {
        let mut a = asset(format, settings);
        a.digest = world::digest(&data);
        a.bytes = data.len();
        a.source = assets::source_name(&a.digest, format);
        project::atomic(root.join(&a.source), data)?;
        p.assets.insert(id.to_owned(), a);
    }
    let files = || {
        [
            "arcade.html",
            "arcade.mjs",
            "arcade.css",
            "runtime.mjs",
            "player.js",
            "player_bg.wasm",
            pack::NOTICES,
        ]
        .into_iter()
        .map(|n| {
            let data = match n {
                "arcade.html" => include_str!("../../../../../web/arcade.html"),
                _ => n,
            };
            (n.to_owned(), data.as_bytes().to_vec())
        })
        .collect()
    };
    for id in ["maple", "tree"] {
        p.assets.get_mut(id).unwrap().distribute = false;
        let error = pack::export_with(&p, &root, &out, files())
            .unwrap_err()
            .to_string();
        assert!(error.contains("lacks permission"), "{error}");
        assert!(!out.exists());
        p.assets.get_mut(id).unwrap().distribute = true;
    }
    let report = pack::export_with(&p, &root, &out, files())?;
    let app = out.join(format!("app-{}", report["build"].as_str().unwrap()));
    let scene: Manifest = project::json_file(app.join("scenery.json"))?;
    let src = &p.assets["maple"];
    assert_eq!(scene.materials.len(), 2);
    assert_eq!(scene.materials[0].id, "maple");
    assert_eq!(scene.materials[0].digest.as_ref(), Some(&src.digest));
    let variant = &scene.materials[1];
    assert_eq!(variant.id, "maple/leaf-clusters");
    assert_eq!(variant.slot, 25);
    assert!(variant.digest.is_some() && variant.digest != scene.materials[0].digest);
    let inspect = |id, variants| {
        assets::inspect(
            &root, &p, "pinned", "asset.inspect",
            &json!({"id":id,"variants":variants}),
        )
    };
    let basic = inspect("maple", false)?;
    assert!(basic.get("variants").is_none() && basic.get("sha256").is_none());
    assert_eq!(inspect("tree", true)?["variants"], json!([]));
    let proof = inspect("maple", true)?;
    assert_eq!(proof["sha256"], pack::sha(&assets::bytes(&root, src)?));
    let recipe = &proof["variants"][0];
    assert_eq!(recipe["sourceDigest"], src.digest);
    assert_eq!(recipe["id"], variant.id);
    assert_eq!(recipe["sourceSlot"], 24);
    assert_eq!(recipe["digest"], variant.digest.as_ref().unwrap().as_str());
    let tiers = recipe["tiers"].as_array().unwrap();
    assert_eq!(tiers.len(), 3);
    for tier in tiers {
        let edge = tier["edge"].as_u64().unwrap() as u32;
        let file = if edge == 64 {
            "coarse.mat".to_string()
        } else {
            format!("25-{edge}.mat")
        };
        let raw = fs::read(app.join("materials").join(file))?;
        let tiles = material::parse(&raw).map_err(anyhow::Error::msg)?;
        let tile = tiles.iter().find(|t| t.slot == 25 && t.edge == edge).unwrap();
        let mut neutral = tile.bytes.to_vec();
        neutral[4..8].fill(0);
        assert_eq!(tier["bytes"], neutral.len());
        assert_eq!(tier["sha256"], pack::sha(&neutral));
    }
    let base = fs::read(app.join("materials/coarse.mat"))?;
    material::check_initial(&scene.materials, &base).map_err(anyhow::Error::msg)?;
    for edge in [256, 512] {
        let left = fs::read(app.join(format!("materials/24-{edge}.mat")))?;
        let right = fs::read(app.join(format!("materials/25-{edge}.mat")))?;
        let a = material::parse(&left).unwrap();
        let b = material::parse(&right).unwrap();
        assert_eq!(a[0].extra, b[0].extra);
        assert_ne!(a[0].base, b[0].base);
    }
    let mut parent = 0;
    let mut fine = 0;
    for page in &scene.pages {
        let geometry = Geometry::decode(
            page,
            &fs::read(app.join(format!("scenery/{}.mesh", page.name)))?,
        )
        .map_err(anyhow::Error::msg)?;
        for v in &geometry.mesh.verts {
            if v.finish[2] != 56 {
                continue;
            }
            if page.name == "foundation" {
                parent += usize::from(v.normal[3] == -25)
            } else {
                assert_eq!(v.normal[3], 0);
                fine += 1
            }
        }
    }
    assert_eq!((parent, fine), (80, 640));
    let credit = fs::read_to_string(app.join("credits.txt"))?;
    let runtime: Value = project::json_file(app.join("world.json"))?;
    for id in ["tree", "maple"] {
        assert!(
            credit.contains(id) && credit.contains("Cooker tests") && credit.contains("Synthetic")
        );
        assert_eq!(runtime["assets"][id]["digest"], p.assets[id].digest);
        assert!(!app.join(&p.assets[id].source).exists());
    }
    // The alias cannot be generated after either source changes on disk.
    project::atomic(root.join(&src.source), b"wrong")?;
    let error = pack::export_with(&p, &root, &root.join("changed"), files()).unwrap_err();
    assert!(
        error.to_string().contains("source digest mismatch"),
        "{error}"
    );
    Ok(())
}
