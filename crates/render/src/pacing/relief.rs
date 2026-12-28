//! Automatic shading relief shared by desktop and browser. The least
//! noticeable change goes first and each step includes those before it.
use super::round2;
use serde_json::{Map, Value, json};

struct Step {
    label: &'static str,
    /// The renderer's shading switches that this step turns off.
    off: &'static [&'static str],
}
const STANDARD: &[Step] = &[
    Step { label: "full", off: &[] },
    Step { label: "no-mesh-tracing", off: &["meshTracing"] },
    Step { label: "no-sun-detail", off: &["sunDetail"] },
    Step { label: "hard-shadows", off: &["softShadows", "localSoftShadows"] },
    Step { label: "no-ambient-occlusion", off: &["ambientOcclusion"] },
];
/// Compact and Mobile have no mesh tracing or soft shadows to turn off.
const LOW: &[Step] = &[
    Step { label: "full", off: &[] },
    Step { label: "no-sun-detail", off: &["sunDetail"] },
    Step { label: "no-ambient-occlusion", off: &["ambientOcclusion"] },
];
/// Take a step once the GPU needs this many times its budget.
pub(super) const DEMOTE: f64 = 1.8;
/// Pictures come late once they take this many times what they should.
const LATE: f64 = 1.03;
/// And the GPU is why if it works for this share of that time.
const BUSY: f64 = 0.8;
pub(super) const DEMOTE_WINDOWS: u32 = 2;
pub(super) const PROMOTE_WINDOWS: u32 = 6;

/// One full timing window at the floor of the render scale.
pub struct Window {
    pub frame: u32,
    pub p90: Option<f64>,
    pub drops: Option<f64>,
    pub memory: bool,
    pub gpu_budget: f64,
    pub interval: f64,
    /// The GPU time of the middle frame, and how long a picture took on average until the next.
    pub p50: Option<f64>,
    pub pace: Option<f64>,
}
/// A display with many fine lines loses little if the scene is put together from fewer of them,
/// and the interface keeps them all. That comes before any shading goes.
#[derive(Default)]
struct Lines {
    allowed: bool,
    fewer: bool,
    /// The GPU time with all lines before the change, and then how many times as much that was.
    before: Option<f64>,
    gain: Option<f64>,
}
pub struct Relief {
    steps: &'static [Step],
    step: usize,
    lines: Lines,
    slow: u32,
    fast: u32,
    last: Value,
}
impl Relief {
    pub fn new(low: bool) -> Self {
        Self { steps: if low { LOW } else { STANDARD }, step: 0, lines: Lines::default(), slow: 0, fast: 0, last: Value::Null }
    }
    /// Describe the actual ladder without exposing the mutable controller.
    pub(super) fn tiers(low: bool) -> Value {
        let mut policy = Self::new(low);
        let mut rows = Vec::new();
        for step in 0..=policy.max_tier() {
            policy.step = step;
            rows.push(json!({
                "active":policy.active(), "label":policy.label(), "disabled":policy.disabled(),
                "shading":policy.shading().unwrap_or_else(|| json!({}))
            }));
        }
        Value::Array(rows)
    }
    pub fn active(&self) -> bool {
        self.step > 0 || self.lines.fewer
    }
    /// Whether the scene should be put together from fewer lines than the display has.
    pub fn fewer_lines(&self) -> bool {
        self.lines.fewer
    }
    /// Whether that is possible: not if the display has few lines or the player picked a number.
    pub fn allow_fewer_lines(&mut self, allowed: bool) {
        self.lines = Lines { allowed, ..if allowed { std::mem::take(&mut self.lines) } else { Lines::default() } };
    }
    fn label(&self) -> &'static str {
        if self.step == 0 && self.lines.fewer { "fewer-lines" } else { self.steps[self.step].label }
    }
    pub fn clear(&mut self) {
        self.step = 0;
        self.lines = Lines { allowed: self.lines.allowed, ..Lines::default() };
        self.last = Value::Null;
        self.reset_window();
    }
    pub fn reset_window(&mut self) {
        self.slow = 0;
        self.fast = 0;
    }
    fn disabled(&self) -> Vec<&'static str> {
        self.steps[..=self.step].iter().flat_map(|s| s.off).copied().collect()
    }
    /// The switches for the renderer's `shading` option.
    pub fn shading(&self) -> Option<Value> {
        (self.step > 0)
            .then(|| Value::Object(self.disabled().into_iter().map(|k| (k.into(), json!(false))).collect::<Map<_, _>>()))
    }
    /// The step as the interface's `display.relief` shows it.
    pub fn summary(&self) -> Value {
        json!({"tier":self.step,"label":self.label(),"disabled":self.disabled(),"fewerLines":self.lines.fewer})
    }
    /// For a window at the floor. Returns the change it leads to.
    pub fn evaluate(&mut self, w: &Window) -> Option<Value> {
        self.evaluate_with(w, DEMOTE, DEMOTE_WINDOWS, PROMOTE_WINDOWS)
    }
    pub(super) fn tier(&self) -> usize { self.step }
    pub(super) fn max_tier(&self) -> usize { self.steps.len() - 1 }
    pub(super) fn evaluate_with(&mut self, w: &Window, ratio: f64, slow: u32, fast: u32) -> Option<Value> {
        let Some(p90) = w.p90 else {
            self.reset_window();
            return None;
        };
        let demote = w.gpu_budget * ratio;
        let mut promote = (w.gpu_budget * 0.65).min(w.interval * 0.88);
        if self.lines.fewer && self.step == 0 {
            if let Some((before, now)) = self.lines.before.take().zip(w.p50) {
                self.lines.gain = Some((before / now).clamp(1.1, 2.5));
            }
            // All lines come back once they would fit with some room.
            promote = self.lines.gain.map_or(promote, |gain| w.gpu_budget * 1.1 / gain);
        }
        let to_fewer = self.lines.allowed && !self.lines.fewer && self.step == 0;
        // A shade is worth more than the last few pictures a second, but lines are not.
        let late = to_fewer
            && w.pace.zip(w.p50).is_some_and(|(pace, ms)| pace > w.interval * LATE && ms > pace * BUSY);
        self.last = json!({"frame":w.frame,"p90":p90,"drops":w.drops,"memory":w.memory,"pace":w.pace.map(round2),
            "demoteBudget":round2(demote),"promoteBudget":round2(promote),"tier":self.step,"label":self.label()});
        if p90 > demote || late {
            self.slow += 1;
            self.fast = 0;
        } else if self.active() && !w.memory && p90 < promote && w.drops.is_none_or(|d| d < 0.04) {
            self.fast += 1;
            self.slow = 0;
        } else {
            self.reset_window();
        }
        let from = self.step;
        let reason = if self.slow >= slow && to_fewer {
            self.lines = Lines { allowed: true, fewer: true, before: w.p50, gain: None };
            "gpu relief"
        } else if self.slow >= slow && self.step + 1 < self.steps.len() {
            self.step += 1;
            "gpu relief"
        } else if self.fast >= fast && self.step > 0 {
            self.step -= 1;
            "relief headroom"
        } else if self.fast >= fast {
            self.lines = Lines { allowed: true, ..Lines::default() };
            "relief headroom"
        } else {
            return None;
        };
        self.reset_window();
        let mut change = self.last.clone();
        change["kind"] = json!("relief");
        change["reason"] = json!(reason);
        change["fromTier"] = json!(from);
        change["toTier"] = json!(self.step);
        change["label"] = json!(self.label());
        change["fewerLines"] = json!(self.lines.fewer);
        change["disabled"] = json!(self.disabled());
        Some(change)
    }
    pub fn report(&self) -> Value {
        json!({"active":self.active(),"tier":self.step,"maxTier":self.steps.len()-1,"label":self.label(),"fewerLines":self.lines.fewer,
            "disabled":self.disabled(),"last":self.last})
    }
}
