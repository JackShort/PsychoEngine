use super::*;

fn area(value: &str, style: &str, attributes: &str) -> Surface {
    let doc = json!({"jsx":format!(r#"
        function view(u){{return <screen>
          <textarea id="notes" aria-label="Notes" value={{u.state.value}} placeholder="Write here"
               onInput="write" onSelect="mark" onSubmit="send" {attributes}/>
          <button id="next">Next</button>
        </screen>}}
        function handle(e,s){{
          if(e.action==="write"){{s.value=e.detail.text;s.writes++;s.after=e.detail.selection}}
          if(e.action==="mark")s.mark=e.detail
          if(e.action==="send")s.sent=e.detail.text
        }}
    "#),"initial":{"value":value,"writes":0},
    "css":format!("screen{{flex-direction:column}}textarea{{width:208px;height:96px;padding:4px;font-size:16px;line-height:20px}}button{{height:30px}}#notes{{{style}}}")});
    let mut s = Surface::load(&build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
fn row(s: &Surface) -> Value {
    s.inspect(0, 32, false)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "notes")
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
fn hold(s: &mut Surface, k: &str, modifier: &str) {
    send(s, json!({"type":"key","key":k,modifier:true}));
}
fn select(s: &mut Surface, anchor: usize, caret: usize) {
    send(s, json!({"type":"selection","anchor":anchor,"caret":caret}));
}
fn caret(s: &Surface) -> (u64, u64, f64, f64) {
    let sel = &row(s)["selection"];
    (
        sel["caret"].as_u64().unwrap(),
        sel["line"].as_u64().unwrap(),
        sel["caretBounds"]["x"].as_f64().unwrap_or(-1.),
        sel["caretBounds"]["y"].as_f64().unwrap_or(-1.),
    )
}

const PROSE: &str = "The quick brown fox jumps over the lazy dog and keeps running";

#[test]
fn wrapped_lines_move_by_character_word_line_and_document() {
    let mut s = area(PROSE, "", "");
    let first = row(&s);
    let lines = first["selection"]["lines"].as_u64().unwrap();
    assert!(lines >= 3, "{lines} lines");
    assert_eq!(first["role"], "textbox");
    // The caret starts at the end of the document, on the last visual line.
    assert_eq!(caret(&s).0, PROSE.len() as u64);
    assert_eq!(caret(&s).1, lines - 1);
    hold(&mut s, "Home", "control");
    assert_eq!(caret(&s), (0, 0, 4., 4.));
    key(&mut s, "ArrowRight");
    assert_eq!(caret(&s).0, 1);
    hold(&mut s, "ArrowRight", "control");
    assert_eq!(caret(&s).0, 3); // after "The"
    hold(&mut s, "ArrowRight", "control");
    assert_eq!(caret(&s).0, 9); // after "quick"
    hold(&mut s, "ArrowLeft", "control");
    assert_eq!(caret(&s).0, 4); // before "quick"
    // End stays on the first visual line although its offset also starts the next.
    key(&mut s, "End");
    let (end, line, x, y) = caret(&s);
    assert_eq!(line, 0);
    assert!(end > 10 && x > 100. && y == 4.);
    assert_eq!(row(&s)["selection"]["upstream"], true);
    // The same offset without the affinity is the start of line two.
    select(&mut s, end as usize, end as usize);
    assert_eq!(caret(&s), (end, 1, 4., 24.));
    key(&mut s, "Home");
    assert_eq!(caret(&s).0, end);
    key(&mut s, "End");
    let (second, line, ..) = caret(&s);
    assert!(second > end && line == 1);
    // Up and Down keep the horizontal position they started from.
    select(&mut s, 6, 6);
    let x = caret(&s).2;
    key(&mut s, "ArrowDown");
    let below = caret(&s);
    assert_eq!(below.1, 1);
    assert!((below.2 - x).abs() < 6., "{} against {x}", below.2);
    key(&mut s, "ArrowDown");
    key(&mut s, "ArrowUp");
    key(&mut s, "ArrowUp");
    assert_eq!(caret(&s).0, 6);
    key(&mut s, "ArrowUp");
    assert_eq!(caret(&s).0, 0);
    hold(&mut s, "End", "control");
    assert_eq!(caret(&s).0, PROSE.len() as u64);
    key(&mut s, "ArrowDown");
    assert_eq!(caret(&s).0, PROSE.len() as u64);
    assert_eq!(s.state["writes"], 0);
    // Shift extends across lines and each line gets its own highlight.
    select(&mut s, 2, 2);
    send(&mut s, json!({"type":"key","key":"ArrowDown","shift":true}));
    send(&mut s, json!({"type":"key","key":"ArrowDown","shift":true}));
    let marked = row(&s);
    assert_eq!(marked["selection"]["anchor"], 2);
    assert_eq!(marked["selection"]["highlights"].as_array().unwrap().len(), 3);
    assert_eq!(s.state["mark"]["anchor"], 2);
    // Word deletion removes one word and its batch needs no fresh layout.
    hold(&mut s, "Home", "control");
    for event in [
        json!({"type":"key","key":"Delete","control":true}),
        json!({"type":"key","key":"Delete"}),
        json!({"type":"key","key":"End","control":true}),
        json!({"type":"key","key":"Backspace","control":true}),
    ] {
        assert!(s.event(&event).unwrap());
    }
    tick(&mut s, 90., Value::Null);
    assert_eq!(
        s.state["value"],
        "quick brown fox jumps over the lazy dog and keeps "
    );
}

#[test]
fn enter_breaks_lines_and_submission_is_a_choice() {
    let mut s = area("one", "height:140px", "");
    key(&mut s, "Enter");
    send(&mut s, json!({"type":"text","text":"two\r\nthree\rfour\u{2028}five"}));
    assert_eq!(s.state["value"], "one\ntwo\nthree\nfour\nfive");
    assert_eq!(row(&s)["selection"]["lines"], 5);
    assert_eq!(s.state["sent"], Value::Null);
    hold(&mut s, "Enter", "control");
    assert_eq!(s.state["sent"], s.state["value"]);
    // Home and End stop at the authored break, and the break is one step.
    select(&mut s, 5, 5);
    key(&mut s, "End");
    assert_eq!(caret(&s), (7, 1, caret(&s).2, 24.));
    key(&mut s, "ArrowRight");
    assert_eq!(caret(&s), (8, 2, 4., 44.));
    key(&mut s, "Backspace");
    assert_eq!(s.state["value"], "one\ntwothree\nfour\nfive");
    // A selected break draws a tail on its own line.
    select(&mut s, 3, 4);
    assert_eq!(row(&s)["selection"]["highlights"].as_array().unwrap().len(), 1);
    let mut chat = area("hi", "", r#"submit="enter""#);
    key(&mut chat, "Enter");
    assert_eq!(chat.state["sent"], "hi");
    assert_eq!(chat.state["writes"], 0);
    send(&mut chat, json!({"type":"key","key":"Enter","shift":true}));
    assert_eq!(chat.state["value"], "hi\n");
    // Tab still leaves the field for the next control.
    key(&mut chat, "Tab");
    assert_eq!(chat.router.input.focus, "next");
    send(&mut chat, json!({"type":"gamepad","key":"DPadUp"}));
    assert_eq!(chat.router.input.focus, "notes");
    let semantic = chat.tree.semantics();
    let field = semantic.iter().find(|n| n["id"] == "notes").unwrap();
    assert_eq!(field["multiline"], true);
    assert_eq!(field["value"], "hi\n");
    assert_eq!(field["selection"]["utf16"]["caret"], 3);
}

#[test]
fn pointer_places_extends_and_widens_across_lines() {
    let mut s = area(PROSE, "", "");
    let bounds = s.tree.get("notes").unwrap().bounds;
    let at = |x: f32, line: f32| (bounds.x + 4. + x, bounds.y + 4. + line * 20. + 10.);
    let (x, y) = at(60., 1.);
    send(&mut s, json!({"type":"pointerdown","x":x,"y":y}));
    let placed = caret(&s);
    assert_eq!(placed.1, 1);
    assert!((placed.2 - 64.).abs() < 6.);
    let (x2, y2) = at(20., 2.);
    send(&mut s, json!({"type":"pointermove","x":x2,"y":y2}));
    send(&mut s, json!({"type":"pointerup","x":x2,"y":y2}));
    let dragged = row(&s);
    assert_eq!(dragged["selection"]["anchor"], placed.0);
    assert!(dragged["selection"]["caret"].as_u64().unwrap() > placed.0);
    assert_eq!(dragged["selection"]["line"], 2);
    assert_eq!(dragged["selection"]["highlights"].as_array().unwrap().len(), 2);
    // Shift and a press extend from the anchor that is already there.
    let (x3, y3) = at(2., 0.);
    send(&mut s, json!({"type":"pointerdown","x":x3,"y":y3,"shift":true}));
    send(&mut s, json!({"type":"pointerup","x":x3,"y":y3,"shift":true}));
    assert_eq!(s.state["mark"], json!({"anchor":placed.0,"caret":0}));
    // Two presses take the word and three take the authored line.
    let (x4, y4) = at(50., 0.);
    send(&mut s, json!({"type":"pointerdown","x":x4,"y":y4,"clicks":2}));
    send(&mut s, json!({"type":"pointerup","x":x4,"y":y4}));
    assert_eq!(s.state["mark"], json!({"anchor":4,"caret":9}));
    send(&mut s, json!({"type":"touchstart","x":x4,"y":y4,"clicks":3,"id":7}));
    send(&mut s, json!({"type":"touchend","x":x4,"y":y4,"id":7}));
    assert_eq!(s.state["mark"], json!({"anchor":0,"caret":PROSE.len()}));
    // A press past the end of a wrapped line stays on that line.
    let (x5, y5) = at(199., 0.);
    send(&mut s, json!({"type":"pointerdown","x":x5,"y":y5}));
    send(&mut s, json!({"type":"pointerup","x":x5,"y":y5}));
    assert_eq!(caret(&s).1, 0);
}

#[test]
fn caret_stays_in_view_until_a_wheel_moves_the_text() {
    let text = (1..=12)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut s = area(&text, "height:68px", "");
    // Three lines fit. The caret at the end pulls the last line into view.
    let node = |s: &Surface| {
        let n = s.tree.get("notes").unwrap();
        (n.scroll, n.scroll_limit)
    };
    assert_eq!(node(&s), (180., 180.));
    assert_eq!(caret(&s).3, 44.);
    hold(&mut s, "Home", "control");
    assert_eq!(node(&s).0, 0.);
    for _ in 0..3 {
        key(&mut s, "ArrowDown");
    }
    assert_eq!(node(&s).0, 20.);
    assert_eq!(caret(&s).3, 44.);
    key(&mut s, "ArrowUp");
    assert_eq!(node(&s).0, 20.);
    key(&mut s, "PageDown");
    assert_eq!(caret(&s).1, 4);
    // The wheel may leave the caret behind, and the glyphs stay clipped.
    let bounds = s.tree.get("notes").unwrap().bounds.center();
    send(&mut s, json!({"type":"wheel","x":bounds.x,"y":bounds.y,"delta":120}));
    assert_eq!(node(&s).0, 160.);
    assert!(row(&s)["selection"]["caretBounds"].is_null());
    assert_eq!(s.router.input.scroll["notes"], 160.);
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    let clip = s.tree.get("notes").unwrap().content;
    let at = s.tree.get("notes").unwrap().matrix.translation;
    assert!(atlas.text > 10);
    for q in atlas
        .quads
        .iter()
        .filter(|q| q[7][2] != 0. && q[1][2] == at.x && q[2][2] == at.y)
    {
        let [x, y, w, h] = q[0];
        assert!(x >= clip.x - 0.001 && x + w <= clip.x + clip.width + 0.001);
        assert!(y >= clip.y - 0.001 && y + h <= clip.y + clip.height + 0.001, "{y} {h}");
    }
    // Typing brings the caret back.
    send(&mut s, json!({"type":"text","text":"!"}));
    assert!(node(&s).0 < 100.);
    assert!(!row(&s)["selection"]["caretBounds"].is_null());
    let saved = s.snapshot();
    let digest = s.digest();
    key(&mut s, "ArrowDown");
    s.restore(&saved).unwrap();
    assert_eq!(s.digest(), digest);
    assert_eq!(s.tree.get("notes").unwrap().scroll, saved["interaction"]["scroll"]["notes"]);
}

#[test]
fn bidirectional_lines_keep_one_caret_per_boundary() {
    // Hebrew, Latin and Arabic in a right-to-left field, wide enough to wrap.
    let text = "שלום world مرحبا again שלום עולם and more text";
    let mut s = area(text, "direction:rtl", "");
    let lines = row(&s)["selection"]["lines"].as_u64().unwrap();
    assert!(lines >= 2);
    assert_eq!(row(&s)["selection"]["length"], text.chars().count());
    hold(&mut s, "Home", "control");
    // A right-to-left line starts at its right edge.
    let start = caret(&s);
    assert_eq!((start.0, start.1), (0, 0));
    assert!(start.2 > 190.);
    // Left is forward in this field and each step crosses one grapheme.
    key(&mut s, "ArrowLeft");
    let one = caret(&s);
    assert_eq!(one.0, 1);
    assert!(one.2 < start.2);
    key(&mut s, "ArrowRight");
    assert_eq!(caret(&s).0, 0);
    hold(&mut s, "ArrowLeft", "control");
    assert_eq!(caret(&s).0, 4); // after the first Hebrew word
    // Crossing into the embedded Latin run jumps to its far side and walks back.
    key(&mut s, "ArrowLeft");
    let latin_start = caret(&s);
    key(&mut s, "ArrowLeft");
    let latin_next = caret(&s);
    assert!(latin_next.2 > latin_start.2, "Latin advances rightwards inside the RTL line");
    // A selection across the direction change is drawn as separate visual pieces.
    select(&mut s, 2, 8);
    let pieces = row(&s)["selection"]["highlights"].as_array().unwrap().len();
    assert!(pieces >= 2, "{pieces} highlight pieces");
    // Down lands on the next visual line near the same position, then End and Home work per line.
    select(&mut s, 3, 3);
    let from = caret(&s);
    key(&mut s, "ArrowDown");
    let down = caret(&s);
    assert_eq!(down.1, 1);
    assert!((down.2 - from.2).abs() < 14., "{} against {}", down.2, from.2);
    key(&mut s, "Home");
    let home = caret(&s);
    assert_eq!(home.1, 1);
    key(&mut s, "End");
    let end = caret(&s);
    assert!(end.0 > home.0);
    // Every offset has exactly one caret and they never leave the field.
    let content = s.tree.get("notes").unwrap().content;
    for offset in 0..=text.chars().count() {
        select(&mut s, offset, offset);
        let (at, _, x, y) = caret(&s);
        assert_eq!(at, offset as u64);
        assert!(x >= content.x as f64 && x <= (content.x + content.width) as f64, "{offset}: {x}");
        assert!(y >= content.y as f64, "{offset}: {y}");
    }
    // Text typed into the Latin run lands in logical order.
    select(&mut s, 7, 7);
    send(&mut s, json!({"type":"text","text":"X"}));
    assert_eq!(s.state["value"], text.replacen("wo", "woX", 1));
    let semantic = s.tree.semantics();
    assert_eq!(semantic.iter().find(|n| n["id"] == "notes").unwrap()["rtl"], true);
}

#[test]
fn composition_previews_in_place_across_lines() {
    let mut s = area("alpha\nbeta gamma", "", "");
    select(&mut s, 6, 10);
    send(&mut s, json!({"type":"composition","text":"に"}));
    send(&mut s, json!({"type":"composition","text":"にほ"}));
    let preview = row(&s);
    assert_eq!(preview["value"], "alpha\nbeta gamma");
    assert_eq!(preview["text"], "alpha\nにほ gamma");
    assert_eq!(preview["selection"]["composing"], true);
    assert_eq!(preview["selection"]["line"], 1);
    let underline = &preview["selection"]["highlights"];
    assert_eq!(underline.as_array().unwrap().len(), 1);
    assert!(underline[0]["height"].as_f64().unwrap() < 4.);
    assert!(underline[0]["y"].as_f64().unwrap() > 24.);
    assert_eq!(s.state["writes"], 0);
    // Movement and line breaks wait for the composition to finish.
    key(&mut s, "ArrowUp");
    key(&mut s, "Enter");
    key(&mut s, "PageDown");
    assert_eq!(row(&s), preview);
    let saved = s.snapshot();
    send(&mut s, json!({"type":"compositionend","text":""}));
    assert_eq!(row(&s)["text"], "alpha\nbeta gamma");
    assert_eq!(row(&s)["selection"]["anchor"], 6);
    s.restore(&saved).unwrap();
    assert_eq!(row(&s), preview);
    send(&mut s, json!({"type":"compositionend","text":"日本"}));
    assert_eq!(s.state["value"], "alpha\n日本 gamma");
    assert_eq!(s.state["writes"], 1);
    assert_eq!(s.state["after"], json!({"anchor":8,"caret":8}));
    // A composition that wraps keeps its caret on the line where it ends.
    send(&mut s, json!({"type":"composition","text":"かな".repeat(12)}));
    let long = row(&s);
    assert!(long["selection"]["lines"].as_u64().unwrap() >= 3);
    assert!(long["selection"]["highlights"].as_array().unwrap().len() >= 2);
    send(&mut s, json!({"type":"key","key":"Escape"}));
    assert!(s.router.input.composing.is_empty());
    key(&mut s, "Tab");
    assert!(!s.event(&json!({"type":"compositionend","node":"notes","text":"late"})).unwrap());
}

#[test]
fn clipboard_goes_through_the_host_and_paste_keeps_line_breaks() {
    let mut s = area("copy this line\nand that", "", "");
    select(&mut s, 5, 9);
    assert!(s.event(&json!({"type":"copy"})).unwrap());
    let out = s.take_commands();
    assert_eq!(
        out,
        vec![json!({"kind":"platform","name":"clipboard","data":{"text":"this"}})]
    );
    assert_eq!(s.state["writes"], 0);
    send(&mut s, json!({"type":"key","key":"KeyX","control":true}));
    assert_eq!(s.take_commands()[0]["data"]["text"], "this");
    assert_eq!(s.state["value"], "copy  line\nand that");
    send(&mut s, json!({"type":"paste","text":"a\r\nb"}));
    assert_eq!(s.state["value"], "copy a\nb line\nand that");
    assert_eq!(s.state["after"], json!({"anchor":8,"caret":8}));
    // Nothing selected copies nothing, and an oversized paste is refused whole.
    assert!(s.event(&json!({"type":"copy"})).unwrap());
    assert!(s.take_commands().is_empty());
    let before = s.digest();
    assert!(s.event(&json!({"type":"paste","text":"x".repeat(editing::MAX_BYTES + 1)})).is_err());
    assert!(s.event(&json!({"type":"paste","text":"x".repeat(editing::MAX_BYTES - 6)})).is_err());
    assert_eq!(s.digest(), before);
    // Pastes larger than the old 4 KiB ceiling succeed cleanly.
    let mut large = area("", "", "");
    send(&mut large, json!({"type":"paste","text":"a".repeat(12_000)}));
    assert_eq!(large.state["value"].as_str().unwrap().len(), 12_000);
    // A single-line input still drops pasted breaks.
    let mut line = super::text_field::editor("ab", "");
    assert!(line.event(&json!({"type":"paste","text":"1\n2"})).unwrap());
    tick(&mut line, 5., Value::Null);
    assert_eq!(line.state["value"], "ab12");
}

#[test]
fn an_unbroken_word_wraps_inside_an_editor_but_not_a_label() {
    let long = "W".repeat(60);
    let mut s = area(&long, "", "");
    let lines = row(&s)["selection"]["lines"].as_u64().unwrap();
    assert!(lines >= 3, "{lines}");
    let content = s.tree.get("notes").unwrap().content;
    for offset in [0, 13, 30, 60] {
        select(&mut s, offset, offset);
        let x = caret(&s).2;
        assert!(x <= (content.x + content.width) as f64);
    }
    key(&mut s, "Tab");
    // The empty field shows its placeholder and takes no characters from it.
    let mut empty = area("", "", "");
    let shown = row(&empty);
    assert_eq!(shown["text"], "Write here");
    assert_eq!(shown["value"], "");
    assert_eq!(shown["selection"]["length"], 0);
    assert_eq!(shown["selection"]["caretBounds"]["x"], 4.);
    assert_eq!(shown["accessibleName"], "Notes");
    send(&mut empty, json!({"type":"text","text":"a"}));
    assert_eq!(row(&empty)["text"], "a");
}

#[test]
fn text_scale_and_contrast_reach_the_wrapped_field() {
    let mut s = area(PROSE, "line-height:1.25", "");
    let base = row(&s)["selection"]["lines"].as_u64().unwrap();
    select(&mut s, 0, 12);
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    let band = s.tree.get("notes").unwrap().field.as_ref().unwrap().bands[0];
    let wash = atlas.quads.iter().find(|q| q[0] == band.coords()).unwrap()[5];
    assert!(wash[3] < 1.);
    s.view.text_scale = 1.5;
    s.view.contrast = true;
    tick(&mut s, 40., Value::Null);
    assert!(row(&s)["selection"]["lines"].as_u64().unwrap() > base);
    let caret = row(&s)["selection"]["caretBounds"].clone();
    assert_eq!(caret["height"], 30.);
    atlas.prepare(&s).unwrap();
    let band = s.tree.get("notes").unwrap().field.as_ref().unwrap().bands[0];
    let solid = atlas.quads.iter().find(|q| q[0] == band.coords()).unwrap()[5];
    assert_eq!(solid[3], 1.);
}
