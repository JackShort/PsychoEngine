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
            _ => shader(file),
        };
        list.push(module(file, shader_source::link(&src, matches!(file, "main" | "probes"))));
    }
    // Standard's forward pass with 1K and 2K detail layers and virtual
    // tiles, its coverage test writing tile requests, as tests/material_detail.rs links it.
    let main = materials::link_virtual(materials::link(shader("main"), true), true).replace("/*OE_COVERAGE_ID*/", "_=virtual_request(v);");
    list.push(module("main (detail and virtual tiles)", shader_source::link(&main, true)));
    let custom_gbuf = shader("custom_gbuf");
    list.push(module("custom_gbuf", shader_source::link_custom_gbuf(&custom_gbuf, false)));
    let custom_gbuf_dt = materials::link_virtual(materials::link(custom_gbuf, true), true).replace("/*OE_COVERAGE_ID*/", "_=virtual_request(v);");
    list.push(module("custom_gbuf (detail and virtual tiles)", shader_source::link_custom_gbuf(&custom_gbuf_dt, false)));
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

#[test]
fn per_master_wpo_surface_mask_translates_to_hlsl_and_spirv() {
    use naga::back::hlsl::ShaderModel as M;
    use std::collections::BTreeMap;
    use std::time::Instant;
    use world::materials::{BlendMode, MaterialAsset, ParamKind, ParamSpec, ParamValue};

    let mut project = world::fixtures::example();
    project.materials.insert(
        "wpo_full_master".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            max_displacement_m: Some(1.0),
            params: BTreeMap::from([
                (
                    "amp".into(),
                    ParamSpec {
                        kind: ParamKind::Scalar,
                        default: ParamValue::Scalar(0.35),
                        min: None,
                        max: None,
                        description: None,
                    },
                ),
                (
                    "tex".into(),
                    ParamSpec {
                        kind: ParamKind::Surface,
                        default: ParamValue::Text("stone".into()),
                        min: None,
                        max: None,
                        description: None,
                    },
                ),
            ]),
            vertex: Some(
                "var o = oe_vertex(v);\nlet w = sin(v.position.x * 2.0 + v.seconds * 3.0) * params.amp;\no.offset = vec3f(0.0, w, 0.0);\nreturn o;"
                    .into(),
            ),
            mask: Some("return step(0.25, oe_fbm2(p.uv * 4.0, 3u));".into()),
            surface: Some(
                r#"var o = oe_surface(p);
let s = oe_sample(params.tex, p.uv);
let h = oe_fbm2(p.uv * 6.0, 3u);
o.base = mix(s.base, vec3f(0.2, 0.7, 0.9), h);
o.normal_tangent = oe_bump_height(h, p.uv, 0.4);
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );

    let main_wpo = world::materials::apply_single_custom_material(&project, "wpo_full_master", &shader("main"))
        .expect("apply_single_custom_material");
    let main_wpo = materials::link_virtual(materials::link(main_wpo, true), true);
    let code = shader_source::link_custom(&main_wpo, true, true);

    let parse_start = Instant::now();
    let module = naga::front::wgsl::parse_str(&code)
        .unwrap_or_else(|e| panic!("per-master WPO parse failed:\n{}", e.emit_to_string(&code)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .unwrap_or_else(|e| panic!("per-master WPO validation failed:\n{}", e.emit_to_string(&code)));
    let parse_validate_ms = parse_start.elapsed().as_secs_f64() * 1000.0;

    let mut hlsl_total_ms = 0.0_f64;
    let mut spv_total_ms = 0.0_f64;
    let mut failures = Vec::new();
    let mut translated_eps = 0usize;

    let target_entries = [
        "visual",
        "visual_depth",
        "visual_near",
        "visual_far",
        "model_surface",
        "transparent",
        "coverage",
        "id_coverage",
        "visual_cutout",
        "solid_depth",
        "solid_coverage",
    ];
    for entry in &module.entry_points {
        if !target_entries.contains(&entry.name.as_str()) {
            continue;
        }
        let constants = naga::back::PipelineConstants::default();
        let (proc_mod, proc_info) = naga::back::pipeline_constants::process_overrides(
            &module,
            &info,
            Some((entry.stage, &entry.name)),
            &constants,
        )
        .unwrap_or_else(|e| panic!("{} override: {e}", entry.name));
        let (pm, pi) = (proc_mod.as_ref(), proc_info.as_ref());

        let t0 = Instant::now();
        let hlsl_opts = naga::back::hlsl::Options { shader_model: M::V6_0, ..Default::default() };
        let hlsl_pipe = naga::back::hlsl::PipelineOptions {
            entry_point: Some((entry.stage, entry.name.clone())),
            multisampled: false,
        };
        let mut hlsl_out = String::new();
        match naga::back::hlsl::Writer::new(&mut hlsl_out, &hlsl_opts, &hlsl_pipe).write(pm, pi, None) {
            Ok(_) => hlsl_total_ms += t0.elapsed().as_secs_f64() * 1000.0,
            Err(e) => failures.push(format!("{} HLSL SM6.0: {e}", entry.name)),
        }

        let t1 = Instant::now();
        let spv_opts = naga::back::spv::Options { lang_version: (1, 0), ..Default::default() };
        let spv_pipe = naga::back::spv::PipelineOptions {
            shader_stage: entry.stage,
            entry_point: entry.name.clone(),
        };
        match naga::back::spv::write_vec(pm, pi, &spv_opts, Some(&spv_pipe)) {
            Ok(_) => spv_total_ms += t1.elapsed().as_secs_f64() * 1000.0,
            Err(e) => failures.push(format!("{} SPIR-V 1.0: {e}", entry.name)),
        }
        translated_eps += 1;
    }

    assert_eq!(translated_eps, target_entries.len());
    eprintln!(
        "[per-master translation] wpo_full_master ({translated_eps} entry points): parse+validate={parse_validate_ms:.2} ms, HLSL SM6.0={hlsl_total_ms:.2} ms, SPIR-V 1.0={spv_total_ms:.2} ms"
    );
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
}

/// Phase 3 per-Master lean `custom_gbuf.wgsl` (WPO + surface + mask) AND
/// `main.wgsl::custom_resolve` (base + ray queries) translate cleanly to HLSL
/// SM 6.0 / SM 6.5 and SPIR-V 1.0 / 1.4, and print Phase 3 vs Phase 2
/// translation time comparison.
#[test]
fn phase3_per_master_custom_gbuf_and_custom_resolve_translate_to_hlsl_and_spirv() {
    use naga::back::hlsl::ShaderModel as M;
    use std::collections::BTreeMap;
    use std::time::Instant;
    use world::materials::{BlendMode, MaterialAsset, ParamKind, ParamSpec, ParamValue};

    let mut project = world::fixtures::example();
    project.materials.insert(
        "wpo_full_master".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            max_displacement_m: Some(1.0),
            params: BTreeMap::from([
                (
                    "amp".into(),
                    ParamSpec {
                        kind: ParamKind::Scalar,
                        default: ParamValue::Scalar(0.35),
                        min: None,
                        max: None,
                        description: None,
                    },
                ),
                (
                    "tex".into(),
                    ParamSpec {
                        kind: ParamKind::Surface,
                        default: ParamValue::Text("stone".into()),
                        min: None,
                        max: None,
                        description: None,
                    },
                ),
            ]),
            vertex: Some(
                "var o = oe_vertex(v);\nlet w = sin(v.position.x * 2.0 + v.seconds * 3.0) * params.amp;\no.offset = vec3f(0.0, w, 0.0);\nreturn o;"
                    .into(),
            ),
            mask: Some("return step(0.25, oe_fbm2(p.uv * 4.0, 3u));".into()),
            surface: Some(
                r#"var o = oe_surface(p);
let s = oe_sample(params.tex, p.uv);
let h = oe_fbm2(p.uv * 6.0, 3u);
o.base = mix(s.base, vec3f(0.2, 0.7, 0.9), h);
o.normal_tangent = oe_bump_height(h, p.uv, 0.4);
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );

    let gbuf_wpo = world::materials::apply_single_custom_material(&project, "wpo_full_master", &shader("custom_gbuf"))
        .expect("apply_single_custom_material to custom_gbuf");
    let gbuf_wpo = materials::link_virtual(materials::link(gbuf_wpo, true), true);
    let gbuf_code = shader_source::link_custom_gbuf(&gbuf_wpo, true);

    let t_parse = Instant::now();
    let module = naga::front::wgsl::parse_str(&gbuf_code)
        .unwrap_or_else(|e| panic!("Phase 3 custom_gbuf parse failed:\n{}", e.emit_to_string(&gbuf_code)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .unwrap_or_else(|e| panic!("Phase 3 custom_gbuf validation failed:\n{}", e.emit_to_string(&gbuf_code)));
    let gbuf_parse_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let mut hlsl_ms = 0.0_f64;
    let mut spv_ms = 0.0_f64;
    let mut failures = Vec::new();
    let expected_entries = [
        "visual",
        "visual_depth",
        "visual_near",
        "visual_far",
        "custom_gbuf_model",
        "coverage",
        "id_coverage",
        "visual_cutout",
        "solid_depth",
        "solid_coverage",
    ];
    let mut translated = 0usize;
    for entry in &module.entry_points {
        if !expected_entries.contains(&entry.name.as_str()) {
            continue;
        }
        let constants = naga::back::PipelineConstants::default();
        let (proc_mod, proc_info) = naga::back::pipeline_constants::process_overrides(
            &module,
            &info,
            Some((entry.stage, &entry.name)),
            &constants,
        )
        .unwrap_or_else(|e| panic!("{} override: {e}", entry.name));
        let (pm, pi) = (proc_mod.as_ref(), proc_info.as_ref());

        let t0 = Instant::now();
        let hlsl_opts = naga::back::hlsl::Options { shader_model: M::V6_0, ..Default::default() };
        let hlsl_pipe = naga::back::hlsl::PipelineOptions {
            entry_point: Some((entry.stage, entry.name.clone())),
            multisampled: false,
        };
        let mut hlsl_out = String::new();
        match naga::back::hlsl::Writer::new(&mut hlsl_out, &hlsl_opts, &hlsl_pipe).write(pm, pi, None) {
            Ok(_) => hlsl_ms += t0.elapsed().as_secs_f64() * 1000.0,
            Err(e) => failures.push(format!("custom_gbuf/{} HLSL SM6.0: {e}", entry.name)),
        }

        let t1 = Instant::now();
        let spv_opts = naga::back::spv::Options { lang_version: (1, 0), ..Default::default() };
        let spv_pipe = naga::back::spv::PipelineOptions {
            shader_stage: entry.stage,
            entry_point: entry.name.clone(),
        };
        match naga::back::spv::write_vec(pm, pi, &spv_opts, Some(&spv_pipe)) {
            Ok(_) => spv_ms += t1.elapsed().as_secs_f64() * 1000.0,
            Err(e) => failures.push(format!("custom_gbuf/{} SPIR-V 1.0: {e}", entry.name)),
        }
        translated += 1;
    }
    assert_eq!(translated, expected_entries.len());

    // Measure Phase 2 `main.wgsl` single-master translation right beside it for apples-to-apples ratio.
    let main_wpo = world::materials::apply_single_custom_material(&project, "wpo_full_master", &shader("main"))
        .expect("apply_single_custom_material to main");
    let main_wpo = materials::link_virtual(materials::link(main_wpo, true), true);
    let main_code = shader_source::link_custom(&main_wpo, true, true);
    let t_p2 = Instant::now();
    let p2_mod = naga::front::wgsl::parse_str(&main_code).unwrap();
    let p2_info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&p2_mod)
        .unwrap();
    let p2_parse_ms = t_p2.elapsed().as_secs_f64() * 1000.0;
    let p2_ep = p2_mod.entry_points.iter().find(|e| e.name == "model_surface").unwrap();
    let (p2_pm, p2_pi) = naga::back::pipeline_constants::process_overrides(
        &p2_mod,
        &p2_info,
        Some((p2_ep.stage, &p2_ep.name)),
        &naga::back::PipelineConstants::default(),
    )
    .unwrap();
    let t_p2_h = Instant::now();
    let mut tmp = String::new();
    naga::back::hlsl::Writer::new(
        &mut tmp,
        &naga::back::hlsl::Options { shader_model: M::V6_0, ..Default::default() },
        &naga::back::hlsl::PipelineOptions { entry_point: Some((p2_ep.stage, p2_ep.name.clone())), multisampled: false },
    )
    .write(p2_pm.as_ref(), p2_pi.as_ref(), None)
    .unwrap();
    let p2_model_hlsl_ms = t_p2_h.elapsed().as_secs_f64() * 1000.0;

    // Also explicitly verify `main.wgsl::custom_resolve` (base AND +ray_queries).
    let base_main = materials::link_virtual(materials::link(shader("main"), true), true);
    for (label, code, caps, sm, spv_ver) in [
        (
            "main/custom_resolve",
            shader_source::link(&base_main, true),
            Capabilities::CUBE_ARRAY_TEXTURES,
            M::V6_0,
            (1, 0),
        ),
        (
            "main+rays/custom_resolve",
            shader_source::link_ray_query(&base_main),
            Capabilities::RAY_QUERY | Capabilities::CUBE_ARRAY_TEXTURES,
            M::V6_5,
            (1, 4),
        ),
    ] {
        let m = naga::front::wgsl::parse_str(&code).unwrap();
        let inf = Validator::new(ValidationFlags::all(), caps).validate(&m).unwrap();
        let ep = m
            .entry_points
            .iter()
            .find(|e| e.name == "custom_resolve")
            .expect("custom_resolve entry point");
        let (pm, pi) = naga::back::pipeline_constants::process_overrides(
            &m,
            &inf,
            Some((ep.stage, &ep.name)),
            &naga::back::PipelineConstants::default(),
        )
        .unwrap();
        let mut out = String::new();
        if let Err(e) = naga::back::hlsl::Writer::new(
            &mut out,
            &naga::back::hlsl::Options { shader_model: sm, ..Default::default() },
            &naga::back::hlsl::PipelineOptions { entry_point: Some((ep.stage, ep.name.clone())), multisampled: false },
        )
        .write(pm.as_ref(), pi.as_ref(), None)
        {
            failures.push(format!("{label} HLSL {sm:?}: {e}"));
        }
        if let Err(e) = naga::back::spv::write_vec(
            pm.as_ref(),
            pi.as_ref(),
            &naga::back::spv::Options { lang_version: spv_ver, ..Default::default() },
            Some(&naga::back::spv::PipelineOptions { shader_stage: ep.stage, entry_point: ep.name.clone() }),
        ) {
            failures.push(format!("{label} SPIR-V {spv_ver:?}: {e}"));
        }
    }

    eprintln!(
        "[Phase 3 vs Phase 2 translation] custom_gbuf ({translated} eps): parse+val={gbuf_parse_ms:.2} ms (vs Phase 2 main {p2_parse_ms:.2} ms, {:.2}x faster), all-10 HLSL SM6.0={hlsl_ms:.2} ms (vs Phase 2 model_surface alone {p2_model_hlsl_ms:.2} ms), all-10 SPIR-V 1.0={spv_ms:.2} ms",
        p2_parse_ms / gbuf_parse_ms.max(0.001)
    );
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
}
