//! Opt-in single-point thermal blackbody reduction of a bounded hot gas volume.
//! Reads committed cell heat and concentration only; exposes live `PluginLight`
//! entries directly to PsychoEngine's core clustered lighting via `LightFeed`.

use crate::exitance;
use crate::math::{V, ZERO, add, mul, sat, sqrt_f32, sub};
use crate::schema::{MODE_COMBINED, RadiatorConfig, SOLVER_SHALLOW};
use crate::solve::{Cell, Domain};
use glam::Vec3;
use world::plugin::services::PluginLight;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thermal {
    pub enabled: bool,
    pub priority: u32,
    pub ambient: f32,
    pub peak: f32,
    pub emissivity: f32,
    pub area_density: f32,
    pub cutoff: f32,
    pub range: f32,
    pub scattering: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Emission {
    pub tick: u32,
    pub contributing: u32,
    pub watts: f32,
    pub kelvin: f32,
    pub area: f32,
    pub flux: f32,
    pub rejected: bool,
    pub light: Option<PluginLight>,
}

fn fourth(x: f32) -> f32 {
    let y = x * x;
    y * y
}

/// Hemispherical tristimulus exitance per square metre. The Y lane integrates
/// the photopic observer and therefore has units of lm/m².
fn spectral(t: f32) -> V {
    let phase = (t - exitance::LOW) / exitance::STEP;
    let i = (phase as usize).min(exitance::XYZ.len() - 2);
    let a = exitance::XYZ[i];
    let b = exitance::XYZ[i + 1];
    add(a, mul(sub(b, a), sat(phase - i as f32)))
}

fn rgb([x, y, z]: V) -> [f32; 3] {
    // D65 XYZ to linear sRGB. Gamut clip after summing over the entire region.
    let r = 3.24097 * x - 1.5373832 * y - 0.49861076 * z;
    let g = -0.96924365 * x + 1.8759675 * y + 0.04155506 * z;
    let b = 0.05563008 * x - 0.20397696 * y + 1.0569715 * z;
    let peak = r.max(g).max(b).max(1e-20);
    [sat(r / peak), sat(g / peak), sat(b / peak)]
}

impl Thermal {
    pub fn from_config(cfg: &RadiatorConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            priority: cfg.priority,
            ambient: cfg.ambient_k,
            peak: cfg.full_heat_k,
            emissivity: cfg.emissivity,
            area_density: cfg.area_per_m3,
            cutoff: cfg.cutoff_lux,
            range: cfg.max_radius,
            scattering: cfg.scattering,
        }
    }

    pub fn validate_domain(a: &Domain) -> Result<(), (u32, u32, u32)> {
        if a.solver >= SOLVER_SHALLOW {
            return Err((5, crate::math::field_key("solver"), 2));
        }
        if a.mode != MODE_COMBINED {
            return Err((5, crate::math::field_key("mode"), 3));
        }
        Ok(())
    }

    pub fn integrate(
        self,
        a: &Domain,
        cells: &[Cell],
        old: Option<PluginLight>,
        tick: u32,
    ) -> Emission {
        let mut e = Emission {
            tick,
            kelvin: self.ambient,
            ..Emission::default()
        };
        if !self.enabled || self.emissivity == 0.0 || self.area_density == 0.0 {
            return e;
        }
        let unit = a.dv() * self.area_density * self.emissivity;
        let background = fourth(self.ambient);
        let mut xyz = ZERO;
        let mut centroid = ZERO;
        for (i, c) in cells.iter().take(a.cells).enumerate() {
            if c.h <= 0.0 || c.d <= 0.0 || c.solid != 0.0 {
                continue;
            }
            let k = self.ambient + sat(c.h) * (self.peak - self.ambient);
            let area = unit * sat(c.d);
            e.area += area;
            e.kelvin = e.kelvin.max(k);
            e.watts += area * exitance::SIGMA * (fourth(k) - background);
            if k < exitance::LOW {
                continue;
            }
            let delta = mul(spectral(k), area);
            xyz = add(xyz, delta);
            centroid = add(centroid, mul(a.point(i), delta[1]));
            e.contributing += 1;
        }
        e.flux = xyz[1];
        if e.flux < 0.01 {
            return e;
        }
        let position = a.world(mul(centroid, 1.0 / e.flux));
        if position.iter().any(|x| !x.is_finite() || x.abs() > 10_000.0) {
            e.rejected = true;
            return e;
        }
        let lumens = e.flux.min(200_000.0);
        let prev_pos = match old {
            Some(l) if l.id == a.id => l.position,
            _ => Vec3::from_array(position),
        };
        let previous_lumens = match old {
            Some(l) if l.id == a.id => l.lumens,
            _ => 0.0,
        };
        let radius = sqrt_f32(
            lumens.max(previous_lumens) / (4.0 * std::f32::consts::PI * self.cutoff),
        )
        .clamp(0.1, self.range);
        e.light = Some(PluginLight {
            id: a.id,
            priority: self.priority,
            position: Vec3::from_array(position),
            previous_position: prev_pos,
            radius,
            color: Vec3::from_array(rgb(xyz)),
            lumens,
            previous_lumens,
            scattering: self.scattering,
        });
        e
    }
}
