//! Distance attenuation. The three clamped models follow the OpenAL and Web
//! Audio definitions, so a browser PannerNode with the same numbers agrees.
use super::*;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Model {
    /// The original `1 / (1 + (d / range)²)` curve of a cue's `range`.
    Range,
    #[default]
    Inverse,
    Linear,
    Exponential,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Distance {
    pub model: Model,
    /// Reference distance in metres. Closer sources are not louder.
    pub min: f32,
    /// Beyond this distance the level stops falling.
    pub max: f32,
    pub rolloff: f32,
}
impl Default for Distance {
    fn default() -> Self {
        Self {
            model: Model::Inverse,
            min: 1.,
            max: 10000.,
            rolloff: 1.,
        }
    }
}
impl Distance {
    pub fn valid(&self) -> bool {
        (0.01..=10000.).contains(&self.min)
            && self.max > self.min
            && self.max <= 100000.
            && (0.0..=16.).contains(&self.rolloff)
            && (self.model != Model::Linear || self.rolloff <= 1.)
    }
    /// Linear gain at `d` metres. `range` only feeds the legacy curve.
    pub fn gain(&self, d: f32, range: f32) -> f32 {
        if self.model == Model::Range {
            let ratio = d / range;
            return 1. / (1. + ratio * ratio);
        }
        let x = d.clamp(self.min, self.max);
        match self.model {
            Model::Linear => 1. - self.rolloff * (x - self.min) / (self.max - self.min),
            Model::Exponential => pow(x / self.min, -self.rolloff),
            _ => self.min / (self.min + self.rolloff * (x - self.min)),
        }
    }
}
