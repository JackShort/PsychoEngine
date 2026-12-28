//! The game owns the colliders. Native and browser use the same measured cue batch.
use render::{Game, SoundProbe};
use serde_json::Value;

pub struct Occlusion {
    probe: Option<SoundProbe>,
    pub error: Option<String>,
}
impl Occlusion {
    pub fn open(config: &str) -> Option<Self> {
        Some(Self { probe: Some(SoundProbe::open(config).ok()??), error: None })
    }
    pub fn jump(&mut self) {
        if let Some(probe) = &mut self.probe {
            probe.jump()
        }
    }
    pub fn measure(&mut self, game: &Game, eye: Option<[f64; 3]>, events: &mut [Value]) -> Option<Value> {
        match self.probe.as_mut()?.measure_batch(game, eye?, events, None) {
            Ok(rows) => Some(rows),
            Err(reason) => {
                self.error = Some(reason);
                self.probe = None;
                None
            }
        }
    }
}
