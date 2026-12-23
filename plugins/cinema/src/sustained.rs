//! Replay the active continuous graph voices at a source cut. Ordinary effects
//! are discrete and sample-backed speech uses sound::schedule instead.
use super::*;
use world::audio::{Bank, TICK};

pub(super) fn owns(bank: &Bank, data: &Value) -> bool {
    data.get("cursor").is_none()
        && (["stop", "move", "parameter"]
            .into_iter()
            .any(|k| data[k].is_string())
            || data["cue"]
                .as_str()
                .is_some_and(|cue| bank.is_continuous(cue)))
}

#[derive(Clone, Copy)]
struct Row<'a> {
    at: u64,
    event: &'a Event,
}

struct Voice<'a> {
    start: Row<'a>,
    origin: Option<DVec3>,
    velocity: DVec3,
    moved: u64,
}

impl Voice<'_> {
    fn place(&self, at: u64) -> Option<DVec3> {
        let seconds = (at - self.moved) as f64 / 48000.;
        self.origin.map(|p| {
            let reach = DVec3::splat(f64::from(world::audio::REACH));
            (p + self.velocity * seconds).clamp(-reach, reach)
        })
    }
}

struct Ramp {
    initial: f32,
    value: f32,
    at: u64,
    length: u64,
}
impl Ramp {
    fn level(&self, sample: u64) -> f32 {
        let t = sample - self.at;
        if t >= self.length {
            self.value
        } else {
            self.initial + (self.value - self.initial) * (t as f32 / self.length as f32)
        }
    }
}

#[derive(Default)]
struct Playing<'a> {
    voices: BTreeMap<&'a str, Voice<'a>>,
    params: BTreeMap<&'a str, Ramp>,
}
impl<'a> Playing<'a> {
    fn apply(&mut self, bank: &Bank, row: Row<'a>) -> Result<()> {
        let e = &row.event.data;
        let at = row.at;
        if let Some(id) = e["stop"].as_str() {
            self.voices.remove(id);
        } else if let Some(id) = e["parameter"].as_str() {
            let spec = bank
                .parameters
                .get(id)
                .context("unknown film graph parameter")?;
            let initial = self.params.get(id).map_or(spec.default, |p| p.level(at));
            let value = e["value"].as_f64().context("missing parameter value")? as f32;
            let length = (spec.smooth_ms * 48.).round() as u64;
            self.params.insert(
                id,
                Ramp {
                    initial,
                    value,
                    at,
                    length,
                },
            );
        } else {
            let pos = |key: &str| -> Result<Option<DVec3>> {
                if e[key].is_null() {
                    return Ok(None);
                }
                Ok(Some(DVec3::from_array(serde_json::from_value(
                    e[key].clone(),
                )?)))
            };
            let origin = pos("at")?;
            let velocity = pos("velocity")?.unwrap_or_default();
            if let Some(id) = e["move"].as_str() {
                if let Some(s) = self.voices.get_mut(id).filter(|s| s.origin.is_some()) {
                    s.origin = origin.or_else(|| s.place(at));
                    s.velocity = velocity;
                    s.moved = at;
                }
            } else {
                let id = e["instance"].as_str().unwrap_or(e.text("cue")?);
                self.voices.insert(
                    id,
                    Voice {
                        start: row,
                        origin,
                        velocity,
                        moved: at,
                    },
                );
            }
        }
        Ok(())
    }

    // Match the live mixer's late join. Retire voices that no longer exist
    // before placing the new ones. A repeated instance replaces its old voice.
    fn rejoin(&self, old: &Self, bank: &Bank, from: u64, sample: u64, out: &mut Vec<Value>) {
        for id in old
            .voices
            .keys()
            .filter(|id| !self.voices.contains_key(**id))
        {
            out.push(json!({"sample":sample,"id":format!("exit-{sample}-{id}"),"stop":id}));
        }
        for id in old
            .params
            .keys()
            .filter(|id| !self.params.contains_key(**id))
        {
            out.push(
                json!({"sample":sample,"id":format!("default-{sample}-{id}"),"parameter":id,
              "value":bank.parameters[*id].default,"sourceElapsed":old.params[*id].length}),
            );
        }
        for (id, param) in &self.params {
            let elapsed = from - param.at;
            if elapsed < param.length {
                // Set the instantaneous value before continuing an unfinished glide.
                out.push(json!({"sample":sample,"id":format!("glide-{sample}-{id}"),
                  "parameter":id,"value":param.level(from),"sourceElapsed":param.length}));
            }
            out.push(json!({"sample":sample,"id":format!("target-{sample}-{id}"),
              "parameter":id,"value":param.value,"sourceElapsed":elapsed}));
        }
        // Maintain source order for equal-priority admission.
        let mut voices = self.voices.iter().collect::<Vec<_>>();
        voices.sort_by_key(|(_, v)| v.start.at);
        for (id, voice) in voices {
            let start = voice.start;
            let mut packet = start.event.data.clone();
            packet.as_object_mut().unwrap().remove("offsetSamples");
            packet["sample"] = json!(sample);
            packet["tick"] = json!(start.event.tick);
            packet["sourceElapsed"] = json!(from - start.at);
            packet["instance"] = json!(id);
            packet["id"] = json!(format!("join-{sample}-{}", start.event.id));
            if let Some(at) = voice.place(from) {
                packet["at"] = json!(at.to_array());
                packet["velocity"] = json!(voice.velocity.to_array());
            }
            out.push(packet);
        }
    }
}

pub(super) fn schedule(
    seq: &Sequence,
    windows: &[(&Shot, u32, u32)],
    bank: &Bank,
    events: &[Event],
    out: &mut Vec<Value>,
) -> Result<()> {
    let mut rows = Vec::new();
    for event in events.iter().filter(|e| owns(bank, &e.data)) {
        let delta = event.data.int("offsetSamples", 0)?;
        ensure!(delta < TICK, "event offsetSamples outside one tick");
        rows.push(Row {
            at: u64::from(event.tick) * u64::from(TICK) + u64::from(delta),
            event,
        });
    }
    if rows.is_empty() {
        return Ok(());
    }
    rows.sort_by_key(|r| r.at);
    let mut state = Playing::default();
    let mut previous = None;
    for &(shot, left, right) in windows {
        let sample = seq.sample(left);
        if shot.mute_events {
            let clear = Playing::default();
            clear.rejoin(&state, bank, 0, sample, out);
            state = clear;
            previous = None;
            continue;
        }
        // Half-open source intervals. A fractional frame boundary must not
        // play the same sub-tick event twice on two adjacent shots.
        let boundary =
            |f: u32| (shot.time(seq, f64::from(f)) * f64::from(TICK) - 1e-7).ceil() as u64;
        let from = boundary(left);
        let to = boundary(right);
        let first = rows.partition_point(|r| r.at < from);
        if previous != Some(from) {
            let mut next = Playing::default();
            for &row in &rows[..first] {
                next.apply(bank, row)?;
            }
            next.rejoin(&state, bank, from, sample, out);
            state = next;
        }
        for &row in rows[first..].iter().take_while(|r| r.at < to) {
            state.apply(bank, row)?;
            let e = row.event;
            let source = row.at as f64 / f64::from(TICK);
            let tick = shot.event_time(seq, source);
            let dest = (tick * f64::from(TICK) + 1e-7).floor() as u64;
            let mut data = e.data.clone();
            if let Some(offset) = data.as_object_mut().unwrap().remove("offsetSamples") {
                data["sourceOffsetSamples"] = offset;
            }
            data["id"] = json!(format!("{}-{}", shot.id, e.id));
            data["tick"] = json!(e.tick);
            data["sample"] = json!(dest.clamp(sample, seq.sample(right) - 1));
            out.push(data);
        }
        previous = Some(to);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use world::audio::{Stream, StreamEvent};

    fn bank() -> Bank {
        Bank::compile(&json!({
            "parameters":{"level":{"default":0,"min":0,"max":1,"smoothMs":100}},
            "graphs":{"air":{"continuous":true,"fade":0,"nodes":[{"id":"osc","type":"oscillator","hz":137}]}},
            "cues":{"vent":{"graph":"air"}}
        })).unwrap()
    }
    fn play(shots: Value, rows: &[(u32, Value)]) -> Vec<Value> {
        let seq: Sequence =
            serde_json::from_value(json!({"version":1,"shots":shots,"fps":[60,1]})).unwrap();
        let windows = seq
            .shots
            .iter()
            .map(|s| (s, s.range[0], s.range[1]))
            .collect::<Vec<_>>();
        let input = rows
            .iter()
            .enumerate()
            .map(|(i, (tick, data))| Event {
                tick: *tick,
                id: format!("event-{i}"),
                data: data.clone(),
            })
            .collect::<Vec<_>>();
        let mut out = Vec::new();
        schedule(&seq, &windows, &bank(), &input, &mut out).unwrap();
        out
    }
    #[test]
    fn carry_in_tracks_a_moved_replacement_and_partly_finished_ramp() {
        let rows = play(
            json!([{"id":"tail","range":[0,5],"startTick":11}]),
            &[
                (1, json!({"cue":"air","instance":"fan"})),
                (1, json!({"cue":"air","instance":"old"})),
                (2, json!({"stop":"old"})),
                (
                    3,
                    json!({"cue":"vent","instance":"fan","at":[0,0,0],"offsetSamples":22}),
                ),
                (5, json!({"move":"fan","at":[1,2,3],"velocity":[10,0,0]})),
                (6, json!({"cue":"step"})),
                (10, json!({"parameter":"level","value":0.9})),
                (11, json!({"cue":"step"})),
                (12, json!({"stop":"fan"})),
            ],
        );
        assert_eq!(rows.len(), 4);
        assert!((rows[0]["value"].as_f64().unwrap() - 0.15).abs() < 1e-6);
        assert_eq!(rows[1]["sourceElapsed"], 800);
        assert_eq!(rows[2]["cue"], "vent");
        assert_eq!(rows[2]["at"], json!([2., 2., 3.]));
        assert_eq!(rows[2]["sourceElapsed"], 8 * 800 - 22);
        assert!(rows[2].get("offsetSamples").is_none());
        assert_eq!(rows[3]["stop"], "fan");
        assert_eq!(rows[3]["sample"], 800);
    }
    #[test]
    fn cuts_keep_one_contiguous_voice_then_mute_and_rewind() {
        let rows = play(
            json!([
          {"id":"one","range":[0,3],"startTick":3.5},
          {"id":"two","range":[3,4],"startTick":6.5},
          {"id":"hold","range":[4,6],"startTick":5,"speed":0,"muteEvents":true},
          {"id":"back","range":[6,10],"startTick":1},
          {"id":"after","range":[10,12],"startTick":10}]),
            &[
                (1, json!({"cue":"air"})),
                (
                    6,
                    json!({"parameter":"level","value":0.5,"offsetSamples":400}),
                ),
                (9, json!({"stop":"air"})),
            ],
        );
        let starts = rows
            .iter()
            .filter(|r| r["cue"] == "air")
            .collect::<Vec<_>>();
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[0]["sourceElapsed"], 2000);
        assert_eq!(starts[1]["sample"], 4800);
        assert!(starts[1].get("sourceElapsed").is_none());
        assert_eq!(rows[1]["sample"], 2400);
        let stops = rows
            .iter()
            .filter(|r| r["stop"] == "air")
            .map(|r| r["sample"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(stops, [3200, 8000]);
    }
    #[test]
    fn joined_tone_matches_the_same_uninterrupted_pcm() {
        let render = |origin: u32, len: u32| {
            let events = play(
                json!([{"id":"shot","range":[0,len],"startTick":origin}]),
                &[(1, json!({"cue":"vent","offsetSamples":44}))],
            );
            let rows:Vec<StreamEvent>=events.iter().map(|e|serde_json::from_value(json!({
                "cue":e["cue"],"sample":e["sample"],"instance":e["instance"],"elapsed":e["sourceElapsed"]
            })).unwrap()).collect();
            let mut s = Stream::new(&bank());
            s.schedule(&rows).unwrap();
            let mut pcm = Vec::new();
            for _ in 0..len {
                pcm.extend(s.render(800, false).unwrap());
            }
            pcm
        };
        let full = render(0, 38);
        let tail = render(35, 3);
        assert!(tail.iter().any(|v| v.abs() > 0.05));
        let gap = tail
            .iter()
            .zip(&full[35 * 800 * 2..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(gap < 0.00001, "{gap}");
    }
}
