use super::*;
use serde_json::{json,Value};
fn caps() -> Set<String> {
    CAPABILITIES.iter().map(|s| s.to_string()).collect()
}
fn sample() -> Graph {
    serde_json::from_value(json!({
        "abi":1,"budget":{"bytes":1024,"invocations":64,"vertices":3},
        "resources":{"cells":{"kind":"buffer","bytes":256,"format":"vec4f"}},
        "passes":[
            {"id":"wave","stage":"compute","groups":[2,1,1],"workgroup":[8,1,1],
                "bindings":[{"resource":"cells","name":"state","access":"readWrite"}],
                "source":r#"
var<workgroup> values:array<f32,8>;
@compute @workgroup_size(8) fn cs_main(@builtin(global_invocation_id) id:vec3u){
    values[id.x%8u]=oe.clock.x;
    workgroupBarrier();
    var x=0.;
    // oe:repeat 8 i
    x+=values[i];
    // oe:end
    state[id.x]=vec4f(x);
}"#},
            {"id":"geometry","stage":"draw","vertices":3,"depth":"write",
                "bindings":[{"resource":"cells","name":"items"}],
                "source":r#"
@vertex fn vs_main(@builtin(vertex_index) id:u32)->@builtin(position) vec4f{
    return oe.clip*items[id];
}
@fragment fn fs_main()->OESurface{
    return oe_surface(vec3f(.1),vec3f(0),vec3f(0),0.);
}"#}
        ]
    }))
    .unwrap()
}
fn check(g: &Graph) -> Result<()> {
    validate(g, &caps(), &caps(), &Map::new())
}
#[test]
fn reflection_and_cost() {
    let mut g = sample();
    check(&g).unwrap();
    let e = g.structure(&caps(), &caps(), &Map::new()).unwrap();
    assert_eq!((e.bytes, e.vertices, e.invocations), (400 + 256, 3, 16));
    let r = g.compile().unwrap();
    assert_eq!(r[0].workgroup_bytes, 32);
    assert!(r[0].statements > 8);
    g.passes[0].params[0] = 7;
    let changed = g.compile().unwrap();
    assert_ne!(r[0].digest, changed[0].digest);
    assert_eq!(r[1].digest, changed[1].digest);
}
#[test]
fn denied_and_oversized_graphs() {
    let mut g = sample();
    for needed in ["gpu.compute", "gpu.frame", "gpu.render", "gpu.storage"] {
        let mut granted = caps();
        granted.remove(needed);
        assert!(
            validate(&g, &caps(), &granted, &Map::new())
                .unwrap_err()
                .contains(needed)
        );
    }
    g.budget.bytes = FRAME_BYTES + 255;
    assert!(check(&g).is_err());
    g.budget.bytes = MAX_BYTES;
    assert!(check_totals([&g, &g, &g].into_iter()).is_err());
    g.passes[0].groups = [65535; 3];
    assert!(check(&g).is_err());
    g.passes[0].groups = [1; 3];
    g.passes[0].workgroup = [16, 1, 1];
    assert!(check(&g).unwrap_err().contains("workgroup"));
    g.passes[0].workgroup = [8, 1, 1];
    g.passes.swap(0, 1);
    assert!(check(&g).is_err());
}
#[test]
fn no_ambient_bindings_or_unbounded_work() {
    for (before, after, needle) in [
        (
            "@compute",
            "@group(2) @binding(5) var other:texture_2d<f32>;\n@compute",
            "undeclared",
        ),
        (
            "var x=0.;",
            "var x=0.; loop { if x>oe.clock.y { break; } x+=1.; }",
            "loops",
        ),
        ("array<f32,8>", "array<f32,9000>", "storage"),
        ("// oe:repeat 8 i", "// oe:repeat 10000 i", "repeat"),
        ("// oe:end", "", "unterminated"),
        ("// oe:end", "// oe:repeat 3 j", "nested"),
    ] {
        let mut g = sample();
        let s = &mut g.passes[0].source;
        *s = s.replace(before, after);
        let reason = check(&g).unwrap_err();
        assert!(reason.contains(needle), "{reason}");
    }
    let mut g = sample();
    g.passes[1].source="@vertex fn vs_main()->@builtin(position) vec4f{return vec4f(1.);} @fragment fn fs_main()->@location(0) vec4f{return vec4f(1.);}".into();
    assert!(check(&g).unwrap_err().contains("missing fragment outputs"));
    g.passes[1].stage = Stage::Post;
    g.passes[1].depth = Depth::None;
    check(&g).unwrap();
}
#[test]
fn channels_and_binding_aliases() {
    let mut g = sample();
    let b = g.passes[0].bindings[0].clone();
    g.passes[0].bindings.push(Binding {
        name: "alias".into(),
        ..b
    });
    assert!(check(&g).unwrap_err().contains("duplicate"));
    g.passes[0].bindings.pop();
    if let Resource::Buffer { channel, .. } = g.resources.get_mut("cells").unwrap() {
        *channel = Some("signals".into());
    }
    assert!(check(&g).unwrap_err().contains("unknown"));
    let channels = Map::from([("signals".into(), 256)]);
    assert!(
        validate(&g, &caps(), &caps(), &channels)
            .unwrap_err()
            .contains("host")
    );
}
#[test]
fn shared_sky_access_needs_only_declared_resources() {
    let mut g = sample();
    for (name, resource) in [("dome", "@sky"), ("filtering", "@repeat")] {
        g.passes[1].bindings.push(Binding {
            name: name.into(), resource: resource.into(), access: Access::default()
        });
    }
    g.passes[1].source = g.passes[1].source.replace(
        "vec3f(.1)",
        "(oe_sample_sky(dome,filtering,oe.sun.xyz,0.)+oe.direct.rgb)*oe_aerial_transmittance(oe.eye.xyz,vec3f(0.))",
    );
    check(&g).unwrap();
    assert_eq!(FRAME_BYTES,400);
}

#[test]
fn opaque_inputs_are_optional_typed_and_read_only() {
    let mut g=sample();
    let estimate=|g:&Graph| g.structure(&caps(),&caps(),&Map::new()).unwrap();
    assert_eq!(estimate(&g).normal_bytes_per_pixel,0);
    assert_eq!(estimate(&g).id_bytes_per_pixel,0);
    for (name,resource) in [("n","@normals"),("tags","@ids")] {
        g.passes[1].bindings.push(Binding{
            name:name.into(),resource:resource.into(),access:Access::Read
        });
    }
    g.passes[1].source=g.passes[1].source.replace(
        "vec3f(.1)",
        "oe_scene_normal(textureLoad(n,vec2i(0),0))*f32(textureLoad(tags,vec2i(0),0).x)",
    );
    check(&g).unwrap();
    let e=estimate(&g);
    assert_eq!((e.normal_bytes_per_pixel,e.id_bytes_per_pixel),(4,4));
    assert_eq!((e.scene_copies,e.depth_copies),(0,0));
    let mut denied=caps();
    denied.remove("gpu.scene");
    for (requested,granted) in [(&caps(),&denied),(&denied,&caps())] {
        assert!(validate(&g,requested,granted,&Map::new()).unwrap_err().contains("gpu.scene"));
    }
    for slot in 1..=2 {
        let mut invalid=g.clone();
        invalid.passes[1].bindings[slot].access=Access::Write;
        assert!(check(&invalid).is_err());
    }
}
#[test]
fn deformation_variant_and_storage_budget(){
    let mut g=sample();
    let stream:deformation::Stream=serde_json::from_value(json!({
        "version":1,"buffer":"cells","maxDisplacementMm":4700,"space":"offset","sample":"tick"
    })).unwrap();
    g.deformations.insert("sleeve".into(),stream.clone());
    assert!(check(&g).unwrap_err().contains("over budget"));
    g.budget.bytes=1168;
    check(&g).unwrap();
    let mut allowed=caps();
    allowed.remove(deformation::GRANT);
    assert!(validate(&g,&caps(),&allowed,&Map::new()).unwrap_err().contains("gpu.deform"));
    let cost=g.structure(&caps(),&caps(),&Map::new()).unwrap();
    assert_eq!(cost.deformation_history_bytes,512);
    assert_eq!(cost.bytes,1168);
    g.deformations.insert("alias".into(),stream);
    assert!(check(&g).unwrap_err().contains("unique buffer"));
    g.deformations.remove("alias");
    g.deformations.get_mut("sleeve").unwrap().max_displacement_mm=0;
    assert!(check(&g).unwrap_err().contains("maxDisplacementMm"));
    g.deformations.get_mut("sleeve").unwrap().max_displacement_mm=4800;
    g.deformations.get_mut("sleeve").unwrap().version=2;
    assert!(check(&g).unwrap_err().contains("version"));
}
#[test]
fn linked_forward_variant_validates(){
    let prefix=[include_str!("../../../player/src/shaders/global.wgsl"),
        illumination::NATIVE_LOCAL,illumination::NATIVE_SUN,""].join("\n");
    let src=deformation::link(include_str!("../../../player/src/shaders/main.wgsl").to_owned());
    assert!(!src.contains("/*OE_STREAM"));
    let code=format!("{prefix}{src}");
    let module=naga::front::wgsl::parse_str(&code).unwrap_or_else(|e|panic!("{}",e.emit_to_string(&code)));
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::empty())
        .validate(&module).unwrap_or_else(|e|panic!("{}",e.emit_to_string(&code)));
}
#[test]
fn draw_committed_channel_prefixes() {
    let mut g = sample();
    let old=serde_json::to_value(&g).unwrap();
    assert!(old["passes"][1].get("instanceRows").is_none());
    g.resources.insert("receipts".into(), serde_json::from_value(json!({
        "kind":"buffer","bytes":256,"format":"vec4f","channel":"signals"
    })).unwrap());
    let channels = Map::from([("signals".into(), 256)]);
    g.budget.vertices=36;
    g.passes[1].instances=12;
    let rows=InstanceRows{resource:"receipts".into(),stride:64,layers:3};
    g.passes[1].instance_rows=Some(rows.clone());
    let test=|g:&Graph|validate(g,&caps(),&caps(),&channels);
    test(&g).unwrap();
    assert_eq!(g.structure(&caps(),&caps(),&channels).unwrap().vertices,36);
    assert_eq!(rows.count_per_layer(12,0),0);
    assert_eq!(rows.count_per_layer(12,63),0);
    assert_eq!(rows.count_per_layer(12,64),1);
    assert_eq!(rows.count_per_layer(12,255),3);
    assert_eq!(rows.count_per_layer(12,512),4);
    for (n,s) in [(0,64),(1,64),(5,4),(9,4),(3,0),(3,7),(3,u32::MAX)] {
        let mut bad=g.clone();
        bad.passes[1].instance_rows=Some(InstanceRows{layers:n,stride:s,..rows.clone()});
        assert!(test(&bad).is_err(),"{n} × {s}");
    }
    let mut bad=g.clone();
    bad.passes[0].instance_rows=Some(rows.clone());
    assert!(test(&bad).is_err());
    g.passes[1].instance_rows.as_mut().unwrap().resource="cells".into();
    assert!(test(&g).is_err());
}
#[test]
fn project_buffer_rows_have_authority_and_layout() {
    let mut config = serde_json::to_value(sample()).unwrap();
    config["resources"]["cells"]["product"]=json!("shape");
    config["passes"].as_array_mut().unwrap().remove(0);
    config["passes"][0]["vertexRows"]=json!({"resource":"cells","stride":16,"offset":16});
    let mut granted=caps();
    let check=|v:Value,c:&Set<String>|validate(&serde_json::from_value(v).unwrap(),c,c,&Map::new());
    assert!(check(config.clone(),&granted).unwrap_err().contains("config.read"));
    granted.insert("config.read".into());
    check(config.clone(),&granted).unwrap();
    let g:Graph=serde_json::from_value(config.clone()).unwrap();
    let rows=g.passes[0].vertex_rows.as_ref().unwrap();
    assert_eq!(rows.count(0,3).unwrap(),0);
    assert_eq!(rows.count(64,3).unwrap(),3);
    for bytes in [4,8,12,32,48,60,65,112] {
        assert!(rows.count(bytes,3).is_err(),"accepted {bytes}");
    }
    for (field,value) in [
        ("/resources/cells/product",json!("source")),
        ("/resources/cells/product",Value::Null),
        ("/resources/cells/format",json!("atomic")),
        ("/passes/0/vertexRows/stride",json!(0)),
        ("/passes/0/vertexRows/offset",json!(3)),
        ("/passes/0/bindings/0/access",json!("readWrite")),
        ("/passes/0/vertices",json!(33)),
    ] {
        let mut candidate=config.clone();
        if field.ends_with("access"){candidate["passes"][0]["bindings"][0]["access"]=value;}
        else{*candidate.pointer_mut(field).unwrap()=value;}
        assert!(check(candidate,&granted).is_err(),"{field}");
    }
}
#[test]
fn scene_lighting_is_opt_in_bounded_and_grant_checked(){
    use illumination::{Lighting,FRAME_BYTES as METADATA};
    let mut g=sample();
    assert!(serde_json::to_value(&g).unwrap()["passes"][1].get("lighting").is_none());
    assert!(!g.wgsl(&g.passes[1]).unwrap().contains("oe_shadow_visibility"));
    let lit=Lighting{version:1,local:true,directional:true};
    g.passes[1].lighting=Some(lit);
    g.passes[1].source=r#"
@vertex fn vs_main(@builtin(vertex_index) id:u32)->@builtin(position) vec4f{
    return oe.clip*items[id];
}
@fragment fn fs_main()->OESurface{
    let p=items[0].xyz;
    let n=vec3f(0.,1.,0.);
    var total=oe.direct.xyz*oe_shadow_visibility(p,n);
    // oe:repeat 8 k
    let lamp=oe_local_light(p,n,k);
    if lamp.complete{total+=lamp.radiance*lamp.cosine;}
    // oe:end
    return oe_surface(total,p,p,0.);
}"#.into();
    assert!(check(&g).unwrap_err().contains("over budget"));
    g.budget.bytes=FRAME_BYTES+METADATA+256;
    let s=g.structure(&caps(),&caps(),&Map::new()).unwrap();
    assert_eq!(s.bytes,g.budget.bytes);
    check(&g).unwrap();
    let stats=g.compile().unwrap();
    assert!(stats[1].statements > 20000 && stats[1].statements < 240000);
    let mut grant=caps();
    grant.remove("gpu.scene");
    assert!(validate(&g,&caps(),&grant,&Map::new()).unwrap_err().contains("gpu.scene"));
    let mut bad=g.clone();
    bad.passes[0].lighting=Some(lit);
    assert!(check(&bad).unwrap_err().contains("draw or post"));
    for mode in [Lighting{version:2,..lit},Lighting{local:false,directional:false,..lit}]{
        bad=g.clone();
        bad.passes[1].lighting=Some(mode);
        assert!(check(&bad).unwrap_err().contains("lighting version 1"));
    }
    bad=g.clone();
    bad.passes[1].source.push_str("\nfn hostile(){loop{break;}}");
    assert!(check(&bad).unwrap_err().contains("dynamic loops"));
    bad=g.clone();
    bad.passes[1].source.push_str("\nfn oe_proxy_visibility(){loop{break;}}");
    assert!(check(&bad).is_err());
    bad=sample();
    bad.passes[1].source.push_str("\nfn oe_proxy_visibility(){loop{break;}}");
    assert!(check(&bad).unwrap_err().contains("dynamic loops"));
    bad=g.clone();
    bad.passes[1].source=bad.passes[1].source.replace("repeat 8","repeat 64");
    assert!(check(&bad).unwrap_err().contains("cost"));
    bad=g.clone();
    bad.passes[1].source.push_str("\n@group(0) @binding(10) var debug:texture_2d<f32>;");
    assert!(check(&bad).unwrap_err().contains("undeclared"));
    for (local,directional,count) in [(true,false,6),(false,true,4),(true,true,8)]{
        bad=sample();
        bad.budget.bytes=g.budget.bytes;
        bad.passes[1].lighting=Some(Lighting{local,directional,..lit});
        assert_eq!(bad.passes[1].scene_inputs().count(),count);
        let src=bad.wgsl(&bad.passes[1]).unwrap();
        assert_eq!(src.contains("fn oe_local_light("),local);
        assert_eq!(src.contains("fn oe_shadow_visibility("),directional);
        check(&bad).unwrap();
    }
}
