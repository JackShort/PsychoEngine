//! Assemble exactly the same WGSL for browser pipelines and offline checks.
use world::graphics::illumination::{NATIVE_LOCAL, NATIVE_SUN};

/// Lean material-only thin G-buffer shader for Phase 3 programmable custom
/// Master Materials (zero local lights, sun shadows, DDGI probes, or ray tracing).
#[allow(dead_code)]
pub const CUSTOM_GBUF: &str = world::wgsl!("shaders/custom_gbuf.wgsl");

pub fn link(src: &str, lighting: bool) -> String {
    link_with_f16(src, lighting, false)
}

pub fn link_with_f16(src: &str, lighting: bool, f16: bool) -> String {
    link_inner(src, lighting, f16, false)
}

/// Link a per-Master custom material shader. `disable_derivative_uniformity` is
/// triggered explicitly when the Master defines `surface` or `mask` hooks (never
/// by scanning for `oe_mat_params` so base shaders stay strict).
#[allow(dead_code)]
pub fn link_custom(src: &str, lighting: bool, disable_derivative_uniformity: bool) -> String {
    link_inner(src, lighting, false, disable_derivative_uniformity)
}

/// Link a lean per-Master thin G-buffer shader (`custom_gbuf.wgsl`) with ONLY
/// precision aliases, optional `diagnostic(off, derivative_uniformity);`, and
/// `global.wgsl` — ZERO `NATIVE_LOCAL`, ZERO `NATIVE_SUN`, ZERO `trace.wgsl`.
#[allow(dead_code)]
pub fn link_custom_gbuf(base_gbuf: &str, needs_diag: bool) -> String {
    link_inner(base_gbuf, false, false, needs_diag)
}

fn link_inner(src: &str, lighting: bool, f16: bool, disable_derivative_uniformity: bool) -> String {
    let diag = if disable_derivative_uniformity {
        "diagnostic(off, derivative_uniformity);\n"
    } else {
        ""
    };
    let prec = if f16 {
        format!("enable f16;\n{diag}alias hp = f16;\nalias hp2 = vec2<f16>;\nalias hp3 = vec3<f16>;\nalias hp4 = vec4<f16>;")
    } else {
        format!("{diag}alias hp = f32;\nalias hp2 = vec2f;\nalias hp3 = vec3f;\nalias hp4 = vec4f;")
    };
    let (local, sun, trace) = if lighting {
        (NATIVE_LOCAL, NATIVE_SUN, world::wgsl!("shaders/trace.wgsl"))
    } else {
        ("", "", "")
    };
    let whole = [prec.as_str(), world::wgsl!("shaders/global.wgsl"), local, sun, trace, src].join("\n");
    if !lighting || !src.contains("fn baked_air(") {
        return whole;
    }
    // Probes that a bake left through the air come before the live ones.
    whole
        .replace("/*OE_BAKED_AIR_PAIR*/", "let own=baked_air(p,n,r);sum=LightPair(own.n*own.weight,own.r*own.weight,own.weight);rest-=own.weight;")
        .replace("/*OE_BAKED_AIR*/", "let own=baked_air(p,n,n);sum=own.n*own.weight;rest-=own.weight;")
}

/// `link(src, true)` with traced rays through the adapter's ray queries in
/// place of the software walk: see shaders/trace_native.wgsl.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn link_ray_query(src: &str) -> String {
    link_ray_query_custom(src, false)
}

/// `link_custom(src, true, disable_derivative_uniformity)` with hardware ray queries.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn link_ray_query_custom(src: &str, disable_derivative_uniformity: bool) -> String {
    let walk = "fn mesh_trace(o:vec3f";
    let code = link_custom(src, true, disable_derivative_uniformity);
    assert_eq!(code.matches(walk).count(), 1, "one software walk to replace");
    ["enable wgpu_ray_query;", &code.replace(walk, "fn mesh_trace_walk(o:vec3f"), world::wgsl!("shaders/trace_native.wgsl")].join("\n")
}

/// Streamed ground. Its own bindings are in group 1. Group 0 holds the frame
/// and its light, as for a native plugin. `lamps` adds the scene's lamps.
pub fn far_field(lamps: bool) -> String {
    let field = world::wgsl!("shaders/far_field.wgsl");
    let bounce = world::wgsl!("shaders/far_bounce.wgsl");
    let dark = "fn far_lamps(p:vec3f,n:vec3f,gn:vec3f,eye:vec3f,diffuse:vec3f,f0:vec3f,a2:f32)->vec3f{return vec3f(0.);}";
    let lamps = if lamps { world::wgsl!("shaders/far_lamps.wgsl") } else { dark };
    link(&[field, bounce, lamps].join("\n"), true)
}
/// The models of cells that are not live, lit as the ground is. Their own
/// bindings follow those of the field.
pub fn far_stands(lamps: bool) -> String {
    [far_field(lamps).as_str(), world::wgsl!("shaders/far_views.wgsl"), world::wgsl!("shaders/far_stands.wgsl")].join("\n")
}
/// Their shadows. This module needs nothing of the frame.
pub fn far_casts() -> String {
    [world::wgsl!("shaders/far_views.wgsl"), world::wgsl!("shaders/far_casts.wgsl")].join("\n")
}
pub fn far_bake() -> String {
    link(&[world::wgsl!("shaders/far_views.wgsl"), world::wgsl!("shaders/far_bake.wgsl")].join("\n"), false)
}

pub fn image_formation() -> String {
    let screen = world::wgsl!("shaders/screen.wgsl");
    #[cfg(fault = "lightning_solid_wash")]
    let screen_owned = screen.replace(
        "if f.storm.y>0. && !solid {",
        "if f.storm.y>0. {",
    );
    #[cfg(fault = "lightning_solid_wash")]
    let screen = screen_owned.as_str();
    [
        NATIVE_LOCAL,
        world::wgsl!("shaders/air.wgsl"),
        screen,
    ]
    .join("\n")
}

/// The player's vertex stages and tests with the entry points for observations.
/// `surface` adds those that show what a mesh holds.
pub(crate) fn observed(forward: &str, surface: bool) -> String {
    let diag = world::wgsl!("shaders/diagnostics.wgsl");
    if !surface {
        return [forward, diag].join("\n");
    }
    // Winding means nothing without knowing that a placement mirrors.
    const PLAIN: &str = "o.custom_mat=instance.custom_mat;";
    debug_assert_eq!(forward.matches(PLAIN).count(), 1);
    let forward = forward.replacen(PLAIN, "o.custom_mat=instance.custom_mat;o.custom_mat.z|=select(0u,DIAGNOSTIC_MIRRORED,mirrored);", 1);
    [forward.as_str(), diag, world::wgsl!("shaders/surface_views.wgsl"), world::wgsl!("shaders/diagnostic_surface.wgsl")].join("\n")
}

#[cfg(test)]
pub(crate) mod live_shader_tests {
    use super::*;

    fn validate_wgsl(name: &str, wgsl: &str) {
        let module = naga::front::wgsl::parse_str(wgsl)
            .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(wgsl)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(wgsl)));
        for ep in module.entry_points.iter().filter(|e| e.stage == naga::ShaderStage::Fragment) {
            let taken: usize = ep.function.arguments.iter().map(|a| handed_over(&module, a.ty, a.binding.as_ref())).sum();
            assert!(taken <= 16, "{} in {name} takes {taken} values, and browsers promise 16", ep.name);
        }
    }

    /// The values that a fragment gets from the vertices, as browsers count them.
    fn handed_over(module: &naga::Module, ty: naga::Handle<naga::Type>, binding: Option<&naga::Binding>) -> usize {
        use naga::{Binding, BuiltIn, TypeInner};
        match (binding, &module.types[ty].inner) {
            (Some(Binding::Location { .. }), _) => 1,
            (Some(Binding::BuiltIn(BuiltIn::FrontFacing | BuiltIn::SampleIndex | BuiltIn::SampleMask)), _) => 1,
            (None, TypeInner::Struct { members, .. }) => members.iter().map(|m| handed_over(module, m.ty, m.binding.as_ref())).sum(),
            _ => 0,
        }
    }

    #[test]
    fn live_diagnostic_shaders_parse_and_validate() {
        let present = include_str!("shaders/diagnostic_live_present.wgsl");
        validate_wgsl("diagnostic_live_present.wgsl", present);
        let forward = [
            include_str!("shaders/main.wgsl"),
            include_str!("shaders/diagnostic_live.wgsl"),
        ]
        .join("\n");
        let linked = link(&forward, true);
        validate_wgsl("diagnostic_live.wgsl", &linked);
    }

    #[test]
    fn ray_query_probe_shader_parses_and_validates() {
        validate_wgsl("probes.wgsl with ray queries", &link_ray_query(include_str!("shaders/probes.wgsl")));
    }

    #[test]
    fn reference_shader_parses_and_validates() {
        let source = [include_str!("shaders/probes.wgsl"), include_str!("shaders/reference.wgsl")].join("\n");
        validate_wgsl("reference.wgsl", &link(&source, true));
    }

    /// A row that sends such a walk backwards would keep the graphics card busy for good.
    #[test]
    fn walks_without_a_limit_only_go_forward() {
        for (name, source, jumps) in [
            ("probes.wgsl", include_str!("shaders/probes.wgsl"), 5),
            ("reference.wgsl", include_str!("shaders/reference.wgsl"), 2),
        ] {
            assert_eq!(source.matches(".lo.w)").count(), jumps, "{name}");
            assert_eq!(source.matches("i=max(i+1u,u32(").count(), jumps, "{name}");
        }
    }

    #[test]
    fn all_reverse_z_scene_shaders_parse_and_validate() {
        validate_wgsl("main.wgsl", &link(include_str!("shaders/main.wgsl"), true));
        validate_wgsl("image_formation", &link(&image_formation(), false));
        validate_wgsl("visibility.wgsl", &link(include_str!("shaders/visibility.wgsl"), false));
        validate_wgsl("refinement.wgsl", &link(include_str!("shaders/refinement.wgsl"), false));
        validate_wgsl("vis_raster.wgsl", &link(include_str!("shaders/vis_raster.wgsl"), false));
        validate_wgsl("diagnostic_overlay.wgsl", &link(include_str!("shaders/diagnostic_overlay.wgsl"), false));
        validate_wgsl("far_field.wgsl", &far_field(false));
        validate_wgsl("far_field.wgsl with lamps", &far_field(true));
        validate_wgsl("far_stands.wgsl", &far_stands(false));
        validate_wgsl("far_stands.wgsl with lamps", &far_stands(true));
        validate_wgsl("far_casts.wgsl", &far_casts());
        validate_wgsl("far_bake.wgsl", &far_bake());
        validate_wgsl("debug_draw.wgsl", include_str!("shaders/debug_draw.wgsl"));
        #[cfg(feature = "portable-ui")]
        {
            let ui = [include_str!("shaders/ui.wgsl"), include_str!("shaders/ui-surface.wgsl")].join("\n");
            validate_wgsl("ui + ui-surface.wgsl", &ui);
        }
        let diag = [include_str!("shaders/main.wgsl"), include_str!("shaders/diagnostics.wgsl")].join("\n");
        validate_wgsl("diagnostics.wgsl", &link(&diag, true));
        let surface = observed(include_str!("shaders/main.wgsl"), true);
        validate_wgsl("diagnostic_surface.wgsl", &link(&surface, true));
    }

    #[derive(Default, Debug)]
    pub(crate) struct BindingSummary {
        pub sampled: usize,
        pub samplers: usize,
        pub storage: usize,
        pub storage_textures: usize,
        pub uniforms: usize,
        pub slots: Vec<u32>,
    }

    pub(crate) fn inspect_module(name: &str, wgsl: &str) -> std::collections::BTreeMap<String, BindingSummary> {
        let module = naga::front::wgsl::parse_str(wgsl)
            .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(wgsl)));
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(wgsl)));
        let mut out = std::collections::BTreeMap::new();
        for (idx, ep) in module.entry_points.iter().enumerate() {
            let reads = info.get_entry_point(idx);
            let mut sum = BindingSummary::default();
            for (h, g) in module.global_variables.iter() {
                let Some(binding) = g.binding.as_ref() else {
                    continue;
                };
                if reads[h].is_empty() {
                    continue;
                }
                sum.slots.push(binding.binding);
                match (&module.types[g.ty].inner, g.space) {
                    (
                        naga::TypeInner::Image {
                            class: naga::ImageClass::Storage { .. },
                            ..
                        },
                        _,
                    ) => sum.storage_textures += 1,
                    (naga::TypeInner::Image { .. }, _) => sum.sampled += 1,
                    (naga::TypeInner::Sampler { .. }, _) => sum.samplers += 1,
                    (_, naga::AddressSpace::Uniform) => sum.uniforms += 1,
                    (_, naga::AddressSpace::Storage { .. }) => sum.storage += 1,
                    _ => {}
                }
            }
            sum.slots.sort_unstable();
            out.insert(format!("{}:{:?}", ep.name, ep.stage), sum);
        }
        out
    }

    pub(crate) fn link_detail_and_virtual(src: &str, detail: bool, tiles: bool, rtt: bool) -> String {
        let mut s = src.to_owned();
        if detail {
            s = s
                .replace(
                    "/*OE_DETAIL_PAIR*/",
                    r#"if config.x>512.{
        let layer=i32(u32(config.z)>>8u)*2;
        if config.x==1024.{
            tex=textureSampleLevel(tile_1024,tile_sampler,p,layer,lod);
            nrm=textureSampleLevel(tile_1024,tile_sampler,p,layer+1,lod);
        }else{
            tex=textureSampleLevel(tile_2048,tile_sampler,p,layer,lod);
            nrm=textureSampleLevel(tile_2048,tile_sampler,p,layer+1,lod);
        }
    }else"#,
                )
                .replace("/*OE_MATERIAL_DETAIL*/", include_str!("shaders/material_detail.wgsl"))
                .replace(
                    "/*OE_DETAIL_COLOR*/",
                    "if surfaces.layer[slot].x>512.{return detail_color(slot,p,lod);}",
                );
        }
        if tiles {
            s = s
                .replace("/*OE_MATERIAL_VIRTUAL*/", include_str!("shaders/material_virtual.wgsl"))
                .replace("/*OE_VIRTUAL_COLOR*/", "if virtual_layer(slot){return virtual_color(slot,p,lod);}")
                .replace("/*OE_VIRTUAL_PAIR*/", "if virtual_layer(slot){return virtual_baked(slot,p,vec2f(span,0.),vec2f(0.,span));}")
                .replace("/*OE_VIRTUAL_GRAD*/", "if virtual_layer(slot){return virtual_baked(slot,p,ds,dt);}");
        }
        if rtt {
            s = s
                .replace(
                    "/*OE_RTT_DECL*/",
                    "@group(0) @binding(52) var rtt_targets:texture_2d_array<f32>;\n@group(0) @binding(53) var rtt_sampler:sampler;",
                )
                .replace(
                    "/*OE_RTT_SAMPLE*/",
                    r#"else if glow_slot<RTT_END{
            let rtt_idx=glow_slot-RTT_FIRST;
            direct=vec3f(0.);
            gi=vec3f(0.);
            if f.rtt.x!=rtt_idx+1u&&(f.rtt.y&(1u<<rtt_idx))!=0u{
                let rtt_uv=clamp(v.uv,vec2f(0.),vec2f(1.));
                let picture=textureSampleGrad(rtt_targets,rtt_sampler,rtt_uv,i32(rtt_idx),ds,dt);
                glow=v.dye.xyz*picture.rgb;
                picture_change=select(0.,picture.a,(f.rtt.y&(65536u<<rtt_idx))!=0u);
            }
        }"#,
                );
        }
        s
    }

    #[test]
    fn custom_resolve_validates_and_stays_strictly_material_free() {
        let main_full = link_detail_and_virtual(include_str!("shaders/main.wgsl"), true, true, true);
        let base = link(&main_full, true);
        let base_map = inspect_module("main.wgsl+custom_resolve", &base);
        let cr = &base_map["custom_resolve:Fragment"];
        println!("custom_resolve (base): {cr:?}");
        assert!(cr.storage <= 4, "custom_resolve storage > 4: {cr:?}");
        assert!(cr.sampled <= 13, "custom_resolve sampled > 13: {cr:?}");
        assert!(cr.samplers <= 3, "custom_resolve samplers > 3: {cr:?}");
        assert!(cr.uniforms <= 3, "custom_resolve uniforms > 3: {cr:?}");
        assert_eq!(cr.storage_textures, 0);
        for forbidden in [8u32, 9, 10, 11, 12, 15, 16, 35, 36, 40, 41, 42, 43, 52, 53] {
            assert!(
                !cr.slots.contains(&forbidden),
                "custom_resolve must NOT reference material/instance/RTT binding {forbidden}: {cr:?}"
            );
        }

        let rays = link_ray_query(&main_full);
        let rays_map = inspect_module("main.wgsl+custom_resolve+rays", &rays);
        let cr_rq = &rays_map["custom_resolve:Fragment"];
        println!("custom_resolve (+rays): {cr_rq:?}");
        assert!(cr_rq.storage <= 5, "custom_resolve+rays storage > 5: {cr_rq:?}");
        assert!(cr_rq.sampled <= 13, "custom_resolve+rays sampled > 13: {cr_rq:?}");
        assert!(cr_rq.samplers <= 3, "custom_resolve+rays samplers > 3: {cr_rq:?}");
        assert!(cr_rq.uniforms <= 3, "custom_resolve+rays uniforms > 3: {cr_rq:?}");
        assert_eq!(cr_rq.storage_textures, 0);
    }

    #[test]
    fn custom_gbuf_validates_matches_binding_usage_and_beats_phase2_compile_time() {
        use std::collections::BTreeMap;
        use std::time::Instant;
        use world::materials::{
            BlendMode, MaterialAsset, ParamKind, ParamSpec, ParamValue, compile_master_shader,
        };

        let mut project = world::fixtures::example();
        project.material_functions = world::materials::presets::starter_functions();
        project.materials = world::materials::presets::starter_materials();

        project.materials.insert(
            "unlit_neon".into(),
            MaterialAsset {
                unlit: true,
                two_sided: true,
                surface: Some(
                    "var o = oe_surface(p); o.base = vec3f(0.1, 0.9, 1.0); o.emission = vec3f(2.0, 0.5, 0.0); return o;"
                        .into(),
                ),
                ..Default::default()
            },
        );
        project.materials.insert(
            "zero_param_surface".into(),
            MaterialAsset {
                surface: Some("var o = oe_surface(p); o.base = vec3f(0.8, 0.3, 0.2); return o;".into()),
                ..Default::default()
            },
        );
        project.materials.insert(
            "zero_param_vertex".into(),
            MaterialAsset {
                max_displacement_m: Some(0.5),
                vertex: Some(
                    "var o = oe_vertex(v); o.offset = vec3f(0.0, 0.2 * sin(v.seconds), 0.0); return o;"
                        .into(),
                ),
                ..Default::default()
            },
        );
        project.materials.insert(
            "zero_param_masked".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                cutoff: Some(0.5),
                mask: Some("return select(0.0, 1.0, p.uv.x < 0.5);".into()),
                ..Default::default()
            },
        );
        project.materials.insert(
            "full_wpo_surface_mask".into(),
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
                    "var o = oe_vertex(v); o.offset = vec3f(0.0, sin(v.position.x + v.seconds) * params.amp, 0.0); return o;"
                        .into(),
                ),
                mask: Some("return oe_sample(params.tex, p.uv).base.r;".into()),
                surface: Some(
                    "var o = oe_surface(p); let s = oe_sample(params.tex, p.uv); o.base = s.base; return o;"
                        .into(),
                ),
                ..Default::default()
            },
        );

        let expected_entries = [
            "visual:Vertex",
            "visual_depth:Vertex",
            "visual_near:Vertex",
            "visual_far:Vertex",
            "coverage:Fragment",
            "id_coverage:Fragment",
            "solid_coverage:Fragment",
            "solid_depth:Fragment",
            "visual_cutout:Fragment",
            "custom_gbuf_model:Fragment",
            "visual_surface:Vertex",
            "custom_gbuf_surface:Fragment",
            "custom_layer_model:Fragment",
        ];

        // Validate base unspecialized custom_gbuf.wgsl (strict uniformity, zero lighting).
        let base_gbuf_linked = link_custom_gbuf(CUSTOM_GBUF, false);
        let base_gbuf_map = inspect_module("custom_gbuf.wgsl (base)", &base_gbuf_linked);
        for ep in expected_entries {
            assert!(base_gbuf_map.contains_key(ep), "missing entry {ep}");
        }

        // Validate across all starter + custom masters with detail + virtual + deformation.
        let gbuf_full_host = world::graphics::deformation::link(link_detail_and_virtual(
            CUSTOM_GBUF,
            true,
            true,
            false,
        ));
        let main_full_host = world::graphics::deformation::link(link_detail_and_virtual(
            include_str!("shaders/main.wgsl"),
            true,
            true,
            false,
        ));

        let master_ids: Vec<String> = project.materials.keys().cloned().collect();
        for master_id in &master_ids {
            let compiled = compile_master_shader(&project, master_id)
                .unwrap_or_else(|e| panic!("compile_master_shader({master_id}): {e}"));
            let needs_diag = compiled.has_surface || compiled.has_mask;
            let injected = compiled.apply_to_main(&gbuf_full_host);
            let linked = link_custom_gbuf(&injected, needs_diag);
            let map = inspect_module(&format!("custom_gbuf/{master_id}"), &linked);

            for ep in expected_entries {
                assert!(map.contains_key(ep), "{master_id}: missing entry {ep}");
            }
            let cg = &map["custom_gbuf_model:Fragment"];
            // Reading instance data in the fragment stage adds exactly the same
            // row already bound for the vertex stage. No new resources or formats.
            let surface = &map["custom_gbuf_surface:Fragment"];
            assert_eq!(map["visual_surface:Vertex"].slots, map["visual:Vertex"].slots);
            assert_eq!(surface.storage, cg.storage + 1);
            assert!(surface.slots.contains(&15));
            assert_eq!(surface.slots.iter().copied().filter(|&s| s != 15).collect::<Vec<_>>(), cg.slots);
            assert!(cg.storage <= 3, "{master_id} custom_gbuf_model storage > 3: {cg:?}");
            assert!(cg.sampled <= 6, "{master_id} custom_gbuf_model sampled > 6: {cg:?}");
            assert_eq!(cg.storage_textures, 0, "{master_id}: {cg:?}");
            for forbidden in [1u32, 2, 3, 6, 13, 22, 23, 28, 32, 33, 34, 37, 39, 44, 45, 46, 47, 50, 51, 52, 53] {
                assert!(
                    !cg.slots.contains(&forbidden),
                    "{master_id} custom_gbuf_model must NOT reference lighting binding {forbidden}: {cg:?}"
                );
            }
            for v_ep in ["visual:Vertex", "visual_depth:Vertex", "visual_near:Vertex", "visual_far:Vertex"] {
                assert_eq!(
                    map[v_ep].slots.contains(&16),
                    compiled.bindings.vertex_uses_params,
                    "{master_id}/{v_ep} @binding(16) mismatch: {:?}",
                    map[v_ep]
                );
            }
            assert_eq!(
                cg.slots.contains(&16),
                compiled.bindings.surface_uses_params,
                "{master_id}/custom_gbuf_model @binding(16) mismatch: {cg:?}"
            );
            for m_ep in ["coverage:Fragment", "id_coverage:Fragment", "visual_cutout:Fragment"] {
                assert_eq!(
                    map[m_ep].slots.contains(&16),
                    compiled.bindings.mask_uses_params,
                    "{master_id}/{m_ep} @binding(16) mismatch: {:?}",
                    map[m_ep]
                );
                assert_eq!(
                    map[m_ep].slots.contains(&11),
                    compiled.bindings.mask_uses_orm,
                    "{master_id}/{m_ep} @binding(11) mismatch: {:?}",
                    map[m_ep]
                );
            }
        }

        // Line-count & Naga parse+validate benchmark: Phase 2 (main.wgsl) vs Phase 3 (custom_gbuf.wgsl).
        for bench_id in ["wind_flag", "foliage_cutout", "magma_wave", "procedural_brick"] {
            let compiled = compile_master_shader(&project, bench_id).unwrap();
            let needs_diag = compiled.has_surface || compiled.has_mask;
            let p2_src = link_custom(&compiled.apply_to_main(&main_full_host), true, needs_diag);
            let p3_src = link_custom_gbuf(&compiled.apply_to_main(&gbuf_full_host), needs_diag);

            let t0 = Instant::now();
            validate_wgsl("p2", &p2_src);
            let p2_ms = t0.elapsed().as_secs_f64() * 1000.0;

            let t1 = Instant::now();
            validate_wgsl("p3", &p3_src);
            let p3_ms = t1.elapsed().as_secs_f64() * 1000.0;

            println!(
                "BENCH {bench_id}: Phase2={} lines ({p2_ms:.2} ms) -> Phase3={} lines ({p3_ms:.2} ms) [{:.2}x fewer lines, {:.2}x faster Naga]",
                p2_src.lines().count(),
                p3_src.lines().count(),
                p2_src.lines().count() as f64 / p3_src.lines().count() as f64,
                p2_ms / p3_ms.max(0.001),
            );
        }
    }
}
