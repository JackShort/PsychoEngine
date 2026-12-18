fn oe_occluder_count()->u32{return oe_lighting.counts.x;}
fn oe_occluder(i:u32)->OESceneNode{return oe_nodes[i];}
fn oe_face_entries(i:u32)->u32{return oe_lighting.shadowSlots[i/4u][i%4u];}
fn oe_lamp_maps()->bool{return oe_lighting.shadowPitch.x>0.;}
fn oe_lamp_clip(i:u32)->mat4x4f{return oe_lighting.shadowClip[i];}
fn oe_lamp_pitch()->vec4f{return oe_lighting.shadowPitch;}
fn oe_tile_origin()->vec2f{return oe_lighting.pitch.zw;}
fn oe_sample_lamp(uv:vec2f,layer:i32,z:f32)->f32{
    return textureSampleCompareLevel(oe_atlas,oe_shadow_compare,uv,layer,z);
}
struct OELightSample {
    wi:vec3f, radiance:vec3f, cosine:f32, position:vec3f, range:f32,
    visibility:f32, source:u32, complete:bool,
}
fn oe_local_light(p:vec3f,n:vec3f,slot:u32)->OELightSample{
    var result:OELightSample;
    result.complete=true;
    let count=oe_lighting.counts.y;
    if slot>=8u||count==0u{return result;}
    let key=oe_lamp_index(oe_tiles[oe_lamp_cell(p)],slot);
    if key==0u||key>count{return result;}
    let lamp=oe_lamps[key-1u];
    result.source=key;
    result.range=lamp.pos_radius.w;
    result.position=lamp.pos_radius.xyz;
    let d=result.position-p;
    let dd=dot(d,d);
    if dd>=oe_lamp_square(result.range)||dot(d,n)<=0.||dd<.000001{return result;}
    result.wi=d*inverseSqrt(dd);
    result.cosine=clamp(dot(result.wi,n),0.,1.);
    let incident=oe_source_power(lamp,result.wi,dd);
    if all(incident<=vec3f(0.)){return result;}
    let transmittance=oe_lamp_visibility(key-1u,lamp,p,n);
    result.visibility=transmittance.value;
    result.complete=transmittance.complete;
    result.radiance=incident*result.visibility;
    return result;
}
