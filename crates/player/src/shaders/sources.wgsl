// Host bindings for the light equations shared with GPU scene queries.
@group(0) @binding(28) var<storage,read> lights:array<OESceneLamp>;
@group(0) @binding(29) var<storage,read> tiles:array<OELightTile>;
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
fn oe_sample_lamp(uv:vec2f,layer:i32,z:f32)->f32{
    return textureSampleCompareLevel(local_depth,local_filter,uv,layer,z);
}
fn light_tile(p:vec3f)->OELightTile{return tiles[oe_lamp_cell(p)];}
fn tile_index(tile:OELightTile,i:u32)->u32{return oe_lamp_index(tile,i);}
fn source_power(light:OESceneLamp,wi:vec3f,dd:f32)->vec3f{return oe_source_power(light,wi,dd);}
fn local_visibility(index:u32,light:OESceneLamp,p:vec3f,n:vec3f)->f32{
    return oe_lamp_visibility(index,light,p,n).value;
}
