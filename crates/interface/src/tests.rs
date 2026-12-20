use super::*;
mod dragging;
mod example;
mod groups;
mod interaction;
mod panels;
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
    assert_eq!(paint.gradient.unwrap().0, 90.);
    assert_eq!(paint.gradient.unwrap().1[3], 0.);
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
