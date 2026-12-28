//! Display cadence shared by the desktop and browser players. Both use the
//! same timing windows and thresholds. The native window also accepts custom
//! refresh rates and high-frequency redraw notifications.
use serde_json::{Value, json};
use wasm_bindgen::prelude::wasm_bindgen;

struct Change {
    display_hz: f64,
    p95: f64,
    samples: usize,
    reason: u8,
}

fn common_rate(hz: f64, web: bool) -> f64 {
    const COMMON: [f64; 19] = [
        24., 30., 48., 50., 60., 72., 75., 80., 90., 96., 100., 120., 144., 165., 180., 240., 300.,
        360., 480.,
    ];
    COMMON
        .into_iter()
        .find(|x| (!web || (*x != 180. && *x != 300.)) && (hz - x).abs() < x * 0.016)
        .unwrap_or((hz + 0.5).floor())
}

/// A display opportunity is one pass of the window's redraw loop. The fixed
/// tick clock and interpolation use real elapsed time, never this rate.
pub struct Cadence {
    base: f64,
    /// `None` is automatic.
    pub limit: Option<f64>,
    pub refresh: f64,
    display: Vec<f64>,
    seen: f64,
    pub selected: f64,
    p80: Option<f64>,
    headroom: u32,
    slow: u32,
    initial: bool,
    times: Vec<f64>,
    next: Option<f64>,
    history: Vec<Value>,
}
impl Cadence {
    pub(crate) fn base_hz(compact: bool) -> f64 {
        if compact { 30. } else { 60. }
    }

    pub fn new(compact: bool, preference: Option<f64>) -> Self {
        let base = Self::base_hz(compact);
        let mut this = Self {
            base,
            limit: None,
            refresh: 1000. / 60.,
            display: vec![],
            seen: 0.,
            selected: base,
            p80: None,
            headroom: 0,
            slow: 0,
            initial: true,
            times: vec![],
            next: None,
            history: vec![],
        };
        if let Some(hz) = preference {
            this.configure(&json!(hz), 0);
        }
        this
    }
    pub fn configure(&mut self, hz: &Value, frame: u32) -> bool {
        if hz == "auto" {
            self.limit = None;
        } else if let Some(v) = hz
            .as_f64()
            .filter(|v| v.is_finite() && (20. ..=1000.).contains(v))
        {
            self.limit = Some(v);
        } else {
            return false;
        }
        self.reset(frame);
        true
    }
    pub fn mode(&self) -> Value {
        self.limit.map_or(json!("auto"), |v| json!(v))
    }
    pub fn reset(&mut self, frame: u32) {
        self.reset_at(f64::from(frame));
    }
    fn reset_at(&mut self, frame: f64) {
        self.seen = frame;
        self.selected = self.limit.unwrap_or(self.base);
        self.p80 = None;
        self.headroom = 0;
        self.slow = 0;
        self.initial = true;
        self.times.clear();
        self.next = None;
    }
    /// The rate the system reports for the window's display. Use it in place
    /// of [`Self::callback`] where the redraw loop does not follow the display.
    pub fn display_rate(&mut self, hz: f64) {
        if hz.is_finite() && (20. ..=1000.).contains(&hz) {
            self.refresh = 1000. / common_rate(hz, false);
        }
    }
    /// When [`Self::due`] next accepts a frame that no input hurries.
    pub fn wake(&self, active: bool) -> f64 {
        let duration = 1000. / if active { self.selected } else { 30. };
        self.next.map_or(0., |next| next - self.slack(duration))
    }
    fn slack(&self, duration: f64) -> f64 {
        0.48 * self.refresh.min(duration)
    }
    /// The median scan time rejects one missed pass or a display transition.
    pub fn callback(&mut self, scan: f64) {
        self.observe(scan, false);
    }
    fn observe(&mut self, scan: f64, web: bool) {
        let min = if web { 1.5 } else { 1. };
        if !(min..=45.).contains(&scan) {
            return;
        }
        self.display.push(scan);
        if self.display.len() >= 32 {
            self.display.sort_by(f64::total_cmp);
            let hz = 1000. / ((self.display[15] + self.display[16]) * 0.5);
            self.refresh = 1000. / common_rate(hz, web);
            self.display.clear();
        }
    }
    fn evaluate(&mut self, frame: f64, gpu: &[impl Copy + Into<f64>]) -> Option<Change> {
        if self.limit.is_some() {
            return None;
        }
        for row in gpu.chunks_exact(12) {
            let (id, cost) = (row[0].into(), row[1].into());
            if id.fract() != 0. || id <= self.seen || id > frame || id > 9_007_199_254_740_991. {
                continue;
            }
            self.seen = id;
            if cost.is_finite() && cost > 0. {
                self.times.push(cost);
            }
        }
        if self.times.len() < 20 {
            return None;
        }
        let samples = self.times.len();
        self.times.sort_by(f64::total_cmp);
        let p80 = self.times[(0.80 * samples as f64).ceil() as usize - 1];
        let p95 = self.times[(0.95 * samples as f64).ceil() as usize - 1];
        self.p80 = Some(p80);
        self.times.clear();
        let display_hz = (1000. / self.refresh + 0.5).floor();
        // Choose a whole number of refreshes per update whenever possible.
        let fast_hz = if self.base == 60. {
            display_hz
        } else {
            display_hz / (display_hz / 45.).ceil()
        };
        let eligible = display_hz >= 80. && fast_hz >= self.base + 5.;
        let ceiling = (1000. / fast_hz * 1.16).min(1000. / self.base * 0.64);
        let strong = self.initial && samples >= 24 && p95 <= 1000. / fast_hz * 0.56;
        self.initial = false;
        self.headroom = if eligible && p80 <= ceiling {
            self.headroom + if strong { 2 } else { 1 }
        } else {
            0
        };
        self.slow = if !eligible || p80 > ceiling * 1.22 {
            self.slow + 1
        } else {
            0
        };
        let next = if !eligible || self.slow >= 2 {
            self.base
        } else if self.headroom >= 2 {
            fast_hz
        } else {
            self.selected
        };
        if next == self.selected {
            return None;
        }
        let reason = if next == self.base {
            1
        } else if strong {
            2
        } else {
            3
        };
        self.selected = next;
        self.next = None;
        Some(Change {
            display_hz,
            p95,
            samples,
            reason,
        })
    }
    pub fn feedback(&mut self, frame: u32, gpu: &[f32]) -> Option<Value> {
        let from = self.selected;
        let Change {
            display_hz,
            p95,
            samples,
            reason,
        } = self.evaluate(f64::from(frame), gpu)?;
        let reason = match reason {
            1 => "pressure",
            2 => "initial headroom",
            _ => "sustained headroom",
        };
        let change = json!({"frame":frame,"from":from,"to":self.selected,"displayHz":display_hz,
            "p80":self.p80,"p95":p95,"samples":samples,"reason":reason});
        self.history.push(change.clone());
        if self.history.len() > 32 {
            self.history.remove(0);
        }
        Some(change)
    }
    /// Drop missed slots instead of piling up catch-up frames.
    pub fn due(&mut self, time: f64, active: bool, has_events: bool) -> bool {
        let duration = 1000. / if active { self.selected } else { 30. };
        let Some(next) = self.next.filter(|next| time - next <= duration) else {
            self.next = Some(time + duration);
            return true;
        };
        let early = time < next - self.slack(duration);
        if early && (active || !has_events) {
            return false;
        }
        self.next = Some(if early {
            time + duration
        } else {
            next + duration
        });
        true
    }
    pub fn report(&self) -> Value {
        json!({"mode":self.mode(),"targetHz":self.selected,"callbackHz":1000./self.refresh,"p80":self.p80,"history":self.history})
    }
}

pub(crate) fn valid_web_limit(fixed: f64) -> bool {
    [30., 40., 60., 90., 120., 144., 165., 240., 360.].contains(&fixed)
}

#[wasm_bindgen]
pub struct WebCadence(Cadence);

impl Default for WebCadence {
    fn default() -> Self {
        Self(Cadence::new(false, None))
    }
}

#[wasm_bindgen]
impl WebCadence {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self, low: bool, fixed: f64, frame: f64) -> f64 {
        if fixed != 0. && !valid_web_limit(fixed) {
            return 0.;
        }
        self.0.base = Cadence::base_hz(low);
        self.0.limit = (fixed != 0.).then_some(fixed);
        self.0.reset_at(frame);
        self.0.selected
    }

    pub fn scan(&mut self, ms: f64) -> f64 {
        self.0.observe(ms, true);
        self.0.refresh
    }

    pub fn due(&mut self, time: f64, active: bool, events: bool) -> bool {
        self.0.due(time, active, events)
    }

    /// Write target, p80, change reason, display Hz, p95, and sample count.
    pub fn feedback(&mut self, frame: f64, gpu: &[f64]) -> Vec<f64> {
        let change = self.0.evaluate(frame, gpu);
        let mut out = vec![self.0.selected, self.0.p80.unwrap_or(-1.), 0., 0., 0., 0.];
        if let Some(Change {
            reason,
            display_hz,
            p95,
            samples,
        }) = change
        {
            out[2..].copy_from_slice(&[f64::from(reason), display_hz, p95, samples as f64]);
        }
        out
    }
}
