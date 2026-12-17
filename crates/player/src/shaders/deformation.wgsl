// Vertex streams v1. Only the engine writes descriptor rows. The checked
// offsets and strides never depend on data from a third-party GPU program.
fn oe_stream_head(refs:u32)->u32{
    return (((refs>>8u)&0x7fffffu)-1u)*4u;
}
fn oe_stream_load(i:u32)->vec4f{
    return bitcast<vec4f>(vec4u(model_deltas[i],model_deltas[i+1u],model_deltas[i+2u],model_deltas[i+3u]));
}
fn oe_stream_address(h:u32,index:u32,prior:bool)->u32{
    let stride=select(8u,16u,(model_deltas[h+4u]&2u)!=0u);
    return model_deltas[h+1u+u32(prior)]+(index-model_deltas[h])*stride;
}
fn oe_stream_pos_one(h:u32,base:vec3f,p:vec4f)->vec3f{
    if !(p.w>0. && all(abs(p)<=vec4f(200000.))){return base;}
    let delta=select(p.xyz-base,p.xyz,(model_deltas[h+4u]&1u)!=0u);
    let range=bitcast<f32>(model_deltas[h+7u]);
    return base+delta*(min(1.,range/max(length(delta),1.e-12))*min(p.w,1.));
}
fn oe_stream_pos(h:u32,index:u32,base:vec3f,prior:bool)->vec3f{
    let i=oe_stream_address(h,index,prior);
    let point=oe_stream_pos_one(h,base,oe_stream_load(i));
    if (model_deltas[h+4u]&2u)==0u{return point;}
    let old=oe_stream_pos_one(h,base,oe_stream_load(i+8u));
    return mix(old,point,bitcast<f32>(model_deltas[h+5u+u32(prior)]));
}
fn oe_stream_mix(base:vec3f,n:vec4f)->vec3f{
    if !(n.w>0. && all(abs(n)<=vec4f(200000.)) && dot(n.xyz,n.xyz)>1.e-12){return base;}
    let blended=mix(base,normalize(n.xyz),min(1.,n.w));
    if dot(blended,blended)<1.e-12{return base;}
    return normalize(blended);
}
fn oe_stream_normal(h:u32,index:u32,base:vec3f)->vec3f{
    let i=oe_stream_address(h,index,false)+4u;
    let current=oe_stream_mix(base,oe_stream_load(i));
    if (model_deltas[h+4u]&2u)==0u{return current;}
    let old=oe_stream_mix(base,oe_stream_load(i+8u));
    return oe_stream_mix(old,vec4f(current,bitcast<f32>(model_deltas[h+5u])));
}
