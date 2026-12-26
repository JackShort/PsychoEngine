//! The keyed pose of an actor with the curves of a film. What it holds and how it
//! turns into numbers is the same as in a running game, see `world::sequence::pose`.
use super::*;
use world::sequence::pose::{self, Keyed};

pub type PoseTrack = pose::PoseTrack<Track>;

impl Keyed for Track {
    fn at(&self, frame: f64) -> glam::DVec4 {
        self.value(frame)
    }
    fn check(&self, range: [u32; 2], dim: u8) -> world::Result<()> {
        self.validate(range, dim).map_err(|e| format!("{e:#}"))
    }
    fn frames(&self) -> Vec<u32> {
        self.key_frames()
    }
}
/// The number of a bone by its name, `#4` or `role:hand.L`.
pub(super) fn bone(part: &Part, rig: &evaluator::Rig, label: &str) -> world::Result<usize> {
    pose::bone(rig, label, |role| part.roles.get(role).copied())
}
