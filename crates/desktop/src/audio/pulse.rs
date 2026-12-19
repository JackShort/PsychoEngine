//! The small synthesizer of `web/sound.mjs`, as far as the journey page uses
//! it: enveloped tones and band-passed noise on a music, an effects and a
//! clicks bus, with effects sent into a room. It plays through the same
//! output engine as the full mixer. Nothing here feeds the simulation.
use super::engine::{Envelope, Generator, Source, Voice, Wave};
use super::{Mode, Output};
use crate::audio::dsp::Param;
use serde_json::{Value, json};

pub const MUSIC: usize = 0;
pub const EFFECTS: usize = 2;
/// The page's clicks bus is the output engine's interface bus.
pub const CLICKS: usize = 4;
const VOLUME: f32 = 0.77;
/// Voices the page lets play at once, interface clicks excepted.
const VOICES: usize = 48;

pub struct Pulses {
    pub output: Output,
    pub on: bool,
    next_id: u64,
    last_ui: f64,
    cues: u64,
    drops: u64,
}
impl Pulses {
    /// The page's levels: volume .77, music .57, effects .91, clicks .82 of
    /// effects, and a room send of .185 for effects only.
    pub fn open(mode: Mode, on: bool) -> Self {
        let output = Output::open(mode, 0.185);
        {
            let mut e = output.engine.lock().unwrap_or_else(|p| p.into_inner());
            e.wet[1] = 0.;
            for (bus, level) in [(MUSIC, 0.57), (EFFECTS, 0.91), (CLICKS, 0.91 * 0.82)] {
                e.bus[bus] = Param::new(level);
            }
            e.master = Param::new(if on { VOLUME } else { 0. });
        }
        Self { output, on, next_id: 1, last_ui: f64::NEG_INFINITY, cues: 0, drops: 0 }
    }
    pub fn set(&mut self, on: bool) {
        self.on = on;
        let mut e = self.output.engine.lock().unwrap_or_else(|p| p.into_inner());
        let at = e.frame;
        e.master.cancel(at);
        e.master.approach(if on { VOLUME } else { 0. }, at, 0.053);
    }
    /// One enveloped voice, as `Sound.pulse(bus, form, hz, duration, peak,
    /// pan, delay, attack, end)` on the page.
    #[allow(clippy::too_many_arguments)]
    pub fn pulse(&mut self, bus: usize, form: &str, hz: f64, duration: f64, peak: f64, pan: f64, delay: f64, attack: f64, end: f64) {
        if !self.on || peak < 0.0004 {
            return;
        }
        let mut e = self.output.engine.lock().unwrap_or_else(|p| p.into_inner());
        if bus != CLICKS && e.voices.iter().filter(|v| v.bus != CLICKS).count() > VOICES {
            self.drops += 1;
            return;
        }
        let t = e.now() + delay.max(0.001);
        let generator = if form == "noise" {
            let offset = (self.cues as f64 * 0.193 + hz * 0.013) % e.noise_seconds();
            Generator::Noise { position: (offset * e.rate) as usize, filter: Default::default(), q: 1.62 }
        } else {
            Generator::Tone { wave: Wave::named(form), phase: 0. }
        };
        let mut source = Source::new(generator, e.at(t));
        source.hz = (hz as f32, if form == "noise" { hz } else { end.max(14.) } as f32);
        source.sweep = duration;
        source.envelope = Some(Envelope { attack, peak: peak as f32, decay: ((duration - attack) / 5.).max(0.001) });
        source.pan = pan.clamp(-1., 1.) as f32;
        source.stop = Some(e.at(t + duration + 0.017));
        let id = self.next_id;
        self.next_id += 1;
        e.voices.push(Voice { id, bus, gain: Param::new(1.), placement: None, sources: vec![source] });
        self.cues += 1;
    }
    /// The page's interface sounds.
    pub fn ui(&mut self, kind: &str) {
        let now = self.output.engine.lock().unwrap_or_else(|p| p.into_inner()).now();
        if now - self.last_ui < 0.067 && kind == "pick" {
            return;
        }
        self.last_ui = now;
        match kind {
            "start" => {
                self.pulse(CLICKS, "sine", 132., 1.02, 0.239, 0., 0., 0.005, 43.);
                for f in [146.83, 220., 293.66] {
                    self.pulse(CLICKS, "triangle", f, 1.69, 0.066, 0., 0.084, 0.094, f);
                }
            }
            "reject" => self.pulse(CLICKS, "triangle", 152., 0.19, 0.091, 0., 0., 0.004, 108.),
            _ => {
                let order = kind == "order";
                self.pulse(CLICKS, "noise", 1644., 0.089, 0.133, 0., 0., 0.001, 1644.);
                let (a, b) = if order { (373., 554.) } else { (624., 943.) };
                self.pulse(CLICKS, "sine", a, 0.246, 0.046, 0., 0.002, 0.001, a);
                self.pulse(CLICKS, "sine", b, 0.154, 0.018, 0., 0.046, 0.002, b);
            }
        }
    }
    /// Fade out everything but interface clicks, as the page does when play resumes.
    pub fn rebase(&mut self) {
        let mut e = self.output.engine.lock().unwrap_or_else(|p| p.into_inner());
        let (at, stop) = (e.frame, e.frame + e.at(0.08));
        for v in e.voices.iter_mut().filter(|v| v.bus != CLICKS) {
            v.gain.cancel(at);
            v.gain.approach(0., at, 0.019);
            for s in &mut v.sources {
                s.stop = Some(s.stop.map_or(stop, |old| old.min(stop)));
            }
        }
    }
    pub fn inspect(&self) -> Value {
        let e = self.output.engine.lock().unwrap_or_else(|p| p.into_inner());
        json!({"state":self.output.state,"sound":self.on,"scheduled":self.cues,"dropped":self.drops,"voices":e.voices.len(),
            "loudest":e.loudest,"callbacks":e.callbacks,"errors":[]})
    }
}
