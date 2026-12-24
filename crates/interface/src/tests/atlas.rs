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
    for (resize, side, size) in [(None, 256, [512, 256]), (Some(&big), 2048, [2176, 2176]), (Some(&small), 256, [512, 256])] {
        if let Some(bytes) = resize {
            surface.replace(bytes).unwrap();
        }
        surface
            .update(&json!({}), viewport.clone(), 0., None)
            .unwrap();
        atlas.prepare(&surface).unwrap();
        assert_eq!(atlas.size(), size);
        let report = atlas.report();
        assert_eq!(report["atlas"], json!(size));
        assert_eq!(report["glyphPages"], 1);
        assert_eq!(report["dropCount"], 0);
        assert!(atlas.text > 0);
        assert!(
            atlas
                .patches
                .iter()
                .all(|p| (0..2).all(|i| p.origin[i] + p.size[i] <= if p.page.is_some() { draw::PAGE } else { size[i] }))
        );
        let width = side as f32 / size[0] as f32;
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
            [139. / size[0] as f32, 41. / size[1] as f32, -128. / size[0] as f32, 88. / size[1] as f32]
        );
        atlas.patches.clear();
    }
}

#[test]
fn gutters_fragmentation_and_invalid_inputs_are_checked_before_drawing() {
    let size = |images: &[[u32; 2]]| draw::image_size(images.iter().copied(), draw::MAX_EDGE).unwrap();
    assert_eq!(size(&[]), [1, 1]);
    assert_eq!(size(&[[14, 14]]), [16, 16]);
    assert_eq!(size(&[[16, 14]]), [32, 16]);
    assert_eq!(size(&[[80, 256]; 8]), [1024, 512]);
    assert_eq!(size(&[[2046, 2046]]), [draw::EDGE; 2]);
    assert_eq!(size(&[[2048, 1]]), [2176, 128]);
    assert_eq!(size(&[[1024, 2048]; 3]), [3200, 2176]);
    assert!(draw::image_size([[2048, 2048]; 4].into_iter(), draw::MAX_EDGE).is_err());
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
    assert!(draw::image_size([[2048, 2048]; 9].into_iter(), draw::NATIVE_MAX_EDGE).is_ok());
    assert!(draw::image_size([[4096, 4096]; 4].into_iter(), draw::NATIVE_MAX_EDGE).is_ok());
    assert!(draw::image_size([[2048, 2048]; 9].into_iter(), draw::MAX_EDGE).is_err());
}

/// An interface with one text, whose size is `size`.
fn letters(size: &str) -> Surface {
    let jsx = r#"function view(u){return <screen id="s"><text id="t">{u.game.text}</text></screen>}"#;
    let css = format!("#t{{font-size:{size}px}}");
    let source = json!({"jsx":jsx,"css":css,"initial":{}});
    Surface::load(&package::compiler::build(&source, |_| unreachable!(), |_| unreachable!()).unwrap()).unwrap()
}
/// Show `text`, and leave what a renderer would upload. Returns how much that is.
fn show(s: &mut Surface, atlas: &mut draw::Atlas, text: &str, ratio: f32) -> usize {
    let viewport = Viewport { size: [4000., 4000.], pixel_ratio: ratio, ..Default::default() };
    s.update(&json!({"text":text}), viewport, 0., None).unwrap();
    atlas.patches.clear();
    atlas.prepare(s).unwrap();
    atlas.patches.len()
}
/// What the graphics card holds after these uploads.
#[derive(Default)]
struct Card(Vec<Vec<u8>>);
impl Card {
    fn upload(&mut self, atlas: &mut draw::Atlas) {
        self.0.resize(atlas.pages(), vec![0; (draw::PAGE * draw::PAGE) as usize]);
        for patch in atlas.patches.drain(..) {
            let [w, h] = patch.size.map(|n| n as usize);
            assert_eq!(patch.pixels.len(), w * h);
            for row in 0..h {
                let at = (patch.origin[1] as usize + row) * draw::PAGE as usize + patch.origin[0] as usize;
                self.0[patch.page.unwrap()][at..at + w].copy_from_slice(&patch.pixels[row * w..(row + 1) * w]);
            }
        }
    }
    /// The coverage under each letter on the screen.
    fn read(&self, atlas: &draw::Atlas) -> Vec<Vec<u8>> {
        let page = |q: &draw::Quad| &self.0[-q[7][3] as usize];
        let letters = atlas.quads.iter().filter(|q| q[7][2] > 3.5);
        letters
            .map(|q| {
                let [x, y, w, h] = q[4].map(|v| (v * draw::PAGE as f32) as usize);
                let row = |row| (y + row) * draw::PAGE as usize + x;
                (0..h).flat_map(|r| page(q)[row(r)..row(r) + w].to_vec()).collect()
            })
            .collect()
    }
}
const ABC: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

#[test]
fn letters_look_the_same_wherever_and_whenever_they_are_cached() {
    // One size after another. Together they need several times the pages that stay.
    let mut s = letters("160");
    let (mut atlas, mut card) = (draw::Atlas::default(), Card::default());
    let ratios = (0..40).map(|i| 0.5 + (i * 27 % 40) as f32 * 0.08);
    for (i, ratio) in ratios.chain((0..40).map(|i| 0.5 + i as f32 * 0.08)).enumerate() {
        show(&mut s, &mut atlas, ABC, ratio);
        card.upload(&mut atlas);
        assert_eq!((atlas.dropped, atlas.text), (0, ABC.len()));
        let (mut fresh, mut other) = (draw::Atlas::default(), Card::default());
        fresh.prepare(&s).unwrap();
        other.upload(&mut fresh);
        assert!(card.read(&atlas) == other.read(&fresh), "draw {i} at {ratio}");
        assert_eq!(atlas.generation, 1, "nothing starts over");
    }
    assert!(atlas.pages() > 4 && atlas.pages() <= draw::MAX_PAGES, "{}", atlas.pages());
    assert!(atlas.report()["glyphs"].as_u64().unwrap() < 40 * ABC.len() as u64);
}
#[test]
fn a_frame_that_repeats_uploads_nothing() {
    let mut s = letters("16");
    let mut atlas = draw::Atlas::default();
    // Side by side on a shelf, they travel together.
    let first = show(&mut s, &mut atlas, ABC, 2.);
    assert!(first < 12, "{first}");
    assert!(show(&mut s, &mut atlas, &ABC[1..], 2.) == 0);
    assert_eq!(show(&mut s, &mut atlas, "Ä", 2.), 1);
}
#[test]
fn pages_shrink_when_nobody_needs_them() {
    let mut s = letters("300");
    let mut atlas = draw::Atlas::default();
    show(&mut s, &mut atlas, ABC, 3.);
    let peak = atlas.pages();
    assert!(peak > 4 && peak <= draw::MAX_PAGES, "{peak}");
    assert_eq!(atlas.dropped, 0);
    // One page goes every 240 draws, even if a letter still used is on it.
    for i in 0..240 * (peak - 3) {
        show(&mut s, &mut atlas, if i % 2 == 0 { "a" } else { "b" }, 1.);
    }
    assert_eq!(atlas.pages(), 4);
}
#[test]
fn a_frame_with_too_much_text_names_the_glyph_and_the_space_left() {
    let mut s = letters("500");
    let mut atlas = draw::Atlas::default();
    show(&mut s, &mut atlas, "abc", 3.);
    assert!(atlas.report().get("unfit").is_none());
    let many = ('\u{410}'..='\u{44f}').chain('\u{391}'..='\u{3a1}').chain('À'..='Ö').chain('à'..='ö');
    let many = many.chain(ABC.chars()).collect::<String>();
    show(&mut s, &mut atlas, &many, 3.);
    let full = atlas.report();
    assert_eq!(full["glyphPages"], draw::MAX_PAGES);
    assert!(full["dropCount"].as_u64().unwrap() > 0, "{full}");
    let size = |key: &str| [0, 1].map(|i| full["unfit"][key][i].as_u64().unwrap());
    let ([w, h], [free_w, free_h]) = (size("glyph"), size("free"));
    assert!(w > 200 && w < 1600 && h > 200 && h < 1600, "{full}");
    assert!(w > free_w || h > free_h || atlas.generation > 2, "{full}");
    // It does not start over in every frame from then on.
    let generation = atlas.generation;
    for i in 0..5 {
        show(&mut s, &mut atlas, &format!("{many}{i}"), 3.);
        assert!(atlas.dropped > 0);
    }
    assert_eq!(atlas.generation, generation);
}
#[test]
fn views_of_one_frame_keep_each_others_letters() {
    let mut s = letters("300");
    let mut atlas = draw::Atlas::default();
    let mut card = Card::default();
    show(&mut s, &mut atlas, ABC, 3.);
    card.upload(&mut atlas);
    let (before, seen) = (atlas.quads.clone(), card.read(&atlas));
    // A second part of the same frame, larger than what is left.
    let viewport = Viewport { size: [4000., 4000.], pixel_ratio: 3.2, ..Default::default() };
    s.update(&json!({"text":ABC}), viewport, 0., None).unwrap();
    atlas.prepare_filtered(&s, DrawFilter::ScreenOnly).unwrap();
    card.upload(&mut atlas);
    atlas.quads = before;
    assert!(card.read(&atlas) == seen);
}
#[test]
fn lines_that_are_scrolled_away_take_no_glyphs() {
    let jsx = r#"function view(u){return <screen id="s"><box id="box"><text id="t">{u.game.text}</text></box></screen>}"#;
    let source = json!({"jsx":jsx,"css":"#box{height:100px;width:300px;overflow:auto}#t{font-size:16px;line-height:20px;white-space:pre-wrap}","initial":{}});
    let mut s = Surface::load(&package::compiler::build(&source, |_| unreachable!(), |_| unreachable!()).unwrap()).unwrap();
    let mut atlas = draw::Atlas::default();
    let text = (0..200).map(|_| "line").collect::<Vec<_>>().join("\n");
    show(&mut s, &mut atlas, &text, 1.);
    assert!(atlas.text >= 5 * 4 && atlas.text <= 10 * 4, "{}", atlas.text);
}
