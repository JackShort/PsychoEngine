//! Occlusion for film under graphMix.spatial. The take is replayed once more
//! and each cut is measured against its own source ticks, from the listener's
//! eye, with the same probe as audio.render. The mixer only receives rows.
use super::*;
use world::audio::{Acoustic, Bank, Probe, Request, TICK, Trigger};

// Fields a mix event shares with a game sound packet.
const PACKET: [&str; 14] = ["cue", "instance", "stop", "parameter", "value", "gain", "pitch",
    "range", "priority", "bus", "at", "velocity", "spatial", "move"];
const ROWS: usize = 32768;

/// The bank of the browser's film mixer: the game's play.audio under the
/// sequence's audio, with cues and graphs merged by name as soundtrack() does.
fn bank(p: &Project, film: &Value) -> Result<Option<Bank>> {
    let base = p.game.play.as_ref().map_or(&Value::Null, |v| &v.audio);
    let mut config = base.as_object().cloned().unwrap_or_default();
    config.extend(film.as_object().cloned().unwrap_or_default());
    for key in ["cues", "graphs"] {
        if key == "cues" || base[key].is_object() || film[key].is_object() {
            let mut merged = base[key].as_object().cloned().unwrap_or_default();
            merged.extend(film[key].as_object().cloned().unwrap_or_default());
            config.insert(key.into(), Value::Object(merged));
        }
    }
    let config = Value::Object(config);
    if !config["graphMix"]["spatial"].is_object() {
        return Ok(None);
    }
    let linked = crate::audio::linked(p, &config)?;
    Ok(Some(Bank::compile(&linked).map_err(anyhow::Error::msg).context("film sound bank")?))
}

/// Measurements of one listener window: a run of frames heard from one shot.
struct Lane {
    probe: Probe,
    /// Source tick, film sample and eye of each step, one per 800 film samples.
    steps: Vec<(u32, u32, [f32; 3])>,
    next: usize,
    fed: usize,
    end: u32,
}
impl Lane {
    fn step(&mut self, bank: &Bank, voices: &[(u32, Option<String>, Trigger)], (s, eye): (u32, [f32; 3]),
        scene: Option<(&world::Arcade, &world::Stage)>, rows: &mut Vec<Acoustic>) -> Result<()> {
        rows.extend(self.probe.drain(s));
        // Voices still sounding from earlier windows are followed again here,
        // forgetting the ended ones so the probe's 256 voices are live ones.
        while let Some((at, voice, e)) = voices.get(self.fed)
            && *at < s.saturating_add(TICK).min(self.end)
        {
            rows.extend(self.probe.drain((*at).min(s)));
            self.probe.observe(bank, voice.as_deref(), e, *at);
            self.fed += 1;
        }
        if let Some((play, stage)) = scene {
            self.probe.tick(s, eye, &play.physics, &stage.terrain).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
}

/// Name each positional clip that soundtrack() sends to the stream (its
/// `voice`) and return the rows `{voice, sample, obstruction}` with a report.
/// Nothing when the bank has no spatial block or occlusion is disabled.
pub(super) fn measure(d: &Director, events: &mut [Value], windows: &[(&Shot, u32, u32)], eyes: &[DVec3])
    -> Result<Option<(Vec<Value>, Value)>> {
    let Some(bank) = bank(d.p, &d.seq.audio)? else { return Ok(None) };
    if Probe::live(&bank).is_none() {
        return Ok(None);
    }
    let mut voices = Vec::new();
    let mut starts = BTreeMap::new();
    for e in events.iter_mut().filter(|e| e.get("cursor").is_none()) {
        let mut packet = serde_json::Map::new();
        for key in PACKET {
            if let Some(v) = e.get(key).filter(|v| !v.is_null()) {
                packet.insert(key.into(), v.clone());
            }
        }
        let (Ok(trigger), Some(sample)) = (serde_json::from_value::<Trigger>(Value::Object(packet)),
            e["sample"].as_u64()) else { continue };
        let sample = u32::try_from(sample)?;
        let clip = trigger.at.is_some() && trigger.moved.is_none() && trigger.stop.is_none()
            && trigger.parameter.is_none() && bank.bindings.contains_key(&trigger.cue)
            && !bank.is_continuous(&trigger.cue);
        let voice = clip.then(|| format!("film.v{}", starts.len()));
        if let Some(name) = &voice {
            e["voice"] = json!(name);
            starts.insert(name.clone(), sample);
        }
        voices.push((sample, voice, trigger));
    }
    let seq = d.seq;
    let limit = u32::try_from(d.take.hashes.len().saturating_sub(1))?;
    let per_frame = 48000. * f64::from(seq.fps[1]) / f64::from(seq.fps[0]);
    let mut lanes = Vec::new();
    let mut skipped = BTreeSet::new();
    for &(shot, first, end) in windows {
        let [a, b] = [first, end].map(|f| u32::try_from(seq.sample(f)));
        let (a, b) = (a?, b?);
        let mut steps = Vec::new();
        let mut s = a;
        while s < b {
            let frame = f64::from(s) / per_frame;
            let tick = (shot.time(seq, frame) + 1e-6).floor().clamp(0., f64::from(limit)) as u32;
            // A single forward replay serves a window whose source time never
            // runs backwards. During a reverse shot a voice keeps its last row.
            if steps.last().is_some_and(|&(t, _, _)| tick < t) {
                skipped.insert(shot.id.clone());
                steps.clear();
                break;
            }
            let i = (frame.floor() as usize).clamp(first as usize, end as usize - 1);
            steps.push((tick, s, eyes[i].as_vec3().to_array()));
            s += TICK;
        }
        lanes.push(Lane { probe: Probe::live(&bank).context("occlusion probe")?, steps, next: 0, fed: 0, end: b });
    }
    let mut rows = Vec::new();
    let last = lanes.iter().filter_map(|l| l.steps.last()).map(|s| s.0).max();
    if let Some(last) = last.filter(|_| voices.iter().any(|v| v.2.at.is_some())) {
        let r = &d.take.recording;
        let mut run = project::run(d.p, &d.take.code, r.seed, r.seat)?;
        for command in &r.inputs {
            run.enqueue(command.clone()).map_err(anyhow::Error::msg)?;
        }
        for tick in 0..=last {
            if tick != 0 {
                ensure!(run.advance(1).map_err(anyhow::Error::msg)? == tick, "simulation ended before required tick {tick}");
            }
            let scene = run.state.host().zip(run.nav.stage.as_deref());
            for lane in &mut lanes {
                while let Some(&(t, s, eye)) = lane.steps.get(lane.next)
                    && t == tick
                {
                    lane.next += 1;
                    lane.step(&bank, &voices, (s, eye), scene, &mut rows)?;
                }
            }
        }
        ensure!(run.state.digest() == d.take.hashes[last as usize], "occlusion replay left the take at tick {last}");
    }
    let mut report = json!({"measured":0,"rays":0,"peakRaysPerTick":0,"deferred":0});
    for mut lane in lanes {
        rows.extend(lane.probe.drain(lane.end));
        let done = lane.probe.finish(&mut Request::default());
        for k in ["rays", "deferred"] {
            report[k] = json!(report[k].as_u64().unwrap_or(0) + done[k].as_u64().unwrap_or(0));
        }
        report["measured"] = json!(report["measured"].as_u64().unwrap_or(0) + done["probes"].as_u64().unwrap_or(0));
        report["peakRaysPerTick"] = json!(report["peakRaysPerTick"].as_u64().unwrap_or(0).max(done["peakRaysPerTick"].as_u64().unwrap_or(0)));
        report["budget"] = done["budget"].clone();
    }
    let out = thin(rows, &starts);
    ensure!(out.len() <= ROWS, "film occlusion exceeds {ROWS} rows, lower occlusion.budget or mix a shorter range");
    report["voices"] = json!(starts.len());
    report["rows"] = json!(out.len());
    report["unmeasuredShots"] = json!(skipped);
    Ok(Some((out, report)))
}

/// Each voice's rows in time order. Windows follow one another, so no two of
/// them measure a voice at the same sample. A clip begins with its first
/// measurement, as offline and live. The stream interpolates between rows,
/// so a row inside a run of equal values changes nothing and is left out.
fn thin(rows: Vec<Acoustic>, starts: &BTreeMap<String, u32>) -> Vec<Value> {
    let mut by_voice = BTreeMap::<String, Vec<Acoustic>>::new();
    for row in rows {
        by_voice.entry(row.voice.clone()).or_default().push(row);
    }
    let mut out = Vec::new();
    for (voice, mut list) in by_voice {
        list.sort_by_key(|r| r.sample);
        if let (Some(first), Some(&start)) = (list.first_mut(), starts.get(&voice)) {
            first.sample = first.sample.map(|s| s.min(start));
        }
        let value = |r: &Acoustic| [r.transmission, r.lowpass, r.portal_transmission, r.portal_lowpass];
        for (i, r) in list.iter().enumerate() {
            let same = |j: Option<usize>| j.and_then(|j| list.get(j)).is_some_and(|o| value(o) == value(r));
            if !same(i.checked_sub(1)) || !same(Some(i + 1)) {
                out.push((r.sample.unwrap_or(0), json!({"voice":voice,"sample":r.sample,"obstruction":value(r)})));
            }
        }
    }
    out.sort_by_key(|r| r.0);
    out.into_iter().map(|r| r.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(voice: &str, sample: u32, transmission: f32) -> Acoustic {
        Acoustic { voice: voice.into(), sample: Some(sample), tick: None, transmission, lowpass: 900.,
            portal_transmission: 1., portal_lowpass: 20000., diffraction: None }
    }
    #[test]
    fn rows_start_with_their_clip_and_keep_only_changes() {
        let starts = BTreeMap::from([("film.v0".to_string(), 700)]);
        let rows = vec![row("film.v0", 800, 0.2), row("h", 0, 1.), row("film.v0", 1600, 0.2), row("film.v0", 2400, 0.2),
            row("h", 800, 1.), row("film.v0", 3200, 0.5), row("film.v0", 4000, 0.5)];
        let kept = thin(rows, &starts);
        let at = |v: &Value| (v["voice"].as_str().unwrap().to_string(), v["sample"].as_u64().unwrap(),
            v["obstruction"][0].as_f64().unwrap() as f32);
        assert_eq!(kept.iter().map(at).collect::<Vec<_>>(), [("h".into(), 0, 1.), ("film.v0".into(), 700, 0.2),
            ("h".into(), 800, 1.), ("film.v0".into(), 2400, 0.2), ("film.v0".into(), 3200, 0.5), ("film.v0".into(), 4000, 0.5)]);
        assert_eq!(kept[1]["obstruction"], json!([0.2f32, 900., 1., 20000.]));
    }
}
