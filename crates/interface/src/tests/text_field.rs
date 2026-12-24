use super::*;

pub(super) fn editor(value: &str, style: &str) -> Surface {
    let doc = json!({"jsx":r#"
        function view(u){return <screen>
          <input id="line" aria-label="Name" value={u.state.value} placeholder="Name"
               onInput="write" onSelect="mark" onKey="move" onSubmit="send"/>
          <input id="next" aria-label="Other"/>
        </screen>}
        function handle(e,s){
          if(e.action==="write"){s.value=e.detail.text;s.writes++;s.after=e.detail.selection}
          if(e.action==="mark")s.mark=e.detail
          if(e.action==="move")s.key=e.detail.key
          if(e.action==="send")s.sent=e.detail.text
          if(e.action==="shortcut")s.shortcut=true
        }
    "#,"initial":{"value":value,"writes":0},"hotKeys":{"ArrowLeft":"shortcut","KeyA":"shortcut"},
    "css":format!("screen{{flex-direction:column}}input{{width:320px;height:42px;padding:4px;font-size:18px}}#line{{{style}}}")});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
fn row(s: &Surface) -> Value {
    s.inspect(0, 32, false)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "line")
        .unwrap()
        .clone()
}
fn send(s: &mut Surface, event: Value) {
    assert!(s.event(&event).unwrap(), "{event}");
    tick(s, s.last_ms / 16. + 1., Value::Null);
}
fn key(s: &mut Surface, k: &str) {
    send(s, json!({"type":"key","key":k}));
}
fn select(s: &mut Surface, anchor: usize, caret: usize) {
    send(s, json!({"type":"selection","anchor":anchor,"caret":caret}));
}

#[test]
fn whole_graphemes_and_utf16_survive_batched_edits() {
    let mut s = editor("ae\u{301}👩🏽‍🚀🇦🇺ז", ""); // five graphemes, fifteen UTF-16 units
    let first = row(&s);
    assert_eq!(first["selection"]["length"], 5);
    assert_eq!(first["selection"]["utf16"]["caret"], 15);
    key(&mut s, "ArrowLeft");
    assert_eq!(s.state["key"], "ArrowLeft");
    assert_eq!(s.state["shortcut"], Value::Null);
    send(&mut s, json!({"type":"key","key":"ArrowLeft","shift":true}));
    let selected = row(&s);
    assert_eq!(
        selected["selection"]["utf16"],
        json!({"anchor":14,"caret":10})
    );
    assert_eq!(s.state["mark"], json!({"anchor":4,"caret":3}));
    assert_eq!(s.state["writes"], 0);
    assert_eq!(
        selected["selection"]["highlights"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    for e in [
        json!({"type":"key","key":"Delete"}),    // flag selection
        json!({"type":"key","key":"Backspace"}), // skin tone + ZWJ + rocket
        json!({"type":"key","key":"Home"}),
        json!({"type":"key","key":"ArrowRight"}),
        json!({"type":"key","key":"Delete"}), // base + accent
        json!({"type":"text","text":"é\r\n"}),
        json!({"type":"key","key":"Enter"}),
    ] {
        assert!(s.event(&e).unwrap());
    }
    tick(&mut s, 4., Value::Null);
    assert_eq!(s.state["value"], "aéז");
    assert_eq!(s.state["sent"], s.state["value"]);
    assert_eq!(s.state["writes"], 4);
    assert_eq!(s.state["after"], json!({"anchor":2,"caret":2}));
    key(&mut s, "End");
    key(&mut s, "Delete");
    key(&mut s, "Home");
    key(&mut s, "Backspace");
    assert_eq!(s.state["writes"], 4);
    send(&mut s, json!({"type":"key","key":"KeyA","control":true}));
    assert_eq!(s.state["mark"], json!({"anchor":0,"caret":3}));
    send(&mut s, json!({"type":"text","text":"Hi"}));
    assert_eq!(s.state["value"], "Hi");
    assert_eq!(s.state["shortcut"], Value::Null);
}

#[test]
fn adjacent_clusters_can_reform_across_a_splice() {
    let mut s = editor("aa", "");
    select(&mut s, 1, 1);
    send(&mut s, json!({"type":"text","text":"\u{301}"}));
    assert_eq!(s.state["after"]["caret"], 1);
    key(&mut s, "Backspace");
    assert_eq!(s.state["value"], "a");
    send(&mut s, json!({"type":"text","text":"👩🚀"}));
    select(&mut s, 1, 1);
    send(&mut s, json!({"type":"text","text":"\u{200d}"}));
    assert_eq!(s.state["after"]["caret"], 1);
    key(&mut s, "Backspace");
    assert_eq!(s.state["value"], "a");
}

#[test]
fn ime_replaces_only_the_selected_graphemes_once_and_survives_restore() {
    let mut s = editor("Abe!", "");
    select(&mut s, 3, 1);
    send(&mut s, json!({"type":"composition","text":"n"}));
    send(&mut s, json!({"type":"composition","text":"ni"}));
    let preview = row(&s);
    assert_eq!(preview["value"], "Abe!");
    assert_eq!(preview["text"], "Ani!");
    assert_eq!(preview["selection"]["composing"], true);
    assert!(
        preview["selection"]["highlights"][0]["height"]
            .as_f64()
            .unwrap()
            < 4.
    );
    assert_eq!(s.state["writes"], 0);
    key(&mut s, "Backspace");
    key(&mut s, "Enter");
    assert_eq!(s.state["sent"], Value::Null);
    assert_eq!(s.state["writes"], 0);
    let saved = s.snapshot();
    let before = s.digest();
    send(&mut s, json!({"type":"compositionend","text":""}));
    assert_eq!(row(&s)["text"], "Abe!");
    assert_eq!(s.state["writes"], 0);
    send(&mut s, json!({"type":"text","text":"你"}));
    let expected = s.digest();
    s.restore(&saved).unwrap();
    assert_eq!(s.digest(), before);
    assert_eq!(row(&s), preview);
    send(&mut s, json!({"type":"compositionend","text":"你"}));
    assert_eq!(s.digest(), expected);
    assert_eq!(s.state["value"], "A你!");
    assert_eq!(s.state["writes"], 1);
    assert_eq!(s.state["after"], json!({"anchor":2,"caret":2}));
    send(&mut s, json!({"type":"composition","text":"uncommitted"}));
    key(&mut s, "Tab");
    assert!(s.router.input.composing.is_empty());
    assert!(
        !s.event(&json!({"type":"compositionend","node":"line","text":"stale"}))
            .unwrap()
    );
    send(&mut s, json!({"type":"text","text":"different"}));
    assert_eq!(s.tree.get("next").unwrap().text, "different");
    key(&mut s, "Tab");
    assert_eq!(row(&s)["selection"]["caret"], 2);
}

#[test]
fn damaged_ranges_and_text_limits_cannot_mutate_committed_text() {
    let max = editing::MAX_BYTES;
    let len = 16;
    let mut s = editor(&"W".repeat(len), "");
    select(&mut s, len, len - 1);
    let before = s.digest();
    let over_by_one_utf8 = format!("{}é", "a".repeat(max - len));
    let over_by_one_ascii = "a".repeat(max - len + 2);
    for event in [
        json!({"type":"selection","anchor":0,"caret":len + 1}),
        json!({"type":"selection","anchor":-1,"caret":0}),
        json!({"type":"selection","anchor":0,"caret":1.25}),
        json!({"type":"text","text":42}),
        json!({"type":"text","text":over_by_one_utf8}),
        json!({"type":"composition","text":over_by_one_ascii}),
        json!({"type":"text","text":"x".repeat(max + 1)}),
    ] {
        assert!(s.event(&event).is_err());
        assert_eq!(s.digest(), before);
    }
    let mut bad = s.snapshot();
    bad["state"]["value"] = json!("x");
    bad["interaction"]["selections"]["line"]["anchor"] = json!(max + 1);
    assert!(s.restore(&bad).is_err());
    assert_eq!(s.digest(), before);
    send(&mut s, json!({"type":"text","text":"x"}));
    assert!(s.state["value"].as_str().unwrap().ends_with('x'));
    let mut shortened = s.snapshot();
    shortened["state"]["value"] = json!("👩🏽‍🚀");
    shortened["interaction"]["selections"]["retired"] = json!({"anchor":1,"caret":1});
    s.restore(&shortened).unwrap();
    assert_eq!(row(&s)["selection"]["caret"], 1);
    assert_eq!(s.router.input.selections.len(), 1);
    key(&mut s, "Backspace");
    assert_eq!(s.state["value"], "");
    assert_eq!(row(&s)["text"], "Name");
    assert_eq!(row(&s)["selection"]["length"], 0);
    assert_eq!(row(&s)["selection"]["caretBounds"]["x"], 4.);
}

#[test]
fn clipped_draw_geometry_tracks_movement_pointer_selection_and_case_mapping() {
    let mut s = editor("abßcdefghij klmnop", "width:90px;text-transform:uppercase");
    let end = row(&s);
    assert_eq!(end["text"], "ABSSCDEFGHIJ KLMNOP");
    assert_eq!(end["selection"]["length"], 18);
    assert_eq!(end["overflow"], true);
    assert_eq!(
        s.tree
            .get("line")
            .unwrap()
            .paragraph
            .as_ref()
            .unwrap()
            .lines
            .len(),
        1
    );
    let caret = |s: &Surface| row(s)["selection"]["caretBounds"]["x"].as_f64().unwrap();
    let right = caret(&s);
    assert!(right <= 86. && right > 80.);
    key(&mut s, "Home");
    assert_eq!(caret(&s), 4.);
    select(&mut s, 2, 2);
    let left = caret(&s);
    key(&mut s, "ArrowRight");
    let after = caret(&s);
    assert!(after - left > 12.);
    for (event, x) in [
        ("pointerdown", after),
        ("pointermove", left),
        ("pointerup", left),
    ] {
        send(&mut s, json!({"type":event,"x":x,"y":18.}));
    }
    assert_eq!(s.state["mark"], json!({"anchor":3,"caret":2}));
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    let field = s.tree.get("line").unwrap().field.as_ref().unwrap();
    assert_eq!(field.bands.len(), 1);
    assert!(
        atlas
            .quads
            .iter()
            .any(|q| q[0] == field.caret.unwrap().coords())
    );
    assert!(atlas.quads.iter().any(|q| q[0] == field.bands[0].coords()));
    let clip = s.tree.get("line").unwrap().content;
    for q in &atlas.quads {
        let [x, y, w, h] = q[0];
        assert!(x >= clip.x && x + w <= clip.x + clip.width + 0.001);
        assert!(y >= clip.y && y + h <= clip.y + clip.height + 0.001);
    }
    key(&mut s, "Delete");
    assert_eq!(s.state["value"], "abcdefghij klmnop");
}

#[test]
fn rtl_and_unfocused_fields_report_directed_selections_without_extra_carets() {
    let mut s = editor("אבג", "direction:rtl");
    let x = |s: &Surface| row(s)["selection"]["caretBounds"]["x"].as_f64().unwrap();
    let end = x(&s);
    key(&mut s, "ArrowRight");
    assert!(x(&s) > end);
    assert_eq!(row(&s)["selection"]["caret"], 2);
    key(&mut s, "ArrowLeft");
    assert_eq!(x(&s), end);
    send(&mut s, json!({"type":"key","key":"Home","shift":true}));
    assert_eq!(s.state["mark"], json!({"anchor":3,"caret":0}));
    assert_eq!(
        row(&s)["selection"]["highlights"].as_array().unwrap().len(),
        1
    );
    key(&mut s, "Tab");
    let inactive = row(&s);
    assert!(inactive["selection"]["caretBounds"].is_null());
    assert_eq!(inactive["selection"]["highlights"], json!([]));
    assert_eq!(inactive["selection"]["caret"], 0);
}
