//! The way between the game and the sound. The game changes the mix through a
//! `Desk`, and a `Booth` holds the engine and mixes. Neither waits for the
//! other: each side leaves boxes in a row of slots that the other empties.
//!
//! For a device the booth has a thread of its own. It mixes a little ahead into
//! a `Ring`, and the device's callback only copies from there. So it takes no
//! lock, uses no heap and decodes nothing, whatever the mix costs. Without a
//! device, both halves work on the caller's thread and give the same samples.
use super::dsp::Convolver;
use super::engine::{BUSES, Engine, Stream, Voice};
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::*},
    },
    thread::{JoinHandle, Thread},
    time::{Duration, Instant},
};

/// Batches that can be on their way: about a second of ticks.
const MAIL: usize = 64;
/// Frames mixed at once.
const PART: usize = 128;
/// Frames over which the sound fades where the mix is cut or missing.
const FADE: usize = 48;
/// Frames that a report on the mix may be old.
const REPORT: u64 = 4800;

struct Slots<T>(Box<[AtomicPtr<T>]>);
impl<T> Drop for Slots<T> {
    fn drop(&mut self) {
        for slot in &mut self.0 {
            let item = std::mem::replace(slot.get_mut(), null_mut());
            if !item.is_null() {
                // SAFETY: the slot had the only pointer to this box.
                drop(unsafe { Box::from_raw(item) });
            }
        }
    }
}
pub struct Sender<T> {
    slots: Arc<Slots<T>>,
    at: usize,
}
pub struct Receiver<T> {
    slots: Arc<Slots<T>>,
    at: usize,
}
/// A bounded way from one thread to another that keeps the order.
fn mail<T: Send>(size: usize) -> (Sender<T>, Receiver<T>) {
    let slots = Arc::new(Slots((0..size).map(|_| AtomicPtr::default()).collect()));
    (Sender { slots: slots.clone(), at: 0 }, Receiver { slots, at: 0 })
}
impl<T> Sender<T> {
    /// Gives the item back when every slot is taken.
    fn send(&mut self, item: Box<T>) -> Result<(), Box<T>> {
        let slot = &self.slots.0[self.at];
        // Only this side fills a slot, so an empty one stays empty.
        if !slot.load(Acquire).is_null() {
            return Err(item);
        }
        slot.store(Box::into_raw(item), Release);
        self.at = (self.at + 1) % self.slots.0.len();
        Ok(())
    }
}
impl<T> Receiver<T> {
    fn take(&mut self) -> Option<Box<T>> {
        let item = self.slots.0[self.at].swap(null_mut(), AcqRel);
        if item.is_null() {
            return None;
        }
        self.at = (self.at + 1) % self.slots.0.len();
        // SAFETY: `send` made it from a box, and the swap took the only pointer.
        Some(unsafe { Box::from_raw(item) })
    }
}

/// Finished stereo frames on their way to the device.
pub struct Ring {
    frames: Box<[AtomicU64]>,
    written: AtomicUsize,
    read: AtomicUsize,
    /// The device goes on from here when it has not come so far. What lies
    /// before belongs to a run that the game has left.
    skip: AtomicUsize,
    /// Frames the device last asked for.
    asked: AtomicUsize,
    /// Frames kept on top of that. Grows when the mix came too late, and stays.
    spare: AtomicUsize,
    pub calls: AtomicU64,
    /// Callbacks that found too little.
    pub gaps: AtomicU64,
    /// The longest time that one part took to mix, in microseconds.
    longest: AtomicU64,
}
impl Ring {
    /// Room for a second.
    fn new(rate: f64) -> Self {
        Self {
            frames: (0..rate as usize).map(|_| AtomicU64::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            skip: AtomicUsize::new(0),
            // A device first asks for its whole buffer.
            asked: AtomicUsize::new((rate * 0.025) as usize),
            spare: AtomicUsize::new(PART),
            calls: AtomicU64::new(0),
            gaps: AtomicU64::new(0),
            longest: AtomicU64::new(0),
        }
    }
    fn len(&self) -> usize {
        self.written.load(Acquire).wrapping_sub(self.read.load(Acquire))
    }
    /// Frames to have ready: what the device asks for and a part more, and 8 ms
    /// at least. When every processor thread is busy, a heavy part takes 3 ms,
    /// and Windows can keep the thread waiting for 2 ms of every 10. A short
    /// period cannot absorb that.
    pub fn ahead(&self) -> usize {
        let least = self.frames.len() / 125;
        (self.asked.load(Relaxed) + self.spare.load(Relaxed)).max(least).min(self.frames.len() - PART)
    }
    fn frame(&self, at: usize) -> [f32; 2] {
        let bits = self.frames[at % self.frames.len()].load(Relaxed);
        [f32::from_bits((bits >> 32) as u32), f32::from_bits(bits as u32)]
    }
    /// How far the ring has been dropped for a cut.
    #[cfg(any(test,feature="playback-tests"))]
    pub fn dropped(&self) -> usize {
        self.skip.load(Acquire)
    }
    fn push(&self, stereo: &[f32]) {
        let at = self.written.load(Relaxed);
        for (i, s) in stereo.chunks_exact(2).enumerate() {
            let bits = u64::from(s[0].to_bits()) << 32 | u64::from(s[1].to_bits());
            self.frames[at.wrapping_add(i) % self.frames.len()].store(bits, Relaxed);
        }
        self.written.store(at.wrapping_add(stereo.len() / 2), Release);
    }
}
/// The device's end of the ring. The device can change during a game, and the
/// mixer keeps the rate it started with.
pub struct Feed {
    shared: Arc<Shared>,
    channels: usize,
    /// Mixer frames per device frame.
    step: f64,
    at: f64,
    ends: [[f32; 2]; 2],
    playing: bool,
    /// The last frame there was, and how much of it is heard. Falls to
    /// silence when the mix runs out.
    last: [f32; 2],
    open: f32,
    /// Frames of a left run that still fade out, and where they lie.
    old: (usize, usize),
}
impl Feed {
    pub fn new(shared: Arc<Shared>, rate: f64, channels: usize) -> Self {
        let ring = &shared.ring;
        ring.read.store(ring.written.load(Acquire), Release);
        ring.asked.store((shared.rate * 0.025) as usize, Relaxed);
        Self { step: shared.rate / rate, shared, channels, at: 1., ends: [[0.; 2]; 2], playing: false, last: [0.; 2], open: 1., old: (0, 0) }
    }
    /// Extra channels stay silent, and a single channel carries the average.
    pub fn fill<T>(&mut self, out: &mut [T], sample: impl Fn(f32) -> T) {
        let ring = &self.shared.ring;
        if !self.playing {
            self.playing = true;
            raise_callback();
        }
        let count = out.len() / self.channels;
        // `at` lies between the two ends. Take every frame this block passes.
        let need = (self.at + self.step * count.saturating_sub(1) as f64).floor() as usize;
        let mut from = ring.read.load(Relaxed);
        let cut = ring.skip.load(Acquire).wrapping_sub(from);
        if (cut as isize) > 0 {
            self.old = (cut.min(FADE), from);
            from = from.wrapping_add(cut);
        }
        let there = ring.written.load(Acquire).wrapping_sub(from);
        let mut taken = 0;
        for frame in out.chunks_exact_mut(self.channels) {
            while self.at >= 1. {
                self.ends[0] = self.ends[1];
                let left = there.saturating_sub(taken);
                if left > 0 {
                    self.last = ring.frame(from.wrapping_add(taken));
                    if self.old.0 > 0 {
                        let (share, old) = (self.old.0 as f32 / FADE as f32, ring.frame(self.old.1));
                        self.last = std::array::from_fn(|c| self.last[c] + (old[c] - self.last[c]) * share);
                        self.old = (self.old.0 - 1, self.old.1.wrapping_add(1));
                    }
                }
                // Close in time for the last frame, and open again after a gap.
                let closing = there < need && left <= FADE;
                self.open = (self.open + if closing { -1. } else { 1. } / FADE as f32).clamp(0., 1.);
                self.ends[1] = self.last.map(|v| v * self.open);
                taken += 1;
                self.at -= 1.;
            }
            let [l, r]: [f32; 2] = std::array::from_fn(|c| {
                let (a, b) = (self.ends[0][c], self.ends[1][c]);
                if self.step == 1. { b } else { a + (b - a) * self.at as f32 }
            });
            for (c, o) in frame.iter_mut().enumerate() {
                *o = sample(match (c, self.channels) {
                    (0, 1) => (l + r) * 0.5,
                    (0, _) => l,
                    (1, _) => r,
                    _ => 0.,
                });
            }
            self.at += self.step;
        }
        ring.read.store(from.wrapping_add(taken.min(there)), Release);
        ring.asked.store(need, Relaxed);
        ring.calls.fetch_add(1, Relaxed);
        // A device that is about to pause may still ask.
        if need > there && self.shared.pace.load(Relaxed) == Pace::Device as u8 {
            ring.gaps.fetch_add(1, Relaxed);
            // Two parts more each time, to 60 ms.
            let more = ring.spare.load(Relaxed) + 2 * PART;
            ring.spare.store(more.min((self.shared.rate * 0.06) as usize), Relaxed);
        }
        self.shared.wake();
    }
}

/// What moves the booth's clock.
#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum Pace {
    /// A device that takes the frames.
    Device,
    /// Nothing takes them, and the time goes on.
    Clock,
    Held,
}
/// What both sides and the device read.
pub struct Shared {
    pub rate: f64,
    frame: AtomicU64,
    pub ring: Ring,
    pace: AtomicU8,
    /// The game wants a report.
    asked: AtomicBool,
    reports: AtomicU32,
    closing: AtomicBool,
    dead: AtomicBool,
    thread: std::sync::OnceLock<Thread>,
}
impl Shared {
    fn wake(&self) {
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }
    pub fn pace(&self, pace: Pace) {
        self.pace.store(pace as u8, Release);
        self.wake();
    }
    /// Frames that the mix is about to make up for.
    fn owed(&self) -> usize {
        if self.pace.load(Relaxed) == Pace::Device as u8 { self.ring.ahead().saturating_sub(self.ring.len()) } else { 0 }
    }
    /// Wait until the ring can serve the first callback. For the thread that
    /// starts a device.
    pub fn settle(&self) {
        let start = Instant::now();
        while self.ring.len() < self.ring.ahead() && start.elapsed() < Duration::from_millis(60) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// A scheduled value of the mix.
#[derive(Clone, Copy)]
pub enum Knob {
    Master,
    Bus(usize),
    Duck,
    /// The send into the engine's zone room.
    Zone,
    Gain(u64),
    Pan(u64),
    Cutoff(u64),
}
#[derive(Clone, Copy)]
pub enum Turn {
    Cancel,
    Set(f32),
    /// Approach a level with a time constant in seconds.
    Approach(f32, f32),
    /// Reach a level in a straight line at a frame.
    Line(f32, u64),
}
pub enum Command {
    Turn(Knob, u64, Turn),
    Voice(Voice),
    /// Fade a voice out from a frame on.
    Release(u64, u64),
    Remove(u64),
    /// The engine's own graphs: the stream, and the room of their zones.
    Install(Option<Box<Stream>>, Option<Box<Convolver>>),
    ResetStream,
    /// One row for the stream.
    Row(Value),
    ShiftRows(u64),
    /// The game has left the run it was in. What is mixed ahead of this must
    /// not be heard any more.
    Cut,
    /// Sample for sample, without the limiter and with a longer queue of rows.
    Offline,
}
enum Back {
    Ended(u64),
    Report(Report),
}
#[derive(Clone, Copy)]
pub struct VoiceState {
    pub id: u64,
    pub gain: f32,
    pub pan: Option<f32>,
    pub layers: usize,
}
pub struct StreamState {
    pub error: Option<String>,
    pub state: String,
    pub late: u64,
    pub cursor: u64,
}
/// How the mix stood when the booth last said so.
#[derive(Default)]
pub struct Report {
    pub peak: f32,
    pub loudest: f32,
    /// Channels over full scale after device limiting.
    pub clipped: u64,
    pub reduction: f32,
    pub callbacks: u64,
    pub master: f32,
    pub buses: [f32; BUSES.len()],
    pub zone: f32,
    /// Voices that came after their time and started late.
    pub late: u64,
    pub voices: Vec<VoiceState>,
    pub stream: Option<StreamState>,
}

#[derive(Debug)]
pub struct Health {
    /// Callbacks that found too little.
    pub gaps: u64,
    /// Frames mixed ahead of the device.
    pub ahead: usize,
    /// The longest time that a part of 128 frames took to mix, in milliseconds.
    pub longest: f64,
    /// Batches that wait on the game's side.
    pub waiting: usize,
}
/// The game's side.
pub struct Desk {
    pub rate: f64,
    /// The frame the mix had reached when the game last looked.
    pub frame: u64,
    /// The frame it reaches next without waiting for the device.
    soon: u64,
    batch: Vec<Command>,
    /// Batches that found no free slot, oldest first.
    waiting: VecDeque<Box<Vec<Command>>>,
    out: Sender<Vec<Command>>,
    back: Receiver<Back>,
    shared: Arc<Shared>,
    voices: HashSet<u64>,
    /// Whether there is a stream, and whether it places sounds in 3D.
    stream: Option<bool>,
    pub report: Report,
}
impl Desk {
    /// See where the mix is.
    pub fn look(&mut self) {
        self.frame = self.shared.frame.load(Acquire);
        self.soon = self.frame + self.shared.owed() as u64;
        while let Some(back) = self.back.take() {
            match *back {
                Back::Ended(id) => drop(self.voices.remove(&id)),
                Back::Report(report) => self.report = report,
            }
        }
    }
    /// Hand over everything since the last call, to be heard at once.
    pub fn send(&mut self) {
        if !self.batch.is_empty() {
            self.waiting.push_back(Box::new(std::mem::take(&mut self.batch)));
        }
        if self.stopped() {
            self.waiting.clear();
        }
        while let Some(batch) = self.waiting.pop_front() {
            if let Err(batch) = self.out.send(batch) {
                self.waiting.push_front(batch);
                break;
            }
        }
    }
    /// The booth's thread has ended by a fault.
    pub fn stopped(&self) -> bool {
        self.shared.dead.load(Relaxed)
    }
    /// A new report where a thread mixes, or the last one after 50 ms.
    pub fn ask(&mut self) {
        self.shared.asked.store(true, Release);
        if self.shared.thread.get().is_none() {
            return;
        }
        self.send();
        let (before, start) = (self.shared.reports.load(Acquire), Instant::now());
        self.shared.wake();
        while self.shared.reports.load(Acquire) == before && start.elapsed() < Duration::from_millis(50) && !self.stopped() {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.look();
    }
    /// The earliest time that a sound of this batch can count on.
    pub fn soon(&self) -> f64 {
        self.soon as f64 / self.rate
    }
    pub fn now(&self) -> f64 {
        self.frame as f64 / self.rate
    }
    pub fn at(&self, seconds: f64) -> u64 {
        (seconds.max(0.) * self.rate).round() as u64
    }
    pub fn noise_seconds(&self) -> f64 {
        Engine::noise_frames(self.rate) as f64 / self.rate
    }
    pub fn health(&self) -> Health {
        let ring = &self.shared.ring;
        Health {
            gaps: ring.gaps.load(Relaxed),
            ahead: if self.shared.thread.get().is_some() { ring.ahead() } else { 0 },
            longest: ring.longest.load(Relaxed) as f64 / 1000.,
            waiting: self.waiting.len(),
        }
    }

    fn push(&mut self, command: Command) {
        self.batch.push(command);
    }
    pub fn turn(&mut self, knob: Knob, at: u64, turn: Turn) {
        self.push(Command::Turn(knob, at, turn));
    }
    pub fn set(&mut self, knob: Knob, value: f32, at: u64) {
        self.turn(knob, at, Turn::Set(value));
    }
    pub fn approach(&mut self, knob: Knob, value: f32, at: u64, seconds: f32) {
        self.turn(knob, at, Turn::Approach(value, seconds));
    }
    pub fn cancel(&mut self, knob: Knob, at: u64) {
        self.turn(knob, at, Turn::Cancel);
    }
    /// Whether a voice still has a source to play.
    pub fn sounds(&self, id: u64) -> bool {
        self.voices.contains(&id)
    }
    pub fn start(&mut self, voice: Voice) {
        self.voices.insert(voice.id);
        self.push(Command::Voice(voice));
    }
    /// Give a voice that starts with this batch another source.
    pub fn add(&mut self, id: u64, source: super::engine::Source) {
        let voice = self.batch.iter_mut().rev().find_map(|c| match c {
            Command::Voice(v) if v.id == id => Some(v),
            _ => None,
        });
        debug_assert!(voice.is_some(), "a source for a voice that has started");
        if let Some(voice) = voice {
            voice.sources.push(source);
        }
    }
    pub fn release(&mut self, id: u64, at: u64) {
        self.push(Command::Release(id, at));
    }
    pub fn remove(&mut self, id: u64) {
        self.voices.remove(&id);
        self.push(Command::Remove(id));
    }
    pub fn install(&mut self, stream: Option<Stream>, zone: Option<Convolver>) {
        self.stream = stream.as_ref().map(Stream::wide);
        self.push(Command::Install(stream.map(Box::new), zone.map(Box::new)));
    }
    pub fn has_stream(&self) -> bool {
        self.stream.is_some()
    }
    /// Whether the stream places sounds in 3D.
    pub fn wide(&self) -> bool {
        self.stream == Some(true)
    }
    pub fn stream_failed(&self) -> bool {
        self.report.stream.as_ref().is_some_and(|s| s.error.is_some())
    }
    pub fn row(&mut self, row: Value) {
        if self.has_stream() {
            self.push(Command::Row(row));
        }
    }
    pub fn reset_stream(&mut self) {
        if self.has_stream() {
            self.push(Command::ResetStream);
        }
    }
    pub fn cut(&mut self) {
        self.push(Command::Cut);
    }
    pub fn shift_rows(&mut self, soon: u64) {
        self.push(Command::ShiftRows(soon));
    }
    pub fn offline(&mut self) {
        self.push(Command::Offline);
    }
}

/// The side that mixes.
pub struct Booth {
    pub engine: Engine,
    batches: Receiver<Vec<Command>>,
    out: Sender<Back>,
    /// News that found no free slot, oldest first.
    waiting: VecDeque<Box<Back>>,
    pub shared: Arc<Shared>,
    reported: u64,
    failed: bool,
    /// Where in the ring the run begins that the device should go to.
    cut: Option<usize>,
    /// When the time began to run without a device, and the frame then.
    clock: Option<(Instant, u64)>,
}
/// Both sides of one engine.
pub fn open(engine: Engine) -> (Desk, Booth) {
    let (out, batches) = mail(MAIL);
    let (news, back) = mail(MAIL * 16);
    let shared = Arc::new(Shared {
        rate: engine.rate,
        frame: AtomicU64::new(engine.frame),
        ring: Ring::new(engine.rate),
        pace: AtomicU8::new(Pace::Held as u8),
        asked: AtomicBool::new(false),
        reports: AtomicU32::new(0),
        closing: AtomicBool::new(false),
        dead: AtomicBool::new(false),
        thread: Default::default(),
    });
    let desk = Desk {
        rate: engine.rate,
        frame: engine.frame,
        soon: engine.frame,
        batch: vec![],
        waiting: VecDeque::new(),
        out,
        back,
        shared: shared.clone(),
        voices: HashSet::new(),
        stream: None,
        report: Report::default(),
    };
    (desk, Booth { engine, batches, out: news, waiting: VecDeque::new(), shared, reported: 0, failed: false, cut: None, clock: None })
}
impl Booth {
    /// Take what the game has sent.
    pub(super) fn take(&mut self) {
        while let Some(batch) = self.batches.take() {
            for command in *batch {
                match command {
                    Command::Cut => self.cut = Some(self.shared.ring.written.load(Relaxed)),
                    command => self.engine.apply(command),
                }
            }
        }
    }
    fn tell(&mut self) {
        for id in self.engine.ended.drain(..) {
            self.waiting.push_back(Box::new(Back::Ended(id)));
        }
        let failed = self.engine.stream.as_ref().is_some_and(|s| s.error.is_some());
        if self.shared.asked.swap(false, AcqRel) || failed != self.failed || self.engine.frame >= self.reported + REPORT {
            self.failed = failed;
            self.report();
        }
        self.flush();
        self.shared.frame.store(self.engine.frame, Release);
    }
    fn flush(&mut self) {
        while let Some(back) = self.waiting.pop_front() {
            if let Err(back) = self.out.send(back) {
                self.waiting.push_front(back);
                return;
            }
        }
    }
    /// Say how the mix stands.
    pub fn report(&mut self) {
        self.reported = self.engine.frame;
        let mut report = self.engine.report();
        if self.shared.thread.get().is_some() {
            report.callbacks = self.shared.ring.calls.load(Relaxed);
        }
        // One that the game has not taken is out of date.
        self.waiting.retain(|b| matches!(**b, Back::Ended(_)));
        self.waiting.push_back(Box::new(Back::Report(report)));
        self.flush();
        if self.waiting.is_empty() {
            self.shared.reports.fetch_add(1, Release);
        }
    }
    /// Mix interleaved frames on the caller's thread.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        self.take();
        self.engine.render(out, channels);
        self.tell();
    }
    pub(super) fn packet(&mut self, out: &mut [f32], channels: usize, taps: bool, guest: Option<&mut Booth>) {
        self.take();
        if let Some(other) = guest {
            other.take();
            self.engine.packet(out, channels, taps, Some(&mut other.engine));
            other.tell();
        } else {
            self.engine.packet(out, channels, taps, None);
        }
        self.tell();
    }
    /// Mix on a thread of its own, until `Mixing` is dropped. It runs when this returns. A busy
    /// computer can take 100 ms to give a new thread its first turn. A device that found nothing
    /// meanwhile would have the mix keep further ahead for the rest of the game.
    pub fn spawn(self) -> Mixing {
        let shared = self.shared.clone();
        let (runs, started) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("sound".into()).spawn(move || self.run(runs)).ok();
        if thread.is_none() {
            shared.dead.store(true, Relaxed);
        }
        let _ = started.recv();
        Mixing { shared, thread }
    }
    fn run(mut self, runs: std::sync::mpsc::Sender<()>) {
        struct Ending(Arc<Shared>);
        impl Drop for Ending {
            fn drop(&mut self) {
                self.0.dead.store(true, Relaxed);
            }
        }
        let shared = self.shared.clone();
        let _ending = Ending(shared.clone());
        raise_mixing();
        let _ = shared.thread.set(std::thread::current());
        drop(runs);
        while !shared.closing.load(Acquire) {
            if let Some(wait) = self.round() {
                std::thread::park_timeout(wait);
            }
        }
    }
    /// Mix one part if one is due. Otherwise only take what the game sent, and say how long
    /// nothing will be due unless somebody asks.
    pub fn round(&mut self) -> Option<Duration> {
        let shared = self.shared.clone();
        let ring = &shared.ring;
        let pace = shared.pace.load(Acquire);
        let device = pace == Pace::Device as u8;
        if !device && let Some(cut) = self.cut.take() {
            // Nothing takes the ring, so nothing has to be in it first.
            ring.skip.store(cut, Release);
        }
        let (due, wait) = if pace == Pace::Clock as u8 {
            let (since, from) = *self.clock.get_or_insert((Instant::now(), self.engine.frame));
            let due = (from + (since.elapsed().as_secs_f64() * shared.rate) as u64).saturating_sub(self.engine.frame);
            if due as f64 > shared.rate {
                // The computer slept. Nothing is owed for that.
                self.clock = None;
            }
            (self.clock.is_some() && due >= PART as u64, 5)
        } else {
            self.clock = None;
            // Behind a cut, the ring fills up before the device goes there.
            let mixed = self.cut.map_or(usize::MAX, |cut| ring.written.load(Relaxed).wrapping_sub(cut));
            let full = ring.len().min(mixed) >= ring.ahead();
            if full && let Some(cut) = self.cut.take() {
                ring.skip.store(cut, Release);
            }
            (device && !full, 50)
        };
        if due {
            let (start, mut part) = (Instant::now(), [0f32; PART * 2]);
            self.render(&mut part, 2);
            ring.longest.fetch_max(start.elapsed().as_micros() as u64, Relaxed);
            if device {
                ring.push(&part);
            }
            return None;
        }
        self.take();
        self.tell();
        self.cut.is_none().then(|| Duration::from_millis(wait))
    }
}
/// Keeps the booth's thread going.
pub struct Mixing {
    pub shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for Mixing {
    fn drop(&mut self) {
        self.shared.closing.store(true, Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// The output library means to raise the priority of its thread on Windows. It
/// passes a thread's ID where the system wants a handle, so nothing happens.
fn raise_callback() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
}
/// Whether the system took the thread for one that plays sound.
pub fn raise_mixing() -> bool {
    // The system's scheduler for sound, which goes before all ordinary threads.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let mut index = 0;
        let taken = !AvSetMmThreadCharacteristicsW(windows_sys::w!("Pro Audio"), &mut index).is_null();
        if !taken {
            raise_callback();
        }
        taken
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(class: u32, relative: i32) -> i32;
        }
        const USER_INTERACTIVE: u32 = 0x21;
        unsafe { pthread_set_qos_class_self_np(USER_INTERACTIVE, 0) == 0 }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> (Desk, Booth) {
        open(Engine::new(48000., 0.))
    }
    /// The largest step between two neighbouring frames of one side.
    fn step(of: &[f32]) -> f32 {
        of.windows(3).step_by(2).map(|w| (w[2] - w[0]).abs()).fold(0., f32::max)
    }

    #[test]
    #[cfg(windows)]
    fn the_first_callback_raises_its_own_thread() {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
        let (_desk, booth) = shared();
        let mut feed = Feed::new(booth.shared.clone(), 48000., 2);
        let priority = std::thread::spawn(move || {
            feed.fill(&mut [0f32; 2], |v| v);
            unsafe { GetThreadPriority(GetCurrentThread()) }
        });
        assert_eq!(priority.join().unwrap(), THREAD_PRIORITY_TIME_CRITICAL);
    }

    #[test]
    fn the_thread_that_mixes_runs_before_a_device_asks_it() {
        for _ in 0..20 {
            let (_desk, booth) = shared();
            assert!(booth.spawn().shared.thread.get().is_some());
        }
    }

    #[test]
    fn the_sound_fades_out_and_in_where_the_mix_runs_dry() {
        for there in [600usize, 100, 20, 0] {
            let (_desk, booth) = shared();
            let ring = &booth.shared.ring;
            let mut feed = Feed::new(booth.shared.clone(), 48000., 2);
            booth.shared.pace(Pace::Device);
            let before = ring.ahead();
            ring.push(&vec![0.5; 2 * (480 + there)]);
            let mut heard = vec![0f32; 2 * 480];
            feed.fill(&mut heard, |v| v);
            assert!(heard.iter().all(|v| *v == 0.5) && ring.gaps.load(Relaxed) == 0);
            ring.asked.store((48000. * 0.025) as usize, Relaxed);
            let mut out = vec![0f32; 2 * 720];
            feed.fill(&mut out, |v| v);
            heard.extend(&out);
            assert_eq!(out[2 * 719], 0., "{there} frames were left");
            assert_eq!(ring.gaps.load(Relaxed), 1);
            ring.push(&vec![0.5; 2 * 480]);
            let mut out = vec![0f32; 2 * 480];
            feed.fill(&mut out, |v| v);
            assert_eq!(out[2 * FADE..], vec![0.5; 2 * (480 - FADE)][..]);
            heard.extend(&out);
            assert!(step(&heard) <= 0.5 / FADE as f32 + 1e-6, "a click of {} with {there} left", step(&heard));
            ring.asked.store((48000. * 0.025) as usize, Relaxed);
            assert_eq!(ring.ahead(), before + 2 * PART, "the mix keeps further ahead from then on");
        }
    }

    #[test]
    fn what_was_mixed_for_a_left_run_is_dropped_without_a_click() {
        let (_desk, booth) = shared();
        let ring = &booth.shared.ring;
        // Blocks shorter than the fade, too.
        for size in [480usize, 20] {
            let mut feed = Feed::new(booth.shared.clone(), 48000., 2);
            ring.push(&vec![0.5; 2 * 2000]);
            let cut = ring.written.load(Relaxed);
            ring.push(&vec![-0.25; 2 * 1000]);
            let mut heard = vec![0f32; 2 * size];
            feed.fill(&mut heard, |v| v);
            assert!(heard.iter().all(|v| *v == 0.5));
            ring.skip.store(cut, Release);
            for _ in 0..960 / size {
                let mut out = vec![0f32; 2 * size];
                feed.fill(&mut out, |v| v);
                heard.extend(&out);
            }
            assert!(heard[2 * (size + FADE)..].iter().all(|v| *v == -0.25), "the old run went on");
            assert!(step(&heard) <= 0.75 / FADE as f32 + 1e-6, "a click of {}", step(&heard));
        }
    }
}
