//! Native sound output. `engine` is the software mixer, `desk` carries the
//! game's changes to it and its frames to the device, `mixer` decides what
//! plays, `graphs` hosts the engine's own sound bank. None of it feeds the simulation: sound follows published state.
pub mod desk;
pub mod dsp;
pub mod engine;
pub mod graphs;
pub mod mixer;
pub mod occlusion;
pub mod streamed;
pub mod tables;
pub mod ticks;
#[cfg(test)]
mod load_tests;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use desk::{Booth, Desk, Feed, Mixing, Pace};
use engine::Engine;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq)]
pub enum Mode {
    /// The system's default output device.
    Device,
    /// No device: the mix goes on by the clock, as after a device was unplugged, and nothing hears it.
    Null,
    /// No device, and the mix is written as a 16-bit WAV on exit.
    Dump(PathBuf),
}
/// Who mixes.
enum Mix {
    /// This thread, for a run whose mix is written to a file.
    Here(Box<Booth>),
    /// A thread of its own, ahead of the device or by the clock.
    Ahead(Mixing),
}
pub struct Output {
    mix: Mix,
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
fn default_device() -> Result<(cpal::Device, cpal::SupportedStreamConfig), String> {
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    Ok((device, config))
}
fn connect((device, supported): (cpal::Device, cpal::SupportedStreamConfig), mix: &Mixing, stale: &Arc<AtomicBool>) -> Result<cpal::Stream, String> {
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let mut feed = Feed::new(mix.shared.clone(), config.sample_rate.0 as f64, config.channels as usize);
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
            device.build_output_stream(&config, move |out: &mut [f32], _: &cpal::OutputCallbackInfo| feed.fill(out, |v| v), failed, None)
        }
        cpal::SampleFormat::I16 => device.build_output_stream(
            &config,
            move |out: &mut [i16], _: &cpal::OutputCallbackInfo| feed.fill(out, |v| (v.clamp(-1., 1.) * 32767.) as i16),
            failed,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &config,
            move |out: &mut [u16], _: &cpal::OutputCallbackInfo| feed.fill(out, |v| ((v.clamp(-1., 1.) * 0.5 + 0.5) * 65535.) as u16),
            failed,
            None,
        ),
        other => return Err(format!("unsupported sample format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    // Have the first frames ready before the device asks for them.
    mix.shared.pace(Pace::Device);
    mix.shared.settle();
    if let Err(e) = stream.play() {
        mix.shared.pace(Pace::Clock);
        return Err(e.to_string());
    }
    Ok(stream)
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
    /// The output, and the game's way to the mix.
    pub fn open(mode: Mode, reverb: f32) -> (Self, Desk) {
        let stale = Arc::new(AtomicBool::new(false));
        let (mut retry, mut stream) = (None, None);
        let (mix, desk, state) = match &mode {
            Mode::Device => {
                #[cfg(windows)]
                follow_default(&stale);
                let device = default_device();
                let rate = device.as_ref().map_or(48000., |(_, config)| config.sample_rate().0 as f64);
                let (desk, booth) = desk::open(Engine::new(rate, reverb));
                let mix = booth.spawn();
                mix.shared.pace(Pace::Clock);
                let state = match device.and_then(|d| connect(d, &mix, &stale)) {
                    Ok(playing) => {
                        stream = Some(playing);
                        "running".to_string()
                    }
                    Err(reason) => {
                        retry = Some(Instant::now() + Duration::from_secs(1));
                        format!("unavailable: {reason}")
                    }
                };
                (Mix::Ahead(mix), desk, state)
            }
            Mode::Null => {
                let (desk, booth) = desk::open(Engine::new(48000., reverb));
                let mix = booth.spawn();
                mix.shared.pace(Pace::Clock);
                (Mix::Ahead(mix), desk, "null".into())
            }
            Mode::Dump(_) => {
                let (desk, booth) = desk::open(Engine::new(48000., reverb));
                (Mix::Here(Box::new(booth)), desk, "null".into())
            }
        };
        let dump = match mode {
            Mode::Dump(path) => Some((path, vec![])),
            _ => None,
        };
        (Self { mix, stream, state, started: Instant::now(), paused: None, idle: 0., dump, stale, retry }, desk)
    }
    /// Leave the device and look for one again, as when it is unplugged.
    pub fn lose_device(&mut self) {
        self.stale.store(true, Ordering::Relaxed);
    }
    /// Look after the device. For a mix that goes to a file, mix what is due.
    pub fn pump(&mut self) {
        let mix = match &mut self.mix {
            Mix::Ahead(mix) => mix,
            Mix::Here(booth) => {
                if self.paused.is_some() {
                    return;
                }
                let due = ((self.started.elapsed().as_secs_f64() - self.idle) * booth.engine.rate) as u64;
                // A stalled host does not owe more than a second.
                let frames = due.saturating_sub(booth.engine.frame).min(booth.engine.rate as u64) as usize;
                if frames == 0 {
                    return;
                }
                let mut mix = vec![0f32; frames * 2];
                booth.render(&mut mix, 2);
                if let Some((_, pcm)) = &mut self.dump {
                    // Ten minutes of stereo is the most a test run keeps.
                    if pcm.len() < 48000 * 2 * 600 {
                        pcm.extend_from_slice(&mix);
                    }
                }
                return;
            }
        };
        if self.stale.swap(false, Ordering::Relaxed) && (self.stream.is_some() || self.retry.is_some()) {
            self.stream = None;
            self.state = "reconnecting".into();
            self.retry = Some(Instant::now() + Duration::from_millis(100));
            // The music goes on meanwhile.
            mix.shared.pace(if self.paused.is_some() { Pace::Held } else { Pace::Clock });
        }
        if self.paused.is_none() && self.retry.is_some_and(|at| at <= Instant::now()) {
            match default_device().and_then(|d| connect(d, mix, &self.stale)) {
                Ok(stream) => {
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
    }
    pub fn suspend(&mut self) {
        if let Some(stream) = &self.stream {
            let _ = stream.pause();
        }
        if let Mix::Ahead(mix) = &self.mix {
            mix.shared.pace(Pace::Held);
        }
        self.paused.get_or_insert_with(Instant::now);
    }
    pub fn resume(&mut self) {
        if let Mix::Ahead(mix) = &self.mix {
            mix.shared.pace(if self.stream.is_some() { Pace::Device } else { Pace::Clock });
            if self.stream.is_some() && self.paused.is_some() {
                mix.shared.settle();
            }
        }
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

