//! Opt-in per-vertex wind sway for imported plants.
//!
//! Bend weights (0 = anchored root/trunk, 1 = flexible foliage tip) occupy the
//! spare `normal[3]` signed byte of [`super::ModelVertex`] (`0..=127`), matching
//! the per-family packing already used by hair (`_FLOW`) and skin (`_THICKNESS`).
//! Per-piece parameters pack into the upper 14 bits (`18..32`) of
//! `ModelInstance.refs.z`, which are unused by the `Standard` (0) and `Foliage` (6)
//! shading families.
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// Procedural wind parameters carried by a foliage [`super::Finish`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Wind {
    /// Horizontal gust/sway amplitude in metres at unit wind (1.0) and weight (1.0).
    pub amplitude: f32,
    /// High-frequency leaf flutter amplitude in metres at unit wind and weight.
    pub flutter: f32,
    /// Angular frequency multiplier (0.5 to 4.0, default 1.0).
    pub frequency: f32,
}

impl Default for Wind {
    fn default() -> Self {
        Self {
            amplitude: 0.14,
            flutter: 0.035,
            frequency: 1.0,
        }
    }
}

impl Wind {
    pub fn valid(self) -> bool {
        self.amplitude.is_finite()
            && self.flutter.is_finite()
            && self.frequency.is_finite()
            && self.amplitude > 0.
            && self.amplitude <= 2.
            && (0.0..=0.5).contains(&self.flutter)
            && (0.5..=4.0).contains(&self.frequency)
    }

    /// Pack into bits `18..32` of `ModelInstance.refs.z` (`meta[2]`).
    /// Bit 18..25 (7 bits, `1..=127`): amplitude via quadratic curve over `0..=2 m`.
    /// Bit 25..29 (4 bits, `0..=15`): flutter over `0..=0.5 m`.
    /// Bit 29..32 (3 bits, `0..=7`): frequency `0.5 + 0.5 * bits` (`0.5..=4.0`).
    pub fn pack(self) -> u32 {
        let amp = ((self.amplitude / 2.0).clamp(0., 1.).sqrt() * 127.)
            .round()
            .clamp(1., 127.) as u32;
        let flut = ((self.flutter / 0.5).clamp(0., 1.) * 15.).round() as u32;
        let freq = (((self.frequency - 0.5) / 0.5).clamp(0., 7.).round()) as u32;
        (amp << 18) | (flut << 25) | (freq << 29)
    }

    /// Decode packed bits from `ModelInstance.refs.z` (`meta[2]`), mirroring
    /// `model_wind` in `crates/render/src/shaders/main.wgsl`.
    pub fn unpack(refs_z: u32) -> Option<Self> {
        let fam = (refs_z >> 8) & 7;
        if fam != 0 && fam != 6 {
            return None;
        }
        let amp_bits = (refs_z >> 18) & 127;
        if amp_bits == 0 {
            return None;
        }
        let a = amp_bits as f32 / 127.;
        let amplitude = 2. * a * a;
        let flutter = ((refs_z >> 25) & 15) as f32 * (0.5 / 15.);
        let frequency = 0.5 + ((refs_z >> 29) & 7) as f32 * 0.5;
        Some(Self {
            amplitude,
            flutter,
            frequency,
        })
    }

    /// Conservative world-space displacement bound in metres for frustum and
    /// shadow-cascade culling at `weather_wind`.
    pub fn max_displacement(self, weather_wind: f32) -> f32 {
        let w = effective_wind(weather_wind).abs();
        if w <= 0. {
            return 0.;
        }
        // Primary gust (lean 0.35 + 0.65 * 1.42 = 1.273) + lateral (0.35) + flutter.
        (self.amplitude * 1.45 + self.flutter * 1.75) * w
    }

    /// Where the tips lean on average. The gusts swing about it.
    pub fn mean_lean(self, weather_wind: f32) -> Vec3 {
        let push = 0.35 * self.amplitude * effective_wind(weather_wind);
        Vec3::new(0.9325048 * push, -0.18 * push.abs(), 0.3611576 * push)
    }
}

/// Encode a bend weight in `0..=1` into the spare `normal[3]` signed byte (`0..=127`).
pub fn encode_weight(weight: f32) -> i8 {
    #[cfg(fault = "wind_weight_zero")]
    {
        let _ = weight;
        return 0;
    }
    if !weight.is_finite() || weight <= 0. {
        return 0;
    }
    (weight.clamp(0., 1.) * 127.).round() as i8
}

/// Decode a bend weight from `ModelVertex.normal[3]`.
pub fn decode_weight(byte: i8) -> f32 {
    if byte <= 0 {
        0.
    } else {
        byte as f32 / 127.
    }
}

/// Soft-capped signed wind factor: linear for `|wind| <= 3.0`, gently compressed above.
pub fn effective_wind(weather_wind: f32) -> f32 {
    let a = weather_wind.abs();
    if a <= 0. {
        0.
    } else {
        weather_wind.signum() * a.min(3.0 + 0.25 * (a - 3.0).max(0.))
    }
}

/// Reference CPU displacement matching `model_wind` in `crates/render/src/shaders/main.wgsl`.
pub fn displace(
    rest_p: Vec3,
    root: Vec3,
    weight: f32,
    cfg: Wind,
    weather_wind: f32,
    time: f32,
) -> Vec3 {
    let w = weight.clamp(0., 1.);
    if w <= 0. || weather_wind == 0. || cfg.amplitude <= 0. {
        return Vec3::ZERO;
    }
    let w_eff = effective_wind(weather_wind);
    let w_mag = w_eff.abs();
    // Aligned with the engine's global wind axis normalize(vec2(0.62, 0.24)).
    let gust_dir = Vec2::new(0.9325048, 0.3611576);
    let cross_dir = Vec2::new(-0.3611576, 0.9325048);
    let root_phase = root.x * 0.27 + root.z * 0.19;
    let front = Vec2::new(root.x, root.z).dot(gust_dir) * 0.09;
    let tau_t = time * cfg.frequency;
    let primary = (tau_t * 1.45 - front + root_phase).sin()
        + 0.42 * (tau_t * 2.73 - front * 1.6 + root_phase * 1.7).sin();
    let lateral = 0.35 * (tau_t * 1.91 + root_phase * 2.3 + rest_p.y * 0.25).sin();
    let lean = 0.35 + 0.65 * primary;
    let xz = (gust_dir * lean + cross_dir * lateral) * (cfg.amplitude * w * w_eff);
    let droop = -0.18 * xz.length();
    let f_phase = rest_p.x * 2.31 + rest_p.y * 1.77 - rest_p.z * 1.93 + root_phase;
    let flutter = Vec3::new(
        (tau_t * 4.6 + f_phase).sin(),
        0.55 * (tau_t * 5.3 + f_phase * 1.3).cos(),
        (tau_t * 4.1 - f_phase * 0.8).cos(),
    ) * (cfg.flutter * w * w_mag);
    Vec3::new(xz.x, droop, xz.y) + flutter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trips_and_never_aliases_non_foliage_families() {
        let cfg = Wind::default();
        assert!(cfg.valid());
        for family in [0u32, 6u32] {
            let refs = (family << 8) | cfg.pack();
            let unpacked = Wind::unpack(refs).expect("unpack standard/foliage wind");
            assert!((unpacked.amplitude - cfg.amplitude).abs() < 0.01);
            assert!((unpacked.flutter - cfg.flutter).abs() < 0.02);
            assert_eq!(unpacked.frequency, 1.0);
        }
        // Other shading families keep their own coating bits and never unpack as wind.
        for family in [1u32, 2, 3, 4, 5, 7] {
            assert!(Wind::unpack((family << 8) | cfg.pack()).is_none());
        }
        // Zeroed upper bits mean wind is disabled.
        assert!(Wind::unpack(6u32 << 8).is_none());
        assert!(Wind::unpack(0).is_none());
    }

    #[test]
    fn anchored_root_and_zero_wind_produce_exact_zero_displacement() {
        let cfg = Wind::default();
        assert_eq!(displace(Vec3::new(1., 5., 2.), Vec3::ZERO, 0., cfg, 1.5, 4.2), Vec3::ZERO);
        assert_eq!(displace(Vec3::new(1., 5., 2.), Vec3::ZERO, 1., cfg, 0., 4.2), Vec3::ZERO);
        let a = displace(Vec3::new(1., 5., 2.), Vec3::new(0., 0., 0.), 1., cfg, 1.5, 4.2);
        let b = displace(Vec3::new(11., 5., 2.), Vec3::new(10., 0., 0.), 1., cfg, 1.5, 4.2);
        assert!(a.length() > 0.02, "expected visible foliage sway, got {a:?}");
        assert!(a.distance(b) > 0.01, "neighboring trees should vary spatially: {a:?} vs {b:?}");
        // The mean of the gusts, which the stand-in for bounce light leans by.
        let tips = (0..6000).map(|i| displace(Vec3::new(1., 5., 2.), Vec3::ZERO, 1., cfg, 1.5, i as f32 * 0.05));
        let mean = tips.sum::<Vec3>() / 6000.;
        let lean = cfg.mean_lean(1.5);
        assert!((mean - lean).with_y(0.).length() < 0.15 * lean.length(), "{mean:?} against {lean:?}");
    }

    #[test]
    fn encode_weight_preserves_leaf_sway_range() {
        assert_eq!(encode_weight(0.0), 0);
        assert_eq!(encode_weight(-0.5), 0);
        assert_eq!(encode_weight(1.0), 127);
        let mid = decode_weight(encode_weight(0.5));
        assert!((mid - 0.5).abs() < 0.01, "expected ~0.5 after round-trip, got {mid}");
    }
}
