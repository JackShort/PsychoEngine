// Traced static geometry. A tree of placed models sits in the occluder
// buffer after the box rows, and each model has a triangle tree of its own.
// Both are stackless: a missed node jumps to the row after its subtree.
// art::trace builds the rows and keeps a CPU copy of this traversal.
// f.mesh: first row, rows of the instance tree, uses (1 probes, 2
// reflections, 4 lamp shadows), visit limit per probe ray. The walk sits
// with the native light sources, whose lamp visibility uses it; trace.wgsl
// lights what it finds.
struct MeshHit{t:f32,n:vec3f,albedo:vec3f,emission:f32,front:bool,emissive_rgb:vec3f}
const MESH_PROBES=1u;
const MESH_REFLECTIONS=2u;
const MESH_LAMPS=4u;
const RICH_FLAG_SMOOTH_NORMALS:u32=1u;
const RICH_FLAG_VERTEX_ALBEDO:u32=2u;
const RICH_FLAG_MICRO_CARD:u32=4u;
const RICH_FLAG_EMISSIVE_RGB:u32=8u;
fn unpack_rich_rgb_e(w:u32)->vec4f{
    let c=unpack4x8unorm(w);
    return vec4f(c.xyz*c.xyz,c.w);
}
fn unpack_rich_oct32(w:u32)->vec3f{
    return vis_oct_decode(unpack2x16snorm(w));
}
fn apply_rich_hit(
    h_in:MeshHit,
    rich:OESceneNode,
    u:f32,
    v:f32,
    facing:bool,
    m0:vec3f,
    m1:vec3f,
    m2:vec3f,
    tint:vec3f,
)->MeshHit{
    var h=h_in;
    let flags=bitcast<u32>(rich.lo.w)&0xffffu;
    let bw=max(0.,1.-u-v);
    if (flags&RICH_FLAG_SMOOTH_NORMALS)!=0u{
        let n0=unpack_rich_oct32(bitcast<u32>(rich.hi.x));
        let n1=unpack_rich_oct32(bitcast<u32>(rich.hi.y));
        let n2=unpack_rich_oct32(bitcast<u32>(rich.hi.z));
        let ln=n0*bw+n1*u+n2*v;
        if dot(ln,ln)>1e-12{
            let wn=m0*ln.x+m1*ln.y+m2*ln.z;
            let wn2=dot(wn,wn);
            if wn2>1e-20{
                let smooth_n=wn*inverseSqrt(wn2);
                h.n=select(-smooth_n,smooth_n,facing);
            }
        }
    }
    var vert_emit_w=1.;
    if (flags&RICH_FLAG_VERTEX_ALBEDO)!=0u{
        let c0=unpack_rich_rgb_e(bitcast<u32>(rich.lo.x));
        let c1=unpack_rich_rgb_e(bitcast<u32>(rich.lo.y));
        let c2=unpack_rich_rgb_e(bitcast<u32>(rich.lo.z));
        let interp=c0*bw+c1*u+c2*v;
        h.albedo=interp.xyz*tint;
        vert_emit_w=interp.w;
    }
    if (flags&RICH_FLAG_MICRO_CARD)!=0u{
        let q00=unpack_rich_rgb_e(bitcast<u32>(rich.reflectance.x));
        let q10=unpack_rich_rgb_e(bitcast<u32>(rich.reflectance.y));
        let q01=unpack_rich_rgb_e(bitcast<u32>(rich.reflectance.z));
        let q11=unpack_rich_rgb_e(bitcast<u32>(rich.reflectance.w));
        let s_coord=sat(u);
        let t_coord=sat(v);
        let top=mix(q00,q10,s_coord);
        let bot=mix(q01,q11,s_coord);
        let card=mix(top,bot,t_coord);
        if (flags&RICH_FLAG_VERTEX_ALBEDO)!=0u{
            h.albedo=h.albedo*card.xyz;
        }else{
            h.albedo=card.xyz*tint;
        }
        vert_emit_w=vert_emit_w*card.w;
    }
    if (flags&RICH_FLAG_EMISSIVE_RGB)!=0u{
        let hdr_e=unpack_rgb9e5(bitcast<u32>(rich.hi.w));
        h.emissive_rgb=hdr_e*vert_emit_w;
    }
    return h;
}
fn mesh_enabled(use_bit:u32)->bool{return oe_has(oe_traced)&&f.mesh.y>0u&&(f.mesh.z&use_bit)!=0u;}
fn mesh_inverse(d:vec3f)->vec3f{return 1./select(vec3f(1e-12),d,abs(d)>vec3f(1e-12));}
fn mesh_slab(r:OESceneNode,o:vec3f,inv:vec3f)->vec2f{
    let a=(r.lo.xyz-o)*inv;let b=(r.hi.xyz-o)*inv;
    let c=min(a,b);let e=max(a,b);
    return vec2f(max(c.x,max(c.y,c.z)),min(e.x,min(e.y,e.z)));
}
// Nearest triangle along o + t d for t in (tmin, tmax). `limit` bounds the
// nodes and triangle leaves visited. A ray that runs out reports what it
// found so far. A `shadow` ray returns the first surface it meets from
// outside and passes through the back of a closed one, which is the inside
// of a solid around its origin.
fn mesh_trace(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32,shadow:bool)->MeshHit{
    var h=MeshHit(tmax,vec3f(0.,1.,0.),vec3f(0.),0.,true,vec3f(0.));
    let inv=mesh_inverse(d);
    var i=f.mesh.x;
    let end=f.mesh.x+f.mesh.y;
    var visits=0u;
    var best_rich:u32=0u;
    var best_u:f32=0.;
    var best_v:f32=0.;
    var best_facing:bool=true;
    var best_m0:vec3f=vec3f(1.,0.,0.);
    var best_m1:vec3f=vec3f(0.,1.,0.);
    var best_m2:vec3f=vec3f(0.,0.,1.);
    var best_tint:vec3f=vec3f(1.);
    loop{
        if i>=end||visits>=limit{break;}
        visits++;
        let node=nodes[i];
        let s=mesh_slab(node,o,inv);
        if s.x>h.t||s.y<max(s.x,tmin){i=u32(node.lo.w);continue;}
        if node.hi.w==0.{i++;continue;}
        // An instance: its inverse world rows, then tint, emission and tree.
        let m=nodes[i+1u];
        let info=nodes[i+2u];
        let lo=vec3f(dot(m.lo,vec4f(o,1.)),dot(m.hi,vec4f(o,1.)),dot(m.reflectance,vec4f(o,1.)));
        let ld=vec3f(dot(m.lo.xyz,d),dot(m.hi.xyz,d),dot(m.reflectance.xyz,d));
        let linv=mesh_inverse(ld);
        var j=u32(info.hi.x);
        let stop=u32(info.hi.y);
        loop{
            if j>=stop||visits>=limit{break;}
            visits++;
            let n=nodes[j];
            let q=mesh_slab(n,lo,linv);
            if q.x>h.t||q.y<max(q.x,tmin){j=u32(n.lo.w);continue;}
            let count=u32(n.hi.w);
            if count==0u{j++;continue;}
            let leaf_rich=bitcast<u32>(n.reflectance.x);
            for(var k=1u;k<=count;k++){
                let t=nodes[j+k];
                let e1=t.hi.xyz;let e2=t.reflectance.xyz;
                let pv=cross(ld,e2);
                let det=dot(e1,pv);
                if abs(det)<1e-14{continue;}
                let id=1./det;
                let tv=lo-t.lo.xyz;
                let u=dot(tv,pv)*id;
                if u<0.||u>1.{continue;}
                let qv=cross(tv,e1);
                let v=dot(ld,qv)*id;
                if v<0.||u+v>1.{continue;}
                let hit=dot(e2,qv)*id;
                if hit<=tmin||hit>=h.t{continue;}
                // The back of an open surface is not the inside of a solid.
                let front=det>0.||t.hi.w>=1.;
                if shadow{
                    if front{h.t=hit;return h;}
                    continue;
                }
                let local=cross(e1,e2);
                let world=m.lo.xyz*local.x+m.hi.xyz*local.y+m.reflectance.xyz*local.z;
                let unit=world*inverseSqrt(max(dot(world,world),1e-30));
                h.t=hit;
                h.n=select(-unit,unit,det>0.);
                h.front=front;
                h.albedo=vec3f(fract(t.lo.w),fract(t.hi.w),t.reflectance.w)*info.lo.xyz;
                h.emission=floor(t.lo.w)/16.+info.lo.w;
                h.emissive_rgb=vec3f(0.);
                best_rich=select(0u,leaf_rich+k-1u,leaf_rich!=0u);
                best_u=u;
                best_v=v;
                best_facing=det>0.;
                best_m0=m.lo.xyz;
                best_m1=m.hi.xyz;
                best_m2=m.reflectance.xyz;
                best_tint=info.lo.xyz;
            }
            j=u32(n.lo.w);
        }
        i=u32(node.lo.w);
    }
    if best_rich!=0u{
        h=apply_rich_hit(h,nodes[best_rich],best_u,best_v,best_facing,best_m0,best_m1,best_m2,best_tint);
    }
    return h;
}
// Lamp visibility along the segment from `a` to `a + delta` where traced
// triangles stand in for the box proxies they cover: when triangle tracing
// is active, cast the bounded shadow ray from the lamp first (any static
// hit immediately shadows the point without walking the proxy tree), then
// walk the proxy hierarchy in a single unified loop so SIMD lanes never
// serialize across two separate BVH traversals.
fn traced_proxy_visibility(a:vec3f,delta:vec3f,allow_mesh:bool)->f32{
    let lamp_limit=f.shading.z;
    let trace_mesh=allow_mesh&&lamp_limit>0u&&mesh_enabled(MESH_LAMPS);
    if trace_mesh{
        let len=length(delta);
        if len>.01&&mesh_trace(a+delta,-delta/len,.002,len-.002,lamp_limit,true).t<len-.002{return 0.;}
    }
    let inv=oe_inverse_ray(delta);
    var transmission=1.;
    var i=0u;
    let count=oe_occluder_count();
    let proxy_limit=select(oe_visit_limit,f.shading.w,f.shading.w>0u);
    for(var step=0u;step<proxy_limit;step++){
        if i>=count{break;}
        let node=oe_occluder(i);
        // When tracing triangles, skip covered leaves and fully covered subtrees.
        // lo.w is the escape index for both leaves (i + 1) and subtrees.
        if trace_mesh&&node.reflectance.w<0.{i=u32(node.lo.w);continue;}
        let x=(node.lo.xyz-a)*inv;
        let y=(node.hi.xyz-a)*inv;
        let l=min(x,y);let u=max(x,y);
        let entry=max(l.x,max(l.y,l.z));let exit=min(u.x,min(u.y,u.z));
        if (entry>.997)|(exit<max(.005,entry)){i=u32(node.lo.w);continue;}
        i++;
        if node.hi.w<=0.{continue;}
        if node.hi.w>=2.{
            let row=oe_occluder(count+u32(node.hi.w)-2u);
            let basis=mat3x3f(row.lo.xyz,row.hi.xyz,row.reflectance.xyz);
            let ray=delta*basis;
            let inverse=1./select(vec3f(1e-12),ray,abs(ray)>vec3f(1e-12));
            let q=((.5*(node.lo.xyz+node.hi.xyz)-a)*basis)*inverse;
            let w=vec3f(row.lo.w,row.hi.w,row.reflectance.w)*abs(inverse);
            let lo=q-w;let hi=q+w;
            let near=max(lo.x,max(lo.y,lo.z));let far=min(hi.x,min(hi.y,hi.z));
            if (near>.002)&(near<=.997)&(far<.998)&(far>=max(.005,near)){return 0.;}
        }else if (entry>.002)&(exit<.998){
            transmission*=1.-min(1.,node.hi.w);
            if transmission<=.001{return 0.;}
        }
    }
    return transmission;
}
