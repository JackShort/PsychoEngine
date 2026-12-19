//! Listener-controlled send into a true stereo room. Source and mix stems
//! share the exact feedback network. Browser workers bake its impulse once
//! so Web Audio can run the return on the device audio thread.
use super::*;
use dsp::Room;

const MAX_ZONES: usize = 16;
pub(super) const IMPULSE_FRAMES: usize = RATE as usize * 2;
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
}
impl Zone {
    pub(super) fn validate(zones: &[Self]) -> Result<()> {
        if zones.len() > MAX_ZONES {
            return Err("at most 16 audio zones".into());
        }
        let mut ids = BTreeSet::new();
        for z in zones {
            if !valid_id(&z.id)
                || !ids.insert(&z.id)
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
                    "invalid audio zone {} (unique id, center, positive halfExtents, fade 0–1000 metres, send, room, damping and wall 0–1, wallLowpass 20–20000 Hz)",
                    z.id
                ));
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

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Reverb {
    pub initial_send: f32,
    pub final_send: f32,
    pub peak_send: f32,
}

pub(super) struct Return {
    music: Room,
    effects: Room,
    pub levels: Reverb,
}
impl Return {
    pub fn new() -> Self {
        Self {
            music: Room::zone(),
            effects: Room::zone(),
            levels: Reverb::default(),
        }
    }
    pub fn process(&mut self, i: u32, offset: u32, buses: &mut [Vec2; 5], send: f32) {
        if i >= offset {
            if i == offset {
                self.levels.initial_send = send
            }
            self.levels.peak_send = self.levels.peak_send.max(send);
            self.levels.final_send = send;
        }
        // Keep returns separate so stems sum back to the same mix. The
        // input controls the send. Existing reflections decay past a cut.
        let e = &mut buses[Bus::Effects as usize];
        *e += self.effects.process(i, *e * send);
        let m = &mut buses[Bus::Music as usize];
        *m += self.music.process(i, *m * (send * 0.7));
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
