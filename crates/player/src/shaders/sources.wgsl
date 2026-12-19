// Host bindings for the light equations shared with GPU scene queries.
@group(0) @binding(28) var<storage,read> lights:array<OESceneLamp>;
@group(0) @binding(29) var<storage,read> clusters:array<u32>;
@group(0) @binding(13) var<storage,read> nodes:array<OESceneNode>;
@group(0) @binding(33) var local_depth:texture_depth_2d_array;
@group(0) @binding(34) var local_filter:sampler_comparison;
const oe_visit_limit=8192u;
fn oe_occluder_count()->u32{return f.counts.y;}
fn oe_occluder(i:u32)->OESceneNode{return nodes[i];}
fn oe_face_entries(i:u32)->u32{return f.shadow_slots[i/4u][i%4u];}
fn oe_lamp_maps()->bool{return oe_has(oe_local_depth);}
fn oe_lamp_clip(i:u32)->mat4x4f{return f.shadow_clip[i];}
fn oe_lamp_pitch()->vec4f{return f.shadow_pitch;}
fn oe_tile_origin()->vec2f{return f.domain.xy;}
fn oe_sample_lamp(uv:vec2f,layer:i32,z:f32)->f32{
    if f.settings.x!=0u{return textureSampleCompareLevel(local_depth,local_filter,uv,layer,z);}
    // 22.5-degree rotated 4-tap PCF clamped inside the face border (16 depth taps).
    let p=f.shadow_pitch.x;
    let r=1.1*p;
    let d0=vec2f(.3827,-.9239)*r;
    let d1=vec2f(.9239,.3827)*r;
    let lo=vec2f(p*.5);let hi=vec2f(1.)-lo;
    let a=textureSampleCompareLevel(local_depth,local_filter,clamp(uv+d0,lo,hi),layer,z);
    let b=textureSampleCompareLevel(local_depth,local_filter,clamp(uv-d0,lo,hi),layer,z);
    let c=textureSampleCompareLevel(local_depth,local_filter,clamp(uv+d1,lo,hi),layer,z);
    let e=textureSampleCompareLevel(local_depth,local_filter,clamp(uv-d1,lo,hi),layer,z);
    return (a+b+c+e)*.25;
}
// World-space light clusters. A point reads the finest level that holds
// it. The last level saturates to its edge cells. See lighting/clusters.rs.
struct LampList{start:u32,count:u32}
fn lamp_list(p:vec3f)->LampList{
    var level=0u;
    for(;level+1u<f.cluster.x;level++){
        let g=f.cluster_grid[level];
        if all(abs(p.xz-g.xy)<vec2f(g.w)){break;}
    }
    let g=f.cluster_grid[level];
    let c=vec2u(clamp(floor((p.xz-g.xy+g.w)/g.z),vec2f(0.),vec2f(15.)));
    let cell=clusters[level*256u+c.y*16u+c.x];
    return LampList(cell>>8u,cell&255u);
}
fn lamp_at(list:LampList,i:u32)->u32{return clusters[list.start+i];}
fn source_power(light:OESceneLamp,wi:vec3f,dd:f32)->vec3f{return oe_source_power(light,wi,dd);}
fn local_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f)->f32{
    return oe_lamp_visibility(index,light,p,n).value;
}
