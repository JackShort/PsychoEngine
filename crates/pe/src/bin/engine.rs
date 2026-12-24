//! The engine's own command line, with all of its plugins.

fn main() {
    pe::launch(pe::register_plugins, None)
}
