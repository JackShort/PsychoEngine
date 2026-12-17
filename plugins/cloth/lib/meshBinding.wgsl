// Deformation ABI 1. Each slot owns 1,376 vec4 words. Never use global
// vertex numbers as topology IDs. UV seams have independent bindings.
fn clothUnit(x:vec3f)->vec3f {return x*inverseSqrt(max(1e-13,dot(x,x)));}
fn simCorner(base:u32,j:u32)->u32 {
    return bitcast<vec4u>(fabric[base+296u+j/4u])[j%4u];
}
fn clothPoint(base:u32,idx:u32)->vec4f {return fabric[base+8u+idx];}
fn beforePoint(base:u32,idx:u32)->vec4f {return fabric[base+104u+idx];}
fn normalPoint(base:u32,idx:u32)->vec4f {return fabric[base+200u+idx];}
// v2 keeps the physical prefix and reconstructs dropped upper points
// into the unused tail of the same packet. The packed triangles address
// that display set. Graph and density overlays keep the physical topology.
fn displayCount(base:u32,physical:u32)->u32{
    let word=bitcast<u32>(fabric[base+4u].w);
    let n=word>>8u;
    return select(physical,n,(word&255u)==2u&&n>physical&&n<=96u);
}
fn displayFace(base:u32,code:u32,limits:vec4u)->vec3u{
    let invalid=vec3u(0xffffffffu);
    if(displayCount(base,limits.x)>limits.x){
        if(code<256u||code>=884992u){return invalid;}
        let id=code-256u;
        return vec3u(id%96u,(id/96u)%96u,id/9216u);
    }
    if(code>=limits.y){return invalid;}
    let offset=3u*code;
    return vec3u(simCorner(base,offset),simCorner(base,offset+1u),simCorner(base,offset+2u));
}
// Dense render vertices lie on a curve through the original material edge.
// The same stencil evaluates current and previous fixed samples. Sharp
// turns degrade to linear. A held seam cannot acquire a phantom opening.
struct CurveSample {
    here:vec3f,
    prior:vec3f,
    normal:vec3f
}
fn tangentDelta(incoming:vec3f,edge:vec3f)->vec3f{
    let t=clothUnit(incoming);
    let align=dot(t,clothUnit(edge));
    return .5*(t*length(edge)-edge)*smoothstep(.15,.80,align);
}
fn cubicDelta(p:vec3f,a:vec3f,b:vec3f,q:vec3f,t:f32)->vec3f{
    let e=b-a;
    let left=tangentDelta(a-p,e);
    let right=tangentDelta(q-b,e);
    let x=t*(1.-t)*((1.-t)*left-t*right);
    return x*min(1.,.085*length(e)*inverseSqrt(max(1e-16,dot(x,x))));
}
fn curveSample(base:u32,vertex:u32,now:vec3f,was:vec3f,n:vec3f)->CurveSample{
    let linear=CurveSample(now,was,n);
    let start=(base/1376u)*130u;
    let header=curves[start];
    let ids=bitcast<vec4u>(fabric[base+4u]);
    if (header.x==0u || any(header.xyz!=ids.xyz)){return linear;}
    let word=curves[start+2u+vertex/4u][vertex%4u];
    if(word==0u){return linear;}
    let x=word&127u;
    let a=(word>>7u)&127u;
    let b=(word>>14u)&127u;
    let y=(word>>21u)&127u;
    if(max(max(a,b),max(x,y))>=displayCount(base,bitcast<u32>(fabric[base+5u].x))){return linear;}
    let t=f32(word>>28u)/12.;
    let g=curves[start+1u];
    let lockA=(g[a/32u]&(1u<<(a%32u)))!=0u;
    let lockB=(g[b/32u]&(1u<<(b%32u)))!=0u;
    let A=clothPoint(base,a);
    let B=clothPoint(base,b);
    let U=beforePoint(base,a);
    let V=beforePoint(base,b);
    // Keep both closed sides on the very same cubic. Next to a break,
    // omit just the detached tangent so the opening stops at the stitch.
    let lockX=(g[x/32u]&(1u<<(x%32u)))!=0u;
    let lockY=(g[y/32u]&(1u<<(y%32u)))!=0u;
    let left=select(x,a,lockA&&lockB&&!lockX);
    let right=select(y,b,lockA&&lockB&&!lockY);
    let amp=select(bitcast<f32>(header.w),0.,A.w>.5&&B.w>.5);
    let ca=cubicDelta(clothPoint(base,left).xyz,A.xyz,B.xyz,clothPoint(base,right).xyz,t);
    let cb=cubicDelta(beforePoint(base,left).xyz,U.xyz,V.xyz,beforePoint(base,right).xyz,t);
    let normal=clothUnit(mix(normalPoint(base,a).xyz,normalPoint(base,b).xyz,t));
    return CurveSample(mix(A.xyz,B.xyz,t)+amp*ca,mix(U.xyz,V.xyz,t)+amp*cb,normal);
}

// Project the same bound surface into the public mesh stream, leaving
// unrelated body pieces and LOD padding at zero blend weight.
@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id:vec3u) {
    let outIndex=id.x*4u;
    let slot=id.x/512u;
    let local=id.x%512u;
    let header=remap[slot*129u];
    shape[outIndex]=vec4f(0.);
    shape[outIndex+1u]=vec4f(0.);
    shape[outIndex+2u]=vec4f(0.);
    shape[outIndex+3u]=vec4f(0.);
    if (local>=header.x || header.y>=4u) {return;}
    let vertex=remap[slot*129u+1u+local/4u][local%4u];
    let base=header.y*1376u;
    let limits=bitcast<vec4u>(fabric[base+5u]);
    if (vertex>=limits.z || bitcast<u32>(fabric[base+4u].x)!=header.z){return;}
    let binding=fabric[base+672u+vertex];
    let tri=displayFace(base,u32(binding.x),limits);
    let a=tri.x; let b=tri.y; let c=tri.z;
    if(max(a,max(b,c))>=displayCount(base,limits.x)){return;}
    let p=clothPoint(base,a).xyz;
    let q=clothPoint(base,b).xyz;
    let r=clothPoint(base,c).xyz;
    let u=beforePoint(base,a).xyz;
    let v=beforePoint(base,b).xyz;
    let w=beforePoint(base,c).xyz;
    let g=vec3f(1.-binding.y-binding.z,binding.yz);
    let face=clothUnit(cross(q-p,r-p));
    let last=clothUnit(cross(v-u,w-u));
    let n=normalPoint(base,a).xyz*g.x+normalPoint(base,b).xyz*g.y+normalPoint(base,c).xyz*g.z;
    let fit=curveSample(base,vertex,p*g.x+q*g.y+r*g.z+face*binding.w,
                         u*g.x+v*g.y+w*g.z+last*binding.w,clothUnit(mix(n,face,.08)));
    let now=fabric[base+6u].xyz+fit.here;
    let prior=fabric[base+7u].xyz+fit.prior;
    let normal=fit.normal;
    // Transport the smooth normal to the previous facet's tangent frame.
    let t=clothUnit(q-p);
    let s=clothUnit(v-u);
    let before=clothUnit(s*dot(t,normal)+cross(last,s)*dot(cross(face,t),normal)+last*dot(face,normal));
    let cut=fabric[base+7u].w<0.;
    shape[outIndex]=vec4f(now,1.);
    shape[outIndex+1u]=vec4f(normal,select(0.,1.,dot(normal,normal)>.5));
    shape[outIndex+2u]=vec4f(select(prior,now,cut),1.);
    shape[outIndex+3u]=select(vec4f(before,select(0.,1.,dot(before,before)>.5)),shape[outIndex+1u],cut);
}
