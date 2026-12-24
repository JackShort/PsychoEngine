use super::*;
use std::sync::Arc;

fn settings() -> Surface {
    let mut s = Surface::load(&build(&json!({"jsx":r#"
        function view(u){
          const rows=Array.from({length:12},(_,i)=><button id={"row"+i} onPress="pick"><text>{"Row "+i}</text></button>)
          return <screen id="options">
            <slider id="music" aria-label="Music" min={0} max={10} step={2} value={u.state.music} onChange="music"/>
            <input id="visitor" aria-label="Visitor" value={u.state.name} onInput="name"/>
            <panel id="scroller">{rows}</panel>
            <panel id="drawer"><button id="stowed">Stowed</button></panel>
          </screen>}
        function handle(e,s){
          if(e.action==="music")s.music=e.detail.value
          if(e.action==="name")s.name=e.detail.text
          if(e.action==="pick")s.picked=e.id
        }
    "#,"initial":{"music":4,"name":"Ada 👩‍🚀"},
    "css":"screen{flex-direction:column}slider,input{width:200px;height:30px}
       #scroller{flex-direction:column;width:200px;height:100px;overflow:auto}#scroller button{height:40px;flex-shrink:0}
       #drawer{position:absolute;left:-400px;width:100px;height:40px}"}))).unwrap();
    tick(&mut s, 0., Value::Null);
    s
}
fn listen(s: &mut Surface) {
    // As the player writes it.
    s.view = serde_json::from_value(json!({"screenReader":true})).unwrap();
    assert!(!json!(Viewport::default()).to_string().contains("screenReader"));
    tick(s, 1., Value::Null);
}
fn row(s: &Surface, id: &str) -> Value {
    s.tree.semantics().into_iter().find(|r| r["id"] == id).unwrap_or(Value::Null)
}

#[test]
fn only_a_listening_reader_gets_structure_and_what_is_out_of_sight() {
    let mut s = settings();
    assert!(row(&s, "row0")["parent"].is_null() && row(&s, "row9").is_null() && row(&s, "scroller").is_null());
    assert!(row(&s, "visitor")["lines"].is_null());
    let before = s.tree.semantics().len();
    listen(&mut s);
    assert_eq!(row(&s, "scroller")["parent"], "options");
    assert_eq!(row(&s, "scroller")["scroll"], json!({"offset":0.,"limit":380.}));
    let far = row(&s, "row9");
    assert_eq!((&far["name"], &far["parent"], &far["outside"]), (&json!("Row 9"), &json!("scroller"), &json!(true)));
    assert!(row(&s, "row0")["outside"].is_null());
    // A menu that waits beside the screen is not something to scroll to.
    assert!(row(&s, "stowed").is_null() && row(&s, "drawer").is_null());
    // Twelve rows, of which three are in sight, and the box that scrolls them.
    assert_eq!(s.tree.semantics().len(), before + 9 + 1);
    s.view.screen_reader = false;
    tick(&mut s, 2., Value::Null);
    assert_eq!(s.tree.semantics().len(), before);
}

#[test]
fn what_is_out_of_sight_can_be_scrolled_to_and_pressed() {
    let mut s = settings();
    listen(&mut s);
    assert!(s.event(&json!({"type":"activate","node":"row9"})).is_err());
    tick(&mut s, 2., json!({"type":"scroll","node":"scroller","delta":300}));
    assert!(row(&s, "row9")["outside"].is_null() && row(&s, "row0")["outside"] == true);
    tick(&mut s, 3., json!({"type":"activate","node":"row9","source":"accessibility"}));
    assert_eq!(s.state["picked"], "row9");
    // Tab gets there without a reader, but not to the menu beside the screen.
    let mut s = settings();
    assert_eq!(s.router.input.focus, "music");
    let rows = (0..12).map(|i| format!("row{i}")).collect::<Vec<_>>();
    let stops = ["music", "visitor"].into_iter().chain(rows.iter().map(|r| r.as_str())).collect::<Vec<_>>();
    assert_eq!(s.inspect(0, 64, false)["tabOrder"], json!(stops));
    let inside = |s: &Surface, id: &str| {
        let [row, view] = [id, "scroller"].map(|id| s.tree.get(id).unwrap().bounds);
        row.y > view.y - 0.1 && row.hi().y < view.hi().y + 0.1
    };
    for (i, id) in stops.iter().chain(&stops[..1]).enumerate().skip(1) {
        tick(&mut s, i as f32, json!({"type":"tab"}));
        assert_eq!(s.router.input.focus, *id);
        assert!(!id.starts_with("row") || inside(&s, id), "{id}");
    }
    for (i, id) in stops.iter().rev().enumerate() {
        tick(&mut s, 20. + i as f32, json!({"type":"key","key":"Tab","shift":true}));
        assert_eq!(s.router.input.focus, *id);
        assert!(!id.starts_with("row") || inside(&s, id), "{id}");
    }
    assert_eq!(s.tree.get("scroller").unwrap().scroll, 0.);
    // A press right after counts, before the next picture.
    s.event(&json!({"type":"focus","node":"row2"})).unwrap();
    s.event(&json!({"type":"tab"})).unwrap();
    s.event(&json!({"type":"key","key":"Enter"})).unwrap();
    tick(&mut s, 40., Value::Null);
    assert_eq!(s.state["picked"], "row3");
}

#[test]
fn a_value_can_be_set_at_once() {
    let mut s = settings();
    tick(&mut s, 1., json!({"type":"value","node":"music","value":7.2}));
    assert_eq!(s.state["music"].as_f64(), Some(8.));
    assert_eq!(row(&s, "music")["step"].as_f64(), Some(2.));
    tick(&mut s, 2., json!({"type":"value","node":"music","value":-50}));
    assert_eq!(s.state["music"].as_f64(), Some(0.));
    tick(&mut s, 3., json!({"type":"value","node":"visitor","value":"Grace\nHopper"}));
    assert_eq!((&s.state["name"], s.router.input.focus.as_str()), (&json!("GraceHopper"), "visitor"));
    tick(&mut s, 4., json!({"type":"value","node":"visitor","value":""}));
    assert_eq!(s.state["name"], "");
    for (node, value) in [("music", json!("loud")), ("visitor", json!(3)), ("row0", json!(1)), ("nobody", json!(1))] {
        assert!(s.event(&json!({"type":"value","node":node,"value":value})).is_err(), "{node}");
    }
}

#[test]
fn the_list_keeps_what_says_the_same() {
    let mut s = settings();
    listen(&mut s);
    let mut last = Elements::default();
    // Which elements got new words, and which are somewhere else.
    let mut next = |s: &Surface| {
        let list = s.tree.elements(&last);
        assert_eq!(*list, *s.tree.elements(&Elements::default()));
        assert!(Arc::ptr_eq(&s.tree.elements(&list), &list));
        let ids = |changed: &dyn Fn(&Element, &Element) -> bool| {
            let new = list.iter().filter(|e| last.iter().find(|b| b.id == e.id).is_none_or(|b| changed(b, e)));
            new.map(|e| e.id.to_string()).collect::<Vec<_>>()
        };
        let found = (ids(&|b, e| !Arc::ptr_eq(&b.about, &e.about)), ids(&|b, e| b.bounds != e.bounds));
        last = list;
        found
    };
    assert_eq!(next(&s).0.len(), 16);
    let rows = (0..12).map(|i| format!("row{i}")).collect::<Vec<_>>();
    tick(&mut s, 2., json!({"type":"scroll","node":"scroller","delta":50}));
    assert_eq!(next(&s), (vec![], rows));
    tick(&mut s, 3., json!({"type":"value","node":"visitor","value":"Grace"}));
    assert_eq!(next(&s), (vec!["visitor".to_string()], vec![]));
    // Without a reader the first rows are not there any more, and nothing names what holds it.
    s.view.screen_reader = false;
    tick(&mut s, 4., Value::Null);
    let (new, _) = next(&s);
    assert!(new.len() < 16 && new.contains(&"row1".to_string()) && !new.contains(&"row0".to_string()), "{new:?}");
}

#[test]
fn a_field_says_where_its_letters_are() {
    let mut s = settings();
    listen(&mut s);
    let visitor = row(&s, "visitor");
    let line = &visitor["lines"][0];
    // Four letters and a space, then one astronaut of three code points.
    assert_eq!((&line["from"], &line["to"]), (&json!(0), &json!(5)));
    let stops = line["stops"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect::<Vec<_>>();
    assert!(stops.len() == 6 && stops[0] == 0. && stops[5] == 1. && stops.is_sorted(), "{stops:?}");
    let (outer, inner) = (&visitor["bounds"], &line["bounds"]);
    assert!(inner["x"].as_f64() >= outer["x"].as_f64() && inner["height"].as_f64().unwrap() > 5., "{visitor}");
    tick(&mut s, 2., json!({"type":"focus","node":"visitor"}));
    tick(&mut s, 3., json!({"type":"composition","text":"ni"}));
    assert_eq!(row(&s, "visitor")["lines"], json!([]));
}

/// `count` elements of four kinds in a box that scrolls. All of them are in sight.
fn many(count: usize, reader: bool) -> Surface {
    let mut s = Surface::load(&build(&json!({"jsx":r#"
        function view(u){
          const cells=Array.from({length:u.state.count},(_,i)=>{
            const id="cell"+i
            if(i%4===0)return <button id={id} class="cell" onPress="pick"><text id={"in"+i}>{"Take item "+i}</text></button>
            if(i%4===1)return <text id={id} class="cell">{"Item "+i+" weighs "+(i===1?u.state.weight:i)}</text>
            if(i%4===2)return <button id={id} class="cell" role="checkbox" checked={i%8===2} aria-label={"Keep item "+i} onPress="keep"/>
            return <meter id={id} class="cell" aria-label={"Wear of item "+i} min={0} max={100} value={i%100}/>})
          return <screen id="bag"><panel id="box">{cells}<panel id="rest"/></panel></screen>}
        function handle(e,s){if(e.action==="pick")s.weight++}
    "#,"initial":{"count":count - 2,"weight":0},
    "css":"screen{width:100%;height:100%}#box{width:100%;height:100%;overflow:auto;flex-direction:row;flex-wrap:wrap;align-content:flex-start}
       .cell{width:80px;height:20px;font-size:9px;flex-shrink:0;overflow:hidden}#rest{width:100%;height:2400px;flex-shrink:0}"}))).unwrap();
    s.view = Viewport { size: [1600., 2400.], screen_reader: reader, ..Default::default() };
    tick(&mut s, 0., Value::Null);
    s
}
#[test]
#[ignore = "figures, not a check"]
fn what_the_list_costs() {
    for count in [22, 500, 2000] {
        for reader in [false, true] {
            let mut s = many(count, reader);
            let mut last = s.tree.elements(&Elements::default());
            println!("{count} elements, {} in the list, reader {reader}:", last.len());
            for case in ["nothing", "one value", "scroll"] {
                let (mut lists, mut pages) = (vec![], vec![]);
                for i in 0..40 {
                    match case {
                        "one value" => tick(&mut s, i as f32, json!({"type":"activate","node":"cell0"})),
                        "scroll" => tick(&mut s, i as f32, json!({"type":"scroll","node":"box","delta":if i % 2 == 0 { 7 } else { -7 }})),
                        _ => {}
                    }
                    let begun = std::time::Instant::now();
                    let list = s.tree.elements(&last);
                    lists.push(begun.elapsed());
                    // The desktop takes it like this, and a page as text.
                    if !Arc::ptr_eq(&list, &last) {
                        std::hint::black_box(serde_json::to_string(&*list).unwrap());
                    }
                    pages.push(begun.elapsed());
                    assert!(i == 0 || Arc::ptr_eq(&list, &last) == (case == "nothing"));
                    last = list;
                }
                let middle = |mut all: Vec<std::time::Duration>| {
                    all.sort_unstable();
                    all[all.len() / 2]
                };
                println!("    {case}: {:.1?}, {:.1?} for a page", middle(lists), middle(pages));
            }
        }
    }
}
