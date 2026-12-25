//! Optional host clocks around one gameplay VM entry. No sample or clock
//! crosses the gameplay boundary. The hook interval includes synchronous host calls.
use serde::Serialize;

#[derive(Clone, Copy, Default, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptTiming {
    pub enter_ms: f64,
    pub marshal_ms: f64,
    pub invoke_ms: f64,
    pub detach_ms: f64,
    pub leave_ms: f64,
    /// What the call took of its budget. This is no time, so reports show it on its own.
    #[serde(skip)]
    pub steps: u64,
}

impl ScriptTiming {
    pub(crate) fn record([a, b, c, d, e, f]: [f64; 6], steps: u64) -> Self {
        Self {
            enter_ms: (b - a).max(0.),
            marshal_ms: (c - b).max(0.),
            invoke_ms: (d - c).max(0.),
            detach_ms: (e - d).max(0.),
            leave_ms: (f - e).max(0.),
            steps,
        }
    }

    pub(crate) fn include(&mut self, sample: &Self) {
        self.enter_ms += sample.enter_ms;
        self.marshal_ms += sample.marshal_ms;
        self.invoke_ms += sample.invoke_ms;
        self.detach_ms += sample.detach_ms;
        self.leave_ms += sample.leave_ms;
        self.steps += sample.steps;
    }
}
