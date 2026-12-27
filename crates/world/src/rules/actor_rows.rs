//! A single read of the SDK world actor map. Actor objects and their arrays
//! share two backing vectors. On a failed fast read, the ordinary JSON route
//! sees exactly these values, without calling a script getter a second time.
use super::{MAX_NESTING, PathNode, PathSeg, canonical_number};
use crate::Result;
use psychoscript::{HostCtx, Val};
use serde::de::{self, DeserializeOwned, IntoDeserializer, Visitor};
use serde_json::Value;
use std::ops::Range;

#[derive(Clone, Copy, Default)]
struct Span(usize, usize);
impl Span {
    fn range(self) -> Range<usize> {
        self.0..self.1
    }
}
#[derive(Clone, Copy, Default)]
enum Cell {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    Text(Span),
    List(Span),
    Object(Span),
}
#[derive(Default)]
pub(crate) struct Rows {
    names: String,
    items: Vec<(Span, Cell)>,
    root: Cell,
    special: bool,
}
struct Pending<'a, 'l> {
    raw: Vec<Val<'a>>,
    exact: bool,
    room: usize,
    limit: &'l str,
}
enum Fault {
    Raw(String),
    At(String, Vec<(Option<Span>, usize)>),
}
type Read<T> = std::result::Result<T, Fault>;
impl Fault {
    fn at(s: impl Into<String>) -> Self {
        Self::At(s.into(), vec![])
    }
    fn child(mut self, key: Option<Span>, i: usize) -> Self {
        if let Self::At(_, ref mut parts) = self {
            parts.push((key, i));
        }
        self
    }
    fn message(self, rows: &Rows, root: &PathNode<'_>) -> String {
        let (message, parts) = match self {
            Self::Raw(s) => return s,
            Self::At(s, p) => (s, p),
        };
        let mut path = root.format_path();
        for (key, i) in parts.into_iter().rev() {
            let seg = match key {
                Some(span) => PathSeg::Key(&rows.names[span.range()]),
                None => PathSeg::Index(i),
            };
            seg.append(&mut path);
        }
        format!("{message} at {path}")
    }
}
impl Pending<'_, '_> {
    fn charge(&mut self, n: usize) -> Read<()> {
        self.room = self.room.checked_sub(n).ok_or_else(|| Fault::at(self.limit))?;
        Ok(())
    }
}
impl Rows {
    fn text(&mut self, text: &str) -> Span {
        let start = self.names.len();
        self.names.push_str(text);
        Span(start, self.names.len())
    }
    // The caller has checked the type, depth and charge of the root.
    pub(super) fn read<'a>(
        c: &mut HostCtx<'a>,
        v: Val<'a>,
        exact: bool,
        room: &mut usize,
        limit: &str,
        depth: usize,
        path: &PathNode<'_>,
    ) -> Result<Self> {
        let mut rows = Self::default();
        let mut pending = Pending {
            raw: vec![],
            exact,
            room: *room,
            limit,
        };
        let made = rows.object(c, v, depth, &mut pending);
        *room = pending.room;
        rows.root = made.map_err(|e| e.message(&rows, path))?;
        Ok(rows)
    }
    #[inline(always)]
    fn field<'a>(
        &mut self,
        c: &mut HostCtx<'a>,
        v: Val<'a>,
        depth: usize,
        p: &mut Pending<'a, '_>,
    ) -> Read<Cell> {
        p.charge(8)?;
        if depth > MAX_NESTING {
            return Err(Fault::at(format!(
                "gameplay result is cyclic or nested deeper than {MAX_NESTING} levels"
            )));
        }
        if let Some(x) = v.as_f64() {
            if !x.is_finite() || x.abs() > 9.007199254740991e15 {
                return Err(Fault::at("invalid gameplay number"));
            }
            return Ok(Cell::Number(canonical_number(x, p.exact)));
        }
        if let Some(b) = v.as_bool() {
            return Ok(Cell::Bool(b));
        }
        if v.is_null() {
            return Ok(Cell::Null);
        }
        if let Some(text) = c.with_str(v, |s| {
            p.charge(s.len())?;
            Ok(Cell::Text(self.text(s)))
        }) {
            return text;
        }
        if let Some(n) = c.array_len(v) {
            return self.list(c, v, n, depth, p);
        }
        self.object(c, v, depth, p)
    }
    #[inline(never)]
    fn list<'a>(
        &mut self,
        c: &mut HostCtx<'a>,
        v: Val<'a>,
        n: usize,
        depth: usize,
        p: &mut Pending<'a, '_>,
    ) -> Read<Cell> {
        if n > 65536 {
            return Err(Fault::at("oversized gameplay list"));
        }
        let first = self.items.len();
        self.items.resize(first + n, Default::default());
        for i in 0..n {
            let item = c
                .get_index(v, i as u32)
                .map_err(|e| Fault::Raw(c.format_val(e)))?;
            self.items[first + i].1 = self.field(c, item, depth + 1, p).map_err(|e| e.child(None, i))?;
        }
        Ok(Cell::List(Span(first, first + n)))
    }
    #[inline(never)]
    fn object<'a>(
        &mut self,
        c: &mut HostCtx<'a>,
        v: Val<'a>,
        depth: usize,
        p: &mut Pending<'a, '_>,
    ) -> Read<Cell> {
        if c.type_of(v) != "object" {
            return Err(Fault::at(format!("gameplay output contains {}", c.type_of(v))));
        }
        let base = p.raw.len();
        let first = self.items.len();
        // As in Detach::record all the direct getters run before the children.
        let mut over = false;
        if let Err(e) = c.for_each_own(v, |key, value| {
            if p.raw.len() - base >= 65536 {
                over = true;
                return Err(Val::undefined());
            }
            // serde_json reserves some field names for special maps. Keep
            // those on the regular route regardless of Cargo feature flags.
            self.special |= key.starts_with("$serde_json");
            let span = self.text(key);
            self.items.push((span, Cell::Null));
            p.raw.push(value);
            Ok(())
        }) {
            return Err(if over {
                Fault::at("oversized gameplay record")
            } else {
                Fault::Raw(c.format_val(e))
            });
        }
        let end = self.items.len();
        for i in first..end {
            let key = self.items[i].0;
            if key.1 - key.0 > 128 || &self.names[key.range()] == "__proto__" {
                return Err(Fault::at("invalid result field name"));
            }
            p.charge(key.1 - key.0)?;
            self.items[i].1 = self
                .field(c, p.raw[base + (i - first)], depth + 1, p)
                .map_err(|e| e.child(Some(key), 0))?;
        }
        p.raw.truncate(base);
        Ok(Cell::Object(Span(first, end)))
    }
    pub(crate) fn json(&self) -> Value {
        Node(self, self.root).json()
    }
    pub(crate) fn direct<T: DeserializeOwned>(
        &self,
    ) -> Option<(Value, std::collections::BTreeMap<String, T>)> {
        if self.special {
            return None;
        }
        let Cell::Object(actors) = self.root else {
            return None;
        };
        let mut checked = serde_json::Map::with_capacity(actors.1 - actors.0);
        let mut changes = std::collections::BTreeMap::new();
        for &(name, cell) in &self.items[actors.range()] {
            if !matches!(cell, Cell::Object(_)) {
                return None;
            }
            let key = &self.names[name.range()];
            let change = T::deserialize(Node(self, cell)).ok()?;
            let old = checked.insert(key.to_owned(), Value::Object(serde_json::Map::new()));
            if old.is_some() {
                return None;
            }
            changes.insert(key.to_owned(), change);
        }
        Some((Value::Object(checked), changes))
    }
}
#[derive(Copy, Clone)]
struct Node<'a>(&'a Rows, Cell);
impl Node<'_> {
    fn json(self) -> Value {
        let rows = self.0;
        match self.1 {
            Cell::Null => Value::Null,
            Cell::Bool(b) => Value::Bool(b),
            Cell::Number(y) => {
                if y.fract() == 0. {
                    Value::from(y as i64)
                } else {
                    Value::from(y)
                }
            }
            Cell::Text(span) => Value::String(rows.names[span.range()].to_owned()),
            Cell::List(span) => Value::Array(
                rows.items[span.range()]
                    .iter()
                    .map(|&(_, cell)| Node(rows, cell).json())
                    .collect(),
            ),
            Cell::Object(span) => Value::Object(
                rows.items[span.range()]
                    .iter()
                    .map(|&(name, cell)| (rows.names[name.range()].to_owned(), Node(rows, cell).json()))
                    .collect(),
            ),
        }
    }
}
impl<'de> IntoDeserializer<'de, serde_json::Error> for Node<'de> {
    type Deserializer = Self;
    fn into_deserializer(self) -> Self {
        self
    }
}
impl<'de> de::Deserializer<'de> for Node<'de> {
    type Error = serde_json::Error;
    fn deserialize_any<V: Visitor<'de>>(self, v: V) -> serde_json::Result<V::Value> {
        let rows = self.0;
        match self.1 {
            Cell::Null => v.visit_unit(),
            Cell::Bool(b) => v.visit_bool(b),
            Cell::Number(y) => {
                if y.fract() != 0. {
                    v.visit_f64(y)
                } else if y < 0. {
                    v.visit_i64(y as i64)
                } else {
                    v.visit_u64(y as u64)
                }
            }
            Cell::Text(span) => v.visit_str(&rows.names[span.range()]),
            Cell::List(span) => de::value::SeqDeserializer::new(
                rows.items[span.range()]
                    .iter()
                    .map(|&(_, child)| Node(rows, child)),
            )
            .deserialize_any(v),
            Cell::Object(span) => de::value::MapDeserializer::new(
                rows.items[span.range()]
                    .iter()
                    .map(|&(name, child)| (&rows.names[name.range()], Node(rows, child))),
            )
            .deserialize_any(v),
        }
    }
    fn deserialize_option<V: Visitor<'de>>(self, v: V) -> serde_json::Result<V::Value> {
        if matches!(self.1, Cell::Null) {
            v.visit_none()
        } else {
            v.visit_some(self)
        }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        v: V,
    ) -> serde_json::Result<V::Value> {
        v.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        v: V,
    ) -> serde_json::Result<V::Value> {
        self.json().deserialize_enum(name, variants, v)
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}
