// What the path tracer knows about materials, and the only file that does.
// path_trace.wgsl asks two things of a triangle: how much a ray passes
// straight through it (pt_open) and how its surface answers light
// (pt_surface). Both read the linked material code: today main.wgsl's
// eval_surface_material(), with a project's own materials in it. Another
// source of surfaces plugs in here, and the paths do not change.
// Linked after main.wgsl and before path_trace.wgsl.

@group(1) @binding(1) var<storage,read> pt_tris:array<PathTriangle>;
@group(1) @binding(2) var<storage,read> pt_mesh:array<u32>;
struct PathTriangle{a:vec4f,b:vec4f,c:vec4f} // corner and two edges; w: triangle, flags, thickness of a pane
struct PathRun{
    size:vec4u,    // width, height, first row, rows of this dispatch and its first column by 8 << 16
    sample:vec4u,  // sample index, most bounces, seed, triangles
    places:vec4u,  // first word of the placement rows, switches, first sample, view. Corners in the actors' own space lie between the triangles and those rows, where the frame has any
    limits:vec4f,  // brightest indirect sample or 0, radians a pixel, lens radius, focus
    world:vec4f,   // what makes a place in the frame one of the streamed world
    energy:array<vec4f,128>, // reflectance of the lobe for f0=1 and its Fresnel share, 16x16 by cosine and roughness
}
@group(1) @binding(4) var<uniform> pt:PathRun;
// Match path_capture.wgsl.
const PT_VERTEX:u32=9u;
const PT_TRIANGLE:u32=29u;
const PT_OWN:u32=4u;
const PT_INLINE:u32=0x80000000u;
const PT_FIELD:u32=0x40000000u;
// Triangle flags. Match path_tracer/scene.rs.
const PT_TEST:u32=1u;    // coverage or opacity to look up
const PT_SHADE:u32=2u;   // casts shadows
const PT_GLASS:u32=4u;
const PT_SOLID:u32=8u;   // glass with an inside: a closed volume, or a pane's two faces
const PT_FLIP:u32=16u;   // wound inside out
const PT_LEAF:u32=32u;   // normals that do not follow the face
const PT_SKIN:u32=64u;
const PT_MIRROR:u32=128u; // placed by a transform that mirrors
const PT_BODY:u32=256u;   // of a closed body, for a bake: nothing sees its inside

// How a surface answers light, whatever material code it came from.
struct PathSurface{
    n:vec3f, g:vec3f, v:vec3f,      // shading and face normals toward the viewer; to the viewer
    p:vec3f,                        // where the next ray starts
    diffuse:vec3f, back:vec3f,      // diffuse reflectance, and what crosses a thin sheet
    f0:vec3f, a:vec2f, along:vec3f, // lobe along `along` and across it
    broad:f32, tight:f32,           // a second lobe's width and the first one's share
    gloss:f32,                      // scale of the reflection
    coat:vec3f, coat_n:vec3f, coat_tint:vec3f, // weight, width, f0
    fuzz:vec4f,                     // sheen colour times weight, and roughness
    glow:vec3f,
    leaf:bool, flesh:bool, hair:f32,
    strand:vec3f, thin:f32, pigment:vec3f, fibre_f0:f32, fibre_rough:f32,
    glass:f32, glass_f0:f32, blur:f32, tint:vec3f, depth:f32, solid:bool, inside:bool, past:bool, extent:f32,
    scatter:vec3f, macro_n:vec3f,
    e:vec2f,                        // lobe reflectance toward the viewer
}
// A hit as interpolated geometry: main.wgsl's varyings and their change
// across one pixel of the ray.
struct PathPoint{
    v:Varying, model:bool, flags:u32, front:bool,
    turn:f32, wound:bool,           // -1 where the normal was turned to the viewer; seen from its front by winding
    p:vec3f, g:vec3f, lift:vec3f,
    dx:vec3f, dy:vec3f, ds:vec2f, dt:vec2f, bx:vec3f, by:vec3f,
    ldx:vec3f, ldy:vec3f,           // the footprint in the actor's own space
    pane:f32,                       // how thick a pane of glass is here
    field:u32, finish:vec2f,        // from the streamed field: 1 ground, 2 a shape, 3 a group of them, 4 plants, 5 a surface that a plugin gave; roughness, metalness
}
// To the viewer, and the length of the path so far. path_tracer.rs points
// eval_surface_material() here in place of the camera.
var<private> pt_eye:vec4f;

// The material as the maps and the project's code leave it, for the views.
struct PathMaterial{base:vec3f,response:vec3f,n:vec3f} // roughness, metalness, occlusion; before it is turned to the viewer
var<private> pt_material:PathMaterial;

fn pt_most(c:vec3f)->f32{return max(c.x,max(c.y,c.z));}
fn pt_basis(n:vec3f)->mat3x3f{
    let s=select(-1.,1.,n.z>=0.);
    let a=-1./(s+n.z);
    let b=n.x*n.y*a;
    return mat3x3f(vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x),vec3f(b,s+n.y*n.y*a,-n.y),n);
}
fn pt_unoct(e:vec2f)->vec3f{
    var v=vec3f(e,1.-abs(e.x)-abs(e.y));
    if v.z<0.{v=vec3f((1.-abs(v.yx))*select(vec2f(-1.),vec2f(1.),v.xy>=vec2f(0.)),v.z);}
    return normalize(v+vec3f(0.,0.,1e-20));
}
struct PathCorner{n:vec3f,uv:vec2f,albedo:vec4f,mask:f32,blend:f32,tangent:vec4f,flow:vec3f}
fn pt_corner(tri:u32,k:u32,skin:bool)->PathCorner{
    let a=tri*PT_TRIANGLE+k*PT_VERTEX;
    var c:PathCorner;
    c.n=pt_unoct(unpack2x16snorm(pt_mesh[a]));
    c.uv=vec2f(bitcast<f32>(pt_mesh[a+1u]),bitcast<f32>(pt_mesh[a+2u]));
    c.albedo=vec4f(unpack2x16float(pt_mesh[a+3u]),unpack2x16float(pt_mesh[a+4u]));
    let m=unpack2x16float(pt_mesh[a+5u]);
    c.mask=m.x;c.blend=m.y;
    let t=pt_mesh[a+6u];
    let w=f32(t>>30u)-1.;
    if w!=0.{c.tangent=vec4f(pt_unoct(vec2f(f32(t&32767u),f32((t>>15u)&32767u))*(2./32767.)-1.),w);}
    if skin{
        let q=pt_mesh[a+8u];
        c.flow=vec3f(bitcast<f32>(pt_mesh[a+7u]),f32(q&65535u),f32(q>>16u));
    }else{
        let size=bitcast<f32>(pt_mesh[a+8u]);
        if size>0.{c.flow=pt_unoct(unpack2x16snorm(pt_mesh[a+7u]))*size;}
    }
    return c;
}
// A corner before its mesh was posed and placed, for decals that stick to it.
struct PathOwn{p:vec3f,n:vec3f}
fn pt_own(tri:u32,k:u32)->PathOwn{
    let a=pt.sample.w*PT_TRIANGLE+(tri*3u+k)*PT_OWN;
    return PathOwn(bitcast<vec3f>(vec3u(pt_mesh[a],pt_mesh[a+1u],pt_mesh[a+2u])),pt_unoct(unpack2x16snorm(pt_mesh[a+3u])));
}
struct PathRow{props:vec4u,dye:vec4f,data:vec4f,slab:vec4u,custom:vec4u,model:bool,field:u32,finish:vec2f}
fn pt_placement(tri:u32)->PathRow{
    let row=pt_mesh[tri*PT_TRIANGLE+27u];
    if (row&PT_INLINE)!=0u{
        let props=pt_mesh[tri*PT_TRIANGLE+28u];
        if (row&PT_FIELD)!=0u{
            return PathRow(vec4u(0u),vec4f(1.),vec4f(0.),vec4u(0u),vec4u(0u),false,(row&7u)+1u,unpack4x8unorm(props).xy);
        }
        return PathRow(unpack4xU8(props),vec4f(1.),vec4f(f32(row&0xffffffu),0.,0.,0.),vec4u(0u),vec4u(0u),false,0u,vec2f(0.));
    }
    let a=pt.places.x+row*20u;
    let props=vec4u(pt_mesh[a],pt_mesh[a+1u],pt_mesh[a+2u],pt_mesh[a+3u]);
    let dye=bitcast<vec4f>(vec4u(pt_mesh[a+4u],pt_mesh[a+5u],pt_mesh[a+6u],pt_mesh[a+7u]));
    let data=bitcast<vec4f>(vec4u(pt_mesh[a+8u],pt_mesh[a+9u],pt_mesh[a+10u],pt_mesh[a+11u]));
    let slab=vec4u(pt_mesh[a+12u],pt_mesh[a+13u],pt_mesh[a+14u],pt_mesh[a+15u]);
    let custom=vec4u(pt_mesh[a+16u],pt_mesh[a+17u],pt_mesh[a+18u],pt_mesh[a+19u]);
    return PathRow(props,dye,data,slab,custom,true,0u,vec2f(0.));
}
// Whether a material of the project's own cuts this point away. path_tracer.rs
// turns the raster's discard into the answer.
fn pt_masked(v:Varying,coverage:f32)->bool{
/*OE_CUSTOM_MATERIAL_MASK*/
    return false;
}
fn pt_glass_depth(weight:f32)->f32{return mix(.18,.43,weight);}
// How much longer than straight across a ray is in flat glass that it meets
// at the cosine `c`.
fn pt_glass_slant(c:f32,reflectance:f32)->f32{
    let root=sqrt(reflectance);
    return inverseSqrt(max(.04,1.-(1.-c*c)*sq((1.-root)/(1.+root))));
}
// How far texture coordinates move across `width` metres of a triangle.
fn pt_uv_span(tri:PathTriangle,width:f32)->f32{
    let a=bitcast<u32>(tri.a.w)*PT_TRIANGLE;
    let u0=vec2f(bitcast<f32>(pt_mesh[a+1u]),bitcast<f32>(pt_mesh[a+2u]));
    let u1=vec2f(bitcast<f32>(pt_mesh[a+10u]),bitcast<f32>(pt_mesh[a+11u]))-u0;
    let u2=vec2f(bitcast<f32>(pt_mesh[a+19u]),bitcast<f32>(pt_mesh[a+20u]))-u0;
    let area=length(cross(tri.b.xyz,tri.c.xyz));
    return width*sqrt(abs(u1.x*u2.y-u1.y*u2.x)/max(area,1e-20));
}
// What a triangle lets straight through at one point: 0 where it is solid,
// 1 where its map or its test cuts it away, between for blended surfaces.
// Glass counts as solid here unless `glass` asks what a shadow gets through
// it: tinted light that goes straight on. `width` is the ray's, in metres.
fn pt_open(at_tri:PathTriangle,bary:vec2f,d:vec3f,width:f32,glass:bool)->vec3f{
    let tri=bitcast<u32>(at_tri.a.w);let flags=bitcast<u32>(at_tri.b.w);
    let e1=at_tri.b.xyz;let e2=at_tri.c.xyz;
    let cone=pt_uv_span(at_tri,width);
    let row=pt_placement(tri);
    let a=tri*PT_TRIANGLE;
    var at=vec2f(0.);var color=vec4f(0.);var mask=0.;
    var w=vec3f(1.-bary.x-bary.y,bary);
    for(var k=0u;k<3u;k++){
        let b=a+k*PT_VERTEX;
        at+=w[k]*vec2f(bitcast<f32>(pt_mesh[b+1u]),bitcast<f32>(pt_mesh[b+2u]));
        color+=w[k]*vec4f(unpack2x16float(pt_mesh[b+3u]),unpack2x16float(pt_mesh[b+4u]));
        mask+=w[k]*unpack2x16float(pt_mesh[b+5u]).x;
    }
    let kind=row.props.z;
    // Shapes fade into each other where detail changes.
    if row.field==5u{
        // One face of a liquid. What the light loses inside, its volume takes.
        let c=abs(dot(normalize(cross(e1,e2)+vec3f(1e-20)),d));
        let f0=sq((at.x-1.)/(at.x+1.));
        return vec3f((1.-sat(color.a))*(1.-f0)*(1.-pow(1.-c,5.)));
    }
    if row.field!=0u{return vec3f(1.-sat(color.a));}
    if !row.model{
        if kind<29u||kind>=64u{return vec3f(0.);}
        let slot=fixed_layer(kind);
        let config=surfaces.layer[slot];
        if (u32(config.z)&1u)==0u{return vec3f(0.);}
        let lod=max(config.y,log2(max(.001,cone*config.w))-.36);
        let seen=card_alpha(surface_color(slot,at,lod).a,at,vec2f(mask,color.a));
        return vec3f(select(0.,1.,seen<threshold(slot,cone)));
    }
    let coverage=model_alpha(kind,at,vec2f(cone,0.),vec2f(0.,cone))*mask;
    // A strand covers the share of its ribbon that the hair fills.
    if row.dye.w<0.{return vec3f(1.-sat(coverage));}
    if coverage<row.dye.w{return vec3f(1.);}
    var opacity=sat(color.a*select(1.,coverage,row.data.y>.5));
    /*PT_CUSTOM_OPEN*/
    if glass&&(flags&PT_GLASS)!=0u{
        let layer=coating(row.props.w);
        let c=max(abs(dot(normalize(cross(e1,e2)+vec3f(1e-20)),d)),.05);
        var tone=color.rgb;
        if kind<MODEL_LAYER_END&&loaded(kind-64u){tone*=baked(kind-64u,at,cone).base;}
        // Each face of a solid takes half of what its thickness absorbs, and
        // the way in alone what the glass holds back.
        let solid=(flags&PT_SOLID)!=0u;
        let into=(dot(cross(e1,e2),d)<0.)!=((flags&PT_FLIP)!=0u);
        var across=pt_glass_slant(c,layer.reflectance);
        if solid{across=select(.5,.5*across,at_tri.c.w>0.);}
        let kept=pow(clamp(tone,vec3f(.05),vec3f(.995)),vec3f(pt_glass_depth(layer.weight)*across));
        let fresnel=layer.reflectance+(1.-layer.reflectance)*pow(1.-c,5.);
        let clear=select(layer.weight,1.,solid&&!into);
        return mix(vec3f(1.),kept*clear*(1.-fresnel)/select(1.+fresnel,1.,solid),opacity);
    }
    return vec3f(1.-opacity);
}
// One pixel along x and along y at the last point: for path_tracer/slopes.rs.
var<private> pt_step_x:vec4f;var<private> pt_step_y:vec4f;var<private> pt_step_uv:vec4f;
fn pt_point(tri:PathTriangle,t:f32,bary:vec2f,d:vec3f,width:f32,before:f32)->PathPoint{
    let id=bitcast<u32>(tri.a.w);
    var out:PathPoint;
    out.flags=bitcast<u32>(tri.b.w);
    out.pane=tri.c.w;
    let row=pt_placement(id);
    out.model=row.model;out.field=row.field;out.finish=row.finish;
    let skin=(out.flags&PT_SKIN)!=0u;
    let a=pt_corner(id,0u,skin);let b=pt_corner(id,1u,skin);let c=pt_corner(id,2u,skin);
    let w=vec3f(1.-bary.x-bary.y,bary);
    let e1=tri.b.xyz;let e2=tri.c.xyz;
    let wide=cross(e1,e2);
    let area2=max(dot(wide,wide),1e-30);
    var g=wide*inverseSqrt(area2);
    out.p=tri.a.xyz+e1*w.y+e2*w.z;
    var n=a.n*w.x+b.n*w.y+c.n*w.z;
    // A closed solid knows its outside from its volume.
    if (out.flags&PT_SOLID)!=0u{out.front=dot(select(g,-g,(out.flags&PT_FLIP)!=0u),d)<0.;}
    else{out.front=dot(select(g,-g,dot(g,n)<0.),d)<0.;}
    g=select(g,-g,dot(g,d)>0.);
    out.wound=(dot(wide,d)<0.)!=((out.flags&PT_MIRROR)!=0u);
    out.g=g;
    // Seen from behind, a sheet turns its normal over. Leaves and grass have
    // normals that do not follow the face: the material code settles those.
    var turn=1.;
    if (out.flags&PT_LEAF)==0u&&dot(n,g)<0.{turn=-1.;}
    n*=turn;
    out.turn=turn;
    var v:Varying;
    v.pos=vec4f(0.,0.,0.,1./max(before+t,1e-4));
    v.p=out.p;
    v.n=n;
    v.albedo=a.albedo*w.x+b.albedo*w.y+c.albedo*w.z;
    v.uv=a.uv*w.x+b.uv*w.y+c.uv*w.z;
    v.props=row.props;v.dye=row.dye;v.data=row.data;v.slab=row.slab;v.custom_mat=row.custom;
    v.old=vec4f(0.,0.,0.,1.);
    v.vertex_mask=a.mask*w.x+b.mask*w.y+c.mask*w.z;
    v.blend_v=a.blend*w.x+b.blend*w.y+c.blend*w.z;
    if skin{v.flow=vec3f(a.flow.x*w.x+b.flow.x*w.y+c.flow.x*w.z,a.flow.yz);}
    else{v.flow=a.flow*w.x+b.flow*w.y+c.flow*w.z;}
    v.tangent=vec4f(a.tangent.xyz*w.x+b.tangent.xyz*w.y+c.tangent.xyz*w.z,a.tangent.w);
    v.local_p=out.p;v.local_n=n;
    out.v=v;
    // One pixel's footprint on the surface, wound as the raster's dpdx and
    // dpdy are: longer along the view where the surface tilts away.
    let cosine=max(abs(dot(g,d)),.0625);
    let flat=d-g*dot(g,d);
    var t1=normalize(flat+vec3f(1e-20));
    if dot(flat,flat)<1e-10{t1=pt_basis(g)[0];}
    let t2=cross(g,t1);
    out.dx=t2*width;
    out.dy=t1*(width/cosine);
    let inv=1./area2;
    let xa=vec2f(dot(cross(out.dx,e2),wide),dot(cross(e1,out.dx),wide))*inv;
    let ya=vec2f(dot(cross(out.dy,e2),wide),dot(cross(e1,out.dy),wide))*inv;
    out.ds=(b.uv-a.uv)*xa.x+(c.uv-a.uv)*xa.y;
    out.dt=(b.uv-a.uv)*ya.x+(c.uv-a.uv)*ya.y;
    out.ldx=out.dx;out.ldy=out.dy;
    if pt.places.x!=pt.sample.w*PT_TRIANGLE{
        let la=pt_own(id,0u);let lb=pt_own(id,1u);let lc=pt_own(id,2u);
        out.v.local_p=la.p*w.x+lb.p*w.y+lc.p*w.z;
        out.v.local_n=la.n*w.x+lb.n*w.y+lc.n*w.z;
        out.ldx=(lb.p-la.p)*xa.x+(lc.p-la.p)*xa.y;
        out.ldy=(lb.p-la.p)*ya.x+(lc.p-la.p)*ya.y;
    }
    pt_step_x=vec4f(out.dx,0.);pt_step_y=vec4f(out.dy,0.);pt_step_uv=vec4f(out.ds,out.dt);
    out.bx=((b.n-a.n)*xa.x+(c.n-a.n)*xa.y)*turn;
    out.by=((b.n-a.n)*ya.x+(c.n-a.n)*ya.y)*turn;
    // Where smooth normals bulge out of a flat triangle, start rays on the
    // bulge, or its facets show at the edge of light (Hanika 2021).
    if (out.flags&PT_LEAF)==0u{
        let qa=out.p-tri.a.xyz;let qb=qa-e1;let qc=qa-e2;
        let na=a.n*turn;let nb=b.n*turn;let nc=c.n*turn;
        out.lift=-(na*min(0.,dot(qa,na))*w.x+nb*min(0.,dot(qb,nb))*w.y+nc*min(0.,dot(qc,nc))*w.z);
    }
    return out;
}
fn pt_glow(q:PathPoint,s:SurfaceState,first:bool)->vec3f{
    var glow=vec3f(0.);
    let v=q.v;
    if q.model{
        let slot=v.props.w&255u;
        // A baked lightmap is light that the paths find for themselves.
        let lightmap=slot<MATERIAL_COUNT&&surfaces.layer[slot].x>0.&&(u32(surfaces.layer[slot].z)&128u)!=0u;
        if slot<RTT_FIRST&&!lightmap{
            glow=v.dye.xyz;
            if slot<MATERIAL_COUNT&&surfaces.layer[slot].x>0.{
                glow*=baked(slot,v.uv,max(length(q.ds),length(q.dt))).base;
            }
        }
        /*PT_PICTURE*/
    }
    if s.kind==15u{
        var power=1.;
        if v.props.w!=0u{
            power=0.;
            if v.props.w<=f.counts.z{power=sat(lights[v.props.w-1u].color_watts.w);}
        }
        glow=s.base*3.61*power;
    }
    glow+=s.painted_glow+s.custom_emission;
    if s.body&&first{
        // The rim the legacy cast wears so it reads from afar.
        let rim=sq(1.-sat(dot(s.n,s.V)));
        glow+=s.base*.049+v.dye.rgb*(.014+v.data.z*rim*.327*smoothstep(5.,14.,s.dist));
        glow+=v.data.w*(.1+.9*rim)*vec3f(.088,.043,.014);
    }
    return glow;
}
fn pt_energy(c:f32,alpha:f32)->vec2f{
    let q=clamp(vec2f(c,sqrt(alpha)),vec2f(0.),vec2f(1.))*15.;
    let i=vec2u(min(floor(q),vec2f(14.)));
    let t=q-vec2f(i);
    var e:array<vec2f,4>;
    for(var k=0u;k<4u;k++){
        let j=(i.y+(k>>1u))*16u+i.x+(k&1u);
        let row=pt.energy[j>>1u];
        e[k]=select(row.xy,row.zw,(j&1u)!=0u);
    }
    return mix(mix(e[0],e[1],t.x),mix(e[2],e[3],t.x),t.y);
}
// Streamed ground, and the shapes and plants on it. Match shade() in
// far_field.wgsl, whose shadows and closed corners the paths find themselves.
fn pt_field_surface(q:PathPoint,d:vec3f,inside:bool)->PathSurface{
    var s:PathSurface;
    let v=q.v;
    // As it was stored; it turns to the ray's side below.
    var n=normalize(v.n*q.turn+vec3f(0.,1e-20,0.));
    var base=v.albedo.rgb;
    var rough=clamp(q.finish.x,.05,1.);
    let metal=q.finish.y;
    if q.field==5u{rough=clamp(v.uv.y,.02,1.);}
    if q.field==1u{
        let m=far_ground(v.p.xz+pt.world.xz,v.p.y+pt.world.y,v.vertex_mask,distance(f.eye.xyz,v.p),n,base);
        n=m.n;base=m.albedo;rough=m.roughness;
    }else if q.field==4u{
        let tip=sat(v.vertex_mask);
        base*=mix(.74,1.12,tip);
        rough=.84;
        s.leaf=true;
        s.back=base*(.28*(.4+.6*tip));
        if dot(n,-d)<0.{n=-n;}
    }else if q.field==3u{rough=max(rough,.76);}
    base=clamp(base,vec3f(0.),vec3f(1.));
    n*=select(q.turn,1.,s.leaf);
    pt_material=PathMaterial(base,vec3f(rough,metal,1.),n);
    s.v=-d;s.g=q.g;s.p=q.p;
    if q.field==1u&&v.blend_v>.001{
        // A skirt fills the step between two details of the ground. It takes
        // the light of the edge that it hangs from, or a dark line would show.
        s.p.y+=v.blend_v;s.g=vec3f(0.,1.,0.);
    }else if !s.leaf&&dot(n,q.g)<.01{n=normalize(n+q.g*(.01-dot(n,q.g)));}
    let c=dot(n,s.v);
    if c<.02{n=normalize(n+s.v*(.02-c));}
    s.n=n;s.macro_n=n;s.coat_n=n;s.coat_tint=vec3f(1.);
    let alpha=clamp(rough*rough,.0016,1.);
    s.a=vec2f(alpha);s.broad=alpha;s.tight=1.;s.gloss=1.;
    s.diffuse=base*(1.-metal);
    s.f0=mix(vec3f(.04),base,metal);
    let sum=max(vec3f(1.),s.diffuse+s.back);
    s.diffuse/=sum;s.back/=sum;
    if q.field==5u{
        // As a glass solid with the matte part laid over it, and clear inside.
        let cover=sat(v.albedo.a);
        s.f0=vec3f(sq((v.uv.x-1.)/(v.uv.x+1.)));
        s.diffuse=base*cover;
        s.glass=1.-cover;s.glass_f0=s.f0.x;s.blur=clamp(rough*rough,.0004,1.);
        s.tint=vec3f(1.);s.extent=1.;s.solid=true;
        s.inside=!q.front&&inside;
        s.past=!q.front&&!inside;
    }
    if q.field!=1u&&q.field!=5u{s.glow=max(base,vec3f(.15))*v.blend_v;}
    s.e=pt_energy(max(dot(s.n,s.v),1e-4),alpha);
    return s;
}
// The surface at a hit. `first` is what the camera sees, and `inside` says
// the ray travels in a glass solid. The rules follow main.wgsl's
// finish_surface_lighting(), as lobes instead of lit colours.
fn pt_surface(q:PathPoint,d:vec3f,first:bool,inside:bool)->PathSurface{
    if q.field!=0u{return pt_field_surface(q,d,inside);}
    var s:PathSurface;
    pt_eye=vec4f(-d,1./q.v.pos.w);
    let m=eval_surface_material(q.v,q.model,true,true,q.dx,q.dy,q.ds,q.dt,q.bx,q.by,q.ldx,q.ldy);
    if pt.places.w!=0u{pt_material=PathMaterial(m.base,vec3f(m.rough,m.metal,m.ao),m.n);}
    s.v=-d;s.g=q.g;s.p=q.p;
    s.leaf=m.canopy||m.organic||m.cloth||m.kind==11u;
    s.glow=pt_glow(q,m,first);
    let family=m.layer.family;
    var n=m.n;
    if !s.leaf&&family!=4u{
        // Relief can lean behind the face or away from the viewer.
        if dot(n,q.g)<.01{n=normalize(n+q.g*(.01-dot(n,q.g)));}
        let c=dot(n,s.v);
        if c<.02{n=normalize(n+s.v*(.02-c));}
    }
    s.n=n;s.macro_n=m.macro_n;
    if dot(s.macro_n,q.g)<.01{s.macro_n=n;}
    let base=clamp(m.base,vec3f(0.),vec3f(1.));
    let alpha=clamp(m.rough*m.rough+m.relief,.0016,1.);
    // As in main.wgsl: a conductor keeps no matte light, another metal some.
    let conducts=q.model&&family==0u&&m.layer.weight>0.;
    s.diffuse=base*(1.-m.metal*select(.698,1.,conducts));
    s.f0=mix(vec3f(.039+.039*m.wetness),base,m.metal);
    if family==2u||family==3u||family==4u{s.f0=mix(s.f0,vec3f(m.layer.reflectance),m.layer.weight);}
    s.gloss=select(1.,.244+m.wetness*.648,m.kind==1u||m.organic);
    s.a=vec2f(alpha);s.broad=alpha;s.tight=1.;
    if m.detail.axis.w>0.{
        s.a.x=mix(alpha,1.,sq(m.detail.axis.w));
        s.along=m.detail.axis.xyz;
    }
    if m.canopy{s.back=s.diffuse*vec3f(.52,.56,.43);}
    else if s.leaf{s.back=s.diffuse*.29;}
    if (m.canopy||m.cloth)&&dot(s.n,s.v)<0.{s.n=-s.n;}
    // A sheet cannot send on more than it receives.
    let sum=max(vec3f(1.),s.diffuse+s.back);
    s.diffuse/=sum;s.back/=sum;
    if family==5u{
        let edge=.12+.31*m.layer.rough;
        s.diffuse=min(vec3f(1.),s.diffuse+m.layer.weight*sqrt(base)*pow(1.-sat(dot(s.n,s.v)),3.)*edge);
        s.gloss*=1.-.5*m.layer.weight;
    }
    if family==3u{
        s.flesh=true;
        s.a=vec2f(clamp(sq(.75*m.rough)+m.relief,.0016,1.));
        s.broad=clamp(sq(1.3*m.rough)+m.relief,.0016,1.);
        s.tight=.85;
        s.gloss*=m.cavity*m.layer.rough;
        s.scatter=SKIN_SHAPE*(max(1.,round(m.layer.weight*m.skin_reach*7.))/7.);
    }
    if family==4u&&m.layer.weight>0.{
        s.hair=m.layer.weight;
        s.pigment=base;s.fibre_f0=m.layer.reflectance;s.fibre_rough=m.layer.rough;
        s.strand=fibre_axis(s.n,m.gn,q.v.flow,q.dx,q.dy,q.ds,q.dt);
        let dense=sat((m.veil-q.v.dye.w)/max(.02,min(q.v.dye.w,1.-q.v.dye.w)));
        s.thin=sat(.2+.8*max(1.-dense*dense*(3.-2.*dense),sq(1.-sat(dot(m.gn,s.v)))));
        if q.v.dye.w<0.{s.thin=.55;}
    }
    if family==2u&&m.layer.weight>0.{
        s.glass=m.layer.weight;s.glass_f0=m.layer.reflectance;
        s.depth=pt_glass_depth(s.glass);
        // main.wgsl blurs what shows through by the layer's own roughness: dirt
        // and wear in the texture dull the reflection alone.
        s.blur=clamp(sq(m.layer.rough),.0016,1.);
        // As in main.wgsl, where the pane's alpha scales what it adds: glass
        // that is only part clear keeps little matte light.
        s.diffuse*=(1.-s.glass)*(1.-.86*s.glass);
        s.glow*=pane_alpha(m.layer,abs(dot(s.g,s.v)));
        s.tint=clamp(base,vec3f(.05),vec3f(.995));
        s.solid=(q.flags&PT_SOLID)!=0u;
        s.inside=s.solid&&!q.front&&inside;
        // The far face of glass that the ray never went into: it came in where
        // a frame hides the edge of a pane.
        s.past=s.solid&&!q.front&&!inside;
        s.extent=select(max(4.*(q.v.data.y-select(0.,1.,q.v.data.y>.5)),.001),q.pane,q.pane>0.);
    }
    s.coat_tint=vec3f(1.);s.coat_n=s.n;
    if q.model{
        let weight=f32(q.v.slab.y&255u)*(1./255.);
        if weight>0.{s.fuzz=vec4f(unpack_slab_rgb5(q.v.slab.w>>17u)*weight,f32((q.v.slab.y>>8u)&255u)*(1./255.));}
        if m.detail.cornea>0.{
            s.coat=vec3f(m.detail.cornea,.0016,m.layer.reflectance);
            s.coat_n=m.gn;
            s.gloss*=1.-m.detail.iris;
        }else if (q.v.slab.x&255u)>0u{
            let ior=1.+1.5*f32((q.v.slab.x>>16u)&255u)*(1./255.);
            s.coat=vec3f(f32(q.v.slab.x&255u)*(1./255.),clamp(sq(f32((q.v.slab.x>>8u)&255u)*(1./255.)),.0016,1.),sq((ior-1.)/(ior+1.)));
            s.coat_tint=unpack_slab_rgb5(q.v.slab.y>>16u);
            s.coat_n=normalize(mix(m.gn,s.n,f32(q.v.slab.x>>24u)*(1./255.))+vec3f(1e-20));
        }else if family==1u{
            s.coat=vec3f(m.layer.weight,clamp(sq(m.layer.rough),.0016,1.),m.layer.reflectance);
        }
        // A project's own material may set either layer itself.
        if m.custom_sheen.x>=0.{
            s.fuzz=vec4f(select(vec3f(1.),unpack_slab_rgb5(q.v.slab.w>>17u),weight>0.)*m.custom_sheen.x,select(.5,s.fuzz.w,weight>0.));
        }
        if m.custom_sheen.y>=0.{s.fuzz.w=m.custom_sheen.y;}
        if m.custom_coat.x>=0.{
            s.coat=vec3f(m.custom_coat.x,select(.0324,s.coat.y,s.coat.x>0.),select(.04,s.coat.z,s.coat.x>0.));
        }
        if m.custom_coat.y>=0.{s.coat.y=clamp(sq(m.custom_coat.y),.0016,1.);}
        if s.coat.x>0.{
            if dot(s.coat_n,q.g)<0.{s.coat_n=-s.coat_n;}
            let c=dot(s.coat_n,s.v);
            if c<.02{s.coat_n=normalize(s.coat_n+s.v*(.02-c));}
        }
    }
    if m.unlit{
        // It glows as it is and answers no light.
        s.diffuse=vec3f(0.);s.back=vec3f(0.);s.f0=vec3f(0.);s.gloss=0.;s.coat=vec3f(0.);s.fuzz=vec4f(0.);
    }
    s.e=pt_energy(max(dot(s.n,s.v),1e-4),sqrt(s.a.x*s.a.y));
    if m.metal>0.&&!conducts{
        // The matte light under a surface is what its reflection leaves, in
        // each colour. A metal reflects its own colour, so that would tint
        // its matte light with the opposite one: here it stays as the game
        // has it, up to where the two would add light.
        let left=max(vec3f(0.),1.-pt_reflectance(s.f0,s.e)*s.gloss);
        s.diffuse=mix(s.diffuse,min(s.diffuse,left)/max(left,vec3f(1e-4)),m.metal);
    }
    return s;
}
