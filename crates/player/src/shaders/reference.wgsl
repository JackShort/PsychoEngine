// Path-traced reference: an accumulating Monte Carlo estimate of the light
// at every surface of the committed frame, for comparison with the
// real-time estimates. Linked after probes.wgsl, whose floor it shares.
// The surfaces come from the diagnostic raster replay (diagnostics/
// reference.rs): depth, shading normal, base colour, reflectance, lobe and
// glow. From there paths go through the floor, the box proxies of what is
// not traced and the traced triangles, lit by the sun, every lamp with its
// true area and the sky. Secondary surfaces are Lambertian with the colour
// the traced rows and boxes carry. Each pass adds one sample per pixel.
// Width, height, the most bounces, and a seed for the call.
struct ReferencePass{size:vec4u}
@group(0) @binding(50) var reference_depth:texture_depth_2d;
@group(0) @binding(51) var reference_normal:texture_2d<f32>;
@group(0) @binding(52) var reference_base:texture_2d<f32>;
@group(0) @binding(53) var reference_f0:texture_2d<f32>;
@group(0) @binding(54) var reference_lobe:texture_2d<f32>;
@group(0) @binding(55) var reference_glow:texture_2d<f32>;
// Five rows a pixel: probe-comparable light (rgb, samples), reflected light
// (rgb, sum of squared luminance of the first), lamp irradiance (rgb, same
// for the second), whole radiance (rgb, same for the third), and the sum of
// squared luminance of the fourth.
@group(0) @binding(56) var<storage,read_write> reference_sums:array<vec4f>;
@group(0) @binding(57) var<uniform> reference_pass:ReferencePass;
const REFERENCE_REACH=1e4;
const REFERENCE_VISITS=1048576u;
var<private> reference_state:u32;
fn reference_hash(x:u32)->u32{
    var v=x*747796405u+2891336453u;
    v=((v>>((v>>28u)+4u))^v)*277803737u;
    return (v>>22u)^v;
}
fn reference_random()->f32{
    reference_state=reference_hash(reference_state);
    return f32(reference_state>>8u)*(1./16777216.);
}
// A sample that came out infinite or not a number counts as dark.
fn reference_finite(v:vec3f)->vec3f{return select(vec3f(0.),v,abs(v)<vec3f(1e20));}
fn reference_basis(n:vec3f)->mat3x3f{
    let s=select(-1.,1.,n.z>=0.);
    let a=-1./(s+n.z);
    let b=n.x*n.y*a;
    return mat3x3f(vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x),vec3f(b,s+n.y*n.y*a,-n.y),n);
}
fn reference_cosine(n:vec3f)->vec3f{
    let u=reference_random();let t=TAU*reference_random();
    let r=sqrt(u);
    return reference_basis(n)*vec3f(r*cos(t),r*sin(t),sqrt(max(0.,1.-u)));
}
struct ReferenceHit{t:f32,n:vec3f,albedo:vec3f,emission:f32,inside:bool}
// The nearest surface along o + t d before `range`: the floor, box proxies
// and traced triangles, as the probe rays see them, with two differences.
// A box around the origin is passed, since the surface a path leaves may
// stand inside its own proxy; and a partly covering box stops a share of
// rays at random. The back of a traced closed surface within `skin` of the
// origin is passed too: the raster surface a path leaves can lie a little
// inside the coarser traced copy of itself.
fn reference_hit(o:vec3f,d:vec3f,range:f32,skin:f32)->ReferenceHit{
    var h=ReferenceHit(range,vec3f(0.,1.,0.),vec3f(0.),0.,false);
    let traced=f.mesh.y>0u;
    if f.trail.w<.5&&d.y<-.003{
        let t=(floor_at(o.xz)-o.y)/d.y;
        let t2=(floor_at(o.xz+d.xz*min(range,t))-o.y)/d.y;
        if t2>.012&&t2<h.t{
           h.t=t2;h.albedo=select(f.land.rgb,vec3f(.279,.375,.071),f.land.w>.5)*(1.-.27*f.weather.z);
           if f.ground_layers[0].x!=0u{
               let pos=o.xz+d.xz*t2;
               h.albedo=ground_reflectance(pos);
               let k=vec2f(.5,0.);
               h.n=normalize(vec3f(floor_at(pos-k.xy)-floor_at(pos+k.xy),1.,floor_at(pos-k.yx)-floor_at(pos+k.yx)));
           }
        }
    }
    let inv=1./select(vec3f(.00001),d,abs(d)>vec3f(.00001));
    var i=0u;
    loop{
        if i>=f.counts.y{break;}
        let node=nodes[i];
        if traced&&node.reflectance.w<0.{i=u32(node.lo.w);continue;}
        let a=(node.lo.xyz-o)*inv;let b=(node.hi.xyz-o)*inv;
        let c=min(a,b);let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));let exit=min(e.x,min(e.y,e.z));
        if entry>h.t||exit<max(.009,entry){i=u32(node.lo.w);continue;}
        if node.hi.w>0.{
           if node.hi.w<1.&&reference_random()>=node.hi.w{i++;continue;}
           var axis=vec3f(0.,0.,1.);
           if c.x>=max(c.y,c.z){axis=vec3f(1.,0.,0.);}
           else if c.y>=c.z{axis=vec3f(0.,1.,0.);}
           var near=entry;var normal=-sign(d)*axis;
           if node.hi.w>=2.{
               let hit=oe_rigid_clip(node,o,d);
               if hit.near>h.t||hit.far<max(.009,hit.near){i++;continue;}
               near=hit.near;normal=hit.normal;
           }
           if near<=0.{i++;continue;}
           h.t=max(.001,near);h.n=normal;
           h.albedo=node.reflectance.xyz;
           h.emission=max(node.reflectance.w,-1.-node.reflectance.w);
        }
        i++;
    }
    if traced{
        var start=.009;
        for(var k=0u;k<4u;k++){
            let m=mesh_trace(o,d,start,h.t,REFERENCE_VISITS,false);
            if m.t>=h.t{break;}
            if !m.front&&m.t<skin{start=m.t+.003;continue;}
            h=ReferenceHit(max(.001,m.t),m.n,m.albedo,m.emission,!m.front);
            break;
        }
    }
    return h;
}
fn reference_open(o:vec3f,d:vec3f,range:f32)->bool{return reference_hit(o,d,range,0.).t>=range;}
fn reference_sun(p:vec3f,n:vec3f)->vec3f{
    let ndl=dot(n,f.sun.xyz);
    if ndl<=0.||!reference_open(p,f.sun.xyz,REFERENCE_REACH){return vec3f(0.);}
    return sunlight()*cloud_shadow(p)*ndl;
}
// One lamp's share of the irradiance at `p` before shadows, at its centre,
// for choosing which lamp a sample asks. Any positive weight keeps the
// estimate unbiased; this one follows the lamp's power and falloff.
fn reference_lamp_weight(light:OESceneLamp,kind:u32,p:vec3f,n:vec3f)->f32{
    let d=light.pos_radius.xyz-p;let dd=dot(d,d);
    if dd>=sq(light.pos_radius.w){return 0.;}
    if kind==1u&&dot(p-light.pos_radius.xyz,light.direction.xyz)<=0.{return 0.;}
    let power=dot(light.color_watts.xyz,vec3f(.2126,.7152,.0722))*light.color_watts.w;
    let window=sq(sat(1.-dd/sq(light.pos_radius.w)));
    return power*window/max(dd,.125)*max(.05,dot(n,d*inverseSqrt(max(dd,1e-8))));
}
struct ReferenceLamp{e:vec3f,wi:vec3f}
// Irradiance at `p` on normal `n` from every lamp, estimated with one lamp
// chosen by weight and one point on it, and one shadow ray unless the lamp
// casts none. A point or spot is exact; a rectangle is a one-sided
// Lambertian panel, a tube an isotropic line whose near field is bounded
// at its radius, and a sphere a ball of even radiance, each with the power
// and falloff the real-time sources give it.
fn reference_lamp(p:vec3f,n:vec3f)->ReferenceLamp{
    var none:ReferenceLamp;
    let count=f.counts.z;
    if count==0u{return none;}
    let areas=(f.shading.x&AREA_BIT)!=0u;
    var total=0.;
    for(var i=0u;i<count;i++){
        let light=lights[i];
        total+=reference_lamp_weight(light,select(0u,lamp_kind(light),areas),p,n);
    }
    if total<=0.{return none;}
    var pick=reference_random()*total;
    var index=count-1u;var chosen=0.;
    for(var i=0u;i<count;i++){
        let light=lights[i];
        let w=reference_lamp_weight(light,select(0u,lamp_kind(light),areas),p,n);
        if pick<w||i==count-1u{index=i;chosen=w;break;}
        pick-=w;
    }
    if chosen<=0.{return none;}
    let light=lights[index];
    let kind=select(0u,lamp_kind(light),areas);
    let centre=light.pos_radius.xyz;
    let dd=dot(centre-p,centre-p);
    let window=sq(sat(1.-dd/sq(light.pos_radius.w)));
    let intensity=light.color_watts.w*light.color_watts.xyz;
    var q=centre;var e=vec3f(0.);
    if kind==1u{
        let a=lamp_area(light);
        q=centre+a.x*a.half.x*(2.*reference_random()-1.)+a.y*a.half.y*(2.*reference_random()-1.);
        let v=q-p;let r2=max(dot(v,v),1e-8);let wi=v*inverseSqrt(r2);
        let lit=dot(n,wi);let out=dot(-wi,a.normal);
        if lit>0.&&out>0.{e=4.*intensity*window*lit*out/r2;}
    }else if kind==2u{
        let a=lamp_area(light);
        q=centre+a.x*a.half.x*(2.*reference_random()-1.);
        let v=q-p;let r2=max(dot(v,v),1e-8);
        let lit=dot(n,v*inverseSqrt(r2));
        if lit>0.{e=intensity*window*lit/max(r2,sq(max(a.half.y,1e-3)));}
    }else if kind==3u&&dd>sq(light.cone.w){
        let axis=(centre-p)*inverseSqrt(dd);
        let edge=sqrt(max(0.,1.-sq(light.cone.w)/dd));
        let cz=1.-reference_random()*(1.-edge);
        let t=TAU*reference_random();
        let wi=reference_basis(axis)*vec3f(sqrt(max(0.,1.-cz*cz))*cos(t),sqrt(max(0.,1.-cz*cz))*sin(t),cz);
        let along=dot(wi,centre-p);
        q=p+wi*(along-sqrt(max(0.,sq(light.cone.w)-(dd-along*along))));
        var beam=1.;
        if light.cone.x>0.{
            let cosine=dot(-axis,light.direction.xyz);
            beam=select(smoothstep(light.direction.w,light.cone.x,cosine),0.,cosine<=light.direction.w);
        }
        let lit=dot(n,wi);
        let solid=TAU*(1.-edge);
        if lit>0.{e=intensity*beam*window/(PI*sq(light.cone.w))*lit*solid;}
    }else{
        let wi=(centre-p)*inverseSqrt(max(dd,1e-8));
        let lit=dot(n,wi);
        if lit>0.{e=oe_source_power(light,wi,dd)*lit;}
    }
    if all(e<=vec3f(0.)){return none;}
    let v=q-p;let dist=length(v);let wi=v/max(dist,1e-6);
    let mode=oe_face_entries(index)>>24u;
    if mode!=2u&&!reference_open(p,wi,max(0.,dist-.01)){return none;}
    return ReferenceLamp(e*total/chosen,wi);
}
// Radiance arriving at `o` along `d`, apart from the sun and lamps seen
// directly: sky, emission, and light the surfaces on the way scatter, each
// lit by the sun and the lamps through shadow rays. Paths end by Russian
// roulette after two bounces, or at reference_pass.size.z bounces.
fn reference_path(start:vec3f,direction:vec3f,first_skin:f32)->vec3f{
    var o=start;var d=direction;var skin=first_skin;
    var weight=vec3f(1.);var total=vec3f(0.);
    for(var bounce=0u;bounce<reference_pass.size.z;bounce++){
        let h=reference_hit(o,d,REFERENCE_REACH,skin);
        if h.t>=REFERENCE_REACH{total+=weight*sky_light(d);break;}
        if h.inside{break;}
        let albedo=clamp(h.albedo,vec3f(0.),vec3f(1.));
        total+=weight*albedo*h.emission;
        let n=select(h.n,-h.n,dot(h.n,d)>0.);
        let p=o+d*h.t+n*.003;
        total+=weight*albedo*(reference_sun(p,n)+reference_lamp(p,n).e)*(1./PI);
        weight*=albedo;
        if bounce>=1u{
            let survive=min(.95,max(weight.x,max(weight.y,weight.z)));
            if reference_random()>=survive{break;}
            weight/=survive;
        }
        o=p;d=reference_cosine(n);skin=0.;
    }
    return total;
}
fn reference_lambda(a2:f32,c:f32)->f32{
    let c2=max(c*c,1e-8);
    return .5*(sqrt(1.+a2*(1.-c2)/c2)-1.);
}
// The engine's lobe is GGX with alpha the square of roughness; the
// reference evaluates it without the real-time clamps.
fn reference_gloss(n:vec3f,v:vec3f,l:vec3f,f0:vec3f,alpha:f32)->vec3f{
    let nl=dot(n,l);let nv=dot(n,v);
    if nl<=0.||nv<=0.{return vec3f(0.);}
    let h=normalize(v+l);
    let nh=sat(dot(n,h));
    let a2=alpha*alpha;
    let distribution=a2/(PI*sq(nh*nh*(a2-1.)+1.));
    let shadowing=1./(1.+reference_lambda(a2,nv)+reference_lambda(a2,nl));
    let fresnel=f0+(1.-f0)*pow(1.-sat(dot(v,h)),5.);
    return fresnel*distribution*shadowing/(4.*nv*nl);
}
@compute @workgroup_size(8,8) fn reference_trace(@builtin(global_invocation_id) gid:vec3u){
    let size=reference_pass.size.xy;
    if any(gid.xy>=size){return;}
    let px=vec2i(gid.xy);
    let depth=textureLoad(reference_depth,px,0);
    if depth>=1.{return;}
    let uv=(vec2f(gid.xy)+.5)/vec2f(size);
    let world=f.inv_clip*vec4f(uv.x*2.-1.,1.-uv.y*2.,depth,1.);
    let p=world.xyz/world.w;
    let n=normalize(textureLoad(reference_normal,px,0).xyz+vec3f(0.,1e-6,0.));
    let v=normalize(f.eye.xyz-p);
    let base=textureLoad(reference_base,px,0).rgb;
    let f0=textureLoad(reference_f0,px,0).rgb;
    let lobe=textureLoad(reference_lobe,px,0).xy;
    let glow=textureLoad(reference_glow,px,0).rgb;
    let row=(gid.y*size.x+gid.x)*5u;
    var s0=reference_sums[row];
    reference_state=reference_hash(reference_hash(gid.x+gid.y*65536u)^reference_hash(u32(s0.w)*0x9e3779b9u+reference_pass.size.w));
    let o=p+n*.03;
    // Light the probes stand for: cosine-weighted radiance over the
    // hemisphere, which is irradiance over pi.
    let probe=reference_path(o,reference_cosine(n),.1);
    // Reflected light: a visible normal of the lobe drawn from the view
    // (Heitz 2018), weighted by Fresnel and the shadowing it leaves out.
    let alpha=max(lobe.x*lobe.x,1e-4);
    let basis=reference_basis(n);
    let vl=transpose(basis)*v;
    var reflected=vec3f(0.);
    if vl.z>0.{
        let stretched=normalize(vec3f(alpha*vl.x,alpha*vl.y,vl.z));
        let lensq=dot(stretched.xy,stretched.xy);
        let t1=select(vec3f(1.,0.,0.),vec3f(-stretched.y,stretched.x,0.)*inverseSqrt(max(lensq,1e-12)),lensq>1e-12);
        let t2=cross(stretched,t1);
        let r=sqrt(reference_random());let phi=TAU*reference_random();
        let p1=r*cos(phi);
        let blend=.5*(1.+stretched.z);
        let p2=(1.-blend)*sqrt(max(0.,1.-p1*p1))+blend*r*sin(phi);
        let m=p1*t1+p2*t2+sqrt(max(0.,1.-p1*p1-p2*p2))*stretched;
        let hl=normalize(vec3f(alpha*m.x,alpha*m.y,max(1e-6,m.z)));
        let ll=reflect(-vl,hl);
        if ll.z>0.{
            let a2=alpha*alpha;
            let fresnel=f0+(1.-f0)*pow(1.-sat(dot(vl,hl)),5.);
            let share=(1.+reference_lambda(a2,vl.z))/(1.+reference_lambda(a2,vl.z)+reference_lambda(a2,ll.z));
            reflected=reference_path(o,basis*ll,.1)*fresnel*share;
        }
    }
    let lamp=reference_lamp(o,n);
    let sun=reference_sun(o,n);
    let lamp_e=reference_finite(lamp.e);
    let probe_light=reference_finite(probe);
    let reflection=reference_finite(reflected);
    let diffuse=base*(1.-lobe.y*.698);
    var whole=glow+diffuse*(probe_light+(sun+lamp_e)*(1./PI))+reflection;
    whole=reference_finite(whole+reference_gloss(n,v,f.sun.xyz,f0,alpha)*sun+reference_gloss(n,v,lamp.wi,f0,alpha)*lamp_e);
    let y=vec3f(.2126,.7152,.0722);
    var s1=reference_sums[row+1u];var s2=reference_sums[row+2u];
    var s3=reference_sums[row+3u];var s4=reference_sums[row+4u];
    s0+=vec4f(probe_light,1.);
    s1+=vec4f(reflection,sq(dot(probe_light,y)));
    s2+=vec4f(lamp_e,sq(dot(reflection,y)));
    s3+=vec4f(whole,sq(dot(lamp_e,y)));
    s4.x+=sq(dot(whole,y));
    reference_sums[row]=s0;reference_sums[row+1u]=s1;reference_sums[row+2u]=s2;
    reference_sums[row+3u]=s3;reference_sums[row+4u]=s4;
}
