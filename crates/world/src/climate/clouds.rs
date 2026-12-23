//! Declarative planet-scale volumetric cloud configuration and validation.
//! Rendering, temporal accumulation and shadows never feed back into simulation.
use super::{Weather, light::Optics};
use crate::{Environment, Result};
use serde::{Deserialize, Serialize};

/// Sun-aligned 2D volumetric cloud shadow map controls.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct CloudShadows {
    /// Cloud shadow strength in 0..1. Zero disables cloud shadow projection.
    pub strength: f32,
    /// Horizontal half-extent of the shadow projection in world metres.
    pub reach: f32,
}
impl Default for CloudShadows {
    fn default() -> Self {
        Self {
            strength: 0.72,
            reach: 2400.0,
        }
    }
}
impl CloudShadows {
    pub fn validate(&self) -> Result<()> {
        if !(0.0..=1.0).contains(&self.strength) {
            return Err("atmosphere.clouds.shadows.strength must be 0..1".into());
        }
        if !(128.0..=64_000.0).contains(&self.reach) {
            return Err("atmosphere.clouds.shadows.reach must be 128..64000".into());
        }
        Ok(())
    }
}

/// Authoring controls for the curved-planet volumetric cloud layer and upper
/// cirrus deck. When omitted, procedural skies with nonzero `weather.clouds`
/// use these defaults; clear skies (`clouds == 0`, `cirrus == 0`) stay zero-cost.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Clouds {
    /// Explicit override. `None` enables clouds automatically on procedural skies
    /// whenever effective coverage or cirrus is positive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Cloud deck base altitude above sea level in metres.
    pub base_altitude: f32,
    /// Vertical thickness of the cumulus/stratus layer in metres.
    pub thickness: f32,
    /// Optional planet radius in metres (defaults to `atmosphere.optics.planetRadiusM`,
    /// 6,371,000 m; supports stylized smaller worlds down to 20,000 m).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planet_radius: Option<f32>,
    /// Optional initial macro coverage in 0..1. Composes with scripted `weather.clouds`
    /// and `atmosphere.field`'s `clouds` lane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f32>,
    /// Cloud genus in 0..1: stratus (0) -> stratocumulus (0.35) -> cumulus (0.65) -> cumulonimbus (1).
    pub cloud_type: f32,
    /// Extinction density multiplier in 0..4 (1.0 is typical cumulus density).
    pub density: f32,
    /// High-frequency 3D Worley detail erosion strength in 0..1.
    pub detail: f32,
    /// Macro billow edge carving strength in 0..1.
    pub erosion: f32,
    /// Curl turbulence & wind-shear distortion strength in 0..2.
    pub curl: f32,
    /// Upper cumulonimbus anvil spread factor in 0..1.
    pub anvil: f32,
    /// High-altitude wispy cirrus coverage in 0..1.
    pub cirrus: f32,
    /// Upper cirrus shell altitude above sea level in metres.
    pub cirrus_altitude: f32,
    /// Multi-scattering octave energy retention factor in 0..2.
    pub multi_scatter: f32,
    /// Forward Henyey-Greenstein silver-lining gain in 0..2.
    pub silver_lining: f32,
    /// Horizontal wind advection vector [vx, vz] in metres/second (scaled by weather wind).
    pub wind: [f32; 2],
    /// Vertical convective boiling/evolution speed in 0..10.
    pub evolution: f32,
    /// Deterministic procedural weather/shape layout seed.
    pub seed: u32,
    /// Sun-aligned volumetric cloud shadow controls.
    pub shadows: CloudShadows,
}

impl Default for Clouds {
    fn default() -> Self {
        Self {
            enabled: None,
            base_altitude: 1500.0,
            thickness: 2800.0,
            planet_radius: None,
            coverage: None,
            cloud_type: 0.5,
            density: 1.0,
            detail: 0.38,
            erosion: 0.35,
            curl: 0.35,
            anvil: 0.25,
            cirrus: 0.0,
            cirrus_altitude: 9500.0,
            multi_scatter: 1.0,
            silver_lining: 0.85,
            wind: [14.0, -6.0],
            evolution: 0.25,
            seed: 42,
            shadows: CloudShadows::default(),
        }
    }
}

impl Clouds {
    pub fn validate(&self) -> Result<()> {
        for (k, val, lo, hi) in [
            ("baseAltitude", self.base_altitude, 50.0, 30_000.0),
            ("thickness", self.thickness, 100.0, 25_000.0),
            ("cloudType", self.cloud_type, 0.0, 1.0),
            ("density", self.density, 0.0, 4.0),
            ("detail", self.detail, 0.0, 1.0),
            ("erosion", self.erosion, 0.0, 1.0),
            ("curl", self.curl, 0.0, 2.0),
            ("anvil", self.anvil, 0.0, 1.0),
            ("cirrus", self.cirrus, 0.0, 1.0),
            ("cirrusAltitude", self.cirrus_altitude, 1000.0, 40_000.0),
            ("multiScatter", self.multi_scatter, 0.0, 2.0),
            ("silverLining", self.silver_lining, 0.0, 2.0),
            ("evolution", self.evolution, 0.0, 10.0),
        ] {
            if !(lo..=hi).contains(&val) {
                return Err(format!("atmosphere.clouds.{k} must be {lo}..{hi}"));
            }
        }
        if let Some(r) = self.planet_radius {
            if !(20_000.0..=100_000_000.0).contains(&r) {
                return Err("atmosphere.clouds.planetRadius must be 20000..100000000".into());
            }
        }
        if let Some(c) = self.coverage {
            if !(0.0..=1.0).contains(&c) {
                return Err("atmosphere.clouds.coverage must be 0..1".into());
            }
        }
        if !self.wind.iter().all(|v| (-100.0..=100.0).contains(v)) {
            return Err("atmosphere.clouds.wind components must be -100..100".into());
        }
        self.shadows.validate()?;
        Ok(())
    }
}

/// Fully resolved cloud parameters for one frame or inspection query.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedClouds {
    pub active: bool,
    pub shadow_active: bool,
    pub cirrus_active: bool,
    pub sky_coupled: bool,
    pub sea_level: f32,
    pub planet_radius: f32,
    pub base_altitude: f32,
    pub thickness: f32,
    pub coverage: f32,
    pub cloud_type: f32,
    pub density: f32,
    pub detail: f32,
    pub erosion: f32,
    pub curl: f32,
    pub anvil: f32,
    pub cirrus: f32,
    pub cirrus_altitude: f32,
    pub multi_scatter: f32,
    pub silver_lining: f32,
    pub wind: [f32; 2],
    pub evolution: f32,
    pub seed: u32,
    pub shadows: CloudShadows,
}

/// Whether clouds may show at all. How many there are can change while the game runs.
pub fn permitted(env: &Environment) -> bool {
    env.atmosphere
        .as_ref()
        .and_then(|a| a.clouds?.enabled)
        .unwrap_or(env.sky.is_none())
}

impl ResolvedClouds {
    /// Resolve effective planet-scale cloud settings from authored environment
    /// declarations and live (or field-modulated) weather state.
    pub fn resolve(env: &Environment, weather: &Weather) -> Self {
        let optics = env
            .atmosphere
            .as_ref()
            .and_then(|a| a.optics)
            .unwrap_or_else(Optics::default);
        let cfg = env
            .atmosphere
            .as_ref()
            .and_then(|a| a.clouds)
            .unwrap_or_default();
        let coverage = weather.clouds.clamp(0.0, 1.0);
        let cloud_type = weather.cloud_type.unwrap_or(cfg.cloud_type).clamp(0.0, 1.0);
        let density = weather.cloud_density.unwrap_or(cfg.density).clamp(0.0, 4.0);
        let cirrus = weather.cirrus.unwrap_or(cfg.cirrus).clamp(0.0, 1.0);
        let planet_radius = cfg.planet_radius.unwrap_or(optics.planet_radius_m);
        let permitted = permitted(env);
        let has_cumulus = coverage > 0.0001 && density > 0.0001;
        let cirrus_active = permitted && cirrus > 0.0001;
        let active = permitted && (has_cumulus || cirrus_active);
        let shadow_active = active && has_cumulus && cfg.shadows.strength > 0.0001;
        let sky_coupled = active && env.sky.is_none();
        Self {
            active,
            shadow_active,
            cirrus_active,
            sky_coupled,
            sea_level: optics.sea_level_m,
            planet_radius,
            base_altitude: cfg.base_altitude,
            thickness: cfg.thickness,
            coverage,
            cloud_type,
            density,
            detail: cfg.detail,
            erosion: cfg.erosion,
            curl: cfg.curl,
            anvil: cfg.anvil,
            cirrus,
            cirrus_altitude: cfg.cirrus_altitude,
            multi_scatter: cfg.multi_scatter,
            silver_lining: cfg.silver_lining,
            wind: cfg.wind,
            evolution: cfg.evolution,
            seed: cfg.seed,
            shadows: cfg.shadows,
        }
    }

    /// Fraction of the upper hemisphere darkened/diffused by the active cloud layer (0..1).
    pub fn overcast_factor(&self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let cumulus = (self.coverage * (0.55 + 0.45 * (self.density * 0.5).clamp(0.0, 1.0))).clamp(0.0, 1.0);
        let cirrus = self.cirrus * 0.22;
        (cumulus + cirrus * (1.0 - cumulus)).clamp(0.0, 1.0)
    }

    /// The part of the sky that the drawn clouds hide, seen from below and
    /// averaged over places. Follows `cloud_density_sample` in clouds.wgsl,
    /// where a cover under about 0.6 leaves hardly any cloud. Cirrus does not
    /// count, because it lets through or scatters as much light as it meets.
    pub fn drawn_cover(&self) -> f32 {
        if !self.active {
            return 0.0;
        }
        let ease = |a: f32, b: f32, x: f32| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        // An average place of the weather map, and how high the noise has to
        // rise there to become cloud.
        let place = (0.575 - (1.0 - self.coverage) * 1.05 + ease(0.82, 1.0, self.coverage) * 0.45).clamp(0.0, 1.0);
        let threshold = (1.0 - place) * (0.82 - 0.27 * self.erosion);
        let opaque = 1.0 - (-self.density * (1.35 + 1.65 * self.cloud_type) * 1.5).exp();
        ease(0.56, 0.0, threshold) * opaque
    }

    /// Analytic mean direct transmittance through the cloud deck at solar elevation `sin_elev`.
    pub fn mean_transmittance(&self, sin_elev: f32) -> f32 {
        if !self.active || sin_elev <= 0.0 {
            return 1.0;
        }
        let path_factor = 1.0 / sin_elev.clamp(0.12, 1.0);
        let tau = self.coverage * self.density * (0.42 + 0.55 * self.cloud_type) * path_factor
            + self.cirrus * 0.14 * path_factor;
        let direct_t = (-tau).exp();
        let multi = 0.28 * self.multi_scatter.clamp(0.0, 2.0) * (-tau * 0.24).exp();
        (direct_t + multi).clamp(0.08, 1.0)
    }
}
