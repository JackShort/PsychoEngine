//! Unified VFX project configuration, `#[derive(PluginComponent)]` entity
//! components, legacy `Extensions["vfx"]` fallback, and deterministic validation.

use crate::cook::{self, CompiledEffect, Files};
use crate::plan::{EMITTERS, LAMP_CAPACITY, SLOTS};
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Entity, Issue, Project};

/// Adaptive vs fixed quality admission policy for VFX emitters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VfxQualityPolicy {
    #[default]
    Adaptive,
    Fixed,
}

/// Global VFX runtime budget ceilings stored in `game.pluginConfigs["vfx"].budgets`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxBudgets {
    /// Maximum active GPU particle slots across all emitters (1..=2048).
    pub max_slots: u32,
    /// Maximum dynamic point lights submitted into core clustered lighting (0..=16).
    pub max_lights: u32,
    /// Maximum scene physics ray/sphere sweeps per fixed 60 Hz tick (0..=128).
    pub max_casts: u32,
    /// Quality admission policy (`"adaptive"` or `"fixed"`).
    pub quality: VfxQualityPolicy,
}

impl Default for VfxBudgets {
    fn default() -> Self {
        Self {
            max_slots: SLOTS as u32,
            max_lights: LAMP_CAPACITY as u32,
            max_casts: crate::engine::MAX_CASTS,
            quality: VfxQualityPolicy::Adaptive,
        }
    }
}

/// Optional flipbook texture atlas binding in `VfxConfig`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxFlipbookRef {
    pub asset: String,
    pub columns: u32,
    pub rows: u32,
    pub frames: u32,
    pub fps: f32,
    pub loop_playback: bool,
    pub interpolate: bool,
}

impl Default for VfxFlipbookRef {
    fn default() -> Self {
        Self {
            asset: String::new(),
            columns: 1,
            rows: 1,
            frames: 1,
            fps: 24.0,
            loop_playback: true,
            interpolate: true,
        }
    }
}

/// An initial VFX instance automatically launched during `SimPlugin::init()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxInstanceSpec {
    /// Optional member/effect ID (required only for composed effect libraries).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// World spawn position in metres (or local offset when `owner` is set).
    pub position: [f32; 3],
    /// Optional entity ID to attach this VFX instance to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Deterministic instance seed.
    pub seed: u32,
    /// Admission priority `0..=255` (higher values admitted first).
    pub priority: u32,
    /// Comfort / reduced-flash mode override for this instance.
    pub reduced_flash: bool,
    /// Optional initial parameter overrides (`paramName -> scalar | [x,y,z,w]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
}

impl Default for VfxInstanceSpec {
    fn default() -> Self {
        Self {
            effect: None,
            position: [0.0, 0.0, 0.0],
            owner: None,
            seed: 1,
            priority: 0,
            reduced_flash: false,
            params: BTreeMap::new(),
        }
    }
}

/// Unified native VFX configuration stored in `game.pluginConfigs["vfx"]`.
///
/// Supports either a stock `preset` name (`"campfire"`, `"waterfall"`, `"portal"`,
/// `"cooling-sparks"`, `"prism-fan"`, `"leaves"`, `"trail"`, `"wheel-spray"`),
/// a full authored `effect` JSON document (schema 1, including Niagara-style
/// custom modules, curves, events, presentation grids, native lights, and decal
/// filters), or entity-driven `vfx.Source` / `vfx.Emitter` / `vfx.Decal` components.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxConfig {
    /// Master enable flag (when `false`, VFX stays dormant unless entity components override).
    pub enabled: bool,
    /// Optional stock preset ID from the embedded preset library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Optional full authored VFX effect or composed library JSON document (schema 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<Value>,
    /// Initial world or entity-attached VFX instances launched at tick 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<VfxInstanceSpec>,
    /// Runtime capacity, light, raycast, and quality admission budgets.
    pub budgets: VfxBudgets,
    /// Optional flipbook texture atlas reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flipbook: Option<VfxFlipbookRef>,
    /// Global reduced-flash comfort mode default.
    pub reduced_flash: bool,
}

impl Default for VfxConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            preset: None,
            effect: None,
            instances: Vec::new(),
            budgets: VfxBudgets::default(),
            flipbook: None,
            reduced_flash: false,
        }
    }
}

// ============================================================================
// Entity Components (#[derive(PluginComponent)])
// ============================================================================

/// Attaches a compiled VFX effect instance (or stock preset) to a scene entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vfx.Emitter",
    summary = "Attaches a compiled VFX effect or stock preset instance to an entity transform or socket."
)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxEmitterComponent {
    /// Optional effect member name in a composed VFX library.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// Optional standalone stock preset name (used when no project-level effect is set).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// Local-space offset from the entity origin in metres.
    pub offset: [f32; 3],
    /// Deterministic instance seed.
    pub seed: u32,
    /// Admission priority in `0..=255` (higher priority admitted first).
    #[pe(min = 0, max = 255)]
    pub priority: u32,
    /// Automatically launch this emitter during world initialization.
    pub auto_play: bool,
    /// Enable reduced-flash comfort mode for this emitter instance.
    pub reduced_flash: bool,
    /// Optional skeleton joint/socket name for animated attachment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub socket: Option<String>,
}

impl Default for VfxEmitterComponent {
    fn default() -> Self {
        Self {
            effect: None,
            preset: None,
            offset: [0.0, 0.0, 0.0],
            seed: 1,
            priority: 0,
            auto_play: true,
            reduced_flash: false,
            socket: None,
        }
    }
}

/// Parametric particle emitter source component unified with core `world::particles::Config`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vfx.Source",
    summary = "Parametric GPU/CPU particle emitter component unifying core particles with native VFX simulation."
)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxSourceComponent {
    /// Simulation space: `"world"` or `"local"`.
    pub space: String,
    /// Continuous birth rate in particles per second.
    #[pe(min = 0.0, max = 4096.0)]
    pub rate: f32,
    /// Maximum simultaneous live particle slots for this emitter (`1..=2048`).
    #[pe(min = 1, max = 2048)]
    pub capacity: u32,
    /// Initial burst particle count at tick 0.
    #[pe(min = 0, max = 2048)]
    pub burst: u32,
    /// Particle lifetime range `[min, max]` in seconds.
    #[pe(min = 0.0167, max = 3600.0)]
    pub lifetime: [f32; 2],
    /// Initial linear velocity in m/s.
    pub velocity: [f32; 3],
    /// Initial velocity random spread in m/s.
    #[pe(min = 0.0, max = 1000.0)]
    pub spread: [f32; 3],
    /// Constant acceleration (e.g. gravity `[0, -9.81, 0]`) in m/s^2.
    pub acceleration: [f32; 3],
    /// Aerodynamic drag coefficient (1/s).
    #[pe(min = 0.0, max = 100.0)]
    pub drag: f32,
    /// Wind coupling multiplier (`0..=10`).
    #[pe(min = 0.0, max = 10.0)]
    pub wind: f32,
    /// Particle start/end radius `[start, end]` in metres.
    #[pe(min = 0.0, max = 100.0)]
    pub radius: [f32; 2],
    /// Base opacity multiplier (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub opacity: f32,
    /// Velocity stretch / aspect multiplier (`0..=128`).
    #[pe(min = 0.0, max = 128.0)]
    pub aspect: f32,
    /// Linear RGBA particle tint.
    pub color: [f32; 4],
    /// Visual appearance preset: `"generic"`, `"water"`, `"flame"`, `"leaf"`, `"mist"`.
    pub kind: String,
    /// Blend mode: `"alpha"` or `"add"`.
    pub blend: String,
    /// Optional dynamic point light emission lumens (0 disables native light).
    #[pe(min = 0.0, max = 200000.0)]
    pub light_lumens: f32,
    /// Dynamic point light radius in metres when `light_lumens > 0`.
    #[pe(min = 0.1, max = 100.0)]
    pub light_radius: f32,
    /// Enable scene lighting shading on particles.
    pub scene_light: bool,
    /// Prefer GPU presentation pass.
    pub gpu_sim: bool,
}

impl Default for VfxSourceComponent {
    fn default() -> Self {
        Self {
            space: "world".into(),
            rate: 16.0,
            capacity: 128,
            burst: 0,
            lifetime: [0.8, 1.5],
            velocity: [0.0, 2.0, 0.0],
            spread: [0.4, 0.4, 0.4],
            acceleration: [0.0, -4.0, 0.0],
            drag: 0.2,
            wind: 0.0,
            radius: [0.15, 0.05],
            opacity: 0.9,
            aspect: 1.0,
            color: [1.0, 0.8, 0.4, 1.0],
            kind: "generic".into(),
            blend: "alpha".into(),
            light_lumens: 0.0,
            light_radius: 4.0,
            scene_light: true,
            gpu_sim: true,
        }
    }
}

/// Projected VFX surface decal component with optional receiver material filter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "vfx.Decal",
    summary = "Projected VFX decal mark with lifetime fade and optional receiver material-ID allow/deny filter."
)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct VfxDecalComponent {
    /// Projector box dimensions `[width, height, depth]` in metres.
    #[pe(min = 0.01, max = 100.0)]
    pub size: [f32; 3],
    /// Linear RGBA decal color.
    pub color: [f32; 4],
    /// Base decal opacity (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub opacity: f32,
    /// Lifetime in seconds (`0` = persistent while entity lives).
    #[pe(min = 0.0, max = 3600.0)]
    pub lifetime: f32,
    /// Tail fade duration in seconds.
    #[pe(min = 0.0, max = 60.0)]
    pub fade: f32,
    /// Emissive intensity boost (`0..=100`).
    #[pe(min = 0.0, max = 100.0)]
    pub emissive: f32,
    /// Optional receiver material filter mode: `"allow"` or `"deny"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter_mode: Option<String>,
    /// Positive receiver `materialIds` values (`1..=8` entries when `filter_mode` is set).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub material_ids: Vec<u32>,
}

impl Default for VfxDecalComponent {
    fn default() -> Self {
        Self {
            size: [1.5, 0.5, 1.5],
            color: [0.15, 0.12, 0.1, 1.0],
            opacity: 0.85,
            lifetime: 15.0,
            fade: 1.5,
            emissive: 0.0,
            filter_mode: None,
            material_ids: Vec::new(),
        }
    }
}

// ============================================================================
// Component Lookup (PluginData["vfx.*"] + legacy Extensions["vfx"] fallback)
// ============================================================================

/// Read a typed VFX component from `entity.components.plugin_data["vfx.<Short>"]`, falling
/// back to legacy `entity.components.extensions["vfx"]["<Short>"]` or lowercase key.
pub fn read_entity_component<T: for<'de> Deserialize<'de>>(
    entity: &Entity,
    full_name: &str,
) -> Option<Result<T, String>> {
    if let Some(raw) = entity.components.plugin_data.get(full_name) {
        return Some(
            serde_json::from_value(raw.clone())
                .map_err(|e| format!("entity '{}' {full_name}: {e}", entity.id)),
        );
    }
    let short = full_name.strip_prefix("vfx.").unwrap_or(full_name);
    let lower = short.to_ascii_lowercase();
    let legacy = entity.components.extensions.get("vfx")?;
    let raw = legacy.get(short).or_else(|| legacy.get(&lower))?;
    Some(
        serde_json::from_value(raw.clone())
            .map_err(|e| format!("entity '{}' legacy extensions.vfx.{short}: {e}", entity.id)),
    )
}

pub fn entity_has_vfx(entity: &Entity) -> bool {
    entity
        .components
        .plugin_data
        .contains_key(VfxEmitterComponent::COMPONENT_NAME)
        || entity
            .components
            .plugin_data
            .contains_key(VfxSourceComponent::COMPONENT_NAME)
        || entity
            .components
            .plugin_data
            .contains_key(VfxDecalComponent::COMPONENT_NAME)
        || entity.components.extensions.get("vfx").is_some_and(|v| {
            v.get("Emitter").is_some()
                || v.get("emitter").is_some()
                || v.get("Source").is_some()
                || v.get("source").is_some()
                || v.get("Decal").is_some()
                || v.get("decal").is_some()
        })
}

/// Extract `VfxConfig` from `project.game.plugin_configs["vfx"]`.
pub fn resolve_config(project: &Project) -> Option<Result<VfxConfig, String>> {
    let raw = project.game.plugin_configs.get("vfx")?;
    Some(serde_json::from_value(raw.clone()).map_err(|e| format!("game.pluginConfigs.vfx: {e}")))
}

/// Dormancy predicate shared by `SimPlugin::is_active` and `RenderPlugin::is_active`.
/// Returns `false` (zero CPU/GPU cost) when a project neither configures
/// `game.pluginConfigs["vfx"]` (with `enabled: true`) nor attaches any `vfx.*`
/// entity component.
pub fn is_project_active(project: &Project) -> bool {
    if let Some(raw) = project.game.plugin_configs.get("vfx") {
        let enabled = raw.get("enabled").and_then(Value::as_bool).unwrap_or(true);
        if enabled {
            return true;
        }
    }
    project.scene.entities.iter().any(entity_has_vfx)
}

// ============================================================================
// Validation & Unified Project Compilation
// ============================================================================

impl VfxBudgets {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=SLOTS as u32).contains(&self.max_slots) {
            return Err(format!(
                "vfx.budgets.maxSlots must be in 1..={SLOTS}, got {}",
                self.max_slots
            ));
        }
        if self.max_lights > LAMP_CAPACITY as u32 {
            return Err(format!(
                "vfx.budgets.maxLights must be in 0..={LAMP_CAPACITY}, got {}",
                self.max_lights
            ));
        }
        if self.max_casts > crate::engine::MAX_CASTS {
            return Err(format!(
                "vfx.budgets.maxCasts must be in 0..={}, got {}",
                crate::engine::MAX_CASTS,
                self.max_casts
            ));
        }
        Ok(())
    }
}

impl VfxFlipbookRef {
    pub fn validate(&self) -> Result<(), String> {
        if self.asset.trim().is_empty() {
            return Err("vfx.flipbook.asset must be non-empty".into());
        }
        if self.columns == 0 || self.rows == 0 || self.frames == 0 {
            return Err("vfx.flipbook columns, rows, and frames must be >= 1".into());
        }
        if self.frames > self.columns.saturating_mul(self.rows) {
            return Err("vfx.flipbook.frames cannot exceed columns * rows".into());
        }
        if !self.fps.is_finite() || !(0.0..=240.0).contains(&self.fps) {
            return Err("vfx.flipbook.fps must be finite and in 0..=240".into());
        }
        Ok(())
    }
}

impl VfxInstanceSpec {
    pub fn validate(&self, idx: usize) -> Result<(), String> {
        if !self.position.iter().all(|v| v.is_finite() && v.abs() <= 10_000.0) {
            return Err(format!(
                "vfx.instances[{idx}].position must contain finite coordinates within +-10000 m"
            ));
        }
        if self.priority > 255 {
            return Err(format!(
                "vfx.instances[{idx}].priority must be in 0..=255, got {}",
                self.priority
            ));
        }
        Ok(())
    }
}

impl VfxSourceComponent {
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.space.as_str(), "world" | "local") {
            return Err(format!(
                "vfx.Source.space must be 'world' or 'local', got {:?}",
                self.space
            ));
        }
        if !self.rate.is_finite() || !(0.0..=4096.0).contains(&self.rate) {
            return Err("vfx.Source.rate must be finite in 0..=4096".into());
        }
        if !(1..=SLOTS as u32).contains(&self.capacity) {
            return Err(format!("vfx.Source.capacity must be in 1..={SLOTS}"));
        }
        if !self.lifetime[0].is_finite()
            || !self.lifetime[1].is_finite()
            || self.lifetime[0] < 1.0 / 60.0
            || self.lifetime[1] < self.lifetime[0]
            || self.lifetime[1] > 3600.0
        {
            return Err("vfx.Source.lifetime must satisfy 1/60 <= min <= max <= 3600".into());
        }
        if !self.velocity.iter().all(|v| v.is_finite())
            || !self.spread.iter().all(|v| v.is_finite() && *v >= 0.0)
            || !self.acceleration.iter().all(|v| v.is_finite())
            || !self.color.iter().all(|v| v.is_finite())
        {
            return Err("vfx.Source vectors/colors must be finite (spread >= 0)".into());
        }
        if !self.drag.is_finite() || self.drag < 0.0 {
            return Err("vfx.Source.drag must be finite and >= 0".into());
        }
        if !self.radius[0].is_finite()
            || !self.radius[1].is_finite()
            || self.radius[0] < 0.0
            || self.radius[1] < 0.0
        {
            return Err("vfx.Source.radius entries must be finite and >= 0".into());
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err("vfx.Source.opacity must be in 0..=1".into());
        }
        if !self.aspect.is_finite() || !(0.0..=128.0).contains(&self.aspect) {
            return Err("vfx.Source.aspect must be in 0..=128".into());
        }
        if !matches!(
            self.kind.as_str(),
            "generic" | "water" | "flame" | "leaf" | "mist" | "flipbook"
        ) {
            return Err(format!("unknown vfx.Source.kind {:?}", self.kind));
        }
        if !matches!(self.blend.as_str(), "alpha" | "add") {
            return Err(format!(
                "vfx.Source.blend must be 'alpha' or 'add', got {:?}",
                self.blend
            ));
        }
        if !self.light_lumens.is_finite() || !(0.0..=200_000.0).contains(&self.light_lumens) {
            return Err("vfx.Source.lightLumens must be in 0..=200000".into());
        }
        if self.light_lumens > 0.0
            && (!self.light_radius.is_finite() || !(0.1..=100.0).contains(&self.light_radius))
        {
            return Err("vfx.Source.lightRadius must be in 0.1..=100 when lightLumens > 0".into());
        }
        Ok(())
    }
}

impl VfxDecalComponent {
    pub fn validate(&self) -> Result<(), String> {
        if !self
            .size
            .iter()
            .all(|v| v.is_finite() && (0.01..=100.0).contains(v))
        {
            return Err("vfx.Decal.size must be finite in 0.01..=100 m".into());
        }
        if !self.color.iter().all(|v| v.is_finite()) {
            return Err("vfx.Decal.color must be finite".into());
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err("vfx.Decal.opacity must be in 0..=1".into());
        }
        if !self.lifetime.is_finite() || !(0.0..=3600.0).contains(&self.lifetime) {
            return Err("vfx.Decal.lifetime must be in 0..=3600".into());
        }
        if !self.fade.is_finite() || !(0.0..=60.0).contains(&self.fade) {
            return Err("vfx.Decal.fade must be in 0..=60".into());
        }
        if let Some(mode) = &self.filter_mode {
            if !matches!(mode.as_str(), "allow" | "deny") {
                return Err("vfx.Decal.filterMode must be 'allow' or 'deny'".into());
            }
            if self.material_ids.is_empty() || self.material_ids.len() > 8 {
                return Err("vfx.Decal.materialIds must contain 1..=8 positive IDs".into());
            }
            if self.material_ids.contains(&0) {
                return Err("vfx.Decal.materialIds must be positive (> 0)".into());
            }
        }
        Ok(())
    }
}

impl VfxEmitterComponent {
    pub fn validate(&self) -> Result<(), String> {
        if !self.offset.iter().all(|v| v.is_finite() && v.abs() <= 1000.0) {
            return Err("vfx.Emitter.offset must be finite within +-1000 m".into());
        }
        if self.priority > 255 {
            return Err(format!(
                "vfx.Emitter.priority must be in 0..=255, got {}",
                self.priority
            ));
        }
        if let Some(preset) = &self.preset {
            cook::preset_doc(preset)?;
        }
        Ok(())
    }
}

impl VfxConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.budgets.validate()?;
        if let Some(fb) = &self.flipbook {
            fb.validate()?;
        }
        if self.preset.is_some() && self.effect.is_some() {
            return Err("vfx config cannot specify both 'preset' and 'effect'".into());
        }
        if let Some(preset) = &self.preset {
            let doc = cook::preset_doc(preset)?;
            cook::compile_doc(&doc, &Files::new())?;
        }
        if let Some(effect) = &self.effect {
            cook::compile_doc(effect, &Files::new())?;
        }
        for (idx, inst) in self.instances.iter().enumerate() {
            inst.validate(idx)?;
        }
        Ok(())
    }
}

/// Sanitize an entity ID into a valid VFX identifier (ASCII letter start, max 63 chars).
fn sanitize_id(prefix: &str, raw: &str, idx: usize) -> String {
    let mut s = String::from(prefix);
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            s.push(ch);
        } else {
            s.push('_');
        }
        if s.len() >= 54 {
            break;
        }
    }
    s.push('_');
    s.push_str(&idx.to_string());
    s
}

/// Build an authored schema-1 VFX emitter JSON object from a `VfxSourceComponent`.
fn emitter_json_from_source(id: &str, src: &VfxSourceComponent) -> Value {
    let mut updates = Vec::new();
    if src.acceleration.iter().any(|&a| a != 0.0) {
        updates.push(json!({"id": "accel", "type": "gravity", "value": src.acceleration}));
    }
    if src.drag > 0.0 {
        updates.push(json!({"id": "drag", "type": "drag", "value": src.drag}));
    }
    if src.wind > 0.0 {
        updates.push(json!({"id": "wind", "type": "wind", "coupling": src.wind}));
    }
    let start_w = (src.radius[0] * 2.0).max(0.001);
    let end_ratio = if src.radius[0] > 1e-6 {
        (src.radius[1] / src.radius[0]).clamp(0.0, 16.0)
    } else {
        1.0
    };
    if (end_ratio - 1.0).abs() > 1e-4 {
        updates.push(json!({
            "id": "size",
            "type": "sizeOverLife",
            "keys": [[0.0, 1.0], [1.0, end_ratio]]
        }));
    }
    let mut spawn = json!({
        "rate": src.rate
    });
    if src.burst > 0 {
        spawn["bursts"] = json!([{"time": 0.0, "count": src.burst.min(65535)}]);
    }
    let render = if src.light_lumens > 0.0 {
        json!([{
            "type": "light",
            "transport": "native",
            "lumens": src.light_lumens,
            "radius": src.light_radius,
            "priority": 10,
            "scattering": 0.1
        }])
    } else {
        json!([{
            "type": "sprite",
            "appearance": src.kind,
            "blend": src.blend,
            "align": if src.aspect > 1.05 { "velocity" } else { "camera" },
            "soft": true
        }])
    };
    let mut tint = src.color;
    tint[3] = (tint[3] * src.opacity).clamp(0.0, 1.0);
    let life = 0.5 * (src.lifetime[0] + src.lifetime[1]);
    json!({
        "id": id,
        "capacity": src.capacity,
        "space": src.space,
        "spawn": spawn,
        "shape": {"type": "point", "at": [0.0, 0.0, 0.0]},
        "init": {
            "life": life,
            "width": start_w,
            "stretch": src.aspect,
            "velocity": src.velocity,
            "spread": src.spread,
            "tint": tint
        },
        "update": updates,
        "render": render
    })
}

/// Build an authored schema-1 VFX emitter JSON object from a `VfxDecalComponent`.
fn emitter_json_from_decal(id: &str, decal: &VfxDecalComponent) -> Value {
    let life = if decal.lifetime > 0.0 {
        decal.lifetime.max(1.0 / 60.0)
    } else {
        3600.0
    };
    let fade_start = if decal.fade > 0.0 && decal.fade < life {
        (1.0 - decal.fade / life).clamp(0.05, 0.99)
    } else {
        0.95
    };
    let mut render = json!({
        "type": "decal",
        "blend": "alpha"
    });
    if let Some(mode) = &decal.filter_mode {
        render["materialFilter"] = json!({
            "version": 1,
            "mode": mode,
            "ids": decal.material_ids
        });
    }
    let mut tint = decal.color;
    let boost = 1.0 + decal.emissive.max(0.0);
    tint[0] *= boost;
    tint[1] *= boost;
    tint[2] *= boost;
    tint[3] = (tint[3] * decal.opacity).clamp(0.0, 1.0);
    json!({
        "id": id,
        "capacity": 4,
        "space": "local",
        "spawn": {
            "bursts": [{"time": 0.0, "count": 1}]
        },
        "shape": {"type": "point", "at": [0.0, 0.0, 0.0]},
        "init": {
            "life": life,
            "width": decal.size[0].max(decal.size[2]),
            "tint": tint
        },
        "update": [
            {"id": "fade", "type": "opacityOverLife", "keys": [[0.0, 1.0], [fade_start, 1.0], [1.0, 0.0]]}
        ],
        "render": [render]
    })
}

/// Compiled project VFX bundle ready for `VfxState` initialization.
pub struct ProjectVfxBundle {
    pub config: VfxConfig,
    pub compiled: CompiledEffect,
    pub auto_instances: Vec<VfxInstanceSpec>,
    pub config_hash: [u8; 32],
}

/// Compile a project's `game.pluginConfigs["vfx"]` + entity `vfx.*` components
/// into a single deterministic `CompiledEffect` + initial instance list.
pub fn compile_project_vfx(project: &Project) -> Result<ProjectVfxBundle, String> {
    let config = match resolve_config(project) {
        Some(Ok(c)) => c,
        Some(Err(e)) => return Err(e),
        None => VfxConfig::default(),
    };
    config.validate()?;

    let mut auto_instances = config.instances.clone();
    let mut standalone_preset: Option<String> = None;
    let mut synthesized_emitters: Vec<Value> = Vec::new();
    let mut synthetic_owners: Vec<(String, [f32; 3], u32, bool)> = Vec::new();

    for (idx, entity) in project.scene.entities.iter().enumerate() {
        if let Some(res) = read_entity_component::<VfxEmitterComponent>(
            entity,
            VfxEmitterComponent::COMPONENT_NAME,
        ) {
            let comp = res?;
            comp.validate()?;
            if standalone_preset.is_none() {
                if let Some(p) = &comp.preset {
                    standalone_preset = Some(p.clone());
                }
            }
            if comp.auto_play {
                auto_instances.push(VfxInstanceSpec {
                    effect: comp.effect.clone(),
                    position: comp.offset,
                    owner: Some(entity.id.clone()),
                    seed: comp.seed,
                    priority: comp.priority,
                    reduced_flash: comp.reduced_flash || config.reduced_flash,
                    params: BTreeMap::new(),
                });
            }
        }
        if let Some(res) =
            read_entity_component::<VfxSourceComponent>(entity, VfxSourceComponent::COMPONENT_NAME)
        {
            let comp = res?;
            comp.validate()?;
            if synthesized_emitters.len() < EMITTERS {
                let eid = sanitize_id("src_", &entity.id, idx);
                synthesized_emitters.push(emitter_json_from_source(&eid, &comp));
                synthetic_owners.push((entity.id.clone(), [0.0; 3], idx as u32 + 1, config.reduced_flash));
            }
        }
        if let Some(res) =
            read_entity_component::<VfxDecalComponent>(entity, VfxDecalComponent::COMPONENT_NAME)
        {
            let comp = res?;
            comp.validate()?;
            if synthesized_emitters.len() < EMITTERS {
                let eid = sanitize_id("decal_", &entity.id, idx);
                synthesized_emitters.push(emitter_json_from_decal(&eid, &comp));
                synthetic_owners.push((entity.id.clone(), [0.0; 3], idx as u32 + 1, config.reduced_flash));
            }
        }
    }

    let doc: Value = if let Some(effect) = &config.effect {
        effect.clone()
    } else if let Some(preset) = &config.preset {
        cook::preset_doc(preset)?
    } else if !synthesized_emitters.is_empty() {
        for (owner, pos, seed, reduced) in synthetic_owners {
            auto_instances.push(VfxInstanceSpec {
                effect: None,
                position: pos,
                owner: Some(owner),
                seed,
                priority: 0,
                reduced_flash: reduced,
                params: BTreeMap::new(),
            });
        }
        json!({
            "schema": 1,
            "id": "scene_vfx",
            "seed": 1,
            "quality": match config.budgets.quality {
                VfxQualityPolicy::Adaptive => "adaptive",
                VfxQualityPolicy::Fixed => "fixed",
            },
            "emitters": synthesized_emitters
        })
    } else if let Some(preset) = &standalone_preset {
        cook::preset_doc(preset)?
    } else {
        // Valid minimal single-emitter placeholder when `pluginConfigs.vfx` is enabled empty `{}`
        json!({
            "schema": 1,
            "id": "vfx_empty",
            "seed": 1,
            "emitters": [{
                "id": "idle",
                "capacity": 16,
                "spawn": {"eventOnly": true},
                "shape": {"type": "point", "at": [0.0, 0.0, 0.0]},
                "init": {"life": 1.0, "width": 0.1},
                "render": [{"type": "sprite"}]
            }]
        })
    };

    let compiled = cook::compile_doc(&doc, &Files::new())?;
    let mut hash_input = Vec::new();
    hash_input.extend_from_slice(compiled.plan.encoded());
    hash_input.extend_from_slice(&compiled.presentation);
    hash_input.extend_from_slice(&compiled.surfaces);
    let config_hash = *blake3::hash(&hash_input).as_bytes();

    Ok(ProjectVfxBundle {
        config,
        compiled,
        auto_instances,
        config_hash,
    })
}

/// Deterministic project-wide VFX validation hook for `SimPlugin::validate_project`
/// and `AuthorPlugin::validate_project`.
pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
    let mut issues = Vec::new();
    if !is_project_active(project) {
        return issues;
    }
    if let Some(Err(msg)) = resolve_config(project) {
        issues.push(Issue {
            rule: "vfx.config".into(),
            path: "game.pluginConfigs.vfx".into(),
            message: msg,
        });
        return issues;
    }
    for (i, entity) in project.scene.entities.iter().enumerate() {
        if let Some(res) = read_entity_component::<VfxEmitterComponent>(
            entity,
            VfxEmitterComponent::COMPONENT_NAME,
        ) {
            if let Err(msg) = res.and_then(|c| c.validate()) {
                issues.push(Issue {
                    rule: "vfx.component".into(),
                    path: format!("scene.entities[{i}].pluginData.vfx.Emitter"),
                    message: msg,
                });
            }
        }
        if let Some(res) =
            read_entity_component::<VfxSourceComponent>(entity, VfxSourceComponent::COMPONENT_NAME)
        {
            if let Err(msg) = res.and_then(|c| c.validate()) {
                issues.push(Issue {
                    rule: "vfx.component".into(),
                    path: format!("scene.entities[{i}].pluginData.vfx.Source"),
                    message: msg,
                });
            }
        }
        if let Some(res) =
            read_entity_component::<VfxDecalComponent>(entity, VfxDecalComponent::COMPONENT_NAME)
        {
            if let Err(msg) = res.and_then(|c| c.validate()) {
                issues.push(Issue {
                    rule: "vfx.component".into(),
                    path: format!("scene.entities[{i}].pluginData.vfx.Decal"),
                    message: msg,
                });
            }
        }
    }
    if issues.is_empty() {
        if let Err(msg) = compile_project_vfx(project) {
            issues.push(Issue {
                rule: "vfx.compile".into(),
                path: "game.pluginConfigs.vfx".into(),
                message: msg,
            });
        }
    }
    issues
}
