//! The desktop player's shaders through the translators wgpu runs on
//! Direct3D 12 and Vulkan: naga's HLSL writer, at shader model 5.1 (FXC,
//! used where `dxcompiler.dll` is absent) and 6.0 (DXC), and its SPIR-V
//! writer at 1.0, the version a Vulkan 1.0 device takes. This runs on any
//! host, so a Mac shows what these writers refuse. It cannot show what the
//! driver's own compiler then does with the result.
use naga::valid::{Capabilities, ValidationFlags, Validator};
#[path = "../src/materials/link.rs"]
mod materials;
#[path = "../src/shader_source.rs"]
mod shader_source;

struct Module {
    name: String,
    code: String,
    capabilities: Capabilities,
    hlsl: &'static [naga::back::hlsl::ShaderModel],
    spirv: (u8, u8),
}

fn shader(name: &str) -> String {
    std::fs::read_to_string(format!("src/shaders/{name}.wgsl")).unwrap()
}

/// The modules the renderer builds, linked as `tests/wgsl.rs` links them.
fn modules() -> Vec<Module> {
    use naga::back::hlsl::ShaderModel as M;
    let both: &'static [M] = &[M::V5_1, M::V6_0];
    let module = |name: &str, code: String| Module { name: name.into(), code, capabilities: Capabilities::CUBE_ARRAY_TEXTURES, hlsl: both, spirv: (1, 0) };
    let mut list = vec![];
    for file in ["visibility", "refinement", "vis_raster", "probes", "main", "screen", "clouds", "particles", "emission", "survey"] {
        let src = match file {
            "screen" => shader_source::image_formation(),
            "emission" => [world::water::WGSL, &shader(file)].join("\n"),
            _ => shader(file),
        };
        list.push(module(file, shader_source::link(&src, matches!(file, "main" | "probes"))));
    }
    // Standard's forward pass with 1K and 2K detail layers and virtual
    // tiles, its coverage test writing tile requests, as tests/material_detail.rs links it.
    let main = materials::link_virtual(materials::link(shader("main"), true), true).replace("/*OE_COVERAGE_ID*/", "_=virtual_request(v);");
    list.push(module("main (detail and virtual tiles)", shader_source::link(&main, true)));
    for file in ["local_blit", "relocate", "ui", "debug_draw", "virtual_gather", "sim_xpbd"] {
        list.push(module(file, shader(file)));
    }
    // Half precision needs DXC's shader model 6.2 and a Vulkan device
    // with 16-bit storage, which the adapter reports.
    list.push(Module {
        name: "screen (f16)".into(),
        code: shader_source::link_with_f16(&shader_source::image_formation(), false, true),
        capabilities: Capabilities::SHADER_FLOAT16,
        hlsl: &[M::V6_2],
        spirv: (1, 0),
    });
    // Ray queries need shader model 6.5 and SPIR-V 1.4 (probes + forward reflections/shadows).
    list.push(Module {
        name: "probes (ray queries)".into(),
        code: shader_source::link_ray_query(&shader("probes")),
        capabilities: Capabilities::RAY_QUERY,
        hlsl: &[M::V6_5],
        spirv: (1, 4),
    });
    list.push(Module {
        name: "main (detail, virtual tiles, ray queries)".into(),
        code: shader_source::link_ray_query(&main),
        capabilities: Capabilities::RAY_QUERY | Capabilities::CUBE_ARRAY_TEXTURES,
        hlsl: &[M::V6_5],
        spirv: (1, 4),
    });
    list
}

#[test]
fn every_shader_translates_to_hlsl_and_spirv() {
    let mut failures = vec![];
    let mut written = 0;
    for m in modules() {
        let module = naga::front::wgsl::parse_str(&m.code).unwrap_or_else(|e| panic!("{}\n{}", m.name, e.emit_to_string(&m.code)));
        let info = Validator::new(ValidationFlags::all(), m.capabilities)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}\n{}", m.name, e.emit_to_string(&m.code)));
        for entry in &module.entry_points {
            // wgpu resolves `override` constants for the pipeline first.
            let constants = naga::back::PipelineConstants::default();
            let (module, info) = naga::back::pipeline_constants::process_overrides(&module, &info, Some((entry.stage, &entry.name)), &constants)
                .unwrap_or_else(|e| panic!("{} {}: {e}", m.name, entry.name));
            let (module, info) = (module.as_ref(), info.as_ref());
            for &model in m.hlsl {
                let options = naga::back::hlsl::Options { shader_model: model, ..Default::default() };
                let pipeline = naga::back::hlsl::PipelineOptions { entry_point: Some((entry.stage, entry.name.clone())), multisampled: false };
                let mut out = String::new();
                match naga::back::hlsl::Writer::new(&mut out, &options, &pipeline).write(module, info, None) {
                    Ok(_) => written += 1,
                    Err(e) => failures.push(format!("{} {} HLSL {model:?}: {e}", m.name, entry.name)),
                }
            }
            let options = naga::back::spv::Options { lang_version: m.spirv, ..Default::default() };
            let pipeline = naga::back::spv::PipelineOptions { shader_stage: entry.stage, entry_point: entry.name.clone() };
            match naga::back::spv::write_vec(module, info, &options, Some(&pipeline)) {
                Ok(_) => written += 1,
                Err(e) => failures.push(format!("{} {} SPIR-V {:?}: {e}", m.name, entry.name, m.spirv)),
            }
        }
    }
    println!("{written} translations");
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
}
