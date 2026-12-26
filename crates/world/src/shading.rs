//! Bounded surface lobes. Only the fields explicitly set on an instance
//! override the imported choice for its pieces (a missing layer inherits).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Family {
    #[default]
    Standard = 0,
    Clearcoat = 1,
    Glass = 2,
    Skin = 3,
    Hair = 4,
    Fabric = 5,
    Foliage = 6,
    /// A cornea over a recessed iris, centred on the material's texture.
    Eye = 7,
}

pub const FAMILIES: [&str; 8] = [
    "standard",
    "clearcoat",
    "glass",
    "skin",
    "hair",
    "fabric",
    "foliage",
    "eye",
];
/// Radius of the iris in texture space, from the centre of the map.
pub const IRIS: f32 = 0.16;
/// Depth of the iris below the cornea's apex, as a share of the iris radius.
pub const IRIS_DEPTH: f32 = 0.45;

/// Optional top dielectric clearcoat slab that composes vertically over any
/// base family (`Standard`, `Fabric`, `Skin`, `Foliage`, `Hair`, etc.) with
/// energy-conserving Fresnel transmittance `(1 - weight * F_coat)` attenuating
/// all underlying slabs.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CoatSlab {
    #[serde(default = "full")]
    pub weight: f32,
    #[serde(default = "coat_roughness")]
    pub roughness: f32,
    #[serde(default = "dielectric")]
    pub ior: f32,
    /// Optional linear RGB transmittance tint in `[0, 1]` for coloured lacquer
    /// or candy coats. Omitting leaves transmitted light untinted (`[1, 1, 1]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f32; 3]>,
    /// How strongly the coat follows the base normal map: `0` uses the smooth
    /// geometric normal (e.g. resin/lacquer over rough texture), `1` uses the
    /// full base normal map (default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normal_scale: Option<f32>,
}

const fn coat_roughness() -> f32 {
    0.12
}

impl Default for CoatSlab {
    fn default() -> Self {
        Self {
            weight: full(),
            roughness: coat_roughness(),
            ior: dielectric(),
            tint: None,
            normal_scale: None,
        }
    }
}

impl CoatSlab {
    pub fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.weight)
            && (0.0..=1.0).contains(&self.roughness)
            && (1.0..=2.5).contains(&self.ior)
            && self
                .tint
                .is_none_or(|c| c.iter().all(|v| (0.0..=1.0).contains(v)))
            && self
                .normal_scale
                .is_none_or(|v| (0.0..=1.0).contains(&v))
    }

    /// Normal-incidence dielectric reflectance `F0 = ((ior - 1) / (ior + 1))^2`.
    pub fn f0(self) -> f32 {
        let k = (self.ior - 1.0) / (self.ior + 1.0);
        k * k
    }

    /// Schlick Fresnel reflectance at cosine `nov` in `[0, 1]`.
    pub fn fresnel(self, nov: f32) -> f32 {
        let f0 = self.f0();
        f0 + (1.0 - f0) * (1.0 - nov.clamp(0.0, 1.0)).powi(5)
    }

    /// Energy-conserving RGB transmittance attenuating the underlying base +
    /// sheen slabs: `(1 - weight * F_coat(nov)) * mix(1, tint, weight)`.
    pub fn transmittance(self, nov: f32) -> [f32; 3] {
        let w = self.weight.clamp(0.0, 1.0);
        let t = (1.0 - w * self.fresnel(nov)).clamp(0.0, 1.0);
        let tint = self.tint.unwrap_or([1.0; 3]);
        [
            t * (1.0 - w + w * tint[0].clamp(0.0, 1.0)),
            t * (1.0 - w + w * tint[1].clamp(0.0, 1.0)),
            t * (1.0 - w + w * tint[2].clamp(0.0, 1.0)),
        ]
    }
}

/// Optional micro-fibre fuzz / sheen slab (velvet, dust, moss, peach fuzz)
/// composing energy-conservingly over the base slab and beneath any top coat.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SheenSlab {
    #[serde(default = "full")]
    pub weight: f32,
    #[serde(default = "half")]
    pub roughness: f32,
    /// Linear RGB sheen colour in `[0, 1]`.
    #[serde(default = "white_rgb")]
    pub color: [f32; 3],
}

const fn half() -> f32 {
    0.5
}

const fn white_rgb() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

impl Default for SheenSlab {
    fn default() -> Self {
        Self {
            weight: full(),
            roughness: half(),
            color: white_rgb(),
        }
    }
}

impl SheenSlab {
    pub fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.weight)
            && (0.0..=1.0).contains(&self.roughness)
            && self.color.iter().all(|v| (0.0..=1.0).contains(v))
    }

    /// Analytic directional albedo `E_sheen(nv, r)` of the Charlie micro-fibre
    /// lobe, matching `sheen_albedo` in `main.wgsl`. Strictly bounded in `[0, 1)`.
    pub fn directional_albedo(nv: f32, roughness: f32) -> f32 {
        let x = 1.0 - nv.clamp(0.0, 1.0);
        let r = roughness.clamp(0.0, 1.0);
        let p = 1.5 + 3.5 * (1.0 - r);
        let base = 0.02 + 0.18 * r * r;
        let edge = 0.35 + 0.38 * r;
        (base + (edge - base) * x.powf(p)).clamp(0.0, 0.95)
    }

    /// Estevez & Kulla Charlie normal distribution term, matching `main.wgsl`.
    pub fn charlie_ndf(nh: f32, roughness: f32) -> f32 {
        let r = roughness.clamp(0.0, 1.0);
        let alpha = (r * r).max(0.02);
        let inv_r = 1.0 / alpha;
        let sin2_h = (1.0 - nh.clamp(0.0, 1.0).powi(2)).max(0.0078125);
        (2.0 + inv_r) * sin2_h.powf(0.5 * inv_r) / (2.0 * std::f32::consts::PI)
    }

    /// Energy-conserving transmittance attenuating the underlying base slab:
    /// `1 - weight * max(color) * E_sheen(nv, roughness)`.
    pub fn base_transmittance(self, nov: f32) -> f32 {
        let w = self.weight.clamp(0.0, 1.0);
        let max_c = self.color[0]
            .max(self.color[1])
            .max(self.color[2])
            .clamp(0.0, 1.0);
        (1.0 - w * max_c * Self::directional_albedo(nov, self.roughness)).clamp(0.0, 1.0)
    }
}

/// Procedural or height-aware blend mask mode controlling secondary material
/// slab coverage over the primary slab.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum BlendMaskMode {
    /// Classic relief-map mask channel blend.
    #[default]
    Scalar = 0,
    /// Height-contrast blend using the relief map height channel (hollows fill first).
    Height = 1,
    /// World-up normal slope mask (`n.y`) for snow, moss, or dust accumulation.
    Slope = 2,
    /// Combined height-contrast and world-up normal slope accumulation.
    HeightSlope = 3,
    /// Vertex colour red channel (`v.color.r`) driven blend mask.
    VertexR = 4,
    /// Procedural world-space macro hash/noise variation mask.
    Noise = 5,
}

/// Procedural / height-aware blend mask for secondary material layer blending.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BlendMask {
    #[serde(default)]
    pub mode: BlendMaskMode,
    /// Edge contrast / sharpness in `[0, 1]` (default `0.5`).
    #[serde(default = "half")]
    pub contrast: f32,
    /// World-up normal `n.y` threshold in `[-1, 1]` for slope modes (default `0.5`).
    #[serde(default = "half")]
    pub slope_bias: f32,
    /// Slope edge sharpness in `[0, 1]` (default `0.5`).
    #[serde(default = "half")]
    pub slope_sharpness: f32,
    /// Height bias in `[-1, 1]` shifting coverage into hollows (< 0) or ridges (> 0).
    #[serde(default)]
    pub height_bias: f32,
}

impl Default for BlendMask {
    fn default() -> Self {
        Self {
            mode: BlendMaskMode::Scalar,
            contrast: half(),
            slope_bias: half(),
            slope_sharpness: half(),
            height_bias: 0.0,
        }
    }
}

impl BlendMask {
    pub fn valid(self) -> bool {
        (0.0..=1.0).contains(&self.contrast)
            && (-1.0..=1.0).contains(&self.slope_bias)
            && (0.0..=1.0).contains(&self.slope_sharpness)
            && (-1.0..=1.0).contains(&self.height_bias)
    }

    /// Reference CPU evaluator matching `eval_blend_mask` in `main.wgsl`.
    /// `override_blend` is `Some((value, is_weight))` where `is_weight == true`
    /// corresponds to runtime `layerBlend` and `false` to `layerBlendOffset`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        self,
        mask_map: f32,
        height: f32,
        normal_y: f32,
        vertex_r: f32,
        macro_noise: f32,
        override_blend: Option<(f32, bool)>,
    ) -> f32 {
        let c = self.contrast.clamp(0.0, 1.0);
        let edge = (1.0 - 0.96 * c).max(0.04);
        let slope_edge = (1.0 - 0.96 * self.slope_sharpness.clamp(0.0, 1.0)).max(0.02);
        let hb = self.height_bias.clamp(-1.0, 1.0);
        let (has_ov, ov_weight, ov_offset, weight_mode) = match override_blend {
            Some((v, true)) => (true, v.clamp(0.0, 1.0), 0.0, true),
            Some((v, false)) => (true, 1.0, v.clamp(-1.0, 1.0), false),
            None => (false, 1.0, 0.0, false),
        };
        let sat = |v: f32| v.clamp(0.0, 1.0);
        match self.mode {
            BlendMaskMode::Scalar => {
                if has_ov && weight_mode {
                    ov_weight
                } else {
                    let m = sat(mask_map + ov_offset);
                    sat((m + hb * 0.5 - 0.5) / edge + 0.5)
                }
            }
            BlendMaskMode::Height => {
                let drive = if has_ov && weight_mode {
                    ov_weight
                } else {
                    sat(mask_map + ov_offset)
                };
                let raw = drive + hb * 0.5 + (drive - height) * (0.5 + 0.5 * c);
                sat((raw - 0.5) / edge + 0.5)
            }
            BlendMaskMode::Slope => {
                let sf = sat((normal_y - self.slope_bias) / slope_edge + 0.5);
                let raw = if has_ov && weight_mode {
                    sf * ov_weight
                } else {
                    sat(sf + ov_offset)
                };
                sat((raw - 0.5) / edge + 0.5)
            }
            BlendMaskMode::HeightSlope => {
                let sf = sat((normal_y - self.slope_bias) / slope_edge + 0.5);
                let cov = if has_ov && weight_mode {
                    ov_weight
                } else {
                    sat(0.5 + hb * 0.5 + ov_offset)
                };
                let raw = cov + (cov - height) * (0.5 + 0.5 * c);
                sat((raw - 0.5) / edge + 0.5) * sf
            }
            BlendMaskMode::VertexR => {
                let drive = if has_ov && weight_mode {
                    vertex_r.clamp(0.0, 1.0) * ov_weight
                } else {
                    sat(vertex_r + ov_offset)
                };
                let raw = drive + hb * 0.5 + (drive - height) * (0.5 * c);
                sat((raw - 0.5) / edge + 0.5)
            }
            BlendMaskMode::Noise => {
                let mn = macro_noise.clamp(0.0, 1.0);
                let drive = if has_ov && weight_mode {
                    sat(mn + (ov_weight - 0.5) * 2.0)
                } else {
                    sat(mn + ov_offset)
                };
                let raw = drive + hb * 0.5 + (drive - height) * (0.35 * c);
                sat((raw - 0.5) / edge + 0.5)
            }
        }
    }
}

/// Maximum opt-in normal-aligned vertex micro-displacement in metres.
pub const MAX_DISPLACEMENT_M: f32 = 0.25;
/// Default procedural micro-displacement spatial frequency (cycles per metre).
pub const DEFAULT_DISPLACEMENT_FREQUENCY: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Shading {
    pub family: Family,
    #[serde(default = "full")]
    pub weight: f32,
    #[serde(default = "width")]
    pub roughness: f32,
    #[serde(default = "dielectric")]
    pub ior: f32,
    /// Eye only: radius of the iris in texture space, 0.05 to 0.5 of the
    /// map from its centre. The eye family stores it in place of `weight`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iris: Option<f32>,
    /// Eye only: depth of the iris under the cornea's apex as a share of
    /// the iris radius, 0 to 1. The eye family stores it in place of `roughness`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f32>,
    /// Strength of skin reflections, independent of the diffusion distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_specular: Option<f32>,
    /// Optional composable top clearcoat slab over any base family.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coat: Option<CoatSlab>,
    /// Optional composable fuzz / sheen slab over the base slab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen: Option<SheenSlab>,
    /// Optional procedural / height-aware blend mask for secondary layer blending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_mask: Option<BlendMask>,
    /// Opt-in normal-aligned micro-displacement amplitude in metres `[0, 0.25]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displacement_scale: Option<f32>,
    /// Spatial frequency (cycles per metre) for procedural micro-displacement `[0.5, 32]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displacement_frequency: Option<f32>,
    /// Standard only: metal reflects and scatters nothing, as real metal
    /// does. Unset, a full metal keeps 30 percent of a matte surface's light.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conductor: Option<bool>,
    /// False keeps the pieces of this material out of every shadow map, for
    /// clear glass and the like. A piece of an object that casts none stays so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub casts_shadow: Option<bool>,
}
const fn full() -> f32 {
    1.
}
const fn width() -> f32 {
    0.18
}
const fn dielectric() -> f32 {
    1.5
}
impl Default for Shading {
    fn default() -> Self {
        Self {
            family: Family::Standard,
            weight: full(),
            roughness: width(),
            ior: dielectric(),
            iris: None,
            depth: None,
            skin_specular: None,
            coat: None,
            sheen: None,
            blend_mask: None,
            displacement_scale: None,
            displacement_frequency: None,
            conductor: None,
            casts_shadow: None,
        }
    }
}
impl Shading {
    pub fn valid(self) -> bool {
        let eye = self.family == Family::Eye;
        (0.0..=1.).contains(&self.weight)
            && (0.0..=1.).contains(&self.roughness)
            && (1.0..=2.5).contains(&self.ior)
            && self.iris.is_none_or(|v| eye && (0.05..=0.5).contains(&v))
            && self.depth.is_none_or(|v| eye && (0.0..=1.).contains(&v))
            && self
                .skin_specular
                .is_none_or(|v| self.family == Family::Skin && (0.0..=1.).contains(&v))
            && self.conductor.is_none_or(|v| !v || self.family == Family::Standard)
            && self.coat.is_none_or(CoatSlab::valid)
            && self.sheen.is_none_or(SheenSlab::valid)
            && self.blend_mask.is_none_or(BlendMask::valid)
            && self
                .displacement_scale
                .is_none_or(|v| (0.0..=MAX_DISPLACEMENT_M).contains(&v))
            && self
                .displacement_frequency
                .is_none_or(|v| (0.5..=32.0).contains(&v))
    }

    /// Whether a clear layer lies over the surface, as on car paint and lacquer.
    pub fn coated(self) -> bool {
        self.family == Family::Clearcoat && self.weight > 0. || self.coat.is_some_and(|c| c.weight > 0.)
    }

    /// Returns `true` when any composable Substrate slab (`coat`, `sheen`,
    /// `blend_mask`, or `displacement_scale > 0`) is active on this surface.
    pub fn has_slab(self) -> bool {
        self.coat.is_some_and(|c| c.weight > 0.0)
            || self.sheen.is_some_and(|s| s.weight > 0.0)
            || self.blend_mask.is_some()
            || self.displacement_scale.is_some_and(|d| d > 0.0)
    }

    /// Packs the composable Substrate slabs into 4 `u32` words (`vec4u`)
    /// matching `main.wgsl` (`slab_for` / `eval_blend_mask` / `slab_displacement`).
    /// Returns `[0; 4]` when `has_slab()` is false.
    pub fn pack_slab(self) -> [u32; 4] {
        if !self.has_slab() {
            return [0; 4];
        }
        let q8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        let q7 = |v: f32| (v.clamp(0.0, 1.0) * 127.0).round() as u32;
        let q5_sqrt = |v: f32| (v.clamp(0.0, 1.0).sqrt() * 31.0).round() as u32;
        let pack_rgb5 = |c: [f32; 3]| q5_sqrt(c[0]) | (q5_sqrt(c[1]) << 5) | (q5_sqrt(c[2]) << 10);

        // Word 0: CoatSlab (weight, roughness, ior, normal_scale).
        let (w0, coat_tint_bits) = match self.coat.filter(|c| c.weight > 0.0) {
            Some(c) => {
                let w = q8(c.weight).max(1);
                let r = q8(c.roughness);
                let ior = q8((c.ior - 1.0) / 1.5);
                let nscale = q8(c.normal_scale.unwrap_or(1.0));
                let tint = pack_rgb5(c.tint.unwrap_or([1.0; 3]));
                (w | (r << 8) | (ior << 16) | (nscale << 24), tint)
            }
            None => (0u32, pack_rgb5([1.0; 3])),
        };

        // Word 1: SheenSlab weight/roughness + CoatSlab RGB5 tint.
        let (sheen_lo, sheen_col_bits) = match self.sheen.filter(|s| s.weight > 0.0) {
            Some(s) => {
                let w = q8(s.weight).max(1);
                let r = q8(s.roughness);
                (w | (r << 8), pack_rgb5(s.color))
            }
            None => (0u32, 0u32),
        };
        let w1 = sheen_lo | (coat_tint_bits << 16);

        // Word 2: BlendMask (mode, contrast, slope_bias, slope_sharpness, height_bias, active bit 31).
        let w2 = match self.blend_mask {
            Some(m) => {
                let mode = (m.mode as u32) & 7;
                let contrast = q7(m.contrast);
                let slope_bias = q7((m.slope_bias + 1.0) * 0.5);
                let slope_sharp = q7(m.slope_sharpness);
                let height_bias = q7((m.height_bias + 1.0) * 0.5);
                mode
                    | (contrast << 3)
                    | (slope_bias << 10)
                    | (slope_sharp << 17)
                    | (height_bias << 24)
                    | 0x8000_0000
            }
            None => 0u32,
        };

        // Word 3: Displacement scale (11 bits) + frequency (6 bits) + Sheen RGB5 color (15 bits).
        let disp_scale = self
            .displacement_scale
            .filter(|&d| d > 0.0)
            .map_or(0u32, |d| {
                ((d.clamp(0.0, MAX_DISPLACEMENT_M) / MAX_DISPLACEMENT_M) * 2047.0)
                    .round()
                    .max(1.0) as u32
            });
        let disp_freq = ((self
            .displacement_frequency
            .unwrap_or(DEFAULT_DISPLACEMENT_FREQUENCY)
            .clamp(0.5, 32.0)
            * 2.0)
            .round() as u32)
            .saturating_sub(1)
            .min(63);
        let w3 = (disp_scale & 2047) | ((disp_freq & 63) << 11) | (sheen_col_bits << 17);

        [w0, w1, w2, w3]
    }

    /// Evaluates the upper-bound total directional albedo (white-furnace test)
    /// of the vertical Substrate slab stack (`base -> sheen -> coat`) at view
    /// cosine `nov` in `[0, 1]`. Strictly `<= 1.0` per channel for every valid
    /// configuration and base albedo `in [0, 1]^3`.
    pub fn stacked_albedo_bound(self, base_albedo: [f32; 3], nov: f32) -> [f32; 3] {
        let mut a = [
            base_albedo[0].clamp(0.0, 1.0),
            base_albedo[1].clamp(0.0, 1.0),
            base_albedo[2].clamp(0.0, 1.0),
        ];
        if let Some(s) = self.sheen.filter(|s| s.weight > 0.0) {
            let t = s.base_transmittance(nov);
            let e = SheenSlab::directional_albedo(nov, s.roughness) * s.weight.clamp(0.0, 1.0);
            for i in 0..3 {
                a[i] = a[i] * t + s.color[i].clamp(0.0, 1.0) * e;
            }
        }
        let active_coat = self.coat.filter(|c| c.weight > 0.0).or_else(|| {
            (self.family == Family::Clearcoat && self.weight > 0.0).then_some(CoatSlab {
                weight: self.weight,
                roughness: self.roughness,
                ior: self.ior,
                tint: None,
                normal_scale: None,
            })
        });
        if let Some(c) = active_coat {
            let t = c.transmittance(nov);
            let r = c.weight.clamp(0.0, 1.0) * c.fresnel(nov);
            for i in 0..3 {
                a[i] = a[i] * t[i] + r;
            }
        }
        a
    }
    /// 24 bits packed in the upper bytes of the layer reference. The exact
    /// material identity survives the flat integer varying. Zero leaves the
    /// original shader path unchanged.
    pub fn packed(self) -> u32 {
        if self.family == Family::Standard {
            // The standard family has no layer, so one step of its weight
            // marks a conductor. Wind packs the bits above.
            return u32::from(self.conductor == Some(true)) << 3;
        }
        if self.weight <= 0. {
            return 0;
        }
        let q = |v: f32| (v.clamp(0., 1.) * 127.).round() as u32;
        // An eye has no layer weight or roughness of its own: the cornea is
        // always smooth. Its two fields hold the iris instead. Skin takes
        // both lobe widths from the textured surface, so its width slot can
        // carry the specular factor.
        let (weight, roughness) = match self.family {
            Family::Eye => (self.iris.unwrap_or(IRIS) / 0.5, self.depth.unwrap_or(IRIS_DEPTH)),
            Family::Skin => (self.weight, self.skin_specular.unwrap_or(1.)),
            _ => (self.weight, self.roughness),
        };
        self.family as u32
            | (q(weight).max(1) << 3)
            | (q(roughness) << 10)
            | (q((self.ior - 1.) / 1.5) << 17)
    }
    /// Mean transmission at an oblique angle for light proxies and shadow
    /// visibility. Camera-facing reflectance is evaluated per fragment.
    pub fn transmission(self) -> f32 {
        if self.family == Family::Glass {
            let base = ((self.ior - 1.) / (self.ior + 1.)).powi(2);
            self.weight * (1. - base) * 0.91
        } else {
            0.
        }
    }
    /// Share of the light from a sun or lamp that stops at a piece of this
    /// colour. Coloured glass takes what the view through it loses head on,
    /// see `refraction` in main.wgsl.
    pub fn blocked(self, color: [f32; 3]) -> f32 {
        let clear = self.transmission();
        if clear <= 0. {
            return 1.;
        }
        let depth = 0.18 + (0.43 - 0.18) * self.weight;
        let [r, g, b] = color.map(|c| c.clamp(0.05, 0.995).powf(depth));
        1. - clear * (0.2126 * r + 0.7152 * g + 0.0722 * b)
    }
    /// How much of a shadow a piece casts. Glass that lets four fifths of the
    /// light through casts none: that is what clear glass loses at its faces,
    /// and a faint tint. From there the shadow deepens evenly.
    pub fn shade(self, color: [f32; 3]) -> f32 {
        (1. - (1. - self.blocked(color)) / 0.8).max(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skin_reflection_is_independent_of_scattering_and_ior() {
        let mut skin = Shading {
            family: Family::Skin,
            weight: 0.7,
            ..Default::default()
        };
        let original = skin.packed();
        let mask = 127 << 10;
        for (value, bits) in [(0., 0), (0.58, 74), (1., 127)] {
            skin.skin_specular = Some(value);
            assert!(skin.valid());
            assert_eq!(skin.packed() & mask, bits << 10);
            assert_eq!(skin.packed() & !mask, original & !mask);
        }
        skin.family = Family::Hair;
        assert!(!skin.valid());
        skin.family = Family::Skin;
        skin.skin_specular = Some(-0.01);
        assert!(!skin.valid());
    }
    #[test]
    fn packed_lobes_keep_their_id_and_do_not_alias_the_texture() {
        for (i, k) in FAMILIES.into_iter().enumerate() {
            let v: Shading = serde_json::from_value(
                serde_json::json!({"family":k,"weight":0.77,"roughness":0.85,"ior":2.5}),
            )
            .unwrap();
            let reference = (v.packed() << 8) | 128;
            assert_eq!(reference & 255, 128);
            assert_eq!(reference >> 8 & 7, i as u32);
            if i > 0 {
                assert_eq!(reference >> 25, 127);
            }
            if i > 0 && k != "eye" {
                assert_eq!(reference >> 11 & 127, 98);
                assert_eq!(
                    reference >> 18 & 127,
                    if v.family == Family::Skin { 127 } else { 108 }
                );
            }
            assert_eq!(v.transmission() > 0., k == "glass");
            assert_eq!(v.shade([0.5; 3]) < 1., k == "glass");
        }
        assert!(
            !Shading {
                ior: 0.,
                ..Default::default()
            }
            .valid()
        );
        assert!(serde_json::from_str::<Shading>(r#"{"family":"gem"}"#).is_err());
    }
    #[test]
    fn an_eye_packs_its_iris_in_place_of_weight_and_roughness() {
        let eye: Shading = serde_json::from_str(r#"{"family":"eye","iris":0.2,"depth":0.6,"ior":1.376}"#).unwrap();
        assert!(eye.valid());
        let bits = eye.packed();
        assert_eq!(bits & 7, 7);
        assert_eq!(bits >> 3 & 127, (0.4f32 * 127.).round() as u32);
        assert_eq!(bits >> 10 & 127, (0.6f32 * 127.).round() as u32);
        // Defaults stand for an adult human eye.
        let plain: Shading = serde_json::from_str(r#"{"family":"eye"}"#).unwrap();
        assert_eq!(plain.packed() >> 3 & 127, (IRIS / 0.5 * 127.).round() as u32);
        assert_eq!(plain.packed() >> 10 & 127, (IRIS_DEPTH * 127.).round() as u32);
        // The iris fields belong to the eye alone, within their ranges.
        let coat: Shading = serde_json::from_str(r#"{"family":"clearcoat","iris":0.2}"#).unwrap();
        assert!(!coat.valid());
        let wide: Shading = serde_json::from_str(r#"{"family":"eye","iris":0.7}"#).unwrap();
        assert!(!wide.valid());
    }

    #[test]
    fn default_shading_has_zero_digest_drift_and_zero_slab_words() {
        let plain = Shading::default();
        assert!(!plain.has_slab());
        assert_eq!(plain.pack_slab(), [0, 0, 0, 0]);
        let v = serde_json::to_value(plain).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "family": "standard",
                "weight": 1.0_f32,
                "roughness": 0.18_f32,
                "ior": 1.5_f32
            })
        );
        assert_eq!(v.as_object().unwrap().len(), 4);
        // Zero-weight slabs remain inactive so they incur no GPU descriptor overhead.
        let inert = Shading {
            coat: Some(CoatSlab { weight: 0.0, ..Default::default() }),
            sheen: Some(SheenSlab { weight: 0.0, ..Default::default() }),
            displacement_scale: Some(0.0),
            ..Default::default()
        };
        assert!(inert.valid());
        assert!(!inert.has_slab());
        assert_eq!(inert.pack_slab(), [0, 0, 0, 0]);
    }

    #[test]
    fn composable_slabs_validate_serialize_and_pack_without_bit_collisions() {
        let composed: Shading = serde_json::from_value(serde_json::json!({
            "family": "fabric",
            "weight": 0.8,
            "roughness": 0.45,
            "ior": 1.5,
            "coat": {
                "weight": 0.75,
                "roughness": 0.10,
                "ior": 1.75,
                "tint": [1.0, 0.25, 0.09],
                "normalScale": 0.25
            },
            "sheen": {
                "weight": 0.65,
                "roughness": 0.40,
                "color": [0.81, 0.64, 0.25]
            },
            "blendMask": {
                "mode": "heightSlope",
                "contrast": 0.85,
                "slopeBias": 0.4,
                "slopeSharpness": 0.75,
                "heightBias": -0.2
            },
            "displacementScale": 0.08,
            "displacementFrequency": 6.5
        }))
        .unwrap();
        assert!(composed.valid());
        assert!(composed.has_slab());
        let roundtrip: Shading = serde_json::from_value(serde_json::to_value(composed).unwrap()).unwrap();
        assert_eq!(roundtrip, composed);

        let [w0, w1, w2, w3] = composed.pack_slab();
        // Verify word 0 (CoatSlab)
        let cw = (w0 & 255) as f32 / 255.0;
        let cr = ((w0 >> 8) & 255) as f32 / 255.0;
        let cior = 1.0 + 1.5 * ((w0 >> 16) & 255) as f32 / 255.0;
        let cn = ((w0 >> 24) & 255) as f32 / 255.0;
        assert!((cw - 0.75).abs() < 0.01);
        assert!((cr - 0.10).abs() < 0.01);
        assert!((cior - 1.75).abs() < 0.01);
        assert!((cn - 0.25).abs() < 0.01);
        // Verify word 1 (Sheen weight/rough + Coat tint RGB5 sqrt)
        let sw = (w1 & 255) as f32 / 255.0;
        let sr = ((w1 >> 8) & 255) as f32 / 255.0;
        let ct_r = (((w1 >> 16) & 31) as f32 / 31.0).powi(2);
        let ct_g = (((w1 >> 21) & 31) as f32 / 31.0).powi(2);
        let ct_b = (((w1 >> 26) & 31) as f32 / 31.0).powi(2);
        assert!((sw - 0.65).abs() < 0.01);
        assert!((sr - 0.40).abs() < 0.01);
        assert!((ct_r - 1.0).abs() < 0.02);
        assert!((ct_g - 0.25).abs() < 0.03);
        assert!((ct_b - 0.09).abs() < 0.03);
        // Verify word 2 (BlendMask)
        assert_ne!(w2 & 0x8000_0000, 0);
        assert_eq!(w2 & 7, BlendMaskMode::HeightSlope as u32);
        let bm_c = ((w2 >> 3) & 127) as f32 / 127.0;
        let bm_sb = ((w2 >> 10) & 127) as f32 * (2.0 / 127.0) - 1.0;
        let bm_ss = ((w2 >> 17) & 127) as f32 / 127.0;
        let bm_hb = ((w2 >> 24) & 127) as f32 * (2.0 / 127.0) - 1.0;
        assert!((bm_c - 0.85).abs() < 0.015);
        assert!((bm_sb - 0.4).abs() < 0.02);
        assert!((bm_ss - 0.75).abs() < 0.015);
        assert!((bm_hb - -0.2).abs() < 0.02);
        // Verify word 3 (Displacement + Sheen color RGB5 sqrt)
        let disp = (w3 & 2047) as f32 * (MAX_DISPLACEMENT_M / 2047.0);
        let freq = (((w3 >> 11) & 63) + 1) as f32 * 0.5;
        let sc_r = (((w3 >> 17) & 31) as f32 / 31.0).powi(2);
        let sc_g = (((w3 >> 22) & 31) as f32 / 31.0).powi(2);
        let sc_b = (((w3 >> 27) & 31) as f32 / 31.0).powi(2);
        assert!((disp - 0.08).abs() < 0.001);
        assert!((freq - 6.5).abs() < 0.01);
        assert!((sc_r - 0.81).abs() < 0.04);
        assert!((sc_g - 0.64).abs() < 0.04);
        assert!((sc_b - 0.25).abs() < 0.03);

        // Reject invalid bounds across all composable slab fields.
        let invalid_cases = [
            Shading { coat: Some(CoatSlab { weight: 1.1, ..Default::default() }), ..Default::default() },
            Shading { coat: Some(CoatSlab { ior: 0.9, ..Default::default() }), ..Default::default() },
            Shading { coat: Some(CoatSlab { tint: Some([1.2, 0.5, 0.5]), ..Default::default() }), ..Default::default() },
            Shading { coat: Some(CoatSlab { normal_scale: Some(-0.1), ..Default::default() }), ..Default::default() },
            Shading { sheen: Some(SheenSlab { roughness: f32::NAN, ..Default::default() }), ..Default::default() },
            Shading { sheen: Some(SheenSlab { color: [-0.1, 0.5, 0.5], ..Default::default() }), ..Default::default() },
            Shading { blend_mask: Some(BlendMask { slope_bias: 1.5, ..Default::default() }), ..Default::default() },
            Shading { blend_mask: Some(BlendMask { height_bias: -1.5, ..Default::default() }), ..Default::default() },
            Shading { blend_mask: Some(BlendMask { contrast: 1.1, ..Default::default() }), ..Default::default() },
            Shading { displacement_scale: Some(-0.01), ..Default::default() },
            Shading { displacement_scale: Some(0.30), ..Default::default() },
            Shading { displacement_frequency: Some(0.1), ..Default::default() },
            Shading { displacement_frequency: Some(40.0), ..Default::default() },
        ];
        for bad in invalid_cases {
            assert!(!bad.valid(), "expected invalid shading: {bad:?}");
        }
    }

    #[test]
    fn energy_conservation_white_furnace_and_fresnel_transmittance_bounds() {
        // Coat attenuates base linearly with (1 - weight * F_coat) when untinted,
        // and strictly stays <= 1.0 in white-furnace across all slabs and view angles.
        for &nov in &[0.0f32, 0.05, 0.2, 0.5, 0.85, 1.0] {
            for &ior in &[1.0f32, 1.33, 1.5, 2.0, 2.5] {
                for &cw in &[0.0f32, 0.3, 0.7, 1.0] {
                    let coat = CoatSlab {
                        weight: cw,
                        roughness: 0.1,
                        ior,
                        tint: None,
                        normal_scale: None,
                    };
                    let f = coat.fresnel(nov);
                    let t = coat.transmittance(nov);
                    assert!((t[0] - (1.0 - cw * f)).abs() < 1e-6);
                    // Exact energy conservation on unit white base: R_coat + T_coat == 1.0.
                    assert!((cw * f + t[0] - 1.0).abs() < 1e-6);

                    // Tinted coat absorbs passively: T_tinted <= T_untinted.
                    let tinted = CoatSlab { tint: Some([0.9, 0.3, 0.1]), ..coat };
                    let tt = tinted.transmittance(nov);
                    for c in 0..3 {
                        assert!(tt[c] <= t[c] + 1e-6 && tt[c] >= 0.0);
                    }

                    // Full 3-slab stack (unit white base + sheen + coat) stays <= 1.0.
                    for &sw in &[0.0f32, 0.5, 1.0] {
                        for &sr in &[0.05f32, 0.5, 1.0] {
                            let s = Shading {
                                family: Family::Fabric,
                                coat: Some(tinted),
                                sheen: Some(SheenSlab { weight: sw, roughness: sr, color: [1.0, 0.8, 0.4] }),
                                ..Default::default()
                            };
                            let total = s.stacked_albedo_bound([1.0, 1.0, 1.0], nov);
                            for ch in total {
                                assert!(
                                    (0.0..=1.0 + 1e-5).contains(&ch),
                                    "white-furnace violation {ch} for nov={nov}, ior={ior}, cw={cw}, sw={sw}, sr={sr}"
                                );
                            }
                        }
                    }
                }
            }
        }
        // Grazing view increases Fresnel reflection and decreases base transmittance.
        let coat = CoatSlab { weight: 1.0, ior: 1.5, ..Default::default() };
        assert!(coat.fresnel(0.05) > coat.fresnel(0.95));
        assert!(coat.transmittance(0.05)[0] < coat.transmittance(0.95)[0]);
    }

    #[test]
    fn blend_mask_modes_and_runtime_overrides_behave_monotonically() {
        // Height mode: valleys (h=0.1) fill well before peaks (h=0.9).
        let height_mask = BlendMask { mode: BlendMaskMode::Height, contrast: 0.8, ..Default::default() };
        let valley = height_mask.evaluate(0.5, 0.1, 1.0, 0.0, 0.5, None);
        let peak = height_mask.evaluate(0.5, 0.9, 1.0, 0.0, 0.5, None);
        assert!(valley > 0.85 && peak < 0.15, "valley={valley} peak={peak}");
        // Runtime layerBlendOffset shifts height coverage smoothly.
        let boosted_peak = height_mask.evaluate(0.5, 0.9, 1.0, 0.0, 0.5, Some((0.5, false)));
        assert!(boosted_peak > peak);

        // Slope mode: upward-facing top (ny=1.0) vs vertical wall (ny=0.0).
        let slope_mask = BlendMask {
            mode: BlendMaskMode::Slope,
            contrast: 0.5,
            slope_bias: 0.5,
            slope_sharpness: 0.85,
            height_bias: 0.0,
        };
        let top = slope_mask.evaluate(0.0, 0.5, 1.0, 0.0, 0.5, None);
        let wall = slope_mask.evaluate(0.0, 0.5, 0.0, 0.0, 0.5, None);
        assert!(top > 0.95 && wall < 0.05, "top={top} wall={wall}");
        // Runtime layerBlend=0 clears slope coverage cleanly.
        assert_eq!(slope_mask.evaluate(0.0, 0.5, 1.0, 0.0, 0.5, Some((0.0, true))), 0.0);

        // HeightSlope mode: upward valley covered, upward peak pokes through, vertical wall bare.
        let hs = BlendMask { mode: BlendMaskMode::HeightSlope, contrast: 0.8, slope_bias: 0.5, slope_sharpness: 0.85, height_bias: 0.0 };
        let up_valley = hs.evaluate(0.0, 0.1, 1.0, 0.0, 0.5, None);
        let up_peak = hs.evaluate(0.0, 0.9, 1.0, 0.0, 0.5, None);
        let sloped_valley = hs.evaluate(0.0, 0.1, 0.5, 0.0, 0.5, None);
        let side_valley = hs.evaluate(0.0, 0.1, 0.0, 0.0, 0.5, None);
        assert!(
            up_valley > 0.9 && up_peak < 0.1 && sloped_valley > 0.4 && sloped_valley < 0.6 && side_valley < 0.01,
            "up_valley={up_valley} up_peak={up_peak} sloped_valley={sloped_valley} side_valley={side_valley}"
        );

        // VertexR mode: driven by vertex red channel.
        let vr = BlendMask { mode: BlendMaskMode::VertexR, contrast: 0.7, ..Default::default() };
        assert!(vr.evaluate(0.0, 0.5, 0.0, 0.95, 0.0, None) > 0.9);
        assert!(vr.evaluate(1.0, 0.5, 1.0, 0.05, 1.0, None) < 0.1);

        // Noise mode: responds to macro_noise and runtime layerBlend [0, 1].
        let nm = BlendMask { mode: BlendMaskMode::Noise, contrast: 0.7, ..Default::default() };
        assert!(nm.evaluate(0.0, 0.5, 0.0, 0.0, 0.9, None) > nm.evaluate(0.0, 0.5, 0.0, 0.0, 0.1, None));
        assert_eq!(nm.evaluate(0.0, 0.5, 0.0, 0.0, 0.5, Some((0.0, true))), 0.0);
        assert_eq!(nm.evaluate(0.0, 0.5, 0.0, 0.0, 0.5, Some((1.0, true))), 1.0);
    }
    #[test]
    fn a_conductor_is_marked_in_the_standard_family_alone() {
        let conductor = Shading { conductor: Some(true), ..Default::default() };
        assert!(conductor.valid());
        // The family stays zero, and wind keeps the bits from 18 up.
        assert_eq!((conductor.packed() & 7, conductor.packed() >> 10), (0, 0));
        assert_ne!(conductor.packed(), 0);
        assert_eq!(Shading { conductor: Some(false), ..Default::default() }.packed(), 0);
        assert!(!Shading { family: Family::Glass, ..conductor }.valid());
        // A shadow is no matter of the shader's.
        assert_eq!(Shading { casts_shadow: Some(false), ..Default::default() }.packed(), 0);
    }
}
