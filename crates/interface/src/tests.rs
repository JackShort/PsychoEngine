use super::*;
mod atlas;
mod caps;
mod dragging;
mod example;
mod groups;
mod interaction;
mod opening;
mod paint;
mod panels;
mod reader;
mod rich;
mod select;
mod settings;
mod text_area;
mod text_field;
mod xr_ui;
fn source() -> Value {
    json!({"jsx":r#"
function Item(p){return <button id={p.id} class="item" draggable={p.take} onDrop="take" onPress="select">{p.children}</button>}
function view(u){
 const list=virtualize("books",Array.from({length:60},(_,i)=>i),40,3,(n)=><button id={"leaf"+n} class="row">{n}</button>)
 return <screen id="bag"><text id="count" stringKey="count">{u.state.count}</text>
   <panel id="grid"><Item id="a" take>Alpha</Item><Item id="b" take={false}>Beta</Item></panel>
   <list id="books">{list}</list>
   <input id="notes" onInput="write"/>
   {u.state.ask&&<dialog id="ask"><button id="yes" onPress="confirm">Confirm</button></dialog>}
   </screen>
}
function handle(e,s) {
 if(e.action==="select")s.ask=true
 if(e.action==="confirm"){s.ask=false;emit("take")}
 if(e.action==="take")s.count++
 if(e.action==="write")s.text=e.detail.text
}
"#,
"initial":{"ask":false,"count":0},
"strings":{"es":{"count":"Equipo completo"}},
"css":r#"
screen{flex-direction:column;padding:20px;gap:8px;background:#181e20}
#grid{display:grid;grid-template-columns:repeat(2,1fr);gap:12px;width:100%;height:70px}
.item{background:#292929;color:white}
button:focus{background:#0f665e}
#books{overflow:scroll;flex-direction:column;height:120px;flex-shrink:0}
.row{height:40px;flex-shrink:0}
input{height:32px}
dialog{position:absolute;inset:20px;background:#24475a;padding:15px}
@media(max-width:660px){#grid{height:50px}}
"#})
}
fn build(src: &Value) -> Vec<u8> {
    package::compiler::build(src, |_| unreachable!(), |_| unreachable!()).unwrap()
}
fn tick(s: &mut Surface, n: f32, e: Value) {
    let v = s.view.clone();
    if !e.is_null() {
        s.event(&e).unwrap();
    }
    s.update(&json!({"tick":n}), v, n * 16., None).unwrap();
}
fn new() -> Surface {
    let mut s = Surface::load(&build(&source())).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
#[test]
fn focus_popup_and_restore() {
    let mut s = new();
    assert_eq!(s.router.input.focus, "a");
    tick(&mut s, 1., json!({"type":"key","key":"Tab"}));
    assert_eq!(s.router.input.focus, "b");
    tick(&mut s, 2., json!({"type":"key","key":"Enter"}));
    assert_eq!(s.router.input.focus, "yes");
    assert_eq!(s.tree.tabs().len(), 1);
    let save = s.snapshot();
    tick(&mut s, 3., json!({"type":"gamepad","key":"Accept"}));
    assert_eq!(s.router.input.focus, "b");
    let sig = s.digest();
    let out = s.take_commands();
    assert_eq!(out[0]["name"], "take");
    s.restore(&save).unwrap();
    tick(&mut s, 3., json!({"type":"gamepad","key":"Accept"}));
    assert_eq!(s.digest(), sig);
    assert_eq!(s.take_commands(), out);
}
#[test]
fn grid_touch_drag_and_reload() {
    let mut s = new();
    let a = s.tree.get("a").unwrap().bounds;
    let b = s.tree.get("b").unwrap().bounds;
    assert!(a.width > 550. && a.height == 70. && b.x > a.width);
    tick(
        &mut s,
        1.,
        json!({"type":"touchstart","x":a.center().x,"y":a.center().y}),
    );
    assert_eq!(s.router.input.drag, "a");
    tick(
        &mut s,
        2.,
        json!({"type":"touchend","x":b.center().x,"y":b.center().y}),
    );
    assert_eq!(s.state["count"], 1);
    let mut src = source();
    src["css"] = json!(src["css"].as_str().unwrap().replace("#292929", "#936547"));
    let before = s.digest();
    s.replace(&build(&src)).unwrap();
    assert_eq!(s.digest(), before);
    let revision = s.revision;
    src["css"] = json!("screen{display:noSuchMode}");
    assert!(s.replace(&build(&src)).is_err());
    assert_eq!(s.digest(), before);
    assert_eq!(s.revision, revision);
}
#[test]
fn virtualized_scroll_localize_and_type() {
    let mut s = new();
    assert_eq!(s.windows["books"]["from"], 0);
    assert!(s.tree.get("leaf25").is_none());
    tick(
        &mut s,
        1.,
        json!({"type":"scroll","node":"books","delta":1000}),
    );
    assert!(s.tree.get("leaf25").unwrap().visible);
    assert!(s.tree.get("leaf1").is_none());
    tick(&mut s, 2., json!({"type":"focus","node":"notes"}));
    tick(&mut s, 3., json!({"type":"compositionend","text":"Líneas"}));
    assert_eq!(s.state["text"], "Líneas");
    s.view.locale = "es".into();
    s.view.size = [620., 500.];
    tick(&mut s, 4., Value::Null);
    assert_eq!(s.tree.get("count").unwrap().text, "Equipo completo");
    assert_eq!(s.tree.get("a").unwrap().bounds.height, 50.);
    assert!(
        s.inspect(0, 80, false)["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == "leaf25")
    );
}
#[test]
fn top_level_fragments_ignore_empty_labels_and_gradient_has_two_stops() {
    let src = json!({"jsx":r#"
function Hud(p){return <><button id="back" onPress="go">Back</button>{p.note && <text>{p.note}</text>}</>}
function view(v){return <><screen id="game"/><Hud note={v.game.note}/></>}
"#,"css":"screen{background:linear-gradient(to right,#000000ee,#00000000)}"});
    let mut s = Surface::load(&build(&src)).unwrap();
    s.update(&json!({"note":""}), s.view.clone(), 0., None)
        .unwrap();
    let paint = &s.tree.get("game").unwrap().paint;
    assert_eq!(paint.gradient.unwrap().degrees, 90.);
    assert_eq!(paint.gradient.unwrap().end[3], 0.);
    assert!(s.tree.get("back").unwrap().visible);
}
#[test]
fn world_anchor_crosses_the_camera_plane_without_poisoning_the_tree() {
    let source = json!({
       "jsx":r#"function view(u){return <screen id="root"><button id="flag" world={u.game.anchor} meters={1.1}><text id="label">Away</text></button><button id="stable">Map</button></screen>}
    function handle(e,s){}"#,
       "css":"#flag{width:120px;height:48px}"
    });
    let mut s = Surface::load(&build(&source)).unwrap();
    let lens = glam::Mat4::perspective_rh(0.9, 16. / 9., 0.05, 100.).to_cols_array();
    for (i, (point, visible)) in [
        ([0., 0., -3.], true),
        ([93., 2., 5.], false),
        ([93., 2., 0.], false),
        ([93., 2., -0.01], false),
        ([1e6, 1., -0.15], false),
        ([0., 0., -3.], true),
    ]
    .into_iter()
    .enumerate()
    {
        s.update(
            &json!({"anchor":point}),
            s.view.clone(),
            i as f32 * 16.,
            Some(lens),
        )
        .unwrap();
        assert_eq!(s.tree.get("flag").unwrap().visible, visible);
        assert_eq!(s.tree.get("label").unwrap().visible, visible);
        assert!(s.tree.get("stable").unwrap().visible);
        assert!(s.tree.get("flag").unwrap().bounds.x.is_finite());
    }
}

#[test]
fn fragment_caption_uses_intrinsic_size_without_shrinking_its_screen() {
    let source = json!({
        "jsx":r#"
function Overlay(p){return <><button id="pause">II</button>
    {!!p.label && <text id="caption">{p.label}</text>}</>}
function view(u){return <><screen id="play"/><Overlay label={u.game.caption}/></>}
"#,
        "css":r#"
#caption{position:absolute;bottom:14%;left:50%;transform:translateX(-50%);padding:6px 14px;max-width:90%;font-size:17px}
#pause{position:absolute;right:24px;top:24px;width:44px;height:44px}
"#
    });
    let mut surface = Surface::load(&build(&source)).unwrap();
    for (i, (w, h, label)) in [
        (800., 454., "Shot released"),
        (344., 700., "Checkpoint"),
        (800., 454., ""),
    ]
    .into_iter()
    .enumerate()
    {
        surface.view.size = [w, h];
        surface
            .update(
                &json!({"caption":label}),
                surface.view.clone(),
                i as f32 * 16.,
                None,
            )
            .unwrap();
        let screen = surface.tree.get("play").unwrap().bounds;
        assert_eq!((screen.width, screen.height), (w, h));
        let pause = surface.tree.get("pause").unwrap().bounds;
        assert_eq!(
            (pause.x, pause.y, pause.width, pause.height),
            (w - 68., 24., 44., 44.)
        );
        if label.is_empty() {
            assert!(surface.tree.get("caption").is_none());
            continue;
        }
        let box2 = surface.tree.get("caption").unwrap().bounds;
        assert!(
            (50.0..250.0).contains(&box2.width),
            "caption width {}",
            box2.width
        );
        assert!(
            (23.0..65.0).contains(&box2.height),
            "caption height {}",
            box2.height
        );
        assert!((box2.center().x - w * 0.5).abs() <= 1.);
        assert!((box2.y + box2.height - h * 0.86).abs() <= 1.);
    }
}

#[test]
fn a_subtitle_shows_in_the_language_of_the_reader() {
    let source = json!({"jsx":"function view(u){return <screen id=\"play\"><text id=\"line\">{u.game.caption||\"-\"}</text></screen>}","css":""});
    let mut p: world::Project = serde_json::from_value(json!({
        "game":{"schema":1,"scene":"stage","id":"talk","name":"Talk","seed":1,"tickLimit":100,"rules":"logic",
            "environment":{},"terrain":{"form":"void"},"play":{}},
        "scripts":{"logic":"return {step(f){return f.tick===1?{sequence:{play:'talk'}}:{}}}"},
        "scene":{"schema":1,"scene":"stage","entities":[
            {"id":"cam","name":"Camera","components":{"Transform":{"translation":[0,2,6]},"Camera":{"target":[0,1,0],"fov":50}}}]}
    }))
    .unwrap();
    p.game.play.as_mut().unwrap().sequences.insert("talk".into(), json!({"version":1,"fps":[60,1],
        "shots":[{"id":"a","range":[0,30],"camera":"cam"}],
        "subtitles":[{"range":[10,20],"text":{"en":"Hello.","de":"Hallo."}}]}));
    p.validate().unwrap();
    let mut run = world::Run::new(&p, &world::cook_rules(&p.scripts["logic"]).unwrap(), 1, 0).unwrap();
    let mut surface = Surface::load(&build(&source)).unwrap();
    let heard = json!({"en":"A bell","de":"Eine Glocke"});
    for tick in 1..40 {
        run.step().unwrap();
        for (i, (locale, said, bell)) in [("de-AT", "Hallo.", "Eine Glocke"), ("", "Hello.", "A bell")].into_iter().enumerate() {
            let view = Viewport { locale: locale.into(), ..Default::default() };
            let shows = (12..22).contains(&tick);
            let at = (tick * 2 + i) as f32 * 8.;
            for (caption, quiet) in [(json!(""), "-"), (json!("Wind"), "Wind"), (heard.clone(), bell)] {
                let mut model = json!({"phase":"playing","caption":caption});
                let wanted = if shows { said } else { quiet };
                // As the players hand it over, and as a tool that brings the state itself.
                surface.update_with_world(&model, &run, view.clone(), at, None).unwrap();
                assert_eq!(surface.tree.get("line").unwrap().text, wanted, "tick {tick} {locale}");
                bind_world(&mut model, &run);
                surface.update(&model, view.clone(), at, None).unwrap();
                assert_eq!(surface.tree.get("line").unwrap().text, wanted, "tick {tick} {locale}");
            }
        }
    }
}

#[test]
fn idle_ui_skips_vm_layout_and_draw_list_while_preserving_hover_and_animations() {
    let source = json!({
        "jsx": r#"
function view(u) {
    const h = u.game.hud || {}
    return <screen id="hud">
        <button id="go" class={u.game.phase === "playing" ? "live" : "idle"}>{h.label || "Ready"}</button>
        {u.game.banner && <text id="banner">{u.game.banner}</text>}
    </screen>
}
"#,
        "css": r#"
@keyframes intro { from { opacity: 0; } to { opacity: 1; } }
#hud { animation: intro 200ms linear forwards; }
button { color: #ffffff; background: #111111; padding: 8px 12px; }
button:hover { background: #444444; }
"#
    });
    let mut s = Surface::load(&build(&source)).unwrap();
    let mut atlas = draw::Atlas::default();
    let view = Viewport::default();

    // Frame 0: initial mount (t=0, animation active)
    s.update(
        &json!({"phase":"playing","tick":1,"state":{"huge":1},"hud":{"label":"Go"}}),
        view.clone(),
        0.,
        None,
    )
    .unwrap();
    atlas.prepare(&s).unwrap();
    let vm0 = s.vm.invocations;
    let tv0 = s.tree.version;
    let dv0 = atlas.draw_version;
    assert!(s.tree.get("hud").unwrap().alpha < 0.05);

    // Frame 1 (t=100ms): unread `tick` and `state` change; VM skips, animation still resolves!
    s.update(
        &json!({"phase":"playing","tick":2,"state":{"huge":2},"hud":{"label":"Go"}}),
        view.clone(),
        100.,
        None,
    )
    .unwrap();
    atlas.prepare(&s).unwrap();
    assert_eq!(s.vm.invocations, vm0, "unread tick/state must not re-run UI VM");
    assert!(s.tree.version > tv0, "active animation must still re-resolve layout");
    assert!(atlas.draw_version > dv0, "animated tree must rebuild draw list");
    assert!((s.tree.get("hud").unwrap().alpha - 0.5).abs() < 0.05);

    // Frame 2 (t=250ms): animation crosses completion -> resolves one final time to alpha=1.0.
    // Note: when #go became visible at t=100ms, reconcile() focused it, so Frame 2 observes the focus change once.
    s.update(
        &json!({"phase":"playing","tick":3,"state":{"huge":3},"hud":{"label":"Go"}}),
        view.clone(),
        250.,
        None,
    )
    .unwrap();
    atlas.prepare(&s).unwrap();
    assert!((s.tree.get("hud").unwrap().alpha - 1.0).abs() < 1e-4);
    let vm_settled = s.vm.invocations;
    let tv_settled = s.tree.version;
    let dv_settled = atlas.draw_version;

    // Frame 3 (t=300ms): completely idle (animation settled, only unread tick/state change)
    s.update(
        &json!({"phase":"playing","tick":4,"state":{"huge":4},"hud":{"label":"Go"}}),
        view.clone(),
        300.,
        None,
    )
    .unwrap();
    atlas.prepare(&s).unwrap();
    assert_eq!(s.vm.invocations, vm_settled, "idle frame must skip VM");
    assert_eq!(s.tree.version, tv_settled, "settled idle frame must skip layout");
    assert_eq!(atlas.draw_version, dv_settled, "unchanged tree must reuse cached draw list");

    // Frame 4: pointer hover over #go must invalidate layout & draw list even if JSX is identical
    let c = s.tree.get("go").unwrap().bounds.center();
    s.event(&json!({"type":"pointermove","x":c.x,"y":c.y})).unwrap();
    s.update(
        &json!({"phase":"playing","tick":5,"state":{"huge":5},"hud":{"label":"Go"}}),
        view.clone(),
        316.,
        None,
    )
    .unwrap();
    atlas.prepare(&s).unwrap();
    assert!(s.tree.version > tv_settled, "hover change must re-resolve :hover CSS");
    assert!(atlas.draw_version > dv_settled, "hover change must rebuild draw list");
    assert!(s.tree.get("go").unwrap().paint.bg[0] > 0.2);

    // Frame 5: a previously absent key (`banner`) appearing must invalidate the VM cache
    let vm_before_banner = s.vm.invocations;
    s.update(
        &json!({"phase":"playing","tick":6,"state":{"huge":6},"hud":{"label":"Go"},"banner":"Alert"}),
        view.clone(),
        332.,
        None,
    )
    .unwrap();
    assert!(s.vm.invocations > vm_before_banner, "new key must re-run UI VM");
    assert_eq!(s.tree.get("banner").unwrap().text, "Alert");

    // Frame 6: a read key (`hud.label`) changing must invalidate the VM cache
    let vm_before_label = s.vm.invocations;
    s.update(
        &json!({"phase":"playing","tick":7,"state":{"huge":7},"hud":{"label":"Next"},"banner":"Alert"}),
        view,
        348.,
        None,
    )
    .unwrap();
    assert!(s.vm.invocations > vm_before_label, "changed read key must re-run UI VM");
    assert_eq!(s.tree.get("go").unwrap().text, "Next");
}

/// Every reuse of a kept style is also compared with a new one in the tests of
/// this crate, so this one only has to show which elements get a new style.
#[test]
fn elements_keep_their_style_until_something_it_rests_on_changes() {
    let source = json!({
        "jsx": r#"
function view(u) {
    const g = u.game
    return <screen id="hud" class={g.tone}>
        <panel id="box" style={{left: g.x, color: g.ink}}><button id="go"><text id="label">Go</text></button></panel>
        <text id="count">{g.n}</text>
        <panel id="bar" style={{width: g.n}}/>
    </screen>
}
"#,
        "css": r#"
#hud { color: #ffffff; }
#box { transition: left 100ms linear; }
#bar { position: absolute; height: 4px; }
button:hover text { color: #ff0000; }
#hud.dark { color: #333333; }
@media(max-width:600px) { #label { font-size: 9px; } }
"#
    });
    let mut s = Surface::load(&build(&source)).unwrap();
    let mut model = json!({"tone": "light", "x": 0, "n": 1, "ink": "#ffffff"});
    let mut view = Viewport::default();
    let mut time = 0.;
    // The elements with a new style after one more frame.
    let mut frame = |s: &mut Surface, model: &Value, view: &Viewport, ms: f32| {
        let before = s.tree.nodes.iter().map(|n| (n.id.clone(), n.style.clone())).collect::<Map<_, _>>();
        time += ms;
        s.update(model, view.clone(), time, None).unwrap();
        let fresh = |n: &&tree::Node| before.get(&n.id).is_none_or(|old| !std::rc::Rc::ptr_eq(old, &n.style));
        s.tree.nodes.iter().filter(fresh).map(|n| n.id.clone()).collect::<Vec<_>>().join(" ")
    };
    let all = "hud box go label count bar";
    assert_eq!(frame(&mut s, &model, &view, 0.), all);
    // Another text and another inline width leave the rest alone.
    model["n"] = json!(2);
    assert_eq!(frame(&mut s, &model, &view, 16.), "bar");
    assert_eq!(s.tree.get("count").unwrap().text, "2");
    // A transition works out its own element until it is over, but not the
    // elements in it, which inherit nothing of what moves.
    model["x"] = json!(100);
    for left in ["0", "50", "100"] {
        assert_eq!(frame(&mut s, &model, &view, 50.), "box");
        assert_eq!(s.tree.get("box").unwrap().style["left"], left);
    }
    model["n"] = json!(3);
    assert_eq!(frame(&mut s, &model, &view, 50.), "bar");
    // What the elements in it inherit reaches them, though they are the same.
    model["ink"] = json!("#00ff00");
    assert_eq!(frame(&mut s, &model, &view, 16.), "box go label");
    assert_eq!(s.tree.get("label").unwrap().paint.color[0], 0.);
    assert_eq!(frame(&mut s, &model, &view, 100.), "box");
    // A state reaches what is below it.
    let c = s.tree.get("label").unwrap().bounds.center();
    s.event(&json!({"type": "pointermove", "x": c.x, "y": c.y})).unwrap();
    assert_eq!(frame(&mut s, &model, &view, 16.), "go label");
    assert_eq!(s.tree.get("label").unwrap().paint.color[1], 0.);
    // So does a class on the screen.
    model["tone"] = json!("dark");
    assert_eq!(frame(&mut s, &model, &view, 16.), all);
    assert_eq!(s.tree.get("count").unwrap().paint.color[0], 0.2);
    // A new size, scale, language or preference starts from the beginning.
    view.size = [500., 300.];
    assert_eq!(frame(&mut s, &model, &view, 16.), all);
    assert_eq!(s.tree.get("label").unwrap().paint.text.size, 9.);
    view.variables = [("--any".into(), "1px".into())].into();
    assert_eq!(frame(&mut s, &model, &view, 16.), all);
}

#[test]
fn vm_cache_skip_keeps_model_fresh_for_snapshot_inspect_and_replace() {
    let base = build(&json!({
        "jsx": r#"function view(u){return <screen id="s"><text id="read">{u.game.visible}</text></screen>}"#,
        "initial": {},
        "css": "screen{width:400px;height:200px}"
    }));
    let hot = build(&json!({
        "jsx": r#"function view(u){return <screen id="s"><text id="read">{u.game.visible}</text><text id="secret">{u.game.hidden}</text></screen>}"#,
        "initial": {},
        "css": "screen{width:400px;height:200px}"
    }));
    let mut s = Surface::load(&base).unwrap();
    let vp = Viewport::default();
    s.update(&json!({"visible": 0, "hidden": 0}), vp.clone(), 0., None)
        .unwrap();
    let vm0 = s.vm.invocations;
    s.update(&json!({"visible": 0, "hidden": 1}), vp, 16., None)
        .unwrap();
    assert_eq!(s.vm.invocations, vm0, "unread-only change still skips VM");
    assert_eq!(s.snapshot()["model"]["hidden"], 1);
    assert_eq!(s.inspect(0, 16, false)["bindings"]["hidden"], 1);
    s.replace(&hot).unwrap();
    assert_eq!(s.tree.get("secret").unwrap().text, "1");
}

#[test]
fn reconcile_re_resolves_when_hover_clears_without_focus_change() {
    let pkg = build(&json!({
        "jsx": r#"
function view(u){
    return <screen id="s">
        <button id="keep" onPress="k">Keep</button>
        <button id="target" disabled={u.game.off} onPress="t">Target</button>
    </screen>
}
"#,
        "initial": {},
        "css": r#"
screen{flex-direction:column;width:400px;height:200px;gap:10px}
button{width:120px;height:40px;background:#111111;color:#ffffff}
#target:hover{background:#ee2222}
"#
    }));
    let mut s = Surface::load(&pkg).unwrap();
    let vp = Viewport::default();
    s.update(&json!({"off": false}), vp.clone(), 0., None).unwrap();
    let c = s.tree.get("target").unwrap().bounds.center();
    s.event(&json!({"type": "pointermove", "x": c.x, "y": c.y})).unwrap();
    s.update(&json!({"off": false}), vp.clone(), 16., None).unwrap();
    assert!(s.tree.get("target").unwrap().paint.bg[0] > 0.5);
    assert_eq!(s.router.input.focus, "keep");

    // Disabling #target clears hover while focus remains on #keep; :hover style must clear in the same frame.
    s.update(&json!({"off": true}), vp, 32., None).unwrap();
    assert_eq!(s.router.input.hover, "");
    assert_eq!(s.router.input.focus, "keep");
    assert!(
        s.tree.get("target").unwrap().paint.bg[0] < 0.2,
        "disabled target retained stale :hover paint"
    );
}

#[test]
fn live_state_matches_owned_state_on_rebind_reuse_and_inspection() {
    let p: world::Project = serde_json::from_value(json!({
        "game":{"schema":1,"scene":"stage","id":"meter","name":"Meter","seed":1,"tickLimit":100,"rules":"logic",
            "environment":{},"terrain":{"form":"void"},"play":{}},
        "scripts":{"logic":"return {step(f){return {}}}"},
        "scene":{"schema":1,"scene":"stage","entities":[{"id":"cam","name":"Camera","components":{"Transform":{"translation":[0,2,6]},"Camera":{"target":[0,1,0],"fov":50}}}]}
    })).unwrap();
    let mut run = world::Run::new(&p, &world::cook_rules(&p.scripts["logic"]).unwrap(), 1, 0).unwrap();
    for expr in [
        "u.game.state && u.game.state.h ? u.game.state.h.score : 'empty'",
        "JSON.stringify(u.game.state)",
        "JSON.stringify(structuredClone(u.game.state))",
    ] {
        let source = json!({"jsx":format!("function view(u){{return <screen id=\"s\"><text id=\"line\">{{{expr}}}</text></screen>}}"),"css":""});
        let bytes = build(&source);
        let mut live = Surface::load(&bytes).unwrap();
        let mut owned = Surface::load(&bytes).unwrap();
        for (i, state) in [
            json!({"h":{"score":"ten"},"body":[4,5]}),
            json!({"h":{"score":"ten"},"body":[4,6]}),
            json!({"h":{"score":"five"},"body":[4,6]}),
            json!({"body":[4,6],"h":{"score":"five"}}),
            json!([1,2]), json!(42), Value::Null, json!({"h":{"score":"end"}}),
        ].into_iter().enumerate() {
            run.state.play.as_mut().unwrap().state = state.into();
            let time = i as f32 * 40.;
            let mut model = json!({"phase":"playing"});
            live.update_with_world(&model, &run, Default::default(), time, None).unwrap();
            bind_world(&mut model, &run);
            owned.update(&model, Default::default(), time, None).unwrap();
            assert_eq!(live.bound_model(), model, "{expr} at {i}");
            assert_eq!(live.tree.get("line").unwrap().text, owned.tree.get("line").unwrap().text, "{expr} at {i}");
            if i == 2 {
                model["state"] = json!({"h":{"score":"rebound"}});
                live.update(&model, Default::default(), time + 10., None).unwrap();
                assert_eq!(live.bound_model(), model);
                assert!(live.tree.get("line").unwrap().text.contains("rebound"));
            }
        }
    }
}
