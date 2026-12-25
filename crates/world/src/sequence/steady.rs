//! Where up is in the picture of a shot with `stabilization`. Without it the camera of a shot
//! switches to another up when it looks straight down, and the picture turns over in a frame.
use super::Shot;
use crate::Result;
use glam::DVec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// The horizon goes along with the view from frame to frame.
    Transport,
    /// The same axis is up all the time.
    WorldUp,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Control {
    pub version: u32,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<[f64; 3]>,
}

impl Control {
    /// `turned` says that the shot has a track for `rotation`.
    pub fn check(&self, turned: bool) -> Result<()> {
        if self.version != 1 {
            Err("stabilization.version must be 1".into())
        } else if turned {
            Err("stabilization controls a look-at shot. Use tracks.roll to bank or remove tracks.rotation".into())
        } else if self.up.is_some_and(|axis| DVec3::from_array(axis).try_normalize().is_none()) {
            Err("stabilization.up must be a finite nonzero world vector".into())
        } else {
            Ok(())
        }
    }
    /// What is to the right of a view that starts here.
    pub fn seed(&self, forward: DVec3) -> Result<DVec3> {
        let up = if let Some(axis) = self.up {
            DVec3::from_array(axis).normalize()
        } else if self.mode == Mode::Transport {
            pole(forward)
        } else {
            DVec3::Y
        };
        let right = forward.cross(up);
        if right.length_squared() > 1e-10 {
            Ok(right.normalize())
        } else {
            Err("stabilization.up parallel to view. Set a different up vector or use transport before reaching the pole".into())
        }
    }
}
/// What is up for a camera that says nothing about it.
pub fn pole(forward: DVec3) -> DVec3 {
    if forward.y.abs() > 0.99995 { DVec3::NEG_Z } else { DVec3::Y }
}
/// What is to the right after a view has turned from one direction to another on the shortest way.
/// A step of 180 degrees has no unique plane of rotation, so it needs a key between or a cut.
pub fn carry(from: DVec3, right: DVec3, forward: DVec3) -> Result<DVec3> {
    let denom = 1. + from.dot(forward);
    if denom > 1e-8 {
        let r = right - (from + forward) * (right.dot(forward) / denom);
        // Reproject to bound drift in very long shots.
        (r - forward * r.dot(forward)).try_normalize().ok_or_else(|| "degenerate stabilization basis".into())
    } else {
        Err("ambiguous stabilization reversal. Add an intermediate look direction or a cut".into())
    }
}

impl Shot {
    pub(super) fn check_steady(&self) -> Result<()> {
        self.stabilization.as_ref().map_or(Ok(()), |c| c.check(self.tracks.contains_key("rotation")))
    }
    /// The control of a horizon that depends on the frames before.
    pub(super) fn transports(&self) -> Option<&Control> {
        self.stabilization.as_ref().filter(|c| c.mode == Mode::Transport)
    }
}
