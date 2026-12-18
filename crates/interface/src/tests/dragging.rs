use super::*;
use glam::Vec2;

fn inventory() -> Surface {
    let doc = json!({"jsx":r#"
        function view(u){
          const s=u.state
          const cell=(list,i)=>{const item=s[list][i]
            return <button id={list+i} key={list+i} class="slot" value={{list:list,index:i}} aria-label={item||"Empty"}
              draggable={!!item} dragKind={item&&item[0]==="k"?"key":"item"} dragData={{list:list,index:i,name:item}}
              dropTarget accepts={list==="keys"?"key":["item","key"]} onDrop="move">{item||""}</button>}
          return <screen id="inv">
            <button id="gem" draggable dragKind="item" dragData={{list:"loose",index:0,name:s.loose[0]}} onPress="inspect">Gem</button>
            <panel id="both" spatial onDragStart="start" onDragEnd="end">
              <panel id="bag" class="grid" spatial>{s.bag.map((_,i)=>cell("bag",i))}</panel>
              <panel id="keys" class="grid" spatial>{s.keys.map((_,i)=>cell("keys",i))}</panel>
            </panel>
            <panel id="bin" dropTarget accepts="item" onDrop="discard" onDragEnter="near" onDragLeave="far" aria-label="Discard"><text>Bin</text></panel>
            <status id="log">{s.log}</status>
          </screen>}
        function handle(e,s){
          if(e.action==="move"){const d=e.detail.data,v=e.value
            const held=s[d.list][d.index];s[d.list][d.index]=s[v.list][v.index];s[v.list][v.index]=held
            s.log=d.name+" to "+v.list+" "+v.index+" by "+e.detail.input;s.moves++}
          if(e.action==="discard"){const d=e.detail.data;s[d.list][d.index]=null;s.log="binned "+d.name}
          if(e.action==="near")s.near++
          if(e.action==="far")s.far++
          if(e.action==="start"){s.started=e.detail.input;s.starts++}
          if(e.action==="end"){s.ended=e.detail.dropped;s.ends++}
          if(e.action==="inspect")s.inspected++
          if(e.action==="quit")s.quit=true
        }
    "#,"initial":{"bag":["sword","shield",null,"potion",null,null],"keys":["kcopper",null],"loose":["gem"],
        "log":"","moves":0,"near":0,"far":0,"starts":0,"ends":0,"inspected":0},
    "hotKeys":{"Escape":"quit"},
    "css":"screen{flex-direction:column;gap:10px;padding:10px}#both{gap:40px}#gem{width:80px;height:30px}
      .grid{display:grid;grid-template-columns:repeat(3,48px);gap:4px}#keys{grid-template-columns:48px}
      .slot{width:48px;height:48px;background:#333333}.slot:dragging{opacity:0.4}.slot:dragover{background:#226622}
      #bin{width:100px;height:40px;background:#221111}#bin:dragover{background:#662222}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
fn send(s: &mut Surface, event: Value) -> bool {
    let used = s.event(&event).unwrap_or_else(|e| panic!("{event}: {e}"));
    tick(s, s.last_ms / 16. + 1., Value::Null);
    used
}
fn at(s: &Surface, id: &str) -> Vec2 {
    s.tree.get(id).unwrap().bounds.center()
}
fn point(s: &mut Surface, kind: &str, p: Vec2) {
    send(s, json!({"type":kind,"x":p.x,"y":p.y,"id":4}));
}
fn pull(s: &mut Surface, touch: bool, from: &str, to: &str) {
    let (down, moved, up) = if touch {
        ("touchstart", "touchmove", "touchend")
    } else {
        ("pointerdown", "pointermove", "pointerup")
    };
    let (a, b) = (at(s, from), at(s, to));
    point(s, down, a);
    point(s, moved, a.lerp(b, 0.5));
    point(s, moved, b);
    point(s, up, b);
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
fn green(s: &Surface, id: &str) -> bool {
    let bg = s.tree.get(id).unwrap().paint.bg;
    bg[1] > bg[0] + 0.05
}

#[test]
fn pointer_drag_needs_travel_and_drops_on_what_accepts() {
    let mut s = inventory();
    let (a, c) = (at(&s, "bag0"), at(&s, "bag2"));
    // A press that barely moves is a press, not a drag.
    point(&mut s, "pointerdown", a);
    assert_eq!(s.router.input.drag, "bag0");
    point(&mut s, "pointermove", a + Vec2::new(2., 1.));
    assert_eq!(s.state["starts"], 0);
    assert_eq!(s.tree.get("bag0").unwrap().alpha, 1.);
    assert_eq!(semantic(&s, "bag0")["grabbed"], false);
    point(&mut s, "pointerup", a + Vec2::new(2., 1.));
    assert_eq!((s.state["starts"].as_u64(), s.state["moves"].as_u64()), (Some(0), Some(0)));
    // Past the threshold it starts once and tracks the target under it.
    point(&mut s, "pointerdown", a);
    point(&mut s, "pointermove", a + Vec2::new(6., 0.));
    assert_eq!(s.state["starts"], 1);
    assert_eq!(s.state["started"], "pointer");
    assert!(s.tree.get("bag0").unwrap().alpha < 0.5);
    assert_eq!(s.router.input.over, "");
    point(&mut s, "pointermove", c);
    assert_eq!(s.state["starts"], 1);
    assert_eq!(s.router.input.over, "bag2");
    assert!(green(&s, "bag2") && !green(&s, "bag1"));
    let source = semantic(&s, "bag0");
    assert_eq!((source["draggable"].as_bool(), source["grabbed"].as_bool()), (Some(true), Some(true)));
    let over = semantic(&s, "bag2");
    assert_eq!(over["dropTarget"], true);
    assert_eq!((over["dropEffect"].as_str(), over["dragOver"].as_bool()), (Some("move"), Some(true)));
    // The key ring takes keys only. The bin takes items.
    assert_eq!(semantic(&s, "keys1")["dropEffect"], "none");
    assert_eq!(semantic(&s, "bin")["dropEffect"], "move");
    assert!(semantic(&s, "bag0")["dropEffect"].is_null());
    let ring = at(&s, "keys1");
    point(&mut s, "pointermove", ring);
    assert_eq!(s.router.input.over, "");
    assert!(!green(&s, "keys1"));
    point(&mut s, "pointerup", ring);
    assert_eq!((s.state["ended"].as_bool(), s.state["ends"].as_u64()), (Some(false), Some(1)));
    assert_eq!(s.state["bag"][0], "sword");
    assert_eq!(s.tree.get("bag0").unwrap().alpha, 1.);
    assert!(semantic(&s, "bag2")["dropEffect"].is_null());
    // Out and back onto itself is not a drop and not a press.
    point(&mut s, "pointerdown", a);
    point(&mut s, "pointermove", c);
    point(&mut s, "pointermove", a);
    assert_eq!(s.router.input.over, "");
    point(&mut s, "pointerup", a);
    assert_eq!((s.state["ended"].as_bool(), s.state["moves"].as_u64()), (Some(false), Some(0)));
    // A real move. The detail names both ends, the payload and where it landed.
    pull(&mut s, false, "bag0", "bag2");
    assert_eq!(s.state["bag"], json!([null, "shield", "sword", "potion", null, null]));
    assert_eq!(s.state["log"], "sword to bag 2 by pointer");
    assert_eq!(s.state["ended"], true);
    let drop = s
        .router
        .trace
        .iter()
        .rev()
        .find(|e| e["kind"] == "drop")
        .unwrap()["detail"]
        .clone();
    assert_eq!((drop["from"].as_str(), drop["to"].as_str(), drop["kind"].as_str()), (Some("bag0"), Some("bag2"), Some("item")));
    assert_eq!(drop["data"]["name"], "sword");
    assert_eq!(drop["fraction"], json!([0.5, 0.5]));
    // An empty slot cannot be dragged. A key goes to the bag and back to its ring.
    pull(&mut s, false, "bag0", "bag4");
    assert_eq!(s.state["moves"], 1);
    pull(&mut s, false, "keys0", "bag4");
    assert_eq!(s.state["bag"][4], "kcopper");
    pull(&mut s, false, "bag4", "keys1");
    assert_eq!(s.state["keys"], json!([null, "kcopper"]));
    // The bin hears the drag arrive and leave, then takes the potion.
    let (potion, bin) = (at(&s, "bag3"), at(&s, "bin"));
    point(&mut s, "pointerdown", potion);
    point(&mut s, "pointermove", bin);
    assert_eq!(s.state["near"], 1);
    assert!(s.tree.get("bin").unwrap().paint.bg[0] > 0.3);
    point(&mut s, "pointermove", bin + Vec2::new(0., 200.));
    assert_eq!(s.state["far"], 1);
    point(&mut s, "pointermove", bin);
    point(&mut s, "pointerup", bin);
    assert_eq!(s.state["log"], "binned potion");
    assert_eq!(s.state["bag"][3], Value::Null);
    // A draggable button still presses when it is not dragged.
    let gem = at(&s, "gem");
    point(&mut s, "pointerdown", gem);
    point(&mut s, "pointerup", gem);
    assert_eq!(s.state["inspected"], 1);
    pull(&mut s, false, "gem", "bag0");
    assert_eq!(s.state["inspected"], 1);
    assert_eq!(s.state["bag"][0], "gem");
}

#[test]
fn touch_drag_waits_longer_and_cancels_cleanly() {
    let mut s = inventory();
    let (a, c) = (at(&s, "bag0"), at(&s, "bag5"));
    point(&mut s, "touchstart", a);
    point(&mut s, "touchmove", a + Vec2::new(7., 0.));
    assert_eq!(s.state["starts"], 0);
    point(&mut s, "touchmove", a + Vec2::new(0., 12.));
    assert_eq!((s.state["starts"].as_u64(), s.state["started"].as_str()), (Some(1), Some("touch")));
    point(&mut s, "touchmove", c);
    assert_eq!(s.router.input.over, "bag5");
    assert!(green(&s, "bag5"));
    // The system takes the touch away: nothing moves and nothing stays lit.
    send(&mut s, json!({"type":"touchcancel","id":4}));
    assert_eq!((s.state["ended"].as_bool(), s.state["moves"].as_u64()), (Some(false), Some(0)));
    assert_eq!(s.router.input.over, "");
    assert!(!green(&s, "bag5"));
    assert_eq!(s.tree.get("bag0").unwrap().alpha, 1.);
    pull(&mut s, true, "bag0", "bag5");
    assert_eq!(s.state["log"], "sword to bag 5 by touch");
    // Lifting far away with no move in between still counts as a drag.
    let (b, d) = (at(&s, "bag1"), at(&s, "bag4"));
    point(&mut s, "touchstart", b);
    point(&mut s, "touchend", d);
    assert_eq!(s.state["log"], "shield to bag 4 by touch");
    // Two fingers drag two things at once.
    let (e, f) = (at(&s, "bag5"), at(&s, "bag0"));
    let (g, h) = (at(&s, "keys0"), at(&s, "keys1"));
    send(&mut s, json!({"type":"touchstart","id":1,"x":e.x,"y":e.y}));
    send(&mut s, json!({"type":"touchstart","id":2,"x":g.x,"y":g.y}));
    send(&mut s, json!({"type":"touchmove","id":1,"x":f.x,"y":f.y}));
    send(&mut s, json!({"type":"touchmove","id":2,"x":h.x,"y":h.y}));
    send(&mut s, json!({"type":"touchend","id":1,"x":f.x,"y":f.y}));
    send(&mut s, json!({"type":"touchend","id":2,"x":h.x,"y":h.y}));
    assert_eq!(s.state["bag"][0], "sword");
    assert_eq!(s.state["keys"], json!([null, "kcopper"]));
    assert!(s.router.input.contacts.is_empty());
}

#[test]
fn controller_picks_up_carries_and_drops_across_a_grid() {
    let mut s = inventory();
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.focus, "bag0");
    // Accept lifts a slot that has nothing else to do when pressed.
    assert!(pad(&mut s, "Accept"));
    assert_eq!(s.router.input.carry, "bag0");
    assert_eq!(s.router.input.drag, "bag0");
    assert_eq!((s.state["starts"].as_u64(), s.state["started"].as_str()), (Some(1), Some("gamepad")));
    assert!(s.tree.get("bag0").unwrap().alpha < 0.5);
    assert_eq!(semantic(&s, "bag0")["grabbed"], true);
    assert_eq!(s.router.input.over, "");
    pad(&mut s, "DPadRight");
    assert_eq!((s.router.input.focus.as_str(), s.router.input.over.as_str()), ("bag1", "bag1"));
    pad(&mut s, "DPadRight");
    pad(&mut s, "DPadDown");
    assert_eq!(s.router.input.over, "bag5");
    assert!(green(&s, "bag5"));
    assert_eq!(semantic(&s, "bag5")["dragOver"], true);
    assert!(pad(&mut s, "Accept"));
    assert_eq!(s.state["log"], "sword to bag 5 by gamepad");
    assert_eq!(s.state["ended"], true);
    assert_eq!((s.router.input.carry.as_str(), s.router.input.focus.as_str()), ("", "bag5"));
    assert_eq!(s.router.input.drag, "");
    assert!(!green(&s, "bag5"));
    // Grab lifts too. The key ring will not take a sword: it stays in hand.
    pad(&mut s, "Grab");
    assert_eq!(s.router.input.carry, "bag5");
    pad(&mut s, "DPadRight");
    assert_eq!((s.router.input.focus.as_str(), s.router.input.over.as_str()), ("keys1", ""));
    assert_eq!(semantic(&s, "keys1")["dropEffect"], "none");
    assert!(pad(&mut s, "Accept"));
    assert_eq!(s.router.input.carry, "bag5");
    assert_eq!(s.state["moves"], 1);
    // Back puts it down where it was and is not the game's Back.
    assert!(pad(&mut s, "Back"));
    assert_eq!(s.router.input.carry, "");
    assert_eq!((s.state["ended"].as_bool(), s.state["quit"].is_null()), (Some(false), true));
    assert_eq!(s.state["bag"][5], "sword");
    // Accept on the item itself also puts it back. An empty slot lifts nothing.
    pad(&mut s, "DPadLeft");
    pad(&mut s, "Accept");
    assert_eq!(s.router.input.carry, "bag5");
    pad(&mut s, "Accept");
    assert_eq!(s.router.input.carry, "");
    pad(&mut s, "DPadLeft");
    pad(&mut s, "Accept");
    assert_eq!((s.router.input.focus.as_str(), s.router.input.carry.as_str()), ("bag4", ""));
    // A key travels from its ring to the bag.
    send(&mut s, json!({"type":"focus","node":"keys0"}));
    pad(&mut s, "Accept");
    pad(&mut s, "DPadLeft");
    assert_eq!(s.router.input.focus, "bag2");
    pad(&mut s, "Accept");
    assert_eq!(s.state["bag"][2], "kcopper");
    assert_eq!(s.state["keys"][0], Value::Null);
}

#[test]
fn keyboard_carry_survives_a_snapshot_and_yields_to_the_pointer() {
    let mut s = inventory();
    // A draggable with its own press keeps Enter. Shift+Enter lifts it.
    assert_eq!(s.router.input.focus, "gem");
    key(&mut s, "Enter");
    assert_eq!((s.state["inspected"].as_u64(), s.router.input.carry.as_str()), (Some(1), ""));
    send(&mut s, json!({"type":"key","key":"Enter","shift":true}));
    assert_eq!(s.router.input.carry, "gem");
    let started = s.router.trace.iter().rev().find(|e| e["kind"] == "dragstart").unwrap();
    assert_eq!(started["detail"]["input"], "keyboard");
    assert_eq!(started["detail"]["data"]["name"], "gem");
    key(&mut s, "Tab");
    key(&mut s, "ArrowRight");
    key(&mut s, "ArrowRight");
    assert_eq!((s.router.input.focus.as_str(), s.router.input.over.as_str()), ("bag2", "bag2"));
    let saved = s.snapshot();
    let digest = s.digest();
    assert_eq!(saved["interaction"]["carry"], "gem");
    key(&mut s, "Enter");
    assert_eq!(s.state["log"], "gem to bag 2 by keyboard");
    assert_eq!(s.state["bag"][2], "gem");
    s.restore(&saved).unwrap();
    assert_eq!(s.digest(), digest);
    assert_eq!((s.router.input.carry.as_str(), s.router.input.over.as_str()), ("gem", "bag2"));
    assert!(green(&s, "bag2"));
    // Escape cancels the carry before it reaches the game's shortcut.
    key(&mut s, "Escape");
    assert_eq!((s.router.input.carry.as_str(), s.state["quit"].is_null()), ("", true));
    key(&mut s, "Escape");
    assert_eq!(s.state["quit"], true);
    // Space lifts a plain slot. A pointer press takes over and the item goes back.
    send(&mut s, json!({"type":"focus","node":"bag0"}));
    key(&mut s, "Space");
    assert_eq!(s.router.input.carry, "bag0");
    let ends = s.state["ends"].as_u64().unwrap();
    let p = at(&s, "bag4");
    point(&mut s, "pointerdown", p);
    assert_eq!(s.router.input.carry, "");
    assert_eq!(s.state["ends"].as_u64().unwrap(), ends + 1);
    point(&mut s, "pointerup", p);
    assert_eq!(s.state["bag"][0], "sword");
    // An idle interaction serializes none of the drag fields.
    let idle = s.snapshot();
    assert!(idle["interaction"].get("carry").is_none() && idle["interaction"].get("over").is_none());
}

#[test]
fn rows_reorder_within_a_list_and_move_between_lists() {
    let doc = json!({"jsx":r#"
        function view(u){
          const s=u.state
          const rows=(list)=><list id={list} class="col" dropTarget onDrop="append" value={list} aria-label={list}>
            {s[list].map((name,i)=><button id={list+"-"+name} key={name} class="row" draggable dropTarget onDrop="insert"
               dragData={{list:list,name:name}} value={{list:list,index:i}}>{name}</button>)}</list>
          return <screen id="party">{rows("active")}{rows("reserve")}</screen>}
        function handle(e,s){
          if(e.action!=="insert"&&e.action!=="append")return
          const d=e.detail.data
          const list=e.action==="append"?e.value:e.value.list
          s[d.list]=s[d.list].filter(n=>n!==d.name)
          const target=s[list].filter(n=>n!==d.name)
          let at=target.length
          if(e.action==="insert"){
            const name=s[list].length>e.value.index?e.detail.to.slice(list.length+1):""
            const index=target.indexOf(name)
            at=index<0?target.length:index+(e.detail.fraction[1]>0.5?1:0)}
          s[list]=target.slice(0,at).concat([d.name]).concat(target.slice(at))
        }
    "#,"initial":{"active":["ann","bo","cy"],"reserve":["dee"]},
    "css":"screen{gap:20px}.col{flex-direction:column;width:120px;height:200px;background:#222222}.row{height:40px;flex-shrink:0}"});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    let lift = |s: &mut Surface, from: &str, to: &str, dy: f32| {
        let (a, b) = (at(s, from), at(s, to) + Vec2::new(0., dy));
        point(s, "pointerdown", a);
        point(s, "pointermove", b);
        point(s, "pointerup", b);
    };
    // The half of the row it lands on decides before or after.
    lift(&mut s, "active-ann", "active-cy", 12.);
    assert_eq!(s.state["active"], json!(["bo", "cy", "ann"]));
    lift(&mut s, "active-ann", "active-bo", -12.);
    assert_eq!(s.state["active"], json!(["ann", "bo", "cy"]));
    // Onto a row of the other list, then onto that list's empty space.
    lift(&mut s, "active-bo", "reserve-dee", -12.);
    assert_eq!(s.state["reserve"], json!(["bo", "dee"]));
    assert_eq!(s.state["active"], json!(["ann", "cy"]));
    let (a, space) = (at(&s, "reserve-dee"), s.tree.get("active").unwrap().bounds);
    let b = Vec2::new(space.center().x, space.hi().y - 10.);
    point(&mut s, "pointerdown", a);
    point(&mut s, "pointermove", b);
    assert_eq!(s.router.input.over, "active");
    point(&mut s, "pointerup", b);
    assert_eq!(s.state["active"], json!(["ann", "cy", "dee"]));
    // The keyboard does the same: lift, walk, drop. It lands in the middle
    // of the row, which this screen reads as before it.
    send(&mut s, json!({"type":"focus","node":"active-dee"}));
    key(&mut s, "Enter");
    assert_eq!(s.router.input.carry, "active-dee");
    key(&mut s, "ArrowUp");
    key(&mut s, "ArrowUp");
    assert_eq!(s.router.input.over, "active-ann");
    key(&mut s, "Enter");
    assert_eq!(s.state["active"], json!(["dee", "ann", "cy"]));
}
