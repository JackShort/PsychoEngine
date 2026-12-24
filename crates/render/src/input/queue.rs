//! Bindings and the queue of key, pointer and button transitions.
use super::{Modifiers, Order, clamp, round3};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;

/// The most transitions one action may have waiting for a tick.
const EDGES: usize = 24;

/// One signed half of an axis or one action, as `Game::bindings` resolves it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binding {
    pub id: String,
    pub reference: String,
    pub sign: f64,
    pub action: bool,
    pub keys: Vec<String>,
    pub button: Option<u32>,
    pub mouse: Option<u32>,
}
impl Binding {
    pub fn list(mapping: &Value) -> Vec<Binding> {
        mapping["bindings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some(Binding {
                    id: b["id"].as_str()?.into(),
                    reference: b["ref"].as_str().unwrap_or_default().into(),
                    sign: b["sign"].as_f64().unwrap_or(1.),
                    action: b["action"] == true,
                    keys: b["keys"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(String::from)).collect(),
                    button: b["button"].as_u64().map(|v| v as u32),
                    mouse: b["mouse"].as_u64().map(|v| v as u32),
                })
            })
            .collect()
    }
    /// The same binding for another local seat, whose actions carry `suffix`.
    pub(super) fn seated(&self, suffix: &str) -> Binding {
        if suffix.is_empty() {
            return self.clone();
        }
        let id = format!("{}{suffix}", self.id);
        Binding { reference: format!("{id}{}", if self.sign < 0. { '-' } else { '+' }), id, ..self.clone() }
    }
}

/// A source that was pressed or released, for the player's device trace.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub source: String,
    /// Empty when the interface pressed an axis that has no binding.
    pub binding: String,
    pub action: String,
    pub down: bool,
    /// The action's level from every source that holds it.
    pub value: f64,
}

/// Named analog levels in the order they were first set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels(Vec<(String, f64)>);
impl Levels {
    pub fn get(&self, name: &str) -> f64 {
        self.0.iter().find(|(n, _)| n == name).map_or(0., |(_, v)| *v)
    }
    pub fn set(&mut self, name: &str, value: f64) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, v)) => *v = value,
            None => self.0.push((name.into(), value)),
        }
    }
    /// When several devices drive one level, the largest deflection wins.
    pub fn raise(&mut self, name: &str, value: f64) {
        if value.abs() > self.get(name).abs() {
            self.set(name, value);
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, f64)> {
        self.0.iter().map(|(n, v)| (n.as_str(), *v))
    }
}
impl<S: Into<String>> FromIterator<(S, f64)> for Levels {
    fn from_iter<T: IntoIterator<Item = (S, f64)>>(list: T) -> Self {
        Self(list.into_iter().map(|(n, v)| (n.into(), v)).collect())
    }
}

#[derive(Default)]
struct Edge {
    value: f64,
    confirmed: f64,
    /// Queued `(level, optional_subtick_thousandths)` transitions waiting for a tick.
    levels: VecDeque<(f64, Option<u16>)>,
}
/// Analog devices are sampled continuously. Key, pointer and button
/// transitions use a queue, so a short tap and its release never cancel. A
/// transition is retired when a tick has used it.
#[derive(Default)]
pub struct ActionQueue {
    sources: Vec<(String, Binding, Modifiers)>,
    edges: Vec<(String, Edge)>,
    sent: Vec<(String, f64)>,
    changes: Vec<Change>,
    /// Optional intra-tick fraction (`0..=1000`) stamped onto newly pressed actions.
    subtick: Option<u16>,
    pub dropped: u32,
}
impl ActionQueue {
    pub fn clear(&mut self) {
        self.sources.clear();
        self.edges.clear();
        self.sent.clear();
        self.subtick = None;
    }
    /// Set the quantized intra-tick offset (`[0.0, 1.0]`) to attach to newly
    /// pressed action transitions, or `None` to leave them unstamped.
    pub fn set_subtick(&mut self, fraction: Option<f64>) {
        self.subtick = fraction
            .filter(|f| f.is_finite())
            .map(|f| (f.clamp(0.0, 1.0) * 1000.0).round() as u16);
    }
    pub fn source(&self, source: &str) -> Option<&Binding> {
        self.sources.iter().find(|(s, ..)| s == source).map(|(_, b, _)| b)
    }
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        self.sources.iter().map(|(s, ..)| s.as_str())
    }
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }
    pub fn set(&mut self, source: &str, binding: &Binding, down: bool) {
        self.set_with(source, binding, down, Modifiers::default());
    }
    /// Release exactly what this physical source pressed. The current
    /// modifiers may resolve to a completely different binding by now.
    pub(super) fn release(&mut self, source: &str) {
        if let Some(binding) = self.source(source).cloned() {
            self.set(source, &binding, false);
        }
    }
    pub(super) fn release_modifier(&mut self, released: Modifiers, held: Modifiers) {
        let end: Vec<_> = self.sources.iter()
            .filter(|(_, _, required)| required.lost(released, held))
            .map(|(source, ..)| source.clone()).collect();
        for source in end {
            self.release(&source);
        }
    }
    pub(super) fn set_with(&mut self, source: &str, binding: &Binding, down: bool, required: Modifiers) {
        let at = self.sources.iter().position(|(s, ..)| s == source);
        match (at, down) {
            (Some(i), false) => {
                self.sources.remove(i);
            }
            (None, true) => self.sources.push((source.into(), binding.clone(), required)),
            _ => return,
        }
        let held = self.sources.iter().filter(|(_, b, _)| b.id == binding.id);
        let value = clamp(held.map(|(_, b, _)| if b.sign.is_finite() { b.sign } else { 0. }).sum());
        self.changes.push(Change { source: source.into(), binding: binding.reference.clone(), action: binding.id.clone(), down, value });
        let at = self.edges.iter().position(|(id, _)| *id == binding.id).unwrap_or_else(|| {
            self.edges.push((binding.id.clone(), Edge::default()));
            self.edges.len() - 1
        });
        let q = &mut self.edges[at].1;
        if q.value == value {
            return;
        }
        q.value = value;
        // Axis reversals should respond immediately without a forced neutral tick.
        let n = q.levels.len();
        let prior = if n >= 2 { q.levels[n - 2].0 } else { q.confirmed };
        if !binding.action && value * prior < 0. && q.levels.back().is_some_and(|(v, _)| *v == 0.) {
            q.levels.pop_back();
        }
        if q.levels.len() >= EDGES {
            q.levels.drain(1..3);
            self.dropped += 2;
        }
        let stamp = if down && value != 0. { self.subtick } else { None };
        q.levels.push_back((value, stamp));
    }
    /// The levels to offer the next tick. They repeat until `commit`.
    pub fn sample(&mut self, mut levels: Levels, order: Order) -> Map<String, Value> {
        self.sent.clear();
        for (id, q) in &self.edges {
            let v = q.levels.front().map_or(q.value, |(v, _)| *v);
            if !q.levels.is_empty() {
                self.sent.push((id.clone(), v));
            }
            levels.set(id, clamp(levels.get(id) + v));
        }
        if order == Order::Index {
            levels.0.sort_by(|a, b| a.0.cmp(&b.0));
        }
        levels.0.into_iter().map(|(k, v)| (k, round3(clamp(v)))).filter(|(_, v)| *v != 0.).map(|(k, v)| (k, json!(v))).collect()
    }
    /// Quantized sub-tick offsets (`0.0..=1.0`) for queued rising transitions
    /// offered on the next tick. Empty when no timestamps were recorded.
    pub fn sample_subtick(&self) -> Map<String, Value> {
        let mut out = Map::new();
        for (id, q) in &self.edges {
            if let Some(&(v, Some(stamp))) = q.levels.front()
                && v != 0.
            {
                out.insert(id.clone(), json!(f64::from(stamp) / 1000.0));
            }
        }
        out
    }
    pub fn commit(&mut self) {
        for (id, v) in std::mem::take(&mut self.sent) {
            if let Some((_, q)) = self.edges.iter_mut().find(|(e, _)| *e == id) {
                q.confirmed = v;
                if q.levels.front().is_some_and(|(front, _)| *front == v) {
                    q.levels.pop_front();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{binding, levels};
    use super::*;

    fn sample(q: &mut ActionQueue) -> Value {
        Value::Object(q.sample(Levels::default(), Order::Arrival))
    }

    #[test]
    fn a_tap_survives_until_a_tick_takes_it() {
        let mut q = ActionQueue::default();
        let jump = binding("jump", 1., true);
        for _ in 0..2 {
            q.set("key", &jump, true);
            q.set("key", &jump, false);
        }
        // An unacknowledged tap must survive a skipped frame.
        assert_eq!(sample(&mut q), json!({"jump":1.}));
        for expected in [json!({"jump":1.}), json!({}), json!({"jump":1.}), json!({}), json!({})] {
            assert_eq!(sample(&mut q), expected);
            q.commit();
        }
        q.set("primary", &jump, true);
        q.set("secondary", &jump, true);
        q.set("primary", &jump, false);
        assert_eq!(sample(&mut q), json!({"jump":1.}));
        q.commit();
        assert_eq!(sample(&mut q), json!({"jump":1.}), "one source is still held");
    }
    #[test]
    fn taps_on_an_axis_keep_their_neutral_and_reversals_skip_it() {
        let (forward, back) = (binding("moveY", 1., false), binding("moveY", -1., false));
        for held in [true, false] {
            let mut q = ActionQueue::default();
            q.set("key", &forward, true);
            assert_eq!(sample(&mut q), json!({"moveY":1.}));
            if held {
                q.commit();
            }
            q.set("key", &forward, false);
            sample(&mut q);
            q.set("key", &forward, true);
            q.set("key", &forward, false);
            for expected in if held { vec![0., 1., 0.] } else { vec![1., 0., 1., 0.] } {
                assert_eq!(sample(&mut q).get("moveY").map_or(0., |v| v.as_f64().unwrap()), expected);
                q.commit();
            }
        }
        let mut q = ActionQueue::default();
        q.set("w", &forward, true);
        assert_eq!(sample(&mut q), json!({"moveY":1.}));
        q.commit();
        q.set("w", &forward, false);
        q.set("s", &back, true);
        assert_eq!(sample(&mut q), json!({"moveY":-1.}));
    }
    #[test]
    fn opposed_sources_cancel_and_analog_levels_add_and_round() {
        let mut q = ActionQueue::default();
        q.set("a", &binding("moveX", -1., false), true);
        q.set("d", &binding("moveX", 1., false), true);
        let analog = levels(&[("lookX", -0.0005), ("lookY", 0.33349), ("aim", -2.)]);
        // The first press is still queued, then the cancelled level follows.
        assert_eq!(Value::Object(q.sample(analog, Order::Arrival)), json!({"lookY":0.333,"aim":-1.,"moveX":-1.}));
        q.commit();
        assert_eq!(sample(&mut q), json!({}));
        // A binding without a usable sign does not poison another source.
        q.set("bad", &binding("moveX", f64::NAN, false), true);
        q.set("a", &binding("moveX", -1., false), false);
        assert_eq!(sample(&mut q), json!({"moveX":1.}));
    }
    #[test]
    fn levels_keep_arrival_order_or_sort_by_name() {
        for (order, expected) in [(Order::Arrival, ["zoom", "lookX", "fire"]), (Order::Index, ["fire", "lookX", "zoom"])] {
            let mut q = ActionQueue::default();
            q.set("key", &binding("fire", 1., true), true);
            let out = q.sample(levels(&[("zoom", 1.), ("lookX", 1.)]), order);
            assert_eq!(out.keys().collect::<Vec<_>>(), expected);
        }
    }
    #[test]
    fn a_flood_of_taps_drops_whole_pairs() {
        let mut q = ActionQueue::default();
        let tap = binding("fire", 1., true);
        for i in 0..30 {
            q.set("keySpace", &tap, i % 2 == 0);
        }
        assert_eq!(q.dropped, 6);
        assert_eq!(q.take_changes().len(), 30);
        assert!(q.take_changes().is_empty());
    }
    #[test]
    fn subtick_stamps_survive_skipped_frames_and_retire_on_commit() {
        let mut q = ActionQueue::default();
        let fire = binding("fire", 1., true);
        q.set_subtick(Some(0.4126));
        q.set("mouse0", &fire, true);
        q.set_subtick(None);
        q.set("mouse0", &fire, false);
        assert_eq!(sample(&mut q), json!({"fire": 1.}));
        assert_eq!(Value::Object(q.sample_subtick()), json!({"fire": 0.413}));
        // Uncommitted frame repeats both the action and its sub-tick offset.
        assert_eq!(sample(&mut q), json!({"fire": 1.}));
        assert_eq!(Value::Object(q.sample_subtick()), json!({"fire": 0.413}));
        q.commit();
        // Release transition carries no sub-tick stamp.
        assert_eq!(sample(&mut q), json!({}));
        assert!(q.sample_subtick().is_empty());
    }
}
