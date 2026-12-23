//! Deterministic beat-synchronous adaptive score clock and transition machine.
//!
//! Native Rust port of `runtime.psy`'s score engine using exact 128-bit integer
//! milli-BPM arithmetic on the 48 kHz sample clock (800 samples per 60 Hz tick).

use crate::schema::MusicConfig;
use serde::{Deserialize, Serialize};
use world::Result;

pub const TICK_SAMPLES: u64 = world::audio::TICK as u64;
const SAMPLES_PER_MINUTE_MILLI: u128 = 2_880_000_000;

/// Exact 48 kHz sample position for `beat` relative to `anchor`, using integer
/// milli-BPM to avoid cumulative rounding drift across arbitrarily long sessions.
pub fn sample_at(milli_bpm: u64, beat: u64, anchor: u64) -> Result<u64> {
    if !(30_000..=300_000).contains(&milli_bpm) {
        return Err("milliBpm outside 30000..=300000".into());
    }
    let mb = u128::from(milli_bpm);
    let b = u128::from(beat);
    let k = b / mb;
    let rem = b - k * mb;
    // Matches `Math.floor((rem * 2880000000 + milliBpm * 0.5) / milliBpm)` exactly
    // for both even and odd milliBpm.
    let frac = (rem * SAMPLES_PER_MINUTE_MILLI * 2 + mb) / (2 * mb);
    let total = u128::from(anchor) + k * SAMPLES_PER_MINUTE_MILLI + frac;
    u64::try_from(total).map_err(|_| "sample clock overflow".into())
}

/// Floor beat index at sample `now` relative to `anchor`.
pub fn beat_at(milli_bpm: u64, now: u64, anchor: u64) -> u64 {
    if now <= anchor || milli_bpm == 0 {
        return 0;
    }
    let delta = u128::from(now - anchor);
    let mb = u128::from(milli_bpm);
    let mut i = ((delta * mb) / SAMPLES_PER_MINUTE_MILLI) as u64;
    if i > 0 && sample_at(milli_bpm, i, anchor).unwrap_or(u64::MAX) > now {
        i -= 1;
    }
    if sample_at(milli_bpm, i + 1, anchor).unwrap_or(u64::MAX) <= now {
        i += 1;
    }
    i
}

/// Next quantized beat boundary at or after `now` for `quantum` in `1..=64`.
pub fn boundary(milli_bpm: u64, now: u64, anchor: u64, quantum: u32) -> Result<(u64, u64)> {
    if !(1..=64).contains(&quantum) {
        return Err("quantizeBeats outside 1..=64".into());
    }
    let q = u64::from(quantum);
    let mut beat = (beat_at(milli_bpm, now, anchor) / q) * q;
    let mut sample = sample_at(milli_bpm, beat, anchor)?;
    if sample < now {
        beat += q;
        sample = sample_at(milli_bpm, beat, anchor)?;
    }
    Ok((beat, sample))
}

/// Emitted deterministic audio mixer command for a committed simulation tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AudioCommand {
    Sound {
        cue: String,
        instance: String,
        bus: String,
        priority: u8,
        offset_samples: u32,
        start_id: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        at: Option<[f32; 3]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        gain: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pitch: Option<f32>,
    },
    StopSound {
        instance: String,
        offset_samples: u32,
    },
    SoundParameter {
        id: String,
        value: f32,
        offset_samples: u32,
    },
}

/// Per-tick bounded command queue preserving starts/stops/score transitions over
/// lower-priority Doppler rate updates (matching `runtime.psy::transport`).
#[derive(Clone, Debug)]
pub struct CommandBus {
    budget: u32,
    pub commands: Vec<AudioCommand>,
    next_start_id: u64,
}

impl CommandBus {
    pub fn new(budget: u32, next_start_id: u64) -> Self {
        Self {
            budget,
            commands: Vec::new(),
            next_start_id,
        }
    }

    pub fn remaining(&self) -> u32 {
        self.budget.saturating_sub(self.commands.len() as u32)
    }

    pub fn count(&self) -> u32 {
        self.commands.len() as u32
    }

    pub fn next_start_id(&self) -> u64 {
        self.next_start_id
    }

    pub fn emit_sound(
        &mut self,
        cue: impl Into<String>,
        instance: impl Into<String>,
        bus: impl Into<String>,
        priority: u8,
        offset_samples: u32,
        at: Option<[f32; 3]>,
        gain: Option<f32>,
        pitch: Option<f32>,
    ) -> u64 {
        let start_id = self.next_start_id;
        self.next_start_id = self.next_start_id.wrapping_add(1).max(1);
        self.commands.push(AudioCommand::Sound {
            cue: cue.into(),
            instance: instance.into(),
            bus: bus.into(),
            priority,
            offset_samples,
            start_id,
            at,
            gain,
            pitch,
        });
        start_id
    }

    pub fn emit_stop(&mut self, instance: impl Into<String>, offset_samples: u32) {
        self.commands.push(AudioCommand::StopSound {
            instance: instance.into(),
            offset_samples,
        });
    }

    pub fn emit_param(&mut self, id: impl Into<String>, value: f32, offset_samples: u32) {
        let value = if value == 0.0 { 0.0 } else { value };
        self.commands.push(AudioCommand::SoundParameter {
            id: id.into(),
            value,
            offset_samples,
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTransition {
    pub section: String,
    pub beat: u64,
    pub sample: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletedTransition {
    pub from: String,
    pub to: String,
    pub beat: u64,
    pub sample: u64,
    pub end: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScoreStepRequest {
    pub music: Option<bool>,
    pub section: Option<String>,
    pub quantize_beats: Option<u32>,
}

/// Durable deterministic adaptive music score state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreRuntime {
    pub current: String,
    pub wanted: bool,
    pub playing: bool,
    pub anchor: u64,
    pub pending: Option<PendingTransition>,
    pub last: Option<CompletedTransition>,
    pub changes: u32,
    pub starts: u32,
    pub active_voices: u32,
    pub beat: u64,
    pub bar: u64,
    pub beat_in_bar: u32,
}

impl ScoreRuntime {
    pub fn from_config(cfg: &MusicConfig) -> Self {
        Self {
            current: cfg.initial.clone(),
            wanted: true,
            playing: false,
            anchor: 0,
            pending: None,
            last: None,
            changes: 0,
            starts: 0,
            active_voices: 0,
            beat: 0,
            bar: 0,
            beat_in_bar: 0,
        }
    }

    pub fn step(
        &mut self,
        cfg: &MusicConfig,
        req: &ScoreStepRequest,
        now: u64,
        bus: &mut CommandBus,
    ) -> Result<()> {
        if let Some(wanted) = req.music {
            self.wanted = wanted;
        }
        if let Some(sec) = &req.section
            && !cfg.sections.contains_key(sec)
        {
            return Err(format!("unknown score section {sec}"));
        }

        if !self.wanted {
            if self.playing {
                for (stem_id, stem) in &cfg.stems {
                    bus.emit_stop(stem.voice_id(stem_id), 0);
                }
            }
            self.playing = false;
            self.pending = None;
            self.active_voices = 0;
            return Ok(());
        }

        if !self.playing {
            self.anchor = now + u64::from(cfg.offset_samples);
            self.starts = self.starts.saturating_add(1);
            self.playing = true;
            for (stem_id, stem) in &cfg.stems {
                let voice = stem.voice_id(stem_id);
                bus.emit_sound(
                    voice,
                    voice,
                    stem.bus.clone(),
                    5,
                    cfg.offset_samples,
                    None,
                    None,
                    None,
                );
            }
            self.active_voices = cfg.stems.len() as u32;
        }

        let milli_bpm = cfg.milli_bpm();
        if let Some(target) = &req.section {
            if target == &self.current {
                self.pending = None;
            } else if self
                .pending
                .as_ref()
                .is_none_or(|p| p.section != *target)
            {
                let q = req.quantize_beats.unwrap_or(cfg.quantize_beats);
                let (beat, sample) = boundary(milli_bpm, now, self.anchor, q)?;
                self.pending = Some(PendingTransition {
                    section: target.clone(),
                    beat,
                    sample,
                });
            }
        }

        if let Some(due) = self.pending.clone()
            && due.sample < now + TICK_SAMPLES
        {
            if due.sample < now {
                return Err("late score transition".into());
            }
            let next = &cfg.sections[&due.section];
            let prev = &cfg.sections[&self.current];
            let offset = (due.sample - now) as u32;
            for (stem_id, stem) in &cfg.stems {
                let gain = next.get(stem_id).copied().unwrap_or(0.0);
                let old = prev.get(stem_id).copied().unwrap_or(0.0);
                if (gain - old).abs() > 0.0 {
                    bus.emit_param(stem.level_id(stem_id), gain, offset);
                }
            }
            self.last = Some(CompletedTransition {
                from: self.current.clone(),
                to: due.section.clone(),
                beat: due.beat,
                sample: due.sample,
                end: due.sample + u64::from(cfg.fade_frames()),
            });
            self.changes = self.changes.saturating_add(1);
            self.current = due.section;
            self.pending = None;
        }

        self.beat = beat_at(milli_bpm, now + TICK_SAMPLES - 1, self.anchor);
        let meter = u64::from(cfg.beats_per_bar.max(1));
        self.bar = self.beat / meter;
        self.beat_in_bar = (self.beat % meter) as u32;
        Ok(())
    }
}
