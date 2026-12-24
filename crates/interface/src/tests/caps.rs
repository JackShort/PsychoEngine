use super::*;
use glam::Mat4;

#[test]
fn large_ui_tree_exceeds_old_1024_node_and_24_depth_caps() {
    // 2,048 visible nodes built, laid out, and paginated cleanly beyond 1,024.
    let src = json!({
        "jsx": r#"
          function view(u){
            const items = Array.from({length: 2048}, (_, i) =>
              <panel id={"cell-" + i} class="cell">{i}</panel>
            );
            return <screen id="grid">{items}</screen>;
          }
        "#,
        "css": r#"
          #grid { flex-direction: row; flex-wrap: wrap; width: 100%; height: 100%; }
          .cell { width: 16px; height: 16px; background: #334455; }
        "#
    });
    let mut s = Surface::load(&build(&src)).unwrap();
    let v = Viewport {
        size: [1280., 720.],
        ..Default::default()
    };
    s.update(&json!({}), v, 0., None).unwrap();
    assert_eq!(s.tree.nodes.len(), 2049);
    assert!(s.tree.get("cell-2047").is_some());
    let page = s.inspect(1500, 100, true);
    assert_eq!(page["start"], 1500);
    assert_eq!(page["rows"].as_array().unwrap().len(), 100);

    // 64 and 128 nesting levels: verify JSX transform + compile and Tree::resolve layout cleanly without stack overflow.
    // (Testing Tree::resolve directly also exercises auto-generated path IDs up to 128 levels deep.)
    let jsx_depth = |depth: usize| {
        let open = "<panel>".repeat(depth);
        let close = "</panel>".repeat(depth);
        let src = json!({
            "jsx": format!("function view(u){{return <screen>{open}<text id=\"leaf\">deep</text>{close}</screen>}}"),
            "css": "screen, panel { width: 100%; height: 100%; }"
        });
        package::compiler::compile(&src)
    };
    assert!(jsx_depth(64).is_ok());
    assert!(jsx_depth(120).is_ok());

    let nested_tree = |depth: usize| {
        let mut node = json!({"tag":"text","props":{"id":"leaf"},"children":[],"text":"deep","source":"test"});
        for _ in 0..depth {
            node = json!({"tag":"panel","props":{},"children":[node],"text":"","source":"test"});
        }
        json!([node])
    };
    let mut pkg = package::Package::open(&build(&json!({"jsx":"function view(){return <screen/>}","css":"panel{width:100%;height:100%}"}))).unwrap();
    let mut t = tree::Tree::default();
    t.resolve(&mut pkg, &nested_tree(64), &tree::Interaction::default(), &Fields::new(), Viewport::default(), 0., None).unwrap();
    assert_eq!(t.nodes.len(), 65);
    assert_eq!(t.get("leaf").unwrap().text, "deep");
    t.resolve(&mut pkg, &nested_tree(tree::MAX_DEPTH), &tree::Interaction::default(), &Fields::new(), Viewport::default(), 0., None).unwrap();
    assert_eq!(t.nodes.len(), tree::MAX_DEPTH + 1);
    assert_eq!(t.get("leaf").unwrap().text, "deep");
    // Depth beyond MAX_DEPTH (128) is cleanly rejected at tree mount.
    let err = t
        .resolve(&mut pkg, &nested_tree(tree::MAX_DEPTH + 1), &tree::Interaction::default(), &Fields::new(), Viewport::default(), 0., None)
        .unwrap_err();
    assert!(err.contains("128 levels"), "{err}");
}

#[test]
fn atlas_packs_more_than_16384_quads_without_dropping() {
    // 1000 visible text elements each with 20 glyphs => > 20,000 quads (plus backgrounds), well over old 16,384 cap.
    let src = json!({
        "jsx": r#"
          function view(u){
            const rows = Array.from({length: 1000}, (_, i) =>
              <text id={"t" + i} class="line">ABCDEFGHIJKLMNOPQRST</text>
            );
            return <screen id="root">{rows}</screen>;
          }
        "#,
        "css": r#"
          #root { flex-direction: row; flex-wrap: wrap; width: 100%; height: 100%; }
          .line { width: 140px; height: 18px; font-size: 12px; background: #202830; color: #ffffff; }
        "#
    });
    let mut s = Surface::load(&build(&src)).unwrap();
    let v = Viewport {
        size: [2800., 2000.],
        ..Default::default()
    };
    s.update(&json!({}), v, 0., None).unwrap();
    let mut atlas = draw::Atlas::from_package(&s.package).unwrap();
    atlas.prepare(&s).unwrap();
    assert!(
        atlas.quads.len() > 20_000,
        "expected > 20,000 quads, got {}",
        atlas.quads.len()
    );
    assert_eq!(atlas.dropped, 0);
    assert_eq!(atlas.report()["capacity"], draw::MAX_QUADS);
}

#[test]
fn large_css_over_64_kib_and_512_rules_parses_and_cascades() {
    let mut css = String::with_capacity(96 * 1024);
    for i in 0..1200 {
        css.push_str(&format!(
            ".rule-{i:04} {{ background: #{:02x}{:02x}{:02x}; padding: 4px 8px; margin: 2px; border-radius: 4px; }}\n",
            (i * 3) % 256,
            (i * 5) % 256,
            (i * 7) % 256
        ));
    }
    assert!(css.len() > 64 * 1024, "css len was {}", css.len());
    let sheet = css::Sheet::parse(&css).unwrap();
    assert_eq!(sheet.len(), 1200);
    let target = css::Target {
        tag: "panel".into(),
        class: "rule-1199".into(),
        ..Default::default()
    };
    let resolved = sheet
        .resolve(&target, &[], &Fields::new(), &Fields::new(), &Viewport::default())
        .unwrap();
    assert!(resolved.contains_key("background"));
}

#[test]
fn package_accepts_over_12_fonts_128_images_64_locales_and_32_themes() {
    let fonts: serde_json::Map<String, Value> = (0..16)
        .map(|i| (format!("face{i}"), json!("builtin:mono")))
        .collect();
    let images: serde_json::Map<String, Value> = (0..160)
        .map(|i| (format!("img{i}"), json!(format!("asset{i}"))))
        .collect();
    let strings: serde_json::Map<String, Value> = (0..80)
        .map(|i| (format!("loc-{i}"), json!({"hi": format!("hello {i}")})))
        .collect();
    let themes: serde_json::Map<String, Value> = (0..48)
        .map(|i| (format!("theme-{i}"), json!({"--accent": "#ffaa00"})))
        .collect();
    let source = json!({
        "jsx": r#"function view(u){return <screen id="root"><image id="i0" src="img0"/><text id="t">ok</text></screen>}"#,
        "css": "#i0{width:16px;height:16px}",
        "fonts": fonts,
        "images": images,
        "strings": strings,
        "themes": themes,
    });
    let packed = package::compiler::build(
        &source,
        |_| unreachable!(),
        |_| {
            Ok(package::Image {
                size: [16, 16],
                pixels: vec![200; 16 * 16 * 4],
            })
        },
    )
    .unwrap();
    let pkg = package::Package::open(&packed).unwrap();
    // 16 authored faces + 1 built-in "system" face = 17 faces.
    assert_eq!(pkg.fonts.faces.len(), 17);
    assert_eq!(pkg.images.len(), 160);
    assert_eq!(pkg.config.strings.len(), 80);
    assert_eq!(pkg.config.themes.len(), 48);
    let atlas = draw::Atlas::from_package(&pkg).unwrap();
    assert_eq!(atlas.report()["images"], 160);
}

#[test]
fn more_than_32_world_surfaces_and_curved_diegetic_segments_pack_cleanly() {
    // 48 simultaneous world surfaces (> old 32 cap).
    let src = json!({
        "jsx": r#"
          function view(u){
            const panels = Array.from({length: 48}, (_, i) => {
              const col = i % 8;
              const row = Math.floor(i / 8);
              return <panel id={"surf-" + i} class="card" surface={{
                origin: [-3.5 + col * 0.9, 2.5 - row * 0.9, -6.0],
                right: [0.7, 0.0, 0.0],
                down: [0.0, -0.7, 0.0]
              }} depth="always"><text>{"P" + i}</text></panel>;
            });
            return <screen id="root">{panels}</screen>;
          }
        "#,
        "css": ".card { width: 120px; height: 120px; background: #224466; color: white; }"
    });
    let mut s = Surface::load(&build(&src)).unwrap();
    let vp = Mat4::perspective_rh(1.0, 1.6, 0.1, 100.0).to_cols_array();
    let view = Viewport {
        size: [1280., 800.],
        ..Default::default()
    };
    s.update(&json!({}), view.clone(), 0., Some(vp)).unwrap();
    assert_eq!(s.tree.panels.len(), 48);
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    assert_eq!(atlas.panels.len(), 48);
    assert_eq!(atlas.dropped, 0);

    // 48-segment curved diegetic panel (> old 16 segment cap).
    let mut s2 = Surface::load(&build(&json!({
        "jsx": r#"function view(u){return <screen id="hud"><button id="go">Go</button></screen>}"#,
        "css": "screen{background:#101820}#go{width:200px;height:60px;background:#e0c080;color:#111}"
    })))
    .unwrap();
    let curved = Diegetic::curved([0.0, 1.6, -1.5], [0.0, 0.0, 0.0, 1.0], 1.6, 0.9, 2.0, 48);
    s2.set_diegetic(Some(curved)).unwrap();
    let vp_xr = (Mat4::perspective_rh(1.2, 1.6, 0.07, 490.0)
        * Mat4::look_at_rh(glam::Vec3::new(0., 1.6, 0.), glam::Vec3::new(0., 1.6, -1.5), glam::Vec3::Y))
    .to_cols_array();
    s2.update(&json!({}), view, 0., Some(vp_xr)).unwrap();
    assert_eq!(s2.tree.panels.len(), 48);
    let mut atlas2 = draw::Atlas::default();
    atlas2.prepare(&s2).unwrap();
    assert_eq!(atlas2.panels.len(), 48);
    assert_eq!(atlas2.dropped, 0);
}

#[test]
fn select_tabs_and_rich_spans_exceed_old_arbitrary_ceilings() {
    let src = json!({
        "jsx": r#"
          function view(u){
            const opts = Array.from({length: 300}, (_, i) => <option value={i}>{"Option " + i}</option>);
            const tabs = Array.from({length: 80}, (_, i) => <tab value={"t" + i}>{"Tab " + i}</tab>);
            const spans = Array.from({length: 300}, (_, i) => <span class="hl">{i + " "}</span>);
            return <screen id="root">
              <select id="pick" value={150}>{opts}</select>
              <tabs id="nav" value="t40">{tabs}</tabs>
              <text id="rich">{spans}</text>
            </screen>;
          }
        "#,
        "css": ".hl { color: #ffcc00; }"
    });
    let mut s = Surface::load(&build(&src)).unwrap();
    let v = s.view.clone();
    s.update(&json!({}), v, 0., None).unwrap();
    assert_eq!(s.tree.get("pick").unwrap().select.as_ref().unwrap().choices.len(), 300);
    assert_eq!(s.tree.get("nav").unwrap().tabs.as_ref().unwrap().entries.len(), 80);
    assert_eq!(s.tree.get("rich").unwrap().rich.len(), 300);
}
