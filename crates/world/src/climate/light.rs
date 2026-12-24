//! Planetary sky radiance in three representative wavelength bands. The host
//! integrates optical lengths in metres. The small lookup is parameterized by
//! view elevation and distance from the dominant directional source.
use super::Weather;
use crate::Result;
use glam::{Quat, Vec3, Vec4, vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

pub const WAVELENGTHS_NM: [f32; 3] = [650., 550., 450.];
pub const LUX_PER_UNIT: f32 = 25000.;
const INV_PI: f32 = 1. / PI;

/// Inputs beyond the original scripted weather controls. Every project gets
/// these defaults, including projects with no Atmosphere record.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Optics {
    pub planet_radius_m: f32,
    pub top_m: f32,
    pub sea_level_m: f32,
    pub molecular_height_m: f32,
    pub aerosol_height_m: f32,
    pub aerosol_depth: f32,
    pub aerosol_g: f32,
    pub aerosol_albedo: f32,
    pub ozone: f32,
    pub ground_albedo: [f32; 3],
    pub solar_rgb: [f32; 3],
    pub moon_rgb: [f32; 3],
    pub moon_direction: Option<[f32; 3]>,
    pub moon_lux: f32,
    pub night_gain: f32,
    pub dark_exposure_stops: f32,
    pub fog_height_m: f32,
    pub orbit_period_s: f32,
    pub orbit_axis: [f32; 3],
}
impl Default for Optics {
    fn default() -> Self {
        Self {
            planet_radius_m: 6_371_000.,
            top_m: 100_000.,
            sea_level_m: 0.,
            molecular_height_m: 8000.,
            aerosol_height_m: 1200.,
            aerosol_depth: 0.082,
            aerosol_g: 0.76,
            aerosol_albedo: 0.91,
            ozone: 1.,
            ground_albedo: [0.17, 0.19, 0.14],
            solar_rgb: [1., 0.98, 0.95],
            moon_rgb: [0.66, 0.79, 1.],
            moon_direction: None,
            moon_lux: 0.25,
            night_gain: 18000.,
            dark_exposure_stops: 2.65,
            fog_height_m: 14.,
            orbit_period_s: 0.,
            orbit_axis: [0., 0., 1.],
        }
    }
}
pub fn valid_direction(d: [f32; 3]) -> bool {
    d.iter().all(|v| v.abs() <= 5.) && Vec3::from_array(d).length_squared() >= 1e-8
}
impl Optics {
    pub fn validate(&self) -> Result<()> {
        for (k, val, lo, hi) in [
            (
                "planetRadiusM",
                self.planet_radius_m,
                1_000_000.,
                100_000_000.,
            ),
            ("topM", self.top_m, 45_000., 200_000.),
            ("seaLevelM", self.sea_level_m, -90_000., 90_000.),
            ("molecularHeightM", self.molecular_height_m, 1000., 20000.),
            ("aerosolHeightM", self.aerosol_height_m, 100., 10000.),
            ("aerosolDepth", self.aerosol_depth, 0., 2.),
            ("aerosolG", self.aerosol_g, -0.8, 0.93),
            ("aerosolAlbedo", self.aerosol_albedo, 0., 1.),
            ("ozone", self.ozone, 0., 4.),
            ("moonLux", self.moon_lux, 0., 5.),
            ("nightGain", self.night_gain, 1., 50000.),
            ("darkExposureStops", self.dark_exposure_stops, 0., 8.),
            ("fogHeightM", self.fog_height_m, 0.2, 4000.),
        ] {
            if !(lo..=hi).contains(&val) {
                return Err(format!("atmosphere.optics.{k} must be {lo}..{hi}"));
            }
        }
        if !self.ground_albedo.iter().all(|v| (0.0..=0.95).contains(v)) {
            return Err("atmosphere.optics.groundAlbedo values must be 0..0.95".into());
        }
        if !self
            .solar_rgb
            .iter()
            .chain(self.moon_rgb.iter())
            .all(|v| (0.0..=4.).contains(v))
        {
            return Err("atmosphere.optics source RGB values must be 0..4".into());
        }
        if !(self.orbit_period_s == 0. || (10.0..=10000000.).contains(&self.orbit_period_s))
            || !valid_direction(self.orbit_axis)
            || self.moon_direction.is_some_and(|d| !valid_direction(d))
        {
            return Err("atmosphere.optics needs nonzero directions and orbitPeriodS 0 (static) or 10..10000000".into());
        }
        Ok(())
    }
    fn observer(&self, y: f32) -> f32 {
        (y - self.sea_level_m).clamp(0., self.top_m - 0.5)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Compact,
    Standard,
    Offline,
}
impl Quality {
    pub fn size(self) -> [u32; 2] {
        match self {
            Self::Compact => [64, 24],
            Self::Standard => [96, 36],
            Self::Offline => [96, 36],
        }
    }
    fn steps(self) -> (u32, u32, usize) {
        match self {
            Self::Compact => (13, 8, 3),
            Self::Standard => (20, 12, 4),
            Self::Offline => (32, 20, 6),
        }
    }
}
fn smooth(lo: f32, hi: f32, x: f32) -> f32 {
    let f = ((x - lo) / (hi - lo)).clamp(0., 1.);
    f * f * (3. - 2. * f)
}
pub fn luma(v: Vec3) -> f32 {
    v.dot(vec3(0.2126, 0.7152, 0.0722))
}

/// Optical thickness per metre at unit density in each band.
#[derive(Clone, Copy)]
struct Spectrum {
    molecular: Vec3,
    aerosol: Vec3,
    ozone: Vec3,
}
impl Spectrum {
    fn new(o: &Optics) -> Self {
        let q = Vec3::splat(550.) / Vec3::from_array(WAVELENGTHS_NM);
        Self {
            molecular: q * q * q * q * 0.0000132,
            aerosol: q * (o.aerosol_depth / o.aerosol_height_m),
            // Triangular absorption profile from 10 km to 40 km, peak 25 km.
            ozone: vec3(0.007, 0.019, 0.001) * o.ozone / 15000.,
        }
    }
    fn tau(self, d: Vec3) -> Vec3 {
        self.molecular * d.x + self.aerosol * d.y + self.ozone * d.z
    }
}
fn density(o: &Optics, h: f32) -> Vec3 {
    vec3(
        attenuation(h / o.molecular_height_m),
        attenuation(h / o.aerosol_height_m),
        (1. - (h - 25000.).abs() / 15000.).max(0.),
    )
}
// Evaluate altitude and shell exit without subtracting radii of similar size.
// Near the ground that subtraction loses sub-metre ray travel in an f32.
fn rise(radius: f32, mu: f32, s: f32) -> f32 {
    let dz = s * (2. * radius * mu + s);
    dz / ((radius * radius + dz).max(0.).sqrt() + radius)
}
fn path(o: &Optics, h: f32, mu: f32) -> f32 {
    let r = o.planet_radius_m + h;
    let a = (o.top_m - h) * (2. * r + o.top_m - h);
    let b = r * mu;
    let root = (b * b + a).sqrt();
    if b < 0. {
        root - b
    } else {
        a / (root + b).max(1e-5)
    }
}
fn dip(o: &Optics, h: f32) -> f32 {
    (h * (2. * o.planet_radius_m + h)).sqrt() / (o.planet_radius_m + h)
}
fn visible(o: &Optics, h: f32, y: f32) -> f32 {
    smooth(-0.00465, 0.00465, y + dip(o, h))
}

/// Quadratic midpoint segments concentrate work near the densest point
/// of a grazing path. Split an inward ray at its tangent before integration.
fn lengths(o: &Optics, h: f32, y: f32, steps: u32) -> Vec3 {
    let distance = path(o, h, y);
    let r = o.planet_radius_m + h;
    let closest = (-r * y).clamp(0., distance);
    let inv = 1. / (steps * steps) as f32;
    let mut integral = Vec3::ZERO;
    for travel in [-closest, distance - closest] {
        if travel.abs() < 0.001 {
            continue;
        }
        let scale = travel * inv;
        for i in 0..steps {
            let dt = (2 * i + 1) as f32 * scale;
            let t = closest + (i * i) as f32 * scale + 0.5 * dt;
            integral += density(o, (h + rise(r, y, t)).max(0.)) * dt.abs();
        }
    }
    integral
}
fn transmission(o: &Optics, c: Spectrum, h: f32, y: f32, steps: u32) -> Vec3 {
    let vis = visible(o, h, y);
    if vis == 0. {
        return Vec3::ZERO;
    }
    let t = c.tau(lengths(o, h, y, steps));
    (-t).exp() * vis
}

/// What the air takes from the light of the sun or moon on its way to each
/// height. It depends on nothing but the atmosphere, so it serves for as long
/// as that stays the same, while the sun moves in every frame.
#[derive(Clone)]
pub struct Air {
    optics: Optics,
    /// Logarithm of the optical depth, by height and then by the sine of the
    /// elevation. Both are spaced for the thin layer that holds most of it.
    depth: Vec<Vec3>,
}
impl Air {
    const HEIGHTS: usize = 40;
    const ANGLES: usize = 96;
    pub fn new(o: &Optics) -> Self {
        let c = Spectrum::new(o);
        let rows = crate::parallel::par_map_indexed(&(0..Self::HEIGHTS).collect::<Vec<_>>(), 4, |_, &k| {
            // Even steps in the distance to the horizon.
            let far = (k as f32 / (Self::HEIGHTS - 1) as f32) * Self::horizon(o, o.top_m);
            let r = o.planet_radius_m;
            let h = (far * far / ((r * r + far * far).sqrt() + r)).min(o.top_m - 0.5);
            let low = Self::lowest(o, h);
            std::array::from_fn::<Vec3, { Self::ANGLES }, _>(|i| {
                let u = i as f32 / (Self::ANGLES - 1) as f32;
                let tau = c.tau(lengths(o, h, (low + (1. - low) * u * u).min(1.), 24));
                tau.max(Vec3::splat(1e-9)).map(f32::ln)
            })
        });
        Self { optics: *o, depth: rows.concat() }
    }
    pub fn fits(&self, o: &Optics) -> bool {
        self.optics == *o
    }
    fn horizon(o: &Optics, h: f32) -> f32 {
        (h * (2. * o.planet_radius_m + h)).sqrt()
    }
    /// Below this no part of the sun or moon is seen.
    fn lowest(o: &Optics, h: f32) -> f32 {
        -dip(o, h) - 0.00465
    }
    fn transmission(&self, o: &Optics, h: f32, y: f32) -> Vec3 {
        let vis = visible(o, h, y);
        if vis == 0. {
            return Vec3::ZERO;
        }
        let low = Self::lowest(o, h);
        let row = (Self::horizon(o, h) / Self::horizon(o, o.top_m)).min(1.) * (Self::HEIGHTS - 1) as f32;
        let column = ((y - low) / (1. - low)).clamp(0., 1.).sqrt() * (Self::ANGLES - 1) as f32;
        let (j, i) = ((row as usize).min(Self::HEIGHTS - 2), (column as usize).min(Self::ANGLES - 2));
        let at = |j: usize| {
            let k = j * Self::ANGLES + i;
            self.depth[k].lerp(self.depth[k + 1], column - i as f32)
        };
        (-at(j).lerp(at(j + 1), row - j as f32).exp()).exp() * vis
    }
}
fn phase(g: f32, mu: f32) -> (f32, f32) {
    let ray = 3. * (1. + mu * mu) * (INV_PI / 16.);
    let denom = (1. + g * g - 2. * g * mu).max(1e-5);
    // Cornette-Shanks preserves the molecular limit as g approaches zero.
    let particulate = ray * (2. * (1. - g * g)) / ((2. + g * g) * denom * denom.sqrt());
    (ray, particulate)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub sun: Vec3,
    pub solar_visibility: f32,
    pub solar_energy: Vec3,
    pub moon: Vec3,
    pub lunar_visibility: f32,
    pub phase: f32,
    pub lunar_energy: Vec3,
    pub primary: Vec3,
    pub is_moon: bool,
    pub direct: Vec3,
    pub altitude: f32,
    pub solar_tau: Vec3,
}

impl Source {
    /// Canonical real-time bins prevent path-dependent map reuse while walking.
    /// Direct light and offline maps always use the actual observer altitude.
    pub fn lookup_height(self, q: Quality) -> f32 {
        if q == Quality::Offline {
            self.altitude
        } else {
            (self.altitude * 0.5).floor() * 2.
        }
    }
    pub fn for_lookup(self, o: &Optics, q: Quality, at_eye_y: impl FnOnce(f32) -> Self) -> Self {
        let altitude = self.lookup_height(q);
        if altitude == self.altitude {
            return self;
        }
        let canonical = at_eye_y(altitude + o.sea_level_m);
        if canonical.is_moon == self.is_moon {
            canonical
        } else {
            // A 2 m shift can straddle dusk. Retain the light used for
            // shadows and avoid adding irradiance from below the horizon.
            Self {
                altitude,
                direct: Vec3::ZERO,
                ..self
            }
        }
    }
    pub fn evaluate(o: &Optics, w: &Weather, eye_y: f32, seconds: f32, day_cycle: f32) -> Self {
        let altitude = o.observer(eye_y);
        let mut orbit = Quat::from_rotation_y(day_cycle * seconds * 0.001);
        if o.orbit_period_s > 0. {
            let angle = TAU * ((seconds / o.orbit_period_s).rem_euclid(1.));
            orbit =
                Quat::from_axis_angle(Vec3::from_array(o.orbit_axis).normalize(), angle) * orbit;
        }
        let sun = orbit * Vec3::from_array(w.sun).normalize_or(Vec3::Y);
        let moon = o
            .moon_direction
            .map_or(-sun, |m| orbit * Vec3::from_array(m).normalize());
        let phase = (0.5 - 0.5 * sun.dot(moon)).clamp(0., 1.);
        let solar_visibility = visible(o, altitude, sun.y);
        let lunar_visibility = visible(o, altitude, moon.y);
        let daylight = smooth(-0.24, -0.045, sun.y);
        let night_gain = 1. + (o.night_gain - 1.) * (1. - daylight);
        let solar_energy = Vec3::from_array(o.solar_rgb) * w.sun_strength * 1.28;
        let lunar_energy =
            Vec3::from_array(o.moon_rgb) * (o.moon_lux * phase * night_gain / LUX_PER_UNIT);
        let spectrum = Spectrum::new(o);
        let solar_tau = if solar_visibility > 0. {
            spectrum.tau(lengths(o, altitude, sun.y, 36))
        } else {
            Vec3::splat(100.)
        };
        let sunlight = solar_energy * solar_visibility * (-solar_tau).exp();
        let moonlight = lunar_energy * transmission(o, spectrum, altitude, moon.y, 24);
        let is_moon = luma(moonlight) > luma(sunlight)
            || (sun.y < 0. && moon.y > 0. && solar_visibility == 0.);
        let primary = if is_moon { moon } else { sun };
        let direct = if is_moon { moonlight } else { sunlight };
        Self {
            sun,
            solar_visibility,
            solar_energy,
            moon,
            lunar_visibility,
            phase,
            lunar_energy,
            primary,
            is_moon,
            direct,
            altitude,
            solar_tau,
        }
    }
}

// Phase-free solar and lunar integrals at three azimuths. Only the planetary
// shadow and paths toward the sources depend on azimuth. Evaluating the
// analytic phase afterwards keeps the forward peak sharp even in Compact.
#[derive(Default, Clone, Copy)]
struct Beam {
    ray: Vec3,
    particles: Vec3,
}
impl Beam {
    fn add(&mut self, segment: Self, t: Vec3) {
        self.ray += segment.ray * t;
        self.particles += segment.particles * t;
    }
    fn lerp(self, rhs: Self, t: f32) -> Self {
        Self {
            ray: self.ray.lerp(rhs.ray, t),
            particles: self.particles.lerp(rhs.particles, t),
        }
    }
    fn weighted(self, g: f32, mu: f32) -> Vec3 {
        let (ray, mie) = phase(g, mu.clamp(-1., 1.));
        self.ray * ray + self.particles * mie
    }
}
#[derive(Default, Clone, Copy)]
struct Row {
    sun: [Beam; 3],
    moon: [Beam; 3],
    incoming: Vec3,
    transmittance: Vec3,
}
#[derive(Clone, Copy)]
struct Arc {
    mid: f32,
    swing: f32,
}
impl Arc {
    fn new(y: f32, axis: Vec3, source: Vec3) -> Self {
        let azimuth = Vec3::new(axis.x, 0., axis.z).normalize_or(Vec3::X);
        Self {
            mid: y * source.y,
            swing: (1. - y * y).max(0.).sqrt() * azimuth.dot(source),
        }
    }
    fn mu(&self, q: f32) -> f32 {
        (self.mid + self.swing * q).clamp(-1., 1.)
    }
    fn coord(&self, mu: f32) -> f32 {
        ((mu - self.mid) / self.swing.max(1e-6)).clamp(-1., 1.)
    }
}
fn fraction(t: Vec3, trans: Vec3) -> Vec3 {
    // Stable integration factor (1-exp(-x))/x, including a vanishing path.
    Vec3::select(
        t.cmplt(Vec3::splat(0.001)),
        Vec3::ONE - t * 0.5,
        (Vec3::ONE - trans) / t.max(Vec3::splat(0.00001)),
    )
}

impl Row {
    fn integrate(o: &Optics, c: Spectrum, s: Source, y: f32, quality: Quality, air: Option<&Air>) -> Self {
        let mut out = Row {
            transmittance: Vec3::ONE,
            ..Default::default()
        };
        let (n, light_steps, _) = quality.steps();
        let r = o.planet_radius_m + s.altitude;
        let step = path(o, s.altitude, y) / (n * n) as f32;
        let solar = Arc::new(y, s.primary, s.sun);
        let lunar = Arc::new(y, s.primary, s.moon);
        for i in 0..n {
            let ds = (2 * i + 1) as f32 * step;
            let t = (i * i) as f32 * step + 0.5 * ds;
            let h = s.altitude + rise(r, y, t);
            let column = density(o, h) * ds;
            let tau = c.tau(column);
            let tr = (-tau).exp();
            let weight = out.transmittance * fraction(tau, tr);
            let segment = Beam {
                ray: weight * column.x * c.molecular,
                particles: weight * column.y * c.aerosol * o.aerosol_albedo,
            };
            out.transmittance *= tr;
            out.incoming += segment.ray + segment.particles;
            let energy = |direction: Vec3, mu: f32, source: Vec3| {
                let local = (direction.y * r + t * mu) / (o.planet_radius_m + h);
                let local = local.clamp(-1., 1.);
                source
                    * match air {
                        Some(air) => air.transmission(o, h, local),
                        None => transmission(o, c, h, local, light_steps),
                    }
            };
            for (k, q) in [-1., 0., 1.].into_iter().enumerate() {
                if s.sun.y > -0.66 {
                    out.sun[k].add(segment, energy(s.sun, solar.mu(q), s.solar_energy));
                }
                if s.moon.y > -0.66 && s.lunar_energy.max_element() > 1e-6 {
                    out.moon[k].add(segment, energy(s.moon, lunar.mu(q), s.lunar_energy));
                }
            }
        }
        out
    }
    fn light(self, o: &Optics, s: Source, y: f32, mu: f32) -> Vec3 {
        let q = Arc::new(y, s.primary, s.primary).coord(mu);
        let lerp = |v: [Beam; 3]| v[1].lerp(v[if q < 0. { 0 } else { 2 }], q.abs());
        let sun = Arc::new(y, s.primary, s.sun);
        let moon = Arc::new(y, s.primary, s.moon);
        lerp(self.sun).weighted(o.aerosol_g, sun.mu(q))
            + lerp(self.moon).weighted(o.aerosol_g, moon.mu(q))
    }
}

#[derive(Clone)]
pub struct Lookup {
    pub size: [u32; 2],
    pub pixels: Vec<Vec4>,
    /// Directional average over the upper hemisphere.
    pub ambient: Vec3,
    pub indirect: Vec3,
    pub optical_depth: Vec3,
    pub orders: u32,
}
impl Lookup {
    /// With `air`, which has to fit `o`, a third of the work is left.
    pub fn integrate(o: &Optics, s: Source, q: Quality, air: Option<&Air>) -> Self {
        let [width, height] = q.size();
        let c = Spectrum::new(o);
        let n = (height - 1) as f32;
        // Each row follows the air along one elevation, which is nearly all of
        // the work. A moving sun asks for them again in every frame.
        let rows = crate::parallel::par_map_indexed(&(0..height).collect::<Vec<_>>(), 8, |_, &k| {
            let u = k as f32 / n;
            (Row::integrate(o, c, s, u * u, q, air), u * u)
        });
        let mut average = Vec3::ZERO;
        let mut feedback = Vec3::ZERO;
        for (k, &(row, y)) in rows.iter().enumerate() {
            let u = k as f32 / n;
            // Analytic solid-angle weights for rings spaced in sqrt(elevation).
            let a = (u - 0.5 / n).max(0.);
            let b = (u + 0.5 / n).min(1.);
            let weight = b * b - a * a;
            let arc = Arc::new(y, s.primary, s.primary);
            let mut integral = Vec3::ZERO;
            for az in [
                -0.98078525,
                -0.8314696,
                -0.55557024,
                -0.19509032,
                0.19509032,
                0.55557024,
                0.8314696,
                0.98078525,
            ] {
                integral += row.light(o, s, y, arc.mu(az));
            }
            average += integral * (weight / 8.);
            feedback += row.incoming * weight;
        }
        // Isotropic multiple-scattering closure. After the first directional
        // integral, return the incident mean through each row's integrated
        // single-scattering albedo. The lower hemisphere is Lambertian.
        let albedo = Vec3::from_array(o.ground_albedo);
        let ground = s.direct * s.primary.y.max(0.) * INV_PI;
        let mut mean = (average + (ground + average) * albedo) * 0.5;
        let mut source = Vec3::ZERO;
        let orders = q.steps().2;
        for _ in 1..orders {
            source += mean;
            mean = mean * feedback * (1. + albedo) * 0.5;
        }
        let indirect = source * feedback;
        // A dim background remains when both bodies are below the horizon.
        let airglow = vec3(0.003, 0.005, 0.010)
            * (1. - smooth(-0.25, 0., s.sun.y))
            * (o.night_gain / 18000.).min(2.);
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for &(row, y) in &rows {
            for i in 0..width {
                let u = i as f32 / (width - 1) as f32;
                let mu = 1. - 2. * u * u;
                let first = row.light(o, s, y, mu);
                let sum = first + row.incoming * source + airglow;
                pixels.push(
                    sum.clamp(Vec3::ZERO, Vec3::splat(65000.))
                        .extend(luma(row.transmittance)),
                );
            }
        }
        Self {
            size: [width, height],
            pixels,
            ambient: average + indirect + airglow,
            indirect,
            optical_depth: c.tau(lengths(o, s.altitude, 1., 40)),
            orders: orders as u32,
        }
    }
    /// Linear lookup with texel centres at both endpoints, matching WGSL.
    pub fn sample(&self, d: Vec3, primary: Vec3) -> Vec4 {
        let v = d.normalize_or(Vec3::Y);
        let [w, h] = self.size;
        let x = ((1. - v.dot(primary)) * 0.5).clamp(0., 1.).sqrt() * (w - 1) as f32;
        let y = v.y.clamp(0., 1.).sqrt() * (h - 1) as f32;
        let (i, j) = (x as u32, y as u32);
        let tap = |i: u32, j: u32| self.pixels[(j * w + i) as usize];
        let row = |j| tap(i, j).lerp(tap((i + 1).min(w - 1), j), x - i as f32);
        row(j).lerp(row((j + 1).min(h - 1)), y - j as f32)
    }
}

/// Baseline exponential height fog and a homogeneous haze. A separate
/// integration pass handles finite authored participating volumes.
pub fn aerial(o: &Optics, w: &Weather) -> Vec4 {
    let wet = 1. + 0.65 * w.rain;
    Vec4::new(
        0.0015 * w.fog * wet,
        o.fog_height_m,
        o.sea_level_m,
        0.0011 * w.fog * wet + 0.008 * w.snow,
    )
}
/// Glam's scalar libm path is shared by native and Wasm gameplay.
pub fn attenuation(depth: f32) -> f32 {
    glam::Vec2::splat(-depth).exp().x
}
pub fn optical_depth(origin: Vec3, p: Vec3, a: Vec4) -> f32 {
    let start = (origin.y - a.z).max(0.) / a.y;
    let end = (p.y - a.z).max(0.) / a.y;
    let span = (start - end).abs();
    let mean = attenuation(start.min(end))
        * if span < 0.001 {
            1. - span * 0.5
        } else {
            (1. - attenuation(span)) / span
        };
    origin.distance(p) * (a.x * mean + a.w)
}
/// Photographic sensitivity compensation for a procedural sky. Applied at
/// display time. Physical scene radiance, bloom source and probes are unchanged.
pub fn dark_exposure(o: &Optics, s: &Source) -> f32 {
    let twilight = 1. - smooth(-0.046, 0.035, s.sun.y);
    glam::Vec2::splat(o.dark_exposure_stops * twilight).exp2().x
}
pub fn direct(source: &Source, w: &Weather) -> Vec3 {
    source.direct * (1. - 0.21 * w.rain - 0.14 * w.snow)
}
pub fn ambient_gain(w: &Weather) -> f32 {
    1. - 0.18 * w.rain - 0.11 * w.snow
}
