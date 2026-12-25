//! Typed, inspectable runtime parameters and one-shot triggers shared across
//! gameplay scripts, GPU extension shaders (`@params`), sequences, and browser hosts.
use crate::{Result, valid_color};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PARAMS: usize = 64;
pub const MAX_TRIGGERS: usize = 64;
pub const MAX_TRIGGERS_PER_TICK: usize = 32;
pub const GPU_PARAM_SLOTS: usize = 64;
/// 64 vec4f parameter slots + 64 vec4f trigger-state slots = 2048 bytes.
pub const GPU_PARAMS_BYTES: u64 = (GPU_PARAM_SLOTS as u64 * 2) * 16;

pub fn valid_param_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 64 {
        return false;
    }
    let mut parts = s.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let valid_seg = |seg: &str| {
        let mut chars = seg.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    valid_seg(first) && parts.all(valid_seg)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ParamType {
    Number,
    Bool,
    Vec2,
    Vec3,
    Vec4,
    Color,
}

impl ParamType {
    pub fn dim(self) -> u8 {
        match self {
            Self::Number | Self::Bool => 1,
            Self::Vec2 => 2,
            Self::Vec3 | Self::Color => 3,
            Self::Vec4 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ParamSource {
    Default,
    Host,
    Script,
    Sequence,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParamSpec {
    #[serde(rename = "type")]
    pub kind: ParamType,
    pub default: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<ParamSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TriggerSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<ParamSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Number(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
}

impl ParamValue {
    pub fn to_vec4(&self) -> [f32; 4] {
        match *self {
            Self::Bool(b) => [if b { 1. } else { 0. }, 0., 0., 0.],
            Self::Number(x) => [x, 0., 0., 0.],
            Self::Vec2([x, y]) => [x, y, 0., 0.],
            Self::Vec3([x, y, z]) => [x, y, z, 1.],
            Self::Vec4(v) => v,
        }
    }
    pub fn to_json(&self) -> Value {
        match *self {
            Self::Bool(b) => json!(b),
            Self::Number(x) => json!(x),
            Self::Vec2(v) => json!(v),
            Self::Vec3(v) => json!(v),
            Self::Vec4(v) => json!(v),
        }
    }
    pub fn from_dvec4(kind: ParamType, v: glam::DVec4) -> Self {
        match kind {
            ParamType::Bool => Self::Bool(v.x >= 0.5),
            ParamType::Number => Self::Number(v.x as f32),
            ParamType::Vec2 => Self::Vec2([v.x as f32, v.y as f32]),
            ParamType::Vec3 | ParamType::Color => Self::Vec3([v.x as f32, v.y as f32, v.z as f32]),
            ParamType::Vec4 => Self::Vec4([v.x as f32, v.y as f32, v.z as f32, v.w as f32]),
        }
    }
}

fn check_scalar(x: f64, lo: Option<f32>, hi: Option<f32>, label: &str) -> Result<f32> {
    if !x.is_finite() || x.abs() > 1.0e7 {
        return Err(format!("parameter {label} must be finite within ±1e7"));
    }
    let f = x as f32;
    if let Some(min) = lo
        && f < min
    {
        return Err(format!("parameter {label} value {f} is below min {min}"));
    }
    if let Some(max) = hi
        && f > max
    {
        return Err(format!("parameter {label} value {f} exceeds max {max}"));
    }
    Ok(f)
}

fn parse_hex_linear(s: &str, label: &str) -> Result<[f32; 3]> {
    if !valid_color(s) {
        return Err(format!("parameter {label} color {s:?} must be #RRGGBB or [r, g, b]"));
    }
    let hex = u32::from_str_radix(&s[1..], 16)
        .map_err(|_| format!("parameter {label} invalid color {s:?}"))?;
    let linear = |shift: u32| {
        let c = ((hex >> shift) & 0xff) as f32 / 255.;
        c * c
    };
    Ok([linear(16), linear(8), linear(0)])
}

impl ParamSpec {
    pub fn validate(&self, name: &str) -> Result<ParamValue> {
        if !valid_param_name(name) {
            return Err(format!("invalid parameter name {name:?}"));
        }
        if self.unit.len() > 32 || self.description.len() > 256 {
            return Err(format!("parameter {name} metadata too long"));
        }
        if self.writers.iter().any(|w| *w == ParamSource::Default) {
            return Err(format!("parameter {name}: default cannot be listed as a writer"));
        }
        if let Some(slot) = self.slot
            && usize::from(slot) >= GPU_PARAM_SLOTS
        {
            return Err(format!("parameter {name} slot {slot} exceeds {}", GPU_PARAM_SLOTS - 1));
        }
        if let Some(lo) = self.min
            && (!lo.is_finite() || lo.abs() > 1.0e7)
        {
            return Err(format!("parameter {name} has invalid min"));
        }
        if let Some(hi) = self.max
            && (!hi.is_finite() || hi.abs() > 1.0e7)
        {
            return Err(format!("parameter {name} has invalid max"));
        }
        if let (Some(lo), Some(hi)) = (self.min, self.max)
            && lo > hi
        {
            return Err(format!("parameter {name}: min {lo} exceeds max {hi}"));
        }
        if self.kind == ParamType::Bool && (self.min.is_some() || self.max.is_some()) {
            return Err(format!("bool parameter {name} cannot specify min or max"));
        }
        self.parse_value(name, &self.default)
    }

    pub fn allows(&self, source: ParamSource) -> bool {
        source == ParamSource::Default || self.writers.is_empty() || self.writers.contains(&source)
    }

    pub fn parse_value(&self, name: &str, raw: &Value) -> Result<ParamValue> {
        match self.kind {
            ParamType::Bool => raw
                .as_bool()
                .map(ParamValue::Bool)
                .ok_or_else(|| format!("parameter {name} expects a boolean")),
            ParamType::Number => {
                let x = raw
                    .as_f64()
                    .ok_or_else(|| format!("parameter {name} expects a number"))?;
                Ok(ParamValue::Number(check_scalar(x, self.min, self.max, name)?))
            }
            ParamType::Vec2 => {
                let a = raw
                    .as_array()
                    .filter(|v| v.len() == 2)
                    .ok_or_else(|| format!("parameter {name} expects [x, y]"))?;
                Ok(ParamValue::Vec2([
                    check_scalar(a[0].as_f64().ok_or("non-numeric vec2")?, self.min, self.max, name)?,
                    check_scalar(a[1].as_f64().ok_or("non-numeric vec2")?, self.min, self.max, name)?,
                ]))
            }
            ParamType::Vec3 => {
                let a = raw
                    .as_array()
                    .filter(|v| v.len() == 3)
                    .ok_or_else(|| format!("parameter {name} expects [x, y, z]"))?;
                Ok(ParamValue::Vec3([
                    check_scalar(a[0].as_f64().ok_or("non-numeric vec3")?, self.min, self.max, name)?,
                    check_scalar(a[1].as_f64().ok_or("non-numeric vec3")?, self.min, self.max, name)?,
                    check_scalar(a[2].as_f64().ok_or("non-numeric vec3")?, self.min, self.max, name)?,
                ]))
            }
            ParamType::Vec4 => {
                let a = raw
                    .as_array()
                    .filter(|v| v.len() == 4)
                    .ok_or_else(|| format!("parameter {name} expects [x, y, z, w]"))?;
                Ok(ParamValue::Vec4([
                    check_scalar(a[0].as_f64().ok_or("non-numeric vec4")?, self.min, self.max, name)?,
                    check_scalar(a[1].as_f64().ok_or("non-numeric vec4")?, self.min, self.max, name)?,
                    check_scalar(a[2].as_f64().ok_or("non-numeric vec4")?, self.min, self.max, name)?,
                    check_scalar(a[3].as_f64().ok_or("non-numeric vec4")?, self.min, self.max, name)?,
                ]))
            }
            ParamType::Color => {
                if let Some(s) = raw.as_str() {
                    let rgb = parse_hex_linear(s, name)?;
                    for c in rgb {
                        check_scalar(f64::from(c), self.min.or(Some(0.)), self.max.or(Some(64.)), name)?;
                    }
                    return Ok(ParamValue::Vec3(rgb));
                }
                let a = raw
                    .as_array()
                    .filter(|v| v.len() == 3)
                    .ok_or_else(|| format!("parameter {name} expects #RRGGBB or [r, g, b]"))?;
                let lo = self.min.or(Some(0.));
                let hi = self.max.or(Some(64.));
                Ok(ParamValue::Vec3([
                    check_scalar(a[0].as_f64().ok_or("non-numeric color")?, lo, hi, name)?,
                    check_scalar(a[1].as_f64().ok_or("non-numeric color")?, lo, hi, name)?,
                    check_scalar(a[2].as_f64().ok_or("non-numeric color")?, lo, hi, name)?,
                ]))
            }
        }
    }
}

impl TriggerSpec {
    pub fn validate(&self, name: &str) -> Result<()> {
        if !valid_param_name(name) {
            return Err(format!("invalid trigger name {name:?}"));
        }
        if self.description.len() > 256 {
            return Err(format!("trigger {name} description too long"));
        }
        if self.writers.iter().any(|w| *w == ParamSource::Default) {
            return Err(format!("trigger {name}: default cannot be listed as a writer"));
        }
        if let Some(slot) = self.slot
            && usize::from(slot) >= GPU_PARAM_SLOTS
        {
            return Err(format!("trigger {name} slot {slot} exceeds {}", GPU_PARAM_SLOTS - 1));
        }
        Ok(())
    }

    pub fn allows(&self, source: ParamSource) -> bool {
        self.writers.is_empty() || self.writers.contains(&source)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ParamEntry {
    pub value: ParamValue,
    pub source: ParamSource,
    pub tick: u32,
    pub slot: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TriggerEntry {
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tick: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_source: Option<ParamSource>,
    pub slot: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FiredTrigger {
    pub name: String,
    pub source: ParamSource,
    pub tick: u32,
    pub count: u32,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub detail: Value,
    /// It lies in a part of a sequence that the player skipped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeParams {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, ParamEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub triggers: BTreeMap<String, TriggerEntry>,
    /// Triggers that had fired when a live edit removed them. An edit that
    /// declares one again, such as an undo, goes on with its count.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub retired: BTreeMap<String, TriggerEntry>,
}

fn assign_slots<'a>(
    items: impl Iterator<Item = (&'a String, Option<u8>)>,
    kind: &str,
) -> Result<BTreeMap<String, u8>> {
    let list: Vec<_> = items.collect();
    let mut used = BTreeSet::new();
    let mut out = BTreeMap::new();
    for &(name, explicit) in &list {
        if let Some(s) = explicit {
            if usize::from(s) >= GPU_PARAM_SLOTS || !used.insert(s) {
                return Err(format!("duplicate or out-of-range {kind} GPU slot {s} on {name}"));
            }
            out.insert(name.clone(), s);
        }
    }
    let mut next = 0u8;
    for &(name, explicit) in &list {
        if explicit.is_some() {
            continue;
        }
        while used.contains(&next) {
            next += 1;
        }
        if usize::from(next) >= GPU_PARAM_SLOTS {
            return Err(format!("{kind} count exceeds {GPU_PARAM_SLOTS} GPU slots"));
        }
        used.insert(next);
        out.insert(name.clone(), next);
        next += 1;
    }
    Ok(out)
}

pub fn validate_specs(
    params: &BTreeMap<String, ParamSpec>,
    triggers: &BTreeMap<String, TriggerSpec>,
) -> Result<()> {
    if params.len() > MAX_PARAMS {
        return Err(format!("at most {MAX_PARAMS} declared runtime parameters"));
    }
    if triggers.len() > MAX_TRIGGERS {
        return Err(format!("at most {MAX_TRIGGERS} declared runtime triggers"));
    }
    for (name, spec) in params {
        spec.validate(name)?;
    }
    for (name, spec) in triggers {
        spec.validate(name)?;
    }
    assign_slots(params.iter().map(|(k, v)| (k, v.slot)), "parameter")?;
    assign_slots(triggers.iter().map(|(k, v)| (k, v.slot)), "trigger")?;
    Ok(())
}

impl RuntimeParams {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.triggers.is_empty() && self.retired.is_empty()
    }

    pub fn start(
        specs: &BTreeMap<String, ParamSpec>,
        trig_specs: &BTreeMap<String, TriggerSpec>,
    ) -> Result<Self> {
        validate_specs(specs, trig_specs)?;
        let param_slots = assign_slots(specs.iter().map(|(k, v)| (k, v.slot)), "parameter")?;
        let trigger_slots = assign_slots(trig_specs.iter().map(|(k, v)| (k, v.slot)), "trigger")?;
        let mut values = BTreeMap::new();
        for (name, spec) in specs {
            let value = spec.validate(name)?;
            values.insert(
                name.clone(),
                ParamEntry {
                    value,
                    source: ParamSource::Default,
                    tick: 0,
                    slot: param_slots[name],
                },
            );
        }
        let mut triggers = BTreeMap::new();
        for name in trig_specs.keys() {
            triggers.insert(
                name.clone(),
                TriggerEntry {
                    count: 0,
                    last_tick: None,
                    last_source: None,
                    slot: trigger_slots[name],
                },
            );
        }
        Ok(Self { values, triggers, retired: BTreeMap::new() })
    }

    /// The state of a build that declares `specs`, with what `self` has reached
    /// in a build it replaces. `fresh` is the new build's own start. A value
    /// someone set stays while its new declaration allows it. One nobody set
    /// takes the new default. Triggers keep their counts.
    pub fn carried(&self, specs: &BTreeMap<String, ParamSpec>, mut fresh: Self) -> Self {
        for (name, entry) in &mut fresh.values {
            let Some(old) = self.values.get(name).filter(|e| e.source != ParamSource::Default) else {
                continue;
            };
            if let Ok(value) = specs[name].parse_value(name, &old.value.to_json()) {
                *entry = ParamEntry { value, slot: entry.slot, ..old.clone() };
            }
        }
        let mut known = self.retired.clone();
        known.extend(self.triggers.iter().map(|(name, entry)| (name.clone(), entry.clone())));
        for (name, entry) in &mut fresh.triggers {
            if let Some(old) = known.remove(name) {
                *entry = TriggerEntry { slot: entry.slot, ..old };
            }
        }
        known.retain(|_, entry| entry.count > 0);
        while known.len() > MAX_TRIGGERS {
            known.pop_first();
        }
        fresh.retired = known;
        fresh
    }

    pub fn set(
        &mut self,
        specs: &BTreeMap<String, ParamSpec>,
        name: &str,
        raw: &Value,
        source: ParamSource,
        tick: u32,
    ) -> Result<()> {
        let spec = specs
            .get(name)
            .ok_or_else(|| format!("unknown runtime parameter {name:?}"))?;
        if !spec.allows(source) {
            return Err(format!("writer {source:?} is not allowed for parameter {name:?}"));
        }
        let value = spec.parse_value(name, raw)?;
        let entry = self
            .values
            .get_mut(name)
            .ok_or_else(|| format!("missing runtime parameter state {name:?}"))?;
        entry.value = value;
        entry.source = source;
        entry.tick = tick;
        Ok(())
    }

    pub fn set_typed(
        &mut self,
        specs: &BTreeMap<String, ParamSpec>,
        name: &str,
        value: ParamValue,
        source: ParamSource,
        tick: u32,
    ) -> Result<()> {
        self.set(specs, name, &value.to_json(), source, tick)
    }

    pub fn fire(
        &mut self,
        specs: &BTreeMap<String, TriggerSpec>,
        name: &str,
        detail: Value,
        source: ParamSource,
        tick: u32,
    ) -> Result<FiredTrigger> {
        let spec = specs
            .get(name)
            .ok_or_else(|| format!("unknown runtime trigger {name:?}"))?;
        if !spec.allows(source) {
            return Err(format!("writer {source:?} is not allowed for trigger {name:?}"));
        }
        if detail.to_string().len() > 1024 {
            return Err(format!("trigger {name:?} detail exceeds 1024 bytes"));
        }
        let entry = self
            .triggers
            .get_mut(name)
            .ok_or_else(|| format!("missing runtime trigger state {name:?}"))?;
        entry.count = entry.count.saturating_add(1);
        entry.last_tick = Some(tick);
        entry.last_source = Some(source);
        Ok(FiredTrigger {
            name: name.to_string(),
            source,
            tick,
            count: entry.count,
            detail,
            skipped: false,
        })
    }

    pub fn to_frame_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        for (k, entry) in &self.values {
            map.insert(k.clone(), entry.value.to_json());
        }
        Value::Object(map)
    }

    pub fn snapshot(&self, preview: Option<&BTreeMap<String, ParamValue>>) -> Value {
        let mut params = serde_json::Map::new();
        for (k, entry) in &self.values {
            let value = preview
                .and_then(|p| p.get(k))
                .unwrap_or(&entry.value)
                .to_json();
            let previewing = preview.is_some_and(|p| p.contains_key(k));
            params.insert(
                k.clone(),
                json!({
                    "value": value,
                    "source": if previewing { json!("preview") } else { json!(entry.source) },
                    "tick": entry.tick,
                    "slot": entry.slot,
                }),
            );
        }
        let mut triggers = serde_json::Map::new();
        for (k, entry) in &self.triggers {
            triggers.insert(
                k.clone(),
                json!({
                    "count": entry.count,
                    "lastTick": entry.last_tick,
                    "lastSource": entry.last_source,
                    "slot": entry.slot,
                    "gpuSlot": GPU_PARAM_SLOTS + usize::from(entry.slot),
                }),
            );
        }
        json!({ "params": params, "triggers": triggers })
    }

    pub fn describe(
        &self,
        specs: &BTreeMap<String, ParamSpec>,
        trig_specs: &BTreeMap<String, TriggerSpec>,
        preview: Option<&BTreeMap<String, ParamValue>>,
    ) -> Value {
        let mut params = serde_json::Map::new();
        for (name, spec) in specs {
            let entry = self.values.get(name);
            let value = preview
                .and_then(|p| p.get(name))
                .map(ParamValue::to_json)
                .or_else(|| entry.map(|e| e.value.to_json()))
                .unwrap_or_else(|| spec.default.clone());
            params.insert(
                name.clone(),
                json!({
                    "type": spec.kind,
                    "default": spec.default,
                    "min": spec.min,
                    "max": spec.max,
                    "unit": spec.unit,
                    "description": spec.description,
                    "writers": spec.writers,
                    "slot": entry.map(|e| e.slot).or(spec.slot),
                    "value": value,
                    "source": if preview.is_some_and(|p| p.contains_key(name)) {
                        json!("preview")
                    } else {
                        json!(entry.map(|e| e.source).unwrap_or(ParamSource::Default))
                    },
                    "tick": entry.map(|e| e.tick).unwrap_or(0),
                }),
            );
        }
        let mut triggers = serde_json::Map::new();
        for (name, spec) in trig_specs {
            let entry = self.triggers.get(name);
            let slot = entry.map(|e| e.slot).or(spec.slot);
            triggers.insert(
                name.clone(),
                json!({
                    "description": spec.description,
                    "writers": spec.writers,
                    "slot": slot,
                    "gpuSlot": slot.map(|s| GPU_PARAM_SLOTS + usize::from(s)),
                    "count": entry.map(|e| e.count).unwrap_or(0),
                    "lastTick": entry.and_then(|e| e.last_tick),
                    "lastSource": entry.and_then(|e| e.last_source),
                }),
            );
        }
        json!({
            "params": params,
            "triggers": triggers,
            "gpuBinding": "@params",
            "gpuParamSlots": GPU_PARAM_SLOTS,
            "gpuTriggerOffset": GPU_PARAM_SLOTS,
        })
    }

    /// Pack into a deterministic 128 x vec4f array for GPU `@params` storage binding.
    /// Slots 0..64 hold parameter values; slots 64..128 hold trigger state
    /// `[count, lastTick (or -1), ticksSinceLast (or -1), firedThisTick]`.
    pub fn pack_gpu(
        &self,
        current_tick: u32,
        preview: Option<&BTreeMap<String, ParamValue>>,
    ) -> [[f32; 4]; GPU_PARAM_SLOTS * 2] {
        let mut out = [[0.0f32; 4]; GPU_PARAM_SLOTS * 2];
        for (name, entry) in &self.values {
            let val = preview.and_then(|p| p.get(name)).unwrap_or(&entry.value);
            out[usize::from(entry.slot)] = val.to_vec4();
        }
        for entry in self.triggers.values() {
            let (last, elapsed, fired) = match entry.last_tick {
                Some(t) => (
                    t as f32,
                    current_tick.saturating_sub(t) as f32,
                    if t == current_tick { 1.0 } else { 0.0 },
                ),
                None => (-1.0, -1.0, 0.0),
            };
            out[GPU_PARAM_SLOTS + usize::from(entry.slot)] =
                [entry.count as f32, last, elapsed, fired];
        }
        out
    }
}

pub fn parse_trigger_item(v: &Value) -> Result<(&str, Value)> {
    if let Some(s) = v.as_str() {
        return Ok((s, Value::Null));
    }
    let obj = v
        .as_object()
        .ok_or("trigger entry must be a string or {name, detail?}")?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or("trigger entry requires string name")?;
    let detail = obj.get("detail").cloned().unwrap_or(Value::Null);
    Ok((name, detail))
}
