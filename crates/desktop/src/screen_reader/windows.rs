//! The interface for UI Automation, through which Narrator, NVDA, JAWS, the magnifier and voice control
//! read other programs on Windows.
//!
//! A reader asks for the window's provider with `WM_GETOBJECT`. That one message comes on the game's thread
//! and only returns an object. Every later call comes on a thread of UI Automation and answers from the
//! [`Tree`]. A thread of our own compares the trees and reports what changed. It ends when nobody has asked
//! for a while. Nothing here runs, and no thread exists, before the first message.
// The names are those of UI Automation.
#![allow(non_upper_case_globals)]
use super::{Board, Change, Live, Node, Press, ROOT, Refused, Text, Tree, Unit, What, lock};
use std::{
    ffi::c_void,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement},
            Variant::{VARENUM, VARIANT, VT_I4, VT_R8, VT_UNKNOWN},
        },
        UI::Accessibility::*,
    },
    core::{BOOL, BSTR, Error, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement},
};

/// Between two looks at what changed. An animation moves every frame, and a reader speaks far slower.
const PACE: Duration = Duration::from_millis(30);
/// After this long without a question the game goes back to telling only what it needs itself.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Adapter {
    window: isize,
    board: Arc<Board>,
    reporting: AtomicBool,
    closed: AtomicBool,
    /// Buttons that readers pressed, to report from our own thread.
    pressed: Mutex<Vec<u32>>,
    /// Elements whose focus was reported. Windows passes that on only for the window in front, which a
    /// test must not be.
    #[cfg(test)]
    pub(super) focused: Mutex<Vec<u32>>,
}
static WINDOW: Mutex<Option<Arc<Adapter>>> = Mutex::new(None);

pub(super) fn open(window: &winit::window::Window, board: &Arc<Board>) {
    *lock(&WINDOW) = crate::system::handle(window).map(|handle| Adapter::new(handle as isize, board));
}
/// Answer `WM_GETOBJECT`, if it asks for what this gives.
pub fn answer(window: isize, wide: usize, long: isize) -> Option<isize> {
    let adapter = lock(&WINDOW).clone().filter(|a| a.window == window)?;
    adapter.answer(wide, long)
}
/// The window goes away. Readers may still hold parts of it.
pub fn close(window: isize) {
    let adapter = lock(&WINDOW).take_if(|a| a.window == window);
    if let Some(adapter) = adapter {
        adapter.close();
    }
}

impl Adapter {
    pub(super) fn new(window: isize, board: &Arc<Board>) -> Arc<Self> {
        Arc::new(Self { window, board: board.clone(), reporting: AtomicBool::new(false), closed: AtomicBool::new(false), pressed: Mutex::default(), #[cfg(test)] focused: Mutex::default() })
    }
    pub(super) fn answer(self: &Arc<Self>, wide: usize, long: isize) -> Option<isize> {
        // The upper half can hold anything.
        if long as i32 != UiaRootObjectId || self.closed.load(Ordering::SeqCst) {
            return None;
        }
        // SAFETY: The arguments are the ones Windows gave with the message, for a window of this thread.
        Some(unsafe { UiaReturnRawElementProvider(self.handle(), WPARAM(wide), LPARAM(long), &self.element(ROOT)) }.0)
    }
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // SAFETY: Zeros and no provider say that the window has none any more.
        unsafe { UiaReturnRawElementProvider(self.handle(), WPARAM(0), LPARAM(0), None::<&IRawElementProviderSimple>) };
    }
    fn handle(&self) -> HWND {
        HWND(self.window as *mut c_void)
    }
    fn tree(self: &Arc<Self>) -> Result<Arc<Tree>> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(gone());
        }
        let tree = self.board.tree();
        if !self.reporting.swap(true, Ordering::SeqCst) {
            let adapter = self.clone();
            if std::thread::Builder::new().name("screen reader".into()).spawn(move || adapter.report()).is_err() {
                self.reporting.store(false, Ordering::SeqCst);
            }
        }
        Ok(tree)
    }
    fn element(self: &Arc<Self>, key: u32) -> IRawElementProviderSimple {
        Element { window: self.clone(), key }.into()
    }
    /// Tell readers what changes, until nobody has asked for a while.
    fn report(self: Arc<Self>) {
        let (mut serial, mut last) = self.board.look();
        while !self.closed.load(Ordering::SeqCst) {
            // SAFETY: It takes nothing and only reads a flag of UI Automation.
            let heard = unsafe { UiaClientsAreListening() }.as_bool();
            if !heard && self.board.quiet() > PATIENCE {
                self.board.rest();
                break;
            }
            let news = self.board.wait(serial, Duration::from_secs(1));
            if !(news || !lock(&self.pressed).is_empty()) || !self.answers() {
                continue;
            }
            for key in std::mem::take(&mut *lock(&self.pressed)) {
                // SAFETY: The provider lives as long as the call. A reader that has gone away is no failure.
                let _ = unsafe { UiaRaiseAutomationEvent(&self.element(key), UIA_Invoke_InvokedEventId) };
            }
            if !news {
                continue;
            }
            let (now, tree) = self.board.look();
            if heard {
                for change in tree.since(&last) {
                    let _ = self.raise(&tree, change);
                }
            }
            (serial, last) = (now, tree);
            std::thread::sleep(PACE);
        }
        self.reporting.store(false, Ordering::SeqCst);
    }
    /// Whether the game's thread gets to its messages. While it loads something it does not, and Windows would
    /// ask it about every report and leave readers without answers until then. So a report waits here.
    fn answers(&self) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SMTO_NORMAL, SendMessageTimeoutW, WM_NULL};
        // SAFETY: The message says nothing and does nothing. A window that has gone gives zero.
        unsafe { SendMessageTimeoutW(self.window as _, WM_NULL, 0, 0, SMTO_NORMAL, 1000, std::ptr::null_mut()) != 0 }
    }
    fn raise(self: &Arc<Self>, tree: &Tree, change: Change) -> Result<()> {
        let event = |key, id| {
            // SAFETY: The provider lives as long as the call.
            unsafe { UiaRaiseAutomationEvent(&self.element(key), id) }
        };
        let property = |key, id| -> Result<()> {
            let node = tree.get(key).ok_or_else(gone)?;
            // SAFETY: As above, and both values are copied.
            unsafe { UiaRaiseAutomationPropertyChangedEvent(&self.element(key), id, &VARIANT::default(), &value(tree, node, id)) }
        };
        match change {
            Change::Focus(key) => {
                event(key, UIA_AutomationFocusChangedEventId)?;
                #[cfg(test)]
                lock(&self.focused).push(key);
                Ok(())
            }
            Change::Live(key) => event(key, UIA_LiveRegionChangedEventId),
            Change::Caret(key) => event(key, UIA_Text_TextSelectionChangedEventId),
            Change::Text(key) => {
                event(key, UIA_Text_TextChangedEventId)?;
                property(key, UIA_ValueValuePropertyId)
            }
            Change::Children(key) => {
                let mut id = [UiaAppendRuntimeId as i32, key as i32];
                // SAFETY: As above. The ID is copied.
                unsafe { UiaRaiseStructureChangedEvent(&self.element(key), StructureChangeType_ChildrenInvalidated, id.as_mut_ptr(), id.len() as i32) }
            }
            Change::Property(key, what) => {
                if what == What::Selected && tree.get(key).is_some_and(|n| n.selected == Some(true)) {
                    event(key, UIA_SelectionItem_ElementSelectedEventId)?;
                }
                property(
                    key,
                    match what {
                        What::Name => UIA_NamePropertyId,
                        What::Shown => UIA_ValueValuePropertyId,
                        What::Range => UIA_RangeValueValuePropertyId,
                        What::Checked => UIA_ToggleToggleStatePropertyId,
                        What::Selected => UIA_SelectionItemIsSelectedPropertyId,
                        What::Expanded => UIA_ExpandCollapseExpandCollapseStatePropertyId,
                        What::Enabled => UIA_IsEnabledPropertyId,
                    },
                )
            }
        }
    }
    /// Where the inside of the window begins on the screen.
    fn origin(&self) -> [f64; 2] {
        let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        // SAFETY: It writes to a point of ours, and works for windows of any thread without asking them.
        unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(self.window as _, &mut point) };
        [point.x as f64, point.y as f64]
    }
}

fn gone() -> Error {
    Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32))
}
fn unfit() -> Error {
    Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32))
}
/// How a provider says that there is nothing, which is no error.
fn nothing<T>() -> Result<T> {
    Err(Error::empty())
}
fn said(result: std::result::Result<(), Refused>) -> Result<()> {
    result.map_err(|refused| match refused {
        Refused::Gone => gone(),
        Refused::Disabled => Error::from_hresult(HRESULT(UIA_E_ELEMENTNOTENABLED as i32)),
        Refused::Unfit => unfit(),
    })
}
/// The caller owns the array.
fn array<T>(kind: VARENUM, items: &[T], pointer: impl Fn(&T) -> *const c_void) -> Result<*mut SAFEARRAY> {
    // SAFETY: Each index is inside the array, and each pointer is to a value of the array's kind, which is
    // copied or, for an object, counted.
    unsafe {
        let array = SafeArrayCreateVector(kind, 0, items.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY));
        }
        for (i, item) in items.iter().enumerate() {
            if let Err(error) = SafeArrayPutElement(array, &(i as i32), pointer(item)) {
                let _ = SafeArrayDestroy(array);
                return Err(error);
            }
        }
        Ok(array)
    }
}
fn numbers(items: &[f64]) -> Result<*mut SAFEARRAY> {
    array(VT_R8, items, |v| std::ptr::from_ref(v).cast())
}
fn objects<T: Interface>(items: &[T]) -> Result<*mut SAFEARRAY> {
    array(VT_UNKNOWN, items, |v| v.as_raw())
}

fn control(node: &Node) -> UIA_CONTROLTYPE_ID {
    match node.role.as_str() {
        "button" | "switch" => UIA_ButtonControlTypeId,
        "checkbox" => UIA_CheckBoxControlTypeId,
        "radio" => UIA_RadioButtonControlTypeId,
        "link" => UIA_HyperlinkControlTypeId,
        "textbox" | "searchbox" => UIA_EditControlTypeId,
        "combobox" => UIA_ComboBoxControlTypeId,
        "list" | "listbox" => UIA_ListControlTypeId,
        "listitem" | "option" => UIA_ListItemControlTypeId,
        "slider" => UIA_SliderControlTypeId,
        "spinbutton" => UIA_SpinnerControlTypeId,
        "meter" | "progressbar" => UIA_ProgressBarControlTypeId,
        "tablist" => UIA_TabControlTypeId,
        "tab" => UIA_TabItemControlTypeId,
        "tree" => UIA_TreeControlTypeId,
        "treeitem" => UIA_TreeItemControlTypeId,
        "menu" => UIA_MenuControlTypeId,
        "menubar" => UIA_MenuBarControlTypeId,
        "menuitem" | "menuitemcheckbox" | "menuitemradio" => UIA_MenuItemControlTypeId,
        "toolbar" => UIA_ToolBarControlTypeId,
        "tooltip" => UIA_ToolTipControlTypeId,
        "separator" => UIA_SeparatorControlTypeId,
        "img" => UIA_ImageControlTypeId,
        "text" | "label" | "heading" => UIA_TextControlTypeId,
        "dialog" | "alertdialog" | "region" | "tabpanel" => UIA_PaneControlTypeId,
        "status" | "alert" if node.children.is_empty() => UIA_TextControlTypeId,
        _ if node.press != Press::Nothing => UIA_ButtonControlTypeId,
        _ => UIA_GroupControlTypeId,
    }
}
fn toggle(node: &Node) -> ToggleState {
    if node.checked == Some(true) { ToggleState_On } else { ToggleState_Off }
}
fn expansion(node: &Node) -> ExpandCollapseState {
    match node.expanded {
        None => ExpandCollapseState_LeafNode,
        Some(true) => ExpandCollapseState_Expanded,
        Some(false) => ExpandCollapseState_Collapsed,
    }
}
fn has(node: &Node, pattern: UIA_PATTERN_ID) -> bool {
    match pattern {
        UIA_InvokePatternId => node.press == Press::Invoke,
        UIA_TogglePatternId => node.press == Press::Toggle,
        UIA_SelectionItemPatternId => node.selected.is_some(),
        UIA_SelectionPatternId => matches!(node.role.as_str(), "listbox" | "tablist" | "radiogroup" | "tree"),
        UIA_ExpandCollapsePatternId => node.expanded.is_some(),
        UIA_RangeValuePatternId => node.range.is_some(),
        UIA_ValuePatternId => node.text.is_some() || node.shown.is_some(),
        UIA_TextPatternId | UIA_TextPattern2Id => node.text.is_some(),
        UIA_ScrollPatternId => node.scroll.is_some(),
        UIA_ScrollItemPatternId => node.outside,
        _ => false,
    }
}
/// A property, or an empty value for one that UI Automation should work out itself.
fn value(tree: &Tree, node: &Node, property: UIA_PROPERTY_ID) -> VARIANT {
    let count = |v: Option<i32>| v.map_or_else(VARIANT::default, VARIANT::from);
    let words = |s: &str| if s.is_empty() { VARIANT::default() } else { VARIANT::from(BSTR::from(s)) };
    // A box or picture without a name says nothing. What is in it still counts.
    let plain = matches!(node.role.as_str(), "group" | "region" | "text" | "label" | "img");
    let counts = !plain || node.press != Press::Nothing || node.live != Live::Off || !node.name.is_empty();
    match property {
        UIA_NamePropertyId => words(&tree.spoken(node)),
        UIA_ControlTypePropertyId => control(node).0.into(),
        UIA_AutomationIdPropertyId => words(&node.id),
        UIA_AriaRolePropertyId => words(&node.role),
        UIA_FrameworkIdPropertyId => words("PsychoEngine"),
        UIA_HelpTextPropertyId | UIA_FullDescriptionPropertyId => words(&node.description),
        UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => counts.into(),
        UIA_IsEnabledPropertyId => (!node.disabled).into(),
        UIA_IsKeyboardFocusablePropertyId => (node.focusable && !node.disabled).into(),
        UIA_HasKeyboardFocusPropertyId => tree.focused().is_some_and(|f| f.key == node.key).into(),
        UIA_IsOffscreenPropertyId => node.outside.into(),
        UIA_IsDialogPropertyId => node.modal.into(),
        UIA_HeadingLevelPropertyId if node.role == "heading" => (HeadingLevel1.0 + node.level.unwrap_or(2).clamp(1, 9) - 1).into(),
        UIA_LevelPropertyId => count(node.level),
        UIA_PositionInSetPropertyId => count(node.position),
        UIA_SizeOfSetPropertyId => count(node.size_of_set),
        UIA_OrientationPropertyId => count(node.vertical.map(|v| if v { OrientationType_Vertical.0 } else { OrientationType_Horizontal.0 })),
        UIA_LiveSettingPropertyId => match node.live {
            Live::Off => VARIANT::default(),
            Live::Polite => LiveSetting(1).0.into(),
            Live::Assertive => LiveSetting(2).0.into(),
        },
        UIA_ToggleToggleStatePropertyId if node.press == Press::Toggle => toggle(node).0.into(),
        UIA_ExpandCollapseExpandCollapseStatePropertyId if node.expanded.is_some() => expansion(node).0.into(),
        UIA_SelectionItemIsSelectedPropertyId => node.selected.map_or_else(VARIANT::default, VARIANT::from),
        UIA_RangeValueValuePropertyId => node.range.as_ref().map_or_else(VARIANT::default, |r| r.value.into()),
        UIA_ValueValuePropertyId => VARIANT::from(BSTR::from(contents(node))),
        _ => VARIANT::default(),
    }
}
fn contents(node: &Node) -> &str {
    node.text.as_ref().map(|t| t.value()).or(node.shown.as_deref()).unwrap_or_default()
}

/// One element, or the window. It holds no state of its own, so an old one tells what is true now.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IInvokeProvider,
    IToggleProvider,
    IValueProvider,
    IRangeValueProvider,
    ISelectionItemProvider,
    ISelectionProvider,
    IExpandCollapseProvider,
    IScrollProvider,
    IScrollItemProvider,
    ITextProvider2
)]
struct Element {
    window: Arc<Adapter>,
    key: u32,
}
impl Element {
    fn with<T>(&self, read: impl FnOnce(&Tree, &Node) -> Result<T>) -> Result<T> {
        let tree = self.window.tree()?;
        read(&tree, tree.get(self.key).ok_or_else(gone)?)
    }
    fn range(&self) -> Result<super::Range> {
        self.with(|_, n| n.range.clone().ok_or_else(unfit))
    }
    fn scroll(&self) -> Result<([f64; 4], super::Scroll)> {
        self.with(|_, n| Ok((n.bounds, n.scroll.ok_or_else(unfit)?)))
    }
    fn text(&self) -> Result<Arc<Text>> {
        self.with(|_, n| n.text.clone().ok_or_else(unfit))
    }
    fn span(&self, from: usize, to: usize) -> ITextRangeProvider {
        Span { window: self.window.clone(), key: self.key, range: Mutex::new((from, to)) }.into()
    }
    fn fragment(&self, key: u32) -> IRawElementProviderFragment {
        Element { window: self.window.clone(), key }.into()
    }
}
impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        // Without a word about threads, calls may come on any.
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        if self.key == ROOT || !self.with(|_, n| Ok(has(n, pattern)))? {
            return nothing();
        }
        Ok(Element { window: self.window.clone(), key: self.key }.into())
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        // Windows knows the title and state of the window itself.
        if self.key == ROOT {
            return Ok(VARIANT::default());
        }
        if property == UIA_LabeledByPropertyId {
            let by = self.with(|t, n| Ok(n.labelled_by.map(|i| t.nodes[i].key)))?;
            return Ok(by.map_or_else(VARIANT::default, |key| self.window.element(key).cast::<IUnknown>().map_or_else(|_| VARIANT::default(), VARIANT::from)));
        }
        self.with(|t, n| Ok(value(t, n, property)))
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.key != ROOT {
            return nothing();
        }
        // SAFETY: It takes a window, and reports one that has gone as an error.
        unsafe { UiaHostProviderFromHwnd(self.window.handle()) }
    }
}
impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let tree = self.window.tree()?;
        let find = |list: &[usize], at: Option<usize>| at.and_then(|i| list.get(i)).map(|&i| tree.nodes[i].key);
        let own = tree.children(self.key);
        let to = match direction {
            NavigateDirection_FirstChild => find(own, Some(0)),
            NavigateDirection_LastChild => find(own, own.len().checked_sub(1)),
            _ if self.key == ROOT => None,
            _ => {
                let parent = tree.parent(tree.get(self.key).ok_or_else(gone)?);
                let beside = tree.children(parent);
                let at = beside.iter().position(|&i| tree.nodes[i].key == self.key);
                match direction {
                    NavigateDirection_Parent => Some(parent),
                    NavigateDirection_NextSibling => find(beside, at.map(|i| i + 1)),
                    NavigateDirection_PreviousSibling => find(beside, at.and_then(|i| i.checked_sub(1))),
                    _ => None,
                }
            }
        };
        to.map_or_else(nothing, |key| Ok(self.fragment(key)))
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.key == ROOT {
            return nothing();
        }
        array(VT_I4, &[UiaAppendRuntimeId as i32, self.key as i32], |v| std::ptr::from_ref(v).cast())
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        if self.key == ROOT {
            return Ok(UiaRect::default());
        }
        let [x, y] = self.window.origin();
        self.with(|_, n| Ok(UiaRect { left: x + n.bounds[0], top: y + n.bounds[1], width: n.bounds[2], height: n.bounds[3] }))
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        nothing()
    }
    fn SetFocus(&self) -> Result<()> {
        if self.key == ROOT { Ok(()) } else { said(self.window.board.focus(self.key)) }
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        Ok(Element { window: self.window.clone(), key: ROOT }.into())
    }
}
impl IRawElementProviderFragmentRoot_Impl for Element_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let [left, top] = self.window.origin();
        let tree = self.window.tree()?;
        Ok(self.fragment(tree.hit(x - left, y - top).map_or(ROOT, |n| n.key)))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let tree = self.window.tree()?;
        tree.focused().map_or_else(nothing, |n| Ok(self.fragment(n.key)))
    }
}
impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        said(self.window.board.press(self.key))?;
        lock(&self.window.pressed).push(self.key);
        Ok(())
    }
}
impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        said(self.window.board.press(self.key))
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        self.with(|_, n| Ok(toggle(n)))
    }
}
impl IValueProvider_Impl for Element_Impl {
    fn SetValue(&self, value: &PCWSTR) -> Result<()> {
        // SAFETY: UI Automation passes text that ends in a zero, or nothing.
        let text = if value.is_null() { String::new() } else { String::from_utf16_lossy(unsafe { value.as_wide() }) };
        said(self.window.board.set_text(self.key, &text))
    }
    fn Value(&self) -> Result<BSTR> {
        self.with(|_, n| Ok(BSTR::from(contents(n))))
    }
    fn IsReadOnly(&self) -> Result<BOOL> {
        self.with(|_, n| Ok((n.text.is_none() || n.disabled).into()))
    }
}
impl IRangeValueProvider_Impl for Element_Impl {
    fn SetValue(&self, value: f64) -> Result<()> {
        said(self.window.board.set_number(self.key, value))
    }
    fn Value(&self) -> Result<f64> {
        Ok(self.range()?.value)
    }
    fn IsReadOnly(&self) -> Result<BOOL> {
        self.with(|_, n| Ok((n.disabled || n.range.as_ref().is_none_or(|r| !r.settable)).into()))
    }
    fn Maximum(&self) -> Result<f64> {
        Ok(self.range()?.max)
    }
    fn Minimum(&self) -> Result<f64> {
        Ok(self.range()?.min)
    }
    fn LargeChange(&self) -> Result<f64> {
        // As far as Page Up and Page Down go.
        Ok(self.range()?.step * 10.)
    }
    fn SmallChange(&self) -> Result<f64> {
        Ok(self.range()?.step)
    }
}
impl ISelectionItemProvider_Impl for Element_Impl {
    fn Select(&self) -> Result<()> {
        said(self.window.board.press(self.key))
    }
    fn AddToSelection(&self) -> Result<()> {
        self.Select()
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Err(unfit())
    }
    fn IsSelected(&self) -> Result<BOOL> {
        self.with(|_, n| Ok((n.selected == Some(true)).into()))
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        self.with(|t, n| t.holder(n, |p| has(p, UIA_SelectionPatternId)).map_or_else(nothing, |p| Ok(self.window.element(p.key))))
    }
}
impl ISelectionProvider_Impl for Element_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        self.with(|t, n| {
            let mut chosen = vec![];
            let mut open = n.children.clone();
            while let Some(child) = open.pop().map(|i| &t.nodes[i]) {
                if child.selected == Some(true) {
                    chosen.push(self.window.element(child.key));
                }
                open.extend(&child.children);
            }
            objects(&chosen)
        })
    }
    fn CanSelectMultiple(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn IsSelectionRequired(&self) -> Result<BOOL> {
        self.with(|_, n| Ok((n.role == "tablist").into()))
    }
}
impl IExpandCollapseProvider_Impl for Element_Impl {
    fn Expand(&self) -> Result<()> {
        said(self.window.board.expand(self.key, true))
    }
    fn Collapse(&self) -> Result<()> {
        said(self.window.board.expand(self.key, false))
    }
    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        self.with(|_, n| Ok(expansion(n)))
    }
}
/// What UI Automation takes for "not this direction".
const NO_SCROLL: f64 = UIA_ScrollPatternNoScroll;
impl IScrollProvider_Impl for Element_Impl {
    fn Scroll(&self, _: ScrollAmount, down: ScrollAmount) -> Result<()> {
        let ([.., height], scroll) = self.scroll()?;
        let by = match down {
            ScrollAmount_LargeDecrement => -height,
            ScrollAmount_SmallDecrement => -height / 10.,
            ScrollAmount_SmallIncrement => height / 10.,
            ScrollAmount_LargeIncrement => height,
            _ => return Ok(()),
        };
        said(self.window.board.scroll(self.key, ((scroll.offset + by) / scroll.limit).clamp(0., 1.)))
    }
    fn SetScrollPercent(&self, _: f64, down: f64) -> Result<()> {
        if down == NO_SCROLL { Ok(()) } else { said(self.window.board.scroll(self.key, down / 100.)) }
    }
    fn HorizontalScrollPercent(&self) -> Result<f64> {
        Ok(NO_SCROLL)
    }
    fn VerticalScrollPercent(&self) -> Result<f64> {
        self.scroll().map(|(_, s)| (s.offset / s.limit * 100.).clamp(0., 100.))
    }
    fn HorizontalViewSize(&self) -> Result<f64> {
        Ok(100.)
    }
    fn VerticalViewSize(&self) -> Result<f64> {
        self.scroll().map(|([.., height], s)| height / (height + s.limit).max(1.) * 100.)
    }
    fn HorizontallyScrollable(&self) -> Result<BOOL> {
        Ok(false.into())
    }
    fn VerticallyScrollable(&self) -> Result<BOOL> {
        Ok(true.into())
    }
}
impl IScrollItemProvider_Impl for Element_Impl {
    fn ScrollIntoView(&self) -> Result<()> {
        said(self.window.board.reveal(self.key))
    }
}
impl ITextProvider_Impl for Element_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        let (anchor, caret) = self.text()?.selection;
        objects(&[self.span(anchor.min(caret), anchor.max(caret))])
    }
    fn GetVisibleRanges(&self) -> Result<*mut SAFEARRAY> {
        let (from, to) = self.text()?.in_sight();
        objects(&[self.span(from, to)])
    }
    fn RangeFromChild(&self, _: Ref<IRawElementProviderSimple>) -> Result<ITextRangeProvider> {
        Err(unfit())
    }
    fn RangeFromPoint(&self, point: &UiaPoint) -> Result<ITextRangeProvider> {
        let [x, y] = self.window.origin();
        let at = self.text()?.at_point(point.x - x, point.y - y);
        Ok(self.span(at, at))
    }
    fn DocumentRange(&self) -> Result<ITextRangeProvider> {
        Ok(self.span(0, self.text()?.len()))
    }
    fn SupportedTextSelection(&self) -> Result<SupportedTextSelection> {
        Ok(SupportedTextSelection_Single)
    }
}
impl ITextProvider2_Impl for Element_Impl {
    fn RangeFromAnnotation(&self, _: Ref<IRawElementProviderSimple>) -> Result<ITextRangeProvider> {
        Err(unfit())
    }
    fn GetCaretRange(&self, active: *mut BOOL) -> Result<ITextRangeProvider> {
        let (caret, focused) = self.with(|t, n| Ok((n.text.as_ref().ok_or_else(unfit)?.selection.1, t.focused().is_some_and(|f| f.key == n.key))))?;
        if !active.is_null() {
            // SAFETY: UI Automation gives a place for the answer.
            unsafe { *active = focused.into() };
        }
        Ok(self.span(caret, caret))
    }
}

/// A piece of a field's text.
#[implement(ITextRangeProvider)]
struct Span {
    window: Arc<Adapter>,
    key: u32,
    range: Mutex<(usize, usize)>,
}
fn unit(unit: TextUnit) -> Unit {
    match unit {
        TextUnit_Character => Unit::Character,
        TextUnit_Word => Unit::Word,
        TextUnit_Line => Unit::Line,
        TextUnit_Paragraph => Unit::Paragraph,
        // The text has one format and one page.
        _ => Unit::All,
    }
}
impl Span {
    fn text(&self) -> Result<Arc<Text>> {
        let tree = self.window.tree()?;
        tree.get(self.key).ok_or_else(gone)?.text.clone().ok_or_else(gone)
    }
    /// The text may have got shorter since.
    fn now(&self) -> Result<(Arc<Text>, usize, usize)> {
        let text = self.text()?;
        let (from, to) = *lock(&self.range);
        let end = text.len();
        Ok((text, from.min(end), to.min(end)))
    }
    fn put(&self, end: TextPatternRangeEndpoint, at: usize) {
        let mut range = lock(&self.range);
        // An end that passes the other one takes it along.
        *range = if end == TextPatternRangeEndpoint_Start { (at, range.1.max(at)) } else { (range.0.min(at), at) };
    }
}
/// One end of another range of the same field.
fn end_of(own: &Span, other: Ref<ITextRangeProvider>, end: TextPatternRangeEndpoint) -> Result<usize> {
    let other = other.ok()?.cast_object_ref::<Span>().map_err(|_| Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG))?;
    if other.key != own.key || !Arc::ptr_eq(&other.window, &own.window) {
        return Err(Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG));
    }
    let (from, to) = *lock(&other.range);
    Ok(if end == TextPatternRangeEndpoint_Start { from } else { to })
}
impl ITextRangeProvider_Impl for Span_Impl {
    fn Clone(&self) -> Result<ITextRangeProvider> {
        Ok(Span { window: self.window.clone(), key: self.key, range: Mutex::new(*lock(&self.range)) }.into())
    }
    fn Compare(&self, range: Ref<ITextRangeProvider>) -> Result<BOOL> {
        let same = || -> Result<bool> {
            let other = range.ok()?.cast_object_ref::<Span>()?;
            // One lock at a time: another thread may compare the same two the other way round.
            let theirs = *lock(&other.range);
            let ours = *lock(&self.range);
            Ok(other.key == self.key && Arc::ptr_eq(&other.window, &self.window) && theirs == ours)
        };
        Ok(same().unwrap_or(false).into())
    }
    fn CompareEndpoints(&self, end: TextPatternRangeEndpoint, target: Ref<ITextRangeProvider>, target_end: TextPatternRangeEndpoint) -> Result<i32> {
        let theirs = end_of(self, target, target_end)?;
        let (from, to) = *lock(&self.range);
        let ours = if end == TextPatternRangeEndpoint_Start { from } else { to };
        Ok(ours as i32 - theirs as i32)
    }
    fn ExpandToEnclosingUnit(&self, by: TextUnit) -> Result<()> {
        let (text, from, _) = self.now()?;
        *lock(&self.range) = text.around(from, unit(by));
        Ok(())
    }
    fn FindAttribute(&self, _: UIA_TEXTATTRIBUTE_ID, _: &VARIANT, _: BOOL) -> Result<ITextRangeProvider> {
        nothing()
    }
    fn FindText(&self, needle: &BSTR, backward: BOOL, ignore_case: BOOL) -> Result<ITextRangeProvider> {
        let (text, from, to) = self.now()?;
        let found = text.find(&needle.to_string(), from, to, backward.as_bool(), ignore_case.as_bool());
        found.map_or_else(nothing, |range| Ok(Span { window: self.window.clone(), key: self.key, range: Mutex::new(range) }.into()))
    }
    fn GetAttributeValue(&self, attribute: UIA_TEXTATTRIBUTE_ID) -> Result<VARIANT> {
        if attribute == UIA_IsReadOnlyAttributeId {
            return Ok(false.into());
        }
        // SAFETY: It gives an object that lives as long as the program.
        Ok(unsafe { UiaGetReservedNotSupportedValue() }?.into())
    }
    fn GetBoundingRectangles(&self) -> Result<*mut SAFEARRAY> {
        let (text, from, to) = self.now()?;
        let clip = self.window.tree()?.get(self.key).ok_or_else(gone)?.bounds;
        let [x, y] = self.window.origin();
        let mut out = vec![];
        for [left, top, width, height] in text.boxes(from, to) {
            let (a, b) = (left.max(clip[0]), (left + width).min(clip[0] + clip[2]));
            let (c, d) = (top.max(clip[1]), (top + height).min(clip[1] + clip[3]));
            if a < b && c < d {
                out.extend([x + a, y + c, b - a, d - c]);
            }
        }
        numbers(&out)
    }
    fn GetEnclosingElement(&self) -> Result<IRawElementProviderSimple> {
        Ok(self.window.element(self.key))
    }
    fn GetText(&self, limit: i32) -> Result<BSTR> {
        let (text, from, to) = self.now()?;
        let part = text.slice(from, to);
        if limit < 0 {
            return Ok(BSTR::from(part));
        }
        let mut wide: Vec<u16> = part.encode_utf16().take(limit as usize).collect();
        // Half of a pair is no character.
        wide.pop_if(|last| (0xd800..0xdc00).contains(last));
        Ok(BSTR::from_wide(&wide))
    }
    fn Move(&self, by: TextUnit, count: i32) -> Result<i32> {
        let (text, from, to) = self.now()?;
        let (range, moved) = text.shift(from, to, unit(by), count);
        *lock(&self.range) = range;
        Ok(moved)
    }
    fn MoveEndpointByUnit(&self, end: TextPatternRangeEndpoint, by: TextUnit, count: i32) -> Result<i32> {
        let (text, from, to) = self.now()?;
        let (at, moved) = text.step(if end == TextPatternRangeEndpoint_Start { from } else { to }, unit(by), count);
        self.put(end, at);
        Ok(moved)
    }
    fn MoveEndpointByRange(&self, end: TextPatternRangeEndpoint, target: Ref<ITextRangeProvider>, target_end: TextPatternRangeEndpoint) -> Result<()> {
        let at = end_of(self, target, target_end)?;
        self.put(end, at);
        Ok(())
    }
    fn Select(&self) -> Result<()> {
        let (_, from, to) = self.now()?;
        said(self.window.board.select(self.key, from, to))
    }
    fn AddToSelection(&self) -> Result<()> {
        Err(unfit())
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Err(unfit())
    }
    fn ScrollIntoView(&self, _: BOOL) -> Result<()> {
        said(self.window.board.reveal(self.key))
    }
    fn GetChildren(&self) -> Result<*mut SAFEARRAY> {
        objects::<IUnknown>(&[])
    }
}
