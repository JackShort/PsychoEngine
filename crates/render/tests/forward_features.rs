//! Specialization may discard work, but must not require a new bind group.
use naga::{
    ShaderStage,
    back::{PipelineConstants, pipeline_constants::process_overrides},
    valid::{Capabilities, ValidationFlags, Validator},
};
use std::collections::BTreeSet;

#[test]
fn fragment_overrides_preserve_resource_layouts() {
    let source = [
        include_str!("../src/shaders/global.wgsl"),
        "\n",
        world::graphics::illumination::NATIVE_LOCAL,
        "\n",
        world::graphics::illumination::NATIVE_SUN,
        "\n",
        include_str!("../src/shaders/trace.wgsl"),
        "\n",
        include_str!("../src/shaders/main.wgsl"),
    ].concat();
    let module = naga::front::wgsl::parse_str(&source).unwrap();
    let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .unwrap();
    for entry in ["surface", "model_surface", "deep_surface", "vis_resolve", "transparent", "transparent_plain"] {
        let mut reference = None;
        for mask in [0u32, 1, 2, 4, 8, 16, 31] {
            let mut constants = PipelineConstants::default();
            constants.insert("oe_forward_absent".into(), mask as f64);
            let (linked, _) = process_overrides(
                &module,
                &info,
                Some((ShaderStage::Fragment, entry)),
                &constants,
            )
            .unwrap();
            assert_eq!(linked.entry_points.len(), 1);
            let (_, constant) = linked
                .constants
                .iter()
                .find(|(_, c)| c.name.as_deref() == Some("oe_forward_absent"))
                .unwrap();
            assert!(matches!(linked.global_expressions[constant.init],
                naga::Expression::Literal(naga::Literal::U32(v)) if v==mask));
            let bindings: BTreeSet<_> = linked
                .global_variables
                .iter()
                .filter_map(|(_, g)| g.binding.as_ref().map(|b| (b.group, b.binding)))
                .collect();
            assert!(
                bindings.contains(&(0, 6)),
                "{entry} lost the live probe field"
            );
            assert!(
                bindings.contains(&(0, 33)),
                "{entry} lost the optional local shadow atlas"
            );
            assert_eq!(
                &bindings,
                reference.get_or_insert_with(|| bindings.clone()),
                "{entry} mask {mask}"
            );
        }
    }
}
