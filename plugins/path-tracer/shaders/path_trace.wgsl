// The path tracer's paths. Linked after main.wgsl and path_surface.wgsl,
// which reads the materials; nothing here knows how a surface was authored.
// path_tracer.rs builds the hierarchy over the triangles that
// path_capture.wgsl wrote and runs one sample a pixel per dispatch. Water
// comes from path_dry.wgsl, which has none yet, mist from path_media.wgsl, and
// the smoke and fire of plugins from path_volumes.wgsl.
//
// Estimator: unidirectional paths that ask the sun and one lamp at every
// surface, combined with the directions the surface samples by the balance
// heuristic (Veach 1997). GGX visible normals after Heitz 2018, light
// between a rough surface's facets after Turquin 2019, skin after
// Christensen and Burley 2015 with the probe rays of King et al. 2013.
// See docs/path-tracer.md.

struct PathNode{a:vec4f,b:vec4f,c:vec4f,d:vec4f} // child boxes; w: first, count
@group(1) @binding(0) var<storage,read> pt_nodes:array<PathNode>;
// Sum of the samples, and of their squared brightness.
@group(1) @binding(3) var<storage,read_write> pt_sums:array<vec4f>;
const PT_LAMPS_SHOW:u32=1u;
const PT_GUIDES:u32=4u; // keep what the noise filter needs
const PT_STILL:u32=2u; // take the frame's own jitter back out
const PT_PARTS:u32=8u; // keep the light in three parts beside the sum
const PT_TEMPORAL:u32=16u; // emit full-precision SVGF G-buffer & motion AOVs
const PT_FAR=1e6;

// Random numbers: Owen-scrambled Sobol pairs, a new scramble for every pixel
// and every pair along a path (Burley 2020).
var<private> pt_seed:u32;
var<private> pt_pair:u32;
fn pt_hash(x:u32)->u32{
    let v=x*747796405u+2891336453u;
    let w=((v>>((v>>28u)+4u))^v)*277803737u;
    return (w>>22u)^w;
}
fn pt_scramble(value:u32,seed:u32)->u32{
    var x=reverseBits(value);
    x+=seed;
    x^=x*0x6c50b47cu;
    x^=x*0xb82f1e52u;
    x^=x*0xc7afe638u;
    x^=x*0x8d22f6e6u;
    return reverseBits(x);
}
fn pt_random()->vec2f{
    pt_pair+=1u;
    let key=pt_hash(pt_seed^pt_hash(pt_pair));
    let i=pt_scramble(pt.sample.x,key);
    var y=0u;
    var v=0x80000000u;
    for(var k=i;k!=0u;k>>=1u){
        if (k&1u)!=0u{y^=v;}
        v^=v>>1u;
    }
    let x=pt_scramble(reverseBits(i),pt_hash(key^0x51633e2du));
    let z=pt_scramble(y,pt_hash(key^0x68bc21ebu));
    return min(vec2f(vec2u(x>>8u,z>>8u))*(1./16777216.),vec2f(.99999994));
}
// Any-hit choices use a plain stream: how many a ray makes is not fixed.
var<private> pt_stream:u32;
fn pt_coin()->f32{
    // A view shows what covers at least half.
    if pt.places.w!=0u{return .5;}
    pt_stream=pt_hash(pt_stream);
    return f32(pt_stream>>8u)*(1./16777216.);
}
fn pt_finite(c:vec3f)->vec3f{
    // A sample that came out infinite or not a number counts as dark.
    return select(vec3f(0.),c,abs(c)<vec3f(1e18));
}

// ---- Rays ----
struct PathHit{t:f32,index:u32,bary:vec2f}
fn pt_box(lo:vec3f,hi:vec3f,o:vec3f,inv:vec3f,far:f32)->f32{
    let a=(lo-o)*inv;let b=(hi-o)*inv;
    let l=min(a,b);let u=max(a,b);
    let near=max(max(l.x,l.y),max(l.z,0.));
    let exit=min(min(u.x,u.y),min(u.z,far));
    // Widened for the rounding of the slab test.
    return select(PT_FAR*4.,near,near<=exit*1.0000004);
}
// Project onto the ray's dominant plane at a shared edge. Testing both
// triangles against the same endpoints avoids cracks from rounding two
// different barycentric coordinates. Permit just the roundoff of the
// products, including when the device fuses one of them with subtraction.
fn pt_edge(a:vec2f,b:vec2f)->f32{
    let xy=a.x*b.y;let yx=a.y*b.x;
    let v=xy-yx;
    return select(v,0.,abs(v)<=1.192093e-7*(abs(xy)+abs(yx)));
}
fn pt_triangle_boundary(tri:PathTriangle,o:vec3f,d:vec3f)->vec3f{
    let w=abs(d);
    let k=select(select(0u,1u,w.y>w.x),2u,w.z>max(w.x,w.y));
    let x=(k+1u)%3u;let y=(x+1u)%3u;
    let shear=vec2f(d[x],d[y])/d[k];
    let a=tri.a.xyz-o;let b=(tri.a.xyz+tri.b.xyz)-o;let c=(tri.a.xyz+tri.c.xyz)-o;
    let pa=vec2f(a[x],a[y])-shear*a[k];
    let pb=vec2f(b[x],b[y])-shear*b[k];
    let pc=vec2f(c[x],c[y])-shear*c[k];
    let edge=vec3f(pt_edge(pb,pc),pt_edge(pc,pa),pt_edge(pa,pb));
    let det=edge.x+edge.y+edge.z;
    if det==0.||(any(edge<vec3f(0.))&&any(edge>vec3f(0.))){return vec3f(-1.);}
    let bary=edge/det;
    return vec3f(dot(bary,vec3f(a[k],b[k],c[k]))/d[k],bary.yz);
}
// Moller and Trumbore 1997 with the edges stored. Returns t, u, v.
fn pt_cross(tri:PathTriangle,o:vec3f,d:vec3f)->vec3f{
    let e1=tri.b.xyz;let e2=tri.c.xyz;
    let q=cross(d,e2);
    let det=dot(e1,q);
    if abs(det)<1e-20{return vec3f(-1.);}
    let inv=1./det;
    let s=o-tri.a.xyz;
    let u=dot(s,q)*inv;
    if u < -.0001||u>1.0001{return vec3f(-1.);}
    let r=cross(s,e1);
    let v=dot(d,r)*inv;
    if v < -.0001||u+v>1.0001{return vec3f(-1.);}
    if u<0.||v<0.||u+v>1.{return pt_triangle_boundary(tri,o,d);}
    return vec3f(dot(e2,r)*inv,u,v);
}
// The nearest surface. Blended and cut-out surfaces are passed at random in
// proportion to what they let through, which averages to exact blending.
fn pt_closest(o:vec3f,d:vec3f,least:f32,range:f32,cone:vec2f)->PathHit{
    var hit=PathHit(range,0xffffffffu,vec2f(0.));
    let inv=1./select(vec3f(1e-20),d,abs(d)>vec3f(1e-20));
    var stack:array<u32,48>;
    var top=0u;
    var node=0u;
    loop{
        let n=pt_nodes[node];
        let ta=pt_box(n.a.xyz,n.b.xyz,o,inv,hit.t);
        let tb=pt_box(n.c.xyz,n.d.xyz,o,inv,hit.t);
        var next=0xffffffffu;
        let left=ta<=tb;
        for(var side=0u;side<2u;side++){
            let first=(side==0u)==left;
            if select(tb,ta,first)>=hit.t{continue;}
            let start=bitcast<u32>(select(n.c.w,n.a.w,first));
            let count=bitcast<u32>(select(n.d.w,n.b.w,first));
            if count==0u{
                if next==0xffffffffu{next=start;}
                else if top<48u{stack[top]=start;top+=1u;}
                continue;
            }
            for(var k=0u;k<count;k++){
                let tri=pt_tris[start+k];
                let h=pt_cross(tri,o,d);
                if h.x<=least||h.x>=hit.t{continue;}
                let flags=bitcast<u32>(tri.b.w);
                if (flags&PT_TEST)!=0u{
                    let open=pt_open(tri,h.yz,d,cone.x+cone.y*h.x,false).x;
                    if open>0.&&(open>=1.||pt_coin()<open){continue;}
                }
                hit=PathHit(h.x,start+k,h.yz);
            }
        }
        if next!=0xffffffffu{node=next;continue;}
        if top==0u{break;}
        top-=1u;
        node=stack[top];
    }
    return hit;
}
// The share of light that crosses from `o` to o + range d.
fn pt_visible(o:vec3f,d:vec3f,range:f32,cone:vec2f)->vec3f{
    var through=vec3f(1.);
    let inv=1./select(vec3f(1e-20),d,abs(d)>vec3f(1e-20));
    var stack:array<u32,48>;
    var top=0u;
    var node=0u;
    loop{
        let n=pt_nodes[node];
        var next=0xffffffffu;
        for(var side=0u;side<2u;side++){
            let first=side==0u;
            if pt_box(select(n.c.xyz,n.a.xyz,first),select(n.d.xyz,n.b.xyz,first),o,inv,range)>=range{continue;}
            let start=bitcast<u32>(select(n.c.w,n.a.w,first));
            let count=bitcast<u32>(select(n.d.w,n.b.w,first));
            if count==0u{
                if next==0xffffffffu{next=start;}
                else if top<48u{stack[top]=start;top+=1u;}
                continue;
            }
            for(var k=0u;k<count;k++){
                let tri=pt_tris[start+k];
                let flags=bitcast<u32>(tri.b.w);
                if (flags&PT_SHADE)==0u{continue;}
                let h=pt_cross(tri,o,d);
                if h.x<=0.||h.x>=range{continue;}
                if (flags&(PT_TEST|PT_GLASS|PT_TINTS))==0u{return vec3f(0.);}
                through*=pt_open(tri,h.yz,d,cone.x+cone.y*h.x,true);
                if pt_most(through)<1e-4{return vec3f(0.);}
            }
        }
        if next!=0xffffffffu{node=next;continue;}
        if top==0u{break;}
        top-=1u;
        node=stack[top];
    }
    return through;
}
// Light that arrives if nothing is in its way. A path notes what it wants to
// know as it goes, and one place answers: the shader compiler copies the
// whole search, project materials included, to every place that calls it.
struct PathAsk{p:vec3f,range:f32,d:vec3f,mist:u32,light:vec3f,cone:vec2f}
var<private> pt_asks:array<PathAsk,8>;
var<private> pt_asked_for:u32;
fn pt_ask(p:vec3f,d:vec3f,range:f32,cone:vec2f,mist:bool,light:vec3f){
    if pt_most(light)<=0.||pt_asked_for>=8u{return;}
    pt_asks[pt_asked_for]=PathAsk(p,range,d,u32(mist),light,cone);
    pt_asked_for+=1u;
}
fn pt_answers()->vec3f{
    var sum=vec3f(0.);
    for(var i=0u;i<pt_asked_for;i++){
        let a=pt_asks[i];
        // A lamp without shadows has no range: nothing can be in its way.
        if a.range<=0.{sum+=a.light;continue;}
        var seen=pt_visible(a.p,a.d,a.range,a.cone);
        if a.mist!=0u&&pt_most(seen)>0.{seen*=pt_mist_open(a.p,a.d,a.range);}
        if pt_most(seen)>0.{seen*=pt_plumes_open(a.p,a.d,a.range);}
        sum+=a.light*seen;
    }
    pt_asked_for=0u;
    return sum;
}

// ---- Sky ----
// `direct` is the picture's own background, with the drawn sun and moon.
// Light that arrives after a bounce has them apart: the sun is a light.
fn pt_sky(d:vec3f,direct:bool)->vec3f{
    if direct{
        if cloud_sky_coupled(){return cloud_sky_panorama(d);}
        return painted_sky(d);
    }
    if f.sky.x>1.5{return panorama_lookup(d,0.,1./f32(textureDimensions(sky_image,0).x))*f.sky.z;}
    return sky_light(d);
}
// Half the sun's width as a tangent. The real-time shadows use the same.
fn pt_sun_size()->f32{return clamp(f.soft.x,.0005,.2);}

// ---- How a surface answers one direction ----
// Light a lobe loses by leaving out its later bounces, given back in the
// lobe's own shape. `e` holds the reflectance for f0 = 1 and the share of it
// that Schlick's Fresnel adds at the edge.
fn pt_gain(f0:vec3f,e:vec2f)->vec3f{return 1.+f0*((1.-e.x)/max(e.x,.01));}
fn pt_reflectance(f0:vec3f,e:vec2f)->vec3f{
    return min(vec3f(1.),(f0*(e.x-e.y)+vec3f(e.y))*pt_gain(f0,e));
}
fn pt_schlick(f0:vec3f,c:f32)->vec3f{return f0+(1.-f0)*pow(1.-sat(c),5.);}
fn pt_lambda(w:vec3f,a:vec2f)->f32{
    return .5*(sqrt(1.+(sq(a.x*w.x)+sq(a.y*w.y))/max(sq(w.z),1e-12))-1.);
}
// GGX over (4 cos cos) times the cosine of the light, the density of
// drawing it from the visible normals, and the cosine at the facet.
fn pt_ggx(v:vec3f,l:vec3f,a:vec2f)->vec3f{
    if v.z<=0.||l.z<=0.{return vec3f(0.);}
    let h=normalize(v+l);
    let q=sq(h.x/a.x)+sq(h.y/a.y)+sq(h.z);
    let d=1./max(PI*a.x*a.y*q*q,1e-20);
    let lv=pt_lambda(v,a);
    return vec3f(d/(4.*v.z*(1.+lv+pt_lambda(l,a))),d/(4.*v.z*(1.+lv)),dot(v,h));
}
fn pt_visible_normal(v:vec3f,a:vec2f,u:vec2f)->vec3f{
    let s=normalize(vec3f(a*v.xy,v.z));
    let q=dot(s.xy,s.xy);
    let t1=select(vec3f(1.,0.,0.),vec3f(-s.y,s.x,0.)*inverseSqrt(max(q,1e-20)),q>1e-20);
    let t2=cross(s,t1);
    let r=sqrt(u.x);let phi=TAU*u.y;
    let x=r*cos(phi);
    let b=.5*(1.+s.z);
    let y=(1.-b)*sqrt(max(0.,1.-x*x))+b*r*sin(phi);
    let m=x*t1+y*t2+sqrt(max(0.,1.-x*x-y*y))*s;
    return normalize(vec3f(a*m.xy,max(1e-6,m.z)));
}
fn pt_lobe_frame(s:PathSurface)->mat3x3f{
    if dot(s.along,s.along)<.5{return pt_basis(s.n);}
    let t=normalize(s.along-s.n*dot(s.along,s.n)+vec3f(1e-12,0.,0.));
    return mat3x3f(t,cross(s.n,t),s.n);
}
fn pt_cosine(u:vec2f)->vec3f{
    let r=sqrt(u.x);let t=TAU*u.y;
    return vec3f(r*cos(t),r*sin(t),sqrt(max(0.,1.-u.x)));
}
// The chance that a ray at glass goes through instead of bouncing.
fn pt_passing(s:PathSurface)->f32{
    if s.glass<=0.{return 0.;}
    let e=luma(pt_reflectance(s.f0,s.e));
    return clamp(s.glass*(1.-e)/max(s.glass*(1.-e)+e+luma(s.diffuse),1e-4),.1,.95);
}
// Chances of drawing from each part: diffuse, the sheet's far side, the
// lobe, the coat.
fn pt_shares(s:PathSurface)->vec4f{
    let lobe=max(.05,luma(pt_reflectance(s.f0,s.e))*s.gloss);
    let w=vec4f(luma(s.diffuse)+luma(s.fuzz.rgb)*.5,luma(s.back),lobe,s.coat.x*max(.08,s.coat.z));
    return w/(w.x+w.y+w.z+w.w);
}
const PT_CONE=.22;
// Hair cards and strands: the engine's fibre lobes. Directions come half
// from the whole sphere and half from a wide band about the cone a fibre
// mirrors light into: inclination near minus the viewer's, any angle around.
fn pt_hair(s:PathSurface,l:vec3f)->vec4f{
    let facing=dot(s.n,l);
    let q=fibre(s.strand,s.v,l,s.pigment,s.fibre_f0,s.fibre_rough,s.thin);
    var c=s.pigment*(.31831*q.body*sat((facing+.35)/1.35));
    c+=q.front*fibre_side(facing)+q.through;
    c=mix(s.diffuse*(max(facing,0.)/PI),c,s.hair);
    let x=(dot(s.strand,l)-clamp(-dot(s.strand,s.v),-1.+PT_CONE,1.-PT_CONE))/PT_CONE;
    return vec4f(c,.5/(4.*PI)+select(0.,.5*(1.+cos(PI*x))*.5/(PT_CONE*TAU),abs(x)<1.));
}
// Reflected radiance per unit of arriving radiance, the light's cosine
// included, and the density pt_bounce() draws `l` with.
fn pt_response(s:PathSurface,l:vec3f)->vec4f{
    if s.hair>0.{return pt_hair(s,l);}
    let nl=dot(s.n,l);let nv=max(dot(s.n,s.v),1e-4);
    if !s.leaf&&(dot(s.g,l)<=0.||nl<=0.){return vec4f(0.);}
    let share=pt_shares(s)*(1.-pt_passing(s));
    let taken=1.-pt_reflectance(s.f0,s.e)*s.gloss;
    if nl<=0.{
        // The far side of a leaf or a sheet.
        return vec4f(s.back*taken*(-nl/PI),share.y*-nl/PI);
    }
    var c=s.diffuse*taken*(nl/PI);
    var pdf=share.x*nl/PI;
    let frame=pt_lobe_frame(s);
    let vl=s.v*frame;let ll=l*frame;
    let up=normalize(vec3f(vl.xy,max(vl.z,1e-4)));
    let g=pt_ggx(up,ll,s.a);
    let gain=pt_gain(s.f0,s.e);
    c+=pt_schlick(s.f0,g.z)*gain*(g.x*s.tight*s.gloss);
    pdf+=share.z*s.tight*g.y;
    if s.tight<1.{
        let b=pt_ggx(up,ll,vec2f(s.broad));
        c+=pt_schlick(s.f0,b.z)*gain*(b.x*(1.-s.tight)*s.gloss);
        pdf+=share.z*(1.-s.tight)*b.y;
    }
    if pt_most(s.fuzz.rgb)>0.{
        // The base keeps what the sheen leaves. charlie_brdf holds the cosine.
        c*=sat(1.-pt_most(s.fuzz.rgb)*sheen_albedo(nv,s.fuzz.a));
        c+=s.fuzz.rgb*charlie_brdf(s.n,s.v,l,s.fuzz.a);
    }
    if s.coat.x>0.{
        c*=pt_under_coat(s);
        let b=pt_basis(s.coat_n);
        let q=pt_ggx(s.v*b,l*b,vec2f(s.coat.y));
        c+=vec3f(s.coat.x*q.x*pt_schlick(vec3f(s.coat.z),q.z).x);
        pdf+=share.w*q.y;
    }
    return vec4f(c,pdf);
}
fn pt_under_coat(s:PathSurface)->vec3f{
    return (1.-s.coat.x*pt_schlick(vec3f(s.coat.z),dot(s.coat_n,s.v)).x)*mix(vec3f(1.),s.coat_tint,s.coat.x);
}
// kind 0 ends the path, 1 scatters, 2 goes straight on through a pane,
// 3 bends at a solid's face, 4 spreads through a rough pane.
struct PathStep{d:vec3f,weight:vec3f,pdf:f32,kind:u32}
// Reflectance of a clean boundary. `eta` is the far index over the near one.
fn pt_boundary(c:f32,eta:f32)->f32{
    let g=eta*eta-1.+c*c;
    if g<=0.{return 1.;}
    let r=sqrt(g);
    let a=(r-c)/(r+c);
    let b=(c*(r+c)-1.)/(c*(r-c)+1.);
    return .5*a*a*(1.+b*b);
}
// Where a smooth normal would send a ray back out of the face that it goes
// through, the face's own normal bends it, or thin liquid would lose light.
fn pt_through(s:PathSurface,eta:f32)->vec3f{
    let l=refract(-s.v,s.g,eta);
    return select(-s.v,l,dot(l,l)>.5);
}
fn pt_bounce(s:PathSurface)->PathStep{
    let none=PathStep(vec3f(0.),vec3f(0.),0.,0u);
    let pick=pt_random();
    let u=pt_random();
    if s.hair>0.{
        var l:vec3f;
        if pick.x<.5{
            let z=1.-2.*u.x;let r=sqrt(max(0.,1.-z*z));
            l=vec3f(r*cos(TAU*u.y),r*sin(TAU*u.y),z);
        }else{
            // Invert the raised cosine's integral by bisection.
            var lo=-1.;var hi=1.;
            for(var i=0;i<14;i++){
                let x=.5*(lo+hi);
                if .5*(1.+x)+sin(PI*x)*(.5/PI)<u.x{lo=x;}else{hi=x;}
            }
            let z=clamp(-dot(s.strand,s.v),-1.+PT_CONE,1.-PT_CONE)+PT_CONE*.5*(lo+hi);
            let r=sqrt(max(0.,1.-z*z));
            l=pt_basis(s.strand)*vec3f(r*cos(TAU*u.y),r*sin(TAU*u.y),z);
        }
        let r=pt_hair(s,l);
        return PathStep(l,r.rgb/r.w,r.w,1u);
    }
    let frame=pt_lobe_frame(s);
    let vl=s.v*frame;
    let up=normalize(vec3f(vl.xy,max(vl.z,1e-4)));
    let root=sqrt(s.glass_f0);
    let ior=(1.+root)/max(.01,1.-root);
    if s.past{return PathStep(-s.v,vec3f(1.),0.,2u);}
    if s.inside{
        // Leaving a solid from within: all of it is the glass boundary.
        let h=frame*pt_visible_normal(up,vec2f(s.blur),u);
        var l=refract(-s.v,h,ior);
        if dot(l,l)<.5||pick.x<pt_boundary(max(dot(s.v,h),1e-4),1./ior){
            var back=reflect(-s.v,h);
            if dot(back,s.g)<=0.{back=reflect(-s.v,s.g);}
            return PathStep(back,vec3f(1.),0.,3u);
        }
        if dot(l,s.g)>=0.{l=pt_through(s,ior);}
        return PathStep(normalize(l),vec3f(1.),0.,3u);
    }
    let passing=pt_passing(s);
    if pick.x<passing{
        let h=frame*pt_visible_normal(up,vec2f(s.blur),u);
        let c=max(dot(s.v,h),1e-4);
        let one=1.-pt_boundary(c,ior);
        if s.solid{
            var l=refract(-s.v,h,1./ior);
            if dot(l,l)<.5||dot(l,s.g)>=0.{l=pt_through(s,1./ior);}
            return PathStep(normalize(l),vec3f(s.glass*one/passing),0.,3u);
        }
        // A thin pane: both faces reflect and the picture stays in place.
        // A rough one bends the ray at each face, in and out again.
        let kept=pow(s.tint,vec3f(s.depth*glass_slant(c,s.glass_f0)))*(s.glass*one/((2.-one)*passing));
        if s.blur<=.0017{return PathStep(-s.v,kept,0.,2u);}
        let into=refract(-s.v,h,1./ior);
        let wl=-into*frame;
        let far=frame*pt_visible_normal(normalize(vec3f(wl.xy,max(wl.z,1e-4))),vec2f(s.blur),pt_random());
        var l=refract(into,far,ior);
        if dot(l,l)<.5{l=-s.v;}
        if dot(l,s.g)>=0.{return none;}
        return PathStep(l,kept,0.,4u);
    }
    let at=(pick.x-passing)/(1.-passing);
    let share=pt_shares(s);
    var l:vec3f;
    if at<share.x{l=pt_basis(s.n)*pt_cosine(u);}
    else if at<share.x+share.y{l=pt_basis(-s.n)*pt_cosine(u);}
    else if at<share.x+share.y+share.z{
        l=reflect(-s.v,frame*pt_visible_normal(up,select(s.a,vec2f(s.broad),pick.y>=s.tight),u));
    }else{
        let b=pt_basis(s.coat_n);
        let w=s.v*b;
        l=reflect(-s.v,b*pt_visible_normal(normalize(vec3f(w.xy,max(w.z,1e-4))),vec2f(s.coat.y),u));
    }
    let r=pt_response(s,l);
    if r.w<=0.{return none;}
    return PathStep(l,r.rgb/r.w,r.w,1u);
}

// ---- Lamps ----
fn pt_lamp_shape(light:OESceneLamp)->u32{return select(0u,lamp_kind(light),(f.shading.x&AREA_BIT)!=0u);}
fn pt_lamp_half(light:OESceneLamp)->vec2f{return max(vec2f(light.direction.w,light.cone.w),vec2f(1e-3));}
// The shadow maps start this far from a lamp, so that the fitting around it
// does not hide it. Match shadows::near_plane.
fn pt_lamp_near(light:OESceneLamp)->f32{return clamp(light.pos_radius.w*.0007,.012,.055);}
// How much a lamp could matter at `p`: the odds of asking it. Any positive
// value keeps the picture unbiased.
fn pt_lamp_weight(i:u32,p:vec3f)->f32{
    let light=lights[i];
    let d=light.pos_radius.xyz-p;let dd=dot(d,d);
    if light.color_watts.w<=0.||dd>=sq(light.pos_radius.w){return 0.;}
    let kind=pt_lamp_shape(light);
    if kind==1u&&dot(d,light.direction.xyz)>=0.{return 0.;}
    if (kind==0u||kind==3u)&&light.cone.x>0.&&dot(-d,light.direction.xyz)<=light.direction.w*sqrt(dd){return 0.;}
    return luma(light.color_watts.xyz)*light.color_watts.w*sq(1.-dd/sq(light.pos_radius.w))/max(dd,.125);
}
// Radiance leaving a lamp's own shape toward `p` against `wi`, and the
// density of drawing that direction. The shapes and falloff are those of
// reference.wgsl, which stand for what the real-time lamps integrate.
fn pt_lamp_radiance(light:OESceneLamp,kind:u32,p:vec3f,wi:vec3f,r2:f32)->vec4f{
    let d=light.pos_radius.xyz-p;let dd=dot(d,d);
    let power=light.color_watts.w*light.color_watts.xyz*sq(sat(1.-dd/sq(light.pos_radius.w)));
    let size=pt_lamp_half(light);
    if kind==1u{
        let down=dot(-wi,light.direction.xyz);
        if down<=0.{return vec4f(0.);}
        return vec4f(power/(size.x*size.y),r2/(4.*size.x*size.y*down));
    }
    if kind==2u{
        let area=4.*size.x*size.y*sqrt(max(1e-4,1.-sq(dot(wi,light.direction.xyz))));
        return vec4f(power/area,max(r2,sq(size.y))/area);
    }
    var beam=1.;
    if light.cone.x>0.{
        let cosine=dot(-d*inverseSqrt(max(dd,1e-12)),light.direction.xyz);
        beam=select(smoothstep(light.direction.w,light.cone.x,cosine),0.,cosine<=light.direction.w);
    }
    let edge=sqrt(max(0.,1.-sq(size.y)/dd));
    return vec4f(power*beam*lamp_profile(light,wi)/(PI*sq(size.y)),1./max(TAU*(1.-edge),1e-9));
}
struct PathLamp{e:vec3f,wi:vec3f,dist:f32,pdf:f32,haze:f32} // radiance over density; density 0 where only asking finds it; light it gives the air
fn pt_ask_lamp(p:vec3f)->PathLamp{
    var none:PathLamp;
    if f.counts.z==0u{return none;}
    let list=lamp_list(p);
    var total=0.;
    for(var i=0u;i<list.count;i++){total+=pt_lamp_weight(lamp_at(list,i),p);}
    let pick=pt_random();let q=pt_random();
    if total<=0.{return none;}
    var left=pick.x*total;
    var index=0u;var chosen=0.;
    for(var i=0u;i<list.count;i++){
        let k=lamp_at(list,i);
        let w=pt_lamp_weight(k,p);
        if w<=0.{continue;}
        index=k;chosen=w;
        if left<w{break;}
        left-=w;
    }
    return pt_from_lamp(index,chosen/total,p,q);
}
// The light of one lamp, chosen with probability `odds`.
fn pt_from_lamp(index:u32,odds:f32,p:vec3f,q:vec2f)->PathLamp{
    var none:PathLamp;
    let light=lights[index];
    let kind=pt_lamp_shape(light);
    let centre=light.pos_radius.xyz;
    let c=centre-p;
    let dd=dot(c,c);
    let size=pt_lamp_half(light);
    var at=centre;
    if kind==1u{
        let a=lamp_area(light);
        at+=a.x*(size.x*(2.*q.x-1.))+a.y*(size.y*(2.*q.y-1.));
    }else if kind==2u{
        let a=light.direction.xyz;
        let side=normalize(cross(a,c)+vec3f(1e-12,0.,0.));
        at+=a*(size.x*(2.*q.x-1.))+side*(size.y*(2.*q.y-1.));
    }else if kind==3u{
        if dd<=sq(size.y)*1.0001{return none;}
        let cz=1.-q.x*(1.-sqrt(max(0.,1.-sq(size.y)/dd)));
        let sz=sqrt(max(0.,1.-cz*cz));
        let wi=pt_basis(c*inverseSqrt(dd))*vec3f(sz*cos(TAU*q.y),sz*sin(TAU*q.y),cz);
        let along=dot(wi,c);
        at=p+wi*(along-sqrt(max(0.,sq(size.y)-(dd-along*along))));
    }
    let v=at-p;
    let r2=max(dot(v,v),1e-8);
    var out:PathLamp;
    out.dist=sqrt(r2);
    out.wi=v/out.dist;
    out.haze=light.cone.y;
    if kind==0u{
        out.e=source_power(light,out.wi,dd)/odds;
    }else{
        let r=pt_lamp_radiance(light,kind,p,out.wi,r2);
        if r.w<=0.{return none;}
        out.pdf=r.w*odds;
        out.e=r.rgb/out.pdf;
    }
    // A lamp that casts no shadow shines through walls, so no traced
    // direction can stand for it.
    if (oe_face_entries(index)>>24u)==2u{out.pdf=0.;out.dist=0.;}
    else{out.dist=max(0.,out.dist-pt_lamp_near(light));}
    return out;
}
// Lamps that a traced direction runs into before `range`: what the surface's
// own choice of direction adds to pt_ask_lamp(), by the balance heuristic.
// Zero density means nothing else could have found them.
fn pt_met_lamps(p:vec3f,d:vec3f,range:f32,pdf:f32)->vec3f{
    if f.counts.z==0u||(f.shading.x&AREA_BIT)==0u{return vec3f(0.);}
    let list=lamp_list(p);
    var found=vec3f(0.);var total=-1.;
    for(var i=0u;i<list.count;i++){
        let k=lamp_at(list,i);
        let light=lights[k];
        let kind=lamp_kind(light);
        if kind==0u||kind>3u||light.color_watts.w<=0.||(oe_face_entries(k)>>24u)==2u{continue;}
        let c=light.pos_radius.xyz-p;
        let size=pt_lamp_half(light);
        var t=-1.;
        if kind==1u{
            let a=lamp_area(light);
            let down=dot(d,a.normal);
            if down>=-1e-6{continue;}
            t=dot(c,a.normal)/down;
            let q=d*t-c;
            if abs(dot(q,a.x))>size.x||abs(dot(q,a.y))>size.y{continue;}
        }else if kind==2u{
            // The ribbon that pt_ask_lamp() draws points on.
            let a=light.direction.xyz;
            let side=normalize(cross(a,c)+vec3f(1e-12,0.,0.));
            let n=cross(a,side);
            let down=dot(d,n);
            if abs(down)<1e-6{continue;}
            t=dot(c,n)/down;
            let q=d*t-c;
            if abs(dot(q,a))>size.x||abs(dot(q,side))>size.y{continue;}
        }else{
            let along=dot(c,d);
            let q=sq(size.y)-(dot(c,c)-along*along);
            if q<=0.||dot(c,c)<=sq(size.y)*1.0001{continue;}
            t=along-sqrt(q);
        }
        if t<=0.||t>range+pt_lamp_near(light){continue;}
        let r=pt_lamp_radiance(light,kind,p,d,t*t);
        if r.w<=0.{continue;}
        var keep=1.;
        if pdf>0.{
            if total<0.{
                total=0.;
                for(var j=0u;j<list.count;j++){total+=pt_lamp_weight(lamp_at(list,j),p);}
            }
            keep=pdf/(pdf+r.w*pt_lamp_weight(k,p)/max(total,1e-20));
        }
        found+=r.rgb*keep;
    }
    return found;
}

// ---- Skin ----
// Reflectance profile of Christensen and Burley: a quarter of the light
// leaves within one shape length and the rest within three.
fn pt_profile(r:f32,s:vec3f)->vec3f{
    return (exp(-r/s)+exp(-r/(3.*s)))/(8.*PI*max(r,1e-7)*s);
}
// One of the crossings of a ray with skin, each as likely as the others, and
// their number in `t`. With `first` the nearest of them, but not the triangle
// `own`. Nothing else is asked, so no material is read.
fn pt_skin_crossing(o:vec3f,d:vec3f,most:f32,first:bool,own:u32)->PathHit{
    var met=PathHit(0.,0xffffffffu,vec2f(0.));
    var range=most;
    let inv=1./select(vec3f(1e-20),d,abs(d)>vec3f(1e-20));
    var stack:array<u32,48>;
    var top=0u;
    var node=0u;
    loop{
        let n=pt_nodes[node];
        var next=0xffffffffu;
        for(var side=0u;side<2u;side++){
            let left=side==0u;
            if pt_box(select(n.c.xyz,n.a.xyz,left),select(n.d.xyz,n.b.xyz,left),o,inv,range)>=range{continue;}
            let start=bitcast<u32>(select(n.c.w,n.a.w,left));
            let count=bitcast<u32>(select(n.d.w,n.b.w,left));
            if count==0u{
                if next==0xffffffffu{next=start;}
                else if top<48u{stack[top]=start;top+=1u;}
                continue;
            }
            for(var k=0u;k<count;k++){
                let tri=pt_tris[start+k];
                if (bitcast<u32>(tri.b.w)&PT_SKIN)==0u{continue;}
                let h=pt_cross(tri,o,d);
                if h.x<=0.||h.x>=range||start+k==own{continue;}
                met.t+=1.;
                if first{range=h.x;met.index=start+k;}
                else if pt_coin()*met.t<1.{met.index=start+k;met.bary=h.yz;}
            }
        }
        if next!=0xffffffffu{node=next;continue;}
        if top==0u{break;}
        top-=1u;
        node=stack[top];
    }
    return met;
}
// Which way a triangle of skin looks, whatever its winding.
fn pt_skin_face(tri:PathTriangle,n:vec3f)->vec3f{
    let g=normalize(cross(tri.b.xyz,tri.c.xyz)+vec3f(1e-20));
    return select(g,-g,dot(g,n)<0.);
}
// Whether this place on a triangle lies inside the body: the nearest skin that
// its light would meet is seen from behind. Faces often have a finer sheet
// round the eyes or the mouth, and the coarse one goes on below it. Light
// leaves the body only once, so that sheet gives none. A sheet closer than the
// step that a ray starts with would see the sky through the other.
fn pt_skin_within(p:vec3f,g:vec3f,own:u32,range:f32)->bool{
    let met=pt_skin_crossing(p,g,range,true,own);
    if met.index==0xffffffffu{return false;}
    let tri=pt_tris[met.index];
    let id=bitcast<u32>(tri.a.w);
    return dot(pt_skin_face(tri,pt_corner(id,0u,true).n+pt_corner(id,1u,true).n+pt_corner(id,2u,true).n),g)>0.;
}
struct PathExit{p:vec3f,n:vec3f,weight:vec3f,found:bool}
// Where light that enters under a point of skin comes out: a probe ray
// through the body along one of three axes, and one crossing of its.
fn pt_under_skin(s:PathSurface)->PathExit{
    var out=PathExit(s.p,s.macro_n,vec3f(1.),false);
    let a=pt_random();let b=pt_random();
    let shapes=s.scatter;
    let shape=shapes[min(u32(a.x*3.),2u)];
    let far=shape*36.;
    let wide=b.x>=.25;
    let u=select(b.x*4.,(b.x-.25)*(4./3.),wide);
    let r=-select(shape,3.*shape,wide)*log(max(1.-u,1e-6));
    if r>=far{return out;}
    let frame=pt_basis(s.g);
    var w=frame[2];var x=frame[0];               // half along the normal
    if a.y>=.75{w=frame[0];x=frame[1];}
    else if a.y>=.5{w=frame[1];x=frame[2];}
    let y=cross(w,x);
    let phi=TAU*b.y;
    let reach=sqrt(max(0.,far*far-r*r));
    let o=s.p+(x*cos(phi)+y*sin(phi))*r+w*reach;
    let met=pt_skin_crossing(o,-w,2.*reach,false,0xffffffffu);
    let count=met.t;let kept=met.index;let bary=met.bary;
    if count==0.{return out;}
    let tri=pt_tris[kept];
    let id=bitcast<u32>(tri.a.w);
    out.p=tri.a.xyz+tri.b.xyz*bary.x+tri.c.xyz*bary.y;
    out.n=normalize(pt_corner(id,0u,true).n*(1.-bary.x-bary.y)+pt_corner(id,1u,true).n*bary.x+pt_corner(id,2u,true).n*bary.y+vec3f(1e-20));
    let g=pt_skin_face(tri,out.n);
    let q=out.p-s.p;
    // Any of the axes and any colour could have drawn this point.
    var pdf=0.;
    for(var i=0u;i<3u;i++){
        var axis=frame[2];var odds=.5;
        if i==1u{axis=frame[1];odds=.25;}
        if i==2u{axis=frame[0];odds=.25;}
        let away=length(q-axis*dot(q,axis));
        pdf+=odds*abs(dot(g,axis))*dot(pt_profile(away,shapes),vec3f(1./3.));
    }
    if pdf<=0.||pt_skin_within(out.p,g,kept,far){return out;}
    out.weight=min(pt_profile(length(q),shapes)*(count/pdf),vec3f(8.));
    out.found=true;
    return out;
}

// ---- Paths ----
var<private> pt_wet:bool; // the path is under water
// What the picture shows here, for the filter that takes noise out: colour
// and normal of the surface, behind glass or in a mirror too, and how far.
var<private> pt_seen_albedo:vec3f;
var<private> pt_seen_n:vec3f;
var<private> pt_seen_far:f32;
// The light that smoke, fire and mist before that surface give the picture.
// Below 0, all that the path finds.
var<private> pt_seen_air:f32;
// Rich primary-hit AOVs for spatiotemporal SVGF denoising (PT_TEMPORAL):
// world hit position for prev_view_proj reprojection, packed mesh/material ID,
// and whether a surface was hit (false = sky miss).
var<private> pt_seen_pos:vec3f;
var<private> pt_seen_id:u32;
var<private> pt_seen_hit:bool;
fn pt_surface_id(tri_idx:u32,q:PathPoint)->u32{
    let row_word=pt_mesh[tri_idx*PT_TRIANGLE+27u];
    let tag=u32(max(0.,q.v.data.x));
    let h=pt_hash(row_word^pt_hash(tag^(q.v.props.z*0x9e3779b9u)^(q.field*0x85ebca6bu)));
    return select(h,1u,h==0u||h==0xfffffffeu);
}
fn pt_see(s:PathSurface,far:f32,surf_id:u32){
    let reflectance=pt_reflectance(s.f0,s.e)*s.gloss;
    let below=s.diffuse*(1.-reflectance)*pt_under_coat(s);
    pt_seen_albedo=clamp(below+s.back+reflectance,vec3f(0.),vec3f(1.));
    pt_seen_n=s.n;pt_seen_far=far;
    pt_seen_pos=s.p;pt_seen_id=surf_id;pt_seen_hit=true;
}
fn pt_nudge(p:vec3f)->f32{return max(1.2e-4,pt_most(abs(p))*2.4e-6);}
// Ask for the light straight from the sun and one lamp at `s.p`.
fn pt_direct(s:PathSurface,lift:vec3f,cone:vec2f,weight:vec3f){
    let nudge=pt_nudge(s.p);
    let q=pt_random();
    let sun=sunlight()*cloud_shadow(s.p);
    if pt_most(sun)>0.{
        let size=pt_sun_size();
        let r=sqrt(q.x)*size;
        let wi=normalize(pt_basis(f.sun.xyz)*vec3f(r*cos(TAU*q.y),r*sin(TAU*q.y),1.));
        let c=pt_response(s,wi);
        if pt_most(c.rgb)>0.{
            let side=select(-1.,1.,dot(wi,s.g)>=0.);
            let density=1./(PI*size*size);
            let start=s.p+lift*max(side,0.)+s.g*(side*nudge);
            pt_ask(start,wi,PT_FAR,cone,false,weight*sun*c.rgb*pt_sea_open(start,wi,PT_FAR,pt_wet)*(density/(density+c.w)));
        }
    }
    let lamp=pt_ask_lamp(s.p);
    if pt_most(lamp.e)>0.{
        let c=pt_response(s,lamp.wi);
        if pt_most(c.rgb)>0.{
            let side=select(-1.,1.,dot(lamp.wi,s.g)>=0.);
            let start=s.p+lift*max(side,0.)+s.g*(side*nudge);
            var light=weight*lamp.e*c.rgb*select(1.,lamp.pdf/(lamp.pdf+c.w),lamp.pdf>0.);
            if lamp.dist>0.{light*=pt_sea_open(start,lamp.wi,lamp.dist,pt_wet);}
            pt_ask(start,lamp.wi,lamp.dist,cone,true,light);
        }
    }
}
// `glow` reached the camera without a bounce at a surface. `direct` came
// straight from the sun or a lamp to what is in view, and `found` is the rest
// of that, which chance ran into. `indirect` is all other light.
struct PathSample{glow:vec3f,direct:vec3f,found:vec3f,indirect:vec3f}
fn pt_tally(out:ptr<function,PathSample>,depth:u32,light:vec3f,lamps:vec3f){
    if depth==0u{(*out).glow+=light+lamps;return;}
    if depth==1u{(*out).found+=lamps;(*out).indirect+=light;return;}
    (*out).indirect+=light+lamps;
}
// How far the texture coordinates move when the camera's ray moves by `step`,
// a pixel's width or height. The paths need no more than a footprint's size.
fn pt_uv_step(q:PathPoint,step:vec3f)->f32{
    let to=q.p-f.eye.xyz;
    let ahead=camera_forward();
    let turn=step*dot(to,ahead)/dot(f.camera_dir.xyz,ahead);
    let along=turn-to*(dot(turn,q.g)/dot(to,q.g));
    return length(q.ds*(dot(along,q.dx)/dot(q.dx,q.dx))+q.dt*(dot(along,q.dy)/dot(q.dy,q.dy)));
}
// What a view shows of the surface in the middle of a pixel, with nothing
// averaged. Match VIEWS in path_tracer.rs.
var<private> pt_viewed:vec4f;
fn pt_view(q:PathPoint)->vec4f{
    let view=pt.places.w;
    let v=q.v;
    if view==1u{
        let ahead=camera_forward();
        let clip=f.clip*vec4f(q.p,1.);
        return bitcast<vec4f>(vec4u(u32(v.data.x),v.props.z+1u,bitcast<u32>(dot(q.p-f.eye.xyz,ahead)),bitcast<u32>(clip.z/clip.w)));
    }
    if view==2u{return vec4f(pt_material.base,1.);}
    if view==3u{return vec4f(pt_material.response,1.);}
    if view==4u{return vec4f(pt_material.n*q.turn,1.);}
    if view==30u{return vec4f(v.uv,max(pt_uv_step(q,f.inv_clip[0].xyz*2./f32(pt.size.x)),pt_uv_step(q,f.inv_clip[1].xyz*2./f32(pt.size.y))),1.);}
    if view==31u{return vec4f(q.p,1.);}
    // pt_point() turned the normal to the viewer.
    let n=view_unit(v.n)*q.turn;
    if view==32u{return vec4f(n,1.);}
    if view==33u{return vec4f(vec3f(select(0.,1.,select(q.turn>0.,q.wound,q.model))),1.);}
    let eye=view_unit(f.eye.xyz-q.p);
    if view==34u{return vec4f(view_matcap(n,eye,f.inv_clip[1].xyz),1.);}
    let stored=q.model&&abs(v.tangent.w)>.5&&(f.shading.x&SHADE_VERTEX_TANGENTS)!=0u;
    let s=view_frame(n,v.tangent,stored,q.dx,q.dy,q.ds,q.dt);
    if view==35u{return vec4f(s.tangent,1.);}
    if view==36u{return vec4f(cross(n,s.tangent)*s.hand,1.);}
    return vec4f(s.hand,s.turn,s.stored,1.);
}
// A path that begins at a texel of baked light and not at the camera: the
// density of its direction, or 0. It brings what reaches the texel except
// light straight from the sun and lamps. If it begins inside a closed body,
// it says so and brings nothing.
var<private> pt_leaves:f32;
var<private> pt_buried:bool;
var<private> pt_first:f32; // how far the first ray went
fn pt_path(origin:vec3f,direction:vec3f,near:f32)->PathSample{
    var out:PathSample;
    let viewing=pt.places.w!=0u;
    var o=origin;var d=direction;var least=near;
    var weight=vec3f(1.);
    var cone=vec2f(0.,pt.limits.y);
    var gone=0.;
    var direct=pt_leaves<=0.; // still the camera's own line of sight, through glass at most
    var shows=direct&&(pt.places.y&PT_LAMPS_SHOW)!=0u; // whether this ray sees lamps as things
    var density=pt_leaves; // of the last scattered direction
    var asked=o;        // where the lamps were last asked
    var bent=!direct;   // a solid's refraction since then: they were asked straight
    var absorb=vec3f(0.);var inside=false;
    var depth=0u;
    let most=pt.sample.y;
    pt_wet=direct&&pt_sea_start();
    if !direct{cone.y=min(.2,.18*inverseSqrt(max(density,.01)));}
    var early=true;     // what was asked belongs to the first surface or its air
    var over=false;
    for(var turn=0u;;turn++){
        if pt_asked_for>0u{
            let lit=pt_answers();
            if early{out.direct+=lit;}else{out.indirect+=lit;}
        }
        if over||turn>=most+24u{break;}
        early=depth==0u;
        let hit=pt_closest(o,d,least,PT_FAR,cone);
        if turn==0u{pt_first=select(hit.t,PT_FAR,hit.index==0xffffffffu);}
        if turn==0u&&pt_leaves>0.&&hit.index!=0xffffffffu{
            let met=pt_tris[hit.index];
            let flags=bitcast<u32>(met.b.w);
            pt_buried=(flags&PT_BODY)!=0u&&(dot(cross(met.b.xyz,met.c.xyz),d)>0.)!=((flags&PT_MIRROR)!=0u);
            if pt_buried{return out;}
        }
        // Water before the surface behind it, then mist before either.
        var sea=pt_sea(o,d,least,hit.t,cone);
        // A view looks through water and mist at what is solid.
        if viewing{sea.found=false;sea.t=hit.t;}
        var mist=pt_mist(o,d,least,sea.t);
        // Smoke and fire of plugins, before all of these.
        var smoke=false;
        if !viewing{
            let plume=pt_plumes(o,d,least,mist.t,pt_plumes_straight(direct,density),select(-1.,gone,direct));
            pt_tally(&out,depth,weight*plume.glow,vec3f(0.));
            if depth==0u{pt_seen_air+=luma(weight*plume.glow);}
            weight*=plume.kept;
            smoke=plume.found;
            if smoke{mist=PathMist(plume.t,plume.albedo,true);}
        }
        let missed=hit.index==0xffffffffu&&!sea.found&&(viewing||!mist.found);
        var add=vec3f(0.);var lamps=vec3f(0.); // the second straight from a lamp or the sun
        if direct&&!pt_wet&&!viewing{pt_haze(o,d,mist.t,weight);pt_air_lamps(o,d,least,sea.t,weight);}
        if pt_wet{
            let clear=exp(-pt_sea_sigma()*min(mist.t,1e4));
            add+=(1.-clear)*pt_sea_glow();
            if shows&&!bent{lamps+=clear*pt_met_lamps(asked,d,mist.t,density);}
            pt_tally(&out,depth,weight*add,weight*lamps);
            add=vec3f(0.);lamps=vec3f(0.);
            weight*=clear;
        }else if shows&&!bent{lamps+=pt_met_lamps(asked,d,mist.t,density);}
        if missed{
            add+=pt_sky(d,direct);
            let c=dot(d,f.sun.xyz);
            let size=pt_sun_size();
            if !direct&&!bent&&c>0.&&1.-c*c<=size*size*c*c{
                let chance=1./(PI*size*size);
                lamps+=sunlight()*cloud_shadow(asked)*chance*select(1.,density/(density+chance),density>0.);
            }
            pt_tally(&out,depth,weight*add,weight*lamps);
            over=true;continue;
        }
        weight*=exp(-absorb*mist.t);
        add*=weight;lamps*=weight;
        let width=cone.x+cone.y*mist.t;
        gone+=mist.t;
        if direct{
            let air=aerial_perspective(f.eye.xyz,o+d*mist.t,gone);
            add+=weight*air.share*horizon(d);
            weight*=air.through;
        }
        if mist.found&&!viewing{
            if depth==0u&&(pt.places.y&(PT_GUIDES|PT_TEMPORAL))!=0u{
                pt_seen_air=-1.;
                // The noise filter goes by what stands behind the mist: whether
                // a path got there is chance, and would look like an edge.
                let past=gone+sea.t-mist.t;
                if sea.found{pt_see(pt_sea_surface(sea,o+d*sea.t,d),past,0xfffffffeu);}
                else if hit.index!=0xffffffffu{
                    let tri_bg=pt_tris[hit.index];
                    let q_bg=pt_point(tri_bg,hit.t,hit.bary,d,cone.x+cone.y*hit.t,past);
                    pt_see(pt_surface(q_bg,d,direct,inside),past,pt_surface_id(bitcast<u32>(tri_bg.a.w),q_bg));
                }
            }
            let p=o+d*mist.t;
            weight*=mist.albedo;
            // Lamps in the air of this very ray are in pt_air_lamps() already.
            if smoke{pt_plume_lit(p,d,weight);}else{pt_mist_lit(p,d,!direct,weight);}
            pt_tally(&out,depth,add,lamps);
            over=depth>=most;
            if over{continue;}
            depth+=1u;
            let live=min(.97,pt_most(weight)*1.4);
            over=pt_random().x>=live;
            if over{continue;}
            weight/=live;
            let onward=pt_phase_draw(d);
            density=pt_phase(dot(onward,d));
            o=p;d=onward;least=0.;asked=p;
            cone=vec2f(width,max(cone.y,.1));
            direct=false;shows=false;bent=false;
            continue;
        }
        var s:PathSurface;var ahead=vec3f(0.);var surf_id=0xfffffffeu;
        if sea.found{
            s=pt_sea_surface(sea,o+d*sea.t,d);
        }else{
            let tri_hit=pt_tris[hit.index];
            let q=pt_point(tri_hit,hit.t,hit.bary,d,width,gone);
            s=pt_surface(q,d,direct,inside);
            if viewing{pt_viewed=pt_view(q);return out;}
            ahead=q.lift;
            surf_id=pt_surface_id(bitcast<u32>(tri_hit.a.w),q);
        }
        add+=weight*s.glow;
        let reflectance=pt_reflectance(s.f0,s.e)*s.gloss;
        let below=s.diffuse*(1.-reflectance)*pt_under_coat(s);
        if depth==0u{pt_see(s,gone,surf_id);}
        if s.flesh{s.diffuse=vec3f(0.);}
        let last=depth>=most;
        if !s.inside&&!s.past{pt_direct(s,ahead,vec2f(width,cone.y),weight);}
        var lift=ahead;
        if s.flesh{
            // Either the surface reflects, or light comes back from below.
            let shine=clamp(luma(reflectance)*2.+s.coat.x*.1,.1,.6);
            if pt_random().x<shine{
                weight/=shine;
            }else{
                weight*=below/(1.-shine);
                var exit=PathExit(s.p,s.macro_n,vec3f(1.),false);
                if s.scatter.x*4.>width{exit=pt_under_skin(s);}
                s.p=exit.p;s.n=exit.n;
                // A probe that meets no skin brings no light: those that do meet some count
                // for it. Half of all probes run along the surface and miss a flat one.
                if s.scatter.x*4.>width{weight*=select(vec3f(0.),exit.weight,exit.found);}
                if exit.found{s.g=exit.n;lift=vec3f(0.);}
                s.v=s.n;s.flesh=false;s.diffuse=vec3f(1.);s.f0=vec3f(0.);s.gloss=0.;s.tight=1.;
                s.coat=vec3f(0.);s.fuzz=vec4f(0.);s.e=vec2f(1.,0.);
                pt_direct(s,lift,vec2f(width,cone.y),weight);
            }
        }
        pt_tally(&out,depth,add,lamps);
        let next=pt_bounce(s);
        // Straight through glass is no bounce, so it goes on after the last.
        over=next.kind==0u||(last&&next.kind==1u);
        if over{continue;}
        weight*=next.weight;
        over=pt_most(weight)<=0.;
        if over{continue;}
        let side=select(-1.,1.,dot(next.d,s.g)>=0.);
        o=s.p+lift*max(side,0.)+s.g*(side*pt_nudge(s.p));
        d=next.d;least=0.;
        cone.x=width;
        if next.kind==1u{
            depth+=1u;direct=false;shows=true;bent=false;
            density=next.pdf;asked=s.p;
            // A scattered direction stands for a share of its lobe, so what
            // it meets is read from coarser maps.
            cone.y=max(cone.y,min(.2,.18*inverseSqrt(max(next.pdf,.01))));
        }else if next.kind==3u{
            if side<0.&&sea.found{
                pt_wet=!s.inside;
            }else if side<0.{
                inside=!s.inside;
                absorb=select(vec3f(0.),-log(s.tint)*(s.depth/s.extent),inside);
            }
            if density>0.{bent=true;}else{shows=true;asked=s.p;}
        }else if next.kind==4u{
            // Lamps behind a frosted pane were asked through it, straight.
            if density>0.{bent=true;}else{direct=false;shows=true;asked=s.p;}
            cone.y=max(cone.y,min(.2,.5*s.a.x));
        }
        // What is left goes on by chance, in proportion.
        if depth>=3u{
            let live=min(.97,pt_most(weight)*1.4);
            over=pt_random().x>=live;
            weight/=live;
        }
    }
    return out;
}
@compute @workgroup_size(8,8)
fn path_trace(@builtin(global_invocation_id) gid:vec3u){
    let at=gid.xy+vec2u((pt.size.w>>16u)*8u,pt.size.z);
    if at.x>=pt.size.x||at.y>=pt.size.y||gid.y>=(pt.size.w&0xffffu){return;}
    let i=at.y*pt.size.x+at.x;
    pt_seed=pt_hash(i^pt_hash(pt.sample.z));
    pt_stream=pt_hash(pt_seed^pt_hash(pt.sample.x*0x9e3779b9u+1u));
    // Rays spread over the pixel. A still takes the frame's own jitter back
    // out first; a film frame's shift is part of its framing.
    let viewing=pt.places.w!=0u;
    var u=pt_random();
    if viewing{u=vec2f(.5);}
    let still=(pt.places.y&PT_STILL)!=0u;
    let uv=(vec2f(at)+u)/vec2f(pt.size.xy);
    var ray=camera_ray(uv+select(vec2f(0.),f.lens.yz*vec2f(.5,-.5),still));
    var eye=f.eye.xyz;
    if pt.limits.z>0.&&!viewing{
        // A thin lens: every ray through the pupil meets the plane of focus
        // where the ray through its middle does.
        let ahead=camera_forward();
        let meet=ray*(pt.limits.w/abs(dot(ray,ahead)));
        let v=pt_random();
        let r=pt.limits.z*sqrt(v.x);let phi=2.*PI*v.y;
        let shift=r*(cos(phi)*normalize(f.inv_clip[0].xyz)+sin(phi)*normalize(f.inv_clip[1].xyz));
        eye+=shift;
        ray=(meet-shift)*(length(ray)/length(meet));
    }
    pt_seen_albedo=vec3f(1.);pt_seen_n=vec3f(0.);pt_seen_far=6e4;pt_seen_air=0.;
    pt_seen_pos=vec3f(0.);pt_seen_id=0u;pt_seen_hit=false;
    let path=pt_path(eye,normalize(ray),length(ray)*near_along(ray));
    let pixels=pt.size.x*pt.size.y;
    let has_guides=(pt.places.y&PT_GUIDES)!=0u;
    let has_temporal=(pt.places.y&PT_TEMPORAL)!=0u;
    let svgf_base=select(1u,3u,has_guides);
    let base_blocks=svgf_base+select(0u,3u,has_temporal);
    // Past the sum and what the noise filter keeps.
    let parts=i+pixels*base_blocks;
    if viewing{pt_sums[parts]=pt_viewed;return;}
    let found=max(vec3f(0.),pt_finite(path.found));
    var indirect=max(vec3f(0.),pt_finite(path.indirect));
    let peak=pt_most(found+indirect);
    var kept=1.;
    if pt.limits.x>0.&&peak>pt.limits.x{kept=pt.limits.x/peak;}
    indirect*=kept;
    let straight=max(vec3f(0.),pt_finite(path.direct))+found*kept;
    let glow=max(vec3f(0.),pt_finite(path.glow));
    let color=glow+straight+indirect;
    if (pt.places.y&PT_PARTS)!=0u{
        let first=pt.sample.x==pt.places.z;
        pt_sums[parts]=select(pt_sums[parts],vec4f(0.),first)+vec4f(straight,1.);
        pt_sums[parts+pixels]=select(pt_sums[parts+pixels],vec4f(0.),first)+vec4f(indirect,1.);
        pt_sums[parts+2u*pixels]=select(pt_sums[parts+2u*pixels],vec4f(0.),first)+vec4f(glow,1.);
    }
    var sum=pt_sums[i];
    if pt.sample.x==pt.places.z{sum=vec4f(0.);}
    pt_sums[i]=sum+vec4f(color,sq(luma(color)));
    if !has_guides&&!has_temporal{return;}
    let turn=pt.sample.x-pt.places.z;
    let share=1./f32(turn+1u);
    let air_val=min(select(pt_seen_air,luma(color),pt_seen_air<0.),6e4);
    if has_guides{
        // Then the odd samples alone, and running means of what is seen.
        var half=pt_sums[i+pixels];var means=bitcast<vec4u>(pt_sums[i+2u*pixels]);
        if turn==0u{half=vec4f(0.);means=vec4u(0u);}
        if (turn&1u)!=0u{half+=vec4f(color,0.);}
        let a=mix(vec4f(unpack2x16float(means.x),unpack2x16float(means.y)),vec4f(pt_seen_albedo,log2(1.+min(pt_seen_far,6e4))),share);
        let b=mix(vec4f(unpack2x16float(means.z),unpack2x16float(means.w)),vec4f(pt_seen_n,air_val),share);
        pt_sums[i+pixels]=half;
        pt_sums[i+2u*pixels]=bitcast<vec4f>(vec4u(pack2x16float(a.xy),pack2x16float(a.zw),pack2x16float(b.xy),pack2x16float(b.zw)));
    }
    if has_temporal{
        // Rich full-precision auxiliary G-Buffer AOVs for spatiotemporal SVGF denoising:
        //   +0: albedo_aov = vec4f(demod_albedo.rgb, air_luma)
        //   +1: guide_aov  = vec4f(world_normal.xyz, linear_depth)
        //   +2: motion_aov = vec4f(motion_uv.xy, bitcast<f32>(mesh_mat_id), expected_prev_depth)
        let aov_albedo=i+pixels*svgf_base;
        let aov_guide=aov_albedo+pixels;
        let aov_motion=aov_guide+pixels;
        let prev_alb=select(pt_sums[aov_albedo],vec4f(0.),turn==0u);
        pt_sums[aov_albedo]=mix(prev_alb,vec4f(pt_seen_albedo,air_val),share);
        if turn==0u{
            let jitter_curr=select(vec2f(0.),f.lens.yz*vec2f(.5,-.5),still);
            let jitter_prev=select(vec2f(0.),f.aux.zw*vec2f(.5,-.5),still);
            let ray_dir=normalize(ray);
            let p_curr=select(f.eye.xyz+ray_dir*1000.,pt_seen_pos,pt_seen_hit);
            let p_prev=select(f.prev_eye.xyz+ray_dir*1000.,pt_seen_pos,pt_seen_hit);
            let clip_curr=f.clip*vec4f(p_curr,1.);
            let clip_prev=f.previous*vec4f(p_prev,1.);
            let uv_curr=uv_for(clip_curr)-jitter_curr;
            let uv_prev=uv_for(clip_prev)-jitter_prev;
            let valid_proj=clip_curr.w>1e-5&&clip_prev.w>1e-5;
            let motion=select(vec2f(2.,2.),uv_curr-uv_prev,valid_proj);
            let lin_z=select(PT_FAR,max(clip_curr.w,1e-4),pt_seen_hit);
            let prev_z=select(-1.,max(clip_prev.w,1e-4),pt_seen_hit&&valid_proj);
            pt_sums[aov_guide]=vec4f(pt_seen_n,lin_z);
            pt_sums[aov_motion]=vec4f(motion,bitcast<f32>(pt_seen_id),prev_z);
        }
    }
}
