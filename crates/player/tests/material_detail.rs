//! Both variants must leave room for all other forward textures under
//! WebGPU's portable sixteen-sampled-textures-per-stage default.
#[path = "../src/materials/link.rs"]
mod detail;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::collections::BTreeSet;

#[test]
fn linked_color_depth_and_observation_bind_only_declared_banks() {
    for enabled in [false, true] {
        let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), enabled);
        let src = [
            include_str!("../src/shaders/global.wgsl"),
            world::extension_gpu::illumination::NATIVE_LOCAL,
            world::extension_gpu::illumination::NATIVE_SUN,
            main.as_str(),
            include_str!("../src/shaders/diagnostics.wgsl"),
        ]
        .join("\n");
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap();
        for (index, entry) in module.entry_points.iter().enumerate() {
            let reads = info.get_entry_point(index);
            let sampled: BTreeSet<_> = module
                .global_variables
                .iter()
                .filter_map(|(h, g)| {
                    if reads[h].is_empty()
                        || !matches!(module.types[g.ty].inner, naga::TypeInner::Image { .. })
                    {
                        return None;
                    }
                    g.binding.as_ref().map(|b| b.binding)
                })
                .collect();
            let layer = sampled.contains(&10);
            assert_eq!(sampled.contains(&35), enabled && layer, "{}", entry.name);
            assert_eq!(sampled.contains(&36), enabled && layer, "{}", entry.name);
            assert!(sampled.len() <= 16, "{} reached {:?}", entry.name, sampled);
            if entry.name == "surface" {
                assert_eq!(sampled.len(), if enabled { 10 } else { 8 });
            }
        }
    }
}
