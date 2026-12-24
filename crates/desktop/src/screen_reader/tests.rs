use super::*;
#[cfg(windows)]
mod client;
use interface::{Surface, package::compiler};
use world::elements::{Chosen, Letters, Units};

const MENU: &str = r#"
function view(u){
  const s=u.state
  const rows=Array.from({length:s.rows},(_,i)=><button id={"row"+i} onPress="pick">{"Row "+i}</button>)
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
    rows: Elements,
    time: f32,
    pub errors: Vec<String>,
    /// How long leaving and taking things took, for each frame.
    spent: Vec<Duration>,
}
pub const RATIO: f64 = 1.5;
impl Game {
    pub fn new() -> Self {
        Self::with(12)
    }
    pub fn with(rows: usize) -> Self {
        let source = json!({"jsx":MENU,"css":LOOK,"initial":{"count":0,"rows":rows,"captions":false,"mode":"easy","music":4,"quality":"low",
            "name":"Ada 👩‍🚀","notes":"The quick brown fox jumps over the dog.\nIt sleeps now.","toast":"Welcome"}});
        let package = compiler::build(&source, |_| unreachable!(), |_| unreachable!()).unwrap();
        let reader = ScreenReader { board: Board::new() };
        let mut game = Self { surface: Surface::load(&package).unwrap(), reader, rows: Elements::default(), time: 0., errors: vec![], spent: vec![] };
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
        self.rows = self.surface.tree.elements(&self.rows);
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
    assert!(game.rows.iter().all(|row| row.parent.is_none()));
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
        Letters { from: a, to: b, bounds: [10., 20. * i as f32, n as f32 * 8., 20.], stops: (a..=b).map(|k| (k - a) as f64 / n).collect() }
    });
    let chosen = Chosen { anchor: 0, caret: 3, length: 0, utf16: Units { anchor: 0, caret: 0 }, composing: false };
    Text::new(value, &chosen, true, &lines.collect::<Vec<_>>(), 1.)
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

/// The same interface behind a real window, asked as AppKit asks for a reader. Another program would need the
/// player's permission, so the questions come from this one.
#[cfg(target_os = "macos")]
mod appkit {
    use super::{super::macos, *};
    use objc2::{ClassType, DeclaredClass, declare_class, msg_send, msg_send_id, mutability, rc::Retained, runtime::{AnyObject, Sel}, sel};
    use objc2_app_kit::{NSBackingStoreType, NSScreen, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{MainThreadMarker, NSArray, NSAttributedString, NSNumber, NSPoint, NSRange, NSRect, NSSize, NSString};

    const CHILD: &str = "PSYCHOENGINE_READER_CHILD";
    declare_class!(
        /// Stands in for winit's view. Its class must not be AppKit's own.
        struct View;
        // SAFETY: A view asks nothing more of those below it, and this has no `Drop`.
        unsafe impl ClassType for View {
            type Super = NSView;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "PsychoEngineTestView";
        }
        impl DeclaredClass for View {}
        // SAFETY: The signature is that of NSView.
        unsafe impl View {
            #[method(isFlipped)]
            fn is_flipped(&self) -> bool {
                true
            }
        }
    );
    type Thing = Retained<AnyObject>;
    type Things = Retained<NSArray<AnyObject>>;
    /// Ask an object something that gives another one.
    macro_rules! get {
        ($of:expr, $($question:tt)+) => {{
            // SAFETY: The object has this method, which gives an object or nothing.
            let got: Option<Retained<_>> = unsafe { msg_send_id![&*$of, $($question)+] };
            got
        }};
    }
    macro_rules! ask {
        ($of:expr, $($question:tt)+) => {
            // SAFETY: The object has this method with this signature.
            unsafe { msg_send![&*$of, $($question)+] }
        };
    }
    /// An answer has the type of what it should be.
    #[track_caller]
    fn same<T: PartialEq + std::fmt::Debug>(got: T, want: T) {
        assert_eq!(got, want);
    }
    fn text(of: Option<Retained<NSString>>) -> String {
        of.map(|s| s.to_string()).unwrap_or_default()
    }
    fn id(of: &AnyObject) -> String {
        text(get!(of, accessibilityIdentifier))
    }
    fn number(of: &AnyObject) -> f64 {
        let value: Option<Retained<NSNumber>> = get!(of, accessibilityValue);
        value.unwrap().as_f64()
    }
    fn says(of: &AnyObject) -> String {
        text(get!(of, accessibilityValue))
    }
    fn ids(of: Option<Things>) -> Vec<String> {
        of.unwrap().iter().map(id).collect()
    }
    fn allowed(of: &AnyObject, question: Sel) -> bool {
        ask!(of, isAccessibilitySelectorAllowed: question)
    }
    struct Screen {
        window: Retained<NSWindow>,
        view: Retained<View>,
        game: Game,
        adapter: std::rc::Rc<macos::Adapter>,
    }
    impl Screen {
        fn open(rows: usize) -> Self {
            let main = MainThreadMarker::new().expect("AppKit wants the first thread");
            let frame = NSRect::new(NSPoint::new(100., 50.), NSSize::new(640., 800.));
            // SAFETY: Plain initializers. The window is never shown, and nobody closes it.
            let (window, view) = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(main.alloc(), frame, NSWindowStyleMask::Borderless, NSBackingStoreType::NSBackingStoreBuffered, true);
                window.setReleasedWhenClosed(false);
                let view: Retained<View> = msg_send_id![main.alloc::<View>(), initWithFrame: NSRect::new(NSPoint::ZERO, frame.size)];
                (window, view)
            };
            window.setContentView(Some(&view));
            let game = Game::with(rows);
            let adapter = macos::attach(&view, &game.reader.board);
            Self { window, view, game, adapter }
        }
        fn all(&self) -> Vec<Thing> {
            let mut out: Vec<Thing> = vec![];
            let tops: Option<Things> = get!(self.view, accessibilityChildren);
            let mut open: Vec<Thing> = tops.unwrap().iter_retained().collect();
            open.reverse();
            while let Some(next) = open.pop() {
                let below: Option<Things> = get!(next, accessibilityChildren);
                open.extend(below.unwrap().iter_retained().collect::<Vec<_>>().into_iter().rev());
                out.push(next);
            }
            out
        }
        fn find(&self, wanted: &str) -> Thing {
            self.all().into_iter().find(|e| id(e) == wanted).unwrap_or_else(|| panic!("no {wanted}"))
        }
        /// Let the game go on, and give what readers were told, with names for the numbers of elements.
        fn told(&mut self) -> Vec<String> {
            self.game.frame();
            // Reports have a pace.
            std::thread::sleep(Duration::from_millis(35));
            self.game.frame();
            let tree = self.game.reader.board.look().1;
            let name = |told: String| match told.rsplit_once(':').and_then(|(what, key)| Some((what, tree.get(key.parse().ok()?)?))) {
                Some((what, node)) if !what.starts_with("AXLayout") && !what.starts_with("AXAnnouncement") => format!("{what}:{}", node.id),
                _ => told,
            };
            self.adapter.posted.take().into_iter().map(name).collect()
        }
    }

    /// Run one of the two tests in a program of its own.
    fn alone(test: &str) {
        let out = std::process::Command::new(std::env::current_exe().unwrap()).env(CHILD, test).output().unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(out.status.success() && said.contains("done"), "{said}");
        println!("{said}");
    }
    /// AppKit makes windows only on a program's first thread, and tests never run there. So that program goes
    /// another way before its `main`.
    #[used]
    #[unsafe(link_section = "__DATA,__mod_init_func")]
    static BEFORE_MAIN: extern "C" fn() = before_main;
    extern "C" fn before_main() {
        let run = match std::env::var(CHILD).as_deref() {
            Ok("play") => play,
            Ok("measure") => measure,
            _ => return,
        };
        let done = std::panic::catch_unwind(run).is_ok();
        println!("{}", if done { "done" } else { "failed" });
        std::process::exit(i32::from(!done));
    }
    #[test]
    fn a_reader_reads_and_plays() {
        alone("play");
    }
    /// What it costs, for a reader that goes through everything after each change.
    #[test]
    #[ignore = "figures, not a check"]
    fn reading_costs_little() {
        alone("measure");
    }
    fn play() {
        let mut s = Screen::open(12);
        // Nobody has asked.
        s.game.frame();
        assert!(s.adapter.posted.borrow().is_empty() && !s.game.reader.listening() && lock(&s.game.reader.board.read).serial == 0);
        // The longer list comes with the frame after the first question.
        s.all();
        assert!(s.told().iter().any(|t| t.starts_with("AXLayoutChanged:")));

        // What there is, in reading order and with what holds it.
        let order: Vec<String> = s.all().iter().map(|e| id(e)).collect();
        let want = ["title", "go", "count", "never", "captions", "modes", "easy", "hard", "music", "health", "quality", "visitor", "notes", "scroller", "row0"];
        assert_eq!(order[..want.len()], want);
        let above: Option<Things> = get!(s.window, accessibilityChildren);
        assert!(above.unwrap().iter().any(|e| id(e) == "title"), "the window passes on what its view holds");
        let (modes, hard) = (s.find("modes"), s.find("hard"));
        assert_eq!(ids(get!(modes, accessibilityChildren)), ["easy", "hard"]);
        let parent: Option<Thing> = get!(hard, accessibilityParent);
        assert!(std::ptr::eq(&*parent.unwrap(), &*modes), "each element is one object");
        for question in [sel!(accessibilityParent), sel!(accessibilityWindow), sel!(accessibilityTopLevelUIElement)] {
            // SAFETY: These three take nothing and give an object.
            let got: Option<Thing> = unsafe { msg_send_id![&*modes, performSelector: question] };
            assert!(std::ptr::eq(&*got.unwrap(), (&raw const *s.window).cast()), "{question:?}");
        }
        for (name, role, subrole) in [
            ("title", "AXHeading", ""),
            ("go", "AXButton", ""),
            ("count", "AXStaticText", ""),
            ("captions", "AXCheckBox", "AXSwitch"),
            ("modes", "AXRadioGroup", ""),
            ("easy", "AXRadioButton", ""),
            ("music", "AXSlider", ""),
            ("health", "AXLevelIndicator", ""),
            ("quality", "AXPopUpButton", ""),
            ("visitor", "AXTextField", ""),
            ("notes", "AXTextArea", ""),
            ("scroller", "AXList", "AXContentList"),
        ] {
            let e = s.find(name);
            assert_eq!((text(get!(e, accessibilityRole)).as_str(), text(get!(e, accessibilitySubrole)).as_str()), (role, subrole), "{name}");
            // In the language of the computer.
            assert!(!text(get!(e, accessibilityRoleDescription)).is_empty(), "{name}");
        }
        let e = |id| s.find(id);
        assert_eq!((text(get!(e("title"), accessibilityLabel)).as_str(), number(&e("title"))), ("Options", 1.));
        assert_eq!((says(&e("count")).as_str(), text(get!(e("count"), accessibilityLabel)).as_str()), ("Pressed 0", ""));
        assert_eq!((text(get!(e("captions"), accessibilityHelp)).as_str(), number(&e("captions"))), ("Shows what is said", 0.));
        assert_eq!((number(&e("easy")), number(&e("hard")), says(&e("quality")).as_str()), (1., 0., "Low"));
        assert_eq!((number(&e("health")), text(get!(e("health"), accessibilityValueDescription)).as_str()), (20., "20 of 50"));
        let (enabled, dimmed): (bool, bool) = (ask!(e("go"), isAccessibilityEnabled), ask!(e("never"), isAccessibilityEnabled));
        assert!(enabled && !dimmed);
        assert!(allowed(&e("go"), sel!(accessibilityPerformPress)) && !allowed(&e("title"), sel!(accessibilityPerformPress)));
        assert!(allowed(&e("music"), sel!(setAccessibilityValue:)) && !allowed(&e("health"), sel!(setAccessibilityValue:)));
        assert!(!allowed(&e("go"), sel!(accessibilityNumberOfCharacters)) && !allowed(&e("go"), sel!(accessibilityURL)));

        // The hidden window lies 100 points from the left and 50 from the bottom, and is 800 high.
        let place = |of: &AnyObject| -> NSRect { ask!(of, accessibilityFrame) };
        assert_eq!(place(&e("title")), NSRect::new(NSPoint::new(100., 830.), NSSize::new(200., 20.)));
        for name in ["title", "hard", "music", "notes"] {
            let at = place(&e(name));
            let hit: Option<Thing> = get!(s.view, accessibilityHitTest: NSPoint::new(at.origin.x + at.size.width / 2., at.origin.y + at.size.height / 2.));
            assert_eq!(id(&hit.unwrap()), name);
        }
        for screen in NSScreen::screens(MainThreadMarker::new().unwrap()) {
            let to = screen.frame().origin;
            // SAFETY: It moves a window that nobody sees.
            unsafe { s.window.setFrameOrigin(NSPoint::new(to.x + 7., to.y + 9.)) };
            let from = s.window.frame().origin;
            assert_eq!(place(&e("title")).origin, NSPoint::new(from.x, from.y + 780.), "on every monitor");
        }

        // Playing. All of it goes the way of a key or a click.
        let press = |s: &mut Screen, name: &str| -> (bool, Vec<String>) { (ask!(s.find(name), accessibilityPerformPress), s.told()) };
        let (done, told) = press(&mut s, "go");
        assert!(done && told.contains(&"AXValueChanged:count".into()), "{told:?}");
        assert_eq!(told.last().unwrap(), "AXAnnouncementRequested:Saved 1:50", "messages come last");
        assert!(!press(&mut s, "never").0 && !press(&mut s, "title").0);
        let told = press(&mut s, "captions").1;
        assert_eq!(told, ["AXValueChanged:captions", "AXFocusedUIElementChanged:captions"]);
        assert_eq!(number(&s.find("captions")), 1.);
        let focus: Option<Thing> = get!(s.view, accessibilityFocusedUIElement);
        assert!(id(&focus.unwrap()) == "captions" && ask!(s.find("captions"), isAccessibilityFocused));
        press(&mut s, "hard");
        assert_eq!((number(&s.find("easy")), number(&s.find("hard"))), (0., 1.));
        let up: bool = ask!(s.find("music"), accessibilityPerformIncrement);
        assert!(up && s.told().contains(&"AXValueChanged:music".into()) && number(&s.find("music")) == 6.);
        for _ in 0..4 {
            let up: bool = ask!(s.find("music"), accessibilityPerformIncrement);
            assert!(up);
            s.told();
        }
        assert_eq!(number(&s.find("music")), 10., "and stays at the end");
        let _: () = ask!(s.find("music"), setAccessibilityValue: &*NSNumber::new_f64(3.));
        s.told();
        assert_eq!(s.game.state("music"), json!(4));
        let _: () = ask!(s.find("go"), setAccessibilityFocused: true);
        assert_eq!(s.told(), ["AXFocusedUIElementChanged:go"]);

        // Out of sight, until it is asked for.
        let actions = |s: &Screen, name: &str| -> Vec<String> {
            let names: Option<Retained<NSArray<NSString>>> = get!(s.find(name), accessibilityActionNames);
            names.unwrap().iter().map(|n| n.to_string()).collect()
        };
        assert!(actions(&s, "row9") == ["AXScrollToVisible"] && actions(&s, "go").is_empty());
        let below = |s: &Screen| place(&s.find("row9")).origin.y < place(&s.find("scroller")).origin.y;
        assert!(below(&s));
        let _: () = ask!(s.find("row9"), accessibilityPerformAction: &*NSString::from_str("AXScrollToVisible"));
        s.told();
        assert!(!below(&s) && s.game.state("picked").is_null());

        // A list that opens, and the choice the player is on.
        let _: () = ask!(s.find("quality"), setAccessibilityExpanded: true);
        let told = s.told();
        assert!(told.contains(&"AXExpandedChanged:quality".into()) && told.last().unwrap().starts_with("AXFocusedUIElementChanged:"), "{told:?}");
        let menu: Option<Things> = get!(s.find("quality"), accessibilityChildren);
        let menu = menu.unwrap().get_retained(0).unwrap();
        assert_eq!(text(get!(menu, accessibilityRole)), "AXMenu");
        let choices: Option<Things> = get!(menu, accessibilityChildren);
        let choices = choices.unwrap();
        assert_eq!(choices.iter().map(|c| text(get!(c, accessibilityLabel))).collect::<Vec<_>>(), ["Low", "High", "Ultra"]);
        let chosen: Option<Things> = get!(s.find("quality"), accessibilitySelectedChildren);
        assert_eq!(chosen.unwrap().iter().map(|c| text(get!(c, accessibilityLabel))).collect::<Vec<_>>(), ["Low"]);
        let high = choices.get_retained(1).unwrap();
        same(ask!(high, accessibilityIndex), 1isize);
        let _: () = ask!(high, setAccessibilitySelected: true);
        let told = s.told();
        assert!(told.iter().filter(|t| t.starts_with("AXUIElementDestroyed:")).count() == 4 && says(&s.find("quality")) == "High", "{told:?}");
        // The choice has gone, and a reader that still holds it gets nothing.
        assert!(text(get!(high, accessibilityLabel)).is_empty() && text(get!(high, accessibilityRole)) == "AXUnknown" && !allowed(&high, sel!(accessibilityPerformPress)));
        let press_again: bool = ask!(high, accessibilityPerformPress);
        assert!(!press_again);

        // A field and its text, in units of UTF-16.
        let field = s.find("visitor");
        same(ask!(field, accessibilityNumberOfCharacters), 9isize);
        assert_eq!(says(&field), "Ada 👩‍🚀");
        same(ask!(field, accessibilityRangeForIndex: 6isize), NSRange::new(4, 5));
        let _: () = ask!(field, setAccessibilityValue: &*NSString::from_str("Grace 👩‍🚀 Hopper"));
        let told = s.told();
        assert!(told.contains(&"AXValueChanged:visitor".into()), "{told:?}");
        let _: () = ask!(field, setAccessibilitySelectedTextRange: NSRange::new(6, 5));
        let told = s.told();
        assert!(told.contains(&"AXSelectedTextChanged:visitor".into()), "{told:?}");
        assert_eq!((text(get!(field, accessibilitySelectedText)).as_str(), s.game.state("mark")), ("👩‍🚀", json!([6, 7])));
        same(ask!(field, accessibilitySelectedTextRange), NSRange::new(6, 5));
        assert_eq!(text(get!(field, accessibilityStringForRange: NSRange::new(12, 6))), "Hopper");
        assert_eq!(text(get!(field, accessibilityStringForRange: NSRange::new(12, 7))), "");
        let styled: Option<Retained<NSAttributedString>> = get!(field, accessibilityAttributedStringForRange: NSRange::new(0, 5));
        assert_eq!(styled.unwrap().string().to_string(), "Grace");
        let (whole, word): (NSRect, NSRect) = (place(&field), ask!(field, accessibilityFrameForRange: NSRange::new(12, 6)));
        assert!(word.size.width > 20. && word.origin.x > whole.origin.x && word.origin.x + word.size.width < whole.origin.x + whole.size.width, "{word:?} in {whole:?}");
        let caret: NSRect = ask!(field, accessibilityFrameForRange: NSRange::new(12, 0));
        assert!(caret.size.width == 0. && caret.size.height > 10. && (caret.origin.x - word.origin.x).abs() < 0.1, "{caret:?}");
        let middle = NSPoint::new(word.origin.x + 1., word.origin.y + word.size.height / 2.);
        same(ask!(field, accessibilityRangeForPosition: middle), NSRange::new(12, 0));
        // It wraps, so the second of its three lines begins within a sentence.
        let notes = s.find("notes");
        let line = |n: isize| -> String {
            let range: NSRange = ask!(notes, accessibilityRangeForLine: n);
            text(get!(notes, accessibilityStringForRange: range))
        };
        assert!(line(0).starts_with("The quick") && line(1).ends_with("dog.\n") && line(2) == "It sleeps now." && line(3).is_empty(), "{:?}", [line(0), line(1), line(2)]);
        same(ask!(notes, accessibilityLineForIndex: 45isize), 2isize);
        same(ask!(notes, accessibilityLineForIndex: 0isize), 0isize);

        // A question to the player.
        let told = press(&mut s, "ask").1;
        assert!(told.contains(&"AXFocusedUIElementChanged:no".into()) && told.iter().any(|t| t.starts_with("AXLayoutChanged:")), "{told:?}");
        let sure = s.find("sure");
        assert_eq!((text(get!(sure, accessibilitySubrole)).as_str(), text(get!(sure, accessibilityLabel)).as_str()), ("AXDialog", "Leave the game?"));
        println!("the dialog is a {}", text(get!(sure, accessibilityRoleDescription)));
        assert!(ask!(sure, isAccessibilityModal) && s.all().iter().all(|e| id(e) != "go"));
        press(&mut s, "no");
        assert!(s.game.errors.is_empty(), "{:?}", s.game.errors);

        // A reader waits for each answer before it asks for the next thing. A frame has to answer many.
        let view = Retained::as_ptr(&s.view) as usize;
        let reader = std::thread::spawn(move || {
            for _ in 0..200 {
                // SAFETY: The view outlives the thread, and what it is asked runs on the first thread.
                let _: () = unsafe { msg_send![view as *const AnyObject, performSelectorOnMainThread: sel!(accessibilityFocusedUIElement), withObject: std::ptr::null::<AnyObject>(), waitUntilDone: true] };
            }
        });
        let mut frames = 0;
        while !reader.is_finished() && frames < 1000 {
            s.game.frame();
            frames += 1;
        }
        println!("200 questions in {frames} frames");
        assert!(frames < 100);
        s.told();

        // Nobody asks for a while. Only the focus is still reported, for those that wait for it.
        let board = s.game.reader.board.clone();
        *lock(&board.called) = Instant::now().checked_sub(macos::PATIENCE * 2).unwrap();
        s.told();
        assert!(!s.game.reader.listening());
        board.press(node(&board.look().1, "captions").key).unwrap();
        board.rest();
        assert_eq!(s.told(), ["AXFocusedUIElementChanged:captions"]);
        assert!(!s.game.reader.listening(), "AppKit itself asks nothing");
        assert!(!s.find("captions").class().name().is_empty() && s.game.reader.listening());

        // The window goes away, and a reader still holds something.
        let go = s.find("go");
        let adapter = s.adapter.clone();
        drop(s.game);
        assert!(adapter.posted.take().iter().any(|t| t.starts_with("AXUIElementDestroyed:")));
        let own: Option<Things> = get!(s.view, accessibilityChildren);
        assert_eq!(own.map_or(0, |a| a.len()), 0);
        drop((adapter, s.adapter));
        assert!(text(get!(go, accessibilityLabel)).is_empty());
    }
    fn measure() {
        let mut s = Screen::open(486);
        for _ in 0..200 {
            s.game.frame();
        }
        // What the interface itself pays for its list, with what is out of sight only for a reader.
        let list = |game: &Game| {
            let begun = Instant::now();
            for _ in 0..20 {
                std::hint::black_box(game.surface.tree.elements(&game.rows));
            }
            (begun.elapsed() / 20, game.rows.len())
        };
        println!("nobody asks: {:?} a frame, and {:?} for the list", s.game.usual(), list(&s.game));
        assert!(!s.game.reader.listening() && s.game.usual() < Duration::from_millis(1));
        s.all();
        s.told();
        let (mut rounds, mut reports, mut still) = (vec![], vec![], vec![]);
        for _ in 0..20 {
            let begun = Instant::now();
            let all = s.all();
            for e in &all {
                let _ = (text(get!(e, accessibilityRole)), text(get!(e, accessibilityLabel)), place_of(e), allowed(e, sel!(accessibilityPerformPress)));
            }
            rounds.push(begun.elapsed() / all.len() as u32);
            let _: bool = ask!(all[1], accessibilityPerformPress);
            std::thread::sleep(Duration::from_millis(35));
            // Without the time that a frame gives to further questions.
            *lock(&s.game.reader.board.called) = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
            s.game.spent.clear();
            s.game.frame();
            reports.push(s.game.usual());
            s.game.frame();
            still.push(*s.game.spent.last().unwrap());
            assert!(all.len() >= 500);
        }
        let middle = |mut all: Vec<Duration>| {
            all.sort_unstable();
            all[all.len() / 2]
        };
        println!("somebody asks: {:?} for the list", list(&s.game));
        println!("a reader takes {:?} an element, a frame with a change {:?}, one without {:?}", middle(rounds), middle(reports), middle(still));
    }
    fn place_of(of: &AnyObject) -> NSRect {
        ask!(of, accessibilityFrame)
    }
}
