//! The new controls on a world-space panel and under the player's
//! accessibility settings.
use super::*;
use crate::css::Sheet;
use glam::{Mat4, Vec2};

fn board() -> Value {
    json!({"jsx":r#"
      function view(u){
        const s=u.state
        return <screen id="root">
          <panel id="board" surface={u.game.pose} depth="always">
            <tabs id="pages" aria-label="Pages" value={s.page} onChange="page">
              <tab id="t1" value="bag">Bag</tab><tab id="t2" value="notes">Notes</tab>
            </tabs>
            <tabpanel id="pa" tabs="pages" value="bag">
              <panel id="slots" spatial>{[0,1,2].map(i=><button id={"s"+i} key={i} class="slot" value={i}
                 draggable={!!s.bag[i]} dragData={i} dropTarget onDrop="move">{s.bag[i]||""}</button>)}</panel>
              <select id="sort" aria-label="Sort" value={s.sort} onChange="sort">
                <option value="name">Name</option><option value="weight">Weight</option><option value="worth">Worth</option>
              </select>
              <text id="hint">Hold <span class="key">X</span> to <span class="big">grab</span></text>
            </tabpanel>
            <tabpanel id="pb" tabs="pages" value="notes">
              <textarea id="memo" aria-label="Memo" value={s.memo} onInput="memo"/>
            </tabpanel>
            <button id="ask" onPress="ask">Close</button>
            {s.ask && <dialog id="sure" aria-label="Sure?" onDismiss="no"><button id="yes" onPress="no">Yes</button></dialog>}
          </panel>
        </screen>}
      function handle(e,s){
        if(e.action==="page")s.page=e.detail.value
        if(e.action==="sort")s.sort=e.detail.value
        if(e.action==="memo")s.memo=e.detail.text
        if(e.action==="ask")s.ask=true
        if(e.action==="no"){s.ask=false;s.reason=e.detail.reason||"button"}
        if(e.action==="move"){const from=e.detail.data;const held=s.bag[from];s.bag[from]=s.bag[e.value];s.bag[e.value]=held;s.landed=e.detail.fraction}
      }
    "#,"initial":{"page":"bag","sort":"name","memo":"first line of the memo\nsecond","bag":["axe",null,null]},
    "css":"#board{width:480px;height:320px;flex-direction:column;gap:6px;padding:8px;background:#202830}
      tabs{gap:4px}tab{width:100px;height:30px;opacity:0.5;transition:opacity 200ms linear}tab:selected{opacity:1}
      #slots{gap:6px}.slot{width:60px;height:60px;background:#333333}.slot:dragover{background:#226622}
      select{width:160px;height:30px}option{height:26px}option:focus{background:#335577}listbox{background:#111111}
      textarea{width:300px;height:120px}#ask{width:100px;height:30px}.key{color:#ffcc00;font-weight:700}.big{font-size:24px}
      dialog{position:absolute;left:100px;top:80px;width:200px;height:100px;background:#443322}
      @media (prefers-contrast: more){tab:selected{border:2px solid #ffffff}.key{color:#ffffff}}
      @media (prefers-contrast: no-preference){#ask{background:#555555}}
      @media (prefers-reduced-motion: reduce) and (min-width: 100px){#hint{color:#00ff00}}"})
}
struct World {
    s: Surface,
    view: Viewport,
    vp: [f32; 16],
    game: Value,
    time: f32,
}
impl World {
    fn new(view: Viewport) -> Self {
        let mut w = Self {
            s: Surface::load(&build(&board())).unwrap(),
            view,
            vp: Mat4::perspective_rh(0.8, 1.6, 0.1, 100.).to_cols_array(),
            game: json!({"pose":{"origin":[-1.3,0.9,-3.2],"right":[2.5,0.,-0.7],"down":[0.,-1.7,0.]}}),
            time: 0.,
        };
        w.frame();
        w
    }
    fn frame(&mut self) {
        self.time += 16.;
        self.s
            .update(&self.game, self.view.clone(), self.time, Some(self.vp))
            .unwrap();
    }
    fn send(&mut self, e: Value) -> bool {
        let used = self.s.event(&e).unwrap_or_else(|err| panic!("{e}: {err}"));
        self.frame();
        used
    }
    fn at(&self, id: &str) -> Vec2 {
        let row = self.row(id);
        let p = row["hitPoint"].as_array().unwrap_or_else(|| panic!("{id} cannot be hit"));
        Vec2::new(p[0].as_f64().unwrap() as f32, p[1].as_f64().unwrap() as f32)
    }
    fn point(&mut self, kind: &str, p: Vec2) -> bool {
        self.send(json!({"type":kind,"x":p.x,"y":p.y,"id":1}))
    }
    fn tap(&mut self, id: &str) {
        let p = self.at(id);
        self.point("pointerdown", p);
        self.point("pointerup", p);
    }
    fn row(&self, id: &str) -> Value {
        self.s.inspect(0, 128, false)["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no row {id}"))
            .clone()
    }
    fn focus(&self) -> &str {
        &self.s.router.input.focus
    }
}
fn view() -> Viewport {
    Viewport {
        size: [800., 500.],
        ..Default::default()
    }
}

#[test]
fn new_controls_work_on_a_world_space_panel() {
    let mut w = World::new(view());
    // The panel is tilted: its right edge is further away and so smaller.
    let corners = w.row("board")["surface"]["corners"].clone();
    let side = |a: usize, b: usize| (corners[a][1].as_f64().unwrap() - corners[b][1].as_f64().unwrap()).abs();
    assert!(side(0, 3) > side(1, 2) + 4.);
    assert_eq!(w.row("t1")["surface"]["id"], "board");
    // Drag between slots with a projected pointer.
    let (a, c) = (w.at("s0"), w.at("s2"));
    w.point("pointerdown", a);
    w.point("pointermove", a.lerp(c, 0.5));
    w.point("pointermove", c);
    assert_eq!(w.s.router.input.over, "s2");
    assert!(w.s.tree.get("s2").unwrap().paint.bg[1] > 0.3);
    w.point("pointerup", c);
    assert_eq!(w.s.state["bag"], json!([null, null, "axe"]));
    // The drop position is measured on the panel, not on the screen.
    let landed = w.s.state["landed"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    assert!(landed.iter().all(|v| (0.2..=0.8).contains(v)), "{landed:?}");
    // Controller: directional focus and a carried drop on the same panel.
    w.send(json!({"type":"focus","node":"s2"}));
    w.send(json!({"type":"gamepad","key":"Accept"}));
    assert_eq!(w.s.router.input.carry, "s2");
    w.send(json!({"type":"gamepad","key":"DPadLeft"}));
    w.send(json!({"type":"gamepad","key":"DPadLeft"}));
    assert_eq!(w.focus(), "s0");
    w.send(json!({"type":"gamepad","key":"Accept"}));
    assert_eq!(w.s.state["bag"], json!(["axe", null, null]));
    // The select opens on the panel. Its list is projected with it and is
    // not clipped away by the panel's children.
    w.tap("sort");
    assert_eq!(w.s.router.input.popup, "sort");
    let list = w.row("sort/list");
    assert_eq!(list["surface"]["id"], "board");
    assert!(list["bounds"]["height"].as_f64().unwrap() > 40.);
    w.tap("sort/option2");
    assert_eq!(w.s.state["sort"], "worth");
    assert_eq!(w.s.router.input.popup, "");
    w.send(json!({"type":"key","key":"ArrowUp"}));
    assert_eq!(w.s.state["sort"], "weight");
    // Rich text is laid out and drawn on the panel.
    let hint = w.s.tree.get("hint").unwrap();
    assert_eq!(hint.paragraph.as_ref().unwrap().styles.len(), 4);
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&w.s).unwrap();
    assert_eq!(atlas.dropped, 0);
    assert!(atlas.quads.iter().any(|q| q[1][3] < -10000. && q[5][0] > 0.99 && q[5][2] < 0.01 && q[7][2] != 0.));
    // Tabs by projected press, then the shoulder key back again.
    w.tap("t2");
    assert_eq!(w.s.state["page"], "notes");
    assert!(w.s.tree.get("memo").unwrap().visible && !w.s.tree.get("s0").is_some_and(|n| n.visible));
    // A press in the projected textarea focuses it and places the caret
    // on the line and near the character under the pointer.
    let memo = w.s.tree.get("memo").unwrap().bounds;
    let first = Vec2::new(memo.x + memo.width * 0.4, memo.y + memo.height * 0.12);
    w.point("pointerdown", first);
    w.point("pointerup", first);
    assert_eq!(w.focus(), "memo");
    let caret = w.row("memo")["selection"].clone();
    assert_eq!(caret["line"], 0);
    let offset = caret["caret"].as_u64().unwrap();
    assert!(offset > 3 && offset < 22, "{caret}");
    w.send(json!({"type":"text","text":"|"}));
    assert_eq!(w.s.state["memo"].as_str().unwrap().find('|'), Some(offset as usize));
    // Lower down the same press lands on the second line.
    let second = Vec2::new(memo.x + memo.width * 0.2, memo.y + memo.height * 0.33);
    w.point("pointerdown", second);
    w.point("pointerup", second);
    assert_eq!(w.row("memo")["selection"]["line"], 1);
    w.send(json!({"type":"gamepad","key":"TabPrevious"}));
    assert_eq!(w.s.state["page"], "bag");
    // A dialog on the panel traps focus, closes on Back and restores it.
    w.tap("ask");
    assert_eq!(w.focus(), "yes");
    assert_eq!(w.row("sure")["surface"]["id"], "board");
    w.send(json!({"type":"gamepad","key":"Back"}));
    assert_eq!((w.s.state["reason"].as_str(), w.focus()), (Some("back"), "ask"));
    // A press on the bare screen beside the panel dismisses it too.
    w.tap("ask");
    w.point("pointerdown", Vec2::new(790., 490.));
    assert_eq!(w.s.state["reason"], "backdrop");
}

#[test]
fn contrast_and_reduced_motion_queries_and_text_scale_reach_new_controls() {
    let mut w = World::new(view());
    let tab = |w: &World, id: &str| w.s.tree.get(id).unwrap().clone();
    assert_eq!(tab(&w, "t1").paint.border_width, 0.);
    assert!(w.s.tree.get("ask").unwrap().paint.bg[0] > 0.3);
    let key = |w: &World| w.s.tree.get("hint").unwrap().paragraph.as_ref().unwrap().styles[1].color;
    assert!(key(&w)[2] < 0.01);
    assert_eq!(w.s.tree.get("hint").unwrap().paint.color, [1., 1., 1., 1.]);
    // Without the preference a newly selected tab fades in.
    w.send(json!({"type":"focus","node":"t1"}));
    w.send(json!({"type":"key","key":"ArrowRight"}));
    w.frame();
    let fading = tab(&w, "t2").alpha;
    assert!(fading > 0.5 && fading < 1., "{fading}");
    // More contrast: the selected tab gains a border, a span loses its tint
    // and the rule for players without the preference stops applying.
    w.view.contrast = true;
    w.frame();
    assert_eq!(tab(&w, "t2").paint.border_width, 2.);
    assert_eq!(tab(&w, "t1").paint.border_width, 0.);
    w.send(json!({"type":"key","key":"ArrowLeft"}));
    assert_eq!(key(&w), [1., 1., 1., 1.]);
    assert_eq!(w.s.tree.get("ask").unwrap().paint.bg[3], 0.);
    // Reduced motion: the query matches and the tab change is immediate.
    w.view.reduced_motion = true;
    w.frame();
    assert_eq!(w.s.tree.get("hint").unwrap().paint.color, [0., 1., 0., 1.]);
    w.send(json!({"type":"key","key":"ArrowRight"}));
    assert_eq!(tab(&w, "t2").alpha, 1.);
    assert_eq!(tab(&w, "t1").alpha, 0.5);
    w.send(json!({"type":"key","key":"ArrowLeft"}));
    // Text scale enlarges tabs, the select and its options, rich runs and
    // the editor together.
    let size = |w: &World, id: &str| w.s.tree.get(id).unwrap().paint.text.size;
    let runs = |w: &World| {
        let p = w.s.tree.get("hint").unwrap().paragraph.clone().unwrap();
        (p.styles[0].text.size, p.styles[3].text.size, p.size[1])
    };
    w.tap("sort");
    let before = (size(&w, "t1"), size(&w, "sort/value"), size(&w, "sort/option1"), runs(&w));
    assert_eq!(before, (16., 16., 16., (16., 24., before.3.2)));
    w.view.text_scale = 1.5;
    w.frame();
    let after = (size(&w, "t1"), size(&w, "sort/value"), size(&w, "sort/option1"), runs(&w));
    assert_eq!((after.0, after.1, after.2), (24., 24., 24.));
    assert_eq!((after.3.0, after.3.1), (24., 36.));
    assert!(after.3.2 > before.3.2 * 1.4);
    assert_eq!(w.s.router.input.popup, "sort");
    w.send(json!({"type":"key","key":"Escape"}));
    w.tap("t2");
    assert_eq!(size(&w, "memo"), 24.);
    assert!(Sheet::parse("@media (prefers-contrast: less){a{color:red}}").unwrap_err().contains("prefers-contrast"));
}
