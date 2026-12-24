//! `pe-audio` — Unified Tier-1 compiled PsychoEngine audio plugin crate.
//!
//! Unifies:
//! - Deterministic runtime adaptive score clock, geometric room/portal/barrier/ray-fan
//!   acoustics, Doppler tracking, spatial reverb zones, and `AtmosphereField`/`WaterField`
//!   ambient soundscape coupling (`SimPlugin`).
//! - Pure-Rust 48 kHz stereo DSP, offline synthesis, WAV RIFF/WAVE codec, click repair,
//!   time-stretch/pitch-shift, K-weighted LUFS + FFT spectral analysis, and PNG charts.
//! - Embedded versioned DSP node library (`dsp.json`: `reed`, `glass`, `air`, `echo`,
//!   `bloom`, `tremolo`).
//! - Native authoring cooker (`AuthorPlugin`, `feature = "author"`) completely replacing
//!   the legacy 1.10 MiB `cook.wasm`.

pub mod acoustics;
pub mod analysis;
pub mod charts;
pub mod clicks;
pub mod dsp;
pub mod edit;
pub mod recipe;
pub mod schema;
pub mod score;
pub mod sim;
pub mod sound;
pub mod synth;
pub mod warp;
pub mod wav;

#[cfg(feature = "author")]
pub mod arrange;

#[cfg(feature = "author")]
pub mod cook;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "author")]
pub mod author;

#[cfg(test)]
mod tests;

/// Canonical 48 kHz audio sample rate shared with `world::audio::RATE`.
pub const RATE: usize = world::audio::RATE as usize;
pub const MAX_FRAMES: usize = RATE * 3600;
pub const MAX_LIVE: usize = RATE * 7200;
pub const MAX_WORK: u64 = 10_000_000_000;

/// Embedded version 1 DSP library JSON (`reed`, `glass`, `air`, `echo`, `bloom`, `tremolo`).
pub const DSP_LIBRARY_JSON: &str = include_str!("../dsp.json");

/// Parse and return the embedded version 1 Audio DSP library definition.
pub fn dsp_library() -> serde_json::Value {
    serde_json::from_str(DSP_LIBRARY_JSON).expect("embedded audio dsp.json")
}

/// Recipe/clip identifier rule preserving exact cooker parity (`1..=96` ASCII alphanumeric/`_`/`-`/`.`, not `.` or `..`).
pub(crate) fn valid_cook_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && id != "."
        && id != ".."
}

/// Zero-sized plugin descriptor implementing `SimPlugin`, and (under feature flags)
/// `RenderPlugin` (`feature = "render"`) and `AuthorPlugin` (`feature = "author"`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioPlugin;

/// Register `AudioPlugin` globally as a `world::plugin::SimPlugin`.
pub fn register_sim() {
    world::plugin::register_global_sim_plugin(AudioPlugin);
}

/// Register `AudioPlugin` globally as a `render::plugin::RenderPlugin`.
#[cfg(feature = "render")]
pub fn register_render() {
    ::render::plugin::register_global_render_plugin(AudioPlugin);
}

/// Register `AudioPlugin` globally as an `engine::plugin::AuthorPlugin`.
#[cfg(feature = "author")]
pub fn register_author() {
    engine::plugin::register_global_author_plugin(AudioPlugin);
}

/// Register all enabled `pe-audio` plugin facets (`SimPlugin`, plus `RenderPlugin` and/or
/// `AuthorPlugin` depending on enabled Cargo features).
pub fn register_all() {
    register_sim();
    #[cfg(feature = "render")]
    register_render();
    #[cfg(feature = "author")]
    register_author();
}
