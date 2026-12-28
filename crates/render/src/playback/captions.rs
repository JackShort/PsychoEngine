//! Caption timing for a captured interface. Native and browser previews
//! observe the same replay events, independently of physical audio output.
use crate::{Game, JsResult, err};
use serde_json::{Value, json};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
impl Game {
    /// A nonempty configuration starts a fresh capture after a seek.
    #[wasm_bindgen(js_name=captureCaption)]
    pub fn capture_caption(&mut self, config: &str) -> JsResult<String> {
        let mut track = if config.is_empty() {
            self.capture_captions
                .take()
                .ok_or_else(|| err("Caption capture is not configured"))?
        } else {
            let options: Value = world::parse_json(config).map_err(err)?;
            Box::new(Captions::new(super::mixer::audio_config(
                &options["base"],
                &options["overlay"],
            )))
        };
        track.listen(self).map_err(err)?;
        let answer = track.shown(self.tick()).to_string();
        self.capture_captions = Some(track);
        Ok(answer)
    }
}

/// The caption of each cue that the player's mixer would be given to play. It
/// lasts a number of ticks here, while the player's own runs on its clock.
pub struct Captions {
    config: Value,
    seen: usize,
    caption: Value,
    /// The named sound that it came with.
    sound: Option<String>,
    until: f64,
    last: HashMap<String, u32>,
}

impl Captions {
    pub fn new(config: Value) -> Self {
        Self {
            config,
            seen: 0,
            caption: json!(""),
            sound: None,
            until: 0.,
            last: HashMap::new(),
        }
    }
    pub fn restart(&mut self) {
        *self = Self::new(std::mem::take(&mut self.config));
    }
    pub fn shown(&self, tick: u32) -> Value {
        if f64::from(tick) < self.until {
            self.caption.clone()
        } else {
            json!("")
        }
    }
    pub fn listen(&mut self, game: &Game) -> Result<(), String> {
        let rows = &game.run.events;
        for row in &rows[self.seen.min(rows.len())..] {
            self.hear(&serde_json::to_value(row).map_err(|e| format!("Invalid event: {e}"))?);
        }
        self.seen = rows.len();
        Ok(())
    }
    fn hear(&mut self, event: &Value) {
        let kind = event["kind"].as_str().unwrap_or_default();
        let tick = event["tick"].as_u64().unwrap_or(0) as u32;
        let rule = &self.config["events"][kind];
        if kind != "audio" && !truthy(rule) {
            return;
        }
        if let Some(apart) = rule["minTicks"].as_f64() {
            if self
                .last
                .get(kind)
                .is_some_and(|&last| tick >= last && f64::from(tick - last) < apart)
            {
                return;
            }
            self.last.insert(kind.to_owned(), tick);
        }
        let detail = &event["detail"];
        let parsed = detail
            .as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let data = if kind == "audio" {
            parsed.as_ref().unwrap_or(detail)
        } else {
            rule
        };
        let sound = data["cursor"]["instance"].as_str();
        if data["action"] == "stop" && sound.is_some() && self.sound.as_deref() == sound {
            self.until = 0.;
        }
        if truthy(&data["cursor"]) && data["action"] != "play"
            || ["parameter", "stop", "move"]
                .iter()
                .any(|key| truthy(&data[*key]))
        {
            return;
        }
        let Some(cue) = data["cue"].as_str().map(|name| &self.config["cues"][name]) else {
            return;
        };
        if truthy(&cue["caption"]) {
            let ms = cue["captionMs"]
                .as_f64()
                .filter(|ms| *ms != 0.)
                .unwrap_or(2000.);
            self.caption = cue["caption"].clone();
            self.sound = sound.map(str::to_owned);
            self.until = f64::from(tick) + ms * 0.06;
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_follow_the_cues_that_the_mixer_would_play() {
        let config = json!({
            "cues":{"bell":{"caption":"A bell","captionMs":1000},"door":{"caption":"A door"},"hush":{},"line":{"caption":{"en":"Yes","de":"Ja"},"captionMs":5000}},
            "events":{"knock":{"cue":"door","minTicks":30},"wind":{"cue":"hush"}}
        });
        let mut captions = Captions::new(config);
        let audio = |tick: u32, detail: Value| json!({"kind":"audio","tick":tick,"detail":detail.to_string()});
        captions.hear(&audio(10, json!({"cue":"bell"})));
        assert_eq!(
            [10, 69, 70].map(|tick| captions.shown(tick)),
            ["A bell", "A bell", ""].map(Value::from)
        );
        // Changes to a sound that already plays say nothing.
        for detail in [
            json!({"cue":"door","stop":true}),
            json!({"cue":"door","move":[0,0,0]}),
            json!({"cue":"door","parameter":"gain"}),
            json!({"cue":"door","cursor":{"instance":"a"},"action":"seek"}),
            json!({"cue":"unknown"}),
        ] {
            captions.hear(&audio(11, detail));
        }
        assert_eq!(captions.shown(12), "A bell");
        captions.hear(&json!({"kind":"wind","tick":12}));
        captions.hear(&json!({"kind":"other","tick":12}));
        assert_eq!(captions.shown(12), "A bell");
        // A cue without a length shows for two seconds, and a rule keeps its distance.
        captions.hear(&json!({"kind":"knock","tick":20}));
        captions.hear(&json!({"kind":"knock","tick":40}));
        assert_eq!(
            [139, 140].map(|tick| captions.shown(tick)),
            ["A door", ""].map(Value::from)
        );
        captions.hear(&json!({"kind":"knock","tick":50}));
        assert_eq!(captions.shown(169), "A door");
        // A line in several languages stays whole, and ends with the voice that says it.
        captions.hear(&audio(
            200,
            json!({"cue":"line","action":"play","cursor":{"instance":"sequence.0"}}),
        ));
        assert_eq!(captions.shown(201), json!({"en":"Yes","de":"Ja"}));
        captions.hear(&audio(
            202,
            json!({"cue":"bell","action":"stop","cursor":{"instance":"other"}}),
        ));
        assert_eq!(captions.shown(203)["de"], "Ja");
        captions.hear(&audio(
            204,
            json!({"cue":"line","action":"stop","cursor":{"instance":"sequence.0"}}),
        ));
        assert_eq!(captions.shown(204), "");
        captions.restart();
        assert_eq!(captions.shown(0), "");
        captions.hear(&json!({"kind":"knock","tick":5}));
        assert_eq!(captions.shown(5), "A door");
    }
}
