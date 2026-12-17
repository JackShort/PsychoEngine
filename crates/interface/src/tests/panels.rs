use super::*;
use glam::Mat4;

fn panel() -> Value {
    json!({"jsx":r#"
      function view(u){return <screen id="root">
        <panel id="carrier" surface={u.game.pose} depth={u.game.depth}>
          <button id="approve" onPress="apply">Apply</button>
        </panel>
      </screen>}
      function handle(e,s){if(e.action==="apply"){s.applied=e.detail}}
    "#,"css":"#carrier{width:400px;height:200px;background:#302028}#approve{width:100%;height:100%;background:#f08040;color:white}"})
}

#[test]
fn committed_occluder_blocks_world_surface_and_uses_a_layer_filter() {
    let mut s = Surface::load(&build(&panel())).unwrap();
    let vp = Mat4::perspective_rh(0.8, 1.6, 0.1, 100.).to_cols_array();
    let view = Viewport {
        size: [800., 500.],
        ..Default::default()
    };
    let mut game = json!({"pose":{"origin":[-1.,0.5,-3.],"right":[2.,0.,-1.],"down":[0.,-1.,0.]},"depth":"scene"});
    let mut physics = world::Physics::default();
    let body = world::Body {
        kind: world::BodyKind::Static,
        layer: 2,
        ..Default::default()
    };
    physics
        .insert("screening", &body, [0., 0., -2.], [0., 0., 0., 1.])
        .unwrap();
    let ground = world::Terrain::default();
    let touch = json!({"type":"touchstart","id":4,"x":400.,"y":250.});
    s.update(&game, view.clone(), 0., Some(vp)).unwrap();
    assert!(!s.event_in_scene(&touch, &ground, Some(&physics)).unwrap());
    assert!(s.router.input.capture.is_empty());
    let blocked = s
        .router
        .trace
        .iter()
        .find(|e| e["kind"] == "obstructed")
        .unwrap();
    assert_eq!(blocked["target"], "carrier");
    assert_eq!(blocked["detail"]["id"], "screening");
    for pose in [json!({"mask":1}), json!({"ignore":"screening"}), json!({})] {
        game["pose"]["mask"] = pose["mask"].clone();
        game["pose"]["ignore"] = pose["ignore"].clone();
        if pose == json!({}) {
            game["depth"] = json!("always")
        }
        s.update(&game, view.clone(), 16., Some(vp)).unwrap();
        assert!(s.event_in_scene(&touch, &ground, Some(&physics)).unwrap());
        assert_eq!(s.router.input.capture, "approve");
        s.event(&json!({"type":"cancel"})).unwrap();
    }
}

#[test]
fn project_interact_and_pack_the_same_surface() {
    let mut s = Surface::load(&build(&panel())).unwrap();
    let vp = Mat4::perspective_rh(0.8, 1.6, 0.1, 100.).to_cols_array();
    let view = Viewport {
        size: [800., 500.],
        scale: 1.25,
        pixel_ratio: 2.,
        ..Default::default()
    };
    let mut game = json!({"pose":{"origin":[-1.,0.5,-3.],"right":[2.,0.,-1.],"down":[0.,-1.,0.]},"depth":"scene"});
    s.update(&game, view.clone(), 0., Some(vp)).unwrap();
    let report = s.inspect(0, 128, false);
    let row = report["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "approve")
        .unwrap();
    assert_eq!(row["surface"]["id"], "carrier");
    let corners = &row["surface"]["corners"];
    assert!(corners[0][1].as_f64().unwrap() < corners[1][1].as_f64().unwrap());
    assert!(row["hitPoint"].is_array());
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    assert_eq!(atlas.panels.len(), 1);
    assert_eq!(atlas.dropped, 0);
    assert!(atlas.quads.iter().any(|q| q[1][3] < -10000.));
    for ty in ["pointerdown", "pointerup"] {
        let e = json!({"type":ty,"id":1,"device":"touch","x":400.,"y":250.,
                     "surface":{"id":"fake"},"ray":{"direction":[2.,0.,1.]},"world":[0.,0.,100.]});
        assert!(s.event_in_world(&e, &world::Terrain::default()).unwrap());
    }
    s.update(&game, view.clone(), 16., Some(vp)).unwrap();
    let e = &s.state["applied"];
    assert_eq!(e["surface"]["id"], "carrier");
    for axis in 0..2 {
        assert!((e["surface"]["uv"][axis].as_f64().unwrap() - 0.5).abs() < 1e-5);
    }
    assert_eq!(e["world"], e["surface"]["point"]);
    assert!((e["world"][2].as_f64().unwrap() + 3.5).abs() < 1e-5);
    assert!((e["ray"]["direction"][2].as_f64().unwrap() + 1.).abs() < 1e-5);
    game["pose"]["origin"] = json!([1., 0.5, -4.]);
    game["pose"]["right"] = json!([-2., 0., 1.]);
    s.update(&game, view.clone(), 32., Some(vp)).unwrap();
    assert_eq!(s.tree.panels[0].hidden, Some("back face"));
    assert!(!s.tree.get("approve").unwrap().visible);
    game["pose"]["twoSided"] = json!(true);
    s.update(&game, view.clone(), 48., Some(vp)).unwrap();
    assert!(s.tree.get("approve").unwrap().visible);
    game["pose"]["right"] = json!([0., 1., 0.]);
    assert!(
        s.update(&game, view, 64., Some(vp))
            .unwrap_err()
            .contains("independent")
    );
}

#[test]
fn button_names_and_reading_order_respect_hidden_and_modal_content() {
    let src = json!({"jsx":r#"
       function view(u){return <screen id="root">
          <button id="play" selected={u.state.active} onPress="play"><text id="mark" aria-hidden>+</text><text id="words">Resume game</text></button>
          <text id="status" role="status">{u.state.active ? "Ready" : "Paused"}</text>
          <button id="more" onPress="toggle">More</button>
          {u.state.modal && <dialog id="modal"><button id="dismiss">Close</button></dialog>}
       </screen>}
       function handle(e,s){if(e.action==="play")s.active=true; if(e.action==="toggle")s.modal=true}
    "#,"css":"screen{background:#000000;color:#ffffff}button{width:200px;height:44px}text{height:24px}dialog{position:absolute;inset:40px}","initial":{"active":false}});
    let mut s = Surface::load(&build(&src)).unwrap();
    let v = Viewport {
        locale: "he".into(),
        size: [860., 600.],
        safe_area: [12., 24., 0., 36.],
        scale: 1.5,
        pixel_ratio: 2.,
        text_scale: 1.25,
        ..Default::default()
    };
    s.update(&json!({}), v, 0., None).unwrap();
    let r = s.inspect(0, 128, false);
    let row = |id: &str| {
        r["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == id)
            .unwrap()
    };
    assert_eq!(row("root")["physical"]["x"], 72.);
    assert_eq!(row("root")["physical"]["y"], 24.);
    assert_eq!(row("play")["accessibleName"], "Resume game");
    assert!(row("words")["readingIndex"].is_null());
    assert!((row("status")["contrast"]["ratio"].as_f64().unwrap() - 21.).abs() < 1e-4);
    let sem = s.tree.semantics();
    assert_eq!(
        sem.iter().find(|n| n["id"] == "play").unwrap()["pressed"],
        false
    );
    let status = sem.iter().find(|n| n["id"] == "status").unwrap();
    assert_eq!(status["rtl"], true);
    assert_eq!(status["live"], "polite");
    tick(&mut s, 1., json!({"type":"activate","node":"play"}));
    assert_eq!(
        s.tree
            .semantics()
            .iter()
            .find(|n| n["id"] == "play")
            .unwrap()["pressed"],
        true
    );
    tick(&mut s, 2., json!({"type":"activate","node":"more"}));
    assert_eq!(s.router.input.focus, "dismiss");
    assert!(!s.tree.semantics().iter().any(|n| n["id"] == "play"));
}
