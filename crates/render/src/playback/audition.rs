//! Development controls for the actual game mixer. Device sample numbers
//! stay separate from the mixer's cursor, which is ahead by queued packets.
use super::super::fault;
use super::*;

pub(super) struct Preview {
    owner: String,
    info: Value,
    /// A graph owns just its temporary bank and sources. WAV replacements
    /// instead use a single private alias in the original recording table.
    guest: Option<(Mixer, Booth)>,
    origin: f64,
}

impl Preview {
    pub(super) fn booth(&mut self) -> Option<&mut Booth> {
        self.guest.as_mut().map(|(_, booth)| booth)
    }

    pub(super) fn report(&mut self, out: &mut Value) {
        out["preview"] = self.info.clone();
        if let Some((mix, booth)) = &mut self.guest {
            booth.report();
            let mut report = mix.inspect("running");
            out["previewStream"] = report["graphs"]["continuous"].take();
        }
    }

    pub(super) fn follow(
        &mut self,
        parent: &mut Mixer,
        command: &Value,
        paused: bool,
        reset: bool,
    ) {
        let Some((mix, booth)) = &mut self.guest else {
            return;
        };
        match command["op"].as_str() {
            Some("state") => {
                let mut state = command["state"].clone();
                if let Some(obj) = state.as_object_mut() {
                    obj.remove("soundCursors");
                }
                mix.state(
                    parent.tick,
                    &state,
                    &[],
                    command["jump"] == true,
                    &command["acoustics"],
                );
            }
            Some("scene") if !paused && reset => {
                mix.scene(command["phase"].as_str().unwrap_or("menu"), parent.tick);
            }
            Some("suspend") if !paused => mix.suspend(),
            Some("resume") if !paused => mix.resume(),
            _ => {}
        }
        if mix.prefs.0 != parent.prefs.0 {
            mix.prefs = parent.prefs.clone();
            mix.settings();
        }
        if let Some(route) = &mut parent.route {
            for (id, event, when) in route.pending.drain(..) {
                mix.audition_send(id.as_deref(), &event, (when - self.origin).max(0.));
            }
        }
        mix.captions.clear();
        booth.take();
    }
}

fn graph(
    config: &Value,
    v: &Value,
    info: &mut Value,
    raw: &[u8],
    rate: usize,
    budgets: &Value,
) -> Result<(Mixer, Booth), String> {
    let cue = info["cue"]
        .as_str()
        .ok_or("Missing audition cue")?
        .to_owned();
    let prior = config["cues"][&cue]["graph"]
        .as_str()
        .or_else(|| config["graphs"].get(&cue).map(|_| cue.as_str()))
        .ok_or("A graph preview needs an existing graph cue")?;
    let id = info["graph"].as_str().ok_or("Missing graph identity")?;
    let bank = &v["bank"];
    if bank["cues"][&cue]["graph"] != id || !bank["graphs"][id].is_object() {
        return Err("Preview graph binding mismatch".into());
    }
    let continuous = bank["graphs"][id]["continuous"] == true;
    if continuous {
        for (k, param) in bank["parameters"].as_object().into_iter().flatten() {
            let live = &config["parameters"][k];
            if live.is_null() || live["min"] != param["min"] || live["max"] != param["max"] {
                return Err("Preview parameters require matching live declarations".into());
            }
        }
    }
    let mut player =
        SoundPlayer::new(&json!({"base":bank,"rate":rate,"budgets":budgets}).to_string())
            .map_err(fault)?;
    for row in v["files"].as_array().into_iter().flatten() {
        let key = row["file"].as_str().ok_or("Invalid sample")?;
        let offset = row["offset"]
            .as_u64()
            .and_then(|x| usize::try_from(x).ok())
            .ok_or("Invalid sample offset")?;
        let n = row["bytes"]
            .as_u64()
            .and_then(|x| usize::try_from(x).ok())
            .ok_or("Invalid sample size")?;
        let payload = raw
            .get(offset..offset.saturating_add(n))
            .ok_or("Incomplete sample")?;
        player.bind(key, payload).map_err(fault)?;
    }
    player.begin().map_err(fault)?;
    let live = player.live.take().ok_or("Preview mixer failed to start")?;
    info["prior"] = prior.into();
    info["continuous"] = continuous.into();
    info["appliesTo"] = "new cue starts".into();
    Ok(live)
}

fn queue(
    parent: &Mixer,
    preview: Option<&Preview>,
    v: &Value,
    frames: u64,
    rate: u64,
) -> Result<Vec<(u64, Value)>, String> {
    let mut queue = Vec::new();
    let guest = preview.and_then(|p| p.guest.as_ref());
    let active = |m: &Mixer| {
        m.config["graphs"]
            .as_object()
            .is_some_and(|g| g.values().any(|v| v["continuous"] == true))
            || m.config["graphMix"]["spatial"] == true
    };
    for spec in v["events"].as_array().ok_or("Expected audition events")? {
        let mut row = spec.clone();
        let o = row.as_object_mut().ok_or("Invalid audition event")?;
        let offset = o
            .remove("offset")
            .map_or(Some(0), |x| x.as_u64())
            .ok_or("Invalid trigger offset")?;
        let repeat = o
            .remove("repeat")
            .map_or(Some(1), |x| x.as_u64())
            .filter(|n| (1..=8).contains(n))
            .ok_or("Invalid repeat count")?;
        let duration = if row["cue"].is_string() {
            let mix = preview
                .filter(|p| p.info["cue"] == row["cue"])
                .and(guest)
                .map_or(parent, |(m, _)| m);
            mix.audition_duration(&row)?
        } else {
            let p = row["parameter"].as_str();
            if let Some(k) = p {
                let def = &parent.config["parameters"][k];
                if def.is_null()
                    || row["value"].as_f64().is_none_or(|x| {
                        x < def["min"].as_f64().unwrap_or(0.)
                            || x > def["max"].as_f64().unwrap_or(1.)
                    })
                {
                    return Err("Missing or out-of-range stream parameter".into());
                }
            } else if !row["stop"].is_string() {
                return Err("Invalid control".into());
            }
            if !active(parent) && !guest.is_some_and(|(m, _)| active(m)) {
                return Err("Continuous DSP is not active".into());
            }
            None
        };
        if repeat > 1 && duration.is_none() {
            return Err("Repeat requires a recorded WAV cue".into());
        }
        for k in 0..repeat {
            let at = offset.saturating_add(
                (k as f64 * duration.unwrap_or_default() * rate as f64).round() as u64,
            );
            if at >= frames || queue.len() >= 1024 {
                return Err("Expanded triggers exceed interval or event limit".into());
            }
            queue.push((at, row.clone()));
        }
    }
    queue.sort_by_key(|(at, _)| *at);
    Ok(queue)
}

impl SoundPlayer {
    fn audition_inner(&mut self, v: &Value, raw: &[u8]) -> Result<Value, String> {
        let (mix, booth) = self.live.as_mut().ok_or("Sound player is not ready")?;
        let op = v["op"].as_str().ok_or("Missing operation")?;
        if self.film.is_some() || self.clip.is_some() {
            return Err("Film transport is offline".into());
        }
        if op == "restore" || op == "detach" {
            let owned = self.preview.as_ref().filter(|p| p.owner == v["attachment"]);
            let Some(p) = owned else {
                if op == "detach" {
                    return Ok(Value::Null);
                }
                return Err("This attachment does not own an active audition".into());
            };
            if op == "restore" && p.info["preview"] != v["preview"] {
                return Err("Preview ID has changed".into());
            }
            if p.guest.is_some() {
                mix.route = None;
            } else {
                mix.restore_recording(&p.info);
            }
            let info = p.info.clone();
            self.preview = None;
            booth.take();
            return Ok(info);
        }
        if op == "preview" {
            if self.preview.is_some() {
                return Err("Restore the active audition before replacing another cue".into());
            }
            let owner = v["attachment"]
                .as_str()
                .filter(|x| !x.is_empty())
                .ok_or("Missing attachment")?
                .to_owned();
            let mut info = v["candidate"].clone();
            if raw.is_empty()
                || raw.len() > 128 * 1024 * 1024
                || info["bytes"].as_u64() != Some(raw.len() as u64)
            {
                return Err("Invalid preview size".into());
            }
            let cue = info["cue"]
                .as_str()
                .filter(|x| mixer::source_id(x))
                .ok_or("Missing audition cue")?
                .to_owned();
            let guest = match info["kind"].as_str() {
                Some("graph") => {
                    let (mut m, mut b) = graph(
                        &mix.config,
                        v,
                        &mut info,
                        raw,
                        self.rate,
                        &self.options["budgets"],
                    )?;
                    m.prefs = mix.prefs.clone();
                    m.scene(&self.phase, mix.tick);
                    m.state(
                        mix.tick,
                        &json!({"camera":mix.camera}),
                        &[],
                        false,
                        &Value::Null,
                    );
                    b.take();
                    mix.silence_cue(&cue);
                    mix.route = Some(mixer::AuditionRoute::new(&cue));
                    Some((m, b))
                }
                Some("wav") => {
                    mix.replace_recording(&mut info, raw)?;
                    None
                }
                _ => return Err("Unsupported preview type".into()),
            };
            self.preview = Some(Preview {
                owner,
                info: info.clone(),
                guest,
                origin: booth.engine.frame as f64 / self.rate as f64,
            });
            booth.take();
            return Ok(info);
        }
        if op != "schedule" {
            return Err("Unknown audition operation".into());
        }
        let rate = self.rate as u64;
        let now = v["now"].as_u64().unwrap_or_default();
        let device = v["device"].as_u64().unwrap_or(now);
        let queued = v["queued"].as_u64().unwrap_or_default();
        let horizon = device.checked_add(queued).ok_or("Invalid output clock")?;
        let frames = v["frames"].as_u64().unwrap_or(rate * 8);
        let start = v["start"].as_u64().unwrap_or_else(|| {
            now.saturating_add(rate / 20)
                .max(horizon.saturating_add(rate / 100))
        });
        if frames == 0
            || frames > rate.max(48000) * 600
            || start.saturating_add(frames) > now.saturating_add(rate.max(48000) * 660)
        {
            return Err("Invalid game audio interval".into());
        }
        let rows = queue(mix, self.preview.as_ref(), v, frames, rate)?;
        if rows.first().is_some_and(|(at, _)| {
            self.paused.is_some()
                || start.saturating_add(*at)
                    < (now.saturating_add((15 * rate).div_ceil(1000)))
                        .max(horizon.saturating_add(rate.div_ceil(500)))
        }) {
            return Ok(
                json!({"unavailable":"Earliest trigger needs 15 ms lead and must follow queued device samples"}),
            );
        }
        booth.report();
        if let Some(b) = self.preview.as_mut().and_then(Preview::booth) {
            b.report();
        }
        let mut scheduled = Vec::with_capacity(rows.len());
        for (offset, mut row) in rows {
            let sample = start + offset;
            let wait = sample - horizon;
            let cue = row["cue"].as_str();
            let to_guest = cue.is_some()
                && self
                    .preview
                    .as_ref()
                    .is_some_and(|p| p.guest.is_some() && p.info["cue"] == row["cue"]);
            let dispatch = |m: &mut Mixer, b: &mut Booth| {
                let base = b.engine.frame;
                let t = (base + wait) as f64 / rate as f64;
                let when = m.audition_send(cue, &row, t);
                b.take();
                when.map(|w| {
                    horizon.saturating_add(((w * rate as f64).round() as u64).saturating_sub(base))
                })
            };
            let began = if to_guest {
                let (other, b) = self
                    .preview
                    .as_mut()
                    .and_then(|p| p.guest.as_mut())
                    .ok_or("Missing preview")?;
                dispatch(other, b)
            } else {
                let time = dispatch(mix, booth);
                if cue.is_none() {
                    if let Some(p) = &mut self.preview {
                        p.follow(mix, &Value::Null, false, false);
                    }
                }
                time
            };
            row["offset"] = offset.into();
            row["sample"] = sample.into();
            row["accepted"] = began.is_some().into();
            row["scheduledSample"] = json!(began);
            scheduled.push(row);
        }
        Ok(json!({"scheduled":scheduled,"captions":std::mem::take(&mut mix.captions)}))
    }
}

#[wasm_bindgen]
impl SoundPlayer {
    /// Authenticated development host only. The bytes come from the attached
    /// revision and contain no paths or executable code.
    pub fn audition(&mut self, text: &str, raw: &[u8]) -> JsResult<String> {
        let v = world::parse_json(text).map_err(err)?;
        self.audition_inner(&v, raw)
            .map(|r| r.to_string())
            .map_err(err)
    }
}
