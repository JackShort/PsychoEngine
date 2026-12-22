#[path = "../src/shader_source.rs"]
#[allow(dead_code)]
mod shader_source;
#[test]
fn diagnostic_entry_points_are_portable() {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let load = |name: &str| std::fs::read_to_string(format!("src/shaders/{name}.wgsl")).unwrap();
    for files in [
        &["main", "diagnostics"][..],
        &["diagnostic_edges"],
        &["diagnostic_overlay"],
    ] {
        let source = files.iter().map(|s| load(s)).collect::<Vec<_>>().join("\n");
        let source = match files[0] {
            "diagnostic_edges" => source,
            first => shader_source::link(&source, first == "main"),
        };
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
    }
}
