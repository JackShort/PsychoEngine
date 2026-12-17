//! An opt-in, single-point reduction of a bounded hot gas volume.
//! Reads committed cell heat and concentration only. Never feeds the gas solve.
use super::*;
use psy::PointLight;

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct Thermal {
    enabled: u32,
    priority: u32,
    ambient: f32,
    peak: f32,
    emissivity: f32,
    area_density: f32,
    cutoff: f32,
    range: f32,
    scattering: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct Emission {
    tick: u32,
    contributing: u32,
    watts: f32,
    kelvin: f32,
    area: f32,
    flux: f32,
    rejected: u32,
    light: PointLight,
}

fn fourth(x: f32) -> f32 {
    let y = x * x;
    y * y
}

// Hemispherical tristimulus exitance per square metre. The middle lane
// integrates the photopic observer and therefore has units of lm/m².
fn spectral(t: f32) -> V {
    let phase = (t - exitance::LOW) / exitance::STEP;
    let i = (phase as usize).min(exitance::XYZ.len() - 2);
    let a = exitance::XYZ[i];
    let b = exitance::XYZ[i + 1];
    add(a, mul(sub(b, a), sat(phase - i as f32)))
}

fn rgb([x, y, z]: V) -> V {
    // D65 XYZ to linear sRGB. Gamut clip after summing over the entire
    // region. The host stores a separate luminance and a unit RGB tint.
    let r = 3.24097 * x - 1.5373832 * y - 0.49861076 * z;
    let g = -0.96924365 * x + 1.8759675 * y + 0.04155506 * z;
    let b = 0.05563008 * x - 0.20397696 * y + 1.0569715 * z;
    let peak = r.max(g).max(b).max(1e-20);
    [sat(r / peak), sat(g / peak), sat(b / peak)]
}

impl Thermal {
    pub fn configure(&mut self, a: &Domain) -> Result<(), edit::Error> {
        if a.solver >= SHALLOW {
            return Err((5, key("solver"), 2));
        }
        if a.mode != 3 {
            return Err((5, key("mode"), 3));
        }
        *self = Self {
            enabled: u("enabled"),
            priority: u("priority"),
            ambient: f("ambientK"),
            peak: f("fullHeatK"),
            emissivity: f("emissivity"),
            area_density: f("areaPerM3"),
            cutoff: f("cutoffLux"),
            range: f("maxRadius"),
            scattering: f("scattering"),
        };
        Ok(())
    }

    fn integrate(self, a: &Domain, d: &Display, old: PointLight, tick: u32) -> Emission {
        let mut e = Emission {
            tick,
            kelvin: self.ambient,
            ..Emission::default()
        };
        if self.enabled == 0 || self.emissivity == 0. || self.area_density == 0. {
            return e;
        }
        let unit = a.dv() * self.area_density * self.emissivity;
        let background = fourth(self.ambient);
        let mut xyz = ZERO;
        let mut centroid = ZERO;
        for (i, c) in d.cell[..a.cells].iter().enumerate() {
            if c.h <= 0. || c.d <= 0. || c.solid != 0. {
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
        let position = a.world(mul(centroid, 1. / e.flux));
        if position.iter().any(|x| !x.is_finite() || x.abs() > 10000.) {
            e.rejected = 1;
            return e;
        }
        let lumens = e.flux.min(200_000.);
        let previous = if old.id == a.id {
            old.position
        } else {
            position
        };
        let previous_lumens = if old.id == a.id { old.lumens } else { 0. };
        let radius = sqrt(lumens.max(previous_lumens) / (4. * core::f32::consts::PI * self.cutoff))
            .clamp(0.1, self.range);
        e.light = PointLight {
            id: a.id,
            priority: self.priority,
            scattering: self.scattering,
            reserved: 0,
            position,
            radius,
            previous,
            previous_lumens,
            color: rgb(xyz),
            lumens,
        };
        e
    }
}

impl State {
    pub fn radiate(&mut self, t: u32) {
        let mut rows = [PointLight::default(); N];
        let mut n = 0;
        for (i, l) in self.layer.iter_mut().enumerate() {
            if l.a.id == 0 || l.thermal.ambient == 0. {
                continue;
            }
            l.emission = l
                .thermal
                .integrate(&l.a, &self.display[i], l.emission.light, t);
            if l.emission.light.id != 0 {
                rows[n] = l.emission.light;
                n += 1;
            }
        }
        if n != 0 || self.published != 0 {
            if n == 2 && rows[0].id > rows[1].id {
                rows.swap(0, 1)
            }
            psy::publish(key("lamps"), &rows[..n]);
            self.published = n as u32;
        }
    }

    pub fn radiation(&self) {
        let slot = self.slot(u("region"));
        let (cf, e) = slot
            .map(|i| (self.layer[i].thermal, self.layer[i].emission))
            .unwrap_or_default();
        let light = e.light;
        flag("found", slot.is_some());
        flag("enabled", cf.enabled != 0);
        flag("published", light.id != 0);
        flag("limited", e.flux > 200_000.);
        flag("outOfBounds", e.rejected != 0);
        out("tick", e.tick);
        out("lightId", light.id);
        out("cells", e.contributing);
        out("powerW", e.watts);
        out("effectiveAreaM2", e.area);
        out("peakK", e.kelvin);
        out("rawLumens", e.flux);
        out("lumens", light.lumens);
        out("color", light.color);
        out("position", light.position);
        out("previous", light.previous);
        out("previousLumens", light.previous_lumens);
        out("radius", light.radius);
        out("priority", cf.priority);
        out("scattering", cf.scattering);
    }
}
