//! Listen to a running replay at 60 Hz. Observe each simulated tick before
//! rendering its block, with a constant guard ahead of the mixer. The device
//! receives only the requested PCM16 interval, never preroll or guard frames.
use super::*;

const GUARD: u64 = 512;
const RATE: u64 = 48_000;
const STEP: u64 = RATE / 60;

#[derive(Default)]
pub(super) struct Clip {
    base: u32,
    preroll: u32,
    next: u64,
    limit: u64,
    first: u64,
    end: u64,
    done: u64,
    cursor: usize,
    listeners: u64,
    paths: u64,
    peak: f64,
    power: f64,
    clipped: u64,
    probe: Option<crate::audio::SoundProbe>,
}

impl Clip {
    pub(super) fn new(data: &Value, rate: u64, film: bool) -> JsResult<Self> {
        let tick = data["tick"]
            .as_u64()
            .and_then(|x| u32::try_from(x).ok())
            .ok_or_else(|| err("Invalid audio clip tick"))?;
        let samples = data["samples"].as_u64().unwrap_or(0);
        if film || rate != RATE || !(1..=RATE * 600).contains(&samples) {
            return Err(err("Invalid game capture range"));
        }
        let preroll = if tick <= 1800 { tick } else { 300 };
        let base = tick - preroll;
        let first = GUARD + u64::from(preroll) * STEP;
        let limit = tick.saturating_add(samples.div_ceil(STEP) as u32);
        let limit = if data["recordingTicks"].is_null() {
            u64::from(limit)
        } else {
            let max = data["recordingTicks"]
                .as_u64()
                .filter(|x| *x >= u64::from(tick) && *x <= u64::from(u32::MAX))
                .ok_or_else(|| err("Invalid recording length"))?;
            max.min(u64::from(limit))
        };
        Ok(Self {
            base,
            preroll,
            next: base.into(),
            limit,
            first,
            end: first + samples,
            ..Default::default()
        })
    }

    pub(super) fn begin(&mut self, mixer: &mut Mixer) -> JsResult<()> {
        if let Some(config) = mixer.take_occlusion() {
            self.probe = crate::audio::SoundProbe::open(&config)?;
        }
        mixer.offline_start(self.base, GUARD);
        Ok(())
    }

    pub(super) fn status(&self) -> String {
        let complete = self.done >= self.end && self.next > self.limit;
        let observe = !complete && self.next <= self.limit;
        json!({"baseTick":self.base,"complete":complete,"observe":observe,
            "advance":observe && self.next > u64::from(self.base),"done":self.done,"total":self.end}).to_string()
    }

    fn observe(&mut self, mixer: &mut Mixer, game: &crate::Game, lens: &str) -> JsResult<()> {
        let tick = game.tick();
        if u64::from(tick) != self.next {
            // A replay can end before the end of its audio tail.
            if self.listeners > 0 && u64::from(tick) + 1 == self.next {
                self.next = self.limit + 1;
                return Ok(());
            }
            return Err(err("Capture tick does not match the replay"));
        }
        let camera: Value = world::parse_json(lens).map_err(err)?;
        let eye = mixer::vector(&camera["eye"]).ok_or_else(|| err("Invalid capture listener"))?;
        let events = &game.run.events;
        if self.listeners == 0 && self.base > 0 {
            self.cursor = events.partition_point(|ev| ev.tick < self.base);
        }
        let mut batch: Vec<Value> = events[self.cursor.min(events.len())..]
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let acoustics = match &mut self.probe {
            Some(probe) => probe.measure_batch(game, eye, &mut batch, Some(tick))?,
            None => Value::Null,
        };
        self.paths += acoustics.as_array().map_or(0, |v| v.len() as u64);
        let hud = game.run.hud();
        let play = &hud["play"];
        let tension = play["tension"]
            .as_f64()
            .or_else(|| hud["tension"].as_f64())
            .unwrap_or(0.)
            .clamp(0., 1.);
        let cursors = play["soundCursors"]
            .as_object()
            .or_else(|| hud["soundCursors"].as_object());
        mixer.offline_tick(
            tick,
            GUARD + (self.next - u64::from(self.base)) * STEP,
            &mixer::heard(&camera, &play["soundFrame"]),
            tension,
            cursors,
            &batch,
            &acoustics,
            tick == self.base,
        );
        self.cursor = events.len();
        self.listeners += 1;
        self.next += 1;
        Ok(())
    }

    fn render(&mut self, booth: &mut Booth, count: u64) -> JsResult<Vec<u8>> {
        let mut pcm = vec![0.; count as usize * 2];
        booth.render(&mut pcm, 2);
        if let Some(error) = booth.engine.stream.as_ref().and_then(|s| s.error.as_ref()) {
            return Err(err(error));
        }
        let skip = self.first.saturating_sub(self.done).min(count);
        let mut bytes = Vec::with_capacity((count - skip) as usize * 4);
        for &sample in &pcm[skip as usize * 2..] {
            if !sample.is_finite() {
                return Err(err("Nonfinite PCM output"));
            }
            let v = f64::from(sample);
            self.peak = self.peak.max(v.abs());
            self.power += v * v;
            self.clipped += u64::from(v.abs() > 1.);
            let q = (v * 32768.).round().clamp(-32768., 32767.) as i16;
            bytes.extend_from_slice(&q.to_le_bytes());
        }
        self.done += count;
        Ok(bytes)
    }

    pub(super) fn report(&self, mixer: &mut Mixer) -> Value {
        let mixed = mixer.offline_summary();
        let n = self.done.saturating_sub(self.first);
        let rms = if n > 0 {
            (self.power / (2 * n) as f64).sqrt()
        } else {
            0.
        };
        json!({"rate":RATE,"samples":n,"offset":self.first-GUARD,"channels":2,"layout":"L R",
            "bits":16,"peak":self.peak,"clipped":self.clipped,"rms":rms,"events":mixed["events"],
            "cues":mixed["cues"],"beats":mixed["beats"],"voices":mixed["cues"],
            "dropped":mixed["dropped"],"duplicates":mixed["duplicates"],"stolen":mixed["stolen"],
            "late":mixed["late"],"maxDriftSamples":mixed["maxDriftSamples"],
            "continuous":mixed["continuous"],"eventCount":mixed["events"],"listenerCount":self.listeners,
            "prerollTicks":self.preroll,"files":mixed["files"],"stem":"mix","acoustics":self.paths})
    }
}

#[wasm_bindgen]
impl SoundPlayer {
    /// The calling host seeks once, then advances exactly when status requests it.
    #[wasm_bindgen(js_name=recordGame)]
    pub fn record_game(&mut self, game: &crate::Game, lens: &str) -> JsResult<Vec<u8>> {
        let clip = self
            .clip
            .as_mut()
            .ok_or_else(|| err("Game capture is not configured"))?;
        let (mixer, booth) = self
            .live
            .as_mut()
            .ok_or_else(|| err("Sound player is not ready"))?;
        if clip.done >= clip.end && clip.next > clip.limit {
            return Err(err("Game capture is complete"));
        }
        if clip.next <= clip.limit {
            clip.observe(mixer, game, lens)?;
        }
        let count = if clip.next <= clip.limit { STEP } else { 4096 }.min(clip.end - clip.done);
        if count == 0 {
            return Ok(Vec::new());
        }
        let bytes = clip.render(booth, count)?;
        self.frame += count;
        Ok(bytes)
    }
}
