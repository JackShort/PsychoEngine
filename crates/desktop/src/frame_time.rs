//! Where each frame's time went on the main thread. The window host marks its
//! event loop, the runtime marks the draw, and GPU times join later by frame
//! ID. Recording is a few clock reads a frame. Nothing here feeds the pacing
//! policies. The report is built only when somebody inspects.
use crate::input::round3;
use render::{
    Handoff,
    gpu_parts::{Name, Row},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

/// Frames kept. GPU times arrive up to about a hundred frames late.
const KEPT: usize = 1024;
const MAX_KEPT: usize = 8192;
/// Long frames listed in one report.
const LISTED: usize = 32;
/// A frame is long past this multiple of its target interval.
const LONG: f64 = 1.5;
/// Numbers in one row of the renderer's timing table: the frame ID, the GPU
/// span and ten passes.
const ROW: usize = 12;

#[derive(Clone, Copy)]
enum Part {
    /// Inside the system's event loop, including a wait the pacing policy chose.
    EventWait,
    /// Delivering window and input events after a wake.
    Events,
    /// Input, simulation and the interface model, up to the draw.
    Update,
    Acquire,
    /// The rest of the draw: preparing and encoding the frame.
    Encode,
    Submit,
    Present,
    /// Streaming, state and statistics after the draw.
    After,
    /// The steps of a scripted run, such as saving a picture. Play has none.
    Script,
    /// Redraw callbacks that drew nothing because no frame was due.
    Skipped,
}
const PARTS: [&str; 10] = ["eventWait", "events", "update", "acquire", "encode", "submit", "present", "after", "script", "skipped"];

#[derive(Clone, Copy)]
struct Gpu {
    span: f64,
    passes: f64,
}
#[derive(Clone)]
struct Frame {
    begin: Instant,
    /// `None` when the draw put nothing on a surface.
    id: Option<u32>,
    tick: Option<u32>,
    /// Which renderer drew it. A replaced one counts from 1 again.
    renderer: u32,
    ms: f64,
    target: f64,
    /// `None` is a step that did not happen. Zero is one that took no time.
    parts: [Option<f64>; PARTS.len()],
    waits: u32,
    longest_wait: f64,
    offscreen: bool,
    gpu: Option<Gpu>,
    /// The time of the frame on the graphics card, by name.
    shares: Option<Row>,
}
impl Frame {
    fn add(&mut self, part: Part, ms: f64) {
        *self.parts[part as usize].get_or_insert(0.) += ms;
    }
    fn unexplained(&self) -> f64 {
        self.ms - self.parts.iter().flatten().sum::<f64>()
    }
    fn long(&self) -> bool {
        self.ms > self.target * LONG
    }
}

/// What each name took in one frame. A name can stand for several parts of it.
fn by_name(row: &Row) -> BTreeMap<Name, f64> {
    let mut out = BTreeMap::new();
    for part in &row.parts {
        *out.entry(part.name).or_default() += part.ms as f64;
    }
    out
}
/// Parts of the graphics card's time by name.
fn passes(parts: impl IntoIterator<Item = (Name, f64)>) -> Value {
    parts.into_iter().map(|(name, ms)| (name.to_string(), json!(round3(ms)))).collect::<Map<_, _>>().into()
}
/// What times the parts: marks around all work, or the timers inside some passes.
fn source(whole: bool) -> &'static str {
    if whole { "allWork" } else { "timedPasses" }
}

#[derive(Default)]
pub struct FrameTimes {
    open: Option<Frame>,
    done: VecDeque<Frame>,
    history: Option<usize>,
    idle: Option<Instant>,
    woke: Option<Instant>,
    callback: Option<Instant>,
    /// The open frame's draw ended here, in the current callback.
    drawn: Option<Instant>,
    renderer: u32,
    last_id: u32,
    /// The newest frame of this renderer with a GPU time.
    resolved: u32,
    untimed: bool,
}
fn ms(from: Instant, to: Instant) -> f64 {
    to.saturating_duration_since(from).as_secs_f64() * 1000.
}
impl FrameTimes {
    /// A script can opt into a longer trace before measuring a run. Writing
    /// partial traces during the run adds their cost to the next frame.
    pub fn trace_frames(&mut self, count: &Value) -> Result<(), String> {
        let n = count.as_u64().filter(|n| (KEPT as u64..=MAX_KEPT as u64).contains(n))
            .ok_or_else(|| format!("traceFrames must be an integer between {KEPT} and {MAX_KEPT}"))? as usize;
        self.history = Some(n);
        if self.done.len() > n {
            self.done.drain(..self.done.len() - n);
        }
        self.done.reserve(n - self.done.len());
        Ok(())
    }
    fn add(&mut self, part: Part, ms: f64) {
        if let Some(open) = &mut self.open {
            open.add(part, ms);
        }
    }
    /// The host hands control back to the system.
    pub fn idle(&mut self, at: Instant) {
        self.idle = Some(at);
    }
    pub fn woke(&mut self, at: Instant) {
        self.woke = Some(at);
        if let (Some(idle), Some(open)) = (self.idle.take(), &mut self.open) {
            let wait = ms(idle, at);
            open.add(Part::EventWait, wait);
            open.waits += 1;
            open.longest_wait = open.longest_wait.max(wait);
        }
    }
    /// A redraw callback starts. It may still decline to draw.
    pub fn callback(&mut self, at: Instant) {
        if let Some(woke) = self.woke.take() {
            self.add(Part::Events, ms(woke, at));
        }
        self.callback = Some(at);
        self.drawn = None;
    }
    /// This callback draws. The previous frame ends where the callback began,
    /// which is also how `metrics.frameMs` measures it.
    pub fn begin(&mut self, target: f64) {
        let Some(begin) = self.callback.take() else { return };
        if let Some(mut last) = self.open.take() {
            last.ms = ms(last.begin, begin);
            if self.done.len() >= self.history.unwrap_or(KEPT) {
                self.done.pop_front();
            }
            self.done.push_back(last);
        }
        self.open = Some(Frame {
            begin,
            id: None,
            tick: None,
            renderer: self.renderer,
            ms: 0.,
            target,
            parts: [None; PARTS.len()],
            waits: 0,
            longest_wait: 0.,
            offscreen: false,
            gpu: None,
            shares: None,
        });
    }
    /// The draw ran from `start` to `end`. `id` is the submitted frame, if any.
    pub fn draw(&mut self, start: Instant, end: Instant, handoff: Option<Handoff>, id: Option<u32>, tick: u32) {
        if let Some(id) = id {
            if id <= self.last_id {
                self.renderer += 1;
                self.resolved = 0;
            }
            self.last_id = id;
        }
        let Some(open) = &mut self.open else { return };
        open.id = id;
        open.tick = id.map(|_| tick);
        open.renderer = self.renderer;
        open.add(Part::Update, ms(open.begin, start));
        let steps = handoff.unwrap_or_default();
        open.offscreen = steps.offscreen;
        let mut encode = ms(start, end);
        for (part, step) in [(Part::Acquire, steps.acquire), (Part::Submit, steps.submit), (Part::Present, steps.present)] {
            open.parts[part as usize] = step;
            encode -= step.unwrap_or(0.);
        }
        open.add(Part::Encode, encode);
        self.drawn = Some(end);
    }
    /// A scripted run worked on its steps in this callback, from `start` to
    /// `end`. The time around it keeps its own part.
    pub fn script(&mut self, start: Instant, end: Instant) {
        let drew = self.drawn.is_some();
        self.returned(start);
        self.add(Part::Script, ms(start, end));
        *(if drew { &mut self.drawn } else { &mut self.callback }) = Some(end);
    }
    /// The redraw callback returns.
    pub fn returned(&mut self, at: Instant) {
        if let Some(drawn) = self.drawn.take() {
            self.add(Part::After, ms(drawn, at));
        } else if let Some(callback) = self.callback.take() {
            self.add(Part::Skipped, ms(callback, at));
        }
    }
    /// GPU times join the frame they were measured on, however late.
    pub fn gpu(&mut self, rows: &[f32], available: bool) {
        self.untimed = !available;
        for row in rows.chunks_exact(ROW) {
            let id = row[0] as u32;
            self.resolved = self.resolved.max(id);
            let renderer = self.renderer;
            let frame = self.open.iter_mut().chain(self.done.iter_mut().rev()).find(|f| f.id == Some(id) && f.renderer == renderer);
            if let Some(frame) = frame {
                let passes = row[2..].iter().filter(|v| v.is_finite()).map(|v| *v as f64).sum();
                frame.gpu = Some(Gpu { span: row[1] as f64, passes });
            }
        }
    }
    /// The named parts of the frames that [`Self::gpu`] got.
    pub fn gpu_parts(&mut self, rows: Vec<Row>) {
        for row in rows {
            let renderer = self.renderer;
            let frame = self.open.iter_mut().chain(self.done.iter_mut().rev()).find(|f| f.id == Some(row.frame) && f.renderer == renderer);
            if let Some(frame) = frame {
                frame.shares = Some(row);
            }
        }
    }
    /// What the graphics card did in all kept frames whose times are here.
    fn gpu_total(&self) -> Value {
        let (mut frames, mut span, mut ahead, mut unnamed, mut parts) = (0, 0., 0., 0., BTreeMap::<Name, f64>::new());
        // Frames from before the measuring began have fewer names.
        let whole = self.done.iter().filter_map(|f| f.shares.as_ref()).any(|s| s.whole);
        for row in self.done.iter().filter_map(|f| f.shares.as_ref()).filter(|s| s.whole == whole) {
            frames += 1;
            span += row.span as f64;
            ahead += row.ahead as f64;
            unnamed += row.unnamed as f64;
            for (name, ms) in by_name(row) {
                *parts.entry(name).or_default() += ms;
            }
        }
        if frames == 0 {
            return Value::Null;
        }
        json!({"frames":frames,"timed":source(whole),"spanMs":round3(span),"aheadMs":round3(ahead),"partsMs":passes(parts),"unnamedMs":round3(unnamed)})
    }
    /// The window was hidden or shown. The gap is not a frame.
    pub fn restart(&mut self) {
        self.open = None;
        self.idle = None;
        self.woke = None;
        self.callback = None;
        self.drawn = None;
    }
    fn gpu_report(&self, frame: &Frame) -> Value {
        let Some(id) = frame.id else { return Value::Null };
        let status = match frame.gpu {
            // The ten passes can overlap, so this is the least that none covers.
            Some(gpu) => {
                let mut out = json!({"status":"measured","spanMs":round3(gpu.span),"passSumMs":round3(gpu.passes),"outsidePassesMs":round3((gpu.span - gpu.passes).max(0.))});
                if let Some(shares) = &frame.shares {
                    out["timed"] = json!(source(shares.whole));
                    out["aheadMs"] = json!(round3(shares.ahead as f64));
                    out["partsMs"] = passes(by_name(shares));
                    out["unnamedMs"] = json!(round3(shares.unnamed as f64));
                }
                return out;
            }
            None if self.untimed => "unavailable",
            None if frame.renderer != self.renderer || id <= self.resolved => "missing",
            None => "pending",
        };
        json!({"status":status,"spanMs":null,"passSumMs":null,"outsidePassesMs":null})
    }
    /// The kept frames in the format that Chrome's and Perfetto's viewers open. One lane has the
    /// main thread and one the graphics card. Their clocks are not aligned: the first frame of each
    /// lane begins at zero. The parts of the main thread are totals, laid end to end.
    pub fn trace(&self) -> Value {
        let lane = |pid: u32, name: &str| json!({"ph":"M","pid":pid,"tid":1,"name":"process_name","args":{"name":name}});
        let mut events = vec![lane(1, "Main thread"), lane(2, "Graphics card")];
        let mut span = |pid: u32, kind: &str, name: String, at: f64, ms: f64, args: Value| {
            // Both ends are rounded, so that neighbours never overlap.
            let [from, to] = [at, at + ms].map(|ms| (ms * 1000. + 1e-3).floor());
            events.push(json!({"ph":"X","pid":pid,"tid":1,"cat":kind,"name":name,"ts":from,"dur":to - from,"args":args}));
        };
        let mut at = 0.;
        let mut renderer = None;
        let mut before = 0.;
        let mut first_gpu_start = None;
        for frame in &self.done {
            // A renderer owns one continuous run of frames, including the
            // ones where GPU results were unavailable or arrived too late.
            if renderer != Some(frame.renderer) {
                renderer = Some(frame.renderer);
                before = at;
                first_gpu_start = None;
            }
            let args = json!({"frame":frame.id,"tick":frame.tick,"targetMs":round3(frame.target)});
            span(1, "cpu", "Frame".into(), at, frame.ms, args.clone());
            let mut part_at = at;
            for (name, ms) in PARTS.iter().zip(frame.parts).filter_map(|(name, ms)| Some((name, ms?))) {
                span(1, "cpu", name.to_string(), part_at, ms, args.clone());
                part_at += ms;
            }
            at += frame.ms;
            // A new device has a clock of its own.
            let Some(row) = &frame.shares else { continue };
            let zero = *first_gpu_start.get_or_insert(row.start);
            let start = before + row.start - zero;
            span(2, "gpu", "Device frame".into(), start, row.span as f64, json!({"frame":frame.id,"timed":source(row.whole),"aheadMs":round3(row.ahead as f64),"unnamedMs":round3(row.unnamed as f64)}));
            let mut done = f64::MIN;
            for part in &row.parts {
                let from = (start + part.at as f64).max(done);
                done = from.max(start + part.at as f64 + part.ms as f64);
                if part.at >= 0. {
                    done = done.min(start + row.span as f64).max(from);
                }
                span(2, "gpu", part.name.to_string(), from, done - from, args.clone());
            }
        }
        json!({"traceEvents":events,"displayTimeUnit":"ms","metadata":{"timeUnit":"us","clocks":"not aligned between the lanes"}})
    }
    /// Finished frames only. The one being drawn has no end yet.
    pub fn report(&self) -> Value {
        let named = |parts: &[Option<f64>]| PARTS.iter().zip(parts).map(|(name, ms)| (name.to_string(), json!(ms.map(round3)))).collect::<Map<_, _>>();
        let mut total = [None; PARTS.len()];
        for frame in &self.done {
            for (sum, part) in total.iter_mut().zip(frame.parts) {
                *sum = part.map(|ms| sum.unwrap_or(0.) + ms).or(*sum);
            }
        }
        let mut long: Vec<(usize, &Frame)> = self.done.iter().enumerate().filter(|(_, f)| f.long()).collect();
        let count = long.len();
        long.sort_by(|a, b| b.1.ms.total_cmp(&a.1.ms));
        long.truncate(LISTED);
        long.sort_by_key(|(at, _)| *at);
        let long: Vec<Value> = long
            .into_iter()
            .map(|(_, f)| {
                json!({"frame":f.id,"ms":round3(f.ms),"targetMs":round3(f.target),"partsMs":named(&f.parts),"unexplainedMs":round3(f.unexplained()),
                    "eventWaits":f.waits,"longestEventWaitMs":(f.waits > 0).then_some(round3(f.longest_wait)),"offscreen":f.offscreen,"gpu":self.gpu_report(f)})
            })
            .collect();
        json!({"frames":self.done.len(),"ms":round3(self.done.iter().map(|f| f.ms).sum()),"partsMs":named(&total),
            "unexplainedMs":round3(self.done.iter().map(Frame::unexplained).sum()),"gpu":self.gpu_total(),"longCount":count,"long":long})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render::gpu_parts::Part;
    use std::time::Duration;

    fn row(frame: u32, span: f32, pass: f32) -> [f32; ROW] {
        let mut row = [f32::NAN; ROW];
        (row[0], row[1], row[2]) = (frame as f32, span, pass);
        row
    }
    /// A 60 Hz frame: 2 ms of update, a 5 ms draw, 1 ms after it, 4 ms of
    /// waiting and 0.5 ms of events. `gap` follows the callback unmarked.
    fn frame(times: &mut FrameTimes, at: &mut Instant, id: u32, acquire: f64, gap: f64) {
        let mut step = |ms: f64| {
            *at += Duration::from_secs_f64(ms / 1000.);
            *at
        };
        times.callback(step(0.));
        times.begin(1000. / 60.);
        let start = step(2.);
        let end = step(5. + acquire);
        let steps = Handoff { acquire: Some(acquire), submit: Some(1.), present: Some(0.), offscreen: false };
        times.draw(start, end, Some(steps), Some(id), id / 2);
        times.returned(step(1.));
        times.idle(step(gap));
        times.woke(step(4.));
        step(0.5);
    }

    #[test]
    fn longer_scripted_run_keeps_the_presented_ticks_and_has_a_bound() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        for id in 1..=1100 {
            frame(&mut times, &mut at, id, 0., 0.);
        }
        assert_eq!(times.done.len(), KEPT);
        for bad in [json!(-1), json!(1023), json!(8193), json!("4096"), json!(4096.5)] {
            assert!(times.trace_frames(&bad).is_err());
        }
        times.trace_frames(&json!(2048)).unwrap();
        for id in 1101..=3200 {
            frame(&mut times, &mut at, id, 0., 0.);
        }
        let trace = times.trace();
        let args = trace["traceEvents"].as_array().unwrap().iter()
            .filter(|e| e["name"] == "Frame").map(|e| &e["args"]).collect::<Vec<_>>();
        assert_eq!(args.len(), 2048);
        for (n, arg) in args.iter().enumerate() {
            assert_eq!(arg["frame"], 1152 + n);
            assert_eq!(arg["tick"], (1152 + n) / 2);
        }
        times.trace_frames(&json!(KEPT)).unwrap();
        assert_eq!(times.done.len(), KEPT);
        assert_eq!(times.done.back().unwrap().id, Some(3199));
    }

    #[test]
    fn parts_add_up_and_the_rest_is_unexplained() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        frame(&mut times, &mut at, 1, 0., 0.);
        frame(&mut times, &mut at, 2, 900., 30.);
        assert_eq!(times.report()["frames"], 1);
        frame(&mut times, &mut at, 3, 0., 0.);
        let report = times.report();
        assert_eq!((&report["frames"], &report["longCount"]), (&json!(2), &json!(1)));
        let long = &report["long"][0];
        assert_eq!(long["frame"], 2);
        assert_eq!(long["ms"], 942.5);
        assert_eq!(long["unexplainedMs"], 30.0);
        assert_eq!(long["partsMs"], json!({"eventWait":4.0,"events":0.5,"update":2.0,"acquire":900.0,"encode":4.0,"submit":1.0,"present":0.0,"after":1.0,"script":null,"skipped":null}));
        assert_eq!(report["ms"], 955.0);
    }

    #[test]
    fn a_script_step_is_not_the_games_time() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        let mut step = |ms: u64| {
            at += Duration::from_millis(ms);
            at
        };
        times.callback(step(0));
        times.begin(16.);
        let (start, end) = (step(2), step(5));
        times.draw(start, end, None, Some(1), 0);
        // Saving a picture after the draw.
        let (start, end) = (step(3), step(900));
        times.script(start, end);
        times.returned(step(1));
        // A callback that draws nothing can still run a step.
        times.callback(step(0));
        let (start, end) = (step(4), step(50));
        times.script(start, end);
        times.returned(step(6));
        times.callback(step(0));
        times.begin(16.);
        let long = &times.report()["long"][0];
        assert_eq!((&long["ms"], &long["unexplainedMs"]), (&json!(971.0), &json!(0.0)));
        assert_eq!((&long["partsMs"]["after"], &long["partsMs"]["script"], &long["partsMs"]["skipped"]), (&json!(4.0), &json!(950.0), &json!(10.0)));
    }

    #[test]
    fn a_trace_has_both_lanes_and_the_same_totals() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        for id in 1..=4 {
            frame(&mut times, &mut at, id, 0., 0.);
        }
        let rows = [1u32, 2].map(|frame| {
            let parts = vec![Part { name: Name::Pass("rayStructures"), at: -1.5, ms: 1. }, Part { name: Name::Pass("forward"), at: 0.5, ms: 3. }];
            Row { frame, start: 5000. + frame as f64 * 16., span: 4., ahead: 1., unnamed: 1., parts, whole: true }
        });
        times.gpu_parts(rows.to_vec());
        let trace = times.trace();
        let events = trace["traceEvents"].as_array().unwrap();
        let of = |kind: &str, name: &str| events.iter().filter(|e| e["cat"] == kind && e["name"] == name).map(|e| (e["args"]["frame"].as_u64().unwrap(), e["ts"].as_f64().unwrap(), e["dur"].as_f64().unwrap())).collect::<Vec<_>>();
        assert_eq!(of("gpu", "Device frame"), [(1, 0., 4000.), (2, 16000., 4000.)]);
        assert_eq!(of("gpu", "forward"), [(1, 500., 3000.), (2, 16500., 3000.)]);
        assert_eq!(of("gpu", "rayStructures"), [(1, -1500., 1000.), (2, 14500., 1000.)]);
        // The parts of the main thread lie inside its frames.
        let frames = of("cpu", "Frame");
        assert_eq!(frames.len(), times.report()["frames"].as_u64().unwrap() as usize);
        assert!(frames.windows(2).all(|f| (f[0].1 + f[0].2 - f[1].1).abs() <= 1.));
        assert!(of("cpu", "update").iter().zip(&frames).all(|(part, frame)| part.2 == 2000. && part.1 >= frame.1 && part.1 + part.2 <= frame.1 + frame.2));
    }

    #[test]
    fn late_gpu_times_keep_their_frame_and_missing_is_not_zero() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        for id in 1..=100 {
            frame(&mut times, &mut at, id, 50., 0.);
        }
        let status = |times: &FrameTimes| times.report()["long"].as_array().unwrap().iter().map(|f| (f["frame"].as_u64().unwrap(), f["gpu"].clone())).collect::<std::collections::BTreeMap<_, _>>();
        // Equal lengths, so the oldest are listed.
        assert_eq!(status(&times)[&4]["status"], "pending");
        assert!(status(&times)[&4]["spanMs"].is_null());
        times.gpu(&[row(3, 1560., 60.), row(5, 0., 0.)].concat(), true);
        let gpu = status(&times);
        assert_eq!(gpu[&3], json!({"status":"measured","spanMs":1560.0,"passSumMs":60.0,"outsidePassesMs":1500.0}));
        assert_eq!(gpu[&4]["status"], "missing");
        assert_eq!(gpu[&5]["spanMs"], 0.0);
        assert_eq!(gpu[&6]["status"], "pending");
        // The named parts come beside them, only of passes that ran, and add up over the frames.
        assert!(times.report()["gpu"].is_null());
        let split = |frame, span, ahead, unnamed, parts: &[(Name, f32)], whole| Row { frame, start: 0., span, ahead, unnamed, parts: parts.iter().map(|&(name, ms)| Part { name, at: 0., ms }).collect(), whole };
        let ran = [(Name::Pass("forward"), 59.5), (Name::Pass("culling"), 0.25)];
        times.gpu_parts(vec![split(3, 1560., 0., 1500.25, &ran, false), split(5, 0., 0., 0., &[], false), split(999, 9., 0., 9., &ran, false)]);
        let named = json!({"culling":0.25,"forward":59.5});
        assert_eq!((&status(&times)[&3]["partsMs"], &status(&times)[&3]["unnamedMs"]), (&named, &json!(1500.25)));
        assert_eq!(times.report()["gpu"], json!({"frames":2,"timed":"timedPasses","spanMs":1560.0,"aheadMs":0.0,"partsMs":named,"unnamedMs":1500.25}));
        // Once all work is measured, the frames from before are not mixed in.
        times.gpu_parts(vec![split(7, 4., 1., 0.5, &[(Name::Plugin("ocean", "water"), 3.5), (Name::Pass("rayStructures"), 1.)], true)]);
        assert_eq!(times.report()["gpu"], json!({"frames":1,"timed":"allWork","spanMs":4.0,"aheadMs":1.0,"partsMs":{"plugin.ocean.water":3.5,"rayStructures":1.0},"unnamedMs":0.5}));
        // A replacement renderer reuses the IDs. Old frames keep their own.
        for id in 1..=8 {
            frame(&mut times, &mut at, id, 90., 0.);
        }
        times.gpu(&row(6, 7., 7.), true);
        let report = times.report();
        let listed: Vec<_> = report["long"].as_array().unwrap().iter().filter(|f| f["frame"] == 6).map(|f| f["gpu"]["status"].clone()).collect();
        assert_eq!(listed, ["missing", "measured"]);
        times.gpu(&[], false);
        assert_eq!(times.report()["long"].as_array().unwrap().last().unwrap()["gpu"]["status"], "unavailable");
    }

    #[test]
    fn a_skipped_surface_has_no_frame_and_a_hidden_window_no_interval() {
        let (mut times, mut at) = (FrameTimes::default(), Instant::now());
        let mut step = |ms: u64| {
            at += Duration::from_millis(ms);
            at
        };
        times.callback(step(0));
        times.begin(16.);
        let (start, end) = (step(1), step(1000));
        times.draw(start, end, Some(Handoff { acquire: Some(1000.), ..Default::default() }), None, 0);
        times.returned(step(0));
        // Declined by the pacing policy.
        times.callback(step(0));
        times.returned(step(2));
        times.callback(step(0));
        times.begin(16.);
        let long = &times.report()["long"][0];
        assert!(long["frame"].is_null() && long["gpu"].is_null() && long["partsMs"]["present"].is_null());
        assert!(long["longestEventWaitMs"].is_null());
        assert_eq!(long["partsMs"]["skipped"], 2.0);
        times.restart();
        times.callback(step(60_000));
        times.begin(16.);
        assert_eq!(times.report()["frames"], 1);
    }
}
