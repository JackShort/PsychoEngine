//! Device-independent procedural sources. The loading worker transfers only
//! a Float32Array and a bounded descriptor to the Web Audio adapter.
use super::{JsResult, err, wasm_bindgen};
use world::audio::{self, Bank, Report, Request};

#[wasm_bindgen]
pub struct SoundBank {
    bank: Bank,
    stream: audio::Stream,
    last: Option<Report>,
}

#[wasm_bindgen]
impl SoundBank {
    #[wasm_bindgen(constructor)]
    pub fn new(config: &str) -> JsResult<SoundBank> {
        if config.len() > 262144 {
            return Err(err("audio config exceeds 256 KiB"));
        }
        let audio = world::parse_json(config).map_err(err)?;
        let bank = Bank::compile(&audio).map_err(err)?;
        let stream = audio::Stream::new(&bank);
        Ok(Self {
            bank,
            stream,
            last: None,
        })
    }
    /// Resolve the validated, explicitly granted DSP node libraries before
    /// sending this description to another realm. No guest code is loaded.
    pub fn link(config: &str, libraries: &str) -> JsResult<String> {
        if config.len() > 262144 || libraries.len() > 2097152 {
            return Err(err(
                "audio config exceeds 256 KiB or DSP libraries exceed 2 MiB",
            ));
        }
        let audio = world::parse_json(config).map_err(err)?;
        let libraries = world::parse_json(libraries).map_err(err)?;
        let raw = audio::link_libraries(&audio, &libraries)
            .map_err(err)?
            .to_string();
        if raw.len() > 262144 {
            return Err(err("expanded audio config exceeds 256 KiB"));
        }
        Ok(raw)
    }
    #[wasm_bindgen(js_name=resetStream)]
    pub fn reset_stream(&mut self) {
        self.stream = audio::Stream::new(&self.bank);
    }
    #[wasm_bindgen(js_name=streamInspect)]
    pub fn stream_inspect(&self) -> String {
        self.stream.report().to_string()
    }
    pub fn stream(&mut self, events: &str, frames: usize) -> JsResult<Vec<f32>> {
        self.stream_packet(events, frames, false)
    }
    #[wasm_bindgen(js_name=streamBuses)]
    pub fn stream_buses(&mut self, events: &str, frames: usize) -> JsResult<Vec<f32>> {
        self.stream_packet(events, frames, true)
    }
    pub fn impulse(&self) -> Vec<f32> {
        if self.bank.routing.zones.is_empty() {
            Vec::new()
        } else {
            audio::zone_impulse()
        }
    }
    pub fn inspect(&self) -> String {
        self.bank.inspect().to_string()
    }
    /// Bind verified bytes once to the immutable named plans. The transport
    /// clock and currently prepared stream retain their identity.
    #[wasm_bindgen(js_name=bindSample)]
    pub fn bind_sample(&mut self, id: &str, wav: &[u8]) -> JsResult<()> {
        self.bank.bind_sample(id, wav).map_err(err)
    }
    /// Hand this bank the samples `clip` returned in another bank of the
    /// same config, so a stream on the audio thread never bakes a graph.
    #[wasm_bindgen(js_name=bindClip)]
    pub fn bind_clip(&mut self, id: &str, pcm: &[f32]) -> JsResult<()> {
        self.bank.adopt(id, pcm).map_err(err)
    }
    pub fn clip(&mut self, id: &str) -> JsResult<Vec<f32>> {
        let clip = self.bank.clip(id).map_err(err)?;
        Ok(clip.interleaved().to_vec())
    }
    #[wasm_bindgen(js_name=clipInfo)]
    pub fn clip_info(&mut self, id: &str) -> JsResult<String> {
        Ok(self.bank.clip(id).map_err(err)?.report().to_string())
    }
    pub fn mix(&mut self, schedule: &str) -> JsResult<Vec<f32>> {
        self.last = None;
        if schedule.len() > 2 * 1024 * 1024 {
            return Err(err("mix input exceeds 2 MiB"));
        }
        let request: Request = world::parse_json(schedule).map_err(err)?;
        let mix = audio::render(&mut self.bank, &request).map_err(err)?;
        let pcm = mix.interleaved().to_vec();
        self.last = Some(mix.report);
        Ok(pcm)
    }
    pub fn report(&self) -> JsResult<String> {
        let last = self.last.as_ref().ok_or_else(|| err("no completed mix"))?;
        serde_json::to_string(last).map_err(err)
    }
}

impl SoundBank {
    fn stream_packet(&mut self, events: &str, frames: usize, buses: bool) -> JsResult<Vec<f32>> {
        if !(1..=audio::MAX_BLOCK).contains(&frames) || events.len() > 1048576 {
            return Err(err(
                "expected a 1–4096 frame packet with at most 1 MiB of stream commands",
            ));
        }
        if !events.is_empty() {
            let packet: Vec<audio::StreamEvent> = world::parse_json(events).map_err(err)?;
            self.stream.schedule(&packet).map_err(err)?;
        }
        self.stream.render(frames, buses).map_err(err)
    }
}

/// Occlusion for live play. It follows the positional sounds a running game
/// starts and measures them against that game's colliders, a few rays each
/// tick. It reads the game and never changes it, so replays are unaffected.
#[wasm_bindgen]
pub struct SoundProbe {
    bank: Bank,
    probe: audio::Probe,
    tick: u32,
}

#[wasm_bindgen]
impl SoundProbe {
    /// Nothing unless the config has graphMix.spatial with occlusion enabled.
    pub fn open(config: &str) -> JsResult<Option<SoundProbe>> {
        if config.len() > 262144 {
            return Err(err("audio config exceeds 256 KiB"));
        }
        let audio = world::parse_json(config).map_err(err)?;
        let bank = Bank::compile(&audio).map_err(err)?;
        Ok(audio::Probe::live(&bank).map(|probe| Self { bank, probe, tick: 0 }))
    }
    /// `sounds` is a JSON array of `{tick, voice?, packet}`: the sound packets
    /// since the last call, with the name the host gave each one-shot voice.
    /// Returns `[{voice, obstruction:[transmission, lowpass, portal
    /// transmission, portal lowpass]}]` for the stream, measured from the
    /// listener at `x, y, z` against the game's current colliders. `clock`
    /// is the tick the sounds are timed by, the game's own when omitted. A
    /// network peer passes its confirmed tick, since its predicted game can
    /// rewind.
    pub fn measure(&mut self, game: &super::Game, x: f32, y: f32, z: f32, sounds: &str, clock: Option<u32>) -> JsResult<String> {
        if sounds.len() > 262144 {
            return Err(err("sound packets exceed 256 KiB"));
        }
        let state = &game.run.state;
        let tick = clock.unwrap_or(state.tick);
        if tick < self.tick {
            // A restart, restore or seek. Voices from the old timeline are gone.
            if let Some(probe) = audio::Probe::live(&self.bank) {
                self.probe = probe
            }
        }
        self.tick = tick;
        let rows: Vec<serde_json::Value> = world::parse_json(sounds).map_err(err)?;
        for row in &rows {
            // A packet this mixer would not play is not a voice to measure.
            let Ok(e) = serde_json::from_value::<audio::Trigger>(row["packet"].clone()) else {
                continue;
            };
            let at = row["tick"].as_u64().unwrap_or(u64::from(tick)) as u32;
            let sample = at.saturating_mul(audio::TICK).saturating_add(e.offset_samples);
            self.probe.observe(&self.bank, row["voice"].as_str(), &e, sample);
        }
        let now = tick.saturating_mul(audio::TICK);
        if let (Some(play), Some(stage)) = (state.host(), game.run.nav.stage.as_ref()) {
            self.probe.tick(now, [x, y, z], &play.physics, &stage.terrain).map_err(err)?;
        }
        let rows = self.probe.drain(now).into_iter().map(|r| {
            serde_json::json!({"voice":r.voice,"obstruction":[r.transmission,r.lowpass,r.portal_transmission,r.portal_lowpass]})
        });
        Ok(serde_json::Value::Array(rows.collect()).to_string())
    }
}
