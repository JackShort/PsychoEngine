//! The interface for NSAccessibility, through which VoiceOver, Switch Control, Voice Control and the zoom read
//! other programs on macOS.
//!
//! AppKit asks the content view of the window for its children, its focus or what lies at a point. Winit's
//! view has no answers, so it gets ours. Every element behind that is an object of its own, which looks into
//! the [`Tree`] when it is asked. AppKit asks on the game's thread, between two frames, and wants to hear of
//! changes there too. So this has no thread. Nothing here is built before the first question.
use super::{Board, Change, Live, Node, Press, ROOT, Text, Tree, What, lock};
use objc2::{
    ClassType, DeclaredClass, Message, declare_class, ffi, msg_send, msg_send_id, mutability,
    rc::{Allocated, Retained, Weak},
    runtime::{AnyObject, Imp, Sel},
    sel,
};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSAttributedString, NSDate, NSDictionary, NSNotFound, NSNumber, NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{self, Rc},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// Between two looks at what changed. An animation moves every frame, and a reader speaks far slower.
const PACE: Duration = Duration::from_millis(30);
/// A reader that asked this recently is in the middle of something.
const RECENT: Duration = Duration::from_millis(250);
/// How long a frame waits for its next question, and how much time the questions of one frame get.
const NEXT: Duration = Duration::from_millis(2);
const SHARE: Duration = Duration::from_millis(8);
/// After this long without a question the game goes back to telling only what it needs itself.
pub(super) const PATIENCE: Duration = Duration::from_secs(30);

thread_local! {
    /// AppKit gives the view no place for it.
    static WINDOW: RefCell<Option<Rc<Adapter>>> = const { RefCell::new(None) };
}

pub(super) struct Adapter {
    view: Weak<NSView>,
    board: Arc<Board>,
    /// AppKit drops the observers of an object that goes away, so each lives as long as its element.
    elements: RefCell<HashMap<u32, Retained<Element>>>,
    /// The state of the interface that readers know about.
    told: RefCell<Option<(u64, Arc<Tree>)>>,
    at: Cell<Instant>,
    /// Readers asked once and have gone quiet, with this as the focus.
    resting: Cell<bool>,
    focus: RefCell<Option<Arc<str>>>,
    /// What readers were told, for tests. Only another program could hear it.
    #[cfg(test)]
    pub(super) posted: RefCell<Vec<String>>,
}

pub(super) fn open(window: &winit::window::Window, board: &Arc<Board>) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
    // SAFETY: Winit's view lives as long as the window, and its handle is only given out on the main thread.
    attach(unsafe { handle.ns_view.cast().as_ref() }, board);
}
/// Let a view answer for the interface. Its class must not be one of AppKit's own.
pub(super) fn attach(view: &NSView, board: &Arc<Board>) -> Rc<Adapter> {
    let object: &AnyObject = view;
    let class = std::ptr::from_ref(object.class()).cast_mut().cast();
    // SAFETY: The class is registered, and a method that it has already stays. Each function has the signature
    // that AppKit calls and that the text beside it describes.
    unsafe {
        let children = std::mem::transmute::<extern "C" fn(&NSView, Sel) -> *mut AnyObject, Imp>(children);
        let focused = std::mem::transmute::<extern "C" fn(&NSView, Sel) -> *mut AnyObject, Imp>(focused);
        let hit = std::mem::transmute::<extern "C" fn(&NSView, Sel, NSPoint) -> *mut AnyObject, Imp>(hit);
        ffi::class_addMethod(class, sel!(accessibilityChildren).as_ptr(), Some(children), c"@@:".as_ptr());
        ffi::class_addMethod(class, sel!(accessibilityFocusedUIElement).as_ptr(), Some(focused), c"@@:".as_ptr());
        ffi::class_addMethod(class, sel!(accessibilityHitTest:).as_ptr(), Some(hit), c"@@:{CGPoint=dd}".as_ptr());
    }
    let adapter = Rc::new(Adapter {
        view: Weak::new(view),
        board: board.clone(),
        elements: RefCell::default(),
        told: RefCell::default(),
        at: Cell::new(Instant::now()),
        resting: Cell::new(false),
        focus: RefCell::default(),
        #[cfg(test)]
        posted: RefCell::default(),
    });
    if let Some(last) = WINDOW.replace(Some(adapter.clone())) {
        last.leave();
    }
    adapter
}
fn window(fits: impl FnOnce(&Adapter) -> bool) -> Option<Rc<Adapter>> {
    WINDOW.with_borrow(|w| w.clone()).filter(|a| fits(a))
}
/// Tell readers what has changed since the last call, if any of them listens.
pub(super) fn report(board: &Arc<Board>) {
    if let Some(adapter) = window(|a| Arc::ptr_eq(&a.board, board)) {
        adapter.report();
    }
}
pub(super) fn close(board: &Arc<Board>) {
    if let Some(adapter) = window(|a| Arc::ptr_eq(&a.board, board)) {
        WINDOW.set(None);
        adapter.leave();
    }
}

fn of(view: &NSView) -> Option<Rc<Adapter>> {
    window(|a| a.view.load().is_some_and(|v| std::ptr::eq(&*v, view)))
}
extern "C" fn children(view: &NSView, _: Sel) -> *mut AnyObject {
    let own = match of(view) {
        Some(window) => Some(any(window.children(&window.tree(), ROOT))),
        // SAFETY: Every view has this method, here and below.
        None => unsafe { msg_send_id![super(view, NSView::class()), accessibilityChildren] },
    };
    own.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}
extern "C" fn focused(view: &NSView, _: Sel) -> *mut AnyObject {
    let own = of(view).and_then(|window| window.tree().focused().map(|n| any(window.element(n.key))));
    // SAFETY: As above.
    let own = own.or_else(|| unsafe { msg_send_id![super(view, NSView::class()), accessibilityFocusedUIElement] });
    own.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}
extern "C" fn hit(view: &NSView, _: Sel, point: NSPoint) -> *mut AnyObject {
    let own = of(view).and_then(|window| {
        let tree = window.tree();
        let [x, y] = window.inside(&tree, point)?;
        let node = tree.hit(x, y)?;
        let node = if node.counts() { node } else { tree.holder(node, Node::counts)? };
        Some(any(window.element(node.key)))
    });
    // SAFETY: As above.
    let own = own.or_else(|| unsafe { msg_send_id![super(view, NSView::class()), accessibilityHitTest: point] });
    own.map_or(std::ptr::null_mut(), Retained::autorelease_return)
}

fn any<T: Message + 'static>(object: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: Everything is an object.
    unsafe { Retained::cast(object) }
}
fn kind<T: ClassType>(object: &AnyObject) -> Option<&T> {
    // SAFETY: Every object that goes through AppKit has this method, and one of the class can be used as such.
    unsafe {
        let fits: bool = msg_send![object, isKindOfClass: T::class()];
        fits.then(|| &*std::ptr::from_ref(object).cast())
    }
}
fn words(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}
fn cut(outer: [f64; 4], [x, y, width, height]: [f64; 4]) -> [f64; 4] {
    let (left, top) = (x.max(outer[0]), y.max(outer[1]));
    let (right, bottom) = ((x + width).min(outer[0] + outer[2]), (y + height).min(outer[1] + outer[3]));
    [left, top, (right - left).max(0.), (bottom - top).max(0.)]
}

impl Adapter {
    fn tree(&self) -> Arc<Tree> {
        let tree = self.board.tree();
        // What changes from here on is news.
        self.told.borrow_mut().get_or_insert_with(|| self.board.look());
        self.resting.set(false);
        tree
    }
    fn element(self: &Rc<Self>, key: u32) -> Retained<Element> {
        self.elements.borrow_mut().entry(key).or_insert_with(|| Element::new(self, key)).clone()
    }
    fn elements(self: &Rc<Self>, nodes: impl Iterator<Item = u32>) -> Retained<NSArray<AnyObject>> {
        NSArray::from_vec(nodes.map(|key| any(self.element(key))).collect())
    }
    /// The elements that an element holds, without those that only group others.
    fn children(self: &Rc<Self>, tree: &Tree, key: u32) -> Retained<NSArray<AnyObject>> {
        let mut out = vec![];
        let mut open: Vec<usize> = tree.children(key).iter().rev().copied().collect();
        while let Some(node) = open.pop().map(|i| &tree.nodes[i]) {
            if node.counts() {
                out.push(node.key);
            } else {
                open.extend(node.children.iter().rev());
            }
        }
        self.elements(out.into_iter())
    }
    fn screen(&self) -> Option<Retained<NSWindow>> {
        self.view.load()?.window()
    }
    /// A box in physical pixels from the upper left corner of the view, as AppKit counts on the screen: in
    /// points, from the lower left corner of the first monitor.
    fn outside(&self, tree: &Tree, bounds: [f64; 4]) -> NSRect {
        let Some((view, window)) = self.view.load().and_then(|v| Some((v.clone(), v.window()?))) else { return NSRect::ZERO };
        // The ratio that the boxes were made with. That of the window may be newer.
        let [x, y, width, height] = bounds.map(|v| v / tree.ratio);
        let y = if view.isFlipped() { y } else { view.bounds().size.height - y - height };
        let inside = NSRect::new(NSPoint::new(x, y), NSSize::new(width, height));
        window.convertRectToScreen(view.convertRect_toView(inside, None))
    }
    /// The way back, for a point.
    fn inside(&self, tree: &Tree, point: NSPoint) -> Option<[f64; 2]> {
        let view = self.view.load()?;
        let point = view.convertPoint_fromView(view.window()?.convertPointFromScreen(point), None);
        let y = if view.isFlipped() { point.y } else { view.bounds().size.height - point.y };
        Some([point.x * tree.ratio, y * tree.ratio])
    }

    fn report(self: &Rc<Self>) {
        if !self.board.listening.load(Ordering::Relaxed) {
            return self.nudge();
        }
        if self.board.quiet() < RECENT {
            self.serve();
        }
        if self.at.get().elapsed() < PACE {
            return;
        }
        self.at.set(Instant::now());
        if self.board.quiet() > PATIENCE {
            if reading() {
                // The player listens to something else, or thinks.
                *lock(&self.board.called) = Instant::now();
            } else {
                self.board.rest();
                self.told.take();
                self.resting.set(true);
                self.focus.replace(self.board.focused());
                return;
            }
        }
        let Some((serial, last)) = self.told.borrow().clone() else { return };
        let (now, tree) = self.board.look();
        if now > serial {
            self.told.replace(Some((now, tree.clone())));
            self.tell(&tree, tree.since(&last));
        }
    }
    /// Answer questions for a moment. A reader asks for one thing after the other, and waits for each answer. A game
    /// that fills its frames gets to one question between two of them, and a reader would take seconds for a menu.
    fn serve(&self) {
        let begun = Instant::now();
        while begun.elapsed() < SHARE && (begun.elapsed() < NEXT || self.board.quiet() < NEXT) {
            // SAFETY: This is the main thread. Winit lets its events wait while the game handles one, and it runs
            // them in another mode of the loop than this one. Questions come in every mode.
            let ran = unsafe { NSRunLoop::currentRunLoop().runMode_beforeDate(NSEventTrackingRunLoopMode, &NSDate::dateWithTimeIntervalSinceNow(NEXT.as_secs_f64())) };
            if !ran {
                break;
            }
        }
    }
    /// A program that only waits for reports, as the zoom does, asks nothing for a long time. AppKit doesn't say
    /// whether there is one. So the focus is still reported, and whoever hears that asks again.
    fn nudge(self: &Rc<Self>) {
        if !self.resting.get() {
            return;
        }
        let focus = self.board.focused();
        if *self.focus.borrow() != focus {
            self.focus.replace(focus);
            let (_, tree) = self.board.look();
            self.tell(&tree, tree.focused().map(|n| Change::Focus(n.key)).into_iter().collect());
        }
    }
    fn tell(self: &Rc<Self>, tree: &Tree, changes: Vec<Change>) {
        let gone: Vec<_> = self.elements.borrow_mut().extract_if(|key, _| tree.get(*key).is_none()).collect();
        // SAFETY: The names are constants of AppKit, here and below.
        unsafe {
            for (_, element) in gone {
                self.post(&element, NSAccessibilityUIElementDestroyedNotification);
            }
            let mut holders = vec![];
            // What a reader says about a new focus would cut off a message that came before it.
            let (messages, others): (Vec<_>, Vec<_>) = changes.into_iter().partition(|c| matches!(c, Change::Live(_)));
            for change in others.into_iter().chain(messages) {
                let post = |key, name| self.post(&self.element(key), name);
                match change {
                    Change::Focus(key) => post(key, NSAccessibilityFocusedUIElementChangedNotification),
                    Change::Caret(key) => post(key, NSAccessibilitySelectedTextChangedNotification),
                    Change::Text(key) => post(key, NSAccessibilityValueChangedNotification),
                    Change::Children(key) => {
                        let holder = tree.get(key).and_then(|n| if n.counts() { Some(n) } else { tree.holder(n, Node::counts) });
                        let others = holder.map_or_else(|| self.children(tree, ROOT), |n| self.elements([n.key].into_iter()));
                        self.announce(NSAccessibilityLayoutChangedNotification, &[(NSAccessibilityUIElementsKey, any(others))]);
                    }
                    Change::Live(key) => {
                        let Some(node) = tree.get(key) else { continue };
                        let priority = if node.live == Live::Assertive { NSAccessibilityPriorityLevel::NSAccessibilityPriorityHigh } else { NSAccessibilityPriorityLevel::NSAccessibilityPriorityMedium };
                        let said = [(NSAccessibilityAnnouncementKey, any(words(&tree.spoken(node)))), (NSAccessibilityPriorityKey, any(NSNumber::new_isize(priority.0)))];
                        self.announce(NSAccessibilityAnnouncementRequestedNotification, &said);
                    }
                    Change::Property(key, what) => {
                        let Some(node) = tree.get(key) else { continue };
                        match what {
                            What::Name if says(node) => post(key, NSAccessibilityValueChangedNotification),
                            What::Name => post(key, NSAccessibilityTitleChangedNotification),
                            What::Shown | What::Range | What::Checked => post(key, NSAccessibilityValueChangedNotification),
                            // Its other change says the same.
                            What::Selected if node.checked.is_some() => {}
                            What::Selected => {
                                if node.role == "tab" {
                                    post(key, NSAccessibilityValueChangedNotification);
                                }
                                // One goes and one comes, and that is one change of what holds them.
                                if let Some(holder) = tree.holder(node, chooses).filter(|h| !holders.contains(&h.key)) {
                                    holders.push(holder.key);
                                    post(holder.key, if holder.role == "tree" { NSAccessibilitySelectedRowsChangedNotification } else { NSAccessibilitySelectedChildrenChangedNotification });
                                }
                            }
                            What::Expanded if node.role == "treeitem" => post(key, if node.expanded == Some(true) { NSAccessibilityRowExpandedNotification } else { NSAccessibilityRowCollapsedNotification }),
                            // AppKit has no constant for it, but its own controls post it.
                            What::Expanded => post(key, &words("AXExpandedChanged")),
                            // There is no report of this. A reader asks when it comes by.
                            What::Enabled => {}
                        }
                    }
                }
            }
        }
    }
    fn post(&self, element: &Element, name: &NSString) {
        #[cfg(test)]
        self.posted.borrow_mut().push(format!("{name}:{}", element.ivars().key));
        // SAFETY: The element is an object of this thread that lives as long as the call. Nothing here is
        // borrowed: AppKit may ask it something right away.
        unsafe { NSAccessibilityPostNotification(element, name) }
    }
    /// Report something about the whole window.
    fn announce(&self, name: &NSString, about: &[(&NSString, Retained<AnyObject>)]) {
        #[cfg(test)]
        self.posted.borrow_mut().push(about.iter().fold(name.to_string(), |all, (_, value)| match kind::<NSArray>(value) {
            Some(list) => format!("{all}:{}", list.len()),
            None => format!("{all}:{}", unsafe { Retained::<NSString>::from(msg_send_id![value, description]) }),
        }));
        let Some(window) = self.screen() else { return };
        let (keys, values): (Vec<_>, Vec<_>) = about.iter().cloned().unzip();
        // SAFETY: As above, and the values are of the kinds that go to other programs.
        unsafe { NSAccessibilityPostNotificationWithUserInfo(&window, name, Some(&NSDictionary::from_vec(&keys, values))) }
    }
    /// The window goes away. Readers may still hold parts of it.
    fn leave(&self) {
        for (_, element) in self.elements.take() {
            // SAFETY: The name is a constant of AppKit.
            self.post(&element, unsafe { NSAccessibilityUIElementDestroyedNotification });
        }
    }
}
/// Whether one of the programs runs that AppKit can tell of.
fn reading() -> bool {
    // SAFETY: Documented calls that only read, on the main thread.
    unsafe {
        let workspace = NSWorkspace::sharedWorkspace();
        workspace.isVoiceOverEnabled() || workspace.isSwitchControlEnabled()
    }
}

/// The role and what narrows it down. These are the values of AppKit's constants. Some of the constants are newer
/// than the systems that the player runs on, and older systems know the values.
fn role(tree: &Tree, node: &Node) -> (&'static str, Option<&'static str>) {
    let multiline = node.text.as_ref().is_some_and(|t| t.multiline);
    match node.role.as_str() {
        "button" if node.checked.is_some() => ("AXCheckBox", Some("AXToggle")),
        "button" => ("AXButton", None),
        "switch" => ("AXCheckBox", Some("AXSwitch")),
        "checkbox" => ("AXCheckBox", None),
        "radio" => ("AXRadioButton", None),
        "radiogroup" => ("AXRadioGroup", None),
        "link" => ("AXLink", None),
        "textbox" | "searchbox" if multiline => ("AXTextArea", None),
        "textbox" => ("AXTextField", None),
        "searchbox" => ("AXTextField", Some("AXSearchField")),
        "combobox" if node.text.is_some() => ("AXComboBox", None),
        "combobox" => ("AXPopUpButton", None),
        "list" => ("AXList", Some("AXContentList")),
        "listbox" if tree.holder(node, |h| h.role == "combobox").is_some() => ("AXMenu", None),
        "listbox" => ("AXList", None),
        "slider" => ("AXSlider", None),
        "spinbutton" => ("AXIncrementor", None),
        "meter" => ("AXLevelIndicator", None),
        "progressbar" => ("AXProgressIndicator", None),
        "tablist" => ("AXTabGroup", None),
        "tab" => ("AXRadioButton", Some("AXTabButton")),
        "tree" => ("AXOutline", None),
        "treeitem" => ("AXRow", Some("AXOutlineRow")),
        "menu" => ("AXMenu", None),
        "menubar" => ("AXMenuBar", None),
        "menuitem" | "menuitemcheckbox" | "menuitemradio" | "option" => ("AXMenuItem", None),
        "toolbar" => ("AXToolbar", None),
        "tooltip" => ("AXHelpTag", None),
        "separator" => ("AXSplitter", None),
        "img" => ("AXImage", None),
        "heading" => ("AXHeading", None),
        "dialog" | "alertdialog" => ("AXGroup", Some("AXDialog")),
        _ if says(node) => ("AXStaticText", None),
        _ if node.press != Press::Nothing => ("AXButton", None),
        _ => ("AXGroup", None),
    }
}
/// Plain text, whose words are its value and not its name.
fn says(node: &Node) -> bool {
    match node.role.as_str() {
        "text" | "label" => true,
        "status" | "alert" => node.children.is_empty(),
        _ => false,
    }
}
fn chooses(node: &Node) -> bool {
    matches!(node.role.as_str(), "listbox" | "combobox" | "tablist" | "tree")
}
fn ticks(node: &Node) -> bool {
    node.checked.is_some() || node.role == "tab"
}
fn value(tree: &Tree, node: &Node) -> Option<Retained<AnyObject>> {
    let number = |v| Some(any(NSNumber::new_f64(v)));
    match node {
        n if says(n) => Some(any(words(&tree.spoken(n)))),
        // So a reader learns its level.
        n if n.role == "heading" => number(n.level.unwrap_or(2) as f64),
        Node { text: Some(text), .. } => Some(any(words(text.value()))),
        n if ticks(n) => number(f64::from(n.checked.or(n.selected) == Some(true))),
        Node { range: Some(range), .. } => number(range.value),
        n => n.shown.as_deref().map(|s| any(words(s))),
    }
}
/// Whether an element has an answer. AppKit takes what it lacks for a property that the element doesn't have, and
/// what it can't set for one that is only to be read.
fn has(tree: &Tree, node: &Node, question: &str) -> bool {
    let settable = node.range.as_ref().is_some_and(|r| r.settable);
    match question {
        "accessibilityParent" | "accessibilityWindow" | "accessibilityTopLevelUIElement" | "accessibilityChildren" | "accessibilityChildrenInNavigationOrder" => true,
        "accessibilityFrame" | "accessibilityRole" | "accessibilitySubrole" | "accessibilityRoleDescription" | "accessibilityIdentifier" => true,
        "isAccessibilityElement" | "isAccessibilityEnabled" | "isAccessibilityFocused" => true,
        "accessibilityLabel" => !says(node),
        "accessibilityHelp" => !node.description.is_empty(),
        "accessibilityValue" => says(node) || node.role == "heading" || node.text.is_some() || ticks(node) || node.range.is_some() || node.shown.is_some(),
        "accessibilityValueDescription" => node.range.is_some() && node.shown.is_some(),
        "accessibilityMinValue" | "accessibilityMaxValue" => node.range.is_some(),
        "accessibilityOrientation" => node.vertical.is_some(),
        "accessibilityTitleUIElement" => node.labelled_by.is_some(),
        "accessibilityIndex" => node.position.is_some(),
        "isAccessibilityModal" => node.modal,
        "isAccessibilitySelected" => node.selected.is_some() && node.checked.is_none(),
        "accessibilitySelectedChildren" => chooses(node),
        "accessibilityTabs" => node.role == "tablist",
        "accessibilityRows" | "accessibilitySelectedRows" => node.role == "tree",
        "accessibilityDisclosureLevel" => node.role == "treeitem",
        "isAccessibilityDisclosed" => node.role == "treeitem" && node.expanded.is_some(),
        "isAccessibilityExpanded" => node.expanded.is_some(),
        "accessibilityNumberOfCharacters" | "accessibilitySelectedText" | "accessibilitySelectedTextRange" | "accessibilitySelectedTextRanges" | "accessibilityVisibleCharacterRange" | "accessibilityInsertionPointLineNumber" => node.text.is_some(),
        "accessibilityStringForRange:" | "accessibilityAttributedStringForRange:" | "accessibilityRangeForLine:" | "accessibilityLineForIndex:" | "accessibilityRangeForIndex:" | "accessibilityStyleRangeForIndex:" => node.text.is_some(),
        "accessibilityRangeForPosition:" | "accessibilityFrameForRange:" => node.text.is_some(),
        // From here on only what a player could do as well.
        _ if node.disabled => false,
        "setAccessibilityFocused:" => node.focusable,
        "setAccessibilityValue:" => settable || node.text.is_some(),
        "setAccessibilitySelectedTextRange:" => node.text.is_some(),
        "setAccessibilitySelected:" => node.press == Press::Select && node.checked.is_none(),
        "setAccessibilityExpanded:" => node.expanded.is_some(),
        "setAccessibilityDisclosed:" => node.role == "treeitem" && node.expanded.is_some(),
        "accessibilityPerformPress" => node.press != Press::Nothing,
        "accessibilityPerformIncrement" | "accessibilityPerformDecrement" => settable,
        REVEAL => node.outside || tree.holder(node, |h| h.scroll.is_some()).is_some(),
        _ => false,
    }
}
/// Scroll an element into sight. NSAccessibility has no method for it, and readers ask for this name.
const REVEAL: &str = "AXScrollToVisible";

pub(super) struct Ivars {
    window: rc::Weak<Adapter>,
    key: u32,
}
declare_class!(
    /// One element. It holds no state of its own, so an old one tells what is true now.
    pub(super) struct Element;

    // SAFETY: The superclass asks nothing of those below it, and this has no `Drop`.
    unsafe impl ClassType for Element {
        type Super = NSAccessibilityElement;
        type Mutability = mutability::InteriorMutable;
        const NAME: &'static str = "PsychoEngineInterfaceElement";
    }
    impl DeclaredClass for Element {
        type Ivars = Ivars;
    }

    // SAFETY: The signatures are those of NSAccessibility.
    unsafe impl Element {
        #[method(isAccessibilitySelectorAllowed:)]
        fn allows(&self, question: Sel) -> bool {
            self.ask(false, |_, t, n| has(t, n, question.name()))
        }
        #[method(accessibilityNotifiesWhenDestroyed)]
        fn notifies(&self) -> bool {
            true
        }
        #[method(isAccessibilityElement)]
        fn is_element(&self) -> bool {
            self.ask(false, |_, _, n| n.counts())
        }

        #[method_id(accessibilityParent)]
        fn parent(&self) -> Option<Retained<AnyObject>> {
            self.ask(None, |w, t, n| match t.holder(n, Node::counts) {
                Some(holder) => Some(any(w.element(holder.key))),
                // The view itself is no element.
                None => w.screen().map(any),
            })
        }
        #[method_id(accessibilityWindow)]
        fn window(&self) -> Option<Retained<AnyObject>> {
            self.ask(None, |w, _, _| w.screen().map(any))
        }
        #[method_id(accessibilityTopLevelUIElement)]
        fn top(&self) -> Option<Retained<AnyObject>> {
            self.ask(None, |w, _, _| w.screen().map(any))
        }
        #[method_id(accessibilityChildren)]
        fn children(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.ask(None, |w, t, n| Some(w.children(t, n.key)))
        }
        #[method_id(accessibilityChildrenInNavigationOrder)]
        fn children_in_order(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.ask(None, |w, t, n| Some(w.children(t, n.key)))
        }
        #[method(accessibilityFrame)]
        fn frame(&self) -> NSRect {
            self.ask(NSRect::ZERO, |w, t, n| w.outside(t, n.bounds))
        }

        #[method_id(accessibilityRole)]
        fn role(&self) -> Option<Retained<NSString>> {
            // A reader may still hold one that has gone.
            self.ask(Some(words("AXUnknown")), |_, t, n| Some(words(role(t, n).0)))
        }
        #[method_id(accessibilitySubrole)]
        fn subrole(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, t, n| role(t, n).1.map(words))
        }
        #[method_id(accessibilityRoleDescription)]
        fn role_description(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, t, n| {
                let (role, subrole) = match role(t, n) {
                    // AppKit has the word only for a window.
                    (_, dialog @ Some("AXDialog")) => ("AXWindow", dialog),
                    both => both,
                };
                // SAFETY: It gives a string in the player's language that is released later, or nothing.
                unsafe { Retained::retain_autoreleased(NSAccessibilityRoleDescription(&words(role), subrole.map(words).as_deref())) }
            })
        }
        #[method_id(accessibilityIdentifier)]
        fn identifier(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, _, n| Some(words(&n.id)))
        }
        #[method_id(accessibilityLabel)]
        fn label(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, t, n| Some(t.spoken(n)).filter(|s| !s.is_empty() && !says(n)).map(|s| words(&s)))
        }
        #[method_id(accessibilityHelp)]
        fn help(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, _, n| Some(&n.description).filter(|s| !s.is_empty()).map(|s| words(s)))
        }
        #[method_id(accessibilityTitleUIElement)]
        fn title(&self) -> Option<Retained<AnyObject>> {
            self.ask(None, |w, t, n| n.labelled_by.map(|i| any(w.element(t.nodes[i].key))))
        }

        #[method_id(accessibilityValue)]
        fn value(&self) -> Option<Retained<AnyObject>> {
            self.ask(None, |_, t, n| value(t, n))
        }
        #[method(setAccessibilityValue:)]
        fn set_value(&self, value: Option<&AnyObject>) {
            let Some(window) = self.ivars().window.upgrade() else { return };
            // What doesn't fit is refused, and AppKit has no way to say so.
            let _ = match (value.and_then(kind::<NSString>), value.and_then(kind::<NSNumber>)) {
                (Some(text), _) => window.board.set_text(self.ivars().key, &text.to_string()),
                (_, Some(number)) => window.board.set_number(self.ivars().key, number.as_f64()),
                _ => Ok(()),
            };
        }
        #[method_id(accessibilityValueDescription)]
        fn value_description(&self) -> Option<Retained<NSString>> {
            self.ask(None, |_, _, n| n.shown.as_deref().map(words))
        }
        #[method_id(accessibilityMinValue)]
        fn min(&self) -> Option<Retained<NSNumber>> {
            self.ask(None, |_, _, n| n.range.as_ref().map(|r| NSNumber::new_f64(r.min)))
        }
        #[method_id(accessibilityMaxValue)]
        fn max(&self) -> Option<Retained<NSNumber>> {
            self.ask(None, |_, _, n| n.range.as_ref().map(|r| NSNumber::new_f64(r.max)))
        }
        #[method(accessibilityOrientation)]
        fn orientation(&self) -> isize {
            self.ask(NSAccessibilityOrientation::Unknown, |_, _, n| match n.vertical {
                Some(true) => NSAccessibilityOrientation::Vertical,
                Some(false) => NSAccessibilityOrientation::Horizontal,
                None => NSAccessibilityOrientation::Unknown,
            }).0
        }
        /// Counts from zero.
        #[method(accessibilityIndex)]
        fn index(&self) -> isize {
            self.ask(0, |_, _, n| n.position.map_or(0, |p| p as isize - 1))
        }

        #[method(isAccessibilityEnabled)]
        fn enabled(&self) -> bool {
            self.ask(false, |_, _, n| !n.disabled)
        }
        #[method(isAccessibilityModal)]
        fn modal(&self) -> bool {
            self.ask(false, |_, _, n| n.modal)
        }
        #[method(isAccessibilityFocused)]
        fn has_focus(&self) -> bool {
            self.ask(false, |_, t, n| t.focused().is_some_and(|f| f.key == n.key))
        }
        #[method(setAccessibilityFocused:)]
        fn set_focused(&self, focused: bool) {
            // The keyboard is always somewhere, so it can't be taken away.
            if focused {
                self.act(|board, key| board.focus(key).is_ok());
            }
        }
        #[method(isAccessibilitySelected)]
        fn selected(&self) -> bool {
            self.is_chosen()
        }
        #[method(setAccessibilitySelected:)]
        fn set_selected(&self, selected: bool) {
            if selected && !self.is_chosen() {
                self.act(|board, key| board.press(key).is_ok());
            }
        }
        #[method(isAccessibilityExpanded)]
        fn expanded(&self) -> bool {
            self.is_open()
        }
        #[method(setAccessibilityExpanded:)]
        fn set_expanded(&self, open: bool) {
            self.act(|board, key| board.expand(key, open).is_ok());
        }

        #[method_id(accessibilitySelectedChildren)]
        fn selected_children(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.below(|n| n.selected == Some(true))
        }
        #[method_id(accessibilityTabs)]
        fn tabs(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.below(|n| n.role == "tab")
        }
        #[method_id(accessibilityRows)]
        fn rows(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.below(|n| n.role == "treeitem")
        }
        #[method_id(accessibilitySelectedRows)]
        fn selected_rows(&self) -> Option<Retained<NSArray<AnyObject>>> {
            self.below(|n| n.selected == Some(true))
        }
        #[method(accessibilityDisclosureLevel)]
        fn level(&self) -> isize {
            self.ask(0, |_, _, n| n.level.map_or(0, |l| l as isize - 1))
        }
        #[method(isAccessibilityDisclosed)]
        fn disclosed(&self) -> bool {
            self.is_open()
        }
        #[method(setAccessibilityDisclosed:)]
        fn set_disclosed(&self, open: bool) {
            self.act(|board, key| board.expand(key, open).is_ok());
        }

        #[method(accessibilityPerformPress)]
        fn press(&self) -> bool {
            self.act(|board, key| board.press(key).is_ok())
        }
        #[method(accessibilityPerformIncrement)]
        fn increment(&self) -> bool {
            self.step(1.)
        }
        #[method(accessibilityPerformDecrement)]
        fn decrement(&self) -> bool {
            self.step(-1.)
        }
        #[method_id(accessibilityActionNames)]
        fn actions(&self) -> Retained<NSArray<NSString>> {
            // AppKit adds those that have a method.
            NSArray::from_vec(self.ask(vec![], |_, t, n| if has(t, n, REVEAL) { vec![words(REVEAL)] } else { vec![] }))
        }
        #[method(accessibilityPerformAction:)]
        fn perform(&self, action: &NSString) {
            if action.to_string() == REVEAL {
                self.act(|board, key| board.reveal(key).is_ok());
            }
        }

        #[method(accessibilityNumberOfCharacters)]
        fn length(&self) -> isize {
            self.text(0, |_, _, t| t.to_utf16(t.len()) as isize)
        }
        #[method_id(accessibilitySelectedText)]
        fn chosen_text(&self) -> Option<Retained<NSString>> {
            self.text(None, |_, _, t| Some(words(t.slice(t.selection.0.min(t.selection.1), t.selection.0.max(t.selection.1)))))
        }
        #[method(accessibilitySelectedTextRange)]
        fn chosen_range(&self) -> NSRange {
            self.selection()
        }
        #[method(setAccessibilitySelectedTextRange:)]
        fn choose_range(&self, chosen: NSRange) {
            let span = self.text(None, |_, _, t| span(t, chosen));
            if let Some((from, to)) = span {
                self.act(|board, key| board.select(key, from, to).is_ok());
            }
        }
        #[method_id(accessibilitySelectedTextRanges)]
        fn chosen_ranges(&self) -> Option<Retained<NSArray<AnyObject>>> {
            let chosen = self.selection();
            // SAFETY: It makes an object that holds the range.
            (chosen.location != NOWHERE.location).then(|| NSArray::from_vec(vec![any(unsafe { objc2_foundation::NSValue::valueWithRange(chosen) })]))
        }
        #[method(accessibilityVisibleCharacterRange)]
        fn range_in_sight(&self) -> NSRange {
            self.text(NOWHERE, |_, _, t| range(t, t.in_sight()))
        }
        #[method(accessibilityInsertionPointLineNumber)]
        fn caret_line(&self) -> isize {
            self.text(0, |_, _, t| t.line_at(t.selection.1) as isize)
        }
        #[method_id(accessibilityStringForRange:)]
        fn string(&self, wanted: NSRange) -> Option<Retained<NSString>> {
            self.piece(wanted)
        }
        #[method_id(accessibilityAttributedStringForRange:)]
        fn attributed_string(&self, wanted: NSRange) -> Option<Retained<NSAttributedString>> {
            self.piece(wanted).map(|s| NSAttributedString::from_nsstring(&s))
        }
        #[method(accessibilityLineForIndex:)]
        fn line_of(&self, index: isize) -> isize {
            self.text(0, |_, _, t| t.line_at(t.from_utf16(index.max(0) as usize)) as isize)
        }
        #[method(accessibilityRangeForLine:)]
        fn range_of_line(&self, line: isize) -> NSRange {
            self.text(NOWHERE, |_, _, t| usize::try_from(line).ok().and_then(|n| t.line(n)).map_or(NOWHERE, |l| range(t, l)))
        }
        /// The whole character, of which the index may be only a part.
        #[method(accessibilityRangeForIndex:)]
        fn range_of_index(&self, index: isize) -> NSRange {
            self.text(NOWHERE, |_, _, t| {
                let at = t.from_utf16(index.max(0) as usize);
                range(t, (at, (at + 1).min(t.len())))
            })
        }
        #[method(accessibilityStyleRangeForIndex:)]
        fn range_of_style(&self, _: isize) -> NSRange {
            self.text(NOWHERE, |_, _, t| range(t, (0, t.len())))
        }
        #[method(accessibilityRangeForPosition:)]
        fn range_at(&self, point: NSPoint) -> NSRange {
            self.text(NOWHERE, |w, tree, t| {
                let Some([x, y]) = w.inside(tree, point) else { return NOWHERE };
                let at = t.at_point(x, y);
                range(t, (at, at))
            })
        }
        #[method(accessibilityFrameForRange:)]
        fn frame_of(&self, wanted: NSRange) -> NSRect {
            let bounds = self.ask([0.; 4], |_, _, n| n.bounds);
            self.text(NSRect::ZERO, |w, tree, t| {
                let Some((from, to)) = span(t, wanted) else { return NSRect::ZERO };
                let boxes = if from == to { t.caret(from).into_iter().collect() } else { t.boxes(from, to) };
                let all = boxes.into_iter().map(|b| cut(bounds, b)).reduce(|a, b| {
                    let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
                    [left, top, (a[0] + a[2]).max(b[0] + b[2]) - left, (a[1] + a[3]).max(b[1] + b[3]) - top]
                });
                all.map_or(NSRect::ZERO, |b| w.outside(tree, b))
            })
        }
    }
);
const NOWHERE: NSRange = NSRange { location: NSNotFound as usize, length: 0 };
/// AppKit counts text in units of UTF-16.
fn range(text: &Text, (from, to): (usize, usize)) -> NSRange {
    let start = text.to_utf16(from);
    NSRange::new(start, text.to_utf16(to) - start)
}
/// The characters that a range touches. Nothing for one that goes past the end.
fn span(text: &Text, range: NSRange) -> Option<(usize, usize)> {
    let end = range.location.checked_add(range.length).filter(|&end| end <= text.to_utf16(text.len()))?;
    let from = text.from_utf16(range.location);
    if range.length == 0 {
        return Some((from, from));
    }
    Some((from, text.from_utf16(end - 1) + 1))
}
impl Element {
    fn new(window: &Rc<Adapter>, key: u32) -> Retained<Self> {
        let this: Allocated<Self> = Self::alloc();
        let this = this.set_ivars(Ivars { window: Rc::downgrade(window), key });
        // SAFETY: The superclass has this initializer.
        unsafe { msg_send_id![super(this), init] }
    }
    /// Look at the element, or give `none` if it has gone.
    fn ask<T>(&self, none: T, read: impl FnOnce(&Rc<Adapter>, &Tree, &Node) -> T) -> T {
        let Some(window) = self.ivars().window.upgrade() else { return none };
        let tree = window.tree();
        match tree.get(self.ivars().key) {
            Some(node) => read(&window, &tree, node),
            None => none,
        }
    }
    fn text<T>(&self, none: T, read: impl FnOnce(&Rc<Adapter>, &Tree, &Text) -> T) -> T {
        let Some(window) = self.ivars().window.upgrade() else { return none };
        let tree = window.tree();
        match tree.get(self.ivars().key).and_then(|n| n.text.as_ref()) {
            Some(text) => read(&window, &tree, text),
            None => none,
        }
    }
    fn is_chosen(&self) -> bool {
        self.ask(false, |_, _, n| n.selected == Some(true))
    }
    fn is_open(&self) -> bool {
        self.ask(false, |_, _, n| n.expanded == Some(true))
    }
    fn selection(&self) -> NSRange {
        self.text(NOWHERE, |_, _, t| range(t, (t.selection.0.min(t.selection.1), t.selection.0.max(t.selection.1))))
    }
    fn piece(&self, wanted: NSRange) -> Option<Retained<NSString>> {
        self.text(None, |_, _, t| span(t, wanted).map(|(from, to)| words(t.slice(from, to))))
    }
    fn act(&self, act: impl FnOnce(&Board, u32) -> bool) -> bool {
        self.ivars().window.upgrade().is_some_and(|w| act(&w.board, self.ivars().key))
    }
    /// One step up or down, as with an arrow key. Past the end it stays there.
    fn step(&self, by: f64) -> bool {
        let to = self.ask(None, |_, _, n| n.range.as_ref().filter(|r| r.settable).map(|r| (r.value + by * r.step).clamp(r.min, r.max.max(r.min))));
        to.is_some_and(|to| self.act(|board, key| board.set_number(key, to).is_ok()))
    }
    /// The elements anywhere below this one that `wanted` accepts.
    fn below(&self, wanted: impl Fn(&Node) -> bool) -> Option<Retained<NSArray<AnyObject>>> {
        self.ask(None, |w, t, n| {
            let mut out = vec![];
            let mut open: Vec<usize> = n.children.iter().rev().copied().collect();
            while let Some(node) = open.pop().map(|i| &t.nodes[i]) {
                if wanted(node) {
                    out.push(node.key);
                }
                open.extend(node.children.iter().rev());
            }
            Some(w.elements(out.into_iter()))
        })
    }
}
