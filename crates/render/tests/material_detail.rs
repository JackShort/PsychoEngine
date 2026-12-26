//! Every variant, the virtual tile cache included, must leave room for all
//! other forward textures under WebGPU's portable
//! sixteen-sampled-textures-per-stage default.
#[path = "../src/materials/link.rs"]
mod detail;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::collections::BTreeSet;

/// Bindings each entry point reads, of every kind.
fn used(module: &naga::Module, info: &naga::valid::ModuleInfo) -> Vec<(String, BTreeSet<u32>)> {
    module
        .entry_points
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let reads = info.get_entry_point(index);
            let set = module
                .global_variables
                .iter()
                .filter(|(h, _)| !reads[*h].is_empty())
                .filter_map(|(_, g)| g.binding.as_ref().map(|b| b.binding))
                .collect();
            (entry.name.clone(), set)
        })
        .collect()
}

#[test]
fn virtual_tiles_add_only_their_own_bindings_to_material_readers() {
    // The renderer adds bindings 40 to 43 to every material bind group, so
    // every entry point that reads the array must read all four and nothing
    // else the plain shader does not.
    for detail_on in [false, true] {
        let linked = |tiles: bool| {
            let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), detail_on);
            let main = detail::link_virtual(main, tiles);
            // The coverage test writes a request where the scene links one.
            let main = if tiles { main.replace("/*OE_COVERAGE_ID*/", "_=virtual_request(v);") } else { main };
            let src = [
                include_str!("../src/shaders/global.wgsl"),
                world::graphics::illumination::NATIVE_LOCAL,
                world::graphics::illumination::NATIVE_SUN,
                include_str!("../src/shaders/trace.wgsl"),
                main.as_str(),
                include_str!("../src/shaders/diagnostics.wgsl"),
            ]
            .join("\n");
            let module = naga::front::wgsl::parse_str(&src).unwrap();
            let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                .validate(&module)
                .unwrap();
            used(&module, &info)
        };
        let (plain, tiles) = (linked(false), linked(true));
        for ((name, before), (_, after)) in plain.iter().zip(&tiles) {
            let mut expected = before.clone();
            if before.contains(&10) {
                expected.extend([40, 41, 42, 43]);
            }
            // Requests also read textured decals from the cluster words.
            // `solid_coverage` skips material sampling, so tile feedback adds
            // only the frame uniform, cluster words and virtual layer table.
            if name == "coverage" {
                expected.insert(29);
            } else if name == "solid_coverage" {
                expected.extend([0, 29, 42]);
            }
            assert_eq!(after, &expected, "{name} detail={detail_on}");
        }
    }
}

#[test]
fn linked_color_depth_and_observation_bind_only_declared_banks() {
    for mask in 0..8 {
        let (enabled, deformation, tiles) = (mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
        let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), enabled);
        let main = detail::link_virtual(main, tiles);
        let main = if deformation {
            world::graphics::deformation::link(main)
        } else {
            main
        };
        let src = [
            include_str!("../src/shaders/global.wgsl"),
            world::graphics::illumination::NATIVE_LOCAL,
            world::graphics::illumination::NATIVE_SUN,
            include_str!("../src/shaders/trace.wgsl"),
            main.as_str(),
            include_str!("../src/shaders/diagnostics.wgsl"),
        ]
        .join("\n");
        let module = naga::front::wgsl::parse_str(&src).unwrap();
        check_pairs(&module, enabled);
        let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
            .validate(&module)
            .unwrap();
        let mut counts = std::collections::BTreeMap::new();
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
            // The page table is a storage buffer, not a texture.
            let table = module.global_variables.iter().any(|(h, g)| {
                !reads[h].is_empty() && g.binding.as_ref().is_some_and(|b| b.binding == 40)
            });
            assert_eq!(table, tiles && layer, "{}", entry.name);
            assert!(!sampled.contains(&40), "{}", entry.name);
            assert_eq!(sampled.contains(&41), tiles && layer, "{}", entry.name);
            assert!(sampled.len() <= 16, "{} reached {:?}", entry.name, sampled);
            counts.insert(entry.name.clone(), sampled.len());
            if entry.name == "surface" {
                // Includes the sun cascade pair at binding 39, the distant
                // sun cascade array at 37, the light profiles at 45 and the
                // volumetric cloud shadow map at 47.
                assert!(
                    sampled.contains(&39)
                        && sampled.contains(&37)
                        && sampled.contains(&45)
                        && sampled.contains(&47)
                );
                assert!(!sampled.contains(&1) && !sampled.contains(&2));
                assert_eq!(sampled.len(), 10 + 2 * enabled as usize + tiles as usize);
            }
        }
        // Relief maps, decal surfaces and eyes read the two material banks
        // the plain program already binds.
        assert_eq!(counts["deep_surface"], counts["model_surface"]);
        assert_eq!(counts["deep_surface"], counts["living_surface"]);
        assert_eq!(counts["deep_surface"], counts["hair_surface"]);
        assert_eq!(counts["deep_surface"], counts["coat_surface"]);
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

#[test]
fn rtt_adds_bindings_52_and_53_only_to_forward_shading_entries() {
    for (detail_on, tiles_on) in [(false, false), (true, true)] {
        let build = |rtt: bool| {
            let main = detail::link(include_str!("../src/shaders/main.wgsl").to_owned(), detail_on);
            let main = detail::link_virtual(main, tiles_on);
            let main = detail::link_rtt(main, rtt);
            let src = [
                include_str!("../src/shaders/global.wgsl"),
                world::graphics::illumination::NATIVE_LOCAL,
                world::graphics::illumination::NATIVE_SUN,
                include_str!("../src/shaders/trace.wgsl"),
                main.as_str(),
                include_str!("../src/shaders/diagnostics.wgsl"),
            ]
            .join("\n");
            let module = naga::front::wgsl::parse_str(&src).unwrap();
            check_pairs(&module, detail_on);
            let info = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
                .validate(&module)
                .unwrap();
            used(&module, &info)
        };
        let (plain, with_rtt) = (build(false), build(true));
        let forward_entries = [
            "surface",
            "model_surface",
            "deep_surface",
            "living_surface",
            "hair_surface",
            "coat_surface",
            "transparent",
            "transparent_plain",
            "transparent_held",
            "vis_resolve",
            "diagnostic_shaded",
        ];
        for ((name, before), (_, after)) in plain.iter().zip(&with_rtt) {
            let mut expected = before.clone();
            if forward_entries.contains(&name.as_str()) {
                expected.extend([52, 53]);
            }
            assert_eq!(after, &expected, "{name} detail={detail_on} tiles={tiles_on}");
        }
    }
}
