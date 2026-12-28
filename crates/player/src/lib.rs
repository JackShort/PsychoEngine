//! Thin WebAssembly assembly target for the browser player.
//! Compiles `render`, `world`, and all enabled plugin crates into one monolithic Wasm binary.
mod gpu_policy;
pub use gpu_policy::GpuPolicy;
pub use render::*;

/// Register all statically compiled first-party plugins (`SimPlugin` and `RenderPlugin`)
/// for the browser player target.
///
/// Safe to call multiple times; global plugin registries are idempotent by `PluginId`.
pub fn register_plugins() {
    pe_atmosphere::register_all();
    pe_ocean::register_all();
    pe_vfx::register_all();
    pe_animation::register_all();
    pe_cloth::register_all();
    pe_fluids::register_all();
    pe_vegetation::register_all();
    pe_audio::register_all();
    pe_vehicles::register_all();
    pe_destruction::register_all();
    pe_crowds::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_ui::register_all();
}

/// Register all statically compiled first-party plugins for the browser target.
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn init_plugins() {
    register_plugins();
}
