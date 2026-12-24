use super::*;
#[cfg(windows)]
mod client;
use interface::{Surface, package::compiler};

const MENU: &str = r#"
function view(u){
  const s=u.state
  const rows=Array.from({length:12},(_,i)=><button id={"row"+i} onPress="pick">{"Row "+i}</button>)
  return <screen id="menu">
    <heading id="title" level={1}>Options</heading>
    <button id="go" onPress="go"><text>Go</text><text aria-hidden>!</text></button>
    <text id="count">{"Pressed "+s.count}</text>
    <button id="never" disabled onPress="go">Never</button>
    <switch id="captions" checked={s.captions} onChange="captions" aria-description="Shows what is said">Captions</switch>
    <panel id="modes" role="radiogroup" aria-label="Mode">
      <radio id="easy" checked={s.mode==="easy"} onChange="easy">Easy</radio>
      <radio id="hard" checked={s.mode==="hard"} onChange="hard">Hard</radio>
    </panel>
    <slider id="music" aria-label="Music" min={0} max={10} step={2} value={s.music} onChange="music"/>
    <meter id="health" aria-label="Health" min={0} max={50} value={20} aria-valuetext="20 of 50"/>
    <select id="quality" aria-label="Quality" value={s.quality} onChange="quality">
      <option value="low">Low</option><option value="high">High</option><option value="ultra">Ultra</option>
    </select>
    <input id="visitor" aria-label="Visitor" value={s.name} onInput="name" onSelect="mark"/>
    <textarea id="notes" aria-label="Notes" value={s.notes} onInput="notes" onSelect="mark"/>
    <panel id="scroller" role="list" aria-label="Rows">{rows}</panel>
    <status id="toast">{s.toast&&<text>{s.toast}</text>}</status>
    <button id="ask" onPress="ask">Leave</button>
    <button id="hang" onPress="hang">Hang</button>
    {s.ask&&<dialog id="sure" aria-label="Leave the game?"><button id="no" onPress="no">Stay</button></dialog>}
  </screen>}
function handle(e,s){
  const d=e.detail||{}
  if(e.action==="go"){s.count++;s.toast="Saved "+s.count}
  if(e.action==="captions")s.captions=d.checked
  if(e.action==="easy"||e.action==="hard")s.mode=e.action
  if(e.action==="music")s.music=d.value
  if(e.action==="quality")s.quality=d.value
  if(e.action==="name")s.name=d.text
  if(e.action==="notes")s.notes=d.text
  if(e.action==="mark")s.mark=[d.anchor,d.caret]
  if(e.action==="pick")s.picked=e.id
  if(e.action==="ask")s.ask=true
  if(e.action==="no")s.ask=false
  if(e.action==="hang")s.hang=(s.hang||0)+1
}"#;
const LOOK: &str = "screen{flex-direction:column;width:640px}heading,text,button,switch,radio,slider,meter,select,input,status{height:20px;width:200px;flex-shrink:0}
  textarea{width:208px;height:70px;padding:4px;font-size:16px;line-height:20px;flex-shrink:0}option{height:20px}
  #modes{height:20px;flex-shrink:0}#scroller{flex-direction:column;width:200px;height:60px;overflow:auto;flex-shrink:0}
  dialog{position:absolute;left:300px;top:100px;width:200px;height:100px}";

/// The part of the player that feeds the reader, with the real interface.
pub struct Game {
    pub surface: Surface,
    pub reader: ScreenReader,
    rows: Arc<Value>,
    time: f32,
    pub errors: Vec<String>,
    /// How long leaving and taking things took, for each frame.
    spent: Vec<Duration>,
}
pub const RATIO: f64 = 1.5;
impl Game {
    pub fn new() -> Self {
        let source = json!({"jsx":MENU,"css":LOOK,"initial":{"count":0,"captions":false,"mode":"easy","music":4,"quality":"low",
            "name":"Ada 👩‍🚀","notes":"The quick brown fox jumps over the dog.\nIt sleeps now.","toast":"Welcome"}});
        let package = compiler::build(&source, |_| unreachable!(), |_| unreachable!()).unwrap();
        let reader = ScreenReader { board: Board::new() };
        let mut game = Self { surface: Surface::load(&package).unwrap(), reader, rows: Arc::new(json!([])), time: 0., errors: vec![], spent: vec![] };
        game.frame();
        game
    }
    pub fn frame(&mut self) {
        let begun = Instant::now();
        let events = self.reader.asked();
        let listening = self.reader.listening();
        let mut spent = begun.elapsed();
        let mut view = interface::Viewport { size: [640., 800.], screen_reader: listening, ..Default::default() };
        view.pixel_ratio = RATIO as f32;
        let mut update = |surface: &mut Surface| {
            self.time += 16.;
            surface.update(&json!({}), view.clone(), self.time, None).unwrap();
        };
        for event in events {
            assert_eq!(event["source"], "accessibility");
            if let Err(reason) = self.surface.event(&event) {
                self.errors.push(format!("{event}: {reason}"));
            }
            update(&mut self.surface);
        }
        update(&mut self.surface);
        let rows = json!(self.surface.tree.semantics());
        if rows != *self.rows {
            self.rows = Arc::new(rows);
        }
        let begun = Instant::now();
        self.reader.show(&self.rows, &self.surface.router.input.focus, RATIO, true);
        spent += begun.elapsed();
        self.spent.push(spent);
    }
    pub fn usual(&self) -> Duration {
        let mut all = self.spent.clone();
        all.sort_unstable();
        all[all.len() / 2]
    }
    pub fn state(&self, key: &str) -> Value {
        self.surface.snapshot()["state"][key].clone()
    }
    fn tree(&mut self) -> Arc<Tree> {
        self.reader.board.tree();
        self.frame();
        self.reader.board.tree()
    }
}
fn node<'a>(tree: &'a Tree, id: &str) -> &'a Node {
    tree.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no {id}"))
}

#[test]
fn nothing_is_built_before_a_reader_asks() {
    let mut game = Game::new();
    for _ in 0..3 {
        game.frame();
    }
    assert!(!game.reader.listening() && lock(&game.reader.board.read).serial == 0);
    game.reader.board.tree();
    assert!(game.reader.listening());
    game.reader.board.rest();
    game.frame();
    assert!(!game.rows.to_string().contains("\"parent\""));
}
#[test]
fn a_tree_says_what_the_player_sees() {
    let mut game = Game::new();
    let tree = game.tree();
    let at = |id| node(&tree, id);
    assert_eq!((at("title").level, at("go").name.as_str(), at("go").press), (Some(1), "Go", Press::Invoke));
    assert_eq!((at("captions").press, at("captions").checked, at("captions").description.as_str()), (Press::Toggle, Some(false), "Shows what is said"));
    assert_eq!((at("easy").press, at("easy").selected, at("hard").selected), (Press::Select, Some(true), Some(false)));
    assert_eq!(at("music").range, Some(Range { min: 0., max: 10., value: 4., step: 2., settable: true }));
    assert!(at("health").range.as_ref().is_some_and(|r| !r.settable) && at("health").shown.as_deref() == Some("20 of 50"));
    assert_eq!((at("quality").expanded, at("quality").shown.as_deref(), at("quality").press), (Some(false), Some("Low"), Press::Expand));
    assert!(at("never").disabled && at("row9").outside && !at("row0").outside);
    assert_eq!(tree.nodes[at("hard").parent.unwrap()].id, "modes");
    // Pixels of the screen, which has more of them than the interface counts.
    assert_eq!(at("title").bounds, [0., 0., 300., 30.]);
    let [x, y, w, h] = at("hard").bounds;
    assert_eq!(tree.hit(x + w / 2., y + h / 2.).unwrap().id, "hard");
    assert_eq!(tree.spoken(at("toast")), "Welcome");
    // Keys belong to elements, not to places.
    let hard = at("hard").key;
    game.reader.board.press(at("ask").key).unwrap();
    game.frame();
    let next = game.reader.board.tree();
    assert_eq!(next.get(hard).map(|n| n.id.as_str()), None, "a dialog hides what is behind it");
    assert!(node(&next, "sure").modal && next.focused().unwrap().id == "no");
    game.reader.board.press(next.focused().unwrap().key).unwrap();
    game.frame();
    assert_eq!(node(&game.reader.board.tree(), "hard").key, hard, "and gives it back");
}
#[test]
fn a_reader_hears_what_changed_and_nothing_else() {
    let mut game = Game::new();
    let first = game.tree();
    game.frame();
    let mut last = game.reader.board.tree();
    assert_eq!(last.since(&first), []);
    let mut after = |game: &mut Game| {
        game.frame();
        let now = game.reader.board.tree();
        let out = now.since(&last);
        last = now.clone();
        (now, out)
    };
    let key = |id| node(&first, id).key;
    game.reader.board.press(key("go")).unwrap();
    let (tree, heard) = after(&mut game);
    let toast = tree.get(key("toast")).unwrap();
    assert!(tree.spoken(toast) == "Saved 1" && heard.contains(&Change::Live(toast.key)), "{heard:?}");
    assert!(heard.contains(&Change::Property(key("count"), What::Name)), "{heard:?}");
    game.reader.board.press(key("captions")).unwrap();
    assert_eq!(after(&mut game).1, [Change::Property(key("captions"), What::Checked), Change::Focus(key("captions"))]);
    game.reader.board.set_number(key("music"), 7.).unwrap();
    assert_eq!(after(&mut game).1, [Change::Property(key("music"), What::Range), Change::Focus(key("music"))]);
    game.reader.board.expand(key("quality"), true).unwrap();
    let (tree, heard) = after(&mut game);
    let low = tree.focused().unwrap();
    assert!(low.name == "Low" && heard.contains(&Change::Focus(low.key)) && heard.contains(&Change::Children(key("quality"))), "{heard:?}");
    assert!(heard.contains(&Change::Property(key("quality"), What::Expanded)));
    game.reader.board.press(key("ask")).unwrap();
    let (_, heard) = after(&mut game);
    assert!(heard.iter().filter(|c| matches!(c, Change::Children(_))).count() == 1 && matches!(heard.last(), Some(Change::Focus(_))), "{heard:?}");
}
#[test]
fn what_a_reader_asks_for_reaches_the_game() {
    let mut game = Game::new();
    let tree = game.tree();
    let key = |id| node(&tree, id).key;
    let board = game.reader.board.clone();
    // Twelve rows of 20 in a box of 60: the tenth is far below.
    board.press(key("row9")).unwrap();
    game.frame();
    assert_eq!(game.state("picked"), "row9");
    board.press(key("row0")).unwrap();
    game.frame();
    assert_eq!(game.state("picked"), "row0");
    board.scroll(key("scroller"), 1.).unwrap();
    game.frame();
    let now = board.tree();
    let scroll = node(&now, "scroller").scroll.unwrap();
    // The letters of the last row stick out of it by a pixel.
    assert!(scroll.offset == scroll.limit && (270. ..273.).contains(&scroll.limit), "{scroll:?}");
    board.set_text(key("visitor"), "Grace Hopper").unwrap();
    board.select(key("visitor"), 0, 5).unwrap();
    game.frame();
    assert_eq!((game.state("name"), game.state("mark")), (json!("Grace Hopper"), json!([0, 5])));
    assert_eq!(board.press(key("never")), Err(Refused::Disabled));
    assert_eq!(board.press(key("title")), Err(Refused::Unfit));
    assert_eq!(board.set_number(key("music"), 11.), Err(Refused::Unfit));
    assert_eq!(board.set_number(key("health"), 5.), Err(Refused::Unfit));
    assert_eq!(board.select(key("visitor"), 0, 500), Err(Refused::Unfit));
    assert_eq!(board.press(9999), Err(Refused::Gone));
    // Closing what is closed does nothing.
    board.expand(key("quality"), false).unwrap();
    game.frame();
    assert_eq!(node(&board.tree(), "quality").expanded, Some(false));
    assert!(game.errors.is_empty(), "{:?}", game.errors);
}

fn text(value: &str, lines: &[(usize, usize)]) -> Text {
    let lines = lines.iter().enumerate().map(|(i, &(a, b))| {
        let n = (b - a).max(1) as f64;
        json!({"from":a,"to":b,"bounds":{"x":10,"y":20*i,"width":n*8.,"height":20},"stops":(a..=b).map(|k|(k-a) as f64/n).collect::<Vec<_>>()})
    });
    Text::new(&json!({"value":value,"multiline":true,"selection":{"anchor":0,"caret":3},"lines":lines.collect::<Vec<_>>()}), 1.)
}
#[test]
fn text_moves_by_character_word_line_and_paragraph() {
    let t = text("Hi 👩‍🚀, you\ntwo  words", &[(0, 5), (5, 9), (10, 20)]);
    assert_eq!((t.len(), t.slice(3, 4), t.selection), (20, "👩‍🚀", (0, 3)));
    let words: Vec<&str> = {
        let mut at = 0;
        std::iter::from_fn(|| {
            let (a, b) = t.around(at, Unit::Word);
            at = b;
            (a < b && b <= t.len()).then(|| t.slice(a, b)).filter(|_| a < t.len())
        })
        .take(7)
        .collect()
    };
    assert_eq!(words, ["Hi ", "👩‍🚀", ", ", "you", "\n", "two  ", "words"]);
    assert_eq!((t.around(6, Unit::Line), t.around(6, Unit::Paragraph), t.around(6, Unit::All)), ((5, 10), (0, 10), (0, 20)));
    assert_eq!(t.around(20, Unit::Character), (19, 20));
    assert_eq!((t.step(0, Unit::Word, 2), t.step(4, Unit::Word, -9), t.step(20, Unit::Word, 1), t.step(0, Unit::Line, -1)), ((4, 2), (0, -2), (20, 0), (0, 0)));
    assert_eq!(t.shift(0, 3, Unit::Line, 2), ((10, 20), 2));
    // The end is no line of its own, except after a line break.
    assert_eq!(t.shift(0, 3, Unit::Line, 9), ((10, 20), 2));
    assert_eq!(t.shift(7, 7, Unit::Character, -2), ((5, 5), -2));
    let open = text("one\n", &[(0, 3), (4, 4)]);
    assert_eq!((open.around(4, Unit::Line), open.shift(0, 1, Unit::Line, 1)), ((4, 4), ((4, 4), 1)));
    let empty = text("", &[(0, 0)]);
    for unit in [Unit::Character, Unit::Word, Unit::Line, Unit::Paragraph, Unit::All] {
        assert_eq!((empty.around(0, unit), empty.step(0, unit, 3), empty.step(0, unit, -3)), ((0, 0), (0, 0), (0, 0)));
    }
}
#[test]
fn text_knows_where_its_letters_are() {
    let t = text("Hi 👩‍🚀, you\ntwo  words", &[(0, 5), (5, 9), (10, 20)]);
    assert_eq!(t.boxes(3, 7), [[34., 0., 16., 20.], [10., 20., 16., 20.]]);
    assert_eq!((t.boxes(3, 3), t.in_sight()), (vec![], (0, 20)));
    assert_eq!((t.at_point(34., 5.), t.at_point(-50., 30.), t.at_point(900., 900.)), (3, 5, 20));
    assert_eq!((t.find("YOU", 0, 20, false, true), t.find("YOU", 0, 20, false, false), t.find("o", 0, 20, true, false)), (Some((6, 9)), None, Some((16, 17))));
    assert_eq!((t.find("you", 7, 20, false, false), t.find("", 0, 20, false, false)), (None, None));
}
