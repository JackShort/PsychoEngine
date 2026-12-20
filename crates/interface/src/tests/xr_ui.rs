use super::*;
use glam::{Mat4, Quat, Vec3};

fn vr_pause_menu() -> Value {
    json!({
        "jsx": r#"
          function view(u){
            if(u.game.phase==="paused"){
              return <screen id="pause-screen">
                <dialog id="paused">
                  <heading id="title">Paused</heading>
                  <button id="resume" autofocus onPress="resume">Resume</button>
                  <slider id="vol" aria-label="Volume" min={0} max={100} step={5} value={u.state.vol} onChange="vol"/>
                  <list id="items">
                    {Array.from({length:12},(_,i)=><button id={"item-"+i} class="row">{"Row "+i}</button>)}
                  </list>
                  <panel id="slots">
                    <button id="slot-a" draggable dragKind="relic" dragData={{id:"gem"}} dropTarget accepts="relic" onDrop="drop">Gem</button>
                    <button id="slot-b" dropTarget accepts="relic" onDrop="drop">Empty</button>
                  </panel>
                </dialog>
              </screen>
            }
            return <screen id="hud">
              <button id="corner-pause" onPress="pause">II</button>
              <button id="beacon" world={[0, 1.6, -3]} meters={0.6} depth="always" onPress="ping">Beacon</button>
            </screen>
          }
          function handle(e,s){
            if(e.action==="resume") command("resume")
            if(e.action==="pause") command("pause")
            if(e.action==="ping") s.pings = (s.pings||0)+1
            if(e.action==="vol") s.vol = e.detail.value
            if(e.action==="drop") s.dropped = { from:e.detail.from, to:e.detail.to, input:e.detail.input }
          }
        "#,
        "initial": {"vol": 50, "pings": 0},
        "css": r#"
          screen { width:100%; height:100%; background:#101820; align-items:center; justify-content:center; }
          #paused { width:640px; height:480px; flex-direction:column; gap:10px; padding:20px; background:#1c2836; }
          #resume { width:600px; height:80px; background:#e5c689; color:#111; }
          #vol { width:600px; height:40px; background:#294050; }
          #items { width:600px; height:120px; overflow:scroll; flex-direction:column; flex-shrink:0; }
          .row { height:40px; flex-shrink:0; }
          #slots { flex-direction:row; gap:20px; width:600px; height:80px; }
          #slot-a, #slot-b { width:280px; height:80px; background:#35485a; }
          #corner-pause { position:absolute; right:20px; top:20px; width:48px; height:48px; background:#050505; }
          #beacon { width:160px; height:64px; background:#d06030; color:#fff; }
        "#
    })
}

fn eye_vp(eye: Vec3, target: Vec3) -> [f32; 16] {
    let view = Mat4::look_at_rh(eye, target, Vec3::Y);
    let proj = Mat4::perspective_rh(1.2, 1.0, 0.07, 490.0);
    (proj * view).to_cols_array()
}

/// Direction from `origin` to a specific logical `(x, y)` on a curved diegetic panel.
fn ray_to_curved_panel(diegetic: &Diegetic, size: [f32; 2], local: [f32; 2], origin: Vec3) -> [f32; 3] {
    let u = local[0] / size[0];
    let v = local[1] / size[1];
    let r = diegetic.curvature_radius.max(diegetic.width * 0.55);
    let q = Quat::from_array(diegetic.orientation).normalize();
    let right_dir = q * Vec3::X;
    let up_dir = q * Vec3::Y;
    let back_dir = q * Vec3::Z;
    let cyl_center = Vec3::from_array(diegetic.center) + back_dir * r;
    let theta = (u - 0.5) * (diegetic.width / r);
    let target = cyl_center
        + right_dir * (r * theta.sin())
        - back_dir * (r * theta.cos())
        + up_dir * ((0.5 - v) * diegetic.height);
    (target - origin).normalize().to_array()
}

#[test]
fn curved_diegetic_panel_laser_pointer_drives_hover_click_drag_slider_and_scroll() {
    let mut s = Surface::load(&build(&vr_pause_menu())).unwrap();
    let vp_left = eye_vp(Vec3::new(-0.032, 1.6, 0.0), Vec3::new(-0.032, 1.6, -1.5));
    let vp_right = eye_vp(Vec3::new(0.032, 1.6, 0.0), Vec3::new(0.032, 1.6, -1.5));
    let view = Viewport {
        size: [1280., 720.],
        ..Default::default()
    };
    let diegetic = Diegetic::curved(
        [0.0, 1.6, -1.5],
        [0.0, 0.0, 0.0, 1.0],
        1.6,
        0.9,
        2.0,
        8,
    );
    s.set_diegetic(Some(diegetic.clone())).unwrap();
    let paused = json!({"phase": "paused", "tick": 10});
    s.update(&paused, view.clone(), 0., Some(vp_left)).unwrap();

    // 8 curved strips are mounted and visible.
    assert_eq!(s.tree.panels.len(), 8);
    assert!(s.tree.get("resume").unwrap().visible);

    let hand_origin = Vec3::new(0.25, 1.25, -0.3);
    let terrain = world::Terrain::default();

    // Helper: center of a node in diegetic panel-local coordinates.
    let node_center = |s: &Surface, id: &str| {
        let n = s.tree.get(id).unwrap();
        let c = n.matrix.transform_point2(n.local.center());
        [c.x, c.y]
    };

    // 1. Hover and click the Resume button via 3D controller ray with zero mouse/keyboard.
    let resume_pt = node_center(&s, "resume");
    let resume_dir = ray_to_curved_panel(&diegetic, [1280., 720.], resume_pt, hand_origin);
    assert!(
        s.event_in_world(
            &json!({"type":"pointermove","id":"xr-right","device":"xr-controller","hand":"right",
                    "xrRay":{"origin":hand_origin.to_array(),"direction":resume_dir}}),
            &terrain
        )
        .unwrap()
    );
    assert_eq!(s.router.input.hover, "resume");
    assert_eq!(
        s.router.input.ray_hit.as_ref().unwrap().panel,
        DIEGETIC_ID
    );
    for ty in ["pointerdown", "pointerup"] {
        assert!(
            s.event_in_world(
                &json!({"type":ty,"id":"xr-right","device":"xr-controller","hand":"right","button":0,
                        "xrRay":{"origin":hand_origin.to_array(),"direction":resume_dir}}),
                &terrain
            )
            .unwrap()
        );
    }
    s.update(&paused, view.clone(), 16., Some(vp_left)).unwrap();
    let cmds = s.take_commands();
    assert!(
        cmds.iter().any(|c| c["kind"] == "platform" && c["name"] == "resume"),
        "expected resume command from VR laser click, got {cmds:?}"
    );

    // 2. Drag the volume slider with the 3D laser pointer.
    let vol_node = s.tree.get("vol").unwrap();
    let vol_right_pt = vol_node
        .matrix
        .transform_point2(glam::Vec2::new(vol_node.local.width * 0.8, vol_node.local.height * 0.5));
    let vol_dir = ray_to_curved_panel(&diegetic, [1280., 720.], vol_right_pt.to_array(), hand_origin);
    for ty in ["pointerdown", "pointerup"] {
        s.event_in_world(
            &json!({"type":ty,"id":"xr-right","device":"xr-controller","hand":"right","button":0,
                    "xrRay":{"origin":hand_origin.to_array(),"direction":vol_dir}}),
            &terrain,
        )
        .unwrap();
    }
    s.update(&paused, view.clone(), 32., Some(vp_left)).unwrap();
    assert_eq!(s.state["vol"], json!(80));

    // 3. Scroll the list via 3D ray wheel event (thumbstick scroll while pointing at list).
    let list_pt = node_center(&s, "items");
    let list_dir = ray_to_curved_panel(&diegetic, [1280., 720.], list_pt, hand_origin);
    assert!(
        s.event_in_world(
            &json!({"type":"wheel","id":"xr-right","device":"xr-controller","hand":"right","delta":120.0,
                    "xrRay":{"origin":hand_origin.to_array(),"direction":list_dir}}),
            &terrain
        )
        .unwrap()
    );
    s.update(&paused, view.clone(), 48., Some(vp_left)).unwrap();
    assert!(s.tree.get("items").unwrap().scroll > 100.0);

    // 4. Drag-and-drop between two slots on the curved 3D panel using hand pinch ray.
    let a_pt = node_center(&s, "slot-a");
    let b_pt = node_center(&s, "slot-b");
    let a_dir = ray_to_curved_panel(&diegetic, [1280., 720.], a_pt, hand_origin);
    let b_dir = ray_to_curved_panel(&diegetic, [1280., 720.], b_pt, hand_origin);
    s.event_in_world(
        &json!({"type":"pointerdown","id":"xr-hand-right","device":"xr-hand","hand":"right","button":0,
                "xrRay":{"origin":hand_origin.to_array(),"direction":a_dir}}),
        &terrain,
    )
    .unwrap();
    s.event_in_world(
        &json!({"type":"pointermove","id":"xr-hand-right","device":"xr-hand","hand":"right",
                "xrRay":{"origin":hand_origin.to_array(),"direction":b_dir}}),
        &terrain,
    )
    .unwrap();
    s.event_in_world(
        &json!({"type":"pointerup","id":"xr-hand-right","device":"xr-hand","hand":"right","button":0,
                "xrRay":{"origin":hand_origin.to_array(),"direction":b_dir}}),
        &terrain,
    )
    .unwrap();
    s.update(&paused, view.clone(), 64., Some(vp_left)).unwrap();
    assert_eq!(
        s.state["dropped"],
        json!({"from": "slot-a", "to": "slot-b", "input": "xr"})
    );

    // 5. Reproject curved diegetic panel into left and right stereo eyes:
    //    8 strip panel records per eye, zero drops, distinct binocular parallax, plus reticle quad.
    let mut atlas_l = draw::Atlas::default();
    let mut atlas_r = draw::Atlas::default();
    atlas_l
        .prepare_for_view(&s, vp_left, [800., 800.], DrawFilter::WorldOnly)
        .unwrap();
    atlas_r
        .prepare_for_view(&s, vp_right, [800., 800.], DrawFilter::WorldOnly)
        .unwrap();
    assert_eq!(atlas_l.panels.len(), 8);
    assert_eq!(atlas_r.panels.len(), 8);
    assert_eq!(atlas_l.dropped, 0);
    assert_eq!(atlas_r.dropped, 0);
    assert!(atlas_l.quads.len() > 8);
    // Left and right eye panel clip origins differ due to interpupillary parallax.
    assert_ne!(atlas_l.panels[0][2], atlas_r.panels[0][2]);
}

#[test]
fn stereo_world_anchor_renders_per_eye_and_filters_2d_hud_while_ray_clicks_billboard() {
    let mut s = Surface::load(&build(&vr_pause_menu())).unwrap();
    let vp_left = eye_vp(Vec3::new(-0.032, 1.6, 0.0), Vec3::new(-0.032, 1.6, -3.0));
    let vp_right = eye_vp(Vec3::new(0.032, 1.6, 0.0), Vec3::new(0.032, 1.6, -3.0));
    let view = Viewport {
        size: [1280., 720.],
        ..Default::default()
    };
    let playing = json!({"phase": "playing", "tick": 20});
    s.set_diegetic(None).unwrap();
    s.update(&playing, view.clone(), 0., Some(vp_left)).unwrap();

    // During active stereo gameplay without a diegetic panel:
    // WorldOnly includes the world={[0,1.6,-3]} beacon in BOTH eyes and excludes 2D corner-pause.
    let mut left = draw::Atlas::default();
    let mut right = draw::Atlas::default();
    left.prepare_for_view(&s, vp_left, [800., 800.], DrawFilter::WorldOnly)
        .unwrap();
    right
        .prepare_for_view(&s, vp_right, [800., 800.], DrawFilter::WorldOnly)
        .unwrap();
    assert!(!left.quads.is_empty());
    assert_eq!(left.quads.len(), right.quads.len());
    // Horizontal translation of the world beacon shifts between left and right eyes (stereo parallax).
    let tx_l = left.quads[0][1][2];
    let tx_r = right.quads[0][1][2];
    assert!(
        (tx_l - tx_r).abs() > 2.0,
        "expected binocular parallax between eyes: left={tx_l}, right={tx_r}"
    );

    // ScreenOnly keeps only the 2D HUD (for split-screen overlay).
    let mut screen_only = draw::Atlas::default();
    screen_only
        .prepare_filtered(&s, DrawFilter::ScreenOnly)
        .unwrap();
    assert!(!screen_only.quads.is_empty());
    assert!(screen_only.panels.is_empty());

    // 3D laser pointer ray aimed directly at world={[0, 1.6, -3]} clicks the beacon.
    let terrain = world::Terrain::default();
    let ray_origin = [0.2, 1.3, -0.2];
    let ray_dir = (Vec3::new(0.0, 1.6, -3.0) - Vec3::from_array(ray_origin))
        .normalize()
        .to_array();
    for ty in ["pointerdown", "pointerup"] {
        assert!(
            s.event_in_world(
                &json!({"type":ty,"id":"xr-right","device":"xr-controller","hand":"right","button":0,
                        "xrRay":{"origin":ray_origin,"direction":ray_dir}}),
                &terrain
            )
            .unwrap()
        );
    }
    s.update(&playing, view, 16., Some(vp_left)).unwrap();
    assert_eq!(s.state["pings"], json!(1));
}

#[test]
fn ray_picking_respects_backface_culling_and_scene_occlusion() {
    let src = json!({
        "jsx": r#"
          function view(u){return <screen id="root">
            <panel id="board" surface={{origin:[-1,2.1,-3],right:[2,0,0],down:[0,-1,0]}} depth="scene">
              <button id="go" onPress="go">Go</button>
            </panel>
          </screen>}
          function handle(e,s){if(e.action==="go") s.hits=(s.hits||0)+1}
        "#,
        "css": "#board{width:400px;height:200px;background:#222}#go{width:100%;height:100%;background:#4a8}"
    });
    let mut s = Surface::load(&build(&src)).unwrap();
    let vp = eye_vp(Vec3::new(0.0, 1.6, 0.0), Vec3::new(0.0, 1.6, -3.0));
    let view = Viewport {
        size: [800., 600.],
        ..Default::default()
    };
    s.update(&json!({}), view.clone(), 0., Some(vp)).unwrap();
    let terrain = world::Terrain::default();

    // Ray from behind the single-sided board misses.
    let from_behind = json!({
        "type":"pointerdown","id":"xr-right","device":"xr-controller","hand":"right",
        "xrRay":{"origin":[0.0, 1.6, -5.0],"direction":[0.0, 0.0, 1.0]}
    });
    assert!(!s.event_in_world(&from_behind, &terrain).unwrap());

    // A solid physics body at z=-2 blocks a depth="scene" ray from z=0 to the board at z=-3.
    let mut physics = world::Physics::default();
    let body = world::Body {
        kind: world::BodyKind::Static,
        ..Default::default()
    };
    physics
        .insert("wall", &body, [0.0, 1.6, -2.0], [0.0, 0.0, 0.0, 1.0])
        .unwrap();
    let front_down = json!({
        "type":"pointerdown","id":"xr-right","device":"xr-controller","hand":"right",
        "xrRay":{"origin":[0.0, 1.6, 0.0],"direction":[0.0, 0.0, -1.0]}
    });
    assert!(!s.event_in_scene(&front_down, &terrain, Some(&physics)).unwrap());
    assert!(s.router.trace.iter().any(|t| t["kind"] == "obstructed" && t["target"] == "board"));

    // Without the wall, the exact same ray clicks the button.
    let front_up = json!({
        "type":"pointerup","id":"xr-right","device":"xr-controller","hand":"right",
        "xrRay":{"origin":[0.0, 1.6, 0.0],"direction":[0.0, 0.0, -1.0]}
    });
    assert!(s.event_in_world(&front_down, &terrain).unwrap());
    assert!(s.event_in_world(&front_up, &terrain).unwrap());
    s.update(&json!({}), view, 16., Some(vp)).unwrap();
    assert_eq!(s.state["hits"], json!(1));
}
