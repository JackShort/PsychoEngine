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

struct Mantle {
    @builtin(position) clip:vec4f,
    @location(0) pos:vec3f,
    @location(1) before:vec3f,
    @location(2) normal:vec3f,
    @location(3) uv:vec2f,
    @location(4) @interpolate(flat) source:u32,
    @location(5) illumination:vec3f,
}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) slot:u32)->Mantle{
    let source=slot*9u;
    let start=slot*100u;
    let grid=start+2u;
    var out:Mantle;
    out.clip=vec4f(2.,2.,2.,1.);
    if(rack[source].w<.5){return out;}
    let cell=i/6u;
    let xy=array<vec2u,6>(vec2u(0,0),vec2u(0,1),vec2u(1,0),vec2u(1,0),vec2u(0,1),vec2u(1,1))[i%6u];
    let r=cell/6u+xy.y;
    let c=cell%6u+xy.x;
    let j=grid+r*7u+c;
    let d=drape[j+select(1u,0u,c==6u)].xyz-drape[j-select(1u,0u,c==0u)].xyz;
    let e=drape[j+select(7u,0u,r==6u)].xyz-drape[j-select(7u,0u,r==0u)].xyz;
    let bits=u32(rack[source+7u].w);
    let opened=(bits>>r)&1u;
    let gap=select(vec3f(0.),d*select(-.23,.23,cell%6u>=3u),opened!=0u&&c==3u);
    out.before=drape[j+49u].xyz+gap;
    out.pos=mix(out.before,drape[j].xyz+gap,clamp(oe.clock.w,0.,1.));
    out.normal=cross(e,d);
    out.illumination=clothLocal(out.pos,out.normal);
    out.source=source;
    out.uv=vec2f(f32(c),f32(r))/6.;
    out.clip=oe.clip*vec4f(out.pos,1.);
    return out;
}
@fragment fn fs_main(i:Mantle)->OESurface{
    let uv=i.uv;
    let a=min(uv,1.-uv);
    let motif=u32(rack[i.source+7u].z);
    let rel=(uv-vec2f(.5,.415))*vec2f(1.,1.45);
    let radius=length(rel);
    let diamond=abs(rel.x)+abs(rel.y);
    let icon=array<f32,4>(radius,diamond,max(abs(rel.x),abs(rel.y)),min(diamond,2.3*min(abs(rel.x),abs(rel.y))+.48*radius))[motif];
    let aa=max(.002,.62*fwidth(icon));
    let mark=1.-smoothstep(.159-aa,.159+aa,icon);
    let line=1.-smoothstep(.014-aa,.014+aa,abs(min(a.x,a.y)-.051));
    let dye=mix(rack[i.source+4u].xyz,rack[i.source+5u].xyz,max(line,mark));
    let norm=i.normal*inverseSqrt(max(1e-12,dot(i.normal,i.normal)));
    let front=select(-norm,norm,dot(norm,oe.eye.xyz-i.pos)>0.);
    let fold=.9+.10*sin(uv.x*38.+1.22*sin(uv.y*3.+uv.x*8.));
    let visibility=clothSun(i.pos,front);
    let light=vec3f(.31,.34,.42)*oe.direct.w + i.illumination
        +oe.direct.xyz*visibility*.318309886*(.1+max(0.,dot(front,oe.sun.xyz)));
    return oe_surface(dye*light*fold,i.pos,i.before,.39);
}
