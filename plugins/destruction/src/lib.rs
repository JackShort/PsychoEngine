//! `pe-destruction` — Unified Tier-1 compiled PsychoEngine structural destruction,
//! fracture graph, material response, two-phase body handoff, cosmetic debris,
//! authoring cooker, and WebGPU shader plugin crate.

// What runs in a game has to come out the same on every system. See clippy.toml.
#![deny(clippy::disallowed_methods)]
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
pub mod sets;
pub mod sim;
pub mod timeline;
pub mod wreck;

#[cfg(feature = "render")]
#[allow(clippy::disallowed_methods)]
pub mod render;

#[cfg(feature = "author")]
#[allow(clippy::disallowed_methods)]
pub mod cook;

#[cfg(feature = "author")]
#[allow(clippy::disallowed_methods)]
pub mod author;

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod narrow_tests;
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod rig;
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests;
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod timing_tests;
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod wide_tests;

/// Parts that fit one integer mask. Assemblies of up to `N` parts and `B` bonds keep the array
/// lengths, JSON and snapshot bytes they always had. See `sets` for wider ones.
pub const N: usize = 32;
/// Bonds that fit the three flag words of a small assembly.
pub const B: usize = 96;
/// Pool rows a small assembly is padded to.
pub const P: usize = 64;
/// Event ring rows of a small assembly. `sets::Size::ring_rows` gives them for any size.
pub const H: usize = 336;
/// Rows for contacts beyond the ring in a small assembly. See `sets::Size::tail_rows`.
pub const T: usize = B + 4 * N + 64 + rank::KEEP * N - H;
/// Ceilings of one assembly. They only stop a damaged or hostile file from asking for huge
/// buffers: at all of them an assembly holds about 10 MB. The solver has no limit of its own.
pub const MAX_PARTS: usize = 4096;
pub const MAX_BONDS: usize = 16_384;
/// Prepared bodies, and loose bodies at one time. Every part alone, and as many groups.
pub const MAX_POOL: usize = 2 * MAX_PARTS;
/// Default/minimum concurrent scheduled damage field slots per assembly (preserved for narrow/v1 wire layout).
pub const S: usize = 4;
/// Maximum concurrent scheduled damage field slots per assembly (grows dynamically on demand).
pub const MAX_SCHEDULED_FIELDS: usize = 64;
/// Default/minimum material palette slots per debris emitter (preserved for narrow/v1 padding).
pub const DEBRIS_PALETTE: usize = 16;
/// Maximum material palette slots per debris emitter.
pub const MAX_DEBRIS_PALETTE: usize = 256;
/// Fixed words of a normalized request signature. The upper words of a wide group follow them.
pub const PAYLOAD_WORDS: usize = 20;
/// Cosmetic chip lanes simulated per debris packet workgroup.
pub const CHIPS_PER_PACKET: usize = 32;
/// Initial/default GPU debris packet capacity (preserved as narrow/v1 default; GPU buffers grow dynamically).
pub const DEFAULT_DEBRIS_PACKETS: usize = 64;
/// Maximum GPU debris impact packets emitted per frame (`4096 * 128 = 512 KiB`, bounded further by GPU limits).
pub const MAX_DEBRIS_PACKETS: usize = 4096;
/// Maximum cosmetic chip lanes simulated in GPU compute (`4096 * 32 = 131,072`).
pub const MAX_DEBRIS_CHIPS: usize = MAX_DEBRIS_PACKETS * CHIPS_PER_PACKET;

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
