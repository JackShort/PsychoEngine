//! Device state belongs to the host. The simulation receives only normalized
//! action names and levels, exactly as from `web/input.mjs`: an edge is
//! retired when a frame advances at least one tick.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

pub fn clamp(v: f64) -> f64 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}
/// `Math.round` in the page: halves go toward positive infinity.
pub fn round3(v: f64) -> f64 {
    (v * 1000. + 0.5).floor() / 1000.
}

/// One signed half of an axis or one action, as `Game::bindings` resolves it.
#[derive(Clone, Debug, PartialEq)]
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
                    keys: b["keys"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|k| k.as_str().map(String::from))
                        .collect(),
                    button: b["button"].as_u64().map(|v| v as u32),
                    mouse: b["mouse"].as_u64().map(|v| v as u32),
                })
            })
            .collect()
    }
}

#[derive(Default)]
struct Edge {
    value: f64,
    confirmed: f64,
    levels: VecDeque<f64>,
}
/// Analog devices are sampled continuously. Key, pointer and button
/// transitions use a queue so a short tap and its release never cancel.
#[derive(Default)]
pub struct ActionQueue {
    sources: Vec<(String, Binding)>,
    edges: Vec<(String, Edge)>,
    sent: Vec<(String, f64)>,
    pub dropped: u32,
}
impl ActionQueue {
    pub fn clear(&mut self) {
        self.sources.clear();
        self.edges.clear();
        self.sent.clear();
    }
    pub fn source(&self, source: &str) -> Option<&Binding> {
        self.sources.iter().find(|(s, _)| s == source).map(|(_, b)| b)
    }
    /// Returns the summed level of the binding's id when the source changed.
    pub fn set(&mut self, source: &str, binding: &Binding, down: bool) -> Option<f64> {
        let at = self.sources.iter().position(|(s, _)| s == source);
        if down == at.is_some() {
            return None;
        }
        match at {
            Some(i) => {
                self.sources.remove(i);
            }
            None => self.sources.push((source.into(), binding.clone())),
        }
        let value = clamp(
            self.sources
                .iter()
                .filter(|(_, b)| b.id == binding.id)
                .map(|(_, b)| b.sign)
                .sum(),
        );
        let at = match self.edges.iter().position(|(id, _)| *id == binding.id) {
            Some(i) => i,
            None => {
                self.edges.push((binding.id.clone(), Edge::default()));
                self.edges.len() - 1
            }
        };
        let q = &mut self.edges[at].1;
        if q.value == value {
            return Some(value);
        }
        q.value = value;
        // Axis reversals should respond immediately without a forced neutral tick.
        let n = q.levels.len();
        let prior = if n >= 2 { q.levels[n - 2] } else { q.confirmed };
        if !binding.action && value * prior < 0. && q.levels.back() == Some(&0.) {
            q.levels.pop_back();
        }
        if q.levels.len() >= 24 {
            q.levels.drain(1..3);
            self.dropped += 2;
        }
        q.levels.push_back(value);
        Some(value)
    }
    pub fn sample(&mut self, analog: BTreeMap<String, f64>) -> Map<String, Value> {
        let mut levels = analog;
        self.sent.clear();
        for (id, q) in &self.edges {
            let v = q.levels.front().copied().unwrap_or(q.value);
            if !q.levels.is_empty() {
                self.sent.push((id.clone(), v));
            }
            let level = levels.entry(id.clone()).or_insert(0.);
            *level = clamp(*level + v);
        }
        levels
            .into_iter()
            .map(|(k, v)| (k, round3(clamp(v))))
            .filter(|(_, v)| *v != 0.)
            .map(|(k, v)| (k, json!(v)))
            .collect()
    }
    pub fn commit(&mut self) {
        for (id, v) in std::mem::take(&mut self.sent) {
            if let Some((_, q)) = self.edges.iter_mut().find(|(e, _)| *e == id) {
                q.confirmed = v;
                if q.levels.front() == Some(&v) {
                    q.levels.pop_front();
                }
            }
        }
    }
}

pub fn radial(x: f64, y: f64, deadzone: f64) -> (f64, f64) {
    let length = x.hypot(y);
    if !length.is_finite() || length <= deadzone {
        return (0., 0.);
    }
    let k = clamp((length - deadzone) / (1. - deadzone)) / length;
    (x * k, y * k)
}

/// A controller in the page's standard layout: sixteen buttons from A to
/// D-pad right, then the left and right sticks with down and right positive.
#[derive(Clone, Default, PartialEq)]
pub struct Pad {
    pub id: String,
    pub buttons: [f64; 16],
    pub axes: [f64; 4],
}

/// Each controller must pass through neutral after attachment, a focus
/// change, or leaving a modal UI.
#[derive(Default)]
pub struct PadAdapter {
    pub id: Option<String>,
    pressed: [bool; 16],
    blocked: HashSet<usize>,
    neutral: [bool; 2],
    mapped: BTreeMap<usize, Binding>,
    menu: Option<bool>,
}
impl PadAdapter {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn detach(&mut self, queue: &mut ActionQueue) {
        for (index, binding) in std::mem::take(&mut self.mapped) {
            queue.set(&format!("pad{index}"), &binding, false);
        }
        self.reset();
    }
    /// Returns analog levels. Menu keys go to `route` as UI events.
    pub fn poll(
        &mut self,
        pad: Option<&Pad>,
        controls: &Value,
        bindings: &[Binding],
        menu: bool,
        queue: &mut ActionQueue,
        mut route: impl FnMut(&'static str),
    ) -> BTreeMap<String, f64> {
        let mut analog = BTreeMap::new();
        let trigger = controls["trigger"].as_f64().unwrap_or(0.5);
        let device = pad.map(|p| p.id.clone());
        if self.id != device || self.menu != Some(menu) {
            self.detach(queue);
            let Some(pad) = pad else { return analog };
            self.id = device;
            self.menu = Some(menu);
            for (i, value) in pad.buttons.iter().enumerate() {
                if *value >= trigger.min(1.) && *value > 0. {
                    self.blocked.insert(i);
                }
            }
        }
        let Some(pad) = pad else { return analog };
        for i in 0..16 {
            let down = pad.buttons[i] > 0. && pad.buttons[i] >= trigger.min(1.);
            if !down {
                self.blocked.remove(&i);
            }
            if self.blocked.contains(&i) || down == self.pressed[i] {
                continue;
            }
            self.pressed[i] = down;
            let action = bindings.iter().find(|b| b.button == Some(i as u32));
            let key = match i {
                0 => Some("Accept"),
                1 => Some("Back"),
                // X lifts and drops a draggable item. The shoulders change tabs.
                2 => Some("Grab"),
                4 => Some("TabPrevious"),
                5 => Some("TabNext"),
                9 => Some(if menu { "Accept" } else { "Back" }),
                12 => Some("DPadUp"),
                13 => Some("DPadDown"),
                14 => Some("DPadLeft"),
                15 => Some("DPadRight"),
                _ => None,
            };
            match (action, key) {
                (Some(action), _) if !menu => {
                    queue.set(&format!("pad{i}"), action, down);
                    if down {
                        self.mapped.insert(i, action.clone());
                    } else {
                        self.mapped.remove(&i);
                    }
                }
                (_, Some(key)) if down && (menu || i == 9) => route(key),
                _ => {}
            }
        }
        if !menu {
            for (offset, base) in [(0, "move"), (2, "look")] {
                if controls[base].is_null() || controls[base] == false {
                    continue;
                }
                let deadzone = controls[format!("{base}Deadzone")].as_f64().unwrap_or(0.17);
                let (x, y) = radial(pad.axes[offset], pad.axes[offset + 1], deadzone);
                if x == 0. && y == 0. {
                    self.neutral[offset / 2] = true;
                }
                if !self.neutral[offset / 2] {
                    continue;
                }
                let invert = base == "look" && controls["invertY"] == true;
                analog.insert(format!("{base}X"), x);
                analog.insert(format!("{base}Y"), if invert { y } else { -y });
            }
        }
        analog
    }
}

/// The page's `KeyboardEvent.code` for a physical key. The names match the
/// variants winit already uses, apart from the platform key.
pub fn code(key: winit::keyboard::PhysicalKey) -> Option<String> {
    let winit::keyboard::PhysicalKey::Code(code) = key else {
        return None;
    };
    let name = format!("{code:?}");
    Some(match name.as_str() {
        "SuperLeft" => "MetaLeft".into(),
        "SuperRight" => "MetaRight".into(),
        _ => name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn binding(id: &str, sign: f64, action: bool) -> Binding {
        Binding {
            id: id.into(),
            reference: format!("{id}{}", if sign < 0. { '-' } else { '+' }),
            sign,
            action,
            keys: vec![],
            button: None,
            mouse: None,
        }
    }
    #[test]
    fn a_tap_survives_until_a_tick_takes_it() {
        let mut q = ActionQueue::default();
        let fire = binding("fire", 1., true);
        q.set("keySpace", &fire, true);
        q.set("keySpace", &fire, false);
        assert_eq!(q.sample(BTreeMap::new())["fire"], 1.0);
        q.commit();
        assert!(q.sample(BTreeMap::new()).is_empty());
        q.commit();
        assert!(q.sample(BTreeMap::new()).is_empty());
    }
    #[test]
    fn an_axis_reverses_without_a_neutral_tick() {
        let mut q = ActionQueue::default();
        let (left, right) = (binding("moveX", -1., false), binding("moveX", 1., false));
        q.set("keyKeyA", &left, true);
        assert_eq!(q.sample(BTreeMap::new())["moveX"], -1.0);
        q.commit();
        q.set("keyKeyA", &left, false);
        q.set("keyKeyD", &right, true);
        assert_eq!(q.sample(BTreeMap::new())["moveX"], 1.0);
    }
    #[test]
    fn opposed_keys_cancel_and_levels_round_like_the_page() {
        let mut q = ActionQueue::default();
        q.set("a", &binding("moveX", -1., false), true);
        q.set("d", &binding("moveX", 1., false), true);
        let analog = BTreeMap::from([("lookX".to_string(), -0.0005), ("lookY".to_string(), 0.33349)]);
        let levels = q.sample(analog);
        assert!(!levels.contains_key("lookX"));
        assert_eq!(levels["lookY"], 0.333);
        // The first press is still queued, then the cancelled level follows.
        assert_eq!(levels["moveX"], -1.0);
        q.commit();
        assert!(!q.sample(BTreeMap::new()).contains_key("moveX"));
    }
    #[test]
    fn a_controller_must_pass_through_neutral() {
        let mut pads = PadAdapter::default();
        let mut q = ActionQueue::default();
        let controls = json!({"move":true,"look":true,"trigger":0.5,"moveDeadzone":0.17,"lookDeadzone":0.17});
        let jump = Binding { button: Some(0), ..binding("jump", 1., true) };
        let mut pad = Pad { id: "0-pad".into(), ..Pad::default() };
        pad.buttons[0] = 1.;
        pad.axes[0] = 1.;
        let analog = pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        assert!(!analog.contains_key("moveX") && q.sample(BTreeMap::new()).is_empty());
        pad.buttons[0] = 0.;
        pad.axes[0] = 0.;
        pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        pad.buttons[0] = 1.;
        pad.axes = [0.6, -0.8, 0., 0.];
        let analog = pads.poll(Some(&pad), &controls, &[jump.clone()], false, &mut q, |_| {});
        assert!((analog["moveX"] - 0.6).abs() < 1e-9 && (analog["moveY"] - 0.8).abs() < 1e-9);
        assert_eq!(q.sample(BTreeMap::new())["jump"], 1.0);
        let mut keys = vec![];
        pad.buttons[0] = 0.;
        pads.poll(Some(&pad), &controls, &[jump.clone()], true, &mut q, |k| keys.push(k));
        pad.buttons[12] = 1.;
        pads.poll(Some(&pad), &controls, &[jump], true, &mut q, |k| keys.push(k));
        assert_eq!(keys, ["DPadUp"]);
    }
}
