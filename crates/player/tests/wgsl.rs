use naga::valid::{Capabilities, ValidationFlags, Validator};
#[path = "../src/shader_source.rs"]
mod shader_source;
#[test]
fn validate_shaders() {
    let shader = |name: &str| std::fs::read_to_string(format!("src/shaders/{name}.wgsl")).unwrap();
    for file in [
        "visibility",
        "refinement",
        "probes",
        "main",
        "screen",
        "particles",
        "emission",
        "survey",
    ] {
        let src = match file {
            "screen" => shader_source::image_formation(),
            "emission" => [world::water::WGSL, &shader(file)].join("\n"),
            _ => shader(file),
        };
        let code = shader_source::link(&src, matches!(file, "main" | "probes"));
        let module = naga::front::wgsl::parse_str(&code)
            .unwrap_or_else(|e| panic!("{file}\n{}", e.emit_to_string(&code)));
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{file}\n{}\n{e:?}", e.emit_to_string(&code)));
        println!(
            "{} entry points valid for {file}",
            module.entry_points.len()
        )
    }
}
