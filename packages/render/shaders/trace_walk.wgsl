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
// Hyper-lean any-hit shadow walk: zero MeshHit/best_* VGPRs, zero apply_rich_hit,
// FMA slabs, skipped .reflectance node loads, early backface reject, and
// division-free Moller-Trumbore.
fn mesh_shadow(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32)->bool{
    let inv=mesh_inverse(d);
    let neg_o_inv=-o*inv;
    var i=f.mesh.x;
    let end=f.mesh.x+f.mesh.y;
    var visits=0u;
    loop{
        if i>=end||visits>=limit{break;}
        visits++;
        let n_lo=nodes[i].lo;
        let n_hi=nodes[i].hi;
        let a=fma(n_lo.xyz,inv,neg_o_inv);
        let b=fma(n_hi.xyz,inv,neg_o_inv);
        let c=min(a,b);let e=max(a,b);
        if max(max(c.x,c.y),max(c.z,tmin))>min(min(e.x,e.y),min(e.z,tmax)){i=u32(n_lo.w);continue;}
        if n_hi.w==0.{i++;continue;}
        let m=nodes[i+1u];
        let range=nodes[i+2u].hi.xy;
        let lo=vec3f(dot(m.lo,vec4f(o,1.)),dot(m.hi,vec4f(o,1.)),dot(m.reflectance,vec4f(o,1.)));
        let ld=vec3f(dot(m.lo.xyz,d),dot(m.hi.xyz,d),dot(m.reflectance.xyz,d));
        let linv=mesh_inverse(ld);
        let neg_lo_linv=-lo*linv;
        var j=u32(range.x);
        let stop=u32(range.y);
        loop{
            if j>=stop||visits>=limit{break;}
            visits++;
            let b_lo=nodes[j].lo;
            let b_hi=nodes[j].hi;
            let ba=fma(b_lo.xyz,linv,neg_lo_linv);
            let bb=fma(b_hi.xyz,linv,neg_lo_linv);
            let bc=min(ba,bb);let be=max(ba,bb);
            if max(max(bc.x,bc.y),max(bc.z,tmin))>min(min(be.x,be.y),min(be.z,tmax)){j=u32(b_lo.w);continue;}
            let count=u32(b_hi.w);
            if count==0u{j++;continue;}
            for(var k=1u;k<=count;k++){
                let tri=j+k;
                let e1_w=nodes[tri].hi;
                let e2=nodes[tri].reflectance.xyz;
                let pv=cross(ld,e2);
                let det=dot(e1_w.xyz,pv);
                if select((det<1e-14),(abs(det)<1e-14),e1_w.w>=1.){continue;}
                let tv=lo-nodes[tri].lo.xyz;
                let s=select(1.,-1.,det<0.);
                let ad=det*s;
                let u=dot(tv,pv)*s;
                if u<0.||u>ad{continue;}
                let qv=cross(tv,e1_w.xyz);
                let v=dot(ld,qv)*s;
                if v<0.||u+v>ad{continue;}
                let hit=dot(e2,qv)*s;
                if hit>tmin*ad&&hit<tmax*ad{return true;}
            }
            j=u32(b_lo.w);
        }
        i=u32(n_lo.w);
    }
    return false;
}
// Set only by diffuse probe rays. Other consumers trace to the original
// near plane, including lamp visibility and local specular reflections.
var<private> probe_mover_near:f32=0.;
// Register-lean closest-hit walk: keeps only 7 scalars live inside the nested
// BVH loop (down from 28 VGPRs), uses FMA slabs and division-free Moller-Trumbore,
// and reconstructs normal/albedo/emission/rich-hit once for the single winner.
fn mesh_closest(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32)->MeshHit{
    var h=MeshHit(tmax,vec3f(0.,1.,0.),vec3f(0.),0.,true,vec3f(0.));
    let inv=mesh_inverse(d);
    let neg_o_inv=-o*inv;
    var i=f.mesh.x;
    let end=f.mesh.x+f.mesh.y;
    var visits=0u;
    var best_tri:u32=0u;
    var best_inst:u32=0u;
    var best_leaf:u32=0u;
    var best_u:f32=0.;
    var best_v:f32=0.;
    var best_facing:bool=true;
    loop{
        if i>=end||visits>=limit{break;}
        visits++;
        let n_lo=nodes[i].lo;
        let n_hi=nodes[i].hi;
        let a=fma(n_lo.xyz,inv,neg_o_inv);
        let b=fma(n_hi.xyz,inv,neg_o_inv);
        let c=min(a,b);let e=max(a,b);
        let entry=max(max(c.x,c.y),max(c.z,tmin));
        if entry>min(min(e.x,e.y),min(e.z,h.t)){i=u32(n_lo.w);continue;}
        if n_hi.w==0.{i++;continue;}
        // Continue at the next placement. Treating the closest hit as sky
        // would discard real geometry behind the moving object.
        if entry<probe_mover_near && nodes[i+2u].hi.z>0.{i=u32(n_lo.w);continue;}
        // An instance: its inverse world rows, then its triangle tree range.
        let m=nodes[i+1u];
        let range=nodes[i+2u].hi.xy;
        let lo=vec3f(dot(m.lo,vec4f(o,1.)),dot(m.hi,vec4f(o,1.)),dot(m.reflectance,vec4f(o,1.)));
        let ld=vec3f(dot(m.lo.xyz,d),dot(m.hi.xyz,d),dot(m.reflectance.xyz,d));
        let linv=mesh_inverse(ld);
        let neg_lo_linv=-lo*linv;
        var j=u32(range.x);
        let stop=u32(range.y);
        loop{
            if j>=stop||visits>=limit{break;}
            visits++;
            let b_lo=nodes[j].lo;
            let b_hi=nodes[j].hi;
            let ba=fma(b_lo.xyz,linv,neg_lo_linv);
            let bb=fma(b_hi.xyz,linv,neg_lo_linv);
            let bc=min(ba,bb);let be=max(ba,bb);
            if max(max(bc.x,bc.y),max(bc.z,tmin))>min(min(be.x,be.y),min(be.z,h.t)){j=u32(b_lo.w);continue;}
            let count=u32(b_hi.w);
            if count==0u{j++;continue;}
            for(var k=1u;k<=count;k++){
                let tri=j+k;
                let e1=nodes[tri].hi.xyz;
                let e2=nodes[tri].reflectance.xyz;
                let pv=cross(ld,e2);
                let det=dot(e1,pv);
                if abs(det)<1e-14{continue;}
                let tv=lo-nodes[tri].lo.xyz;
                let s=select(1.,-1.,det<0.);
                let ad=det*s;
                let u_s=dot(tv,pv)*s;
                if u_s<0.||u_s>ad{continue;}
                let qv=cross(tv,e1);
                let v_s=dot(ld,qv)*s;
                if v_s<0.||u_s+v_s>ad{continue;}
                let hit_s=dot(e2,qv)*s;
                if hit_s<=tmin*ad||hit_s>=h.t*ad{continue;}
                let inv_ad=1./ad;
                h.t=hit_s*inv_ad;
                best_tri=tri;
                best_inst=i;
                best_leaf=j;
                best_u=u_s*inv_ad;
                best_v=v_s*inv_ad;
                best_facing=det>0.;
            }
            j=u32(b_lo.w);
        }
        i=u32(n_lo.w);
    }
    if best_tri!=0u{
        let m=nodes[best_inst+1u];
        let info=nodes[best_inst+2u];
        let t=nodes[best_tri];
        let local=cross(t.hi.xyz,t.reflectance.xyz);
        let world=m.lo.xyz*local.x+m.hi.xyz*local.y+m.reflectance.xyz*local.z;
        let unit=world*inverseSqrt(max(dot(world,world),1e-30));
        h.n=select(-unit,unit,best_facing);
        // The back of an open surface is not the inside of a solid.
        h.front=best_facing||t.hi.w>=1.;
        h.albedo=vec3f(fract(t.lo.w),fract(t.hi.w),t.reflectance.w)*info.lo.xyz;
        h.emission=floor(t.lo.w)/16.+info.lo.w;
        h.emissive_rgb=vec3f(0.);
        let leaf_rich=bitcast<u32>(nodes[best_leaf].reflectance.x);
        if leaf_rich!=0u{
            let rich_idx=leaf_rich+(best_tri-best_leaf)-1u;
            h=apply_rich_hit(h,nodes[rich_idx],best_u,best_v,best_facing,m.lo.xyz,m.hi.xyz,m.reflectance.xyz,info.lo.xyz);
        }
    }
    return h;
}
// Nearest triangle along o + t d for t in (tmin, tmax). `limit` bounds the
// nodes and triangle leaves visited. A ray that runs out reports what it
// found so far. A `shadow` ray returns the first surface it meets from
// outside and passes through the back of a closed one, which is the inside
// of a solid around its origin.
fn mesh_trace(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32,shadow:bool)->MeshHit{
    if shadow{return MeshHit(select(tmax,tmin,mesh_shadow(o,d,tmin,tmax,limit)),vec3f(0.,1.,0.),vec3f(0.),0.,true,vec3f(0.));}
    return mesh_closest(o,d,tmin,tmax,limit);
}
// Lamp visibility along the segment from `a` to `a + delta` where traced
// triangles stand in for the box proxies they cover: test any uncovered
// static box proxies first (10x cheaper than triangle BVH traversal, and
// exited in 1 node read when the root is fully covered by traced meshes),
// then cast the bounded triangle shadow ray only for rays that survive.
fn traced_proxy_visibility(a:vec3f,delta:vec3f,allow_mesh:bool)->f32{
    let lamp_limit=f.shading.z;
    let trace_mesh=allow_mesh&&lamp_limit>0u&&mesh_enabled(MESH_LAMPS);
    let count=oe_occluder_count();
    var transmission=1.;
    if count>0u&&!(trace_mesh&&nodes[0u].reflectance.w<0.&&u32(nodes[0u].lo.w)>=count){
        let inv=oe_inverse_ray(delta);
        let neg_a_inv=-a*inv;
        var i=0u;
        let proxy_limit=select(oe_visit_limit,f.shading.w,f.shading.w>0u);
        for(var step=0u;step<proxy_limit;step++){
            if i>=count{break;}
            // When tracing triangles, skip covered leaves and fully covered subtrees.
            // lo.w is the escape index for both leaves (i + 1) and subtrees.
            if trace_mesh&&nodes[i].reflectance.w<0.{i=u32(nodes[i].lo.w);continue;}
            let n_lo=nodes[i].lo;
            let n_hi=nodes[i].hi;
            let x=fma(n_lo.xyz,inv,neg_a_inv);
            let y=fma(n_hi.xyz,inv,neg_a_inv);
            let l=min(x,y);let u=max(x,y);
            let entry=max(l.x,max(l.y,l.z));let exit=min(u.x,min(u.y,u.z));
            if max(entry,.005)>min(exit,.997){i=u32(n_lo.w);continue;}
            i++;
            if n_hi.w<=0.{continue;}
            if n_hi.w>=2.{
                let row=oe_occluder(count+u32(n_hi.w)-2u);
                let basis=mat3x3f(row.lo.xyz,row.hi.xyz,row.reflectance.xyz);
                let ray=delta*basis;
                let inverse=1./select(vec3f(1e-12),ray,abs(ray)>vec3f(1e-12));
                let q=((.5*(n_lo.xyz+n_hi.xyz)-a)*basis)*inverse;
                let w=vec3f(row.lo.w,row.hi.w,row.reflectance.w)*abs(inverse);
                let lo=q-w;let hi=q+w;
                let near=max(lo.x,max(lo.y,lo.z));let far=min(hi.x,min(hi.y,hi.z));
                if (near>.002)&(near<=.997)&(far<.998)&(far>=max(.005,near)){return 0.;}
            }else if (entry>.002)&(exit<.998){
                transmission*=1.-min(1.,n_hi.w);
                if transmission<=.001{return 0.;}
            }
        }
    }
    if trace_mesh{
        let dd=dot(delta,delta);
        if dd>.0001{
            let inv_len=inverseSqrt(dd);
            let len=dd*inv_len;
            if mesh_trace(a+delta,-delta*inv_len,.002,len-.002,lamp_limit,true).t<len-.002{return 0.;}
        }
    }
    return transmission;
}
