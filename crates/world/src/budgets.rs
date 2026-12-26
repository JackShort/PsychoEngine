//! Project-level authoritative budget overrides (`game.budgets`).
//!
//! Follows an **unconstrained by default** philosophy:
//! - Omitting `game.budgets` imposes **no artificial caps** on entities,
//!   physics bodies, SDK slots, receiving/changed actors, geometry vertices or
//!   indices, particles, or asset/audio counts and sizes (bounded only by
//!   overflow-safe limits and live hardware).
//! - Developers who want strict browser/WebGPU guardrails during authoring can
//!   opt into `profile: "web"` (or `target: "web"`), or set any explicit numeric
//!   budget fields they want enforced.
//! - Named profiles: `"default"` / `"unconstrained"`, `"web"`, `"tactical"`,
//!   `"large"`, `"desktop"` / `"native"`, and `"ultra"`.
//! - `export.web` blocks projects explicitly marked `target: "native"` and
//!   `build.plan` reports advisory `webPortabilityWarnings` whenever actual
//!   project content or explicit overrides exceed baseline browser guidance.
//!
//! All limits stay deterministic across machines (never mutated by host
//! hardware capabilities in simulation).

use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const DEFAULT_SDK_SLOTS: usize = 1_024;
pub const MAX_SDK_SLOTS: usize = 16_384;
pub const DEFAULT_RECEIVING_ACTORS: usize = 512;
pub const MAX_RECEIVING_ACTORS: usize = 4_096;
pub const DEFAULT_ACTOR_CHANGES: usize = 512;
pub const MAX_ACTOR_CHANGES: usize = 4_096;

pub const DEFAULT_WORLD_ENTITIES: usize = 16_384;
pub const DEFAULT_WORLD_BODIES: usize = crate::physics::MAX_BODIES;

pub const DEFAULT_GEOMETRY_VERTICES: usize = 2_400_000;
pub const MAX_GEOMETRY_VERTICES: usize = 8_000_000;
pub const DEFAULT_GEOMETRY_INDICES: usize = 5_400_000;
pub const MAX_GEOMETRY_INDICES: usize = 18_000_000;

pub const DEFAULT_PARTICLE_EMITTERS: usize = 128;
pub const MAX_PARTICLE_EMITTERS: usize = 2_048;
pub const DEFAULT_PARTICLE_SLOTS: u32 = 32_768;
pub const MAX_PARTICLE_SLOTS: u32 = 262_144;
pub const DEFAULT_PARTICLE_PER_EMITTER: u32 = 8_192;
pub const MAX_PARTICLE_PER_EMITTER: u32 = 65_536;

pub const DEFAULT_ASSET_MAX_FILE_BYTES: u64 = 24 * 1024 * 1024;
pub const DEFAULT_ASSET_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
pub const DEFAULT_ASSET_MAX_COUNT: usize = 1_024;
pub const DEFAULT_AUDIO_MAX_FILES: usize = 32;
pub const DEFAULT_AUDIO_MAX_DECODED_BYTES: u64 = 24 * 1024 * 1024;
pub const DEFAULT_AUDIO_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const DEFAULT_AUDIO_MAX_STREAM_BYTES: u64 = 48 * 1024 * 1024;
pub const DEFAULT_AUDIO_MAX_SECONDS: u64 = 180;

/// Pairs of overlapping bodies that every world may have in one tick. Without a
/// budget of its own a project gets this many, or 64 for each body if that is more.
pub const DEFAULT_WORLD_PAIRS: usize = 64 * DEFAULT_WORLD_BODIES;

/// Overflow-safe upper bound for `usize` counts across both 32-bit Wasm and 64-bit native.
pub const SAFE_MAX_COUNT: usize = (u32::MAX / 2) as usize;
/// Overflow-safe upper bound for `u32` counts.
pub const SAFE_MAX_U32: u32 = u32::MAX / 2;
/// Overflow-safe upper bound for `u64` byte budgets (1 TiB).
pub const SAFE_MAX_BYTES: u64 = 1024 * 1024 * 1024 * 1024;
/// Overflow-safe upper bound for audio durations in seconds.
pub const SAFE_MAX_SECONDS: u64 = u32::MAX as u64;

/// Sentinel value representing an unconstrained count budget (default when omitted).
pub const UNLIMITED_COUNT: usize = SAFE_MAX_COUNT;
/// Sentinel value representing an unconstrained `u32` budget (default when omitted).
pub const UNLIMITED_U32: u32 = SAFE_MAX_U32;
/// Sentinel value representing an unconstrained byte budget (default when omitted).
pub const UNLIMITED_BYTES: u64 = SAFE_MAX_BYTES;
/// Sentinel value representing an unconstrained duration budget (default when omitted).
pub const UNLIMITED_SECONDS: u64 = SAFE_MAX_SECONDS;

/// Fraction of a configured budget at or above which telemetry/export reports emit a warning.
pub const WARN_RATIO: f64 = 0.85;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BudgetTarget {
    /// Unconstrained default: no artificial authoring caps enforced; compatible
    /// with both native and web exports (with advisory web portability checks).
    #[default]
    #[serde(alias = "unconstrained")]
    Any,
    /// Opt-in browser/WebGPU target: defaults to conservative web-safe limits.
    Web,
    /// Native-only desktop/console target (excluded from `export.web`).
    Native,
}

impl BudgetTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Web => "web",
            Self::Native => "native",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RenderTier {
    Mobile,
    Compact,
    #[default]
    Standard,
    High,
    Ultra,
}

/// Depth layers of the sun: near, far, two distant and one of close detail.
pub const SUN_LAYERS: u64 = 5;

/// Default shadow pool: the live sun layers and local light atlas at their
/// full size, and one copy of each for casters that stand still.
pub const fn shadow_pool_mib(sun_edge: u32, atlas_edge: u32) -> u32 {
    let texels = SUN_LAYERS * (sun_edge as u64).pow(2) + (atlas_edge as u64).pow(2);
    (2 * 4 * texels).div_ceil(1 << 20) as u32
}

impl RenderTier {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "mobile" => Ok(Self::Mobile),
            "compact" => Ok(Self::Compact),
            "standard" => Ok(Self::Standard),
            "high" => Ok(Self::High),
            "ultra" => Ok(Self::Ultra),
            other => Err(format!(
                "unknown game.budgets.rendering.tier {other:?}; choose \"mobile\", \"compact\", \"standard\", \"high\" or \"ultra\""
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mobile => "mobile",
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    pub fn defaults(self) -> ResolvedRenderingBudgets {
        match self {
            Self::Mobile => ResolvedRenderingBudgets {
                tier: self,
                sun_shadow: 768,
                local_shadow_atlas: 1024,
                virtual_cache_mib: 0,
                texture_pool_mib: 0,
                geometry_pool_mib: 24,
                shadow_pool_mib: shadow_pool_mib(768, 1024),
                cut_indices: 1 << 19,
                gpu_budget_mib: 192,
            },
            Self::Compact => ResolvedRenderingBudgets {
                tier: self,
                sun_shadow: 1024,
                local_shadow_atlas: 2048,
                virtual_cache_mib: 0,
                texture_pool_mib: 0,
                geometry_pool_mib: 48,
                shadow_pool_mib: shadow_pool_mib(1024, 2048),
                cut_indices: 1 << 20,
                gpu_budget_mib: 192,
            },
            Self::Standard => ResolvedRenderingBudgets {
                tier: self,
                sun_shadow: 2048,
                local_shadow_atlas: 4096,
                virtual_cache_mib: 64,
                texture_pool_mib: 600,
                geometry_pool_mib: 128,
                shadow_pool_mib: shadow_pool_mib(2048, 4096),
                cut_indices: 2 << 20,
                gpu_budget_mib: 384,
            },
            Self::High => ResolvedRenderingBudgets {
                tier: self,
                sun_shadow: 4096,
                local_shadow_atlas: 8192,
                virtual_cache_mib: 256,
                texture_pool_mib: 1000,
                geometry_pool_mib: 512,
                shadow_pool_mib: shadow_pool_mib(4096, 8192),
                cut_indices: 8 << 20,
                gpu_budget_mib: 2048,
            },
            Self::Ultra => ResolvedRenderingBudgets {
                tier: self,
                sun_shadow: 4096,
                local_shadow_atlas: 8192,
                virtual_cache_mib: 512,
                texture_pool_mib: 3000,
                geometry_pool_mib: 1024,
                shadow_pool_mib: shadow_pool_mib(4096, 8192),
                cut_indices: 16 << 20,
                gpu_budget_mib: 4096,
            },
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Budgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<BudgetTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub simulation: Option<SimulationBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub world: Option<WorldBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<GeometryBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub particles: Option<ParticleBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets: Option<AssetBudgets>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendering: Option<RenderingBudgets>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SimulationBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdk_slots: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiving_actors: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor_changes: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct WorldBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entities: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bodies: Option<usize>,
    /// Pairs of bodies that may overlap in one tick.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairs: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct GeometryBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertices: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indices: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct ParticleBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emitters: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slots: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_emitter: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct AssetBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_file_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_assets: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_files: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_decoded_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_file_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_stream_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_audio_seconds: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderingBudgets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sun_shadow: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_shadow_atlas: Option<u32>,
    #[serde(rename = "virtualCacheMiB", skip_serializing_if = "Option::is_none")]
    pub virtual_cache_mib: Option<u32>,
    #[serde(rename = "texturePoolMiB", skip_serializing_if = "Option::is_none")]
    pub texture_pool_mib: Option<u32>,
    #[serde(rename = "geometryPoolMiB", skip_serializing_if = "Option::is_none")]
    pub geometry_pool_mib: Option<u32>,
    #[serde(rename = "shadowPoolMiB", skip_serializing_if = "Option::is_none")]
    pub shadow_pool_mib: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_indices: Option<u32>,
    #[serde(rename = "gpuBudgetMiB", skip_serializing_if = "Option::is_none")]
    pub gpu_budget_mib: Option<u32>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedBudgets {
    pub target: BudgetTarget,
    pub simulation: ResolvedSimulationBudgets,
    pub world: ResolvedWorldBudgets,
    pub geometry: ResolvedGeometryBudgets,
    pub particles: ResolvedParticleBudgets,
    pub assets: ResolvedAssetBudgets,
    pub rendering: ResolvedRenderingBudgets,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedSimulationBudgets {
    pub sdk_slots: usize,
    pub receiving_actors: usize,
    pub actor_changes: usize,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedWorldBudgets {
    pub entities: usize,
    pub bodies: usize,
    /// None follows the number of bodies.
    pub pairs: Option<usize>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedGeometryBudgets {
    pub vertices: usize,
    pub indices: usize,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedParticleBudgets {
    pub emitters: usize,
    pub slots: u32,
    pub per_emitter: u32,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedAssetBudgets {
    pub max_file_bytes: u64,
    pub total_bytes: u64,
    pub max_assets: usize,
    pub max_audio_files: usize,
    pub max_audio_decoded_bytes: u64,
    pub max_audio_file_bytes: u64,
    pub max_audio_stream_bytes: u64,
    pub max_audio_seconds: u64,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedRenderingBudgets {
    pub tier: RenderTier,
    pub sun_shadow: u32,
    pub local_shadow_atlas: u32,
    #[serde(rename = "virtualCacheMiB")]
    /// The part of the texture pool that virtual tiles may take.
    pub virtual_cache_mib: u32,
    /// Streamed texture detail: virtual tiles and 1K and 2K material arrays.
    #[serde(rename = "texturePoolMiB")]
    pub texture_pool_mib: u32,
    #[serde(rename = "geometryPoolMiB")]
    pub geometry_pool_mib: u32,
    /// Sun and local light depth, live and saved.
    #[serde(rename = "shadowPoolMiB")]
    pub shadow_pool_mib: u32,
    pub cut_indices: u32,
    #[serde(rename = "gpuBudgetMiB")]
    pub gpu_budget_mib: u32,
}

impl Default for ResolvedSimulationBudgets {
    fn default() -> Self {
        Self {
            sdk_slots: UNLIMITED_COUNT,
            receiving_actors: UNLIMITED_COUNT,
            actor_changes: UNLIMITED_COUNT,
        }
    }
}

impl Default for ResolvedWorldBudgets {
    fn default() -> Self {
        Self {
            entities: UNLIMITED_COUNT,
            bodies: UNLIMITED_COUNT,
            pairs: None,
        }
    }
}

impl Default for ResolvedGeometryBudgets {
    fn default() -> Self {
        Self {
            vertices: UNLIMITED_COUNT,
            indices: UNLIMITED_COUNT,
        }
    }
}

impl Default for ResolvedParticleBudgets {
    fn default() -> Self {
        Self {
            emitters: UNLIMITED_COUNT,
            slots: UNLIMITED_U32,
            per_emitter: UNLIMITED_U32,
        }
    }
}

impl Default for ResolvedAssetBudgets {
    fn default() -> Self {
        Self {
            max_file_bytes: UNLIMITED_BYTES,
            total_bytes: UNLIMITED_BYTES,
            max_assets: UNLIMITED_COUNT,
            max_audio_files: UNLIMITED_COUNT,
            max_audio_decoded_bytes: UNLIMITED_BYTES,
            max_audio_file_bytes: UNLIMITED_BYTES,
            max_audio_stream_bytes: UNLIMITED_BYTES,
            max_audio_seconds: UNLIMITED_SECONDS,
        }
    }
}

impl Default for ResolvedRenderingBudgets {
    fn default() -> Self {
        RenderTier::Standard.defaults()
    }
}

impl Default for ResolvedBudgets {
    fn default() -> Self {
        Self {
            target: BudgetTarget::Any,
            simulation: ResolvedSimulationBudgets::default(),
            world: ResolvedWorldBudgets::default(),
            geometry: ResolvedGeometryBudgets::default(),
            particles: ResolvedParticleBudgets::default(),
            assets: ResolvedAssetBudgets::default(),
            rendering: ResolvedRenderingBudgets::default(),
        }
    }
}

impl ResolvedParticleBudgets {
    /// True when particle budgets are not artificially capped.
    pub fn is_unconstrained(self) -> bool {
        self.slots >= UNLIMITED_U32
    }
}

impl ResolvedSimulationBudgets {
    /// True when simulation actor/change counts are not artificially capped.
    pub fn is_unconstrained(self) -> bool {
        self.receiving_actors >= UNLIMITED_COUNT && self.actor_changes >= UNLIMITED_COUNT
    }

    /// Deterministic Psychoscript VM resource scale factor (1x for web-baseline
    /// actor budgets, scaling up for larger explicit budgets).
    pub fn vm_scale(self) -> u32 {
        if self.is_unconstrained() {
            return 64;
        }
        self.receiving_actors
            .max(self.actor_changes)
            .div_ceil(DEFAULT_ACTOR_CHANGES)
            .clamp(1, 64) as u32
    }
}

impl ResolvedBudgets {
    /// Conservative browser/WebGPU guardrail profile (`profile: "web"` or `target: "web"`).
    pub fn web() -> Self {
        Self {
            target: BudgetTarget::Web,
            simulation: ResolvedSimulationBudgets {
                sdk_slots: DEFAULT_SDK_SLOTS,
                receiving_actors: DEFAULT_RECEIVING_ACTORS,
                actor_changes: DEFAULT_ACTOR_CHANGES,
            },
            world: ResolvedWorldBudgets {
                entities: DEFAULT_WORLD_ENTITIES,
                bodies: DEFAULT_WORLD_BODIES,
                pairs: None,
            },
            geometry: ResolvedGeometryBudgets {
                vertices: DEFAULT_GEOMETRY_VERTICES,
                indices: DEFAULT_GEOMETRY_INDICES,
            },
            particles: ResolvedParticleBudgets {
                emitters: DEFAULT_PARTICLE_EMITTERS,
                slots: DEFAULT_PARTICLE_SLOTS,
                per_emitter: DEFAULT_PARTICLE_PER_EMITTER,
            },
            assets: ResolvedAssetBudgets {
                max_file_bytes: DEFAULT_ASSET_MAX_FILE_BYTES,
                total_bytes: DEFAULT_ASSET_TOTAL_BYTES,
                max_assets: DEFAULT_ASSET_MAX_COUNT,
                max_audio_files: DEFAULT_AUDIO_MAX_FILES,
                max_audio_decoded_bytes: DEFAULT_AUDIO_MAX_DECODED_BYTES,
                max_audio_file_bytes: DEFAULT_AUDIO_MAX_FILE_BYTES,
                max_audio_stream_bytes: DEFAULT_AUDIO_MAX_STREAM_BYTES,
                max_audio_seconds: DEFAULT_AUDIO_MAX_SECONDS,
            },
            rendering: RenderTier::Standard.defaults(),
        }
    }

    pub fn profile(name: &str) -> Result<Self> {
        match name {
            "default" | "unconstrained" => Ok(Self::default()),
            "web" => Ok(Self::web()),
            "tactical" | "large" => Ok(Self {
                target: BudgetTarget::Web,
                simulation: ResolvedSimulationBudgets {
                    sdk_slots: MAX_SDK_SLOTS,
                    receiving_actors: MAX_RECEIVING_ACTORS,
                    actor_changes: MAX_ACTOR_CHANGES,
                },
                world: ResolvedWorldBudgets {
                    entities: DEFAULT_WORLD_ENTITIES,
                    bodies: DEFAULT_WORLD_BODIES,
                    pairs: None,
                },
                geometry: ResolvedGeometryBudgets {
                    vertices: MAX_GEOMETRY_VERTICES,
                    indices: MAX_GEOMETRY_INDICES,
                },
                particles: ResolvedParticleBudgets {
                    emitters: 512,
                    slots: DEFAULT_PARTICLE_SLOTS,
                    per_emitter: DEFAULT_PARTICLE_PER_EMITTER,
                },
                assets: Self::web().assets,
                rendering: RenderTier::Standard.defaults(),
            }),
            "desktop" | "native" => Ok(Self {
                target: BudgetTarget::Native,
                rendering: RenderTier::High.defaults(),
                ..Self::default()
            }),
            "ultra" => Ok(Self {
                target: BudgetTarget::Native,
                rendering: RenderTier::Ultra.defaults(),
                ..Self::default()
            }),
            other => Err(format!(
                "unknown game.budgets.profile {other:?}; choose \"default\", \"unconstrained\", \"web\", \"tactical\", \"large\", \"desktop\", \"native\" or \"ultra\""
            )),
        }
    }

    pub fn is_native(&self) -> bool {
        self.target == BudgetTarget::Native
    }

    /// Whether a level may be larger than the limits for browsers: always, unless the project
    /// asks for them. The cooker and every player go by this one answer, or a build could hold
    /// what no player takes.
    pub fn is_unlimited(&self) -> bool {
        self.target != BudgetTarget::Web
    }

    /// Report any explicitly configured limits or tiers that exceed conservative
    /// browser/WebGPU baseline guidance. Unconstrained defaults (`UNLIMITED_*`)
    /// do not trigger warnings by themselves; use `web_portability_warnings_for_project`
    /// to check actual project content against web guidance.
    pub fn web_portability_warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.target == BudgetTarget::Native {
            out.push("game.budgets.target is \"native\" (excluded from export.web)".into());
        }
        let check_finite = |v: usize, max: usize, msg: &str, out: &mut Vec<String>| {
            if v < UNLIMITED_COUNT && v > max {
                out.push(format!("{msg} ({v}) exceeds baseline web guidance ({max})"));
            }
        };
        let check_finite_u32 = |v: u32, max: u32, msg: &str, out: &mut Vec<String>| {
            if v < UNLIMITED_U32 && v > max {
                out.push(format!("{msg} ({v}) exceeds baseline web guidance ({max})"));
            }
        };
        let check_finite_bytes = |v: u64, max: u64, msg: &str, out: &mut Vec<String>| {
            if v < UNLIMITED_BYTES && v > max {
                out.push(format!("{msg} ({v}) exceeds baseline web guidance ({max})"));
            }
        };
        check_finite(self.simulation.sdk_slots, MAX_SDK_SLOTS, "simulation.sdkSlots", &mut out);
        check_finite(self.simulation.receiving_actors, MAX_RECEIVING_ACTORS, "simulation.receivingActors", &mut out);
        check_finite(self.simulation.actor_changes, MAX_ACTOR_CHANGES, "simulation.actorChanges", &mut out);
        check_finite(self.world.entities, DEFAULT_WORLD_ENTITIES, "world.entities", &mut out);
        check_finite(self.world.bodies, DEFAULT_WORLD_BODIES, "world.bodies", &mut out);
        check_finite(self.geometry.vertices, MAX_GEOMETRY_VERTICES, "geometry.vertices", &mut out);
        check_finite(self.geometry.indices, MAX_GEOMETRY_INDICES, "geometry.indices", &mut out);
        check_finite(self.particles.emitters, MAX_PARTICLE_EMITTERS, "particles.emitters", &mut out);
        check_finite_u32(self.particles.slots, MAX_PARTICLE_SLOTS, "particles.slots", &mut out);
        check_finite_bytes(self.assets.max_file_bytes, DEFAULT_ASSET_MAX_FILE_BYTES, "assets.maxFileBytes", &mut out);
        check_finite_bytes(self.assets.total_bytes, DEFAULT_ASSET_TOTAL_BYTES, "assets.totalBytes", &mut out);
        check_finite(self.assets.max_assets, DEFAULT_ASSET_MAX_COUNT, "assets.maxAssets", &mut out);
        check_finite_bytes(self.assets.max_audio_decoded_bytes, DEFAULT_AUDIO_MAX_DECODED_BYTES, "assets.maxAudioDecodedBytes", &mut out);
        let std = RenderTier::Standard.defaults();
        if matches!(self.rendering.tier, RenderTier::High | RenderTier::Ultra) {
            out.push(format!(
                "rendering.tier ({:?}) targets desktop hardware above Standard web tier",
                self.rendering.tier.as_str()
            ));
        }
        if self.rendering.sun_shadow > std.sun_shadow {
            out.push(format!(
                "rendering.sunShadow ({}) exceeds Standard web tier ({})",
                self.rendering.sun_shadow, std.sun_shadow
            ));
        }
        if self.rendering.local_shadow_atlas > std.local_shadow_atlas {
            out.push(format!(
                "rendering.localShadowAtlas ({}) exceeds Standard web tier ({})",
                self.rendering.local_shadow_atlas, std.local_shadow_atlas
            ));
        }
        if self.rendering.virtual_cache_mib > std.virtual_cache_mib {
            out.push(format!(
                "rendering.virtualCacheMiB ({}) exceeds Standard web tier ({})",
                self.rendering.virtual_cache_mib, std.virtual_cache_mib
            ));
        }
        if self.rendering.geometry_pool_mib > std.geometry_pool_mib {
            out.push(format!(
                "rendering.geometryPoolMiB ({}) exceeds Standard web tier ({})",
                self.rendering.geometry_pool_mib, std.geometry_pool_mib
            ));
        }
        if self.rendering.texture_pool_mib > std.texture_pool_mib {
            out.push(format!(
                "rendering.texturePoolMiB ({}) exceeds Standard web tier ({})",
                self.rendering.texture_pool_mib, std.texture_pool_mib
            ));
        }
        if self.rendering.shadow_pool_mib > std.shadow_pool_mib {
            out.push(format!(
                "rendering.shadowPoolMiB ({}) exceeds Standard web tier ({})",
                self.rendering.shadow_pool_mib, std.shadow_pool_mib
            ));
        }
        if self.rendering.gpu_budget_mib > std.gpu_budget_mib {
            out.push(format!(
                "rendering.gpuBudgetMiB ({}) exceeds Standard web tier ({})",
                self.rendering.gpu_budget_mib, std.gpu_budget_mib
            ));
        }
        out
    }

    /// Advisory portability warnings for `build.plan`: combines explicit budget/tier
    /// warnings with actual project content checks against baseline browser guidance.
    pub fn web_portability_warnings_for_project(&self, p: &crate::Project) -> Vec<String> {
        let mut out = self.web_portability_warnings();
        if p.scene.entities.len() > DEFAULT_WORLD_ENTITIES {
            out.push(format!(
                "scene has {} entities (baseline web guidance is {DEFAULT_WORLD_ENTITIES})",
                p.scene.entities.len()
            ));
        }
        if p.assets.len() > DEFAULT_ASSET_MAX_COUNT {
            out.push(format!(
                "project has {} assets (baseline web guidance is {DEFAULT_ASSET_MAX_COUNT})",
                p.assets.len()
            ));
        }
        let mut total = 0u64;
        let mut largest = 0u64;
        for a in p.assets.values() {
            let b = a.bytes as u64;
            total = total.saturating_add(b);
            largest = largest.max(b);
        }
        if largest > DEFAULT_ASSET_MAX_FILE_BYTES {
            out.push(format!(
                "largest asset is {largest} bytes (baseline web guidance is {DEFAULT_ASSET_MAX_FILE_BYTES})"
            ));
        }
        if total > DEFAULT_ASSET_TOTAL_BYTES {
            out.push(format!(
                "total source assets are {total} bytes (baseline web guidance is {DEFAULT_ASSET_TOTAL_BYTES})"
            ));
        }
        out
    }
}

fn check_count(field: &str, v: usize) -> Result<usize> {
    if !(1..=SAFE_MAX_COUNT).contains(&v) {
        return Err(format!("{field} must be in 1..={SAFE_MAX_COUNT}, got {v}"));
    }
    Ok(v)
}

fn check_bytes(field: &str, v: u64) -> Result<u64> {
    if !(1..=SAFE_MAX_BYTES).contains(&v) {
        return Err(format!("{field} must be in 1..={SAFE_MAX_BYTES}, got {v}"));
    }
    Ok(v)
}

fn check_shadow_edge(field: &str, v: u32, min: u32, max: u32) -> Result<u32> {
    if v < min || v > max || (v != 768 && !v.is_power_of_two()) {
        return Err(format!(
            "{field} must be a power of two in {min}..={max} (or 768 for mobile), got {v}"
        ));
    }
    Ok(v)
}

impl Budgets {
    /// The render tier the project names, itself or through a desktop
    /// profile. `None` leaves the choice to the player's hardware: guardrails
    /// for the web or one raised limit do not ask for a tier.
    pub fn named_tier(&self) -> Option<RenderTier> {
        let named = self.rendering.as_ref().and_then(|r| r.tier.as_deref());
        match (named, self.profile.as_deref()) {
            (Some(name), _) => RenderTier::parse(name).ok(),
            (None, Some("desktop" | "native")) => Some(RenderTier::High),
            (None, Some("ultra")) => Some(RenderTier::Ultra),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.target.is_none()
            && self.profile.is_none()
            && self.simulation.is_none()
            && self.world.is_none()
            && self.geometry.is_none()
            && self.particles.is_none()
            && self.assets.is_none()
            && self.rendering.is_none()
    }

    pub fn resolve(&self) -> Result<ResolvedBudgets> {
        let mut out = match self.profile.as_deref() {
            Some(name) => ResolvedBudgets::profile(name)?,
            None if self.target == Some(BudgetTarget::Web) => ResolvedBudgets::web(),
            None => ResolvedBudgets::default(),
        };
        if let Some(target) = self.target {
            out.target = target;
        }
        if let Some(sim) = &self.simulation {
            if let Some(v) = sim.sdk_slots {
                out.simulation.sdk_slots = check_count("game.budgets.simulation.sdkSlots", v)?;
            }
            if let Some(v) = sim.receiving_actors {
                out.simulation.receiving_actors =
                    check_count("game.budgets.simulation.receivingActors", v)?;
            }
            if let Some(v) = sim.actor_changes {
                out.simulation.actor_changes =
                    check_count("game.budgets.simulation.actorChanges", v)?;
            }
        }
        if let Some(world) = &self.world {
            if let Some(v) = world.entities {
                out.world.entities = check_count("game.budgets.world.entities", v)?;
            }
            if let Some(v) = world.bodies {
                out.world.bodies = check_count("game.budgets.world.bodies", v)?;
            }
            if let Some(v) = world.pairs {
                out.world.pairs = Some(check_count("game.budgets.world.pairs", v)?);
            }
        }
        if let Some(geom) = &self.geometry {
            if let Some(v) = geom.vertices {
                out.geometry.vertices = check_count("game.budgets.geometry.vertices", v)?;
            }
            if let Some(v) = geom.indices {
                out.geometry.indices = check_count("game.budgets.geometry.indices", v)?;
            }
        }
        if let Some(part) = &self.particles {
            if let Some(v) = part.emitters {
                out.particles.emitters = check_count("game.budgets.particles.emitters", v)?;
            }
            if let Some(v) = part.slots {
                if v == 0 || v > (u32::MAX / 2) {
                    return Err(format!(
                        "game.budgets.particles.slots must be in 1..={}, got {v}",
                        u32::MAX / 2
                    ));
                }
                out.particles.slots = v;
            }
            if let Some(v) = part.per_emitter {
                if v == 0 || v > (u32::MAX / 2) {
                    return Err(format!(
                        "game.budgets.particles.perEmitter must be in 1..={}, got {v}",
                        u32::MAX / 2
                    ));
                }
                out.particles.per_emitter = v;
            }
            if out.particles.per_emitter > out.particles.slots {
                if part.per_emitter.is_some() {
                    return Err(format!(
                        "game.budgets.particles.perEmitter ({}) cannot exceed game.budgets.particles.slots ({})",
                        out.particles.per_emitter, out.particles.slots
                    ));
                }
                out.particles.per_emitter = out.particles.slots;
            }
        }
        if let Some(assets) = &self.assets {
            if let Some(v) = assets.max_file_bytes {
                out.assets.max_file_bytes = check_bytes("game.budgets.assets.maxFileBytes", v)?;
            }
            if let Some(v) = assets.total_bytes {
                out.assets.total_bytes = check_bytes("game.budgets.assets.totalBytes", v)?;
            }
            if out.assets.total_bytes < out.assets.max_file_bytes {
                if assets.total_bytes.is_some() {
                    return Err(format!(
                        "game.budgets.assets.totalBytes ({}) cannot be smaller than maxFileBytes ({})",
                        out.assets.total_bytes, out.assets.max_file_bytes
                    ));
                }
                out.assets.total_bytes = out.assets.max_file_bytes;
            }
            if let Some(v) = assets.max_assets {
                out.assets.max_assets = check_count("game.budgets.assets.maxAssets", v)?;
            }
            if let Some(v) = assets.max_audio_files {
                out.assets.max_audio_files = check_count("game.budgets.assets.maxAudioFiles", v)?;
            }
            if let Some(v) = assets.max_audio_decoded_bytes {
                out.assets.max_audio_decoded_bytes =
                    check_bytes("game.budgets.assets.maxAudioDecodedBytes", v)?;
            }
            if let Some(v) = assets.max_audio_file_bytes {
                out.assets.max_audio_file_bytes =
                    check_bytes("game.budgets.assets.maxAudioFileBytes", v)?;
            }
            if let Some(v) = assets.max_audio_stream_bytes {
                out.assets.max_audio_stream_bytes =
                    check_bytes("game.budgets.assets.maxAudioStreamBytes", v)?;
            }
            if let Some(v) = assets.max_audio_seconds {
                if v == 0 || v > SAFE_MAX_SECONDS {
                    return Err(format!(
                        "game.budgets.assets.maxAudioSeconds must be in 1..={SAFE_MAX_SECONDS}, got {v}"
                    ));
                }
                out.assets.max_audio_seconds = v;
            }
        }
        if let Some(render) = &self.rendering {
            if let Some(name) = render.tier.as_deref() {
                let tier = RenderTier::parse(name)?;
                out.rendering = tier.defaults();
            }
            if let Some(v) = render.sun_shadow {
                out.rendering.sun_shadow =
                    check_shadow_edge("game.budgets.rendering.sunShadow", v, 256, 16_384)?;
            }
            if let Some(v) = render.local_shadow_atlas {
                out.rendering.local_shadow_atlas =
                    check_shadow_edge("game.budgets.rendering.localShadowAtlas", v, 512, 16_384)?;
            }
            if let Some(v) = render.virtual_cache_mib {
                if v > 16_384 {
                    return Err(format!(
                        "game.budgets.rendering.virtualCacheMiB must be in 0..=16384, got {v}"
                    ));
                }
                // A project that asks for a larger tile cache keeps the rest
                // of its texture pool beside it.
                let tier = out.rendering.tier.defaults();
                out.rendering.texture_pool_mib += v.saturating_sub(tier.virtual_cache_mib);
                out.rendering.virtual_cache_mib = v;
            }
            if let Some(v) = render.texture_pool_mib {
                if v > 65_536 {
                    return Err(format!(
                        "game.budgets.rendering.texturePoolMiB must be in 0..=65536, got {v}"
                    ));
                }
                out.rendering.texture_pool_mib = v;
            }
            if render.sun_shadow.is_some() || render.local_shadow_atlas.is_some() {
                out.rendering.shadow_pool_mib =
                    shadow_pool_mib(out.rendering.sun_shadow, out.rendering.local_shadow_atlas);
            }
            if let Some(v) = render.shadow_pool_mib {
                if !(1..=65_536).contains(&v) {
                    return Err(format!(
                        "game.budgets.rendering.shadowPoolMiB must be in 1..=65536, got {v}"
                    ));
                }
                out.rendering.shadow_pool_mib = v;
            }
            if let Some(v) = render.geometry_pool_mib {
                if !(1..=65_536).contains(&v) {
                    return Err(format!(
                        "game.budgets.rendering.geometryPoolMiB must be in 1..=65536, got {v}"
                    ));
                }
                out.rendering.geometry_pool_mib = v;
            }
            if let Some(v) = render.cut_indices {
                if !(65_536..=(u32::MAX / 4)).contains(&v) {
                    return Err(format!(
                        "game.budgets.rendering.cutIndices must be in 65536..={}, got {v}",
                        u32::MAX / 4
                    ));
                }
                out.rendering.cut_indices = v;
            }
            if let Some(v) = render.gpu_budget_mib {
                if !(64..=131_072).contains(&v) {
                    return Err(format!(
                        "game.budgets.rendering.gpuBudgetMiB must be in 64..=131072, got {v}"
                    ));
                }
                out.rendering.gpu_budget_mib = v;
            }
        }
        Ok(out)
    }

    pub fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }
}

/// Non-authoritative live usage and peak watermarks for F1 and diagnostic telemetry.
/// Never serialized into simulation state or hashed into replay digests.
#[derive(Clone, Debug, Default, Eq)]
pub struct BudgetTelemetry {
    pub sdk_slots: usize,
    pub sdk_slots_peak: usize,
    pub receiving_actors: usize,
    pub receiving_actors_peak: usize,
    pub actor_changes: usize,
    pub actor_changes_peak: usize,
    pub bodies_total: usize,
    pub bodies_active: usize,
    pub bodies_sleeping: usize,
    pub bodies_static: usize,
    /// What fell or flew out of the world and stopped at its edge.
    pub bodies_at_edge: Vec<String>,
}

impl PartialEq for BudgetTelemetry {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl BudgetTelemetry {
    pub fn record_sdk_slots(&mut self, count: usize) {
        self.sdk_slots = count;
        self.sdk_slots_peak = self.sdk_slots_peak.max(count);
    }

    pub fn record_receiving(&mut self, count: usize) {
        self.receiving_actors = count;
        self.receiving_actors_peak = self.receiving_actors_peak.max(count);
    }

    pub fn record_changes(&mut self, count: usize) {
        self.actor_changes = count;
        self.actor_changes_peak = self.actor_changes_peak.max(count);
    }

    pub fn record_physics(
        &mut self,
        total: usize,
        active: usize,
        sleeping: usize,
        static_bodies: usize,
    ) {
        self.bodies_total = total;
        self.bodies_active = active;
        self.bodies_sleeping = sleeping;
        self.bodies_static = static_bodies;
    }

    pub fn report(&self, budgets: ResolvedBudgets) -> Value {
        let mut warnings = Vec::new();
        let mut check = |name: &str, current: usize, peak: usize, limit: usize| {
            if limit >= UNLIMITED_COUNT {
                return json!({"current": current, "peak": peak, "limit": Value::Null});
            }
            let ratio = if limit > 0 { peak as f64 / limit as f64 } else { 0. };
            if ratio >= WARN_RATIO {
                warnings.push(format!(
                    "{name} reached {peak}/{limit} ({:.0}% of configured limit)",
                    ratio * 100.
                ));
            }
            json!({"current": current, "peak": peak, "limit": limit})
        };
        let sim = budgets.simulation;
        let sdk_slots = check(
            "simulation.sdkSlots",
            self.sdk_slots,
            self.sdk_slots_peak,
            sim.sdk_slots,
        );
        let receiving = check(
            "simulation.receivingActors",
            self.receiving_actors,
            self.receiving_actors_peak,
            sim.receiving_actors,
        );
        let changes = check(
            "simulation.actorChanges",
            self.actor_changes,
            self.actor_changes_peak,
            sim.actor_changes,
        );
        let bodies_limit = budgets.world.bodies;
        let bodies_limit_json = if bodies_limit >= UNLIMITED_COUNT {
            Value::Null
        } else {
            if bodies_limit > 0 && self.bodies_total as f64 / bodies_limit as f64 >= WARN_RATIO {
                warnings.push(format!(
                    "physics.bodies reached {}/{bodies_limit} ({:.0}%)",
                    self.bodies_total,
                    self.bodies_total as f64 * 100. / bodies_limit as f64
                ));
            }
            json!(bodies_limit)
        };
        if let [first, more @ ..] = &self.bodies_at_edge[..] {
            let more = if more.is_empty() { String::new() } else { format!(" and {} more", more.len()) };
            warnings.push(format!("physics.bodies: {first}{more} left the world and stopped 99 km from its origin"));
        }
        json!({
            "target": budgets.target.as_str(),
            "limits": budgets,
            "simulation": {
                "sdkSlots": sdk_slots,
                "receivingActors": receiving,
                "actorChanges": changes,
            },
            "physics": {
                "total": self.bodies_total,
                "active": self.bodies_active,
                "sleeping": self.bodies_sleeping,
                "static": self.bodies_static,
                "limit": bodies_limit_json,
            },
            "warnings": warnings,
            "webPortabilityWarnings": budgets.web_portability_warnings(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_profiles_resolve_deterministically() {
        // Default (omitted game.budgets) is unconstrained: no artificial web caps.
        let def = Budgets::default().resolve().unwrap();
        assert_eq!(def.target, BudgetTarget::Any);
        assert_eq!(def.simulation.sdk_slots, UNLIMITED_COUNT);
        assert_eq!(def.simulation.receiving_actors, UNLIMITED_COUNT);
        assert_eq!(def.simulation.actor_changes, UNLIMITED_COUNT);
        assert!(def.simulation.is_unconstrained());
        assert_eq!(def.world.entities, UNLIMITED_COUNT);
        assert_eq!(def.world.bodies, UNLIMITED_COUNT);
        assert_eq!(def.geometry.vertices, UNLIMITED_COUNT);
        assert_eq!(def.geometry.indices, UNLIMITED_COUNT);
        assert_eq!(def.particles.emitters, UNLIMITED_COUNT);
        assert_eq!(def.particles.slots, UNLIMITED_U32);
        assert_eq!(def.assets.max_file_bytes, UNLIMITED_BYTES);
        assert_eq!(def.rendering.tier, RenderTier::Standard);
        assert!(def.web_portability_warnings().is_empty());

        // Opt-in web profile (or target: "web") applies conservative web guardrails.
        let web: Budgets = serde_json::from_value(json!({ "profile": "web" })).unwrap();
        let w = web.resolve().unwrap();
        assert_eq!(w.target, BudgetTarget::Web);
        assert_eq!(w.simulation.sdk_slots, 1_024);
        assert_eq!(w.simulation.receiving_actors, 512);
        assert_eq!(w.simulation.actor_changes, 512);
        assert_eq!(w.simulation.vm_scale(), 1);
        assert_eq!(w.world.entities, 16_384);
        assert_eq!(w.world.bodies, 8_192);
        assert_eq!(w.geometry.vertices, 2_400_000);
        assert_eq!(w.geometry.indices, 5_400_000);
        assert_eq!(w.particles.emitters, 128);
        assert_eq!(w.particles.slots, 32_768);
        assert_eq!(w.particles.per_emitter, 8_192);
        assert_eq!(w.assets.max_file_bytes, 24 * 1024 * 1024);
        assert_eq!(w.rendering.tier, RenderTier::Standard);
        assert!(w.web_portability_warnings().is_empty());

        let web_by_target: Budgets = serde_json::from_value(json!({ "target": "web" })).unwrap();
        assert_eq!(web_by_target.resolve().unwrap(), w);

        let tactical: Budgets = serde_json::from_value(json!({
            "profile": "tactical",
            "particles": { "emitters": 640 }
        }))
        .unwrap();
        let r = tactical.resolve().unwrap();
        assert_eq!(r.target, BudgetTarget::Web);
        assert_eq!(r.simulation.sdk_slots, 16_384);
        assert_eq!(r.simulation.receiving_actors, 4_096);
        assert_eq!(r.simulation.actor_changes, 4_096);
        assert_eq!(r.simulation.vm_scale(), 8);
        assert_eq!(r.geometry.vertices, 8_000_000);
        assert_eq!(r.geometry.indices, 18_000_000);
        assert_eq!(r.particles.emitters, 640);
        assert_eq!(r.particles.slots, 32_768);
        assert!(r.web_portability_warnings().is_empty());

        let desktop: Budgets = serde_json::from_value(json!({ "profile": "desktop" })).unwrap();
        let d = desktop.resolve().unwrap();
        assert_eq!(d.target, BudgetTarget::Native);
        assert_eq!(d.world.entities, UNLIMITED_COUNT);
        assert_eq!(d.world.bodies, UNLIMITED_COUNT);
        assert_eq!(d.assets.max_file_bytes, UNLIMITED_BYTES);
        assert_eq!(d.rendering.tier, RenderTier::High);
        assert_eq!(d.rendering.sun_shadow, 4096);
        assert_eq!(d.rendering.local_shadow_atlas, 8192);
        assert_eq!(d.rendering.virtual_cache_mib, 256);
        assert_eq!(d.rendering.geometry_pool_mib, 512);
        assert!(!d.web_portability_warnings().is_empty());

        let ultra: Budgets = serde_json::from_value(json!({ "profile": "ultra" })).unwrap();
        let u = ultra.resolve().unwrap();
        assert_eq!(u.target, BudgetTarget::Native);
        assert_eq!(u.rendering.tier, RenderTier::Ultra);
        assert_eq!(u.rendering.virtual_cache_mib, 512);
        assert_eq!(u.rendering.geometry_pool_mib, 1024);
        assert_eq!(u.rendering.gpu_budget_mib, 4096);
        assert_eq!((d.rendering.texture_pool_mib, u.rendering.texture_pool_mib), (1000, 3000));
    }

    #[test]
    fn pools_default_per_tier_and_old_projects_keep_their_values() {
        let resolve = |v| serde_json::from_value::<Budgets>(v).unwrap().resolve().unwrap().rendering;
        let pools = |t: RenderTier| {
            let d = t.defaults();
            (d.texture_pool_mib, d.geometry_pool_mib, d.shadow_pool_mib)
        };
        assert_eq!(pools(RenderTier::Mobile), (0, 24, 31));
        assert_eq!(pools(RenderTier::Compact), (0, 48, 72));
        assert_eq!(pools(RenderTier::Standard), (600, 128, 288));
        assert_eq!(pools(RenderTier::High), (1000, 512, 1152));
        assert_eq!(pools(RenderTier::Ultra), (3000, 1024, 1152));
        // The overall number alone leaves every pool at its default.
        let old = resolve(json!({"rendering": {"gpuBudgetMiB": 2048}}));
        assert_eq!(old, ResolvedRenderingBudgets { gpu_budget_mib: 2048, ..RenderTier::Standard.defaults() });
        // A raised tile cache comes on top of the whole material arrays.
        let tiles = resolve(json!({"rendering": {"virtualCacheMiB": 1024}}));
        assert_eq!((tiles.virtual_cache_mib, tiles.texture_pool_mib), (1024, 600 + 960));
        assert_eq!(resolve(json!({"rendering": {"virtualCacheMiB": 16}})).texture_pool_mib, 600);
        // Larger maps bring the room to keep them.
        assert_eq!(resolve(json!({"rendering": {"sunShadow": 4096}})).shadow_pool_mib, 768);
        let set = resolve(json!({"rendering": {"sunShadow": 4096, "shadowPoolMiB": 500, "texturePoolMiB": 40, "virtualCacheMiB": 512}}));
        assert_eq!((set.shadow_pool_mib, set.texture_pool_mib), (500, 40));
    }

    #[test]
    fn only_a_named_tier_or_desktop_profile_fixes_the_tier() {
        let named = |v| serde_json::from_value::<Budgets>(v).unwrap().named_tier();
        for v in [json!({}), json!({"profile": "web"}), json!({"profile": "tactical"}), json!({"target": "native"}), json!({"rendering": {"gpuBudgetMiB": 2048}})] {
            assert_eq!(named(v.clone()), None, "{v}");
        }
        assert_eq!(named(json!({"profile": "desktop"})), Some(RenderTier::High));
        assert_eq!(named(json!({"profile": "ultra"})), Some(RenderTier::Ultra));
        assert_eq!(named(json!({"profile": "ultra", "rendering": {"tier": "standard"}})), Some(RenderTier::Standard));
    }

    #[test]
    fn developers_can_raise_limits_beyond_web_ceilings_and_only_invalid_values_fail() {
        // Raising limits far past legacy web caps succeeds cleanly.
        let cranked: Budgets = serde_json::from_value(json!({
            "target": "native",
            "simulation": { "sdkSlots": 100000, "receivingActors": 20000, "actorChanges": 20000 },
            "world": { "entities": 500000, "bodies": 200000, "pairs": 9000000 },
            "geometry": { "vertices": 100000000, "indices": 250000000 },
            "particles": { "emitters": 16384, "slots": 4000000, "perEmitter": 1000000 },
            "assets": { "maxFileBytes": 1073741824u64, "maxAudioDecodedBytes": 1073741824u64 },
            "rendering": { "tier": "ultra", "sunShadow": 8192, "localShadowAtlas": 16384, "virtualCacheMiB": 2048, "geometryPoolMiB": 4096 }
        }))
        .unwrap();
        let r = cranked.resolve().unwrap();
        assert_eq!(r.simulation.sdk_slots, 100_000);
        assert_eq!(r.world.entities, 500_000);
        assert_eq!(r.world.bodies, 200_000);
        assert_eq!(r.world.pairs, Some(9_000_000));
        assert_eq!(r.geometry.vertices, 100_000_000);
        assert_eq!(r.assets.max_file_bytes, 1024 * 1024 * 1024);
        // totalBytes stays unconstrained unless explicitly tightened below maxFileBytes.
        assert_eq!(r.assets.total_bytes, UNLIMITED_BYTES);
        assert_eq!(r.rendering.sun_shadow, 8192);
        assert_eq!(r.rendering.local_shadow_atlas, 16384);
        assert_eq!(r.rendering.virtual_cache_mib, 2048);
        assert!(r.web_portability_warnings().len() >= 10);

        // When profile "web" is selected and only maxFileBytes is raised, totalBytes scales up.
        let web_raised: Budgets = serde_json::from_value(json!({
            "profile": "web",
            "assets": { "maxFileBytes": 1073741824u64 }
        }))
        .unwrap();
        let wr = web_raised.resolve().unwrap();
        assert_eq!(wr.assets.max_file_bytes, 1024 * 1024 * 1024);
        assert_eq!(wr.assets.total_bytes, 1024 * 1024 * 1024);

        // Structural / nonsensical overrides are still rejected with field names.
        for raw in [
            json!({"profile": "bogus"}),
            json!({"simulation": {"sdkSlots": 0}}),
            json!({"simulation": {"receivingActors": 0}}),
            json!({"simulation": {"actorChanges": 0}}),
            json!({"world": {"entities": 0}}),
            json!({"world": {"bodies": 0}}),
            json!({"world": {"pairs": 0}}),
            json!({"geometry": {"vertices": 0}}),
            json!({"geometry": {"indices": 0}}),
            json!({"particles": {"emitters": 0}}),
            json!({"particles": {"slots": 0}}),
            json!({"particles": {"slots": 100, "perEmitter": 101}}),
            json!({"assets": {"maxFileBytes": 0}}),
            json!({"assets": {"maxFileBytes": 1000, "totalBytes": 500}}),
            json!({"rendering": {"tier": "mega"}}),
            json!({"rendering": {"sunShadow": 3000}}),
            json!({"rendering": {"localShadowAtlas": 3000}}),
            json!({"rendering": {"gpuBudgetMiB": 16}}),
            json!({"rendering": {"shadowPoolMiB": 0}}),
            json!({"rendering": {"texturePoolMiB": 100000}}),
        ] {
            let b: Budgets = serde_json::from_value(raw.clone()).unwrap();
            assert!(b.resolve().is_err(), "expected error for {raw}");
        }
        // Lowering slots alone clamps perEmitter safely.
        let low: Budgets = serde_json::from_value(json!({"particles": {"slots": 100}})).unwrap();
        let resolved = low.resolve().unwrap();
        assert_eq!(resolved.particles.slots, 100);
        assert_eq!(resolved.particles.per_emitter, 100);
    }

    fn scripted_project(
        actor_count: usize,
        receive: bool,
        budgets: Option<Budgets>,
        script: &str,
    ) -> crate::Project {
        let mut p = crate::fixtures::example();
        p.game.budgets = budgets;
        p.game.play = Some(crate::Play::default());
        p.scripts.insert(p.game.rules.clone(), script.into());
        p.scene.entities.clear();
        p.scene.entities.push(
            serde_json::from_value(json!({
                "id": "cam",
                "name": "Cam",
                "components": {
                    "Transform": {"translation": [0, 10, 20]},
                    "Camera": {"fov": 49, "target": [0, 0, 0]}
                }
            }))
            .unwrap(),
        );
        for i in 0..actor_count {
            p.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("a{i}"),
                    "name": format!("Actor {i}"),
                    "components": {
                        "Transform": {"translation": [i as f32 * 0.5, 0, 0]},
                        "Driver": {"receive": receive},
                        "Visual": {"kind": "box"}
                    }
                }))
                .unwrap(),
            );
        }
        p
    }

    #[test]
    fn simulation_receiving_and_change_budgets_enforce_and_support_batches_and_section_masks() {
        let noop = "return { step() { return {}; } };";
        let code = crate::cook_rules(noop).unwrap();
        let tight = Budgets {
            simulation: Some(SimulationBudgets {
                receiving_actors: Some(2),
                ..Default::default()
            }),
            ..Default::default()
        };
        let p_fail = scripted_project(3, true, Some(tight), noop);
        let mut run_fail = crate::Run::new(&p_fail, &code, 1, crate::PLAYER_NONE).unwrap();
        let err = run_fail.step().unwrap_err();
        assert!(
            err.contains("simulation.receivingActors")
                && err.contains("3")
                && err.contains("limit 2"),
            "{err}"
        );

        let ok_budget = Budgets {
            simulation: Some(SimulationBudgets {
                receiving_actors: Some(3),
                ..Default::default()
            }),
            ..Default::default()
        };
        let p_ok = scripted_project(3, true, Some(ok_budget), noop);
        let mut run_ok = crate::Run::new(&p_ok, &code, 1, crate::PLAYER_NONE).unwrap();
        run_ok.step().unwrap();
        let tel = run_ok.budget_telemetry();
        assert_eq!(tel["simulation"]["receivingActors"]["current"], 3);
        assert_eq!(tel["simulation"]["receivingActors"]["peak"], 3);
        assert_eq!(tel["simulation"]["receivingActors"]["limit"], 3);
        assert!(!tel["warnings"].as_array().unwrap().is_empty());

        let batch_script = r#"return { step(f) {
            return {
                actors: { a0: { visible: true } },
                actorBatches: [{
                    ids: ["a0", "a1", "a2"],
                    translations: [[1, 0, 0], [2, 0, 0], [3, 0, 0]],
                    sectionMasks: [4294967294, 4294967293, 4294967291]
                }]
            };
        } };"#;
        let batch_code = crate::cook_rules(batch_script).unwrap();
        let p_batch_fail = scripted_project(
            4,
            false,
            Some(Budgets {
                simulation: Some(SimulationBudgets {
                    actor_changes: Some(2),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            batch_script,
        );
        let mut r_bf = crate::Run::new(&p_batch_fail, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        let err = r_bf.step().unwrap_err();
        assert!(
            err.contains("simulation.actorChanges")
                && err.contains("3")
                && err.contains("limit 2"),
            "{err}"
        );

        let p_batch_ok = scripted_project(
            4,
            false,
            Some(Budgets {
                simulation: Some(SimulationBudgets {
                    actor_changes: Some(3),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            batch_script,
        );
        let mut r_bo = crate::Run::new(&p_batch_ok, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        r_bo.step().unwrap();
        let p0 = r_bo.state.presentation("a0", 1.).unwrap();
        let p2 = r_bo.state.presentation("a2", 1.).unwrap();
        assert_eq!(p0.translation, [1., 0., 0.]);
        assert_eq!(p0.section_mask, !1u32);
        assert_eq!(p2.section_mask, !4u32);
        assert_eq!(r_bo.budget_telemetry()["simulation"]["actorChanges"]["peak"], 3);

        assert_ne!(p_batch_fail.simulation_id(), p_batch_ok.simulation_id());
        let rec = r_bo.recording();
        let mut replay = crate::Run::new(&p_batch_ok, &batch_code, 1, crate::PLAYER_NONE).unwrap();
        replay.restore(&rec).unwrap();
        assert_eq!(replay.state.digest(), r_bo.state.digest());
    }

    #[test]
    fn sdk_slot_budget_is_configurable_and_reports_observed_and_limit() {
        let script = "return { step() { return {}; } };";
        let code = crate::cook_rules(script).unwrap();
        let make = |n: usize, limit: usize| {
            let mut p = scripted_project(
                n,
                false,
                Some(Budgets {
                    simulation: Some(SimulationBudgets {
                        sdk_slots: Some(limit),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                script,
            );
            p.game.play.as_mut().unwrap().sdk =
                Some(serde_json::from_value(json!({"version": 1})).unwrap());
            p
        };
        let p_ok = make(4, 4);
        let run = crate::Run::new(&p_ok, &code, 1, crate::PLAYER_NONE).unwrap();
        assert_eq!(run.budget_telemetry()["simulation"]["sdkSlots"]["current"], 4);

        let p_fail = make(5, 4);
        let err = crate::Run::new(&p_fail, &code, 1, crate::PLAYER_NONE)
            .err()
            .unwrap();
        assert!(
            err.contains("simulation.sdkSlots") && err.contains("5") && err.contains("limit 4"),
            "{err}"
        );
    }

    #[test]
    fn world_entity_and_physics_body_budgets_are_configurable() {
        // Entities budget can be raised or tightened.
        let mut p = scripted_project(
            4,
            false,
            Some(Budgets {
                world: Some(WorldBudgets {
                    entities: Some(4),
                    bodies: Some(2),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            "return { step() { return {}; } };",
        );
        // 1 camera + 4 actors = 5 entities -> exceeds limit 4.
        let err = p.validate().unwrap_err();
        assert!(err.contains("scene.limit"), "{err}");

        p.game.budgets.as_mut().unwrap().world.as_mut().unwrap().entities = Some(5);
        assert!(p.validate().is_ok());

        // Physics honors custom body_limit > MAX_BODIES and < MAX_BODIES.
        let mut phys = crate::Physics::with_body_limit(crate::PhysicsConfig::default(), 2).unwrap();
        let body = crate::Body::default();
        phys.insert("b0", &body, [0., 0., 0.], [0., 0., 0., 1.]).unwrap();
        phys.insert("b1", &body, [1., 0., 0.], [0., 0., 0., 1.]).unwrap();
        assert!(phys.insert("b2", &body, [2., 0., 0.], [0., 0., 0., 1.]).is_err());

        // High native body limit round-trips through checkpoint serialization cleanly.
        let big = crate::Physics::with_body_limit(crate::PhysicsConfig::default(), 50_000).unwrap();
        let wire = serde_json::to_string(&big).unwrap();
        let restored: crate::Physics = serde_json::from_str(&wire).unwrap();
        assert_eq!(restored.max_bodies(), 50_000);

        // Default Physics omits bodyLimit from serialized checkpoint for v1 parity.
        let def = crate::Physics::new(crate::PhysicsConfig::default()).unwrap();
        let def_wire = serde_json::to_string(&def).unwrap();
        assert!(!def_wire.contains("bodyLimit") && !def_wire.contains("pairLimit"), "{def_wire}");
    }

    #[test]
    fn particle_emitter_and_slot_budgets_honor_defaults_and_overrides() {
        let make = |count: usize, cap: u32, budgets: Option<Budgets>| {
            let mut p = crate::fixtures::example();
            p.game.budgets = budgets;
            p.scene.entities.clear();
            for i in 0..count {
                p.scene.entities.push(
                    serde_json::from_value(json!({
                        "id": format!("e{i}"),
                        "name": format!("Emitter {i}"),
                        "components": {
                            "Emitter": {
                                "kind": "smoke",
                                "color": "#cccccc",
                                "rate": 5.0,
                                "simulation": { "capacity": cap, "lifetime": 2.0 }
                            }
                        }
                    }))
                    .unwrap(),
                );
            }
            p
        };
        // Unconstrained default allows > 128 emitters without configuration.
        assert!(make(200, 1, None).validate().is_ok());

        // Opt-in web profile enforces the 128-emitter web baseline.
        let web_budget = Budgets {
            profile: Some("web".into()),
            ..Default::default()
        };
        assert!(make(128, 1, Some(web_budget.clone())).validate().is_ok());
        let err_129 = make(129, 1, Some(web_budget)).validate().unwrap_err();
        assert!(
            err_129.contains("emitter.capacity") && err_129.contains("129"),
            "{err_129}"
        );

        let b512 = Budgets {
            particles: Some(ParticleBudgets {
                emitters: Some(512),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(make(512, 1, Some(b512.clone())).validate().is_ok());
        let err_513 = make(513, 1, Some(b512)).validate().unwrap_err();
        assert!(
            err_513.contains("emitter.capacity") && err_513.contains("513"),
            "{err_513}"
        );

        let high_slots = Budgets {
            particles: Some(ParticleBudgets {
                slots: Some(65_536),
                per_emitter: Some(16_384),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(make(4, 16_384, Some(high_slots.clone())).validate().is_ok());
        assert!(make(5, 16_384, Some(high_slots)).validate().is_err());
    }
}
