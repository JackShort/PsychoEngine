//! Quad aerodynamic pressure and skin-drag integration with `AtmosphereField`
//! and stage weather/volume coupling.

use crate::pattern::{CELLS, HALF, N, SIZE, STRIDE};
use crate::schema::{Metrics, PanelFabric, vec_len, vec_limit};
use glam::Vec3;
use world::Stage;
use world::plugin::services::AtmosphereField;

/// Resolved wind/advection sample at a single world point.
#[derive(Clone, Copy, Debug, Default)]
pub struct AirSample {
    pub weather_wind: f32,
    pub volume_velocity: Vec3,
    pub atmosphere_wind: Option<Vec3>,
}

/// Sample wind from the active `AtmosphereField` service (if present) or fall
/// back to `stage.weather` + `stage.atmosphere.volumes`.
pub fn sample_air(
    point: Vec3,
    seconds: f32,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
) -> AirSample {
    if let Some(field) = atmo {
        let s = field.sample(point, seconds);
        return AirSample {
            weather_wind: stage.weather.wind,
            volume_velocity: s.wind,
            atmosphere_wind: Some(s.wind),
        };
    }
    let w = &stage.weather;
    let mut sum = 0.0f32;
    let mut drift = Vec3::ZERO;
    for v in &stage.atmosphere.volumes {
        let d = v.sample(point, seconds, w.wind);
        sum += d;
        drift += Vec3::from_array(v.velocity) * d;
    }
    if sum > 0.0 {
        drift /= sum;
    }
    AirSample {
        weather_wind: w.wind,
        volume_velocity: drift,
        atmosphere_wind: None,
    }
}

/// Combine fabric wind, climate scaling, advection, and global `wind_coupling` for one point.
#[inline]
pub fn combine_wind(c: &PanelFabric, sample: AirSample, wind_coupling: f32) -> Vec3 {
    if let Some(atmo_wind) = sample.atmosphere_wind {
        let scale = wind_coupling * c.advection.max(if c.climate != Vec3::ZERO { 1.0 } else { 0.0 });
        c.wind + atmo_wind * scale
    } else {
        c.wind + (c.climate * sample.weather_wind + sample.volume_velocity * c.advection) * wind_coupling
    }
}

/// Integrate aerodynamic pressure and tangential skin drag on each quad of the 7×8 split-leaf grid.
pub fn integrate(
    c: &PanelFabric,
    x: &[Vec3; N],
    v: &[Vec3; N],
    loads: &mut [Vec3; N],
    m: &mut Metrics,
    dt: f32,
    seconds: f32,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
    wind_coupling: f32,
) {
    let spatial = c.climate != Vec3::ZERO || c.advection > 0.0;
    for k in 0..CELLS {
        let i = (k / SIZE) * STRIDE + k % SIZE + usize::from(k % SIZE >= HALF);
        let j = i + 1;
        let l = i + STRIDE;
        let h = l + 1;
        let raw = if spatial {
            let center = (x[i] + x[j] + x[l] + x[h]) * 0.25;
            let sample = sample_air(center, seconds, stage, atmo);
            combine_wind(c, sample, wind_coupling)
        } else {
            c.wind
        };
        m.requested += raw;
        m.clipped |= u32::from(raw.length_squared() > 48.0 * 48.0);
        let wind = vec_limit(raw, 48.0);
        let rel = wind - (v[i] + v[j] + v[l] + v[h]) * 0.25;
        let cross = (x[h] - x[i]).cross(x[j] - x[l]);
        let mag = vec_len(cross);
        let area = 0.5 * mag;
        let n = cross * (1.0 / mag.max(1e-9));
        let normal_speed = rel.dot(n);
        let tangent = rel - n * normal_speed;
        let a = 0.6125 * c.pressure * normal_speed.abs();
        let b = 0.6125 * c.skin * vec_len(tangent);
        let p = normal_speed * a / (1.0 + dt * a / c.density);
        let shear = b / (1.0 + dt * b / c.density);
        let force = (n * p + tangent * shear) * area;
        m.wind += wind;
        m.air += force;
        m.pascals += area * p.abs();
        m.area += area;
        let share = force * 0.25;
        loads[i] += share;
        loads[j] += share;
        loads[l] += share;
        loads[h] += share;
    }
    m.pascals /= m.area.max(1e-7);
    m.requested *= 1.0 / CELLS as f32;
    m.wind = if !spatial {
        vec_limit(c.wind, 48.0)
    } else {
        m.wind * (1.0 / CELLS as f32)
    };
}
