//! Player- and agent-configurable graphics scalability settings.
//!
//! All controls live on the host/presentation side and never reach simulation
//! state, saves or recordings. Every group defaults to `Auto`, which preserves
//! the active quality tier and automatic resolution/relief behavior verbatim.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const QUALITY_MODES: [&str; 6] = ["auto", "mobile", "compact", "standard", "high", "ultra"];
pub const LEVEL_MODES: [&str; 4] = ["auto", "low", "medium", "high"];
pub const AO_MODES: [&str; 4] = ["auto", "off", "low", "high"];
pub const TOGGLE_MODES: [&str; 3] = ["auto", "off", "on"];
pub const VSYNC_MODES: [&str; 3] = ["on", "adaptive", "off"];

/// An explicit zero disables the pool. Corrupt preferences must never do that.
pub fn parse_shadow_cache(value: &Value) -> Result<Option<u32>, &'static str> {
    match value {
        Value::String(s) if s == "auto" => Ok(None),
        Value::String(s)
            if (s == "0" || (s.starts_with(|c: char| c.is_ascii_digit() && c != '0') && s.bytes().all(|b| b.is_ascii_digit()))) =>
        {
            s.parse::<u32>()
                .map(Some)
                .map_err(|_| "Expected shadow cache auto or a whole MiB value")
        }
        Value::Number(n) => n
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .map(Some)
            .ok_or("Expected shadow cache auto or a whole MiB value"),
        _ => Err("Expected shadow cache auto or a whole MiB value"),
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    #[default]
    Auto,
    Low,
    Medium,
    High,
}

impl Level {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AoLevel {
    #[default]
    Auto,
    Off,
    Low,
    High,
}

impl AoLevel {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
            Self::Low => "low",
            Self::High => "high",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "off" => Some(Self::Off),
            "low" => Some(Self::Low),
            "high" => Some(Self::High),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Toggle {
    #[default]
    Auto,
    Off,
    On,
}

impl Toggle {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
            Self::On => "on",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "off" => Some(Self::Off),
            "on" => Some(Self::On),
            _ => None,
        }
    }
    pub fn as_bool(self) -> Option<bool> {
        match self {
            Self::Auto => None,
            Self::Off => Some(false),
            Self::On => Some(true),
        }
    }
}

/// Swapchain vertical sync preference on desktop surfaces.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Vsync {
    #[default]
    On,
    Adaptive,
    Off,
}

impl Vsync {
    pub const fn name(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Adaptive => "adaptive",
            Self::Off => "off",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "on" => Some(Self::On),
            "adaptive" => Some(Self::Adaptive),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
    /// Supported VSync choices for the surface's reported present modes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn supported(present_modes: &[wgpu::PresentMode]) -> Vec<&'static str> {
        let mut out = vec!["on"];
        if present_modes.contains(&wgpu::PresentMode::FifoRelaxed) {
            out.push("adaptive");
        }
        if present_modes.contains(&wgpu::PresentMode::Immediate)
            || present_modes.contains(&wgpu::PresentMode::Mailbox)
        {
            out.push("off");
        }
        out
    }
    /// Map a VSync choice to a concrete wgpu present mode supported by the surface.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn resolve(self, present_modes: &[wgpu::PresentMode]) -> Option<wgpu::PresentMode> {
        match self {
            Self::On => Some(wgpu::PresentMode::Fifo),
            Self::Adaptive => present_modes
                .contains(&wgpu::PresentMode::FifoRelaxed)
                .then_some(wgpu::PresentMode::FifoRelaxed),
            Self::Off => {
                if present_modes.contains(&wgpu::PresentMode::Immediate) {
                    Some(wgpu::PresentMode::Immediate)
                } else if present_modes.contains(&wgpu::PresentMode::Mailbox) {
                    Some(wgpu::PresentMode::Mailbox)
                } else {
                    None
                }
            }
        }
    }
}

/// Resolved per-frame renderer overrides produced by [`GraphicsSettings::compile`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompiledGraphics {
    /// JSON object suitable for the renderer draw option `shading`.
    pub shading: Option<Value>,
    /// Clustered LOD pixel-error multiplier (`>= 1.0`). `None` uses `1.0`.
    pub cluster_error_scale: Option<f32>,
}

/// Independent, opt-in per-category graphics tuning. Every field defaults to
/// `Auto`, deferring to the active quality tier and automatic resolution/relief.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphicsSettings {
    pub shadows: Level,
    pub ambient_occlusion: AoLevel,
    pub reflections: Level,
    pub geometry: Level,
    pub surface_detail: Level,
    pub post_process: Level,
    pub bloom: Toggle,
    pub motion_blur: Toggle,
    pub depth_of_field: Toggle,
    pub outer_sun_cascade: Toggle,
    pub distant_caster_lod: Toggle,
    pub extended_light_grid: Toggle,
    pub tsr_sharpening: Toggle,
}

impl GraphicsSettings {
    /// True when no group has a player/session override.
    pub fn is_auto(&self) -> bool {
        *self == Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Parse a single JSON patch object and apply all fields atomically.
    /// Supports `{ "reset": true }` alongside any group keys.
    pub fn apply_patch(&mut self, patch: &Value) -> Result<(), String> {
        let Some(obj) = patch.as_object() else {
            return Err("Expected a graphics settings object".into());
        };
        let mut next = *self;
        if let Some(reset) = obj.get("reset") {
            let flag = reset
                .as_bool()
                .ok_or_else(|| "Expected boolean for graphics.reset".to_string())?;
            if flag {
                next.reset();
            }
        }
        let parse_level = |name: &str, v: &Value| -> Result<Level, String> {
            v.as_str()
                .and_then(Level::parse)
                .ok_or_else(|| format!("Expected {name} to be auto, low, medium or high"))
        };
        let parse_ao = |v: &Value| -> Result<AoLevel, String> {
            v.as_str()
                .and_then(AoLevel::parse)
                .ok_or_else(|| "Expected ambientOcclusion to be auto, off, low or high".to_string())
        };
        let parse_toggle = |name: &str, v: &Value| -> Result<Toggle, String> {
            match v {
                Value::Bool(b) => Ok(if *b { Toggle::On } else { Toggle::Off }),
                Value::String(s) => Toggle::parse(s)
                    .ok_or_else(|| format!("Expected {name} to be auto, off or on")),
                _ => Err(format!("Expected {name} to be auto, off or on")),
            }
        };
        for (key, value) in obj {
            match key.as_str() {
                "reset" => {}
                "shadows" => next.shadows = parse_level("shadows", value)?,
                "ambientOcclusion" => next.ambient_occlusion = parse_ao(value)?,
                "reflections" => next.reflections = parse_level("reflections", value)?,
                "geometry" => next.geometry = parse_level("geometry", value)?,
                "surfaceDetail" => next.surface_detail = parse_level("surfaceDetail", value)?,
                "postProcess" => next.post_process = parse_level("postProcess", value)?,
                "bloom" => next.bloom = parse_toggle("bloom", value)?,
                "motionBlur" => next.motion_blur = parse_toggle("motionBlur", value)?,
                "depthOfField" => next.depth_of_field = parse_toggle("depthOfField", value)?,
                "outerSunCascade" => next.outer_sun_cascade = parse_toggle("outerSunCascade", value)?,
                "distantCasterLod" => next.distant_caster_lod = parse_toggle("distantCasterLod", value)?,
                "extendedLightGrid" => next.extended_light_grid = parse_toggle("extendedLightGrid", value)?,
                "tsrSharpening" => next.tsr_sharpening = parse_toggle("tsrSharpening", value)?,
                other => return Err(format!("Unknown graphics setting {other}")),
            }
        }
        *self = next;
        Ok(())
    }

    /// Leniently load persisted settings, ignoring unknown or malformed keys.
    pub fn from_stored(text: &str) -> Self {
        Self::default().load_stored(text)
    }

    /// Overlay individually valid stored fields without clearing other selections.
    pub(crate) fn load_stored(self, text: &str) -> Self {
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) else {
            return self;
        };
        let mut out = self;
        if let Some(v) = obj.get("shadows").and_then(Value::as_str).and_then(Level::parse) {
            out.shadows = v;
        }
        if let Some(v) = obj.get("ambientOcclusion").and_then(Value::as_str).and_then(AoLevel::parse) {
            out.ambient_occlusion = v;
        }
        if let Some(v) = obj.get("reflections").and_then(Value::as_str).and_then(Level::parse) {
            out.reflections = v;
        }
        if let Some(v) = obj.get("geometry").and_then(Value::as_str).and_then(Level::parse) {
            out.geometry = v;
        }
        if let Some(v) = obj.get("surfaceDetail").and_then(Value::as_str).and_then(Level::parse) {
            out.surface_detail = v;
        }
        if let Some(v) = obj.get("postProcess").and_then(Value::as_str).and_then(Level::parse) {
            out.post_process = v;
        }
        if let Some(v) = obj.get("bloom").and_then(Value::as_str).and_then(Toggle::parse) {
            out.bloom = v;
        }
        if let Some(v) = obj.get("motionBlur").and_then(Value::as_str).and_then(Toggle::parse) {
            out.motion_blur = v;
        }
        if let Some(v) = obj.get("depthOfField").and_then(Value::as_str).and_then(Toggle::parse) {
            out.depth_of_field = v;
        }
        if let Some(v) = obj.get("outerSunCascade").and_then(Value::as_str).and_then(Toggle::parse) {
            out.outer_sun_cascade = v;
        }
        if let Some(v) = obj.get("distantCasterLod").and_then(Value::as_str).and_then(Toggle::parse) {
            out.distant_caster_lod = v;
        }
        if let Some(v) = obj.get("extendedLightGrid").and_then(Value::as_str).and_then(Toggle::parse) {
            out.extended_light_grid = v;
        }
        if let Some(v) = obj.get("tsrSharpening").and_then(Value::as_str).and_then(Toggle::parse) {
            out.tsr_sharpening = v;
        }
        out
    }

    /// Compact JSON containing only non-`Auto` fields, or `None` when all `Auto`.
    pub fn to_stored(&self) -> Option<String> {
        if self.is_auto() {
            return None;
        }
        let mut map = Map::new();
        if self.shadows != Level::Auto {
            map.insert("shadows".into(), json!(self.shadows.name()));
        }
        if self.ambient_occlusion != AoLevel::Auto {
            map.insert("ambientOcclusion".into(), json!(self.ambient_occlusion.name()));
        }
        if self.reflections != Level::Auto {
            map.insert("reflections".into(), json!(self.reflections.name()));
        }
        if self.geometry != Level::Auto {
            map.insert("geometry".into(), json!(self.geometry.name()));
        }
        if self.surface_detail != Level::Auto {
            map.insert("surfaceDetail".into(), json!(self.surface_detail.name()));
        }
        if self.post_process != Level::Auto {
            map.insert("postProcess".into(), json!(self.post_process.name()));
        }
        if self.bloom != Toggle::Auto {
            map.insert("bloom".into(), json!(self.bloom.name()));
        }
        if self.motion_blur != Toggle::Auto {
            map.insert("motionBlur".into(), json!(self.motion_blur.name()));
        }
        if self.depth_of_field != Toggle::Auto {
            map.insert("depthOfField".into(), json!(self.depth_of_field.name()));
        }
        if self.outer_sun_cascade != Toggle::Auto {
            map.insert("outerSunCascade".into(), json!(self.outer_sun_cascade.name()));
        }
        if self.distant_caster_lod != Toggle::Auto {
            map.insert("distantCasterLod".into(), json!(self.distant_caster_lod.name()));
        }
        if self.extended_light_grid != Toggle::Auto {
            map.insert("extendedLightGrid".into(), json!(self.extended_light_grid.name()));
        }
        if self.tsr_sharpening != Toggle::Auto {
            map.insert("tsrSharpening".into(), json!(self.tsr_sharpening.name()));
        }
        Some(Value::Object(map).to_string())
    }

    /// UI model published under `u.game.display.graphics`.
    pub fn model(&self) -> Value {
        json!({
            "shadows": self.shadows.name(),
            "ambientOcclusion": self.ambient_occlusion.name(),
            "reflections": self.reflections.name(),
            "geometry": self.geometry.name(),
            "surfaceDetail": self.surface_detail.name(),
            "postProcess": self.post_process.name(),
            "bloom": self.bloom.name(),
            "motionBlur": self.motion_blur.name(),
            "depthOfField": self.depth_of_field.name(),
            "outerSunCascade": self.outer_sun_cascade.name(),
            "distantCasterLod": self.distant_caster_lod.name(),
            "extendedLightGrid": self.extended_light_grid.name(),
            "tsrSharpening": self.tsr_sharpening.name(),
            "customized": !self.is_auto(),
        })
    }

    /// Supported choices for each setting, published under `u.game.display.graphicsOptions`.
    pub fn options() -> Value {
        json!({
            "shadows": LEVEL_MODES,
            "ambientOcclusion": AO_MODES,
            "reflections": LEVEL_MODES,
            "geometry": LEVEL_MODES,
            "surfaceDetail": LEVEL_MODES,
            "postProcess": LEVEL_MODES,
            "bloom": TOGGLE_MODES,
            "motionBlur": TOGGLE_MODES,
            "depthOfField": TOGGLE_MODES,
            "outerSunCascade": TOGGLE_MODES,
            "distantCasterLod": TOGGLE_MODES,
            "extendedLightGrid": TOGGLE_MODES,
            "tsrSharpening": TOGGLE_MODES,
        })
    }

    /// Compile settings together with any active automatic relief step.
    /// Automatic relief only affects features whose group is `Auto`; explicit
    /// player/session settings take precedence (while the tier ceiling still applies).
    pub fn compile(&self, relief: Option<&Value>) -> CompiledGraphics {
        let mut shading = Map::new();
        if let Some(Value::Object(map)) = relief {
            for (key, value) in map {
                let allow = match key.as_str() {
                    "meshTracing" | "glossyPass" | "refraction" => self.reflections == Level::Auto,
                    "sunDetail" | "softShadows" | "localSoftShadows" | "shadowCascades" | "localShadowMaps" => {
                        self.shadows == Level::Auto
                    }
                    "ambientOcclusion" | "ambientOcclusionQuality" => self.ambient_occlusion == AoLevel::Auto,
                    _ => true,
                };
                if allow {
                    shading.insert(key.clone(), value.clone());
                }
            }
        }
        match self.shadows {
            Level::Auto => {}
            Level::Low => {
                shading.insert("shadowCascades".into(), json!(false));
                shading.insert("sunDetail".into(), json!(false));
                shading.insert("softShadows".into(), json!(false));
                shading.insert("localSoftShadows".into(), json!(false));
                shading.insert("localShadowMaps".into(), json!(false));
            }
            Level::Medium => {
                shading.insert("shadowCascades".into(), json!(true));
                shading.insert("sunDetail".into(), json!(false));
                shading.insert("softShadows".into(), json!(false));
                shading.insert("localSoftShadows".into(), json!(false));
                shading.insert("localShadowMaps".into(), json!(true));
            }
            Level::High => {
                shading.insert("shadowCascades".into(), json!(true));
                shading.insert("sunDetail".into(), json!(true));
                shading.insert("softShadows".into(), json!(true));
                shading.insert("localSoftShadows".into(), json!(true));
                shading.insert("localShadowMaps".into(), json!(true));
            }
        }
        match self.ambient_occlusion {
            AoLevel::Auto => {}
            AoLevel::Off => {
                shading.insert("ambientOcclusion".into(), json!(false));
            }
            AoLevel::Low => {
                shading.insert("ambientOcclusion".into(), json!(true));
                shading.insert("ambientOcclusionQuality".into(), json!("low"));
            }
            AoLevel::High => {
                shading.insert("ambientOcclusion".into(), json!(true));
                shading.insert("ambientOcclusionQuality".into(), json!("high"));
            }
        }
        match self.reflections {
            Level::Auto => {}
            Level::Low => {
                shading.insert("meshTracing".into(), json!(false));
                shading.insert("refraction".into(), json!(false));
            }
            Level::Medium => {
                shading.insert("meshTracing".into(), json!(false));
                shading.insert("refraction".into(), json!(true));
            }
            Level::High => {
                shading.insert("meshTracing".into(), json!(true));
                shading.insert("glossyPass".into(), json!(true));
                shading.insert("refraction".into(), json!(true));
            }
        }
        match self.surface_detail {
            Level::Auto => {}
            Level::Low => {
                for key in [
                    "parallax",
                    "decals",
                    "decalMaps",
                    "subsurface",
                    "strands",
                    "layerBlend",
                    "wrinkles",
                    "anisotropy",
                ] {
                    shading.insert(key.into(), json!(false));
                }
            }
            Level::Medium => {
                for key in ["parallax", "strands", "wrinkles"] {
                    shading.insert(key.into(), json!(false));
                }
                for key in ["decals", "decalMaps", "subsurface", "layerBlend", "anisotropy"] {
                    shading.insert(key.into(), json!(true));
                }
            }
            Level::High => {
                for key in [
                    "parallax",
                    "decals",
                    "decalMaps",
                    "subsurface",
                    "strands",
                    "layerBlend",
                    "wrinkles",
                    "anisotropy",
                ] {
                    shading.insert(key.into(), json!(true));
                }
            }
        }
        match self.post_process {
            Level::Auto => {}
            Level::Low => {
                shading.insert("bloom".into(), json!(false));
                shading.insert("motionBlur".into(), json!(false));
                shading.insert("depthOfField".into(), json!(false));
                shading.insert("tsrSharpening".into(), json!(false));
            }
            Level::Medium => {
                shading.insert("bloom".into(), json!(true));
                shading.insert("motionBlur".into(), json!(false));
                shading.insert("depthOfField".into(), json!(false));
                shading.insert("tsrSharpening".into(), json!(true));
            }
            Level::High => {
                shading.insert("bloom".into(), json!(true));
                shading.insert("motionBlur".into(), json!(true));
                shading.insert("depthOfField".into(), json!(true));
                shading.insert("tsrSharpening".into(), json!(true));
            }
        }
        if let Some(v) = self.bloom.as_bool() {
            shading.insert("bloom".into(), json!(v));
        }
        if let Some(v) = self.motion_blur.as_bool() {
            shading.insert("motionBlur".into(), json!(v));
        }
        if let Some(v) = self.depth_of_field.as_bool() {
            shading.insert("depthOfField".into(), json!(v));
        }
        if let Some(v) = self.outer_sun_cascade.as_bool() {
            shading.insert("outerSunCascade".into(), json!(v));
        }
        if let Some(v) = self.distant_caster_lod.as_bool() {
            shading.insert("distantCasterLod".into(), json!(v));
        }
        if let Some(v) = self.extended_light_grid.as_bool() {
            shading.insert("extendedLightGrid".into(), json!(v));
        }
        if let Some(v) = self.tsr_sharpening.as_bool() {
            shading.insert("tsrSharpening".into(), json!(v));
        }
        let cluster_error_scale = match self.geometry {
            Level::Auto => None,
            Level::Low => Some(3.0),
            Level::Medium => Some(1.75),
            Level::High => Some(1.0),
        };
        CompiledGraphics {
            shading: (!shading.is_empty()).then_some(Value::Object(shading)),
            cluster_error_scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality::{self, Overrides, Quality};

    #[test]
    fn default_settings_compile_empty_and_preserve_relief() {
        let g = GraphicsSettings::default();
        assert!(g.is_auto());
        assert_eq!(g.to_stored(), None);
        assert_eq!(g.compile(None), CompiledGraphics { shading: None, cluster_error_scale: None });

        let relief = json!({"meshTracing": false, "sunDetail": false, "ambientOcclusion": false});
        let compiled = g.compile(Some(&relief));
        assert_eq!(compiled.shading, Some(relief));
        assert_eq!(compiled.cluster_error_scale, None);
    }

    #[test]
    fn extended_light_grid_is_independent_of_scene_detail() {
        let mut g = GraphicsSettings::default();
        g.apply_patch(&json!({"extendedLightGrid":true})).unwrap();
        let stored = g.to_stored().unwrap();
        assert_eq!(GraphicsSettings::from_stored(&stored), g);
        assert_eq!(g.model()["extendedLightGrid"], "on");
        let compiled = g.compile(None);
        assert_eq!(compiled.cluster_error_scale, None);
        let mut request: Overrides = serde_json::from_value(compiled.shading.unwrap()).unwrap();
        assert!(Quality::new(true, false, &request, 720.).extended_light_grid);
        request.light_clusters = Some(false);
        assert!(!Quality::new(true, false, &request, 720.).extended_light_grid);
        g.apply_patch(&json!({"extendedLightGrid":"auto"})).unwrap();
        assert!(g.is_auto());
    }

    #[test]
    fn distant_caster_lod_is_opt_in_and_live_only() {
        let mut g = GraphicsSettings::default();
        let active = |g: &GraphicsSettings, film| {
            let request: Overrides = serde_json::from_value(g.compile(None).shading.unwrap_or(json!({}))).unwrap();
            Quality::new(true, film, &request, 720.).distant_caster_lod
        };
        assert!(!active(&g, false));
        g.apply_patch(&json!({"distantCasterLod":true})).unwrap();
        assert_eq!(g.model()["distantCasterLod"], "on");
        let stored = g.to_stored().unwrap();
        assert_eq!(GraphicsSettings::from_stored(&stored), g);
        assert!(active(&g, false));
        assert!(!active(&g, true));
        g.apply_patch(&json!({"distantCasterLod":"off"})).unwrap();
        assert!(!active(&g, false));
        g.apply_patch(&json!({"distantCasterLod":"auto"})).unwrap();
        assert!(g.is_auto());
    }

    #[test]
    fn outer_sun_cascade_keeps_the_profile_and_respects_disabled_distant_shadows() {
        let mut g = GraphicsSettings::default();
        let view = |g: &GraphicsSettings, compact: bool, film: bool| {
            let value = g.compile(None).shading.unwrap_or(json!({}));
            let request: Overrides = serde_json::from_value(value).unwrap();
            Quality::new(compact, film, &request, 720.).cascades
        };
        let normal = view(&g, true, false);
        assert_eq!(normal.reach(), 192.);
        assert_eq!(view(&g, false, false).reach(), 512.);
        g.apply_patch(&json!({"outerSunCascade":true})).unwrap();
        let stored = g.to_stored().unwrap();
        assert_eq!(stored, r#"{"outerSunCascade":"on"}"#);
        assert_eq!(GraphicsSettings::from_stored(&stored), g);
        let wide = view(&g, true, false);
        assert_eq!(wide.reach(), 512.);
        assert_eq!(wide.taps, normal.taps);
        assert_eq!(wide.interval, normal.interval);
        assert_eq!(wide.detail, normal.detail);
        assert!((0..6).all(|i| !(wide.due(0, i, false) && wide.due(1, i, false))));
        g.apply_patch(&json!({"shadows":"low"})).unwrap();
        assert_eq!(view(&g, true, false).reach(), 74.);
        g.apply_patch(&json!({"shadows":"medium","outerSunCascade":"off"})).unwrap();
        assert_eq!(view(&g, false, false).reach(), 192.);
        assert_eq!(view(&g, false, true).reach(), 512.);
        g.apply_patch(&json!({"outerSunCascade":"auto"})).unwrap();
        assert_eq!(view(&g, true, false).reach(), 192.);
    }

    #[test]
    fn patches_validate_atomically_and_round_trip_storage() {
        let mut g = GraphicsSettings::default();
        g.apply_patch(&json!({
            "shadows": "low",
            "ambientOcclusion": "low",
            "reflections": "medium",
            "geometry": "low",
            "surfaceDetail": "medium",
            "postProcess": "medium",
            "motionBlur": true,
            "bloom": "off"
        }))
        .unwrap();
        assert!(!g.is_auto());
        assert_eq!(g.shadows, Level::Low);
        assert_eq!(g.ambient_occlusion, AoLevel::Low);
        assert_eq!(g.motion_blur, Toggle::On);
        assert_eq!(g.bloom, Toggle::Off);
        assert_eq!(g.model()["customized"], true);

        let before = g;
        assert!(g.apply_patch(&json!({"shadows": "high", "unknownKey": "low"})).is_err());
        assert_eq!(g, before, "failed patch must leave settings unchanged");
        assert!(g.apply_patch(&json!({"shadows": "ultra"})).is_err());
        assert!(g.apply_patch(&json!({"ambientOcclusion": "medium"})).is_err());
        assert!(g.apply_patch(&json!({"bloom": "maybe"})).is_err());
        assert_eq!(g, before);

        let stored = g.to_stored().unwrap();
        assert_eq!(GraphicsSettings::from_stored(&stored), g);
        assert_eq!(GraphicsSettings::from_stored("not json"), GraphicsSettings::default());
        assert_eq!(
            GraphicsSettings::from_stored(r#"{"shadows":"medium","bad":123,"bloom":"nope"}"#).shadows,
            Level::Medium
        );

        g.apply_patch(&json!({"reset": true, "reflections": "low"})).unwrap();
        assert_eq!(g.shadows, Level::Auto);
        assert_eq!(g.reflections, Level::Low);
        g.apply_patch(&json!({"reset": true})).unwrap();
        assert!(g.is_auto());
        assert_eq!(g.to_stored(), None);
    }

    #[test]
    fn compiled_overrides_deserialize_into_quality_and_respect_explicit_precedence() {
        let mut g = GraphicsSettings::default();
        g.apply_patch(&json!({
            "shadows": "high",
            "ambientOcclusion": "low",
            "postProcess": "low",
            "bloom": "on",
            "geometry": "medium"
        }))
        .unwrap();
        let relief = json!({
            "meshTracing": false,
            "sunDetail": false,
            "softShadows": false,
            "ambientOcclusion": false
        });
        let compiled = g.compile(Some(&relief));
        assert_eq!(compiled.cluster_error_scale, Some(1.75));
        let shading = compiled.shading.unwrap();
        // Reflections stayed Auto so relief still disabled meshTracing.
        assert_eq!(shading["meshTracing"], false);
        // Shadows and AO were explicitly set so relief did not override them.
        assert_eq!(shading["sunDetail"], true);
        assert_eq!(shading["softShadows"], true);
        assert_eq!(shading["ambientOcclusion"], true);
        assert_eq!(shading["ambientOcclusionQuality"], "low");
        // Individual bloom toggle overrides postProcess=low.
        assert_eq!(shading["bloom"], true);
        assert_eq!(shading["motionBlur"], false);
        assert_eq!(shading["depthOfField"], false);
        assert_eq!(shading["tsrSharpening"], false);

        // Must deserialize cleanly through quality::Overrides (`deny_unknown_fields`).
        let overrides: Overrides = serde_json::from_value(shading).unwrap();
        let q = Quality::new(false, false, &overrides, 720.);
        assert!(!q.has(quality::MESH_TRACING));
        assert!(q.has(quality::AMBIENT_OCCLUSION));
        assert_eq!(q.occlusion_taps(), 12);
        assert!(q.bloom && !q.motion_blur && !q.depth_of_field);
        assert!(!q.has(quality::TSR_RCAS));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn vsync_resolves_only_supported_present_modes() {
        use wgpu::PresentMode::*;
        assert_eq!(Vsync::supported(&[Fifo]), vec!["on"]);
        assert_eq!(Vsync::Off.resolve(&[Fifo]), None);
        assert_eq!(Vsync::Adaptive.resolve(&[Fifo]), None);
        assert_eq!(Vsync::On.resolve(&[Fifo]), Some(Fifo));

        let all = [Fifo, FifoRelaxed, Mailbox, Immediate];
        assert_eq!(Vsync::supported(&all), vec!["on", "adaptive", "off"]);
        assert_eq!(Vsync::Off.resolve(&all), Some(Immediate));
        assert_eq!(Vsync::Adaptive.resolve(&all), Some(FifoRelaxed));
        assert_eq!(Vsync::Off.resolve(&[Fifo, Mailbox]), Some(Mailbox));
    }
}
