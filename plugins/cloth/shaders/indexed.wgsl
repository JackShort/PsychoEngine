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

@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) batch:u32)->FabricVertex {
    let part=drawRanges[batch];
    let slot=part>>8u;
    let base=slot*1376u;
    let limits=bitcast<vec4u>(fabric[base+5u]);
    let face=(part&255u)*32u+i/3u;
    let corner=i%3u;
    var o:FabricVertex;
    o.clip=vec4f(2.,2.,2.,1.);
    let mode=u32(fabric[base+6u].w);
    let graph=mode==2u || mode==5u;
    if (face>=select(limits.w,limits.y,graph) || fabric[base].x<.5){return o;}
    // Screen-space edges use barycentrics of the rasterized triangle.
    // Adjacent render vertices may bind to unrelated simulation triangles.
    let cornerWeight=vec3f(select(0.,1.,corner==0u),
                           select(0.,1.,corner==1u),select(0.,1.,corner==2u));
    // A bound Visual owns regular surface shading, shadows and motion.
    // Keep the inspection overlay independently available for that model.
    let owner=bitcast<u32>(fabric[base+4u].x);
    let linked=oe_params.x!=0u &&
        (remap[0u].z==owner || remap[129u].z==owner ||
         remap[258u].z==owner || remap[387u].z==owner);
    if(linked && fabric[base+6u].w<.5){return o;}
    if(graph) {
        // Inspect real structural links even when the render mesh is denser.
        let j=simCorner(base,face*3u+corner);
        if(j>=limits.x){return o;}
        let a=clothPoint(base,j);
        let b=beforePoint(base,j);
        let n=normalPoint(base,j);
        let now=fabric[base+6u].xyz+a.xyz;
        let prior=fabric[base+7u].xyz+b.xyz;
        let alpha=select(clamp(oe.clock.w,0.,1.),1.,fabric[base+7u].w<0.);
        o.pos=mix(prior,now,alpha);
        o.before=prior;
        o.clip=oe.clip*vec4f(o.pos,1.);
        if(linked){o.clip.z-=.00001*o.clip.w;}
        o.uv=cornerWeight.yz;
        o.normal=n.xyz;
        o.tangent=vec3f(1.,0.,0.);
        o.base=base;
        o.bary=cornerWeight;
        o.diagnostics=vec3f(a.w,b.w,n.w);
        return o;
    }
    let packed=bitcast<vec4u>(fabric[base+1184u+face/4u])[face%4u];
    let vertex=(packed>>(10u*corner))&1023u;
    if (vertex>=limits.z) {return o;}
    let binding=fabric[base+672u+vertex];
    let tri=displayFace(base,u32(binding.x),limits);
    let a=tri.x; let b=tri.y; let c=tri.z;
    if(max(a,max(b,c))>=displayCount(base,limits.x)){return o;}
    let p=clothPoint(base,a);
    let q=clothPoint(base,b);
    let r=clothPoint(base,c);
    let u=beforePoint(base,a);
    let v=beforePoint(base,b);
    let w=beforePoint(base,c);
    let g=vec3f(1.-binding.y-binding.z,binding.yz);
    let now=p*g.x+q*g.y+r*g.z;
    let then=u*g.x+v*g.y+w*g.z;
    let n=normalPoint(base,a)*g.x+normalPoint(base,b)*g.y+normalPoint(base,c)*g.z;
    let faceNormal=clothUnit(cross(q.xyz-p.xyz,r.xyz-p.xyz));
    let facePrior=clothUnit(cross(v.xyz-u.xyz,w.xyz-u.xyz));
    let fit=curveSample(base,vertex,now.xyz+faceNormal*binding.w,then.xyz+facePrior*binding.w,
                         clothUnit(mix(n.xyz,faceNormal,.08)));
    let present=fabric[base+6u].xyz+fit.here;
    let prior=fabric[base+7u].xyz+fit.prior;
    let factor=select(clamp(oe.clock.w,0.,1.),1.,fabric[base+7u].w<0.);
    let pos=mix(prior,present,factor);
    let pair=fabric[base+416u+vertex/2u];
    o.clip=oe.clip*vec4f(pos,1.);
    if(linked){o.clip.z-=.00001*o.clip.w;}
    o.pos=pos;
    o.before=prior;
    o.normal=fit.normal;
    o.illumination=clothLocal(o.pos,o.normal);
    o.tangent=clothUnit(q.xyz-p.xyz);
    o.uv=select(pair.xy,pair.zw,vertex%2u==1u);
    o.base=base;
    o.gap=0.;
    o.diagnostics=vec3f(now.w,then.w,n.w);
    o.bary=cornerWeight;
    return o;
}

fn clothDiagnostic(i:FabricVertex,rgb:vec3f)->vec3f {
    let mode=u32(fabric[i.base+6u].w);
    let size=fwidth(i.bary);
    let inside=1.-smoothstep(vec3f(.0),max(size*1.22,vec3f(.001)),abs(i.bary));
    let wire=max(inside.x,max(inside.y,inside.z));
    let closest=1.-max(i.bary.x,max(i.bary.y,i.bary.z));
    let tip=1.-smoothstep(.075,.13,closest);
    let navy=vec3f(.014,.034,.084);
    let cyan=vec3f(.025,.82,.92);
    let gold=vec3f(1.,.62,.05);
    let red=vec3f(1.,.045,.024);
    let ramp=clamp(i.diagnostics.z*8.,0.,1.);
    if(mode==1u){return mix(rgb*.33,gold,clamp(i.diagnostics.x*2.,0.,1.)*max(tip,.37));}
    if(mode==2u){return mix(mix(navy,cyan,wire),gold,tip);}
    if(mode==3u){return mix(rgb*.29,red,clamp(i.diagnostics.y*870.,0.,1.));}
    if(mode==4u){return mix(mix(navy,cyan,min(1.,2.*ramp)),red,max(0.,2.*ramp-1.));}
    if(mode==5u){return mix(mix(navy,cyan,clamp(f32(bitcast<vec4u>(fabric[i.base+5u]).x)/96.,0.,1.)),gold,wire);}
    return rgb;
}

// Agent-authored one-bit print in the middle 70% of an indexed panel.
// Row zero starts at UV.y=0 and bit zero is the leftmost column.
fn inkPixel(base:u32,p:vec2i)->f32 {
    if(any(p<vec2i(0)) || any(p>=vec2i(32))){return 0.;}
    let y=u32(p.y);
    let bits=prints[base+(y>>2u)][y&3u];
    return f32((bits>>u32(p.x))&1u);
}
fn ink(base:u32,uv:vec2f)->f32 {
    let coord=(uv-.5)*(32./.70)+15.5;
    let p=vec2i(floor(coord));let f=fract(coord);
    return mix(mix(inkPixel(base,p),inkPixel(base,p+vec2i(1,0)),f.x),
               mix(inkPixel(base,p+vec2i(0,1)),inkPixel(base,p+vec2i(1,1)),f.x),f.y);
}
