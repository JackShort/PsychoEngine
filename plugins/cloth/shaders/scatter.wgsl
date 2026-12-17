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
