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
        let audio = serde_json::from_str(config).map_err(err)?;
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
        let audio = serde_json::from_str(config).map_err(err)?;
        let libraries = serde_json::from_str(libraries).map_err(err)?;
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
        let request: Request = serde_json::from_str(schedule).map_err(err)?;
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
            let packet: Vec<audio::StreamEvent> = serde_json::from_str(events).map_err(err)?;
            self.stream.schedule(&packet).map_err(err)?;
        }
        self.stream.render(frames, buses).map_err(err)
    }
}
