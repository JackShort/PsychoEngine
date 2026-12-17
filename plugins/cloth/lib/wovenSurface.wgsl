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
    @location(6) gap:f32,
    @location(9) illumination:vec3f,
}
struct Strand { pos:vec3f, along:vec3f, before:vec3f }
fn cubic(a:vec3f,b:vec3f,c:vec3f,d:vec3f,t:f32)->vec3f {
    let v = 2.*a-5.*b+4.*c-d;
    let w = 3.*(b-c)+d-a;
    return b + .5*t*(c-a+t*(v+t*w));
}
fn slope4(a:vec3f,b:vec3f,c:vec3f,d:vec3f,t:f32)->vec3f {
    return .5*(c-a+t*(2.*(2.*a-5.*b+4.*c-d)+3.*t*(3.*(b-c)+d-a)));
}
fn sampleRow(origin:u32,row:i32,col:u32,t:f32)->Strand {
    let b = origin+16u*u32(clamp(row,0,6));
    let i = b+2u*(max(col,1u)-1u);
    let j = b+2u*col;
    let k = j+2u;
    let l = b+2u*min(3u,col+2u);
    let a0=fabric[i].xyz;
    let a1=fabric[j].xyz;
    let a2=fabric[k].xyz;
    let a3=fabric[l].xyz;
    return Strand(cubic(a0,a1,a2,a3,t),slope4(a0,a1,a2,a3,t),
        cubic(fabric[i+1u].xyz,fabric[j+1u].xyz,fabric[k+1u].xyz,fabric[l+1u].xyz,t));
}
fn clothUnit(x:vec3f)->vec3f { return x*inverseSqrt(max(1e-13,dot(x,x))); }
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) slot:u32)->FabricVertex {
    let base=slot*116u;
    let settings=fabric[base];
    if (settings.x<.5) {
        return FabricVertex(vec4f(2.,2.,2.,1.),vec3f(0.),vec3f(0.),vec3f(0.),vec3f(0.),vec2f(0.),base,0.,vec3f(0.));
    }
    let cell=i/6u;
    let leaf=cell/648u;
    let corner=array<vec2u,6>(vec2u(0,0),vec2u(0,1),vec2u(1,0),vec2u(1,0),vec2u(0,1),vec2u(1,1))[i%6u];
    let grid=vec2u(cell%18u,(cell/18u)%36u)+corner;
    let uv=vec2f(grid+vec2u(18u*leaf,0u))/36.;
    let q=vec2f(grid)/6.;
    let ix=min(grid.x/6u,2u);
    let iy=min(grid.y/6u,5u);
    let tx=q.x-f32(ix);
    let ty=q.y-f32(iy);
    let offset=base+4u+leaf*8u;
    let a=sampleRow(offset,i32(iy)-1,ix,tx);
    let b=sampleRow(offset,i32(iy),ix,tx);
    let c=sampleRow(offset,i32(iy)+1,ix,tx);
    let d=sampleRow(offset,i32(iy)+2,ix,tx);
    let p=cubic(a.pos,b.pos,c.pos,d.pos,ty);
    let prior=cubic(a.before,b.before,c.before,d.before,ty);
    let du=cubic(a.along,b.along,c.along,d.along,ty);
    let dv=slope4(a.pos,b.pos,c.pos,d.pos,ty);
    let n=clothUnit(cross(dv,du));
    let bits=u32(settings.z)>>iy;
    let seam=mix(f32(bits&1u),f32((bits>>1u)&1u),ty);
    return FabricVertex(oe.clip*vec4f(p,1.),p,prior,n,clothUnit(du),uv,base,seam,clothLocal(p,n));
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
    let seam=stripe(center,.012,aa);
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
    if (motif>=3u) {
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
    let n=clothUnit(n0+i.tangent*(detail+.068*threadX)+cross(n0,i.tangent)*(.068*threadY));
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
    return oe_surface(rgb,i.pos,i.before,.29+.37*fringe);
}
