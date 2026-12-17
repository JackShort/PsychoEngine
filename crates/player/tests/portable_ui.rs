#[test]
fn portable_shader_is_valid() {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let flat = include_str!("../src/shaders/ui.wgsl");
    let panels = concat!(
        include_str!("../src/shaders/ui.wgsl"),
        "\n",
        include_str!("../src/shaders/ui-surface.wgsl")
    );
    for (source, entries) in [(flat, 2), (panels, 4)] {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
        assert_eq!(module.entry_points.len(), entries);
        for (name, bytes) in [("Display", 32), ("Draw", 128)] {
            let (_, ty) = module
                .types
                .iter()
                .find(|(_, ty)| ty.name.as_deref() == Some(name))
                .unwrap();
            let naga::TypeInner::Struct { span, .. } = &ty.inner else {
                panic!("expected {name} record")
            };
            assert_eq!(*span, bytes);
        }
    }
}
