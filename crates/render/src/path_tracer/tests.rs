//! The path tracer's shaders on the CPU's side: they build against the
//! renderer they borrow from, and fit every WebGPU device.
use super::*;
use naga::valid::{Capabilities, ValidationFlags, Validator};

fn forward(detail: bool, tiles: bool, rtt: bool) -> String {
    graphics::forward(None, detail, tiles, rtt)
}
/// Bindings of each entry point as (group, binding), and its storage
/// buffers, sampled textures and samplers.
fn survey(name: &str, src: &str) -> std::collections::BTreeMap<String, (Vec<(u32, u32)>, [usize; 3])> {
    let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    let info = Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    module
        .entry_points
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let mut list = vec![];
            let mut counts = [0; 3];
            for (h, g) in module.global_variables.iter() {
                let Some(b) = g.binding.as_ref().filter(|_| !info.get_entry_point(i)[h].is_empty()) else { continue };
                list.push((b.group, b.binding));
                match (&module.types[g.ty].inner, g.space) {
                    (_, naga::AddressSpace::Storage { .. }) => counts[0] += 1,
                    (naga::TypeInner::Image { .. }, _) => counts[1] += 1,
                    (naga::TypeInner::Sampler { .. }, _) => counts[2] += 1,
                    _ => {}
                }
            }
            list.sort();
            (entry.name.clone(), (list, counts))
        })
        .collect()
}
fn portable(name: &str, counts: [usize; 3]) {
    assert!(counts[0] <= 8 && counts[1] <= 16 && counts[2] <= 16, "{name}: {counts:?}");
}

#[test]
fn capture_shaders_bind_what_the_renderer_gives_them() {
    let code = crate::gpu::shader_source::link(&capture_source(&forward(true, true, true)).unwrap(), true);
    let all = survey("capture", &code);
    let own = |rows: Option<u32>| [1, 2, 3, 4, 6].into_iter().chain(rows).map(|b| (1, b)).collect::<Vec<_>>();
    // Models bring their own vertices at 60, the others theirs at 0.
    let entries = [
        ("capture_models", &[(0, 0), (0, 14), (0, 15), (0, 26), (0, 60)][..], None),
        ("capture_props", &[(0, 0), (1, 0)], Some(5)),
        ("capture_ground", &[(1, 0)], None),
        ("capture_copies", &[(0, 0), (1, 0)], Some(7)),
    ];
    for (name, scene, rows) in entries {
        let (list, counts) = &all[name];
        portable(name, *counts);
        let mut want = scene.to_vec();
        want.extend(own(rows));
        want.sort();
        assert_eq!(list, &want, "{name}");
    }
}

#[test]
fn trace_shader_binds_what_the_renderer_gives_it() {
    let own = own_project();
    let all = [(false, false, false, None), (true, false, false, None), (true, true, true, None), (true, true, true, Some(&own))];
    for (detail, tiles, rtt, project) in all {
        let code = crate::gpu::shader_source::link(&trace_source(&forward(detail, tiles, rtt), rtt, project, &[]).unwrap().0, true);
        let (list, counts) = survey("trace", &code).remove("path_trace").unwrap();
        portable("path_trace", counts);
        let mut want: Vec<(u32, u32)> = SCENE_BINDINGS.iter().map(|&b| (0, b)).collect();
        if detail {
            want.extend([(0, 35), (0, 36)]);
        }
        if tiles {
            want.extend([(0, 40), (0, 41), (0, 42), (0, 43)]);
        }
        if rtt {
            want.extend([(0, 52), (0, 53)]);
        }
        if project.is_some_and(own_params) {
            want.push((0, 16));
        }
        want.extend((0..5).map(|b| (1, b)));
        want.sort();
        assert_eq!(list, want, "detail {detail}, tiles {tiles}, pictures {rtt}, own {}, counts {counts:?}", project.is_some());
    }
}

/// Materials of a project's own: a pattern, a cut-out, a flag that moves its
/// vertices, bumps with a coat and sheen, a veil and a pattern kept sharp.
fn own_project() -> world::Project {
    let mut p = world::fixtures::example();
    for (id, text) in [
        ("bands", r##"{"params":{"tone":{"kind":"color","default":"#b8292f"}},"surface":"var o = oe_surface(p); o.base = params.tone * step(0.5, fract(p.position.y * 4.0)); o.coat_weight = 0.5; return o;"}"##),
        ("holes", r##"{"blend":"masked","params":{"size":{"kind":"scalar","default":4}},"mask":"return step(0.5, fract(p.uv.x * params.size));"}"##),
        ("flag", r##"{"maxDisplacementMeters":0.5,"params":{"reach":{"kind":"scalar","default":0.2}},"vertex":"var o = oe_vertex(v); o.offset = vec3f(0.0, sin(v.seconds + v.uv.x * 9.0) * params.reach, 0.0); return o;"}"##),
        ("paint", r##"{"params":{"scale":{"kind":"scalar","default":3.5}},"surface":"var o = oe_surface(p); let h = oe_fbm3(p.position * params.scale, 4u); o.coat_weight = 0.85; o.coat_roughness = 0.1; o.sheen_weight = 0.4; o.sheen_roughness = 0.5; o.normal_tangent = oe_bump_height(h, p.uv, 0.35); return o;"}"##),
        ("veil", r##"{"blend":"translucent","twoSided":true,"opacity":0.45,"surface":"var o = oe_surface(p); o.emission = p.base * oe_fbm2(p.uv * 6.0, 3u); o.opacity = 0.45; return o;"}"##),
        ("lines", r##"{"blend":"masked","unlit":true,"surface":"var o = oe_surface(p); let wide = fwidth(p.uv * 8.0); let edge = max(wide.x, wide.y); o.opacity = smoothstep(0.5 - edge, 0.5 + edge, fract(p.uv.x * 8.0)); return o;"}"##),
    ] {
        p.materials.insert(id.into(), serde_json::from_str(text).unwrap());
    }
    p
}
#[test]
fn a_material_that_moves_vertices_gets_a_capture_of_its_own() {
    let p = own_project();
    let m = world::materials::compile_master_shader(&p, "flag").unwrap();
    let code = crate::gpu::shader_source::link(&m.apply_to_main(&capture_source(&forward(true, true, true)).unwrap()), true);
    let (list, counts) = &survey("flag", &code)["capture_models"];
    portable("flag", *counts);
    assert!(m.bindings.vertex_uses_params && list.contains(&(0, 16)));
    assert!(!code.contains("OE_CUSTOM_MATERIAL_VERTEX_VISUAL"));
}

#[test]
fn picture_shaders_parse_and_validate() {
    survey("show", &crate::gpu::shader_source::link(&show_source(), false));
}

#[test]
fn a_changed_renderer_is_refused_by_name() {
    let broken = forward(true, true, false).replace("@vertex fn visual(", "@vertex fn visual2(");
    assert!(capture_source(&broken).unwrap_err().contains("fn visual("));
    assert!(trace_source("fn nothing(){}", false, None, &[]).is_err());
}

#[test]
fn options_are_checked() {
    let read = |text: &str| serde_json::from_str::<Options>(text).map_err(|e| e.to_string()).and_then(|o| o.check());
    assert_eq!(read("{}"), Ok(()));
    assert_eq!(read(r#"{"samples":64,"bounces":0,"timeLimit":30,"noise":0.02,"clamp":20,"seed":7,"showLamps":true}"#), Ok(()));
    for bad in [r#"{"samples":0}"#, r#"{"bounces":65}"#, r#"{"timeLimit":0}"#, r#"{"noise":1}"#, r#"{"clamp":-1}"#, r#"{"sample":4}"#] {
        assert!(read(bad).is_err(), "{bad}");
    }
}
