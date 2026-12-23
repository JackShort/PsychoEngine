//! Unified schema for `pe-audio`: `game.pluginConfigs["audio"]` (DSP graphs,
//! synthesis presets, soundscapes, acoustic zones, adaptive score layers,
//! room/portal/barrier/emitter acoustics, ambience/mix rules, environment coupling)
//! and entity components (`audio.Emitter`, `audio.Zone`, `audio.Portal`,
//! `audio.Barrier`, `audio.Listener`).
//!
//! Spatial quantities use SI metres, velocities m/s, gains linear or dB as named,
//! frequencies Hz, times ms/seconds, and sample offsets on the 48 kHz clock.

use crate::dsp_library;
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::{Issue, Project, Result, valid_id};

pub const MAX_STEMS: usize = 16;
pub const MAX_SECTIONS: usize = 32;
pub const MAX_ROOMS: usize = 16;
pub const MAX_PORTALS: usize = 32;
pub const MAX_BARRIERS: usize = 64;
pub const MAX_EMITTERS: usize = 64;
pub const MAX_ZONES: usize = 32;
pub const MAX_SOUNDSCAPES: usize = 16;
pub const MAX_PRESETS: usize = 64;
pub const MAX_LISTENERS: usize = 4;
pub const MAX_QUEUE_PER_EMITTER: usize = 32;
pub const MAX_COMMAND_BUDGET: u32 = 512;
pub const DEFAULT_COMMAND_BUDGET: u32 = 128;

pub const IR_PRESETS: &[&str] = &[
    "room",
    "chamber",
    "hall",
    "cathedral",
    "plate",
    "vault",
    "cavern",
];

pub const VALID_BUSES: &[&str] = &["music", "ambient", "effects", "dialogue", "ui"];

fn default_true() -> bool {
    true
}
fn default_one() -> f32 {
    1.0
}
fn default_max_voices() -> u32 {
    64
}
fn default_duck() -> f32 {
    0.34
}
fn default_command_budget() -> u32 {
    DEFAULT_COMMAND_BUDGET
}
fn default_meter() -> u32 {
    4
}
fn default_quantum() -> u32 {
    1
}
fn default_speed() -> f32 {
    343.0
}
fn default_rays() -> u32 {
    5
}
fn default_every() -> u32 {
    3
}
fn default_mask() -> u32 {
    u32::MAX
}
fn default_motion_ms() -> f32 {
    45.0
}
fn default_room_ms() -> f32 {
    220.0
}
fn default_radius() -> f32 {
    0.32
}
fn default_range() -> f32 {
    90.0
}
fn default_loss_db() -> f32 {
    18.0
}
fn default_cutoff_hz() -> f32 {
    1250.0
}
fn default_portal_loss_db() -> f32 {
    2.0
}
fn default_portal_cutoff_hz() -> f32 {
    14000.0
}
fn default_max_ratio() -> f64 {
    1.5
}
fn default_doppler_smooth_ms() -> f32 {
    24.0
}
fn default_zone_fade() -> f32 {
    1.0
}
fn default_zone_send() -> f32 {
    0.35
}
fn default_zone_size() -> f32 {
    0.5
}
fn default_zone_damping() -> f32 {
    0.45
}
fn default_zone_extents() -> [f32; 3] {
    [4.0, 3.0, 4.0]
}
fn default_music_bus() -> String {
    "music".to_string()
}
fn default_effects_bus() -> String {
    "effects".to_string()
}
fn default_ambient_bus() -> String {
    "ambient".to_string()
}
fn default_tail_ms() -> f32 {
    1200.0
}
fn default_max_wind_mps() -> f32 {
    25.0
}
fn default_underwater_cutoff() -> f32 {
    420.0
}
fn default_underwater_gain() -> f32 {
    0.55
}
fn default_water_radius() -> f32 {
    24.0
}
fn default_wind_reference() -> f32 {
    20.0
}
fn default_ear_offset() -> [f32; 3] {
    [0.0, 1.6, 0.0]
}

pub(crate) fn valid_point3(p: [f32; 3]) -> bool {
    p.into_iter().all(|v| v.is_finite() && v.abs() <= 100_000.0)
}

pub(crate) fn valid_bus(bus: &str) -> bool {
    VALID_BUSES.contains(&bus)
}

pub(crate) fn valid_ident_name(s: &str) -> bool {
    let first = s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
    first
        && s.len() <= 32
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(
            s,
            "constructor"
                | "prototype"
                | "toString"
                | "hasOwnProperty"
                | "valueOf"
                | "toLocaleString"
                | "isPrototypeOf"
                | "propertyIsEnumerable"
        )
}

fn check_f32(v: f32, lo: f32, hi: f32, label: &str) -> Result<()> {
    if !v.is_finite() || !(lo..=hi).contains(&v) {
        return Err(format!("{label} must be finite within [{lo}, {hi}]"));
    }
    Ok(())
}

// ============================================================================
// Project-level Configuration (`game.pluginConfigs["audio"]`)
// ============================================================================

/// Mix bus gains, voice ceiling, dialogue ducking, and per-tick command budget.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MixRules {
    pub max_voices: u32,
    pub master: f32,
    pub music: f32,
    pub ambient: f32,
    pub effects: f32,
    pub dialogue: f32,
    pub ui: f32,
    pub duck: f32,
    pub command_budget: u32,
}

impl Default for MixRules {
    fn default() -> Self {
        Self {
            max_voices: default_max_voices(),
            master: default_one(),
            music: default_one(),
            ambient: default_one(),
            effects: default_one(),
            dialogue: default_one(),
            ui: default_one(),
            duck: default_duck(),
            command_budget: default_command_budget(),
        }
    }
}

impl MixRules {
    pub fn validate(&self) -> Result<()> {
        if !(1..=world::audio::MAX_VOICES as u32).contains(&self.max_voices) {
            return Err(format!(
                "audio.mix.maxVoices must be within 1..={}",
                world::audio::MAX_VOICES
            ));
        }
        if !(1..=MAX_COMMAND_BUDGET).contains(&self.command_budget) {
            return Err(format!(
                "audio.mix.commandBudget must be within 1..={MAX_COMMAND_BUDGET}"
            ));
        }
        check_f32(self.master, 0.0, 4.0, "audio.mix.master")?;
        check_f32(self.music, 0.0, 4.0, "audio.mix.music")?;
        check_f32(self.ambient, 0.0, 4.0, "audio.mix.ambient")?;
        check_f32(self.effects, 0.0, 4.0, "audio.mix.effects")?;
        check_f32(self.dialogue, 0.0, 4.0, "audio.mix.dialogue")?;
        check_f32(self.ui, 0.0, 4.0, "audio.mix.ui")?;
        check_f32(self.duck, 0.0, 1.0, "audio.mix.duck")?;
        Ok(())
    }

    pub fn bus_gain(&self, bus: &str) -> f32 {
        let b = match bus {
            "music" => self.music,
            "ambient" => self.ambient,
            "effects" => self.effects,
            "dialogue" => self.dialogue,
            "ui" => self.ui,
            _ => 1.0,
        };
        self.master * b
    }
}

/// Music stem descriptor for beat-synchronous adaptive scores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StemConfig {
    /// Cue/graph voice ID (defaults to `<stem_id>` when omitted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// Gain parameter ID (defaults to `<voice>_amp` when omitted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level_param: Option<String>,
    pub pan: f32,
    #[serde(default = "default_music_bus")]
    pub bus: String,
}

impl Default for StemConfig {
    fn default() -> Self {
        Self {
            voice: None,
            level_param: None,
            pan: 0.0,
            bus: default_music_bus(),
        }
    }
}

impl StemConfig {
    pub fn voice_id<'a>(&'a self, stem_id: &'a str) -> &'a str {
        self.voice.as_deref().unwrap_or(stem_id)
    }

    pub fn level_id(&self, stem_id: &str) -> String {
        self.level_param
            .clone()
            .unwrap_or_else(|| format!("{}_amp", self.voice_id(stem_id)))
    }
}

/// Beat-synchronous adaptive score clock and stem/section transition table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MusicConfig {
    pub bpm: f64,
    #[serde(default = "default_meter")]
    pub beats_per_bar: u32,
    #[serde(default = "default_quantum")]
    pub quantize_beats: u32,
    #[serde(default = "default_one")]
    pub fade_beats: f32,
    #[serde(default)]
    pub offset_samples: u32,
    pub initial: String,
    pub stems: BTreeMap<String, StemConfig>,
    pub sections: BTreeMap<String, BTreeMap<String, f32>>,
}

impl MusicConfig {
    pub fn milli_bpm(&self) -> u64 {
        (self.bpm * 1000.0).round() as u64
    }

    pub fn fade_frames(&self) -> u32 {
        let fade_ms = (f64::from(self.fade_beats) * 60_000.0 / self.bpm) as f32;
        (fade_ms * 48.0).round().max(0.0) as u32
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_STEMS).contains(&self.stems.len()) {
            return Err(format!("audio.music.stems requires 1..={MAX_STEMS} entries"));
        }
        if !(1..=MAX_SECTIONS).contains(&self.sections.len()) {
            return Err(format!(
                "audio.music.sections requires 1..={MAX_SECTIONS} entries"
            ));
        }
        for (id, stem) in &self.stems {
            if !valid_ident_name(id) {
                return Err(format!("audio.music.stems.{id}: invalid identifier"));
            }
            if let Some(v) = &stem.voice
                && !valid_id(v)
            {
                return Err(format!("audio.music.stems.{id}.voice: invalid id"));
            }
            if let Some(p) = &stem.level_param
                && !valid_id(p)
            {
                return Err(format!("audio.music.stems.{id}.levelParam: invalid id"));
            }
            check_f32(stem.pan, -1.0, 1.0, &format!("audio.music.stems.{id}.pan"))?;
            if !valid_bus(&stem.bus) {
                return Err(format!("audio.music.stems.{id}.bus: unknown bus {}", stem.bus));
            }
        }
        for (sec_id, gains) in &self.sections {
            if !valid_ident_name(sec_id) {
                return Err(format!("audio.music.sections.{sec_id}: invalid identifier"));
            }
            for (stem_id, &gain) in gains {
                if !self.stems.contains_key(stem_id) {
                    return Err(format!(
                        "audio.music.sections.{sec_id}: unknown stem {stem_id}"
                    ));
                }
                check_f32(gain, 0.0, 2.0, &format!("audio.music.sections.{sec_id}.{stem_id}"))?;
            }
        }
        if !self.sections.contains_key(&self.initial) {
            return Err("audio.music.initial must name a declared section".into());
        }
        if !self.bpm.is_finite() {
            return Err("audio.music.bpm must be finite".into());
        }
        let milli = (self.bpm * 1000.0).round();
        if !(30_000.0..=300_000.0).contains(&milli) || (self.bpm * 1000.0 - milli).abs() >= 1e-6 {
            return Err("audio.music.bpm must be within 30..=300 with up to 3 decimals".into());
        }
        if !(1..=16).contains(&self.beats_per_bar) {
            return Err("audio.music.beatsPerBar must be within 1..=16".into());
        }
        if !(1..=64).contains(&self.quantize_beats) {
            return Err("audio.music.quantizeBeats must be within 1..=64".into());
        }
        if self.offset_samples >= world::audio::TICK {
            return Err("audio.music.offsetSamples must be within 0..=799".into());
        }
        if !self.fade_beats.is_finite() || self.fade_beats < 0.0 {
            return Err("audio.music.fadeBeats must be finite and >= 0".into());
        }
        let fade_ms = (f64::from(self.fade_beats) * 60_000.0 / self.bpm) as f32;
        check_f32(fade_ms, 0.0, 10_000.0, "audio.music fade time ms")?;
        Ok(())
    }
}

/// Room reverb / acoustic zone definition inside `AcousticsConfig`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RoomConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(default = "default_zone_send")]
    pub send: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir: Option<String>,
    /// Optional spatial AABB center for automatic listener/emitter room assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<[f32; 3]>,
    /// Optional spatial AABB half-extents (required when `center` is set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half_extents: Option<[f32; 3]>,
    #[serde(default = "default_zone_fade")]
    pub fade: f32,
}

impl Default for RoomConfig {
    fn default() -> Self {
        Self {
            size: Some(default_zone_size()),
            send: default_zone_send(),
            ir: None,
            center: None,
            half_extents: None,
            fade: default_zone_fade(),
        }
    }
}

impl RoomConfig {
    pub fn validate(&self, id: &str) -> Result<()> {
        check_f32(self.send, 0.0, 1.0, &format!("audio.acoustics.rooms.{id}.send"))?;
        if let Some(ir) = &self.ir {
            if !IR_PRESETS.contains(&ir.as_str()) {
                return Err(format!(
                    "audio.acoustics.rooms.{id}.ir must be one of {}",
                    IR_PRESETS.join(", ")
                ));
            }
            if let Some(sz) = self.size {
                check_f32(sz, 0.0, 1.0, &format!("audio.acoustics.rooms.{id}.size"))?;
            }
        } else {
            let sz = self
                .size
                .ok_or_else(|| format!("audio.acoustics.rooms.{id} requires size or ir"))?;
            check_f32(sz, 0.0, 1.0, &format!("audio.acoustics.rooms.{id}.size"))?;
        }
        match (self.center, self.half_extents) {
            (Some(c), Some(h)) => {
                if !valid_point3(c) {
                    return Err(format!("audio.acoustics.rooms.{id}.center out of bounds"));
                }
                for &v in &h {
                    check_f32(v, 0.1, 10_000.0, &format!("audio.acoustics.rooms.{id}.halfExtents"))?;
                }
                check_f32(self.fade, 0.0, 1000.0, &format!("audio.acoustics.rooms.{id}.fade"))?;
            }
            (None, None) => {}
            _ => {
                return Err(format!(
                    "audio.acoustics.rooms.{id} requires both center and halfExtents when spatially bounded"
                ));
            }
        }
        Ok(())
    }
}

/// Portal connecting two acoustic rooms with open/closed state and transmission loss.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PortalConfig {
    pub from: String,
    pub to: String,
    pub at: [f32; 3],
    #[serde(default = "default_true")]
    pub open: bool,
    #[serde(default = "default_portal_loss_db")]
    pub loss_db: f32,
    #[serde(default = "default_portal_cutoff_hz")]
    pub cutoff_hz: f32,
}

/// Barrier material attenuation & low-pass cutoff for occlusion ray hits.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BarrierMaterial {
    #[serde(default = "default_loss_db")]
    pub loss_db: f32,
    #[serde(default = "default_cutoff_hz")]
    pub cutoff_hz: f32,
}

impl Default for BarrierMaterial {
    fn default() -> Self {
        Self {
            loss_db: default_loss_db(),
            cutoff_hz: default_cutoff_hz(),
        }
    }
}

impl BarrierMaterial {
    pub fn validate(&self, label: &str) -> Result<()> {
        check_f32(self.loss_db, 0.0, 96.0, &format!("{label}.lossDb"))?;
        check_f32(self.cutoff_hz, 80.0, 20_000.0, &format!("{label}.cutoffHz"))?;
        Ok(())
    }

    pub fn linear_gain(self) -> f32 {
        crate::dsp::gain(-self.loss_db)
    }
}

/// Doppler configuration for sustained moving emitters.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct DopplerConfig {
    #[serde(default = "default_max_ratio")]
    pub max_ratio: f64,
    #[serde(default = "default_doppler_smooth_ms")]
    pub smooth_ms: f32,
}

impl Default for DopplerConfig {
    fn default() -> Self {
        Self {
            max_ratio: default_max_ratio(),
            smooth_ms: default_doppler_smooth_ms(),
        }
    }
}

impl DopplerConfig {
    pub fn validate(&self, label: &str) -> Result<()> {
        if !self.max_ratio.is_finite() || !(1.01..=2.0).contains(&self.max_ratio) {
            return Err(format!("{label}.maxRatio must be within 1.01..=2.0"));
        }
        check_f32(self.smooth_ms, 0.0, 1000.0, &format!("{label}.smoothMs"))?;
        Ok(())
    }

    pub fn bounds(self) -> (f64, f64) {
        let low = (1e6 / self.max_ratio).ceil() / 1e6;
        let high = (1e6 * self.max_ratio).floor() / 1e6;
        (low, high)
    }
}

/// Configured acoustic emitter in `game.pluginConfigs["audio"].acoustics.emitters`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConfiguredEmitter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    pub at: [f32; 3],
    pub room: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub pulse: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pulse_frames: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_ms: Option<f32>,
    #[serde(default = "default_radius")]
    pub radius: f32,
    #[serde(default = "default_range")]
    pub range: f32,
    #[serde(default = "default_one")]
    pub reference: f32,
    #[serde(default = "default_one")]
    pub gain: f32,
    #[serde(default = "default_effects_bus")]
    pub bus: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doppler: Option<DopplerConfig>,
}

/// Geometric room, portal, barrier, ray-fan occlusion, and Doppler acoustics config.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AcousticsConfig {
    pub rooms: BTreeMap<String, RoomConfig>,
    pub portals: BTreeMap<String, PortalConfig>,
    pub barriers: BTreeMap<String, BarrierMaterial>,
    pub unknown: BarrierMaterial,
    pub emitters: BTreeMap<String, ConfiguredEmitter>,
    pub mask: u32,
    pub terrain: bool,
    pub speed_mps: f32,
    pub rays: u32,
    pub every_ticks: u32,
    pub motion_ms: f32,
    pub room_ms: f32,
}

impl Default for AcousticsConfig {
    fn default() -> Self {
        Self {
            rooms: BTreeMap::new(),
            portals: BTreeMap::new(),
            barriers: BTreeMap::new(),
            unknown: BarrierMaterial::default(),
            emitters: BTreeMap::new(),
            mask: default_mask(),
            terrain: default_true(),
            speed_mps: default_speed(),
            rays: default_rays(),
            every_ticks: default_every(),
            motion_ms: default_motion_ms(),
            room_ms: default_room_ms(),
        }
    }
}

impl AcousticsConfig {
    pub fn validate(&self) -> Result<()> {
        if self.rooms.len() > MAX_ROOMS {
            return Err(format!("audio.acoustics.rooms supports at most {MAX_ROOMS} entries"));
        }
        if self.portals.len() > MAX_PORTALS {
            return Err(format!(
                "audio.acoustics.portals supports at most {MAX_PORTALS} entries"
            ));
        }
        if self.barriers.len() > MAX_BARRIERS {
            return Err(format!(
                "audio.acoustics.barriers supports at most {MAX_BARRIERS} entries"
            ));
        }
        if self.emitters.len() > MAX_EMITTERS {
            return Err(format!(
                "audio.acoustics.emitters supports at most {MAX_EMITTERS} entries"
            ));
        }
        if !matches!(self.rays, 1 | 3 | 5) {
            return Err("audio.acoustics.rays must be 1, 3, or 5".into());
        }
        if !(1..=60).contains(&self.every_ticks) {
            return Err("audio.acoustics.everyTicks must be within 1..=60".into());
        }
        if self.mask == 0 {
            return Err("audio.acoustics.mask cannot be 0".into());
        }
        check_f32(self.speed_mps, 50.0, 3000.0, "audio.acoustics.speedMps")?;
        check_f32(self.motion_ms, 0.0, 1000.0, "audio.acoustics.motionMs")?;
        check_f32(self.room_ms, 0.0, 10_000.0, "audio.acoustics.roomMs")?;
        self.unknown.validate("audio.acoustics.unknown")?;

        for (id, room) in &self.rooms {
            if !valid_ident_name(id) {
                return Err(format!("audio.acoustics.rooms.{id}: invalid identifier"));
            }
            room.validate(id)?;
        }
        for (id, portal) in &self.portals {
            if !valid_ident_name(id) {
                return Err(format!("audio.acoustics.portals.{id}: invalid identifier"));
            }
            if portal.from == portal.to
                || (!self.rooms.is_empty()
                    && (!self.rooms.contains_key(&portal.from)
                        || !self.rooms.contains_key(&portal.to)))
            {
                return Err(format!(
                    "audio.acoustics.portals.{id}: must connect two distinct declared rooms"
                ));
            }
            if !valid_point3(portal.at) {
                return Err(format!("audio.acoustics.portals.{id}.at out of bounds"));
            }
            check_f32(portal.loss_db, 0.0, 96.0, &format!("audio.acoustics.portals.{id}.lossDb"))?;
            check_f32(
                portal.cutoff_hz,
                80.0,
                20_000.0,
                &format!("audio.acoustics.portals.{id}.cutoffHz"),
            )?;
        }
        for (id, mat) in &self.barriers {
            if id != "@terrain" && !valid_id(id) {
                return Err(format!("audio.acoustics.barriers.{id}: invalid body ID"));
            }
            mat.validate(&format!("audio.acoustics.barriers.{id}"))?;
        }
        for (id, em) in &self.emitters {
            if !valid_ident_name(id) {
                return Err(format!("audio.acoustics.emitters.{id}: invalid identifier"));
            }
            if let Some(v) = &em.voice
                && !valid_id(v)
            {
                return Err(format!("audio.acoustics.emitters.{id}.voice: invalid id"));
            }
            if !valid_point3(em.at) {
                return Err(format!("audio.acoustics.emitters.{id}.at out of bounds"));
            }
            if !self.rooms.is_empty() && !self.rooms.contains_key(&em.room) {
                return Err(format!(
                    "audio.acoustics.emitters.{id}.room: unknown room {}",
                    em.room
                ));
            }
            if let Some(body) = &em.body
                && !valid_id(body)
            {
                return Err(format!("audio.acoustics.emitters.{id}.body: invalid id"));
            }
            check_f32(em.radius, 0.0, 50.0, &format!("audio.acoustics.emitters.{id}.radius"))?;
            check_f32(em.range, 0.1, 10_000.0, &format!("audio.acoustics.emitters.{id}.range"))?;
            check_f32(
                em.reference,
                0.05,
                em.range,
                &format!("audio.acoustics.emitters.{id}.reference"),
            )?;
            check_f32(em.gain, 0.0, 2.0, &format!("audio.acoustics.emitters.{id}.gain"))?;
            if !valid_bus(&em.bus) {
                return Err(format!("audio.acoustics.emitters.{id}.bus: unknown bus {}", em.bus));
            }
            if em.pulse && em.doppler.is_some() {
                return Err(format!(
                    "audio.acoustics.emitters.{id}: doppler requires a sustained source"
                ));
            }
            if let Some(tail) = em.tail_ms {
                if !em.pulse {
                    return Err(format!(
                        "audio.acoustics.emitters.{id}: tailMs applies to pulse emitters only"
                    ));
                }
                check_f32(tail, 0.0, 10_000.0, &format!("audio.acoustics.emitters.{id}.tailMs"))?;
            }
            if let Some(d) = &em.doppler {
                d.validate(&format!("audio.acoustics.emitters.{id}.doppler"))?;
            }
        }
        // Validate bounded simple routes (<= 3 paths per room pair, <= 4 hops).
        crate::acoustics::compile_routes(&self.rooms, &self.portals)?;
        Ok(())
    }
}

/// Spatial acoustic zone (reverb & soundscape volume with smooth edge fade).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AcousticZoneConfig {
    pub id: String,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    #[serde(default = "default_zone_fade")]
    pub fade: f32,
    #[serde(default = "default_zone_send")]
    pub send: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowpass_hz: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundscape: Option<String>,
    #[serde(default)]
    pub priority: i32,
}

impl AcousticZoneConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(format!("audio.zones.{}: invalid id", self.id));
        }
        if !valid_point3(self.center) {
            return Err(format!("audio.zones.{}.center out of bounds", self.id));
        }
        for &v in &self.half_extents {
            check_f32(v, 0.1, 10_000.0, &format!("audio.zones.{}.halfExtents", self.id))?;
        }
        check_f32(self.fade, 0.0, 1000.0, &format!("audio.zones.{}.fade", self.id))?;
        check_f32(self.send, 0.0, 1.0, &format!("audio.zones.{}.send", self.id))?;
        if let Some(r) = self.room {
            check_f32(r, 0.0, 1.0, &format!("audio.zones.{}.room", self.id))?;
        }
        if let Some(d) = self.damping {
            check_f32(d, 0.0, 1.0, &format!("audio.zones.{}.damping", self.id))?;
        }
        if let Some(ir) = &self.ir
            && !IR_PRESETS.contains(&ir.as_str())
        {
            return Err(format!("audio.zones.{}.ir: unknown IR preset {ir}", self.id));
        }
        if let Some(lp) = self.lowpass_hz {
            check_f32(lp, 20.0, 20_000.0, &format!("audio.zones.{}.lowpassHz", self.id))?;
        }
        if let Some(sc) = &self.soundscape
            && !valid_id(sc)
        {
            return Err(format!("audio.zones.{}.soundscape: invalid id", self.id));
        }
        Ok(())
    }
}

/// Weather/water/zone-coupled ambient soundscape layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SoundscapeConfig {
    pub id: String,
    pub cue: String,
    #[serde(default = "default_ambient_bus")]
    pub bus: String,
    #[serde(default)]
    pub base_gain: f32,
    #[serde(default)]
    pub wind_gain: f32,
    #[serde(default)]
    pub rain_gain: f32,
    #[serde(default)]
    pub snow_gain: f32,
    #[serde(default)]
    pub water_gain: f32,
    #[serde(default)]
    pub waterfall_gain: f32,
    #[serde(default)]
    pub underwater_gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    #[serde(default)]
    pub min_wind_mps: f32,
    #[serde(default = "default_max_wind_mps")]
    pub max_wind_mps: f32,
}

impl SoundscapeConfig {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) || !valid_id(&self.cue) {
            return Err(format!("audio.soundscapes.{}: invalid id or cue", self.id));
        }
        if !valid_bus(&self.bus) {
            return Err(format!("audio.soundscapes.{}.bus: unknown bus {}", self.id, self.bus));
        }
        for (name, val) in [
            ("baseGain", self.base_gain),
            ("windGain", self.wind_gain),
            ("rainGain", self.rain_gain),
            ("snowGain", self.snow_gain),
            ("waterGain", self.water_gain),
            ("waterfallGain", self.waterfall_gain),
            ("underwaterGain", self.underwater_gain),
        ] {
            check_f32(val, 0.0, 2.0, &format!("audio.soundscapes.{}.{name}", self.id))?;
        }
        check_f32(
            self.min_wind_mps,
            0.0,
            100.0,
            &format!("audio.soundscapes.{}.minWindMps", self.id),
        )?;
        check_f32(
            self.max_wind_mps,
            self.min_wind_mps + 0.1,
            150.0,
            &format!("audio.soundscapes.{}.maxWindMps", self.id),
        )?;
        if let Some(z) = &self.zone
            && !valid_id(z)
        {
            return Err(format!("audio.soundscapes.{}.zone: invalid id", self.id));
        }
        Ok(())
    }
}

/// Reusable DSP synthesis preset referencing a node in the embedded `dsp.json` library.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SynthPresetConfig {
    pub node: String,
    #[serde(default)]
    pub controls: BTreeMap<String, f32>,
    #[serde(default = "default_effects_bus")]
    pub bus: String,
}

impl SynthPresetConfig {
    pub fn validate(&self, id: &str, lib: &Value) -> Result<()> {
        let Some(node_def) = lib["nodes"].get(&self.node) else {
            return Err(format!(
                "audio.presets.{id}.node: unknown DSP library node {}",
                self.node
            ));
        };
        if !valid_bus(&self.bus) {
            return Err(format!("audio.presets.{id}.bus: unknown bus {}", self.bus));
        }
        for (ctrl, &val) in &self.controls {
            let Some(spec) = node_def["controls"].get(ctrl) else {
                return Err(format!(
                    "audio.presets.{id}.controls.{ctrl}: unknown control for node {}",
                    self.node
                ));
            };
            let lo = spec["min"].as_f64().unwrap_or(0.0) as f32;
            let hi = spec["max"].as_f64().unwrap_or(1.0) as f32;
            check_f32(val, lo, hi, &format!("audio.presets.{id}.controls.{ctrl}"))?;
        }
        Ok(())
    }
}

/// Environment coupling settings linking `AtmosphereField` & `WaterField` to ambient audio.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct EnvironmentCouplingConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_underwater_cutoff")]
    pub underwater_cutoff_hz: f32,
    #[serde(default = "default_underwater_gain")]
    pub underwater_gain: f32,
    #[serde(default = "default_water_radius")]
    pub water_search_radius: f32,
    #[serde(default = "default_wind_reference")]
    pub wind_reference_mps: f32,
}

impl Default for EnvironmentCouplingConfig {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            underwater_cutoff_hz: default_underwater_cutoff(),
            underwater_gain: default_underwater_gain(),
            water_search_radius: default_water_radius(),
            wind_reference_mps: default_wind_reference(),
        }
    }
}

impl EnvironmentCouplingConfig {
    pub fn validate(&self) -> Result<()> {
        check_f32(
            self.underwater_cutoff_hz,
            80.0,
            20_000.0,
            "audio.environment.underwaterCutoffHz",
        )?;
        check_f32(
            self.underwater_gain,
            0.0,
            2.0,
            "audio.environment.underwaterGain",
        )?;
        check_f32(
            self.water_search_radius,
            0.5,
            200.0,
            "audio.environment.waterSearchRadius",
        )?;
        check_f32(
            self.wind_reference_mps,
            1.0,
            100.0,
            "audio.environment.windReferenceMps",
        )?;
        Ok(())
    }
}

/// Project-level configuration stored under `game.pluginConfigs["audio"]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AudioPluginConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default)]
    pub mix: MixRules,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<MusicConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acoustics: Option<AcousticsConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<AcousticZoneConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soundscapes: Vec<SoundscapeConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub graphs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cues: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: BTreeMap<String, SynthPresetConfig>,
    #[serde(default)]
    pub environment: EnvironmentCouplingConfig,
}

impl Default for AudioPluginConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            revision: None,
            mix: MixRules::default(),
            music: None,
            acoustics: None,
            zones: Vec::new(),
            soundscapes: Vec::new(),
            graphs: BTreeMap::new(),
            parameters: BTreeMap::new(),
            cues: BTreeMap::new(),
            presets: BTreeMap::new(),
            environment: EnvironmentCouplingConfig::default(),
        }
    }
}

impl AudioPluginConfig {
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("audio plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid audio plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("audio") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        let cfg = Self::from_value(raw)?;
        if !cfg.enabled {
            return Ok(None);
        }
        Ok(Some(cfg))
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(rev) = &self.revision
            && !crate::valid_cook_id(rev)
        {
            return Err("audio.revision must be 1..=96 valid identifier characters".into());
        }
        self.mix.validate()?;
        if let Some(music) = &self.music {
            music.validate()?;
        }
        if let Some(ac) = &self.acoustics {
            ac.validate()?;
        }
        if self.zones.len() > MAX_ZONES {
            return Err(format!("audio.zones supports at most {MAX_ZONES} entries"));
        }
        let mut zone_ids = BTreeSet::new();
        for z in &self.zones {
            z.validate()?;
            if !zone_ids.insert(z.id.as_str()) {
                return Err(format!("duplicate audio zone id {}", z.id));
            }
        }
        if self.soundscapes.len() > MAX_SOUNDSCAPES {
            return Err(format!(
                "audio.soundscapes supports at most {MAX_SOUNDSCAPES} entries"
            ));
        }
        let mut sc_ids = BTreeSet::new();
        for s in &self.soundscapes {
            s.validate()?;
            if !sc_ids.insert(s.id.as_str()) {
                return Err(format!("duplicate audio soundscape id {}", s.id));
            }
        }
        if self.presets.len() > MAX_PRESETS {
            return Err(format!("audio.presets supports at most {MAX_PRESETS} entries"));
        }
        let lib = dsp_library();
        for (id, preset) in &self.presets {
            if !valid_id(id) {
                return Err(format!("audio.presets.{id}: invalid preset id"));
            }
            preset.validate(id, &lib)?;
        }
        self.environment.validate()?;

        // Validate inline DSP graphs / parameters / cues using world::audio's compiler
        // linked against our embedded DSP library.
        if !self.graphs.is_empty() || !self.parameters.is_empty() || !self.cues.is_empty() {
            let mut audio_obj = serde_json::Map::new();
            if !self.graphs.is_empty() {
                audio_obj.insert("graphs".into(), json!(self.graphs));
            }
            if !self.parameters.is_empty() {
                audio_obj.insert("parameters".into(), json!(self.parameters));
            }
            if !self.cues.is_empty() {
                audio_obj.insert("cues".into(), json!(self.cues));
            }
            let raw = Value::Object(audio_obj);
            let libs = BTreeMap::from([("audio".to_string(), lib)]);
            let linked = world::audio::link_libraries(&raw, &libs)
                .map_err(|e| format!("audio plugin DSP link error: {e}"))?;
            world::audio::validate(&linked)
                .map_err(|e| format!("audio plugin graph validation error: {e}"))?;
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
    /// and `AuthorPlugin::validate_project`).
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        if let Some(raw) = project.game.plugin_configs.get("audio") {
            match Self::from_value(raw) {
                Ok(cfg) => {
                    if let Err(msg) = cfg.validate() {
                        issues.push(Issue {
                            rule: "audio.config".into(),
                            path: "game.pluginConfigs.audio".into(),
                            message: msg,
                        });
                    }
                }
                Err(msg) => {
                    if !matches!(raw, Value::Bool(false)) {
                        issues.push(Issue {
                            rule: "audio.config".into(),
                            path: "game.pluginConfigs.audio".into(),
                            message: msg,
                        });
                    }
                }
            }
        }

        // Check `play.audio` ER-85 size diagnostics when present as an object.
        if let Some(play) = &project.game.play
            && play.audio.is_object()
            && let Err(msg) = world::state_size::check_audio(&play.audio)
        {
            issues.push(Issue {
                rule: "audio.play_size".into(),
                path: "game.play.audio".into(),
                message: msg,
            });
        }

        let mut emitters = 0usize;
        let mut zones = 0usize;
        let mut portals = 0usize;
        let mut barriers = 0usize;
        let mut listeners = 0usize;

        for entity in &project.scene.entities {
            if let Some(val) = read_entity_component_raw(entity, "Emitter") {
                emitters += 1;
                match world::parse_json_value::<EmitterComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "audio.emitter".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.audio.Emitter",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "audio.emitter".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.audio.Emitter",
                            entity.id
                        ),
                        message: format!("invalid audio.Emitter: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Zone") {
                zones += 1;
                match world::parse_json_value::<ZoneComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "audio.zone".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.audio.Zone",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "audio.zone".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.audio.Zone",
                            entity.id
                        ),
                        message: format!("invalid audio.Zone: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Portal") {
                portals += 1;
                match world::parse_json_value::<PortalComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "audio.portal".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.audio.Portal",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "audio.portal".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.audio.Portal",
                            entity.id
                        ),
                        message: format!("invalid audio.Portal: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Barrier") {
                barriers += 1;
                match world::parse_json_value::<BarrierComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "audio.barrier".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.audio.Barrier",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "audio.barrier".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.audio.Barrier",
                            entity.id
                        ),
                        message: format!("invalid audio.Barrier: {e}"),
                    }),
                }
            }
            if let Some(val) = read_entity_component_raw(entity, "Listener") {
                listeners += 1;
                match world::parse_json_value::<ListenerComponent>(val) {
                    Ok(c) => {
                        if let Err(msg) = c.validate() {
                            issues.push(Issue {
                                rule: "audio.listener".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.audio.Listener",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "audio.listener".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.audio.Listener",
                            entity.id
                        ),
                        message: format!("invalid audio.Listener: {e}"),
                    }),
                }
            }
        }

        if emitters > MAX_EMITTERS {
            issues.push(Issue {
                rule: "audio.capacity".into(),
                path: "scene.entities".into(),
                message: format!("audio supports at most {MAX_EMITTERS} Emitter entities (found {emitters})"),
            });
        }
        if zones > MAX_ZONES {
            issues.push(Issue {
                rule: "audio.capacity".into(),
                path: "scene.entities".into(),
                message: format!("audio supports at most {MAX_ZONES} Zone entities (found {zones})"),
            });
        }
        if portals > MAX_PORTALS {
            issues.push(Issue {
                rule: "audio.capacity".into(),
                path: "scene.entities".into(),
                message: format!("audio supports at most {MAX_PORTALS} Portal entities (found {portals})"),
            });
        }
        if barriers > MAX_BARRIERS {
            issues.push(Issue {
                rule: "audio.capacity".into(),
                path: "scene.entities".into(),
                message: format!("audio supports at most {MAX_BARRIERS} Barrier entities (found {barriers})"),
            });
        }
        if listeners > MAX_LISTENERS {
            issues.push(Issue {
                rule: "audio.capacity".into(),
                path: "scene.entities".into(),
                message: format!("audio supports at most {MAX_LISTENERS} Listener entities (found {listeners})"),
            });
        }

        issues
    }
}

/// Read an audio component from `plugin_data["audio.<Name>"]`, falling back to legacy
/// `extensions["audio"]["<Name>"]` so existing scenes migrate seamlessly.
pub fn read_entity_component_raw<'a>(
    entity: &'a world::Entity,
    short_name: &str,
) -> Option<&'a Value> {
    let key = format!("audio.{short_name}");
    if let Some(v) = entity.components.plugin_data.get(&key) {
        return Some(v);
    }
    entity
        .components
        .extensions
        .get("audio")
        .and_then(|ext| ext.get(short_name))
}

/// Returns `true` if `entity` carries any `audio.*` component (native or legacy extension).
pub fn entity_has_audio_component(entity: &world::Entity) -> bool {
    ["Emitter", "Zone", "Portal", "Barrier", "Listener"]
        .iter()
        .any(|name| read_entity_component_raw(entity, name).is_some())
}

// ============================================================================
// Entity Components (PluginComponent derive)
// ============================================================================

/// Positional or ambient sound emitter attached to a scene entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "audio.Emitter",
    summary = "Entity-attached acoustic emitter with distance attenuation, ray-fan obstruction, portal routing, propagation delay, and optional Doppler."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct EmitterComponent {
    /// Cue, graph, or DSP voice identifier.
    pub cue: String,
    /// Optional explicit acoustic room ID (auto-detected from zones when omitted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// Whether this sustained emitter starts enabled.
    pub enabled: bool,
    /// One-shot pulse mode (uses `trigger` instead of sustained `enabled`).
    pub pulse: bool,
    /// Pulse sample duration on the 48 kHz clock (0 = immediate tail).
    #[pe(min = 0, max = 2880000)]
    pub pulse_frames: u32,
    /// Pulse reverb/release tail duration in ms.
    #[pe(min = 0.0, max = 10000.0)]
    pub tail_ms: f32,
    /// Linear emitter gain multiplier.
    #[pe(min = 0.0, max = 2.0)]
    pub gain: f32,
    /// Apparent source radius in metres for multi-ray obstruction fan.
    #[pe(min = 0.0, max = 50.0)]
    pub radius: f32,
    /// Maximum audible range in metres.
    #[pe(min = 0.1, max = 10000.0)]
    pub range: f32,
    /// Reference distance in metres for inverse-distance rolloff.
    #[pe(min = 0.05, max = 10000.0)]
    pub reference: f32,
    /// Enable Doppler pitch tracking on sustained motion.
    pub doppler: bool,
    /// Maximum upward Doppler ratio (lower bound is its reciprocal).
    #[pe(min = 1.01, max = 2.0)]
    pub doppler_max_ratio: f32,
    /// Doppler pitch smoothing time in ms.
    #[pe(min = 0.0, max = 1000.0)]
    pub doppler_smooth_ms: f32,
    /// Target mixer bus (`music`, `ambient`, `effects`, `dialogue`, `ui`).
    pub bus: String,
    /// Ignore the owning entity's own physics body when casting occlusion rays.
    pub ignore_self: bool,
}

impl Default for EmitterComponent {
    fn default() -> Self {
        Self {
            cue: String::new(),
            room: None,
            enabled: true,
            pulse: false,
            pulse_frames: 0,
            tail_ms: default_tail_ms(),
            gain: default_one(),
            radius: default_radius(),
            range: default_range(),
            reference: default_one(),
            doppler: false,
            doppler_max_ratio: default_max_ratio() as f32,
            doppler_smooth_ms: default_doppler_smooth_ms(),
            bus: default_effects_bus(),
            ignore_self: true,
        }
    }
}

impl EmitterComponent {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.cue) {
            return Err("audio.Emitter.cue must be a valid identifier".into());
        }
        if let Some(r) = &self.room
            && !valid_ident_name(r)
        {
            return Err("audio.Emitter.room must be a valid room identifier".into());
        }
        if self.pulse_frames > 2_880_000 {
            return Err("audio.Emitter.pulseFrames must be <= 2880000".into());
        }
        check_f32(self.tail_ms, 0.0, 10_000.0, "audio.Emitter.tailMs")?;
        check_f32(self.gain, 0.0, 2.0, "audio.Emitter.gain")?;
        check_f32(self.radius, 0.0, 50.0, "audio.Emitter.radius")?;
        check_f32(self.range, 0.1, 10_000.0, "audio.Emitter.range")?;
        check_f32(self.reference, 0.05, self.range, "audio.Emitter.reference")?;
        if self.pulse && self.doppler {
            return Err("audio.Emitter: doppler requires a sustained emitter (pulse=false)".into());
        }
        check_f32(self.doppler_max_ratio, 1.01, 2.0, "audio.Emitter.dopplerMaxRatio")?;
        check_f32(self.doppler_smooth_ms, 0.0, 1000.0, "audio.Emitter.dopplerSmoothMs")?;
        if !valid_bus(&self.bus) {
            return Err(format!("audio.Emitter.bus: unknown bus {}", self.bus));
        }
        Ok(())
    }
}

/// Entity-attached acoustic room/reverb zone volume.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "audio.Zone",
    summary = "Spatial acoustic reverb zone and optional room/soundscape volume centered on an entity."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ZoneComponent {
    /// Optional explicit room ID (defaults to the entity ID).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    /// Box half-extents in metres around the entity position.
    #[pe(min = 0.1, max = 10000.0)]
    pub half_extents: [f32; 3],
    /// Smooth exterior transition fade distance in metres.
    #[pe(min = 0.0, max = 1000.0)]
    pub fade: f32,
    /// Reverb wet send level [0, 1].
    #[pe(min = 0.0, max = 1.0)]
    pub send: f32,
    /// Algorithmic room size [0, 1] (ignored when `ir` is set).
    #[pe(min = 0.0, max = 1.0)]
    pub size: f32,
    /// High-frequency room damping [0, 1].
    #[pe(min = 0.0, max = 1.0)]
    pub damping: f32,
    /// Optional convolution IR preset (`room`, `chamber`, `hall`, `cathedral`, `plate`, `vault`, `cavern`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ir: Option<String>,
    /// Optional soundscape ID activated inside this zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soundscape: Option<String>,
    /// Tie-break priority when zones overlap.
    #[pe(min = -100, max = 100)]
    pub priority: i32,
}

impl Default for ZoneComponent {
    fn default() -> Self {
        Self {
            room_id: None,
            half_extents: default_zone_extents(),
            fade: default_zone_fade(),
            send: default_zone_send(),
            size: default_zone_size(),
            damping: default_zone_damping(),
            ir: None,
            soundscape: None,
            priority: 0,
        }
    }
}

impl ZoneComponent {
    pub fn validate(&self) -> Result<()> {
        if let Some(id) = &self.room_id
            && !valid_ident_name(id)
        {
            return Err("audio.Zone.roomId must be a valid identifier".into());
        }
        for &v in &self.half_extents {
            check_f32(v, 0.1, 10_000.0, "audio.Zone.halfExtents")?;
        }
        check_f32(self.fade, 0.0, 1000.0, "audio.Zone.fade")?;
        check_f32(self.send, 0.0, 1.0, "audio.Zone.send")?;
        check_f32(self.size, 0.0, 1.0, "audio.Zone.size")?;
        check_f32(self.damping, 0.0, 1.0, "audio.Zone.damping")?;
        if let Some(ir) = &self.ir
            && !IR_PRESETS.contains(&ir.as_str())
        {
            return Err(format!("audio.Zone.ir: unknown preset {ir}"));
        }
        if let Some(sc) = &self.soundscape
            && !valid_id(sc)
        {
            return Err("audio.Zone.soundscape must be a valid identifier".into());
        }
        if !(-100..=100).contains(&self.priority) {
            return Err("audio.Zone.priority must be within -100..=100".into());
        }
        Ok(())
    }
}

/// Entity-attached acoustic portal doorway between two rooms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "audio.Portal",
    summary = "Acoustic doorway/portal connecting two rooms at the entity position."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PortalComponent {
    /// Source room identifier.
    pub from: String,
    /// Destination room identifier.
    pub to: String,
    /// Whether the portal starts open.
    pub open: bool,
    /// Insertion attenuation in dB when open.
    #[pe(min = 0.0, max = 96.0)]
    pub loss_db: f32,
    /// Low-pass cutoff frequency in Hz through the open portal.
    #[pe(min = 80.0, max = 20000.0)]
    pub cutoff_hz: f32,
}

impl Default for PortalComponent {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            open: true,
            loss_db: default_portal_loss_db(),
            cutoff_hz: default_portal_cutoff_hz(),
        }
    }
}

impl PortalComponent {
    pub fn validate(&self) -> Result<()> {
        if !valid_ident_name(&self.from) || !valid_ident_name(&self.to) || self.from == self.to {
            return Err("audio.Portal requires distinct valid from/to room identifiers".into());
        }
        check_f32(self.loss_db, 0.0, 96.0, "audio.Portal.lossDb")?;
        check_f32(self.cutoff_hz, 80.0, 20_000.0, "audio.Portal.cutoffHz")?;
        Ok(())
    }
}

/// Entity-attached acoustic occlusion barrier material.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "audio.Barrier",
    summary = "Acoustic transmission loss and low-pass cutoff for rays hitting this entity's collider."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct BarrierComponent {
    /// Attenuation in dB incurred when a sound ray crosses this barrier.
    #[pe(min = 0.0, max = 96.0)]
    pub loss_db: f32,
    /// Low-pass filter corner frequency in Hz imposed by this barrier.
    #[pe(min = 80.0, max = 20000.0)]
    pub cutoff_hz: f32,
}

impl Default for BarrierComponent {
    fn default() -> Self {
        Self {
            loss_db: default_loss_db(),
            cutoff_hz: default_cutoff_hz(),
        }
    }
}

impl BarrierComponent {
    pub fn validate(&self) -> Result<()> {
        check_f32(self.loss_db, 0.0, 96.0, "audio.Barrier.lossDb")?;
        check_f32(self.cutoff_hz, 80.0, 20_000.0, "audio.Barrier.cutoffHz")?;
        Ok(())
    }
}

/// Entity-attached acoustic listener tracking a player/camera entity pose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "audio.Listener",
    summary = "Tracks the entity's live pose as the active acoustic listener."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ListenerComponent {
    /// Optional explicit acoustic room ID (auto-detected from zones when omitted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// Local ear offset in metres relative to the entity's world position.
    #[pe(min = -100.0, max = 100.0)]
    pub offset: [f32; 3],
    /// Exclude the listener entity's own physics body from occlusion rays.
    pub ignore_self: bool,
    /// Whether this listener is currently active.
    pub active: bool,
}

impl Default for ListenerComponent {
    fn default() -> Self {
        Self {
            room: None,
            offset: default_ear_offset(),
            ignore_self: true,
            active: true,
        }
    }
}

impl ListenerComponent {
    pub fn validate(&self) -> Result<()> {
        if let Some(r) = &self.room
            && !valid_ident_name(r)
        {
            return Err("audio.Listener.room must be a valid room identifier".into());
        }
        for &v in &self.offset {
            check_f32(v, -100.0, 100.0, "audio.Listener.offset")?;
        }
        Ok(())
    }
}
