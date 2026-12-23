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
    assert!(packet(2049, 1).is_err());
    assert!(packet(0, 1).is_err());
    assert!(
        matches!(package::Package::open(&vec![0;256*1024*1024+1]),Err(e) if e.contains("256 MiB"))
    );
}

#[test]
fn a_desktop_game_can_carry_more_images_than_a_browser_game() {
    let names = (0..12).map(|i| format!("p{i}")).collect::<Vec<_>>();
    let source = json!({"jsx":"function view(){return <screen/>}","css":"",
        "images":names.iter().map(|n| (n.clone(), json!(n))).collect::<serde_json::Map<_, _>>()});
    let build = |native| {
        package::compiler::build_for(&source, native, |_| unreachable!(), |_| {
            Ok(package::Image { size: [1024, 1024], pixels: vec![255; 4 << 20] })
        })
    };
    let error = build(false).unwrap_err();
    assert!(error.contains("32 MiB") && error.contains("game.budgets.target"), "{error}");
    let opened = package::Package::open(&build(true).unwrap()).unwrap();
    assert_eq!(opened.images.len(), 12);
    assert!(draw::image_edge([[2048, 2048]; 9].into_iter(), draw::NATIVE_MAX_EDGE).is_ok());
    assert!(draw::image_edge([[2048, 2048]; 9].into_iter(), draw::MAX_EDGE).is_err());
}
