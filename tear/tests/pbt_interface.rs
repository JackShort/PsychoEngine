//! P-UI: tear-pbt properties for PsychoEngine portable UI compiler, CSS parser,
//! package decoder, Box2 geometry algebra, and Surface dirty-check equivalence.

use glam::{Affine2, Vec2};
use interface::{Surface, Viewport, css, jsx, package, tree::Box2};
use serde_json::json;
use tear_pbt::prelude::*;

#[tear_pbt::test(runs = 200)]
fn p_ui_1_jsx_and_css_parsers_never_panic_on_arbitrary_input() {
    let params = gens::tuple((
        gens::u8_range(0..=3),
        gens::string().max_len(80),
        gens::string().max_len(80),
    ));
    property(params, |cx, (kind, a, b)| {
        let jsx_src = match kind {
            0 => format!("function view(u){{return <screen id=\"s\">{a}</screen>}}"),
            1 => format!("<panel id=\"{a}\"><text>{b}</text></panel>"),
            2 => a.clone(),
            _ => format!("function view(u){{return <{a} {b}/>}}"),
        };
        let css_src = match kind {
            0 => format!("#{a}{{width:{b};padding:10px}}"),
            1 => format!("@media(max-width:600px){{.{a}{{{b}}}}}"),
            _ => b.clone(),
        };
        let _ = jsx::transform(&jsx_src);
        let _ = css::Sheet::parse(&css_src);
        let _ = css::declarations(&css_src, 1);
        let _ = package::compiler::build(
            &json!({"jsx": jsx_src, "css": css_src}),
            |_| Err("no asset".into()),
            |_| Err("no font".into()),
        );
        cx.collect("parsed-ui");
    })
    .check();
}

#[tear_pbt::test(runs = 250)]
fn p_ui_2_package_open_never_panics_on_arbitrary_bytes() {
    property(gens::vec(gens::u8_range(0..=255), 0..=256), |cx, bytes| {
        let _ = package::Package::open(&bytes);
        cx.collect("fuzzed-pkg");
    })
    .check();
}

#[tear_pbt::test(runs = 250)]
fn p_ui_3_box2_intersect_and_transform_algebra() {
    let rect = || {
        gens::tuple((
            gens::i32_range(-200..=200),
            gens::i32_range(-200..=200),
            gens::i32_range(0..=200),
            gens::i32_range(0..=200),
        ))
    };
    let params = gens::tuple((
        rect(),
        rect(),
        gens::i32_range(-180..=180),
        gens::i32_range(-100..=100),
        gens::i32_range(-100..=100),
    ));
    property(params, |cx, (ra, rb, deg, tx, ty)| {
        let a = Box2 {
            x: ra.0 as f32,
            y: ra.1 as f32,
            width: ra.2 as f32,
            height: ra.3 as f32,
        };
        let b = Box2 {
            x: rb.0 as f32,
            y: rb.1 as f32,
            width: rb.2 as f32,
            height: rb.3 as f32,
        };
        let ab = a.intersect(b);
        let ba = b.intersect(a);
        // Commutative area & size (when non-empty, exact box match).
        prop_assert_eq!(ab.width, ba.width, "P-UI-3@intersect-comm-w");
        prop_assert_eq!(ab.height, ba.height, "P-UI-3@intersect-comm-h");
        if ab.area() > 0.0 {
            prop_assert_eq!(ab, ba, "P-UI-3@intersect-comm-box");
            let c = ab.center();
            prop_assert!(a.contains(c) && b.contains(c), "P-UI-3@intersect-subset");
            cx.collect("non-empty-intersect");
        }
        // Idempotent: a ∩ a == a.
        prop_assert_eq!(a.intersect(a), a, "P-UI-3@intersect-idempotent");

        // Transformed bounding box contains all 4 transformed corners.
        let m = Affine2::from_angle_translation(
            (deg as f32).to_radians(),
            Vec2::new(tx as f32, ty as f32),
        );
        let tb = a.transformed(m);
        for corner in [
            a.lo(),
            a.hi(),
            Vec2::new(a.x, a.hi().y),
            Vec2::new(a.hi().x, a.y),
        ] {
            let q = m.transform_point2(corner);
            prop_assert!(
                q.x >= tb.x - 1e-3
                    && q.x <= tb.x + tb.width + 1e-3
                    && q.y >= tb.y - 1e-3
                    && q.y <= tb.y + tb.height + 1e-3,
                "P-UI-3@transformed-contains-corner"
            );
        }
        cx.collect("box2-ok");
    })
    .check();
}

#[tear_pbt::test(runs = 150)]
fn p_ui_4_surface_dirty_cache_snapshot_matches_latest_model() {
    let base_pkg = package::compiler::build(
        &json!({
            "jsx": r#"
function view(u) {
  return <screen id="s"><text id="read">{u.game.visible}</text></screen>
}
"#,
            "initial": {},
            "css": "screen{width:400px;height:200px}"
        }),
        |_| unreachable!(),
        |_| unreachable!(),
    )
    .expect("compile base UI");

    let hot_pkg = package::compiler::build(
        &json!({
            "jsx": r#"
function view(u) {
  return <screen id="s"><text id="read">{u.game.visible}</text><text id="secret">{u.game.hidden}</text></screen>
}
"#,
            "initial": {},
            "css": "screen{width:400px;height:200px}"
        }),
        |_| unreachable!(),
        |_| unreachable!(),
    )
    .expect("compile hot-reload UI");

    let params = gens::tuple((
        gens::i32_range(0..=5),
        gens::i32_range(0..=5),
        gens::i32_range(0..=5),
        gens::i32_range(0..=5),
    ));
    property(params, |cx, (v1, h1, v2, h2)| {
        let mut inc = Surface::load(&base_pkg).unwrap();
        let vp = Viewport::default();
        let m1 = json!({"visible": v1, "hidden": h1});
        let m2 = json!({"visible": v2, "hidden": h2});
        inc.update(&m1, vp.clone(), 0.0, None).unwrap();
        inc.update(&m2, vp.clone(), 16.0, None).unwrap();

        if v1 == v2 && h1 != h2 {
            cx.collect("unread-only-change");
        }
        // Hot-replacing with a UI that now reads `hidden` must observe `m2.hidden`, NOT stale `m1.hidden`!
        inc.replace(&hot_pkg).unwrap();
        let mut fresh = Surface::load(&hot_pkg).unwrap();
        fresh.update(&m2, vp, 16.0, None).unwrap();

        let inc_secret = inc.tree.get("secret").map(|n| n.text.as_str());
        let fresh_secret = fresh.tree.get("secret").map(|n| n.text.as_str());
        prop_assert_eq!(
            inc_secret,
            fresh_secret,
            "P-UI-4@replace-sees-latest-model: incremental Surface kept stale unread model field after VM cache skip"
        );
    })
    .example((0, 0, 0, 1))
    .check();
}

#[tear_pbt::test(runs = 60)]
fn p_ui_5_reconcile_clears_stale_hover_in_same_frame() {
    let pkg = package::compiler::build(
        &json!({
            "jsx": r#"
function view(u) {
  return <screen id="s">
    <button id="keep" onPress="k">Keep</button>
    <button id="target" disabled={u.game.off} onPress="t">Target</button>
  </screen>
}
"#,
            "initial": {},
            "css": r#"
screen { flex-direction: column; width: 400px; height: 200px; gap: 10px; }
button { width: 120px; height: 40px; background: #111111; color: #ffffff; }
#target:hover { background: #ee2222; }
"#
        }),
        |_| unreachable!(),
        |_| unreachable!(),
    )
    .expect("compile hover UI");

    property(gens::bool(), |cx, disable| {
        let mut s = Surface::load(&pkg).unwrap();
        let vp = Viewport::default();
        s.update(&json!({"off": false}), vp.clone(), 0.0, None).unwrap();
        // Focus stays on #keep while pointer hovers #target.
        let c = s.tree.get("target").unwrap().bounds.center();
        s.event(&json!({"type": "pointermove", "x": c.x, "y": c.y})).unwrap();
        s.update(&json!({"off": false}), vp.clone(), 16.0, None).unwrap();
        let hovered_red = s.tree.get("target").unwrap().paint.bg[0];
        prop_assert!(hovered_red > 0.5, "P-UI-5@hover-applied");

        if disable {
            // Disabling #target causes reconcile() to clear router.input.hover without changing focus (#keep).
            s.update(&json!({"off": true}), vp.clone(), 32.0, None).unwrap();
            let mut fresh = Surface::load(&pkg).unwrap();
            fresh.update(&json!({"off": true}), vp, 32.0, None).unwrap();
            prop_assert_eq!(s.router.input.hover, "", "P-UI-5@reconcile-cleared-hover");
            let inc_red = s.tree.get("target").unwrap().paint.bg[0];
            let fresh_red = fresh.tree.get("target").unwrap().paint.bg[0];
            prop_assert!(
                (inc_red - fresh_red).abs() < 1e-4,
                "P-UI-5@no-stale-hover-paint: target kept :hover bg red={inc_red} after reconcile cleared hover (expected {fresh_red})"
            );
            cx.collect("disabled-cleared-hover");
        } else {
            cx.collect("kept-hover");
        }
    })
    .example(true)
    .check();
}
