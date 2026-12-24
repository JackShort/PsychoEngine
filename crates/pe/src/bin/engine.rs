//! The engine's own command line, with all of its plugins.

/// Register all compiled-in Tier 1 plugins (`SimPlugin`, `AuthorPlugin`, etc.)
/// once at CLI startup before command discovery or dispatch.
fn register_plugins(){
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
    pe_network::register_all();
    pe_cinema::register_all();
    pe_navigation::register_all();
    pe_npc::register_all();
    pe_pcg::register_all();
    pe_ui::register_all();
    pe_importers::register_all();
    pe_terrain::register_all();
}

fn main() {
    pe::launch(register_plugins, None)
}
