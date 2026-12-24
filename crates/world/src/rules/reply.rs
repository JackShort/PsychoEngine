//! What a script returned as Rust data, without JSON in between.
//!
//! [`read`] gives what [`super::detached`] and then `serde_json::from_value` give. It says no more
//! than that something is wrong. The caller then takes the long way, which has the words for it.
use super::{MAX_NESTING, canonical_number, detached};
use psychoscript::{HostCtx, Val};
use serde::de::{self, DeserializeOwned, DeserializeSeed, IntoDeserializer, Visitor, value::StrDeserializer};

/// The most entries that a list or a record of a result can have.
const LONGEST: usize = 65_536;

#[derive(Debug)]
struct Refused;
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not read directly")
    }
}
impl std::error::Error for Refused {}
impl de::Error for Refused {
    fn custom<T: std::fmt::Display>(_: T) -> Self {
        Self
    }
    // The defaults put a text together first.
    fn invalid_type(_: de::Unexpected<'_>, _: &dyn de::Expected) -> Self {
        Self
    }
    fn invalid_value(_: de::Unexpected<'_>, _: &dyn de::Expected) -> Self {
        Self
    }
    fn unknown_field(_: &str, _: &'static [&'static str]) -> Self {
        Self
    }
}
type Made<T> = std::result::Result<T, Refused>;

pub(super) fn read<'a, T: DeserializeOwned>(c: &mut HostCtx<'a>, v: Val<'a>) -> Option<T> {
    // A struct can also be read from a list. Nobody should count on that.
    if c.array_len(v).is_some() {
        return None;
    }
    let mut held = Held { preserve_f32: crate::sdk::scene::preserve_f32(), names: String::new(), fields: vec![] };
    T::deserialize(Reader { c, held: &mut held, v, depth: 0 }).ok()
}

/// The fields of the records that are open, as (end of the name in `names`, value).
struct Held<'a> {
    preserve_f32: bool,
    names: String,
    fields: Vec<(usize, Val<'a>)>,
}
struct Reader<'r, 'a> {
    c: &'r mut HostCtx<'a>,
    held: &'r mut Held<'a>,
    v: Val<'a>,
    depth: usize,
}
impl<'a> Reader<'_, 'a> {
    /// The way through JSON, for what is stored as such or is rare.
    fn json(self) -> Made<serde_json::Value> {
        let mut room = usize::MAX;
        detached(self.c, self.v, &mut room, self.depth, "").map_err(|_| Refused)
    }
    fn record<'de, V: Visitor<'de>>(self, visitor: V) -> Made<V::Value> {
        if self.c.type_of(self.v) != "object" {
            return Err(Refused);
        }
        let Held { names, fields, .. } = &mut *self.held;
        let (first, start) = (fields.len(), names.len());
        self.c
            .for_each_own(self.v, |key, v| {
                // JSON has a meaning of its own for names of this kind.
                if key == "__proto__" || key.len() > 128 || key.starts_with("$serde_json") || fields.len() - first >= LONGEST {
                    return Err(Val::undefined());
                }
                names.push_str(key);
                fields.push((names.len(), v));
                Ok(())
            })
            .map_err(|_| Refused)?;
        let mut record =
            Record { end: fields.len(), next: first, name: start, c: self.c, held: self.held, depth: self.depth + 1 };
        let made = visitor.visit_map(&mut record)?;
        let all = record.next == record.end;
        self.held.fields.truncate(first);
        self.held.names.truncate(start);
        if all { Ok(made) } else { Err(Refused) }
    }
}
impl<'de> de::Deserializer<'de> for Reader<'_, '_> {
    type Error = Refused;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Made<V::Value> {
        if self.depth > MAX_NESTING {
            return Err(Refused);
        }
        if let Some(x) = self.v.as_f64() {
            if !x.is_finite() || x.abs() > 9.007199254740991e15 {
                return Err(Refused);
            }
            let y = canonical_number(x, self.held.preserve_f32);
            return match y as i64 {
                _ if y.fract() != 0. => visitor.visit_f64(y),
                n if n < 0 => visitor.visit_i64(n),
                n => visitor.visit_u64(n as u64),
            };
        }
        if let Some(b) = self.v.as_bool() {
            return visitor.visit_bool(b);
        }
        if self.v.is_null() {
            return visitor.visit_unit();
        }
        if let Some(s) = self.c.text(self.v) {
            return visitor.visit_str(&s);
        }
        let Some(end) = self.c.array_len(self.v) else {
            return self.record(visitor);
        };
        if end > LONGEST {
            return Err(Refused);
        }
        let mut list = List { c: self.c, held: self.held, v: self.v, next: 0, end, depth: self.depth + 1 };
        let made = visitor.visit_seq(&mut list)?;
        if list.next == end { Ok(made) } else { Err(Refused) }
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Made<V::Value> {
        if self.v.is_null() { visitor.visit_none() } else { visitor.visit_some(self) }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Made<V::Value> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Made<V::Value> {
        self.json()?.deserialize_enum(name, variants, visitor).map_err(|_| Refused)
    }
    /// What nobody reads has to be right as well.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Made<V::Value> {
        self.json()?;
        visitor.visit_unit()
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier
    }
}

struct List<'r, 'a> {
    c: &'r mut HostCtx<'a>,
    held: &'r mut Held<'a>,
    v: Val<'a>,
    next: usize,
    end: usize,
    depth: usize,
}
impl<'de> de::SeqAccess<'de> for &mut List<'_, '_> {
    type Error = Refused;
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Made<Option<T::Value>> {
        if self.next == self.end {
            return Ok(None);
        }
        let v = self.c.get_index(self.v, self.next as u32).map_err(|_| Refused)?;
        self.next += 1;
        seed.deserialize(Reader { c: self.c, held: self.held, v, depth: self.depth }).map(Some)
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.end - self.next)
    }
}

struct Record<'r, 'a> {
    c: &'r mut HostCtx<'a>,
    held: &'r mut Held<'a>,
    /// Where the name of the next field starts.
    name: usize,
    next: usize,
    end: usize,
    depth: usize,
}
impl<'de> de::MapAccess<'de> for &mut Record<'_, '_> {
    type Error = Refused;
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Made<Option<K::Value>> {
        if self.next == self.end {
            return Ok(None);
        }
        let end = self.held.fields[self.next].0;
        let name: StrDeserializer<'_, Refused> = self.held.names[self.name..end].into_deserializer();
        self.name = end;
        seed.deserialize(name).map(Some)
    }
    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Made<T::Value> {
        let v = self.held.fields[self.next].1;
        self.next += 1;
        seed.deserialize(Reader { c: self.c, held: self.held, v, depth: self.depth })
    }
    fn size_hint(&self) -> Option<usize> {
        Some(self.end - self.next)
    }
}
