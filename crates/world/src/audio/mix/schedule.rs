use super::*;
use resample::Reader;
/// The most work one mix may ask for, in voice units. Voices are mixed as they
/// sound, so only the time of the call grows with the total, and
/// `graphMix.voices` already bounds how many sound at once. This is the default
/// 64 voices for 30 seconds, all placed in 3D and resampled.
const WORK: u64 = 64 * 23 * 30 * RATE as u64;

pub(super) struct Playback {
    pub voice: Voice,
    pub duck: bool,
    pub meter: Meter,
    clip: Arc<Clip>,
    source: Reader,
    origin: u64,
    filter: Filter,
    rise: f32,
    keys: [Location; 2],
    pub spatial: Option<Box<Renderer>>,
    velocity: Vec3,
    travelled: f64,
}
impl Playback {
    /// Rendered in 3D, outside the listener's own room send.
    pub fn placed(&self) -> bool {
        self.spatial.is_some()
    }
    pub fn orient(&mut self, left: &Key, right: &Key) {
        if self.spatial.is_some() {
            return;
        }
        let at = self.voice.at;
        let range = self.voice.range;
        self.keys = [left.locate(at, range), right.locate(at, range)];
    }
    pub fn mix(
        &mut self,
        i: u32,
        alpha: f32,
        tension: f32,
        metered: bool,
        keys: &[Key],
        rooms: Option<&mut Rooms>,
    ) -> Vec2 {
        let s = &mut self.voice;
        let now = u64::from(i);
        let power = s.gain * (1. + tension * self.rise);
        if let Some(r) = &mut self.spatial {
            if now == s.start || i % BLOCK == 0 {
                let (origin, velocity, start) = (Vec3::from(s.at.unwrap_or_default()), self.velocity, s.start);
                let place = |t: u64| origin + velocity * (t.saturating_sub(start) as f32 / HZ);
                if now == start {
                    r.retarget(&Key::at(keys, now), place(now), velocity, now, 0);
                    s.initial_pan = Vec2::from_angle(r.placed.azimuth.to_radians()).y;
                    s.initial_attenuation = r.placed.attenuation;
                }
                let next = u64::from((i / BLOCK + 1) * BLOCK);
                r.retarget(&Key::at(keys, next), place(next), velocity, now, (next - now) as u32);
            }
            let dry = if r.moving() {
                let dry = self.source.at(&self.clip, self.travelled);
                self.travelled += self.source.speed() * f64::from(r.rate());
                dry
            } else {
                self.source.sample(&self.clip, self.origin + (now - s.start))
            };
            let frame = r.frame(dry * power, s.bus, rooms);
            if metered {
                self.meter.measure(frame)
            }
            return frame;
        }
        let mut frame = self.source.sample(&self.clip, self.origin + (now - s.start)) * power;
        if s.at.is_some() {
            let location = self.keys[0].interpolate(self.keys[1], alpha);
            if now == s.start {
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
    start: u64,
    options: Binding,
    at: Option<[f32; 3]>,
    rise: Option<f32>,
    window: Option<SourceWindow>,
    velocity: Vec3,
}
impl Pending {
    fn new(event: &Trigger, i: usize, bank: &Bank) -> Result<Self> {
        let key = event.id.clone().unwrap_or_else(|| format!("voice-{i}"));
        let start = when(event.sample, event.tick)?
            .checked_add(u64::from(event.offset_samples))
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
            || event.velocity.is_some_and(|v| !v.iter().all(|x| x.abs() <= 1000.))
        {
            return Err(format!(
                "invalid position, velocity, gain, pitch, range or priority on {key}"
            ));
        }
        if let Some(spatial) = &event.spatial {
            spatial.validate().map_err(|e| format!("{key}: {e}"))?;
            options.spatial = spatial.over(&options.spatial);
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
                || w.until_sample > u64::from(MAX_SAMPLES)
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
            velocity: event.velocity.unwrap_or_default().into(),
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
    scene: Option<&Arc<Scene>>,
    keys: &[Key],
) -> Result<(Vec<Playback>, Vec<Drop>)> {
    if request.events.len() > MAX_EVENTS {
        return Err("at most 1024 cues per mix".into());
    }
    let listener_speed = scene.map_or(0., |_| Key::speed(keys));
    let mut measured = BTreeMap::<&str, Vec<(u64, [f32; 4], Option<DiffractionPath>)>>::new();
    for row in &request.acoustics {
        let entry = measured.entry(&row.voice).or_default();
        entry.push((when(row.sample, row.tick)?, row.row()?, row.diffraction));
    }
    for rows in measured.values_mut() {
        rows.sort_by_key(|r| r.0)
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
                velocity: Vec3::ZERO,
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
    let stop64 = u64::from(stop);
    for next in pending {
        if next.start >= stop64 {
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
        // A sound cursor keeps its own source clock, so it is never shifted.
        let spatial = scene.filter(|_| next.at.is_some()).map(|scene| {
            let (source, listener) = if next.window.is_some() {
                (0., 0.)
            } else {
                (next.velocity.length(), listener_speed)
            };
            let mut r = Renderer::new(scene, &cue.spatial, cue.range, source, listener);
            let rows = measured.get(next.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            let has_diff = rows.iter().any(|(_, _, d)| d.is_some());
            for &(sample, row, diff) in rows {
                r.obstruct(sample, row);
                if has_diff {
                    r.diffract(sample, diff);
                }
            }
            Box::new(r)
        });
        let [slowest, fastest] = spatial.as_ref().map_or([1.; 2], |r| r.bounds());
        let reader = if slowest == 1. && fastest == 1. {
            Reader::new(rate, looping, offset)
        } else {
            Reader::moving(rate, rate * f64::from(fastest), looping, offset)
        };
        let n = ((clip.samples.len() as f64 - offset) / (rate * f64::from(slowest))).ceil() as u64;
        let end = if looping { stop64 } else { next.start.saturating_add(n) };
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
            spatial: None,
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
            spatial,
            velocity: next.velocity,
            travelled: 0.,
        });
    }
    let work: u64 = jobs
        .iter()
        .map(|p| {
            let v = &p.voice;
            let rate = 1
                + u64::from(v.at.is_some()) * 2
                + u64::from(p.source.interpolated()) * 12
                + u64::from(p.spatial.is_some()) * 8;
            (v.end.min(stop64) - v.start) * rate
        })
        .sum();
    if work > WORK {
        return Err(format!(
            "mix needs {} million voice units and may use {}. Shorten it, render it in parts, lower graphMix.voices or play fewer cues at once. Each frame of a voice costs 1 unit, 2 more with at, 8 more under graphMix.spatial and 12 more when pitch or Doppler resamples it",
            work.div_ceil(1_000_000),
            WORK / 1_000_000,
        ));
    }
    Ok((jobs, drops))
}
