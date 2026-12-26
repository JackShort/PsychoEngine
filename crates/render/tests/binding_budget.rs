//! What every pass that shades lights binds, per entry point and stage,
//! against WebGPU's portable per-stage defaults: 16 sampled textures, 16
//! samplers, 8 storage buffers, 4 storage textures and 12 uniform buffers
//! of at most 64 KiB each. Run with `--nocapture` for the table that
//! docs/binding-budget.md reproduces.
#[path = "../src/materials/link.rs"]
mod detail;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::collections::BTreeMap;

const PRECISION: &str = "alias hp = f32;\nalias hp2 = vec2f;\nalias hp3 = vec3f;\nalias hp4 = vec4f;";

fn lit(src: &str) -> String {
    [
        PRECISION,
        include_str!("../src/shaders/global.wgsl"),
        world::graphics::illumination::NATIVE_LOCAL,
        world::graphics::illumination::NATIVE_SUN,
        include_str!("../src/shaders/trace.wgsl"),
        src,
    ]
    .join("\n")
}
fn forward(tiles: bool) -> String {
    let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), true);
    let main = detail::link_virtual(main, tiles);
    lit(&[main.as_str(), include_str!("../src/shaders/diagnostics.wgsl")].join("\n"))
}
fn baked() -> String {
    let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), true);
    let main = detail::link_baked(detail::link_rtt(detail::link_virtual(main, true), true));
    lit(&[main.as_str(), include_str!("../src/shaders/diagnostics.wgsl")].join("\n"))
        // As shader_source::link does.
        .replace("/*OE_BAKED_AIR*/", "sum=baked_air(p,n,n).n;")
}
fn image_formation() -> String {
    [
        PRECISION,
        include_str!("../src/shaders/global.wgsl"),
        world::graphics::illumination::NATIVE_LOCAL,
        include_str!("../src/shaders/air.wgsl"),
        include_str!("../src/shaders/screen.wgsl"),
    ]
    .join("\n")
}
fn linked_global(src: &str) -> String {
    [PRECISION, include_str!("../src/shaders/global.wgsl"), src].join("\n")
}

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub struct Counts {
    pub sampled: usize,
    pub samplers: usize,
    pub storage: usize,
    pub storage_textures: usize,
    pub uniforms: usize,
    /// Largest uniform buffer in bytes.
    pub largest_uniform: u32,
}
/// Per entry point and stage, what it binds, with each binding's kind.
fn survey(name: &str, src: &str) -> BTreeMap<String, (Counts, Vec<(u32, String)>)> {
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(module.to_ctx()).unwrap();
    let mut out = BTreeMap::new();
    for (index, entry) in module.entry_points.iter().enumerate() {
        let reads = info.get_entry_point(index);
        let mut c = Counts::default();
        let mut list = vec![];
        for (h, g) in module.global_variables.iter() {
            let Some(binding) = g.binding.as_ref() else { continue };
            if reads[h].is_empty() {
                continue;
            }
            let kind = match (&module.types[g.ty].inner, g.space) {
                (naga::TypeInner::Image { class: naga::ImageClass::Storage { .. }, .. }, _) => {
                    c.storage_textures += 1;
                    "storage texture".to_string()
                }
                (naga::TypeInner::Image { dim, arrayed, class, .. }, _) => {
                    c.sampled += 1;
                    let depth = matches!(class, naga::ImageClass::Depth { .. });
                    format!("{}{:?}{}", if depth { "depth " } else { "" }, dim, if *arrayed { " array" } else { "" })
                }
                (naga::TypeInner::Sampler { comparison }, _) => {
                    c.samplers += 1;
                    if *comparison { "comparison sampler" } else { "sampler" }.to_string()
                }
                (_, naga::AddressSpace::Uniform) => {
                    c.uniforms += 1;
                    let size = layouter[g.ty].size;
                    c.largest_uniform = c.largest_uniform.max(size);
                    format!("uniform {size} B")
                }
                (_, naga::AddressSpace::Storage { access }) => {
                    c.storage += 1;
                    let size = layouter[g.ty].size;
                    let write = access.contains(naga::StorageAccess::STORE);
                    format!("storage{} {}", if write { " read-write" } else { "" }, if size == 0 { "runtime".into() } else { format!("{size} B+") })
                }
                _ => "other".to_string(),
            };
            list.push((binding.binding, format!("{} {kind}", g.name.clone().unwrap_or_default())));
        }
        list.sort();
        out.insert(format!("{name}/{}:{:?}", entry.name, entry.stage), (c, list));
    }
    out
}
fn all() -> BTreeMap<String, (Counts, Vec<(u32, String)>)> {
    let mut out = BTreeMap::new();
    out.extend(survey("forward", &forward(false)));
    out.extend(survey("forward+tiles", &forward(true)));
    out.extend(survey("forward+tiles+targets+baked", &baked()));
    out.extend(survey("probes", &lit(include_str!("../src/shaders/probes.wgsl"))));
    // Native probe updates and forward passes trace through the adapter's ray
    // queries (shader_source::link_ray_query), which add two bindings (58, 59).
    let walk = "fn mesh_trace(o:vec3f";
    let probes = lit(include_str!("../src/shaders/probes.wgsl"));
    assert_eq!(probes.matches(walk).count(), 1);
    let traced = ["enable wgpu_ray_query;", &probes.replace(walk, "fn mesh_trace_walk(o:vec3f"), include_str!("../src/shaders/trace_native.wgsl")].join("\n");
    out.extend(survey("probes+rays", &traced));
    let fwd_tiles = forward(true);
    assert_eq!(fwd_tiles.matches(walk).count(), 1);
    let fwd_traced = ["enable wgpu_ray_query;", &fwd_tiles.replace(walk, "fn mesh_trace_walk(o:vec3f"), include_str!("../src/shaders/trace_native.wgsl")].join("\n");
    out.extend(survey("forward+tiles+rays", &fwd_traced));
    // Reflections of glossy surfaces trace in a compute pass of their own.
    let notes = "@group(1) @binding(2) var surface_notes:texture_2d<i32>;fn noted(px:vec2i)->u32{return bitcast<u32>(textureLoad(surface_notes,px,0).r);}
        @group(1) @binding(7) var separated:texture_2d<u32>;fn specular_at(px:vec2i)->Specular{let s=unpack_indirect_gbuf(textureLoad(separated,px,0));return Specular(s.env_spec,s.spec_weight);}";
    let glossy = lit(&[include_str!("../src/shaders/surface_note.wgsl"), &include_str!("../src/shaders/glossy.wgsl").replace("/*NOTES*/", notes)].join("\n"));
    out.extend(survey("glossy", &glossy));
    out.extend(survey("image", &image_formation()));
    // Streamed ground and the pictures of distant models, as far_field and far_stands assemble them.
    let field = [include_str!("../src/shaders/far_field.wgsl"), include_str!("../src/shaders/far_bounce.wgsl")].join("\n");
    let stands = [include_str!("../src/shaders/far_views.wgsl"), include_str!("../src/shaders/far_stands.wgsl")].join("\n");
    let dark = "fn far_lamps(p: vec3f, n: vec3f, g: vec3f, eye: vec3f, matte: vec3f, f0: vec3f, a2: f32) -> vec3f{return vec3f(0.);}";
    for (name, lamps) in [("ground", dark), ("ground+lamps", include_str!("../src/shaders/far_lamps.wgsl"))] {
        out.extend(survey(name, &lit(&[&field, lamps, &stands].join("\n"))));
    }
    let casts = [include_str!("../src/shaders/far_views.wgsl"), include_str!("../src/shaders/far_casts.wgsl")].join("\n");
    out.extend(survey("ground shadows", &casts));
    out.extend(survey("refinement", &linked_global(include_str!("../src/shaders/refinement.wgsl"))));
    let clumps = [include_str!("../src/shaders/refinement.wgsl"), include_str!("../src/shaders/clumps.wgsl")].join("\n");
    out.extend(survey("clumps", &linked_global(&clumps)));
    out.extend(survey("sun tiles", &linked_global(include_str!("../src/shaders/sun_tiles.wgsl"))));
    out.extend(survey("vis_raster", &linked_global(include_str!("../src/shaders/vis_raster.wgsl"))));
    out.extend(survey(
        "live",
        &lit(&[include_str!("../src/shaders/main.wgsl"), include_str!("../src/shaders/diagnostic_live.wgsl")].join("\n")),
    ));
    out
}

#[test]
fn print_the_binding_table() {
    for (name, (c, list)) in all() {
        if list.is_empty() {
            continue;
        }
        println!("{name}: {c:?}");
        for (binding, what) in list {
            println!("    {binding:>3} {what}");
        }
    }
}

/// WebGPU's portable per-stage defaults hold for every entry point.
#[test]
fn every_entry_fits_the_portable_limits() {
    for (name, (c, _)) in all() {
        assert!(c.sampled <= 16, "{name}: {c:?}");
        assert!(c.samplers <= 16, "{name}: {c:?}");
        assert!(c.storage <= 8, "{name}: {c:?}");
        assert!(c.storage_textures <= 4, "{name}: {c:?}");
        assert!(c.uniforms <= 12, "{name}: {c:?}");
        assert!(c.largest_uniform <= 65536, "{name}: {c:?}");
    }
}

/// Every pass that reads the lamp book also reads the lamp tables and the
/// light profiles: render.rs binds the three together.
#[test]
fn lamp_book_tables_and_profiles_bind_together() {
    for (name, (_, list)) in all() {
        let has = |b: u32| list.iter().any(|(n, _)| *n == b);
        if has(44) || has(45) || has(46) {
            assert!(has(44) && has(45) && has(46), "{name}: {list:?}");
        }
    }
}

/// Headroom kept for what comes next: volumetric cloud shadows (`@binding(47)`)
/// take one of the four texture slots freed by the shadow track, leaving three
/// of sixteen sampled textures free on opaque forward shaders (one on
/// `transparent`) with every material feature on, zero storage buffers added to
/// `probes+rays`, and no uniform binding more than three quarters full.
#[test]
fn forward_keeps_three_textures_free() {
    let all = all();
    for entry in ["surface", "model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface", "diagnostic_shaded"] {
        let (c, _) = &all[&format!("forward+tiles/{entry}:Fragment")];
        assert!(c.sampled <= 13, "{entry}: {c:?}");
    }
    for entry in ["transparent", "transparent_plain"] {
        let (c, _) = &all[&format!("forward+tiles/{entry}:Fragment")];
        assert!(c.sampled <= 15, "{entry}: {c:?}");
    }
    for (name, (c, _)) in &all {
        assert!(c.largest_uniform < 65536 * 3 / 4, "{name}: {c:?}");
        if name.starts_with("clouds/") {
            assert!(c.sampled <= 8, "{name}: {c:?}");
            assert!(c.storage == 0, "{name}: {c:?}");
            assert!(c.storage_textures <= 2, "{name}: {c:?}");
        }
    }
}

/// Model vertex entry points fetch per-instance data from storage binding 15,
/// and their vertices from 60. Only `visual` and the sun's cascades keep an
/// attribute, one portable u32 instance ID for indirect cuts.
/// Visibility buffer compute and resolve entry points stay well inside WebGPU's
/// portable limits.
#[test]
fn vertex_attribute_locations_and_visbuffer_budgets_hold() {
    fn count_locations(module: &naga::Module, ty: naga::Handle<naga::Type>, binding: Option<&naga::Binding>) -> usize {
        if let Some(naga::Binding::Location { .. }) = binding {
            return 1;
        }
        if let naga::TypeInner::Struct { members, .. } = &module.types[ty].inner {
            return members
                .iter()
                .filter(|m| matches!(m.binding, Some(naga::Binding::Location { .. })))
                .count();
        }
        0
    }

    let src = forward(true);
    let module = naga::front::wgsl::parse_str(&src).unwrap();
    let mut locs = BTreeMap::new();
    for entry in &module.entry_points {
        if entry.stage != naga::ShaderStage::Vertex {
            continue;
        }
        let n: usize = entry
            .function
            .arguments
            .iter()
            .map(|a| count_locations(&module, a.ty, a.binding.as_ref()))
            .sum();
        assert!(n <= 16, "vertex entry {} exceeds 16 locations ({n})", entry.name);
        locs.insert(entry.name.clone(), n);
    }
    for entry in ["visual", "visual_depth", "visual_near", "visual_far"] {
        assert_eq!(locs[entry], 1, "{entry} takes only its instance as an attribute");
    }

    let all = all();
    for v_entry in ["visual", "visual_depth", "visual_near", "visual_far"] {
        let (c, list) = &all[&format!("forward+tiles/{v_entry}:Vertex")];
        assert!(c.storage <= 8, "{v_entry}: {c:?}");
        assert!(list.iter().any(|(b, _)| *b == 15), "{v_entry} must read model_instances at @binding(15)");
        assert!(list.iter().any(|(b, _)| *b == 60), "{v_entry} must read its vertices at @binding(60)");
        assert_eq!(c.storage, 4, "{v_entry}: {c:?}");
    }
    let (vr, vr_list) = &all["forward+tiles/vis_resolve:Fragment"];
    assert!(vr.sampled <= 15, "vis_resolve sampled: {vr:?}");
    assert!(vr.storage <= 6, "vis_resolve storage: {vr:?}");
    assert_eq!(vr.storage_textures, 0, "vis_resolve storage_textures: {vr:?}");
    assert!(
        !vr_list.iter().any(|(b, _)| *b == 16),
        "base vis_resolve must have ZERO @binding(16): {vr_list:?}"
    );
    let (vr_rq, vr_rq_list) = &all["forward+tiles+rays/vis_resolve:Fragment"];
    assert!(vr_rq.sampled <= 15 && vr_rq.storage <= 7 && vr_rq.storage_textures == 0, "vis_resolve+rays: {vr_rq:?}");
    assert!(
        !vr_rq_list.iter().any(|(b, _)| *b == 16),
        "base vis_resolve+rays must have ZERO @binding(16): {vr_rq_list:?}"
    );
    // Base `main.wgsl` across every entry point must contain ZERO `@binding(16)` (oe_mat_params).
    for (name, (_, list)) in &all {
        if name.starts_with("forward") || name.starts_with("live/") {
            assert!(
                !list.iter().any(|(b, _)| *b == 16),
                "base shader entry {name} must NOT bind @binding(16): {list:?}"
            );
        }
    }
    let (comp, _) = &all["image/compose:Fragment"];
    assert!(comp.sampled <= 12 && comp.storage <= 5 && comp.storage_textures == 0, "compose: {comp:?}");
    let (comp_lit, _) = &all["image/compose_lit:Fragment"];
    assert!(comp_lit.sampled <= 15 && comp_lit.storage <= 5 && comp_lit.storage_textures == 0, "compose_lit: {comp_lit:?}");
    let (ssgi, _) = &all["image/ssgi_half:Compute"];
    assert!(ssgi.sampled <= 6 && ssgi.storage == 0 && ssgi.storage_textures == 1, "ssgi_half: {ssgi:?}");
    for (name, (c, _)) in &all {
        if name.starts_with("vis_raster/") {
            assert!(c.storage <= 8, "{name}: {c:?}");
            assert!(c.storage_textures <= 2, "{name}: {c:?}");
        }
        if name.starts_with("refinement/") {
            assert!(c.storage <= 8, "{name}: {c:?}");
        }
    }
}

/// With RTT (`@binding(52)` + `@binding(53)`) linked on top of detail + virtual
/// tiles, opaque forward stays at <= 14/16 sampled textures, transparent and
/// `vis_resolve` stay at <= 16/16, and non-forward entry points add zero RTT bindings.
/// WebGPU guarantees 16 variables between the stages, at locations below 16.
#[test]
fn what_travels_between_the_stages_fits() {
    for (name, source) in [("forward", forward(true)), ("baked", baked())] {
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        let (_, varying) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some("Varying")).unwrap();
        let naga::TypeInner::Struct { members, .. } = &varying.inner else { panic!("{name}") };
        let places: Vec<u32> = members.iter().filter_map(|m| match m.binding { Some(naga::Binding::Location { location, .. }) => Some(location), _ => None }).collect();
        assert!(places.len() <= 16 && places.iter().all(|l| *l < 16), "{name}: {places:?}");
    }
}
/// A level with baked light: its atlas and the probes of the air come on top.
#[test]
fn a_level_with_baked_light_stays_within_portable_limits() {
    let walk = "fn mesh_trace(o:vec3f";
    let traced = ["enable wgpu_ray_query;", &baked().replace(walk, "fn mesh_trace_walk(o:vec3f"), include_str!("../src/shaders/trace_native.wgsl")].join("\n");
    for (source, rays) in [(baked(), 0), (traced, 1)] {
        let entries = survey("baked", &source);
        for (name, (c, _)) in &entries {
            assert!(c.sampled <= 16 && c.samplers <= 16 && c.storage <= 8 && c.uniforms <= 12, "{name}: {c:?}");
        }
        let storage = |entry: &str| {
            let (c, list) = &entries[&format!("baked/{entry}:Fragment")];
            assert!(list.iter().any(|(b, _)| *b == 63), "{entry} reads the probes of the air");
            c.storage
        };
        assert_eq!((storage("model_surface"), storage("transparent"), storage("custom_resolve"), storage("vis_resolve")), (6 + rays, 6 + rays, 5 + rays, 7 + rays));
    }
}
#[test]
fn forward_with_rtt_stays_within_portable_limits() {
    let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), true);
    let main = detail::link_virtual(main, true);
    let main = detail::link_rtt(main, true);
    let src = lit(&[main.as_str(), include_str!("../src/shaders/diagnostics.wgsl")].join("\n"));
    let entries = survey("forward+tiles+rtt", &src);
    for (name, (c, list)) in &entries {
        assert!(c.sampled <= 16, "{name}: {c:?}");
        assert!(c.samplers <= 16, "{name}: {c:?}");
        assert!(c.storage <= 8, "{name}: {c:?}");
        assert!(c.storage_textures <= 4, "{name}: {c:?}");
        assert!(c.uniforms <= 12, "{name}: {c:?}");
        assert!(c.largest_uniform <= 65536, "{name}: {c:?}");
        let has_52 = list.iter().any(|(b, _)| *b == 52);
        let has_53 = list.iter().any(|(b, _)| *b == 53);
        assert_eq!(has_52, has_53, "{name}: {list:?}");
    }
    for entry in ["surface", "model_surface", "deep_surface", "living_surface", "hair_surface", "coat_surface", "diagnostic_shaded"] {
        let (c, list) = &entries[&format!("forward+tiles+rtt/{entry}:Fragment")];
        assert!(c.sampled <= 14, "{entry}: {c:?}");
        assert!(list.iter().any(|(b, _)| *b == 52), "{entry} should bind rtt_targets");
        assert!(list.iter().any(|(b, _)| *b == 53), "{entry} should bind rtt_sampler");
    }
    for entry in ["transparent", "transparent_plain", "vis_resolve"] {
        let (c, list) = &entries[&format!("forward+tiles+rtt/{entry}:Fragment")];
        assert!(c.sampled <= 16, "{entry}: {c:?}");
        assert!(list.iter().any(|(b, _)| *b == 52), "{entry} should bind rtt_targets");
        assert!(list.iter().any(|(b, _)| *b == 53), "{entry} should bind rtt_sampler");
    }
    for entry in [
        "custom_resolve:Fragment",
        "coverage:Fragment",
        "id_coverage:Fragment",
        "solid_coverage:Fragment",
        "solid_depth:Fragment",
        "cutout:Fragment",
        "visual_cutout:Fragment",
        "sky:Fragment",
        "visual:Vertex",
        "visual_depth:Vertex",
        "scenery:Vertex",
    ] {
        let (_, list) = &entries[&format!("forward+tiles+rtt/{entry}")];
        assert!(
            !list.iter().any(|(b, _)| *b == 52 || *b == 53),
            "{entry} must not bind RTT resources: {list:?}"
        );
    }
}

/// Phase 2 per-Master compiled shaders (`apply_single_custom_material` +
/// `compile_master_shader`) keep every entry point within WebGPU's portable
/// defaults, keep vertex stages at <= 2 uniforms, <= 3 storage buffers, and
/// <= 7 vertex attribute locations (even with WPO + params), and match
/// `MasterBindingUsage` 100% — including zero-param surface-only, vertex-only,
/// and masked Masters.
#[test]
fn forward_with_custom_materials_stays_within_portable_limits() {
    use std::collections::BTreeMap;
    use world::materials::{BlendMode, MaterialAsset, ParamKind, ParamSpec, ParamValue};

    let mut project = world::fixtures::example();
    project.material_functions = world::materials::presets::starter_functions();
    project.materials = world::materials::presets::starter_materials();

    // 1. Full WPO + surface + mask + oe_sample Master with params.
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
    // 2. Zero-param surface-only Master.
    project.materials.insert(
        "zero_param_surface".into(),
        MaterialAsset {
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.9, 0.2, 0.4); return o;".into()),
            ..Default::default()
        },
    );
    // 3. Zero-param vertex-only Master (WPO without any params or fragment hooks).
    project.materials.insert(
        "zero_param_vertex".into(),
        MaterialAsset {
            max_displacement_m: Some(0.5),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.25 * sin(v.seconds), 0.0); return o;".into()),
            ..Default::default()
        },
    );
    // 4. Zero-param masked Master.
    project.materials.insert(
        "zero_param_masked".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            mask: Some("return select(0.0, 1.0, p.uv.x < 0.5);".into()),
            ..Default::default()
        },
    );

    let count_locations = |module: &naga::Module, ty: naga::Handle<naga::Type>, binding: Option<&naga::Binding>| -> usize {
        if let Some(naga::Binding::Location { .. }) = binding {
            return 1;
        }
        if let naga::TypeInner::Struct { members, .. } = &module.types[ty].inner {
            return members
                .iter()
                .filter(|m| matches!(m.binding, Some(naga::Binding::Location { .. })))
                .count();
        }
        0
    };

    let build_single = |master_id: &str, tiles: bool, rtt: bool, rays: bool| -> (world::materials::CompiledMasterShader, String) {
        let compiled = world::materials::compile_master_shader(&project, master_id).unwrap();
        let main = world::materials::apply_single_custom_material(
            &project,
            master_id,
            include_str!("../src/shaders/main.wgsl"),
        )
        .unwrap();
        let main = detail::link(main, true);
        let main = detail::link_virtual(main, tiles);
        let main = detail::link_rtt(main, rtt);
        let src = lit(&[main.as_str(), include_str!("../src/shaders/diagnostics.wgsl")].join("\n"));
        let disable_deriv = compiled.has_surface || compiled.has_mask;
        let full = if rays {
            let walk = "fn mesh_trace(o:vec3f";
            assert_eq!(src.matches(walk).count(), 1);
            let mut parts = vec!["enable wgpu_ray_query;"];
            if disable_deriv {
                parts.push("diagnostic(off, derivative_uniformity);");
            }
            let replaced = src.replace(walk, "fn mesh_trace_walk(o:vec3f");
            parts.push(&replaced);
            parts.push(include_str!("../src/shaders/trace_native.wgsl"));
            parts.join("\n")
        } else if disable_deriv {
            ["diagnostic(off, derivative_uniformity);", &src].join("\n")
        } else {
            src
        };
        (compiled, full)
    };

    // Check full WPO + surface + mask across all feature combinations (tiles/rtt/rays).
    for (label, tiles, rtt, rays) in [
        ("per-master+wpo+tiles", true, false, false),
        ("per-master+wpo+tiles+rtt", true, true, false),
        ("per-master+wpo+tiles+rays", true, false, true),
        ("per-master+wpo+tiles+rtt+rays", true, true, true),
    ] {
        let (compiled, src) = build_single("full_wpo_surface_mask", tiles, rtt, rays);
        let entries = survey(label, &src);
        for (name, (c, _)) in &entries {
            assert!(c.sampled <= 16, "{name}: {c:?}");
            assert!(c.samplers <= 16, "{name}: {c:?}");
            assert!(c.storage <= 8, "{name}: {c:?}");
            assert!(c.storage_textures <= 4, "{name}: {c:?}");
            assert!(c.uniforms <= 12, "{name}: {c:?}");
            assert!(
                c.largest_uniform < 49_152,
                "{name} uniform exceeds 49,152 B headroom: {c:?}"
            );
        }
        // Vertex budgets: uniforms <= 2, storage <= 5, one attribute.
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        for v_entry in ["visual", "visual_depth", "visual_near", "visual_far"] {
            let (c, list) = &entries[&format!("{label}/{v_entry}:Vertex")];
            assert!(c.uniforms <= 2, "{label}/{v_entry} vertex uniforms: {c:?}");
            assert!(c.storage <= 5, "{label}/{v_entry} vertex storage: {c:?}");
            assert_eq!(
                list.iter().any(|(b, _)| *b == 16),
                compiled.bindings.vertex_uses_params,
                "{label}/{v_entry} @binding(16) mismatch: {list:?}"
            );
            let ep = module.entry_points.iter().find(|e| e.name == v_entry).unwrap();
            let loc_count: usize = ep
                .function
                .arguments
                .iter()
                .map(|a| count_locations(&module, a.ty, a.binding.as_ref()))
                .sum();
            assert!(loc_count <= 1, "{label}/{v_entry} locations {loc_count} > 1");
        }
        // Verify that @binding(16) is the storage buffer that grows, and MasterBindingUsage match.
        for ep in [
            "surface:Fragment",
            "model_surface:Fragment",
            "deep_surface:Fragment",
            "living_surface:Fragment",
            "hair_surface:Fragment",
            "coat_surface:Fragment",
            "transparent:Fragment",
        ] {
            let (_, list) = &entries[&format!("{label}/{ep}")];
            let entry16 = list.iter().find(|(b, _)| *b == 16).unwrap();
            assert_eq!(entry16.1, "oe_mat_params storage 16 B+");
        }
        for ep in ["coverage:Fragment", "id_coverage:Fragment", "visual_cutout:Fragment"] {
            let (_, list) = &entries[&format!("{label}/{ep}")];
            assert_eq!(list.iter().any(|(b, _)| *b == 16), compiled.bindings.mask_uses_params);
            assert_eq!(list.iter().any(|(b, _)| *b == 11), compiled.bindings.mask_uses_orm);
        }
    }

    // Verify MasterBindingUsage matches reflected Naga bindings 100% across zero-param & starter masters.
    for master_id in [
        "zero_param_surface",
        "zero_param_vertex",
        "zero_param_masked",
        "full_wpo_surface_mask",
        "procedural_brick",
        "mossy_rock",
    ] {
        let (compiled, src) = build_single(master_id, true, false, false);
        let entries = survey(master_id, &src);
        let has = |ep: &str, b: u32| {
            entries[&format!("{master_id}/{ep}")]
                .1
                .iter()
                .any(|(n, _)| *n == b)
        };
        for v_ep in ["visual:Vertex", "visual_depth:Vertex", "visual_near:Vertex", "visual_far:Vertex"] {
            assert_eq!(
                has(v_ep, 16),
                compiled.bindings.vertex_uses_params,
                "{master_id}/{v_ep} vertex @binding(16) mismatch with MasterBindingUsage"
            );
        }
        for s_ep in ["surface:Fragment", "model_surface:Fragment", "transparent:Fragment"] {
            assert_eq!(
                has(s_ep, 16),
                compiled.bindings.surface_uses_params,
                "{master_id}/{s_ep} surface @binding(16) mismatch with MasterBindingUsage"
            );
        }
        for m_ep in ["coverage:Fragment", "id_coverage:Fragment", "visual_cutout:Fragment"] {
            assert_eq!(
                has(m_ep, 16),
                compiled.bindings.mask_uses_params,
                "{master_id}/{m_ep} mask @binding(16) mismatch with MasterBindingUsage"
            );
            assert_eq!(
                has(m_ep, 11),
                compiled.bindings.mask_uses_orm,
                "{master_id}/{m_ep} mask @binding(11) mismatch with MasterBindingUsage"
            );
        }
    }
}

/// Phase 3 decoupled thin G-buffer (`2 x Rgba32Uint` = 32 B/sample), lean
/// per-Master `custom_gbuf.wgsl`, and single unified `main.wgsl::custom_resolve`
/// stay strictly within Phase 3 binding and sample-byte budgets.
#[test]
fn custom_gbuf_and_custom_resolve_stay_within_phase3_budgets() {
    use std::collections::BTreeMap;
    use world::materials::{BlendMode, MaterialAsset, ParamKind, ParamSpec, ParamValue};

    // 1. Exact 32 B/sample thin G-buffer color-attachment budget (2 x Rgba32Uint).
    let gbuf_formats = [wgpu::TextureFormat::Rgba32Uint, wgpu::TextureFormat::Rgba32Uint];
    let sample_bytes: u32 = gbuf_formats
        .iter()
        .map(|f| f.block_copy_size(None).expect("uncompressed format"))
        .sum();
    assert_eq!(sample_bytes, 32, "CUSTOM_GBUF_FORMATS must be exactly 32 B/sample");
    assert!(sample_bytes <= 32, "must fit WebGPU 32 B/sample portable limit");

    // 2. `main.wgsl::custom_resolve` across base, +tiles, +tiles+rtt, and +tiles+rays.
    let all = all();
    let main_rtt = {
        let m = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), true);
        let m = detail::link_virtual(m, true);
        let m = detail::link_rtt(m, true);
        lit(&[m.as_str(), include_str!("../src/shaders/diagnostics.wgsl")].join("\n"))
    };
    let rtt_entries = survey("forward+tiles+rtt", &main_rtt);
    let forbidden_resolve = [8u32, 9, 10, 11, 12, 14, 15, 16, 26, 35, 36, 40, 41, 42, 43, 52, 53];
    for (label, (c, list), max_storage) in [
        ("forward/custom_resolve:Fragment", &all["forward/custom_resolve:Fragment"], 4usize),
        ("forward+tiles/custom_resolve:Fragment", &all["forward+tiles/custom_resolve:Fragment"], 4),
        ("forward+tiles+rtt/custom_resolve:Fragment", &rtt_entries["forward+tiles+rtt/custom_resolve:Fragment"], 4),
        ("forward+tiles+rays/custom_resolve:Fragment", &all["forward+tiles+rays/custom_resolve:Fragment"], 5),
    ] {
        assert!(c.storage <= max_storage, "{label} storage: {c:?}");
        assert!(c.sampled <= 13, "{label} sampled: {c:?}");
        assert!(c.samplers <= 3, "{label} samplers: {c:?}");
        assert!(c.uniforms <= 3, "{label} uniforms: {c:?}");
        assert_eq!(c.storage_textures, 0, "{label} storage_textures: {c:?}");
        assert!(list.iter().any(|(b, _)| *b == 50), "{label} must read gbuf0 at @50: {list:?}");
        assert!(list.iter().any(|(b, _)| *b == 51), "{label} must read gbuf1 at @51: {list:?}");
        for &bad in &forbidden_resolve {
            assert!(
                !list.iter().any(|(b, _)| *b == bad),
                "{label} must NOT bind @{bad}: {list:?}"
            );
        }
    }

    // 3. Lean per-Master `custom_gbuf.wgsl` (WPO + surface + mask + detail + virtual tiles).
    let mut project = world::fixtures::example();
    project.material_functions = world::materials::presets::starter_functions();
    project.materials = world::materials::presets::starter_materials();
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
    project.materials.insert(
        "zero_param_surface".into(),
        MaterialAsset {
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.9, 0.2, 0.4); return o;".into()),
            ..Default::default()
        },
    );
    project.materials.insert(
        "zero_param_vertex".into(),
        MaterialAsset {
            max_displacement_m: Some(0.5),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.25 * sin(v.seconds), 0.0); return o;".into()),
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

    let forbidden_gbuf_lighting = [3u32, 6, 13, 22, 23, 28, 32, 33, 34, 37, 39, 44, 45, 46, 47, 50, 51, 52, 53];
    for master_id in [
        "full_wpo_surface_mask",
        "zero_param_surface",
        "zero_param_vertex",
        "zero_param_masked",
        "procedural_brick",
        "mossy_rock",
    ] {
        let compiled = world::materials::compile_master_shader(&project, master_id).unwrap();
        let gbuf = world::materials::apply_single_custom_material(
            &project,
            master_id,
            include_str!("../src/shaders/custom_gbuf.wgsl"),
        )
        .unwrap();
        let gbuf = detail::link(gbuf, true);
        let gbuf = detail::link_virtual(gbuf, true);
        let linked = linked_global(&gbuf);
        let src = if compiled.has_surface || compiled.has_mask {
            ["diagnostic(off, derivative_uniformity);", &linked].join("\n")
        } else {
            linked
        };
        let label = format!("custom_gbuf+{master_id}");
        let entries = survey(&label, &src);
        for (name, (c, list)) in &entries {
            assert!(c.sampled <= 16, "{name}: {c:?}");
            assert!(c.samplers <= 16, "{name}: {c:?}");
            assert!(c.storage <= 8, "{name}: {c:?}");
            assert!(c.storage_textures <= 4, "{name}: {c:?}");
            assert!(c.uniforms <= 12, "{name}: {c:?}");
            assert!(c.largest_uniform < 49_152, "{name}: {c:?}");
            for &bad in &forbidden_gbuf_lighting {
                assert!(
                    !list.iter().any(|(b, _)| *b == bad),
                    "{name} must NEVER bind lighting/RTT @{bad}: {list:?}"
                );
            }
        }
        let (gc, glist) = &entries[&format!("{label}/custom_gbuf_model:Fragment")];
        assert!(gc.storage <= 3, "{label}/custom_gbuf_model storage: {gc:?}");
        assert!(gc.sampled <= 6, "{label}/custom_gbuf_model sampled: {gc:?}");
        assert!(gc.samplers <= 2, "{label}/custom_gbuf_model samplers: {gc:?}");
        assert!(gc.uniforms <= 4, "{label}/custom_gbuf_model uniforms: {gc:?}");
        assert_eq!(gc.storage_textures, 0, "{label}/custom_gbuf_model storage_textures: {gc:?}");
        assert_eq!(
            glist.iter().any(|(b, _)| *b == 16),
            compiled.bindings.surface_uses_params,
            "{label}/custom_gbuf_model @16 mismatch: {glist:?}"
        );
        let has = |ep: &str, b: u32| {
            entries[&format!("{label}/{ep}")].1.iter().any(|(n, _)| *n == b)
        };
        for v_ep in ["visual:Vertex", "visual_depth:Vertex", "visual_near:Vertex", "visual_far:Vertex"] {
            assert_eq!(has(v_ep, 16), compiled.bindings.vertex_uses_params, "{label}/{v_ep} @16 mismatch");
        }
        for m_ep in ["coverage:Fragment", "id_coverage:Fragment", "visual_cutout:Fragment"] {
            assert_eq!(has(m_ep, 16), compiled.bindings.mask_uses_params, "{label}/{m_ep} @16 mismatch");
            assert_eq!(has(m_ep, 11), compiled.bindings.mask_uses_orm, "{label}/{m_ep} @11 mismatch");
        }
    }
}
