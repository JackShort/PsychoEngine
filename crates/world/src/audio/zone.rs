//! Listener-controlled send into a true stereo room. Source and mix stems
//! share the exact feedback network. Browser workers bake its impulse once
//! so Web Audio can run the return on the device audio thread.
use super::*;
use dsp::{ReverbEngine, Room};

pub(super) const MAX_ZONES: usize = 128;
pub(super) const IMPULSE_FRAMES: usize = RATE as usize * 2;
const ZONE_IDLE: u32 = RATE * 4;
fn fade() -> f32 {
    1.
}
fn send() -> f32 {
    0.35
}
/// The shared room of every zone that does not describe its own.
pub(super) const ROOM: f32 = 0.42;
pub(super) const DAMPING: f32 = 0.45;
pub(super) const WALL_HZ: f32 = 700.;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Zone {
    pub id: String,
    /// Tie the zone to an actor. `center` and the box are then in the actor's
    /// own space, and the zone is there only while the actor is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    #[serde(default = "fade")]
    pub fade: f32,
    #[serde(default = "send")]
    pub send: f32,
    /// Size and damping of this room's own reverb for positional sources
    /// inside it. Used by `graphMix.spatial`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
    /// Fraction of a sound that crosses this zone's boundary away from a
    /// portal, and the corner of the low-pass the wall leaves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_lowpass: Option<f32>,
    /// Optional convolution impulse response (preset name, procedural IR config,
    /// or imported WAV/stream file reference).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ir: Option<convolve::IrSpec>,
    #[serde(skip)]
    pub(super) compiled: std::sync::Arc<std::sync::OnceLock<std::sync::Arc<convolve::PartitionedIr>>>,
}
impl Zone {
    pub(super) fn validate(zones: &[Self]) -> Result<()> {
        if zones.len() > MAX_ZONES {
            return Err(format!("at most {MAX_ZONES} audio zones, counting those tied to an entity that is away"));
        }
        let mut ids = BTreeSet::new();
        for z in zones {
            if !valid_id(&z.id)
                || !ids.insert(&z.id)
                || z.entity.as_ref().is_some_and(|id| !valid_id(id))
                || !z.center.iter().all(|x| x.abs() <= 100_000.)
                || !z.half_extents.iter().all(|x| (0.1..=10000.).contains(x))
                || !(0.0..=1000.).contains(&z.fade)
                || !(0.0..=1.).contains(&z.send)
                || [z.room, z.damping, z.wall]
                    .iter()
                    .any(|v| v.is_some_and(|v| !(0.0..=1.).contains(&v)))
                || z.wall_lowpass.is_some_and(|v| !(20.0..=20000.).contains(&v))
            {
                return Err(format!(
                    "invalid audio zone {} (unique id, entity id, center, positive halfExtents, fade 0–1000 metres, send, room, damping and wall 0–1, wallLowpass 20–20000 Hz)",
                    z.id
                ));
            }
            if let Some(ir_spec) = &z.ir {
                if let Some(compiled) = ir_spec
                    .compile_procedural()
                    .map_err(|e| format!("audio zone {}: {e}", z.id))?
                {
                    let _ = z.compiled.set(compiled);
                }
            }
        }
        Ok(())
    }
    pub fn amount(&self, eye: [f32; 3]) -> f32 {
        let outside =
            (Vec3::from(eye) - Vec3::from(self.center)).abs() - Vec3::from(self.half_extents);
        let distance = outside.max(Vec3::ZERO).length();
        if distance == 0. {
            self.send
        } else if distance >= self.fade {
            0.
        } else {
            self.send * (1. - distance / self.fade)
        }
    }
}

/// Compute equal-power L2-normalized per-zone wet sends for a point, plus the
/// strongest raw send (for legacy reports and single-room compatibility).
/// Zones tied to an entity stay 0 here. `follow::join` adds them.
pub(super) fn zone_sends(zones: &[Zone], at: [f32; 3]) -> ([f32; MAX_ZONES], f32) {
    let mut out = [0.0f32; MAX_ZONES];
    let mut norm_sq = 0.0f32;
    let mut max_raw = 0.0f32;
    for (i, z) in zones.iter().enumerate() {
        if z.send > 0.0 && z.entity.is_none() {
            let raw = z.amount(at);
            max_raw = max_raw.max(raw);
            let u = raw / z.send;
            out[i] = u;
            norm_sq += u * u;
        }
    }
    let scale = if norm_sq > 1.0 {
        1.0 / norm_sq.sqrt()
    } else {
        1.0
    };
    for (i, z) in zones.iter().enumerate() {
        out[i] *= scale * z.send;
    }
    (out, max_raw)
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reverb {
    pub initial_send: f32,
    pub final_send: f32,
    pub peak_send: f32,
}

struct ZoneLane {
    zone: Zone,
    effects: Option<Box<ReverbEngine>>,
    music: Option<Box<ReverbEngine>>,
    idle_e: u32,
    idle_m: u32,
}
impl ZoneLane {
    fn step_bus(
        slot: &mut Option<Box<ReverbEngine>>,
        idle: &mut u32,
        zone: &Zone,
        i: u32,
        input: Vec2,
    ) -> Vec2 {
        if input != Vec2::ZERO {
            *idle = 0;
            let eng = slot.get_or_insert_with(|| Box::new(ReverbEngine::zone(zone)));
            eng.process(i, input)
        } else if let Some(eng) = slot.as_mut() {
            *idle += 1;
            let limit = ZONE_IDLE.max(eng.tail_frames());
            if *idle > limit {
                *slot = None;
                Vec2::ZERO
            } else {
                eng.process(i, Vec2::ZERO)
            }
        } else {
            Vec2::ZERO
        }
    }
}

enum Mode {
    /// Legacy shared single room when no zone binds a convolution IR.
    Single { music: Room, effects: Room },
    /// Per-zone rooms/convolvers with smooth crossfading and tail retention.
    PerZone(Vec<ZoneLane>),
}

pub(super) struct Return {
    mode: Mode,
    pub levels: Reverb,
}
impl Return {
    pub fn new(zones: &[Zone]) -> Self {
        let mode = if zones.iter().any(|z| z.ir.is_some()) {
            Mode::PerZone(
                zones
                    .iter()
                    .cloned()
                    .map(|zone| ZoneLane {
                        zone,
                        effects: None,
                        music: None,
                        idle_e: 0,
                        idle_m: 0,
                    })
                    .collect(),
            )
        } else {
            Mode::Single {
                music: Room::zone(),
                effects: Room::zone(),
            }
        };
        Self {
            mode,
            levels: Reverb::default(),
        }
    }
    pub fn process(
        &mut self,
        i: u32,
        offset: u32,
        buses: &mut [Vec2; 5],
        send: f32,
        sends: &[f32],
    ) {
        if i >= offset {
            if i == offset {
                self.levels.initial_send = send
            }
            self.levels.peak_send = self.levels.peak_send.max(send);
            self.levels.final_send = send;
        }
        // Keep returns separate so stems sum back to the same mix. The
        // input controls the send. Existing reflections decay past a cut.
        match &mut self.mode {
            Mode::Single { music, effects } => {
                let e = &mut buses[Bus::Effects as usize];
                *e += effects.process(i, *e * send);
                let m = &mut buses[Bus::Music as usize];
                *m += music.process(i, *m * (send * 0.7));
            }
            Mode::PerZone(lanes) => {
                let e_in = buses[Bus::Effects as usize];
                let m_in = buses[Bus::Music as usize];
                let mut wet_e = Vec2::ZERO;
                let mut wet_m = Vec2::ZERO;
                for (z, lane) in lanes.iter_mut().enumerate() {
                    let s = sends.get(z).copied().unwrap_or(0.);
                    wet_e += ZoneLane::step_bus(
                        &mut lane.effects,
                        &mut lane.idle_e,
                        &lane.zone,
                        i,
                        e_in * s,
                    );
                    wet_m += ZoneLane::step_bus(
                        &mut lane.music,
                        &mut lane.idle_m,
                        &lane.zone,
                        i,
                        m_in * (s * 0.7),
                    );
                }
                buses[Bus::Effects as usize] += wet_e;
                buses[Bus::Music as usize] += wet_m;
            }
        }
    }
}

/// Interleaved left→left, left→right, right→left, right→right impulse
/// responses, truncated after the return has decayed below audibility.
pub fn zone_impulse() -> Vec<f32> {
    let (mut l, mut r) = (Room::zone(), Room::zone());
    let mut result = Vec::with_capacity(4 * IMPULSE_FRAMES);
    for i in 0..IMPULSE_FRAMES as u32 {
        let a = l.process(i, if i == 0 { Vec2::X } else { Vec2::ZERO });
        let b = r.process(i, if i == 0 { Vec2::Y } else { Vec2::ZERO });
        result.extend_from_slice(&[a.x, a.y, b.x, b.y]);
    }
    result
}
