use super::*;

fn from(src: &Value) -> Surface {
    let mut s = Surface::load(&build(src)).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}

#[test]
fn modifier_detail_distinguishes_control_from_command_on_press_and_drag() {
    let mut s = from(&json!({"jsx":r#"
      function view(u){return <screen><button id="tile" onPointerDown="start" onPointerUp="end"
        onDrag="move" onPress="press" onKey="key" onWheel="wheel">Tile</button></screen>}
      function handle(e,s){if(e.action)s[e.action]=[e.detail.shift,e.detail.ctrl,e.detail.alt,e.detail.meta,e.detail.control]}
    "#,"css":"button{width:300px;height:120px}"}));
    for (i, kind) in ["pointerdown","pointermove","pointerup","wheel","key"].iter().enumerate() {
        let event = json!({"type":kind,"key":"KeyL","x":20,"y":20,"delta":2,"button":0,
            "shift":true,"ctrl":false,"alt":true,"meta":true,"control":true});
        tick(&mut s, (i+1) as f32, event);
    }
    for name in ["start","move","end","press","wheel","key"] {
        assert_eq!(s.state[name], json!([true,false,true,true,true]), "{name}");
    }
    tick(&mut s, 6., json!({"type":"pointerdown","x":20,"y":20,"button":0,
        "shift":false,"ctrl":true,"alt":false,"meta":false,"control":true}));
    assert_eq!(s.state["start"], json!([false,true,false,false,true]));
}

#[test]
fn default_locale_and_explicit_platform_choice_survive_a_theme_change() {
    let mut src = source();
    src["locale"] = json!("es-MX");
    src["theme"] = json!("dark");
    src["themes"] = json!({"dark":{"--tone":"#111111"},"light":{"--tone":"#ffffff"}});
    let mut s = from(&src);
    assert_eq!(s.tree.get("count").unwrap().text, "Equipo completo");
    let mut next = src.clone();
    next["theme"] = json!("light");
    next["locale"] = json!("en");
    s.replace(&build(&next)).unwrap();
    assert_eq!(s.view.theme, "light");
    assert_eq!(s.view.variables["--tone"], "#ffffff");
    assert_eq!(s.view.locale, "en");
    s.update(
        &json!({}),
        Viewport {
            locale: "es".into(),
            theme: "dark".into(),
            ..Default::default()
        },
        0.,
        None,
    )
    .unwrap();
    s.replace(&build(&next)).unwrap();
    assert_eq!(s.view.theme, "dark");
    assert_eq!(s.view.locale, "es");
}

#[test]
fn controlled_values_follow_keyboard_controller_and_captured_pointers() {
    let src = json!({"jsx":r#"
        function view(u){return <screen id="settings">
          <slider id="strength" min={0} max={10} step={2} value={u.state.level}
              onChange="adjust" aria-label="Strength"/>
          <switch id="sound" checked={u.state.sound} onChange="sound">Sound</switch>
          <radio id="choice" checked={u.state.picked} onChange="choose">Pick</radio>
        </screen>}
        function handle(e,s){
          if(e.action==="adjust")s.level=e.detail.value
          if(e.action==="sound")s.sound=e.detail.checked
          if(e.action==="choose")s.picked=e.detail.checked
          if(e.action==="close")s.closed=true
        }
    "#,"css":"screen{flex-direction:column} slider,switch,radio{width:200px;height:40px}",
    "initial":{"level":2,"sound":false,"picked":false},"hotKeys":{"Escape":"close"}});
    let mut s = from(&src);
    tick(&mut s, 1., json!({"type":"key","key":"ArrowRight"}));
    tick(&mut s, 2., json!({"type":"gamepad","key":"DPadRight"}));
    assert_eq!(s.state["level"].as_f64(), Some(6.));
    tick(
        &mut s,
        3.,
        json!({"type":"touchstart","x":39,"y":20,"id":1}),
    );
    assert_eq!(s.state["level"].as_f64(), Some(2.));
    tick(
        &mut s,
        4.,
        json!({"type":"touchmove","x":330,"y":20,"id":1}),
    );
    assert_eq!(s.state["level"].as_f64(), Some(10.));
    tick(&mut s, 5., json!({"type":"touchend","x":330,"y":20,"id":1}));
    tick(&mut s, 6., json!({"type":"gamepad","key":"DPadDown"}));
    tick(&mut s, 7., json!({"type":"gamepad","key":"Accept"}));
    assert_eq!(s.state["sound"], true);
    tick(&mut s, 8., json!({"type":"activate","node":"choice"}));
    tick(&mut s, 9., json!({"type":"activate","node":"choice"}));
    assert_eq!(s.state["picked"], true);
    tick(&mut s, 10., json!({"type":"gamepad","key":"Back"}));
    assert_eq!(s.state["closed"], true);
    let access = s.tree.semantics();
    let observed = access.iter().find(|n| n["id"] == "strength").unwrap();
    assert_eq!(observed["orientation"], "horizontal");
    assert_eq!(observed["value"].as_f64(), Some(10.));
    assert!(
        s.router
            .trace
            .iter()
            .any(|e| e["handlers"][0]["action"] == "adjust")
    );
    let mut bad = src.clone();
    bad["jsx"] = json!(src["jsx"].as_str().unwrap().replace("step={2}", "step={0}"));
    assert!(
        s.replace(&build(&bad))
            .unwrap_err()
            .contains("positive step")
    );
}

#[test]
fn late_handler_failure_reverts_the_surface_and_discards_commands() {
    let mut s = new();
    tick(&mut s, 1., json!({"type":"reveal","node":"books","key":31}));
    tick(&mut s, 2., json!({"type":"focus","node":"leaf31"}));
    let original = s.package.digest.clone();
    let initial = s.digest();
    let mut broken = source();
    broken["jsx"] = json!(broken["jsx"].as_str().unwrap().replace(
        "s.ask=true",
        r#"{emit("remove");throw Error("Rejected click")}"#
    ));
    let result = s.replace(&build(&broken)).unwrap();
    assert_eq!(result["before"], original);
    s.event(&json!({"type":"activate","node":"a"})).unwrap();
    let reason = s
        .update(&json!({"tick":3}), s.view.clone(), 48., None)
        .unwrap_err();
    let report = s.rollback(reason).unwrap();
    assert!(
        report["reason"]
            .as_str()
            .unwrap()
            .contains("Rejected click")
    );
    assert_eq!(report["rejected"], result["after"]);
    assert_eq!(report["trigger"]["action"], "select");
    assert!(
        report["trigger"]["source"]
            .as_str()
            .unwrap()
            .starts_with("ui/game.jsx:")
    );
    assert_eq!(s.inspect(0, 10, false)["rejectedEdit"], report);
    assert!(s.take_commands().is_empty());
    tick(&mut s, 4., Value::Null);
    assert_eq!(s.digest(), initial);
    assert_eq!(s.package.digest, original);
    assert_eq!(s.router.input.focus, "leaf31");
    assert!(s.rollback("unavailable".into()).is_none());
    tick(&mut s, 5., json!({"type":"activate","node":"a"}));
    assert_eq!(s.router.input.focus, "yes");
}

#[test]
fn keyed_reveal_and_controller_cross_the_mount_boundary() {
    let mut s = new();
    let query = json!({"list":"books","key":25});
    let initial = s.item(&query).unwrap();
    assert_eq!(initial["found"], true);
    assert_eq!(initial["mounted"], false);
    assert_eq!(initial["delta"], 920.);
    assert!(
        s.inspect(0, 128, false)["windows"]["books"]
            .get("keys")
            .is_none()
    );
    tick(&mut s, 1., json!({"type":"reveal","node":"books","key":25}));
    assert_eq!(s.item(&query).unwrap()["node"], "leaf25");
    tick(&mut s, 2., json!({"type":"focus","node":"leaf25"}));
    tick(&mut s, 3., json!({"type":"gamepad","key":"DPadDown"}));
    assert_eq!(s.router.input.focus, "leaf26");
    assert_eq!(s.tree.get("books").unwrap().scroll, 960.);
    let row = s
        .tree
        .semantics()
        .into_iter()
        .find(|n| n["id"] == "leaf26")
        .unwrap();
    assert_eq!(row["position"], 27);
    assert_eq!(row["setSize"], 60);
    assert!(
        !s.item(&json!({"list":"books","key":"absent"})).unwrap()["found"]
            .as_bool()
            .unwrap()
    );
    assert!(
        s.event(&json!({"type":"reveal","node":"books","key":"absent"}))
            .is_err()
    );
    let mut invalid = source();
    invalid["jsx"] = json!(
        invalid["jsx"]
            .as_str()
            .unwrap()
            .replace("(_,i)=>i", "(_,i)=>i%40")
    );
    let digest = s.digest();
    assert!(
        s.replace(&build(&invalid))
            .unwrap_err()
            .contains("duplicate key")
    );
    assert_eq!(s.digest(), digest);
    assert_eq!(s.router.input.focus, "leaf26");
}

fn filterable_books() -> Surface {
    let mut src = source();
    src["initial"] = json!({"filters":0});
    src["jsx"] = json!(
        r#"
        function view(u){
          const rows=virtualize("books",Array.from({length:u.game.total??60},(_,i)=>i),40,3,
              n=><button id={"leaf"+n} class="row">{n}</button>,0)
          return <screen id="bag">
            <button id="filter" onPress="filter">Filter</button>
            <list id="books">{rows}</list>
          </screen>
        }
        function handle(e,s){
          if(e.action==="filter"){
            s.filters++
            emit("filtered")
          }
        }
    "#
    );
    from(&src)
}

#[test]
fn shrinking_virtual_window_fills_the_clamped_view_in_one_pass() {
    let mut s = filterable_books();
    tick(
        &mut s,
        1.,
        json!({"type":"scroll","node":"books","delta":1000}),
    );
    assert_eq!(s.windows["books"]["index"], 25);
    for (i, (total, first)) in [(8, 5), (3, 0), (0, 0), (60, 0)].into_iter().enumerate() {
        let before = s.vm.invocations;
        s.event(&json!({"type":"activate","node":"filter"}))
            .unwrap();
        s.update(
            &json!({"total":total}),
            s.view.clone(),
            (i + 2) as f32 * 16.,
            None,
        )
        .unwrap();
        assert_eq!(s.vm.invocations, before + 1);
        assert_eq!(s.state["filters"], i + 1);
        assert_eq!(s.router.input.focus, "filter");
        assert_eq!(s.windows["books"]["total"], total);
        assert_eq!(s.windows["books"]["index"], first);
        assert_eq!(s.tree.get("books").unwrap().scroll, (first * 40) as f32);
        for key in first..total.min(first + 3) {
            let item = s.item(&json!({"list":"books","key":key})).unwrap();
            assert_eq!(item["visible"], true);
            assert_eq!(item["delta"], 0.);
        }
        let commands = s.take_commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["name"], "filtered");
        let saved = s.snapshot();
        let windows = s.windows.clone();
        s.restore(&saved).unwrap();
        assert_eq!(s.windows, windows);
        assert!(s.take_commands().is_empty());
    }
}

#[test]
fn fractional_scroll_mounts_both_partial_rows_with_zero_overscan() {
    let mut s = filterable_books();
    let scroll = json!({"type":"scroll","node":"books","delta":20});
    tick(&mut s, 1., scroll.clone());
    assert!(s.tree.get("leaf0").unwrap().visible);
    assert!(s.tree.get("leaf3").unwrap().visible);
    assert!(s.tree.get("leaf4").is_none());
    tick(&mut s, 2., scroll);
    assert!(s.tree.get("leaf0").is_none());
    assert!(s.tree.get("leaf3").unwrap().visible);
    assert!(s.tree.get("leaf4").is_none());
}

#[test]
fn paired_device_contacts_retire_independently() {
    let mut s = new();
    let a = s.tree.get("a").unwrap().bounds.center();
    let b = s.tree.get("b").unwrap().bounds.center();
    tick(
        &mut s,
        1.,
        json!({"type":"touchstart","id":11,"x":a.x,"y":a.y}),
    );
    tick(
        &mut s,
        2.,
        json!({"type":"touchstart","id":12,"x":b.x,"y":b.y}),
    );
    assert_eq!(s.router.input.contacts.len(), 2);
    tick(&mut s, 3., json!({"type":"touchcancel","id":12}));
    assert_eq!(s.router.input.capture, "a");
    assert_eq!(s.router.input.drag, "a");
    tick(
        &mut s,
        4.,
        json!({"type":"touchend","id":11,"x":b.x,"y":b.y}),
    );
    assert!(s.router.input.contacts.is_empty());
    assert_eq!(s.state["count"], 1);
    tick(
        &mut s,
        5.,
        json!({"type":"touchstart","id":13,"x":b.x,"y":b.y}),
    );
    tick(&mut s, 6., json!({"type":"activate","node":"a"}));
    assert!(s.router.input.contacts.is_empty());
    assert_eq!(s.router.input.focus, "yes");
    assert!(
        s.router
            .trace
            .iter()
            .any(|e| e["kind"] == "cancel" && e["detail"]["pointer"] == "13")
    );
}

#[test]
fn composition_batches_text_without_triggering_shortcuts() {
    let src = json!({"jsx":r#"
        function view(u){return <screen><input id="writer" aria-label="Writer" value={u.state.text}
            onInput="write" onSubmit="submit"/><button id="other">Other</button></screen>}
        function handle(e,s){
          if(e.action==="write")s.text=e.detail.text
          if(e.action==="submit")s.final=e.detail.text
          if(e.action==="toggle")s.toggle=true
        }
    "#,"css":"input{width:360px;height:40px}button{height:40px}","initial":{"text":"Hi "},"hotKeys":{"j":"toggle"}});
    let mut s = from(&src);
    assert_eq!(s.router.input.focus, "writer");
    tick(&mut s, 1., json!({"type":"key","key":"j"}));
    assert_eq!(s.state["toggle"], Value::Null);
    tick(&mut s, 2., json!({"type":"composition","text":"ni"}));
    assert_eq!(s.tree.get("writer").unwrap().text, "Hi ni");
    assert_eq!(s.state["text"], "Hi ");
    for event in [
        json!({"type":"compositionend","text":"你"}),
        json!({"type":"text","text":"好!"}),
        json!({"type":"key","key":"Backspace"}),
        json!({"type":"key","key":"Enter"}),
    ] {
        assert!(s.event(&event).unwrap());
    }
    tick(&mut s, 3., Value::Null);
    assert_eq!(s.state["text"], "Hi 你好");
    assert_eq!(s.state["final"], s.state["text"]);
    tick(
        &mut s,
        4.,
        json!({"type":"composition","text":"unfinished"}),
    );
    tick(&mut s, 5., json!({"type":"tab"}));
    assert!(s.router.input.composing.is_empty());
    tick(&mut s, 6., json!({"type":"key","key":"j"}));
    assert_eq!(s.state["toggle"], true);
}
