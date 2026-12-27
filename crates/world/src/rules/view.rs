//! One frame of an interface. Its handlers run first, then its view. When the handlers left
//! everything as it was and nothing changed that the last view read, the view would return the
//! same again, so it does not run.
use super::pieces::Piece;
use super::{Detach, PathNode, PathSeg, Rules, component, limits, set};
use crate::Result;
use psychoscript::{HostCtx, HostFunction, Val};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

/// The most values that are compared to find out whether handlers changed something.
const MAX_COMPARED: usize = 65_536;

/// What a frame of an interface gives.
#[derive(Debug, Default)]
pub struct ViewReply {
    /// `None` when the view did not run. Then only the commands count.
    pub tree: Option<Vec<Rc<Piece>>>,
    pub state: Value,
    pub local: Value,
    pub commands: Value,
    pub windows: Value,
    /// While what it read stays as it is, the view returns the same again, if it did not
    /// change the state itself.
    pub settled: bool,
    /// The fields of the view's record, of `game` in it and of `game.state` that the view read.
    pub read: [BTreeSet<String>; 3],
}

/// What the script says when a built-in meets a field that waits to be read.
const UNREADABLE: &str = "A built-in cannot call the getter or setter";
/// The place of `game` and that of its `state` among the records.
const GAME: usize = 1;
const STATE: usize = 2;
/// The fields of the view's record, of `game` in it and of `game.state`. Each becomes a value of
/// the script when that first reads it.
struct Scope {
    fields: [Map<String, Value>; 3],
    // The world pins a copy-on-write snapshot for this invocation. Keep the
    // key in GAME (and its position in enumeration) but read its value here.
    live: Option<crate::Lent<Value>>,
    read: [BTreeSet<String>; 3],
    /// Whether a field was still unread, while the engine looks at the records itself.
    unread: Option<bool>,
    /// The record of `game.state` once the script has it. Its fields are then in their own place.
    state: Option<u64>,
    parted: bool,
    /// Whether the state stays in one piece.
    whole: bool,
}
impl Scope {
    /// Give `game.state` a place of its own, if it is a record. The view then depends on just
    /// those of its fields that it reads, and not on all that a game keeps.
    fn fields(&self, which: usize) -> &Map<String, Value> {
        if which == STATE && let Some(Value::Object(fields)) = self.live.as_deref() {
            return fields;
        }
        &self.fields[which]
    }
    fn value(&self, which: usize, key: &str) -> Option<&Value> {
        if which == GAME && key == "state" && self.live.is_some() {
            return self.live.as_deref();
        }
        self.fields(which).get(key)
    }
    fn part(&mut self) -> bool {
        if let Some(state) = &self.live {
            self.parted = !self.whole && state.is_object();
            return self.parted;
        }
        if !self.parted && !self.whole && let Some(Value::Object(state)) = self.fields[GAME].get_mut("state") {
            let state = std::mem::take(state);
            self.fields[STATE] = state;
            self.parted = true;
        }
        self.parted
    }
    /// The fields of the view's record and of `game`, as they were given.
    fn given(self) -> ([Map<String, Value>; 2], [BTreeSet<String>; 3]) {
        let [ui, mut game, state] = self.fields;
        if self.parted && self.live.is_none() {
            game.insert("state".into(), Value::Object(state));
        }
        ([ui, game], self.read)
    }
}
std::thread_local! {
    static SCOPE: std::cell::RefCell<Option<Scope>> = const { std::cell::RefCell::new(None) };
}
fn scope<T>(f: impl FnOnce(&mut Scope) -> T) -> Option<T> {
    SCOPE.with(|cell| cell.borrow_mut().as_mut().map(f))
}
struct Guard;
impl Guard {
    fn enter(fields: [Map<String, Value>; 2], whole: bool, live: Option<crate::Lent<Value>>) -> Result<Self> {
        SCOPE.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_some() {
                return Err("nested UI VM evaluation".into());
            }
            let [ui, game] = fields;
            *slot = Some(Scope { live, fields: [ui, game, Map::new()], read: Default::default(), unread: None, state: None, parted: false, whole });
            Ok(Self)
        })
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        SCOPE.with(|cell| cell.borrow_mut().take());
    }
}
fn define<'a>(
    c: &mut HostCtx<'a>,
    object: Val<'a>,
    key: Val<'a>,
    how: &[(&str, Val<'a>)],
) -> std::result::Result<(), Val<'a>> {
    let constructor = c.get_global("Object")?;
    let define = c.get(constructor, "defineProperty")?;
    let about = c.object_with_capacity(4);
    for (name, v) in how.iter().chain(&[("enumerable", Val::bool(true)), ("configurable", Val::bool(true))]) {
        c.set(about, name, *v)?;
    }
    c.call(define, constructor, &[object, key, about])?;
    Ok(())
}
/// A record with the fields of the scope's record `which`.
fn record<'a>(c: &mut HostCtx<'a>, which: usize) -> Result<Val<'a>> {
    let keys: Vec<String> = scope(|s| s.fields(which).keys().cloned().collect()).unwrap_or_default();
    let object = c.object_with_capacity(keys.len() + 2);
    let mut make = || {
        let reader = c.get_global("__engineUiRead")?;
        let writer = c.get_global("__engineUiWrite")?;
        let bind = c.get(reader, "bind")?;
        for key in &keys {
            let given = [object, Val::num(which as f64), c.string(key)];
            let get = c.call(bind, reader, &given)?;
            let set = c.call(bind, writer, &given)?;
            define(c, object, given[2], &[("get", get), ("set", set)])?;
        }
        Ok(())
    };
    make().map_err(|e| c.format_val(e))?;
    Ok(object)
}
fn place<'a>(c: &mut HostCtx<'a>, args: &psychoscript::Args<'a>) -> Option<(usize, String)> {
    let which = args.get(0).as_f64().filter(|n| [0., 1., 2.].contains(n))?;
    Some((which as usize, c.text(args.get(1))?.into_owned()))
}
pub(super) fn read_host() -> HostFunction {
    HostFunction::direct(|c, args| {
        let Some((which, key)) = place(c, &args) else { return Ok(Val::undefined()) };
        let state = which == GAME && key == "state" && scope(|s| s.unread.is_none() && s.part()) == Some(true);
        let own = if state { Some(record(c, STATE).map_err(|e| c.error(&e))?) } else { None };
        let id = own.and_then(|v| c.object_id(v));
        let read = scope(|s| -> Result<Val<'_>> {
            if let Some(unread) = &mut s.unread {
                *unread = true;
                return Ok(Val::undefined());
            }
            if let Some(v) = own {
                s.state = id;
                s.read[which].insert(key);
                return Ok(v);
            }
            let v = s.value(which, &key).map_or(Ok(Val::undefined()), |v| component(c, v, 0));
            s.read[which].insert(key);
            v
        });
        let v = match read {
            Some(v) => v.map_err(|e| c.error(&e))?,
            None => return Ok(Val::undefined()),
        };
        let this = args.this();
        if c.object_id(this).is_some() && !c.is_frozen(this) && scope(|s| s.unread.is_none()) == Some(true) {
            define(c, this, args.get(1), &[("value", v), ("writable", Val::bool(true))])?;
        }
        Ok(v)
    })
}
pub(super) fn write_host() -> HostFunction {
    HostFunction::direct(|c, args| {
        let Some((which, key)) = place(c, &args) else { return Ok(Val::undefined()) };
        let this = args.this();
        if scope(|s| s.read[which].insert(key)).is_some() && c.object_id(this).is_some() {
            define(c, this, args.get(1), &[("value", args.get(2)), ("writable", Val::bool(true))])?;
        }
        Ok(Val::undefined())
    })
}

/// Part of what a script holds: values, and which objects they are.
#[derive(PartialEq)]
enum Held {
    Bits(u64),
    Text(String),
    Bool(bool),
    Null,
    Undefined,
    /// Which object, how many own fields, how long it is as a list, and whether it is frozen.
    Object(u64, usize, Option<usize>, bool),
    Function(u64, usize),
    /// An object from further up.
    Again(u64),
}
/// Looks at values without changing them. An answer of `None` stands for something that the
/// engine cannot compare.
struct Look<'a> {
    /// The constructor of a plain record.
    plain: Option<u64>,
    seen: HashSet<u64>,
    room: usize,
    own: Vec<(String, Val<'a>)>,
}
impl<'a> Look<'a> {
    fn new(c: &mut HostCtx<'a>) -> Option<Self> {
        let plain = c.get_global("Object").ok()?;
        Some(Self { plain: c.object_id(plain), seen: HashSet::new(), room: MAX_COMPARED, own: vec![] })
    }
    /// Its own fields, from the end of `own` on.
    fn fields(&mut self, c: &mut HostCtx<'a>, v: Val<'a>) -> Option<usize> {
        let from = self.own.len();
        c.for_each_own(v, |key, field| {
            self.own.push((key.to_owned(), field));
            Ok(())
        })
        .ok()?;
        self.room = self.room.checked_sub(1 + self.own.len() - from)?;
        Some(from)
    }
    /// Whether it is a list or a record, and not something with a state of its own.
    fn is_plain(&self, c: &mut HostCtx<'a>, v: Val<'a>, empty: bool) -> bool {
        if c.type_of(v) != "object" {
            return false;
        }
        if c.is_array(v) {
            return true;
        }
        let made = c.get(v, "constructor").ok().and_then(|v| c.object_id(v));
        // An iterator is a record too, for lack of a constructor.
        made.is_some() && made == self.plain && !(empty && c.get(v, "next").is_ok_and(|v| c.type_of(v) == "function"))
    }
    /// Write down all that `v` holds. In what a call returned, a function can hold values that
    /// nobody sees, so then there may be `functions` only where the script itself wrote them.
    fn hold(&mut self, c: &mut HostCtx<'a>, v: Val<'a>, functions: bool, out: &mut Vec<Held>) -> Option<()> {
        let Some(id) = c.object_id(v) else {
            out.push(if let Some(x) = v.as_f64() {
                Held::Bits(x.to_bits())
            } else if let Some(b) = v.as_bool() {
                Held::Bool(b)
            } else if v.is_null() {
                Held::Null
            } else if v.is_undefined() {
                Held::Undefined
            } else {
                Held::Text(c.text(v)?.into_owned())
            });
            return Some(());
        };
        if !self.seen.insert(id) {
            out.push(Held::Again(id));
            return Some(());
        }
        let from = self.fields(c, v)?;
        let n = self.own.len() - from;
        if c.type_of(v) == "function" {
            functions.then_some(())?;
            out.push(Held::Function(id, n));
        } else {
            self.is_plain(c, v, n == 0).then_some(())?;
            out.push(Held::Object(id, n, c.array_len(v), c.is_frozen(v)));
        }
        for i in from..from + n {
            let (key, field) = std::mem::replace(&mut self.own[i], (String::new(), Val::undefined()));
            out.push(Held::Text(key));
            self.hold(c, field, functions, out)?;
        }
        self.own.truncate(from);
        Some(())
    }
    /// Whether `v` is what a script is given for `value`, with no object twice.
    fn is(&mut self, c: &mut HostCtx<'a>, v: Val<'a>, value: &Value) -> bool {
        match value {
            Value::Null => v.is_null(),
            Value::Bool(b) => v.as_bool() == Some(*b),
            Value::Number(n) => v.as_f64().map(f64::to_bits) == n.as_f64().map(f64::to_bits),
            Value::String(s) => c.with_str(v, |text| text == s) == Some(true),
            Value::Array(list) => self.new_plain(c, v).is_some_and(|from| {
                let same = c.array_len(v) == Some(list.len())
                    && self.own.len() - from == list.len()
                    && list.iter().enumerate().all(|(i, value)| self.is(c, self.own[from + i].1, value));
                self.own.truncate(from);
                same
            }),
            Value::Object(fields) => self.new_plain(c, v).is_some_and(|from| {
                let same = !c.is_array(v)
                    && self.own.len() - from == fields.len()
                    && given_order(fields).enumerate().all(|(i, (key, value))| {
                        self.own[from + i].0 == *key && self.is(c, self.own[from + i].1, value)
                    });
                self.own.truncate(from);
                same
            }),
        }
    }
    /// The fields of a list or a record that was not seen yet and can still be changed.
    fn new_plain(&mut self, c: &mut HostCtx<'a>, v: Val<'a>) -> Option<usize> {
        let new = self.seen.insert(c.object_id(v)?);
        let from = self.fields(c, v)?;
        if new && !c.is_frozen(v) && self.is_plain(c, v, self.own.len() == from) {
            return Some(from);
        }
        self.own.truncate(from);
        None
    }
    /// Whether commands hold only values of their own.
    fn apart(&mut self, c: &mut HostCtx<'a>, v: Val<'a>) -> bool {
        if c.object_id(v).is_none() {
            return true;
        }
        let Some(from) = self.new_plain(c, v) else { return false };
        let end = self.own.len();
        let apart = (from..end).all(|i| self.apart(c, self.own[i].1));
        self.own.truncate(from);
        apart
    }
}
/// The order in which a script sees the fields: those that are whole numbers come first.
fn given_order(fields: &Map<String, Value>) -> impl Iterator<Item = (&String, &Value)> {
    let index = |key: &str| key.parse::<u32>().ok().filter(|n| *n < u32::MAX && n.to_string() == key);
    let mut out: Vec<_> = fields.iter().collect();
    if fields.keys().any(|k| index(k).is_some()) {
        out.sort_by_key(|(k, _)| index(k).unwrap_or(u32::MAX));
    }
    out.into_iter()
}
/// The two records before the handlers ran.
struct Before<'a> {
    records: Vec<(usize, Val<'a>, Vec<String>)>,
    /// What the engine put there itself.
    own: Vec<(&'static str, Option<u64>)>,
    held: Vec<Held>,
    holds: Val<'a>,
}
fn names<'a>(c: &mut HostCtx<'a>, v: Val<'a>) -> Vec<String> {
    c.keys(v).into_iter().filter_map(|k| c.text(k).map(|s| s.into_owned())).collect()
}
impl<'a> Before<'a> {
    fn of(c: &mut HostCtx<'a>, ui: Val<'a>, game: Option<Val<'a>>, holds: Val<'a>) -> Option<Self> {
        (c.type_of(holds) == "function").then_some(())?;
        let mut records = vec![(0, ui, names(c, ui))];
        let mut own = vec![("soundCursor", None)];
        if let Some(game) = game {
            records.push((1, game, names(c, game)));
            own.push(("game", None));
        }
        for (name, id) in &mut own {
            let v = c.get(ui, name).ok()?;
            *id = c.object_id(v);
        }
        let (held, _) = Self::held(c, holds)?;
        Some(Self { records, own, held, holds })
    }
    /// What the script keeps outside its functions: first what it wrote down itself, then
    /// what calls returned.
    fn held(c: &mut HostCtx<'a>, holds: Val<'a>) -> Option<(Vec<Held>, Look<'a>)> {
        let lists = c.call(holds, Val::undefined(), &[]).ok()?;
        let mut look = Look::new(c)?;
        let mut out = vec![];
        // What calls returned goes first, so that a function in it is found there.
        for (i, functions) in [(1, false), (0, true)] {
            let list = c.get_index(lists, i).ok()?;
            for j in 0..c.array_len(list)? {
                let v = c.get_index(list, j as u32).ok()?;
                look.hold(c, v, functions, &mut out)?;
            }
        }
        Some((out, look))
    }
    /// Whether the handlers left everything as it was, apart from `commands`.
    fn unchanged(&self, c: &mut HostCtx<'a>, commands: Val<'a>, windows: Val<'a>) -> bool {
        let Some((held, mut look)) = Self::held(c, self.holds) else { return false };
        held == self.held
            && c.keys(windows).is_empty()
            && self.records.iter().all(|(which, object, keys)| {
                !c.is_frozen(*object)
                    && names(c, *object) == *keys
                    && keys.iter().all(|key| self.same(c, &mut look, *which, *object, key))
            })
            && look.apart(c, commands)
    }
    fn same(&self, c: &mut HostCtx<'a>, look: &mut Look<'a>, which: usize, object: Val<'a>, key: &str) -> bool {
        scope(|s| s.unread = Some(false));
        let v = c.get(object, key);
        let unread = scope(|s| s.unread.take()).flatten() == Some(true);
        let Ok(v) = v else { return false };
        if unread {
            return true;
        }
        if which == 0
            && let Some((_, id)) = self.own.iter().find(|(name, _)| *name == key)
        {
            return c.object_id(v) == *id;
        }
        if which == GAME
            && key == "state"
            && let Some((id, expected)) = scope(|s| {
                let keys = given_order(s.fields(STATE)).map(|(k, _)| k.clone()).collect::<Vec<_>>();
                s.parted.then_some((s.state, keys))
            })
            .flatten()
        {
            // The record that the engine made of it, with nothing added, left out or written.
            let mine = c.object_id(v);
            return mine == id
                && mine.is_some_and(|id| look.seen.insert(id))
                && !c.is_frozen(v)
                && names(c, v) == expected
                && expected.iter().all(|key| self.same(c, look, STATE, v, key));
        }
        // Re-entering a getter while looking inside a JS value can also
        // enter the scope. Release its borrow before that comparison.
        if (which == STATE || which == GAME && key == "state")
            && let Some(state) = scope(|s| s.live.clone()).flatten()
        {
            return if which == GAME {
                look.is(c, v, &state)
            } else {
                state.get(key).is_some_and(|value| look.is(c, v, value))
            };
        }
        let Some(value) = scope(|s| s.fields[which].get_mut(key).map(Value::take)).flatten() else { return false };
        let same = look.is(c, v, &value);
        scope(|s| s.fields[which].insert(key.to_owned(), value));
        same
    }
}

impl Rules {
    /// Run the handlers for the events in `ui`, then the view. Only the fields that they read
    /// become values of the script. `game` is a record of its own in `ui`, if it is one, and
    /// comes back. So is `state` in it. `last` is the tree of the frame before: what says the same is shared with it.
    /// `known` says that nothing changed that the last view read.
    pub fn show(
        &mut self,
        ui: Map<String, Value>,
        game: Option<Map<String, Value>>,
        last: &[Rc<Piece>],
        known: bool,
        budget: u32,
    ) -> Result<(ViewReply, Option<Map<String, Value>>)> {
        self.show_lent(ui, game, None, last, known, budget)
    }
    /// As in `show`, with an optional immutable value for the existing
    /// `game.state` key. Its slot in the returned map stays as supplied.
    pub fn show_lent(
        &mut self,
        ui: Map<String, Value>,
        game: Option<Map<String, Value>>,
        state: Option<&crate::Lent<Value>>,
        last: &[Rc<Piece>],
        known: bool,
        budget: u32,
    ) -> Result<(ViewReply, Option<Map<String, Value>>)> {
        let with_game = game.is_some();
        let (reply, given) = self.show_once([ui, game.unwrap_or_default()], with_game, state, last, known, budget);
        let (reply, [_, game]) = match (reply, given) {
            // A few built-ins, such as `structuredClone`, can't read a record whose fields wait
            // to be read. From then on this interface gets the state in one piece.
            (Err(e), Some((fields, true))) if e.to_string().contains(UNREADABLE) => {
                self.whole = true;
                self.machine = Some(super::Machine::start(&self.crew.module)?);
                let (reply, given) = self.show_once(fields, with_game, state, last, known, budget);
                (reply?, given.ok_or("nested UI VM evaluation")?.0)
            }
            (reply, given) => (reply?, given.ok_or("nested UI VM evaluation")?.0),
        };
        Ok((reply, with_game.then_some(game)))
    }
    /// Whether what a view read of the state counts as all of it.
    pub fn takes_state_whole(&self) -> bool {
        self.whole
    }
    /// Also gives back the fields, and whether the state was one of the records.
    #[allow(clippy::type_complexity)]
    fn show_once(
        &mut self,
        fields: [Map<String, Value>; 2],
        with_game: bool,
        state: Option<&crate::Lent<Value>>,
        last: &[Rc<Piece>],
        known: bool,
        budget: u32,
    ) -> (Result<ViewReply>, Option<([Map<String, Value>; 2], bool)>) {
        let mut l = limits();
        l.max_steps = Some(budget as u64);
        let events = fields[0].get("events").and_then(Value::as_array).is_some_and(|v| !v.is_empty());
        let _guard = match Guard::enter(fields, self.whole, state.cloned()) {
            Ok(guard) => guard,
            Err(e) => return (Err(e), None),
        };
        let reply = self.enter(&l, |c, entry| -> Result<_> {
            let f = c.get_root(entry).ok_or("missing gameplay module")?;
            let (ui, game) = Self::records(c, with_game)?;
            // With this mark handlers and view run one after the other, as the engine calls them.
            set(c, ui, "staged", Val::bool(true))?;
            let stage = c.call(f, Val::undefined(), &[ui, Val::bool(true)]).map_err(|e| c.format_val(e))?;
            let show = get(c, stage, "show")?;
            // An interface from before that has run them already.
            let staged = c.type_of(show) == "function";
            let mut out = ViewReply { settled: true, ..Default::default() };
            let mut room = usize::MAX;
            let mut detach = Detach::new(&mut room, "gameplay result overflow");
            let mut early = vec![];
            let mut next = Val::undefined();
            if events && !staged {
                out.settled = false;
            } else if events {
                let holds = get(c, stage, "held")?;
                let before = Before::of(c, ui, game, holds);
                let handle = get(c, stage, "handle")?;
                let gave = c.call(handle, Val::undefined(), &[]).map_err(|e| c.format_val(e))?;
                let (commands, windows) = (get(c, gave, "commands")?, get(c, gave, "windows")?);
                out.settled = before.is_some_and(|b| b.unchanged(c, commands, windows));
                if out.settled {
                    let path = PathNode { parent: None, seg: PathSeg::Key("commands") };
                    out.commands = detach.value(c, commands, 1, Some(&path))?;
                    if known {
                        return Ok(out);
                    }
                    if let Value::Array(list) = out.commands.take() {
                        early = list;
                    }
                    // What the handlers read does not count.
                    scope(|s| s.read = Default::default());
                    next = Self::records(c, with_game)?.0;
                }
            }
            let reply = if staged {
                c.call(show, Val::undefined(), &[next]).map_err(|e| c.format_val(e))?
            } else {
                stage
            };
            let tree = get(c, reply, "tree")?;
            let path = PathNode { parent: None, seg: PathSeg::Key("tree") };
            out.tree = Some(detach.pieces(c, tree, last, 1, Some(&path))?);
            for (key, place) in [
                ("state", &mut out.state),
                ("local", &mut out.local),
                ("commands", &mut out.commands),
                ("windows", &mut out.windows),
            ] {
                let v = get(c, reply, key)?;
                *place = detach.value(c, v, 1, Some(&PathNode { parent: None, seg: PathSeg::Key(key) }))?;
            }
            if let Value::Array(list) = &mut out.commands {
                // Commands of the view come with every run of it.
                out.settled &= list.is_empty();
                early.append(list);
                *list = early;
            }
            Ok(out)
        });
        let left = SCOPE.with(|cell| cell.borrow_mut().take());
        let Some(left) = left else { return (reply, None) };
        let parted = left.parted;
        let (fields, read) = left.given();
        let reply = reply.map(|mut reply| {
            self.invocations += u64::from(reply.tree.is_some());
            self.evaluated += 1;
            reply.read = read;
            reply
        });
        (reply, Some((fields, parted)))
    }
    fn records<'a>(c: &mut HostCtx<'a>, with_game: bool) -> Result<(Val<'a>, Option<Val<'a>>)> {
        let ui = record(c, 0)?;
        if !with_game {
            return Ok((ui, None));
        }
        let game = record(c, 1)?;
        set(c, ui, "game", game)?;
        Ok((ui, Some(game)))
    }
}
fn get<'a>(c: &mut HostCtx<'a>, v: Val<'a>, key: &str) -> Result<Val<'a>> {
    c.get(v, key).map_err(|e| c.format_val(e))
}
