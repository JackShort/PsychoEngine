// Baked light, linked after path_trace.wgsl: paths that begin at the texels
// of an atlas. Each texel adds up the light that arrives at its surface from
// everywhere but straight from the sun and lamps, as the four numbers that
// come closest to what surfaces near its own normal n0 receive:
// light(n) = a + dot(b,n), over PI. At n0 itself they are exact. Match
// path_tracer/bake.rs, which lays the words out. See docs/baked-light.md.
const PB_WORDS:u32=7u; // vec4f a texel: four spots of three words, then sums

// The best four numbers for light from one direction, whose cosine to n0 is
// c, over normals n around n0 with weight cos^4: a cubic each through the
// least squares fit, for the share along n0 and across it.
fn pb_fit(c:f32)->vec2f{
    return vec2f(min(c,-.7367+c*(2.2719-c*(.165+.3765*c))),.4975+c*(.8998-c*(.2018+.1992*c)));
}
fn pb_spot(base:u32,k:u32)->PathHit{
    let w=k*3u;
    let tri=pt_sums[base+(w>>2u)][w&3u];
    let u=pt_sums[base+((w+1u)>>2u)][(w+1u)&3u];
    let v=pt_sums[base+((w+2u)>>2u)][(w+2u)&3u];
    return PathHit(1.,bitcast<u32>(tri),vec2f(u,v));
}
@compute @workgroup_size(64)
fn path_bake(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x+pt.size.z;
    if i>=pt.size.x||gid.x>=pt.size.w{return;}
    let base=i*PB_WORDS;
    pt_seed=pt_hash(i^pt_hash(pt.sample.z));
    pt_stream=pt_hash(pt_seed^pt_hash(pt.sample.x*0x9e3779b9u+1u));
    let pick=pt_random();
    let spot=pb_spot(base,min(u32(pick.x*4.),3u));
    let tri=pt_tris[spot.index];
    // The side that the normals point to is the one that is seen.
    let face=normalize(cross(tri.b.xyz,tri.c.xyz));
    let id=bitcast<u32>(tri.a.w);
    let side=dot(face,pt_corner(id,0u,false).n+pt_corner(id,1u,false).n+pt_corner(id,2u,false).n);
    let q=pt_point(tri,1.,spot.bary,select(face,-face,side>=0.),0.,0.);
    let n=normalize(q.v.n);
    // Half of the directions by the cosine and half evenly: what comes in
    // flat counts for normals that lean toward it.
    let r=pt_random();
    let even=pick.y<.5;
    let c=select(sqrt(1.-r.x),1.-r.x,even);
    let across=sqrt(max(0.,1.-c*c));
    let to=vec3f(across*cos(TAU*r.y),across*sin(TAU*r.y),c);
    let density=(c+.5)/TAU;
    var d=pt_basis(n)*to;
    // Smooth normals lean over the edge of their flat triangle.
    let under=dot(d,q.g);
    if under<1e-3{d=normalize(d+q.g*(2e-3-2.*min(under,0.)));}
    pt_leaves=density;pt_buried=false;
    pt_seen_albedo=vec3f(1.);pt_seen_n=vec3f(0.);pt_seen_far=6e4;pt_seen_air=0.;
    let path=pt_path(q.p+q.lift+q.g*pt_nudge(q.p),d,0.);
    if pt_buried{return;}
    var light=max(vec3f(0.),pt_finite(path.glow+path.direct+path.found+path.indirect));
    let peak=pt_most(light);
    if pt.limits.x>0.&&peak>pt.limits.x{light*=pt.limits.x/peak;}
    light/=PI*density;
    let fit=pb_fit(c);
    let lean=pt_basis(n)*vec3f(to.xy*fit.y,fit.x);
    let value=luma(light)*c;
    pt_sums[base+3u]+=vec4f(light*(c-fit.x),1.);
    pt_sums[base+4u]+=vec4f(light.r*lean,value);
    pt_sums[base+5u]+=vec4f(light.g*lean,value*value);
    pt_sums[base+6u]+=vec4f(light.b*lean,0.);
}

// Probes of the air: what comes in from everywhere, the same light as above,
// and how far it is to what surrounds them, up to
// `world.w` as in probes.wgsl. Match path_tracer/bake/air.rs.
const PA_WORDS:u32=9u;
@compute @workgroup_size(64)
fn path_air(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x+pt.size.z;
    if i>=pt.size.x||gid.x>=pt.size.w{return;}
    let base=i*PA_WORDS;
    pt_seed=pt_hash(i^pt_hash(pt.sample.z^0x5bd1e995u));
    pt_stream=pt_hash(pt_seed^pt_hash(pt.sample.x*0x9e3779b9u+1u));
    let r=pt_random();
    let y=1.-2.*r.x;
    let across=sqrt(max(0.,1.-y*y));
    let d=vec3f(across*cos(TAU*r.y),y,across*sin(TAU*r.y));
    pt_leaves=.5/TAU;pt_buried=false;pt_first=PT_FAR;
    pt_seen_albedo=vec3f(1.);pt_seen_n=vec3f(0.);pt_seen_far=6e4;pt_seen_air=0.;
    let path=pt_path(pt_sums[base].xyz,d,0.);
    var light=select(max(vec3f(0.),pt_finite(path.glow+path.direct+path.found+path.indirect)),vec3f(0.),pt_buried);
    let peak=pt_most(light);
    if pt.limits.x>0.&&peak>pt.limits.x{light*=pt.limits.x/peak;}
    let far=select(1.,.2,pt_buried)*min(pt_first,pt.world.w);
    let k=d*d;let cube=k*k*k;
    let ahead=select(vec3f(0.),cube,d>vec3f(0.));
    let back=cube-ahead;
    pt_sums[base]+=vec4f(0.,0.,0.,select(0.,1.,pt_buried));
    pt_sums[base+1u]+=vec4f(light,1.);
    pt_sums[base+2u]+=vec4f(light.r*d,ahead.x);
    pt_sums[base+3u]+=vec4f(light.g*d,ahead.y);
    pt_sums[base+4u]+=vec4f(light.b*d,ahead.z);
    pt_sums[base+5u]+=vec4f(far*ahead,back.x);
    pt_sums[base+6u]+=vec4f(far*back,back.y);
    pt_sums[base+7u]+=vec4f(far*far*ahead,back.z);
    pt_sums[base+8u]+=vec4f(far*far*back,luma(light)*(1.5*d.y*d.y-.5));
}

// The light that comes to the middle of a reflection volume through each texel
// of a cube around it. Match path_tracer/bake/mirror.rs.
const PM_WORDS:u32=2u;
@compute @workgroup_size(64)
fn path_mirror(@builtin(global_invocation_id) gid:vec3u){
    let i=gid.x+pt.size.z;
    if i>=pt.size.x||gid.x>=pt.size.w{return;}
    let base=i*PM_WORDS;
    let spot=pt_sums[base];
    let word=bitcast<u32>(spot.w);
    pt_seed=pt_hash(i^pt_hash(pt.sample.z^0x2c1b3c6du));
    pt_stream=pt_hash(pt_seed^pt_hash(pt.sample.x*0x9e3779b9u+1u));
    let side=exp2(f32(word>>23u));
    let p=(vec2f(vec2u(word>>3u,word>>13u)&vec2u(1023u))+pt_random())*2./side-1.;
    var d:vec3f;
    switch word&7u{
        case 0u:{d=vec3f(1.,-p.y,-p.x);}
        case 1u:{d=vec3f(-1.,-p.y,p.x);}
        case 2u:{d=vec3f(p.x,1.,p.y);}
        case 3u:{d=vec3f(p.x,-1.,-p.y);}
        case 4u:{d=vec3f(p.x,-p.y,1.);}
        default:{d=vec3f(-p.x,-p.y,-1.);}
    }
    let far=1.+dot(p,p);
    pt_leaves=side*side*.25*far*sqrt(far);pt_buried=false;
    pt_seen_albedo=vec3f(1.);pt_seen_n=vec3f(0.);pt_seen_far=6e4;pt_seen_air=0.;
    let path=pt_path(spot.xyz,normalize(d),0.);
    if pt_buried{return;}
    var light=max(vec3f(0.),pt_finite(path.glow+path.direct+path.found+path.indirect));
    let peak=pt_most(light);
    if pt.limits.x>0.&&peak>pt.limits.x{light*=pt.limits.x/peak;}
    pt_sums[base+1u]+=vec4f(light,1.);
}
