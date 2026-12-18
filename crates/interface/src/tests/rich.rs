use super::*;

fn page(body: &str, css: &str, state: Value) -> Surface {
    let doc = json!({"jsx":format!("function view(u){{const s=u.state;return <screen id=\"page\">{body}</screen>}}\nfunction handle(e,s){{}}"),
        "initial":state,"images":{"coin":"coin.png"},"fonts":{"mono":"builtin:mono"},
        "strings":{"es":{"owed":"treinta de oro"}},
        "css":format!("screen{{flex-direction:column;align-items:flex-start;color:#ffffff;font-size:16px}}{css}")});
    let bytes = package::compiler::build(
        &doc,
        |_| unreachable!(),
        |_| {
            Ok(package::Image {
                size: [16, 8],
                pixels: vec![255; 16 * 8 * 4],
            })
        },
    )
    .unwrap();
    let mut s = Surface::load(&bytes).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
const LINE: &str = r#"<text id="line">You need <span id="amt" class="gold">30 gold</span> and <span class="big">LUCK</span><icon id="c" src="coin" alt=" coins"/> more</text>"#;
const CSS: &str = ".gold{color:#ffcc00;font-weight:700}.big{font-size:32px;letter-spacing:2px}";
fn row(s: &Surface, id: &str) -> Value {
    s.inspect(0, 64, false)["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == id)
        .unwrap()
        .clone()
}

#[test]
fn spans_style_runs_of_one_paragraph_on_a_shared_baseline() {
    let s = page(LINE, CSS, json!({}));
    let n = s.tree.get("line").unwrap();
    // Spans are not boxes. The element reads as one plain sentence.
    assert!(s.tree.get("amt").is_none());
    assert_eq!(n.text, "You need 30 gold and LUCK coins more");
    let name = s.tree.semantics().into_iter().find(|r| r["id"] == "line").unwrap();
    assert_eq!(name["name"], "You need 30 gold and LUCK coins more");
    let runs = row(&s, "line")["runs"].clone();
    assert_eq!(
        runs.as_array().unwrap().iter().map(|r| r["text"].as_str().unwrap()).collect::<Vec<_>>(),
        ["You need ", "30 gold", " and ", "LUCK", "", " more"]
    );
    assert_eq!(runs[1]["id"], "amt");
    assert_eq!((runs[1]["weight"].as_u64(), runs[0]["weight"].as_u64()), (Some(700), Some(400)));
    assert_eq!((runs[3]["size"].as_f64(), runs[5]["size"].as_f64()), (Some(32.), Some(16.)));
    assert_eq!(runs[4]["icon"], "coin");
    let gold = runs[1]["color"].as_array().unwrap();
    assert!(gold[0].as_f64().unwrap() > 0.99 && gold[2].as_f64().unwrap() < 0.01);
    let para = n.paragraph.as_ref().unwrap();
    assert_eq!(para.lines.len(), 1);
    let line = &para.lines[0];
    // The tallest run sets the line. Every glyph stands on the same baseline.
    assert!((line.height - 32. * 1.3).abs() < 0.01);
    let baseline = line.glyphs[0].pos[1];
    assert!(line.glyphs.iter().all(|g| (g.pos[1] - baseline).abs() < 0.01));
    assert!(baseline > 20. && baseline < line.height);
    // Runs follow each other without overlap, in reading order.
    let starts = (0..6_u16)
        .filter(|r| *r != 4)
        .map(|r| line.glyphs.iter().filter(|g| g.run == r).map(|g| g.pos[0]).fold(f32::MAX, f32::min))
        .collect::<Vec<_>>();
    assert!(starts.windows(2).all(|w| w[0] < w[1]));
    // The icon is one em of its own style tall, keeps its shape and sits
    // between the words around it, centred on the line.
    let icon = &line.icons[0];
    assert_eq!(icon.size, [32., 16.]);
    assert!(icon.pos[0] > starts[3] && icon.pos[0] + icon.size[0] <= starts[4] + 0.01);
    // It is centred on the band the small text around it occupies, which
    // rests on the shared baseline inside the taller line.
    let middle = icon.pos[1] + icon.size[1] * 0.5;
    assert!(icon.pos[1] >= 0. && icon.pos[1] + icon.size[1] <= line.height);
    assert!(middle > baseline - 16. && middle < baseline);
    // The box is sized by the styled text, not by the plain string.
    let plain = page(r#"<text id="line">You need 30 gold and LUCK more</text>"#, "", json!({}));
    let bare = plain.tree.get("line").unwrap();
    assert!(n.bounds.width > bare.bounds.width + 32.);
    assert!(n.bounds.height > bare.bounds.height * 1.9);
    assert_eq!(n.bounds.width, para.size[0]);
    assert!(row(&s, "line")["fontMissing"].as_array().unwrap().is_empty());
}

#[test]
fn rich_runs_draw_with_their_own_colour_size_weight_and_icon() {
    let s = page(LINE, CSS, json!({}));
    let mut atlas = draw::Atlas::default();
    atlas.prepare(&s).unwrap();
    assert_eq!(atlas.dropped, 0);
    let n = s.tree.get("line").unwrap();
    let glyph = |q: &&draw::Quad| q[7][2] != 0. && q[4][2] > 0.;
    let gold = atlas
        .quads
        .iter()
        .filter(glyph)
        .filter(|q| q[5][0] > 0.99 && q[5][1] > 0.7 && q[5][1] < 0.9 && q[5][2] < 0.01)
        .collect::<Vec<_>>();
    // "30 gold" has six visible glyphs. Bold draws each of them twice.
    assert_eq!(gold.len(), 12);
    let white = atlas
        .quads
        .iter()
        .filter(glyph)
        .filter(|q| q[5] == [1., 1., 1., 1.])
        .collect::<Vec<_>>();
    // The large run is twice as tall on screen as the small text beside it.
    let tallest = |from: f32, to: f32| {
        white
            .iter()
            .filter(|q| q[0][0] >= from && q[0][0] < to)
            .map(|q| q[0][3])
            .fold(0., f32::max)
    };
    let line = &n.paragraph.as_ref().unwrap().lines[0];
    let big = line.glyphs.iter().filter(|g| g.run == 3).map(|g| g.pos[0]).fold(f32::MAX, f32::min);
    let x = n.content.x;
    assert!(tallest(x + big, x + line.icons[0].pos[0]) > tallest(x, x + 60.) * 1.6);
    // The icon is drawn from the image atlas at its inline position, untinted.
    let icon = &line.icons[0];
    let drawn = atlas
        .quads
        .iter()
        .find(|q| q[0][2] == 32. && q[0][3] == 16. && q[7][2] == 1.)
        .unwrap();
    assert_eq!(drawn[0][0], n.content.x + icon.pos[0]);
    assert_eq!(drawn[0][1], n.content.y + icon.pos[1]);
    assert_eq!(drawn[5], [1., 1., 1., 1.]);
    // tint paints it with the run's colour, and opacity fades a span alone.
    let tinted = page(
        r#"<text id="line">Pay <span class="faint">little</span> <icon src="coin" tint class="gold"/></text>"#,
        ".gold{color:#ffcc00}.faint{opacity:0.5}",
        json!({}),
    );
    atlas.prepare(&tinted).unwrap();
    let drawn = atlas.quads.iter().find(|q| q[0][2] == 32. && q[0][3] == 16.).unwrap();
    assert!(drawn[5][0] > 0.99 && drawn[5][2] < 0.01);
    assert!(atlas.quads.iter().filter(glyph).any(|q| q[5] == [1., 1., 1., 0.5]));
}

#[test]
fn rich_text_wraps_breaks_and_follows_text_scale() {
    let body = r#"<text id="lore">The <span class="gold">Ember Crown</span> burns<br/>for <span class="big">nine</span> nights and then <span class="gold">sleeps</span> again</text>"#;
    let css = format!("{CSS}#lore{{width:200px}}");
    let mut s = page(body, &css, json!({}));
    let n = s.tree.get("lore").unwrap();
    let para = n.paragraph.as_ref().unwrap().clone();
    // The break ends the first line. The second sentence wraps at the width.
    assert!(para.lines.len() >= 3);
    assert!(para.lines.iter().all(|l| l.width <= 200.01));
    assert!(para.lines[0].glyphs.iter().all(|g| g.run <= 2));
    assert!(para.lines[1].glyphs.iter().any(|g| g.run == 5));
    // Only the line that holds the large word is tall.
    assert!((para.lines[0].height - 16. * 1.3).abs() < 0.01);
    assert!((para.lines[1].height - 32. * 1.3).abs() < 0.01);
    assert!((para.lines.last().unwrap().height - 16. * 1.3).abs() < 0.01);
    assert_eq!(n.bounds.height, para.size[1]);
    assert_eq!(para.size[1], para.lines.iter().map(|l| l.height).sum::<f32>().ceil());
    assert_eq!(n.text, "The Ember Crown burns\nfor nine nights and then sleeps again");
    // Text scale enlarges every run and the paragraph rewraps.
    let lines = para.lines.len();
    s.view.text_scale = 1.5;
    tick(&mut s, 1., Value::Null);
    let scaled = s.tree.get("lore").unwrap().paragraph.as_ref().unwrap().clone();
    assert_eq!(scaled.styles[5].text.size, 48.);
    assert_eq!(scaled.styles[0].text.size, 24.);
    assert!(scaled.lines.len() > lines);
    assert!(scaled.size[1] > para.size[1] * 1.4);
    // nowrap keeps one line per hard break.
    let single = page(body, &format!("{css}#lore{{white-space:nowrap}}"), json!({}));
    assert_eq!(single.tree.get("lore").unwrap().paragraph.as_ref().unwrap().lines.len(), 2);
}

#[test]
fn spans_nest_cascade_localize_and_keep_direction() {
    let body = r#"<text id="t" class="quest">Bring <span class="gold">the <span class="code" stringKey="owed">thirty gold</span> now</span>, {s.name}!</text>
        <heading id="h">Chapter <span class="num">{s.chapter}</span></heading>
        <button id="go" onPress="x"><text id="go-label">Press <span class="gold">A</span></text></button>
        <text id="rtl" style={{direction:"rtl",width:300}}>שלום <span class="gold">world</span> עולם</text>
        <text id="plain">No spans here</text>"#;
    let css = ".quest{font-size:20px}.gold{color:#ffcc00}.quest .gold{font-weight:700}.gold .code{font-family:mono;text-transform:uppercase}
        .num{color:#00ff00}";
    let mut s = page(body, css, json!({"name":"Ayla","chapter":3}));
    let t = s.tree.get("t").unwrap();
    assert_eq!(t.text, "Bring the THIRTY GOLD now, Ayla!");
    let styles = &t.paragraph.as_ref().unwrap().styles;
    assert_eq!(styles.len(), 5);
    // A nested span inherits its parent span and adds its own rules.
    let (outer, inner) = (&styles[1], &styles[2]);
    assert_eq!((outer.text.weight, inner.text.weight), (700, 700));
    assert_eq!(inner.color, outer.color);
    assert_eq!((outer.text.family.as_str(), inner.text.family.as_str()), ("system", "mono"));
    assert_eq!((styles[0].text.size, inner.text.size), (20., 20.));
    assert_eq!(styles[3].text.weight, 700);
    assert_eq!(styles[4].text.weight, 400);
    // The inner run is shaped with the second face.
    let line = &t.paragraph.as_ref().unwrap().lines[0];
    let faces = |run: u16| line.glyphs.iter().filter(|g| g.run == run).map(|g| g.font).collect::<Set<_>>();
    assert_ne!(faces(2), faces(1));
    // Values and localized strings flow into spans like any other text.
    assert_eq!(s.tree.get("h").unwrap().text, "Chapter 3");
    assert_eq!(s.tree.semantics().iter().find(|r| r["id"] == "h").unwrap()["role"], "heading");
    s.view.locale = "es".into();
    tick(&mut s, 1., Value::Null);
    assert_eq!(s.tree.get("t").unwrap().text, "Bring the TREINTA DE ORO now, Ayla!");
    // Rich text inside a button still names the button.
    let go = s.tree.semantics().into_iter().find(|r| r["id"] == "go").unwrap();
    assert_eq!(go["name"], "Press A");
    // In a right-to-left paragraph the Latin span sits between the Hebrew
    // words and keeps its own left-to-right order.
    let rtl = s.tree.get("rtl").unwrap().paragraph.as_ref().unwrap().clone();
    let line = &rtl.lines[0];
    let span = line.glyphs.iter().filter(|g| g.run == 1).map(|g| g.pos[0]).collect::<Vec<_>>();
    let edge = |run: u16, f: fn(f32, f32) -> f32, from: f32| line.glyphs.iter().filter(|g| g.run == run).map(|g| g.pos[0]).fold(from, f);
    assert!(span.windows(2).all(|w| w[0] < w[1]));
    assert!(edge(0, f32::min, f32::MAX) > span[span.len() - 1]);
    assert!(edge(2, f32::max, 0.) < span[0]);
    // A text without spans keeps the plain path.
    let plain = s.tree.get("plain").unwrap();
    assert!(plain.rich.is_empty() && plain.paragraph.as_ref().unwrap().styles.is_empty());
    assert!(row(&s, "plain").get("runs").is_none());
}

#[test]
fn inline_content_is_validated() {
    let build = |body: &str| {
        let doc = json!({"jsx":format!("function view(u){{return <screen>{body}</screen>}}\nfunction handle(e,s){{}}"),"css":""});
        let mut s = Surface::load(&super::build(&doc)).unwrap();
        let v = s.view.clone();
        s.update(&json!({}), v, 0., None).map(|_| ()).unwrap_err()
    };
    assert!(build(r#"<text id="a">Take <icon src="nothing"/></text>"#).contains("unknown image nothing"));
    assert!(build(r#"<text id="a">Take <icon/></text>"#).contains("icon needs src"));
    assert!(build(r#"<text id="a">x<span style={{colour:"red"}}>y</span></text>"#).contains("a "));
    // A box inside text is still a box, as it always was.
    let doc = json!({"jsx":r#"function view(u){return <screen><text id="a">Take <span>this</span><panel id="box"/></text></screen>}
        function handle(e,s){}"#,"css":""});
    let mut s = Surface::load(&super::build(&doc)).unwrap();
    tick(&mut s, 0., Value::Null);
    assert!(s.tree.get("box").is_some());
    assert!(s.tree.get("a").unwrap().rich.is_empty());
}
