//! Unified schema, deterministic math helpers, project config, and entity
//! components for `pe-cloth`.
//!
//! All spatial quantities are SI metres, velocities m/s, densities kg/m²,
//! forces N, torques N·m, and angles radians (or degrees where explicitly named).

use glam::Vec3;
use pe_macros::PluginComponent;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeSet;
use world::budgets::{SAFE_MAX_COUNT, SAFE_MAX_U32};
use world::plugin::shift_place;
use world::{Entity, Issue, Project, Result, valid_id};

/// Default budgets suitable for realistic scenes (auto-growing beyond default unless
/// explicitly constrained below default; unconstrained up to `SAFE_MAX_COUNT`).
pub const DEFAULT_MAX_PANELS: usize = 512;
pub const DEFAULT_MAX_SHEETS: usize = 256;
pub const DEFAULT_MAX_GARMENTS: usize = 4096;
pub const DEFAULT_WORK_BUDGET: u32 = 32_000_000;
pub const DEFAULT_SCENE_CAST_BUDGET: u32 = 16_384;
pub const DEFAULT_VERTEX_BUDGET: u32 = 131_072;

// ============================================================================
// Deterministic Cross-Platform Math Helpers (`glam` + `libm`)
// ============================================================================

#[inline(always)]
pub(crate) fn sqrt_f32(x: f32) -> f32 {
    libm::sqrtf(x.max(0.0))
}

#[inline(always)]
pub(crate) fn vec_len(v: Vec3) -> f32 {
    sqrt_f32(v.length_squared())
}

#[inline(always)]
pub(crate) fn vec_limit(v: Vec3, max: f32) -> Vec3 {
    let sq = v.length_squared();
    if sq > max * max {
        v * (max / sqrt_f32(sq))
    } else {
        v
    }
}

#[inline(always)]
pub(crate) fn vec_unit(v: Vec3) -> Vec3 {
    v * (1.0 / vec_len(v).max(1e-8))
}

#[inline(always)]
pub(crate) fn rotate_xyzw(v: Vec3, q: [f32; 4]) -> Vec3 {
    let qv = Vec3::new(q[0], q[1], q[2]);
    let t = qv.cross(v) * 2.0;
    v + t * q[3] + qv.cross(t)
}

#[inline(always)]
pub(crate) fn unrotate_xyzw(v: Vec3, q: [f32; 4]) -> Vec3 {
    let qv = Vec3::new(-q[0], -q[1], -q[2]);
    let t = qv.cross(v) * 2.0;
    v + t * q[3] + qv.cross(t)
}

#[inline(always)]
pub(crate) fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = a;
    let [ax, ay, az, aw] = b;
    [
        w * ax + x * aw + y * az - z * ay,
        w * ay + y * aw + z * ax - x * az,
        w * az + z * aw + x * ay - y * ax,
        w * aw - x * ax - y * ay - z * az,
    ]
}

#[inline(always)]
pub(crate) fn quat_nlerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let sign = t.copysign(dot);
    let mut q = [0.0f32; 4];
    let mut n = 0.0f32;
    for i in 0..4 {
        q[i] = a[i] * (1.0 - t) + b[i] * sign;
        n += q[i] * q[i];
    }
    let inv = 1.0 / sqrt_f32(n).max(1e-8);
    q.map(|v| v * inv)
}

#[inline(always)]
pub(crate) fn pack_vec4(v: Vec3, w: f32) -> [f32; 4] {
    [v.x, v.y, v.z, w]
}

/// Canonical 32-bit FNV-1a token matching PsychoEngine's deterministic ID hashes.
#[inline]
pub fn fnv1a_32(label: &str) -> u32 {
    let mut hash = 2_166_136_261u32;
    for &b in label.as_bytes() {
        hash = (hash ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    hash
}

/// Normalize `-0.0` to `+0.0`.
#[inline(always)]
pub(crate) fn norm_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

// ============================================================================
// Runtime Metrics & Effective Fabric Parameters
// ============================================================================

/// Per-panel / per-sheet per-tick physical telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    pub air: Vec3,
    pub reaction: Vec3,
    pub torque: Vec3,
    pub center: Vec3,
    pub wind: Vec3,
    pub strain: [f32; 3],
    pub tension: f32,
    pub opening: f32,
    pub area: f32,
    pub pascals: f32,
    pub depth: f32,
    pub kinetic: f32,
    pub speed: f32,
    pub fixed: u32,
    pub contacts: u32,
    pub transferred: u32,
    pub requested: Vec3,
    pub clipped: u32,
}

/// Effective runtime pose of an owner entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityPose {
    pub translation: Vec3,
    pub rotation: [f32; 4],
}

impl Default for EntityPose {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// Resolved per-entity fabric parameters consumed by the split-leaf and indexed solvers.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelFabric {
    pub kind: u32,
    pub motif: u32,
    pub pins: u32,
    pub width: f32,
    pub hem: f32,
    pub height: f32,
    pub offset: Vec3,
    pub rotation: [f32; 4],
    pub camber: f32,
    pub wrap: f32,
    pub pleat: f32,
    pub trail: f32,
    pub ease: f32,
    pub density: f32,
    pub warp: f32,
    pub weft: f32,
    pub shear: f32,
    pub bend: f32,
    pub stitch: f32,
    pub damping: f32,
    pub wind: Vec3,
    pub climate: Vec3,
    pub advection: f32,
    pub pressure: f32,
    pub skin: f32,
    pub terrain: bool,
    pub collide_owner: bool,
    pub supports: [Option<String>; 2],
    pub friction: f32,
    pub clearance: f32,
    pub break_load: f32,
    pub transfer: f32,
    pub tint: Vec3,
    pub trim: Vec3,
}

impl From<&FabricComponent> for PanelFabric {
    fn from(f: &FabricComponent) -> Self {
        let width = f.width;
        let hem = if f.hem > 0.0 {
            f.hem.max(0.08)
        } else {
            width
        };
        Self {
            kind: f.kind,
            motif: f.motif,
            pins: f.pins,
            width,
            hem,
            height: f.height,
            offset: Vec3::from_array(f.offset),
            rotation: f.orientation,
            camber: f.camber,
            wrap: f.wrap,
            pleat: f.pleat,
            trail: f.trail,
            ease: f.ease,
            density: f.density,
            warp: f.warp,
            weft: f.weft,
            shear: f.shear,
            bend: f.bend,
            stitch: f.stitch,
            damping: f.damping,
            wind: Vec3::from_array(f.wind),
            climate: Vec3::from_array(f.climate),
            advection: f.advection,
            pressure: f.pressure,
            skin: f.skin,
            terrain: f.terrain,
            collide_owner: f.collide_owner,
            supports: f.supports.clone(),
            friction: f.friction,
            clearance: f.clearance,
            break_load: f.break_load,
            transfer: f.transfer,
            tint: Vec3::from_array(f.tint),
            trim: Vec3::from_array(f.trim),
        }
    }
}

impl PanelFabric {
    /// Apply global `ClothConfig` defaults/overrides (stiffness, damping, ambient wind).
    pub fn apply_global_config(&mut self, cfg: &ClothConfig) {
        if cfg.stiffness != 1.0 && cfg.stiffness > 0.0 {
            let inv = 1.0 / cfg.stiffness;
            self.warp *= inv;
            self.weft *= inv;
            self.shear *= inv;
            self.bend *= inv;
        }
        if cfg.damping != 1.0 {
            self.damping = (self.damping * cfg.damping).clamp(0.0, 50.0);
        }
        let extra_wind = Vec3::from_array(cfg.wind);
        if extra_wind != Vec3::ZERO {
            self.wind += extra_wind;
        }
    }
}

// ============================================================================
// Project-Level Configuration (`game.pluginConfigs["cloth"]`)
// ============================================================================

fn default_substeps() -> u32 {
    2
}
fn default_iterations() -> u32 {
    2
}
fn default_one() -> f32 {
    1.0
}
fn default_max_panels() -> usize {
    DEFAULT_MAX_PANELS
}
fn default_max_sheets() -> usize {
    DEFAULT_MAX_SHEETS
}
fn default_max_garments() -> usize {
    DEFAULT_MAX_GARMENTS
}
fn default_work_budget() -> u32 {
    DEFAULT_WORK_BUDGET
}
fn default_vertex_budget() -> u32 {
    DEFAULT_VERTEX_BUDGET
}
fn default_scene_cast_budget() -> u32 {
    DEFAULT_SCENE_CAST_BUDGET
}
fn default_identity_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// Project-level configuration stored under `game.pluginConfigs["cloth"]`.
///
/// Unconstrained by default (overflow-safe ceilings)
/// with sensible defaults and configurable budgets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ClothConfig {
    /// Default XPBD solver substeps per 60 Hz tick (default 2, up to 64).
    pub substeps: u32,
    /// Default XPBD constraint iterations per substep (default 2, up to 64).
    pub iterations: u32,
    /// Global cloth stiffness multiplier (`> 1.0` stiffer, `< 1.0` stretchier).
    pub stiffness: f32,
    /// Global aerodynamic/velocity damping multiplier (`1.0` = neutral).
    pub damping: f32,
    /// Optional project-wide ambient cloth wind vector in world m/s.
    pub wind: [f32; 3],
    /// Coupling scale applied to `AtmosphereField` / weather wind (0..=4).
    pub wind_coupling: f32,
    /// Dynamic cap on procedural 7x8 split-leaf panels (default 64, unconstrained up to `SAFE_MAX_COUNT`).
    pub max_panels: usize,
    /// Dynamic cap on indexed triangle-mesh cloth sheets (default 32, unconstrained up to `SAFE_MAX_COUNT`).
    pub max_sheets: usize,
    /// Dynamic cap on cosmetic wardrobe garments (default 512, unconstrained up to `SAFE_MAX_COUNT`).
    pub max_garments: usize,
    /// Aggregate per-tick indexed cloth solver work budget (default 32,000,000, up to `SAFE_MAX_U32`).
    pub work_budget: u32,
    /// Aggregate per-tick active cloth vertex budget (default 4,096, scales automatically with configured sheets/panels, up to `SAFE_MAX_U32`).
    #[serde(default = "default_vertex_budget")]
    pub vertex_budget: u32,
    /// Aggregate per-tick scene raycast/overlap budget for `sceneContact` sheets (default 1,024, up to `SAFE_MAX_U32`).
    #[serde(default = "default_scene_cast_budget")]
    pub scene_cast_budget: u32,
    /// Analytical sphere and capsule colliders shared with cloth simulation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<ClothColliderConfig>,
    /// Procedural split-leaf panels declared directly in project config.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<PanelConfig>,
    /// Cosmetic wardrobe garments declared directly in project config.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub garments: Vec<GarmentPresetConfig>,
}

impl Default for ClothConfig {
    fn default() -> Self {
        Self {
            substeps: default_substeps(),
            iterations: default_iterations(),
            stiffness: default_one(),
            damping: default_one(),
            wind: [0.0; 3],
            wind_coupling: default_one(),
            max_panels: default_max_panels(),
            max_sheets: default_max_sheets(),
            max_garments: default_max_garments(),
            work_budget: default_work_budget(),
            vertex_budget: default_vertex_budget(),
            scene_cast_budget: default_scene_cast_budget(),
            colliders: Vec::new(),
            panels: Vec::new(),
            garments: Vec::new(),
        }
    }
}

/// Analytical sphere or capsule collider (world-space or following an entity).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum ClothColliderConfig {
    Sphere {
        id: String,
        #[serde(default)]
        follow: Option<String>,
        center: [f32; 3],
        radius: f32,
    },
    Capsule {
        id: String,
        #[serde(default)]
        follow: Option<String>,
        a: [f32; 3],
        b: [f32; 3],
        radius: f32,
    },
}

/// Procedural split-leaf cloth panel declared directly in `ClothConfig.panels`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PanelConfig {
    pub id: String,
    /// Optional scene entity whose pose anchors this panel.
    pub follow: Option<String>,
    /// Fallback world-space anchor translation when `follow` is unset.
    pub position: [f32; 3],
    /// Fallback world-space anchor orientation when `follow` is unset.
    #[serde(default = "default_identity_quat")]
    pub rotation: [f32; 4],
    pub fabric: FabricComponent,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            follow: None,
            position: [0.0, 2.0, 0.0],
            rotation: default_identity_quat(),
            fabric: FabricComponent::default(),
        }
    }
}

/// Cosmetic garment entry declared directly in `ClothConfig.garments`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GarmentPresetConfig {
    pub id: String,
    /// Scene entity wearing this cosmetic garment (optional; uses `position`/`rotation` if None).
    pub actor: Option<String>,
    pub position: [f32; 3],
    #[serde(default = "default_identity_quat")]
    pub rotation: [f32; 4],
    pub garment: GarmentComponent,
}

impl Default for GarmentPresetConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            actor: None,
            position: [0.0, 1.5, 0.0],
            rotation: default_identity_quat(),
            garment: GarmentComponent::default(),
        }
    }
}

impl ClothConfig {
    /// The configuration with its places moved along with the origin of a streamed world. The
    /// authored one stays as it is, so its limits don't depend on where the origin is.
    pub fn placed(&self, frame: Vec3) -> Cow<'_, Self> {
        if frame == Vec3::ZERO {
            return Cow::Borrowed(self);
        }
        let by = frame.to_array();
        let mut out = self.clone();
        for panel in &mut out.panels {
            shift_place(&mut panel.position, by);
        }
        for garment in &mut out.garments {
            shift_place(&mut garment.position, by);
        }
        for collider in &mut out.colliders {
            match collider {
                ClothColliderConfig::Sphere { follow: None, center, .. } => shift_place(center, by),
                ClothColliderConfig::Capsule { follow: None, a, b, .. } => {
                    shift_place(a, by);
                    shift_place(b, by);
                }
                _ => {}
            }
        }
        Cow::Owned(out)
    }
}

fn valid_vec3(v: [f32; 3], lo: f32, hi: f32) -> bool {
    v.into_iter().all(|c| c.is_finite() && (lo..=hi).contains(&c))
}

fn valid_quat(q: [f32; 4]) -> bool {
    if !q.iter().all(|v| v.is_finite()) {
        return false;
    }
    let n2: f32 = q.iter().map(|v| v * v).sum();
    n2 == 0.0 || (0.99..=1.01).contains(&n2)
}

impl ClothConfig {
    /// Parse `game.pluginConfigs["cloth"]`, tolerating `null`/`true` (default config) or JSON object.
    pub fn from_value(value: &Value) -> Result<Self> {
        match value {
            Value::Null | Value::Bool(true) => Ok(Self::default()),
            Value::Bool(false) => Err("cloth plugin is explicitly disabled".into()),
            other => world::parse_json_value::<Self>(other)
                .map_err(|e| format!("invalid cloth plugin config: {e}")),
        }
    }

    pub fn from_project(project: &Project) -> Result<Option<Self>> {
        let Some(raw) = project.game.plugin_configs.get("cloth") else {
            return Ok(None);
        };
        if matches!(raw, Value::Bool(false)) {
            return Ok(None);
        }
        Self::from_value(raw).map(Some)
    }

    /// True if `pe-cloth` should activate for this project (zero-cost dormant otherwise).
    pub fn is_project_active(project: &Project) -> bool {
        if let Some(raw) = project.game.plugin_configs.get("cloth") {
            return !matches!(raw, Value::Bool(false));
        }
        project.scene.entities.iter().any(entity_has_cloth)
    }

    /// Auto-grow default (or larger) capacity budgets to fit all declared panels, sheets,
    /// and garments in `project` up to `SAFE_MAX_COUNT`, while preserving explicit small
    /// budgets configured below the default thresholds (e.g., `maxPanels: 2` in tests).
    pub fn auto_grow_for_project(&mut self, project: &Project) {
        let mut panel_count = self.panels.len();
        let mut sheet_count = 0usize;
        let mut garment_count = self.garments.len();
        for entity in &project.scene.entities {
            let has_surface = read_entity_component_raw(entity, "Surface").is_some()
                || read_entity_component_raw(entity, "MiniSurface").is_some();
            if read_entity_component_raw(entity, "Fabric").is_some() {
                if has_surface {
                    sheet_count += 1;
                } else {
                    panel_count += 1;
                }
            }
            if read_entity_component_raw(entity, "Garment").is_some() {
                garment_count += 1;
            }
            if let Some(raw) = read_entity_component_raw(entity, "Wardrobe")
                && let Ok(comp) = world::parse_json_value::<WardrobeComponent>(raw)
            {
                garment_count = garment_count.saturating_add(comp.count as usize);
            }
            if let Some(raw) = read_entity_component_raw(entity, "GarmentSet")
                && let Ok(comp) = world::parse_json_value::<GarmentSetComponent>(raw)
            {
                garment_count = garment_count.saturating_add(comp.count as usize);
            }
        }
        if self.max_panels >= DEFAULT_MAX_PANELS && panel_count <= SAFE_MAX_COUNT {
            self.max_panels = self.max_panels.max(panel_count);
        }
        if self.max_sheets >= DEFAULT_MAX_SHEETS && sheet_count <= SAFE_MAX_COUNT {
            self.max_sheets = self.max_sheets.max(sheet_count);
        }
        if self.max_garments >= DEFAULT_MAX_GARMENTS && garment_count <= SAFE_MAX_COUNT {
            self.max_garments = self.max_garments.max(garment_count);
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=64).contains(&self.substeps) {
            return Err("cloth.substeps must be within [1, 64]".into());
        }
        if !(1..=64).contains(&self.iterations) {
            return Err("cloth.iterations must be within [1, 64]".into());
        }
        if !self.stiffness.is_finite() || !(0.01..=100.0).contains(&self.stiffness) {
            return Err("cloth.stiffness must be within [0.01, 100]".into());
        }
        if !self.damping.is_finite() || !(0.0..=50.0).contains(&self.damping) {
            return Err("cloth.damping must be within [0, 50]".into());
        }
        if !valid_vec3(self.wind, -48.0, 48.0) {
            return Err("cloth.wind components must be within [-48, 48] m/s".into());
        }
        if !self.wind_coupling.is_finite() || !(0.0..=4.0).contains(&self.wind_coupling) {
            return Err("cloth.windCoupling must be within [0, 4]".into());
        }
        if !(1..=SAFE_MAX_COUNT).contains(&self.max_panels) {
            return Err(format!("cloth.maxPanels must be within [1, {SAFE_MAX_COUNT}]"));
        }
        if !(1..=SAFE_MAX_COUNT).contains(&self.max_sheets) {
            return Err(format!("cloth.maxSheets must be within [1, {SAFE_MAX_COUNT}]"));
        }
        if !(1..=SAFE_MAX_COUNT).contains(&self.max_garments) {
            return Err(format!("cloth.maxGarments must be within [1, {SAFE_MAX_COUNT}]"));
        }
        if !(1..=SAFE_MAX_U32).contains(&self.work_budget) {
            return Err(format!("cloth.workBudget must be within [1, {SAFE_MAX_U32}]"));
        }
        if !(1..=SAFE_MAX_U32).contains(&self.vertex_budget) {
            return Err(format!("cloth.vertexBudget must be within [1, {SAFE_MAX_U32}]"));
        }
        if !(1..=SAFE_MAX_U32).contains(&self.scene_cast_budget) {
            return Err(format!(
                "cloth.sceneCastBudget must be within [1, {SAFE_MAX_U32}]"
            ));
        }

        let mut collider_ids = BTreeSet::new();
        for (i, c) in self.colliders.iter().enumerate() {
            match c {
                ClothColliderConfig::Sphere {
                    id,
                    follow,
                    center,
                    radius,
                } => {
                    if !valid_id(id) || !collider_ids.insert(id.as_str()) {
                        return Err(format!("cloth.colliders[{i}]: invalid or duplicate id {id:?}"));
                    }
                    if follow.as_ref().is_some_and(|f| !valid_id(f)) {
                        return Err(format!("cloth.colliders[{i}]: invalid follow entity id"));
                    }
                    if !valid_vec3(*center, -10_000.0, 10_000.0)
                        || !radius.is_finite()
                        || !(0.001..=500.0).contains(radius)
                    {
                        return Err(format!("cloth.colliders[{i}]: invalid sphere geometry"));
                    }
                }
                ClothColliderConfig::Capsule {
                    id,
                    follow,
                    a,
                    b,
                    radius,
                } => {
                    if !valid_id(id) || !collider_ids.insert(id.as_str()) {
                        return Err(format!("cloth.colliders[{i}]: invalid or duplicate id {id:?}"));
                    }
                    if follow.as_ref().is_some_and(|f| !valid_id(f)) {
                        return Err(format!("cloth.colliders[{i}]: invalid follow entity id"));
                    }
                    if !valid_vec3(*a, -10_000.0, 10_000.0)
                        || !valid_vec3(*b, -10_000.0, 10_000.0)
                        || !radius.is_finite()
                        || !(0.001..=500.0).contains(radius)
                    {
                        return Err(format!("cloth.colliders[{i}]: invalid capsule geometry"));
                    }
                }
            }
        }

        let mut panel_ids = BTreeSet::new();
        for (i, p) in self.panels.iter().enumerate() {
            if !valid_id(&p.id) || !panel_ids.insert(p.id.as_str()) {
                return Err(format!("cloth.panels[{i}]: invalid or duplicate id {:?}", p.id));
            }
            if p.follow.as_ref().is_some_and(|f| !valid_id(f)) {
                return Err(format!("cloth.panels[{i}]: invalid follow entity id"));
            }
            if !valid_vec3(p.position, -10_000.0, 10_000.0) || !valid_quat(p.rotation) {
                return Err(format!("cloth.panels[{i}]: invalid position or rotation"));
            }
            p.fabric.validate()?;
        }
        if self.panels.len() > self.max_panels {
            return Err(format!(
                "cloth.panels ({}) exceeds cloth.maxPanels ({})",
                self.panels.len(),
                self.max_panels
            ));
        }

        let mut garment_ids = BTreeSet::new();
        for (i, g) in self.garments.iter().enumerate() {
            if !valid_id(&g.id) || !garment_ids.insert(g.id.as_str()) {
                return Err(format!("cloth.garments[{i}]: invalid or duplicate id {:?}", g.id));
            }
            if g.actor.as_ref().is_some_and(|a| !valid_id(a)) {
                return Err(format!("cloth.garments[{i}]: invalid actor entity id"));
            }
            if !valid_vec3(g.position, -10_000.0, 10_000.0) || !valid_quat(g.rotation) {
                return Err(format!("cloth.garments[{i}]: invalid position or rotation"));
            }
            g.garment.validate()?;
        }
        if self.garments.len() > self.max_garments {
            return Err(format!(
                "cloth.garments ({}) exceeds cloth.maxGarments ({})",
                self.garments.len(),
                self.max_garments
            ));
        }
        Ok(())
    }

    /// Collect structured `world::Issue` items for project validation (`SimPlugin::validate_project`
    /// and `AuthorPlugin::validate_project`).
    pub fn validate_project_issues(project: &Project) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut cfg = ClothConfig::default();
        if let Some(raw) = project.game.plugin_configs.get("cloth") {
            match Self::from_value(raw) {
                Ok(mut parsed) => {
                    parsed.auto_grow_for_project(project);
                    if let Err(msg) = parsed.validate() {
                        issues.push(Issue {
                            rule: "cloth.config".into(),
                            path: "game.pluginConfigs.cloth".into(),
                            message: msg,
                        });
                    }
                    cfg = parsed;
                }
                Err(msg) => {
                    if !matches!(raw, Value::Bool(false)) {
                        issues.push(Issue {
                            rule: "cloth.config".into(),
                            path: "game.pluginConfigs.cloth".into(),
                            message: msg,
                        });
                    }
                }
            }
        }

        let mut panel_count = cfg.panels.len();
        let mut sheet_count = 0usize;
        let mut garment_count = cfg.garments.len();
        for entity in &project.scene.entities {
            let has_surface = read_entity_component_raw(entity, "Surface").is_some()
                || read_entity_component_raw(entity, "MiniSurface").is_some();

            if let Some(raw) = read_entity_component_raw(entity, "Fabric") {
                match world::parse_json_value::<FabricComponent>(raw) {
                    Ok(comp) => {
                        if let Err(msg) = comp.validate() {
                            issues.push(Issue {
                                rule: "cloth.fabric".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.cloth.Fabric",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "cloth.fabric".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.cloth.Fabric",
                            entity.id
                        ),
                        message: format!("invalid cloth.Fabric: {e}"),
                    }),
                }
                if has_surface {
                    sheet_count += 1;
                } else {
                    panel_count += 1;
                }
            } else if has_surface {
                issues.push(Issue {
                    rule: "cloth.surface".into(),
                    path: format!("scene.entities.{}.components", entity.id),
                    message: format!(
                        "entity {} has cloth.Surface/MiniSurface without cloth.Fabric",
                        entity.id
                    ),
                });
            }

            if let Some(raw) = read_entity_component_raw(entity, "Garment") {
                garment_count += 1;
                match world::parse_json_value::<GarmentComponent>(raw) {
                    Ok(comp) => {
                        if let Err(msg) = comp.validate() {
                            issues.push(Issue {
                                rule: "cloth.garment".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.cloth.Garment",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "cloth.garment".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.cloth.Garment",
                            entity.id
                        ),
                        message: format!("invalid cloth.Garment: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Wardrobe") {
                match world::parse_json_value::<WardrobeComponent>(raw) {
                    Ok(comp) => {
                        garment_count += comp.count as usize;
                        if let Err(msg) = comp.validate() {
                            issues.push(Issue {
                                rule: "cloth.wardrobe".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.cloth.Wardrobe",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "cloth.wardrobe".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.cloth.Wardrobe",
                            entity.id
                        ),
                        message: format!("invalid cloth.Wardrobe: {e}"),
                    }),
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "GarmentSet") {
                match world::parse_json_value::<GarmentSetComponent>(raw) {
                    Ok(comp) => {
                        garment_count += comp.count as usize;
                        if let Err(msg) = comp.validate() {
                            issues.push(Issue {
                                rule: "cloth.garment_set".into(),
                                path: format!(
                                    "scene.entities.{}.components.PluginData.cloth.GarmentSet",
                                    entity.id
                                ),
                                message: msg,
                            });
                        }
                    }
                    Err(e) => issues.push(Issue {
                        rule: "cloth.garment_set".into(),
                        path: format!(
                            "scene.entities.{}.components.PluginData.cloth.GarmentSet",
                            entity.id
                        ),
                        message: format!("invalid cloth.GarmentSet: {e}"),
                    }),
                }
            }
        }

        if project.game.plugin_configs.get("cloth").is_none() {
            cfg.auto_grow_for_project(project);
        }
        if panel_count > cfg.max_panels {
            issues.push(Issue {
                rule: "cloth.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "cloth supports at most {} procedural panels (found {panel_count})",
                    cfg.max_panels
                ),
            });
        }
        if sheet_count > cfg.max_sheets {
            issues.push(Issue {
                rule: "cloth.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "cloth supports at most {} indexed cloth sheets (found {sheet_count})",
                    cfg.max_sheets
                ),
            });
        }
        if garment_count > cfg.max_garments {
            issues.push(Issue {
                rule: "cloth.capacity".into(),
                path: "scene.entities".into(),
                message: format!(
                    "cloth supports at most {} cosmetic garments (found {garment_count})",
                    cfg.max_garments
                ),
            });
        }

        issues
    }
}

/// Read a cloth component from `plugin_data["cloth.<Name>"]`.
pub fn read_entity_component_raw<'a>(entity: &'a Entity, short_name: &str) -> Option<&'a Value> {
    let key = format!("cloth.{short_name}");
    entity.components.plugin_data.get(&key)
}

/// Whether a model of the project may have cloth or hair that moves by itself: through
/// `liveCloth` or `liveGroom`, through strands from `groom`, or through the name of a fabric.
pub fn uses_live_models(project: &Project) -> bool {
    fn asks(value: &Value) -> bool {
        match value {
            Value::Object(map) => map.iter().any(|(key, v)| match key.as_str() {
                "liveCloth" | "cloth" | "liveGroom" | "groomSim" | "groom" => {
                    matches!(v, Value::Bool(true) | Value::Object(_))
                }
                _ => is_cloth_name(key) || asks(v),
            }),
            Value::Array(list) => list.iter().any(asks),
            Value::String(text) => is_cloth_name(text),
            _ => false,
        }
    }
    project.assets.values().any(|a| asks(&a.settings))
}

/// Names of fabric materials that move without `liveCloth`.
pub fn is_cloth_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("cloth_sim") || lower.contains("live_cloth") || lower.contains("xpbd_cloth") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| {
            matches!(
                tok,
                "cape"
                    | "cloak"
                    | "mantle"
                    | "drape"
                    | "banner"
                    | "flag"
                    | "curtain"
                    | "clothsim"
                    | "livecloth"
            )
        })
}

/// True when `entity` carries any `cloth.*` plugin_data entry.
pub fn entity_has_cloth(entity: &Entity) -> bool {
    entity
        .components
        .plugin_data
        .keys()
        .any(|k| k.starts_with("cloth."))
}

// ============================================================================
// Entity Components (`#[derive(PluginComponent)]`)
// ============================================================================

fn def_pins() -> u32 {
    1
}
fn def_width() -> f32 {
    1.4
}
fn def_height() -> f32 {
    1.8
}
fn def_density() -> f32 {
    0.32
}
fn def_warp() -> f32 {
    1.0e-5
}
fn def_weft() -> f32 {
    1.5e-5
}
fn def_shear() -> f32 {
    0.0005
}
fn def_bend() -> f32 {
    2.5
}
fn def_damping() -> f32 {
    1.6
}
fn def_climate() -> [f32; 3] {
    [0.0, 0.0, 3.0]
}
fn def_advection() -> f32 {
    1.0
}
fn def_pressure() -> f32 {
    1.18
}
fn def_skin() -> f32 {
    0.03
}
fn def_true() -> bool {
    true
}
fn def_friction() -> f32 {
    0.35
}
fn def_clearance() -> f32 {
    0.018
}
fn def_tint() -> [f32; 3] {
    [0.14, 0.31, 0.44]
}
fn def_trim() -> [f32; 3] {
    [0.84, 0.55, 0.22]
}
fn def_garment_dims() -> [f32; 4] {
    [0.6, 1.2, 0.12, 0.85]
}
fn def_garment_distance() -> [f32; 2] {
    [12.0, 40.0]
}
fn def_surface_version() -> u32 {
    1
}
fn def_contact_budget() -> u32 {
    64
}
fn def_collision_group() -> u32 {
    1
}
fn def_collision_mask() -> u32 {
    u32::MAX
}
fn def_teleport() -> f32 {
    3.0
}

/// Core cloth textile descriptor for both procedural split-leaf panels and indexed cloth sheets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Fabric",
    summary = "Directional cloth panel or indexed textile surface properties, wind coupling, tearable seam, and collision controls."
)]
#[serde(default, rename_all = "camelCase")]
pub struct FabricComponent {
    /// Visual style kind (`0` = banner/drape, `1` = pleated cloak/garment, `2` = translucent sail).
    #[pe(min = 0, max = 2)]
    pub kind: u32,
    /// Procedural weave/border/badge motif (`0..=6`).
    #[pe(min = 0, max = 6)]
    pub motif: u32,
    /// Edge/corner pin bitmask (`1` top, `2` left, `4` right, `8` bottom, `16..=128` corners).
    #[pe(min = 0, max = 255)]
    #[serde(default = "def_pins")]
    pub pins: u32,
    /// Top width in metres.
    #[pe(min = 0.08, max = 10.0)]
    #[serde(default = "def_width")]
    pub width: f32,
    /// Optional hem width in metres (`0` uses `width`).
    #[pe(min = 0.0, max = 10.0)]
    pub hem: f32,
    /// Hanging drop height in metres.
    #[pe(min = 0.08, max = 10.0)]
    #[serde(default = "def_height")]
    pub height: f32,
    /// Local anchor offset from owner pose in metres.
    #[pe(min = -20.0, max = 20.0)]
    pub offset: [f32; 3],
    /// Local XYZW orientation quaternion relative to owner pose.
    #[pe(min = -1.0, max = 1.0)]
    #[serde(default = "default_identity_quat")]
    pub orientation: [f32; 4],
    /// Rest camber depth in metres.
    #[pe(min = -2.0, max = 2.0)]
    pub camber: f32,
    /// Rest wrap curvature in metres.
    #[pe(min = -1.0, max = 1.0)]
    pub wrap: f32,
    /// Rest pleat amplitude in metres.
    #[pe(min = -0.25, max = 0.25)]
    pub pleat: f32,
    /// Rest trail offset in metres.
    #[pe(min = -2.0, max = 2.0)]
    pub trail: f32,
    /// Horizontal rest ease fraction.
    #[pe(min = -0.16, max = 0.4)]
    pub ease: f32,
    /// Areal fabric density in kg/m².
    #[pe(min = 0.01, max = 20.0)]
    #[serde(default = "def_density")]
    pub density: f32,
    /// Warp stretch compliance (m/N).
    #[pe(min = 0.0, max = 25.0)]
    #[serde(default = "def_warp")]
    pub warp: f32,
    /// Weft stretch compliance (m/N).
    #[pe(min = 0.0, max = 25.0)]
    #[serde(default = "def_weft")]
    pub weft: f32,
    /// Diagonal shear compliance (m/N).
    #[pe(min = 0.0, max = 25.0)]
    #[serde(default = "def_shear")]
    pub shear: f32,
    /// Bending compliance (m/N).
    #[pe(min = 0.0, max = 25.0)]
    #[serde(default = "def_bend")]
    pub bend: f32,
    /// Center seam stitch compliance (m/N).
    #[pe(min = 0.0, max = 25.0)]
    pub stitch: f32,
    /// Velocity damping rate (1/s).
    #[pe(min = 0.0, max = 50.0)]
    #[serde(default = "def_damping")]
    pub damping: f32,
    /// Direct local wind velocity in world m/s.
    #[pe(min = -40.0, max = 40.0)]
    pub wind: [f32; 3],
    /// Weather wind multiplier vector in m/s per unit stage weather wind.
    #[pe(min = -15.0, max = 15.0)]
    #[serde(default = "def_climate")]
    pub climate: [f32; 3],
    /// Atmospheric volume / `AtmosphereField` advection coupling factor.
    #[pe(min = 0.0, max = 3.0)]
    #[serde(default = "def_advection")]
    pub advection: f32,
    /// Normal aerodynamic pressure drag coefficient.
    #[pe(min = 0.0, max = 3.0)]
    #[serde(default = "def_pressure")]
    pub pressure: f32,
    /// Tangential skin friction coefficient.
    #[pe(min = 0.0, max = 0.45)]
    #[serde(default = "def_skin")]
    pub skin: f32,
    /// Whether cloth collides against world terrain.
    #[serde(default = "def_true")]
    pub terrain: bool,
    /// Whether cloth collides against its owner entity's rigid collider.
    pub collide_owner: bool,
    /// Up to two explicit support collider entity IDs.
    pub supports: [Option<String>; 2],
    /// Contact surface friction coefficient.
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "def_friction")]
    pub friction: f32,
    /// Contact thickness/clearance in metres.
    #[pe(min = 0.001, max = 0.25)]
    #[serde(default = "def_clearance")]
    pub clearance: f32,
    /// Center seam breaking tension in Newtons (`0` = unbreakable).
    #[pe(min = 0.0, max = 50000.0)]
    pub break_load: f32,
    /// Reaction force/torque transfer factor to dynamic bodies (`0..=1`).
    #[pe(min = 0.0, max = 1.0)]
    pub transfer: f32,
    /// Primary linear RGB cloth dye color.
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "def_tint")]
    pub tint: [f32; 3],
    /// Trim/border/emblem linear RGB color.
    #[pe(min = 0.0, max = 1.0)]
    #[serde(default = "def_trim")]
    pub trim: [f32; 3],
    // Live diagnostic fields mirrored on legacy scenes (optional on input).
    pub air: [f32; 3],
    pub reaction: [f32; 3],
    pub strain: [f32; 3],
    pub contacts: u32,
    pub torn: u32,
    pub opening: f32,
}

impl Default for FabricComponent {
    fn default() -> Self {
        Self {
            kind: 0,
            motif: 0,
            pins: def_pins(),
            width: def_width(),
            hem: 0.0,
            height: def_height(),
            offset: [0.0; 3],
            orientation: default_identity_quat(),
            camber: 0.0,
            wrap: 0.0,
            pleat: 0.0,
            trail: 0.0,
            ease: 0.0,
            density: def_density(),
            warp: def_warp(),
            weft: def_weft(),
            shear: def_shear(),
            bend: def_bend(),
            stitch: 0.0,
            damping: def_damping(),
            wind: [0.0; 3],
            climate: def_climate(),
            advection: def_advection(),
            pressure: def_pressure(),
            skin: def_skin(),
            terrain: def_true(),
            collide_owner: false,
            supports: [None, None],
            friction: def_friction(),
            clearance: def_clearance(),
            break_load: 0.0,
            transfer: 0.0,
            tint: def_tint(),
            trim: def_trim(),
            air: [0.0; 3],
            reaction: [0.0; 3],
            strain: [0.0; 3],
            contacts: 0,
            torn: 0,
            opening: 0.0,
        }
    }
}

impl FabricComponent {
    pub fn validate(&self) -> Result<()> {
        if self.kind > 2 || self.motif > 6 || self.pins > 255 {
            return Err("cloth.Fabric kind/motif/pins out of range".into());
        }
        if !self.width.is_finite()
            || !(0.08..=10.0).contains(&self.width)
            || !self.hem.is_finite()
            || !(0.0..=10.0).contains(&self.hem)
            || !self.height.is_finite()
            || !(0.08..=10.0).contains(&self.height)
            || !valid_vec3(self.offset, -20.0, 20.0)
            || !valid_quat(self.orientation)
            || !self.density.is_finite()
            || !(0.01..=20.0).contains(&self.density)
            || !valid_vec3(self.wind, -48.0, 48.0)
            || !valid_vec3(self.climate, -15.0, 15.0)
            || !self.advection.is_finite()
            || !(0.0..=3.0).contains(&self.advection)
            || !self.pressure.is_finite()
            || !(0.0..=3.0).contains(&self.pressure)
            || !self.skin.is_finite()
            || !(0.0..=0.45).contains(&self.skin)
            || !self.friction.is_finite()
            || !(0.0..=1.0).contains(&self.friction)
            || !self.clearance.is_finite()
            || !(0.0001..=0.25).contains(&self.clearance)
            || !self.break_load.is_finite()
            || !(0.0..=50_000.0).contains(&self.break_load)
            || !self.transfer.is_finite()
            || !(0.0..=1.0).contains(&self.transfer)
            || !valid_vec3(self.tint, 0.0, 4.0)
            || !valid_vec3(self.trim, 0.0, 4.0)
        {
            return Err("cloth.Fabric parameter out of valid range".into());
        }
        Ok(())
    }
}

/// Opt-in flag authorizing a dynamic rigid body to receive reaction impulses from external cloth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.ReactionBody",
    summary = "Authorizes a dynamic rigid body to accept reaction impulses from attached cloth."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ReactionBodyComponent {
    pub accept: bool,
}

/// Indexed triangle-mesh cloth topology and solver settings (`cloth.Surface` / `MiniSurface`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Surface",
    summary = "Indexed triangle-mesh rest geometry, edges, dihedral hinges, and XPBD solver configuration."
)]
#[serde(default, rename_all = "camelCase")]
pub struct SurfaceComponent {
    #[pe(min = 1, max = 1)]
    #[serde(default = "def_surface_version")]
    pub version: u32,
    pub topology: u32,
    pub binding: u32,
    #[pe(min = 3)]
    pub vertices: u32,
    #[pe(min = 1)]
    pub triangles: u32,
    #[pe(min = 0)]
    pub edges: u32,
    #[pe(min = 0)]
    pub bends: u32,
    pub rest: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub faces: Vec<u32>,
    pub links: Vec<u32>,
    pub hinges: Vec<u32>,
    pub directions: Vec<[f32; 2]>,
    #[serde(default = "def_true")]
    pub active: bool,
    #[serde(default = "def_true")]
    pub authority: bool,
    #[pe(min = 1, max = 64)]
    #[serde(default = "default_substeps")]
    pub substeps: u32,
    #[pe(min = 1, max = 64)]
    #[serde(default = "default_iterations")]
    pub iterations: u32,
    pub self_contact: bool,
    pub continuous: bool,
    pub scene_contact: bool,
    #[pe(min = 1)]
    #[serde(default = "def_contact_budget")]
    pub contact_budget: u32,
    #[serde(default = "def_collision_group")]
    pub collision_group: u32,
    #[serde(default = "def_collision_mask")]
    pub collision_mask: u32,
    #[pe(min = 0, max = 2)]
    pub quality: u32,
    #[pe(min = 0.01, max = 10000.0)]
    #[serde(default = "def_teleport")]
    pub teleport: f32,
    #[pe(min = -3.0, max = 3.0)]
    pub lift: f32,
    #[pe(min = 0, max = 5)]
    pub overlay: u32,
    pub rebase: [f32; 3],
    #[pe(min = 0.0, max = 1.0)]
    pub return_impulse: f32,
}

impl Default for SurfaceComponent {
    fn default() -> Self {
        Self {
            version: def_surface_version(),
            topology: 0,
            binding: 0,
            vertices: 0,
            triangles: 0,
            edges: 0,
            bends: 0,
            rest: Vec::new(),
            uv: Vec::new(),
            faces: Vec::new(),
            links: Vec::new(),
            hinges: Vec::new(),
            directions: Vec::new(),
            active: true,
            authority: true,
            substeps: default_substeps(),
            iterations: default_iterations(),
            self_contact: false,
            continuous: false,
            scene_contact: false,
            contact_budget: def_contact_budget(),
            collision_group: def_collision_group(),
            collision_mask: def_collision_mask(),
            quality: 0,
            teleport: def_teleport(),
            lift: 0.0,
            overlay: 0,
            rebase: [0.0; 3],
            return_impulse: 0.0,
        }
    }
}

/// Per-vertex and per-edge anisotropic textile material channels (`cloth.Textile`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Textile",
    summary = "Per-vertex fabric properties, nodal masses, directional compliance, bend stiffness, grain, and region masks."
)]
#[serde(default, rename_all = "camelCase")]
pub struct TextileComponent {
    pub fabric: Vec<[f32; 4]>,
    pub mass: Vec<f32>,
    pub compliance: Vec<[f32; 4]>,
    pub bend: Vec<f32>,
    pub grain: Vec<[f32; 2]>,
    pub region: Vec<u32>,
    pub edge_group: Vec<u32>,
}

/// Named, weighted rigid/world/bone/socket attachment groups (`cloth.Anchors`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Anchors",
    summary = "Weighted pin, tether, drive, backstop, and skeletal bone/socket attachments for indexed cloth."
)]
#[serde(default, rename_all = "camelCase")]
pub struct AnchorsComponent {
    #[pe(min = 0)]
    pub count: u32,
    pub ids: Vec<u32>,
    pub targets: Vec<Option<String>>,
    pub spaces: Vec<u32>,
    pub nodes: Vec<u32>,
    pub parts: Vec<u32>,
    pub assets: Vec<u32>,
    pub mesh_words: Vec<u32>,
    pub modes: Vec<u32>,
    pub auto: Vec<bool>,
    pub params: Vec<[f32; 4]>,
    pub slots: Vec<u32>,
    pub local: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    pub weight: Vec<f32>,
}

/// Tearable seam stitch chains between boundary node pairs (`cloth.Stitches`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Stitches",
    summary = "Tearable boundary stitch pairs with per-segment compliance, breaking tension, and overload duration."
)]
#[serde(default, rename_all = "camelCase")]
pub struct StitchesComponent {
    #[pe(min = 0)]
    pub count: u32,
    pub seam: Vec<u32>,
    pub segment: Vec<u32>,
    pub pairs: Vec<u32>,
    pub compliance: Vec<f32>,
    pub load: Vec<f32>,
    pub duration: Vec<u32>,
}

/// Dense render-mesh barycentric binding table for indexed cloth (`cloth.Render`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Render",
    summary = "Render-mesh UVs, barycentric triangle bindings, and packed face indices for indexed cloth."
)]
#[serde(default, rename_all = "camelCase")]
pub struct RenderComponent {
    #[pe(min = 0)]
    pub vertices: u32,
    #[pe(min = 0)]
    pub triangles: u32,
    pub uv: Vec<[f32; 2]>,
    pub map_a: Vec<[f32; 4]>,
    pub map_b: Vec<[f32; 4]>,
    pub faces: Vec<u32>,
    /// Optional unpacked 32-bit triangle vertex indices (`3 * triangles`) used when
    /// `vertices > 1024` (exceeding 10-bit packed `faces`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub indices: Vec<u32>,
    /// Optional explicit 32-bit display triangle vertex triples (`[a, b, c]`) used when
    /// `QualityRange.reconstruct > 0` so reconstructed display meshes with `> 96` vertices
    /// (up to `SAFE_MAX_COUNT`) avoid legacy base-96 `map[v][0]` packing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub display_faces: Vec<[u32; 3]>,
}

/// Render-vertex remap slot projecting cloth onto a bound visual mesh (`cloth.Scatter`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Scatter",
    summary = "Maps simulated indexed cloth render vertices into a bound mesh deformation slot."
)]
#[serde(default, rename_all = "camelCase")]
pub struct ScatterComponent {
    pub slot: u32,
    #[pe(min = 0)]
    pub count: u32,
    pub map: Vec<u32>,
}

/// Cached seekable playback frame for cosmetic cloth (`cloth.Playback`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Playback",
    summary = "Precomputed cosmetic cloth sample for deterministic clip playback and distance caching."
)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaybackComponent {
    pub enabled: bool,
    pub solver: u32,
    pub topology: u32,
    pub binding: u32,
    pub sample_tick: u32,
    pub origin: [f32; 3],
    pub previous_origin: [f32; 3],
    pub current: Vec<[f32; 3]>,
    pub previous: Vec<[f32; 3]>,
    pub wind: [f32; 3],
    pub pressure: f32,
    pub pinned: Vec<bool>,
    pub events: u32,
    pub discontinuity: bool,
    pub opened: Vec<u32>,
}

/// Independent cosmetic GPU-draped garment anchored on an entity or rig joint (`cloth.Garment`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Garment",
    summary = "Cosmetic GPU-draped cape or mantle anchored to an entity or skeletal joint."
)]
#[serde(default, rename_all = "camelCase")]
pub struct GarmentComponent {
    #[pe(min = -20.0, max = 20.0)]
    pub offset: [f32; 3],
    #[pe(min = -1.0, max = 1.0)]
    #[serde(default = "default_identity_quat")]
    pub orientation: [f32; 4],
    /// `[topWidth, lengthY, dropZ, hemWidth]` in metres.
    #[pe(min = -10.0, max = 10.0)]
    #[serde(default = "def_garment_dims")]
    pub dimensions: [f32; 4],
    #[pe(min = 0.0, max = 4.0)]
    #[serde(default = "def_tint")]
    pub tint: [f32; 3],
    #[pe(min = 0.0, max = 4.0)]
    #[serde(default = "def_trim")]
    pub trim: [f32; 3],
    #[pe(min = -48.0, max = 48.0)]
    pub wind: [f32; 3],
    /// `[nearDistance, farDistance]` LOD hysteresis thresholds in metres.
    #[pe(min = 0.1, max = 500.0)]
    #[serde(default = "def_garment_distance")]
    pub distance: [f32; 2],
    #[pe(min = 0, max = 3)]
    pub motif: u32,
    #[pe(min = 0, max = 127)]
    pub damage: u32,
    /// Optional `[partKey, assetKey, nodeIndex]` skeletal anchor address.
    pub joint: [u32; 3],
    /// Optional 8-word mesh identity fingerprint for skeletal joint anchoring.
    pub mesh: [u32; 8],
}

impl Default for GarmentComponent {
    fn default() -> Self {
        Self {
            offset: [0.0; 3],
            orientation: default_identity_quat(),
            dimensions: def_garment_dims(),
            tint: def_tint(),
            trim: def_trim(),
            wind: [0.0; 3],
            distance: def_garment_distance(),
            motif: 0,
            damage: 0,
            joint: [0; 3],
            mesh: [0; 8],
        }
    }
}

impl GarmentComponent {
    pub fn validate(&self) -> Result<()> {
        let [w, h, drop, hem] = self.dimensions;
        if !self.dimensions.iter().all(|v| v.is_finite())
            || w <= 0.0
            || h <= 0.0
            || hem <= 0.0
            || w.max(h).max(hem) > 10.0
            || drop.abs() > 10.0
        {
            return Err("cloth.Garment dimensions out of valid range".into());
        }
        if !self.distance.iter().all(|v| v.is_finite())
            || self.distance[0] <= 0.0
            || self.distance[1] <= self.distance[0]
        {
            return Err("cloth.Garment distance requires 0 < near < far".into());
        }
        if self.motif > 3 || self.damage > 127 {
            return Err("cloth.Garment motif (0..=3) or damage (0..=127) out of range".into());
        }
        if !valid_vec3(self.offset, -20.0, 20.0)
            || !valid_quat(self.orientation)
            || !valid_vec3(self.tint, 0.0, 4.0)
            || !valid_vec3(self.trim, 0.0, 4.0)
            || !valid_vec3(self.wind, -48.0, 48.0)
        {
            return Err("cloth.Garment vector/orientation parameter out of range".into());
        }
        Ok(())
    }
}

/// Crowd wardrobe batch component driving many cosmetic garments in one table (`cloth.Wardrobe`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Wardrobe",
    summary = "Batched crowd cosmetic wardrobe driving multiple actor garments with shared wind and LOD thresholds."
)]
#[serde(default, rename_all = "camelCase")]
pub struct WardrobeComponent {
    pub count: u32,
    pub actors: Vec<Option<String>>,
    pub offset: Vec<[f32; 3]>,
    pub dimensions: Vec<[f32; 4]>,
    pub tint: Vec<[f32; 3]>,
    pub trim: Vec<[f32; 3]>,
    pub motif: Vec<u32>,
    pub damage: Vec<u32>,
    pub wind: [f32; 3],
    pub near: f32,
    pub far: f32,
}

impl WardrobeComponent {
    pub fn validate(&self) -> Result<()> {
        if !self.near.is_finite() || !self.far.is_finite() || self.far <= self.near {
            return Err("cloth.Wardrobe requires far > near".into());
        }
        if !valid_vec3(self.wind, -48.0, 48.0) {
            return Err("cloth.Wardrobe wind out of [-48, 48] m/s".into());
        }
        Ok(())
    }
}

/// Shared cosmetic garment recipe instanced across multiple actors with per-actor dye/motif/damage (`cloth.GarmentSet`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.GarmentSet",
    summary = "Shared cosmetic garment geometry instanced over a group of actors with per-actor tints and slots."
)]
#[serde(default, rename_all = "camelCase")]
pub struct GarmentSetComponent {
    pub count: u32,
    pub actors: Vec<Option<String>>,
    pub slots: Vec<u32>,
    pub tint: Vec<[f32; 3]>,
    pub motif: Vec<u32>,
    pub damage: Vec<u32>,
    pub offset: [f32; 3],
    #[serde(default = "default_identity_quat")]
    pub orientation: [f32; 4],
    #[serde(default = "def_garment_dims")]
    pub dimensions: [f32; 4],
    #[serde(default = "def_trim")]
    pub trim: [f32; 3],
    pub wind: [f32; 3],
    #[serde(default = "def_garment_distance")]
    pub distance: [f32; 2],
    pub joint: [u32; 3],
    pub mesh: [u32; 8],
}

impl Default for GarmentSetComponent {
    fn default() -> Self {
        Self {
            count: 0,
            actors: Vec::new(),
            slots: Vec::new(),
            tint: Vec::new(),
            motif: Vec::new(),
            damage: Vec::new(),
            offset: [0.0; 3],
            orientation: default_identity_quat(),
            dimensions: def_garment_dims(),
            trim: def_trim(),
            wind: [0.0; 3],
            distance: def_garment_distance(),
            joint: [0; 3],
            mesh: [0; 8],
        }
    }
}

impl GarmentSetComponent {
    pub fn validate(&self) -> Result<()> {
        let [w, h, drop, hem] = self.dimensions;
        if w <= 0.0 || h <= 0.0 || hem <= 0.0 || w.max(h).max(hem) > 10.0 || drop.abs() > 10.0 {
            return Err("cloth.GarmentSet dimensions out of range".into());
        }
        if self.distance[0] <= 0.0 || self.distance[1] <= self.distance[0] {
            return Err("cloth.GarmentSet distance requires 0 < near < far".into());
        }
        Ok(())
    }
}

/// Optional pre-integration support pose for continuous swept capsule contacts on tick 1 (`cloth.SupportStart`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.SupportStart",
    summary = "Pre-integration support collider pose for first-tick continuous swept collision."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SupportStartComponent {
    pub tick: u32,
    pub translation: [f32; 3],
    #[serde(default = "default_identity_quat")]
    pub rotation: [f32; 4],
}

impl Default for SupportStartComponent {
    fn default() -> Self {
        Self {
            tick: 0,
            translation: [0.0; 3],
            rotation: default_identity_quat(),
        }
    }
}

/// Cosmetic LOD quality tier controller with upper/lower mesh projection (`cloth.QualityRange`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.QualityRange",
    summary = "Distance-driven cosmetic LOD tier switching and distant clip continuation settings."
)]
#[serde(default, rename_all = "camelCase")]
pub struct QualityRangeComponent {
    pub distance: f32,
    pub near: f32,
    pub far: f32,
    pub distant: [f32; 2],
    pub selected: bool,
    pub at_distance: bool,
    pub capture: bool,
    pub representation: u32,
    pub refusal: u32,
    pub reconstruct: u32,
    pub identity: [u32; 4],
    pub marker: [u32; 2],
    pub inward: Vec<u32>,
    pub outward: Vec<u32>,
    /// Optional unpacked 32-bit projection vertex triples (`[i, k, l]`) corresponding to
    /// `to_upper` / `to_lower`, lifting the legacy 8-bit (`<= 255` vertex) packing limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inward_triples: Vec<[u32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outward_triples: Vec<[u32; 3]>,
    pub to_lower: Vec<[f32; 3]>,
    pub to_upper: Vec<[f32; 3]>,
}

impl QualityRangeComponent {
    pub fn inward_len(&self) -> usize {
        if !self.inward_triples.is_empty() {
            self.inward_triples.len()
        } else {
            self.inward.len()
        }
    }

    pub fn outward_len(&self) -> usize {
        if !self.outward_triples.is_empty() {
            self.outward_triples.len()
        } else {
            self.outward.len()
        }
    }

    pub fn inward_triple(&self, idx: usize) -> Result<[u32; 3]> {
        if !self.inward_triples.is_empty() {
            self.inward_triples
                .get(idx)
                .copied()
                .ok_or_else(|| "cloth QualityRange inward_triples too short".into())
        } else {
            let ids = self
                .inward
                .get(idx)
                .copied()
                .ok_or_else(|| "cloth QualityRange inward map too short".to_string())?;
            if ids >> 24 != 0 {
                return Err("cloth QualityRange projection packed indices overflow".into());
            }
            Ok([ids & 255, (ids >> 8) & 255, (ids >> 16) & 255])
        }
    }

    pub fn outward_triple(&self, idx: usize) -> Result<[u32; 3]> {
        if !self.outward_triples.is_empty() {
            self.outward_triples
                .get(idx)
                .copied()
                .ok_or_else(|| "cloth QualityRange outward_triples too short".into())
        } else {
            let ids = self
                .outward
                .get(idx)
                .copied()
                .ok_or_else(|| "cloth QualityRange outward map too short".to_string())?;
            if ids >> 24 != 0 {
                return Err("cloth QualityRange projection packed indices overflow".into());
            }
            Ok([ids & 255, (ids >> 8) & 255, (ids >> 16) & 255])
        }
    }
}

/// Presentation-only cubic edge curve stencil table for dense render meshes (`cloth.EdgeCurves`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.EdgeCurves",
    summary = "Presentation-only cubic edge-curve interpolation stencils for high-density cloth render meshes."
)]
#[serde(default, rename_all = "camelCase")]
pub struct EdgeCurvesComponent {
    pub topology: u32,
    pub vertices: u32,
    pub amount: f32,
    pub map: Vec<u32>,
}

/// 32x32 one-bit heraldic/printed emblem bitmap rendered on an indexed cloth surface (`cloth.Emblem`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, PluginComponent)]
#[pe(
    name = "cloth.Emblem",
    summary = "32x32 1-bit emblem bitmap rendered onto the central 70% of an indexed cloth panel."
)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct EmblemComponent {
    pub rows: Vec<u32>,
}
