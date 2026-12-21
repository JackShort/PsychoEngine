//! Presentation pacing, ported from `web/resolution.mjs`. A decision changes
//! only the spatial render targets and how often a frame is submitted. It
//! never reaches the projection, the fixed tick clock or the UI scale.
use serde_json::{Value, json};

fn round2(v: f64) -> f64 {
    (v * 100. + 0.5).floor() / 100.
}

pub enum Scale {
    Auto,
    Fixed(f64),
}
pub struct Resolution {
    ms: f64,
    gpu_budget: f64,
    memory_budget: f64,
    floor: f64,
    start: f64,
    pub scale: f64,
    pub mode: Scale,
    boundary: u32,
    seen: u32,
    fast: u32,
    slow: u32,
    gpu: Vec<f64>,
    intervals: Vec<f64>,
    last: Value,
    history: Vec<Value>,
}
impl Resolution {
    pub fn new(compact: bool, preference: Option<f64>) -> Self {
        let start = if compact { 0.73 } else { 0.88 };
        let mut this = Self {
            ms: 1000. / if compact { 30. } else { 60. },
            gpu_budget: if compact { 24. } else { 12. },
            memory_budget: if compact { 192. } else { 384. } * 1048576.,
            floor: if compact { 0.58 } else { 0.66 },
            start,
            scale: start,
            mode: Scale::Auto,
            boundary: 0,
            seen: 0,
            fast: 0,
            slow: 0,
            gpu: vec![],
            intervals: vec![],
            last: Value::Null,
            history: vec![],
        };
        if let Some(scale) = preference {
            this.configure(&json!(scale), 0);
        }
        this
    }
    pub fn reset(&mut self, frame: u32) {
        self.boundary = frame;
        self.seen = frame;
        self.fast = 0;
        self.slow = 0;
        self.gpu.clear();
        self.intervals.clear();
        self.last = Value::Null;
    }
    /// `"auto"` or a fixed fraction from 0.46 to 1.
    pub fn configure(&mut self, mode: &Value, frame: u32) -> bool {
        if mode == "auto" {
            self.mode = Scale::Auto;
            self.scale = self.start;
        } else if let Some(v) = mode.as_f64().filter(|v| (0.46..=1.).contains(v)) {
            self.mode = Scale::Fixed(v);
            self.scale = v;
        } else {
            return false;
        }
        self.reset(frame);
        true
    }
    pub fn mode(&self) -> Value {
        match self.mode {
            Scale::Auto => json!("auto"),
            Scale::Fixed(v) => json!(v),
        }
    }
    pub fn present(&mut self, id: u32, interval: f64, refresh: f64) {
        if !matches!(self.mode, Scale::Auto)
            || id <= self.boundary + 2
            || !interval.is_finite()
            || interval <= 0.
        {
            return;
        }
        // Avoid treating an inherently slower display as excessive GPU work.
        if refresh <= self.ms * 1.2 && interval < 250. {
            self.intervals.push(interval);
        }
        if self.intervals.len() > 96 {
            self.intervals.remove(0);
        }
    }
    /// `gpu` is the renderer's timing table: twelve numbers per frame, the
    /// frame id first and its total GPU milliseconds second.
    pub fn update(
        &mut self,
        frame: u32,
        bytes: f64,
        gpu: &[f32],
        spatial: bool,
        timestamps: bool,
        target_hz: f64,
    ) -> Option<Value> {
        if !matches!(self.mode, Scale::Auto) || !spatial {
            return None;
        }
        for row in gpu.chunks_exact(12) {
            let (id, ms) = (row[0] as f64, row[1] as f64);
            if id.fract() == 0.
                && id > self.seen as f64
                && id > (self.boundary + 3) as f64
                && id <= frame as f64
                && ms.is_finite()
                && ms > 0.
            {
                self.gpu.push(ms);
                self.seen = id as u32;
            }
        }
        let timed = self.gpu.len() >= 24;
        let fallback = !timed
            && self.intervals.len() >= 48
            && (!timestamps || frame.saturating_sub(self.seen) > 110);
        let at_floor = self.scale <= self.floor + 1e-6;
        let memory = bytes > self.memory_budget;
        // Only trigger immediate memory-only backoff while scale can still drop.
        // Once at floor, wait for a full timing window so memory pressure does not
        // wipe GPU samples every frame and starve p90 telemetry.
        if !(memory && !at_floor) && !timed && !fallback {
            return None;
        }
        self.gpu.sort_by(f64::total_cmp);
        let p90 = timed.then(|| self.gpu[(0.90 * self.gpu.len() as f64).ceil() as usize - 1]);
        let drops = (!self.intervals.is_empty()).then(|| {
            self.intervals
                .iter()
                .filter(|t| **t > 1.42 * self.ms)
                .count() as f64
                / self.intervals.len() as f64
        });
        let goal = round2(self.scale + 0.05).min(1.);
        let interval = if target_hz.is_finite() && target_hz > 0. {
            1000. / target_hz
        } else {
            self.ms
        };
        let promotion = (self.gpu_budget * 0.65).min(interval * 0.88 * (self.scale / goal).powi(2));
        self.last = json!({"frame":frame,"p90":p90,"samples":self.gpu.len(),"drops":drops,"memory":memory,"promotionBudget":promotion});
        self.gpu.clear();
        self.intervals.clear();
        let over = match p90 {
            Some(p) => p > self.gpu_budget,
            None => drops.is_some_and(|d| d > 0.16),
        };
        if memory || over {
            self.slow += 1;
            self.fast = 0;
        } else if p90.is_some_and(|p| p < promotion) && drops.is_none_or(|d| d < 0.04) {
            self.fast += 1;
            self.slow = 0;
        } else {
            self.fast = 0;
            self.slow = 0;
        }
        let pressure = memory || self.slow >= 2;
        if !pressure && self.fast < 6 {
            return None;
        }
        let factor = p90.map_or(0.90, |p| (self.gpu_budget * 0.88 / p).sqrt());
        let next = if pressure {
            self.floor
                .max(round2(self.scale * if memory { 0.86 } else { factor }.clamp(0.82, 0.935)))
        } else {
            goal
        };
        if next == self.scale {
            return None;
        }
        let reason = if memory {
            "memory"
        } else if !pressure {
            "headroom"
        } else if timed {
            "gpu"
        } else {
            "missed frames"
        };
        let mut change = self.last.clone();
        change["from"] = json!(self.scale);
        change["to"] = json!(next);
        change["reason"] = json!(reason);
        self.scale = next;
        self.history.push(change.clone());
        if self.history.len() > 32 {
            self.history.remove(0);
        }
        self.reset(frame);
        Some(change)
    }
    pub fn report(&self) -> Value {
        json!({"mode":self.mode(),"scale":self.scale,"last":self.last,"history":self.history,"targetMs":self.ms})
    }
}

/// A display opportunity is one pass of the window's redraw loop. The fixed
/// tick clock and interpolation use real elapsed time, never this rate.
pub struct Cadence {
    base: f64,
    /// `None` is automatic.
    pub limit: Option<f64>,
    pub refresh: f64,
    display: Vec<f64>,
    seen: u32,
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
    pub fn new(compact: bool, preference: Option<f64>) -> Self {
        let base = if compact { 30. } else { 60. };
        let mut this = Self {
            base,
            limit: None,
            refresh: 1000. / 60.,
            display: vec![],
            seen: 0,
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
            .filter(|v| [30., 40., 60., 90., 120.].contains(v))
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
        self.seen = frame;
        self.selected = self.limit.unwrap_or(self.base);
        self.p80 = None;
        self.headroom = 0;
        self.slow = 0;
        self.initial = true;
        self.times.clear();
        self.next = None;
    }
    /// The median scan time rejects one missed pass or a display transition.
    pub fn callback(&mut self, scan: f64) {
        if !scan.is_finite() || !(3. ..=45.).contains(&scan) {
            return;
        }
        self.display.push(scan);
        if self.display.len() >= 32 {
            self.display.sort_by(f64::total_cmp);
            let hz = 1000. / ((self.display[15] + self.display[16]) * 0.5);
            const COMMON: [f64; 15] = [
                24., 30., 48., 50., 60., 72., 75., 80., 90., 96., 100., 120., 144., 165., 240.,
            ];
            let rate = COMMON
                .into_iter()
                .find(|x| (hz - x).abs() < x * 0.016)
                .unwrap_or((hz + 0.5).floor());
            self.refresh = 1000. / rate;
            self.display.clear();
        }
    }
    pub fn feedback(&mut self, frame: u32, gpu: &[f32]) -> Option<Value> {
        if self.limit.is_some() {
            return None;
        }
        for row in gpu.chunks_exact(12) {
            let (id, cost) = (row[0] as f64, row[1] as f64);
            if id.fract() != 0. || id <= self.seen as f64 || id > frame as f64 {
                continue;
            }
            self.seen = id as u32;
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
            display_hz.min(120.)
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
            "pressure"
        } else if strong {
            "initial headroom"
        } else {
            "sustained headroom"
        };
        let change = json!({"frame":frame,"from":self.selected,"to":next,"displayHz":display_hz,"p80":p80,"p95":p95,"samples":samples,"reason":reason});
        self.selected = next;
        self.next = None;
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
        let early = time < next - 0.48 * self.refresh.min(duration);
        if early && (active || !has_events) {
            return false;
        }
        self.next = Some(if early { time + duration } else { next + duration });
        true
    }
    pub fn report(&self) -> Value {
        json!({"mode":self.mode(),"targetHz":self.selected,"callbackHz":1000./self.refresh,"p80":self.p80,"history":self.history})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu_row(frame: u32, ms: f32) -> [f32; 12] {
        let mut row = [0.0; 12];
        row[0] = frame as f32;
        row[1] = ms;
        row
    }

    #[test]
    fn floor_memory_pressure_still_accumulates_full_gpu_timing_windows() {
        let mut r = Resolution::new(false, None);
        let over_mem = 450.0 * 1048576.0; // > 384 MiB standard budget

        // Step 1: Drop scale from 0.88 down to floor 0.66 under memory pressure.
        let mut frame = 10u32;
        while r.scale > r.floor + 1e-6 {
            let row = gpu_row(frame, 18.0);
            r.update(frame, over_mem, &row, true, true, 60.0);
            frame += 1;
            assert!(frame < 40, "expected resolution to reach floor quickly");
        }
        assert!((r.scale - r.floor).abs() < 1e-6);

        // Step 2: Stay over memory budget at floor for 30 frames past the 3-frame warmup.
        // Resolution must NOT clear its gpu sample buffer every frame; after 24 valid
        // samples it must report a real p90 and samples == 24 while still blocking promotion.
        let start = frame;
        let mut saw_full_window = false;
        for i in 0..35u32 {
            let f = start + i;
            let row = gpu_row(f, 18.5);
            let change = r.update(f, over_mem, &row, true, true, 60.0);
            assert!(change.is_none(), "must not promote while over memory budget");
            let last = &r.report()["last"];
            if last["p90"].is_number() && last["samples"].as_u64() == Some(24) {
                assert_eq!(last["memory"], true);
                saw_full_window = true;
            }
        }
        assert!(
            saw_full_window,
            "at floor under memory pressure, GPU sample buffer was wiped every frame and never produced a 24-sample p90 window: {:?}",
            r.report()["last"]
        );
    }
}
