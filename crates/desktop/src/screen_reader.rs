//! Hands the interface to programs that read a screen aloud.
//!
//! The interface already knows the name, role, state and reading order of every element. The game leaves
//! that list here whenever it changes, which only moves a pointer. When a reader asks, [`Board::tree`]
//! makes a [`Tree`] of it on the thread that asks. What a reader does comes back as interface events and
//! waits here for the next frame. So neither side waits for the other, unless a system asks on the game's own
//! thread.
//!
//! This file knows nothing about any system. Each system gets an adapter that translates a [`Tree`], the
//! [`Change`]s between two of them and what its readers ask for. There is one for Windows and one for
//! macOS.
// Only Windows uses all of it. Readers on macOS find the words of a text themselves, for example.
#![cfg_attr(not(windows), allow(dead_code))]
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(test)]
mod tests;
mod text;
#[cfg(windows)]
pub mod windows;
#[cfg_attr(not(windows), allow(unused_imports))]
pub use text::{Text, Unit};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Live {
    Off,
    Polite,
    Assertive,
}
/// What pressing an element does, which is how a reader names the action.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Nothing,
    /// Does something once, like a button.
    Invoke,
    /// Switches between on and off.
    Toggle,
    /// Chooses one of several.
    Select,
    /// Opens or closes what belongs to it.
    Expand,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub value: f64,
    pub step: f64,
    /// A slider that the game answers. A meter only shows.
    pub settable: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Scroll {
    /// In physical pixels, like `bounds`.
    pub offset: f64,
    pub limit: f64,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Node {
    /// No other element ever gets it. One that a dialog hid has the same as before.
    pub key: u32,
    pub id: String,
    pub role: String,
    pub name: String,
    pub description: String,
    /// Text that stands for the value, such as the choice of a closed list.
    pub shown: Option<String>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Left, top, width and height in physical pixels from the corner of the window's inside.
    pub bounds: [f64; 4],
    /// Scrolled out of sight.
    pub outside: bool,
    pub disabled: bool,
    pub interactive: bool,
    /// Can take the keyboard. A choice of an open list cannot, because the list keeps it.
    pub focusable: bool,
    pub modal: bool,
    pub live: Live,
    pub press: Press,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
    pub level: Option<i32>,
    pub position: Option<i32>,
    pub size_of_set: Option<i32>,
    pub vertical: Option<bool>,
    pub labelled_by: Option<usize>,
    pub range: Option<Range>,
    pub text: Option<Arc<Text>>,
    pub scroll: Option<Scroll>,
}
impl Node {
    /// Whether a reader stops here. A box or picture without a name says nothing. What is in it still counts.
    pub fn counts(&self) -> bool {
        let plain = matches!(self.role.as_str(), "group" | "region" | "text" | "label" | "img");
        !plain || self.press != Press::Nothing || self.live != Live::Off || !self.name.is_empty()
    }
}
#[derive(Default)]
pub struct Tree {
    /// In reading order. A parent comes before its children.
    pub nodes: Vec<Node>,
    pub tops: Vec<usize>,
    at: HashMap<u32, usize>,
    pub focus: Option<usize>,
    /// Whether the window has the keyboard.
    pub front: bool,
    ratio: f64,
}
/// The whole window. Elements count from one.
pub const ROOT: u32 = 0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum What {
    Name,
    Shown,
    Range,
    Checked,
    Selected,
    Expanded,
    Enabled,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Focus(u32),
    /// Its children are others than before.
    Children(u32),
    Property(u32, What),
    Text(u32),
    /// The caret or the selection of a field moved.
    Caret(u32),
    /// Something a player should hear without going there.
    Live(u32),
}

fn number(v: &Value) -> Option<f64> {
    v.as_f64().filter(|v| v.is_finite())
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}
fn press(role: &str, row: &Value, interactive: bool, text: bool) -> Press {
    match role {
        "checkbox" | "switch" | "menuitemcheckbox" if interactive => Press::Toggle,
        "radio" | "option" | "tab" | "menuitemradio" | "treeitem" if interactive => Press::Select,
        _ if !interactive || text || matches!(role, "slider" | "listbox" | "tablist") => Press::Nothing,
        _ if row["pressed"].is_boolean() => Press::Toggle,
        _ if row["expanded"].is_boolean() => Press::Expand,
        _ => Press::Invoke,
    }
}
impl Tree {
    /// `rows` as `Tree::semantics` of the interface gives them.
    fn build(shown: &Shown, keys: &mut Keys) -> Self {
        let rows = shown.rows.as_array().map(Vec::as_slice).unwrap_or_default();
        let ids: HashMap<&str, usize> = rows.iter().enumerate().filter_map(|(i, r)| Some((r["id"].as_str()?, i))).collect();
        let find = |v: &Value| v.as_str().and_then(|id| ids.get(id)).copied();
        keys.tidy(&ids);
        let mut tree = Tree { front: shown.front, ratio: shown.ratio, ..Tree::default() };
        for (i, row) in rows.iter().enumerate() {
            let role = string(&row["role"]);
            let interactive = row["interactive"] == true;
            let text = row["selection"].is_object().then(|| Text::new(row, shown.ratio));
            let checked = row["checked"].as_bool().or(row["pressed"].as_bool());
            let chosen = matches!(role.as_str(), "option" | "tab" | "row" | "treeitem" | "gridcell");
            let range = matches!(role.as_str(), "slider" | "meter" | "progressbar" | "spinbutton").then(|| {
                let (min, max) = (number(&row["min"]).unwrap_or(0.), number(&row["max"]).unwrap_or(100.));
                let step = number(&row["step"]);
                Range { min, max, value: number(&row["value"]).unwrap_or(min), step: step.unwrap_or((max - min) / 100.), settable: step.is_some() }
            });
            // A parent that comes later would make a circle.
            let parent = find(&row["parent"]).filter(|&p| p < i);
            tree.at.insert(keys.of(row["id"].as_str().unwrap_or_default()), i);
            match parent {
                Some(p) => tree.nodes[p].children.push(i),
                None => tree.tops.push(i),
            }
            tree.nodes.push(Node {
                key: keys.of(row["id"].as_str().unwrap_or_default()),
                id: string(&row["id"]),
                name: string(&row["name"]),
                description: string(&row["description"]),
                shown: row["valueText"].as_str().map(str::to_owned),
                parent,
                children: vec![],
                bounds: ["x", "y", "width", "height"].map(|k| number(&row["bounds"][k]).unwrap_or(0.) * shown.ratio),
                outside: row["outside"] == true,
                disabled: row["disabled"] == true,
                interactive,
                focusable: row["focusable"].as_bool().unwrap_or(interactive),
                modal: row["modal"] == true,
                live: match row["live"].as_str() {
                    Some("polite") => Live::Polite,
                    Some("assertive") => Live::Assertive,
                    _ => Live::Off,
                },
                press: press(&role, row, interactive, text.is_some()),
                checked,
                selected: if matches!(role.as_str(), "radio" | "menuitemradio") { checked } else { row["selected"].as_bool().filter(|_| chosen) },
                expanded: row["expanded"].as_bool(),
                level: row["level"].as_i64().map(|v| v as i32),
                position: row["position"].as_i64().map(|v| v as i32),
                size_of_set: row["setSize"].as_i64().map(|v| v as i32),
                vertical: row["orientation"].as_str().map(|o| o == "vertical"),
                labelled_by: find(&row["labelledBy"]),
                range,
                text: text.map(Arc::new),
                scroll: number(&row["scroll"]["limit"]).map(|limit| Scroll { offset: number(&row["scroll"]["offset"]).unwrap_or(0.) * shown.ratio, limit: limit * shown.ratio }),
                role,
            });
        }
        let focus = ids.get(&*shown.focus).copied();
        // An open list keeps the focus and points at the choice the player is on.
        tree.focus = focus.map(|i| find(&rows[i]["activeDescendant"]).unwrap_or(i));
        tree
    }
    pub fn get(&self, key: u32) -> Option<&Node> {
        self.at.get(&key).map(|&i| &self.nodes[i])
    }
    pub fn focused(&self) -> Option<&Node> {
        self.focus.filter(|_| self.front).map(|i| &self.nodes[i])
    }
    pub fn children(&self, key: u32) -> &[usize] {
        if key == ROOT { &self.tops } else { self.get(key).map_or(&[], |n| &n.children) }
    }
    pub fn parent(&self, node: &Node) -> u32 {
        node.parent.map_or(ROOT, |p| self.nodes[p].key)
    }
    /// The nearest element that holds this one and that `wanted` accepts.
    pub fn holder(&self, node: &Node, wanted: impl Fn(&Node) -> bool) -> Option<&Node> {
        let mut at = node.parent;
        while let Some(p) = at.map(|i| &self.nodes[i]) {
            if wanted(p) {
                return Some(p);
            }
            at = p.parent;
        }
        None
    }
    /// The element at a point inside the window. What is drawn later lies on top.
    pub fn hit(&self, x: f64, y: f64) -> Option<&Node> {
        self.nodes.iter().rev().find(|n| {
            let [left, top, width, height] = n.bounds;
            !n.outside && x >= left && y >= top && x < left + width && y < top + height
        })
    }
    /// What a reader says for an element. A box without a name of its own says what is in it.
    pub fn spoken(&self, node: &Node) -> String {
        if !node.name.is_empty() || node.live == Live::Off {
            return node.name.clone();
        }
        let mut words = vec![];
        let mut open: Vec<usize> = node.children.iter().rev().copied().collect();
        while let Some(n) = open.pop().map(|i| &self.nodes[i]) {
            if !n.name.is_empty() {
                words.push(n.name.as_str());
            }
            open.extend(n.children.iter().rev());
        }
        words.join(" ")
    }
    /// The interface events that scroll an element into sight.
    fn reveal(&self, node: &Node, events: &mut Vec<Value>) {
        let ([_, mut top, _, height], mut at) = (node.bounds, node.parent);
        while let Some(holder) = at.map(|i| &self.nodes[i]) {
            at = holder.parent;
            let Some(scroll) = holder.scroll else { continue };
            let [_, from, _, room] = holder.bounds;
            let over = if top < from || height > room { top - from } else { (top + height - from - room).max(0.) };
            let delta = over.clamp(-scroll.offset, scroll.limit - scroll.offset);
            if delta.abs() > 0.5 {
                top -= delta;
                events.push(json!({"type":"scroll","node":holder.id,"delta":delta/self.ratio}));
            }
        }
    }
    /// What happened between an older tree and this one.
    pub fn since(&self, old: &Tree) -> Vec<Change> {
        let mut out = vec![];
        // More than a few places at once is another screen.
        const PLACES: usize = 8;
        let keys = |tree: &Tree, key| tree.children(key).iter().map(|&i| tree.nodes[i].key).collect::<Vec<_>>();
        let mut moved = vec![];
        if keys(self, ROOT) != keys(old, ROOT) {
            moved.push(ROOT);
        }
        for n in &self.nodes {
            let before = old.get(n.key);
            if n.live != Live::Off {
                let said = self.spoken(n);
                if !said.is_empty() && before.is_none_or(|b| old.spoken(b) != said) {
                    out.push(Change::Live(n.key));
                }
            }
            let Some(b) = before else { continue };
            if !(n.children.is_empty() && b.children.is_empty()) && keys(self, n.key) != keys(old, n.key) {
                moved.push(n.key);
            }
            for (what, same) in [
                (What::Name, n.name == b.name),
                (What::Shown, n.shown == b.shown),
                (What::Range, n.range == b.range),
                (What::Checked, n.checked == b.checked),
                (What::Selected, n.selected == b.selected),
                (What::Expanded, n.expanded == b.expanded),
                (What::Enabled, n.disabled == b.disabled),
            ] {
                if !same {
                    out.push(Change::Property(n.key, what));
                }
            }
            if let (Some(now), Some(then)) = (&n.text, &b.text) {
                if now.value() != then.value() {
                    out.push(Change::Text(n.key));
                }
                if now.selection != then.selection {
                    out.push(Change::Caret(n.key));
                }
            }
        }
        if moved.len() > PLACES {
            moved = vec![ROOT];
        }
        // A reader has to know the elements before it hears about them.
        out.splice(0..0, moved.into_iter().map(Change::Children));
        let focus = |tree: &Tree| tree.focused().map(|n| n.key);
        if let Some(key) = focus(self).filter(|k| Some(*k) != focus(old)) {
            out.push(Change::Focus(key));
        }
        out
    }
}

#[derive(Default)]
struct Keys {
    of: HashMap<String, u32>,
    last: u32,
}
impl Keys {
    /// A list that scrolls through thousands of entries leaves names behind.
    fn tidy(&mut self, ids: &HashMap<&str, usize>) {
        if self.of.len() > 4096 + 2 * ids.len() {
            self.of.retain(|id, _| ids.contains_key(id.as_str()));
        }
    }
    fn of(&mut self, id: &str) -> u32 {
        if let Some(key) = self.of.get(id) {
            return *key;
        }
        self.last += 1;
        self.of.insert(id.into(), self.last);
        self.last
    }
}

/// What the game showed last.
#[derive(Clone)]
struct Shown {
    rows: Arc<Value>,
    focus: Arc<str>,
    /// Physical pixels in one logical pixel.
    ratio: f64,
    front: bool,
}
struct Read {
    serial: u64,
    tree: Arc<Tree>,
    keys: Keys,
}
/// Why an element can't do what a reader asks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    Gone,
    Disabled,
    /// It has no such action, or the value doesn't fit.
    Unfit,
}
/// Where the game and the readers leave things for each other. Nobody holds one of its locks while it
/// works on something that the game could wait for.
pub struct Board {
    shown: Mutex<(u64, Shown)>,
    news: Condvar,
    read: Mutex<Read>,
    asked: Mutex<Vec<Value>>,
    waiting: AtomicBool,
    listening: AtomicBool,
    called: Mutex<Instant>,
}
impl Board {
    fn new() -> Arc<Self> {
        let shown = Shown { rows: Arc::new(json!([])), focus: "".into(), ratio: 1., front: false };
        Arc::new(Self {
            shown: Mutex::new((1, shown)),
            news: Condvar::new(),
            read: Mutex::new(Read { serial: 0, tree: Arc::default(), keys: Keys::default() }),
            asked: Mutex::default(),
            waiting: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            called: Mutex::new(Instant::now()),
        })
    }
    fn show(&self, rows: &Arc<Value>, focus: &str, ratio: f64, front: bool) {
        let mut shown = lock(&self.shown);
        let (serial, last) = &mut *shown;
        if Arc::ptr_eq(rows, &last.rows) && *last.focus == *focus && last.ratio == ratio && last.front == front {
            return;
        }
        if *last.focus != *focus {
            last.focus = focus.into();
        }
        last.rows = rows.clone();
        (last.ratio, last.front) = (ratio, front);
        *serial += 1;
        drop(shown);
        if self.listening.load(Ordering::Relaxed) {
            self.news.notify_all();
        }
    }
    /// The interface as it is now, for a reader. The first one to ask after a change builds it.
    pub fn tree(&self) -> Arc<Tree> {
        *lock(&self.called) = Instant::now();
        if !self.listening.swap(true, Ordering::Relaxed) {
            self.news.notify_all();
        }
        self.look().1
    }
    fn look(&self) -> (u64, Arc<Tree>) {
        let (serial, shown) = lock(&self.shown).clone();
        let mut read = lock(&self.read);
        if read.serial < serial {
            let Read { tree, keys, .. } = &mut *read;
            *tree = Arc::new(Tree::build(&shown, keys));
            read.serial = serial;
        }
        (read.serial, read.tree.clone())
    }
    /// Wait until the game shows something newer than `serial`.
    fn wait(&self, serial: u64, patience: Duration) -> bool {
        let shown = lock(&self.shown);
        let (shown, _) = self.news.wait_timeout_while(shown, patience, |s| s.0 <= serial).unwrap_or_else(|e| e.into_inner());
        shown.0 > serial
    }
    /// Nobody has asked for a while, so the game can stop telling more than it needs itself.
    fn rest(&self) {
        self.listening.store(false, Ordering::Relaxed);
    }
    fn quiet(&self) -> Duration {
        lock(&self.called).elapsed()
    }
    /// What has the keyboard, by its name in the interface.
    #[cfg(target_os = "macos")]
    fn focused(&self) -> Option<Arc<str>> {
        let shown = lock(&self.shown);
        shown.1.front.then(|| shown.1.focus.clone())
    }
    /// Give the game something to do, on an element that has to be in sight for it.
    fn ask(&self, tree: &Tree, node: &Node, events: impl IntoIterator<Item = Value>) -> Result<(), Refused> {
        // The interface refuses such an event as well, but would show it as an error of the game.
        if node.disabled {
            return Err(Refused::Disabled);
        }
        let mut all = vec![];
        if node.outside {
            tree.reveal(node, &mut all);
        }
        all.extend(events);
        for event in &mut all {
            event["source"] = json!("accessibility");
        }
        let mut asked = lock(&self.asked);
        // A window that shows nothing takes nothing either.
        if asked.len() < 100 {
            asked.extend(all);
        }
        self.waiting.store(true, Ordering::Release);
        Ok(())
    }
    fn act(&self, key: u32, event: impl FnOnce(&Node) -> Result<Vec<Value>, Refused>) -> Result<(), Refused> {
        let tree = self.tree();
        let node = tree.get(key).ok_or(Refused::Gone)?;
        self.ask(&tree, node, event(node)?)
    }
    pub fn focus(&self, key: u32) -> Result<(), Refused> {
        self.act(key, |n| match n.focusable {
            true => Ok(vec![json!({"type":"focus","node":n.id})]),
            // Readers ask for this before they choose from a list.
            false if n.interactive => Ok(vec![]),
            false => Err(Refused::Unfit),
        })
    }
    pub fn press(&self, key: u32) -> Result<(), Refused> {
        self.act(key, |n| if n.press == Press::Nothing { Err(Refused::Unfit) } else { Ok(vec![json!({"type":"activate","node":n.id})]) })
    }
    /// Open or close. Already so is fine.
    pub fn expand(&self, key: u32, open: bool) -> Result<(), Refused> {
        self.act(key, |n| match n.expanded {
            None => Err(Refused::Unfit),
            Some(now) if now == open => Ok(vec![]),
            Some(_) => Ok(vec![json!({"type":"activate","node":n.id})]),
        })
    }
    pub fn set_number(&self, key: u32, value: f64) -> Result<(), Refused> {
        self.act(key, |n| match &n.range {
            Some(r) if r.settable && (r.min..=r.max).contains(&value) => Ok(vec![json!({"type":"value","node":n.id,"value":value})]),
            _ => Err(Refused::Unfit),
        })
    }
    pub fn set_text(&self, key: u32, value: &str) -> Result<(), Refused> {
        self.act(key, |n| if n.text.is_some() { Ok(vec![json!({"type":"value","node":n.id,"value":value})]) } else { Err(Refused::Unfit) })
    }
    pub fn select(&self, key: u32, anchor: usize, caret: usize) -> Result<(), Refused> {
        self.act(key, |n| match &n.text {
            Some(t) if anchor.max(caret) <= t.len() => Ok(vec![json!({"type":"focus","node":n.id}), json!({"type":"selection","node":n.id,"anchor":anchor,"caret":caret})]),
            _ => Err(Refused::Unfit),
        })
    }
    /// Scroll an element's content to a place from 0 to 1.
    pub fn scroll(&self, key: u32, to: f64) -> Result<(), Refused> {
        let tree = self.tree();
        let node = tree.get(key).ok_or(Refused::Gone)?;
        let scroll = node.scroll.filter(|_| (0. ..=1.).contains(&to)).ok_or(Refused::Unfit)?;
        let delta = (to * scroll.limit - scroll.offset) / tree.ratio;
        self.ask(&tree, node, [json!({"type":"scroll","node":node.id,"delta":delta})])
    }
    pub fn reveal(&self, key: u32) -> Result<(), Refused> {
        self.act(key, |_| Ok(vec![]))
    }
}

/// The game's side.
pub struct ScreenReader {
    board: Arc<Board>,
}
impl ScreenReader {
    pub fn open(window: &winit::window::Window) -> Self {
        let board = Board::new();
        #[cfg(windows)]
        windows::open(window, &board);
        #[cfg(target_os = "macos")]
        macos::open(window, &board);
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = window;
        Self { board }
    }
    /// Whether a reader wants the longer list, with `screenReader` in the interface's viewport.
    pub fn listening(&self) -> bool {
        self.board.listening.load(Ordering::Relaxed)
    }
    pub fn show(&self, rows: &Arc<Value>, focus: &str, ratio: f64, front: bool) {
        self.board.show(rows, focus, ratio, front);
        // There, readers ask and hear of changes on this thread.
        #[cfg(target_os = "macos")]
        macos::report(&self.board);
    }
    /// What readers want from the interface since the last call.
    pub fn asked(&self) -> Vec<Value> {
        if !self.board.waiting.swap(false, Ordering::Acquire) {
            return vec![];
        }
        std::mem::take(&mut lock(&self.board.asked))
    }
}
#[cfg(target_os = "macos")]
impl Drop for ScreenReader {
    fn drop(&mut self) {
        macos::close(&self.board);
    }
}
