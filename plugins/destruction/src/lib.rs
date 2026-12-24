//! `pe-destruction` — Unified Tier-1 compiled PsychoEngine structural destruction,
//! fracture graph, material response, two-phase body handoff, cosmetic debris,
//! authoring cooker, and WebGPU shader plugin crate.

pub mod contact;
pub mod damage;
pub mod debris;
pub mod dispatch;
pub mod events;
pub mod graph;
pub mod pages;
pub mod partition;
pub mod rank;
pub mod requests;
pub mod schema;
pub mod sim;
pub mod timeline;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod cook;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

pub use graph::{BitSet, Flags};

/// Default active dynamic fragment body budget per assembly (soft default, not a hard ceiling).
pub const DEFAULT_PARTS: usize = 32;
/// Default structural bond rate/sizing reference (soft default, not a hard ceiling).
pub const DEFAULT_BONDS: usize = 96;
/// Default dynamic collider pool capacity per assembly (soft default, not a hard ceiling).
pub const DEFAULT_POOL_CAPACITY: usize = 64;
/// Minimum regular event ring capacity per assembly.
pub const DEFAULT_HISTORY_CAPACITY: usize = 336;
/// Default material palette slot count per debris emitter (soft default, not a hard ceiling).
pub const DEFAULT_DEBRIS_PALETTE: usize = 16;
/// Number of base u32 words in a normalized idempotent request signature.
pub const PAYLOAD_WORDS: usize = 20;
/// Number of GPU compute lanes (chips) per debris impact packet (`@workgroup_size(32, 1, 1)`).
pub const CHIPS_PER_PACKET: usize = 32;
/// Default GPU debris impact packets emitted per frame (soft default, dynamically growable).
pub const DEFAULT_DEBRIS_PACKETS: usize = 64;
/// Default cosmetic chip lanes simulated in GPU compute (`64 * 32 = 2048`, dynamically growable).
pub const DEFAULT_DEBRIS_CHIPS: usize = DEFAULT_DEBRIS_PACKETS * CHIPS_PER_PACKET;

/// Compute the required regular event ring capacity for an assembly with `parts` physical parts
/// and `bonds` structural bonds so a worst-case tick never evicts its own structural events.
#[inline]
pub fn history_capacity(parts: usize, bonds: usize) -> usize {
    bonds
        .saturating_add(parts.saturating_mul(4))
        .saturating_add(64)
        .max(DEFAULT_HISTORY_CAPACITY)
}

// Authoritative status / rejection codes (exact Psychoscript ABI parity).
pub const ABSENT: u32 = 1;
pub const STALE: u32 = 2;
pub const ID: u32 = 3;
pub const RANGE: u32 = 4;
pub const NO_MATCH: u32 = 5;
pub const POOL: u32 = 6;
pub const LIMIT: u32 = 7;
pub const BLOCKED: u32 = 8;
pub const CONFLICT: u32 = 9;
pub const BUSY: u32 = 10;
pub const MISSING: u32 = 11;
pub const AUTHORITY: u32 = 12;
pub const MALFORMED: u32 = 13;

/// Deterministic 32-bit non-zero FNV-1a key for string entity IDs.
pub const fn entity_key(id: &str) -> u32 {
    if id.is_empty() {
        return 0;
    }
    let bytes = id.as_bytes();
    let mut h = 0x811c_9dc5u32;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

/// Canonicalize `-0.0` to `+0.0` for bit-exact snapshots and cross-platform digests.
#[inline]
pub fn canon_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

/// Command acknowledgment returned by all mutating destruction methods.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub code: u32,
    pub count: u32,
    pub tick: u32,
}

impl Reply {
    pub const fn fail(code: u32) -> Self {
        Self {
            code,
            count: 0,
            tick: 0,
        }
    }

    pub const fn ok(count: u32, tick: u32) -> Self {
        Self {
            code: 0,
            count,
            tick,
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({
            "accepted": self.code == 0,
            "code": self.code,
            "affected": self.count,
            "effective": self.tick,
        })
    }
}

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct DestructionPlugin;

/// Register `DestructionPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(DestructionPlugin);
}

/// Register `DestructionPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(DestructionPlugin);
}

/// Register `DestructionPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(DestructionPlugin);
}

/// Register all enabled `pe-destruction` plugin facets (`SimPlugin`, plus `RenderPlugin`
/// and/or `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
