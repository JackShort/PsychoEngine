//! Reversible changes to a live desk. File aliases never replace the shared
//! source. Graph triggers are diverted only after normal game event resolution.
use super::*;

pub(in super::super) struct AuditionRoute {
    pub(super) cue: String,
    pub(in super::super) pending: Vec<(Option<String>, Value, f64)>,
}

impl AuditionRoute {
    pub(in super::super) fn new(cue: &str) -> Self {
        Self {
            cue: cue.to_owned(),
            pending: vec![],
        }
    }
    pub(super) fn push(&mut self, cue: Option<&str>, event: &Value, when: f64) {
        self.pending
            .push((cue.map(str::to_owned), event.clone(), when));
    }
}

impl Mixer {
    pub(in super::super) fn silence_cue(&mut self, cue: &str) {
        self.with(|m, e| {
            let ids: Vec<_> = m
                .active
                .iter()
                .filter(|v| v.name == cue)
                .map(|v| v.id)
                .collect();
            m.instances.retain(|_, v| !ids.contains(v));
            for id in ids {
                m.stop_cursor(e, id);
            }
        });
    }

    pub(in super::super) fn replace_recording(
        &mut self,
        info: &mut Value,
        raw: &[u8],
    ) -> Result<(), String> {
        let cue = info["cue"]
            .as_str()
            .ok_or("Missing audition cue")?
            .to_owned();
        let id = info["preview"]
            .as_str()
            .ok_or("Missing preview identity")?
            .to_owned();
        let binding = &self.config["cues"][&cue];
        let prior = binding["file"]
            .as_str()
            .filter(|_| !binding["graph"].is_string())
            .ok_or("A WAV preview needs an existing WAV cue")?
            .to_owned();
        if self.files.contains_key(&id) || !source_id(&id) {
            return Err("Preview identity collision".into());
        }
        let limit = self.library.allowance();
        let left = self.files.values().fold(limit.decoded, |left, file| {
            left.saturating_sub(match file {
                Decoded::Clip(c) => c.channels * c.frames * 4,
                Decoded::Stream(s) => s.window,
            })
        });
        if raw.len() > limit.file.min(left) {
            return Err("Preview source exceeds decode budget".into());
        }
        let clip = decode_pcm(raw, left, limit.seconds)?;
        let pcm = &info["pcm"];
        if pcm["frames"].as_u64() != Some(clip.frames as u64)
            || pcm["channels"].as_u64() != Some(clip.channels as u64)
            || pcm["sampleRate"].as_f64() != Some(clip.rate)
        {
            return Err("Preview source clock mismatch".into());
        }
        info["prior"] = prior.into();
        info["decodedFrames"] = clip.frames.into();
        info["rate"] = clip.rate.into();
        self.silence_cue(&cue);
        self.config["cues"][&cue]["file"] = id.clone().into();
        self.files.insert(id, Decoded::Clip(Arc::new(clip)));
        Ok(())
    }

    pub(in super::super) fn restore_recording(&mut self, info: &Value) {
        let cue = info["cue"].as_str().unwrap_or_default();
        self.silence_cue(cue);
        self.config["cues"][cue]["file"] = info["prior"].clone();
        if let Some(id) = info["preview"].as_str() {
            self.files.remove(id);
        }
    }

    /// Source duration after cue pitch, for source-rate repetitions.
    pub(in super::super) fn audition_duration(&self, row: &Value) -> Result<Option<f64>, String> {
        let cue = row["cue"].as_str().ok_or("Missing audition cue")?;
        if let Some(g) = &self.graphs {
            if g.binding(cue).is_some() {
                if g.is_live(cue) && row["instance"].as_str().is_none_or(str::is_empty) {
                    return Err("Continuous DSP needs a stable instance".into());
                }
                return Ok(None);
            }
        }
        let def = self.config["cues"]
            .get(cue)
            .ok_or_else(|| format!("Unknown cue {cue}"))?;
        let Some(id) = def["file"].as_str() else {
            return Ok(None);
        };
        let source = self.files.get(id).ok_or("Cue is not decoded")?;
        let pitch = clamp(
            row["pitch"].as_f64().unwrap_or(1.) * def["pitch"].as_f64().unwrap_or(1.),
            0.22,
            4.,
        );
        Ok(Some(source.duration() / pitch))
    }

    pub(in super::super) fn audition_send(
        &mut self,
        id: Option<&str>,
        row: &Value,
        when: f64,
    ) -> Option<f64> {
        self.with(|m, e| {
            let Some(cue) = id else {
                m.graph_play(e, None, row, when, false);
                return Some(when);
            };
            let before = m.counters.scheduled;
            m.play_at(e, cue, row, when);
            if before == m.counters.scheduled {
                return None;
            }
            Some(
                m.history
                    .back()
                    .and_then(|r| r["time"].as_f64())
                    .unwrap_or(when),
            )
        })
    }
}
