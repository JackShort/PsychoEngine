//! Fixed-rate procedural audio. The native runner and the portable Wasm
//! player compile the same bounded graphs to identical stereo PCM sources.
//! The host supplies sample or simulation timestamps. No device or wall
//! clock is read while synthesizing, resampling or mixing.
use crate::{Result, valid_id};
use glam::{Vec2, Vec3, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod bank;
pub mod codec;
mod convolve;
pub use convolve::{IR_PRESETS, IrConfig, IrNormalize, IrSpec};
mod dsp;
mod graph;
mod sample;
mod continuous;
pub use continuous::{MAX_BLOCK, MAX_STREAM_COST, Stream, StreamEvent};
#[cfg(target_arch = "x86_64")]
mod lanes;
mod library;
pub use library::{DSP_VERSION, dsp_plugins, link_libraries, linked_config};
mod parameters;
mod quiet;
pub use parameters::{MAX_PARAMETERS, Parameter, parameters};
mod mix;
mod events;
pub use events::{EventBank, SoundTimeline};
mod transport;
pub use transport::{Cursor, FRACTIONS, SoundSpan, Sources, Status, Transport, sound_spans};
mod zone;
pub use zone::{Reverb, Zone, zone_impulse};
mod follow;
pub use follow::{RoomKey, RoomPose, RoomTracker, room_send};
use follow::Places;
mod acoustics;
pub use acoustics::{
    Acoustic, Diffraction, DiffractionPath, Distance, Emitter, Material, Model, Obstruction,
    Occlusion, Panning, Placed, Portal, Probe, Spatial, Tracer,
};

pub use bank::{Bank, Binding, Clip};
pub use mix::{Drop, Listener, Mix, Report, Request, SourceWindow, Trigger, Voice, render};

pub const RATE: u32 = 48000;
pub const TICK: u32 = RATE / crate::HZ;
pub const MAX_VOICES: usize = 4096;
// Stand-ins for "no limit". Reports carry them through JavaScript, so they stay
// within the integers it holds exactly, and are the same in Wasm and native code.
pub const MAX_GRAPHS: usize = crate::budgets::UNLIMITED_COUNT;
pub const MAX_SAMPLES: u32 = u32::MAX / 2;
pub const MAX_NODES: usize = crate::budgets::UNLIMITED_COUNT;
pub const MAX_FRAMES: u32 = u32::MAX / 2;
pub const MAX_WORK: u64 = (1 << 53) - 1;
pub const MAX_EVENTS: usize = crate::budgets::UNLIMITED_COUNT;

/// How far from where the level opened a sound or a listener may be, in metres on each axis.
/// A streamed world is far larger than the 100 km that one frame may span.
pub const REACH: f32 = 1e7;

const _: () = assert!(RATE.is_multiple_of(crate::HZ));
const HZ: f32 = RATE as f32;
fn default_range() -> f32 {
    20.
}
/// Move the place in a sound packet or a cursor row, which stays as it is for a move of zero.
pub(crate) fn carry(packet: &mut Value, by: [f64; 3]) {
    if by == [0.; 3] {
        return;
    }
    if let Some(row) = packet.get_mut("cursor") {
        return carry(row, by);
    }
    for (v, by) in packet.get_mut("at").and_then(Value::as_array_mut).into_iter().flatten().zip(by) {
        if let Some(n) = v.as_f64() {
            *v = json!(n + by)
        }
    }
}
fn frames(seconds: f32) -> u32 {
    (seconds * HZ).round() as u32
}

/// Compatibility for existing Web Audio files, presets and game-specific
/// presentation data. A graph opts in by name, and no source URL is accepted.
pub fn validate(audio: &Value) -> Result<()> {
    parameters(audio)?;
    if audio.get("graphs").is_some()
        || audio.get("graphMix").is_some()
        || audio["cues"]
            .as_object()
            .is_some_and(|m| m.values().any(|v| v.get("graph").is_some()))
        || audio["music"].get("graph").is_some()
        || audio["ambient"].get("graph").is_some()
        || audio["ambient"]
            .as_array()
            .is_some_and(|v| v.iter().any(|b| b.get("graph").is_some()))
    {
        Bank::compile(audio)?;
    }
    Ok(())
}

pub fn validate_play(play: &crate::Play) -> Result<()> {
    validate(&*linked_config(&play.audio)?)
}

/// Only an actor has a pose to follow. An entity that isn't in the scene may
/// still arrive with a cell, a level or a script.
pub(crate) fn validate_rooms(p: &crate::Project) -> Result<()> {
    let zones = p.game.play.as_ref().and_then(|play| play.audio["graphMix"]["zones"].as_array());
    let tied = zones.into_iter().flatten().filter(|z| z["entity"].is_string()).collect::<Vec<_>>();
    if tied.is_empty() {
        return Ok(());
    }
    let actors = crate::arcade::scene_graph_actor_ids(p);
    for z in tied {
        if let Some(id) = z["entity"].as_str()
            && p.scene.entities.iter().any(|e| e.id == id)
            && !actors.contains(id)
        {
            return Err(format!("audio zone {} follows {id}, which has no Driver, Body or behavior and so no pose in the game. Give it an empty Driver", z["id"]));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Bus {
    Music,
    Ambient,
    #[default]
    Effects,
    Dialogue,
    Ui,
}
impl Bus {
    pub const ALL: [Bus; 5] = [
        Self::Music,
        Self::Ambient,
        Self::Effects,
        Self::Dialogue,
        Self::Ui,
    ];
    fn priority(self) -> u8 {
        match self {
            Self::Dialogue => 3,
            Self::Ui => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Gains {
    pub music: f32,
    pub ambient: f32,
    pub effects: f32,
    pub dialogue: f32,
    pub ui: f32,
    pub master: f32,
}
impl Default for Gains {
    fn default() -> Self {
        Self {
            music: 1.,
            ambient: 1.,
            effects: 1.,
            dialogue: 1.,
            ui: 1.,
            master: 1.,
        }
    }
}
impl Gains {
    fn at(self, bus: Bus) -> f32 {
        match bus {
            Bus::Music => self.music,
            Bus::Ambient => self.ambient,
            Bus::Effects => self.effects,
            Bus::Dialogue => self.dialogue,
            Bus::Ui => self.ui,
        }
    }
    pub(crate) fn blend(self, to: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            music: mix(self.music, to.music),
            ambient: mix(self.ambient, to.ambient),
            effects: mix(self.effects, to.effects),
            dialogue: mix(self.dialogue, to.dialogue),
            ui: mix(self.ui, to.ui),
            master: mix(self.master, to.master),
        }
    }
    pub(crate) fn valid(self) -> bool {
        (0.0..=4.).contains(&self.master)
            && Bus::ALL.iter().all(|b| (0.0..=4.).contains(&self.at(*b)))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Routing {
    pub voices: usize,
    pub gains: Gains,
    pub duck: f32,
    pub zones: Vec<Zone>,
    /// Opt in to the 3D renderer for positional voices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spatial: Option<Spatial>,
}
impl Default for Routing {
    fn default() -> Self {
        Self {
            voices: 64,
            gains: Default::default(),
            duck: 0.34,
            zones: vec![],
            spatial: None,
        }
    }
}

#[derive(Default, Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Levels {
    pub peak: f32,
    pub rms: f32,
    /// Number of channel samples outside the digital full scale.
    pub clipped: u32,
}
#[derive(Default, Clone, Copy)]
struct Meter {
    peak: f32,
    energy: f64,
    clipped: u32,
    frames: u32,
}
impl Meter {
    fn measure(&mut self, p: Vec2) {
        self.peak = self.peak.max(p.abs().max_element());
        self.energy += f64::from(p.x) * f64::from(p.x) + f64::from(p.y) * f64::from(p.y);
        self.clipped += u32::from(p.x.abs() > 1.) + u32::from(p.y.abs() > 1.);
        self.frames += 1;
    }
    fn read(self) -> Levels {
        Levels {
            peak: self.peak,
            rms: (self.energy / (2. * f64::from(self.frames.max(1)))).sqrt() as f32,
            clipped: self.clipped,
        }
    }
}

#[cfg(test)]
mod tests;
