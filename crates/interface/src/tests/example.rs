//! The example screen of docs/portable-ui.md. Every control it shows is
//! driven here, so the example cannot drift from what the toolkit does.
use super::*;
use glam::Vec2;

fn camp(view: Viewport) -> Surface {
    let mut doc: Value =
        serde_json::from_str(include_str!("../../../../tests/fixtures/toolkit.ui/config.json")).unwrap();
    doc["jsx"] = json!(include_str!("../../../../tests/fixtures/toolkit.ui/game.jsx"));
    doc["css"] = json!(include_str!("../../../../tests/fixtures/toolkit.ui/game.css"));
    let bytes = package::compiler::build(
        &doc,
        |_| unreachable!(),
        |_| {
            Ok(package::Image {
                size: [32, 32],
                pixels: vec![255; 32 * 32 * 4],
            })
        },
    )
    .unwrap();
    let mut s = Surface::load(&bytes).unwrap();
    s.view = view;
    tick(&mut s, 0., Value::Null);
    s
}
fn send(s: &mut Surface, event: Value) -> bool {
    let used = s.event(&event).unwrap_or_else(|e| panic!("{event}: {e}"));
    tick(s, s.last_ms / 16. + 1., Value::Null);
    used
}
fn key(s: &mut Surface, k: &str) {
    send(s, json!({"type":"key","key":k}));
}
fn pad(s: &mut Surface, k: &str) {
    send(s, json!({"type":"gamepad","key":k}));
}
fn at(s: &Surface, id: &str) -> Vec2 {
    let n = s.tree.get(id).unwrap_or_else(|| panic!("no {id}"));
    n.bounds.intersect(n.clip).center() * s.tree.viewport.scale
}
fn pull(s: &mut Surface, touch: bool, from: &str, to: &str) {
    let names = if touch {
        ["touchstart", "touchmove", "touchend"]
    } else {
        ["pointerdown", "pointermove", "pointerup"]
    };
    let (a, b) = (at(s, from), at(s, to));
    for (name, p) in [(names[0], a), (names[1], a.lerp(b, 0.5)), (names[1], b), (names[2], b)] {
        send(s, json!({"type":name,"x":p.x,"y":p.y,"id":3}));
    }
}
fn tap(s: &mut Surface, id: &str) {
    let p = at(s, id);
    send(s, json!({"type":"pointerdown","x":p.x,"y":p.y}));
    send(s, json!({"type":"pointerup","x":p.x,"y":p.y}));
}
fn roles(s: &Surface) -> Map<String, String> {
    s.tree
        .semantics()
        .iter()
        .map(|r| (r["id"].as_str().unwrap().to_owned(), r["role"].as_str().unwrap().to_owned()))
        .collect()
}
fn wide() -> Viewport {
    Viewport {
        size: [960., 600.],
        ..Default::default()
    }
}

#[test]
fn example_screen_works_with_every_device() {
    let mut s = camp(wide());
    assert_eq!(s.router.input.focus, "tab-pack");
    let found = roles(&s);
    for (id, role) in [("pages", "tablist"), ("tab-pack", "tab"), ("pack", "tabpanel"), ("bag-0", "button"),
        ("title", "heading")]
    {
        assert_eq!(found.get(id).map(String::as_str), Some(role), "{id}");
    }
    // Rich text: the heading and the purse line read as plain sentences.
    assert_eq!(s.tree.get("title").unwrap().text, "Camp day 4");
    let purse = s.tree.get("purse").unwrap();
    assert!(purse.text.starts_with("You carry coins: 30 gold and 5 things.\nDrag a thing"), "{}", purse.text);
    let para = purse.paragraph.as_ref().unwrap();
    assert_eq!(para.lines.iter().map(|l| l.icons.len()).sum::<usize>(), 1);
    assert!(para.lines.len() >= 2 && para.missing.is_empty());
    // Pointer drag from the bag to the belt.
    pull(&mut s, false, "bag-0", "belt-1");
    assert_eq!((s.state["belt"][1].as_str(), s.state["bag"][0].is_null()), (Some("rope"), true));
    assert_eq!(s.state["log"], "rope moved to the belt");
    assert_eq!(s.tree.get("log").unwrap().text, "rope moved to the belt");
    assert_eq!(roles(&s).get("log").map(String::as_str), Some("status"));
    // Touch drag swaps two things.
    pull(&mut s, true, "bag-1", "bag-3");
    assert_eq!((s.state["bag"][1].as_str(), s.state["bag"][3].as_str()), (Some("bread"), Some("lamp")));
    // Controller: into the grid, lift with X, carry across, drop with A.
    send(&mut s, json!({"type":"focus","node":"tab-pack"}));
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.focus, "bag-0");
    pad(&mut s, "DPadRight");
    pad(&mut s, "Grab");
    assert_eq!(s.router.input.carry, "bag-1");
    pad(&mut s, "DPadDown");
    assert_eq!((s.router.input.focus.as_str(), s.router.input.over.as_str()), ("bag-5", "bag-5"));
    pad(&mut s, "Accept");
    assert_eq!((s.state["bag"][5].as_str(), s.state["bag"][1].as_str()), (Some("bread"), Some("map")));
    // Keyboard: Enter lifts, arrows carry it out of the bag to the belt.
    key(&mut s, "Enter");
    key(&mut s, "ArrowRight");
    key(&mut s, "ArrowRight");
    key(&mut s, "ArrowRight");
    assert_eq!(s.router.input.focus, "belt-1");
    key(&mut s, "ArrowUp");
    key(&mut s, "Enter");
    assert_eq!((s.state["belt"][0].as_str(), s.state["bag"][5].as_str()), (Some("bread"), Some("knife")));
    // The dialog: focus trap, the three ways out, and focus coming back.
    tap(&mut s, "reset");
    assert_eq!(s.router.input.focus, "keep");
    assert_eq!(s.inspect(0, 128, false)["tabOrder"], json!(["keep", "empty"]));
    assert_eq!(s.tree.get("warning").unwrap().text, "This drops all 5 things you carry.");
    key(&mut s, "Escape");
    assert_eq!((s.state["ask"].as_bool(), s.router.input.focus.as_str()), (Some(false), "reset"));
    key(&mut s, "Enter");
    pad(&mut s, "Back");
    assert_eq!(s.state["ask"], false);
    key(&mut s, "Enter");
    send(&mut s, json!({"type":"touchstart","id":1,"x":20.,"y":20.}));
    send(&mut s, json!({"type":"touchend","id":1,"x":20.,"y":20.}));
    assert_eq!(s.state["ask"], false);
    // A press on the sheet itself keeps it open. The button empties the pack.
    key(&mut s, "Enter");
    let sheet = at(&s, "warning") + Vec2::new(0., 30.);
    send(&mut s, json!({"type":"pointerdown","x":sheet.x,"y":sheet.y}));
    send(&mut s, json!({"type":"pointerup","x":sheet.x,"y":sheet.y}));
    assert_eq!(s.state["ask"], true);
    key(&mut s, "Tab");
    key(&mut s, "Enter");
    assert_eq!(s.state["bag"], json!([null, null, null, null, null, null, null, null]));
    assert_eq!(s.router.input.focus, "reset");
    // Tabs: shoulder key, then the journal's multi-line editor.
    pad(&mut s, "TabNext");
    assert_eq!((s.state["page"].as_str(), s.router.input.focus.as_str()), (Some("journal"), "tab-journal"));
    assert!(s.tree.get("note").unwrap().visible && !s.tree.get("bag-0").is_some_and(|n| n.visible));
    assert_eq!(roles(&s).get("note").map(String::as_str), Some("textbox"));
    key(&mut s, "Tab");
    assert_eq!(s.router.input.focus, "note");
    send(&mut s, json!({"type":"key","key":"End","control":true}));
    key(&mut s, "Enter");
    send(&mut s, json!({"type":"composition","text":"ming"}));
    send(&mut s, json!({"type":"compositionend","text":"明"}));
    send(&mut s, json!({"type":"paste","text":" שלום"}));
    key(&mut s, "ArrowUp");
    send(&mut s, json!({"type":"text","text":"!"}));
    let note = s.state["note"].as_str().unwrap();
    assert!(note.ends_with("\n明 שלום") && note.contains('!'), "{note}");
    assert_eq!(note.lines().count(), 3);
    assert_eq!(s.tree.get("count").unwrap().text, format!("{} characters", note.chars().count()));
    // Options: selects by keyboard and by pointer raise platform settings.
    tap(&mut s, "tab-options");
    key(&mut s, "Tab");
    assert_eq!(s.router.input.focus, "size");
    assert_eq!(roles(&s).get("size").map(String::as_str), Some("combobox"));
    key(&mut s, "Enter");
    key(&mut s, "ArrowDown");
    key(&mut s, "Enter");
    assert_eq!(s.state["size"], "1.25");
    tap(&mut s, "theme");
    assert_eq!(roles(&s).get("theme/option1").map(String::as_str), Some("option"));
    tap(&mut s, "theme/option1");
    assert_eq!(s.state["theme"], "noon");
    let commands = s.take_commands();
    assert!(commands.iter().any(|c| c["name"] == "settings" && c["data"]["textScale"] == 1.25));
    assert!(commands.iter().any(|c| c["name"] == "settings" && c["data"]["theme"] == "noon"));
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    assert_eq!(atlas.dropped, 0);
}

#[test]
fn example_screen_follows_the_player_settings() {
    let mut s = camp(wide());
    let border = |s: &Surface, id: &str| s.tree.get(id).unwrap().paint.border;
    let plain = (border(&s, "bag-2"), s.tree.get("bag-0").unwrap().bounds, s.tree.get("purse").unwrap().bounds.height);
    // More contrast outlines every control in the ink colour.
    // Settings arrive as the host's requested viewport.
    let restyle = |s: &mut Surface, n: f32, change: fn(&mut Viewport)| {
        let mut v = s.requested_view.clone();
        change(&mut v);
        s.update(&json!({"tick":n}), v, n * 16., None).unwrap();
    };
    restyle(&mut s, 1., |v| v.contrast = true);
    assert_ne!(border(&s, "bag-2"), plain.0);
    assert_eq!(border(&s, "bag-2"), s.tree.get("bag-2").unwrap().paint.color);
    // Larger text grows the labels and rewraps the rich paragraph.
    restyle(&mut s, 2., |v| v.text_scale = 1.5);
    assert_eq!(s.tree.get("tab-pack").unwrap().paint.text.size, 27.);
    assert!(s.tree.get("purse").unwrap().bounds.height > plain.2 * 1.3);
    // The other theme recolours through the same variables.
    let ink = s.tree.get("camp").unwrap().paint.color;
    restyle(&mut s, 3., |v| v.theme = "noon".into());
    assert_ne!(s.tree.get("camp").unwrap().paint.color, ink);
    // A narrow, scaled phone view in a right-to-left locale still fits and
    // still works. Directional focus follows what is drawn.
    let mut phone = camp(Viewport {
        size: [640., 900.],
        scale: 1.6,
        locale: "ar".into(),
        ..Default::default()
    });
    assert!(phone.tree.get("bag-0").unwrap().bounds.width < plain.1.width);
    assert!(phone.tree.get("purse").unwrap().paint.text.rtl);
    assert!(phone.tree.nodes.iter().filter(|n| n.visible).all(|n| n.bounds.x >= -0.5 && n.bounds.hi().x <= 400.5));
    pull(&mut phone, true, "bag-0", "bag-2");
    assert_eq!(phone.state["bag"][2], "rope");
    phone.event(&json!({"type":"focus","node":"bag-2"})).unwrap();
    let before = phone.tree.get("bag-2").unwrap().bounds.x;
    pad(&mut phone, "DPadLeft");
    let focus = phone.router.input.focus.clone();
    assert!(phone.tree.get(&focus).unwrap().bounds.x < before);
}
