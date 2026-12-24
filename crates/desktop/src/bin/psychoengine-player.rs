//! The player that `export.native` packs, with all of the engine's own plugins.
// Opening a game on Windows must not open a console. See console.rs.
#![windows_subsystem = "windows"]

/// Register all statically compiled first-party plugins (`SimPlugin` and `RenderPlugin`)
/// for the native desktop player target.
fn register_plugins() {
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

fn main() -> std::process::ExitCode {
    desktop::launch(register_plugins)
}
