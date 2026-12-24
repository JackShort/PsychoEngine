//! Declarative NPC policy state machines with hysteresis (`minTicks`),
//! timeouts (`timeout` / `onTimeout`), cooldowns, priority interrupts and
//! deterministic utility `score` terms. Modeled on `visual::graph` with
//! strict validation, bounded budgets and automatic `npc::Trace` emission.
use super::*;

pub const MAX_POLICIES: usize = 1024;
pub const MAX_MODES: usize = 1024;
pub const MAX_TRANSITIONS: usize = 4096;
pub const MAX_CONDITIONS: usize = 64;
pub const MAX_SCORE_TERMS: usize = 64;
pub const MAX_MODE_DATA_BYTES: usize = 65_536;
const ANY: &str = "*";

fn yes() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}
fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn is_zero_f32(v: &f32) -> bool {
    *v == 0.
}
fn one() -> f32 {
    1.
}
fn is_one(v: &f32) -> bool {
    *v == 1.
}
fn unit_range() -> [f32; 2] {
    [0., 1.]
}
fn is_unit_range(v: &[f32; 2]) -> bool {
    *v == [0., 1.]
}
fn finite_bound(x: f32, limit: f32) -> bool {
    x.is_finite() && x.abs() <= limit
}
fn label(v: &str) -> bool {
    !v.trim().is_empty() && v.len() <= 128
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareOp {
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = "==")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
}
impl CompareOp {
    fn eval_f64(self, lhs: f64, rhs: f64) -> bool {
        match self {
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
            Self::Eq => lhs == rhs,
            Self::Ne => lhs != rhs,
        }
    }
    fn symbol(self) -> &'static str {
        match self {
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Eq => "==",
            Self::Ne => "!=",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sensor {
    HasVisible,
    VisibleCount,
    NearestVisibleDistance,
    MaxVisibleExposure,
    HasProximity,
    ProximityCount,
    NearestProximityDistance,
    HasHeard,
    HeardCount,
    MaxHeardIntensity,
    NearestHeardDistance,
    HasClaim,
    ClaimCount,
    TicksInMode,
}
impl Sensor {
    fn is_bool(self) -> bool {
        matches!(
            self,
            Self::HasVisible | Self::HasProximity | Self::HasHeard | Self::HasClaim
        )
    }
    fn key(self) -> &'static str {
        match self {
            Self::HasVisible => "hasVisible",
            Self::VisibleCount => "visibleCount",
            Self::NearestVisibleDistance => "nearestVisibleDistance",
            Self::MaxVisibleExposure => "maxVisibleExposure",
            Self::HasProximity => "hasProximity",
            Self::ProximityCount => "proximityCount",
            Self::NearestProximityDistance => "nearestProximityDistance",
            Self::HasHeard => "hasHeard",
            Self::HeardCount => "heardCount",
            Self::MaxHeardIntensity => "maxHeardIntensity",
            Self::NearestHeardDistance => "nearestHeardDistance",
            Self::HasClaim => "hasClaim",
            Self::ClaimCount => "claimCount",
            Self::TicksInMode => "ticksInMode",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FactField {
    #[default]
    Value,
    Exists,
    Confidence,
    Age,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyCondition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor: Option<Sensor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FactField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<CompareOp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exists: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResponseCurve {
    #[default]
    Linear,
    Inverse,
    Smooth,
    Quadratic,
    Step,
}
impl ResponseCurve {
    fn is_default(&self) -> bool {
        *self == Self::Linear
    }
    /// Pure +, -, *, / evaluation for bit-exact native/Wasm determinism.
    fn eval(self, t: f64) -> f64 {
        let t = t.clamp(0., 1.);
        match self {
            Self::Linear => t,
            Self::Inverse => 1. - t,
            Self::Smooth => t * t * (3. - 2. * t),
            Self::Quadratic => t * t,
            Self::Step => {
                if t >= 0.5 {
                    1.
                } else {
                    0.
                }
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScoreTerm {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor: Option<Sensor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<FactField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default = "unit_range", skip_serializing_if = "is_unit_range")]
    pub range: [f32; 2],
    #[serde(default, skip_serializing_if = "ResponseCurve::is_default")]
    pub curve: ResponseCurve,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub weight: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub missing: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Mode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_ticks: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown: Option<u32>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    /// Entering this mode can interrupt an interruptible current mode before `minTicks`.
    #[serde(skip_serializing_if = "is_false")]
    pub interrupt: bool,
    /// Whether this mode can be interrupted before `minTicks` (default true).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub interruptible: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub score: Vec<ScoreTerm>,
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub base_score: f32,
    #[serde(skip_serializing_if = "is_zero_f32")]
    pub stay_bonus: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
impl Default for Mode {
    fn default() -> Self {
        Self {
            min_ticks: None,
            timeout: None,
            cooldown: None,
            priority: 0,
            interrupt: false,
            interruptible: true,
            score: vec![],
            base_score: 0.,
            stay_bonus: 0.,
            data: None,
        }
    }
}
impl Mode {
    pub fn has_utility(&self) -> bool {
        !self.score.is_empty() || self.base_score != 0.
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transition {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<PolicyCondition>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_timeout: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub interrupt: bool,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    pub entry: String,
    pub modes: Map<String, Mode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

/// Entity-owned NPC agent and policy component (`Components.policy` -> `"Policy"`).
/// Works inside self-contained NPC prefabs without requiring global `play.npc.agents` wiring.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyBinding {
    /// Named policy in `play.npc.policies`. Mutually exclusive with `inline`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    /// Inline policy carried directly on the entity/prefab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline: Option<Policy>,
    /// Optional perception profile in `play.npc.profiles`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<u32>,
    /// Optional entry mode override (must exist in the resolved policy).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
}
impl Default for PolicyBinding {
    fn default() -> Self {
        Self {
            policy: None,
            inline: None,
            profile: None,
            targets: vec![],
            team: None,
            phase: None,
            entry: None,
            enabled: true,
        }
    }
}

/// Compact saved policy cursor exposed on `f.npc.agents.<id>.policy` and SDK `c.npc.policy`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PolicyCursor {
    pub policy: String,
    pub mode: String,
    pub since: u32,
    pub ticks_in_mode: u32,
    pub serial: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    #[serde(default)]
    pub cooldowns: Map<String, u32>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub scores: Map<String, f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Clone, Debug)]
pub(super) struct BoundPolicy {
    pub name: String,
    pub policy: Arc<Policy>,
    pub entry: String,
    pub enabled: bool,
}
impl BoundPolicy {
    pub(super) fn initial_cursor(&self) -> PolicyCursor {
        PolicyCursor {
            policy: self.name.clone(),
            mode: self.entry.clone(),
            since: 0,
            ticks_in_mode: 0,
            serial: 0,
            previous_mode: None,
            reason: None,
            score: None,
            cooldowns: Map::new(),
            scores: Map::new(),
            data: self
                .policy
                .modes
                .get(&self.entry)
                .and_then(|m| m.data.clone()),
        }
    }
}

fn check_optional_filters(
    sensor: Option<Sensor>,
    fact: Option<&str>,
    category: Option<&str>,
    target: Option<&str>,
    tag: Option<&str>,
) -> Result<()> {
    if sensor.is_some() == fact.is_some() {
        return Err("supply exactly one of sensor or fact".into());
    }
    if let Some(k) = fact
        && !name(k)
    {
        return Err(format!("invalid fact key {k}"));
    }
    if let Some(k) = category {
        if !name(k) {
            return Err(format!("invalid sound category {k}"));
        }
        if !matches!(
            sensor,
            Some(
                Sensor::HasHeard
                    | Sensor::HeardCount
                    | Sensor::MaxHeardIntensity
                    | Sensor::NearestHeardDistance
            )
        ) {
            return Err("category applies only to heard sensors".into());
        }
    }
    if let Some(k) = target {
        if !name(k) {
            return Err(format!("invalid target ID {k}"));
        }
        if !matches!(
            sensor,
            Some(
                Sensor::HasVisible
                    | Sensor::VisibleCount
                    | Sensor::NearestVisibleDistance
                    | Sensor::MaxVisibleExposure
                    | Sensor::HasProximity
                    | Sensor::ProximityCount
                    | Sensor::NearestProximityDistance
            )
        ) {
            return Err("target applies only to visible or proximity sensors".into());
        }
    }
    if let Some(k) = tag {
        if !name(k) {
            return Err(format!("invalid spot tag {k}"));
        }
        if !matches!(sensor, Some(Sensor::HasClaim | Sensor::ClaimCount)) {
            return Err("tag applies only to claim sensors".into());
        }
    }
    Ok(())
}

impl PolicyCondition {
    pub fn validate(&self) -> Result<()> {
        if let Some(n) = &self.name
            && !label(n)
        {
            return Err("condition name must be 1–128 non-blank bytes".into());
        }
        check_optional_filters(
            self.sensor,
            self.fact.as_deref(),
            self.category.as_deref(),
            self.target.as_deref(),
            self.tag.as_deref(),
        )?;
        if self.sensor.is_some() && (self.field.is_some() || self.exists.is_some()) {
            return Err("field and exists apply only to fact conditions".into());
        }
        if let Some(sensor) = self.sensor {
            if sensor.is_bool() {
                if self
                    .op
                    .is_some_and(|op| !matches!(op, CompareOp::Eq | CompareOp::Ne))
                {
                    return Err("boolean sensor only accepts == or !=".into());
                }
                if self.value.as_ref().is_some_and(|v| !v.is_boolean()) {
                    return Err("boolean sensor expects a boolean value".into());
                }
            } else {
                if self.op.is_none() {
                    return Err("numeric sensor requires an op (>, >=, <, <=, ==, !=)".into());
                }
                let Some(n) = self.value.as_ref().and_then(Value::as_f64) else {
                    return Err("numeric sensor requires a finite numeric value".into());
                };
                if !n.is_finite() || n.abs() > 1e9 {
                    return Err("numeric sensor value outside ±1e9".into());
                }
            }
        } else {
            if self.exists.is_some() {
                if self.op.is_some() || self.value.is_some() || self.field.is_some() {
                    return Err("exists shorthand cannot be combined with op, value or field".into());
                }
                return Ok(());
            }
            match self.field.unwrap_or(FactField::Value) {
                FactField::Exists => {
                    if self
                        .op
                        .is_some_and(|op| !matches!(op, CompareOp::Eq | CompareOp::Ne))
                    {
                        return Err("fact exists only accepts == or !=".into());
                    }
                    if self.value.as_ref().is_some_and(|v| !v.is_boolean()) {
                        return Err("fact exists expects a boolean value".into());
                    }
                }
                FactField::Confidence | FactField::Age => {
                    if self.op.is_none() {
                        return Err("fact confidence/age requires an op".into());
                    }
                    let Some(n) = self.value.as_ref().and_then(Value::as_f64) else {
                        return Err("fact confidence/age requires a finite numeric value".into());
                    };
                    if !n.is_finite() || n.abs() > 1e9 {
                        return Err("fact numeric comparison outside ±1e9".into());
                    }
                }
                FactField::Value => {
                    if let Some(v) = &self.value {
                        if let Some(n) = v.as_f64() {
                            if !n.is_finite() || n.abs() > 1e9 {
                                return Err("fact value outside ±1e9".into());
                            }
                            if self.op.is_none() {
                                return Err("numeric fact comparison requires an op".into());
                            }
                        } else if v.is_boolean() || v.is_string() {
                            if self
                                .op
                                .is_some_and(|op| !matches!(op, CompareOp::Eq | CompareOp::Ne))
                            {
                                return Err(
                                    "boolean/string fact comparison only accepts == or !=".into(),
                                );
                            }
                        } else {
                            return Err("fact value must be a boolean, finite number or string".into());
                        }
                    } else if self.op.is_some() {
                        return Err("op requires a value".into());
                    }
                }
            }
        }
        Ok(())
    }

    fn default_name(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if let Some(s) = self.sensor {
            let mut out = format!("sensor.{}", s.key());
            if let Some(c) = &self.category {
                out.push(':');
                out.push_str(c);
            } else if let Some(t) = &self.target {
                out.push(':');
                out.push_str(t);
            } else if let Some(t) = &self.tag {
                out.push(':');
                out.push_str(t);
            }
            out
        } else {
            let key = self.fact.as_deref().unwrap_or("fact");
            match self.field.unwrap_or(FactField::Value) {
                FactField::Value => format!("fact.{key}"),
                FactField::Exists => format!("fact.{key}.exists"),
                FactField::Confidence => format!("fact.{key}.confidence"),
                FactField::Age => format!("fact.{key}.age"),
            }
        }
    }

    fn evaluate(
        &self,
        obs: &Observation,
        tick: u32,
        ticks_in_mode: u32,
    ) -> (bool, Option<Value>, Option<Value>) {
        if let Some(sensor) = self.sensor {
            if sensor.is_bool() {
                let actual = sample_bool_sensor(
                    obs,
                    sensor,
                    self.category.as_deref(),
                    self.target.as_deref(),
                    self.tag.as_deref(),
                );
                let wanted = self.value.as_ref().and_then(Value::as_bool).unwrap_or(true);
                let passed = (actual == wanted) != (self.op == Some(CompareOp::Ne));
                return (passed, Some(json!(actual)), Some(json!(wanted)));
            }
            let actual = sample_numeric_sensor(
                obs,
                sensor,
                self.category.as_deref(),
                self.target.as_deref(),
                self.tag.as_deref(),
                ticks_in_mode,
            );
            let rhs = self.value.as_ref().and_then(Value::as_f64).unwrap_or(0.);
            let op = self.op.unwrap_or(CompareOp::Eq);
            let passed = actual.is_some_and(|lhs| op.eval_f64(lhs, rhs));
            let expected = Some(json!(format!("{} {}", op.symbol(), rhs)));
            return (passed, actual.map(|v| json!(zero(v as f32))), expected);
        }
        let key = self.fact.as_deref().unwrap_or("");
        let fact = obs.facts.get(key);
        if let Some(want_exists) = self.exists {
            let actual = fact.is_some();
            return (
                actual == want_exists,
                Some(json!(actual)),
                Some(json!(want_exists)),
            );
        }
        match self.field.unwrap_or(FactField::Value) {
            FactField::Exists => {
                let actual = fact.is_some();
                let wanted = self.value.as_ref().and_then(Value::as_bool).unwrap_or(true);
                let passed = (actual == wanted) != (self.op == Some(CompareOp::Ne));
                (passed, Some(json!(actual)), Some(json!(wanted)))
            }
            FactField::Confidence => {
                let actual = fact.map(|f| f64::from(f.confidence));
                let rhs = self.value.as_ref().and_then(Value::as_f64).unwrap_or(0.);
                let op = self.op.unwrap_or(CompareOp::Ge);
                let passed = actual.is_some_and(|lhs| op.eval_f64(lhs, rhs));
                (
                    passed,
                    actual.map(|v| json!(zero(v as f32))),
                    Some(json!(format!("{} {}", op.symbol(), rhs))),
                )
            }
            FactField::Age => {
                let actual = fact.map(|f| f64::from(tick.saturating_sub(f.tick)));
                let rhs = self.value.as_ref().and_then(Value::as_f64).unwrap_or(0.);
                let op = self.op.unwrap_or(CompareOp::Le);
                let passed = actual.is_some_and(|lhs| op.eval_f64(lhs, rhs));
                (
                    passed,
                    actual.map(|v| json!(v as u32)),
                    Some(json!(format!("{} {}", op.symbol(), rhs))),
                )
            }
            FactField::Value => {
                let Some(f) = fact else {
                    let wanted = self.value.clone().or(Some(json!(true)));
                    return (false, Some(Value::Null), wanted);
                };
                match &self.value {
                    None => {
                        let passed = f.value.as_bool().unwrap_or(true);
                        (passed, Some(f.value.clone()), Some(json!(true)))
                    }
                    Some(wanted) if wanted.is_boolean() => {
                        let w = wanted.as_bool().unwrap();
                        let passed = f
                            .value
                            .as_bool()
                            .is_some_and(|a| (a == w) != (self.op == Some(CompareOp::Ne)));
                        (passed, Some(f.value.clone()), Some(json!(w)))
                    }
                    Some(wanted) if wanted.is_string() => {
                        let w = wanted.as_str().unwrap();
                        let passed = f
                            .value
                            .as_str()
                            .is_some_and(|a| (a == w) != (self.op == Some(CompareOp::Ne)));
                        (passed, Some(f.value.clone()), Some(json!(w)))
                    }
                    Some(wanted) => {
                        let rhs = wanted.as_f64().unwrap_or(0.);
                        let op = self.op.unwrap_or(CompareOp::Eq);
                        let passed = f.value.as_f64().is_some_and(|lhs| op.eval_f64(lhs, rhs));
                        (
                            passed,
                            Some(f.value.clone()),
                            Some(json!(format!("{} {}", op.symbol(), rhs))),
                        )
                    }
                }
            }
        }
    }
}

impl ScoreTerm {
    pub fn validate(&self) -> Result<()> {
        if let Some(n) = &self.name
            && !label(n)
        {
            return Err("score term name must be 1–128 non-blank bytes".into());
        }
        check_optional_filters(
            self.sensor,
            self.fact.as_deref(),
            self.category.as_deref(),
            self.target.as_deref(),
            self.tag.as_deref(),
        )?;
        if self.sensor.is_some() && self.field.is_some() {
            return Err("field applies only to fact score terms".into());
        }
        if !finite_bound(self.range[0], 1e6)
            || !finite_bound(self.range[1], 1e6)
            || self.range[1] <= self.range[0]
        {
            return Err("score range requires [min, max] within ±1e6 with min < max".into());
        }
        if !finite_bound(self.weight, 1000.) || !finite_bound(self.missing, 1000.) {
            return Err("score weight and missing fallback must be finite within ±1000".into());
        }
        Ok(())
    }

    fn evaluate(&self, obs: &Observation, tick: u32, ticks_in_mode: u32) -> f64 {
        let raw = if let Some(sensor) = self.sensor {
            if sensor.is_bool() {
                Some(
                    if sample_bool_sensor(
                        obs,
                        sensor,
                        self.category.as_deref(),
                        self.target.as_deref(),
                        self.tag.as_deref(),
                    ) {
                        1.
                    } else {
                        0.
                    },
                )
            } else {
                sample_numeric_sensor(
                    obs,
                    sensor,
                    self.category.as_deref(),
                    self.target.as_deref(),
                    self.tag.as_deref(),
                    ticks_in_mode,
                )
            }
        } else {
            let key = self.fact.as_deref().unwrap_or("");
            let fact = obs.facts.get(key);
            match self.field.unwrap_or(FactField::Value) {
                FactField::Exists => Some(if fact.is_some() { 1. } else { 0. }),
                FactField::Confidence => fact.map(|f| f64::from(f.confidence)),
                FactField::Age => fact.map(|f| f64::from(tick.saturating_sub(f.tick))),
                FactField::Value => fact.and_then(|f| {
                    f.value
                        .as_f64()
                        .or_else(|| f.value.as_bool().map(|b| if b { 1. } else { 0. }))
                }),
            }
        };
        let Some(x) = raw else {
            return f64::from(self.missing);
        };
        let lo = f64::from(self.range[0]);
        let hi = f64::from(self.range[1]);
        let t = ((x - lo) / (hi - lo)).clamp(0., 1.);
        self.curve.eval(t) * f64::from(self.weight)
    }
}

fn sample_bool_sensor(
    obs: &Observation,
    sensor: Sensor,
    category: Option<&str>,
    target: Option<&str>,
    tag: Option<&str>,
) -> bool {
    match sensor {
        Sensor::HasVisible => obs
            .visible
            .iter()
            .any(|v| target.is_none_or(|id| v.id == id)),
        Sensor::HasProximity => obs
            .proximity
            .iter()
            .any(|v| target.is_none_or(|id| v.id == id)),
        Sensor::HasHeard => obs
            .heard
            .iter()
            .any(|h| category.is_none_or(|c| h.category == c)),
        Sensor::HasClaim => obs
            .claims
            .iter()
            .any(|c| tag.is_none_or(|t| c.tags.iter().any(|x| x == t))),
        _ => false,
    }
}

fn sample_numeric_sensor(
    obs: &Observation,
    sensor: Sensor,
    category: Option<&str>,
    target: Option<&str>,
    tag: Option<&str>,
    ticks_in_mode: u32,
) -> Option<f64> {
    match sensor {
        Sensor::VisibleCount => Some(
            obs.visible
                .iter()
                .filter(|v| target.is_none_or(|id| v.id == id))
                .count() as f64,
        ),
        Sensor::NearestVisibleDistance => obs
            .visible
            .iter()
            .filter(|v| target.is_none_or(|id| v.id == id))
            .map(|v| f64::from(v.distance))
            .min_by(f64::total_cmp),
        Sensor::MaxVisibleExposure => obs
            .visible
            .iter()
            .filter(|v| target.is_none_or(|id| v.id == id))
            .map(|v| f64::from(v.exposure))
            .max_by(f64::total_cmp),
        Sensor::ProximityCount => Some(
            obs.proximity
                .iter()
                .filter(|v| target.is_none_or(|id| v.id == id))
                .count() as f64,
        ),
        Sensor::NearestProximityDistance => obs
            .proximity
            .iter()
            .filter(|v| target.is_none_or(|id| v.id == id))
            .map(|v| f64::from(v.distance))
            .min_by(f64::total_cmp),
        Sensor::HeardCount => Some(
            obs.heard
                .iter()
                .filter(|h| category.is_none_or(|c| h.category == c))
                .count() as f64,
        ),
        Sensor::MaxHeardIntensity => obs
            .heard
            .iter()
            .filter(|h| category.is_none_or(|c| h.category == c))
            .map(|h| f64::from(h.intensity))
            .max_by(f64::total_cmp),
        Sensor::NearestHeardDistance => obs
            .heard
            .iter()
            .filter(|h| category.is_none_or(|c| h.category == c))
            .map(|h| f64::from(h.distance))
            .min_by(f64::total_cmp),
        Sensor::ClaimCount => Some(
            obs.claims
                .iter()
                .filter(|c| tag.is_none_or(|t| c.tags.iter().any(|x| x == t)))
                .count() as f64,
        ),
        Sensor::TicksInMode => Some(f64::from(ticks_in_mode)),
        _ => None,
    }
}

impl Policy {
    pub fn validate(&self) -> Result<()> {
        if self.modes.is_empty() || self.modes.len() > MAX_MODES {
            return Err(format!("expected 1 to {MAX_MODES} modes"));
        }
        if !self.modes.contains_key(&self.entry) {
            return Err(format!("entry names an unknown mode {}", self.entry));
        }
        for (k, mode) in &self.modes {
            if !name(k) {
                return Err(format!("modes.{k}: invalid mode ID"));
            }
            if mode.min_ticks.is_some_and(|v| !(1..=MAX_TICKS).contains(&v))
                || mode.timeout.is_some_and(|v| !(1..=MAX_TICKS).contains(&v))
                || mode.cooldown.is_some_and(|v| !(1..=MAX_TICKS).contains(&v))
                || !(-1_000_000..=1_000_000).contains(&mode.priority)
                || !finite_bound(mode.base_score, 1000.)
                || !finite_bound(mode.stay_bonus, 1000.)
                || mode.score.len() > MAX_SCORE_TERMS
            {
                return Err(format!(
                    "modes.{k}: check minTicks/timeout/cooldown (1–{MAX_TICKS}), priority, scores and max {MAX_SCORE_TERMS} score terms"
                ));
            }
            if let Some(data) = &mode.data
                && serde_json::to_vec(data).map_or(usize::MAX, |v| v.len()) > MAX_MODE_DATA_BYTES
            {
                return Err(format!(
                    "modes.{k}: data exceeds {MAX_MODE_DATA_BYTES} bytes"
                ));
            }
            for (i, term) in mode.score.iter().enumerate() {
                term.validate()
                    .map_err(|e| format!("modes.{k}.score[{i}]: {e}"))?;
            }
        }
        if self.transitions.len() > MAX_TRANSITIONS {
            return Err(format!("expected at most {MAX_TRANSITIONS} transitions"));
        }
        for (i, t) in self.transitions.iter().enumerate() {
            if t.from != ANY && !self.modes.contains_key(&t.from) {
                return Err(format!(
                    "transitions[{i}]: unknown source mode {}",
                    t.from
                ));
            }
            if !self.modes.contains_key(&t.to) {
                return Err(format!(
                    "transitions[{i}]: unknown destination mode {}",
                    t.to
                ));
            }
            if t.from == t.to {
                return Err(format!("transitions[{i}]: transition cannot target itself"));
            }
            if t.when.is_empty() && !t.on_timeout {
                return Err(format!(
                    "transitions[{i}]: supply at least one condition in when or set onTimeout:true"
                ));
            }
            if t.when.len() > MAX_CONDITIONS {
                return Err(format!(
                    "transitions[{i}]: at most {MAX_CONDITIONS} conditions per transition"
                ));
            }
            if t.on_timeout && t.from != ANY && self.modes[&t.from].timeout.is_none() {
                return Err(format!(
                    "transitions[{i}]: onTimeout requires modes.{}.timeout",
                    t.from
                ));
            }
            if !(-1_000_000..=1_000_000).contains(&t.priority) {
                return Err(format!("transitions[{i}]: priority outside ±1,000,000"));
            }
            if let Some(reason) = &t.reason
                && (reason.trim().is_empty() || reason.len() > 2048)
            {
                return Err(format!(
                    "transitions[{i}]: reason must be 1–2048 non-blank bytes"
                ));
            }
            for (j, c) in t.when.iter().enumerate() {
                c.validate()
                    .map_err(|e| format!("transitions[{i}].when[{j}]: {e}"))?;
            }
        }
        Ok(())
    }

    pub fn referenced_facts(&self) -> Set<String> {
        let mut keys = Set::new();
        for mode in self.modes.values() {
            for term in &mode.score {
                if let Some(k) = &term.fact {
                    keys.insert(k.clone());
                }
            }
        }
        for t in &self.transitions {
            for c in &t.when {
                if let Some(k) = &c.fact {
                    keys.insert(k.clone());
                }
            }
        }
        keys
    }
}

impl PolicyBinding {
    pub fn validate(
        &self,
        entity_id: &str,
        config: Option<&Config>,
        policies: &Map<String, Policy>,
    ) -> Result<()> {
        if self.policy.is_some() && self.inline.is_some() {
            return Err(format!(
                "Policy.{entity_id}: supply either policy or inline, not both"
            ));
        }
        if let Some(ref k) = self.policy {
            if !name(k) {
                return Err(format!("Policy.{entity_id}: invalid policy ID {k}"));
            }
            let Some(p) = policies.get(k) else {
                return Err(format!(
                    "Policy.{entity_id}: unknown policy {k} in play.npc.policies"
                ));
            };
            if let Some(entry) = &self.entry
                && !p.modes.contains_key(entry)
            {
                return Err(format!(
                    "Policy.{entity_id}: entry {entry} is not a mode in policy {k}"
                ));
            }
        }
        if let Some(inline) = &self.inline {
            inline
                .validate()
                .map_err(|e| format!("Policy.{entity_id}.inline: {e}"))?;
            if let Some(entry) = &self.entry
                && !inline.modes.contains_key(entry)
            {
                return Err(format!(
                    "Policy.{entity_id}: entry {entry} is not a mode in inline policy"
                ));
            }
        }
        if self.policy.is_none() && self.inline.is_none() && self.entry.is_some() {
            return Err(format!(
                "Policy.{entity_id}: entry requires a policy or inline definition"
            ));
        }
        if let Some(ref prof) = self.profile {
            if !name(prof) {
                return Err(format!("Policy.{entity_id}: invalid profile ID {prof}"));
            }
            if let Some(cfg) = config
                && !cfg.profiles.contains_key(prof)
            {
                return Err(format!(
                    "Policy.{entity_id}: unknown profile {prof} in play.npc.profiles"
                ));
            }
        }
        if !config::valid_list(&self.targets)
            || self.team.as_ref().is_some_and(|v| !name(v))
            || self.phase.is_some_and(|v| v >= MAX_TICKS)
        {
            return Err(format!(
                "Policy.{entity_id}: invalid targets, team or phase"
            ));
        }
        Ok(())
    }
}

fn push_condition(
    out: &mut Vec<Condition>,
    names: &mut Set<String>,
    base_name: String,
    passed: bool,
    value: Option<Value>,
    expected: Option<Value>,
) {
    if out.len() >= 32 {
        return;
    }
    let mut unique = base_name.clone();
    let mut idx = 2u32;
    while !names.insert(unique.clone()) {
        unique = format!("{base_name}#{idx}");
        idx += 1;
    }
    if unique.len() > 128 {
        unique.truncate(128);
        if !names.insert(unique.clone()) {
            return;
        }
    }
    out.push(Condition {
        name: unique,
        passed,
        value,
        expected,
    });
}

fn push_rejected(out: &mut Vec<Alternative>, name: String, reason: String) {
    if out.len() >= 32 {
        return;
    }
    let mut n = name;
    if n.len() > 128 {
        n.truncate(128);
    }
    let mut r = reason;
    if r.len() > 512 {
        r.truncate(512);
    }
    out.push(Alternative::Detail { name: n, reason: r });
}

/// Ensure auto-generated policy decisions always fit within `Decision`'s 4096-byte trace cap.
fn fit_decision(d: &mut Decision) {
    while serde_json::to_vec(d).map_or(usize::MAX, |v| v.len()) > 4096 {
        if !d.inputs.is_empty() {
            d.inputs.clear();
        } else if d.rejected.len() > 4 {
            d.rejected.pop();
        } else if d.conditions.len() > 4 {
            d.conditions.pop();
        } else {
            d.rejected.clear();
            d.conditions.truncate(2);
            break;
        }
    }
}

impl NpcStorage {
    pub(super) fn evaluate_policies(&mut self, s: &Scope<'_>) {
        let tick = self.tick;
        for (id, bound) in &s.plan.policies {
            let Some(state) = self.agents.get_mut(id) else {
                continue;
            };
            state.pending_decision = None;
            state.cooldown_until.retain(|_, &mut until| until > tick);
            let cursor = state
                .view
                .policy
                .get_or_insert_with(|| bound.initial_cursor());
            cursor.ticks_in_mode = tick.saturating_sub(cursor.since);
            cursor.cooldowns = state
                .cooldown_until
                .iter()
                .map(|(k, &until)| (k.clone(), until - tick))
                .collect();
            if !state.view.decide || !bound.enabled {
                continue;
            }
            let decision = step_policy(id, bound, state, tick);
            state.pending_decision = Some(decision);
        }
    }
}

fn step_policy(agent_id: &str, bound: &BoundPolicy, state: &mut AgentState, tick: u32) -> Decision {
    let policy = &bound.policy;
    let current = state
        .view
        .policy
        .as_ref()
        .map_or_else(|| bound.entry.clone(), |c| c.mode.clone());
    let since = state.view.policy.as_ref().map_or(0, |c| c.since);
    let ticks_in_mode = tick.saturating_sub(since);
    let current_mode = &policy.modes[&current];
    let timed_out = current_mode.timeout.is_some_and(|t| ticks_in_mode >= t);
    let locked = current_mode.min_ticks.is_some_and(|m| ticks_in_mode < m);

    let mut conditions = Vec::new();
    let mut cond_names = Set::new();
    let mut rejected = Vec::new();
    let mut inputs = Map::new();
    inputs.insert("from".into(), json!(current));
    inputs.insert("ticksInMode".into(), json!(ticks_in_mode));
    if timed_out {
        inputs.insert("timedOut".into(), json!(true));
    }

    // 1. Evaluate applicable transitions in deterministic (priority desc, index asc) order.
    let mut applicable: Vec<(usize, &Transition)> = policy
        .transitions
        .iter()
        .enumerate()
        .filter(|(_, t)| t.from == current || (t.from == ANY && t.to != current))
        .collect();
    applicable.sort_by(|a, b| b.1.priority.cmp(&a.1.priority).then_with(|| a.0.cmp(&b.0)));

    let mut chosen: Option<(String, String, Option<f32>)> = None;
    let mut blocked_by_min_ticks = false;

    for (_, t) in &applicable {
        let target_mode = &policy.modes[&t.to];
        let is_interrupt = t.interrupt || target_mode.interrupt;

        if state
            .cooldown_until
            .get(&t.to)
            .is_some_and(|&until| until > tick)
        {
            push_rejected(&mut rejected, t.to.clone(), "cooldown".into());
            continue;
        }
        if locked && !timed_out {
            let can_interrupt = is_interrupt
                && current_mode.interruptible
                && (!current_mode.interrupt || target_mode.priority > current_mode.priority || t.interrupt);
            if !can_interrupt {
                blocked_by_min_ticks = true;
                let why = if is_interrupt && !current_mode.interruptible {
                    "uninterruptible"
                } else {
                    "minTicks"
                };
                push_rejected(&mut rejected, t.to.clone(), why.into());
                continue;
            }
        }
        if t.on_timeout && !timed_out {
            push_rejected(&mut rejected, t.to.clone(), "notTimedOut".into());
            continue;
        }
        let mut all_passed = true;
        let mut first_fail = None;
        for c in &t.when {
            let (passed, val, exp) = c.evaluate(&state.view, tick, ticks_in_mode);
            let cname = c.default_name();
            if !passed && first_fail.is_none() {
                first_fail = Some(cname.clone());
            }
            push_condition(&mut conditions, &mut cond_names, cname, passed, val, exp);
            if !passed {
                all_passed = false;
            }
        }
        if !all_passed {
            push_rejected(
                &mut rejected,
                t.to.clone(),
                format!("condition:{}", first_fail.unwrap_or_else(|| "failed".into())),
            );
            continue;
        }
        let reason = t.reason.clone().unwrap_or_else(|| {
            if t.on_timeout {
                "timeout".into()
            } else if is_interrupt && locked {
                "interrupt".into()
            } else {
                "transition".into()
            }
        });
        chosen = Some((t.to.clone(), reason, None));
        break;
    }

    // 2. Utility scoring when no explicit transition fired and any mode has utility score terms.
    let mut scores = Map::new();
    let has_utility = policy.modes.values().any(Mode::has_utility);
    if has_utility {
        let mut eligible: Vec<(&str, f64, i32, bool)> = Vec::new();
        for (name, m) in &policy.modes {
            let is_current = *name == current;
            if !m.has_utility() && !(is_current && m.stay_bonus != 0.) {
                continue;
            }
            let mut total = f64::from(m.base_score);
            for term in &m.score {
                total += term.evaluate(&state.view, tick, ticks_in_mode);
            }
            if is_current {
                total += f64::from(m.stay_bonus);
            }
            let quantized = zero(total as f32);
            scores.insert(name.clone(), quantized);
            if chosen.is_some() {
                continue;
            }
            if !is_current {
                if state
                    .cooldown_until
                    .get(name)
                    .is_some_and(|&until| until > tick)
                {
                    push_rejected(&mut rejected, name.clone(), "cooldown".into());
                    continue;
                }
                if locked && !timed_out {
                    let can_interrupt = m.interrupt
                        && current_mode.interruptible
                        && m.priority > current_mode.priority;
                    if !can_interrupt {
                        blocked_by_min_ticks = true;
                        push_rejected(
                            &mut rejected,
                            name.clone(),
                            if m.interrupt && !current_mode.interruptible {
                                "uninterruptible".into()
                            } else {
                                "minTicks".into()
                            },
                        );
                        continue;
                    }
                }
            }
            eligible.push((name.as_str(), f64::from(quantized), m.priority, is_current));
        }
        if chosen.is_none() && !eligible.is_empty() {
            eligible.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| b.2.cmp(&a.2))
                    .then_with(|| b.3.cmp(&a.3))
                    .then_with(|| a.0.cmp(b.0))
            });
            let (best_name, best_score, _, best_is_current) = eligible[0];
            for &(loser, score, _, _) in eligible.iter().skip(1) {
                push_rejected(
                    &mut rejected,
                    loser.to_owned(),
                    format!("score {score:.3} < {best_score:.3}"),
                );
            }
            let reason = if best_is_current {
                "stay".to_owned()
            } else if locked && !timed_out {
                "interrupt".to_owned()
            } else {
                "utility".to_owned()
            };
            chosen = Some((best_name.to_owned(), reason, Some(zero(best_score as f32))));
        }
        inputs.insert("scores".into(), json!(&scores));
    }

    let (next_mode, reason, chosen_score) = match chosen {
        Some(v) => v,
        None => (
            current.clone(),
            if blocked_by_min_ticks {
                "minTicks".into()
            } else {
                "stay".into()
            },
            scores.get(&current).copied(),
        ),
    };

    let changed = next_mode != current;
    if changed {
        if let Some(cd) = current_mode.cooldown {
            state.cooldown_until.insert(current.clone(), tick + cd);
        }
    }
    let cursor = state
        .view
        .policy
        .get_or_insert_with(|| bound.initial_cursor());
    if changed {
        cursor.previous_mode = Some(current);
        cursor.mode = next_mode.clone();
        cursor.since = tick;
        cursor.ticks_in_mode = 0;
        cursor.serial = cursor.serial.saturating_add(1);
        cursor.data = policy.modes[&next_mode].data.clone();
    } else {
        cursor.ticks_in_mode = ticks_in_mode;
    }
    cursor.reason = Some(reason.clone());
    cursor.score = chosen_score;
    cursor.scores = scores;
    cursor.cooldowns = state
        .cooldown_until
        .iter()
        .filter(|(_, until)| **until > tick)
        .map(|(k, &until)| (k.clone(), until - tick))
        .collect();

    let mut decision = Decision {
        agent: agent_id.to_owned(),
        selected: next_mode,
        reason: Some(reason),
        conditions,
        rejected,
        inputs,
    };
    fit_decision(&mut decision);
    decision
}
