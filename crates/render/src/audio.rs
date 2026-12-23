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
        let audio = world::parse_json(config).map_err(err)?;
        let libraries = world::parse_json(libraries).map_err(err)?;
        let raw = audio::link_libraries(&audio, &libraries)
            .map_err(err)?
            .to_string();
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
    /// Apply a project's `game.budgets` to the sample files bound after this.
    #[wasm_bindgen(js_name=limitSamples)]
    pub fn limit_samples(&mut self, budgets: &str) -> JsResult<()> {
        let budgets: world::Budgets = world::parse_json(budgets).map_err(err)?;
        let limits = budgets.resolve().map_err(err)?.assets;
        self.bank.limit_samples(limits).map_err(err)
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
        if !(1..=audio::MAX_BLOCK).contains(&frames) {
            return Err(err("expected a 1–4096 frame packet"));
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
/// tick. It also reports where the zones tied to an entity stand. It reads the
/// game and never changes it, so replays are unaffected.
#[wasm_bindgen]
pub struct SoundProbe {
    bank: Bank,
    probe: Option<audio::Probe>,
    rooms: Option<audio::RoomTracker>,
    tick: u32,
}

#[wasm_bindgen]
impl SoundProbe {
    /// Nothing unless the config has graphMix.spatial with occlusion enabled
    /// or a zone tied to an entity.
    pub fn open(config: &str) -> JsResult<Option<SoundProbe>> {
        let audio = world::parse_json(config).map_err(err)?;
        let bank = Bank::compile(&audio).map_err(err)?;
        let (probe, rooms) = (audio::Probe::live(&bank), audio::RoomTracker::new(bank.zones()));
        Ok((probe.is_some() || rooms.is_some()).then_some(Self { bank, probe, rooms, tick: 0 }))
    }
    /// The game went to another time by a load, a seek or a new run. The next
    /// `measure` then brings every sound of this run so far, so nothing that
    /// was followed before goes on.
    pub fn jump(&mut self) {
        self.probe = audio::Probe::live(&self.bank);
        self.rooms = audio::RoomTracker::new(self.bank.zones());
    }
    /// `sounds` is a JSON array of `{tick, voice?, packet}`: the sound packets
    /// since the last call, with the name the host gave each one-shot voice.
    /// Returns `[{voice, obstruction:[transmission, lowpass, portal
    /// transmission, portal lowpass]}]` for the stream, measured from the
    /// listener at `x, y, z`, a place in the game's current frame, against its
    /// colliders. With tied
    /// zones one more row holds `{rooms, cut, room}`: the poses for the stream,
    /// whether they belong to another level than before, then the strongest of these rooms
    /// at the listener as `{zone, send}`. `clock`
    /// is the tick the sounds are timed by, the game's own when omitted. A
    /// network peer passes its confirmed tick, since its predicted game can
    /// rewind.
    pub fn measure(&mut self, game: &super::Game, x: f32, y: f32, z: f32, sounds: &str, clock: Option<u32>) -> JsResult<String> {
        let state = &game.run.state;
        let tick = clock.unwrap_or(state.tick);
        if tick < self.tick {
            // A clock that ran back. Voices from the old timeline are gone.
            self.probe = audio::Probe::live(&self.bank)
        }
        self.tick = tick;
        // Sounds count from where the level opened, and so does all that is measured here.
        let shift = game.run.frame_shift();
        let eye = std::array::from_fn(|i| [x, y, z][i] - shift[i]);
        let mut out = vec![];
        if let Some(rooms) = self.rooms.as_mut().filter(|_| state.play.is_some()) {
            let poses = rooms.tick(&game.run, tick);
            let room = audio::room_send(&rooms.zones, &poses, eye);
            if let Some(probe) = &mut self.probe {
                probe.rooms(&poses)
            }
            out.push(serde_json::json!({"rooms":poses,"cut":rooms.shifted,"room":room.map(|(zone, send)| serde_json::json!({"zone":zone,"send":send}))}));
        }
        let Some(probe) = &mut self.probe else {
            return Ok(serde_json::Value::Array(out).to_string());
        };
        let rows: Vec<serde_json::Value> = world::parse_json(sounds).map_err(err)?;
        for row in &rows {
            // A packet this mixer would not play is not a voice to measure.
            let Ok(e) = serde_json::from_value::<audio::Trigger>(row["packet"].clone()) else {
                continue;
            };
            let at = row["tick"].as_u64().unwrap_or(u64::from(tick));
            let sample = at
                .saturating_mul(u64::from(audio::TICK))
                .saturating_add(u64::from(e.offset_samples));
            probe.observe(&self.bank, row["voice"].as_str(), &e, sample);
        }
        let now = u64::from(tick).saturating_mul(u64::from(audio::TICK));
        if let (Some(play), Some(stage)) = (state.play.as_ref(), game.run.nav.stage.as_ref()) {
            probe.frame(shift);
            probe.tick(now, eye, &play.physics, &stage.terrain).map_err(err)?;
        }
        out.extend(probe.drain(now).into_iter().map(|r| {
            serde_json::json!({"voice":r.voice,"obstruction":[r.transmission,r.lowpass,r.portal_transmission,r.portal_lowpass]})
        }));
        Ok(serde_json::Value::Array(out).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_jump_to_a_later_tick_forgets_the_sounds_of_the_run_it_left() {
        let source = "return {step(f){return {state:{}}}}";
        let project = json!({
            "game":{"schema":1,"id":"hall","name":"Hall","scene":"hall","seed":1,"tickLimit":4000,"rules":"main",
                "terrain":{"form":"flat","water":"dry"},"environment":{},"play":{"state":{},"physics":{}}},
            "scene":{"schema":1,"scene":"hall","entities":[
                {"id":"camera","name":"Eye","components":{"Transform":{"translation":[0,2,5]},"Camera":{"target":[0,1,0],"fov":50}}}]},
            "scripts":{"main":source}
        });
        let mut game = crate::Game::new(&project.to_string(), &world::cook_rules(source).unwrap()).unwrap();
        let tone = json!([{"id":"n","type":"oscillator","hz":330}]);
        let config = json!({"graphs":{"hum":{"continuous":true,"nodes":tone},"tick":{"duration":0.1,"nodes":tone}},
            "graphMix":{"spatial":{"occlusion":{"default":{"transmission":0.2,"lowpass":800}}}}});
        let mut probe = SoundProbe::open(&config.to_string()).unwrap().unwrap();
        let hum = |tick: u32, name: &str| json!({"tick":tick,"packet":{"cue":"hum","instance":name,"at":[3,1,0]}});
        let mut heard = |probe: &mut SoundProbe, ticks: u32, sounds: Value| {
            game.advance(ticks).unwrap();
            let rows = probe.measure(&game, 0., 1., 0., &sounds.to_string(), None).unwrap();
            let rows: Vec<Value> = serde_json::from_str(&rows).unwrap();
            rows.iter().map(|r| r["voice"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(heard(&mut probe, 4, json!([hum(3, "left")])), ["left"]);
        // The save holds far more short sounds than are followed at once.
        let mut past: Vec<Value> = (0..900)
            .map(|i| json!({"tick":10 + i,"voice":format!("v{i}"),"packet":{"cue":"tick","at":[3,1,0]}}))
            .collect();
        past.push(hum(990, "loaded"));
        probe.jump();
        assert_eq!(heard(&mut probe, 1000, Value::Array(past)), ["loaded"]);
    }
}
