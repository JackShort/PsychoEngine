//! Reconstruct presentation data from a private copy of the same run.
//! Collect camera keys before synthesizing. The game clock never advances
//! inside the audio renderer and consumer inspection never mutates a run.
use super::*;
use audio::{Listener, MAX_SAMPLES, TICK, Trigger};
use std::collections::BTreeMap;

pub(super) fn replay(
    mut run: world::Run,
    config: &Value,
    bank: &Bank,
    a: &Value,
    request: &mut Request,
) -> Result<Value> {
    ensure!(
        request.events.is_empty()
            && request.listeners.is_empty()
            && request.acoustics.is_empty()
            && request.rooms.is_empty()
            && request.loop_origin == 0,
        "run supplies events, listener keys, acoustics, rooms and loopOrigin"
    );
    let start = a.int("fromTick", 0)?;
    let last = run.state.tick;
    ensure!(start <= last, "fromTick after run cursor");
    if a["mix"].get("samples").is_none() {
        request.samples = (u64::from(last - start + 1) * u64::from(TICK))
            .saturating_sub(u64::from(request.offset))
            .min(u64::from(MAX_SAMPLES.saturating_sub(request.offset))) as u32;
    }
    let stop = request
        .samples
        .checked_add(request.offset)
        .context("audio clock overflow")?;
    ensure!(
        request.samples > 0 && stop <= MAX_SAMPLES,
        "render 1–{MAX_SAMPLES} sample frames including the optional offset"
    );
    request.loop_origin = u64::from(start) * u64::from(TICK);
    let mut outside = BTreeMap::<String, usize>::new();
    let mut controls = Vec::new();
    let mut seen = BTreeMap::new();
    for (i, event) in run.events.iter().enumerate() {
        if event.tick > last || event.tick < start && event.kind != "audio" {
            continue;
        }
        let t = event.tick.saturating_sub(start);
        if u64::from(t) * u64::from(TICK) >= u64::from(stop) {
            continue;
        }
        let mapped = &config["events"][&event.kind];
        let mut data = if event.kind == "audio" {
            serde_json::from_str(&event.detail).context("invalid audio event data")?
        } else if mapped.is_object() {
            let spacing = mapped.int("minTicks", 0)?;
            if seen
                .get(&event.kind)
                .is_some_and(|prev| event.tick - prev < spacing)
            {
                continue;
            }
            seen.insert(&event.kind, event.tick);
            mapped.clone()
        } else {
            continue;
        };
        if event.kind == "audio"
            && let Some(row) = data.get_mut("cursor")
        {
            controls.push((event.tick, row.take()));
            continue;
        }
        let control=data.get("parameter").is_some()||data.get("stop").is_some()||data.get("move").is_some();
        if control {
            if !bank.has_streams(){continue}
        }else{
            let Some(cue) = data.opt("cue") else { continue };
            if event.tick<start&&!bank.is_continuous(cue){continue}
            if !bank.bindings.contains_key(cue) {
                *outside.entry(cue.to_string()).or_default() += 1;
                continue;
            }
        }
        let map = data.as_object_mut().unwrap();
        map.remove("minTicks");
        map.remove("sample");
        map.insert("tick".into(), json!(if event.tick<start{event.tick}else{t}));
        map.entry("id")
            .or_insert_with(|| json!(format!("event-{i}")));
        let trigger: Trigger =
            serde_json::from_value(data).with_context(|| format!("audio event {i}"))?;
        if event.tick<start{
            if let Some(cmd)=trigger.stream_event(bank).map_err(anyhow::Error::msg)?{
                request.stream_history.push(cmd);
            }
        }else if u64::from(t) * u64::from(TICK) + u64::from(trigger.offset_samples.min(TICK)) < u64::from(stop) {
            request.events.push(trigger)
        }
    }
    for span in audio::sound_spans(controls).map_err(anyhow::Error::msg)? {
        let row = &span.cursor;
        let at = row.tick.max(start);
        let Some(source_sample) = span.source_at(f64::from(at)) else {
            continue;
        };
        let sample = u64::from(at - start) * u64::from(TICK);
        let until_sample =
            (((span.until - f64::from(start)) * f64::from(TICK)).ceil() as u64).min(u64::from(stop));
        if sample >= until_sample {
            continue;
        }
        if !bank.bindings.contains_key(&row.cue) {
            *outside.entry(row.cue.to_string()).or_default() += 1;
            continue;
        }
        request.events.push(Trigger {
            id: Some(format!("sound-{}-{}", row.generation, row.revision)),
            cue: row.cue.clone(),
            sample: Some(sample),
            at: row.at,
            bus: row.bus,
            gain: Some(row.gain),
            window: Some(audio::SourceWindow {
                source_sample,
                rate: row.rate,
                looping: row.looping,
                until_sample,
            }),
            ..Default::default()
        });
    }
    let digest = run.state.digest();
    let until = last.min(start.saturating_add(stop.div_ceil(TICK)));
    // With graphMix.spatial, measure each positional voice against the
    // colliders of the tick it sounds in, as the replay passes through it.
    let mut probe = audio::Probe::new(bank, request).map_err(anyhow::Error::msg)?;
    // Spatial filters need the same listener path from each historical
    // start. No simulation rewind is necessary for non-positional voices.
    let first=request.stream_history.iter().filter(|cmd|cmd.at.is_some())
        .map(|cmd|(cmd.sample/u64::from(TICK)) as u32).min().unwrap_or(start);
    run.seek(first).map_err(anyhow::Error::msg)?;
    let mut tracker = audio::RoomTracker::new(bank.zones());
    let mut rooms: Option<Vec<audio::RoomPose>> = None;
    for tick in first..=until {
        if tick > first {
            run.step().map_err(anyhow::Error::msg)?
        }
        let game = run
            .state
            .play
            .as_ref()
            .context("audio run requires scripted play")?;
        let c = &game.camera;
        let mut cut = c.cut;
        if let Some(tracker) = &mut tracker {
            let poses = tracker.tick(game, tick);
            cut |= tracker.shifted;
            let changed = rooms.as_ref() != Some(&poses);
            if tick < start && changed {
                let sample = u64::from(tick) * u64::from(TICK);
                request.stream_history.push(audio::StreamEvent { sample, rooms: Some(poses.clone()), ..Default::default() });
            } else if tick == start || tick > start && changed {
                request.rooms.push(audio::RoomKey { tick: Some(tick - start), sample: None, rooms: poses.clone() });
            }
            if let Some(probe) = &mut probe {
                probe.rooms(&poses)
            }
            rooms = Some(poses);
        }
        if tick<start{
            request.stream_history.push(audio::StreamEvent{
                sample:u64::from(tick)*u64::from(TICK),
                listener:Some(Listener{eye:c.eye,target:c.target,roll:c.roll,cut,..Default::default()}),
                ..Default::default()
            });
            continue
        }
        if let Some(probe) = &mut probe {
            let stage = run.nav.stage.as_ref().context("missing stage")?;
            probe
                .tick(u64::from(tick - start) * u64::from(TICK), c.eye, &game.physics, &stage.terrain)
                .map_err(anyhow::Error::msg)?;
        }
        request.listeners.push(Listener {
            tick: Some(tick - start),
            eye: c.eye,
            target: c.target,
            roll: c.roll,
            cut,
            tension: game.ui["tension"].as_f64().unwrap_or(0.).clamp(0., 1.) as f32,
            ..Default::default()
        })
    }
    let mut source = json!({"run":a["run"],"fromTick":start,"throughTick":until,"cursor":last,"digest":digest,
        "listeners":request.listeners.len(),"events":request.events.len(),
        "streamPreroll":request.stream_history.len(),"nonGraphCues":outside});
    if tracker.is_some() {
        source["rooms"] = json!(request.rooms.len());
    }
    if let Some(probe) = probe {
        source["acoustics"] = probe.finish(request);
    }
    Ok(source)
}
