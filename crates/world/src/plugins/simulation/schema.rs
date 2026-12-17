//! One wire layout for authored values, mutable components and method IO.
use super::*;
use serde_json::Map as Object;

pub const MAX_ROWS: usize = 4096;
pub const MAX_FIELD_WORDS: usize = 1024;
pub const MAX_RECORD_WORDS: usize = 4096;
pub const MAX_COMPONENT_BYTES: usize = 2 * 1024 * 1024;
pub type Symbols = Map<u32, String>;

pub fn symbols<'a>(names: impl IntoIterator<Item = &'a String>, what: &str) -> Result<Symbols> {
    let mut keys = Symbols::new();
    for n in names {
        let k = wire::key(n);
        if !name(n) || k <= wire::ANIMATION || matches!(n.as_str(), "then" | "toJSON") {
            return Err(format!("invalid {what} name {n}"));
        }
        if let Some(old) = keys.insert(k, n.clone())
            && old != *n
        {
            return Err(format!("ambiguous {what} keys {old} and {n}"));
        }
    }
    Ok(keys)
}

#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub(super) fields: Map<String, Field>,
    pub(super) names: Symbols,
    pub(super) words: usize,
}
impl Layout {
    pub(super) fn new(fields: &Map<String, Field>) -> Result<Self> {
        if fields.len() > 64 {
            return Err("at most 64 fields per record".into());
        }
        let mut words = 0;
        for (name, field) in fields {
            field.validate().map_err(|e| format!("{name}: {e}"))?;
            words += field.words();
        }
        if words > MAX_RECORD_WORDS {
            return Err("record exceeds 4096 words".into());
        }
        Ok(Self {
            names: symbols(fields.keys(), "field")?,
            fields: fields.clone(),
            words,
        })
    }
    pub(super) fn field(&self, key: u32) -> Result<(&str, &Field)> {
        let name = self
            .names
            .get(&key)
            .ok_or_else(|| format!("unknown field key {key:#x}"))?;
        Ok((name, &self.fields[name]))
    }
    pub(super) fn normalize(
        &self,
        source: &Value,
        previous: Option<&Value>,
        entities: &Symbols,
    ) -> Result<Value> {
        let values = source.as_object().ok_or("expected a field map")?;
        for k in values.keys() {
            if !self.fields.contains_key(k) {
                return Err(format!("unknown field {k}"));
            }
        }
        let mut out = Object::new();
        for (k, s) in &self.fields {
            let previous = previous.and_then(|old| old.get(k));
            let value = values
                .get(k)
                .or(previous)
                .or(s.default.as_ref())
                .cloned()
                .unwrap_or_else(|| s.fallback());
            let packed = s
                .encode(&value, Some(entities))
                .map_err(|err| format!("{k}: {err}"))?;
            out.insert(
                k.clone(),
                s.decode(&packed, entities)
                    .map_err(|e| format!("{k}: {e}"))?,
            );
        }
        Ok(Value::Object(out))
    }
}
impl Kind {
    pub fn width(self) -> usize {
        match self {
            Self::Vec2 => 2,
            Self::Vec3 => 3,
            Self::Vec4 | Self::Quat => 4,
            _ => 1,
        }
    }
}
impl Field {
    /// Decode the ABI-2 window in declared elements. Check before looking
    /// up a binding so malformed calls also fail on an absent component.
    pub(super) fn range(&self, packed: u32) -> Result<std::ops::Range<usize>> {
        self.selection(packed, "get_range")
    }

    pub(super) fn prefix_words(&self, packed: u32) -> Result<usize> {
        let span = self.selection(packed, "set_prefix")?;
        if span.start != 0 {
            return Err("set_prefix requires a zero start".into());
        }
        Ok(span.len() * self.kind.width())
    }

    fn selection(&self, packed: u32, op: &str) -> Result<std::ops::Range<usize>> {
        let n = self.count.ok_or_else(|| format!("{op} requires an array field"))?;
        let tag = match self.kind {
            Kind::F32 => wire::RANGE_F32,
            Kind::I32 => wire::RANGE_I32,
            Kind::U32 => wire::RANGE_U32,
            Kind::Bool => wire::RANGE_BOOL,
            Kind::Vec2 => wire::RANGE_VEC2,
            Kind::Vec3 => wire::RANGE_VEC3,
            Kind::Vec4 => wire::RANGE_VEC4,
            Kind::Quat => wire::RANGE_QUAT,
            Kind::Entity => wire::RANGE_ENTITY,
        };
        if packed >> 24 != tag {
            return Err(format!("{op} element type differs from the declared field"));
        }
        let start = (packed >> 12) & 4095;
        let end = start + (packed & 4095);
        if end > u32::from(n) {
            return Err(format!("{op} {start}..{end} outside {n} elements"));
        }
        Ok(start as usize..end as usize)
    }

    pub fn words(&self) -> usize {
        self.kind.width() * usize::from(self.count.unwrap_or(1))
    }
    fn fallback(&self) -> Value {
        let base = match self.kind {
            Kind::Bool => Value::Bool(false),
            Kind::Entity => Value::Null,
            Kind::Quat => json!([0, 0, 0, 1]),
            k if k.width() > 1 => Value::Array(vec![json!(0); k.width()]),
            _ => json!(0),
        };
        self.count.map_or_else(
            || base.clone(),
            |n| Value::Array(vec![base.clone(); usize::from(n)]),
        )
    }
    fn validate(&self) -> Result<()> {
        if self.words() == 0 || self.words() > MAX_FIELD_WORDS {
            return Err("field must have 1–1024 words".into());
        }
        if matches!(self.kind, Kind::Entity | Kind::Bool)
            && (self.min.is_some() || self.max.is_some())
        {
            return Err("bounds require a numeric field".into());
        }
        if let (Some(a), Some(b)) = (&self.min, &self.max)
            && a.as_f64() > b.as_f64()
        {
            return Err("inverted field bounds".into());
        }
        for bound in self.min.iter().chain(self.max.iter()) {
            let ok = match self.kind {
                Kind::I32 => bound.as_i64().is_some_and(|v| i32::try_from(v).is_ok()),
                Kind::U32 => bound.as_u64().is_some_and(|v| u32::try_from(v).is_ok()),
                _ => bound.as_f64().is_some_and(|v| (v as f32).is_finite()),
            };
            if !ok {
                return Err("field bound cannot be represented by its scalar type".into());
            }
        }
        if let Some(default) = self.default.as_ref() {
            self.encode(default, None)?;
        }
        Ok(())
    }
    fn limits(&self, x: f64) -> Result<()> {
        let float = !matches!(self.kind, Kind::U32 | Kind::I32);
        let as_wire = |v: &Number| {
            let n = v.as_f64().unwrap_or(f64::NAN);
            if float { f64::from(n as f32) } else { n }
        };
        if !x.is_finite()
            || self.min.as_ref().is_some_and(|n| x < as_wire(n))
            || self.max.as_ref().is_some_and(|n| x > as_wire(n))
        {
            return Err(format!("{x} outside finite field bounds"));
        }
        Ok(())
    }

    pub(super) fn encode(&self, v: &Value, entities: Option<&Symbols>) -> Result<Vec<u32>> {
        self.encode_span(v, entities, None)
    }
    pub(super) fn encode_span(
        &self,
        v: &Value,
        entities: Option<&Symbols>,
        span: Option<std::ops::Range<usize>>,
    ) -> Result<Vec<u32>> {
        let capacity = span.as_ref().map_or_else(|| self.words(), |s| s.len() * self.kind.width());
        let mut out = Vec::with_capacity(capacity);
        self.append_words(v, entities, span, &mut out)?;
        Ok(out)
    }
    pub(super) fn append_words(
        &self,
        v: &Value,
        entities: Option<&Symbols>,
        span: Option<std::ops::Range<usize>>,
        out: &mut Vec<u32>,
    ) -> Result<()> {
        let one = |v: &Value, out: &mut Vec<u32>| -> Result<()> {
            match self.kind {
                Kind::Bool => out.push(u32::from(v.as_bool().ok_or("expected bool")?)),
                Kind::Entity => {
                    if v.is_null() {
                        out.push(0)
                    } else {
                        let n = v
                            .as_str()
                            .filter(|s| name(s))
                            .ok_or("expected an entity ID or null")?;
                        let key = wire::key(n);
                        if entities.is_some_and(|table| table.get(&key).is_none_or(|s| s != n)) {
                            return Err(format!("unresolved entity {n}"));
                        }
                        out.push(key);
                    }
                }
                Kind::U32 => {
                    let x = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or("expected u32")?;
                    self.limits(f64::from(x))?;
                    out.push(x)
                }
                Kind::I32 => {
                    let x = v
                        .as_i64()
                        .and_then(|n| i32::try_from(n).ok())
                        .ok_or("expected i32")?;
                    self.limits(f64::from(x))?;
                    out.push(x as u32)
                }
                k => {
                    let xs = if k.width() == 1 {
                        std::slice::from_ref(v)
                    } else {
                        v.as_array()
                            .filter(|x| x.len() == k.width())
                            .ok_or_else(|| format!("expected {} coordinates", k.width()))?
                            .as_slice()
                    };
                    let mut norm = 0.;
                    for v in xs {
                        let x = v.as_f64().ok_or("expected f32")? as f32;
                        self.limits(f64::from(x))?;
                        norm += x * x;
                        out.push(if x == 0. { 0 } else { x.to_bits() })
                    }
                    if k == Kind::Quat && !(0.999..=1.001).contains(&norm) {
                        return Err("expected unit XYZW quaternion".into());
                    }
                }
            }
            Ok(())
        };
        if let Some(n) = self.count {
            let values = v
                .as_array()
                .filter(|items| items.len() == usize::from(n))
                .ok_or_else(|| format!("expected {n} entries"))?;
            let selected = values.get(span.unwrap_or(0..values.len())).ok_or("invalid array window")?;
            for v in selected {
                one(v, out)?
            }
        } else {
            one(v, out)?
        }
        Ok(())
    }
    pub(super) fn decode(&self, x: &[u32], entities: &Symbols) -> Result<Value> {
        if x.len() != self.words() {
            return Err(format!("expected {} field words", self.words()));
        }
        self.decode_prefix(x, entities)
    }

    /// Full-field decode uses this same path with no tail. A partial array
    /// must permit all-zero words independently of the authored default.
    pub(super) fn decode_prefix(&self, x: &[u32], entities: &Symbols) -> Result<Value> {
        let width = self.kind.width();
        if x.len() > self.words() || !x.len().is_multiple_of(width)
            || (x.len() < self.words() && self.count.is_none())
        {
            return Err("set_prefix expects whole elements of an array".into());
        }
        let one = |xs: &[u32]| -> Result<Value> {
            let k = xs[0];
            match self.kind {
                Kind::Bool if k > 1 => Err("expected 0 or 1".into()),
                Kind::Bool => Ok(Value::Bool(k != 0)),
                Kind::U32 => {
                    self.limits(f64::from(k))?;
                    Ok(json!(k))
                }
                Kind::I32 => {
                    self.limits(f64::from(k as i32))?;
                    Ok(json!(k as i32))
                }
                Kind::Entity if k == 0 => Ok(Value::Null),
                Kind::Entity => entities
                    .get(&k)
                    .cloned()
                    .map(Value::String)
                    .ok_or_else(|| format!("unknown entity token {k:#x}")),
                _ => {
                    let mut norm = 0.;
                    let mut out = Vec::with_capacity(xs.len());
                    for &word in xs {
                        let x = f32::from_bits(word);
                        self.limits(f64::from(x))?;
                        norm += x * x;
                        out.push(json!(if x == 0. { 0. } else { x }));
                    }
                    if self.kind == Kind::Quat && !(0.999..=1.001).contains(&norm) {
                        return Err("expected unit XYZW quaternion".into());
                    }
                    Ok(if xs.len() == 1 {
                        out.pop().unwrap()
                    } else {
                        Value::Array(out)
                    })
                }
            }
        };
        if let Some(n) = self.count {
            let n = usize::from(n);
            let mut values = Vec::with_capacity(n);
            for item in x.chunks_exact(width) {
                values.push(one(item)?);
            }
            if values.len() < n {
                let zero = one(&[0; 4][..width])
                    .map_err(|e| format!("set_prefix cannot zero the tail: {e}"))?;
                values.resize(n, zero);
            }
            Ok(Value::Array(values))
        } else {
            one(x)
        }
    }
}
