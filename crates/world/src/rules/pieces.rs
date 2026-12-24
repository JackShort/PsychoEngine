//! What a view returned, read against what it returned before. An element that says the same
//! stays the same `Rc`, so nobody has to copy or compare it again.
use super::{Detach, MAX_NESTING, PathNode, PathSeg, canonical_number};
use crate::Result;
use psychoscript::{HostCtx, Val};
use serde_json::Value;
use std::rc::Rc;

/// One element of an interface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    /// `None` for a value that is no element.
    pub tag: Option<String>,
    /// Such a value stands for nothing: `null` or `false`.
    pub nothing: bool,
    pub props: Rc<Value>,
    pub text: String,
    /// The inline parts of a text, if it has any.
    pub runs: Value,
    pub source: Option<String>,
    pub children: Vec<Rc<Piece>>,
}
impl Piece {
    pub fn of(value: &Value) -> Self {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        Self {
            tag: text("tag"),
            nothing: value.is_null() || value == false,
            props: Rc::new(value["props"].clone()),
            text: text("text").unwrap_or_default(),
            runs: value["runs"].clone(),
            source: text("source"),
            children: value["children"].as_array().into_iter().flatten().map(|v| Rc::new(Self::of(v))).collect(),
        }
    }
    /// The one from before, if it is the same.
    pub fn kept(self, old: Option<&Rc<Self>>) -> Rc<Self> {
        match old {
            Some(old) if **old == self => old.clone(),
            _ => Rc::new(self),
        }
    }
}
impl<'a> Detach<'a, '_> {
    /// The elements in a list. Each is compared with the one that had its place.
    pub(super) fn pieces(
        &mut self,
        c: &mut HostCtx<'a>,
        list: Val<'a>,
        old: &[Rc<Piece>],
        depth: usize,
        path: Option<&PathNode<'_>>,
    ) -> Result<Vec<Rc<Piece>>> {
        let Some(n) = c.array_len(list).filter(|n| *n <= 65_536 && depth <= MAX_NESTING) else {
            // Says what is wrong. What is no list holds no elements.
            let value = self.value(c, list, depth, path)?;
            return Ok(Piece::of(&serde_json::json!({ "children": value })).children);
        };
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let v = c.get_index(list, i as u32).map_err(|e| c.format_val(e))?;
            let path = PathNode { parent: path, seg: PathSeg::Index(i) };
            out.push(self.piece(c, v, old.get(i), depth + 1, &path)?);
        }
        Ok(out)
    }
    fn piece(
        &mut self,
        c: &mut HostCtx<'a>,
        v: Val<'a>,
        old: Option<&Rc<Piece>>,
        depth: usize,
        path: &PathNode<'_>,
    ) -> Result<Rc<Piece>> {
        const FIELDS: [&str; 6] = ["tag", "props", "children", "text", "runs", "source"];
        let mut fields = [None; FIELDS.len()];
        let mut more = v.is_null() || c.type_of(v) != "object" || c.is_array(v) || depth >= MAX_NESTING;
        if !more {
            let read = c.for_each_own(v, |key, field| {
                match FIELDS.iter().position(|k| *k == key) {
                    Some(i) => fields[i] = Some(field),
                    None => more = true,
                }
                Ok(())
            });
            read.map_err(|e| c.format_val(e))?;
        }
        if more {
            // Nothing of the kind that `__jsx` makes.
            return Ok(Piece::of(&self.value(c, v, depth, Some(path))?).kept(old));
        }
        let [tag, props, children, text, runs, source] = fields;
        let at = |key| PathNode { parent: Some(path), seg: PathSeg::Key(key) };
        let mut same = old.is_some();
        let before = old.map(|old| &**old);
        let mut words = |this: &mut Self, c: &mut HostCtx<'a>, v: Option<Val<'a>>, key, was: Option<&Option<String>>| {
            let Some(v) = v else {
                same &= was.is_some_and(Option::is_none);
                return Ok(None);
            };
            if let Some(Some(was)) = was
                && c.with_str(v, |s| s == was) == Some(true)
            {
                return Ok(Some(was.clone()));
            }
            same = false;
            match this.value(c, v, depth + 1, Some(&at(key)))? {
                Value::String(s) => Ok::<_, String>(Some(s)),
                _ => Ok(None),
            }
        };
        let tag = words(self, c, tag, "tag", before.map(|b| &b.tag))?;
        let source = words(self, c, source, "source", before.map(|b| &b.source))?;
        let text = match (text, before) {
            (Some(v), Some(b)) if c.with_str(v, |s| s == b.text) == Some(true) => b.text.clone(),
            (Some(v), _) => {
                same = false;
                self.value(c, v, depth + 1, Some(&at("text")))?.as_str().unwrap_or("").to_owned()
            }
            (None, b) => {
                same &= b.is_some_and(|b| b.text.is_empty());
                String::new()
            }
        };
        let mut part = |this: &mut Self, c: &mut HostCtx<'a>, v: Option<Val<'a>>, key, was: Option<&Value>| match (v, was) {
            (Some(v), Some(was)) if this.same(c, v, was) => Ok(None),
            (None, Some(Value::Null)) => Ok(None),
            (Some(v), _) => {
                same = false;
                this.value(c, v, depth + 1, Some(&at(key))).map(Some)
            }
            (None, _) => {
                same = false;
                Ok::<_, String>(Some(Value::Null))
            }
        };
        let props = part(self, c, props, "props", before.map(|b| &*b.props))?;
        let runs = part(self, c, runs, "runs", before.map(|b| &b.runs))?;
        let was = before.map_or(&[][..], |b| &b.children);
        let children = match children {
            Some(list) => self.pieces(c, list, was, depth + 1, Some(&at("children")))?,
            None => vec![],
        };
        same &= children.len() == was.len() && children.iter().zip(was).all(|(a, b)| Rc::ptr_eq(a, b));
        if let Some(old) = old.filter(|_| same) {
            return Ok(old.clone());
        }
        Ok(Rc::new(Piece {
            tag,
            nothing: false,
            props: props.map_or_else(|| before.unwrap().props.clone(), Rc::new),
            text,
            runs: runs.unwrap_or_else(|| before.unwrap().runs.clone()),
            source,
            children,
        }))
    }
    /// Whether `value` would read as `old`. It may say no when in doubt.
    fn same(&mut self, c: &mut HostCtx<'a>, v: Val<'a>, old: &Value) -> bool {
        if let Some(x) = v.as_f64() {
            let y = canonical_number(x, self.preserve_f32);
            return x.is_finite()
                && x.abs() <= 9.007199254740991e15
                && if y.fract() == 0. { old.as_i64() == Some(y as i64) } else { old.as_f64() == Some(y) };
        }
        match old {
            Value::Null => v.is_null(),
            Value::Bool(b) => v.as_bool() == Some(*b),
            Value::Number(_) => false,
            Value::String(s) => c.with_str(v, |text| text == s) == Some(true),
            Value::Array(list) => {
                c.array_len(v) == Some(list.len())
                    && list.iter().enumerate().all(|(i, old)| {
                        c.get_index(v, i as u32).is_ok_and(|v| self.same(c, v, old))
                    })
            }
            Value::Object(fields) => {
                if v.is_null() || c.type_of(v) != "object" || c.is_array(v) {
                    return false;
                }
                // Most records have few fields, and in the same order.
                let mut few = [None; 12];
                let mut many = vec![];
                let (mut n, mut next) = (0, fields.iter());
                let read = c.for_each_own(v, |key, field| {
                    let old = match next.next() {
                        Some((k, old)) if k == key => Some(old),
                        _ => fields.get(key),
                    };
                    let pair = (field, old.ok_or(Val::undefined())?);
                    match few.get_mut(n) {
                        Some(place) => *place = Some(pair),
                        None => many.push(pair),
                    }
                    n += 1;
                    Ok(())
                });
                read.is_ok()
                    && n == fields.len()
                    && few.into_iter().flatten().chain(many).all(|(v, old)| self.same(c, v, old))
            }
        }
    }
}
