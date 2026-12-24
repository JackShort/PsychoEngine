use super::*;

fn show(css: &str, body: &str, ratio: f32) -> Result<(Surface, draw::Atlas)> {
    let jsx = format!("function view(u){{return <screen id=\"root\">{body}</screen>}}");
    let packet = package::compiler::build(
        &json!({"jsx":jsx,"initial":{},"css":css}),
        |_| unreachable!(),
        |_| unreachable!(),
    )?;
    let mut surface = Surface::load(&packet)?;
    let viewport = Viewport {
        pixel_ratio: ratio,
        ..Default::default()
    };
    surface.update(&json!({}), viewport, 0., None)?;
    let mut atlas = draw::Atlas::from_package(&surface.package)?;
    atlas.prepare(&surface)?;
    Ok((surface, atlas))
}
fn gradient(value: &str) -> Result<[f32; 4]> {
    let (surface, atlas) = show(
        &format!("#root{{background:linear-gradient({value})}}"),
        "",
        1.,
    )?;
    let paint = surface.tree.get("root").unwrap().paint.gradient.unwrap();
    // Read the positions the way the shader does.
    let shape = atlas.quads[0][7];
    assert_eq!(shape[3], paint.degrees + 1.);
    let from = (shape[2] / 4096.).floor();
    let drawn = [from, shape[2] - from * 4096.].map(|v| v / 4095.);
    for (drawn, set) in drawn.iter().zip(paint.stops) {
        assert!((drawn - set).abs() < 0.00013, "{drawn} for {set}");
    }
    Ok([paint.degrees, paint.end[3], paint.stops[0], paint.stops[1]])
}
#[test]
fn gradient_colors_take_positions() {
    assert_eq!(gradient("#000, #0000").unwrap(), [180., 0., 0., 1.]);
    assert_eq!(
        gradient("to right, #000 30%, #0000").unwrap(),
        [90., 0., 0.3, 1.]
    );
    assert_eq!(
        gradient("to top, #000, #fff 62.5%").unwrap(),
        [0., 1., 0., 0.625]
    );
    assert_eq!(
        gradient("45deg, #000 100%, #fff 100%").unwrap(),
        [45., 1., 1., 1.]
    );
    // A color never sits before the one ahead of it.
    assert_eq!(
        gradient("#000 60%, #fff 20%").unwrap(),
        [180., 1., 0.6, 0.6]
    );
    for (value, reason) in [
        ("#000 -5%, #fff", "from 0% to 100%, got -5%"),
        ("#000, #fff 101%", "from 0% to 100%, got 101%"),
        ("#000 20px, #fff", "from 0% to 100%, got 20px"),
        ("#000, #888 50%, #fff, #000", "with two colors"),
    ] {
        let error = gradient(value).unwrap_err();
        assert!(error.contains(reason), "{value}: {error}");
    }
}
fn shadowed(shadow: &str, ratio: f32) -> (usize, draw::Atlas) {
    let css = format!("text{{font-size:20px;color:#fff;{shadow}}}");
    let (_, atlas) = show(&css, "<text>Hive</text>", ratio).unwrap();
    assert_eq!(atlas.dropped, 0);
    (atlas.quads.len(), atlas)
}
#[test]
fn text_shadows_blur_beneath_every_letter() {
    let (plain, base) = shadowed("", 2.);
    let (count, sharp) = shadowed("text-shadow:1px 2px #f00", 2.);
    let (soft_count, soft) = shadowed("text-shadow:1px 2px 6px #f00", 2.);
    assert_eq!((plain, count, soft_count), (4, 8, 8));
    for atlas in [&sharp, &soft] {
        // First the four shadows, then the letters exactly as without them.
        assert!(atlas.quads[..4].iter().all(|q| q[5] == [1., 0., 0., 1.]));
        for (a, b) in atlas.quads[4..].iter().zip(&base.quads) {
            assert_eq!((a[0], a[5], a[7]), (b[0], b[5], b[7]));
        }
    }
    // A sharp shadow uses the letter's own texels. A soft one has its own.
    assert_eq!(sharp.report()["glyphs"], 4);
    assert_eq!(soft.report()["glyphs"], 8);
    for (shadow, letter) in soft.quads[..4].iter().zip(&soft.quads[4..]) {
        // The same middle, moved by the offset, and wider on every side.
        for axis in 0..2 {
            let middle = |q: &draw::Quad| q[0][axis] + q[0][axis + 2] * 0.5;
            let moved = middle(shadow) - middle(letter);
            assert!((moved - [1., 2.][axis]).abs() < 0.75, "{moved}");
            let grown = shadow[0][axis + 2] - letter[0][axis + 2];
            assert!((15. ..24.).contains(&grown), "{grown}");
        }
        assert_eq!(shadow[7][2], 4., "filtered");
    }
}
#[test]
fn blur_keeps_coverage_and_a_bounded_tile() {
    // Texels per logical pixel differ, so compare covered area.
    let cover = |shadow: &str, ratio: f32| {
        let (_, atlas) = shadowed(shadow, ratio);
        let tile = |q: &draw::Quad| {
            let [x, y, w, h] = q[4].map(|v| (v * draw::PAGE as f32) as usize);
            let inside = |p: &&draw::Patch| {
                let [left, top] = p.origin.map(|n| n as usize);
                x >= left && x < left + p.size[0] as usize && y >= top && y < top + p.size[1] as usize
            };
            let patch = atlas.patches.iter().find(inside).unwrap();
            let [left, top] = [x - patch.origin[0] as usize, y - patch.origin[1] as usize];
            let mut sum = 0.;
            let mut peak = 0;
            for row in top..top + h {
                for column in left..left + w {
                    let a = patch.pixels[row * patch.size[0] as usize + column];
                    sum += a as f32 / 255.;
                    peak = peak.max(a);
                }
            }
            (sum * (q[0][2] / w as f32).powi(2), peak, w.max(h))
        };
        (tile(&atlas.quads[0]), tile(&atlas.quads[4]))
    };
    for blur in [1., 3., 6., 12., 30.] {
        for ratio in [1., 2., 3.] {
            let (shadow, letter) = cover(&format!("text-shadow:0 0 {blur}px #000"), ratio);
            assert!(
                (shadow.0 / letter.0 - 1.).abs() < 0.12,
                "{blur}px at {ratio}: {shadow:?} {letter:?}"
            );
            assert!(shadow.1 < letter.1);
            assert!(
                shadow.2 <= letter.2 + 20,
                "{blur}px at {ratio}: {shadow:?} {letter:?}"
            );
        }
    }
    // Too wide to see. It takes no texels and hides no letters.
    let (count, atlas) = shadowed("text-shadow:0 0 9000px #000", 1.);
    assert_eq!((count, atlas.text), (4, 4));
}
#[test]
fn text_shadow_values() {
    let shadow = |value: &str| {
        let css = format!("#t{{font-size:20px;text-shadow:{value}}}");
        show(&css, "<text id=\"t\">a</text>", 1.)
            .map(|(s, _)| s.tree.get("t").unwrap().paint.shadow)
    };
    let set = shadow("0 0.1em 0.5em #0008").unwrap().unwrap();
    assert_eq!((set.offset, set.blur), ([0., 2.], 10.));
    assert_eq!(shadow("1px 1px #000").unwrap().unwrap().blur, 0.);
    assert_eq!(shadow("none").unwrap(), None);
    for (value, reason) in [
        ("1px #000", "x y blur color"),
        ("1px 1px 1px 1px #000", "x y blur color"),
        ("1px 1px -1px #000", "cannot be negative"),
    ] {
        let error = shadow(value).unwrap_err();
        assert!(error.contains(reason), "{value}: {error}");
    }
}
