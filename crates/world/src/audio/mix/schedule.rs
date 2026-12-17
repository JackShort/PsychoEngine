use super::*;
use resample::Reader;
pub(super) struct Playback {
    pub voice: Voice,
    pub duck: bool,
    pub meter: Meter,
    clip: Arc<Clip>,
    source: Reader,
    origin: u32,
    filter: Filter,
    rise: f32,
    keys: [Location; 2],
}
impl Playback {
    pub fn orient(&mut self, left: &Key, right: &Key) {
        let at = self.voice.at;
        let range = self.voice.range;
        self.keys = [left.locate(at, range), right.locate(at, range)];
    }
    pub fn mix(&mut self, i: u32, alpha: f32, tension: f32, metered: bool) -> Vec2 {
        let s = &mut self.voice;
        let power = s.gain * (1. + tension * self.rise);
        let mut frame = self.source.sample(&self.clip, self.origin + i - s.start) * power;
        if s.at.is_some() {
            let location = self.keys[0].interpolate(self.keys[1], alpha);
            if i == s.start {
                s.initial_pan = location.pan;
                s.initial_attenuation = location.gain;
            }
            frame = location.apply(frame, &mut self.filter);
        }
        if metered {
            self.meter.measure(frame)
        }
        frame
    }
}

struct Pending {
    id: String,
    cue: String,
    start: u32,
    options: Binding,
    at: Option<[f32; 3]>,
    rise: Option<f32>,
    window: Option<SourceWindow>,
}
impl Pending {
    fn new(event: &Trigger, i: usize, bank: &Bank) -> Result<Self> {
        let key = event.id.clone().unwrap_or_else(|| format!("voice-{i}"));
        let start = when(event.sample, event.tick)?
            .checked_add(event.offset_samples)
            .ok_or("clock overflow")?;
        if key.is_empty()
            || key.len() > 128
            || key.chars().any(char::is_control)
            || event.offset_samples >= TICK
        {
            return Err(
                "event IDs use 1–128 printable bytes and offsetSamples must be 0–799".into(),
            );
        }
        let mut options = bank
            .bindings
            .get(&event.cue)
            .cloned()
            .ok_or_else(|| format!("{} is not a procedural cue", event.cue))?;
        if event.at.is_some_and(|p| !point(p))
            || event.gain.is_some_and(|v| !(0.0..=3.).contains(&v))
            || event.range.is_some_and(|v| !(0.1..=10000.).contains(&v))
            || event.pitch.is_some_and(|v| !(0.22..=4.).contains(&v))
            || event.priority.is_some_and(|v| v > 5)
        {
            return Err(format!(
                "invalid position, gain, pitch, range or priority on {key}"
            ));
        }
        options.bus = event.bus.unwrap_or(options.bus);
        options.gain = (event.gain.unwrap_or(1.) * options.gain).min(3.);
        options.pitch = (event.pitch.unwrap_or(1.) * options.pitch).clamp(0.22, 4.);
        options.range = event.range.unwrap_or(options.range);
        options.priority = event.priority.unwrap_or(options.priority);
        options.duck |= options.bus == Bus::Dialogue;
        if let Some(w) = event.window {
            if !(0.22..=4.).contains(&w.rate)
                || !(0.0..f64::from(MAX_FRAMES)).contains(&w.source_sample)
                || w.until_sample <= start
                || w.until_sample > MAX_SAMPLES
                || event.pitch.is_some()
            {
                return Err(format!("invalid source window on {key}"));
            }
            options.pitch = w.rate as f32;
        }
        Ok(Self {
            id: key,
            cue: event.cue.clone(),
            start,
            at: event.at,
            window: event.window,
            rise: None,
            options,
        })
    }
    fn reject(self, reason: &'static str) -> Drop {
        Drop {
            id: self.id,
            cue: self.cue,
            sample: self.start,
            reason,
            by: None,
        }
    }
}

pub(super) fn schedule(
    bank: &mut Bank,
    request: &Request,
    stop: u32,
) -> Result<(Vec<Playback>, Vec<Drop>)> {
    if request.events.len() > MAX_EVENTS {
        return Err("at most 1024 cues per mix".into());
    }
    let mut pending = vec![];
    if request.loops {
        for b in &bank.beds {
            pending.push(Pending {
                id: format!("loop:{}", b.name),
                cue: b.name.clone(),
                start: 0,
                at: None,
                rise: Some(b.rise),
                window: None,
                options: b.binding.clone(),
            });
        }
    }
    for (i, value) in request.events.iter().enumerate() {
        pending.push(Pending::new(value, i, bank)?)
    }
    pending.sort_by_key(|v| v.start);
    let mut jobs: Vec<Playback> = vec![];
    let mut live = Vec::<usize>::new();
    let mut ids = BTreeSet::new();
    let mut drops = vec![];
    for next in pending {
        if next.start >= stop {
            return Err(format!("cue {} starts beyond mix range", next.id));
        }
        if !ids.insert(next.id.clone()) {
            drops.push(next.reject("duplicate"));
            continue;
        }
        live.retain(|&i| jobs[i].voice.end > next.start);
        if live.len() >= bank.routing.voices {
            // Voices of equal priority keep their slot. The first source of
            // strictly lower priority at the bottom of the queue yields.
            let victim = live
                .iter()
                .copied()
                .filter(|&j| jobs[j].voice.priority < next.options.priority)
                .min_by_key(|&j| (jobs[j].voice.priority, j));
            let Some(j) = victim else {
                drops.push(next.reject("voiceLimit"));
                continue;
            };
            let voice = &mut jobs[j].voice;
            voice.end = next.start;
            drops.push(Drop {
                id: voice.id.clone(),
                cue: voice.cue.clone(),
                sample: next.start,
                reason: "stolen",
                by: Some(next.id.clone()),
            });
            live.retain(|&i| i != j)
        }
        let mut cue = next.options;
        let clip = bank.clip(&cue.graph)?;
        let looping = next.rise.is_some() || next.window.is_some_and(|w| w.looping);
        if next.rise.is_some() {
            cue.pitch = cue.pitch.clamp(0.4, 2.);
            cue.gain = cue.gain.min(2.);
        }
        let offset = next.window.map_or(0., |w| w.source_sample);
        if offset >= clip.samples.len() as f64 {
            return Err(format!("source window starts after {} ends", next.cue));
        }
        let rate = next.window.map_or(f64::from(cue.pitch), |w| w.rate);
        let reader = Reader::new(rate, looping, offset);
        let n = ((clip.samples.len() as f64 - offset) / rate).ceil() as u32;
        let end = if looping { stop } else { next.start + n };
        let voice = Voice {
            id: next.id,
            cue: next.cue,
            graph: cue.graph,
            bus: cue.bus,
            start: next.start,
            end: next.window.map_or(end, |w| w.until_sample.min(end)),
            looping,
            gain: cue.gain,
            pitch: cue.pitch,
            at: next.at,
            priority: cue.priority,
            range: cue.range,
            initial_pan: 0.,
            initial_attenuation: 1.,
            levels: Levels::default(),
        };
        live.push(jobs.len());
        jobs.push(Playback {
            voice,
            clip,
            source: reader,
            origin: if next.rise.is_some() {
                request.loop_origin
            } else {
                0
            },
            duck: cue.duck,
            meter: Default::default(),
            filter: Filter::new(Mode::Lowpass, std::f32::consts::FRAC_1_SQRT_2),
            rise: next.rise.unwrap_or(0.),
            keys: [Location::default(); 2],
        });
    }
    let work: u64 = jobs
        .iter()
        .map(|p| {
            let v = &p.voice;
            let rate = 1 + u64::from(v.at.is_some()) * 2 + u64::from(p.source.interpolated()) * 12;
            u64::from(v.end.min(stop) - v.start) * rate
        })
        .sum();
    if work > 120_000_000 {
        return Err("mix exceeds 120 million voice units. Shorten the mix or reduce simultaneous detuned and spatialized voices".into());
    }
    Ok((jobs, drops))
}
