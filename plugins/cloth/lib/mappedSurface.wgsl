// Receive the renderer's current light field, including visibility. Sample
// local sources at the presented vertices and the cascades per fragment.
// Interpolate irradiance rather than a tile index across a triangle.
fn clothLocal(pos:vec3f,raw:vec3f)->vec3f {
    let sq=dot(raw,raw);
    if(sq<1e-12) {return vec3f(0.);}
    let face=select(-raw,raw,dot(raw,oe.eye.xyz-pos)>=0.);
    let n=face*inverseSqrt(sq);
    var linear=vec3f(0.);
    // oe:repeat 8 lane
    let point=oe_local_light(pos,n,lane);
    linear+=point.radiance*point.cosine;
    // oe:end
    return linear*.318309886;
}

fn clothSun(pos:vec3f,n:vec3f)->f32 {
    // Either side of a thin sheet can face the sun. Keep the depth
    // bias tied to the geometric side facing the source.
    if(dot(n,n)<1e-12){return 1.;}
    let toward=select(-n,n,dot(n,oe.sun.xyz)>=0.);
    return oe_shadow_visibility(pos,normalize(toward));
}

// Independent interpolation domains meet at the breakable line. A patch
// stencil never reaches across that line, including the previous pose.
struct FabricVertex {
    @builtin(position) clip:vec4f,
    @location(0) pos:vec3f,
    @location(1) before:vec3f,
    @location(2) normal:vec3f,
    @location(3) tangent:vec3f,
    @location(4) uv:vec2f,
    @location(5) @interpolate(flat) base:u32,
    @location(6) gap:f32, @location(7) diagnostics:vec3f, @location(8) bary:vec3f,
    @location(9) illumination:vec3f,
}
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
fn stripe(distance:f32,width:f32,aa:f32)->f32 {
    return 1.-smoothstep(width-aa,width+aa,abs(distance));
}
fn rippleYarn(c:f32,foot:f32)->f32 {
    return sin(6.283185*c)*(1.-smoothstep(.12,.72,foot));
}
@fragment fn fs_main(i:FabricVertex)->OESurface {
    let cfg=fabric[i.base];
    let base=fabric[i.base+1u];
    let trim=fabric[i.base+2u];
    let kind=u32(cfg.y);
    let motif=u32(cfg.w);
    let uv=i.uv;
    let size=vec2f(base.w,trim.w);
    let st=uv*size;
    let footprint=fwidth(st);
    let aa=clamp(max(footprint.x,footprint.y),.00035,.025);
    let edges=min(st,size-st);
    let edge=min(edges.x,edges.y);
    let center=abs(st.x-size.x*.5);
    let hem=clamp(.035*min(size.x,size.y),.008,.085);
    let rows=abs(fract(uv.x*6.+.5)-.5)*size.x/6.;
    let bias=select(st.y,st.x,edges.y<edges.x);
    let rim=stripe(edge,hem,aa);
    let piping=stripe(edge-1.42*hem,.115*hem,aa);
    let seam=0.;
    let ribs=stripe(rows,.004,aa);
    let stitch=stripe(abs(edge-.51*hem)-.17*hem,.0019,aa);
    let dash=.57+.43*rippleYarn(bias*62.,aa*62.);
    let threadX=rippleYarn(st.x*121.,footprint.x*121.);
    let threadY=rippleYarn(st.y*96.,footprint.y*96.);
    var cloth=base.rgb;
    let facing=trim.rgb;
    if (motif==2u) {
        // Joined sailcloth panels, reinforced corners and a radial wind rose.
        let panel=sin(6.283185*(uv.x*3.-.26));
        let band=stripe(uv.y-.804,.031,aa/size.y)+.65*stripe(uv.y-.864,.009,aa/size.y);
        let reinforced=1.-smoothstep(.13,.138,length(min(uv,1.-uv)));
        cloth*=1.+.038*panel-.22*ribs;
        cloth=mix(cloth,facing,clamp(.91*band+.45*reinforced,0.,1.));
        let g=(uv-vec2f(.5,.414))*size;
        let scale=min(size.x,size.y);
        let r=length(g);
        let ring=stripe(r-.198*scale,.004*scale,aa);
        let outer=stripe(r-.215*scale,.0015*scale,aa);
        let loc=abs(g);
        let diag=abs(vec2f(g.x+g.y,g.x-g.y)*.707107);
        let primary=max(loc.x,loc.y)+4.6*min(loc.x,loc.y);
        let secondary=max(diag.x,diag.y)+4.6*min(diag.x,diag.y);
        let compass=1.-smoothstep(.256*scale-aa,.256*scale+aa,min(primary,secondary*1.5));
        let split=select(.58,.96,(g.x*g.y>0.)==(loc.x>loc.y));
        cloth=mix(cloth,facing,max(max(ring,.7*outer),compass*split));
    }
    if (motif==1u) {
        // A contrasting woven border runs around the outer hem.
        let diamonds=abs(fract(bias/(2.1*hem))-.5)*2.+abs(edge/hem-2.4);
        cloth=mix(cloth,facing,.74*stripe(diamonds-.6,.11,aa/hem));
        let zig=st.x*54.+.46*abs(fract(st.y*19.)-.5);
        cloth*=1.+.058*rippleYarn(zig,aa*54.);
    }
    let markBase=i.base/1376u*9u;
    if (prints[markBase].w==1u && prints[markBase].x==u32(cfg.x) &&
            prints[markBase].y==bitcast<vec4u>(fabric[i.base+4u]).x) {
        cloth=mix(cloth,facing,ink(markBase+1u,uv));
    } else if (motif>=3u) {
        let rel=(uv-vec2f(.5,.48))*vec2f(1.,1.13);
        let radius=length(rel);
        let diamond=abs(rel.x)+abs(rel.y);
        let line=max(abs(rel.x),abs(rel.y));
        let spire=min(diamond,2.9*min(abs(rel.x),abs(rel.y))+.65*radius);
        let icon=array<f32,4>(radius,diamond,line,spire)[motif-3u];
        let edgeAA=aa/size.x;
        let badge=1.-smoothstep(.208-edgeAA,.208+edgeAA,icon);
        let outline=stripe(icon-.244,.010,edgeAA);
        let inset=stripe(icon-.133,.008,edgeAA);
        cloth=mix(cloth,facing,max(outline,badge*(1.-inset)));
    }
    cloth=mix(cloth,facing,max(.82*rim,piping));
    cloth*=1.-.28*seam+.045*(threadX+threadY);
    cloth=mix(cloth,vec3f(.81,.70,.45),.68*stitch*dash);
    let fringe=stripe(center,.010+.004*sin(st.y*230.),aa)*i.gap;
    cloth=mix(cloth,mix(base.rgb,vec3f(.73,.57,.31),.46),fringe);

    let v=clothUnit(oe.eye.xyz-i.pos);
    let l=oe.sun.xyz;
    let face=select(-1.,1.,dot(v,i.normal)>0.);
    let n0=clothUnit(i.normal*face);
    // Directional folds are tied to the cloth coordinates and pressure.
    // All geometric motion still comes from the transported control mesh.
    let tension=clamp(fabric[i.base+3u].w*.026,0.,1.);
    let foldPhase=uv.x*37.699+1.15*sin(uv.y*4.7+13.*uv.x)+.8*sin(uv.y*6.1+uv.x);
    let biasFold=sin(uv.x*82.+uv.y*8.6+1.1*sin(11.*uv.x+uv.y*3.));
    let bound=max(0.,1.-uv.y);
    let strength=select(.055,.29,kind==1u)*(.70+.4*bound)*(1.-.42*tension);
    let detail=strength*(sin(foldPhase)+.28*biasFold);
    cloth*=1.-strength*.41*(.5+.5*cos(foldPhase));
    let dx=dpdx(i.pos);
    let dy=dpdy(i.pos);
    let du=dpdx(uv);
    let dv=dpdy(uv);
    let signUV=select(-1.,1.,du.x*dv.y-du.y*dv.x>0.);
    let warpDirection=clothUnit((dx*dv.y-dy*du.y)*signUV);
    let n=clothUnit(n0+warpDirection*(detail+.068*threadX)+cross(n0,warpDirection)*(.068*threadY));
    let front=max(0.,dot(n,l));
    let back=max(0.,-dot(n,l));
    let transmittance=select(.14,.5,kind==2u);
    let sky=mix(vec3f(.19,.137,.105),vec3f(.32,.40,.52),clamp(n.y*.49+.50,0.,1.));
    let ambient=sky*clamp(oe.direct.w,.16,1.6);
    let visibility=clothSun(i.pos,n0);
    let sunlight=oe.direct.xyz*visibility*(.31831*(front+transmittance*back));
    let rimLight=pow(clamp(1.-dot(n,v),0.,1.),3.);
    let sheen=vec3f(1.,.89,.72)*(.11*rimLight+.055*visibility*pow(max(0.,dot(n,clothUnit(l+v))),16.));
    let rgb=cloth*(ambient+sunlight+i.illumination)+sheen;
    return oe_surface(clothDiagnostic(i,rgb),i.pos,i.before,.29+.37*fringe);
}
