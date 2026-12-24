//! Rust data as values of a script, without JSON in between.
//!
//! [`value`] gives what [`super::component`] gives for the JSON of the same data: the same fields
//! in the same order, numbers as the same doubles, and null for a NaN or an infinite number.
use super::{MAX_NESTING, set};
use psychoscript::{HostCtx, Val};
use serde::ser::{self, Serialize};

/// The actors of a frame, and its contacts. They are written when the script's call is made, not
/// before.
#[doc(hidden)]
pub trait FrameActors {
    fn contacts(&self) -> &[crate::physics::ContactEvent];
    fn json(&self) -> crate::Result<serde_json::Value>;
    fn write<'a>(&self, c: &mut HostCtx<'a>, depth: usize) -> crate::Result<Val<'a>>;
}

#[derive(Debug)]
pub(crate) struct Fault(String);
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Fault {}
impl ser::Error for Fault {
    fn custom<T: std::fmt::Display>(m: T) -> Self {
        Self(m.to_string())
    }
}
impl From<String> for Fault {
    fn from(m: String) -> Self {
        Self(m)
    }
}
type Made<T> = std::result::Result<T, Fault>;

pub(crate) fn value<'a, T: Serialize + ?Sized>(
    c: &mut HostCtx<'a>,
    v: &T,
    depth: usize,
) -> crate::Result<Val<'a>> {
    v.serialize(Writer { c, depth }).map_err(|e| e.0)
}

/// What becomes of a field.
pub(crate) enum Take<'i> {
    Own,
    Json(&'i serde_json::Value),
    Numbers(&'i [f32]),
    Nothing,
}

/// Add the fields of a struct to an object, whose values are at `depth`.
pub(crate) fn fields<'a, 'i, T: Serialize>(
    c: &mut HostCtx<'a>,
    object: Val<'a>,
    v: &T,
    depth: usize,
    take: &'i dyn Fn(&'static str) -> Take<'i>,
) -> crate::Result<()> {
    v.serialize(Fields {
        c,
        object,
        depth,
        take,
    })
    .map_err(|e| e.0)
}

struct Writer<'c, 'a> {
    c: &'c mut HostCtx<'a>,
    depth: usize,
}

pub(crate) struct List<'c, 'a> {
    c: &'c mut HostCtx<'a>,
    depth: usize,
    few: [Val<'a>; 8],
    count: usize,
    many: Option<Val<'a>>,
    /// The object of an enum's variant with its name.
    within: Option<(Val<'a>, &'static str)>,
}
impl<'a> List<'_, 'a> {
    fn add<T: Serialize + ?Sized>(&mut self, v: &T) -> Made<()> {
        let v = v.serialize(Writer {
            c: self.c,
            depth: self.depth,
        })?;
        if let Some(list) = self.many {
            return self.push(list, v);
        }
        if self.count == self.few.len() {
            let list = self.c.array_with_capacity(self.few.len() * 2);
            for v in self.few {
                self.push(list, v)?;
            }
            self.many = Some(list);
            return self.push(list, v);
        }
        self.few[self.count] = v;
        self.count += 1;
        Ok(())
    }
    fn push(&mut self, list: Val<'a>, v: Val<'a>) -> Made<()> {
        self.c
            .array_push(list, v)
            .map(drop)
            .map_err(|e| Fault(self.c.format_val(e)))
    }
    fn done(self) -> Made<Val<'a>> {
        let list = match self.many {
            Some(list) => list,
            None => self.c.array(&self.few[..self.count]),
        };
        wrapped(self.c, self.within, list)
    }
}

pub(crate) struct Object<'c, 'a> {
    c: &'c mut HostCtx<'a>,
    depth: usize,
    object: Val<'a>,
    key: String,
    within: Option<(Val<'a>, &'static str)>,
}
impl Object<'_, '_> {
    fn add<T: Serialize + ?Sized>(&mut self, key: &str, v: &T) -> Made<()> {
        let v = v.serialize(Writer {
            c: self.c,
            depth: self.depth,
        })?;
        Ok(set(self.c, self.object, key, v)?)
    }
}
fn wrapped<'a>(c: &mut HostCtx<'a>, within: Option<(Val<'a>, &str)>, v: Val<'a>) -> Made<Val<'a>> {
    match within {
        Some((object, name)) => {
            set(c, object, name, v)?;
            Ok(object)
        }
        None => Ok(v),
    }
}

impl<'c, 'a> Writer<'c, 'a> {
    fn check(&self) -> Made<()> {
        if self.depth > MAX_NESTING {
            return Err(Fault(format!(
                "script input is nested deeper than {MAX_NESTING} levels"
            )));
        }
        Ok(())
    }
    fn leaf(self, v: Val<'a>) -> Made<Val<'a>> {
        self.check().map(|()| v)
    }
    fn list(self, within: Option<(Val<'a>, &'static str)>) -> Made<List<'c, 'a>> {
        self.check()?;
        Ok(List {
            c: self.c,
            depth: self.depth + 1,
            few: [Val::undefined(); 8],
            count: 0,
            many: None,
            within,
        })
    }
    fn object(self, size: usize, within: Option<(Val<'a>, &'static str)>) -> Made<Object<'c, 'a>> {
        self.check()?;
        let object = self.c.object_with_capacity(size);
        Ok(Object {
            c: self.c,
            depth: self.depth + 1,
            object,
            key: String::new(),
            within,
        })
    }
    /// A variant with content is an object with the variant's name as its only field.
    fn variant(self, name: &'static str) -> Made<(Self, Option<(Val<'a>, &'static str)>)> {
        self.check()?;
        let object = self.c.object_with_capacity(1);
        Ok((
            Self {
                c: self.c,
                depth: self.depth + 1,
            },
            Some((object, name)),
        ))
    }
}

macro_rules! numbers {
    ($($name:ident $kind:ty),*) => {$(
        fn $name(self, v: $kind) -> Made<Val<'a>> {
            self.leaf(Val::num(v as f64))
        }
    )*};
}
impl<'c, 'a> ser::Serializer for Writer<'c, 'a> {
    type Ok = Val<'a>;
    type Error = Fault;
    type SerializeSeq = List<'c, 'a>;
    type SerializeTuple = List<'c, 'a>;
    type SerializeTupleStruct = List<'c, 'a>;
    type SerializeTupleVariant = List<'c, 'a>;
    type SerializeMap = Object<'c, 'a>;
    type SerializeStruct = Object<'c, 'a>;
    type SerializeStructVariant = Object<'c, 'a>;

    numbers!(serialize_i8 i8, serialize_i16 i16, serialize_i32 i32, serialize_i64 i64,
             serialize_u8 u8, serialize_u16 u16, serialize_u32 u32, serialize_u64 u64);
    fn serialize_f32(self, v: f32) -> Made<Val<'a>> {
        self.serialize_f64(f64::from(v))
    }
    fn serialize_f64(self, v: f64) -> Made<Val<'a>> {
        self.leaf(if v.is_finite() {
            Val::num(v)
        } else {
            Val::null()
        })
    }
    fn serialize_bool(self, v: bool) -> Made<Val<'a>> {
        self.leaf(Val::bool(v))
    }
    fn serialize_char(self, v: char) -> Made<Val<'a>> {
        self.serialize_str(v.encode_utf8(&mut [0; 4]))
    }
    fn serialize_str(self, v: &str) -> Made<Val<'a>> {
        self.check()?;
        Ok(self.c.string(v))
    }
    fn serialize_bytes(self, v: &[u8]) -> Made<Val<'a>> {
        v.serialize(self)
    }
    fn serialize_none(self) -> Made<Val<'a>> {
        self.serialize_unit()
    }
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Made<Val<'a>> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> Made<Val<'a>> {
        self.leaf(Val::null())
    }
    fn serialize_unit_struct(self, _: &'static str) -> Made<Val<'a>> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(self, _: &'static str, _: u32, name: &'static str) -> Made<Val<'a>> {
        self.serialize_str(name)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        v: &T,
    ) -> Made<Val<'a>> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        v: &T,
    ) -> Made<Val<'a>> {
        let mut object = self.object(1, None)?;
        object.add(name, v)?;
        Ok(object.object)
    }
    fn serialize_seq(self, _: Option<usize>) -> Made<List<'c, 'a>> {
        self.list(None)
    }
    fn serialize_tuple(self, _: usize) -> Made<List<'c, 'a>> {
        self.list(None)
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Made<List<'c, 'a>> {
        self.list(None)
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        _: usize,
    ) -> Made<List<'c, 'a>> {
        let (inner, within) = self.variant(name)?;
        inner.list(within)
    }
    fn serialize_map(self, size: Option<usize>) -> Made<Object<'c, 'a>> {
        self.object(size.unwrap_or(0), None)
    }
    fn serialize_struct(self, name: &'static str, size: usize) -> Made<Object<'c, 'a>> {
        // Raw JSON text would need a parser. Nothing that a script sees holds any.
        if name.starts_with("$serde_json") {
            return Err(Fault(format!("{name} has no value for a script")));
        }
        self.object(size, None)
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        name: &'static str,
        size: usize,
    ) -> Made<Object<'c, 'a>> {
        let (inner, within) = self.variant(name)?;
        inner.object(size, within)
    }
}

macro_rules! lists {
    ($($part:ident $add:ident),*) => {$(
        impl<'a> ser::$part for List<'_, 'a> {
            type Ok = Val<'a>;
            type Error = Fault;
            fn $add<T: Serialize + ?Sized>(&mut self, v: &T) -> Made<()> {
                self.add(v)
            }
            fn end(self) -> Made<Val<'a>> {
                self.done()
            }
        }
    )*};
}
lists!(SerializeSeq serialize_element, SerializeTuple serialize_element,
       SerializeTupleStruct serialize_field, SerializeTupleVariant serialize_field);

macro_rules! objects {
    ($($part:ident),*) => {$(
        impl<'a> ser::$part for Object<'_, 'a> {
            type Ok = Val<'a>;
            type Error = Fault;
            fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Made<()> {
                self.add(key, v)
            }
            fn end(self) -> Made<Val<'a>> {
                wrapped(self.c, self.within, self.object)
            }
        }
    )*};
}
objects!(SerializeStruct, SerializeStructVariant);
impl<'a> ser::SerializeMap for Object<'_, 'a> {
    type Ok = Val<'a>;
    type Error = Fault;
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Made<()> {
        // JSON has rules for keys that are no strings. Let it apply them.
        self.key = match serde_json::to_value(key).map_err(|e| Fault(e.to_string()))? {
            serde_json::Value::String(s) => s,
            v @ (serde_json::Value::Number(_) | serde_json::Value::Bool(_)) => v.to_string(),
            _ => return Err(Fault("key must be a string".into())),
        };
        if self.key == "__proto__" {
            return Err(Fault("invalid component key".into()));
        }
        Ok(())
    }
    fn serialize_value<T: Serialize + ?Sized>(&mut self, v: &T) -> Made<()> {
        let key = std::mem::take(&mut self.key);
        self.add(&key, v)
    }
    fn end(self) -> Made<Val<'a>> {
        wrapped(self.c, self.within, self.object)
    }
}

struct Fields<'c, 'a, 'i> {
    c: &'c mut HostCtx<'a>,
    object: Val<'a>,
    depth: usize,
    take: &'i dyn Fn(&'static str) -> Take<'i>,
}
impl ser::SerializeStruct for Fields<'_, '_, '_> {
    type Ok = ();
    type Error = Fault;
    fn serialize_field<T: Serialize + ?Sized>(&mut self, key: &'static str, v: &T) -> Made<()> {
        let v = match (self.take)(key) {
            Take::Nothing => return Ok(()),
            Take::Json(v) => super::component(self.c, v, self.depth)?,
            Take::Numbers(v) => v.serialize(Writer {
                c: self.c,
                depth: self.depth,
            })?,
            Take::Own => v.serialize(Writer {
                c: self.c,
                depth: self.depth,
            })?,
        };
        Ok(set(self.c, self.object, key, v)?)
    }
    fn end(self) -> Made<()> {
        Ok(())
    }
}
macro_rules! only_structs {
    ($($name:ident($($arg:ty),*)),*) => {$(
        fn $name(self, $(_: $arg),*) -> Made<()> {
            Err(Fault("only a struct has fields".into()))
        }
    )*};
}
impl ser::Serializer for Fields<'_, '_, '_> {
    type Ok = ();
    type Error = Fault;
    type SerializeSeq = ser::Impossible<(), Fault>;
    type SerializeTuple = ser::Impossible<(), Fault>;
    type SerializeTupleStruct = ser::Impossible<(), Fault>;
    type SerializeTupleVariant = ser::Impossible<(), Fault>;
    type SerializeMap = ser::Impossible<(), Fault>;
    type SerializeStruct = Self;
    type SerializeStructVariant = ser::Impossible<(), Fault>;
    fn serialize_struct(self, _: &'static str, _: usize) -> Made<Self> {
        Ok(self)
    }
    only_structs!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char),
        serialize_str(&str),
        serialize_bytes(&[u8]),
        serialize_none(),
        serialize_unit(),
        serialize_unit_struct(&'static str),
        serialize_unit_variant(&'static str, u32, &'static str)
    );
    fn serialize_some<T: Serialize + ?Sized>(self, v: &T) -> Made<()> {
        v.serialize(self)
    }
    fn serialize_newtype_struct<T: Serialize + ?Sized>(self, _: &'static str, v: &T) -> Made<()> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Made<()> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_seq(self, _: Option<usize>) -> Made<Self::SerializeSeq> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_tuple(self, _: usize) -> Made<Self::SerializeTuple> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Made<Self::SerializeTupleStruct> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Made<Self::SerializeTupleVariant> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_map(self, _: Option<usize>) -> Made<Self::SerializeMap> {
        Err(Fault("only a struct has fields".into()))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> Made<Self::SerializeStructVariant> {
        Err(Fault("only a struct has fields".into()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde::Serialize;
    use serde_json::json;
    use std::collections::BTreeMap;

    /// Whether a script could tell two values apart: by type, bits of a number, text, or the names
    /// and order of fields.
    pub(crate) fn same<'a>(c: &mut HostCtx<'a>, a: Val<'a>, b: Val<'a>, at: &str) {
        assert_eq!(
            (c.type_of(a), c.is_array(a), a.is_null()),
            (c.type_of(b), c.is_array(b), b.is_null()),
            "{at}"
        );
        assert_eq!(
            a.as_f64().map(f64::to_bits),
            b.as_f64().map(f64::to_bits),
            "{at}"
        );
        assert_eq!((a.as_bool(), c.text(a)), (b.as_bool(), c.text(b)), "{at}");
        if c.type_of(a) != "object" || a.is_null() {
            return;
        }
        assert_eq!(c.array_len(a), c.array_len(b), "{at}");
        let names = |c: &mut HostCtx<'a>, v| {
            c.keys(v)
                .into_iter()
                .map(|k| c.text(k).unwrap().into_owned())
                .collect::<Vec<_>>()
        };
        let keys = names(c, a);
        assert_eq!(keys, names(c, b), "{at}");
        for key in keys {
            let [x, y] = [a, b].map(|v| c.get(v, &key).unwrap_or_else(|_| panic!("{at}.{key}")));
            same(c, x, y, &format!("{at}.{key}"));
        }
    }

    #[derive(Serialize)]
    struct Unit;
    #[derive(Serialize)]
    struct Pair(i8, f32);
    #[derive(Serialize)]
    enum Kind {
        Plain,
        One(f32),
        Two(u8, bool),
        Named { a: Option<i64> },
    }
    #[derive(Serialize)]
    #[serde(tag = "type", rename_all = "camelCase")]
    enum Tagged {
        BigWheel { radius: f32 },
    }
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct All {
        numbers: (u8, i16, u32, i64, u64, f32, f64),
        extremes: [f64; 9],
        singles: Vec<f32>,
        text: (char, &'static str, String),
        none: Option<u8>,
        some: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        absent: Option<u8>,
        kinds: Vec<Kind>,
        tagged: Tagged,
        pair: Pair,
        unit: Unit,
        by_number: BTreeMap<u32, f32>,
        by_name: BTreeMap<String, [f32; 3]>,
        value: serde_json::Value,
        lists: Vec<Vec<usize>>,
    }

    #[test]
    fn a_script_cannot_tell_a_value_from_its_json() {
        let all = All {
            numbers: (255, -300, u32::MAX, i64::MIN, u64::MAX, 0.1, 0.1),
            extremes: [
                -0.,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::MIN_POSITIVE,
                5e-324,
                1e300,
                1.,
                -1.5,
            ],
            singles: vec![-0., f32::NAN, 1. / 3., f32::MAX, f32::MIN_POSITIVE],
            text: ('é', "a\"b\\\n\u{0}", "𝄞".into()),
            none: None,
            some: Some(true),
            absent: None,
            kinds: vec![
                Kind::Plain,
                Kind::One(f32::INFINITY),
                Kind::Two(3, false),
                Kind::Named { a: None },
            ],
            tagged: Tagged::BigWheel { radius: 0.35 },
            pair: Pair(-1, 2.5),
            unit: Unit,
            by_number: [(10, 1.), (2, 2.)].into(),
            by_name: [
                ("b".into(), [1.; 3]),
                ("10".into(), [0.; 3]),
                ("a".into(), [-0.; 3]),
            ]
            .into(),
            value: json!({"z": [1, -2, 0.5, null], "a": {"2": true, "1": "x"}}),
            lists: (0..12).map(|n| (0..n).collect()).collect(),
        };
        let code = super::super::cook_rules("return {step(f){return {}}}").unwrap();
        let mut rules = super::super::Rules::new(&code).unwrap();
        rules.in_script(|c| {
            let old = super::super::component(c, &serde_json::to_value(&all).unwrap(), 0)?;
            let new = value(c, &all, 0)?;
            same(c, old, new, "all");
            let filled = c.object_with_capacity(0);
            fields(c, filled, &all, 1, &|_| Take::Own)?;
            same(c, old, filled, "fields");
            // Names that JSON takes and scripts must not, and too much nesting.
            let bad = BTreeMap::from([("__proto__", 1)]);
            assert_eq!(
                value(c, &bad, 0).map(drop),
                Err("invalid component key".to_string())
            );
            let mut deep = json!(1);
            for _ in 0..=MAX_NESTING {
                deep = json!([deep]);
            }
            let told = super::super::component(c, &deep, 0).map(drop);
            assert!(told.is_err());
            assert_eq!(value(c, &deep, 0).map(drop), told);
            Ok(())
        });
    }
}
