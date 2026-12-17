use super::tests::sample;
use super::*;
use serde_json::{Value, json};
use variant::Mode;
fn fixture() -> Value {
    let mut v = json!(sample());
    v["resources"]["projection"] =
        json!({"kind":"buffer","format":"vec4f","bytes":64,"product":"receivers"});
    let p = &mut v["passes"][1];
    let src = p["source"].as_str().unwrap().to_owned();
    p["source"] = json!(src.replace(
        "vec3f(.1)",
        "filterData[0].xyz * f32(textureLoad(kinds,vec2i(0),0).x)"
    ));
    let reads = p["bindings"].as_array_mut().unwrap();
    reads.push(json!({"resource":"projection","name":"filterData"}));
    reads.push(json!({"resource":"@materialIds","name":"kinds"}));
    v["shaders"] = json!({"plain":src});
    v["productVariant"] = json!({"version":1,"product":"receivers","absent":{"geometry":{"shader":"plain","omitBindings":["filterData","kinds"]}}});
    v
}
fn all() -> Set<String> {
    CAPABILITIES
        .iter()
        .copied()
        .chain(["config.read"])
        .map(str::to_owned)
        .collect()
}
#[test]
fn product_variant_uses_resource_key_and_keeps_bound_and_mutable_reads() {
    let g: Graph = serde_json::from_value(fixture()).unwrap();
    validate(&g, &all(), &all(), &Map::new()).unwrap();
    let estimate = g.structure(&all(), &all(), &Map::new()).unwrap();
    assert_eq!(estimate.material_id_bytes_per_pixel, 4);
    assert_eq!(estimate.bytes, 400 + 256 + 64);
    assert!(
        !json!(sample())
            .as_object()
            .unwrap()
            .contains_key("productVariant")
    );
    let drop = g.absent_graph().unwrap().unwrap();
    assert_eq!(drop.passes[1].bindings.len(), 1);
    assert!(!drop.resources.contains_key("projection"));
    assert_eq!(
        drop.structure(&all(), &all(), &Map::new())
            .unwrap()
            .material_id_bytes_per_pixel,
        0
    );
    let row = |name: &str| Map::from([(name.to_string(), String::new())]);
    for (fixed, data, expected) in [
        (true, None, Mode::Absent),
        (true, Some(row("receivers")), Mode::Absent),
        (true, Some(row("projection")), Mode::Bound),
        (false, None, Mode::Conservative),
        (false, Some(row("projection")), Mode::Conservative),
    ] {
        let selected = g.select_product(fixed, data.as_ref()).unwrap();
        let s = selected.as_ref().unwrap();
        assert_eq!(
            (&s.product[..], &s.resource[..], s.mode),
            ("receivers", "projection", expected)
        );
        assert_eq!(
            g.resolved_pass(&g.passes[1], selected.as_ref())
                .requests("@materialIds"),
            expected != Mode::Absent
        );
    }
    for grant in ["config.read", "gpu.scene", "gpu.storage"] {
        let mut less = all();
        less.remove(grant);
        assert!(
            validate(&g, &all(), &less, &Map::new())
                .unwrap_err()
                .contains(grant)
        );
    }
}
#[test]
fn product_variant_invalid_paths_are_rejected_before_selection() {
    let check = |v| {
        let g: Graph = serde_json::from_value(v).unwrap();
        validate(&g, &all(), &all(), &Map::new())
    };
    for (key, x) in [
        ("/productVariant/version", json!(2)),
        ("/productVariant/product", json!("projection")),
        ("/productVariant/absent", json!({})),
        ("/productVariant/absent/geometry/shader", json!("missing")),
        (
            "/productVariant/absent/geometry/omitBindings",
            json!(["filterData", "filterData"]),
        ),
        (
            "/productVariant/absent/geometry/omitBindings",
            json!(["kinds"]),
        ),
        (
            "/productVariant/absent/geometry/omitBindings",
            json!(["filterData", "items"]),
        ),
        (
            "/productVariant/absent/geometry/omitBindings",
            json!(["filterData", "unknown"]),
        ),
        ("/productVariant/absent/geometry/omitBindings", json!([])),
        ("/passes/1/bindings/2/resource", json!("@depth")),
    ] {
        let mut v = fixture();
        *v.pointer_mut(key).unwrap() = x;
        assert!(check(v).is_err(), "{key}");
    }
    let mut v = fixture();
    v["budget"]["vertices"] = json!(6);
    let mut p = v["passes"][1].clone();
    p["id"] = json!("shadow");
    v["passes"].as_array_mut().unwrap().push(p);
    assert!(check(v).unwrap_err().contains("every product reader"));
    #[cfg(feature = "compiler")]
    {
        let mut v = fixture();
        v["shaders"]["plain"] = json!("bad wgsl");
        assert!(check(v).unwrap_err().contains("productVariant absent"));
    }
}
