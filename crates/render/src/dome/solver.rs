//! One sky solution shared by the camera, shadow atlas, GI updates, reflections,
//! particles, local scattering, and water.
use super::{Dome, Quality, w};
use crate::lighting::Frame;
use glam::{Vec3, Vec4};
use serde_json::{Value, json};
use world::climate::{
    ResolvedClouds, Weather, field,
    light::{self, Lookup, Optics, Source},
};

#[derive(Clone, Copy)]
pub struct Illumination {
    pub sun: Vec4,
    pub direct: Vec4,
    pub solar: Vec4,
    pub lunar: Vec4,
    pub aerial: Vec4,
    pub exposure_gain: f32,
    pub abrupt_weather: bool,
    pub ambient_gain: f32,
    pub ambient_color: Vec3,
}
impl Illumination {
    pub fn bind(self, f: &mut Frame) {
        f.solar = self.solar;
        f.lunar = self.lunar;
        f.direct = self.direct;
        f.aerial = self.aerial;
        f.sky.z = if f.sky.x < 0.5 {
            self.ambient_gain
        } else {
            f.sky.z * self.ambient_gain
        };
        if f.sky.x < 0.5 {
            f.zenith = self.ambient_color.extend(1.);
        }
    }
    pub fn discontinuity(&self, other: &Frame) -> bool {
        let bright = |v: Vec4| light::luma(v.truncate());
        let delta = (self.direct.truncate() - other.direct.truncate()).length();
        let scale = bright(self.direct).max(bright(other.direct)).max(0.15);
        self.abrupt_weather
            || (self.direct.w - other.direct.w).abs() > 0.18
            || delta > scale * 0.45
            || (self.sun.truncate() - other.sun.truncate()).length_squared() > 0.36
            || (self.aerial.x - other.aerial.x).abs() > 0.002
            || (self.aerial.w - other.aerial.w).abs() > 0.002
    }
}

pub(super) struct Solution {
    quality: Quality,
    lookup: Option<(Optics, Source, Quality, Lookup)>,
    cloud_sh_key: Option<Vec<u32>>,
    cloud_sh: ([Vec4; 9], Vec3),
    source: Option<Source>,
    supplied: Option<field::Sample>,
    provider: Value,
    updates: u32,
    update_ms: f64,
    last_cost: f64,
    uploaded: usize,
    reason: &'static str,
}

impl Solution {
    pub(super) fn new(quality: Quality) -> Self {
        Self {
            quality,
            lookup: None,
            cloud_sh_key: None,
            cloud_sh: ([Vec4::ZERO; 9], Vec3::ZERO),
            source: None,
            supplied: None,
            provider: Value::Null,
            updates: 0,
            update_ms: 0.,
            last_cost: 0.,
            uploaded: 0,
            reason: "initial",
        }
    }
    fn update(
        &mut self,
        queue: &w::Queue,
        texture: &w::Texture,
        optics: &Optics,
        source: Source,
        quality: Quality,
        at_height: impl FnOnce(f32) -> Source,
    ) -> Vec3 {
        // Canonical bins avoid path dependent cache reuse while walking. Keep
        // exact altitude for direct light and all offline exposures.
        let mut s = source;
        s.altitude = source.lookup_height(quality);
        self.reason = match &self.lookup {
            None => "initial",
            Some((o, _, _, _)) if o != optics => "optics",
            Some((_, _, q, _)) if *q != quality => "profile",
            Some((_, old, _, _)) if old.altitude != s.altitude => "altitude",
            Some((_, old, _, _))
                if old.sun.y != s.sun.y
                    || old.moon.y != s.moon.y
                    || old.is_moon != s.is_moon
                    || old.solar_energy != s.solar_energy
                    || old.lunar_energy != s.lunar_energy =>
            {
                "lighting"
            }
            Some((_, _, _, data)) => {
                self.reason = "retained";
                return data.ambient;
            }
        };
        let start = crate::timestamp();
        let s = source.for_lookup(optics, quality, at_height);
        let map = Lookup::integrate(optics, s, quality);
        let [width, height] = map.size;
        let values = map
            .pixels
            .iter()
            .map(|v| v.to_array().map(|x| half::f16::from_f32(x).to_bits()))
            .collect::<Vec<_>>();
        let bytes = bytemuck::cast_slice::<_, u8>(&values);
        queue.write_texture(
            texture.as_image_copy(),
            bytes,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            w::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.uploaded = bytes.len();
        self.updates += 1;
        let average = map.ambient;
        self.lookup = Some((*optics, s, quality, map));
        self.cloud_sh_key = None;
        self.update_ms = crate::timestamp() - start;
        average
    }

    /// Project the procedural clear sky + active planet-scale cloud deck +
    /// ground return into 9 real spherical-harmonic bands (normalized by pi)
    /// so diffuse surfaces and GI bounce reflect overcast sky coloration.
    /// It takes the cover setting for the part of the sky that clouds hide, so
    /// it is 3 to 6 times too bright at a cover of 0.45. Games were lit by hand
    /// against it. Those that set `drawnLight` get `drawn_diffuse` instead.
    fn cloud_diffuse(
        &mut self,
        optics: &Optics,
        source: Source,
        clouds: &ResolvedClouds,
    ) -> [Vec4; 9] {
        let q = |x: f32| (x.clamp(-10.0, 10.0) * 1000.0).round() as i32 as u32;
        let key = [
            self.updates,
            q(clouds.coverage),
            q(clouds.density),
            q(clouds.cloud_type),
            q(clouds.cirrus),
            q(clouds.multi_scatter + clouds.silver_lining * 0.25),
            q(source.primary.x * 0.5 + source.primary.y),
            q(source.primary.z),
        ];
        if self.cloud_sh_key.as_deref() == Some(&key) {
            return self.cloud_sh.0;
        }
        let Some((_, _, _, map)) = self.lookup.as_ref() else {
            return [Vec4::ZERO; 9];
        };
        let ground_albedo = Vec3::from_array(optics.ground_albedo);
        let mean_sun_t = clouds.mean_transmittance(source.primary.y);
        let overcast = clouds.overcast_factor();
        let ground_rad = ground_albedo
            * (source.direct * mean_sun_t * source.primary.y.max(0.0) / std::f32::consts::PI
                + map.ambient * (1.0 - 0.22 * overcast));
        let sh = project(64, |dir| {
            if dir.y < 0.0 {
                ground_rad
            } else {
                let clear = map.sample(dir, source.primary).truncate();
                let slant = 1.0 / dir.y.clamp(0.12, 1.0);
                let cum_alpha = clouds.coverage
                    * (1.0 - (-clouds.density * (1.35 + 1.65 * clouds.cloud_type) * slant).exp());
                let cir_alpha = clouds.cirrus * (1.0 - (-0.32 * slant).exp());
                let alpha = (cum_alpha + cir_alpha * (1.0 - cum_alpha)).clamp(0.0, 1.0);
                let mu = dir.dot(source.primary).clamp(-1.0, 1.0);
                let phase = 0.22
                    + 0.36 * clouds.multi_scatter.clamp(0.0, 2.0)
                    + 0.38 * clouds.silver_lining.clamp(0.0, 2.0) * (0.5 + 0.5 * mu).powi(4);
                let cloud_sun = source.direct * mean_sun_t * phase * (0.45 + 0.55 * dir.y);
                let cloud_amb = map.ambient * (0.52 + 0.42 * dir.y) + ground_rad * 0.24;
                let cloud_lit = (cloud_sun + cloud_amb) * (1.0 - 0.22 * overcast * (1.0 - dir.y));
                clear * (1.0 - alpha) + cloud_lit * alpha
            }
        });
        self.cloud_sh = (sh, Vec3::ZERO);
        self.cloud_sh_key = Some(key.to_vec());
        sh
    }

    /// The same for the clouds that are drawn, so that surfaces beyond the
    /// probe grids match the sky that the probes trace. Also returns the mean
    /// of the upper hemisphere.
    fn drawn_diffuse(
        &mut self,
        optics: &Optics,
        source: Source,
        clouds: &ResolvedClouds,
    ) -> ([Vec4; 9], Vec3) {
        let cover = clouds.drawn_cover();
        let through = clouds.mean_transmittance(source.primary.y);
        let q = |x: f32| (x.clamp(-10.0, 10.0) * 1000.0).round() as i32 as u32;
        let key = [
            self.updates,
            q(cover),
            q(through),
            q(source.primary.x),
            q(source.primary.y),
            q(source.primary.z),
        ];
        if self.cloud_sh_key.as_deref() == Some(&key) {
            return self.cloud_sh;
        }
        let Some((_, _, _, map)) = self.lookup.as_ref() else {
            return ([Vec4::ZERO; 9], Vec3::ZERO);
        };
        const N: usize = 256;
        let mut upper = Vec3::ZERO;
        let ground_albedo = Vec3::from_array(optics.ground_albedo);
        // What the sun gives a level white surface, as radiance.
        let sun = source.direct * source.primary.y.max(0.0) / std::f32::consts::PI;
        let ground_rad = ground_albedo
            * (sun * (1.0 - cover * (1.0 - through))
                + map.ambient * (1.0 - 0.22 * cover));
        let sh = project(N, |dir| {
            if dir.y < 0.0 {
                ground_rad
            } else {
                let clear = map.sample(dir, source.primary).truncate();
                // A cloud turns its shaded side to the ground: about a
                // quarter of the sun's light that passes comes out there.
                let cloud = sun * through * 0.24 * (0.45 + 0.55 * dir.y)
                    + map.ambient * (0.52 + 0.42 * dir.y)
                    + ground_rad * 0.24;
                let rad = clear.lerp(cloud, cover);
                upper += rad * (2.0 / N as f32);
                rad
            }
        });
        self.cloud_sh = (sh, upper);
        self.cloud_sh_key = Some(key.to_vec());
        self.cloud_sh
    }
}

/// Project the light from every direction into 9 bands, normalized by pi.
fn project(n: usize, mut light: impl FnMut(Vec3) -> Vec3) -> [Vec4; 9] {
    const GOLDEN: f32 = 2.3999632;
    let mut sums = [glam::DVec3::ZERO; 9];
    for i in 0..n {
        let y = 1.0 - 2.0 * (i as f32 + 0.5) / n as f32;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let (s, c) = (i as f32 * GOLDEN).sin_cos();
        let dir = Vec3::new(c * r, y, s * r);
        let rad = light(dir).as_dvec3();
        for (acc, coeff) in sums.iter_mut().zip(art::radiance::basis(dir)) {
            *acc += rad * f64::from(coeff);
        }
    }
    let norms = [1., 2., 2., 2., 3.75, 3.75, 3.75, 0.3125, 0.9375];
    std::array::from_fn(|i| (sums[i] * (norms[i] / n as f64)).as_vec3().extend(0.0))
}

impl Dome {
    pub fn illuminate(
        &mut self,
        queue: &w::Queue,
        env: &world::Environment,
        w: &mut Weather,
        provider: Option<field::Binding<'_>>,
        eye: Vec3,
        seconds: f32,
        offline: bool,
    ) -> Illumination {
        let started = crate::timestamp();
        let state = &mut self.solution;
        let sample = field::resolve(provider.and_then(|p| p.field), eye, w);
        sample.apply(w);
        let abrupt_weather = state.supplied.is_some_and(|p| {
            (p.density - sample.density).abs() > 0.35
                || (p.clouds - sample.clouds).abs() > 0.35
                || (p.ambient - sample.ambient).abs() > 0.25
        });
        state.supplied = provider.map(|_| sample);
        state.provider = provider.map_or(Value::Null, |p| p.report());
        let optics = env
            .atmosphere
            .as_ref()
            .and_then(|a| a.optics)
            .unwrap_or_default();
        let source = Source::evaluate(&optics, w, eye.y, seconds, env.day_cycle);
        state.source = Some(source);
        state.uploaded = 0;
        let profile = if offline && state.quality == Quality::Standard {
            Quality::Offline
        } else {
            state.quality
        };
        let ambient_color = if let Some(sky) = &env.sky {
            // A photographed environment already contains atmospheric
            // attenuation. Preserve the cooked SH and the original mip chain.
            state.reason = if self.ready { "panorama" } else { "constant" };
            let tint = art::linear(art::to_rgb(&sky.tint)) * sky.brightness * sky.ambient;
            if self.filtered {
                self.diffuse[0].truncate() * tint
            } else {
                tint
            }
        } else {
            let clear_ambient = state.update(queue, &self.texture, &optics, source, profile, |y| {
                Source::evaluate(&optics, w, y, seconds, env.day_cycle)
            });
            let resolved_clouds = ResolvedClouds::resolve(env, w);
            if resolved_clouds.sky_coupled {
                if env.atmosphere.as_ref().is_some_and(|a| a.drawn_light) {
                    let (sh, upper) = state.drawn_diffuse(&optics, source, &resolved_clouds);
                    self.diffuse = sh;
                    upper
                } else {
                    let sh = state.cloud_diffuse(&optics, source, &resolved_clouds);
                    self.diffuse = sh;
                    // Blend clear hemisphere mean toward cloud-coupled SH band 0
                    // so overcast skies darken/desaturate ambient bounce realistically.
                    let cloud_mean = sh[0].truncate().max(Vec3::ZERO);
                    clear_ambient.lerp(cloud_mean, 0.72)
                }
            } else {
                self.diffuse = [Vec4::ZERO; 9];
                clear_ambient
            }
        };
        let direct = light::direct(&source, w, sample.direct);
        let ambient_gain = light::ambient_gain(w, sample.ambient);
        // The receiver is in linear scene space. Applying a display curve
        // here would make moonlit scattering glow after dark adaptation.
        let unattenuated = (light::luma(ambient_color) * 4.).clamp(0., 1.25);
        let sky_power = unattenuated * ambient_gain;
        state.last_cost = crate::timestamp() - started;
        Illumination {
            sun: source.primary.extend(light::luma(direct)),
            solar: source.sun.extend(source.solar_visibility),
            lunar: source.moon.extend(source.phase),
            direct: direct.extend(sky_power),
            ambient_color,
            abrupt_weather,
            exposure_gain: if env.sky.is_none() {
                light::dark_exposure(&optics, &source)
            } else {
                1.
            },
            aerial: light::aerial(&optics, w, sample.extinction),
            ambient_gain,
        }
    }
    pub fn optics_report(&self, f: &Frame) -> Value {
        let s = &self.solution;
        let Some(src) = s.source else {
            return Value::Null;
        };
        let lookup=s.lookup.as_ref().map(|(_,cached,_,map)|{
            let toward=map.sample(Vec3::Y,cached.primary);
            let horizon=map.sample(cached.primary.with_y(0.).normalize_or(Vec3::X),cached.primary);
            json!({"size":map.size,"bytes":map.pixels.len()*8,"format":"rgba16float","orders":map.orders,
                "altitudeM":cached.altitude,"zenith":toward.to_array(),"horizon":horizon.to_array(),
                "hemisphere":map.ambient.to_array(),"multiple":map.indirect.to_array(),
                "opticalDepth":map.optical_depth.to_array(),"updates":s.updates,
                "lastUploadBytes":s.uploaded,"lastBuildMs":s.update_ms})
        });
        let authored = if self.ready {
            "panorama"
        } else if f.sky.x > 0.5 {
            "constant"
        } else {
            "integrated"
        };
        let tau = light::optical_depth(f.eye.truncate(), f.view.truncate(), f.aerial);
        json!({"source":authored,"wavelengthsNm":light::WAVELENGTHS_NM,"altitudeM":src.altitude,
            "primary":if src.is_moon{"moon"}else{"sun"},
            "solar":f.solar.to_array(),"lunar":f.lunar.to_array(),"moonVisibility":src.lunar_visibility,
            "direct":f.direct.to_array(),"solarDepth":src.solar_tau.to_array(),
            "solarTransmission":((-src.solar_tau).exp()*src.solar_visibility).to_array(),
            "aerial":f.aerial.to_array(),"focusOpticalDepth":tau,"focusTransmittance":(-tau).exp(),
            "provider":s.provider,"sample":s.supplied,"exposure":f.grade.y,
            "volumeDensities":f.air[..f.air_counts[0] as usize].iter().map(|a|a.radius.w).collect::<Vec<_>>(),"lookup":lookup,"cache":s.reason,
            "weatherAndSkyCpuMs":s.last_cost,"temporalReset":f.settings[1]!=0,"probeRefresh":f.trace[3]!=0,
            "shadowDirection":f.sun.truncate().to_array()})
    }
}
