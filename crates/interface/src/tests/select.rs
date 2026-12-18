use super::*;

fn options(size: [f32; 2]) -> Surface {
    let doc = json!({"jsx":r#"
        function view(u){return <screen id="options">
          <button id="before" onPress="before">Before</button>
          <select id="quality" aria-label="Quality" value={u.state.quality} onChange="quality">
            <option value="low">Low</option>
            <option value="medium">Medium</option>
            <option value="high" disabled={u.state.locked}>High</option>
            <option value="ultra">Ultra</option>
            <option value="mega">Mega</option>
          </select>
          <button id="after" onPress="after">After</button>
        </screen>}
        function handle(e,s){
          if(e.action==="quality"){s.quality=e.detail.value;s.changes++;s.last=e.detail}
          if(e.action==="after")s.after=(s.after||0)+1
          if(e.action==="shortcut")s.shortcut=true
        }
    "#,"initial":{"quality":"low","changes":0,"locked":true},"hotKeys":{"KeyU":"shortcut","KeyZ":"shortcut"},
    "css":"screen{flex-direction:column;gap:8px;padding:20px}select{width:200px;height:36px;background:#222233}
      listbox{background:#333344;max-height:96px;overflow:scroll}option{height:32px;flex-shrink:0}
      option:focus{background:#555577}option:selected{color:#ffff00}button{height:36px;width:200px}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    s.view.size = size;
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
fn semantic(s: &Surface, id: &str) -> Value {
    s.tree
        .semantics()
        .into_iter()
        .find(|n| n["id"] == id)
        .unwrap_or(Value::Null)
}
fn open(s: &Surface) -> bool {
    s.tree.get("quality/list").is_some()
}
fn highlighted(s: &Surface) -> String {
    semantic(s, "quality")["activeDescendant"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}
fn center(s: &Surface, id: &str) -> (f32, f32) {
    let n = s.tree.get(id).unwrap();
    let c = n.bounds.intersect(n.clip).center();
    (c.x, c.y)
}

#[test]
fn keyboard_steps_opens_commits_and_cancels() {
    let mut s = options([640., 480.]);
    key(&mut s, "Tab");
    assert_eq!(s.router.input.focus, "quality");
    assert_eq!(s.tree.get("quality/value").unwrap().text, "Low");
    // Closed, the arrows change the value directly and skip disabled options.
    assert!(key(&mut s, "ArrowDown"));
    assert_eq!(s.state["quality"], "medium");
    assert_eq!(
        s.state["last"],
        json!({"value":"medium","previous":"low","index":1,"label":"Medium"})
    );
    key(&mut s, "ArrowDown");
    assert_eq!(s.state["quality"], "ultra");
    key(&mut s, "Home");
    assert_eq!(s.state["quality"], "low");
    assert!(!open(&s));
    assert_eq!(s.tree.nodes.len(), 5);
    // Open: the list mounts, focus stays on the select and arrows move a highlight.
    key(&mut s, "Enter");
    assert!(open(&s));
    assert_eq!(s.router.input.focus, "quality");
    assert_eq!(highlighted(&s), "quality/option0");
    key(&mut s, "ArrowDown");
    key(&mut s, "ArrowDown");
    assert_eq!(highlighted(&s), "quality/option3");
    assert_eq!(s.state["quality"], "low");
    key(&mut s, "ArrowUp");
    assert_eq!(highlighted(&s), "quality/option1");
    key(&mut s, "End");
    assert_eq!(highlighted(&s), "quality/option4");
    // The highlighted option is scrolled into the three rows that fit.
    let list = s.tree.get("quality/list").unwrap();
    assert_eq!((list.scroll, list.scroll_limit), (64., 64.));
    assert!(s.tree.get("quality/option4").unwrap().visible);
    assert!(!s.tree.get("quality/option0").unwrap().visible);
    let saved = s.snapshot();
    let digest = s.digest();
    // Escape closes without a change. Enter commits the highlight.
    assert!(key(&mut s, "Escape"));
    assert!(!open(&s));
    assert_eq!(s.state["changes"], 3);
    s.restore(&saved).unwrap();
    assert_eq!(s.digest(), digest);
    assert_eq!(highlighted(&s), "quality/option4");
    assert_eq!(s.tree.get("quality/list").unwrap().scroll, 64.);
    key(&mut s, "Enter");
    assert!(!open(&s));
    assert_eq!(s.state["quality"], "mega");
    assert_eq!(s.router.input.focus, "quality");
    // Tab keeps the highlight and moves on.
    key(&mut s, "Space");
    key(&mut s, "Home");
    key(&mut s, "Tab");
    assert_eq!(s.state["quality"], "low");
    assert_eq!(s.router.input.focus, "after");
    assert!(!open(&s));
}

#[test]
fn type_ahead_matches_prefixes_and_cycles_one_letter() {
    let mut s = options([640., 480.]);
    key(&mut s, "Tab");
    // Closed: a letter selects, and it wins over a game hotkey only when it matches.
    assert!(send(&mut s, json!({"type":"key","key":"KeyU","text":"u"})));
    assert_eq!(s.state["quality"], "ultra");
    assert_eq!(s.state["shortcut"], Value::Null);
    send(&mut s, json!({"type":"key","key":"KeyZ","text":"z"}));
    assert_eq!(s.state["shortcut"], true);
    // The key code is enough when a host sends no character.
    let later = s.last_ms / 16. + 80.;
    tick(&mut s, later, Value::Null);
    key(&mut s, "KeyL");
    assert_eq!(s.state["quality"], "low");
    // Open: "m" then "e" narrows to Mega within the pause, "m" "m" cycles.
    let later = s.last_ms / 16. + 80.;
    tick(&mut s, later, Value::Null);
    key(&mut s, "Enter");
    send(&mut s, json!({"type":"key","key":"KeyM","text":"M"}));
    assert_eq!(highlighted(&s), "quality/option1");
    send(&mut s, json!({"type":"key","key":"KeyE","text":"e"}));
    assert_eq!(highlighted(&s), "quality/option1");
    send(&mut s, json!({"type":"key","key":"KeyG","text":"g"}));
    assert_eq!(highlighted(&s), "quality/option4");
    let later = s.last_ms / 16. + 80.;
    tick(&mut s, later, Value::Null);
    send(&mut s, json!({"type":"key","key":"KeyM","text":"m"}));
    assert_eq!(highlighted(&s), "quality/option1");
    send(&mut s, json!({"type":"key","key":"KeyM","text":"m"}));
    assert_eq!(highlighted(&s), "quality/option4");
    send(&mut s, json!({"type":"key","key":"KeyM","text":"m"}));
    assert_eq!(highlighted(&s), "quality/option1");
    // A disabled option is never a match, and nothing changes until commit.
    let later = s.last_ms / 16. + 80.;
    tick(&mut s, later, Value::Null);
    assert!(send(&mut s, json!({"type":"key","key":"KeyH","text":"h"})));
    assert_eq!(highlighted(&s), "quality/option1");
    assert_eq!(s.state["quality"], "low");
    key(&mut s, "Enter");
    assert_eq!(s.state["quality"], "medium");
}

#[test]
fn pointer_and_touch_open_choose_and_dismiss() {
    let mut s = options([640., 480.]);
    let (x, y) = center(&s, "quality");
    send(&mut s, json!({"type":"pointerdown","x":x,"y":y}));
    assert!(!open(&s));
    send(&mut s, json!({"type":"pointerup","x":x,"y":y}));
    assert!(open(&s));
    assert_eq!(s.router.input.focus, "quality");
    // The list sits under the select, above the button it overlaps.
    let list = s.tree.get("quality/list").unwrap().bounds;
    let field = s.tree.get("quality").unwrap().bounds;
    assert_eq!((list.x, list.y, list.width, list.height), (20., field.y + 36., 200., 96.));
    let (ax, ay) = center(&s, "after");
    assert!(list.contains(glam::Vec2::new(ax, ay)));
    assert_eq!(s.tree.target(glam::Vec2::new(ax, ay)).unwrap().id, "quality/option0");
    // Moving over an option highlights it without scrolling the list.
    let (ox, oy) = center(&s, "quality/option1");
    send(&mut s, json!({"type":"pointermove","x":ox,"y":oy}));
    assert_eq!(highlighted(&s), "quality/option1");
    // The wheel scrolls the list. A disabled option cannot be chosen.
    send(&mut s, json!({"type":"wheel","x":ox,"y":oy,"delta":64}));
    assert_eq!(s.tree.get("quality/list").unwrap().scroll, 64.);
    send(&mut s, json!({"type":"wheel","x":ox,"y":oy,"delta":-32}));
    let (hx, hy) = center(&s, "quality/option2");
    send(&mut s, json!({"type":"pointerdown","x":hx,"y":hy}));
    send(&mut s, json!({"type":"pointerup","x":hx,"y":hy}));
    assert!(open(&s));
    assert_eq!(s.state["changes"], 0);
    let (ux, uy) = center(&s, "quality/option3");
    send(&mut s, json!({"type":"pointerdown","x":ux,"y":uy}));
    send(&mut s, json!({"type":"pointerup","x":ux,"y":uy}));
    assert!(!open(&s));
    assert_eq!(s.state["quality"], "ultra");
    assert_eq!(s.router.input.focus, "quality");
    // Touch: open, then a touch outside only closes. The button below stays unpressed.
    send(&mut s, json!({"type":"touchstart","id":3,"x":x,"y":y}));
    send(&mut s, json!({"type":"touchend","id":3,"x":x,"y":y}));
    assert!(open(&s));
    let (bx, by) = center(&s, "before");
    assert!(send(&mut s, json!({"type":"touchstart","id":4,"x":bx,"y":by})));
    send(&mut s, json!({"type":"touchend","id":4,"x":bx,"y":by}));
    assert!(!open(&s));
    assert_eq!(s.router.input.focus, "quality");
    send(&mut s, json!({"type":"touchstart","id":5,"x":x,"y":y}));
    send(&mut s, json!({"type":"touchend","id":5,"x":x,"y":y}));
    let (mx, my) = center(&s, "quality/option1");
    send(&mut s, json!({"type":"touchstart","id":6,"x":mx,"y":my}));
    send(&mut s, json!({"type":"touchend","id":6,"x":mx,"y":my}));
    assert_eq!(s.state["quality"], "medium");
    assert_eq!(s.state["after"], Value::Null);
    // Activation from an assistive mirror takes the same path.
    send(&mut s, json!({"type":"activate","node":"quality"}));
    send(&mut s, json!({"type":"activate","node":"quality/option0"}));
    assert_eq!(s.state["quality"], "low");
    // An option scrolled out of the list is not a target until it is revealed.
    send(&mut s, json!({"type":"activate","node":"quality"}));
    assert!(s.event(&json!({"type":"activate","node":"quality/option4"})).is_err());
}

#[test]
fn controller_moves_the_highlight_while_open_and_focus_while_closed() {
    let mut s = options([640., 480.]);
    assert_eq!(s.router.input.focus, "before");
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.focus, "quality");
    pad(&mut s, "Accept");
    assert!(open(&s));
    pad(&mut s, "DPadDown");
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.focus, "quality");
    assert_eq!(highlighted(&s), "quality/option3");
    pad(&mut s, "DPadRight");
    assert_eq!(s.router.input.focus, "quality");
    pad(&mut s, "DPadUp");
    assert_eq!(highlighted(&s), "quality/option1");
    pad(&mut s, "Back");
    assert!(!open(&s));
    assert_eq!(s.state["changes"], 0);
    pad(&mut s, "Accept");
    pad(&mut s, "DPadDown");
    pad(&mut s, "Accept");
    assert_eq!(s.state["quality"], "medium");
    assert!(!open(&s));
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.focus, "after");
    pad(&mut s, "Accept");
    assert_eq!(s.state["after"], 1);
}

#[test]
fn roles_states_and_ownership_reach_the_accessibility_tree() {
    let mut s = options([640., 480.]);
    let closed = semantic(&s, "quality");
    assert_eq!(closed["role"], "combobox");
    assert_eq!(closed["name"], "Quality");
    assert_eq!(closed["expanded"], false);
    assert_eq!(closed["popup"], "listbox");
    assert_eq!(closed["valueText"], "Low");
    assert!(closed["controls"].is_null());
    assert!(semantic(&s, "quality/value").is_null());
    send(&mut s, json!({"type":"activate","node":"quality"}));
    key(&mut s, "ArrowDown");
    let shown = semantic(&s, "quality");
    assert_eq!(shown["expanded"], true);
    assert_eq!(shown["controls"], "quality/list");
    assert_eq!(shown["activeDescendant"], "quality/option1");
    let list = semantic(&s, "quality/list");
    assert_eq!(list["role"], "listbox");
    assert_eq!(list["name"], "Quality");
    assert_eq!(list["owns"].as_array().unwrap().len(), 5);
    let first = semantic(&s, "quality/option0");
    assert_eq!(first["role"], "option");
    assert_eq!(first["name"], "Low");
    assert_eq!(first["selected"], true);
    assert_eq!((first["position"].as_u64(), first["setSize"].as_u64()), (Some(1), Some(5)));
    let locked = semantic(&s, "quality/option2");
    assert_eq!(locked["disabled"], true);
    assert_eq!(locked["selected"], false);
    // Options are never tab stops. The select is the one focus target.
    let order = s.inspect(0, 64, false)["tabOrder"].clone();
    assert_eq!(order, json!(["before", "quality", "after"]));
    // The highlighted and the selected option take author styles.
    let lit = s.tree.get("quality/option1").unwrap().paint.bg;
    let plain = s.tree.get("quality/option3").unwrap().paint.bg;
    assert!(lit[3] > 0.9 && plain[3] == 0.);
    assert_eq!(s.tree.get("quality/option0").unwrap().paint.color[2], 0.);
}

#[test]
fn list_opens_upwards_near_the_bottom_and_ignores_clipping_ancestors() {
    // With the select at the bottom edge the list has room only above it.
    let low = json!({"jsx":r#"
        function view(u){return <screen>
          <select id="quality" aria-label="Quality" value="b">
            <option value="a">A</option><option value="b">B</option><option value="c">C</option>
          </select></screen>}
    "#,"css":"screen{flex-direction:column;justify-content:flex-end}select{width:200px;height:36px}option{height:30px}"});
    let mut s = Surface::load(&build(&low)).unwrap();
    s.view.size = [640., 300.];
    tick(&mut s, 0., Value::Null);
    send(&mut s, json!({"type":"activate","node":"quality"}));
    let field = s.tree.get("quality").unwrap().bounds;
    let list = s.tree.get("quality/list").unwrap().bounds;
    assert_eq!((field.y, list.height), (264., 90.));
    assert_eq!(list.y + list.height, field.y);
    assert!(s.tree.get("quality/option2").unwrap().visible);
    let mut s = options([640., 480.]);
    s.view.size = [640., 480.];
    s.view.text_scale = 2.;
    tick(&mut s, 30., Value::Null);
    send(&mut s, json!({"type":"activate","node":"quality"}));
    let list = s.tree.get("quality/list").unwrap();
    assert_eq!(list.bounds.y, s.tree.get("quality").unwrap().bounds.y + 36.);
    // Larger text widens nothing here, but the option labels scale with it.
    assert_eq!(s.tree.get("quality/option0").unwrap().paint.text.size, 32.);
    let clipped = json!({"jsx":r#"
        function view(u){return <screen><panel id="scroller">
          <select id="pick" aria-label="Pick" value="a" onChange="pick">
            <option value="a">A</option><option value="b">B</option><option value="c">C</option>
          </select></panel></screen>}
        function handle(e,s){if(e.action==="pick")s.pick=e.detail.value}
    "#,"css":"#scroller{overflow:hidden;height:40px;width:220px}select{width:200px;height:36px}option{height:30px;background:#444444}"});
    let mut s = Surface::load(&build(&clipped)).unwrap();
    tick(&mut s, 0., Value::Null);
    send(&mut s, json!({"type":"activate","node":"pick"}));
    let last = s.tree.get("pick/option2").unwrap();
    assert!(last.visible && last.bounds.y > 40.);
    let (x, y) = center(&s, "pick/option2");
    send(&mut s, json!({"type":"pointerdown","x":x,"y":y}));
    send(&mut s, json!({"type":"pointerup","x":x,"y":y}));
    assert_eq!(s.state["pick"], "c");
}
