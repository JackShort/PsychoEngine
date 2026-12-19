//! Native sound output. `engine` is the software mixer the device pulls
//! from, `mixer` decides what plays, `graphs` hosts the engine's own sound
//! bank. None of it feeds the simulation: sound follows published state.
pub mod dsp;
pub mod engine;
pub mod graphs;
pub mod mixer;
pub mod occlusion;
pub mod pulse;
pub mod streamed;
pub mod tables;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use engine::Engine;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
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
pub struct Output {
    pub engine: Arc<Mutex<Engine>>,
    stream: Option<cpal::Stream>,
    /// `running`, `null`, or why no device could be opened.
    pub state: String,
    started: Instant,
    paused: Option<Instant>,
    idle: f64,
    dump: Option<(PathBuf, Vec<f32>)>,
}
fn device(reverb: f32) -> Result<(cpal::Stream, Arc<Mutex<Engine>>), String> {
    let device = cpal::default_host().default_output_device().ok_or("no output device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let channels = config.channels as usize;
    let engine = Arc::new(Mutex::new(Engine::new(config.sample_rate.0 as f64, reverb)));
    let source = engine.clone();
    let mut mix = Vec::<f32>::new();
    let mut fill = move |frames: usize| {
        mix.resize(frames * channels, 0.);
        source.lock().unwrap_or_else(|p| p.into_inner()).render(&mut mix, channels);
        std::mem::take(&mut mix)
    };
    let failed = |e: cpal::StreamError| eprintln!("audio: {e}");
    let stream = match format {
        cpal::SampleFormat::F32 => {
            let source = engine.clone();
            device.build_output_stream(
                &config,
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| source.lock().unwrap_or_else(|p| p.into_inner()).render(out, channels),
                failed,
                None,
            )
        }
        cpal::SampleFormat::I16 => device.build_output_stream(
            &config,
            move |out: &mut [i16], _: &cpal::OutputCallbackInfo| {
                let mix = fill(out.len() / channels);
                out.iter_mut().zip(&mix).for_each(|(o, v)| *o = (v.clamp(-1., 1.) * 32767.) as i16);
            },
            failed,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &config,
            move |out: &mut [u16], _: &cpal::OutputCallbackInfo| {
                let mix = fill(out.len() / channels);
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
impl Output {
    pub fn open(mode: Mode, reverb: f32) -> Self {
        let (stream, engine, state) = match &mode {
            Mode::Device => match device(reverb) {
                Ok((stream, engine)) => (Some(stream), engine, "running".to_string()),
                Err(reason) => (None, Arc::new(Mutex::new(Engine::new(48000., reverb))), format!("unavailable: {reason}")),
            },
            _ => (None, Arc::new(Mutex::new(Engine::new(48000., reverb))), "null".into()),
        };
        let dump = match mode {
            Mode::Dump(path) => Some((path, vec![])),
            _ => None,
        };
        Self { engine, stream, state, started: Instant::now(), paused: None, idle: 0., dump }
    }
    /// Without a device the host keeps the audio clock moving itself.
    pub fn pump(&mut self) {
        if self.stream.is_some() || self.paused.is_some() {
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
