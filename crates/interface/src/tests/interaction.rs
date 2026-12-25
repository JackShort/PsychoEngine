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

/// Numbers that look random and are the same every time.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851f42d4c957f2d).wrapping_add(0x14057b7ef767814f);
        ((self.0 >> 33) % sides as u64) as usize
    }
    fn pick<'a, T: ?Sized>(&mut self, list: &[&'a T]) -> &'a T {
        list[self.roll(list.len())]
    }
}
fn busy() -> Value {
    json!({"jsx":r#"
      const KINDS=["ore","rope","lamp"]
      const label=(kind,n)=>kind+" "+n
      function Row(p){return <button id={"row"+p.n} class={p.n===p.chosen?"row chosen":"row"} disabled={p.n%7===3}
        draggable dropTarget onDrop="drop" onPress="pick"><text>{label(KINDS[p.n%3],p.n)}</text><text class="far">x</text></button>}
      function Book(p,u){return virtualize("books",Array.from({length:40},(_,i)=>i),20,4,n=><button id={"book"+n} class="book">{n}</button>)}
      function view(u){
        const s=u.state,g=u.game
        return <screen id="all">
          <panel id="top"><text id="count" stringKey="count">{s.count}</text><heading id="lead">{"Lead "+(g.lead??"none")}</heading>
            {s.focusShown&&<status id="where">{u.focus}</status>}
            <text id="mixed">Hold <span class="hot">{s.count}</span> of <span>{g.total}</span></text></panel>
          <panel id="box">{Array.from({length:g.rows},(_,n)=><Row n={n} chosen={s.chosen}/>)}</panel>
          <list id="books">{s.books&&<Book/>}</list>
          <input id="name" value={s.name} onInput="name" placeholder="Name"/>
          <textarea id="notes" onInput="notes"/>
          <select id="hue" value={s.hue} onChange="hue"><option value="red">Red</option><option value="blue">Blue</option></select>
          <tabs id="parts" value={s.part} onChange="part"><tablist id="partlist"><tab id="one" value="1">One</tab><tab id="two" value="2">Two</tab></tablist>
            <tabpanel id="p1" value="1"><text id="inner1">First</text></tabpanel><tabpanel id="p2" value="2"><button id="inner2">Second</button></tabpanel></tabs>
          <slider id="level" aria-label="Level" min={0} max={10} step={1} value={s.level} onChange="level"/>
          {g.pulse&&<panel id="pulse"><text>Beat</text></panel>}
          {s.twin&&<text id="row1">Twin</text>}
          {s.ask&&<dialog id="ask" modal><button id="yes" onPress="confirm">Yes</button><text>{s.name}</text></dialog>}
        </screen>}
      function handle(e,s,u){
        if(e.action==="pick"){s.count++;s.chosen=+e.current.slice(3)||0;if(s.chosen%5===4)s.ask=true}
        if(e.action==="confirm"){s.ask=false;emit("take")}
        if(e.action==="name")s.name=e.detail.text
        if(e.action==="hue")s.hue=e.detail.value
        if(e.action==="part")s.part=e.detail.value
        if(e.action==="level")s.level=e.detail.value
        if(e.action==="drop")s.count+=2
        if(e.action==="notes")local("notes",{length:0}).length=e.detail.text.length
      }"#,
    "initial":{"count":0,"chosen":2,"name":"Ada","hue":"red","part":"1","level":3,"ask":false,"books":false,"focusShown":false,"twin":false},
    "strings":{"en":{"count":"Count"},"es":{"count":"Cuenta"}},
    "themes":{"night":{"--ink":"#112233"},"day":{"--ink":"#ddeeff"}},
    "css":r#"
      screen{flex-direction:column;gap:4px;padding:6px;color:var(--ink,#ffffff)}
      #top{gap:6px;opacity:0.9} .hot{color:#ff8800;font-size:20px}
      #box{flex-direction:column;height:120px;width:300px;overflow:scroll;flex-shrink:0;transform:translate(3px,2px)}
      .row{height:24px;flex-shrink:0;background:#222222;transition:background 100ms linear;justify-content:space-between}
      .row:hover{background:#445566} .row:focus{background:#665544} .row:active{color:#ff0000} .row:disabled{opacity:0.5}
      .chosen{z-index:2;transform:scale(1.1)} .row:hover .far{color:#00ff00} .far{color:#888888}
      #books{flex-direction:column;height:80px;overflow:auto;flex-shrink:0} .book{height:20px;flex-shrink:0}
      input,textarea,select,slider{height:28px;width:200px;flex-shrink:0} textarea{height:50px}
      @keyframes beat{from{opacity:0.2}to{opacity:1}} #pulse{width:60px;height:20px;animation:beat 400ms linear infinite alternate}
      dialog{position:absolute;inset:40px;background:#334455}
      @media(max-width:660px){#top{flex-direction:column} .far{display:none}}"#})
}

/// Whatever happens in between: what an interface kept is what it would make from nothing. The
/// tests compile a check of that into every frame. This makes them many and different.
#[test]
fn what_is_kept_between_frames_is_what_a_run_from_nothing_makes() {
    for seed in 0..4 {
        let mut dice = Dice(seed * 77 + 5);
        let mut s = Surface::load(&build(&busy())).unwrap();
        let mut game = json!({"rows":12,"lead":"Bo","total":9,"pulse":false,"spare":0});
        let mut view = Viewport { size: [700., 640.], ..Default::default() };
        let (mut time, mut save, mut list) = (0., None, Elements::default());
        let mut atlas = draw::Atlas::from_package(&s.package).unwrap();
        let mut short = 0;
        for _ in 0..180 {
            let some = |dice: &mut Dice| match dice.roll(5) {
                0 => dice.pick(&["name", "notes", "hue", "one", "two", "level", "yes", "inner2", "books", "box"]).to_string(),
                1 => format!("book{}", dice.roll(12)),
                _ => format!("row{}", dice.roll(14)),
            };
            let at = |dice: &mut Dice| (dice.roll(330) as f32, dice.roll(520) as f32);
            for _ in 0..dice.roll(3) {
                let ((x, y), node) = (at(&mut dice), some(&mut dice));
                let event = match dice.roll(16) {
                    0..=3 => json!({"type":"scroll","node":dice.pick(&["box","box","books","notes"]),"delta":dice.roll(90) as i32 - 40}),
                    4..=5 => json!({"type":"pointermove","x":x,"y":y}),
                    6 => json!({"type":"pointerdown","x":x,"y":y,"button":0}),
                    7 => json!({"type":"pointerup","x":x,"y":y,"button":0}),
                    8 => json!({"type":"wheel","x":x,"y":y,"delta":dice.roll(60) as i32 - 30}),
                    9 => json!({"type":"activate","node":node}),
                    10 => json!({"type":"focus","node":node}),
                    11 => json!({"type":"tab","reverse":dice.roll(2) == 0}),
                    12 => json!({"type":"key","key":dice.pick(&["ArrowDown","ArrowUp","Enter","Escape","ArrowRight","Backspace"])}),
                    13 => json!({"type":"text","text":dice.pick(&["a","é","🚀"])}),
                    14 => json!({"type":"composition","text":dice.pick(&["ni","", "ho"])}),
                    _ => match dice.roll(3) {
                        0 => json!({"type":"push","screen":{"tag":"dialog","props":{"id":format!("note{}", dice.roll(1 << 30))},"children":[],"text":"Note"}}),
                        _ => json!({"type":"pop"}),
                    },
                };
                // Many cannot be done just now.
                let _ = s.event(&event);
            }
            match dice.roll(24) {
                0 => game["rows"] = json!(6 + dice.roll(8)),
                1 | 2 => game["total"] = json!(dice.roll(5)),
                3 => game["pulse"] = json!(dice.roll(2) == 0),
                4 => game["spare"] = json!(dice.roll(100)),
                5 => {
                    game.as_object_mut().unwrap().remove("lead");
                }
                6 => game["lead"] = json!(dice.pick(&["Bo", "Cy"])),
                7 => view.size = [600. + dice.roll(3) as f32 * 50., 640.],
                8 => view.locale = dice.pick(&["es", "en", "de"]).to_string(),
                9 => view.theme = dice.pick(&["day", "night"]).to_string(),
                10 => view.screen_reader = dice.roll(2) == 0,
                11 => view.reduced_motion = dice.roll(2) == 0,
                12 => save = Some(s.snapshot()),
                13 => {
                    if let Some(save) = &save {
                        s.restore(save).unwrap();
                    }
                }
                14 => {
                    let mut next = busy();
                    if dice.roll(2) == 0 {
                        next["css"] = json!(next["css"].as_str().unwrap().replace("24px", "26px"));
                    }
                    s.replace(&build(&next)).unwrap();
                    atlas = draw::Atlas::from_package(&s.package).unwrap();
                }
                15 if s.can_rollback() => {
                    s.rollback("test".into());
                    atlas = draw::Atlas::from_package(&s.package).unwrap();
                }
                16 => {
                    let key = dice.pick(&["books", "focusShown"]);
                    let mut changed = s.snapshot();
                    changed["state"][key] = json!(changed["state"][key] == false);
                    s.restore(&changed).unwrap();
                }
                17 => {
                    // Two elements with the same name are an error, and then all goes on.
                    let good = s.snapshot();
                    let mut bad = good.clone();
                    bad["state"]["twin"] = json!(true);
                    assert!(s.restore(&bad).unwrap_err().contains("row1"));
                    s.restore(&good).unwrap();
                }
                _ => {}
            }
            time += [0., 16., 16., 50., 700.][dice.roll(5)];
            let (views, steps) = (s.vm.invocations, s.tree.version);
            s.update(&game, view.clone(), time, None).unwrap();
            short += usize::from(s.vm.invocations == views && s.tree.version > steps);
            list = s.tree.elements(&list);
            assert_eq!(*list, *s.tree.elements(&Elements::default()));
            atlas.prepare(&s).unwrap();
            let mut new = draw::Atlas::from_package(&s.package).unwrap();
            new.prepare(&s).unwrap();
            // Glyphs may lie elsewhere in the atlas.
            let places = |a: &draw::Atlas| a.quads.iter().map(|q| q[0]).collect::<Vec<_>>();
            assert_eq!(places(&atlas), places(&new));
            s.take_commands();
        }
        assert!((20..150).contains(&short), "seed {seed}: {short} new trees without a run of the view");
    }
}

/// A handler can change more than the state. Then the view has to run, and else it does not.
#[test]
fn the_view_runs_again_only_after_a_handler_that_changed_something() {
    let run = |outside: &str, body: &str| {
        let mut s = from(&json!({"jsx":format!(r#"{outside}
          function view(u){{return <screen><panel id="box"><button id="a">{{show(u)}}</button><button id="b">B</button></panel></screen>}}
          function handle(e,s,u){{if(e.kind==="scroll"){{{body}}}}}"#),
          "initial":{"n":1,"list":[1,2],"deep":{"a":{"x":1},"b":{"x":1}},"none":{}},
          "css":"#box{flex-direction:column;height:50px;overflow:scroll}button{height:40px;flex-shrink:0}"}));
        // The second scroll meets a view that ran with nothing else going on.
        for i in 1..4 {
            tick(&mut s, i as f32, Value::Null);
        }
        let before = s.vm.invocations;
        tick(&mut s, 5., json!({"type":"scroll","node":"box","delta":7}));
        assert_eq!(s.tree.get("box").unwrap().scroll, 7.);
        s.vm.invocations - before
    };
    let show = "function show(u){return u.state.n}";
    for (outside, body) in [
        (show, ""),
        (show, "s.n+=0"),
        (show, "return {...s}"),
        (show, "emit('beep')"),
        ("const TABLE={rows:[{a:1}],f(x){return x}};const twice=x=>x*2;function show(u){return twice(TABLE.rows[0].a)}", "TABLE.f(3)"),
        ("const LIST=Object.freeze([1,2,3].map(x=>({x})));let last=null;function show(u){return LIST[1].x}", "last=null"),
        ("function show(u){return u.state.list.map(x=>x*2).join()}", "const {n}=s; void n"),
    ] {
        assert_eq!(run(outside, body), 0, "{outside} {body}");
    }
    for (outside, body) in [
        (show, "s.n++"),
        ("function show(u){return u.scroll.box||0}", ""),
        ("function show(u){return JSON.stringify(u.events)}", ""),
        ("let n=0;function show(u){return n}", "n++"),
        ("const c={n:0};function show(u){return c.n}", "c.n++"),
        ("const c={list:[1]};function show(u){return c.list.length}", "c.list.push(2)"),
        ("const c=[1];function show(u){return c.extra||0}", "c.extra=4"),
        ("const c=(()=>{let n=0;return {up(){n++},get:()=>n}})();function show(u){return c.get()}", "c.up()"),
        ("const c=new Map();function show(u){return c.size}", "c.set(1,2)"),
        ("const c=[1,2,3].values();function show(u){return c.next().value}", "c.next()"),
        ("const c=/a/g;function show(u){return c.lastIndex}", "c.test('aa')"),
        ("const c={get n(){return 1}};function show(u){return c.n}", ""),
        ("class Count{static n=0};function show(u){return Count.n}", "Count.n++"),
        ("function show(u){return show.n||0}", "show.n=3"),
        ("function show(u){return u.extra||0}", "u.extra=3"),
        ("function show(u){return u.focus}", "u.focus='x'"),
        ("function show(u){return u.focus}", "delete u.focus;u.focus='x'"),
        ("function show(u){return typeof u.focus}", "delete u.focus"),
        ("function show(u){return u.game.tick>=0?u.game.tick:1}", "u.game.tick=900"),
        ("function show(u){return u.game.more||0}", "u.game.more=900"),
        ("function show(u){return u.state.list.sum||0}", "s.list.sum=3"),
        ("function show(u){return u.state.deep.a===u.state.deep.b?1:0}", "s.deep.b=s.deep.a"),
        ("function show(u){return Object.isFrozen(u.state)?1:0}", "Object.freeze(s)"),
        ("function show(u){return u.state.none.size===undefined?1:0}", "s.none=new Map()"),
        ("function show(u){return Object.keys(u.state).join()}", "const n=s.n;delete s.n;s.n=n"),
        ("function show(u){return 1/u.state.n}", "s.n=-0"),
        ("const O=Object;const c={};function show(u){return c.n||0}", "O.assign(c,{n:2})"),
        ("function show(u){return ui.focus}", "ui={...ui,focus:'me'}"),
        ("function show(u){return Object.keys(__windows).length}", ""),
        ("const c={f:()=>1};function show(u){return c.f()}", "c.f=()=>2"),
    ] {
        assert!(run(outside, body) > 0, "{outside} {body}");
    }
}

/// A game keeps far more in its state than its interface shows. The view depends on just the
/// fields of the state that it read. In tests each view that did not run is also compared with one that does.
#[test]
fn the_view_runs_again_only_for_the_fields_of_the_state_that_it_read() {
    let runs = |view: &str, states: &[Value]| -> Vec<u64> {
        let mut s = Surface::load(&build(&json!({"jsx":format!(r#"{view}
          function view(u){{return <screen><panel id="box"><button id="a">{{show(u.game.state)}}</button><button id="b">B</button></panel></screen>}}
          function handle(e,s,u){{if(e.kind==="scroll")on(u.game.state,s)}}"#),
          "initial":{},"css":"#box{flex-direction:column;height:50px;overflow:scroll}button{height:40px;flex-shrink:0}"}))).unwrap();
        let mut frame = |i: usize, state: &Value| {
            if state == "scroll" {
                s.event(&json!({"type":"scroll","node":"box","delta":1})).unwrap();
                return 0;
            }
            let before = s.vm.invocations;
            s.update(&json!({"tick":i,"state":state}), Viewport::default(), i as f32, None).unwrap();
            s.vm.invocations - before
        };
        // Focus and layout settle first.
        for i in 0..3 {
            frame(i, &states[0]);
        }
        let mut last = states[0].clone();
        states[1..].iter().enumerate().map(|(i, state)| {
            if state == "scroll" {
                frame(0, state);
            } else {
                last = state.clone();
            }
            frame(i + 3, &last)
        }).collect()
    };
    let one = json!({"n":1,"list":[1,2],"deep":{"x":1}});
    let with = |key: &str, v: Value| {
        let mut state = one.clone();
        state[key] = v;
        state
    };
    let reads = "function show(g){return g.n+g.list.length};function on(g){void g.deep.x}";
    let states = [one.clone(), with("deep", json!({"x":2})), with("deep", json!(null)), with("n", json!(2)), with("n", json!(2)), one.clone(), one.clone(), with("list", json!([3]))];
    assert_eq!(runs(reads, &states), [0, 0, 1, 0, 1, 0, 1]);
    // A field that was not there could not be read, and one that leaves is no longer.
    let missing = "function show(g){return typeof g.later};function on(){}";
    assert_eq!(runs(missing, &[one.clone(), with("later", json!(1)), with("later", json!(1)), one.clone()]), [1, 0, 1]);
    // What looks at all of them depends on all.
    for all in ["JSON.stringify(g)", "Object.values(g).length", "({...g}).n", "Object.entries(g).join()", "Object.assign({},g).n", "(()=>{let t='';for(const k in g)t+=g[k];return t})()",
        // It can't read fields one at a time, so the engine hands it the state in one piece.
        "JSON.stringify(structuredClone(g))", "structuredClone(g).n"] {
        let view = format!("function show(g){{return {all}}};function on(){{}}");
        assert_eq!(runs(&view, &[one.clone(), one.clone(), with("deep", json!({"x":2}))]), [0, 1], "{all}");
    }
    // The names alone tell nothing about what is in them.
    assert_eq!(runs("function show(g){return Object.keys(g).join()};function on(){}", &[one.clone(), with("n", json!(2))]), [0]);
    // A frozen state can still be read, as often as the view likes.
    let frozen = "function show(g){Object.freeze(g);return g.n+g.n+g.list[1]+(Object.isFrozen(g)?'':'!')};function on(){}";
    assert_eq!(runs(frozen, &[one.clone(), with("deep", json!(0)), with("n", json!(5))]), [0, 1]);
    // The state can be something else than a record, and become one.
    let any = "function show(g){return JSON.stringify(g??null)};function on(){}";
    assert_eq!(runs(any, &[json!(null), json!(null), one.clone(), json!([1]), json!([1]), json!(4)]), [0, 1, 1, 0, 1]);
    // Handlers read the state, or write into the copy that this frame has of it. The next frame
    // has a new one, so the view runs then as well.
    for (on, again) in [("void g.deep.x", 0), ("void g", 0), ("void Object.keys(g)", 0), ("g.n=5", 1), ("g.n=g.n+1", 1), ("g.more=1", 1), ("delete g.deep", 1), ("Object.freeze(g)", 1), ("g.list.push(3)", 1), ("s.kept=g.list", 1)] {
        let view = format!("function show(g){{return g.n}};function on(g,s){{{on}}}");
        assert_eq!(runs(&view, &[one.clone(), json!("scroll"), one.clone(), one.clone()]), [again, again, 0], "{on}");
    }
}
