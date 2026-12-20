//! Renderer quality tier. `Standard` and `Compact` are the two profiles
//! that predate this module and keep every value they had. `Mobile` builds
//! on Compact (256 px material arrays, no extra detail, compact probes,
//! particle budgets and shader step counts) and further scales the costs a
//! phone GPU feels most: internal resolution, sun shadow resolution, the
//! froxel fog grid and the v0.3.0 lens effects.
//!
//! The host page picks the tier. `Renderer.connect` takes it as the
//! optional `tier` field of its trailing options, next to the older
//! `compact` flag, which alone still selects the first two tiers.

/// Mobile renders at most this many internal pixels: 960 x 540.
const MOBILE_PIXELS: f32 = 960. * 540.;
/// Mobile never renders above this fraction of the resolve size. The
/// report spells the same value as an exact decimal.
const MOBILE_SCALE: f32 = 0.8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tier {
    #[default]
    Standard,
    Compact,
    Mobile,
}

impl Tier {
    /// `name` wins when present. Without it the flag selects as before.
    pub fn new(compact: bool, name: Option<&str>) -> Result<Self, String> {
        Ok(match name {
            None if compact => Self::Compact,
            None | Some("standard") => Self::Standard,
            Some("compact") => Self::Compact,
            Some("mobile") => Self::Mobile,
            Some(other) => return Err(format!("unknown quality tier {other}")),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Compact => "compact",
            Self::Mobile => "mobile",
        }
    }
    /// Everything that branched on the old flag treats Mobile as Compact,
    /// shaders included, so Mobile adds no shader variant.
    pub fn compact(self) -> bool {
        self != Self::Standard
    }
    /// Internal render scale for a resolve target of `width` x `height`.
    /// Standard and Compact return the host's scale unchanged. Mobile caps
    /// it at 0.8 and at 960 x 540 worth of pixels. The renderer still
    /// clamps the result to its usual 0.46..1 range.
    pub fn internal_scale(self, scale: f32, width: u32, height: u32) -> f32 {
        if self != Self::Mobile {
            return scale;
        }
        let area = (width as f32 * height as f32).max(1.);
        scale.min(MOBILE_SCALE).min((MOBILE_PIXELS / area).sqrt())
    }
    /// Edge of each of the two sun cascade maps.
    pub fn sun_shadow(self) -> u32 {
        match self {
            Self::Standard => 2048,
            Self::Compact => 1024,
            Self::Mobile => 768,
        }
    }
    /// Froxel grid of the volumetric fog: width, height, depth slices.
    pub fn froxels(self) -> [u32; 3] {
        match self {
            Self::Standard => [120, 68, 48],
            Self::Compact => [72, 40, 32],
            Self::Mobile => [48, 28, 24],
        }
    }
    /// Reconstruction motion blur and two-layer bokeh depth of field. When
    /// off, their passes never run and their targets shrink to one texel.
    /// Without a lens the frame keeps the cheap focus blur every game has.
    pub fn lens_effects(self) -> bool {
        self != Self::Mobile
    }
    /// Edge of the shared material arrays. Only Standard streams the
    /// optional 1024 and 2048 detail layers and the photographed sky.
    pub fn texture_edge(self) -> u32 {
        if self.compact() { 256 } else { 512 }
    }
    /// Bytes of the virtual material tile cache. Compact and Mobile keep the
    /// 256 array path, which holds every material whole.
    pub fn virtual_budget(self) -> usize {
        if self.compact() { 0 } else { 64 * 1024 * 1024 }
    }
    /// Bytes of clustered model pages (vertices and indices) that may stay
    /// resident. Past it the least recently needed pages are evicted. A
    /// scene whose hierarchy pages all fit never evicts.
    pub fn geometry_budget(self) -> usize {
        match self {
            Self::Standard => 128 << 20,
            Self::Compact => 48 << 20,
            Self::Mobile => 24 << 20,
        }
    }
    /// Indices one clustered domain's cut may emit in a frame, shared by
    /// all its placements. Past it the farthest draw their coarsest level
    /// and the pixel limit widens until the cut fits. A scene whose every
    /// full cut fits is unaffected; the output never drops below every
    /// placement's coarsest level plus one full cut.
    pub fn cut_indices(self) -> usize {
        match self {
            Self::Standard => 2 << 20,
            Self::Compact => 1 << 20,
            Self::Mobile => 1 << 19,
        }
    }
    pub fn report(self) -> serde_json::Value {
        serde_json::json!({
            "geometryBudget":self.geometry_budget(),"cutIndices":self.cut_indices(),
            "name":self.name(),"sunShadow":self.sun_shadow(),"froxels":self.froxels(),
            "textureEdge":self.texture_edge(),"materialDetail":!self.compact(),"virtualCacheBytes":self.virtual_budget(),
            "maxScale":if self==Self::Mobile{0.8}else{1.0},
            "maxInternalPixels":if self==Self::Mobile{Some(MOBILE_PIXELS as u32)}else{None},
            "motionBlur":self.lens_effects(),"depthOfField":self.lens_effects(),"bloom":true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_alone_selects_the_two_original_tiers_unchanged() {
        let standard = Tier::new(false, None).unwrap();
        let compact = Tier::new(true, None).unwrap();
        assert_eq!((standard, compact), (Tier::Standard, Tier::Compact));
        // Values the renderer used before the tier existed.
        assert_eq!((standard.sun_shadow(), compact.sun_shadow()), (2048, 1024));
        assert_eq!(standard.froxels(), [120, 68, 48]);
        assert_eq!(compact.froxels(), [72, 40, 32]);
        assert_eq!((standard.texture_edge(), compact.texture_edge()), (512, 256));
        assert!(standard.lens_effects() && compact.lens_effects());
        assert!(!standard.compact() && compact.compact());
        for scale in [0.46f32, 0.73, 0.85, 0.9, 1.] {
            for [w, h] in [[640, 360], [1366, 768], [3840, 2160]] {
                assert_eq!(standard.internal_scale(scale, w, h).to_bits(), scale.to_bits());
                assert_eq!(compact.internal_scale(scale, w, h).to_bits(), scale.to_bits());
            }
        }
    }

    #[test]
    fn mobile_is_compact_with_smaller_targets_and_no_lens_passes() {
        let mobile = Tier::new(true, Some("mobile")).unwrap();
        assert_eq!(mobile, Tier::Mobile);
        assert!(mobile.compact() && !mobile.lens_effects());
        assert!(mobile.sun_shadow() < Tier::Compact.sun_shadow());
        let cells = |t: Tier| t.froxels().iter().product::<u32>();
        assert!(cells(mobile) < cells(Tier::Compact) / 2);
        assert_eq!(mobile.texture_edge(), 256);
        assert_eq!(mobile.report()["name"], "mobile");
        // A small target keeps the host's scale up to the 0.8 ceiling.
        assert_eq!(mobile.internal_scale(0.75, 800, 450), 0.75);
        assert_eq!(mobile.internal_scale(0.95, 800, 450), 0.8);
        // A phone held sideways at 1366 x 631 stays near 960 x 540 pixels.
        let s = mobile.internal_scale(0.85, 1366, 631);
        let pixels = (1366. * s) * (631. * s);
        assert!(s < 0.8 && (pixels - 960. * 540.).abs() < 1.);
    }

    #[test]
    fn a_name_overrides_the_flag_and_unknown_names_fail() {
        assert_eq!(Tier::new(true, Some("standard")).unwrap(), Tier::Standard);
        assert_eq!(Tier::new(false, Some("compact")).unwrap(), Tier::Compact);
        assert_eq!(Tier::new(false, Some("mobile")).unwrap(), Tier::Mobile);
        assert!(Tier::new(false, Some("ultra")).is_err());
    }
}
