use super::*;
use glam::Vec2;

fn packet(w: u32, h: u32) -> Result<Vec<u8>> {
    let src = json!({
        "jsx":r#"function view(u){return <screen id="ok"><image id="pic" src="pic"/><text>Ready for takeoff 123</text></screen>}"#,
        "initial":{}, "css":"#pic{width:86px;height:52px}", "images":{"pic":"badge"}
    });
    package::compiler::build(
        &src,
        |_| unreachable!(),
        |_| {
            Ok(package::Image {
                size: [w, h],
                pixels: vec![155; (w * h * 4) as usize],
            })
        },
    )
}

#[test]
fn replacing_art_resizes_atlas_and_preserves_text_and_planar_uvs() {
    let small = packet(256, 128).unwrap();
    let big = packet(2048, 2048).unwrap();
    let mut surface = Surface::load(&small).unwrap();
    let mut atlas = draw::Atlas::from_package(&surface.package).unwrap();
    let viewport = Viewport {
        pixel_ratio: 3.,
        ..Default::default()
    };
    for (resize, side) in [(None, 256), (Some(&big), 2048), (Some(&small), 256)] {
        if let Some(bytes) = resize {
            surface.replace(bytes).unwrap();
        }
        surface
            .update(&json!({}), viewport.clone(), 0., None)
            .unwrap();
        atlas.prepare(&surface).unwrap();
        let edge = atlas.edge();
        if side == 256 {
            assert_eq!(edge, draw::EDGE);
        } else {
            assert!(edge > draw::EDGE && edge <= draw::MAX_EDGE);
        }
        let report = atlas.report();
        assert_eq!(report["atlas"], json!([edge, edge]));
        assert_eq!(report["dropCount"], 0);
        assert!(atlas.text > 0);
        assert!(
            atlas
                .patches
                .iter()
                .all(|p| p.origin[0] + p.size[0] <= edge && p.origin[1] + p.size[1] <= edge)
        );
        let width = side as f32 / edge as f32;
        assert!(
            atlas
                .quads
                .iter()
                .any(|q| q[7][2] == 1. && q[4][2] == width)
        );
        let batch = plane::Batch {
            clip: [0.; 16],
            logical: Vec2::new(640., 360.),
            clear: [0.; 4],
            scale: 1.,
            center: Vec2::ZERO,
            hidden: 0,
            culled: 0,
            items: vec![plane::Item {
                image: "pic",
                id: None,
                layer: 0,
                depth: 0.,
                source: Some([10, 40, 128, 88]),
                anchor: Vec2::ZERO,
                position: Vec2::ZERO,
                size: Vec2::new(128., 88.),
                angle: 0.,
                flip: [true, false],
                tint: [1.; 4],
                nearest: false,
            }],
        };
        atlas.composite_plane(&batch).unwrap();
        assert_eq!(
            atlas.quads[1][4],
            [139., 41., -128., 88.].map(|v| v / edge as f32)
        );
        atlas.patches.clear();
    }
}

#[test]
fn gutters_fragmentation_and_invalid_inputs_are_checked_before_drawing() {
    assert_eq!(
        draw::image_edge([[80, 256]; 8].into_iter(), draw::MAX_EDGE).unwrap(),
        draw::EDGE
    );
    assert!(draw::image_edge([[2048, 1]].into_iter(), draw::MAX_EDGE).unwrap() > draw::EDGE);
    assert!(draw::image_edge([[1024, 2048]; 3].into_iter(), draw::MAX_EDGE).unwrap() >= 3 * 1026);
    assert!(draw::image_edge([[2048, 2048]; 4].into_iter(), draw::MAX_EDGE).is_err());
    assert!(packet(4094, 1).is_ok());
    assert!(packet(4097, 1).is_err());
    assert!(packet(0, 1).is_err());
    assert!(
        matches!(package::Package::open(&vec![0;package::NATIVE_MAX_PACKAGE_BYTES+1]),Err(e) if e.contains("512 MiB"))
    );
}

#[test]
fn a_desktop_game_can_carry_more_images_than_a_browser_game() {
    let names = (0..36).map(|i| format!("p{i}")).collect::<Vec<_>>();
    let source = json!({"jsx":"function view(){return <screen/>}","css":"",
        "images":names.iter().map(|n| (n.clone(), json!(n))).collect::<serde_json::Map<_, _>>()});
    let build = |native| {
        package::compiler::build_for(&source, native, |_| unreachable!(), |_| {
            Ok(package::Image { size: [1024, 1024], pixels: vec![255; 4 << 20] })
        })
    };
    let error = build(false).unwrap_err();
    assert!(error.contains("128 MiB") && error.contains("game.budgets.target"), "{error}");
    let opened = package::Package::open(&build(true).unwrap()).unwrap();
    assert_eq!(opened.images.len(), 36);
    assert!(draw::image_edge([[2048, 2048]; 9].into_iter(), draw::NATIVE_MAX_EDGE).is_ok());
    assert!(draw::image_edge([[4096, 4096]; 4].into_iter(), draw::NATIVE_MAX_EDGE).is_ok());
    assert!(draw::image_edge([[2048, 2048]; 9].into_iter(), draw::MAX_EDGE).is_err());
}

#[test]
fn a_full_atlas_names_the_glyph_and_the_space_left() {
    let source = |size: u32| {
        json!({
            "jsx":r#"function view(u){return <screen id="ok"><image id="pic" src="pic"/><text id="big">ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz</text></screen>}"#,
            "initial":{}, "css":format!("#pic{{width:86px;height:52px}}#big{{font-size:{size}px}}"), "images":{"pic":"wide"}
        })
    };
    // Leaves 546 rows, and next to nothing beside the image.
    let image = |_: &str| {
        let size = [2040, 1500];
        Ok(package::Image { size, pixels: vec![155; (size[0] * size[1] * 4) as usize] })
    };
    let draw = |size: u32| {
        let packed = package::compiler::build(&source(size), |_| unreachable!(), image).unwrap();
        let mut surface = Surface::load(&packed).unwrap();
        let mut atlas = draw::Atlas::default();
        let viewport = Viewport { pixel_ratio: 3., ..Default::default() };
        surface.update(&json!({}), viewport, 0., None).unwrap();
        atlas.prepare(&surface).unwrap();
        atlas.report()
    };
    let small = draw(16);
    assert_eq!(small["dropCount"], 0);
    assert!(small.get("unfit").is_none(), "{small}");
    let full = draw(100);
    assert_eq!(full["atlas"], json!([2048, 2048]));
    assert!(full["dropCount"].as_u64().unwrap() > 0);
    let size = |key: &str| [0, 1].map(|i| full["unfit"][key][i].as_u64().unwrap());
    let ([w, h], [free_w, free_h]) = (size("glyph"), size("free"));
    // The capitals come first and fit. Of the letters left the "m" is the
    // largest: at 300 px about 220 texels wide and as high as an "x".
    assert_eq!(full["glyphs"], 28, "{full}");
    assert!(w > 200 && w < 302 && h > 120 && h < 200, "{full}");
    assert!(w > free_w || h > free_h, "{full}");
    assert!(free_w > 0 && free_w <= 2048 && free_h <= 546, "{full}");
}
