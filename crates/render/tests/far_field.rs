#[test]
fn far_field_shader_is_valid() {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let source = &render::gpu::shader_source::far_field(false);
    let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    Validator::new(ValidationFlags::all(), Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    let names = module.entry_points.iter().map(|e| e.name.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["fullscreen", "terrain", "terrain_horizon", "proxy", "proxy_horizon", "shade"]);
}
