use naga::valid::{Capabilities, ValidationFlags, Validator};
#[path = "../src/shader_source.rs"]
mod shader_source;
#[test]
fn validate_shaders() {
    let shader = |name: &str| std::fs::read_to_string(format!("src/shaders/{name}.wgsl")).unwrap();
    for file in [
        "visibility",
        "refinement",
        "vis_raster",
        "probes",
        "main",
        "screen",
        "clouds",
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
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES);
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{file}\n{}\n{e:?}", e.emit_to_string(&code)));
        println!(
            "{} entry points valid for {file}",
            module.entry_points.len()
        );
        if file == "screen" {
            let code_f16 = shader_source::link_with_f16(&src, false, true);
            let module_f16 = naga::front::wgsl::parse_str(&code_f16)
                .unwrap_or_else(|e| panic!("{file} (f16)\n{}", e.emit_to_string(&code_f16)));
            let mut validator_f16 =
                Validator::new(ValidationFlags::all(), Capabilities::SHADER_FLOAT16);
            validator_f16
                .validate(&module_f16)
                .unwrap_or_else(|e| panic!("{file} (f16)\n{}\n{e:?}", e.emit_to_string(&code_f16)));
            println!(
                "{} entry points valid for {file} (f16)",
                module_f16.entry_points.len()
            );
        }
    }
    // Depth copies between local shadow tiles stand alone, unlinked.
    let code = shader("local_blit");
    let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("local_blit\n{}", e.emit_to_string(&code)));
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|e| panic!("local_blit\n{}\n{e:?}", e.emit_to_string(&code)));
    // Compiled on its own, without the shared prelude.
    for standalone in ["relocate", "sim_xpbd"] {
        let code = shader(standalone);
        let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("{standalone}\n{}", e.emit_to_string(&code)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{standalone}\n{}\n{e:?}", e.emit_to_string(&code)));
    }
}
