// Traced static geometry. A tree of placed models sits in the occluder
// buffer after the box rows, and each model has a triangle tree of its own.
// Both are stackless: a missed node jumps to the row after its subtree.
// art::trace builds the rows and keeps a CPU copy of this traversal.
// f.mesh: first row, rows of the instance tree, uses (1 probes, 2
// reflections), visit limit per probe ray.
struct MeshHit{t:f32,n:vec3f,albedo:vec3f,emission:f32,front:bool}
const MESH_PROBES=1u;
const MESH_REFLECTIONS=2u;
fn mesh_enabled(use_bit:u32)->bool{return f.mesh.y>0u&&(f.mesh.z&use_bit)!=0u;}
fn mesh_inverse(d:vec3f)->vec3f{return 1./select(vec3f(1e-12),d,abs(d)>vec3f(1e-12));}
fn mesh_slab(r:OESceneNode,o:vec3f,inv:vec3f)->vec2f{
    let a=(r.lo.xyz-o)*inv;let b=(r.hi.xyz-o)*inv;
    let c=min(a,b);let e=max(a,b);
    return vec2f(max(c.x,max(c.y,c.z)),min(e.x,min(e.y,e.z)));
}
// Nearest triangle along o + t d for t in (tmin, tmax). `limit` bounds the
// nodes and triangle leaves visited. A ray that runs out reports what it
// found so far.
fn mesh_trace(o:vec3f,d:vec3f,tmin:f32,tmax:f32,limit:u32)->MeshHit{
    var h=MeshHit(tmax,vec3f(0.,1.,0.),vec3f(0.),0.,true);
    let inv=mesh_inverse(d);
    var i=f.mesh.x;
    let end=f.mesh.x+f.mesh.y;
    var visits=0u;
    loop{
        if i>=end||visits>=limit{break;}
        visits++;
        let node=nodes[i];
        let s=mesh_slab(node,o,inv);
        if s.x>h.t||s.y<max(s.x,0.){i=u32(node.lo.w);continue;}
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
            if q.x>h.t||q.y<max(q.x,0.){j=u32(n.lo.w);continue;}
            let count=u32(n.hi.w);
            if count==0u{j++;continue;}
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
                let local=cross(e1,e2);
                let world=m.lo.xyz*local.x+m.hi.xyz*local.y+m.reflectance.xyz*local.z;
                let unit=world*inverseSqrt(max(dot(world,world),1e-30));
                h.t=hit;
                h.n=select(-unit,unit,det>0.);
                // The back of an open surface is not the inside of a solid.
                h.front=det>0.||t.hi.w>=1.;
                h.albedo=vec3f(fract(t.lo.w),fract(t.hi.w),t.reflectance.w)*info.lo.xyz;
                h.emission=floor(t.lo.w)/16.+info.lo.w;
            }
            j=u32(n.lo.w);
        }
        i=u32(node.lo.w);
    }
    return h;
}
// Light leaving a traced surface: sun with the probe update's single
// shadow comparison, lamps, the diffuse field and emission.
fn mesh_radiance(p:vec3f,n:vec3f,albedo:vec3f,emission:f32)->vec3f{
    let ndl=sat(dot(f.sun.xyz,n));
    var sun=vec3f(0.);
    if ndl>0.{sun=sunlight()*ndl*umbra(p,n,false,vec2f(0.))*cloud_shadow(p);}
    var incident=(sun+lamps(p,n))*.31831;
    if f.settings.w!=3u{incident+=min(vec3f(3.1),indirect(p+n*.05,n));}
    return min(vec3f(16.),incident*min(albedo,vec3f(.88))+albedo*emission);
}
// A glossy reflection of the static scene where the trace is available.
// Returns radiance and coverage. Coverage fades with roughness, reach and
// `share`, the largest channel of the reflection's weight in the pixel, so
// a miss, a rough lobe or a faint dielectric reflection keeps the box
// probes and the sky. The lobe is one ray spread by roughness. Live frames
// turn it with the jitter.
const MESH_SHARE=vec2f(.04,.1);
fn traced_environment(p:vec3f,gn:vec3f,reflected:vec3f,r:f32,px:vec2f,share:f32)->vec4f{
    if !mesh_enabled(MESH_REFLECTIONS)||r>=f.mesh_reach.z||share<=MESH_SHARE.x{return vec4f(0.);}
    let weight=(1.-smoothstep(f.mesh_reach.y,f.mesh_reach.z,r))*smoothstep(MESH_SHARE.x,MESH_SHARE.y,share);
    let axis=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(reflected.y)>.9);
    let u=normalize(cross(axis,reflected));let v=cross(reflected,u);
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
    let spread=.5*r*r*sqrt(fract(spin*.1591549+.5));
    var d=normalize(reflected+(u*cos(spin)+v*sin(spin))*spread);
    if dot(d,gn)<.01{d=reflected;}
    let o=p+gn*.03;
    let reach=f.mesh_reach.x;
    let hit=mesh_trace(o,d,.002,reach,u32(f.mesh_reach.w));
    if hit.t>=reach{return vec4f(0.);}
    let fade=weight*(1.-smoothstep(.75*reach,reach,hit.t));
    // The back of a closed surface faces its own inside, which is dark.
    if !hit.front{return vec4f(0.,0.,0.,fade);}
    let q=o+d*hit.t;
    return vec4f(mesh_radiance(q,hit.n,hit.albedo,hit.emission)*fade,fade);
}
