//! The debug draw shader stands alone: it links no shared scene source.
#[test]
fn debug_draw_shader_is_valid_and_matches_the_cpu_records() {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let source = include_str!("../src/shaders/debug_draw.wgsl");
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    let entries: Vec<_> = module.entry_points.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(entries, ["debugVertex", "debugFragment"]);
    // `Mark` is 64 bytes in debug_draw.rs. `Scene` is the 96 byte uniform.
    for (name, bytes) in [("Scene", 96), ("Mark", 64)] {
        let (_, ty) = module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some(name))
            .unwrap();
        let naga::TypeInner::Struct { span, .. } = &ty.inner else {
            panic!("expected {name} record")
        };
        assert_eq!(*span, bytes, "{name}");
    }
    // Colour is the only output. The pass has no depth or scene target to write.
    let fragment = module.entry_points.iter().find(|e| e.name == "debugFragment").unwrap();
    assert!(fragment.function.result.is_some());
    assert_eq!(module.global_variables.len(), 3);
    assert!(module.global_variables.iter().all(|(_, v)| !matches!(
        v.space,
        naga::AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE)
    )));
}
