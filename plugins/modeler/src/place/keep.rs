//! Tell what a person set in a scene from what an earlier build wrote there.
//! A value that is still as an old draft had it follows the recipe. Any other
//! is somebody's, and stays.
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// A value that stays although the recipe has another now.
pub struct Kept {
    /// Such as `mass` or `kind.limits`.
    pub what: String,
    pub has: Value,
    pub gives: Value,
}

/// Equal but for rounding to 32 bits.
pub fn alike(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| alike(a, b)),
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|b| alike(v, b))),
        (Value::Number(x), Value::Number(y)) => {
            if x.is_f64() || y.is_f64() {
                let (x, y) = (x.as_f64().unwrap_or(0.), y.as_f64().unwrap_or(0.));
                (x - y).abs() <= 2e-6 * x.abs().max(y.abs()).max(1.)
            } else {
                x == y
            }
        }
        _ => a == b,
    }
}
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => alike(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}
/// Look into two objects field by field, unless they are of different kinds. A
/// shape is one thing: half of one and half of another is neither.
fn fields<'a>(what: &str, a: Option<&'a Value>, b: Option<&'a Value>) -> Option<(&'a Map<String, Value>, &'a Map<String, Value>)> {
    let (a, b) = (a?.as_object()?, b?.as_object()?);
    (what != "shape" && a.get("type") == b.get("type")).then_some((a, b))
}
fn inner(what: &str, key: &str) -> String {
    if what.is_empty() { key.to_owned() } else { format!("{what}.{key}") }
}

/// The scene's value, with everything that nobody touched taken from `new`.
/// Each of `olds` is a draft that may have written it.
pub fn keep(scene: &Value, olds: &[&Value], new: &Value, kept: &mut Vec<Kept>) -> Value {
    let olds: Vec<Option<&Value>> = olds.iter().map(|o| Some(*o)).collect();
    one("", Some(scene), &olds, Some(new), kept).unwrap_or_default()
}
fn one(what: &str, scene: Option<&Value>, olds: &[Option<&Value>], new: Option<&Value>, kept: &mut Vec<Kept>) -> Option<Value> {
    if same(scene, new) {
        return scene.cloned();
    }
    if olds.iter().any(|o| same(*o, scene)) {
        return new.cloned();
    }
    if let Some((a, b)) = fields(what, scene, new) {
        let mut out = Map::new();
        for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
            let olds: Vec<Option<&Value>> = olds.iter().map(|o| o.and_then(|o| o.get(key))).collect();
            if let Some(v) = one(&inner(what, key), a.get(key), &olds, b.get(key), kept) {
                out.insert(key.clone(), v);
            }
        }
        return Some(Value::Object(out));
    }
    if !olds.iter().any(|o| same(*o, new)) {
        kept.push(Kept { what: what.to_owned(), has: scene.cloned().unwrap_or_default(), gives: new.cloned().unwrap_or_default() });
    }
    scene.cloned()
}

/// Before two people's scenes are joined: what a build wrote on one side says
/// nothing, so it becomes what the scene had when they parted.
pub fn forget(side: &Value, drafts: &[&Value], base: &Value, before: &[&Value]) -> Value {
    fn go<'a>(what: &str, side: Option<&Value>, drafts: &[Option<&'a Value>], base: Option<&Value>, before: &[Option<&'a Value>]) -> Option<Value> {
        if same(side, base) || drafts.iter().any(|d| same(*d, side)) && before.iter().any(|d| same(*d, base)) {
            return base.cloned();
        }
        let Some((a, b)) = fields(what, side, base) else { return side.cloned() };
        let mut out = Map::new();
        for key in a.keys().chain(b.keys()).collect::<BTreeSet<_>>() {
            let of = |all: &[Option<&'a Value>]| -> Vec<Option<&'a Value>> { all.iter().map(|d| d.and_then(|d| d.get(key))).collect() };
            let (drafts, before) = (of(drafts), of(before));
            if let Some(v) = go(&inner(what, key), a.get(key), &drafts, b.get(key), &before) {
                out.insert(key.clone(), v);
            }
        }
        Some(Value::Object(out))
    }
    let drafts: Vec<_> = drafts.iter().map(|d| Some(*d)).collect();
    let before: Vec<_> = before.iter().map(|d| Some(*d)).collect();
    go("", Some(side), &drafts, Some(base), &before).unwrap_or_default()
}

/// JSON with numbers as short as 32 bits allow, as people write them.
fn plain(v: &Value) -> String {
    match v {
        Value::Number(n) if n.is_f64() => (n.as_f64().unwrap_or(0.) as f32).to_string(),
        Value::Array(a) => format!("[{}]", a.iter().map(plain).collect::<Vec<_>>().join(", ")),
        v => v.to_string(),
    }
}
/// A short sentence about what stayed. `written` is what the recipe gives, so
/// that nothing is said about fields it has no say in.
pub fn tell(name: &str, kept: &[Kept], written: &Value) -> Option<String> {
    let short = |v: &Value| Some(plain(v)).filter(|t| t.len() <= 48);
    let rows: Vec<String> = kept
        .iter()
        .filter(|k| k.what.is_empty() || written.pointer(&format!("/{}", k.what.replace('.', "/"))).is_some())
        .map(|k| {
            let what = k.what.strip_prefix("kind.").unwrap_or(&k.what);
            match (short(&k.has), short(&k.gives)) {
                (Some(has), Some(gives)) => format!("{what} {has} (the recipe now gives {gives})"),
                _ => format!("its {what} (the recipe now has another)"),
            }
        })
        .collect();
    (!rows.is_empty()).then(|| format!("`{name}` keeps what was set in the scene: {}.", rows.join(", ")))
}
