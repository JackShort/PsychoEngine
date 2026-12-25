use super::*;

const LIBRARY: &str = "
struct MaterialInput{base:vec3f,position:vec3f,uv:vec2f,ao:f32}
struct MaterialOutput{base:vec3f,roughness:f32}
struct OEParams_1{tint:vec3f,_pad:u32}
var<private> pt_step_x:vec4f;var<private> pt_step_y:vec4f;var<private> pt_step_uv:vec4f;
fn slope(h:f32,uv:vec2f)->vec3f{let ds=dpdx(uv);return vec3f(dpdx(h),dpdy(h),ds.x);}
fn twice(h:f32,uv:vec2f)->vec3f{return slope(h,uv)+slope(h*2.,uv);} // calls dpdx(
fn unused(h:f32)->f32{return dpdx(h);}
";
fn hook(body: &str) -> (String, Vec<String>) {
    let code = format!(
        "{LIBRARY}fn oe_custom_surface_1(p:MaterialInput,params:OEParams_1)->MaterialOutput{{\n{body}\n}}
        @compute @workgroup_size(1) fn main(){{
            pt_step_x=vec4f(1.);var out=oe_custom_surface_1(MaterialInput(),OEParams_1());_=out;
        }}"
    );
    let (code, unsure) = give(&code);
    let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("{}\n{code}", e.emit_to_string(&code)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}\n{code}", e.emit_to_string(&code)));
    (code, unsure)
}

#[test]
fn a_material_that_asks_for_no_derivative_stays_as_it_is() {
    let (code, unsure) = hook("return MaterialOutput(p.base,.5); // dpdx(p.uv)");
    assert!(!code.contains("pt_slope") && !code.contains("pt_run_") && unsure.is_empty());
}
#[test]
fn a_library_derivative_runs_the_material_at_three_points() {
    let (code, unsure) = hook("return MaterialOutput(twice(p.uv.x,p.uv),.5);");
    assert!(unsure.is_empty());
    assert!(code.contains("var out=pt_run_oe_custom_surface_1("));
    assert!(code.contains("q.position+=pt_step_x.xyz;q.uv+=pt_step_uv.xy;"));
    // Only what the material reaches is touched.
    assert!(code.contains("fn unused(h:f32)->f32{return dpdx(h);}"));
}
#[test]
fn types_are_read_from_the_code() {
    for (of, lanes) in [
        ("p.uv", "xy"),
        ("p.uv.x", "x"),
        ("p.position.xz * 2.0", "xy"),
        ("params.tint", "xyz"),
        ("h", "x"),
        ("wide", "xyz"),
        ("spread", "xy"),
        ("-(h + 1.0e-3) * p.position", "xyz"),
        ("vec4<f32>(p.uv, h, 1.0)", "xyzw"),
        ("mix(p.uv, p.uv.yx, 0.5)", "xy"),
        ("length(p.position)", "x"),
        ("dpdy(p.uv)", "xy"),
        ("slope(h, p.uv)[0]", "x"),
    ] {
        let (code, unsure) = hook(&format!(
            "let h = p.uv.x * 4.0; let wide: vec3<f32> = p.position; var spread = p.uv; spread = spread * 2.0;
            let d = dpdx({of}); let w = fwidth({of}); return MaterialOutput(p.base * length(d) * length(w), .5);"
        ));
        assert!(unsure.is_empty(), "{of}");
        assert!(code.contains(&format!(")).{lanes};")), "{of}: {code}");
    }
}
#[test]
fn an_unknown_type_is_level_and_named() {
    let (code, unsure) = hook("let m = mat3x3f(p.base, p.base, p.base); let d = dpdx(m * p.base); return MaterialOutput(d, .5);");
    assert_eq!(unsure, ["oe_custom_surface_1"]);
    assert!(code.contains("((m * p.base)*0.)"));
}
