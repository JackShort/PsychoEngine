//! A reader in a program of its own, against a window that nobody sees. The window's thread runs the real
//! interface, as in the player. Narrator and other readers use the same interface of Windows.
// The names are those of UI Automation.
#![allow(non_upper_case_globals)]
use super::{
    super::windows::Adapter,
    *,
};
use std::{
    ffi::c_void,
    process::{Command, Stdio},
    sync::atomic::AtomicUsize,
};
use ::windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY},
            Variant::VARIANT,
        },
        UI::Accessibility::*,
    },
    core::{BSTR, Interface, Ref, Result, implement},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WINDOW: &str = "PSYCHOENGINE_READER_WINDOW";
/// How long the game stands still when the reader asks it to.
const HANG: Duration = Duration::from_millis(1500);

static ADAPTER: Mutex<Option<Arc<Adapter>>> = Mutex::new(None);
static QUESTIONS: AtomicUsize = AtomicUsize::new(0);
unsafe extern "system" fn received(window: windows_sys::Win32::Foundation::HWND, message: u32, wide: usize, long: isize) -> isize {
    if message == WM_GETOBJECT {
        QUESTIONS.fetch_add(1, Ordering::SeqCst);
        let adapter = lock(&ADAPTER).clone();
        if let Some(answer) = adapter.and_then(|a| a.answer(wide, long)) {
            return answer;
        }
    }
    // SAFETY: The arguments are the ones Windows gave.
    unsafe { DefWindowProcW(window, message, wide, long) }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
#[test]
fn another_program_reads_and_plays() {
    let (class, title) = (wide("PsychoEngineReaderTest"), wide("Bell Yard"));
    // SAFETY: The class and the window belong to this thread, and the names outlive the calls.
    let window = unsafe {
        let mut kind: WNDCLASSW = std::mem::zeroed();
        kind.lpfnWndProc = Some(received);
        kind.lpszClassName = class.as_ptr();
        assert_ne!(RegisterClassW(&kind), 0);
        // Without WS_VISIBLE, and never shown.
        CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_POPUP, 0, 0, 960, 1200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
    };
    assert!(!window.is_null());
    let mut game = Game::new();
    let adapter = Adapter::new(window as isize, &game.reader.board);
    *lock(&ADAPTER) = Some(adapter.clone());
    let mut reader = Command::new(std::env::current_exe().unwrap())
        .args(["screen_reader::tests::client::the_reader", "--exact", "--nocapture"])
        .env(WINDOW, (window as isize).to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    let mut hangs = json!(null);
    let done = loop {
        // SAFETY: The message is ours, and the window belongs to this thread.
        unsafe {
            let mut message: MSG = std::mem::zeroed();
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
        }
        game.frame();
        if game.state("hang") != hangs {
            hangs = game.state("hang");
            std::thread::sleep(HANG);
        }
        if let Some(done) = reader.try_wait().unwrap() {
            break done;
        }
        if begun.elapsed() > Duration::from_secs(90) {
            reader.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(4));
    };
    let out = reader.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    println!("{said}\nthe game spent {:?} a frame, {} questions to the window", game.usual(), QUESTIONS.load(Ordering::SeqCst));
    assert!(done.success() && said.contains("1 passed"), "{said}");
    assert!(game.errors.is_empty(), "{:?}", game.errors);
    for (key, value) in [("count", json!(1)), ("captions", json!(true)), ("mode", json!("hard")), ("music", json!(8)), ("quality", json!("high")), ("picked", json!("row9")), ("name", json!("Grace Hopper")), ("mark", json!([6, 12]))] {
        assert_eq!(world_number(game.state(key)), world_number(value), "{key}");
    }
    let field = node(&game.reader.board.tree(), "visitor").key;
    let focused = lock(&adapter.focused).clone();
    assert!(focused.len() >= 5 && focused.contains(&field), "{focused:?}");
    // It takes a few millionths of a second, also in a build without optimizing.
    assert!(game.usual() < Duration::from_millis(1), "{:?}", game.usual());
    adapter.close();
    assert!(adapter.answer(0, UiaRootObjectId as isize).is_none());
    *lock(&ADAPTER) = None;
    // SAFETY: The window belongs to this thread.
    unsafe { DestroyWindow(window) };
}
fn world_number(v: Value) -> Value {
    v.as_f64().map_or(v, |n| json!(n))
}

/// What the reader heard, as "what:element".
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<String>>>);
impl Heard {
    fn add(&self, what: &str, from: Ref<IUIAutomationElement>) -> Result<()> {
        // SAFETY: The element lives as long as the call.
        let id = from.ok().and_then(|e| unsafe { e.CurrentAutomationId() }).map(|s| s.to_string()).unwrap_or_default();
        lock(&self.0).push(format!("{what}:{id}"));
        Ok(())
    }
    /// Wait for it, and forget everything up to it.
    fn expect(&self, what: &str) {
        let begun = Instant::now();
        loop {
            let mut heard = lock(&self.0);
            if let Some(at) = heard.iter().position(|h| h == what) {
                heard.drain(..=at);
                return;
            }
            assert!(begun.elapsed() < Duration::from_secs(10), "waited in vain for {what} and heard {heard:?}");
            drop(heard);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
#[implement(IUIAutomationEventHandler, IUIAutomationPropertyChangedEventHandler, IUIAutomationStructureChangedEventHandler)]
struct Ear(Heard);
impl IUIAutomationEventHandler_Impl for Ear_Impl {
    fn HandleAutomationEvent(&self, sender: Ref<IUIAutomationElement>, event: UIA_EVENT_ID) -> Result<()> {
        let what = match event {
            UIA_LiveRegionChangedEventId => "live",
            UIA_Invoke_InvokedEventId => "invoked",
            UIA_Text_TextChangedEventId => "text",
            UIA_Text_TextSelectionChangedEventId => "caret",
            UIA_SelectionItem_ElementSelectedEventId => "chosen",
            _ => "other",
        };
        self.0.add(what, sender)
    }
}
impl IUIAutomationPropertyChangedEventHandler_Impl for Ear_Impl {
    fn HandlePropertyChangedEvent(&self, sender: Ref<IUIAutomationElement>, property: UIA_PROPERTY_ID, value: &VARIANT) -> Result<()> {
        let value = f64::try_from(value).ok().or(i32::try_from(value).ok().map(f64::from));
        self.0.add(&format!("{}={}", property.0, value.map_or(String::new(), |v| v.to_string())), sender)
    }
}
impl IUIAutomationStructureChangedEventHandler_Impl for Ear_Impl {
    fn HandleStructureChangedEvent(&self, sender: Ref<IUIAutomationElement>, _: StructureChangeType, _: *const SAFEARRAY) -> Result<()> {
        self.0.add("children", sender)
    }
}

fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let begun = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(begun.elapsed() < Duration::from_secs(10), "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}
struct Reader {
    uia: IUIAutomation,
    root: IUIAutomationElement,
}
impl Reader {
    fn look(&self, id: &str) -> Option<IUIAutomationElement> {
        // SAFETY: Calls on interfaces that this program holds, here and below.
        unsafe {
            let wanted = self.uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id))).unwrap();
            self.root.FindFirst(TreeScope_Descendants, &wanted).ok()
        }
    }
    fn find(&self, id: &str) -> IUIAutomationElement {
        eventually(id, || self.look(id))
    }
    fn pattern<T: Interface>(&self, id: &str, pattern: UIA_PATTERN_ID) -> T {
        unsafe { self.find(id).GetCurrentPatternAs(pattern) }.unwrap_or_else(|e| panic!("{id}: {e}"))
    }
    fn name(&self, id: &str) -> String {
        unsafe { self.find(id).CurrentName() }.unwrap().to_string()
    }
    fn property(&self, id: &str, property: UIA_PROPERTY_ID) -> VARIANT {
        unsafe { self.find(id).GetCurrentPropertyValue(property) }.unwrap()
    }
    fn number(&self, id: &str, property: UIA_PROPERTY_ID) -> i32 {
        i32::try_from(&self.property(id, property)).unwrap()
    }
    fn reads(&self, what: &str, id: &str, want: &str, read: impl Fn(&Self) -> String) {
        eventually(&format!("{what} of {id} to be {want}"), || (read(self) == want).then_some(()));
    }
    fn press(&self, id: &str) -> Result<()> {
        unsafe { self.pattern::<IUIAutomationInvokePattern>(id, UIA_InvokePatternId).Invoke() }
    }
}
/// The other half of [`another_program_reads_and_plays`]. On its own it has no window to read.
#[test]
fn the_reader() {
    let Ok(window) = std::env::var(WINDOW) else { return };
    let window = HWND(window.parse::<isize>().unwrap() as *mut c_void);
    // SAFETY: Calls on interfaces that this program holds, for the whole test.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).unwrap();
        let root = uia.ElementFromHandle(window).unwrap();
        let r = Reader { uia: uia.clone(), root: root.clone() };
        assert_eq!(root.CurrentName().unwrap().to_string(), "Bell Yard");
        let heard = Heard::default();
        let ear = || Ear(heard.clone());
        for event in [UIA_LiveRegionChangedEventId, UIA_Invoke_InvokedEventId, UIA_Text_TextChangedEventId, UIA_Text_TextSelectionChangedEventId, UIA_SelectionItem_ElementSelectedEventId] {
            uia.AddAutomationEventHandler(event, &root, TreeScope_Subtree, None, &IUIAutomationEventHandler::from(ear())).unwrap();
        }
        let watched = [UIA_NamePropertyId, UIA_ToggleToggleStatePropertyId, UIA_RangeValueValuePropertyId, UIA_ExpandCollapseExpandCollapseStatePropertyId];
        uia.AddPropertyChangedEventHandlerNativeArray(&root, TreeScope_Subtree, None, &IUIAutomationPropertyChangedEventHandler::from(ear()), &watched).unwrap();
        uia.AddStructureChangedEventHandler(&root, TreeScope_Subtree, None, &IUIAutomationStructureChangedEventHandler::from(ear())).unwrap();
        // The longer list comes with the frame after the first question.
        r.find("row9");
        let asked = Instant::now();
        let all = root.FindAll(TreeScope_Descendants, &uia.ControlViewCondition().unwrap()).unwrap();
        let order: Vec<String> = (0..all.Length().unwrap()).map(|i| all.GetElement(i).unwrap().CurrentAutomationId().unwrap().to_string()).collect();
        println!("read {} elements in {:?}", order.len(), asked.elapsed());
        let rows: Vec<String> = (0..12).map(|i| format!("row{i}")).collect();
        let want = ["title", "go", "count", "never", "captions", "modes", "easy", "hard", "music", "health", "quality", "visitor", "notes", "scroller"];
        assert_eq!(order[..want.len()], want);
        assert_eq!(order[want.len()..want.len() + 12], rows);

        assert_eq!((r.name("title").as_str(), r.name("go").as_str(), r.name("toast").as_str()), ("Options", "Go", "Welcome"));
        for (id, control) in [
            ("title", UIA_TextControlTypeId),
            ("go", UIA_ButtonControlTypeId),
            ("captions", UIA_ButtonControlTypeId),
            ("easy", UIA_RadioButtonControlTypeId),
            ("music", UIA_SliderControlTypeId),
            ("health", UIA_ProgressBarControlTypeId),
            ("quality", UIA_ComboBoxControlTypeId),
            ("visitor", UIA_EditControlTypeId),
            ("scroller", UIA_ListControlTypeId),
        ] {
            assert_eq!(r.find(id).CurrentControlType().unwrap(), control, "{id}");
        }
        assert_eq!((r.number("title", UIA_HeadingLevelPropertyId), r.number("toast", UIA_LiveSettingPropertyId)), (HeadingLevel1.0, 1));
        assert_eq!(r.find("captions").CurrentHelpText().unwrap().to_string(), "Shows what is said");
        let box_of = |id| r.find(id).CurrentBoundingRectangle().unwrap();
        let title = box_of("title");
        assert_eq!((title.left, title.top, title.right, title.bottom), (0, 0, 300, 30));

        r.press("go").unwrap();
        heard.expect("invoked:go");
        heard.expect("live:toast");
        r.reads("the name", "count", "Pressed 1", |r| r.name("count"));
        assert_eq!(r.name("toast"), "Saved 1");
        assert_eq!(r.press("never").unwrap_err().code().0 as u32, UIA_E_ELEMENTNOTENABLED);
        let captions: IUIAutomationTogglePattern = r.pattern("captions", UIA_TogglePatternId);
        captions.Toggle().unwrap();
        heard.expect(&format!("{}=1:captions", UIA_ToggleToggleStatePropertyId.0));
        assert_eq!(captions.CurrentToggleState().unwrap(), ToggleState_On);
        r.pattern::<IUIAutomationSelectionItemPattern>("hard", UIA_SelectionItemPatternId).Select().unwrap();
        heard.expect("chosen:hard");
        let music: IUIAutomationRangeValuePattern = r.pattern("music", UIA_RangeValuePatternId);
        assert_eq!((music.CurrentMinimum().unwrap(), music.CurrentMaximum().unwrap(), music.CurrentSmallChange().unwrap()), (0., 10., 2.));
        music.SetValue(7.4).unwrap();
        heard.expect(&format!("{}=8:music", UIA_RangeValueValuePropertyId.0));
        let health: IUIAutomationRangeValuePattern = r.pattern("health", UIA_RangeValuePatternId);
        assert!(health.CurrentIsReadOnly().unwrap().as_bool() && health.SetValue(3.).is_err());

        // A list that opens, and the choice the player is on.
        let quality: IUIAutomationExpandCollapsePattern = r.pattern("quality", UIA_ExpandCollapsePatternId);
        let shown = |r: &Reader| r.pattern::<IUIAutomationValuePattern>("quality", UIA_ValuePatternId).CurrentValue().unwrap().to_string();
        assert_eq!(shown(&r), "Low");
        quality.Expand().unwrap();
        heard.expect("children:quality");
        let wanted = uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from("High"))).unwrap();
        let high = eventually("the choice", || root.FindFirst(TreeScope_Descendants, &wanted).ok());
        assert_eq!((high.CurrentControlType().unwrap(), i32::try_from(&high.GetCurrentPropertyValue(UIA_SizeOfSetPropertyId).unwrap()).unwrap()), (UIA_ListItemControlTypeId, 3));
        high.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).unwrap().Select().unwrap();
        r.reads("the value", "quality", "High", shown);
        assert_eq!(quality.CurrentExpandCollapseState().unwrap(), ExpandCollapseState_Collapsed);
        // The list has gone, and says so.
        assert_eq!(eventually("the end of the choice", || high.CurrentName().err()).code().0 as u32, UIA_E_ELEMENTNOTAVAILABLE);

        // Out of sight, until something is done with it.
        assert!(r.find("row9").CurrentIsOffscreen().unwrap().as_bool());
        r.press("row9").unwrap();
        eventually("the row", || (!r.find("row9").CurrentIsOffscreen().unwrap().as_bool()).then_some(()));
        let scroller: IUIAutomationScrollPattern = r.pattern("scroller", UIA_ScrollPatternId);
        scroller.SetScrollPercent(UIA_ScrollPatternNoScroll, 0.).unwrap();
        eventually("the top", || (scroller.CurrentVerticalScrollPercent().unwrap() == 0.).then_some(()));

        // A field and its text.
        r.pattern::<IUIAutomationValuePattern>("visitor", UIA_ValuePatternId).SetValue(&BSTR::from("Grace Hopper")).unwrap();
        eventually("the focus", || r.find("visitor").CurrentHasKeyboardFocus().unwrap().as_bool().then_some(()));
        let visitor: IUIAutomationTextPattern2 = r.pattern("visitor", UIA_TextPattern2Id);
        let whole = visitor.DocumentRange().unwrap();
        r.reads("the text", "visitor", "Grace Hopper", |_| whole.GetText(-1).unwrap().to_string());
        let word = whole.Clone().unwrap();
        word.ExpandToEnclosingUnit(TextUnit_Word).unwrap();
        assert_eq!(word.GetText(-1).unwrap().to_string(), "Grace ");
        assert_eq!((word.Move(TextUnit_Word, 5).unwrap(), word.GetText(-1).unwrap().to_string().as_str()), (1, "Hopper"));
        assert_eq!(word.CompareEndpoints(TextPatternRangeEndpoint_End, &whole, TextPatternRangeEndpoint_End).unwrap(), 0);
        assert!(whole.Compare(&whole.Clone().unwrap()).unwrap().as_bool() && !whole.Compare(&word).unwrap().as_bool());
        word.Select().unwrap();
        heard.expect("caret:visitor");
        let chosen = eventually("the selection", || {
            let range = visitor.GetSelection().unwrap().GetElement(0).unwrap();
            (range.GetText(-1).unwrap() == "Hopper").then_some(range)
        });
        assert!(chosen.Compare(&word).unwrap().as_bool());
        let mut active = Default::default();
        let caret = visitor.GetCaretRange(&mut active).unwrap();
        assert!(active.as_bool() && caret.CompareEndpoints(TextPatternRangeEndpoint_Start, &whole, TextPatternRangeEndpoint_End).unwrap() == 0);
        let boxes = |range: &IUIAutomationTextRange| {
            let array = range.GetBoundingRectangles().unwrap();
            let (mut at, mut n) = (std::ptr::null_mut(), 0);
            n += uia.SafeArrayToRectNativeArray(array, &mut at).unwrap();
            std::slice::from_raw_parts(at, n as usize).to_vec()
        };
        let (field, letters) = (box_of("visitor"), boxes(&word));
        assert!(letters.len() == 1 && letters[0].left > field.left && letters[0].right < field.right && letters[0].top >= field.top, "{letters:?}");
        let notes: IUIAutomationTextPattern = r.pattern("notes", UIA_TextPatternId);
        let line = notes.DocumentRange().unwrap();
        // It wraps, so the second of its three lines begins within a sentence.
        assert!(boxes(&line).len() >= 3);
        line.ExpandToEnclosingUnit(TextUnit_Line).unwrap();
        let first = line.GetText(-1).unwrap().to_string();
        assert!(first.starts_with("The quick") && !first.contains("dog"), "{first}");
        assert_eq!((line.Move(TextUnit_Paragraph, 1).unwrap(), line.GetText(-1).unwrap().to_string().as_str()), (1, "It sleeps now."));
        assert_eq!(line.GetText(4).unwrap(), "It s");

        // The game stands still. A reader goes on with what it holds. Only a search from the window down
        // would wait, because Windows asks the window's own thread first.
        let (hang, rows) = (r.find("hang"), r.find("scroller"));
        let third = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from("row3"))).unwrap();
        r.press("hang").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let still = Instant::now();
        let mut longest = Duration::ZERO;
        for _ in 0..50 {
            let one = Instant::now();
            assert_eq!(hang.CurrentName().unwrap(), "Hang");
            assert!(whole.GetText(-1).unwrap() == "Grace Hopper" && rows.FindFirst(TreeScope_Descendants, &third).is_ok());
            longest = longest.max(one.elapsed());
        }
        println!("50 rounds of questions in {:?} while the game stood still, the longest {longest:?}", still.elapsed());
        assert!(still.elapsed() < HANG / 2, "{:?}", still.elapsed());

        // A question to the player.
        r.press("ask").unwrap();
        eventually("the focus", || r.find("no").CurrentHasKeyboardFocus().unwrap().as_bool().then_some(()));
        assert!(bool::try_from(&r.property("sure", UIA_IsDialogPropertyId)).unwrap() && r.name("sure") == "Leave the game?" && r.look("go").is_none());
        r.press("no").unwrap();
        r.find("go");
        uia.RemoveAllEventHandlers().unwrap();
    }
}
