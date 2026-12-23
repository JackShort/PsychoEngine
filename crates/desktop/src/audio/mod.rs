//! Native sound output. `engine` is the software mixer the device pulls
//! from, `mixer` decides what plays, `graphs` hosts the engine's own sound
//! bank. None of it feeds the simulation: sound follows published state.
pub mod dsp;
pub mod engine;
pub mod graphs;
pub mod mixer;
pub mod occlusion;
pub mod streamed;
pub mod tables;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use engine::Engine;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq)]
pub enum Mode {
    /// The system's default output device.
    Device,
    /// No device: the host advances the clock itself and discards the mix.
    Null,
    /// As `Null`, and the mix is written as a 16-bit WAV on exit.
    Dump(PathBuf),
}
/// The mixer at a device's rate. The device can change during a game, and the
/// mixer keeps the rate it started with.
struct Feed {
    engine: Arc<Mutex<Engine>>,
    /// Mixer frames per device frame.
    step: f64,
    at: f64,
    ends: [Vec<f32>; 2],
    block: Vec<f32>,
}
impl Feed {
    fn new(engine: Arc<Mutex<Engine>>, rate: f64, channels: usize) -> Self {
        let step = engine.lock().unwrap_or_else(|p| p.into_inner()).rate / rate;
        Self { engine, step, at: 1., ends: [vec![0.; channels], vec![0.; channels]], block: vec![] }
    }
    fn fill(&mut self, out: &mut [f32]) {
        let channels = self.ends[0].len();
        let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        if self.step == 1. {
            return engine.render(out, channels);
        }
        let frames = out.len() / channels;
        // `at` lies between the two ends. Mix every frame this block passes.
        let need = (self.at + self.step * frames.saturating_sub(1) as f64).floor() as usize;
        self.block.resize(need * channels, 0.);
        engine.render(&mut self.block, channels);
        let mut taken = 0;
        for frame in out.chunks_exact_mut(channels) {
            while self.at >= 1. {
                self.ends.swap(0, 1);
                self.ends[1].copy_from_slice(&self.block[taken * channels..][..channels]);
                taken += 1;
                self.at -= 1.;
            }
            for (o, (a, b)) in frame.iter_mut().zip(self.ends[0].iter().zip(&self.ends[1])) {
                *o = a + (b - a) * self.at as f32;
            }
            self.at += self.step;
        }
    }
}

pub struct Output {
    pub engine: Arc<Mutex<Engine>>,
    stream: Option<cpal::Stream>,
    /// `running`, `null`, or why no device could be opened.
    pub state: String,
    started: Instant,
    paused: Option<Instant>,
    idle: f64,
    dump: Option<(PathBuf, Vec<f32>)>,
    /// Set from other threads when the stream's device has gone, or is no
    /// longer the system's default.
    stale: Arc<AtomicBool>,
    /// When to look for a device again.
    retry: Option<Instant>,
}
fn device(reverb: f32, mixer: Option<&Arc<Mutex<Engine>>>, stale: &Arc<AtomicBool>) -> Result<(cpal::Stream, Arc<Mutex<Engine>>), String> {
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let channels = config.channels as usize;
    let rate = config.sample_rate.0 as f64;
    let engine = mixer.cloned().unwrap_or_else(|| Arc::new(Mutex::new(Engine::new(rate, reverb))));
    let mut feed = Feed::new(engine.clone(), rate, channels);
    let mut mix = Vec::<f32>::new();
    let stale = stale.clone();
    let failed = move |e: cpal::StreamError| {
        render::journal::say(&format!("audio: {e}"));
        // WASAPI ends its stream on any error, such as one after sleep.
        if cfg!(windows) || matches!(e, cpal::StreamError::DeviceNotAvailable) {
            stale.store(true, Ordering::Relaxed);
        }
    };
    let stream = match format {
        cpal::SampleFormat::F32 => {
            device.build_output_stream(&config, move |out: &mut [f32], _: &cpal::OutputCallbackInfo| feed.fill(out), failed, None)
        }
        cpal::SampleFormat::I16 => device.build_output_stream(
            &config,
            move |out: &mut [i16], _: &cpal::OutputCallbackInfo| {
                mix.resize(out.len(), 0.);
                feed.fill(&mut mix);
                out.iter_mut().zip(&mix).for_each(|(o, v)| *o = (v.clamp(-1., 1.) * 32767.) as i16);
            },
            failed,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &config,
            move |out: &mut [u16], _: &cpal::OutputCallbackInfo| {
                mix.resize(out.len(), 0.);
                feed.fill(&mut mix);
                out.iter_mut().zip(&mix).for_each(|(o, v)| *o = ((v.clamp(-1., 1.) * 0.5 + 0.5) * 65535.) as u16);
            },
            failed,
            None,
        ),
        other => return Err(format!("unsupported sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, engine))
}
/// A WASAPI stream stays on the device it was opened for, while macOS moves
/// one to the new default itself. Look for a new default once a second, off
/// the event thread, until the output is dropped.
#[cfg(windows)]
fn follow_default(stale: &Arc<AtomicBool>) {
    let stale = Arc::downgrade(stale);
    let name = || cpal::default_host().default_output_device().and_then(|d| d.name().ok());
    std::thread::spawn(move || {
        let mut last = name();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let Some(stale) = stale.upgrade() else { return };
            let now = name();
            if now != last {
                last = now;
                stale.store(true, Ordering::Relaxed);
            }
        }
    });
}
impl Output {
    pub fn open(mode: Mode, reverb: f32) -> Self {
        let stale = Arc::new(AtomicBool::new(false));
        let mut retry = None;
        let (stream, engine, state) = match &mode {
            Mode::Device => {
                #[cfg(windows)]
                follow_default(&stale);
                match device(reverb, None, &stale) {
                    Ok((stream, engine)) => (Some(stream), engine, "running".to_string()),
                    Err(reason) => {
                        retry = Some(Instant::now() + Duration::from_secs(1));
                        (None, Arc::new(Mutex::new(Engine::new(48000., reverb))), format!("unavailable: {reason}"))
                    }
                }
            }
            _ => (None, Arc::new(Mutex::new(Engine::new(48000., reverb))), "null".into()),
        };
        let dump = match mode {
            Mode::Dump(path) => Some((path, vec![])),
            _ => None,
        };
        Self { engine, stream, state, started: Instant::now(), paused: None, idle: 0., dump, stale, retry }
    }
    /// Leave the device and look for one again, as when it is unplugged.
    pub fn lose_device(&mut self) {
        self.stale.store(true, Ordering::Relaxed);
    }
    /// Without a device the host keeps the audio clock moving itself.
    pub fn pump(&mut self) {
        if self.stale.swap(false, Ordering::Relaxed) && (self.stream.is_some() || self.retry.is_some()) {
            self.stream = None;
            self.state = "reconnecting".into();
            self.retry = Some(Instant::now() + Duration::from_millis(100));
            self.take_clock();
        }
        if self.paused.is_some() {
            return;
        }
        if self.retry.is_some_and(|at| at <= Instant::now()) {
            match device(0., Some(&self.engine), &self.stale) {
                Ok((stream, _)) => {
                    self.stream = Some(stream);
                    self.state = "running".into();
                    self.retry = None;
                }
                Err(reason) => {
                    self.state = format!("unavailable: {reason}");
                    self.retry = Some(Instant::now() + Duration::from_secs(1));
                }
            }
        }
        if self.stream.is_some() {
            return;
        }
        let mut engine = self.engine.lock().unwrap_or_else(|p| p.into_inner());
        let due = ((self.started.elapsed().as_secs_f64() - self.idle) * engine.rate) as u64;
        // A stalled host does not owe the device more than a second.
        let frames = due.saturating_sub(engine.frame).min(engine.rate as u64) as usize;
        if frames == 0 {
            return;
        }
        let mut mix = vec![0f32; frames * 2];
        engine.render(&mut mix, 2);
        if let Some((_, pcm)) = &mut self.dump {
            // Ten minutes of stereo is the most a test run keeps.
            if pcm.len() < 48000 * 2 * 600 {
                pcm.extend_from_slice(&mix);
            }
        }
    }
    /// Go on from the frame the device reached.
    fn take_clock(&mut self) {
        let now = self.engine.lock().unwrap_or_else(|p| p.into_inner()).now();
        self.idle = self.started.elapsed().as_secs_f64() - now;
        if let Some(since) = &mut self.paused {
            *since = Instant::now();
        }
    }
    pub fn suspend(&mut self) {
        if let Some(stream) = &self.stream {
            let _ = stream.pause();
        }
        self.paused.get_or_insert_with(Instant::now);
    }
    pub fn resume(&mut self) {
        if let Some(stream) = &self.stream {
            let _ = stream.play();
        }
        if let Some(since) = self.paused.take() {
            self.idle += since.elapsed().as_secs_f64();
        }
    }
    /// Write the captured mix, if one was asked for.
    pub fn finish(&mut self) -> Result<(), String> {
        let Some((path, pcm)) = self.dump.take() else {
            return Ok(());
        };
        let bytes = pcm.len() as u32 * 2;
        let mut wav = Vec::with_capacity(44 + bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for v in [16u32, 0x0002_0001, 48000, 48000 * 4, 0x0010_0004] {
            wav.extend_from_slice(&v.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&bytes.to_le_bytes());
        for v in pcm {
            wav.extend_from_slice(&((v.clamp(-1., 1.) * 32767.) as i16).to_le_bytes());
        }
        std::fs::write(&path, wav).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_device_rate_takes_the_mixer_at_its_own_pace() {
        for rate in [44100., 48000., 96000., 192000.] {
            let engine = Arc::new(Mutex::new(Engine::new(48000., 0.)));
            let mut feed = Feed::new(engine.clone(), rate, 2);
            // Uneven blocks, as a device asks for them.
            let mut asked = 0;
            for frames in [480, 1, 441, 1056, 7].into_iter().cycle().take(400) {
                feed.fill(&mut vec![0.; frames * 2]);
                asked += frames;
            }
            let mixed = engine.lock().unwrap().frame as f64;
            // The mixer works in blocks of 128 frames.
            assert!((mixed - asked as f64 * 48000. / rate).abs() <= 130., "{rate}: {mixed} of {asked}");
        }
    }

    #[test]
    fn the_clock_goes_on_from_where_a_lost_device_stopped() {
        let mut output = Output::open(Mode::Null, 0.);
        output.engine.lock().unwrap().render(&mut vec![0.; 48000 * 2 * 3], 2);
        output.take_clock();
        std::thread::sleep(Duration::from_millis(60));
        output.pump();
        let now = output.engine.lock().unwrap().now();
        assert!((3.05..3.6).contains(&now), "{now}");
    }
}
