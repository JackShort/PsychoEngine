// Vertex streams v1. Only the engine writes descriptor rows. The checked
// offsets and strides never depend on data from a third-party GPU program.
const OE_STREAM_SKIN_REPLACED:u32=8u;
fn oe_stream_head(refs:u32)->u32{
    return (((refs>>8u)&0x7fffffu)-1u)*4u;
}
fn oe_stream_replaces_skin(refs:u32)->bool{
    if (refs&0x80000000u)==0u{return false;}
    return (model_deltas[oe_stream_head(refs)+4u]&OE_STREAM_SKIN_REPLACED)!=0u;
}
fn oe_stream_load(i:u32)->vec4f{
    return bitcast<vec4f>(vec4u(model_deltas[i],model_deltas[i+1u],model_deltas[i+2u],model_deltas[i+3u]));
}
fn oe_stream_address(h:u32,index:u32,prior:bool)->u32{
    let flags=model_deltas[h+4u];
    let stride=select(select(8u,16u,(flags&2u)!=0u),12u,(flags&OE_STREAM_SKIN_REPLACED)!=0u);
    return model_deltas[h+1u+u32(prior)]+(index-model_deltas[h])*stride;
}
// Model-local deformed vertex stream written once per picture by a mesh deformer
// plugin (stride 12 u32 = 48 B/vert: pos.xyzw, normal.xyzw, tangent.xyzw).
fn oe_stream_replaced_pos(h:u32,index:u32,base:vec3f,prior:bool)->vec3f{
    let first=model_deltas[h];
    if index<first||index-first>=model_deltas[h+5u]{return base;}
    let p=oe_stream_load(oe_stream_address(h,index,prior));
    if p.w>0.&&all(abs(p)<=vec4f(200000.)){return p.xyz;}
    if prior{
        let cur=oe_stream_load(oe_stream_address(h,index,false));
        if cur.w>0.&&all(abs(cur)<=vec4f(200000.)){return cur.xyz;}
    }
    return base;
}
fn oe_stream_replaced_normal(h:u32,index:u32,base:vec3f)->vec3f{
    let first=model_deltas[h];
    if index<first||index-first>=model_deltas[h+5u]{return base;}
    let n=oe_stream_load(oe_stream_address(h,index,false)+4u);
    if !(n.w>0.&&all(abs(n)<=vec4f(200000.))&&dot(n.xyz,n.xyz)>1.e-12){return base;}
    return normalize(n.xyz);
}
fn oe_stream_replaced_tangent(h:u32,index:u32,base:vec4f)->vec4f{
    let first=model_deltas[h];
    if index<first||index-first>=model_deltas[h+5u]{return base;}
    let t=oe_stream_load(oe_stream_address(h,index,false)+8u);
    if !(abs(t.w)>.5&&all(abs(t)<=vec4f(200000.))&&dot(t.xyz,t.xyz)>1.e-12){return base;}
    return vec4f(normalize(t.xyz),sign(t.w));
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

// An anchored stream holds a rigid change of frame for each vertex of
// the original mesh. Its range is in scene vertex numbers, not packed
// GPU addresses or the indices of the smaller simulation mesh.
struct OEAnchor { point:vec3f, rotation:vec4f }
fn oe_turn_delta(q:vec4f,v:vec3f)->vec3f{
    return 2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);
}
fn oe_turn(q:vec4f,v:vec3f)->vec3f{return v+oe_turn_delta(q,v);}
fn oe_anchor(h:u32,index:u32,base:vec3f,pivot:vec3f,prior:bool)->OEAnchor{
    let rest=OEAnchor(base,vec4f(0.,0.,0.,1.));
    let first=model_deltas[h];
    if index<first || index-first>=model_deltas[h+5u]{return rest;}
    let i=oe_stream_address(h,index,prior);
    let t=oe_stream_load(i);
    if !(t.w>0. && all(abs(t)<=vec4f(200000.))){return rest;}
    let raw=oe_stream_load(i+4u);
    let d=dot(raw,raw);
    if !(d>1.e-12 && d<1.e6){return rest;}
    let q=raw*inverseSqrt(d);
    // pivot + rotate(base - pivot) + t, expressed as a displacement
    // so a stationary seat is exact even far from the world origin.
    let delta=t.xyz+oe_turn_delta(q,base-pivot);
    let travel=bitcast<f32>(model_deltas[h+7u]);
    let moved=base+delta*min(1.,travel/max(length(delta),1.e-12));
    return OEAnchor(moved,q);
}
