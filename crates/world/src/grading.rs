//! Parameters and reference transform shared by project validation, agents,
//! native film output and the WebGPU presentation pass. Input is linear
//! sRGB, D65. No display curve is baked into radiance, GI, or EXR images.
use crate::Result;
use glam::{Vec3, Vec4, vec3, vec4};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Curve {
    /// The original engine display transform, including its split tone.
    #[default]
    Film,
    /// Preserve the RGB ratios below the shoulder and roll highlights to white.
    Neutral,
    /// Clamp scene values for reference and calibration.
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AutoExposure {
    /// Target middle-grey key luminance (default 0.18).
    pub key: f32,
    /// Minimum adaptive exposure multiplier (default 0.25).
    pub min_exposure: f32,
    /// Maximum adaptive exposure multiplier (default 4.0).
    pub max_exposure: f32,
    /// Temporal eye-adaptation speed in 1/seconds (default 2.2).
    pub speed: f32,
}
impl Default for AutoExposure {
    fn default() -> Self {
        Self {
            key: 0.18,
            min_exposure: 0.25,
            max_exposure: 4.0,
            speed: 2.2,
        }
    }
}
impl AutoExposure {
    pub fn validate(&self) -> Result<()> {
        range("autoExposure.key", self.key, 0.02, 1.0)?;
        range("autoExposure.minExposure", self.min_exposure, 0.01, 16.0)?;
        range("autoExposure.maxExposure", self.max_exposure, 0.01, 64.0)?;
        if self.min_exposure > self.max_exposure {
            return Err("autoExposure.minExposure must not exceed maxExposure".into());
        }
        range("autoExposure.speed", self.speed, 0.05, 30.0)?;
        Ok(())
    }
    pub fn blend(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a * (1. - t) + b * t;
        Self {
            key: mix(self.key, other.key),
            min_exposure: mix(self.min_exposure, other.min_exposure),
            max_exposure: mix(self.max_exposure, other.max_exposure),
            speed: mix(self.speed, other.speed),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MotionBlur {
    /// Cinema shutter angle in degrees (180 = half-frame exposure, 0..=360).
    pub shutter_angle: f32,
    /// Maximum screen-space gather radius in output pixels (0..=64).
    pub max_radius_px: f32,
}
impl Default for MotionBlur {
    fn default() -> Self {
        Self {
            shutter_angle: 180.0,
            max_radius_px: 24.0,
        }
    }
}
impl MotionBlur {
    pub fn validate(&self) -> Result<()> {
        range("motionBlur.shutterAngle", self.shutter_angle, 0.0, 360.0)?;
        range("motionBlur.maxRadiusPx", self.max_radius_px, 0.0, 64.0)?;
        Ok(())
    }
    pub fn blend(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a * (1. - t) + b * t;
        Self {
            shutter_angle: mix(self.shutter_angle, other.shutter_angle),
            max_radius_px: mix(self.max_radius_px, other.max_radius_px),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Grade {
    pub curve: Curve,
    /// EV compensation relative to the current lighting exposure.
    pub stops: f32,
    pub white_balance: [f32; 3],
    pub contrast: f32,
    pub saturation: f32,
    pub lift: [f32; 3],
    pub gain: [f32; 3],
    pub gamma: f32,
    pub vignette: f32,
    pub bloom: f32,
    pub bloom_threshold: f32,
    pub sharpen: f32,
    pub grain: f32,
    /// Opt-in GPU luminance-histogram eye adaptation. Disabled by default so
    /// locked-exposure scenes and calibration tests stay exact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_exposure: Option<AutoExposure>,
    /// Opt-in per-object and camera reconstruction motion blur for live cameras
    /// and real-time previews. Multi-sample offline film uses physical shutter samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_blur: Option<MotionBlur>,
}
impl Default for Grade {
    fn default() -> Self {
        Self {
            curve: Curve::Film,
            stops: 0.,
            white_balance: [1.; 3],
            contrast: 1.,
            saturation: 1.,
            lift: [0.; 3],
            gain: [1.; 3],
            gamma: 1.,
            vignette: 1.,
            bloom: 0.129,
            bloom_threshold: 0.884,
            sharpen: 0.234,
            grain: 1.,
            auto_exposure: None,
            motion_blur: None,
        }
    }
}
fn range(field: &str, v: f32, lo: f32, hi: f32) -> Result<()> {
    if !(lo..=hi).contains(&v) {
        return Err(format!("{field} must be finite in [{lo}, {hi}]"));
    }
    Ok(())
}
impl Grade {
    pub fn validate(&self) -> Result<()> {
        for (key, values, min, max) in [
            ("whiteBalance", self.white_balance, 0.05, 8.),
            ("gain", self.gain, 0., 8.),
            ("lift", self.lift, -1., 1.),
        ] {
            for v in values {
                range(key, v, min, max)?;
            }
        }
        for (name, v, lo, hi) in [
            ("stops", self.stops, -10., 10.),
            ("contrast", self.contrast, 0., 3.),
            ("saturation", self.saturation, 0., 3.),
            ("gamma", self.gamma, 0.2, 5.),
            ("vignette", self.vignette, 0., 4.),
            ("bloom", self.bloom, 0., 4.),
            ("bloomThreshold", self.bloom_threshold, 0., 256.),
            ("sharpen", self.sharpen, 0., 1.),
            ("grain", self.grain, 0., 16.),
        ] {
            range(name, v, lo, hi)?;
        }
        if let Some(ae) = &self.auto_exposure {
            ae.validate()?;
        }
        if let Some(mb) = &self.motion_blur {
            mb.validate()?;
        }
        Ok(())
    }
    /// Lerp continuous controls on the same curve. A curve change is a cut.
    pub fn blend(self, other: Self, t: f32) -> Self {
        if self == other || t <= 0. {
            return self;
        }
        if self.curve != other.curve || t >= 1. {
            return other;
        }
        let mix = |a: f32, b: f32| a * (1. - t) + b * t;
        let rgb = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| mix(a[i], b[i]));
        Self {
            curve: self.curve,
            stops: mix(self.stops, other.stops),
            white_balance: rgb(self.white_balance, other.white_balance),
            contrast: mix(self.contrast, other.contrast),
            saturation: mix(self.saturation, other.saturation),
            lift: rgb(self.lift, other.lift),
            gain: rgb(self.gain, other.gain),
            gamma: mix(self.gamma, other.gamma),
            vignette: mix(self.vignette, other.vignette),
            bloom: mix(self.bloom, other.bloom),
            bloom_threshold: mix(self.bloom_threshold, other.bloom_threshold),
            sharpen: mix(self.sharpen, other.sharpen),
            grain: mix(self.grain, other.grain),
            auto_exposure: match (self.auto_exposure, other.auto_exposure) {
                (Some(a), Some(b)) => Some(a.blend(b, t)),
                (a, b) => if t < 0.5 { a } else { b },
            },
            motion_blur: match (self.motion_blur, other.motion_blur) {
                (Some(a), Some(b)) => Some(a.blend(b, t)),
                (a, b) => if t < 0.5 { a } else { b },
            },
        }
    }
    pub fn auto_exposure_params(&self) -> Vec4 {
        match self.auto_exposure {
            Some(ae) => vec4(ae.key, ae.min_exposure, ae.max_exposure, ae.speed),
            None => vec4(0.18, 1.0, 1.0, 0.0),
        }
    }
    pub fn motion_blur_params(&self, optics: Option<Optics>) -> Vec4 {
        let (shutter_deg, max_r) = match self.motion_blur {
            Some(mb) => (mb.shutter_angle, mb.max_radius_px),
            None => match optics {
                Some(o) if o.shutter_angle > 0. => (o.shutter_angle, 24.0),
                _ => (0.0, 0.0),
            },
        };
        let blades = optics.map_or(0u32, |o| o.blades) as f32;
        vec4(shutter_deg / 360.0, max_r, blades, 0.0)
    }

    /// Compile once per frame, including exposure-independent constants.
    /// Packing also defines the WGSL contract in the presentation pass.
    pub fn compile(&self) -> Transform {
        let film = self.curve == Curve::Film;
        let code = match self.curve {
            Curve::Film => 0.,
            Curve::Neutral => 1.,
            Curve::Linear => 2.,
        };
        let gain = Vec3::from_array(self.gain)
            * if film {
                vec3(1.014, 1.006, 0.987)
            } else {
                Vec3::ONE
            };
        let lift = Vec3::from_array(self.lift)
            + if film {
                vec3(0.002, 0.004, 0.009)
            } else {
                Vec3::ZERO
            };
        let balance = Vec3::from_array(self.white_balance)
            * (self.stops.exp2() * if film { 0.87 } else { 1. });
        let saturation = self.saturation * if film { 1.018 } else { 1. };
        Transform {
            params: [
                balance.extend(code),
                gain.extend(saturation),
                lift.extend(self.gamma.recip()),
                vec4(
                    self.vignette,
                    self.sharpen,
                    self.bloom,
                    self.bloom_threshold,
                ),
                vec4(
                    self.grain,
                    self.contrast,
                    self.auto_exposure.is_some() as u32 as f32,
                    0.,
                ),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Transform {
    pub params: [Vec4; 5],
}

/// Film output this bright and below is the same in both modes: scene
/// values up to 0.48 after exposure, two and a half stops above middle gray.
pub const FILM_KNEE: f32 = 0.48;
/// The neutral curve keeps unit slope up to here in both modes.
pub const NEUTRAL_KNEE: f32 = 0.72;
/// Brightest highlight an HDR output may ask for, as a multiple of SDR white.
pub const MAX_HEADROOM: f32 = 64.;

#[inline]
pub fn luma(rgb: Vec3) -> f32 {
    rgb.dot(vec3(0.2126, 0.7152, 0.0722))
}

#[inline]
pub fn srgb(v: f32) -> f32 {
    srgb_extended(v.clamp(0., 1.))
}
/// The sRGB encoding continued above white, as an extended-range surface
/// reads it: 1 is SDR white and the headroom's code value is its peak.
#[inline]
pub fn srgb_extended(v: f32) -> f32 {
    let v = v.max(0.);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}
/// Film's added highlight share: zero with zero slope up to the knee, then
/// rising toward one. Its scale grows with the headroom, so a brighter
/// display spends its range on brighter sources rather than lifting walls.
#[inline]
pub fn film_highlight(raw: f32, headroom: f32) -> f32 {
    let e = (raw - FILM_KNEE).max(0.);
    let t = e / (e + 0.5 * headroom);
    t * t
}
impl Transform {
    /// Present to an extended-range surface whose highlights may reach
    /// `headroom` times SDR white. One or less keeps the SDR transform.
    pub fn with_headroom(mut self, headroom: f32) -> Self {
        self.params[4].w = if headroom > 1. { headroom.min(MAX_HEADROOM) } else { 0. };
        self
    }
    /// Zero for SDR output.
    pub fn headroom(&self) -> f32 {
        self.params[4].w
    }
    /// A radius of 0 samples the center. The squared radius to the corner
    /// of the normalized image is 0.5, regardless of aspect ratio.
    pub fn apply(&self, hdr: Vec3, exposure: f32, r2: f32) -> Vec3 {
        let [balance, gain, lift, opt, fin] = self.params;
        let vignette = 1. - opt.x * (0.654 * r2 * r2 + 0.11 * r2);
        let raw = (hdr * (exposure * vignette) * balance.truncate()).max(Vec3::ZERO);
        // SDR white is 1. An HDR surface reaches `peak` instead.
        let hdr_out = fin.w > 1.;
        let peak_out = if hdr_out { fin.w } else { 1. };
        let mut mapped = if balance.w == 0. {
            let film = (raw * (2.51 * raw + 0.03)) / (raw * (2.43 * raw + 0.59) + 0.14);
            if hdr_out {
                film.min(Vec3::ONE) + (fin.w - 1.) * raw.map(|v| film_highlight(v, fin.w))
            } else {
                film.clamp(Vec3::ZERO, Vec3::ONE)
            }
        } else if balance.w == 1. {
            let peak = raw.max_element();
            if peak > NEUTRAL_KNEE {
                // Continuous unit slope at the knee and an asymptote at the
                // output's white: 1 for SDR, the headroom for HDR.
                let room = peak_out - NEUTRAL_KNEE;
                let cap = peak_out - room * room / (peak - (2. * NEUTRAL_KNEE - peak_out));
                let over = peak - cap;
                let fade = over / (over + 3.);
                (raw * (cap / peak)).lerp(Vec3::splat(cap), fade)
            } else {
                raw
            }
        } else {
            raw
        };
        if fin.y != 1. {
            mapped = (mapped - 0.18) * fin.y + 0.18;
        }
        let mut display = Vec3::splat(luma(mapped)).lerp(mapped, gain.w);
        display = (display * gain.truncate() + lift.truncate()).max(Vec3::ZERO);
        if hdr_out {
            // Gamma shapes the SDR range and leaves highlights linear.
            display = display.min(Vec3::splat(peak_out));
            if lift.w != 1. {
                display = display.map(|v| if v > 1. { v } else { v.powf(lift.w) });
            }
        } else if lift.w != 1. {
            display = display.powf(lift.w);
        }
        display
    }
}
/// Real-time thin-lens settings. Offline mode samples the physical aperture
/// across the shutter directly and does not use this screen-space estimate.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Optics {
    pub focus_meters: f32,
    pub aperture: f32,
    #[serde(default = "sensor")]
    pub sensor_height_mm: f32,
    #[serde(default = "max_radius")]
    pub max_radius_px: f32,
    /// Optional polygonal aperture diaphragm blades (0 = circular, 3..=16 = polygon).
    #[serde(default)]
    pub blades: u32,
    /// Optional real-time cinema shutter angle in degrees (0 = off, 0..=360).
    #[serde(default)]
    pub shutter_angle: f32,
}
fn sensor() -> f32 {
    24.
}
fn max_radius() -> f32 {
    10.
}
impl Optics {
    pub fn compile(&self, vertical_degrees: f32, height: f32) -> Result<Vec4> {
        range("focusMeters", self.focus_meters, 0.05, 10_000.)?;
        range("aperture", self.aperture, 0.5, 128.)?;
        range("sensorHeightMm", self.sensor_height_mm, 1., 100.)?;
        range("maxRadiusPx", self.max_radius_px, 0., 24.)?;
        range("fov", vertical_degrees, 5., 155.)?;
        range("shutterAngle", self.shutter_angle, 0., 360.)?;
        if self.blades != 0 && !(3..=16).contains(&self.blades) {
            return Err("blades must be 0 (circular) or 3..=16".into());
        }
        let tan = (vertical_degrees.to_radians() * 0.5).tan();
        let sensor = self.sensor_height_mm * 0.001;
        let f = sensor / (2. * tan);
        if self.focus_meters <= f + 0.001 {
            return Err("focusMeters must exceed focal length by at least one millimetre".into());
        }
        let coeff = height * 0.5 * f * f / (self.aperture * (self.focus_meters - f) * sensor);
        Ok(vec4(self.focus_meters, coeff, self.max_radius_px, tan))
    }
    pub fn blend(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            focus_meters: mix(self.focus_meters, other.focus_meters),
            aperture: mix(self.aperture, other.aperture),
            sensor_height_mm: mix(self.sensor_height_mm, other.sensor_height_mm),
            max_radius_px: mix(self.max_radius_px, other.max_radius_px),
            blades: if t < 0.5 { self.blades } else { other.blades },
            shutter_angle: mix(self.shutter_angle, other.shutter_angle),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_curve_and_defaults_survive_the_new_controls() {
        let settings: Grade = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, Grade::default());
        for x in [0., 0.01, 0.18, 0.72, 1., 4., 6., 300., 65504.] {
            for radius in [0., 0.03125, 0.25, 0.5] {
                let input = vec3(x, x * 0.7, x * 0.048);
                let raw = input * (1.05 * (1. - 0.654 * radius * radius - 0.11 * radius) * 0.87);
                let mapped = ((raw * (2.51 * raw + 0.03)) / (raw * (2.43 * raw + 0.59) + 0.14))
                    .clamp(Vec3::ZERO, Vec3::ONE);
                let old = Vec3::splat(luma(mapped)).lerp(mapped, 1.018) * vec3(1.014, 1.006, 0.987)
                    + vec3(0.002, 0.004, 0.009);
                let actual = settings.compile().apply(input, 1.05, radius);
                for (a, b) in actual.to_array().into_iter().zip(old.to_array()) {
                    assert!((srgb(a) - srgb(b)).abs() < 0.00001);
                }
            }
        }
    }
    #[test]
    fn neutral_rolloff_is_monotone_at_the_knee_and_hdr_white() {
        let look = Grade {
            curve: Curve::Neutral,
            ..Default::default()
        }
        .compile();
        let map = |v| look.apply(Vec3::splat(v), 1., 0.).x;
        let mut prior = 0.;
        for i in 0..8192 {
            let x = i as f32 * 0.001;
            let v = map(x);
            assert!(v >= prior && v <= 1.);
            if x <= 0.72 {
                assert!((v - x).abs() < 1e-6)
            }
            prior = v;
        }
        let v = look.apply(vec3(65504., 1., 1.), 1., 0.);
        assert!(v.is_finite() && v.min_element() > 0.999);
    }
    #[test]
    fn hdr_output_keeps_the_sdr_picture_below_each_knee_and_rolls_highlights_to_the_headroom() {
        for curve in [Curve::Film, Curve::Neutral, Curve::Linear] {
            let grade = Grade { curve, ..Default::default() };
            let sdr = grade.compile();
            assert_eq!(sdr.headroom(), 0.);
            // One or less is SDR, bit for bit.
            assert_eq!(sdr.with_headroom(1.).params[4], sdr.params[4]);
            for headroom in [1.5, 2., 4., 16.] {
                let hdr = sdr.with_headroom(headroom);
                assert_eq!(hdr.headroom(), headroom);
                let mut prior = Vec3::ZERO;
                for i in 0..20000 {
                    let x = (i as f32 * 0.0012).exp2() - 1.;
                    let input = vec3(x, x * 0.7, x * 0.05);
                    let a = sdr.apply(input, 1., 0.);
                    let b = hdr.apply(input, 1., 0.);
                    assert!(b.cmpge(prior - 1e-5).all(), "{curve:?} {headroom} falls at {x}");
                    assert!(b.max_element() <= headroom + 1e-4, "{curve:?} {headroom} passes its peak at {x}");
                    // Below the knee both modes display the same value.
                    let knee = match curve {
                        Curve::Film => FILM_KNEE / 0.87,
                        Curve::Neutral => NEUTRAL_KNEE,
                        Curve::Linear => 1. / 1.014,
                    };
                    if x <= knee {
                        for (p, q) in a.to_array().into_iter().zip(b.to_array()) {
                            assert!((srgb(p) - srgb_extended(q)).abs() < 1e-6, "{curve:?} {headroom} differs at {x}");
                        }
                    }
                    // Above it HDR is never dimmer than SDR. It may keep more
                    // colour: the neutral curve fades less toward white.
                    assert!(b.max_element() >= a.max_element().min(1.) - 1e-5, "{curve:?} {headroom} dims at {x}");
                    assert!(luma(b) >= luma(a.min(Vec3::ONE)) - 1e-5, "{curve:?} {headroom} darkens at {x}");
                    prior = b;
                }
                // A bright source uses most of the headroom, a white wall little of it.
                let source = hdr.apply(Vec3::splat(200.), 1., 0.).x;
                assert!(source > 0.85 * headroom && source <= headroom);
                if curve == Curve::Film {
                    let wall = hdr.apply(Vec3::splat(0.9), 1., 0.).x;
                    assert!(wall < 1.1, "{headroom}: a lit wall reaches {wall}");
                }
            }
        }
        // The encoding continues the sRGB curve above white.
        assert_eq!(srgb_extended(1.), srgb(1.));
        assert!((srgb_extended(4.) - 1.825).abs() < 1e-3);
        assert_eq!(Grade::default().compile().with_headroom(1000.).headroom(), MAX_HEADROOM);
    }
    #[test]
    fn hdr_gamma_and_contrast_keep_their_sdr_meaning_and_highlights_stay_linear() {
        let grade = Grade { curve: Curve::Linear, gamma: 1.6, contrast: 1.2, gain: [0.9, 1., 1.1], ..Default::default() };
        let sdr = grade.compile();
        let hdr = sdr.with_headroom(4.);
        for x in [0.02, 0.1, 0.18, 0.4, 0.6] {
            let (a, b) = (sdr.apply(Vec3::splat(x), 1., 0.), hdr.apply(Vec3::splat(x), 1., 0.));
            assert!((a - b).abs().max_element() < 1e-6);
        }
        // Above white the gamma no longer bends the value: contrast and gain still apply.
        let v = hdr.apply(Vec3::splat(2.), 1., 0.);
        let expected = ((2. - 0.18) * 1.2 + 0.18) * vec3(0.9, 1., 1.1);
        assert!((v - expected).abs().max_element() < 1e-5, "{v}");
        assert_eq!(hdr.apply(Vec3::splat(100.), 1., 0.), Vec3::splat(4.));
    }
    #[test]
    fn lens_coc_and_view_interpolation_are_bounded() {
        let q = Optics {
            focus_meters: 1.,
            sensor_height_mm: 24.,
            max_radius_px: 12.,
            aperture: 2.,
            blades: 0,
            shutter_angle: 0.,
        };
        let a = q.compile(40., 1080.).unwrap();
        let b = Optics { aperture: 4., ..q }.compile(40., 1080.).unwrap();
        assert_eq!(a.y, 2. * b.y);
        assert!(
            Optics {
                focus_meters: 0.05,
                ..q
            }
            .compile(5., 1080.)
            .is_err()
        );
        let parse = |s| {
            serde_json::from_value::<crate::Lens>(serde_json::json!({
            "eye":[0,0,1],"target":[0,0,0],"fov":40,
            "grade":{"stops":s},"optics":q}))
            .unwrap()
        };
        let mut f = parse(2.);
        let g = parse(0.);
        f.validate().unwrap();
        assert_eq!(f.interpolated(&g, 0.25).grade.unwrap().stops, 0.5);
        f.cut = true;
        assert_eq!(f.interpolated(&g, 0.25), f);
        assert!(parse(10.1).validate().is_err());
    }
    #[test]
    fn invalid_project_controls_never_reach_rendering() {
        for value in [
            serde_json::json!({"gamma":0}),
            serde_json::json!({"bloomThreshold":-0.001}),
            serde_json::json!({"gain":[1.0,1.0,99.0]}),
        ] {
            assert!(
                serde_json::from_value::<Grade>(value)
                    .unwrap()
                    .validate()
                    .is_err()
            )
        }
        assert!(serde_json::from_str::<Grade>(r#"{"luma":0.3}"#).is_err());
    }
    #[test]
    fn opt_in_auto_exposure_defaults_off_and_validates_bounds() {
        let def = Grade::default();
        assert!(def.auto_exposure.is_none());
        assert_eq!(def.compile().params[4].z, 0.);
        let on: Grade = serde_json::from_str(r#"{"autoExposure":{}}"#).unwrap();
        on.validate().unwrap();
        assert_eq!(on.auto_exposure, Some(AutoExposure::default()));
        assert_eq!(on.compile().params[4].z, 1.);
        let bad: Grade =
            serde_json::from_str(r#"{"autoExposure":{"minExposure":3.0,"maxExposure":1.0}}"#)
                .unwrap();
        assert!(bad.validate().is_err());
    }
    #[test]
    fn opt_in_motion_blur_and_bokeh_blades_validate_bounds() {
        let def = Grade::default();
        assert!(def.motion_blur.is_none());
        assert_eq!(def.motion_blur_params(None), Vec4::ZERO);
        let on: Grade = serde_json::from_str(r#"{"motionBlur":{"shutterAngle":180,"maxRadiusPx":24}}"#).unwrap();
        on.validate().unwrap();
        assert_eq!(on.motion_blur_params(None), vec4(0.5, 24.0, 0.0, 0.0));
        let bad_mb: Grade = serde_json::from_str(r#"{"motionBlur":{"shutterAngle":420}}"#).unwrap();
        assert!(bad_mb.validate().is_err());
        for ok in [3, 6, 16] {
            let poly: Optics = serde_json::from_str(&format!(r#"{{"focusMeters":4,"aperture":2,"blades":{ok},"shutterAngle":90}}"#)).unwrap();
            poly.compile(40., 1080.).unwrap();
        }
        let hex: Optics = serde_json::from_str(r#"{"focusMeters":4,"aperture":2,"blades":6,"shutterAngle":90}"#).unwrap();
        assert_eq!(def.motion_blur_params(Some(hex)), vec4(0.25, 24.0, 6.0, 0.0));
        for bad in [2, 17] {
            let bad_blades: Optics = serde_json::from_str(&format!(r#"{{"focusMeters":4,"aperture":2,"blades":{bad}}}"#)).unwrap();
            assert!(bad_blades.compile(40., 1080.).is_err());
        }
    }
}
