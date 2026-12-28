//! The same sound desk and software mixer for a device that asks for PCM in packets.
//! The caller owns the hardware, verified file transfer and delivery of output buffers.
use super::{
    desk::{self, Booth},
    engine::Engine,
    film::{self, Film},
    mixer::{self, Library, Mixer, Prefs},
};
use crate::{JsResult, err};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use wasm_bindgen::prelude::*;

#[path = "audition.rs"]
mod audition;
#[path = "capture.rs"]
mod capture;

#[wasm_bindgen]
pub struct SoundPlayer {
    config: Value,
    options: Value,
    reads: BTreeMap<String, u64>,
    samples: BTreeMap<String, Vec<u8>>,
    live: Option<(Mixer, Booth)>,
    rate: usize,
    spare: usize,
    missed: u32,
    frame: u64,
    reset: bool,
    phase: String,
    paused: Option<u32>,
    pending: Option<Value>,
    film: Option<Film>,
    clip: Option<capture::Clip>,
    preview: Option<audition::Preview>,
}

fn budget(value: &Value, name: &str) -> u64 {
    value[name].as_u64().unwrap_or(u64::MAX)
}

/// Only files from the validated plan may get to the transport. Graph samples and
/// file voices share a retrieval even when both refer to the same audio asset.
fn requested(config: &Value, options: &Value) -> Result<BTreeMap<String, u64>, String> {
    let limits = &options["limits"];
    let mut names = BTreeSet::new();
    // Apply admission in plan order, before sorting and requesting I/O.
    // Mixer::preload records the number of refused entries.
    let admitted = budget(limits, "files");
    let music = std::iter::once(&config["music"]);
    let ambient = config["ambient"]
        .as_array()
        .map(|v| v.as_slice())
        .unwrap_or_else(|| std::slice::from_ref(&config["ambient"]));
    for v in music.chain(ambient).chain(
        config["cues"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values()),
    ) {
        if let Some(id) = v["file"].as_str() {
            if !mixer::source_id(id) {
                return Err("Invalid audio asset identity".into());
            }
            if (names.len() as u64) < admitted {
                names.insert(id.to_owned());
            }
        }
    }
    let max = budget(limits, "fileBytes").max(budget(limits, "streamFileBytes"));
    let mut files: BTreeMap<_, _> = names.into_iter().map(|id| (id, max)).collect();
    if config["graphs"].as_object().is_some_and(|g| !g.is_empty()) {
        let mut bank = crate::audio::SoundBank::new(&config.to_string()).map_err(super::fault)?;
        if !options["budgets"].is_null() {
            bank.limit_samples(&options["budgets"].to_string())
                .map_err(super::fault)?;
        }
        let plan: Value = serde_json::from_str(&bank.inspect()).map_err(|e| e.to_string())?;
        let lim = &plan["samples"]["limits"];
        let max = budget(lim, "bytes")
            .min(budget(lim, "fileBytes"))
            .max(budget(lim, "streamBytes").min(budget(lim, "streamFileBytes")));
        for id in plan["samples"]["files"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
        {
            if !mixer::source_id(id) {
                return Err("Invalid audio asset identity".into());
            }
            files
                .entry(id.clone())
                .and_modify(|v| *v = (*v).min(max))
                .or_insert(max);
        }
    }
    Ok(files)
}

#[wasm_bindgen]
impl SoundPlayer {
    /// Resolve localized captions in the same player as their cue assignment.
    pub fn words(text: &str, lang: &str) -> JsResult<String> {
        let caption: world::caption::Caption = world::parse_json(text).map_err(err)?;
        Ok(caption.read(lang).to_owned())
    }
    #[wasm_bindgen(constructor)]
    pub fn new(text: &str) -> JsResult<SoundPlayer> {
        let mut options: Value = world::parse_json(text).map_err(err)?;
        let rate = options["rate"].as_u64().unwrap_or(48000);
        if !(8000..=192000).contains(&rate) {
            return Err(err("Invalid device sample rate"));
        }
        let mut config = mixer::audio_config(&options["base"], &options["overlay"]);
        if let Some(effects) = options["effects"].as_object() {
            for (name, def) in effects {
                if let Some(cue) = def["cue"].as_str().filter(|s| !s.is_empty()) {
                    config["events"][name]["cue"] = Value::String(cue.to_owned());
                }
            }
        }
        let film = if options["film"].is_null() {
            None
        } else {
            let data = options["film"].take();
            film::overlay(&mut config, &data);
            Some(Film::new(&data, &config, rate).map_err(err)?)
        };
        let clip = if options["clip"].is_null() {
            None
        } else {
            Some(capture::Clip::new(&options["clip"], rate, film.is_some())?)
        };
        let reads = requested(&config, &options).map_err(err)?;
        Ok(Self {
            config,
            options,
            reads,
            samples: BTreeMap::new(),
            live: None,
            rate: rate as usize,
            spare: 128,
            missed: 0,
            frame: 0,
            reset: false,
            phase: String::new(),
            paused: None,
            pending: None,
            preview: None,
            clip,
            film,
        })
    }
    pub fn requests(&self) -> String {
        self.reads
            .iter()
            .map(|(id, limit)| json!({"id": id,"limit": (*limit).min(9_007_199_254_740_991)}))
            .collect::<Value>()
            .to_string()
    }
    pub fn bind(&mut self, id: &str, data: &[u8]) -> JsResult<()> {
        let max = self
            .reads
            .get(id)
            .ok_or_else(|| err("Unrequested recording"))?;
        if data.is_empty() || data.len() as u64 > *max {
            return Err(err("Audio budget exceeded or empty recording (check game.budgets.assets)"));
        }
        // Each requested identity may be supplied only once, including
        // when a graph and a direct cue reference the same asset.
        match self.samples.entry(format!("audio/{id}.wav")) {
            std::collections::btree_map::Entry::Vacant(slot) => { slot.insert(data.to_vec()); }
            std::collections::btree_map::Entry::Occupied(_) => return Err(err("Recording already delivered")),
        }
        Ok(())
    }
    /// Begin once the loader has delivered the requested audio. Missing files
    /// produce the same per-file errors as a native missing device recording.
    pub fn begin(&mut self) -> JsResult<String> {
        if self.live.is_some() {
            return Err(err("Audio already started"));
        }
        let library = Library::resident(
            std::mem::take(&mut self.samples),
            self.options["limits"].take(),
        );
        let reverb = mixer::clamp(self.config["reverb"].as_f64().unwrap_or(0.19), 0., 1.);
        let (desk, mut booth) = desk::open(Engine::new(self.rate as f64, reverb as f32));
        let mut mix = Mixer::new(
            self.config.take(),
            self.options["prefs"].take(),
            desk,
            library,
            &self.options["budgets"],
        );
        mix.preload();
        // Allow both a worker (synchronous prepare) and a threaded native loader.
        if let Some(film) = &self.film {
            mix.wait_ready().map_err(err)?;
            film.begin(&mut mix);
        } else if let Some(clip) = &mut self.clip {
            mix.wait_ready().map_err(err)?;
            clip.begin(&mut mix)?;
        } else {
            mix.finish_loading().map_err(err)?;
        }
        booth.take();
        let probe = mix.take_occlusion();
        self.live = Some((mix, booth));
        self.reads.clear();
        Ok(json!({"probe":probe}).to_string())
    }
    pub fn control(&mut self, text: &str) -> JsResult<String> {
        let v: Value = world::parse_json(text).map_err(err)?;
        let (mix, booth) = self
            .live
            .as_mut()
            .ok_or_else(|| err("Sound player is not ready"))?;
        let tick = v["tick"]
            .as_u64()
            .and_then(|t| u32::try_from(t).ok())
            .unwrap_or(mix.tick);
        let op = v["op"].as_str().unwrap_or_default();
        if let Some(film) = &self.film {
            return if op == "film" { Ok(film.packet()) } else { Err(err("Film transport is offline")) };
        }
        if let Some(clip) = &self.clip {
            return if op == "clip" { Ok(clip.status()) } else { Err(err("Game capture is offline")) };
        }
        let was_paused = self.paused.is_some();
        let jumping = op == "state" && v["jump"] == true;
        let phase = v["phase"].as_str().unwrap_or("menu");
        // Hold the device cursor, including pending starts, effects and resampler
        // history. A seek or new run still owns a fresh timeline.
        let holding = op == "scene" && phase == "paused" && mix.playing();
        let continuing = op == "scene" && self.paused == Some(tick) && phase == self.phase && tick != 0;
        if was_paused && jumping {
            // Prime the new timeline in silence. A later scene signal releases it.
            self.paused = Some(0);
        }
        if was_paused && !holding && op == "scene" {
            self.paused = None;
            if let Some(prefs) = self.pending.take().filter(|p| *p != mix.prefs.0) {
                mix.prefs = Prefs(prefs);
                mix.settings();
                self.reset = true;
            }
        }
        match op {
            "scene" if holding => self.paused = Some(tick),
            "scene" if continuing => {}
            "scene" => {
                mix.scene(phase, tick);
                self.phase = phase.to_owned();
                self.reset = true;
            }
            "settings" if was_paused => self.pending = Some(v["prefs"].clone()),
            "suspend" | "resume" if was_paused => {}
            "settings" => {
                mix.prefs = Prefs(v["prefs"].clone());
                mix.settings();
                self.reset = !mix.prefs.sound();
            }
            "play" => mix.play(v["cue"].as_str().unwrap_or(""), &v["event"]),
            "suspend" => {
                mix.suspend();
                self.reset = true;
            }
            "resume" => mix.resume(),
            "state" => {
                let jump = v["jump"] == true;
                let events = v["events"].as_array().map_or(&[][..], Vec::as_slice);
                mix.state(tick, &v["state"], events, jump, &v["acoustics"]);
                self.reset |= jump;
            }
            _ => return Err(err("Invalid sound player command")),
        }
        if let Some(preview) = &mut self.preview {
            preview.follow(mix, &v, self.paused.is_some(), self.reset);
        }
        booth.take();
        if self.reset && phase != "result" {
            booth.engine.clear_output();
        }
        let paused = self.paused.is_some();
        if mix.captions.is_empty() && !self.reset && paused == was_paused {
            return Ok(String::new());
        }
        let mut reply = json!({"captions":std::mem::take(&mut mix.captions),"flush":std::mem::take(&mut self.reset)});
        if paused != was_paused {
            reply["hold"] = paused.into();
        }
        Ok(reply.to_string())
    }
    /// AudioWorklet messages report the number of frames accepted by the
    /// device. The mixer owns block sizing, back pressure and underrun recovery.
    #[wasm_bindgen(js_name=packetSize)]
    pub fn packet_size(&mut self, queued: u32, missed: u32) -> u32 {
        if self.paused.is_some() || self.clip.is_some() {
            return 0;
        }
        if missed > self.missed {
            self.spare = (self.spare + 128).min(self.rate / 12);
        }
        self.missed = missed;
        let desired = (self.rate / 40 + self.spare).max(256).min(self.rate - 128);
        let owed = desired.saturating_sub(queued as usize);
        if owed < 128 {
            0
        } else {
            (owed.div_ceil(128).min(4) * 128) as u32
        }
    }
    pub fn render(&mut self, frames: u32) -> JsResult<Vec<f32>> {
        self.packet(frames, false)
    }
    /// Same output, followed by one post-fader dry stereo pair per game bus.
    #[wasm_bindgen(js_name=renderTap)]
    pub fn render_tap(&mut self, frames: u32) -> JsResult<Vec<f32>> {
        self.packet(frames, true)
    }
    fn packet(&mut self, frames: u32, taps: bool) -> JsResult<Vec<f32>> {
        if self.clip.is_some() {
            return Err(err("Game capture requires a replay tick"));
        }
        if frames > 8192 || (taps && self.film.is_some()) {
            return Err(err("Audio device packet too large"));
        }
        let (mix, booth) = self
            .live
            .as_mut()
            .ok_or_else(|| err("Sound player is not ready"))?;
        let channels = if taps { 2 + 2 * super::engine::BUSES.len() } else { 2 };
        let mut out = vec![0.; frames as usize * channels];
        if let Some(film) = &mut self.film {
            film.render(mix, booth, &mut out).map_err(err)?;
        } else if self.paused.is_none() {
            let guest = self.preview.as_mut().and_then(audition::Preview::booth);
            booth.packet(&mut out, channels, taps, guest);
        }
        self.frame += frames as u64;
        Ok(out)
    }
    pub fn inspect(&mut self) -> String {
        let Some((mix, booth)) = self.live.as_mut() else {
            return "{}".into();
        };
        booth.report();
        let mut value = mix.inspect("running");
        value["listener"] = mix.camera.clone().unwrap_or(Value::Null);
        value["tapBuses"] = std::iter::once("master").chain(super::engine::BUSES).collect();
        value["tick"] = mix.tick.into();
        value["phase"] = if self.paused.is_some() { "paused" } else { &self.phase }.into();
        if let Some(preview) = &mut self.preview {
            preview.report(&mut value);
        }
        if let Some(film) = &self.film {
            value["film"] = film.summary(mix);
        }
        if let Some(clip) = &self.clip {
            value["clip"] = clip.report(mix);
        }
        value["frames"] = self.frame.into();
        value["underruns"] = self.missed.into();
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone() -> SoundPlayer {
        let mut live =
            SoundPlayer::new(r#"{"base":{"cues":{"a":{"preset":"ping"}}},"rate":48000}"#).unwrap();
        live.begin().unwrap();
        live.control(r#"{"op":"scene","phase":"playing","tick":0}"#)
            .unwrap();
        live.control(r#"{"op":"play","cue":"a"}"#).unwrap();
        live
    }
    #[test]
    fn packet_boundaries_never_change_voice_placement() {
        let mut a = tone();
        let mut b = tone();
        let all = a.render(4096).unwrap();
        let many: Vec<f32> = (0..32).flat_map(|_| b.render(128).unwrap()).collect();
        assert!(all.iter().any(|x| x.abs() > 0.001));
        assert_eq!(all, many);
        assert_eq!(a.packet_size(2048, 0), 0);
        assert!(a.packet_size(1280, 1) > 0);
        assert!(b.render(8193).is_err());
    }
    #[test]
    fn captions_prefer_locale_then_language_then_english() {
        let text = r#"{"es-ES":"alto","es":"espera","en":"stop"}"#;
        assert_eq!(SoundPlayer::words(text, "es-ES").unwrap(), "alto");
        assert_eq!(SoundPlayer::words(text, "es-MX").unwrap(), "espera");
        assert_eq!(SoundPlayer::words(text, "ja").unwrap(), "stop");
    }
    #[test]
    fn transfer_limits_survive_a_narrow_address_space() {
        let cap = 1_u64 << 40;
        for n in [0, 1, cap] {
            let mut p = SoundPlayer::new(
                &json!({
                    "base":{"music":{"file":"a"}},
                    "limits":{"files":1,"fileBytes":0,"streamFileBytes":n}
                })
                .to_string(),
            )
            .unwrap();
            let request: Value = serde_json::from_str(&p.requests()).unwrap();
            assert_eq!(request[0]["limit"].as_u64(), Some(n));
            assert_eq!(p.bind("a", &[1]).is_ok(), n > 0);
        }
    }
    #[test]
    fn the_export_decides_what_can_be_read_before_host_io() {
        let mut p = SoundPlayer::new(r#"{"base":{"music":{"file":"a"},"ambient":[{"file":"a"}],"cues":{"click":{"file":"b"}}},"limits":{"files":2,"fileBytes":8,"streamFileBytes":10}}"#).unwrap();
        assert_eq!(
            p.requests(),
            r#"[{"id":"a","limit":10},{"id":"b","limit":10}]"#
        );
        assert!(p.bind("c", &[1]).is_err());
        assert!(p.bind("a", &[1; 11]).is_err());
        assert!(p.bind("a", &[1; 8]).is_ok());
    }
}
