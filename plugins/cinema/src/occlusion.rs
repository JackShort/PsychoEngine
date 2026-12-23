//! Occlusion for film under graphMix.spatial. The take is replayed once more
//! and each cut is measured against its own source ticks, from the listener's
//! eye, with the same probe as audio.render. The mixer only receives rows.
use super::*;
use world::audio::{Acoustic, Bank, Probe, Request, RoomPose, RoomTracker, TICK, Trigger, Zone};

// Fields a mix event shares with a game sound packet.
const PACKET: [&str; 14] = ["cue", "instance", "stop", "parameter", "value", "gain", "pitch",
    "range", "priority", "bus", "at", "velocity", "spatial", "move"];

/// The bank of the browser's film mixer: the game's play.audio under the
/// sequence's audio, with cues and graphs merged by name as soundtrack() does.
pub(super) fn bank(p: &Project, film: &Value) -> Result<Option<Bank>> {
    let config = config(p, film);
    if !config["graphMix"]["spatial"].is_object() && !config["graphs"].as_object()
        .is_some_and(|graphs| graphs.values().any(|g| g["continuous"] == true)) {
        return Ok(None);
    }
    let linked = engine::audio::linked(p, &config)?;
    Ok(Some(Bank::compile(&linked).map_err(anyhow::Error::msg).context("film sound bank")?))
}
fn config(p: &Project, film: &Value) -> Value {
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
    Value::Object(config)
}
/// Follows the zones the film's mixer ties to an entity, if there are any.
pub(super) fn rooms(p: &Project, film: &Value) -> Result<Option<RoomTracker>> {
    let zones = config(p, film)["graphMix"]["zones"].take();
    if zones.is_null() { return Ok(None) }
    Ok(RoomTracker::new(&serde_json::from_value::<Vec<Zone>>(zones).context("graphMix.zones")?))
}

/// Measurements of one listener window: a run of frames heard from one shot.
struct Lane {
    probe: Probe,
    /// Source tick, film sample and eye of each step, one per 800 film samples.
    steps: Vec<(u32, u64, [f32; 3])>,
    next: usize,
    fed: usize,
    end: u64,
}
impl Lane {
    fn step(&mut self, bank: &Bank, voices: &[(u64, Option<String>, Trigger)], (s, eye): (u64, [f32; 3]), rooms: Option<&Vec<RoomPose>>,
        scene: Option<(&world::Arcade, &world::Stage)>, rows: &mut Vec<Acoustic>) -> Result<()> {
        rows.extend(self.probe.drain(s));
        // Voices still sounding from earlier windows are followed again here,
        // forgetting the ended ones so the probe's 256 voices are live ones.
        while let Some((at, voice, e)) = voices.get(self.fed)
            && *at < s.saturating_add(u64::from(TICK)).min(self.end)
        {
            rows.extend(self.probe.drain((*at).min(s)));
            self.probe.observe(bank, voice.as_deref(), e, *at);
            self.fed += 1;
        }
        if let Some(rooms) = rooms {
            self.probe.rooms(rooms)
        }
        if let Some((play, stage)) = scene {
            self.probe.tick(s, eye, &play.physics, &stage.terrain).map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }
}

/// Source tick heard at a film sample of `shot`.
fn heard(d: &Director, shot: &Shot, s: u64) -> u32 {
    let frame = s as f64 / (48000. * f64::from(d.seq.fps[1]) / f64::from(d.seq.fps[0]));
    let last = d.take.hashes.len().saturating_sub(1);
    (shot.time(d.seq, frame) + 1e-6).floor().clamp(0., last as f64) as u32
}
/// Reports `{sample, rooms}` of the zones tied to an entity, each time they
/// change on the film's clock. The take holds every tick, so a shot may run at
/// any speed or backwards. `ticks` holds the source tick of each listener key.
/// Until the next key the rooms stay in the frame of the last.
pub(super) fn room_rows(d: &Director, windows: &[(&Shot, u32, u32)], ticks: &[u32]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut last: Option<Vec<RoomPose>> = None;
    for &(shot, first, end) in windows {
        let [mut s, b] = [first, end].map(|f| d.seq.sample(f));
        let mut frame = first;
        while s < b {
            while frame + 1 < end && d.seq.sample(frame + 1) <= s {
                frame += 1
            }
            let shifts = |tick: u32| d.take.shifts.get(tick as usize);
            let mut tick = heard(d, shot, s);
            let mut next = s + u64::from(TICK);
            if let Some(&key) = ticks.get(frame as usize)
                && shifts(tick) != shifts(key)
            {
                tick = key;
                next = next.min(d.seq.sample(frame + 1))
            }
            let pace = heard(d, shot, s + u64::from(TICK)) as f32 - tick as f32;
            let mut rooms = d.take.rooms.get(tick as usize).cloned().unwrap_or_default();
            for r in &mut rooms {
                r.velocity = r.velocity.map(|v| (v * pace).clamp(-1000., 1000.))
            }
            if last.as_ref() != Some(&rooms) {
                out.push(json!({"sample":s,"rooms":rooms}));
                last = Some(rooms);
            }
            s = next;
        }
    }
    out
}

/// Name each positional sound that soundtrack() starts in the stream (its
/// `voice`), so one that restarts is told apart from its release, and return the rows `{voice, sample, obstruction}` with a report.
/// Nothing when the bank has no spatial block or occlusion is disabled.
pub(super) fn measure(d: &Director, bank: Option<&Bank>, events: &mut [Value], windows: &[(&Shot, u32, u32)], eyes: &[DVec3])
    -> Result<Option<(Vec<Value>, Value)>> {
    let Some(bank) = bank else { return Ok(None) };
    if Probe::live(bank).is_none() {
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
        let placed = trigger.at.is_some() && trigger.moved.is_none() && trigger.stop.is_none()
            && trigger.parameter.is_none() && bank.bindings.contains_key(&trigger.cue);
        let voice = placed.then(|| format!("film.v{}", starts.len()));
        if let Some(name) = &voice {
            e["voice"] = json!(name);
            starts.insert(name.clone(), sample);
        }
        voices.push((sample, voice, trigger));
    }
    let seq = d.seq;
    let per_frame = 48000. * f64::from(seq.fps[1]) / f64::from(seq.fps[0]);
    let mut lanes = Vec::new();
    let mut skipped = BTreeSet::new();
    for &(shot, first, end) in windows {
        let [a, b] = [first, end].map(|f| seq.sample(f));
        let mut steps = Vec::new();
        let mut s = a;
        while s < b {
            let frame = s as f64 / per_frame;
            let tick = heard(d, shot, s);
            // A single forward replay serves a window whose source time never
            // runs backwards. During a reverse shot a voice keeps its last row.
            if steps.last().is_some_and(|&(t, _, _)| tick < t) {
                skipped.insert(shot.id.clone());
                steps.clear();
                break;
            }
            let i = (frame.floor() as usize).clamp(first as usize, end as usize - 1);
            steps.push((tick, s, eyes[i].as_vec3().to_array()));
            s += u64::from(TICK);
        }
        lanes.push(Lane { probe: Probe::live(bank).context("occlusion probe")?, steps, next: 0, fed: 0, end: b });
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
            let scene = run.state.play.as_ref().zip(run.nav.stage.as_deref());
            for lane in &mut lanes {
                while let Some(&(t, s, eye)) = lane.steps.get(lane.next)
                    && t == tick
                {
                    lane.next += 1;
                    lane.probe.frame(run.frame_shift());
                    lane.step(bank, &voices, (s, eye), d.take.rooms.get(t as usize), scene, &mut rows)?;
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
    report["voices"] = json!(starts.len());
    report["rows"] = json!(out.len());
    report["unmeasuredShots"] = json!(skipped);
    Ok(Some((out, report)))
}

/// Each voice's rows in time order. Windows follow one another, so no two of
/// them measure a voice at the same sample. A sound begins with its first
/// measurement, as offline and live. The stream interpolates between rows,
/// so a row inside a run of equal values changes nothing and is left out.
fn thin(rows: Vec<Acoustic>, starts: &BTreeMap<String, u64>) -> Vec<Value> {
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
    fn row(voice: &str, sample: u64, transmission: f32) -> Acoustic {
        Acoustic { voice: voice.into(), start: None, sample: Some(sample), tick: None, transmission, lowpass: 900.,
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
