//! Lighting detail by graphics profile. A draw may switch one feature off
//! to measure it against an otherwise identical frame. Nothing here reads
//! the scene, so the same request always resolves to the same settings.
use serde::Deserialize;
use serde_json::{Value, json};

pub const AMBIENT_OCCLUSION: u32 = 1;
pub const LIGHT_CLUSTERS: u32 = 2;
pub const SOFT_SHADOWS: u32 = 4;
pub const SHADOW_CASCADES: u32 = 8;
pub const REFRACTION: u32 = 16;
pub const DECALS: u32 = 32;
/// Diffuse light on skin spreads under the surface in a screen pass.
pub const SUBSURFACE: u32 = 64;
pub const STRANDS: u32 = 128;
/// Probe and reflection rays trace static triangles instead of boxes. A
/// high bit leaves room for other features. See docs/mesh-tracing.md.
pub const MESH_TRACING: u32 = 1 << 12;
/// Mapped local lights with a source size widen their edges with distance
/// from the caster.
pub const LOCAL_SOFT: u32 = 256;
/// Rectangle and tube lights shade as areas instead of points.
pub const AREA_LIGHTS: u32 = 512;
/// Mapped local lights read the shadow atlas instead of proxies.
pub const LOCAL_MAPS: u32 = 1024;
/// Spot lights with a profile shape their light by it. See docs/light-profiles.md.
pub const LIGHT_PROFILES: u32 = 2048;
/// A detail sun cascade, finer than the near one, holds the near part of
/// the view. See docs/sun-detail.md.
pub const SUN_DETAIL: u32 = 1 << 13;
/// Small and sub-pixel clustered opaque model patches rasterize through the
/// portable Reverse-Z compute visibility buffer instead of hardware quads.
pub const VIS_BUFFER: u32 = 1 << 14;
/// Occlusion held in a material's relief map darkens the light that
/// reaches it indirectly and the environment it reflects.
pub const OCCLUSION_MAPS: u32 = 1 << 16;
/// Height held in a relief map moves texture coordinates along the view:
/// a search with self-shadowing, or one offset on the compact profile.
pub const PARALLAX: u32 = 1 << 17;
/// Specular highlights stretch along a direction held in a relief map.
pub const ANISOTROPY: u32 = 1 << 18;
/// Decals paint with an imported surface instead of a flat colour.
pub const DECAL_MAPS: u32 = 1 << 19;
/// The eye family refracts through its cornea onto a deeper iris.
pub const EYES: u32 = 1 << 20;
/// A second layer covers a material where its relief map's mask lets it.
pub const LAYER_BLEND: u32 = 1 << 21;
/// Skin reads its scattering share and cavity from a relief map.
pub const SKIN_MAPS: u32 = 1 << 22;
/// Normal maps and anisotropy turn in the tangent frame a model's vertices
/// carry, where they carry one, instead of one built from screen gradients.
pub const VERTEX_TANGENTS: u32 = 1 << 23;
/// Skin lays its wrinkle maps over its normal map, region by region, as
/// far as its blend shapes stretch or compress each region.
pub const WRINKLES: u32 = 1 << 24;
/// Edge-preserving AMD-style RCAS micro-contrast recovery during TSR upscaling
/// (`scale < 0.99`, Film output). Strictly zero at native `scale >= 0.99` or
/// debug/neutral/linear bypass modes.
pub const TSR_RCAS: u32 = 1 << 25;
/// Select the edge filter in the spatial resolve pipeline. This bit is
/// ignored by the temporal pipeline used for independently authored RTTs.
pub const FXAA: u32 = 1 << 26;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AntiAliasing {
    #[default]
    Tsr,
    Fxaa,
    Off,
}

impl AntiAliasing {
    pub const ALL: [Self; 3] = [Self::Tsr, Self::Fxaa, Self::Off];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Tsr => "tsr",
            Self::Fxaa => "fxaa",
            Self::Off => "off",
        }
    }
    pub fn parse(mode: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == mode)
    }
    pub fn temporal(self) -> bool {
        self == Self::Tsr
    }
}

/// Number of Halton(2, 3) sub-pixel jitter phases for TSR.
/// Upscaled frames (`scale < 0.95`) extend to 16 phases for full 2×2 resolve
/// grid coverage at 50% scale; native frames keep 8 phases.
pub fn tsr_jitter_phases(scale: f32) -> u32 {
    if scale < 0.95 { 16 } else { 8 }
}
/// Active RCAS sharpening gain matching `tsr_rcas_gain()` in `screen.wgsl`.
pub fn tsr_rcas_gain(scale: f32, enabled: bool, debug: u32, curve_code: f32) -> f32 {
    if !enabled || debug != 0 || curve_code >= 0.5 || !(0.01..0.99).contains(&scale) {
        0.0
    } else {
        ((1.0 - scale) * 1.15).clamp(0.0, 0.55)
    }
}
/// Material features the forward program reads from `shading.x`.
#[cfg(test)]
pub const MATERIAL_DEPTH: u32 = OCCLUSION_MAPS | PARALLAX | ANISOTROPY | DECAL_MAPS | EYES | LAYER_BLEND | SKIN_MAPS | VERTEX_TANGENTS | WRINKLES;
/// Parallax search steps, fewest (seen head on) and most (at a grazing
/// angle), then steps towards the sun for self-shadowing. Match main.wgsl.
pub const PARALLAX_STEPS: [u32; 3] = [8, 32, 8];
/// Relief smaller than this on screen, in pixels, is not searched.
pub const PARALLAX_PIXELS: f32 = 0.5;

/// Optional `shading` member of a draw request. An omitted field keeps the
/// profile default. A feature the profile lacks cannot be forced on.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Overrides {
    pub ambient_occlusion: Option<bool>,
    /// Optional horizon AO sample budget (`"low"` = 12 taps, `"high"` = 24 taps).
    /// Compact stays at `"low"`.
    pub ambient_occlusion_quality: Option<AoQuality>,
    pub light_clusters: Option<bool>,
    pub soft_shadows: Option<bool>,
    pub shadow_cascades: Option<bool>,
    /// Independently choose the 1,024 m sun layer when distant shadows are active.
    pub outer_sun_cascade: Option<bool>,
    pub distant_caster_lod: Option<bool>,
    pub extended_light_grid: Option<bool>,
    pub refraction: Option<bool>,
    pub decals: Option<bool>,
    pub subsurface: Option<bool>,
    pub strands: Option<bool>,
    pub mesh_tracing: Option<bool>,
    /// Half-resolution reflections of glossy surfaces; `false` keeps a ray
    /// per pixel in the forward pass.
    pub glossy_pass: Option<bool>,
    pub local_soft_shadows: Option<bool>,
    pub area_lights: Option<bool>,
    pub local_shadow_maps: Option<bool>,
    pub light_profiles: Option<bool>,
    pub sun_detail: Option<bool>,
    pub vis_buffer: Option<bool>,
    pub occlusion_maps: Option<bool>,
    pub parallax: Option<bool>,
    pub anisotropy: Option<bool>,
    pub decal_maps: Option<bool>,
    pub eyes: Option<bool>,
    pub layer_blend: Option<bool>,
    pub skin_maps: Option<bool>,
    pub vertex_tangents: Option<bool>,
    pub wrinkles: Option<bool>,
    pub tsr_sharpening: Option<bool>,
    pub bloom: Option<bool>,
    pub motion_blur: Option<bool>,
    pub depth_of_field: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AoQuality {
    Low,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    pub features: u32,
    pub anti_aliasing: AntiAliasing,
    /// World radius in metres, strength, slices, steps per side.
    pub occlusion: [f32; 4],
    /// Fade start and end in metres, largest footprint in internal pixels.
    pub occlusion_range: [f32; 4],
    pub cascades: crate::cascades::Plan,
    /// Match conventional mesh detail to distant sun texels during play.
    pub distant_caster_lod: bool,
    /// Use three height-stratified levels for a large compact scene.
    pub extended_light_grid: bool,
    /// Scene taps per pixel of rough glass, smallest thickness in metres, how
    /// far half of the light may spread as a fraction of the frame height,
    /// largest thickness.
    pub refraction: [f32; 4],
    /// Film frames trace occlusion at full resolution inside the composite.
    pub offline: bool,
    /// Traced reflections: reach in metres, roughness where they start to
    /// fade and where they end, nodes a reflection ray may visit.
    pub mesh: [f32; 4],
    /// Nodes a probe ray may visit in the traced geometry.
    pub mesh_visits: u32,
    /// Nodes a lamp shadow ray may visit in the traced geometry.
    pub mesh_lamp_visits: u32,
    /// Nodes a lamp shadow ray may visit in the box proxy hierarchy (0 uses `oe_visit_limit`).
    pub proxy_lamp_visits: u32,
    /// Compact shadow maps take one hardware comparison per lookup.
    pub compact: bool,
    /// True when horizon AO uses the lower 12-tap sample count.
    pub ao_low: bool,
    /// Post-processing pass enables (ignored for offline film frames).
    pub bloom: bool,
    pub motion_blur: bool,
    pub depth_of_field: bool,
}
impl Quality {
    /// `height` is the internal render height. Offline frames have no
    /// temporal resolve to integrate slices, so they trace more of them.
    pub fn new(compact: bool, offline: bool, request: &Overrides, height: f32) -> Self {
        let mut features = 0;
        if request.ambient_occlusion.unwrap_or(true) {
            features |= AMBIENT_OCCLUSION;
        }
        if request.light_clusters.unwrap_or(true) {
            features |= LIGHT_CLUSTERS;
        }
        // The compact profile has no soft filter to switch off.
        if request.soft_shadows.unwrap_or(true) && !compact {
            features |= SOFT_SHADOWS;
        }
        if request.shadow_cascades.unwrap_or(true) {
            features |= SHADOW_CASCADES;
        }
        if request.refraction.unwrap_or(true) {
            features |= REFRACTION;
        }
        if request.decals.unwrap_or(true) {
            features |= DECALS;
        }
        // The compact profile shades all of the scattering on the surface.
        if request.strands.unwrap_or(true) && !compact {
            features |= STRANDS;
        }
        if request.subsurface.unwrap_or(true) && !compact {
            features |= SUBSURFACE;
        }
        // The compact profile keeps box proxies and holds no traced rows.
        if request.mesh_tracing.unwrap_or(true) && !compact {
            features |= MESH_TRACING;
        }
        let (mesh, mesh_visits, mesh_lamp_visits) = if features & MESH_TRACING == 0 {
            ([0.; 4], 0, 0)
        } else if offline {
            ([96., 0.22, 0.45, 4096.], 8192, 512)
        } else {
            ([48., 0.2, 0.42, 1024.], 4096, 128)
        };
        // Films keep a ray per pixel: they have the time, and no filter to
        // agree with from one subframe to the next.
        let glossy = if features & MESH_TRACING != 0 && !offline && request.glossy_pass.unwrap_or(true) { crate::glossy::SMOOTH } else { 0. };
        let proxy_lamp_visits = if offline { 0 } else if compact { 192 } else { 256 };
        // Like the sun, the compact profiles keep a fixed comparison.
        if request.local_soft_shadows.unwrap_or(true) && !compact {
            features |= LOCAL_SOFT;
        }
        if request.area_lights.unwrap_or(true) {
            features |= AREA_LIGHTS;
        }
        if request.local_shadow_maps.unwrap_or(true) {
            features |= LOCAL_MAPS;
        }
        if request.light_profiles.unwrap_or(true) {
            features |= LIGHT_PROFILES;
        }
        if request.sun_detail.unwrap_or(true) {
            features |= SUN_DETAIL;
        }
        // The compact profile keeps hardware rasterization without extra targets.
        if request.vis_buffer.unwrap_or(true) && !compact {
            features |= VIS_BUFFER;
        }
        for (asked, feature) in [
            (request.occlusion_maps, OCCLUSION_MAPS),
            (request.parallax, PARALLAX),
            (request.anisotropy, ANISOTROPY),
            (request.decal_maps, DECAL_MAPS),
            (request.eyes, EYES),
            (request.layer_blend, LAYER_BLEND),
            (request.skin_maps, SKIN_MAPS),
            (request.vertex_tangents, VERTEX_TANGENTS),
            (request.wrinkles, WRINKLES),
            (request.tsr_sharpening, TSR_RCAS),
        ] {
            if asked.unwrap_or(true) {
                features |= feature;
            }
        }
        // Smooth glass bends the image with one tap. These blur it behind rough glass.
        let taps = if features & REFRACTION == 0 {
            0.
        } else if offline {
            16.
        } else {
            8.
        };
        let ao_low = !offline && (compact || request.ambient_occlusion_quality == Some(AoQuality::Low));
        let (slices, steps, reach) = if offline {
            (6., 6., 0.2)
        } else if ao_low {
            (2., 3., 0.12)
        } else {
            (3., 4., 0.18)
        };
        let bloom = offline || request.bloom.unwrap_or(true);
        let motion_blur = !offline && request.motion_blur.unwrap_or(true);
        let depth_of_field = !offline && request.depth_of_field.unwrap_or(true);
        let radius = if features & AMBIENT_OCCLUSION != 0 { 1.1 } else { 0. };
        let mut cascades = crate::cascades::Plan::new(compact, offline, features & SHADOW_CASCADES != 0, features & SOFT_SHADOWS != 0);
        // The outer layer uses the existing distant depth array. Keep the
        // profile's texel budget, refresh schedule, filters and near detail.
        if !offline && cascades.distant > 0 {
            if let Some(wide) = request.outer_sun_cascade {
                cascades.distant = if wide { crate::cascades::DISTANT } else { 1 };
            }
        }
        cascades.detail = features & SUN_DETAIL != 0;
        Self {
            extended_light_grid: compact && features & LIGHT_CLUSTERS != 0 && request.extended_light_grid == Some(true),
            distant_caster_lod: !offline && cascades.distant > 0 && request.distant_caster_lod == Some(true),
            cascades,
            features,
            anti_aliasing: if offline { AntiAliasing::Off } else { AntiAliasing::Tsr },
            refraction: [taps, 0.005, 0.25, 0.75],
            offline,
            mesh,
            mesh_visits,
            mesh_lamp_visits,
            proxy_lamp_visits,
            compact,
            ao_low,
            bloom,
            motion_blur,
            depth_of_field,
            occlusion: [radius, 1., slices, steps],
            occlusion_range: [80., 112., (reach * height).max(8.), glossy],
        }
    }
    /// Apply the display preference after the per-draw shading overrides.
    /// Offline film samples retain their own subpixel offsets and integration.
    pub fn with_anti_aliasing(mut self, mode: AntiAliasing) -> Self {
        if !self.offline {
            self.anti_aliasing = mode;
            if !mode.temporal() {
                self.features &= !TSR_RCAS;
            }
            if mode == AntiAliasing::Fxaa {
                self.features |= FXAA;
            }
        }
        self
    }
    pub fn has(&self, feature: u32) -> bool {
        self.features & feature != 0
    }
    /// Blocker and comparison taps of the soft local filter, the sun's counts.
    pub fn local_taps(&self) -> [u32; 2] {
        let [search, filter] = self.cascades.taps;
        [search.max(8), filter.max(12)]
    }
    /// Depth taps traced per half-resolution texel.
    pub fn occlusion_taps(&self) -> u32 {
        if self.has(AMBIENT_OCCLUSION) {
            (self.occlusion[2] * self.occlusion[3]) as u32 * 2
        } else {
            0
        }
    }
    pub fn report(&self) -> Value {
        json!({"ambientOcclusion":{"enabled":self.has(AMBIENT_OCCLUSION),"method":"horizon",
            "quality":if self.offline{"film"}else if self.ao_low{"low"}else{"high"},
            "radiusM":self.occlusion[0],"strength":self.occlusion[1],"slices":self.occlusion[2],
            "stepsPerSide":self.occlusion[3],"depthTaps":self.occlusion_taps(),
            "fadeM":[self.occlusion_range[0],self.occlusion_range[1]],"maxFootprintPx":self.occlusion_range[2],
            "resolution":if self.offline{"full"}else{"half"},"appliesTo":"ambient share of each opaque pixel"},
            "refraction":{"enabled":self.has(REFRACTION),"sceneTaps":self.refraction[0],
            "minThicknessM":self.refraction[1],"maxThicknessM":self.refraction[3],
            "maxBlurFrameHeights":self.refraction[2],"appliesTo":"glass family surfaces over the opaque scene"},
            "strands":{"enabled":self.has(STRANDS),"minimumPx":crate::visual::STRAND_PIXELS,"fadeFrames":crate::visual::STRAND_FADE,
                "appliesTo":"hair imported with groom, once it is wide enough on screen"},
            "subsurface":{"enabled":self.has(SUBSURFACE),"method":"normalized diffusion","taps":art::visual::skin::TAPS,
            "shapeMm":art::visual::skin::SHAPE.map(|d|d*1e3),"startsAtPx":crate::skin::NEAR[0],"fullAtPx":crate::skin::NEAR[1],
            "maxRadiusPx":crate::skin::LIMIT,"appliesTo":"diffuse light on skin family surfaces near the camera"},
            "meshTracing":{"requested":self.has(MESH_TRACING),"probeVisits":self.mesh_visits,"reflectionReachM":self.mesh[0],
            "reflectionRoughness":[self.mesh[1],self.mesh[2]],"reflectionVisits":self.mesh[3],"lampVisits":self.mesh_lamp_visits,
            "glossyPass":{"enabled":self.occlusion_range[3]>0.,"fromRoughness":self.occlusion_range[3],"resolution":"half"},
            "appliesTo":"irradiance probe rays, glossy reflections, and bright proxy-shadowed lamp rays against static opaque models and scenery; box proxies elsewhere"},
            "localSoftShadows":{"enabled":self.has(LOCAL_SOFT),"method":"blocker search and variable disk",
                "blockerTaps":if self.has(LOCAL_SOFT){self.local_taps()[0]}else{0},"comparisonTaps":if self.has(LOCAL_SOFT){self.local_taps()[1]}else if self.compact{1}else{4},
                "maxSearchTexels":16,"appliesTo":"mapped local lights with a source"},
            "areaLights":{"enabled":self.has(AREA_LIGHTS),"diffuse":"exact polygon and line irradiance clipped to the surface's horizon",
                "specular":"linearly transformed cosines fitted to the engine's lobe; spheres keep a representative point","appliesTo":"rect and tube sources; points at their centre when off"},
            "localShadowMaps":{"enabled":self.has(LOCAL_MAPS),"appliesTo":"lights with shadow map; proxies when off"},
            "lightProfiles":{"enabled":self.has(LIGHT_PROFILES),"taps":if self.has(LIGHT_PROFILES){1}else{0},
                "appliesTo":"spot lights with a photometric or projected profile; the plain cone when off"},
            "extendedLightGrid":{"enabled":self.extended_light_grid,
                "appliesTo":"compact local lights across three levels with height slices"},
            "distantCasterLod":{"enabled":self.distant_caster_lod,
                "appliesTo":"opaque conventional geometry on distant sun layers during play"},
            "sunDetail":{"enabled":self.has(SUN_DETAIL),"widthM":crate::cascades::DETAIL_WIDTH,
                "appliesTo":"sunlit surfaces near the camera, inside the detail cascade; the near cascade when off"},
            "visBuffer":{"enabled":self.has(VIS_BUFFER),"method":"lock-free reverse-z compute visibility buffer",
                "maxClusterPx":crate::visbuffer::SW_CLUSTER_MAX_PX,
                "maxTrianglePx":crate::visbuffer::SW_TRI_MAX_PX,
                "maxClusterTriangles":crate::visbuffer::SW_MAX_TRIS,
                "foliageDenseTrianglePx":crate::visbuffer::FOLIAGE_DENSE_TRI_PX,
                "appliesTo":"small and sub-pixel opaque clustered model patches"},
            "occlusionMaps":{"enabled":self.has(OCCLUSION_MAPS),"appliesTo":"indirect light and environment reflections of materials with a relief map"},
            "parallax":self.parallax(),
            "anisotropy":{"enabled":self.has(ANISOTROPY),"lights":["sun","local","environment"],
                "appliesTo":"standard and clearcoat base layers with anisotropy in their relief map"},
            "decalMaps":{"enabled":self.has(DECAL_MAPS)&&self.has(DECALS),"channels":["color","opacity","normal","roughness","metalness","emission"],
                "appliesTo":"decals that name an imported surface"},
            "eyes":{"enabled":self.has(EYES),"appliesTo":"eye family surfaces: cornea refraction, iris depth, limbus and cornea highlight"},
            "layerBlend":{"enabled":self.has(LAYER_BLEND),"channels":["color","normal","roughness","metalness"],
                "appliesTo":"materials with a second layer, placed by their relief map's mask and height"},
            "skinMaps":{"enabled":self.has(SKIN_MAPS),"channels":["scattering","cavity"],"appliesTo":"skin with a relief map"},
            "wrinkles":{"enabled":self.has(WRINKLES),"maps":["stretched","compressed"],"regions":4,
                "appliesTo":"skin with wrinkle maps, each region as far as its blend shapes stretch or compress it"},
            "vertexTangents":{"enabled":self.has(VERTEX_TANGENTS),"bytesPerVertex":std::mem::size_of::<art::visual::ModelVertex>(),
                "appliesTo":"normal maps and anisotropy of models whose vertices carry a tangent; screen gradients elsewhere"},
            "postProcess":{"bloom":self.bloom,"motionBlur":self.motion_blur,"depthOfField":self.depth_of_field},
            "upscaling":{"mode":self.anti_aliasing.name(),"rcasEnabled":self.anti_aliasing.temporal()&&self.has(TSR_RCAS),
                "jitterPhasesNative":if self.anti_aliasing.temporal(){8}else{1},"jitterPhasesUpscale":if self.anti_aliasing.temporal(){16}else{1},
                "appliesTo":match self.anti_aliasing {
                    AntiAliasing::Tsr => "sub-native spatial resolve with Lanczos-2 / Blackman-Harris reconstruction, dilated velocity disocclusion rejection, and bounded RCAS sharpening",
                    AntiAliasing::Fxaa => "single-frame edge filtering with bilinear upscaling",
                    AntiAliasing::Off if self.offline => "offline film samples bypass the display resolve",
                    AntiAliasing::Off => "bilinear upscaling only when below native resolution",
                }}})
    }
    fn parallax(&self) -> Value {
        let compact = self.compact;
        let (method, steps, shadow) = if !self.has(PARALLAX) {
            ("off", json!(0), 0)
        } else if compact {
            ("offset", json!(1), 0)
        } else {
            ("occlusion", json!([PARALLAX_STEPS[0], PARALLAX_STEPS[1]]), PARALLAX_STEPS[2])
        };
        json!({"enabled":self.has(PARALLAX),"method":method,"steps":steps,"shadowSteps":shadow,"minimumPx":PARALLAX_PIXELS,
            "appliesTo":"materials with a height in their relief map"})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_order_occlusion_cost_and_overrides_only_remove_work() {
        let none = Overrides::default();
        let standard = Quality::new(false, false, &none, 720.);
        let compact = Quality::new(true, false, &none, 480.);
        let film = Quality::new(false, true, &none, 1080.);
        assert!(standard.has(AMBIENT_OCCLUSION) && compact.has(AMBIENT_OCCLUSION));
        assert_eq!(
            (compact.occlusion_taps(), standard.occlusion_taps(), film.occlusion_taps()),
            (12, 24, 72)
        );
        assert!(compact.occlusion_range[2] < standard.occlusion_range[2]);
        let off: Overrides = serde_json::from_value(json!({"ambientOcclusion":false})).unwrap();
        let q = Quality::new(false, false, &off, 720.);
        assert_eq!((q.features, q.occlusion[0], q.occlusion_taps()), (LIGHT_CLUSTERS | SOFT_SHADOWS | SHADOW_CASCADES | REFRACTION | DECALS | SUBSURFACE | STRANDS | MESH_TRACING | LOCAL_SOFT | AREA_LIGHTS | LOCAL_MAPS | LIGHT_PROFILES | SUN_DETAIL | VIS_BUFFER | MATERIAL_DEPTH | TSR_RCAS, 0., 0));
        assert_eq!(q.report()["ambientOcclusion"]["enabled"], false);
        assert_eq!((standard.report()["ambientOcclusion"]["resolution"].as_str(), film.report()["ambientOcclusion"]["resolution"].as_str()), (Some("half"), Some("full")));
        assert!(serde_json::from_value::<Overrides>(json!({"occlusion":1})).is_err());
        let fixed: Overrides = serde_json::from_value(json!({"lightClusters":false})).unwrap();
        let q = Quality::new(false, false, &fixed, 720.);
        assert!(q.has(AMBIENT_OCCLUSION) && !q.has(LIGHT_CLUSTERS));
        assert!(!compact.has(SOFT_SHADOWS) && standard.has(SOFT_SHADOWS));
        let hard: Overrides = serde_json::from_value(json!({"softShadows":false,"shadowCascades":false})).unwrap();
        let q = Quality::new(false, false, &hard, 720.);
        assert_eq!((q.cascades.count(), q.cascades.taps), (2, [0, 0]));
        assert_eq!(standard.cascades.count(), 4);
        assert_eq!((compact.refraction[0], standard.refraction[0], film.refraction[0]), (8., 8., 16.));
        let straight: Overrides = serde_json::from_value(json!({"refraction":false})).unwrap();
        let q = Quality::new(false, false, &straight, 720.);
        assert!(q.has(DECALS) && !Quality::new(true, false, &serde_json::from_value(json!({"decals":false})).unwrap(), 480.).has(DECALS));
        assert!(!q.has(REFRACTION) && q.refraction[0] == 0. && q.report()["refraction"]["enabled"] == false);
        // Skin scatters on screen except on the compact profile, which
        // shades all of it on the surface.
        assert!(standard.has(SUBSURFACE) && film.has(SUBSURFACE) && !compact.has(SUBSURFACE));
        let surface: Overrides = serde_json::from_value(json!({"subsurface":false})).unwrap();
        let q = Quality::new(false, false, &surface, 720.);
        assert!(!q.has(SUBSURFACE) && q.has(REFRACTION) && q.report()["subsurface"]["enabled"] == false);
        assert_eq!(standard.report()["subsurface"]["taps"], 16);
        // Strands likewise: cards alone on the compact profile or on request.
        assert!(standard.has(STRANDS) && film.has(STRANDS) && !compact.has(STRANDS));
        let cards: Overrides = serde_json::from_value(json!({"strands":false})).unwrap();
        let q = Quality::new(false, false, &cards, 720.);
        assert!(!q.has(STRANDS) && q.has(SUBSURFACE) && q.report()["strands"]["enabled"] == false);
        // Traced geometry: on in the standard profile and film, absent from
        // compact, and a draw may switch it off but not on.
        assert!(standard.has(MESH_TRACING) && film.has(MESH_TRACING) && !compact.has(MESH_TRACING));
        assert_eq!((compact.mesh_visits, standard.mesh_visits, film.mesh_visits), (0, 4096, 8192));
        assert_eq!((compact.mesh_lamp_visits, standard.mesh_lamp_visits, film.mesh_lamp_visits), (0, 128, 512));
        assert_eq!((compact.proxy_lamp_visits, standard.proxy_lamp_visits, film.proxy_lamp_visits), (192, 256, 0));
        assert!(film.mesh[0] > standard.mesh[0] && standard.mesh[1] < standard.mesh[2]);
        let boxes: Overrides = serde_json::from_value(json!({"meshTracing":false})).unwrap();
        let q = Quality::new(false, false, &boxes, 720.);
        assert!(!q.has(MESH_TRACING) && q.has(DECALS) && q.mesh == [0.; 4] && q.mesh_visits == 0 && q.mesh_lamp_visits == 0);
        assert_eq!(q.report()["meshTracing"]["requested"], false);
        let forced: Overrides = serde_json::from_value(json!({"meshTracing":true})).unwrap();
        assert!(!Quality::new(true, false, &forced, 480.).has(MESH_TRACING));
        assert_eq!(MESH_TRACING & (AMBIENT_OCCLUSION | LIGHT_CLUSTERS | SOFT_SHADOWS | SHADOW_CASCADES | REFRACTION | DECALS | SUBSURFACE | STRANDS), 0);
        // Local soft shadows follow the sun: standard and film only.
        assert!(standard.has(LOCAL_SOFT) && film.has(LOCAL_SOFT) && !compact.has(LOCAL_SOFT));
        assert_eq!((standard.local_taps(), film.local_taps()), ([8, 12], [16, 24]));
        let off: Overrides = serde_json::from_value(json!({"localSoftShadows":false,"areaLights":false,"localShadowMaps":false,"lightProfiles":false})).unwrap();
        let q = Quality::new(false, false, &off, 720.);
        assert!(!q.has(LOCAL_SOFT) && !q.has(AREA_LIGHTS) && !q.has(LOCAL_MAPS) && !q.has(LIGHT_PROFILES) && q.has(SOFT_SHADOWS));
        assert_eq!(q.report()["lightProfiles"]["taps"], 0);
        assert_eq!(q.report()["localSoftShadows"]["comparisonTaps"], 4);
        assert_eq!(compact.report()["localSoftShadows"]["comparisonTaps"], 1);
        assert!(compact.has(AREA_LIGHTS) && compact.has(LOCAL_MAPS) && compact.has(LIGHT_PROFILES));
        // The detail cascade is on in every profile and follows its switch.
        assert!(standard.cascades.detail && compact.cascades.detail && film.cascades.detail);
        let coarse: Overrides = serde_json::from_value(json!({"sunDetail":false})).unwrap();
        let q = Quality::new(true, false, &coarse, 480.);
        assert!(!q.has(SUN_DETAIL) && !q.cascades.detail && q.report()["sunDetail"]["enabled"] == false);
        // Visibility buffer: on in standard and film, absent from compact,
        // disableable via `visBuffer: false` and never forced on in compact.
        assert!(standard.has(VIS_BUFFER) && film.has(VIS_BUFFER) && !compact.has(VIS_BUFFER));
        assert_eq!(standard.report()["visBuffer"]["enabled"], true);
        assert_eq!(compact.report()["visBuffer"]["enabled"], false);
        let no_vis: Overrides = serde_json::from_value(json!({"visBuffer":false})).unwrap();
        let q = Quality::new(false, false, &no_vis, 720.);
        assert!(!q.has(VIS_BUFFER) && q.features == (standard.features & !VIS_BUFFER));
        assert_eq!(q.report()["visBuffer"]["enabled"], false);
        let forced_vis: Overrides = serde_json::from_value(json!({"visBuffer":true})).unwrap();
        assert!(!Quality::new(true, false, &forced_vis, 480.).has(VIS_BUFFER));
        assert_eq!(VIS_BUFFER & (AMBIENT_OCCLUSION | LIGHT_CLUSTERS | SOFT_SHADOWS | SHADOW_CASCADES | REFRACTION | DECALS | SUBSURFACE | STRANDS | MESH_TRACING | LOCAL_SOFT | AREA_LIGHTS | LOCAL_MAPS | LIGHT_PROFILES | SUN_DETAIL | MATERIAL_DEPTH), 0);
    }
    #[test]
    fn material_depth_is_on_in_every_profile_and_each_part_switches_off_alone() {
        let none = Overrides::default();
        let (standard, compact) = (Quality::new(false, false, &none, 720.), Quality::new(true, false, &none, 480.));
        assert_eq!((standard.features & MATERIAL_DEPTH, compact.features & MATERIAL_DEPTH), (MATERIAL_DEPTH, MATERIAL_DEPTH));
        // The compact profile offsets once instead of searching.
        assert_eq!(standard.report()["parallax"]["method"], "occlusion");
        assert_eq!(standard.report()["parallax"]["steps"], json!([8, 32]));
        assert_eq!((compact.report()["parallax"]["method"].as_str(), compact.report()["parallax"]["shadowSteps"].as_u64()), (Some("offset"), Some(0)));
        for (key, feature) in [("occlusionMaps", OCCLUSION_MAPS), ("parallax", PARALLAX), ("anisotropy", ANISOTROPY), ("decalMaps", DECAL_MAPS), ("eyes", EYES), ("layerBlend", LAYER_BLEND), ("skinMaps", SKIN_MAPS), ("vertexTangents", VERTEX_TANGENTS), ("wrinkles", WRINKLES)] {
            let off: Overrides = serde_json::from_value(json!({key:false})).unwrap();
            let q = Quality::new(false, false, &off, 720.);
            assert_eq!(q.features, standard.features & !feature, "{key}");
            assert_eq!(q.report()[key]["enabled"], false, "{key}");
        }
        // The forward program reads the same bits and steps.
        let shader = include_str!("shaders/main.wgsl");
        for (name, bit) in [("OCCLUSION_MAPS", OCCLUSION_MAPS), ("PARALLAX", PARALLAX), ("ANISOTROPY", ANISOTROPY), ("EYES", EYES), ("LAYER_BLEND", LAYER_BLEND), ("SKIN_MAPS", SKIN_MAPS), ("VERTEX_TANGENTS", VERTEX_TANGENTS), ("WRINKLES", WRINKLES)] {
            assert!(shader.contains(&format!("const SHADE_{name}={bit}u;")), "{name}");
        }
        let [few, many, shadow] = PARALLAX_STEPS;
        assert!(shader.contains(&format!("const PARALLAX_STEPS=vec3f({few}.,{many}.,{shadow}.);")));
        assert!(shader.contains("const PARALLAX_PIXELS=.5;") && PARALLAX_PIXELS == 0.5);
        // Textured decals need decals.
        let plain: Overrides = serde_json::from_value(json!({"decals":false})).unwrap();
        assert_eq!(Quality::new(false, false, &plain, 720.).report()["decalMaps"]["enabled"], false);
    }

    #[test]
    fn display_resolves_are_independent_of_scene_quality_and_film() {
        use AntiAliasing::{Fxaa, Off, Tsr};
        assert_eq!(crate::render::Renderer::ANTI_ALIASING_MODES, AntiAliasing::ALL.map(AntiAliasing::name));
        assert_eq!(AntiAliasing::default(), Tsr);
        for invalid in ["", "Tsr", "fxaa ", "none", "msaa"] {
            assert_eq!(AntiAliasing::parse(invalid), None);
        }
        let screen = include_str!("shaders/screen.wgsl");
        assert!(screen.contains(&format!("const SHADE_FXAA:u32={FXAA}u;")));
        for compact in [true, false] {
            let default = Quality::new(compact, false, &Overrides::default(), 720.);
            let film = Quality::new(compact, true, &Overrides::default(), 720.);
            for mode in [Tsr, Fxaa, Off] {
                assert_eq!(AntiAliasing::parse(mode.name()), Some(mode));
                assert_eq!(film.with_anti_aliasing(mode), film);
                let q = default.with_anti_aliasing(mode);
                assert_eq!(q.has(TSR_RCAS), mode == Tsr);
                assert_eq!(q.has(FXAA), mode == Fxaa);
                assert_eq!(q.features & !(TSR_RCAS | FXAA), default.features & !TSR_RCAS);
                let up = &q.report()["upscaling"];
                assert_eq!(up["mode"], mode.name());
                assert_eq!(up["rcasEnabled"], mode == Tsr);
                assert_eq!(up["jitterPhasesUpscale"], if mode == Tsr { 16 } else { 1 });
                assert_eq!(up["jitterPhasesNative"], if mode == Tsr { 8 } else { 1 });
            }
        }
    }

    #[test]
    fn tsr_quality_telemetry_jitter_phases_and_rcas_bounds() {
        let screen = include_str!("shaders/screen.wgsl");
        assert!(screen.contains(&format!("const SHADE_TSR_RCAS:u32={TSR_RCAS}u;")));
        assert_eq!(TSR_RCAS & (AMBIENT_OCCLUSION | VIS_BUFFER | MATERIAL_DEPTH), 0);

        // Halton jitter phases: 16 phases for upscaling (< 0.95), 8 phases at native (>= 0.95).
        assert_eq!(tsr_jitter_phases(0.50), 16);
        assert_eq!(tsr_jitter_phases(0.75), 16);
        assert_eq!(tsr_jitter_phases(0.94), 16);
        assert_eq!(tsr_jitter_phases(0.95), 8);
        assert_eq!(tsr_jitter_phases(1.00), 8);

        // RCAS sharpening: strictly zero at scale >= 0.99, debug, neutral/linear bypass, or disabled.
        assert_eq!(tsr_rcas_gain(1.0, true, 0, 0.0), 0.0);
        assert_eq!(tsr_rcas_gain(0.99, true, 0, 0.0), 0.0);
        assert_eq!(tsr_rcas_gain(0.50, false, 0, 0.0), 0.0);
        assert_eq!(tsr_rcas_gain(0.50, true, 1, 0.0), 0.0);
        assert_eq!(tsr_rcas_gain(0.50, true, 0, 1.0), 0.0);
        assert_eq!(tsr_rcas_gain(0.50, true, 0, 2.0), 0.0);
        let g75 = tsr_rcas_gain(0.75, true, 0, 0.0);
        let g50 = tsr_rcas_gain(0.50, true, 0, 0.0);
        assert!(g75 > 0.1 && g50 > g75 && g50 <= 0.55);

        let standard = Quality::new(false, false, &Overrides::default(), 720.);
        let film = Quality::new(false, true, &Overrides::default(), 1080.);
        assert_eq!(standard.report()["upscaling"]["mode"], "tsr");
        assert_eq!(standard.report()["upscaling"]["rcasEnabled"], true);
        assert_eq!(film.report()["upscaling"]["mode"], "off");
        assert_eq!(film.report()["upscaling"]["rcasEnabled"], false);

        let no_rcas: Overrides = serde_json::from_value(json!({"tsrSharpening":false})).unwrap();
        let q = Quality::new(false, false, &no_rcas, 720.);
        assert!(!q.has(TSR_RCAS) && q.features == (standard.features & !TSR_RCAS));
        assert_eq!(q.report()["upscaling"]["rcasEnabled"], false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tsr_upscaling_gpu_preserves_thin_lines_rejects_disocclusion_and_isolates_viewmodel() {
        use crate::gpu::{self, Image, HDR};
        use crate::lighting::Frame;
        use wgpu as w;

        fn wait<T>(d: Option<&w::Device>, fut: impl std::future::Future<Output = T>) -> T {
            let mut fut = std::pin::pin!(fut);
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            loop {
                if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                    return v;
                }
                if let Some(d) = d {
                    let _ = d.poll(w::PollType::Poll);
                }
                std::thread::yield_now();
            }
        }
        fn halton(n: u32) -> [f32; 2] {
            let rad = |base: u32| {
                let mut num = n;
                let mut v = 0.0f32;
                let mut denom = 1.0f32;
                while num > 0 {
                    denom *= base as f32;
                    v += (num % base) as f32 / denom;
                    num /= base;
                }
                v - 0.5
            };
            [rad(2), rad(3)]
        }
        fn pack_rgba16f(pixels: &[[f32; 4]]) -> Vec<u8> {
            let mut out = Vec::with_capacity(pixels.len() * 8);
            for p in pixels {
                for &v in p {
                    out.extend_from_slice(&half::f16::from_f32(v).to_le_bytes());
                }
            }
            out
        }
        fn write_hdr(q: &w::Queue, img: &Image, pixels: &[[f32; 4]]) {
            let raw = pack_rgba16f(pixels);
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &img.texture,
                    mip_level: 0,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                &raw,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(img.width * 8),
                    rows_per_image: Some(img.height),
                },
                w::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 },
            );
        }
        fn read_hdr(d: &w::Device, q: &w::Queue, img: &Image) -> Vec<[f32; 4]> {
            let pitch = (img.width * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
            let staging = gpu::empty(d, "tsr readback", w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, (pitch * img.height) as usize);
            let mut enc = d.create_command_encoder(&Default::default());
            enc.copy_texture_to_buffer(
                w::TexelCopyTextureInfo {
                    texture: &img.texture,
                    mip_level: 0,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                w::TexelCopyBufferInfo {
                    buffer: &staging,
                    layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None },
                },
                w::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 },
            );
            q.submit([enc.finish()]);
            let slice = staging.slice(..);
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let flag = done.clone();
            slice.map_async(w::MapMode::Read, move |r| {
                r.unwrap();
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = d.poll(w::PollType::Poll);
                std::thread::yield_now();
            }
            let data = slice.get_mapped_range().unwrap();
            let mut out = Vec::with_capacity((img.width * img.height) as usize);
            for row in data.chunks_exact(pitch as usize) {
                for px in row[..(img.width * 8) as usize].chunks_exact(8) {
                    let h = |i: usize| half::f16::from_le_bytes([px[i], px[i + 1]]).to_f32();
                    out.push([h(0), h(2), h(4), h(6)]);
                }
            }
            drop(data);
            staging.unmap();
            out
        }

        let Some((d, q)) = crate::test_card::open(|a| a.limits()) else { return };

        let module = gpu::shader_f16(&d, "tsr test image formation", &gpu::shader_source::image_formation(), false);
        let temporal = crate::temporal::Temporal::new(&d, &module);
        let present_pipe = gpu::screen(&d, &module, "present", HDR);
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            label: Some("tsr linear"),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let exposure = gpu::empty(&d, "tsr exposure", w::BufferUsages::STORAGE, 272);
        let uniform = gpu::empty(&d, "tsr frame", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>());

        // Spatial AA has no prior frame or motion bindings. Off must be an
        // exact copy at native size, FXAA must soften a jagged diagonal, and
        // neither may interpolate the signed viewmodel depth at half scale.
        {
            let pipe = gpu::screen(&d, &module, "spatial_resolve", HDR);
            let src = Image::with_usage(&d, "spatial in", 32, 32, HDR, w::TextureUsages::COPY_DST);
            let src_pixels: Vec<_> = (0..1024).map(|i| {
                if i % 32 < i / 32 { [0.125, 0.125, 0.125, -0.25] } else { [2., 2., 2., 16.] }
            }).collect();
            write_hdr(&q, &src, &src_pixels);
            let bg = gpu::group(&d, &pipe, &[
                gpu::buf(0, &uniform), gpu::tex(1, &src.view), gpu::sample(4, &sampler),
            ]);
            let run = |n: u32, mode: AntiAliasing| {
                let dst = Image::new(&d, "spatial out", n, n, HDR);
                let f = Frame {
                    screen: art::vec4(32., 32., n as f32, n as f32),
                    shading: [Quality::new(false, false, &Overrides::default(), 32.).with_anti_aliasing(mode).features, 0, 0, 0],
                    ..Default::default()
                };
                q.write_buffer(&uniform, 0, bytemuck::bytes_of(&f));
                let mut enc = d.create_command_encoder(&Default::default());
                gpu::quad(&mut enc, "spatial step", &pipe, &bg, &dst.view, None);
                q.submit([enc.finish()]);
                read_hdr(&d, &q, &dst)
            };
            let off = run(32, AntiAliasing::Off);
            assert_eq!(off, src_pixels);
            for n in [32usize, 64] {
                let raw = run(n as u32, AntiAliasing::Off);
                let filtered = run(n as u32, AntiAliasing::Fxaa);
                let mut changed = 0;
                for (i, (a, b)) in raw.iter().zip(&filtered).enumerate() {
                    let (x, y) = (i % n, i / n);
                    let source = src_pixels[(y * 32 / n) * 32 + x * 32 / n];
                    assert_eq!((a[3], b[3]), (source[3], source[3]));
                    assert!((0.124..=2.001).contains(&b[0]));
                    if x.abs_diff(y) > 8 { assert_eq!(*b, source); }
                    changed += usize::from((a[0] - b[0]).abs() > 0.01);
                }
                assert!(changed >= 20, "FXAA must filter the staircase at {n}px, changed {changed} pixels");
                eprintln!("spatial resolve on {}: {n}px, {changed} filtered pixels", d.adapter_info().name);
            }
        }

        // Helper to run N frames of temporal resolve for a given (in_dim, out_dim).
        let run_temporal = |in_w: u32, in_h: u32, out_w: u32, out_h: u32, frames: &[(Frame, Vec<[f32; 4]>, Vec<[f32; 4]>)]| -> Vec<[f32; 4]> {
            let color = Image::with_usage(&d, "tsr in", in_w, in_h, HDR, w::TextureUsages::COPY_DST);
            let motion = Image::with_usage(&d, "tsr mv", in_w, in_h, HDR, w::TextureUsages::COPY_DST);
            let hist = [
                Image::new(&d, "tsr h0", out_w, out_h, HDR),
                Image::new(&d, "tsr h1", out_w, out_h, HDR),
            ];
            let bg = std::array::from_fn::<_, 2, _>(|i| {
                gpu::group(&d, &temporal, &[
                    gpu::buf(0, &uniform),
                    gpu::tex(1, &color.view),
                    gpu::tex(2, &motion.view),
                    gpu::sample(4, &sampler),
                    gpu::tex(5, &hist[1 - i].view),
                    gpu::buf(15, &exposure),
                ])
            });
            let mut last_idx = 0usize;
            for (step, (frame, img_px, mv_px)) in frames.iter().enumerate() {
                let frame = &Frame { grade: art::vec4(0., 1., 0., 0.), ..*frame };
                let idx = step % 2;
                last_idx = idx;
                q.write_buffer(&uniform, 0, bytemuck::bytes_of(frame));
                write_hdr(&q, &color, img_px);
                write_hdr(&q, &motion, mv_px);
                let mut enc = d.create_command_encoder(&Default::default());
                gpu::quad(&mut enc, "tsr step", temporal.of(frame.lens.w, true), &bg[idx], &hist[idx].view, None);
                q.submit([enc.finish()]);
            }
            read_hdr(&d, &q, &hist[last_idx])
        };

        // 1. Sub-pixel thin bright vertical line preservation at scale = 0.5 (32x32 -> 64x64)
        //    across all 16 Halton(2, 3) jitter phases: crisp peak, clean background, zero NaNs/ringing.
        let (in_w, in_h, out_w, out_h) = (32u32, 32u32, 64u32, 64u32);
        let line_u = 32.5 / out_w as f32;
        let mut thin_frames = Vec::new();
        let mut prev_j = [0.0f32; 2];
        let phases = tsr_jitter_phases(0.5);
        assert_eq!(phases, 16);
        for p in 0..phases {
            let h = halton((p % phases) + 1);
            let jx = h[0] * 2.0 / in_w as f32;
            let jy = h[1] * 2.0 / in_h as f32;
            let in_line_x = line_u * in_w as f32 + h[0];
            let mut img = vec![[0.05, 0.05, 0.05, 5.0]; (in_w * in_h) as usize];
            for y in 0..in_h {
                for x in 0..in_w {
                    let dist = ((x as f32 + 0.5) - in_line_x).abs();
                    if dist < 0.5 {
                        img[(y * in_w + x) as usize] = [2.4, 2.4, 2.4, 5.0];
                    }
                }
            }
            // Static geometry motion vector between jittered clip and previous jittered clip.
            let mv = vec![[(jx - prev_j[0]) * 0.5, -(jy - prev_j[1]) * 0.5, 0.0, 0.0]; (in_w * in_h) as usize];
            let frame = Frame {
                screen: art::vec4(in_w as f32, in_h as f32, out_w as f32, out_h as f32),
                lens: art::vec4(100.0, jx, jy, 0.5),
                settings: [0, u32::from(p == 0), 0, 0],
                aux: art::vec4(0.0, 0.0, prev_j[0], prev_j[1]),
                ..Default::default()
            };
            prev_j = [jx, jy];
            thin_frames.push((frame, img, mv));
        }
        let thin_out = run_temporal(in_w, in_h, out_w, out_h, &thin_frames);
        for px in &thin_out {
            assert!(px[0].is_finite() && px[1].is_finite() && px[2].is_finite(), "non-finite TSR output: {px:?}");
            assert!(px[0] >= 0.0 && px[1] >= 0.0 && px[2] >= 0.0, "negative ringing in TSR output: {px:?}");
        }
        let row32 = 32 * out_w as usize;
        let peak_line = thin_out[row32 + 31][0].max(thin_out[row32 + 32][0]).max(thin_out[row32 + 33][0]);
        let bg_far = thin_out[row32 + 20][0];
        assert!(peak_line > 1.2, "TSR at 0.5x must preserve thin line brightness (got {peak_line})");
        assert!(bg_far < 0.10 && bg_far >= 0.04, "TSR background must stay clean without ringing (got {bg_far})");

        // 2. Immediate disocclusion rejection (zero ghosting on sudden background reveal) at 0.5x and 1.0x.
        for (scale, iw, ih) in [(0.5f32, 32u32, 32u32), (1.0f32, 64u32, 64u32)] {
            let fg_img = vec![[4.0, 0.05, 0.05, 2.0]; (iw * ih) as usize];
            let bg_img = vec![[0.05, 0.1, 1.2, 15.0]; (iw * ih) as usize];
            let mv = vec![[0.0; 4]; (iw * ih) as usize];
            let f0 = Frame {
                screen: art::vec4(iw as f32, ih as f32, out_w as f32, out_h as f32),
                lens: art::vec4(100.0, 0.0, 0.0, scale),
                settings: [0, 1, 0, 0],
                ..Default::default()
            };
            let f1 = Frame {
                screen: art::vec4(iw as f32, ih as f32, out_w as f32, out_h as f32),
                lens: art::vec4(100.0, 0.0, 0.0, scale),
                settings: [0, 0, 0, 0],
                ..Default::default()
            };
            let disocc = run_temporal(iw, ih, out_w, out_h, &[(f0, fg_img, mv.clone()), (f1, bg_img, mv)]);
            let center = disocc[(32 * out_w + 32) as usize];
            assert!(center[0] < 0.12 && center[2] > 1.0, "scale={scale} ghosted foreground after reveal: {center:?}");
        }

        // 3. Viewmodel / world boundary isolation (exact_w < 0 vs exact_w > 0) at 0.5x and 1.0x.
        for (scale, iw, ih) in [(0.5f32, 32u32, 32u32), (1.0f32, 64u32, 64u32)] {
            let mut img = vec![[0.0; 4]; (iw * ih) as usize];
            let half_x = iw / 2;
            for y in 0..ih {
                for x in 0..iw {
                    img[(y * iw + x) as usize] = if x < half_x {
                        [0.05, 3.0, 0.05, -0.6] // viewmodel (negative distance tag)
                    } else {
                        [3.0, 0.05, 0.05, 12.0] // world (positive distance)
                    };
                }
            }
            let mv = vec![[0.0; 4]; (iw * ih) as usize];
            let jx = 0.25 / iw as f32;
            let f0 = Frame {
                screen: art::vec4(iw as f32, ih as f32, out_w as f32, out_h as f32),
                lens: art::vec4(100.0, 0.0, 0.0, scale),
                settings: [0, 1, 0, 0],
                ..Default::default()
            };
            let f1 = Frame {
                screen: art::vec4(iw as f32, ih as f32, out_w as f32, out_h as f32),
                lens: art::vec4(100.0, jx, 0.0, scale),
                settings: [0, 0, 0, 0],
                ..Default::default()
            };
            let vm_out = run_temporal(iw, ih, out_w, out_h, &[(f0, img.clone(), mv.clone()), (f1, img, mv)]);
            let left_vm = vm_out[(32 * out_w + 28) as usize];
            let right_world = vm_out[(32 * out_w + 35) as usize];
            assert!(left_vm[3] < 0.0 && left_vm[1] > 2.5 && left_vm[0] < 0.2, "scale={scale} viewmodel contaminated: {left_vm:?}");
            assert!(right_world[3] > 0.0 && right_world[0] > 2.5 && right_world[1] < 0.2, "scale={scale} world contaminated: {right_world:?}");
        }

        // 4. Present RCAS: gentle sharpening at scale = 0.5 (Film), strictly zero at scale = 1.0 or Neutral/Linear bypass.
        let dummy1 = Image::new(&d, "dummy1", 1, 1, HDR);
        let mut exp_init = [0u32; 68];
        exp_init[64] = 1.0f32.to_bits();
        let exposure_buf = gpu::upload(&d, "exp", w::BufferUsages::STORAGE, &exp_init);
        let src_tex = Image::with_usage(&d, "rcas src", 32, 32, HDR, w::TextureUsages::COPY_DST);
        let dst_tex = Image::new(&d, "rcas dst", 32, 32, HDR);
        let mut edge_px = vec![[0.25, 0.25, 0.25, 5.0]; 32 * 32];
        for y in 0..32usize {
            for x in 16..32usize {
                edge_px[y * 32 + x] = [0.45, 0.45, 0.45, 5.0];
            }
        }
        write_hdr(&q, &src_tex, &edge_px);
        let pres_bg = gpu::group(&d, &present_pipe, &[
            gpu::buf(0, &uniform),
            gpu::tex(1, &src_tex.view),
            gpu::sample(4, &sampler),
            gpu::tex(6, &dummy1.view),
            gpu::tex(10, &dummy1.view),
            gpu::buf(15, &exposure_buf),
            gpu::tex(19, &dummy1.view),
            gpu::tex(20, &dummy1.view),
        ]);
        let run_present = |scale: f32, features: u32, curve: world::grading::Curve| -> Vec<[f32; 4]> {
            let grade = world::grading::Grade {
                curve,
                bloom: 0.0,
                sharpen: 0.0,
                grain: 0.0,
                vignette: 0.0,
                ..Default::default()
            };
            let frame = Frame {
                display: grade.compile().params,
                grade: art::vec4(0.0, 1.0, 0.0, 0.0),
                screen: art::vec4((32.0 * scale).round(), (32.0 * scale).round(), 32.0, 32.0),
                lens: art::vec4(100.0, 0.0, 0.0, scale),
                grid_params: art::vec4(0.0, 0.0, 0.0, 1.0),
                shading: [features, 0, 0, 0],
                ..Default::default()
            };
            q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
            let mut enc = d.create_command_encoder(&Default::default());
            gpu::quad(&mut enc, "rcas present", &present_pipe, &pres_bg, &dst_tex.view, None);
            q.submit([enc.finish()]);
            read_hdr(&d, &q, &dst_tex)
        };
        let film_off = run_present(0.5, 0, world::grading::Curve::Film);
        let film_rcas = run_present(0.5, TSR_RCAS, world::grading::Curve::Film);
        let contrast_off = (film_off[16 * 32 + 16][0] - film_off[16 * 32 + 15][0]).abs();
        let contrast_rcas = (film_rcas[16 * 32 + 16][0] - film_rcas[16 * 32 + 15][0]).abs();
        assert!(contrast_rcas > contrast_off + 0.005, "RCAS at 0.5x Film must boost edge contrast: off={contrast_off}, rcas={contrast_rcas}");
        for px in &film_rcas {
            assert!(px[0].is_finite() && px[0] >= 0.0);
        }
        // Native scale = 1.0, Neutral bypass, and Linear bypass must have strictly ZERO RCAS delta.
        assert_eq!(run_present(1.0, TSR_RCAS, world::grading::Curve::Film), run_present(1.0, 0, world::grading::Curve::Film));
        assert_eq!(run_present(0.5, TSR_RCAS, world::grading::Curve::Neutral), run_present(0.5, 0, world::grading::Curve::Neutral));
        assert_eq!(run_present(0.5, TSR_RCAS, world::grading::Curve::Linear), run_present(0.5, 0, world::grading::Curve::Linear));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "occlusion_tests.rs"]
mod occlusion_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "temporal_tests.rs"]
mod temporal_tests;
