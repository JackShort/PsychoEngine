//! An edited take on the same 48 kHz desk as live playback. Commands in a
//! quantum reach the mixer before that quantum is heard. The host need only
//! deliver files and forward the indicated stereo ranges to its encoder.
use super::{
    desk::Booth,
    engine::{BUSES, Generator},
    mixer::Mixer,
    tables,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const GUARD: u64 = 512;
const RATE: u64 = 48_000;
const QUANTUM: u64 = 128;
const BATCH: u64 = 8192;
const RANGE: &str = "invalid PCM range or listener";

#[derive(Default)]
struct Frame {
    lens: Option<Value>,
    events: Vec<Value>,
    cursors: Vec<Value>,
    paths: Vec<Value>,
    starts: u64,
}

struct Running {
    voice: u64,
    until: u64,
    next: u64,
    rates: VecDeque<f64>,
}

pub(super) struct Film {
    first: u64,
    end: u64,
    done: u64,
    rows: VecDeque<(u64, Frame)>,
    lens: Value,
    stem: String,
    riding: Vec<Running>,
    voices: u64,
    paths: Option<usize>,
    peak: f64,
    power: f64,
    clipped: u64,
}

fn values(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn preset(v: &Value) -> Option<&str> {
    if v["file"].is_string() || v["graph"].is_string() {
        return None;
    }
    v.as_str()
        .or_else(|| v["preset"].as_str())
        .filter(|s| !s.is_empty())
}

pub(super) fn overlay(config: &mut Value, film: &Value) {
    let Some(keys) = film["audio"].as_object() else {
        return;
    };
    for (k, v) in keys {
        if matches!(k.as_str(), "cues" | "graphs") && v.is_object() {
            for (name, def) in v.as_object().unwrap() {
                config[k][name] = def.clone();
            }
        } else {
            config[k] = v.clone();
        }
    }
}

impl Film {
    pub(super) fn new(data: &Value, config: &Value, rate: u64) -> Result<Self, String> {
        let offset = data["offset"].as_u64().ok_or(RANGE)?;
        let count = data["samples"].as_u64().ok_or(RANGE)?;
        let total = offset.checked_add(count).ok_or(RANGE)?;
        let listeners = values(&data["listeners"]);
        if count == 0 || total > RATE * 600 || rate != RATE || listeners.is_empty() {
            return Err(RANGE.into());
        }
        if let Some(p) = preset(&config["music"]).filter(|p| tables::score(p).is_none()) {
            return Err(format!("unknown score {p}"));
        }
        let ambient = &config["ambient"];
        let beds = ambient
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(ambient));
        for bed in beds {
            if let Some(p) = preset(bed).filter(|p| tables::texture(p).is_none()) {
                return Err(format!("unknown ambient {p}"));
            }
        }
        let stem = data["stem"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("mix");
        if stem != "mix" && !BUSES.contains(&stem) {
            return Err(format!("unknown audio bus {stem}"));
        }
        let mut rows = BTreeMap::<u64, Frame>::new();
        for sample in (0..total).step_by(800) {
            rows.entry(sample).or_default();
        }
        rows.entry(0).or_default().lens = Some(listeners[0].clone());
        for lens in listeners {
            let sample = lens["sample"].as_u64().ok_or(RANGE)?;
            if sample < total {
                rows.entry(sample).or_default().lens = Some(lens.clone());
            }
        }
        let mut seen = BTreeSet::new();
        for event in values(&data["events"]) {
            let id = event["id"].as_str().ok_or("missing audio event identity")?;
            if !seen.insert(id) {
                return Err(format!("duplicate audio event {id}"));
            }
            let sample = event["sample"]
                .as_u64()
                .filter(|s| *s < total)
                .ok_or_else(|| format!("cue out of bounds {id}"))?;
            let row = rows.entry(sample).or_default();
            if !event["cursor"].is_null() {
                if !event["untilSample"]
                    .as_u64()
                    .is_some_and(|n| n > sample && n <= total)
                {
                    return Err(format!("invalid cursor interval {id}"));
                }
                row.cursors.push(event.clone());
            } else {
                if event["parameter"].is_null()
                    && event["move"].is_null()
                    && event["stop"].is_null()
                {
                    row.starts += 1;
                }
                // Film time and the originating take's ticks are different clocks.
                row.events.push(json!({"id":id,"kind":"audio","tick":sample/800,"detail":event,"voice":event["voice"]}));
            }
        }
        let paths = data["acoustics"].as_array().map(Vec::len);
        if paths.unwrap_or_default() > 0 && !config["graphMix"]["spatial"].is_object() {
            return Err("acoustics require a graphMix.spatial stream".into());
        }
        for p in values(&data["acoustics"]) {
            if !p["voice"].is_string() || values(&p["obstruction"]).len() != 4 {
                return Err("invalid acoustics row".into());
            }
            let at = p["sample"]
                .as_u64()
                .filter(|s| *s < total)
                .ok_or("invalid acoustics row")?;
            rows.entry(at).or_default().paths.push(p.clone());
        }
        for p in values(&data["rooms"]) {
            let at = p["sample"].as_u64().ok_or("invalid rooms row")?;
            if at < total {
                rows.entry(at).or_default().paths.push(p.clone());
            }
        }
        Ok(Self {
            first: GUARD + offset,
            end: GUARD + total,
            done: 0,
            rows: rows.into_iter().collect(),
            lens: Value::Null,
            stem: stem.into(),
            riding: vec![],
            voices: 0,
            paths,
            peak: 0.,
            power: 0.,
            clipped: 0,
        })
    }

    pub(super) fn begin(&self, mix: &mut Mixer) {
        mix.offline_start(0, GUARD);
    }

    pub(super) fn packet(&self) -> String {
        let count = (self.end - self.done).min(BATCH);
        let skip = self.first.saturating_sub(self.done).min(count);
        json!({"count":count,"skip":skip,"done":self.done + count,"total":self.end}).to_string()
    }

    fn gains(&self, lens: &Value, bus: usize) -> f32 {
        if bus == BUSES.len() {
            lens["gains"]["master"].as_f64().unwrap_or(0.82) as f32
        } else if self.stem == "mix" || self.stem == BUSES[bus] {
            lens["gains"][BUSES[bus]].as_f64().unwrap_or(1.) as f32
        } else {
            0.
        }
    }

    fn schedule(
        &mut self,
        mix: &mut Mixer,
        booth: &mut Booth,
        pos: u64,
        row: Frame,
    ) -> Result<(), String> {
        let now = GUARD + pos;
        let cut = row.lens.as_ref().is_some_and(|v| v["cut"] == true);
        if let Some(lens) = row.lens {
            self.lens = lens;
            let next = self
                .rows
                .iter()
                .find_map(|(at, r)| r.lens.as_ref().map(|v| (*at, v)));
            mix.film_levels(now, |bus| {
                let here = self.gains(&self.lens, bus);
                let ramp = next.and_then(|(at, lens)| {
                    (lens["cut"] != true).then(|| (GUARD + at, self.gains(lens, bus)))
                });
                (here, ramp)
            });
            // The film's ramps own these six knobs, including the selected stem.
            self.lens.as_object_mut().ok_or(RANGE)?.remove("gains");
        }
        self.lens["cut"] = Value::Bool(cut);
        mix.film_clock((pos / 800) as u32, now);
        let before = mix.counters().scheduled;
        mix.offline_tick(
            (pos / 800) as u32,
            now,
            &self.lens,
            self.lens["tension"].as_f64().unwrap_or(0.),
            None,
            &row.events,
            &Value::Array(row.paths),
            cut,
        );
        if mix.counters().scheduled - before != row.starts {
            return Err(format!("unresolved cue at sample {pos}"));
        }
        self.voices += row.starts;
        booth.take();
        for event in row.cursors {
            let until = GUARD + event["untilSample"].as_u64().unwrap();
            let voice = mix
                .film_cursor(&event["cursor"], now)
                .ok_or_else(|| format!("unresolved cue {} at sample {pos}", event["cue"]))?;
            booth.take();
            let v = booth
                .engine
                .voices
                .iter_mut()
                .find(|v| v.id == voice)
                .ok_or("missing cursor voice")?;
            for src in &mut v.sources {
                src.stop = Some(until);
            }
            let rates: VecDeque<f64> = values(&event["rates"])
                .iter()
                .map(|r| r.as_f64().filter(|x| *x > 0.).ok_or("invalid cursor rate"))
                .collect::<Result<_, _>>()?;
            if !rates.is_empty() {
                self.riding.push(Running {
                    voice,
                    until,
                    next: (now / QUANTUM + 1) * QUANTUM,
                    rates,
                });
            }
            self.voices += 1;
        }
        Ok(())
    }

    pub(super) fn render(
        &mut self,
        mix: &mut Mixer,
        booth: &mut Booth,
        output: &mut [f32],
    ) -> Result<(), String> {
        let frames = (output.len() / 2) as u64;
        if frames > self.end - self.done
            || (frames != self.end - self.done && frames % QUANTUM != 0)
        {
            return Err("invalid film packet".into());
        }
        for pcm in output.chunks_mut(QUANTUM as usize * 2) {
            let end = self.done + pcm.len() as u64 / 2;
            while self.rows.front().is_some_and(|(pos, _)| pos + GUARD < end) {
                let (pos, row) = self.rows.pop_front().unwrap();
                self.schedule(mix, booth, pos, row)?;
            }
            self.riding.retain_mut(|r| {
                if self.done >= r.until {
                    return false;
                }
                if self.done < r.next {
                    return true;
                }
                let Some(rate) = r.rates.pop_front() else {
                    return false;
                };
                let Some(v) = booth.engine.voices.iter_mut().find(|v| v.id == r.voice) else {
                    return false;
                };
                for src in &mut v.sources {
                    match &mut src.generator {
                        Generator::Stream { pitch, .. } | Generator::Clip { pitch, .. } => {
                            *pitch = rate
                        }
                        _ => {}
                    }
                }
                r.next += QUANTUM;
                !r.rates.is_empty()
            });
            booth.render(pcm, 2);
            let skip = self.first.saturating_sub(self.done).min(end - self.done);
            for x in &pcm[skip as usize * 2..] {
                let v = (*x as f64).abs();
                if !v.is_finite() {
                    return Err("nonfinite PCM output".into());
                }
                self.peak = self.peak.max(v);
                self.power += v * v;
                self.clipped += u64::from(v > 1.);
            }
            self.done = end;
        }
        if let Some(error) = booth.engine.stream.as_ref().and_then(|s| s.error.clone()) {
            return Err(format!("stream mix: {error}"));
        }
        Ok(())
    }

    pub(super) fn summary(&self, mix: &mut Mixer) -> Value {
        let n = self.end - self.first;
        let report = mix.offline_summary();
        let mut out = json!({"rate":RATE,"samples":n,"offset":self.first-GUARD,"channels":2,"layout":"L R","bits":16,
            "peak":self.peak,"rms":(self.power / (n*2) as f64).sqrt(),"clipped":self.clipped,
            "voices":self.voices,"files":report["files"],"continuous":report["continuous"],"beats":report["beats"],
            "maxDriftSamples":report["maxDriftSamples"].as_u64().unwrap_or(0),"stem":self.stem});
        if let Some(n) = self.paths {
            out["acoustics"] = json!(n);
        }
        out
    }
}
