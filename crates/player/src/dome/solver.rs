//! One sky solution shared by the camera, shadow atlas, GI updates, reflections,
//! particles, local scattering, water and GPU extensions.
use super::{Dome, Quality, w};
use crate::lighting::Frame;
use glam::{Vec3, Vec4};
use serde_json::{Value, json};
use world::climate::{
    Weather, field,
    light::{self, Lookup, Optics, Source},
};

#[derive(Clone, Copy)]
pub struct Illumination {
    pub sun: Vec4,
    pub direct: Vec4,
    pub incident: Vec4,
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
        self.update_ms = crate::timestamp() - start;
        average
    }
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
            state.update(queue, &self.texture, &optics, source, profile, |y| {
                Source::evaluate(&optics, w, y, seconds, env.day_cycle)
            })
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
            incident: source.direct.extend(unattenuated),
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
