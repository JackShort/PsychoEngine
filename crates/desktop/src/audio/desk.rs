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
    /// Frames the device last asked for.
    asked: AtomicUsize,
    /// Frames kept on top of that. Grows when the mix came too late.
    spare: AtomicUsize,
    pub calls: AtomicU64,
    /// Callbacks that found too little.
    pub gaps: AtomicU64,
}
impl Ring {
    /// Room for a second.
    fn new(rate: f64) -> Self {
        Self {
            frames: (0..rate as usize).map(|_| AtomicU64::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            // A device first asks for its whole buffer.
            asked: AtomicUsize::new((rate * 0.025) as usize),
            spare: AtomicUsize::new((rate * 0.005) as usize),
            calls: AtomicU64::new(0),
            gaps: AtomicU64::new(0),
        }
    }
    fn len(&self) -> usize {
        self.written.load(Acquire).wrapping_sub(self.read.load(Acquire))
    }
    /// Frames to have ready.
    pub fn ahead(&self) -> usize {
        (self.asked.load(Relaxed) + self.spare.load(Relaxed)).min(self.frames.len() - PART)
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
}
impl Feed {
    pub fn new(shared: Arc<Shared>, rate: f64, channels: usize) -> Self {
        let ring = &shared.ring;
        ring.read.store(ring.written.load(Acquire), Release);
        ring.asked.store((shared.rate * 0.025) as usize, Relaxed);
        ring.spare.store((shared.rate * 0.005) as usize, Relaxed);
        Self { step: shared.rate / rate, shared, channels, at: 1., ends: [[0.; 2]; 2], playing: false }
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
        let (from, there) = (ring.read.load(Relaxed), ring.len());
        let mut taken = 0;
        for frame in out.chunks_exact_mut(self.channels) {
            while self.at >= 1. {
                self.ends[0] = self.ends[1];
                self.ends[1] = if taken < there {
                    let bits = ring.frames[from.wrapping_add(taken) % ring.frames.len()].load(Relaxed);
                    [f32::from_bits((bits >> 32) as u32), f32::from_bits(bits as u32)]
                } else {
                    [0.; 2]
                };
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
        if need > there {
            ring.gaps.fetch_add(1, Relaxed);
            // Once 5 ms more each time, to 60 ms.
            let more = ring.spare.load(Relaxed) + (self.shared.rate * 0.005) as usize;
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
    /// Wait until the ring can serve the first callback.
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

/// The game's side.
pub struct Desk {
    pub rate: f64,
    /// The frame the mix had reached when the game last looked.
    pub frame: u64,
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
    pub fn now(&self) -> f64 {
        self.frame as f64 / self.rate
    }
    pub fn at(&self, seconds: f64) -> u64 {
        (seconds.max(0.) * self.rate).round() as u64
    }
    pub fn noise_seconds(&self) -> f64 {
        Engine::noise_frames(self.rate) as f64 / self.rate
    }
    /// Callbacks that found too little, frames mixed ahead, and batches that wait.
    pub fn health(&self) -> (u64, usize, usize) {
        let threaded = self.shared.thread.get().is_some();
        (self.shared.ring.gaps.load(Relaxed), if threaded { self.shared.ring.ahead() } else { 0 }, self.waiting.len())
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
        batch: vec![],
        waiting: VecDeque::new(),
        out,
        back,
        shared: shared.clone(),
        voices: HashSet::new(),
        stream: None,
        report: Report::default(),
    };
    (desk, Booth { engine, batches, out: news, waiting: VecDeque::new(), shared, reported: 0, failed: false })
}
impl Booth {
    /// Take what the game has sent.
    fn take(&mut self) {
        while let Some(batch) = self.batches.take() {
            for command in *batch {
                self.engine.apply(command);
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
    /// Mix on a thread of its own, until `Mixing` is dropped.
    pub fn spawn(self) -> Mixing {
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new().name("sound".into()).spawn(move || self.run()).ok();
        match &thread {
            Some(t) => drop(shared.thread.set(t.thread().clone())),
            None => shared.dead.store(true, Relaxed),
        }
        Mixing { shared, thread }
    }
    fn run(mut self) {
        struct Ending(Arc<Shared>);
        impl Drop for Ending {
            fn drop(&mut self) {
                self.0.dead.store(true, Relaxed);
            }
        }
        let shared = self.shared.clone();
        let _ending = Ending(shared.clone());
        raise_mixing();
        let mut part = [0f32; PART * 2];
        // When the time began to run without a device, and the frame then.
        let mut clock = None;
        while !shared.closing.load(Acquire) {
            let pace = shared.pace.load(Acquire);
            let (mut due, wait) = if pace == Pace::Clock as u8 {
                let (since, from) = *clock.get_or_insert((Instant::now(), self.engine.frame));
                let frame = from + (since.elapsed().as_secs_f64() * shared.rate) as u64;
                (frame.saturating_sub(self.engine.frame) as usize / PART, 5)
            } else {
                clock = None;
                let missing = if pace == Pace::Device as u8 { shared.ring.ahead().saturating_sub(shared.ring.len()) } else { 0 };
                (missing.div_ceil(PART), 50)
            };
            // The computer slept. Nothing is owed for that.
            if due > (shared.rate as usize) / PART {
                clock = None;
                due = 0;
            }
            if due == 0 {
                self.take();
                self.tell();
                std::thread::park_timeout(Duration::from_millis(wait));
            }
            for _ in 0..due {
                self.render(&mut part, 2);
                if pace == Pace::Device as u8 {
                    shared.ring.push(&part);
                }
            }
        }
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
