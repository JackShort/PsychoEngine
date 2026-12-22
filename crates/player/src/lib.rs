//! Thin WebAssembly assembly target for the browser player.
//! Compiles `render`, `world`, and all enabled plugin crates into one monolithic Wasm binary.
pub use render::*;

/// Register all statically compiled first-party plugins (`SimPlugin` and `RenderPlugin`)
/// for the browser player target.
///
/// Safe to call multiple times; global plugin registries are idempotent by `PluginId`.
pub fn register_plugins() {
    pe_ocean::register_all();
}

/// Register all statically compiled first-party plugins for the browser target.
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn init_plugins() {
    register_plugins();
}
