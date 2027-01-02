// Lights the liquid that liquid_body.wgsl gathered, as one wet surface in the scene: its own depth
// and movement go with it, so fog, focus, motion blur and the filters over time treat it like any
// other body.
@group(1) @binding(0) var gathered:texture_2d<f32>;
@group(1) @binding(1) var inside:texture_2d<f32>;
@group(1) @binding(2) var nearest:texture_depth_2d;
@group(1) @binding(3) var owners:texture_2d<u32>;
@group(1) @binding(6) var<storage,read> airs:array<Around>;
// The picture without the liquid.
@group(1) @binding(5) var behind:texture_2d<f32>;
// Light that a deep layer scatters back per metre, for a dye as dense as blood.
const DENSE:f32=280.;
const MIRROR:f32=.026; // share reflected straight back: an index of refraction of 1.38
struct Wet{@location(0) color:vec4f,@location(1) motion:vec4f,@builtin(frag_depth) depth:f32}
// What a layer sends back and lets through (Kubelka and Munk), from the colour of a deep one.
struct Layer{back:vec3f,through:vec3f}
fn layer_of(dye:vec3f,metres:f32)->Layer{
    let r=clamp(dye,vec3f(.0006),vec3f(.96));
    let a=.5*(1./r+r);
    let b=.5*(1./r-r);
    let x=min(b*DENSE*metres,vec3f(30.));
    let e=exp(-2.*x);
    let whole=a*(1.-e)+b*(1.+e);
    return Layer((1.-e)/whole,2.*b*exp(-x)/whole);
}
fn gloss(n:vec3f,v:vec3f,l:vec3f,a2:f32,k:f32)->f32{
    let nl=sat(dot(n,l));
    if nl<=0.{return 0.;}
    let h=normalize(v+l);
    let nh=sat(dot(n,h));let nv=sat(dot(n,v));let vh=sat(dot(v,h));
    let spread=nh*nh*(a2-1.)+1.;
    let d=a2/max(1e-6,PI*spread*spread);
    let g=.25/max(.001,(nv*(1.-k)+k)*(nl*(1.-k)+k));
    let m=1.-vh;
    return min(60.,(MIRROR+(1.-MIRROR)*m*m*m*m*m)*d*g*nl);
}
// What comes from around `n`.
fn light_from(air:Around,n:vec3f)->vec3f{
    let a=unpack2x16float(air.light[0]);let b=unpack2x16float(air.light[1]);let c=unpack2x16float(air.light[2]);
    let d=unpack2x16float(air.light[3]);let e=unpack2x16float(air.light[4]);let g=unpack2x16float(air.light[5]);
    let mean=vec3f(a,b.x);
    return max(mean+vec3f(b.y,c)*n.x+vec3f(d,e.x)*n.y+vec3f(e.y,g)*n.z,.1*mean);
}
@vertex fn whole(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(f32((i<<1u)&2u)*2.-1.,f32(i&2u)*2.-1.,0.,1.);
}
@fragment fn wet(@builtin(position) at:vec4f)->Wet{
    // A discarded pixel would still run the rest, so it returns.
    let none=Wet(vec4f(0.),vec4f(0.),0.);
    let px=vec2i(at.xy);
    let sum=textureLoad(gathered,px,0);
    if sum.w<.25{discard;return none;}
    let stored=textureLoad(nearest,px,0);
    let most=vec2i(f.screen.xy)-1;
    let r=textureLoad(gathered,min(px+vec2i(1,0),most),0);
    let l=textureLoad(gathered,max(px-vec2i(1,0),vec2i(0)),0);
    let u=textureLoad(gathered,max(px-vec2i(0,1),vec2i(0)),0);
    let d=textureLoad(gathered,min(px+vec2i(0,1),most),0);
    // Every piece weighs 1 at its edge, so the outline lies where the sum falls below that.
    let steep=.5*length(vec2f(r.w-l.w,d.w-u.w));
    var cover=sat((sum.w-1.)/max(steep,.002)+.5);
    // Where liquid lies all around, a strand in front of another only makes the sum uneven.
    cover=max(cover,sat(min(min(r.w,l.w),min(u.w,d.w))*3.-2.));
    let deep=textureLoad(inside,px,0);
    cover*=sat(deep.w/sum.w);
    if cover<.02{discard;return none;}
    let owner=textureLoad(owners,px,0).x;
    let air=airs[owner&0xfffffu];
    let look=liquids[owner>>20u];
    let flat_n=sum.yz/sum.w;
    let uv=at.xy/f.screen.xy;
    let axial=max(first_surface(stored)+sum.x/sum.w,camera_near()*1.01);
    let toward=camera_ray(uv);
    let p=f.eye.xyz+toward*axial;
    let ray=normalize(toward);
    let v=-ray;
    // The view's own axes, turned to this pixel.
    let right=normalize(f.inv_clip[0].xyz-ray*dot(f.inv_clip[0].xyz,ray));
    let up=normalize(f.inv_clip[1].xyz-ray*dot(f.inv_clip[1].xyz,ray)-right*dot(f.inv_clip[1].xyz,right));
    let n=normalize(right*flat_n.x+up*flat_n.y+v*sqrt(max(.03,1.-dot(flat_n,flat_n))));
    // A strand a few pixels wide turns all its normals within them. Its highlight widens as much.
    var bend=0.;
    if min(min(r.w,l.w),min(u.w,d.w))>.25{
        let bx=.5*(r.yz/r.w-l.yz/l.w);let by=.5*(d.yz/d.w-u.yz/u.w);
        bend=.5*(dot(bx,bx)+dot(by,by));
    }else{bend=.12;}
    let rough=look.dye.w;
    let a2=max(.0012,sq(rough*rough)+min(bend,.16));
    let soft=pow(a2,.25);
    let k=sq(soft+1.)*.125;
    let layer=layer_of(look.dye.rgb,deep.x*look.film.x);
    let mirrored=reflect(ray,n);
    var front=light_from(air,n)*PI;
    var rear=light_from(air,-n)*PI;
    let glow=light_from(air,mirrored);
    var shine=vec3f(0.);
    let sun=sunlight()*cloud_shadow(p);
    let facing=dot(n,f.sun.xyz);
    if any(sun>vec3f(0.)){
        let lit=sun*umbra(p,select(-n,n,facing>0.),false,at.xy);
        if facing>0.{front+=lit*facing;shine+=lit*gloss(n,v,f.sun.xyz,a2,k);}
        else{rear-=lit*facing;}
    }
    if oe_has(oe_lamps)&&f.counts.z>0u{
        let list=lamp_list(p);
        for(var i=0u;i<list.count;i++){
            // Lit from either side, with one look at the shadow and no walk through triangles.
            let lamp=lamp_sample(lamp_at(list,i),p,n,n,1u|16u|LAMP_ALLOW_MEGA);
            if lamp.cosine>0.{
                front+=lamp.radiance*lamp.cosine;
                shine+=lamp.radiance*gloss(n,v,lamp.wi,a2,k);
            }else{rear-=lamp.radiance*lamp.cosine;}
        }
    }
    let m=1.-sat(dot(n,v));
    let edge=MIRROR+(1.-MIRROR)*m*m*m*m*m*(1.-.6*soft);
    // Seen from the front it mirrors so little that the light of the probes will do.
    var around=glow;
    let clear=smoothstep(.04,.08,edge);
    if clear>0.{
        if f.sky.w>.5{
            around=mix(around,environment_lobe(mirrored,soft),clear*select(sat(.18+mirrored.y*.897),1.,f.trail.w>.5));
        }
        let traced=traced_environment(p,n,mirrored,soft,at.xy,edge,glow,vec4f(0.))*clear;
        around=around*(1.-traced.a)+traced.rgb;
    }
    // Thin liquid bends what is behind it a little.
    let shift=flat_n*vec2f(-1.,1.)*min(deep.x*f.lens.x/axial*.35,18.);
    let plain=textureLoad(behind,px,0);
    let bent=textureLoad(behind,clamp(px+vec2i(shift),vec2i(0),most),0);
    let seen=select(plain.rgb,bent.rgb,bent.w<0.||bent.w>axial);
    let held=1.-exp(-DENSE*look.film.x*deep.x);
    let body=(layer.back*front+layer.through*held*rear)*.31831+layer.through*seen;
    let distance_to=length(p-f.eye.xyz);
    let hue=atmosphere(p,body*(1.-edge)+shine+around*edge,ray,distance_to);
    return Wet(vec4f(clamp(mix(plain.rgb,hue,cover),vec3f(0.),vec3f(65000.)),distance_to),
        vec4f(deep.yz/sum.w,.55,0.),depth_of(axial));
}
