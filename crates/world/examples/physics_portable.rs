//! The benchmark scenes as a library with one entry, so the same simulation
//! can run natively and as plain WebAssembly. `tests/physics_portable.mjs`
//! compares the two.
//!
//!   cargo build --release -p world --example physics_portable --target wasm32-unknown-unknown
use world::Terrain;

#[path = "support/physics_scenes.rs"]
mod scenes;

/// Step a scene and return the leading 64 bits of its state digest.
/// Zero reports an unknown scene or a failed tick.
#[unsafe(no_mangle)]
pub extern "C" fn digest(scene: u32, bodies: u32, ticks: u32) -> u64 {
    let Some(name) = scenes::NAMES.get(scene as usize) else { return 0 };
    let mut w = scenes::scene(name, bodies as usize);
    let terrain = Terrain::default();
    for _ in 0..ticks {
        if w.step(&terrain, 0.).is_err() {
            return 0;
        }
    }
    u64::from_str_radix(&world::fingerprint(&w)[..16], 16).unwrap_or(0)
}
