//! Authored animation graphs. A state machine picks clips from gameplay
//! parameters on the fixed tick and resolves them to a flat list of weighted
//! clip samples. The evaluator and renderer only ever see that list, so they
//! need no graph definition. The whole cursor is serializable: seek, restore
//! and replay reproduce every clock and fade. Only add, multiply, divide,
//! floor and compare reach a result, which gives the same bits natively and
//! under Wasm.
use super::*;

#[path = "graph/blend.rs"]
mod blend;
pub use blend::{BlendTree, Child, MAX_BLENDS, MAX_CHILDREN};
#[path = "graph/events.rs"]
mod events;
pub use events::{ClipEvent, EventMode, Fired, MAX_CLIP_EVENTS, MAX_EVENT_CLIPS, MAX_FIRED};
#[cfg(test)]
#[path = "graph/tests.rs"]
pub(crate) mod tests;

pub const MAX_GRAPHS: usize = 512;
pub const MAX_STATES: usize = 512;
pub const MAX_TRANSITIONS: usize = 4096;
pub const MAX_PARAMETERS: usize = 512;
pub const MAX_CONDITIONS: usize = 64;
/// Interrupted transitions keep fading out. Exceeding this drops the
/// oldest source, which by then usually carries the least weight.
pub const MAX_FADES: usize = 16;
/// Clips blended into one base pose, after the smallest shares are dropped.
pub const MAX_SAMPLES: usize = 128;
/// Matches the clip name bound of a dynamic presentation.
pub const MAX_CLIP_NAME: usize = crate::visual::MAX_CLIP_NAME;
const ANY: &str = "*";

/// A parameter value as gameplay sets and reads it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Param {
    Bool(bool),
    Number(f32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Parameter {
    Float {
        #[serde(default)]
        default: f32,
    },
    Bool {
        #[serde(default)]
        default: bool,
    },
    /// Stays set until a transition that tests it is taken.
    Trigger,
}
impl Parameter {
    fn initial(&self) -> Param {
        match *self {
            Self::Float { default } => Param::Number(default),
            Self::Bool { default } => Param::Bool(default),
            Self::Trigger => Param::Bool(false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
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

/// A float needs `op` and a number. A bool compares with `value`, default
/// true. A trigger takes neither.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub parameter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<Op>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Param>,
}
impl Condition {
    fn holds(&self, params: &BTreeMap<String, Param>) -> bool {
        match (params.get(&self.parameter), self.op, self.value) {
            (Some(&Param::Bool(set)), op, value) => {
                let wanted = !matches!(value, Some(Param::Bool(false)));
                (set == wanted) != (op == Some(Op::Ne))
            }
            (Some(&Param::Number(x)), Some(op), Some(Param::Number(v))) => match op {
                Op::Gt => x > v,
                Op::Ge => x >= v,
                Op::Lt => x < v,
                Op::Le => x <= v,
                Op::Eq => x == v,
                Op::Ne => x != v,
            },
            _ => false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Curve {
    Linear,
    #[default]
    Smooth,
}
impl Curve {
    fn is_default(&self) -> bool {
        *self == Self::Smooth
    }
    fn weight(self, elapsed: f32, duration: f32) -> f32 {
        let t = (elapsed / duration.max(1e-8)).clamp(0., 1.);
        match self {
            Self::Linear => t,
            Self::Smooth => t * t * (3. - 2. * t),
        }
    }
}

/// Listed in priority order. The first transition whose source, exit time
/// and conditions all hold is taken, at most one per tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// A state name, or `*` for every state except the destination.
    pub from: String,
    pub to: String,
    /// All must hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<Condition>,
    /// Earliest progress of the source state, in plays of its clip. A finite
    /// state ends at 1. A looping state keeps counting past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<f32>,
    /// Crossfade in seconds. The source keeps playing while it fades out.
    #[serde(default, skip_serializing_if = "zero")]
    pub blend: f32,
    #[serde(default, skip_serializing_if = "Curve::is_default")]
    pub curve: Curve,
    /// `"blend"` (default crossfade) or `"inertialize"` (single-pose velocity-preserving decay).
    #[serde(default, skip_serializing_if = "TransitionMode::is_default")]
    pub mode: TransitionMode,
    /// Where the destination starts, as a share of one play.
    #[serde(default, skip_serializing_if = "zero")]
    pub offset: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct State {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// A blend tree from `blends`, in place of a single clip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<String>,
    #[serde(skip_serializing_if = "one")]
    pub speed: f32,
    /// A float parameter that multiplies `speed` every tick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_parameter: Option<String>,
    #[serde(skip_serializing_if = "yes")]
    pub looping: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            clip: None,
            blend: None,
            speed: 1.,
            speed_parameter: None,
            looping: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Graph {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, Parameter>,
    pub entry: String,
    pub states: BTreeMap<String, State>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blends: BTreeMap<String, BlendTree>,
    /// Markers by clip name, in addition to those imported with the model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub events: BTreeMap<String, Vec<ClipEvent>>,
}

fn zero(x: &f32) -> bool {
    *x == 0.
}
fn one(x: &f32) -> bool {
    *x == 1.
}
fn yes(x: &bool) -> bool {
    *x
}
fn number(x: f32) -> bool {
    x.is_finite() && x.abs() <= 1e6
}
fn clip_name(s: &str) -> bool {
    valid_name(s) && s.len() <= MAX_CLIP_NAME
}

impl Graph {
    pub fn validate(&self) -> Result<()> {
        if self.parameters.len() > MAX_PARAMETERS
            || self.parameters.iter().any(|(name, p)| {
                !crate::valid_id(name)
                    || matches!(p, Parameter::Float { default } if !number(*default))
            })
        {
            return Err(format!(
                "expected at most {MAX_PARAMETERS} parameters with stable IDs and finite defaults within ±1e6"
            ));
        }
        if self.blends.len() > MAX_BLENDS {
            return Err(format!("expected at most {MAX_BLENDS} blends"));
        }
        for (name, tree) in &self.blends {
            if !crate::valid_id(name) {
                return Err(format!("blends.{name}: a blend needs a stable ID"));
            }
            tree.validate(&self.parameters)
                .map_err(|e| format!("blends.{name}: {e}"))?;
        }
        if self.states.is_empty() || self.states.len() > MAX_STATES {
            return Err(format!("expected 1 to {MAX_STATES} states"));
        }
        if !self.states.contains_key(&self.entry) {
            return Err(format!("entry names an unknown state {}", self.entry));
        }
        for (name, state) in &self.states {
            self.validate_state(state)
                .map_err(|e| format!("states.{name}: {e}"))?;
            if !crate::valid_id(name) {
                return Err(format!("states.{name}: a state needs a stable ID"));
            }
        }
        if self.transitions.len() > MAX_TRANSITIONS {
            return Err(format!("expected at most {MAX_TRANSITIONS} transitions"));
        }
        for (i, t) in self.transitions.iter().enumerate() {
            self.validate_transition(t)
                .map_err(|e| format!("transitions[{i}]: {e}"))?;
        }
        events::validate(&self.events, &self.clips())
    }

    /// Every clip a state can play, in name order without repeats.
    pub fn clips(&self) -> Vec<&str> {
        let mut names: Vec<&str> = vec![];
        for state in self.states.values() {
            names.extend(state.clip.as_deref());
            if let Some(tree) = state.blend.as_ref().and_then(|k| self.blends.get(k)) {
                names.extend(tree.clips());
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    fn validate_state(&self, state: &State) -> Result<()> {
        match (&state.clip, &state.blend) {
            (Some(clip), None) if clip_name(clip) => {}
            (Some(_), None) => {
                return Err(format!("a clip name needs 1 to {MAX_CLIP_NAME} bytes"));
            }
            (None, Some(blend)) if self.blends.contains_key(blend) => {}
            (None, Some(blend)) => return Err(format!("unknown blend {blend}")),
            _ => return Err("a state needs either a clip or a blend".into()),
        }
        if !(0.0..=32.).contains(&state.speed) {
            return Err("speed must be from 0 to 32".into());
        }
        if let Some(key) = &state.speed_parameter
            && !matches!(self.parameters.get(key), Some(Parameter::Float { .. }))
        {
            return Err(format!("speedParameter {key} must be a float parameter"));
        }
        Ok(())
    }

    fn validate_transition(&self, t: &Transition) -> Result<()> {
        if t.from != ANY && !self.states.contains_key(&t.from) {
            return Err(format!("from names an unknown state {}", t.from));
        }
        if !self.states.contains_key(&t.to) {
            return Err(format!("to names an unknown state {}", t.to));
        }
        if t.when.is_empty() && t.exit.is_none() {
            return Err("needs a condition or an exit time, otherwise it fires at once".into());
        }
        if t.when.len() > MAX_CONDITIONS
            || t.exit.is_some_and(|x| !(0.0..=1000.).contains(&x))
            || !(0.0..=60.).contains(&t.blend)
            || !(0.0..=1.).contains(&t.offset)
        {
            return Err(format!(
                "expected at most {MAX_CONDITIONS} conditions, exit 0..1000, blend 0..60 s and offset 0..1"
            ));
        }
        for c in &t.when {
            let shape = match (self.parameters.get(&c.parameter), c.op, c.value) {
                (None, ..) => return Err(format!("unknown parameter {}", c.parameter)),
                (Some(Parameter::Float { .. }), Some(_), Some(Param::Number(v))) => number(v),
                (Some(Parameter::Bool { .. }), None | Some(Op::Eq | Op::Ne), None | Some(Param::Bool(_))) => true,
                (Some(Parameter::Trigger), None, None) => true,
                _ => false,
            };
            if !shape {
                return Err(format!(
                    "condition on {} must be {{op,value:number}} for a float, an optional {{value:true|false}} for a bool and bare for a trigger",
                    c.parameter
                ));
            }
        }
        Ok(())
    }
}

/// Every graph a game can bind, stored under `play.animation`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Library {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub graphs: BTreeMap<String, Graph>,
}
impl Library {
    pub fn is_empty(&self) -> bool {
        self.graphs.is_empty()
    }
    pub fn validate(&self) -> Result<()> {
        if self.graphs.len() > MAX_GRAPHS {
            return Err(format!("play.animation holds at most {MAX_GRAPHS} graphs"));
        }
        for (id, graph) in &self.graphs {
            if !crate::valid_id(id) {
                return Err(format!("play.animation.graphs.{id}: a graph needs a stable ID"));
            }
            graph
                .validate()
                .map_err(|e| format!("play.animation.graphs.{id}: {e}"))?;
        }
        Ok(())
    }
}

/// A validated graph with its transitions indexed by source state.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub graph: Graph,
    routes: BTreeMap<String, Vec<u16>>,
}
impl Compiled {
    pub fn new(graph: Graph) -> Result<Self> {
        graph.validate()?;
        let routes = graph
            .states
            .keys()
            .map(|name| {
                let list = graph
                    .transitions
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.from == *name || t.from == ANY && t.to != *name)
                    .map(|(i, _)| i as u16)
                    .collect();
                (name.clone(), list)
            })
            .collect();
        Ok(Self { graph, routes })
    }

    pub fn clips(&self) -> Vec<&str> {
        self.graph.clips()
    }

    /// A graph is authored once and bound to any model with these clips.
    pub fn check(&self, clips: &Motion) -> Result<()> {
        if let Some(missing) = self.clips().into_iter().find(|c| !clips.contains_key(*c)) {
            return Err(format!("the model has no clip {missing}"));
        }
        for (clip, list) in &self.graph.events {
            let seconds = clips[clip].seconds;
            if let Some(late) = list.iter().find(|e| e.time > seconds) {
                return Err(format!(
                    "event {} at {} s is past the end of clip {clip} ({seconds} s)",
                    late.name, late.time
                ));
            }
        }
        Ok(())
    }

    fn source<'g>(
        &'g self,
        name: &str,
        params: &BTreeMap<String, Param>,
        clips: &Motion,
    ) -> Result<Source<'g>> {
        let state = self
            .graph
            .states
            .get(name)
            .ok_or_else(|| format!("unknown state {name}"))?;
        let scale = state.speed_parameter.as_ref().map_or(1., |key| {
            match params.get(key) {
                Some(&Param::Number(x)) => x,
                _ => 1.,
            }
        });
        let length = |clip: &str| {
            clips
                .get(clip)
                .map(|c| c.seconds)
                .ok_or_else(|| format!("the model has no clip {clip}"))
        };
        let mut source = Source {
            parts: vec![],
            period: 0.,
            phased: false,
            looping: state.looping,
            speed: (state.speed * scale).clamp(0., 32.),
        };
        if let Some(tree) = state.blend.as_ref().and_then(|k| self.graph.blends.get(k)) {
            let mut shares = vec![];
            tree.weights(params, &mut shares);
            source.phased = true;
            for (child, (clip, share)) in tree.clips().into_iter().zip(shares).enumerate() {
                if share > 0. {
                    let seconds = length(clip)?;
                    // One play of the mix lasts the weighted mean length.
                    source.period += share * seconds;
                    source.parts.push(Part {
                        clip,
                        seconds,
                        share,
                        child: child as u32,
                        fires: tree.events() == EventMode::All,
                    });
                }
            }
            if tree.events() == EventMode::Dominant {
                // The largest share, and the first of equals.
                let mut best = 0;
                for (i, part) in source.parts.iter().enumerate() {
                    if part.share > source.parts[best].share {
                        best = i;
                    }
                }
                source.parts[best].fires = true;
            }
        } else {
            let clip = state.clip.as_deref().ok_or("a state needs a clip or a blend")?;
            source.period = length(clip)?;
            source.parts.push(Part {
                clip,
                seconds: 1.,
                share: 1.,
                child: 0,
                fires: true,
            });
        }
        Ok(source)
    }
}

struct Part<'g> {
    clip: &'g str,
    /// Clip seconds per unit of the state clock: the clip's own length
    /// under a phase clock, one under a clock that already counts seconds.
    seconds: f32,
    share: f32,
    child: u32,
    /// Whether this clip reports its markers while its state is current.
    fires: bool,
}
/// What one state plays this tick, with its parameters already applied.
struct Source<'g> {
    parts: Vec<Part<'g>>,
    /// Seconds for one play of the state.
    period: f32,
    /// A blend counts its clock in plays so that children of different
    /// lengths stay aligned. A single clip counts seconds.
    phased: bool,
    looping: bool,
    speed: f32,
}
impl Source<'_> {
    /// Advance one tick. Returns the interval covered in clock units, with
    /// the end unwrapped past the period so crossed markers can be counted.
    /// Both ends are computed from stored values: the next tick starts on
    /// exactly this tick's end.
    fn advance(&self, clock: &mut f32, cycles: &mut u32, rate: f32) -> (f64, f64) {
        let from = *clock as f64;
        // One play in clock units, and where an unbounded clock would land.
        let (span, next) = if self.phased {
            let next = if self.period > 0. {
                from + (rate * self.speed) as f64 / crate::HZ as f64 / self.period as f64
            } else if self.looping {
                from
            } else {
                1.
            };
            (1f32, next)
        } else {
            (self.period.max(0.), advance(*clock, rate * self.speed) as f64)
        };
        if !self.looping {
            *clock = next.clamp(0., span as f64) as f32;
            let end = *clock as f64;
            return (from.min(end), end);
        }
        if span <= 0. {
            *clock = 0.;
            return (0., 0.);
        }
        let mut wraps = (next / span as f64).floor();
        let mut rest = (next - wraps * span as f64).max(0.) as f32;
        if rest >= span {
            rest = 0.;
            wraps += 1.;
        }
        *clock = rest;
        *cycles = cycles.saturating_add(wraps as u32);
        (from, wraps * span as f64 + rest as f64)
    }
    fn span(&self) -> f32 {
        if self.phased { 1. } else { self.period.max(0.) }
    }
    fn start(&self, offset: f32) -> f32 {
        (offset * self.span()).clamp(0., self.span())
    }
    /// Plays completed, counting a zero-length clip as finished.
    fn progress(&self, clock: f32, cycles: u32) -> f32 {
        if self.span() > 0. {
            cycles as f32 + clock / self.span()
        } else {
            1.
        }
    }
    fn ended(&self, clock: f32) -> bool {
        !self.looping && clock >= self.span()
    }
}

/// One weighted clip in the resolved base pose. The evaluator blends these
/// in order by running share, so the list alone reproduces the pose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub clip: String,
    /// Clip time at the tick boundary.
    pub seconds: f32,
    /// Clip time covered during the tick, for sampling between two ticks
    /// without the previous state.
    pub step: f32,
    pub looping: bool,
    pub weight: f32,
    /// State entry serial and child index. Stable while the state plays.
    pub key: [u32; 2],
}

/// A source state that keeps playing while it fades out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fade {
    pub state: String,
    pub serial: u32,
    pub cycles: u32,
    pub clock: f32,
    pub elapsed: f32,
    pub duration: f32,
    #[serde(default, skip_serializing_if = "Curve::is_default")]
    pub curve: Curve,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enter {
    pub state: String,
    #[serde(default)]
    pub blend: f32,
    #[serde(default)]
    pub offset: f32,
    #[serde(default, skip_serializing_if = "TransitionMode::is_default")]
    pub mode: TransitionMode,
}
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum EnterInput {
    Name(String),
    Full(Enter),
}

/// What gameplay sends under `animation.graph`. A request persists: name
/// the graph once, then send only the parameters that change.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    /// `false` releases the base pose back to the actor's clip.
    pub enabled: Option<bool>,
    pub id: Option<String>,
    pub set: BTreeMap<String, Param>,
    pub fire: Vec<String>,
    /// Jump to a state regardless of transitions, on this tick.
    pub enter: Option<EnterInput>,
    /// Restart at the entry state with default parameters.
    pub reset: bool,
}
impl Request {
    pub(super) fn apply(self, slot: &mut Option<Box<Machine>>) -> Result<()> {
        if self.enabled == Some(false) {
            *slot = None;
            return Ok(());
        }
        let fresh = match (&self.id, slot.as_deref()) {
            (Some(id), Some(m)) => m.id != *id || self.reset,
            (Some(_), None) => true,
            (None, Some(_)) => self.reset,
            (None, None) => return Err("animation.graph needs an id to start".into()),
        };
        if fresh {
            let id = self
                .id
                .or_else(|| slot.as_ref().map(|m| m.id.clone()))
                .unwrap_or_default();
            if !crate::valid_id(&id) {
                return Err("animation.graph.id must be a stable ID".into());
            }
            *slot = Some(Box::new(Machine {
                id,
                ..Default::default()
            }));
        }
        let machine = slot.as_mut().expect("selected above");
        for (key, value) in self.set {
            if !crate::valid_id(&key) || matches!(value, Param::Number(x) if !number(x)) {
                return Err(format!(
                    "animation.graph.set.{key} needs a stable ID and a bool or a finite number within ±1e6"
                ));
            }
            machine.params.insert(key, value);
        }
        for key in self.fire {
            if !crate::valid_id(&key) {
                return Err(format!("animation.graph.fire names an invalid parameter {key}"));
            }
            machine.params.insert(key, Param::Bool(true));
        }
        if machine.params.len() > MAX_PARAMETERS {
            return Err(format!("a graph takes at most {MAX_PARAMETERS} parameters"));
        }
        if let Some(input) = self.enter {
            let enter = match input {
                EnterInput::Name(state) => Enter {
                    state,
                    blend: 0.,
                    offset: 0.,
                    mode: TransitionMode::Blend,
                },
                EnterInput::Full(enter) => enter,
            };
            if !crate::valid_id(&enter.state)
                || !(0.0..=60.).contains(&enter.blend)
                || !(0.0..=1.).contains(&enter.offset)
            {
                return Err(
                    "animation.graph.enter needs a state, blend 0..60 s and offset 0..1".into(),
                );
            }
            machine.enter = Some(enter);
        }
        Ok(())
    }
}

/// The complete cursor of one actor's graph. `samples` and `root` are the
/// outputs of the last step and are replaced on every tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Machine {
    pub id: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Param>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enter: Option<Enter>,
    /// Empty until the first step binds the graph to the actor's model.
    pub state: String,
    /// Counts state entries, so two plays of one state never share a key.
    pub serial: u32,
    /// Tick on which the current state was entered.
    pub since: u32,
    /// Whole plays completed by a looping state.
    pub cycles: u32,
    /// Seconds into the current play. A blend state counts the share of
    /// one play instead, from 0 to 1.
    pub clock: f32,
    /// A finite state has reached its last frame.
    pub ended: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fades: Vec<Fade>,
    /// Active velocity-preserving inertialization decay (no fading sources evaluated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inertialize: Option<Box<Inertialize>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<Sample>,
    /// Markers the destination state passed during the last step.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Fired>,
    /// Model-space root displacement of the last step.
    #[serde(skip_serializing_if = "still")]
    pub root: [f32; 3],
}
fn still(v: &[f32; 3]) -> bool {
    *v == [0.; 3]
}

/// One clip's interval over the tick, before its final weight is known.
struct Track<'g> {
    serial: u32,
    part: Part<'g>,
    /// Created by entering a state on this tick, with no time played yet.
    entered: bool,
    looping: bool,
    from: f64,
    to: f64,
    seconds: f32,
    /// Effective clip playback rate in clip seconds per real second.
    clip_rate: f32,
}

impl<'g> Track<'g> {
    /// Convert an interval of the state clock to this clip's seconds.
    fn new(
        serial: u32,
        looping: bool,
        from: f64,
        to: f64,
        clock: f32,
        clip_rate: f32,
        part: Part<'g>,
    ) -> Self {
        let scale = part.seconds as f64;
        Self {
            serial,
            entered: false,
            looping,
            from: from * scale,
            to: to * scale,
            seconds: (clock as f64 * scale) as f32,
            clip_rate,
            part,
        }
    }
}

fn part_clip_rate(source: &Source<'_>, part: &Part<'_>, rate: f32) -> f32 {
    if source.phased {
        if source.period > 0. {
            (rate * source.speed * part.seconds / source.period).clamp(0., 64.)
        } else {
            0.
        }
    } else {
        (rate * source.speed).clamp(0., 64.)
    }
}

/// The clip a state machine reports as the actor's own.
#[derive(Debug)]
pub struct Lead {
    pub clip: String,
    pub seconds: f32,
}

impl Machine {
    /// Keep exactly the declared parameters, with the declared types.
    fn bind(&mut self, graph: &Graph) -> Result<()> {
        for (name, value) in &self.params {
            let fits = match (graph.parameters.get(name), value) {
                (None, _) => return Err(format!("graph {} has no parameter {name}", self.id)),
                (Some(Parameter::Float { .. }), Param::Number(x)) => number(*x),
                (Some(Parameter::Bool { .. } | Parameter::Trigger), Param::Bool(_)) => true,
                _ => false,
            };
            if !fits {
                return Err(format!(
                    "parameter {name} of graph {} takes {}",
                    self.id,
                    match graph.parameters[name] {
                        Parameter::Float { .. } => "a finite number within ±1e6",
                        _ => "true or false",
                    }
                ));
            }
        }
        for (name, parameter) in &graph.parameters {
            if !self.params.contains_key(name) {
                self.params.insert(name.clone(), parameter.initial());
            }
        }
        Ok(())
    }

    fn weights(&self) -> Vec<(u32, f32)> {
        // Chronological mix: every newer state covers the running blend of
        // all older ones by the progress of the fade that introduced it.
        let n = self.fades.len();
        let progress: Vec<f32> = self
            .fades
            .iter()
            .map(|f| f.curve.weight(f.elapsed, f.duration))
            .collect();
        let mut out = vec![(0, 0.); n + 1];
        out[n] = (self.serial, progress.last().copied().unwrap_or(1.));
        let mut tail = 1.;
        for k in (0..n).rev() {
            tail *= 1. - progress[k];
            let lead = if k == 0 { 1. } else { progress[k - 1] };
            out[k] = (self.fades[k].serial, lead * tail);
        }
        out
    }

    fn enter_state<'g>(
        &mut self,
        graph: &'g Compiled,
        clips: &Motion,
        tracks: &mut Vec<Track<'g>>,
        state: &str,
        offset: f32,
        tick: u32,
        rate: f32,
    ) -> Result<()> {
        let source = graph.source(state, &self.params, clips)?;
        self.state = state.into();
        self.serial = self.serial.wrapping_add(1);
        self.since = tick;
        self.cycles = 0;
        self.clock = source.start(offset);
        self.ended = source.ended(self.clock);
        let at = self.clock as f64;
        let looping = source.looping;
        let parts: Vec<_> = {
            let rates: Vec<f32> = source.parts.iter().map(|p| part_clip_rate(&source, p, rate)).collect();
            source.parts.into_iter().zip(rates).collect()
        };
        for (part, clip_rate) in parts {
            let mut track = Track::new(self.serial, looping, at, at, self.clock, clip_rate, part);
            track.entered = true;
            tracks.push(track);
        }
        Ok(())
    }

    /// Advance one fixed tick: move every clock, take at most one
    /// transition, then resolve the weighted clip list and root motion.
    /// The simulation calls this for every bound actor. A host that owns
    /// its own loop, such as the parity example, may call it directly.
    pub fn step(
        &mut self,
        graph: &Compiled,
        clips: &Motion,
        tick: u32,
        rate: f32,
    ) -> Result<Lead> {
        self.bind(&graph.graph)?;
        self.root = [0.; 3];
        self.events.clear();
        if self.fades.len() > MAX_FADES {
            let extra = self.fades.len() - MAX_FADES;
            self.fades.drain(..extra);
        }
        if self.inertialize.as_deref_mut().is_some_and(|i| !i.step()) {
            self.inertialize = None;
        }
        let mut tracks = Vec::new();
        let mut entered = false;
        let mut progress = 0.;
        if self.state.is_empty() {
            graph.check(clips)?;
            self.enter_state(graph, clips, &mut tracks, &graph.graph.entry, 0., tick, rate)?;
            entered = true;
        } else {
            for fade in &mut self.fades {
                let source = graph.source(&fade.state, &self.params, clips)?;
                let (from, to) = source.advance(&mut fade.clock, &mut fade.cycles, rate);
                fade.elapsed = advance(fade.elapsed, 1.);
                let looping = source.looping;
                let rates: Vec<f32> = source.parts.iter().map(|p| part_clip_rate(&source, p, rate)).collect();
                for (mut part, clip_rate) in source.parts.into_iter().zip(rates) {
                    part.fires = false;
                    tracks.push(Track::new(fade.serial, looping, from, to, fade.clock, clip_rate, part));
                }
            }
            if let Some(done) = self.fades.iter().rposition(|f| f.elapsed >= f.duration) {
                self.fades.drain(..=done);
            }
            let source = graph.source(&self.state, &self.params, clips)?;
            let (from, to) = source.advance(&mut self.clock, &mut self.cycles, rate);
            self.ended = source.ended(self.clock);
            progress = source.progress(self.clock, self.cycles);
            let looping = source.looping;
            let rates: Vec<f32> = source.parts.iter().map(|p| part_clip_rate(&source, p, rate)).collect();
            for (part, clip_rate) in source.parts.into_iter().zip(rates) {
                tracks.push(Track::new(self.serial, looping, from, to, self.clock, clip_rate, part));
            }
        }

        let jump = if let Some(enter) = self.enter.take() {
            if !graph.graph.states.contains_key(&enter.state) {
                return Err(format!("graph {} has no state {}", self.id, enter.state));
            }
            Some((enter.state, enter.blend, Curve::Smooth, enter.offset, enter.mode))
        } else if entered {
            None
        } else {
            let taken = graph.routes.get(&self.state).and_then(|list| {
                list.iter()
                    .map(|&i| &graph.graph.transitions[i as usize])
                    .find(|t| {
                        t.exit.is_none_or(|x| progress >= x)
                            && t.when.iter().all(|c| c.holds(&self.params))
                    })
            });
            taken.map(|t| {
                for c in &t.when {
                    if graph.graph.parameters.get(&c.parameter) == Some(&Parameter::Trigger) {
                        self.params.insert(c.parameter.clone(), Param::Bool(false));
                    }
                }
                (t.to.clone(), t.blend, t.curve, t.offset, t.mode)
            })
        };
        // The state that played through this tick, when another replaces it.
        let mut left = None;
        if let Some((to, blend, curve, offset, mode)) = jump {
            left = Some((self.serial, self.state.clone()));
            if blend > 0. && mode == TransitionMode::Inertialize {
                // Capture outgoing pose boundary, drop all fading clips so only
                // the destination clip evaluates on subsequent frames.
                let old_weights = self.weights();
                let mut from_cut = Vec::new();
                for track in &tracks {
                    let share = old_weights
                        .iter()
                        .find(|(s, _)| *s == track.serial)
                        .map_or(0., |(_, w)| *w)
                        * track.part.share;
                    if share > 0. {
                        from_cut.push(CutSample {
                            clip: Some(track.part.clip.into()),
                            seconds: track.seconds,
                            rate: track.clip_rate,
                            looping: track.looping,
                            weight: share,
                            scaled: false,
                        });
                    }
                }
                self.fades.clear();
                let before_enter = tracks.len();
                self.enter_state(graph, clips, &mut tracks, &to, offset, tick, rate)?;
                let to_cut: Vec<CutSample> = tracks[before_enter..]
                    .iter()
                    .filter(|t| t.part.share > 0.)
                    .map(|t| CutSample {
                        clip: Some(t.part.clip.into()),
                        seconds: t.seconds,
                        rate: t.clip_rate,
                        looping: t.looping,
                        weight: t.part.share,
                        scaled: false,
                    })
                    .collect();
                let prior = self.inertialize.take();
                self.inertialize = Some(Inertialize::chain(prior, self.serial, blend, from_cut, to_cut));
            } else {
                if blend > 0. {
                    if self.fades.len() == MAX_FADES {
                        self.fades.remove(0);
                    }
                    self.fades.push(Fade {
                        state: std::mem::take(&mut self.state),
                        serial: self.serial,
                        cycles: self.cycles,
                        clock: self.clock,
                        elapsed: 0.,
                        duration: blend,
                        curve,
                    });
                } else {
                    self.fades.clear();
                    self.inertialize = None;
                }
                self.enter_state(graph, clips, &mut tracks, &to, offset, tick, rate)?;
            }
        }

        let weights = self.weights();
        let weight = |serial: u32| {
            weights
                .iter()
                .find(|(s, _)| *s == serial)
                .map_or(0., |(_, w)| *w)
        };
        let mut root = Vec3::ZERO;
        let mut lead: Option<&Track> = None;
        self.samples.clear();
        for track in &tracks {
            if track.serial == self.serial
                && lead.is_none_or(|best| track.part.share > best.part.share)
            {
                lead = Some(track);
            }
            let w = weight(track.serial) * track.part.share;
            if !(w > 0.) {
                continue;
            }
            if let Some(clip) = clips.get(track.part.clip) {
                root += clip.delta(track.from as f32, track.to as f32, track.looping) * w;
            }
            self.samples.push(Sample {
                clip: track.part.clip.into(),
                seconds: track.seconds,
                step: (track.to - track.from) as f32,
                looping: track.looping,
                weight: w,
                key: [track.serial, track.part.child],
            });
        }
        while self.samples.len() > MAX_SAMPLES {
            // Drop the smallest share. The newest of equal shares goes first.
            let mut least = 0;
            for (i, s) in self.samples.iter().enumerate() {
                if s.weight <= self.samples[least].weight {
                    least = i;
                }
            }
            self.samples.remove(least);
        }
        self.root = root.to_array();
        let lead = lead.ok_or("a state resolved to no clip")?;

        // The destination fires, never a fading source. A state left on
        // this tick still reports what it passed before the transition, and
        // the state entered reports a marker at its starting time.
        let mut fired: Vec<Fired> = vec![];
        for track in tracks.iter().filter(|t| t.part.fires) {
            let state = match &left {
                Some((serial, name)) if *serial == track.serial => name,
                _ => &self.state,
            };
            let Some(clip) = clips.get(track.part.clip) else {
                continue;
            };
            let share = weight(track.serial) * track.part.share;
            let imported = clip.markers.iter().map(|m| (m.name.as_str(), m.time));
            let authored = graph
                .graph
                .events
                .get(track.part.clip)
                .into_iter()
                .flatten()
                .map(|e| (e.name.as_str(), e.time));
            for (name, time) in imported.chain(authored) {
                events::crossings(
                    time as f64,
                    track.from,
                    track.to,
                    clip.seconds as f64,
                    track.looping,
                    track.entered,
                    |at| {
                        fired.push(Fired {
                            name: name.into(),
                            state: state.clone(),
                            clip: track.part.clip.into(),
                            time,
                            at,
                            weight: share,
                        })
                    },
                );
            }
        }
        // Earliest first. Markers at one instant keep their listed order.
        fired.sort_by(|a, b| a.at.total_cmp(&b.at));
        fired.truncate(MAX_FIRED);
        self.events = fired;
        Ok(Lead {
            clip: lead.part.clip.into(),
            seconds: lead.seconds,
        })
    }

    /// Recover a pose between two ticks. Clocks run backwards from the tick
    /// boundary and each share moves from its previous value.
    pub(super) fn subframe(&mut self, old: Option<&Self>, t: f32) {
        let old = old.filter(|o| o.id == self.id);
        self.inertialize = Inertialize::subframe_from(
            self.inertialize.as_deref(),
            old.and_then(|o| o.inertialize.as_deref()),
            t,
        );
        let cut = self
            .inertialize
            .as_deref()
            .is_some_and(|i| i.serial == self.serial && i.elapsed == 0.);
        for s in &mut self.samples {
            s.seconds -= s.step * (1. - t);
            if !cut {
                let before = old
                    .and_then(|o| o.samples.iter().find(|p| p.key == s.key))
                    .map_or(0., |p| p.weight);
                s.weight = before + (s.weight - before) * t;
            }
        }
    }
}

impl Timelines {
    pub(super) fn compile_graphs(&mut self, p: &Project) {
        let Some(play) = p.game.play.as_ref() else { return };
        for (id, graph) in &play.animation.graphs {
            match Compiled::new(graph.clone()) {
                Ok(compiled) => {
                    self.graphs.insert(id.clone(), std::sync::Arc::new(compiled));
                }
                Err(e) => {
                    self.invalid = Some(format!("play.animation.graphs.{id}: {e}"));
                    return;
                }
            }
        }
    }

    /// Runs after gameplay changes and physics, on ticks where animation is
    /// not frozen. The actor's own clip follows the destination state so
    /// that clip time, duration and child rigs keep working.
    pub(crate) fn drive_graphs(
        &self,
        game: &mut crate::Arcade,
        tick: u32,
        locks: &crate::Locks,
    ) -> Result<()> {
        for (id, pose) in &mut game.poses {
            let Some(animation) = pose.animation.as_mut() else {
                continue;
            };
            let rate = animation.rate;
            let Some(machine) = animation.graph.as_deref_mut() else {
                continue;
            };
            if locks.actors.contains(id) {
                continue;
            }
            let lead = self
                .actors
                .get(id)
                .ok_or_else(|| "an animation graph needs a root model Visual with clips".to_string())
                .and_then(|binding| {
                    let graph = self.graphs.get(&machine.id).ok_or_else(|| {
                        format!("unknown animation graph {}. Add it with animation.set", machine.id)
                    })?;
                    machine.step(graph, &self.clips[&binding.asset], tick, rate)
                })
                .map_err(|e| format!("actors.{id}: {e}"))?;
            pose.clip = Some(lead.clip);
            pose.seconds = lead.seconds;
        }
        Ok(())
    }
}
