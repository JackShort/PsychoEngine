//! The engine's own panel while a save opens.
use super::*;

fn menu(view: &str) -> Surface {
    let src = json!({"jsx":format!(r#"
let runs=0
function view(u){{
 runs++
 return <screen id="menu"><button id="load" onPress="load">Continue</button>{view}</screen>
}}
function handle(e,s){{if(e.action==="no")command("cancelLoad");s.heard=(s.heard||[]).concat([e.kind+" "+(e.action||e.id)])}}
"#),
        "initial":{}, "hotKeys":{"Escape":"back","Back":"back"},
        // Rules that would make a mess of a panel that relied on defaults.
        "css":"screen{color:#ff0000;padding:90px;opacity:.2;flex-direction:column} dialog{position:absolute;left:4000px;width:20px;opacity:.1} button{width:3px;font-size:90px;text-transform:uppercase} text{display:none} panel{height:300px}"});
    let mut s = Surface::load(&build(&src)).unwrap();
    show(&mut s, Value::Null);
    s
}
fn show(s: &mut Surface, opening: Value) {
    show_after(s, 16., opening);
}
fn show_after(s: &mut Surface, ms: f32, opening: Value) {
    let (view, time) = (s.view.clone(), s.last_ms + ms);
    s.update(&json!({"tick":0,"phase":"menu","opening":opening}), view, time, None).unwrap();
}
fn at(tick: u32) -> Value {
    json!({"kind":"load","slot":"local","tick":tick,"ticks":3000})
}
fn send(s: &mut Surface, event: Value) {
    s.event(&event).unwrap();
}

#[test]
fn a_menu_that_says_nothing_gets_the_engines_panel() {
    let mut s = menu("");
    assert!(s.tree.get("engine-opening").is_none());
    let before = s.state.clone();
    show(&mut s, at(0));
    let title = |s: &Surface| s.tree.get("engine-opening-title").unwrap().text.clone();
    assert_eq!(title(&s), "Opening your save");
    let shown = |s: &Surface| s.tree.nodes.iter().filter(|n| n.visible && n.text.ends_with('%')).map(|n| n.text.clone()).collect::<Vec<_>>();
    show(&mut s, at(1290));
    assert_eq!(shown(&s), ["43%"]);
    let runs = s.vm.invocations;
    show(&mut s, at(1500));
    assert_eq!(shown(&s), ["50%"]);
    assert_eq!(s.vm.invocations, runs, "the game's view has nothing new to say");
    // The game's rules for the same tags change nothing about it.
    let bounds = |id: &str| s.tree.get(id).unwrap().bounds;
    let (sheet, bar, cancel) = (bounds("engine-opening-box"), bounds("engine-opening-bar"), bounds("engine-opening-cancel"));
    assert_eq!((sheet.width, bar.height), (360., 6.));
    assert!((sheet.center().x - 640.).abs() < 1. && (sheet.center().y - 360.).abs() < 1., "{sheet:?}");
    assert!(cancel.width >= 110. && cancel.height >= 44. && cancel.y >= bar.y + bar.height, "{cancel:?}");
    assert_eq!(s.router.input.focus, "engine-opening-cancel");
    // What a screen reader hears.
    let row = s.inspect(0, 80, false)["rows"].as_array().unwrap().iter().find(|r| r["id"] == "engine-opening-bar").unwrap().clone();
    assert_eq!(row["role"], "progressbar", "{row}");
    show(&mut s, Value::Null);
    assert!(s.tree.get("engine-opening").is_none());
    assert_eq!(s.router.input.focus, "load");
    assert_eq!(s.state, before);
}
#[test]
fn turning_back_is_the_engines_and_the_game_hears_nothing() {
    for event in [
        json!({"type":"key","key":"Escape"}),
        json!({"type":"gamepad","key":"Back"}),
        json!({"type":"key","key":"Enter"}),
        json!({"type":"gamepad","key":"Accept"}),
        json!({"type":"activate","node":"engine-opening-cancel"}),
    ] {
        let mut s = menu("");
        show(&mut s, at(100));
        show_after(&mut s, 400., at(120));
        send(&mut s, event.clone());
        show(&mut s, at(130));
        assert_eq!(s.take_commands(), [json!({"kind":"platform","name":"cancelLoad","data":{}})], "{event}");
        show(&mut s, Value::Null);
        assert!(s.state["heard"].is_null(), "{event}: {}", s.state);
        send(&mut s, json!({"type":"key","key":"Escape"}));
        show(&mut s, Value::Null);
        assert_eq!(s.state["heard"], json!(["key back"]));
    }
    // With the pointer: beside the button nothing happens, also not to the menu below.
    let mut s = menu("");
    let below = s.tree.get("load").unwrap().bounds.center();
    show(&mut s, at(100));
    show_after(&mut s, 400., at(120));
    let cancel = s.tree.get("engine-opening-cancel").unwrap().bounds.center();
    for (p, commands) in [(below, 0), (cancel, 1)] {
        send(&mut s, json!({"type":"pointerdown","x":p.x,"y":p.y,"id":1}));
        send(&mut s, json!({"type":"pointerup","x":p.x,"y":p.y,"id":1}));
        show(&mut s, at(130));
        assert_eq!(s.take_commands().len(), commands);
    }
    assert!(s.state["heard"].is_null(), "{}", s.state);
}
#[test]
fn a_second_press_on_continue_does_not_turn_back() {
    let cancels = |s: &mut Surface| s.take_commands().iter().filter(|c| c["name"] == "cancelLoad").count();
    let own = "{u.game.opening&&<dialog id=\"own\" style={{left:\"0px\",width:\"300px\"}} onDismiss=\"no\"><button id=\"stop\" autofocus onPress=\"no\">Cancel</button></dialog>}";
    for (view, button) in [("", "engine-opening-cancel"), (own, "stop")] {
        for press in [json!({"type":"key","key":"Enter"}), json!({"type":"gamepad","key":"Accept"}), json!({"type":"activate","node":button})] {
            let mut s = menu(view);
            show(&mut s, at(100));
            assert_eq!(s.router.input.focus, button);
            // 100 ms after the first press, and up to 400 ms.
            for ms in [100., 150., 149.] {
                show_after(&mut s, ms, at(120));
                send(&mut s, press.clone());
                show_after(&mut s, 0., at(120));
                assert_eq!(cancels(&mut s), 0, "{button} {press} after {}", s.last_ms);
            }
            show_after(&mut s, 1., at(130));
            send(&mut s, press.clone());
            show(&mut s, at(140));
            assert_eq!(cancels(&mut s), 1, "{button} {press}");
            // The next save has its own first moment.
            show(&mut s, Value::Null);
            show(&mut s, at(100));
            send(&mut s, press.clone());
            show(&mut s, at(110));
            assert_eq!(cancels(&mut s), 0);
        }
        // Escape means it.
        for key in [json!({"type":"key","key":"Escape"}), json!({"type":"gamepad","key":"Back"})] {
            let mut s = menu(view);
            show(&mut s, at(100));
            send(&mut s, key.clone());
            show(&mut s, at(110));
            assert_eq!(cancels(&mut s), 1, "{button} {key}");
        }
    }
}
#[test]
fn a_menu_that_shows_it_itself_keeps_its_own() {
    let mut s = menu("{u.game.opening&&<text id=\"own\">{u.game.opening.tick}</text>}");
    show(&mut s, at(700));
    assert_eq!(s.tree.get("own").unwrap().text, "700");
    assert!(s.tree.get("engine-opening").is_none());
    // One that does so on another screen only.
    let mut s = menu("{u.game.phase===\"paused\"&&u.game.opening&&<text id=\"own\">opens</text>}");
    show(&mut s, at(700));
    assert!(s.tree.get("engine-opening").is_some());
    // Taking all fields along is no answer.
    let mut s = menu("{Object.keys({...u.game}).length>99&&<text>many</text>}");
    show(&mut s, at(700));
    assert!(s.tree.get("engine-opening").is_some());
}
#[test]
fn the_panel_speaks_the_language_of_the_viewport() {
    for (locale, kind, title, cancel) in [
        ("de-AT", "load", "Spielstand wird geöffnet", "Abbrechen"),
        ("fr", "replay", "Ouverture de l’enregistrement", "Annuler"),
        ("ja", "load", "Opening your save", "Cancel"),
        ("en-GB", "replay", "Opening the replay", "Cancel"),
    ] {
        let mut s = menu("");
        s.view.locale = locale.into();
        s.view.size = [320., 480.];
        s.view.text_scale = 1.5;
        show(&mut s, json!({"kind":kind,"slot":"local","tick":3,"ticks":0}));
        assert_eq!(s.tree.get("engine-opening-title").unwrap().text, title);
        assert_eq!(s.tree.get("engine-opening-cancel").unwrap().text, cancel);
        // It fits a small screen with large text.
        for id in ["engine-opening-title", "engine-opening-cancel"] {
            let b = s.tree.get(id).unwrap().bounds;
            assert!(b.x >= 0. && b.x + b.width <= 320. && b.y >= 0. && b.y + b.height <= 480., "{locale} {id} {b:?}");
        }
    }
}
