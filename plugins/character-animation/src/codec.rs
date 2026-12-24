//! Canonical little-endian binary codec for deterministic `PEAN` plugin snapshots.
//!
//! Normalizes `-0.0` to `+0.0` on encode, rejects non-finite floats and oversized
//! allocations on decode, and preserves bit-exact IEEE-754 float identity across
//! checkpoints and replay verification.

use glam::{Mat4, Quat, Vec3};
use std::collections::BTreeMap;
use world::Result;

pub const MAX_SEQ_LEN: usize = world::budgets::SAFE_MAX_COUNT;
pub const MAX_STRING_LEN: usize = 1_048_576;

pub struct BinWriter(Vec<u8>);

impl BinWriter {
    pub fn new() -> Self {
        Self(Vec::with_capacity(4096))
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    pub fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }

    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    pub fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    pub fn f32(&mut self, v: f32) {
        let normalized = if !v.is_finite() || v == 0.0 { 0.0 } else { v };
        self.u32(normalized.to_bits());
    }

    pub fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

pub struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "pe-animation snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated pe-animation snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte {other} in pe-animation snapshot")),
        }
    }

    pub fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }

    pub fn u64(&mut self) -> Result<u64> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(b))
    }

    pub fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in pe-animation snapshot".into());
        }
        Ok(if v == 0.0 { 0.0 } else { v })
    }

    pub fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in pe-animation snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in pe-animation snapshot: {e}"))
    }
}

pub trait BinEncode {
    fn encode(&self, w: &mut BinWriter);
}

pub trait BinDecode: Sized {
    fn decode(r: &mut BinReader<'_>) -> Result<Self>;
}

impl BinEncode for bool {
    fn encode(&self, w: &mut BinWriter) {
        w.bool(*self);
    }
}
impl BinDecode for bool {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.bool()
    }
}

impl BinEncode for u8 {
    fn encode(&self, w: &mut BinWriter) {
        w.u8(*self);
    }
}
impl BinDecode for u8 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.u8()
    }
}

impl BinEncode for u32 {
    fn encode(&self, w: &mut BinWriter) {
        w.u32(*self);
    }
}
impl BinDecode for u32 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.u32()
    }
}

impl BinEncode for u64 {
    fn encode(&self, w: &mut BinWriter) {
        w.u64(*self);
    }
}
impl BinDecode for u64 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.u64()
    }
}

impl BinEncode for f32 {
    fn encode(&self, w: &mut BinWriter) {
        w.f32(*self);
    }
}
impl BinDecode for f32 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.f32()
    }
}

impl BinEncode for String {
    fn encode(&self, w: &mut BinWriter) {
        w.str(self);
    }
}
impl BinDecode for String {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        r.string(MAX_STRING_LEN)
    }
}

impl BinEncode for Vec3 {
    fn encode(&self, w: &mut BinWriter) {
        self.to_array().encode(w);
    }
}
impl BinDecode for Vec3 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        Ok(Vec3::from_array(<[f32; 3]>::decode(r)?))
    }
}

impl BinEncode for Quat {
    fn encode(&self, w: &mut BinWriter) {
        self.to_array().encode(w);
    }
}
impl BinDecode for Quat {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        Ok(Quat::from_array(<[f32; 4]>::decode(r)?))
    }
}

impl BinEncode for Mat4 {
    fn encode(&self, w: &mut BinWriter) {
        self.to_cols_array().encode(w);
    }
}
impl BinDecode for Mat4 {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        Ok(Mat4::from_cols_array(&<[f32; 16]>::decode(r)?))
    }
}

impl<T: BinEncode> BinEncode for Option<T> {
    fn encode(&self, w: &mut BinWriter) {
        match self {
            None => w.u8(0),
            Some(v) => {
                w.u8(1);
                v.encode(w);
            }
        }
    }
}
impl<T: BinDecode> BinDecode for Option<T> {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        match r.u8()? {
            0 => Ok(None),
            1 => Ok(Some(T::decode(r)?)),
            other => Err(format!("invalid option tag {other} in pe-animation snapshot")),
        }
    }
}

impl<T: BinEncode, const N: usize> BinEncode for [T; N] {
    fn encode(&self, w: &mut BinWriter) {
        for item in self {
            item.encode(w);
        }
    }
}
impl<T: BinDecode, const N: usize> BinDecode for [T; N] {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        let mut out = Vec::with_capacity(N);
        for _ in 0..N {
            out.push(T::decode(r)?);
        }
        out.try_into()
            .map_err(|_| "array length mismatch in pe-animation snapshot".into())
    }
}

impl<T: BinEncode> BinEncode for Vec<T> {
    fn encode(&self, w: &mut BinWriter) {
        w.u32(self.len() as u32);
        for item in self {
            item.encode(w);
        }
    }
}
impl<T: BinDecode> BinDecode for Vec<T> {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        let len = r.u32()? as usize;
        if len > MAX_SEQ_LEN || (std::mem::size_of::<T>() > 0 && len > r.remaining()) {
            return Err("sequence exceeds limit in pe-animation snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(r.remaining()));
        for _ in 0..len {
            out.push(T::decode(r)?);
        }
        Ok(out)
    }
}

impl<V: BinEncode> BinEncode for BTreeMap<String, V> {
    fn encode(&self, w: &mut BinWriter) {
        w.u32(self.len() as u32);
        for (k, v) in self {
            w.str(k);
            v.encode(w);
        }
    }
}
impl<V: BinDecode> BinDecode for BTreeMap<String, V> {
    fn decode(r: &mut BinReader<'_>) -> Result<Self> {
        let len = r.u32()? as usize;
        if len > MAX_SEQ_LEN || len > r.remaining() / 4 {
            return Err("map exceeds limit in pe-animation snapshot".into());
        }
        let mut out = BTreeMap::new();
        for _ in 0..len {
            let k = r.string(MAX_STRING_LEN)?;
            let v = V::decode(r)?;
            out.insert(k, v);
        }
        Ok(out)
    }
}

pub fn normalize_json_floats(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Array(a) => a.iter_mut().for_each(normalize_json_floats),
        serde_json::Value::Object(o) => o.values_mut().for_each(normalize_json_floats),
        serde_json::Value::Number(n) => {
            if let Some(f) = n.as_f64()
                && f == 0.0
            {
                *n = serde_json::Number::from(0);
            }
        }
        _ => {}
    }
}

#[macro_export]
macro_rules! impl_bin_struct {
    ($name:ty { $($field:ident),* $(,)? }) => {
        impl $crate::codec::BinEncode for $name {
            fn encode(&self, w: &mut $crate::codec::BinWriter) {
                $( $crate::codec::BinEncode::encode(&self.$field, w); )*
            }
        }
        impl $crate::codec::BinDecode for $name {
            fn decode(r: &mut $crate::codec::BinReader<'_>) -> ::world::Result<Self> {
                Ok(Self {
                    $( $field: $crate::codec::BinDecode::decode(r)?, )*
                })
            }
        }
    };
}
