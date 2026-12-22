//! Renderer quality tier and resolved GPU rendering budgets.
//!
//! `Standard` and `Compact` are the two original web profiles and keep every
//! value they had. `Mobile` scales down for phone GPUs. `High` and `Ultra`
//! unlock desktop-class shadow maps, froxel grids, virtual tile caches,
//! clustered geometry pools, and GPU memory budgets—especially when paired
//! with `game.budgets.target = "native"` and full native adapter limits.
//!
//! Projects can also override individual rendering budgets in
//! `game.budgets.rendering`; `Tier::resolve` merges tier defaults with project
//! overrides and clamps texture edges cleanly to the active device's
//! `max_texture_dimension_2d`. `pools` then fits the memory pools among them
//! to the graphics card.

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
    High,
    Ultra,
}

/// Active GPU rendering budgets for a connected renderer, combining the
/// selected `Tier`, any `game.budgets.rendering` project overrides, and
/// hardware device ceilings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderBudgets {
    pub tier: Tier,
    pub sun_shadow: u32,
    pub local_shadow_atlas: u32,
    /// The most virtual tiles may take of the texture pool.
    pub virtual_cache_bytes: usize,
    /// Streamed texture detail: virtual tiles and 1K and 2K material arrays.
    pub texture_pool: usize,
    /// Clustered model pages.
    pub geometry_budget: usize,
    /// Sun and local light depth, live and saved.
    pub shadow_pool: usize,
    pub cut_indices: usize,
    pub gpu_budget_mib: u32,
    /// The project itself set `gpuBudgetMiB`, so it is a ceiling on the total.
    pub total_set: bool,
}

fn clamp_shadow_edge(requested: u32, max_tex_2d: u32, min_edge: u32) -> u32 {
    let cap = max_tex_2d.max(min_edge);
    if requested <= cap {
        return requested;
    }
    let mut edge = min_edge.next_power_of_two();
    while edge.saturating_mul(2) <= cap {
        edge *= 2;
    }
    edge
}

impl Tier {
    /// `name` wins when present. Without it the flag selects as before.
    pub fn new(compact: bool, name: Option<&str>) -> Result<Self, String> {
        Ok(match name {
            None if compact => Self::Compact,
            None | Some("standard") => Self::Standard,
            Some("compact") => Self::Compact,
            Some("mobile") => Self::Mobile,
            Some("high") => Self::High,
            Some("ultra") => Self::Ultra,
            Some(other) => return Err(format!("unknown quality tier {other}")),
        })
    }
    pub fn from_render_tier(rt: world::RenderTier) -> Self {
        match rt {
            world::RenderTier::Mobile => Self::Mobile,
            world::RenderTier::Compact => Self::Compact,
            world::RenderTier::Standard => Self::Standard,
            world::RenderTier::High => Self::High,
            world::RenderTier::Ultra => Self::Ultra,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Compact => "compact",
            Self::Mobile => "mobile",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }
    /// Everything that branched on the old flag treats Mobile as Compact,
    /// shaders included, so Mobile adds no shader variant. Standard, High,
    /// and Ultra share the full-quality non-compact shader path.
    pub fn compact(self) -> bool {
        matches!(self, Self::Compact | Self::Mobile)
    }
    /// Internal render scale for a resolve target of `width` x `height`.
    /// Non-mobile tiers return the host's scale unchanged. Mobile caps
    /// it at 0.8 and at 960 x 540 worth of pixels. The renderer still
    /// clamps the result to its usual 0.46..1 range.
    pub fn internal_scale(self, scale: f32, width: u32, height: u32) -> f32 {
        if self != Self::Mobile {
            return scale;
        }
        let area = (width as f32 * height as f32).max(1.);
        scale.min(MOBILE_SCALE).min((MOBILE_PIXELS / area).sqrt())
    }
    /// Edge of each of the sun cascade maps.
    pub fn sun_shadow(self) -> u32 {
        match self {
            Self::Standard => 2048,
            Self::Compact => 1024,
            Self::Mobile => 768,
            Self::High | Self::Ultra => 4096,
        }
    }
    /// Maximum edge of the local-light shadow atlas.
    pub fn local_shadow_atlas(self) -> u32 {
        match self {
            Self::Standard => 4096,
            Self::Compact => 2048,
            Self::Mobile => 1024,
            Self::High | Self::Ultra => 8192,
        }
    }
    /// Froxel grid of the volumetric fog: width, height, depth slices.
    pub fn froxels(self) -> [u32; 3] {
        match self {
            Self::Standard => [120, 68, 48],
            Self::Compact => [72, 40, 32],
            Self::Mobile => [48, 28, 24],
            Self::High => [160, 90, 64],
            Self::Ultra => [192, 108, 64],
        }
    }
    /// Reconstruction motion blur and two-layer bokeh depth of field. When
    /// off, their passes never run and their targets shrink to one texel.
    /// Without a lens the frame keeps the cheap focus blur every game has.
    pub fn lens_effects(self) -> bool {
        self != Self::Mobile
    }
    /// Edge of the shared material arrays. Non-compact tiers stream the
    /// optional 1024 and 2048 detail layers and the photographed sky.
    pub fn texture_edge(self) -> u32 {
        if self.compact() { 256 } else { 512 }
    }
    /// Bytes of the virtual material tile cache. Compact and Mobile keep the
    /// 256 array path, which holds every material whole.
    pub fn virtual_budget(self) -> usize {
        match self {
            Self::Compact | Self::Mobile => 0,
            Self::Standard => 64 << 20,
            Self::High => 256 << 20,
            Self::Ultra => 512 << 20,
        }
    }
    /// Bytes of clustered model pages (vertices and indices) that may stay
    /// resident. Past it the least recently needed pages are evicted. A
    /// scene whose hierarchy pages all fit never evicts.
    pub fn geometry_budget(self) -> usize {
        match self {
            Self::Standard => 128 << 20,
            Self::Compact => 48 << 20,
            Self::Mobile => 24 << 20,
            Self::High => 512 << 20,
            Self::Ultra => 1024 << 20,
        }
    }
    /// Indices one clustered domain's cut may emit in a frame, shared by
    /// all its placements.
    pub fn cut_indices(self) -> usize {
        match self {
            Self::Standard => 2 << 20,
            Self::Compact => 1 << 20,
            Self::Mobile => 1 << 19,
            Self::High => 8 << 20,
            Self::Ultra => 16 << 20,
        }
    }
    /// Bytes of streamed texture detail. The compact tiers have none: their
    /// 256 arrays hold every material whole. The others start from Unreal's
    /// `r.Streaming.PoolSize` at Medium, Epic and Cinematic.
    pub fn texture_pool(self) -> usize {
        (self.defaults().texture_pool_mib as usize) << 20
    }
    /// Bytes of shadow depth, live and saved, at the tier's map sizes.
    pub fn shadow_pool(self) -> usize {
        (self.defaults().shadow_pool_mib as usize) << 20
    }
    fn defaults(self) -> world::budgets::ResolvedRenderingBudgets {
        match self {
            Self::Standard => world::RenderTier::Standard,
            Self::Compact => world::RenderTier::Compact,
            Self::Mobile => world::RenderTier::Mobile,
            Self::High => world::RenderTier::High,
            Self::Ultra => world::RenderTier::Ultra,
        }
        .defaults()
    }
    /// GPU memory in MiB for what the pools do not cover, where the card's
    /// size is unknown. Compact and Mobile count the pools against it too.
    pub fn gpu_budget_mib(self) -> u32 {
        match self {
            Self::Compact | Self::Mobile => 192,
            Self::Standard => 384,
            Self::High => 2048,
            Self::Ultra => 4096,
        }
    }
    /// Resolve active GPU budgets by combining this `Tier`, any explicit
    /// `game.budgets.rendering` project overrides (for non-compact tiers),
    /// and the connected device's `max_texture_dimension_2d`.
    pub fn resolve(self, project: &world::Project, max_tex_2d: u32) -> RenderBudgets {
        let mut sun_shadow = self.sun_shadow();
        let mut local_shadow_atlas = self.local_shadow_atlas();
        let mut virtual_cache_bytes = self.virtual_budget();
        let mut texture_pool = self.texture_pool();
        let mut geometry_budget = self.geometry_budget();
        let mut shadow_pool = self.shadow_pool();
        let mut total_set = false;
        let mut cut_indices = self.cut_indices();
        let mut gpu_budget_mib = self.gpu_budget_mib();
        if !self.compact() && project.game.budgets.is_some() {
            let r = project.budgets().rendering;
            let raw = project.game.budgets.as_ref().and_then(|b| b.rendering.as_ref());
            let tier_matches = Self::from_render_tier(r.tier) == self;
            if tier_matches || raw.and_then(|o| o.sun_shadow).is_some() {
                sun_shadow = r.sun_shadow;
            }
            if tier_matches || raw.and_then(|o| o.local_shadow_atlas).is_some() {
                local_shadow_atlas = r.local_shadow_atlas;
            }
            if tier_matches || raw.and_then(|o| o.virtual_cache_mib).is_some() {
                virtual_cache_bytes = (r.virtual_cache_mib as usize).saturating_mul(1 << 20);
                // A larger tile cache comes on top of this tier's arrays.
                texture_pool += virtual_cache_bytes.saturating_sub(self.virtual_budget());
            }
            if tier_matches || raw.and_then(|o| o.texture_pool_mib).is_some() {
                texture_pool = (r.texture_pool_mib as usize).saturating_mul(1 << 20);
            }
            if tier_matches || raw.and_then(|o| o.shadow_pool_mib).is_some() {
                shadow_pool = (r.shadow_pool_mib as usize).saturating_mul(1 << 20);
            } else if raw.is_some_and(|o| o.sun_shadow.is_some() || o.local_shadow_atlas.is_some()) {
                shadow_pool = (world::budgets::shadow_pool_mib(sun_shadow, local_shadow_atlas) as usize) << 20;
            }
            if tier_matches || raw.and_then(|o| o.geometry_pool_mib).is_some() {
                geometry_budget = (r.geometry_pool_mib as usize).saturating_mul(1 << 20);
            }
            if tier_matches || raw.and_then(|o| o.cut_indices).is_some() {
                cut_indices = r.cut_indices as usize;
            }
            if tier_matches || raw.and_then(|o| o.gpu_budget_mib).is_some() {
                gpu_budget_mib = r.gpu_budget_mib;
            }
            total_set = raw.and_then(|o| o.gpu_budget_mib).is_some();
        }
        RenderBudgets {
            tier: self,
            sun_shadow: clamp_shadow_edge(sun_shadow, max_tex_2d, 256),
            local_shadow_atlas: clamp_shadow_edge(local_shadow_atlas, max_tex_2d, 512),
            virtual_cache_bytes: virtual_cache_bytes.min(texture_pool),
            texture_pool,
            geometry_budget,
            shadow_pool,
            cut_indices,
            gpu_budget_mib,
            total_set,
        }
    }
    #[cfg(test)]
    pub fn report(self) -> serde_json::Value {
        RenderBudgets {
            tier: self,
            sun_shadow: self.sun_shadow(),
            local_shadow_atlas: self.local_shadow_atlas(),
            virtual_cache_bytes: self.virtual_budget(),
            texture_pool: self.texture_pool(),
            geometry_budget: self.geometry_budget(),
            shadow_pool: self.shadow_pool(),
            total_set: false,
            cut_indices: self.cut_indices(),
            gpu_budget_mib: self.gpu_budget_mib(),
        }
        .report()
    }
}

impl RenderBudgets {
    pub fn report(self) -> serde_json::Value {
        serde_json::json!({
            "geometryBudget":self.geometry_budget,"cutIndices":self.cut_indices,
            "name":self.tier.name(),"sunShadow":self.sun_shadow,"localShadowAtlas":self.local_shadow_atlas,
            "froxels":self.tier.froxels(),"gpuBudgetMiB":self.gpu_budget_mib,
            "textureEdge":self.tier.texture_edge(),"materialDetail":!self.tier.compact(),"virtualCacheBytes":self.virtual_cache_bytes,
            "texturePoolBytes":self.texture_pool,"shadowPoolBytes":self.shadow_pool,
            "maxScale":if self.tier==Tier::Mobile{0.8}else{1.0},
            "maxInternalPixels":if self.tier==Tier::Mobile{Some(MOBILE_PIXELS as u32)}else{None},
            "motionBlur":self.tier.lens_effects(),"depthOfField":self.tier.lens_effects(),"bloom":true,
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
        assert_eq!(mobile.internal_scale(0.75, 800, 450), 0.75);
        assert_eq!(mobile.internal_scale(0.95, 800, 450), 0.8);
        let s = mobile.internal_scale(0.85, 1366, 631);
        let pixels = (1366. * s) * (631. * s);
        assert!(s < 0.8 && (pixels - 960. * 540.).abs() < 1.);
    }

    #[test]
    fn high_and_ultra_tiers_and_project_overrides_resolve_and_clamp_to_device() {
        assert_eq!(Tier::new(true, Some("standard")).unwrap(), Tier::Standard);
        assert_eq!(Tier::new(false, Some("compact")).unwrap(), Tier::Compact);
        assert_eq!(Tier::new(false, Some("mobile")).unwrap(), Tier::Mobile);
        assert_eq!(Tier::new(false, Some("high")).unwrap(), Tier::High);
        assert_eq!(Tier::new(false, Some("ultra")).unwrap(), Tier::Ultra);
        assert!(Tier::new(false, Some("extreme")).is_err());

        assert!(!Tier::High.compact() && !Tier::Ultra.compact());
        assert_eq!(Tier::High.sun_shadow(), 4096);
        assert_eq!(Tier::High.local_shadow_atlas(), 8192);
        assert_eq!(Tier::Ultra.virtual_budget(), 512 << 20);
        assert_eq!(Tier::Ultra.geometry_budget(), 1024 << 20);
        assert_eq!(Tier::Ultra.gpu_budget_mib(), 4096);

        let mut p = world::fixtures::example();
        p.game.budgets = Some(
            serde_json::from_value(serde_json::json!({
                "profile": "ultra",
                "rendering": { "sunShadow": 8192, "localShadowAtlas": 16384, "virtualCacheMiB": 1024 }
            }))
            .unwrap(),
        );
        // On a 16K-capable native GPU, full requested sizes are preserved.
        let native = Tier::Ultra.resolve(&p, 16384);
        assert_eq!(native.sun_shadow, 8192);
        assert_eq!(native.local_shadow_atlas, 16384);
        assert_eq!(native.virtual_cache_bytes, 1024 << 20);
        assert_eq!(native.texture_pool, (3000 + 512) << 20);
        assert_eq!(native.shadow_pool, 2 * 4 * (5 * 8192 * 8192 + 16384 * 16384));
        assert!(!native.total_set);
        // The card picked another tier than the project's defaults describe.
        // What the project set still holds, the rest is the tier's own.
        p.game.budgets = Some(serde_json::from_value(serde_json::json!({
            "rendering": { "sunShadow": 2048, "virtualCacheMiB": 640, "geometryPoolMiB": 256, "gpuBudgetMiB": 6000 }
        })).unwrap());
        let mixed = Tier::Ultra.resolve(&p, 16384);
        assert_eq!((mixed.sun_shadow, mixed.local_shadow_atlas), (2048, 8192));
        assert_eq!(mixed.shadow_pool, 2 * 4 * (5 * 2048 * 2048 + 8192 * 8192));
        assert_eq!((mixed.texture_pool, mixed.geometry_budget), ((3000 + 128) << 20, 256 << 20));
        assert_eq!((mixed.cut_indices, mixed.gpu_budget_mib, mixed.total_set), (16 << 20, 6000, true));
        p.game.budgets = Some(serde_json::from_value(serde_json::json!({
            "profile": "ultra",
            "rendering": { "sunShadow": 8192, "localShadowAtlas": 16384, "virtualCacheMiB": 1024 }
        })).unwrap());

        // On an 8K-limited GPU, texture edges clamp down safely to 8192.
        let clamped = Tier::Ultra.resolve(&p, 8192);
        assert_eq!(clamped.sun_shadow, 8192);
        assert_eq!(clamped.local_shadow_atlas, 8192);

        // Compact stays compact regardless of desktop project overrides.
        let compact = Tier::Compact.resolve(&p, 16384);
        assert_eq!(compact.sun_shadow, 1024);
        assert_eq!(compact.virtual_cache_bytes, 0);
    }
}
