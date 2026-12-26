//! Presentation pacing, ported from `web/resolution.mjs`. A decision changes
//! only the spatial render targets and how often a frame is submitted. It
//! never reaches the projection, the fixed tick clock or the UI scale.
use crate::relief::{Relief, Window};
use serde_json::{Value, json};

pub(crate) fn round2(v: f64) -> f64 {
    (v * 100. + 0.5).floor() / 100.
}

/// Quantize a spatial scale to clean even internal pixel dimensions so dynamic
/// TSR scaling never causes `Targets` reallocation churn on tiny scale noise.
pub fn quantize_scale(scale: f64, resolve_w: u32, resolve_h: u32, floor: f64) -> f64 {
    let clamped = scale.clamp(floor, 1.0);
    if clamped <= floor + 1e-6 {
        return floor;
    }
    if clamped >= 1.0 - 1e-6 {
        return 1.0;
    }
    if resolve_w >= 16 && resolve_h >= 16 {
        let h = (((resolve_h as f64 * clamped) / 2.0 + 0.5).floor() * 2.0).max(8.0);
        return round2(h / resolve_h as f64).clamp(floor, 1.0);
    }
    round2(clamped)
}

fn same_even_grid(a: f64, b: f64, resolve_w: u32, resolve_h: u32) -> bool {
    if resolve_w < 16 || resolve_h < 16 {
        return false;
    }
    let even = |dim: u32, s: f64| (((dim as f64 * s) / 2.0 + 0.5).floor() as u32 * 2).max(8);
    even(resolve_w, a) == even(resolve_w, b) && even(resolve_h, a) == even(resolve_h, b)
}

/// How far the scene goes down when it is put together from fewer lines than the display has: to
/// two thirds of them, but not below this many.
const FEWEST_LINES: u32 = 1440;
/// The scale that goes with it. It draws about nine tenths of the lines that the floor does with all.
const FEWER_SCALE: f64 = 0.65;
/// The size with fewer lines, if that is worth it.
fn fewer_lines([width, height]: [u32; 2]) -> Option<[u32; 2]> {
    let lines = (height * 2 / 3).max(FEWEST_LINES);
    (lines * 10 <= height * 9).then(|| [(f64::from(width) * f64::from(lines) / f64::from(height)).round() as u32, lines])
}

/// What the renderer reports about its own memory, in bytes.
#[derive(Clone, Copy)]
pub struct Memory {
    pub bytes: f64,
    /// The budget the renderer resolved for this game, if it reported one.
    pub budget: Option<f64>,
    /// The part that grows and shrinks with the render scale.
    pub scalable: f64,
}
impl Memory {
    pub fn read(report: &Value) -> Self {
        // Textures, models and shadows have pools of their own. Only what is
        // outside them can call for a smaller frame.
        let rest = &report["memoryPools"]["other"];
        Self {
            bytes: rest["used"].as_f64().unwrap_or(0.),
            budget: rest["limit"].as_f64().filter(|v| *v > 0.),
            scalable: report["scalableTargetBytes"].as_f64().unwrap_or(0.),
        }
    }
}

pub enum Scale {
    Auto,
    Fixed(f64),
}
/// A reading over this many times the budget lowers the scale after one window.
const FAR: f64 = 1.5;
/// Lowering has to save at least this part of what fewer pixels could save.
const WORTH: f64 = 0.25;
/// Loads this many times apart count as alike.
const ALIKE: f64 = 1.25;
/// Windows within the budget after which a load that no scale helps is forgotten.
const FORGET_WINDOWS: u32 = 24;

/// Where the scale stood before it was lowered, to tell what that saved.
struct Trial {
    scale: f64,
    /// The middle GPU time there.
    ms: f64,
    /// The middle GPU time of a first window that shows too little saved.
    poor: Option<f64>,
}
impl Trial {
    /// Pixels at `scale` for each one before.
    fn share(&self, scale: f64) -> f64 {
        (scale / self.scale).powi(2)
    }
    /// The saved part of what it would be if all the time went into pixels.
    fn saved(&self, scale: f64, ms: f64) -> f64 {
        (1. - ms / self.ms) / (1. - self.share(scale))
    }
}
pub struct Resolution {
    compact: bool,
    ms: f64,
    gpu_budget: f64,
    memory_budget: f64,
    memory: Value,
    memory_stuck: bool,
    floor: f64,
    start: f64,
    pub scale: f64,
    pub mode: Scale,
    resolve_w: u32,
    resolve_h: u32,
    /// The size with all lines, and whether the game may take fewer by itself.
    full: [u32; 2],
    boundary: u32,
    seen: u32,
    fast: u32,
    slow: u32,
    last_direction: i8,
    oscillations: u32,
    pressure_ceiling: Option<f64>,
    stable_windows: u32,
    last_change_frame: Option<u32>,
    trial: Option<Trial>,
    /// The least and the greatest load that a lower scale did not help.
    unhelped: Option<(f64, f64)>,
    calm: u32,
    gpu: Vec<f64>,
    intervals: Vec<f64>,
    last: Value,
    history: Vec<Value>,
    relief: Relief,
}
impl Resolution {
    pub fn new(compact: bool, preference: Option<f64>) -> Self {
        let start = if compact { 0.73 } else { 0.88 };
        let mut this = Self {
            compact,
            ms: 1000. / if compact { 30. } else { 60. },
            gpu_budget: if compact { 24. } else { 12. },
            // Until the renderer reports the budget it resolved for this game.
            memory_budget: if compact { 192. } else { 384. } * 1048576.,
            memory: Value::Null,
            memory_stuck: false,
            // Down to here a lower scale costs sharpness but no steadiness in
            // motion, and it saves more than the shading that goes next.
            floor: 0.50,
            start,
            scale: start,
            mode: Scale::Auto,
            resolve_w: 0,
            resolve_h: 0,
            full: [0; 2],
            boundary: 0,
            seen: 0,
            fast: 0,
            slow: 0,
            last_direction: 0,
            oscillations: 0,
            pressure_ceiling: None,
            stable_windows: 0,
            last_change_frame: None,
            trial: None,
            unhelped: None,
            calm: 0,
            gpu: vec![],
            intervals: vec![],
            last: Value::Null,
            history: vec![],
            relief: Relief::new(compact),
        };
        if let Some(scale) = preference {
            this.configure(&json!(scale), 0);
        }
        this
    }
    /// The size that the scene is put together in, before the interface goes on top. Automatic
    /// resolution lowers it on a fine display where the scale alone does not keep the pace. It
    /// may not if the player `picked` a size.
    pub fn set_resolve_size(&mut self, width: u32, height: u32, picked: bool) {
        self.full = [width, height];
        let was = self.relief.fewer_lines();
        self.relief.allow_fewer_lines(!picked && !self.compact && fewer_lines(self.full).is_some());
        if was && !self.relief.fewer_lines() {
            self.scale = self.floor;
        }
        self.fit();
    }
    fn fit(&mut self) {
        let [width, height] = self.resolve_size();
        self.resolve_w = if width >= 16 { width } else { 0 };
        self.resolve_h = if height >= 16 { height } else { 0 };
    }
    /// What has become of the size given to `set_resolve_size`.
    pub fn resolve_size(&self) -> [u32; 2] {
        Some(self.full).filter(|_| self.relief.fewer_lines()).and_then(fewer_lines).unwrap_or(self.full)
    }
    pub fn promote_windows(&self) -> u32 {
        6 + self.oscillations.min(3) * 4
    }
    fn rebound_margin(&self) -> f64 {
        if self.oscillations > 0 {
            (1.0 - self.oscillations as f64 * 0.10).max(0.72)
        } else {
            1.0
        }
    }
    /// Start over after a pause, another size or another scene.
    pub fn reset(&mut self, frame: u32) {
        self.trial = None;
        self.unhelped = None;
        self.calm = 0;
        self.restart(frame);
    }
    /// Wait for frames that were drawn after this one.
    fn restart(&mut self, frame: u32) {
        self.boundary = frame;
        self.seen = frame;
        self.fast = 0;
        self.slow = 0;
        self.gpu.clear();
        self.intervals.clear();
        self.last = Value::Null;
        self.relief.reset_window();
    }
    /// The step that automatic resolution is on, for the interface's model.
    pub fn relief(&self) -> Value {
        if self.relief.active() { self.relief.summary() } else { Value::Null }
    }
    /// The shading switches to turn off, for the renderer's `shading` option.
    pub fn shading(&self) -> Option<Value> {
        if matches!(self.mode, Scale::Auto) { self.relief.shading() } else { None }
    }
    /// `"auto"` or a fixed fraction from 0.46 to 2.
    pub fn configure(&mut self, mode: &Value, frame: u32) -> bool {
        if mode == "auto" {
            self.mode = Scale::Auto;
            self.scale = self.start;
        } else if let Some(v) = mode.as_f64().filter(|v| (0.46..=2.).contains(v)) {
            self.mode = Scale::Fixed(v);
            self.scale = v;
        } else {
            return false;
        }
        self.memory = Value::Null;
        self.memory_stuck = false;
        self.last_direction = 0;
        self.oscillations = 0;
        self.pressure_ceiling = None;
        self.stable_windows = 0;
        self.last_change_frame = None;
        self.relief.clear();
        self.fit();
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
    /// Whether memory may set the scale. Only the scene's own targets shrink
    /// with it, so when even the floor would not fit, a lower scale costs
    /// sharpness and leaves the game over budget. Compact still takes what
    /// little it frees, because its devices are the likeliest to run out.
    fn weigh(&mut self, m: Memory) -> bool {
        self.memory_budget = m.budget.unwrap_or(self.memory_budget);
        let least = m.bytes - m.scalable * (1. - (self.floor / self.scale).powi(2));
        // Streaming moves the estimate a little all the time. Ask for 5% of
        // room before memory takes over again.
        let room = if self.memory_stuck { 0.95 } else { 1. };
        self.memory_stuck = !self.compact && least > self.memory_budget * room;
        let over = m.bytes > self.memory_budget;
        self.memory = json!({
            "bytes": m.bytes,
            "budget": self.memory_budget,
            "leastBytes": least,
            "over": over,
            "scaleCanFit": least <= self.memory_budget,
        });
        over && !self.memory_stuck
    }
    /// `gpu` is the renderer's timing table: twelve numbers per frame, the
    /// frame id first and its total GPU milliseconds second.
    pub fn update(
        &mut self,
        frame: u32,
        held: Memory,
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
        let at_floor = self.scale <= self.floor + 1e-6 || self.relief.active();
        let memory = self.weigh(held);
        // Only trigger immediate memory-only backoff while scale can still drop.
        // Once at floor, wait for a full timing window so memory pressure does not
        // wipe GPU samples every frame and starve p90 telemetry.
        if !(memory && !at_floor) && !timed && !fallback {
            return None;
        }
        self.gpu.sort_by(f64::total_cmp);
        let rank = |part: f64| timed.then(|| self.gpu[(part * self.gpu.len() as f64).ceil() as usize - 1]);
        // The middle one ignores single long frames and what other programs did to a few.
        let (p90, p50) = (rank(0.90), rank(0.50));
        let drops = (!self.intervals.is_empty()).then(|| {
            self.intervals
                .iter()
                .filter(|t| **t > 1.42 * self.ms)
                .count() as f64
                / self.intervals.len() as f64
        });
        let goal = quantize_scale(
            round2(self.scale + 0.05).min(1.),
            self.resolve_w,
            self.resolve_h,
            self.floor,
        );
        let interval = if target_hz.is_finite() && target_hz > 0. {
            1000. / target_hz
        } else {
            self.ms
        };
        let base_promotion = (self.gpu_budget * 0.65)
            .min(interval * 0.88 * (self.scale / goal).powi(2));
        let promotion = base_promotion * self.rebound_margin();
        // Avoid promoting just to drop on memory pressure a window later.
        let growth = held.scalable * ((goal / self.scale).powi(2) - 1.);
        let fits = growth == 0.
            || self.memory_stuck
            || held.bytes + growth <= self.memory_budget;
        let headroom = p90.map(|p| (self.gpu_budget - p) / self.gpu_budget);
        self.last = json!({
            "frame": frame,
            "p90": p90,
            "p50": p50,
            "samples": self.gpu.len(),
            "drops": drops,
            "memory": memory,
            "promotionBudget": promotion,
            "headroomRatio": headroom,
            "fits": fits,
        });
        let pace = (self.intervals.len() >= 24).then(|| self.intervals.iter().sum::<f64>() / self.intervals.len() as f64);
        self.gpu.clear();
        self.intervals.clear();
        let over = match p90 {
            Some(p) => p > self.gpu_budget,
            None => drops.is_some_and(|d| d > 0.16),
        };
        if !over {
            self.trial = None;
            self.calm += 1;
            if self.calm >= FORGET_WINDOWS {
                self.unhelped = None;
            }
        } else {
            self.calm = 0;
        }
        if let Some(ms) = p50.filter(|_| over && !self.relief.active()) {
            if let Some(verdict) = self.judge(frame, ms, &held) {
                return verdict;
            }
        }
        // At the floor, shading gives way, and it all comes back before the
        // scale rises again.
        if at_floor || self.relief.active() {
            let window = Window { frame, p90, drops, memory, gpu_budget: self.gpu_budget, interval, p50, pace };
            let fewer = self.relief.fewer_lines();
            if let Some(mut change) = self.relief.evaluate(&window) {
                change["from"] = json!(self.scale);
                if self.relief.fewer_lines() != fewer {
                    self.scale = if fewer { self.floor } else { FEWER_SCALE };
                    self.fit();
                    change["resolve"] = json!(self.resolve_size());
                }
                change["to"] = json!(self.scale);
                self.note(change.clone());
                self.trial = None;
                self.restart(frame);
                return Some(change);
            }
            if self.relief.active() {
                self.fast = 0;
                self.slow = 0;
                return None;
            }
        } else {
            self.relief.reset_window();
        }
        // A load like one that a lower scale did not help leaves the scale alone.
        let helpless = p50
            .zip(self.unhelped)
            .is_some_and(|(ms, (least, most))| ms > least / ALIKE && ms < most * ALIKE);
        let over = over && !helpless;
        let far = over && p50.is_some_and(|ms| ms > self.gpu_budget * FAR);
        if memory || over {
            self.slow += 1;
            self.fast = 0;
            self.stable_windows = 0;
        } else if fits && p90.is_some_and(|p| p < promotion) && drops.is_none_or(|d| d < 0.04) {
            self.fast += 1;
            self.slow = 0;
        } else {
            self.fast = 0;
            self.slow = 0;
            if p90.is_none_or(|p| p >= base_promotion) {
                self.stable_windows += 1;
                if self.stable_windows >= 24 && self.oscillations > 0 {
                    self.oscillations -= 1;
                    self.stable_windows = 0;
                }
            }
        }
        let pressure = memory || far || self.slow >= 2;
        let promote_need = self.promote_windows();
        if !pressure && self.fast < promote_need {
            return None;
        }
        if !memory && self.last_change_frame.is_some_and(|prev| frame.saturating_sub(prev) < 24) {
            return None;
        }
        // The scale at which the time would fit if all of it went into pixels.
        let fitting = |ms: f64| (self.gpu_budget * 0.88 / ms).sqrt();
        let raw_next = if pressure {
            let factor = if memory {
                0.86
            } else if far {
                p50.map_or(0.90, fitting)
            } else {
                p90.map_or(0.90, fitting).clamp(0.82, 0.935)
            };
            self.floor.max(round2(self.scale * factor))
        } else {
            goal
        };
        // Just above the floor, go there at once and not in a step of its own.
        let raw_next = if far && !memory && raw_next < self.floor + 0.02 { self.floor } else { raw_next };
        let next = quantize_scale(raw_next, self.resolve_w, self.resolve_h, self.floor);
        if (next - self.scale).abs() < 1e-6 {
            return None;
        }
        if !memory
            && (next - self.scale).abs() < 0.02 - 1e-6
            && next > self.floor + 1e-6
            && next < 1.0 - 1e-6
        {
            return None;
        }
        if !memory && same_even_grid(self.scale, next, self.resolve_w, self.resolve_h) {
            return None;
        }
        let dir: i8 = if next < self.scale { -1 } else { 1 };
        if dir == -1 && !memory {
            if self.last_direction == 1 {
                self.oscillations = (self.oscillations + 1).min(3);
            }
            // One long step passes the scales at which short ones would have met the load.
            let met = if far { self.scale.min(next / 0.82) } else { self.scale };
            self.pressure_ceiling = Some(self.pressure_ceiling.map_or(met, |prev| prev.min(met)));
            self.stable_windows = 0;
            if let Some(ms) = p50.filter(|_| self.trial.is_none()) {
                self.trial = Some(Trial { scale: self.scale, ms, poor: None });
            }
        } else if dir == 1 {
            if self.pressure_ceiling.is_some_and(|c| next > c + 0.02) {
                self.pressure_ceiling = None;
                self.oscillations = self.oscillations.saturating_sub(1);
            }
            self.stable_windows = 0;
        }
        if !memory {
            self.last_direction = dir;
        }
        self.last_change_frame = Some(frame);
        let reason = if memory {
            "memory"
        } else if !pressure {
            "headroom"
        } else if far {
            "gpu far over"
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
        self.note(change.clone());
        self.restart(frame);
        Some(change)
    }
    /// What the last steps down saved, once they took a quarter of the pixels.
    /// If that is too little, the pixels are not what costs the time, so the
    /// scale goes back and stays for loads like this one. It takes two windows
    /// to say so. `None` lets this window decide as usual.
    fn judge(&mut self, frame: u32, ms: f64, held: &Memory) -> Option<Option<Value>> {
        let trial = self.trial.as_mut().filter(|t| t.share(self.scale) <= 0.75)?;
        if trial.saved(self.scale, ms) >= WORTH {
            self.trial = None;
            return None;
        }
        let Some(first) = trial.poor else {
            trial.poor = Some(ms);
            return Some(None);
        };
        let ms = ms.min(first);
        let (from, back, before) = (self.scale, trial.scale, trial.ms);
        let saved = trial.saved(from, ms);
        self.trial = None;
        if saved >= WORTH {
            return None;
        }
        let (least, most) = self.unhelped.unwrap_or((before, before));
        self.unhelped = Some((least.min(before), most.max(before)));
        self.slow = 0;
        let growth = held.scalable * ((back / from).powi(2) - 1.);
        if !self.memory_stuck && held.bytes + growth > self.memory_budget {
            return Some(None);
        }
        let mut change = self.last.clone();
        change["from"] = json!(from);
        change["to"] = json!(back);
        change["reason"] = json!("little gain");
        change["saved"] = json!(round2(saved));
        self.scale = back;
        self.last_change_frame = Some(frame);
        self.note(change.clone());
        self.restart(frame);
        Some(Some(change))
    }
    fn note(&mut self, change: Value) {
        self.history.push(change);
        if self.history.len() > 32 {
            self.history.remove(0);
        }
    }
    pub fn report(&self) -> Value {
        json!({
            "mode": self.mode(),
            "scale": self.scale,
            "floor": self.floor,
            "resolve": self.resolve_size(),
            "oscillations": self.oscillations,
            "promoteWindows": self.promote_windows(),
            "last": self.last,
            "history": self.history,
            "targetMs": self.ms,
            "memory": self.memory,
            "unhelpedMs": self.unhelped.map(|(least, most)| [least, most]),
            "relief": self.relief.report(),
        })
    }
}

fn common_rate(hz: f64) -> f64 {
    const COMMON: [f64; 19] = [
        24., 30., 48., 50., 60., 72., 75., 80., 90., 96., 100., 120., 144., 165., 180., 240., 300.,
        360., 480.,
    ];
    COMMON
        .into_iter()
        .find(|x| (hz - x).abs() < x * 0.016)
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
            self.refresh = 1000. / common_rate(hz);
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
        if !scan.is_finite() || !(1. ..=45.).contains(&scan) {
            return;
        }
        self.display.push(scan);
        if self.display.len() >= 32 {
            self.display.sort_by(f64::total_cmp);
            let hz = 1000. / ((self.display[15] + self.display[16]) * 0.5);
            self.refresh = 1000. / common_rate(hz);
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
        let early = time < next - self.slack(duration);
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

    const MIB: f64 = 1048576.;
    fn plain(mib: f64) -> Memory {
        Memory { bytes: mib * MIB, budget: None, scalable: 0. }
    }
    /// Render targets follow the pixel count, everything else stays put.
    fn held(r: &Resolution, fixed: f64, targets: f64) -> Memory {
        let scalable = targets * r.scale.powi(2) * MIB;
        Memory { bytes: fixed * MIB + scalable, budget: None, scalable }
    }
    fn hold(r: &mut Resolution, frame: &mut u32, windows: u32, ms: f32, load: impl Fn(&Resolution, u32) -> Memory) {
        for i in 0..windows {
            let mut gpu = vec![];
            for f in (*frame + 1)..=(*frame + 32) {
                r.present(f, 16.6, 8.3);
                gpu.extend_from_slice(&gpu_row(f, ms));
            }
            *frame += 32;
            let m = load(r, i);
            r.update(*frame, m, &gpu, true, true, 60.0);
        }
    }
    /// A load that follows the pixels, for `hold`.
    fn hold_pixels(r: &mut Resolution, frame: &mut u32, windows: u32, ms: f64, load: impl Fn(&Resolution, u32) -> Memory) {
        for _ in 0..windows {
            let now = (ms * r.scale.powi(2)) as f32;
            hold(r, frame, 1, now, &load);
        }
    }

    #[test]
    fn a_sleeping_loop_wakes_exactly_when_a_frame_is_due() {
        for (hz, active) in [(59.94, true), (60., false), (165., true), (240., true)] {
            let mut c = Cadence::new(false, None);
            c.display_rate(hz);
            assert_eq!(c.wake(active), 0.);
            assert!(c.due(100., active, false));
            for _ in 0..200 {
                let wake = c.wake(active);
                assert!(!c.due(wake - 0.01, active, false));
                assert!(c.due(wake + 0.01, active, false));
            }
        }
    }

    #[test]
    fn a_reported_display_rate_bounds_the_automatic_cadence() {
        let settle = |hz: f64| {
            let mut c = Cadence::new(false, None);
            c.display_rate(hz);
            let mut frame = 0;
            for _ in 0..6 {
                let gpu: Vec<f32> = (1..=32).flat_map(|i| gpu_row(frame + i, 2.)).collect();
                frame += 32;
                c.feedback(frame, &gpu);
            }
            c.selected
        };
        assert_eq!(settle(59.94), 60.);
        assert_eq!(settle(144.), 144.);
        assert_eq!(settle(240.), 240.);
        assert_eq!(settle(360.), 360.);
        // Unknown and absurd rates leave the last one in place.
        assert_eq!(settle(0.), 60.);
        assert_eq!(settle(f64::NAN), 60.);
    }

    #[test]
    fn high_refresh_callbacks_explicit_limits_and_supersampling_configure_cleanly() {
        let mut c = Cadence::new(false, None);
        for _ in 0..32 {
            c.callback(1000. / 360.);
        }
        assert_eq!((1000. / c.refresh + 0.5).floor(), 360.);
        for hz in [30., 60., 120., 144., 165., 240., 360.] {
            assert!(c.configure(&json!(hz), 0), "expected {hz} Hz to be accepted");
            assert_eq!(c.selected, hz);
        }
        for bad in [0., 10., 1001., -60.] {
            assert!(!c.configure(&json!(bad), 0), "expected {bad} Hz to be rejected");
        }
        let mut r = Resolution::new(false, None);
        assert!(r.configure(&json!(1.5), 0));
        assert_eq!(r.scale, 1.5);
        assert!(r.configure(&json!(2.0), 0));
        assert_eq!(r.scale, 2.0);
        assert!(!r.configure(&json!(2.5), 0));
        assert!(!r.configure(&json!(0.4), 0));
    }

    fn gpu_row(frame: u32, ms: f32) -> [f32; 12] {
        let mut row = [0.0; 12];
        row[0] = frame as f32;
        row[1] = ms;
        row
    }

    #[test]
    fn floor_memory_pressure_still_accumulates_full_gpu_timing_windows() {
        let mut r = Resolution::new(true, None);
        let over_mem = plain(450.0); // > 192 MiB Compact budget

        // Step 1: Drop scale from 0.73 down to the floor under memory pressure.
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

    fn feed_window(r: &mut Resolution, begin: u32, ms: f32) -> Option<Value> {
        let mut gpu = Vec::with_capacity(32 * 12);
        for f in (begin + 1)..=(begin + 32) {
            r.present(f, 16.6, 8.3);
            gpu.extend_from_slice(&gpu_row(f, ms));
        }
        r.update(begin + 32, plain(120.0), &gpu, true, true, 60.0)
    }

    #[test]
    fn heavy_load_lowers_the_scale_then_the_shading_and_both_recover_without_chatter() {
        let mut r = Resolution::new(false, None);
        r.set_resolve_size(1920, 1080, false);
        assert_eq!((r.floor, Resolution::new(true, None).floor), (0.5, 0.5));
        assert!((quantize_scale(0.42, 1920, 1080, 0.50) - 0.50).abs() < 1e-6);
        assert!((quantize_scale(1.05, 1920, 1080, 0.50) - 1.00).abs() < 1e-6);

        let mut frame = 0u32;
        // Far more pixels than the budget allows take the scale down to the floor. Shading stays whole until then.
        while r.scale > r.floor {
            assert_eq!((r.shading(), r.relief()), (None, Value::Null));
            let cost = 60. * r.scale.powi(2);
            feed_window(&mut r, frame, cost as f32);
            frame += 32;
            assert!(frame < 32 * 20, "expected the scale to reach its floor, got {}", r.scale);
        }
        assert_eq!(r.report()["floor"], 0.50);
        // At the floor, a load a little over the budget costs no shading.
        for _ in 0..6 {
            assert!(feed_window(&mut r, frame, 18.0).is_none());
            frame += 32;
        }
        assert_eq!(r.shading(), None);
        // Far over it, the steps follow in order, two windows each.
        for (tier, label) in ["no-mesh-tracing", "no-sun-detail", "hard-shadows", "no-ambient-occlusion"].iter().enumerate() {
            assert!(feed_window(&mut r, frame, 24.0).is_none());
            let step = feed_window(&mut r, frame + 32, 24.0).expect("expected a relief step");
            frame += 64;
            assert_eq!((&step["kind"], &step["label"], &step["toTier"]), (&json!("relief"), &json!(label), &json!(tier + 1)));
            assert_eq!((r.scale, &r.relief()["label"]), (r.floor, &json!(label)));
        }
        assert_eq!(
            r.shading().unwrap(),
            json!({"meshTracing":false,"sunDetail":false,"softShadows":false,"localSoftShadows":false,"ambientOcclusion":false})
        );

        // Deadband (9.5 ms: above 7.8 ms promotionBudget, below 12 ms gpu_budget) causes zero churn.
        let before = r.history.len();
        for _ in 0..10 {
            assert!(feed_window(&mut r, frame, 9.5).is_none());
            frame += 32;
        }
        assert_eq!(r.history.len(), before);

        // Strong headroom gives the shading back first, one step per 6 windows.
        for tier in (0..4).rev() {
            for _ in 0..5 {
                assert!(feed_window(&mut r, frame, 4.0).is_none());
                frame += 32;
            }
            let step = feed_window(&mut r, frame, 4.0).expect("expected shading to come back");
            frame += 32;
            assert_eq!((&step["reason"], &step["toTier"], r.scale), (&json!("relief headroom"), &json!(tier), r.floor));
        }
        assert_eq!(r.shading(), None);
        // Then the scale recovers, just as slowly.
        for _ in 0..5 {
            assert!(feed_window(&mut r, frame, 4.0).is_none());
            frame += 32;
        }
        let up = feed_window(&mut r, frame, 4.0).expect("expected the scale to rise");
        assert_eq!(up["reason"], "headroom");
        assert!(r.scale > 0.50 && r.scale <= 0.57);
        // A size that the player picked keeps its shading.
        assert!(r.configure(&json!(0.5), frame));
        assert_eq!((r.scale, r.shading(), r.report()["relief"]["active"].clone()), (0.5, None, json!(false)));
    }

    /// A window in which a picture took `ms` until the next, and the GPU worked for `gpu` of that.
    fn feed_pace(r: &mut Resolution, frame: &mut u32, gpu: f64, ms: f64) -> Option<Value> {
        let begin = *frame;
        *frame += 32;
        let mut rows = Vec::with_capacity(32 * 12);
        for f in (begin + 1)..=(begin + 32) {
            r.present(f, ms, 8.3);
            rows.extend_from_slice(&gpu_row(f, gpu as f32));
        }
        r.update(begin + 32, plain(120.), &rows, true, true, 60.)
    }

    #[test]
    fn a_fine_display_gives_up_lines_before_shading_and_gets_them_back() {
        let at_floor = |width, height, picked| {
            let mut r = Resolution::new(false, None);
            r.set_resolve_size(width, height, picked);
            let mut frame = 0;
            feed_pace(&mut r, &mut frame, 40., 40.);
            assert_eq!((r.scale, r.resolve_size()), (0.5, [width, height]));
            (r, frame)
        };
        let (mut r, mut frame) = at_floor(3456, 2234, false);
        // It needs more than the budget, but every picture comes in time.
        for _ in 0..6 {
            assert!(feed_pace(&mut r, &mut frame, 15., 16.7).is_none());
        }
        // Pictures come late, but not because of the GPU.
        for _ in 0..6 {
            assert!(feed_pace(&mut r, &mut frame, 13., 19.).is_none());
        }
        // Now they do. All shading stays.
        assert!(feed_pace(&mut r, &mut frame, 17., 19.).is_none());
        let step = feed_pace(&mut r, &mut frame, 17., 19.).expect("expected fewer lines");
        assert_eq!((&step["label"], &step["from"], &step["to"], &step["resolve"]), (&json!("fewer-lines"), &json!(0.5), &json!(0.65), &json!([2303, 1489])));
        assert_eq!((r.scale, r.resolve_size(), r.shading()), (0.65, [2303, 1489], None));
        assert_eq!(r.relief(), json!({"tier":0,"label":"fewer-lines","disabled":[],"fewerLines":true}));
        // That saved a sixth. The lines stay away while they would not fit.
        for _ in 0..12 {
            assert!(feed_pace(&mut r, &mut frame, 14.2, 16.7).is_none());
        }
        for _ in 0..5 {
            assert!(feed_pace(&mut r, &mut frame, 10., 16.7).is_none());
        }
        let back = feed_pace(&mut r, &mut frame, 10., 16.7).expect("expected all lines");
        assert_eq!((&back["reason"], r.scale, r.resolve_size()), (&json!("relief headroom"), 0.5, [3456, 2234]));

        // Far over the budget, shading follows as ever, and comes back first.
        for _ in 0..2 {
            feed_pace(&mut r, &mut frame, 26., 28.);
        }
        assert_eq!((r.resolve_size(), r.shading()), ([2303, 1489], None));
        for _ in 0..2 {
            feed_pace(&mut r, &mut frame, 23., 25.);
        }
        assert_eq!((r.resolve_size(), r.shading()), ([2303, 1489], Some(json!({"meshTracing":false}))));
        for _ in 0..6 {
            feed_pace(&mut r, &mut frame, 4., 16.7);
        }
        assert_eq!((r.resolve_size(), r.shading()), ([2303, 1489], None));
        // A window that has few lines now needs them all, and so does a size that somebody picked.
        r.set_resolve_size(1920, 1080, false);
        assert_eq!((r.scale, r.resolve_size(), r.relief()), (0.5, [1920, 1080], Value::Null));
        for (width, height, picked) in [(1920, 1080, false), (2560, 1440, false), (3456, 2234, true)] {
            let (mut r, mut frame) = at_floor(width, height, picked);
            for _ in 0..6 {
                assert!(feed_pace(&mut r, &mut frame, 17., 19.).is_none());
            }
            assert_eq!(r.resolve_size(), [width, height]);
        }
        // A fixed scale ends it.
        let (mut r, mut frame) = at_floor(3840, 2160, false);
        for _ in 0..2 {
            feed_pace(&mut r, &mut frame, 17., 19.);
        }
        assert_eq!(r.resolve_size(), [2560, 1440]);
        assert!(r.configure(&json!(0.5), frame));
        assert_eq!((r.scale, r.resolve_size()), (0.5, [3840, 2160]));
    }

    /// The same loads, windows and steps as in `tests/unit/resolution.mjs`. A cost is a fixed part
    /// and one for each pixel.
    #[test]
    fn a_scale_goes_down_at_once_when_far_over_and_only_where_it_helps() {
        type Load = fn(u32) -> (f64, f64);
        type Step = (u32, &'static str, f64, f64);
        let cases: [(&str, u32, Load, &[Step], f64); 6] = [
            // Far over: one step to the scale that the time calls for, then calm.
            ("pixels", 12, |_| (0., 40.), &[(32, "gpu far over", 0.88, 0.5)], 0.),
            // One frame in ten takes 300 ms, as with loading or a window that is dragged.
            ("spikes", 12, |_| (0., 12.), &[], 300.),
            // Work that is the same at every scale, such as a simulation.
            ("no scale helps", 40, |_| (40., 0.), &[(32, "gpu far over", 0.88, 0.5), (96, "little gain", 0.5, 0.88)], 0.),
            ("a little too much of it", 40, |_| (14., 0.), &[(64, "gpu", 0.88, 0.76), (128, "little gain", 0.76, 0.88)], 0.),
            // The load ends, and the scale comes back as slowly as ever.
            (
                "calm again",
                20,
                |w| (0., if w < 4 { 45. } else { 12. }),
                &[(32, "gpu far over", 0.88, 0.5), (320, "headroom", 0.5, 0.55), (512, "headroom", 0.55, 0.6)],
                0.,
            ),
            // It comes and goes with work that no scale helps. The first time is enough.
            (
                "bursts",
                60,
                |w| if w % 10 < 5 { (40., 0.) } else { (0., 12.) },
                &[(32, "gpu far over", 0.88, 0.5), (96, "little gain", 0.5, 0.88)],
                0.,
            ),
        ];
        for (name, windows, load, expected, spike) in cases {
            let mut r = Resolution::new(false, None);
            r.set_resolve_size(2560, 1440, false);
            for w in 0..windows {
                let (fixed, pixels) = load(w);
                let cost = |i: u32| if spike > 0. && i % 10 == 0 { spike } else { fixed + pixels * r.scale.powi(2) };
                let gpu: Vec<f32> = (1..=32).flat_map(|i| gpu_row(w * 32 + i, cost(i) as f32)).collect();
                r.update(w * 32 + 32, plain(100.), &gpu, true, true, 60.);
            }
            let steps: Vec<_> = r.history.iter().map(|c| json!([c["frame"], c["reason"], c["from"], c["to"]])).collect();
            assert_eq!(json!(steps), json!(expected), "{name}");
        }
        // Another scene or size starts without the old verdict.
        let mut r = Resolution::new(false, None);
        for w in 0..4 {
            feed_window(&mut r, w * 32, 40.);
        }
        assert_eq!((r.scale, &r.report()["unhelpedMs"]), (0.88, &json!([40., 40.])));
        r.reset(128);
        assert_eq!(r.report()["unhelpedMs"], Value::Null);
        assert_eq!(feed_window(&mut r, 128, 40.).unwrap()["reason"], "gpu far over");
    }

    #[test]
    fn asymmetric_hysteresis_suppresses_borderline_oscillation_and_resize_churn() {
        let mut r = Resolution::new(false, None);
        r.set_resolve_size(1920, 1080, false);
        let mut frame = 0u32;
        let mut transitions = 0u32;
        // Borderline oscillating load: >12 ms at >= 0.80, 7.2 ms (< 7.8 ms initial promotionBudget) below 0.80.
        for _ in 0..60 {
            let cost = if r.scale >= 0.80 { 14.5 } else { 7.2 };
            if feed_window(&mut r, frame, cost).is_some() {
                transitions += 1;
            }
            frame += 32;
        }
        assert!(r.oscillations >= 1, "expected oscillation guard to activate");
        assert!(r.promote_windows() >= 10, "expected damped promote_windows, got {}", r.promote_windows());
        assert!(transitions <= 4, "expected anti-chatter hysteresis to cap scale transitions (got {transitions})");
        assert!(r.scale >= r.floor && r.scale <= 0.85, "expected the scale to settle below 0.85 (got {})", r.scale);
    }

    #[test]
    fn memory_that_no_scale_can_fit_leaves_the_scale_to_the_gpu() {
        let mut r = Resolution::new(false, None);
        let mut frame = 0;
        let game = |r: &Resolution, _| held(r, 510., 115.);
        hold(&mut r, &mut frame, 24, 3., game);
        assert_eq!(r.scale, 1.);
        assert_eq!(r.report()["memory"]["over"], true);
        assert_eq!(r.report()["memory"]["scaleCanFit"], false);
        hold_pixels(&mut r, &mut frame, 16, 100., game);
        assert_eq!(r.scale, r.floor);
        // The shading that the load cost comes back before the scale rises.
        hold(&mut r, &mut frame, 120, 3., game);
        assert_eq!(r.scale, 1.);
        assert!(r.history.iter().all(|c| c["reason"] != "memory"));
        // Streaming near the limit does not flip the decision back and forth.
        let edge = 384. - 115. * r.floor.powi(2);
        let mut r = Resolution::new(false, None);
        hold(&mut r, &mut 0, 200, 3., |r, i| held(r, edge + if i % 2 == 0 { 2. } else { -2. }, 115.));
        assert_eq!(r.scale, 1.);
        assert!(r.history.iter().all(|c| c["reason"] != "memory"));
    }

    #[test]
    fn memory_lowers_the_scale_until_it_fits_and_stays_there() {
        let mut r = Resolution::new(false, None);
        hold(&mut r, &mut 0, 60, 3., |r, _| held(r, 310., 115.));
        assert_eq!(r.history.len(), 1);
        assert_eq!((r.scale, &r.history[0]["reason"]), (0.76, &json!("memory")));
        assert_eq!(r.last["fits"], false);
        // Compact takes what little a lower scale frees.
        let mut r = Resolution::new(true, None);
        hold(&mut r, &mut 0, 30, 3., |r, _| held(r, 220., 50.));
        assert_eq!(r.scale, r.floor);
    }

    #[test]
    fn full_pools_leave_the_scale_alone_and_a_full_card_lowers_it() {
        let mib = |v: u64| v * 1048576;
        // Textures over the whole of the old 384 MiB, and room for the frame.
        let mut report = json!({"memoryEstimate":mib(3600),"scalableTargetBytes":mib(90),
            "memoryPools":{"textures":{"limit":mib(3000),"used":mib(3000)},"other":{"limit":mib(1024),"used":mib(600)}}});
        let m = Memory::read(&report);
        assert_eq!((m.bytes, m.budget, m.scalable), (600. * MIB, Some(1024. * MIB), 90. * MIB));
        let mut r = Resolution::new(false, None);
        hold(&mut r, &mut 0, 24, 3., |_, _| m);
        assert_eq!(r.scale, 1.);
        report["memoryPools"]["other"]["limit"] = json!(mib(560));
        let m = Memory::read(&report);
        hold(&mut r, &mut 768, 24, 3., |_, _| m);
        assert!(r.scale < 0.9);
    }
}
