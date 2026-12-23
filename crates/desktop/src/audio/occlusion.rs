//! Live occlusion under graphMix.spatial, as class `Occlusion` in
//! `web/audio-graphs.mjs`. It runs beside the game: `SoundProbe` reads the
//! game's colliders and never changes the game, so replays and digests are
//! unaffected. The rows it returns only move the stream's filters.
use render::{Game, SoundProbe};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

pub struct Occlusion {
    probe: Option<SoundProbe>,
    voices: u64,
    /// Game events that play.audio.events maps to a cue, spaced as the
    /// mixer spaces them, so a mapping with `at` is measured too.
    mapped: Map<String, Value>,
    last_cue: HashMap<String, i64>,
    pub error: Option<String>,
}

fn truthy(v: &Value) -> bool {
    !(v.is_null() || *v == false || *v == 0 || *v == "")
}

impl Occlusion {
    /// `config` is the mixer's linked sound config. Nothing when it has no
    /// occlusion, and sound goes on without it when the probe cannot open.
    pub fn open(config: &str) -> Option<Self> {
        let probe = SoundProbe::open(config).ok()??;
        let mapped = serde_json::from_str::<Value>(config).ok().and_then(|c| c["events"].as_object().cloned()).unwrap_or_default();
        Some(Self { probe: Some(probe), voices: 0, mapped, last_cue: HashMap::new(), error: None })
    }
    /// The game went to another time, and the next batch holds every event of
    /// this run so far. See `Mixer::jump`.
    pub fn jump(&mut self) {
        self.last_cue.clear();
        if let Some(probe) = &mut self.probe {
            probe.jump()
        }
    }
    /// Name each positional sound in this batch of game events (`voice`,
    /// which the mixer passes on to the stream), so a sound that restarts is
    /// told apart from its own release. Then measure the voices still playing from the listener's eye. Returns the rows for
    /// `Mixer::events`.
    pub fn measure(&mut self, game: &Game, eye: Option<[f64; 3]>, events: &mut [Value]) -> Option<Value> {
        let (Some(probe), Some(eye)) = (&mut self.probe, eye) else {
            return None;
        };
        let mut sounds = vec![];
        for e in events.iter_mut() {
            let kind = e["kind"].as_str().unwrap_or_default().to_string();
            let mapping = if kind != "audio" { self.mapped.get(&kind) } else { None };
            if kind != "audio" && mapping.is_none() {
                continue;
            }
            let packet = match mapping {
                Some(mapping) => {
                    let Some(rest) = mapping.as_object() else {
                        continue;
                    };
                    if let Some(min) = rest.get("minTicks").and_then(Value::as_f64) {
                        let tick = e["tick"].as_i64().unwrap_or(0);
                        let last = self.last_cue.get(&kind).copied();
                        if last.is_some_and(|last| tick >= last && ((tick - last) as f64) < min) {
                            continue;
                        }
                        self.last_cue.insert(kind.clone(), tick);
                    }
                    let mut rest = rest.clone();
                    rest.remove("minTicks");
                    Value::Object(rest)
                }
                None => match &e["detail"] {
                    Value::String(text) => match serde_json::from_str::<Value>(text) {
                        Ok(v) => v,
                        Err(_) => continue,
                    },
                    other => other.clone(),
                },
            };
            if !packet.is_object() || truthy(&packet["cursor"]) {
                continue;
            }
            if truthy(&packet["cue"]) && truthy(&packet["at"]) {
                e["voice"] = json!(format!("v{}", self.voices));
                self.voices += 1;
            }
            let mut sound = json!({"tick":e["tick"],"packet":packet});
            if let Some(voice) = e.get("voice") {
                sound["voice"] = voice.clone();
            }
            sounds.push(sound);
        }
        let [x, y, z] = eye.map(|v| v as f32);
        match probe.measure(game, x, y, z, &Value::Array(sounds).to_string(), None) {
            Ok(rows) => serde_json::from_str(&rows).ok(),
            Err(reason) => {
                // Sound goes on without occlusion.
                self.error = Some(reason);
                self.probe = None;
                None
            }
        }
    }
}
