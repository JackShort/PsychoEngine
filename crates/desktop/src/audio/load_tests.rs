//! A busy scene for the mixer, without a device or a window.
use super::{
    desk::{self, Booth, Command, Desk, Feed, Knob, Mixing, Pace, Turn},
    engine::{Clip, Engine, Generator, Source, Voice},
    dsp::Param,
    mixer::{Library, Mixer},
    streamed::tests::{cook, song},
};
use crate::bundle::Bundle;
use serde_json::{Value, json};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// Counts what the current thread takes from the heap and gives back.
struct Counting;
thread_local!(static HEAP: Cell<[u64; 2]> = const { Cell::new([0; 2]) });
fn count(slot: usize) {
    let _ = HEAP.try_with(|h| {
        let mut n = h.get();
        n[slot] += 1;
        h.set(n);
    });
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(0);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(0);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(0);
        unsafe { System.realloc(at, layout, size) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count(1);
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;
/// How often `f` allocates and frees.
pub fn heap<T>(f: impl FnOnce() -> T) -> (T, [u64; 2]) {
    let before = HEAP.with(Cell::get);
    let out = f();
    let after = HEAP.with(Cell::get);
    (out, [after[0] - before[0], after[1] - before[1]])
}

/// Streamed music, beds, synthesized cues, held engines and shots in 3D
/// between three rooms, and voices that follow the game.
pub struct Busy {
    pub mixer: Mixer,
    pub booth: Option<Booth>,
    pub tick: u32,
    /// Metres that five of six sounds are further away.
    away: f64,
    dir: PathBuf,
}
impl Busy {
    pub fn new(name: &str) -> Self {
        let mut busy = Self::idle(name);
        let (mixer, start) = (&mut busy.mixer, Instant::now());
        while { let now = mixer.inspect("null"); now["graphs"]["ready"] != true || now["streams"].as_array().unwrap().len() < 2 } {
            assert!(mixer.errors.is_empty(), "{:?}", mixer.errors);
            assert!(start.elapsed() < Duration::from_secs(60), "audio loader timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        mixer.scene("playing", 1);
        busy
    }
    /// Before anything is loaded.
    fn idle(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pe-audio-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("audio")).unwrap();
        let mut manifest = json!({"schema":1,"build":"busy","files":{}});
        for (id, rate, frames, channels) in [("song", 44100, 44100 * 12, 2), ("steps", 48000, 48000, 1)] {
            let bytes = cook(rate, &song(rate, frames, channels)).0;
            let file = format!("audio/{id}.wav");
            std::fs::write(dir.join(&file), &bytes).unwrap();
            manifest["files"][file] = json!({"bytes":bytes.len(),"sha256":crate::bundle::hex(&bytes)});
        }
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
        let library = Library::new(&Bundle::open(&dir).unwrap());
        let room = |id: &str, x: i32, room: f64| json!({"id":id,"center":[x,1.5,0],"halfExtents":[6,3,8],"fade":1,"send":0.4,"room":room,"damping":0.4});
        let config = json!({
            "music": {"file":"song","gain":0.8},
            "ambient": [{"preset":"wind","gain":0.4}, {"preset":"rain","gain":0.4}],
            "voiceLimits": {"tracked":16,"active":96},
            "cues": {"steps":{"file":"steps"}},
            "parameters": {"rpm":{"min":0,"max":1,"default":0.2,"smoothMs":10}},
            "graphs": {
                "motor": {"continuous":true,"bus":"effects","gain":0.1,"fade":0.02,"nodes":[
                    {"id":"tone","type":"oscillator","wave":"sawtooth","hz":{"parameter":"rpm","scale":320,"bias":110}},
                    {"id":"filtered","type":"filter","input":"tone","hz":{"parameter":"rpm","scale":950,"bias":190}}]},
                "shot": {"duration":0.6,"gain":0.2,"nodes":[
                    {"id":"n","type":"noise","seed":3},
                    {"id":"f","type":"filter","input":"n","hz":1800}]},
                "bell": {"duration":0.8,"gain":0.2,"nodes":[{"id":"n","type":"oscillator","hz":660}]}
            },
            "graphMix": {"voices":64,"spatial":{"panning":"binaural"},"zones":[room("hall", 0, 0.5), room("vault", 12, 0.9), room("yard", -12, 0.3)]}
        });
        let (desk, booth) = desk::open(Engine::new(48000., 0.19));
        let mut mixer = Mixer::new(config, Value::Null, desk, library, &Value::Null);
        mixer.preload();
        Self { mixer, booth: Some(booth), tick: 1, away: 0., dir }
    }
    /// One tick of the game.
    pub fn step(&mut self) {
        let (state, events) = self.next();
        self.mixer.update(self.tick, &state);
        self.mixer.events(&events, self.tick, &Value::Null);
    }
    fn next(&mut self) -> (Value, Vec<Value>) {
        self.tick += 1;
        let (t, turn) = (self.tick, f64::from(self.tick) * 0.02);
        let away = |i: u32| if i % 6 == 0 { 0. } else { self.away };
        let place = |i: u32| json!([f64::from(i * 7 % 30) - 15. + away(i), 1.5, f64::from(i * 5 % 12) - 6.]);
        let mut events = vec![];
        let mut say = |detail: Value| events.push(json!({"kind":"audio","tick":t,"id":format!("{t}/{}", events.len()),"detail":detail}));
        if t <= 25 {
            say(json!({"cue":"motor","instance":format!("m{t}"),"at":place(t),"velocity":[1,0,0]}));
        }
        say(json!({"parameter":"rpm","value":0.5 + 0.4 * turn.sin()}));
        say(json!({"move":format!("m{}", t % 24 + 2),"at":place(t % 24 + 2),"velocity":[0,0,1]}));
        if t % 3 == 0 {
            say(json!({"cue":"shot","at":place(t)}));
        }
        if t % 4 == 0 {
            let cue = ["impact", "rim", "step", "whoosh", "pickup"][(t / 4 % 5) as usize];
            say(json!({"cue":cue,"at":place(t + 3)}));
        }
        if t % 30 == 0 {
            say(json!({"cue":"bell"}));
        }
        let cursors: serde_json::Map<String, Value> = (0..12u32)
            .map(|i| {
                let id = format!("walk{i}");
                let row = json!({"playing":true,"instance":id,"cue":"steps","sourceRate":48000,"frames":48000,"rate":1,"loop":true,
                    "generation":t / 120,"sourceSample":(t * 800 + i * 3000) % 48000,"tick":t,"at":place(i)});
                (id, row)
            })
            .collect();
        let state = json!({"camera":{"eye":[8. * turn.sin(),1.7,3. * turn.cos()],"target":[0,1.5,0],"roll":0},"tension":0.3,"soundCursors":cursors});
        (state, events)
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn spread(mut of: Vec<f64>) -> String {
    of.sort_by(f64::total_cmp);
    let at = |q: f64| of[((of.len() - 1) as f64 * q) as usize];
    format!("median {:.3}, 99 % {:.3}, worst {:.3} ms", at(0.5), at(0.99), at(1.))
}

/// `cargo test --release -p desktop -- --ignored --nocapture what_a_busy_scene_costs`
#[test]
#[ignore = "figures, not a check"]
fn what_a_busy_scene_costs() {
    for away in [0., 3000.] {
        println!("five of six sounds {away} m further away");
        cost(away)
    }
}
fn cost(away: f64) {
    use sha2::{Digest, Sha256};
    let mut busy = Busy::new("costs");
    busy.away = away;
    let (mut held, mut hash) = (vec![], Sha256::new());
    for size in [144usize, 240, 480] {
        let (mut took, mut touched, mut most, mut calls) = (vec![], 0u64, [0; 2], 0u64);
        let mut due = 0;
        for _ in 0..600 {
            let start = Instant::now();
            busy.step();
            held.push(start.elapsed().as_secs_f64() * 1000.);
            due += 800;
            while due >= size {
                due -= size;
                let mut out = vec![0f32; size * 2];
                let start = Instant::now();
                let ((), n) = heap(|| busy.booth.as_mut().unwrap().render(&mut out, 2));
                took.push(start.elapsed().as_secs_f64() * 1000.);
                calls += 1;
                touched += u64::from(n != [0; 2]);
                most = [most[0].max(n[0]), most[1].max(n[1])];
                hash.update(bytemuck::cast_slice(&out));
            }
        }
        println!("period of {} ms: {}; {touched} of {calls} touched the heap, up to {} allocations and {} frees", size / 48, spread(took), most[0], most[1]);
    }
    let mut parts = vec![];
    for i in 0..6000 {
        if i * 128 / 800 != (i + 1) * 128 / 800 {
            busy.step();
        }
        let start = Instant::now();
        busy.booth.as_mut().unwrap().render(&mut [0f32; 256], 2);
        parts.push(start.elapsed().as_secs_f64() * 1000.);
    }
    // The rooms work in blocks of four parts.
    let of = |k: usize| {
        let mut each: Vec<f64> = parts.iter().skip(k).step_by(4).copied().collect();
        each.sort_by(f64::total_cmp);
        each[each.len() / 2]
    };
    println!("the four parts of a block, medians: {:.3}, {:.3}, {:.3}, {:.3} ms", of(0), of(1), of(2), of(3));
    println!("a part of 128 frames, which play for 2.67 ms: {}", spread(parts));
    let report = busy.mixer.inspect("null");
    println!("held by the game, per tick: {}", spread(held));
    println!("voices {}, stream {}, dropped {}, errors {}", report["active"].as_array().unwrap().len(),
        report["graphs"]["continuous"]["state"]["active"].as_array().map_or(0, Vec::len), report["dropped"], report["errors"]);
    let start = Instant::now();
    let _ = busy.mixer.inspect("null");
    let inspect = start.elapsed();
    let start = Instant::now();
    busy.mixer.scene("paused", busy.tick);
    println!("inspect {inspect:?}, pause {:?}", start.elapsed());
    let start = Instant::now();
    busy.mixer.scene("playing", busy.tick);
    println!("resume {:?}, samples {:02x?}", start.elapsed(), hash.finalize());
}

/// The same scene as a film mixes it.
#[test]
#[ignore = "figures, not a check"]
fn what_a_film_hears_of_a_busy_scene() {
    use sha2::{Digest, Sha256};
    let (mut busy, mut hash) = (Busy::idle("film"), Sha256::new());
    busy.mixer.wait_ready().unwrap();
    busy.mixer.offline_start(1, 512);
    let mut out = vec![0f32; 1600];
    for i in 0..900u64 {
        let (state, events) = busy.next();
        let cursors = state["soundCursors"].as_object();
        busy.mixer.offline_tick(busy.tick, 512 + i * 800, &state["camera"], 0.3, cursors, &events, &Value::Null, i == 0);
        busy.booth.as_mut().unwrap().render(&mut out, 2);
        hash.update(bytemuck::cast_slice(&out));
    }
    let summary = busy.mixer.offline_summary();
    println!("film samples {:02x?}, cues {}, late {}", hash.finalize(), summary["cues"], summary["late"]);
}

/// Opens the default device for a second, and plays silence.
#[test]
#[ignore = "figures, not a check"]
fn what_the_device_asks_for() {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let device = cpal::default_host().default_output_device().expect("an output device");
    let supported = device.default_output_config().unwrap();
    println!("{:?}, buffers {:?}", supported.config(), supported.buffer_size());
    let (channels, (tx, rx)) = (supported.channels() as usize, std::sync::mpsc::channel());
    let mut last = Instant::now();
    let stream = device
        .build_output_stream(
            &supported.config(),
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                out.fill(0.);
                #[cfg(windows)]
                let priority = unsafe {
                    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
                    GetThreadPriority(GetCurrentThread())
                };
                #[cfg(not(windows))]
                let priority = 0;
                let _ = tx.send((out.len() / channels, last.elapsed(), priority));
                last = Instant::now();
            },
            |e| panic!("{e}"),
            None,
        )
        .unwrap();
    stream.play().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    drop(stream);
    let calls: Vec<_> = rx.iter().collect();
    println!("{} calls, first {:?}", calls.len(), &calls[..calls.len().min(4)]);
    println!("then {}", spread(calls.iter().skip(2).map(|c| c.1.as_secs_f64() * 1000.).collect()));

    let (mut output, mut desk) = super::Output::open(super::Mode::Device, 0.2);
    std::thread::sleep(Duration::from_secs(1));
    output.pump();
    desk.ask();
    println!("{}, {:.2} s, {} callbacks, {:?} gaps, frames ahead and batches waiting", output.state, desk.now(), desk.report.callbacks, desk.health());
    output.lose_device();
    let start = Instant::now();
    while output.state != "running" || start.elapsed() < Duration::from_millis(50) {
        output.pump();
        assert!(start.elapsed() < Duration::from_secs(5), "{}", output.state);
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("another device after {:?}", start.elapsed());
    std::thread::sleep(Duration::from_millis(500));
    desk.ask();
    println!("{:.2} s, {} callbacks, {:?}", desk.now(), desk.report.callbacks, desk.health());
    println!("scheduled as sound: {}", std::thread::spawn(desk::raise_mixing).join().unwrap());

    let bank = render::SoundBank::new(r#"{"graphs":{"a":{"duration":0.1,"nodes":[{"id":"n","type":"noise","seed":1}]}},"graphMix":{"zones":[{"id":"z","center":[0,0,0],"halfExtents":[1,1,1],"fade":1,"send":1}]}}"#).unwrap();
    let start = Instant::now();
    let _room = Engine::zone(48000., &bank.impulse());
    println!("the room of the graphs: {:?}", start.elapsed());
}

/// What the output library does with a device: a callback every `size` frames
/// of `rate`. Returns the loudest sample of each period, and its longest time.
/// Its own delays are no fault of the mix, so it says how late it came at worst.
fn device(mix: &Mixing, rate: f64, size: usize, periods: usize) -> (Vec<f32>, Duration, [u64; 2]) {
    let (loud, longest, touched, _) = timed_device(mix, rate, size, periods);
    (loud, longest, touched)
}
fn timed_device(mix: &Mixing, rate: f64, size: usize, periods: usize) -> (Vec<f32>, Duration, [u64; 2], Duration) {
    let mut feed = Feed::new(mix.shared.clone(), rate, 2);
    mix.shared.pace(Pace::Device);
    mix.shared.settle();
    std::thread::spawn(move || {
        let (mut out, mut loud) = (vec![0f32; size * 2], Vec::with_capacity(periods));
        let (mut longest, mut touched, mut late) = (Duration::ZERO, [0; 2], Duration::ZERO);
        let start = Instant::now();
        for i in 0..periods {
            let due = Duration::from_secs_f64((i * size) as f64 / rate);
            while let Some(left) = due.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) {
                if left > Duration::from_millis(2) { std::thread::sleep(Duration::from_millis(1)) } else { std::hint::spin_loop() }
            }
            late = late.max(start.elapsed().saturating_sub(due));
            let before = Instant::now();
            let ((), n) = heap(|| feed.fill(&mut out, |v| v));
            longest = longest.max(before.elapsed());
            touched = [touched[0] + n[0], touched[1] + n[1]];
            loud.push(out.iter().fold(0f32, |m, v| m.max(v.abs())));
        }
        (loud, longest, touched, late)
    })
    .join()
    .unwrap()
}
/// A desk whose mix plays a held tone of 0.5 on every frame.
fn tone() -> (Desk, Booth) {
    let mut engine = Engine::new(48000., 0.);
    engine.bypass_limiter = true;
    let (mut desk, booth) = desk::open(engine);
    desk.set(Knob::Master, 1., 0);
    desk.start(steady(1, 0));
    desk.send();
    (desk, booth)
}
fn steady(id: u64, start: u64) -> Voice {
    let clip = Arc::new(Clip { channels: 1, rate: 48000., frames: 480, data: vec![0.5; 480] });
    let source = Source::new(Generator::Clip { clip, position: 0., pitch: 1., looping: true }, start);
    Voice { id, bus: 2, gain: Param::new(1.), placement: None, sources: vec![source] }
}

#[test]
fn the_callback_uses_no_heap_and_goes_on_while_the_game_hangs() {
    let (mut mixer, booth) = small("hang", json!({"ambient":{"preset":"wind"}}));
    mixer.scene("playing", 1);
    let mix = booth.spawn();
    let shared = mix.shared.clone();
    let sound = std::thread::spawn(move || device(&mix, 48000., 480, 100));
    // The game stops for 50 ms at a time in the middle of a change.
    let until = Instant::now() + Duration::from_millis(900);
    while Instant::now() < until {
        mixer.play("impact", &Value::Null);
        mixer.hold(Duration::from_millis(50));
    }
    let (loud, longest, touched) = sound.join().unwrap();
    assert_eq!(touched, [0; 2], "the callback used the heap");
    let gaps = shared.ring.gaps.load(std::sync::atomic::Ordering::Relaxed);
    // Each hang is five periods long. A few gaps can come from a busy test computer.
    assert!(gaps <= 5, "{gaps} of 100 callbacks found too little, the longest took {longest:?}");
    assert!(loud.iter().skip(20).filter(|v| **v > 0.).count() >= 75, "{loud:?}");
}

#[test]
fn nothing_is_lost_when_the_game_sends_more_than_fits() {
    let mut engine = Engine::new(48000., 0.);
    engine.bypass_limiter = true;
    let (mut desk, mut booth) = desk::open(engine);
    desk.set(Knob::Master, 1., 0);
    for id in 1..=300 {
        desk.start(steady(id, 0));
        desk.turn(Knob::Gain(id), 0, Turn::Set(id as f32));
        desk.send();
    }
    assert!(desk.health().waiting > 200, "{:?}", desk.health());
    for _ in 0..8 {
        booth.render(&mut [0.; 256], 2);
        desk.look();
        desk.send();
    }
    assert_eq!(desk.health().waiting, 0);
    let order: Vec<_> = booth.engine.voices.iter().map(|v| (v.id, v.gain.value)).collect();
    assert_eq!(order, (1..=300).map(|id| (id, id as f32)).collect::<Vec<_>>());
    // The game hears of each voice that ends, also when it looks late.
    for id in 1..=300 {
        desk.release(id, 0);
    }
    desk.send();
    for _ in 0..50 {
        booth.render(&mut [0.; 256], 2);
    }
    desk.look();
    assert!((1..=300).all(|id| !desk.sounds(id)));
}

#[test]
fn a_sound_that_comes_late_is_whole_and_a_loop_is_where_it_should_be() {
    let mut engine = Engine::new(48000., 0.);
    engine.render(&mut [0.; 2 * 1280], 2);
    let ramp = Arc::new(Clip { channels: 1, rate: 48000., frames: 48000, data: (0..48000).map(|i| i as f32).collect() });
    for (id, follows) in [(1, false), (2, true)] {
        let mut voice = steady(id, 0);
        let generator = Generator::Clip { clip: ramp.clone(), position: 100., pitch: 1., looping: follows };
        voice.sources = vec![Source::new(generator, 80)];
        voice.sources[0].stop = Some(5000);
        voice.sources[0].follows = follows;
        engine.apply(Command::Voice(voice));
    }
    let state = |i: usize| match &engine.voices[i].sources[0] {
        Source { generator: Generator::Clip { position, .. }, start, stop, .. } => (*position, *start, *stop),
        _ => unreachable!(),
    };
    assert_eq!(state(0), (100., 1280, Some(6200)));
    assert_eq!(state(1), (1300., 80, Some(5000)));
    assert_eq!(engine.report().late, 2);
}

#[test]
fn another_device_takes_the_mix_at_its_own_pace_and_the_music_goes_on() {
    let (mut desk, booth) = tone();
    let mix = booth.spawn();
    let began = Instant::now();
    mix.shared.pace(Pace::Clock);
    for (rate, size) in [(44100., 441), (96000., 700), (48000., 144), (192000., 1920)] {
        desk.look();
        let before = desk.frame;
        let (loud, _, touched) = device(&mix, rate, size, 30);
        assert_eq!(touched, [0; 2]);
        // No gap between the frames of two rates: a held tone stays where it is.
        assert!(loud.iter().skip(2).filter(|v| (**v - 0.5).abs() < 1e-6).count() >= 26, "{rate}: {loud:?}");
        desk.look();
        let (mixed, asked) = ((desk.frame - before) as f64, (size * 30) as f64 * 48000. / rate);
        assert!(mixed >= asked - 256. && mixed <= asked + 9600., "{rate}: {mixed} for {asked}");
        // The device is gone for a while.
        mix.shared.pace(Pace::Clock);
        std::thread::sleep(Duration::from_millis(60));
        desk.look();
        assert!(desk.frame as f64 > before as f64 + mixed + 1200., "{rate}: the music stood still");
    }
    assert!(desk.now() < began.elapsed().as_secs_f64() + 0.5);
    // Held, the time stands still, and what the game sends still arrives.
    mix.shared.pace(Pace::Held);
    std::thread::sleep(Duration::from_millis(80));
    desk.look();
    let frame = desk.frame;
    desk.set(Knob::Bus(2), 0.25, 0);
    desk.send();
    std::thread::sleep(Duration::from_millis(120));
    desk.ask();
    assert_eq!((desk.frame, desk.health().waiting), (frame, 0));
    mix.shared.pace(Pace::Clock);
    std::thread::sleep(Duration::from_millis(120));
    desk.ask();
    assert_eq!(desk.report.buses[2], 0.25);
    assert!(desk.report.voices.iter().any(|v| v.id == 1));
}

#[test]
fn a_mono_device_hears_both_sides_and_spare_channels_stay_silent() {
    let (_desk, mut booth) = tone();
    for (channels, heard) in [(1, vec![0.5]), (2, vec![0.5; 2]), (4, vec![0.5, 0.5, 0., 0.])] {
        let mut feed = Feed::new(booth.shared.clone(), 48000., channels);
        booth.shared.pace(Pace::Device);
        rest(&mut booth);
        let mut out = vec![9f32; 100 * channels];
        feed.fill(&mut out, |v| v);
        assert_eq!(&out[99 * channels..], &heard[..], "{channels} channels");
        booth.shared.pace(Pace::Held);
    }
}
/// Mix on this thread what is due, until nothing is.
fn rest(booth: &mut Booth) {
    while booth.round().is_none() {}
}

#[test]
fn leaving_a_run_drops_what_was_mixed_for_it() {
    let (mut mixer, mut booth) = small("cut", json!({"ambient":{"preset":"wind"}}));
    let mut feed = Feed::new(booth.shared.clone(), 48000., 2);
    booth.shared.pace(Pace::Device);
    let mut left = |leave: &dyn Fn(&mut Mixer), name: &str| {
        mixer.scene("menu", 0);
        mixer.scene("playing", 200);
        for _ in 0..20 {
            rest(&mut booth);
            feed.fill(&mut [0f32; 960], |v| v);
        }
        rest(&mut booth);
        let before = booth.shared.ring.dropped();
        leave(&mut mixer);
        rest(&mut booth);
        assert!(booth.shared.ring.dropped() > before, "{name} left the old run in the ring");
    };
    left(&|m| m.scene("paused", 200), "a pause");
    left(&|m| m.scene("menu", 0), "the menu");
    left(&|m| m.scene("playing", 0), "a new run");
    left(&|m| m.jump(&[], 100, &Value::Null), "a jump");
    left(&|m| m.suspend(), "a hidden window");
}
#[test]
fn a_mix_that_nothing_takes_rests_after_a_cut() {
    for (pace, name) in [(Pace::Clock, "by the clock"), (Pace::Held, "held")] {
        let (mut desk, mut booth) = tone();
        booth.shared.pace(Pace::Device);
        rest(&mut booth);
        booth.shared.pace(pace);
        desk.cut();
        desk.send();
        // A thread that is never told to wait takes a whole core.
        assert!((0..1000).any(|_| booth.round().is_some()), "{name}: the mix never rests");
        assert!(booth.shared.ring.dropped() > 0, "{name}: the old run is still in the ring");
    }
}
/// A mixer without files.
fn small(name: &str, config: Value) -> (Mixer, Booth) {
    let dir = std::env::temp_dir().join(format!("pe-audio-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.json"), r#"{"schema":1,"build":"small","files":{}}"#).unwrap();
    let library = Library::new(&Bundle::open(&dir).unwrap());
    let _ = std::fs::remove_dir_all(dir);
    let (desk, booth) = desk::open(Engine::new(48000., 0.));
    (Mixer::new(config, Value::Null, desk, library, &Value::Null), booth)
}

/// `cargo test --release -p desktop -- --ignored --nocapture how_long_a_sound_takes`
#[test]
#[ignore = "figures, not a check"]
fn how_long_a_sound_takes_to_the_device() {
    for size in [144usize, 240, 480] {
        for by_event in [false, true] {
            let (mut mixer, booth) = small("delay", json!({}));
            mixer.scene("playing", 1);
            let mix = booth.spawn();
            let mut feed = Feed::new(mix.shared.clone(), 48000., 2);
            mix.shared.pace(Pace::Device);
            mix.shared.settle();
            let took = delays(&mut mixer, size, by_event, move |out| feed.fill(out, |v| v));
            println!("period of {} ms, {}: {}", size / 48, if by_event { "event of a tick" } else { "direct" }, spread(took));
            drop(mix);
        }
    }
}
/// From the call that starts a sound to the frame with it that the device takes.
fn delays(mixer: &mut Mixer, size: usize, by_event: bool, mut fill: impl FnMut(&mut [f32]) + Send) -> Vec<f64> {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let (done, (tx, rx)) = (AtomicBool::new(false), std::sync::mpsc::channel());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (mut out, start) = (vec![0f32; size * 2], Instant::now());
            for i in 0u32.. {
                if done.load(Relaxed) {
                    return;
                }
                let due = Duration::from_secs_f64(size as f64 / 48000.) * i;
                while start.elapsed() < due { std::hint::spin_loop() }
                let at = Instant::now();
                fill(&mut out);
                let _ = tx.send((at, out.chunks_exact(2).position(|f| f[0].abs() > 1e-5)));
            }
        });
        let mut took = vec![];
        for i in 0..40u32 {
            // Until the last one is over, and at another place in the period.
            std::thread::sleep(Duration::from_micros(300_000 + u64::from(i) * 770 % 10_000));
            while rx.try_recv().is_ok() {}
            let start = Instant::now();
            match by_event {
                true => mixer.events(&[json!({"kind":"audio","tick":100 + i,"detail":{"cue":"click"}})], 100 + i, &Value::Null),
                false => mixer.play("click", &Value::Null),
            }
            // A callback from before the call has nothing of it.
            took.extend(rx.iter().find_map(|(at, first)| {
                Some((at.max(start) - start).as_secs_f64() * 1000. + first.filter(|_| at + Duration::from_millis(1) > start)? as f64 / 48.)
            }));
        }
        done.store(true, Relaxed);
        took
    })
}

/// `cargo test --release -p desktop -- --ignored --nocapture how_late_a_batch_comes`
///
/// The player's own pacing and steps, without a window. A drawn frame takes
/// `draw` times its interval.
#[test]
#[ignore = "figures, not a check"]
fn how_late_a_batch_comes() {
    for early in [false, true] {
        println!("batches handed over {} the draw", if early { "before" } else { "after" });
        for fps in [30., 60., 144.] {
            for (name, draw, hang) in [("light", [0.1, 0.2], 0), ("loaded", [0.4, 1.1], 0), ("hangs 50 ms", [0.1, 0.2], 50)] {
                let run = play_paced(480, fps, draw, hang, early);
                println!("{fps:>4} fps, {name:<11}: late {}; tick to device {}; ticks apart, off by {}", spread(run.late), spread(run.delay), spread(run.off));
            }
        }
    }
}
#[derive(Default)]
struct Paced {
    /// When a batch's oldest tick reached the mix, against the earliest one.
    late: Vec<f64>,
    /// From the step to the first frame of its sound.
    delay: Vec<f64>,
    /// How far the time between two sounds is from that between their ticks.
    off: Vec<f64>,
}
fn play_paced(size: usize, fps: f64, draw: [f64; 2], hang: u64, early: bool) -> Paced {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    const EVERY: u32 = 9;
    let (mut mixer, booth) = small("paced", json!({}));
    mixer.scene("playing", 1);
    let mix = booth.spawn();
    let mut feed = Feed::new(mix.shared.clone(), 48000., 2);
    mix.shared.pace(Pace::Device);
    mix.shared.settle();
    let done = AtomicBool::new(false);
    let origin = Instant::now();
    std::thread::scope(|scope| {
        let device = scope.spawn(|| {
            let (mut out, mut heard, mut silent) = (vec![0f32; size * 2], vec![], usize::MAX);
            for i in 0u32.. {
                if done.load(Relaxed) {
                    break;
                }
                let due = Duration::from_secs_f64(size as f64 / 48000.) * i;
                while let Some(left) = due.checked_sub(origin.elapsed()).filter(|d| !d.is_zero()) {
                    if left > Duration::from_millis(2) { std::thread::sleep(Duration::from_millis(1)) } else { std::hint::spin_loop() }
                }
                feed.fill(&mut out, |v| v);
                for (k, frame) in out.chunks_exact(2).enumerate() {
                    if frame[0].abs() <= 1e-5 {
                        silent = silent.saturating_add(1);
                        continue;
                    }
                    if silent > 1000 {
                        heard.push((i as usize * size + k) as f64 / 48.);
                    }
                    silent = 0;
                }
            }
            heard
        });
        let mut cadence = crate::pacing::Cadence::new(false, Some(fps));
        cadence.display_rate(144.);
        let (mut previous, mut carry, mut tick, mut seed) = (0., 0f64, 1u32, 7u32);
        let (mut arrivals, mut stepped, mut frames) = (vec![], vec![], 0);
        let now = || origin.elapsed().as_secs_f64() * 1000.;
        while now() < 6000. {
            let left = cadence.wake(true) - now();
            if left > 0. {
                std::thread::sleep(Duration::from_secs_f64(left / 1000.));
            }
            let time = now();
            if !cadence.due(time, true, false) {
                continue;
            }
            let elapsed = if previous == 0. { 0. } else { (time - previous) * 0.001 };
            previous = time;
            carry += elapsed.min(0.2) * 60.;
            let steps = carry.floor();
            carry -= steps;
            let events: Vec<_> = (tick + 1..=tick + steps as u32)
                .filter(|t| t % EVERY == 0)
                .map(|t| {
                    stepped.push((t, now()));
                    json!({"kind":"audio","tick":t,"detail":{"cue":"click"}})
                })
                .collect();
            tick += steps as u32;
            let mut hear = |mixer: &mut Mixer| {
                if steps > 0. {
                    arrivals.push(mixer.clock() * 1000. - f64::from(tick - steps as u32 + 1) * 1000. / 60.);
                    mixer.state(tick, &Value::Null, &events, false, &Value::Null);
                }
            };
            if early {
                hear(&mut mixer);
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let share = draw[0] + (draw[1] - draw[0]) * f64::from(seed >> 8) / f64::from(1 << 24);
            std::thread::sleep(Duration::from_secs_f64(share / fps));
            frames += 1;
            if hang > 0 && frames % (fps as u32) == 0 {
                std::thread::sleep(Duration::from_millis(hang));
            }
            if !early {
                hear(&mut mixer);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
        done.store(true, Relaxed);
        let heard = device.join().unwrap();
        assert_eq!(heard.len(), stepped.len(), "each tick's sound is heard once");
        let first = arrivals.iter().copied().fold(f64::MAX, f64::min);
        Paced {
            late: arrivals.iter().map(|v| v - first).collect(),
            delay: heard.iter().zip(&stepped).map(|(at, (_, step))| at - step).collect(),
            off: heard.windows(2).zip(stepped.windows(2)).map(|(at, step)| (at[1] - at[0] - f64::from(step[1].0 - step[0].0) * 1000. / 60.).abs()).collect(),
        }
    })
}

/// `cargo test --release -p desktop -- --ignored --nocapture how_a_device_hears_a_busy_scene`
#[test]
#[ignore = "figures, not a check"]
fn how_a_device_hears_a_busy_scene() {
    for (size, stall) in [(144, 0), (240, 0), (480, 0), (144, 50), (240, 50), (480, 50)] {
        let mut busy = Busy::new("device");
        let mix = busy.booth.take().unwrap().spawn();
        let shared = mix.shared.clone();
        let periods = 48000 * 4 / size;
        let sound = std::thread::spawn(move || timed_device(&mix, 48000., size, periods));
        let (mut held, start) = (vec![], Instant::now());
        while !sound.is_finished() {
            let before = Instant::now();
            busy.step();
            held.push(before.elapsed().as_secs_f64() * 1000.);
            if stall > 0 && busy.tick % 10 == 0 {
                busy.mixer.hold(Duration::from_millis(stall));
            }
            let due = Duration::from_secs_f64(f64::from(busy.tick) / 60.);
            std::thread::sleep(due.saturating_sub(start.elapsed()));
        }
        let (_, longest, touched, late) = sound.join().unwrap();
        let gaps = shared.ring.gaps.load(std::sync::atomic::Ordering::Relaxed);
        println!("period of {} ms, game hangs {stall} ms: {gaps} gaps in {periods}, device {late:?} late at worst, longest callback {longest:?}, heap {touched:?}, {:.1} ms ahead, longest part {:.2} ms, game {}",
            size / 48, shared.ring.ahead() as f64 / 48., busy.mixer.inspect("null")["longestMixMs"], spread(held));
    }
}

fn er_fnv1a_f32(pcm: &[f32]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &s in pcm {
        for b in s.to_bits().to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

fn er_pcm16_wav(frames: usize) -> Vec<u8> {
    let samples = frames * 2;
    let data_bytes = (samples * 2) as u32;
    let mut w = b"RIFF".to_vec();
    w.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&48000u32.to_le_bytes());
    w.extend_from_slice(&(48000u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..samples {
        let v = (((i * 419 + 17) % 1024) as i32 * 8 - 4096) as i16;
        w.extend_from_slice(&v.to_le_bytes());
    }
    w
}

/// ER-193 regression test:
/// 1. Explicitly exercises 32-bit address-space saturation logic even on 64-bit hosts
///    (`0`, `4 GiB`, `4 GiB + 1`, `1 TiB`, `u64::MAX`, and combined saturating addition).
/// 2. Opens two graph sources (streamed ADPCM score + finite PCM stinger) with 1 TiB,
///    4 GiB, 4 GiB + 1, and `u64::MAX` caps, verifying 64-bit transport limits survive
///    untouched and complete 48 kHz mixes at 128 and 512 samples/packet match bit-for-bit.
/// 3. Verifies explicit zero caps and tight combined caps reject properly.
#[test]
fn er193_32bit_budget_saturation_and_two_graph_sources_128_512_packets() {
    use render::playback::SoundPlayer;

    // Explicit 32-bit saturation verification (runs identically on 64-bit hosts and wasm32).
    let sat32 = |bytes: u64| u32::try_from(bytes).unwrap_or(u32::MAX);
    let one_tib: u64 = 1_099_511_627_776;
    let four_gib: u64 = 1_u64 << 32;
    assert_eq!(sat32(0), 0);
    assert_eq!(sat32(1), 1);
    assert_eq!(sat32(u64::from(u32::MAX)), u32::MAX);
    assert_eq!(sat32(four_gib), u32::MAX, "4 GiB must saturate rather than wrap to 0");
    assert_eq!(sat32(four_gib + 1), u32::MAX);
    assert_eq!(sat32(one_tib), u32::MAX, "1 TiB must saturate rather than wrap to 0");
    assert_eq!(sat32(u64::MAX), u32::MAX);
    assert_eq!(sat32(10).saturating_add(sat32(one_tib)), u32::MAX);
    assert_eq!(sat32(one_tib).saturating_add(sat32(one_tib)), u32::MAX);

    let wav = er_pcm16_wav(26400);
    let (stream_wav, _) = cook(48000, &song(48000, 48000, 2));
    let er193_base = json!({
        "reverb": 0,
        "graphs": {
            "score": {"continuous": true, "bus": "music", "gain": 0.6, "fade": 0.01, "nodes": [{"id": "r", "type": "sample", "file": "theme", "loop": true}]},
            "stinger": {"duration": 0.55, "bus": "effects", "gain": 0.8, "fade": 0, "nodes": [{"id": "s", "type": "sample", "file": "probe"}]}
        }
    });

    for cap in [four_gib, four_gib + 1, one_tib] {
        let mut hashes = Vec::new();
        for pkt in [128u32, 512u32] {
            let opt = json!({
                "base": er193_base,
                "prefs": {"sound": true, "volume": 1.0},
                "rate": 48000,
                "budgets": {"assets": {
                    "maxAudioStreamBytes": cap, "maxFileBytes": cap,
                    "maxAudioDecodedBytes": cap, "maxAudioFileBytes": cap
                }},
                "limits": {
                    "files": 32, "fileBytes": cap, "decodedBytes": cap,
                    "streamBytes": cap, "streamFileBytes": cap
                }
            });
            let mut p = SoundPlayer::new(&opt.to_string()).unwrap();
            let reqs: Value = serde_json::from_str(&p.requests()).unwrap();
            let arr = reqs.as_array().unwrap();
            assert_eq!(arr.len(), 2);
            for row in arr {
                assert_eq!(row["limit"].as_u64(), Some(cap));
            }
            p.bind("theme", &stream_wav).unwrap();
            p.bind("probe", &wav).unwrap();
            p.begin().unwrap();
            p.control(r#"{"op":"scene","phase":"playing","tick":0}"#).unwrap();
            p.control(r#"{"op":"state","tick":1,"state":{},"events":[{"kind":"audio","tick":1,"detail":{"cue":"score","instance":"bgm"}},{"kind":"audio","tick":1,"detail":{"cue":"stinger"}}]}"#).unwrap();
            let mut out = Vec::new();
            for _ in 0..(24576 / pkt) {
                out.extend(p.render(pkt).unwrap());
            }
            let info: Value = serde_json::from_str(&p.inspect()).unwrap();
            assert_eq!(info["frames"].as_u64(), Some(24576));
            assert_eq!(info["errors"].as_array().map(Vec::len), Some(0));
            let peak = out.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
            assert!(peak > 0.5 && peak < 0.6, "unexpected peak {peak}");
            hashes.push(er_fnv1a_f32(&out));
        }
        assert_eq!(hashes[0], hashes[1], "128 and 512 packets must match bit-for-bit for cap={cap}");
        assert_eq!(hashes[0], "b15dac32055c931b");
    }

    // `budgets.assets` rejects 0 and values above 1 TiB at open time.
    for bad in [0u64, u64::MAX] {
        let bad_opt = json!({
            "base": er193_base,
            "rate": 48000,
            "budgets": {"assets": {"maxAudioStreamBytes": bad}}
        });
        assert!(SoundPlayer::new(&bad_opt.to_string()).is_err());
    }

    // Explicit `limits` on direct file cues preserve exact 64-bit values (including 0, 4 GiB, 1 TiB, u64::MAX).
    for cap in [0u64, four_gib, four_gib + 1, one_tib, u64::MAX] {
        let direct_opt = json!({
            "base": {"music": {"file": "theme"}},
            "rate": 48000,
            "limits": {"files": 4, "fileBytes": 0, "streamFileBytes": cap, "streamBytes": cap, "decodedBytes": one_tib}
        });
        let mut pd = SoundPlayer::new(&direct_opt.to_string()).unwrap();
        let reqs: Value = serde_json::from_str(&pd.requests()).unwrap();
        assert_eq!(reqs[0]["limit"].as_u64(), Some(cap.min(9_007_199_254_740_991)));
        assert_eq!(pd.bind("theme", &stream_wav).is_ok(), cap > 0);
    }

    // Combined cap tighter than total rejects the second source.
    let tight_opt = json!({
        "base": er193_base,
        "rate": 48000,
        "budgets": {"assets": {
            "maxAudioStreamBytes": stream_wav.len() as u64,
            "maxFileBytes": stream_wav.len() as u64,
            "maxAudioDecodedBytes": (wav.len() - 1) as u64,
            "maxAudioFileBytes": wav.len() as u64
        }},
        "limits": {
            "files": 32,
            "fileBytes": wav.len() as u64,
            "decodedBytes": (wav.len() - 1) as u64,
            "streamBytes": stream_wav.len() as u64,
            "streamFileBytes": stream_wav.len() as u64
        }
    });
    let mut pt = SoundPlayer::new(&tight_opt.to_string()).unwrap();
    pt.bind("theme", &stream_wav).unwrap();
    assert!(pt.bind("probe", &wav).is_err());
}

/// ER-194 regression test: verifies 48 kHz spatial rendering parity across dry, near `[2,0,-4]`,
/// distant `[100,0,-200]`, axis, rear, off-axis, edge, left, moving source, moving listener,
/// binaural, `graphMix.gains`, cue alias `spatial`, per-event `spatial`, unaligned 24,000-frame
/// delivery, and 128/512 packets, pinning steady-state `tail16k` hashes matching Venom bit-for-bit.
#[test]
fn er194_spatial_player_parity_placements_motion_gains_alias_and_unaligned_delivery() {
    use render::playback::SoundPlayer;

    let wav = er_pcm16_wav(26400);
    let run_case = |base: Value, pos: Option<[f64; 3]>, vel: Option<[f64; 3]>, cue: &str, gain: Option<f64>, sp: Option<Value>, moving_ear: bool, sizes: &[u32]| -> (Vec<f32>, u64) {
        let opt = json!({"base": base, "prefs": {"sound": true, "volume": 1.0}, "rate": 48000});
        let mut p = SoundPlayer::new(&opt.to_string()).unwrap();
        p.bind("probe", &wav).unwrap();
        p.begin().unwrap();
        p.control(r#"{"op":"scene","phase":"playing","tick":0}"#).unwrap();
        let mut detail = json!({"cue": cue});
        if let Some(at) = pos { detail["at"] = json!(at); }
        if let Some(v) = vel { detail["velocity"] = json!(v); }
        if let Some(g) = gain { detail["gain"] = json!(g); }
        if let Some(s) = sp { detail["spatial"] = s; }
        let st2 = json!({
            "op": "state", "tick": 2,
            "state": {"camera": {"eye": [0, 0, 0], "target": [0, 0, -1]}},
            "events": [{"kind": "audio", "tick": 1, "detail": detail}]
        });
        p.control(&st2.to_string()).unwrap();
        let mut out = Vec::new();
        if moving_ear {
            out.extend(p.render(800).unwrap());
            p.control(r#"{"op":"state","tick":3,"state":{"camera":{"eye":[1,0,-1],"target":[1,0,-2]}},"events":[]}"#).unwrap();
            out.extend(p.render(800).unwrap());
            p.control(r#"{"op":"state","tick":4,"state":{"camera":{"eye":[3,0,-2],"target":[2,0,-3]}},"events":[]}"#).unwrap();
            let mut rem = 24576 - 1600;
            while rem > 0 {
                let n = rem.min(4096);
                out.extend(p.render(n).unwrap());
                rem -= n;
            }
        } else {
            for &n in sizes { out.extend(p.render(n).unwrap()); }
        }
        let info: Value = serde_json::from_str(&p.inspect()).unwrap();
        (out, info["frames"].as_u64().unwrap())
    };

    let base_pan = json!({
        "reverb": 0,
        "graphs": {
            "specimen": {
                "duration": 0.55, "gain": 1, "fade": 0,
                "nodes": [{"id": "s", "type": "sample", "file": "probe"}],
                "spatial": {"doppler": 0, "distance": {"model": "inverse", "min": 1, "max": 500, "rolloff": 1}}
            }
        },
        "graphMix": {"spatial": {"panning": "pan", "air": 0.32}}
    });
    let mut base_bin = base_pan.clone();
    base_bin["graphMix"]["spatial"]["panning"] = json!("binaural");
    let mut base_gains = base_pan.clone();
    base_gains["graphMix"]["gains"] = json!({"ambient": 0.5, "master": 1.5});
    let mut base_alias = base_pan.clone();
    base_alias["cues"] = json!({"near_alias": {"graph": "specimen", "gain": 0.8, "spatial": {"air": 2.0}}});

    let full = [4096u32; 6];
    let cases: Vec<(&str, Value, Option<[f64; 3]>, Option<[f64; 3]>, &str, Option<f64>, Option<Value>, bool, &str)> = vec![
        ("sp_dry", base_pan.clone(), None, None, "specimen", None, None, false, "7e238278b47932bb"),
        ("sp_near", base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, None, false, "61f08667936c3a58"),
        ("sp_far", base_pan.clone(), Some([100.0, 0.0, -200.0]), None, "specimen", None, None, false, "db3d87e843765b5b"),
        ("sp_axis", base_pan.clone(), Some([0.0, 0.0, -4.0]), None, "specimen", None, None, false, "2577b49e93c8a2ab"),
        ("sp_rear", base_pan.clone(), Some([-7.0, 3.0, 4.0]), None, "specimen", None, None, false, "d33f4548e304548b"),
        ("sp_off_axis", base_pan.clone(), Some([-2.0, 2.0, 0.0]), None, "specimen", None, None, false, "fbf171e1c63c1168"),
        ("sp_edge", base_pan.clone(), Some([0.0, 0.0, -42.0]), None, "specimen", None, None, false, "c51a16ce7672fde7"),
        ("sp_left", base_pan.clone(), Some([-2.0, 0.0, -4.0]), None, "specimen", None, None, false, "7517897a3f383d3b"),
        ("sp_moving_src", base_pan.clone(), Some([2.0, 0.0, -4.0]), Some([0.0, 0.0, -180.0]), "specimen", None, None, false, "b2b77e2a614ea779"),
        ("sp_moving_ear", base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, None, true, "6f9abe7acd9efade"),
        ("sp_binaural", base_bin, Some([2.0, 0.0, -4.0]), None, "specimen", None, None, false, "df3b0192ad1fdd47"),
        ("sp_gains", base_gains, Some([2.0, 0.0, -4.0]), None, "specimen", Some(2.5), None, false, "3a9f02e479379fab"),
        ("sp_alias", base_alias, Some([2.0, 0.0, -4.0]), None, "near_alias", None, None, false, "3b2de086cdc48f5f"),
        ("sp_ev_spatial", base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, Some(json!({"air": 2.5, "panning": "binaural"})), false, "68a66dd8ee28caf4"),
    ];

    let mut near_pcm = Vec::new();
    for (name, base, pos, vel, cue, gain, sp, mov_ear, tail16k) in cases {
        let (pcm, frames) = run_case(base, pos, vel, cue, gain, sp, mov_ear, &full);
        assert_eq!(frames, 24576, "{name}: frames");
        assert_eq!(er_fnv1a_f32(&pcm[32000..]), tail16k, "{name}: tail16k must match Venom bit-for-bit");
        if name == "sp_near" { near_pcm = pcm; }
    }

    // Unaligned 24,000-frame split delivery matches prefix of 24,576-frame mix bit-for-bit.
    let blocks = [37u32, 1, 127, 1111, 1263, 17];
    let (mut odd_sizes, mut at, mut bi) = (Vec::new(), 0u32, 0usize);
    while at < 24000 {
        let n = (24000 - at).min(blocks[bi % 6]);
        odd_sizes.push(n);
        at += n;
        bi += 1;
    }
    let (odd, odd_frames) = run_case(base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, None, false, &odd_sizes);
    assert_eq!(odd_frames, 24000);
    assert_eq!(odd.len(), 48000);
    assert_eq!(er_fnv1a_f32(&odd[32000..]), "985543e515f1a6d3");
    assert_eq!(odd, near_pcm[..48000]);

    // Packet-size invariance (128, 512, 4096 frames).
    let (p128, _) = run_case(base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, None, false, &vec![128u32; 192]);
    let (p512, _) = run_case(base_pan.clone(), Some([2.0, 0.0, -4.0]), None, "specimen", None, None, false, &vec![512u32; 48]);
    assert_eq!(p128, near_pcm);
    assert_eq!(p512, near_pcm);

    // Direct world::audio::Stream with non-silent frame 0 matches Venom ContinuousStream bit-for-bit.
    let mut bank = world::audio::Bank::compile(&base_pan).unwrap();
    bank.bind_sample("probe", &wav).unwrap();
    let mut stream = world::audio::Stream::new(&bank);
    let evs: Vec<world::audio::StreamEvent> = serde_json::from_value(json!([
        {"sample": 0, "listener": {"eye": [0, 0, 0], "target": [0, 0, -1]}},
        {"sample": 0, "cue": "specimen", "at": [2.0, 0.0, -4.0]}
    ])).unwrap();
    stream.schedule(&evs).unwrap();
    let mut direct = Vec::new();
    for _ in 0..6 { direct.extend(stream.render(4096, false).unwrap()); }
    assert_eq!(er_fnv1a_f32(&direct), "6bc149aa85a05307");
}
