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
    pub light_clusters: Option<bool>,
    pub soft_shadows: Option<bool>,
    pub shadow_cascades: Option<bool>,
    pub refraction: Option<bool>,
    pub decals: Option<bool>,
    pub subsurface: Option<bool>,
    pub strands: Option<bool>,
    pub mesh_tracing: Option<bool>,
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quality {
    pub features: u32,
    /// World radius in metres, strength, slices, steps per side.
    pub occlusion: [f32; 4],
    /// Fade start and end in metres, largest footprint in internal pixels.
    pub occlusion_range: [f32; 4],
    pub cascades: crate::cascades::Plan,
    /// Scene taps per glass pixel, smallest thickness in metres, largest
    /// blur radius as a fraction of the frame height, largest thickness.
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
        ] {
            if asked.unwrap_or(true) {
                features |= feature;
            }
        }
        // One tap bends the image. More taps blur it behind rough glass.
        let taps = if features & REFRACTION == 0 {
            0.
        } else if offline {
            16.
        } else if compact {
            1.
        } else {
            6.
        };
        let (slices, steps, reach) = if offline {
            (6., 6., 0.2)
        } else if compact {
            (2., 3., 0.12)
        } else {
            (3., 4., 0.18)
        };
        let radius = if features & AMBIENT_OCCLUSION != 0 { 1.1 } else { 0. };
        let mut cascades = crate::cascades::Plan::new(compact, offline, features & SHADOW_CASCADES != 0, features & SOFT_SHADOWS != 0);
        cascades.detail = features & SUN_DETAIL != 0;
        Self {
            cascades,
            features,
            refraction: [taps, 0.005, 0.03, 0.75],
            offline,
            mesh,
            mesh_visits,
            mesh_lamp_visits,
            proxy_lamp_visits,
            compact,
            occlusion: [radius, 1., slices, steps],
            occlusion_range: [80., 112., (reach * height).max(8.), 0.],
        }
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
            "appliesTo":"irradiance probe rays, glossy reflections, and bright proxy-shadowed lamp rays against static opaque models and scenery; box proxies elsewhere"},
            "localSoftShadows":{"enabled":self.has(LOCAL_SOFT),"method":"blocker search and variable disk",
                "blockerTaps":if self.has(LOCAL_SOFT){self.local_taps()[0]}else{0},"comparisonTaps":if self.has(LOCAL_SOFT){self.local_taps()[1]}else if self.compact{1}else{4},
                "maxSearchTexels":16,"appliesTo":"mapped local lights with a source"},
            "areaLights":{"enabled":self.has(AREA_LIGHTS),"diffuse":"exact polygon and line irradiance clipped to the surface's horizon",
                "specular":"linearly transformed cosines fitted to the engine's lobe; spheres keep a representative point","appliesTo":"rect and tube sources; points at their centre when off"},
            "localShadowMaps":{"enabled":self.has(LOCAL_MAPS),"appliesTo":"lights with shadow map; proxies when off"},
            "lightProfiles":{"enabled":self.has(LIGHT_PROFILES),"taps":if self.has(LIGHT_PROFILES){1}else{0},
                "appliesTo":"spot lights with a photometric or projected profile; the plain cone when off"},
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
                "appliesTo":"normal maps and anisotropy of models whose vertices carry a tangent; screen gradients elsewhere"}})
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
        assert_eq!((q.features, q.occlusion[0], q.occlusion_taps()), (LIGHT_CLUSTERS | SOFT_SHADOWS | SHADOW_CASCADES | REFRACTION | DECALS | SUBSURFACE | STRANDS | MESH_TRACING | LOCAL_SOFT | AREA_LIGHTS | LOCAL_MAPS | LIGHT_PROFILES | SUN_DETAIL | VIS_BUFFER | MATERIAL_DEPTH, 0., 0));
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
        assert_eq!((compact.refraction[0], standard.refraction[0], film.refraction[0]), (1., 6., 16.));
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
}
