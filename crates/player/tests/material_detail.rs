//! Every variant, the virtual tile cache included, must leave room for all
//! other forward textures under WebGPU's portable
//! sixteen-sampled-textures-per-stage default.
#[path = "../src/materials/link.rs"]
mod detail;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::collections::BTreeSet;

#[test]
fn linked_color_depth_and_observation_bind_only_declared_banks() {
    for mask in 0..8 {
        let (enabled, deformation, tiles) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
        let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), enabled);
        let main = detail::link_virtual(main, tiles);
        let main = if deformation {
            world::extension_gpu::deformation::link(main)
        } else {
            main
        };
        let src = [
            include_str!("../src/shaders/global.wgsl"),
            world::extension_gpu::illumination::NATIVE_LOCAL,
            world::extension_gpu::illumination::NATIVE_SUN,
            main.as_str(),
            include_str!("../src/shaders/diagnostics.wgsl"),
        ]
        .join("\n");
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        check_pairs(&module, enabled);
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
            // The page table and tile cache bind wherever a layer is read.
            assert_eq!(sampled.contains(&40), tiles && layer, "{}", entry.name);
            assert_eq!(sampled.contains(&41), tiles && layer, "{}", entry.name);
            assert!(sampled.len() <= 16, "{} reached {:?}", entry.name, sampled);
            if entry.name == "surface" {
                // Includes the distant sun cascade array at binding 37.
                assert!(sampled.contains(&37));
                assert_eq!(sampled.len(), 9 + 2 * enabled as usize + 2 * tiles as usize);
            }
        }
    }
}

// Verify that every full material sample retains the same coordinates and
// explicit mip level for the color and response maps on every bank.
fn check_pairs(module: &naga::Module, detail: bool) {
    use naga::{Expression, SampleLevel};
    let (_, baked) = module
        .functions
        .iter()
        .find(|(_, f)| f.name.as_deref() == Some("baked"))
        .unwrap();
    let mut inputs = None;
    let mut textures = vec![];
    for (_, expr) in baked.expressions.iter() {
        if let Expression::ImageSample {
            image,
            coordinate,
            level,
            ..
        } = expr
        {
            assert!(matches!(level, SampleLevel::Exact(_)));
            let pair = (*coordinate, *level);
            assert_eq!(pair, *inputs.get_or_insert(pair));
            let Expression::GlobalVariable(h) = baked.expressions[*image] else {
                panic!("expected material texture binding");
            };
            textures.push(module.global_variables[h].binding.as_ref().unwrap().binding);
        }
    }
    textures.sort_unstable();
    let mut expected = vec![10, 11];
    if detail {
        expected.extend([35, 35, 36, 36]);
    }
    assert_eq!(textures, expected);
}
