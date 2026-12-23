//! Lightweight value bridge that preserves exact `f32` vs `f64` typing and
//! struct field order across dyn-trait plugin handles during `serde::Serialize`.
//!
//! `serde_json::to_value` widens `f32` to `f64`, which changes decimal output
//! (e.g. `0.3f32` becomes `0.30000001192092896`). Routing opaque plugin state
//! through `TypedJson` keeps `serde_json::to_vec` / `world::fingerprint`
//! bit-for-bit identical to direct `#[derive(Serialize)]` while remaining
//! compatible with `serde_json::to_value` on both native and `wasm32`.
use crate::Result;
use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub enum TypedJson {
    Null,
    Bool(bool),
    I64(i64),
    U64(u64),
    F32(f32),
    F64(f64),
    String(String),
    Array(Vec<TypedJson>),
    Object(Vec<(String, TypedJson)>),
}

impl Serialize for TypedJson {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Null => s.serialize_unit(),
            Self::Bool(v) => s.serialize_bool(*v),
            Self::I64(v) => s.serialize_i64(*v),
            Self::U64(v) => s.serialize_u64(*v),
            Self::F32(v) => s.serialize_f32(*v),
            Self::F64(v) => s.serialize_f64(*v),
            Self::String(v) => s.serialize_str(v),
            Self::Array(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(entries) => {
                let mut map = s.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

pub fn to_typed_json<T: Serialize + ?Sized>(value: &T) -> Result<TypedJson> {
    value.serialize(TypedSerializer).map_err(|e| e.0)
}

#[derive(Debug)]
struct SerError(String);

impl fmt::Display for SerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SerError {}

impl ser::Error for SerError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

struct TypedSerializer;

struct KeySerializer;

impl Serializer for KeySerializer {
    type Ok = String;
    type Error = SerError;
    type SerializeSeq = ser::Impossible<String, SerError>;
    type SerializeTuple = ser::Impossible<String, SerError>;
    type SerializeTupleStruct = ser::Impossible<String, SerError>;
    type SerializeTupleVariant = ser::Impossible<String, SerError>;
    type SerializeMap = ser::Impossible<String, SerError>;
    type SerializeStruct = ser::Impossible<String, SerError>;
    type SerializeStructVariant = ser::Impossible<String, SerError>;

    fn serialize_bool(self, v: bool) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_i8(self, v: i8) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_i16(self, v: i16) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_i32(self, v: i32) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_i64(self, v: i64) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_u8(self, v: u8) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_u16(self, v: u16) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_u32(self, v: u32) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_u64(self, v: u64) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_f32(self, _: f32) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_f64(self, _: f64) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_char(self, v: char) -> std::result::Result<String, SerError> {
        Ok(v.to_string())
    }
    fn serialize_str(self, v: &str) -> std::result::Result<String, SerError> {
        Ok(v.to_owned())
    }
    fn serialize_bytes(self, _: &[u8]) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_none(self) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> std::result::Result<String, SerError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_unit_struct(self, _: &'static str) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> std::result::Result<String, SerError> {
        Ok(variant.to_owned())
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        v: &T,
    ) -> std::result::Result<String, SerError> {
        v.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> std::result::Result<String, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_seq(self, _: Option<usize>) -> std::result::Result<Self::SerializeSeq, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_tuple(self, _: usize) -> std::result::Result<Self::SerializeTuple, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleStruct, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeTupleVariant, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_map(self, _: Option<usize>) -> std::result::Result<Self::SerializeMap, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_struct(
        self,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeStruct, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: usize,
    ) -> std::result::Result<Self::SerializeStructVariant, SerError> {
        Err(SerError("map key must be string or integer".into()))
    }
}

struct SeqAcc(Vec<TypedJson>);
struct TupleVariantAcc {
    variant: String,
    items: Vec<TypedJson>,
}
struct MapAcc {
    entries: Vec<(String, TypedJson)>,
    next_key: Option<String>,
}
struct StructVariantAcc {
    variant: String,
    entries: Vec<(String, TypedJson)>,
}

impl SerializeSeq for SeqAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> std::result::Result<(), SerError> {
        self.0.push(value.serialize(TypedSerializer)?);
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Array(self.0))
    }
}

impl SerializeTuple for SeqAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> std::result::Result<(), SerError> {
        self.0.push(value.serialize(TypedSerializer)?);
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Array(self.0))
    }
}

impl SerializeTupleStruct for SeqAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> std::result::Result<(), SerError> {
        self.0.push(value.serialize(TypedSerializer)?);
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Array(self.0))
    }
}

impl SerializeTupleVariant for TupleVariantAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> std::result::Result<(), SerError> {
        self.items.push(value.serialize(TypedSerializer)?);
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Object(vec![(
            self.variant,
            TypedJson::Array(self.items),
        )]))
    }
}

impl SerializeMap for MapAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> std::result::Result<(), SerError> {
        self.next_key = Some(key.serialize(KeySerializer)?);
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> std::result::Result<(), SerError> {
        let key = self
            .next_key
            .take()
            .ok_or_else(|| SerError("serialize_value called before serialize_key".into()))?;
        self.entries.push((key, value.serialize(TypedSerializer)?));
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Object(self.entries))
    }
}

impl SerializeStruct for MapAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), SerError> {
        self.entries
            .push((key.to_owned(), value.serialize(TypedSerializer)?));
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Object(self.entries))
    }
}

impl SerializeStructVariant for StructVariantAcc {
    type Ok = TypedJson;
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> std::result::Result<(), SerError> {
        self.entries
            .push((key.to_owned(), value.serialize(TypedSerializer)?));
        Ok(())
    }
    fn end(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Object(vec![(
            self.variant,
            TypedJson::Object(self.entries),
        )]))
    }
}

impl Serializer for TypedSerializer {
    type Ok = TypedJson;
    type Error = SerError;
    type SerializeSeq = SeqAcc;
    type SerializeTuple = SeqAcc;
    type SerializeTupleStruct = SeqAcc;
    type SerializeTupleVariant = TupleVariantAcc;
    type SerializeMap = MapAcc;
    type SerializeStruct = MapAcc;
    type SerializeStructVariant = StructVariantAcc;

    fn serialize_bool(self, v: bool) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Bool(v))
    }
    fn serialize_i8(self, v: i8) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::I64(i64::from(v)))
    }
    fn serialize_i16(self, v: i16) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::I64(i64::from(v)))
    }
    fn serialize_i32(self, v: i32) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::I64(i64::from(v)))
    }
    fn serialize_i64(self, v: i64) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::I64(v))
    }
    fn serialize_u8(self, v: u8) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::U64(u64::from(v)))
    }
    fn serialize_u16(self, v: u16) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::U64(u64::from(v)))
    }
    fn serialize_u32(self, v: u32) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::U64(u64::from(v)))
    }
    fn serialize_u64(self, v: u64) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::U64(v))
    }
    fn serialize_f32(self, v: f32) -> std::result::Result<TypedJson, SerError> {
        if v.is_finite() {
            Ok(TypedJson::F32(v))
        } else {
            Ok(TypedJson::Null)
        }
    }
    fn serialize_f64(self, v: f64) -> std::result::Result<TypedJson, SerError> {
        if v.is_finite() {
            Ok(TypedJson::F64(v))
        } else {
            Ok(TypedJson::Null)
        }
    }
    fn serialize_char(self, v: char) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::String(v.to_string()))
    }
    fn serialize_str(self, v: &str) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::String(v.to_owned()))
    }
    fn serialize_bytes(self, v: &[u8]) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Array(
            v.iter().map(|&b| TypedJson::U64(u64::from(b))).collect(),
        ))
    }
    fn serialize_none(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Null)
    }
    fn serialize_some<T: ?Sized + Serialize>(self, v: &T) -> std::result::Result<TypedJson, SerError> {
        v.serialize(self)
    }
    fn serialize_unit(self) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Null)
    }
    fn serialize_unit_struct(self, _: &'static str) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Null)
    }
    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::String(variant.to_owned()))
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        value: &T,
    ) -> std::result::Result<TypedJson, SerError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> std::result::Result<TypedJson, SerError> {
        Ok(TypedJson::Object(vec![(
            variant.to_owned(),
            value.serialize(self)?,
        )]))
    }
    fn serialize_seq(self, len: Option<usize>) -> std::result::Result<Self::SerializeSeq, SerError> {
        Ok(SeqAcc(Vec::with_capacity(len.unwrap_or(0))))
    }
    fn serialize_tuple(self, len: usize) -> std::result::Result<Self::SerializeTuple, SerError> {
        Ok(SeqAcc(Vec::with_capacity(len)))
    }
    fn serialize_tuple_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeTupleStruct, SerError> {
        Ok(SeqAcc(Vec::with_capacity(len)))
    }
    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeTupleVariant, SerError> {
        Ok(TupleVariantAcc {
            variant: variant.to_owned(),
            items: Vec::with_capacity(len),
        })
    }
    fn serialize_map(self, len: Option<usize>) -> std::result::Result<Self::SerializeMap, SerError> {
        Ok(MapAcc {
            entries: Vec::with_capacity(len.unwrap_or(0)),
            next_key: None,
        })
    }
    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStruct, SerError> {
        Ok(MapAcc {
            entries: Vec::with_capacity(len),
            next_key: None,
        })
    }
    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> std::result::Result<Self::SerializeStructVariant, SerError> {
        Ok(StructVariantAcc {
            variant: variant.to_owned(),
            entries: Vec::with_capacity(len),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_f32_formatting_and_field_order_bit_identically() {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Sample {
            z_pos: [f32; 3],
            a_speed: f32,
            d_val: f64,
            flag: bool,
        }
        let s = Sample {
            z_pos: [0.3, -0.15, 1.2],
            a_speed: 3.1,
            d_val: 0.3,
            flag: true,
        };
        let direct = serde_json::to_string(&s).unwrap();
        let bridged = serde_json::to_string(&to_typed_json(&s).unwrap()).unwrap();
        assert_eq!(direct, bridged);
        assert!(serde_json::to_value(to_typed_json(&s).unwrap()).is_ok());
    }
}
