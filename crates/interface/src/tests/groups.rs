use super::*;

fn menu(attributes: &str) -> Surface {
    let doc = json!({"jsx":format!(r#"
        function view(u){{
          const s=u.state
          return <screen id="menu">
            <button id="back" onPress="back">Back</button>
            <tabs id="pages" aria-label="Settings" value={{s.page}} onChange="page" {attributes}>
              <tab id="t-video" value="video">Video</tab>
              <tab id="t-audio" value="audio">Audio</tab>
              <tab id="t-keys" value="keys" disabled={{s.locked}}>Keys</tab>
              <tab id="t-misc" value="misc"><text aria-hidden>*</text><text>Misc</text></tab>
            </tabs>
            <tabpanel id="p-video" tabs="pages" value="video"><button id="v1" onPress="v">Vsync</button></tabpanel>
            <tabpanel id="p-audio" tabs="pages" value="audio"><button id="a1">Mute</button></tabpanel>
            <tabpanel id="p-misc" tabs="pages" value="misc" aria-label="Everything else"><button id="m1" onPress="ask">Reset</button></tabpanel>
            {{s.ask && <dialog id="confirm" aria-label="Reset everything?" onDismiss="dismiss">
               <button id="no" onPress="dismiss">Cancel</button>
               <button id="yes" autofocus onPress="confirm">Reset</button>
               {{s.deep && <dialog id="really" role="alertdialog" aria-label="Really?" backdrop onDismiss="shallow">
                  <button id="ok" onPress="shallow">OK</button></dialog>}}
            </dialog>}}
          </screen>}}
        function handle(e,s){{
          if(e.action==="page"){{s.page=e.detail.value;s.pages++;s.last=e.detail}}
          if(e.action==="back")s.back=(s.back||0)+1
          if(e.action==="ask")s.ask=true
          if(e.action==="dismiss"){{s.ask=false;s.reason=e.detail.reason||"button"}}
          if(e.action==="confirm")s.deep=true
          if(e.action==="shallow"){{s.deep=false;s.inner=e.detail.reason||"button"}}
          if(e.action==="quit")s.quit=true
        }}
    "#),"initial":{"page":"video","pages":0,"locked":true},"hotKeys":{"Escape":"quit"},
    "css":"screen{flex-direction:column;gap:8px}tabs{gap:4px}tab{width:90px;height:32px}tab:selected{background:#445566}
      button{width:120px;height:32px}
      dialog{position:absolute;left:200px;top:100px;width:300px;height:160px;background:#222222;flex-direction:column}
      #really{inset:0;width:auto;height:auto;background:#00000088}#ok{margin:40px}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
fn send(s: &mut Surface, event: Value) -> bool {
    let used = s.event(&event).unwrap_or_else(|e| panic!("{event}: {e}"));
    tick(s, s.last_ms / 16. + 1., Value::Null);
    used
}
fn key(s: &mut Surface, k: &str) -> bool {
    send(s, json!({"type":"key","key":k}))
}
fn pad(s: &mut Surface, k: &str) -> bool {
    send(s, json!({"type":"gamepad","key":k}))
}
fn focus(s: &Surface) -> &str {
    &s.router.input.focus
}
fn semantic(s: &Surface, id: &str) -> Value {
    s.tree
        .semantics()
        .into_iter()
        .find(|n| n["id"] == id)
        .unwrap_or(Value::Null)
}
fn visible(s: &Surface, id: &str) -> bool {
    s.tree.get(id).is_some_and(|n| n.visible)
}
fn tap(s: &mut Surface, kind: &str, id: &str) {
    let c = s.tree.get(id).unwrap().bounds.center();
    let (down, up) = if kind == "touch" {
        ("touchstart", "touchend")
    } else {
        ("pointerdown", "pointerup")
    };
    send(s, json!({"type":down,"x":c.x,"y":c.y,"id":2}));
    send(s, json!({"type":up,"x":c.x,"y":c.y,"id":2}));
}

#[test]
fn tabs_rove_with_arrows_and_show_one_panel() {
    let mut s = menu("");
    assert!(visible(&s, "v1") && !visible(&s, "a1") && !visible(&s, "m1"));
    // One tab stop: the selected tab. Tab then enters the panel.
    assert_eq!(
        s.inspect(0, 64, false)["tabOrder"],
        json!(["back", "t-video", "v1"])
    );
    key(&mut s, "Tab");
    assert_eq!(focus(&s), "t-video");
    assert!(key(&mut s, "ArrowRight"));
    assert_eq!(focus(&s), "t-audio");
    assert_eq!(s.state["page"], "audio");
    assert_eq!(
        s.state["last"],
        json!({"value":"audio","previous":"video","index":1,"tab":"t-audio"})
    );
    assert!(visible(&s, "a1") && !visible(&s, "v1"));
    assert_eq!(s.tree.get("t-audio").unwrap().paint.bg[3], 1.);
    assert_eq!(s.tree.get("t-video").unwrap().paint.bg[3], 0.);
    // The disabled tab is skipped and the arrows wrap at both ends.
    key(&mut s, "ArrowRight");
    assert_eq!(s.state["page"], "misc");
    key(&mut s, "ArrowRight");
    assert_eq!(s.state["page"], "video");
    key(&mut s, "ArrowLeft");
    assert_eq!(s.state["page"], "misc");
    key(&mut s, "Home");
    assert_eq!((focus(&s), s.state["page"].as_str()), ("t-video", Some("video")));
    key(&mut s, "End");
    assert_eq!(focus(&s), "t-misc");
    key(&mut s, "Tab");
    assert_eq!(focus(&s), "m1");
    send(&mut s, json!({"type":"key","key":"Tab","shift":true}));
    assert_eq!(focus(&s), "t-misc");
    assert_eq!(s.state["pages"], 6);
    // Manual activation moves focus only. Enter then selects.
    let mut manual = menu(r#"activation="manual""#);
    key(&mut manual, "Tab");
    key(&mut manual, "ArrowRight");
    assert_eq!(focus(&manual), "t-audio");
    assert_eq!(manual.state["page"], "video");
    key(&mut manual, "Enter");
    assert_eq!(manual.state["page"], "audio");
    // A right-to-left list reverses what the arrows mean.
    let mut rtl = menu("");
    rtl.view.locale = "he".into();
    tick(&mut rtl, 1., Value::Null);
    key(&mut rtl, "Tab");
    key(&mut rtl, "ArrowLeft");
    assert_eq!(rtl.state["page"], "audio");
}

#[test]
fn tabs_follow_pointer_touch_controller_and_shoulder_keys() {
    let mut s = menu("");
    tap(&mut s, "pointer", "t-audio");
    assert_eq!((focus(&s), s.state["page"].as_str()), ("t-audio", Some("audio")));
    tap(&mut s, "touch", "t-misc");
    assert_eq!(s.state["page"], "misc");
    tap(&mut s, "touch", "t-misc");
    assert_eq!(s.state["pages"], 2);
    // A disabled tab takes neither focus nor selection.
    let c = s.tree.get("t-keys").unwrap().bounds.center();
    send(&mut s, json!({"type":"pointerdown","x":c.x,"y":c.y}));
    send(&mut s, json!({"type":"pointerup","x":c.x,"y":c.y}));
    assert_eq!(s.state["page"], "misc");
    // D-pad: down into the list, sideways across it, and out at its end.
    let mut s = menu("");
    pad(&mut s, "DPadDown");
    assert_eq!(focus(&s), "t-video");
    pad(&mut s, "DPadRight");
    assert_eq!((focus(&s), s.state["page"].as_str()), ("t-audio", Some("audio")));
    pad(&mut s, "DPadLeft");
    assert_eq!(s.state["page"], "video");
    pad(&mut s, "DPadLeft");
    assert_eq!(focus(&s), "back");
    pad(&mut s, "DPadDown");
    pad(&mut s, "DPadDown");
    assert_eq!(focus(&s), "v1");
    // Shoulder keys change the page from inside its panel and focus the tab.
    pad(&mut s, "TabNext");
    assert_eq!((focus(&s), s.state["page"].as_str()), ("t-audio", Some("audio")));
    pad(&mut s, "DPadDown");
    assert_eq!(focus(&s), "a1");
    pad(&mut s, "TabPrevious");
    assert_eq!(s.state["page"], "video");
    pad(&mut s, "TabPrevious");
    assert_eq!(s.state["page"], "misc");
    // From anywhere else on the screen they reach the only list there is.
    send(&mut s, json!({"type":"focus","node":"back"}));
    pad(&mut s, "TabNext");
    assert_eq!(s.state["page"], "video");
}

#[test]
fn tab_roles_and_links_reach_the_accessibility_tree() {
    let mut s = menu("");
    let list = semantic(&s, "pages");
    assert_eq!(list["role"], "tablist");
    assert_eq!(list["name"], "Settings");
    assert_eq!(list["orientation"], "horizontal");
    assert_eq!(list["owns"], json!(["t-video", "t-audio", "t-keys", "t-misc"]));
    let video = semantic(&s, "t-video");
    assert_eq!(video["role"], "tab");
    assert_eq!(video["selected"], true);
    assert_eq!(video["controls"], "p-video");
    assert_eq!((video["position"].as_u64(), video["setSize"].as_u64()), (Some(1), Some(4)));
    let audio = semantic(&s, "t-audio");
    assert_eq!(audio["selected"], false);
    assert!(audio["controls"].is_null());
    assert_eq!(semantic(&s, "t-keys")["disabled"], true);
    assert_eq!(semantic(&s, "t-misc")["name"], "Misc");
    let panel = semantic(&s, "p-video");
    assert_eq!(panel["role"], "tabpanel");
    assert_eq!(panel["name"], "Video");
    assert_eq!(panel["labelledBy"], "t-video");
    assert!(semantic(&s, "p-audio").is_null());
    tap(&mut s, "pointer", "t-misc");
    assert_eq!(semantic(&s, "p-misc")["name"], "Everything else");
    assert_eq!(semantic(&s, "t-misc")["controls"], "p-misc");
    assert!(semantic(&s, "p-video").is_null());
}

#[test]
fn dialog_traps_focus_dismisses_three_ways_and_restores() {
    let mut s = menu("");
    tap(&mut s, "pointer", "t-misc");
    tap(&mut s, "pointer", "m1");
    assert_eq!(focus(&s), "yes");
    let row = semantic(&s, "confirm");
    assert_eq!((row["role"].as_str(), row["modal"].as_bool()), (Some("dialog"), Some(true)));
    assert_eq!(row["name"], "Reset everything?");
    // Nothing behind the dialog is reachable by focus, pointer or reader.
    assert_eq!(s.inspect(0, 64, false)["tabOrder"], json!(["no", "yes"]));
    assert!(semantic(&s, "m1").is_null());
    key(&mut s, "Tab");
    assert_eq!(focus(&s), "no");
    key(&mut s, "Tab");
    assert_eq!(focus(&s), "yes");
    send(&mut s, json!({"type":"key","key":"Tab","shift":true}));
    assert_eq!(focus(&s), "no");
    pad(&mut s, "DPadUp");
    assert_eq!(focus(&s), "yes");
    // Escape asks the dialog to close before the game sees its shortcut.
    assert!(key(&mut s, "Escape"));
    assert_eq!(s.state["reason"], "escape");
    assert_eq!(s.state["quit"], Value::Null);
    assert!(s.tree.get("confirm").is_none());
    assert_eq!(focus(&s), "m1");
    // Controller Back.
    pad(&mut s, "Accept");
    assert_eq!(focus(&s), "yes");
    pad(&mut s, "Back");
    assert_eq!(s.state["reason"], "back");
    assert_eq!(focus(&s), "m1");
    // A press outside. The button under it is not pressed.
    key(&mut s, "Enter");
    let back = s.tree.get("back").unwrap().bounds.center();
    assert!(send(&mut s, json!({"type":"touchstart","id":9,"x":back.x,"y":back.y})));
    send(&mut s, json!({"type":"touchend","id":9,"x":back.x,"y":back.y}));
    assert_eq!(s.state["reason"], "backdrop");
    assert_eq!(s.state["back"], Value::Null);
    assert_eq!(focus(&s), "m1");
    // A press on the dialog's own surface is not a dismissal.
    key(&mut s, "Enter");
    send(&mut s, json!({"type":"pointerdown","x":480.,"y":240.}));
    send(&mut s, json!({"type":"pointerup","x":480.,"y":240.}));
    assert!(s.tree.get("confirm").is_some());
    // Its own button closes it too, and with no dialog Escape is the game's again.
    tap(&mut s, "pointer", "no");
    assert_eq!(s.state["reason"], "button");
    assert_eq!(focus(&s), "m1");
    key(&mut s, "Escape");
    assert_eq!(s.state["quit"], true);
}

#[test]
fn nested_dialogs_stack_and_each_restores_its_own_focus() {
    let mut s = menu("");
    tap(&mut s, "pointer", "t-misc");
    tap(&mut s, "pointer", "m1");
    key(&mut s, "Enter");
    assert_eq!(focus(&s), "ok");
    assert_eq!(s.inspect(0, 64, false)["tabOrder"], json!(["ok"]));
    let inner = semantic(&s, "really");
    assert_eq!(inner["role"], "alertdialog");
    assert_eq!(inner["modal"], true);
    assert!(semantic(&s, "yes").is_null());
    let saved = s.snapshot();
    let digest = s.digest();
    key(&mut s, "Escape");
    assert_eq!(s.state["inner"], "escape");
    assert_eq!(focus(&s), "yes");
    assert!(s.tree.get("confirm").is_some());
    s.restore(&saved).unwrap();
    assert_eq!(s.digest(), digest);
    assert_eq!(focus(&s), "ok");
    // This dialog fills its parent and calls itself the backdrop.
    send(&mut s, json!({"type":"pointerdown","x":210.,"y":110.}));
    assert_eq!(s.state["inner"], "backdrop");
    assert_eq!(focus(&s), "yes");
    key(&mut s, "Escape");
    assert_eq!(focus(&s), "m1");
}

#[test]
fn spatial_groups_move_by_direction_and_leave_at_their_edges() {
    let doc = json!({"jsx":r#"
        function view(u){return <screen id="bag">
          <button id="top" onPress="x">Top</button>
          <panel id="both" spatial>
            <panel id="grid" spatial>{Array.from({length:9},(_,i)=><button id={"s"+i} key={i}>{i}</button>)}</panel>
            <panel id="side" spatial><button id="e0">Head</button><button id="e1">Body</button></panel>
          </panel>
          <button id="bottom">Bottom</button>
        </screen>}
        function handle(e,s){}
    "#,"css":"screen{flex-direction:column;gap:6px}#both{gap:30px}
      #grid{display:grid;grid-template-columns:repeat(3,50px);gap:4px}#grid button{height:50px}
      #side{flex-direction:column;gap:4px}#side button{width:80px;height:50px}#top,#bottom{height:30px;width:200px}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    pad(&mut s, "DPadDown");
    assert_eq!(focus(&s), "s0");
    let walk = |s: &mut Surface, keys: &[&str]| {
        for k in keys {
            pad(s, k);
        }
        focus(s).to_owned()
    };
    assert_eq!(walk(&mut s, &["DPadRight"]), "s1");
    assert_eq!(walk(&mut s, &["DPadDown"]), "s4");
    assert_eq!(walk(&mut s, &["DPadDown", "DPadLeft"]), "s6");
    assert_eq!(walk(&mut s, &["DPadLeft"]), "s6");
    assert_eq!(walk(&mut s, &["DPadUp", "DPadUp", "DPadRight", "DPadRight"]), "s2");
    // Past the grid's right edge lies the column beside it, in the outer group.
    assert_eq!(walk(&mut s, &["DPadRight"]), "e0");
    assert_eq!(walk(&mut s, &["DPadDown"]), "e1");
    assert_eq!(walk(&mut s, &["DPadRight"]), "e1");
    assert_eq!(walk(&mut s, &["DPadLeft"]), "s5");
    // Down from the last row and up from the first leave the groups.
    assert_eq!(walk(&mut s, &["DPadDown", "DPadDown"]), "bottom");
    assert_eq!(walk(&mut s, &["DPadUp"]), "e1");
    send(&mut s, json!({"type":"focus","node":"s1"}));
    assert_eq!(walk(&mut s, &["DPadUp"]), "top");
    // Arrow keys follow the same geometry. Tab keeps its linear order.
    send(&mut s, json!({"type":"focus","node":"s4"}));
    key(&mut s, "ArrowDown");
    assert_eq!(focus(&s), "s7");
    key(&mut s, "ArrowLeft");
    assert_eq!(focus(&s), "s6");
    key(&mut s, "Tab");
    assert_eq!(focus(&s), "s7");
    // With room for two rows only, the third and fourth scroll into sight. The button below comes
    // after them, and from there the way back up leads to a row in sight.
    let doc = json!({"jsx":r#"
        function view(u){return <screen><panel id="all" spatial>
          <panel id="grid" spatial>{Array.from({length:12},(_,i)=><button id={"s"+i} key={i}>{i}</button>)}</panel>
          <button id="under">Under</button>
        </panel></screen>}
        function handle(e,s){}
    "#,"css":"#all{flex-direction:column;gap:4px}#under{height:50px;width:200px}
      #grid{display:grid;grid-template-columns:repeat(3,50px);gap:4px;height:104px;overflow:auto}#grid button{height:50px}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    for (keys, to, scroll) in [
        (&["DPadRight", "DPadDown"][..], "s4", 0.),
        (&["DPadDown"], "s7", 54.),
        (&["DPadDown"], "s10", 108.),
        (&["DPadDown"], "under", 108.),
        (&["DPadUp"], "s9", 108.),
        (&["DPadUp", "DPadUp"], "s3", 54.),
        (&["DPadUp"], "s0", 0.),
    ] {
        assert_eq!(walk(&mut s, keys), to);
        assert_eq!(s.tree.get("grid").unwrap().scroll, scroll, "{to}");
    }
}
