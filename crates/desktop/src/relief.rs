//! What automatic resolution turns off once the scale is at its floor, ported
//! from `QualityController` in `web/resolution.mjs`. The least noticeable
//! step comes first, and each one adds to those before it.
use crate::pacing::round2;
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
const DEMOTE: f64 = 1.8;
const DEMOTE_WINDOWS: u32 = 2;
const PROMOTE_WINDOWS: u32 = 6;

/// One full timing window at the floor of the render scale.
pub struct Window {
    pub frame: u32,
    pub p90: Option<f64>,
    pub drops: Option<f64>,
    pub memory: bool,
    pub gpu_budget: f64,
    pub interval: f64,
}
pub struct Relief {
    steps: &'static [Step],
    step: usize,
    slow: u32,
    fast: u32,
    last: Value,
}
impl Relief {
    pub fn new(low: bool) -> Self {
        Self { steps: if low { LOW } else { STANDARD }, step: 0, slow: 0, fast: 0, last: Value::Null }
    }
    pub fn active(&self) -> bool {
        self.step > 0
    }
    pub fn clear(&mut self) {
        self.step = 0;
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
        self.active()
            .then(|| Value::Object(self.disabled().into_iter().map(|k| (k.into(), json!(false))).collect::<Map<_, _>>()))
    }
    /// The step as the interface's `display.relief` shows it.
    pub fn summary(&self) -> Value {
        json!({"tier":self.step,"label":self.steps[self.step].label,"disabled":self.disabled()})
    }
    /// For a window at the floor. Returns the change it leads to.
    pub fn evaluate(&mut self, w: &Window) -> Option<Value> {
        let Some(p90) = w.p90 else {
            self.reset_window();
            return None;
        };
        let demote = w.gpu_budget * DEMOTE;
        let promote = (w.gpu_budget * 0.65).min(w.interval * 0.88);
        self.last = json!({"frame":w.frame,"p90":p90,"drops":w.drops,"memory":w.memory,
            "demoteBudget":round2(demote),"promoteBudget":round2(promote),"tier":self.step,"label":self.steps[self.step].label});
        if p90 > demote {
            self.slow += 1;
            self.fast = 0;
        } else if self.active() && !w.memory && p90 < promote && w.drops.is_none_or(|d| d < 0.04) {
            self.fast += 1;
            self.slow = 0;
        } else {
            self.reset_window();
        }
        let from = self.step;
        let reason = if self.slow >= DEMOTE_WINDOWS && self.step + 1 < self.steps.len() {
            self.step += 1;
            "gpu relief"
        } else if self.fast >= PROMOTE_WINDOWS {
            self.step -= 1;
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
        change["label"] = json!(self.steps[self.step].label);
        change["disabled"] = json!(self.disabled());
        Some(change)
    }
    pub fn report(&self) -> Value {
        json!({"active":self.active(),"tier":self.step,"maxTier":self.steps.len()-1,"label":self.steps[self.step].label,
            "disabled":self.disabled(),"last":self.last})
    }
}
