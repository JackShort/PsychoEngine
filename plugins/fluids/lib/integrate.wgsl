fn compact() -> bool {return (oe.ids.w & 6u)==4u;}
fn windowSize() -> vec2u {return select(vec2u(512,288),vec2u(256,144),compact());}
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b:u32) -> bool {return flow[b].x>0. && flow[b].z!=2. && flow[b+15u].x==0.;}
fn toPixel(i:vec3u) -> vec2u {return i.xy+64u*vec2u(i.z%8u,i.z/8u);}
fn volumeIndex(i:vec3u) -> u32 {return i.x+64u*(i.y+64u*i.z);}
fn rotate(q:vec4f,v:vec3f) -> vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn inverse(q:vec4f) -> vec4f {return vec4f(-q.xyz,q.w);}
fn world(b:u32,p:vec3f) -> vec3f {
    return flow[b+1u].xyz+rotate(flow[b+4u],p-flow[b+2u].xyz*.5);
}
fn localPoint(b:u32,p:vec3f) -> vec3f {
    return rotate(inverse(flow[b+4u]),p-flow[b+1u].xyz)+flow[b+2u].xyz*.5;
}

// Linear X and Y inside each 64 x 64 slice. Interpolate Z explicitly.
// Centres are half a texel from tile boundaries even at u,v,w = 0 or 1.
fn atlas(source:texture_2d<f32>,layer:u32,u:vec3f) -> vec4f {
    let q=clamp(u*64.-.5,vec3f(0.),vec3f(63.));
    let a=u32(q.z)+layer*64u;
    let b=min(a+1u,layer*64u+63u);
    let left=vec2f(toPixel(vec3u(0,0,a)))+q.xy+.5;
    let right=vec2f(toPixel(vec3u(0,0,b)))+q.xy+.5;
    let inv=vec2f(1./512.,1./1024.);
    let l=textureSampleLevel(source,linearClamp,left*inv,0.);
    let r=textureSampleLevel(source,linearClamp,right*inv,0.);
    return mix(l,r,fract(q.z));
}

fn hash3(x:vec3f) -> f32 {
    var p=fract(x*vec3f(.1031,.1030,.0973));
    p+=dot(p,p.yzx+33.33);
    return fract((p.x+p.y)*p.z);
}
fn noise(x:vec3f) -> f32 {
    let i=floor(x);
    let a=fract(x);
    let w=a*a*(3.-2.*a);
    let u=vec3f(1,0,0);
    let v=vec3f(0,1,0);
    let r=vec3f(0,0,1);
    return mix(mix(mix(hash3(i),hash3(i+u),w.x),mix(hash3(i+v),hash3(i+u+v),w.x),w.y),
               mix(mix(hash3(i+r),hash3(i+r+u),w.x),mix(hash3(i+r+v),hash3(i+r+u+v),w.x),w.y),w.z);
}
fn fractal(p:vec3f) -> f32 {return .61*noise(p)+.275*noise(p.zxy*2.14+7.)+.115*noise(p.yzx*4.98-3.);}

// The committed liquid field supplies surface drift. Horizontal interpolation
// uses four grid taps on the nearest layer, even on a one-layer shallow bed.
fn localDrift(b:u32,u:vec3f) -> vec2f {
    let count=vec3u(flow[b+3u].xyz);
    let pos=clamp(u*vec3f(count)-.5,vec3f(0.),vec3f(count)-1.);
    let index=vec3u(pos+vec3f(0.,.5,0.));
    let blend=fract(pos.xz);
    var velocity=vec2f(0.);
    // oe:repeat 4 i
    let off=vec3u(i&1u,0,i>>1u);
    let near=min(index+off,count-1u);
    let cell=near.x+count.x*(near.y+near.z*count.y);
    let w=select(1.-blend,blend,off.xz>vec2u(0));
    velocity+=flow[b+16u+2u*cell].xz*(w.x*w.y);
    // oe:end
    return velocity;
}
// Difference between the two nearest warped thermal islands. Crack width
// follows local strain and falls away over a cooled, rough rind.
fn rind(p:vec2f,seed:f32,vigor:f32,thickness:f32) -> vec3f {
    let f=vec3f(p.x,seed,p.y);
    let ridges=fractal(f*4.2);
    let minor=noise(f.zxy*18.+2.31*ridges);
    let grit=noise(f*49.-.48);
    let a=p*vec2f(3.7,4.09)+1.57*vec2f(ridges,noise(f*4.4+23.))
        +.32*vec2f(minor,noise(f.yzx*16.))+.077*grit;
    let tile0=floor(a);
    let q=fract(a);
    var pair=vec2f(8.);
    // oe:repeat 9 i
    let off=vec2f(f32(i%3u),f32(i/3u))-1.;
    let cell=vec3f(tile0+off,seed);
    let jitter=vec2f(hash3(cell),hash3(cell+99.));
    let d=q-off-.13-.74*jitter;
    let metric=dot(d,d);
    pair=vec2f(min(pair.x,metric),max(pair.x,min(pair.y,metric)));
    // oe:end
    let gap=sqrt(pair.y)-sqrt(pair.x);
    let exposure=saturate(-.18+.32*vigor+.66*ridges+.14*minor+.39*thickness);
    let strain=smoothstep(.24,.69,ridges*.62+.14*minor+.36*vigor+.25*thickness);
    let core=1.-smoothstep(.012,.018+.245*exposure*strain,gap);
    let margin=1.-smoothstep(.015,.048+.45*exposure,gap);
    let grain=pow(saturate(.53*minor+.47*grit),3.);
    let edge=1.-smoothstep(.0,.024+.042*exposure,abs(minor-.4-.13*ridges));
    let thermal=clamp(.084*grain+.049*exposure+.28*margin+.69*core+.24*edge*margin+.22*strain*strain*margin,.0,1.3);
    return vec3f(thermal,grain,ridges);
}
fn incandescent(b:u32,p:vec3f,u:vec3f,t:f32,sample0:vec4f,tint:vec3f) -> vec3f {
    // Two overlapping advections fade to zero before their phase resets.
    // They never depend on a frame count or presentation history.
    let velocity=localDrift(b,u);
    let speed=length(velocity);
    let drift=velocity/max(1.,speed*.8);
    let a=fract(t*.695)-.5;
    let c=fract(t*.695+.5)-.5;
    let seed=fract(flow[b+2u].w*.0017)*12.;
    let vigor=smoothstep(.08,1.46,speed);
    let thickness=smoothstep(.002,.065,sample0.w);
    // An oblique projection keeps detail on the vertical sides of a
    // sheet, including the exposed cut face at the edge of a region.
    let film=p.xz+vec2f(-.62,.44)*p.y;
    let first=rind(film-1.44*a*drift,seed,vigor,thickness);
    let second=rind(film-1.44*c*drift,seed+3.17,vigor,thickness);
    let phase=smoothstep(.025,.975,abs(a)*2.);
    let body=mix(first,second,phase);
    let source=body.x*vec3f(1.1,.017,.003)+pow(body.x,3.)*vec3f(2.19,1.05,.26);
    let glass=vec3f(.016,.012,.014)*(.47+body.y*2.+.35*body.z);
    return (source*vec3f(.55+.45*tint.x,.17+2.9*tint.y,.15+1.22*tint.z)+glass)*(.57+.43*thickness);
}
// Search the opaque scene along the reflected direction. Reject occluder
// discontinuities, hits behind the eye and out-of-viewport rays. The caller
// retains physical sky lighting at those locations.
fn localReflection(origin:vec3f,dir:vec3f,hit:f32,base:vec3f,rough:f32) -> vec3f {
    var bracket=vec4f(0.);
    let step=max(.028,.011*hit);
    var d=step;
    var jump=step;
    var last=-1.;
    var prevDist=0.;
    var seek=true;
    // Scale the signed depth by the measured scene distance. For a plane
    // this is affine along the world ray, even at grazing angles.
    // oe:repeat 10 i
    if (seek){
        let p=origin+d*dir;
        let clip=oe.clip*vec4f(p,1.);
        let uv=oe_uv(clip);
        if (clip.w<=.01 || any(uv<=vec2f(0.)) || any(uv>=vec2f(1.))){
            seek=false;
        }else{
            let tap=opaque(uv);
            let delta=length(p-oe.eye.xyz)/max(.001,tap.w)-1.;
            if (delta>=0. && last<0.){
                bracket=vec4f(prevDist,d,last,delta);
                seek=false;
            }
            last=delta;
        }
        prevDist=d;
        jump*=1.54;
        d+=jump;
    }
    // oe:end
    if (bracket.y<=0.){return base;}
    // One bounded correction handles curved walls and neighbouring objects.
    var color=base;
    // oe:repeat 2 j
    let fraction=saturate(-bracket.z/max(.00001,bracket.w-bracket.z));
    let t=mix(bracket.x,bracket.y,fraction);
    let point=origin+t*dir;
    let v=oe_uv(oe.clip*vec4f(point,1.));
    let projected=opaque(v);
    let delta=length(point-oe.eye.xyz)/max(.001,projected.w)-1.;
    let edge=min(min(v.x,v.y),min(1.-v.x,1.-v.y));
    let crossing=smoothstep(step*.30,step*1.2,t);
    let confidence=crossing*smoothstep(.005,.082,edge)*(1.-smoothstep(.01,.054,abs(delta)));
    color=mix(base,projected.rgb,.91*confidence*(1.-rough*.8));
    if (delta<0.){
        bracket=vec4f(t,bracket.y,delta,bracket.w);
    }else{
        bracket=vec4f(bracket.x,t,bracket.z,delta);
    }
    // oe:end
    return color;
}

fn liquidNormal(layer:u32,u:vec3f,size:vec3f,ray:vec3f) -> vec3f {
    let h=.74/64.;
    let x=vec3f(h,0,0);
    let y=vec3f(0,h,0);
    let z=vec3f(0,0,h);
    let grad=vec3f(
        atlas(lit,layer,u+x).x-atlas(lit,layer,u-x).x,
        atlas(lit,layer,u+y).x-atlas(lit,layer,u-y).x,
        atlas(lit,layer,u+z).x-atlas(lit,layer,u-z).x
    )/size;
    let n=rotate(flow[848u*layer+4u],grad);
    return select(-ray,normalize(n),dot(n,n)>1e-10);
}

fn interfaceNormal(layer:u32,ray:vec3f,point:vec3f,sample0:vec4f) -> vec3f {
    let b=layer*848u;
    let p=localPoint(b,point);
    let size=flow[b+2u].xyz;
    let u=p/size;
    let absorption=flow[b+6u];
    var n=liquidNormal(layer,u,size,ray);
    let time=flow[b+8u].w/60.;
    let waves=vec3f(sin(76.*p.z-46.*p.x+4.*time),0.,cos(69.*p.x+42.*p.z+2.5*time));
    n=normalize(n+.011*waves);
    if (flow[b].y>=4. && absorption.w<.05){
        // Small ripples in the free jet. Keep the pool normal intact and
        // use the local splat support as the envelope of the disturbance.
        let exposed=smoothstep(.018,.11,p.y-flow[b+8u].x)*smoothstep(.14,.39,sample0.z);
        let radius=vec3f(73.,43.,71.)*p;
        let wavelet=sin(radius.yzx+radius.zxy*.53-time*vec3f(2.7,7.3,5.1)
                      +.82*sin(radius*1.52+time*4.9));
        n=normalize(n+.086*exposed*rotate(flow[b+4u],wavelet));
    }
    if (dot(n,ray)>0.){n=-n;}
    return n;
}

fn opaque(uv:vec2f) -> vec4f {
    let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
    return textureLoad(scene,px,0);
}
fn gasRadiance(b:u32,ray:vec3f,m:vec4f,u:vec3f) -> vec3f {
    let mat=flow[b+5u];
    let phase=.65+.58*pow(max(dot(ray,oe.sun.xyz),0.),5.);
    let scat=mat.rgb*flow[b+7u].z;
    let sun=.31*phase*m.z*max(vec3f(0.),oe.direct.rgb);
    let ambient=.17*vec3f(.79,.89,1.18)*oe.sky.z;
    var heat=saturate(m.y);
    if (flow[b+6u].w>2. && mat.x>1.1*mat.z && heat>.01){
        // Resolve small temperature pockets after interpolation so the
        // luminous sheet survives the finite spatial bandwidth of the atlas.
        let point=u*flow[b+2u].xyz;
        let rise=vec3f(.059,1.13,.03)*flow[b+8u].w/60.;
        let wisps=noise((point-rise)*vec3f(16.,7.,14.)+vec3f(0.28,0.,0.34)*sin(point.zxy*17.));
        heat=saturate(heat*(.26+1.39*wisps));
    }
    // Normalized heat is a material control, not a temperature in kelvin.
    // Cooler gas scatters ambient light while hot cores reach a pale gold.
    let fire=vec3f(2.33,.027+1.02*pow(heat,3.2),.004+.21*pow(heat,6.))
            *smoothstep(.067,.45,heat);
    let plasma=mat.rgb*(.5+heat)+vec3f(.11,.56,.47)*heat*heat;
    let incandescence=mix(plasma,fire,smoothstep(1.1,1.58,mat.x/max(.01,mat.z)));
    let emission=flow[b+6u].w*heat*incandescence;
    return scat*(sun+ambient)+emission;
}
struct Illumination {diffuse:vec3f,mirror:vec3f}
fn glossy(ray:vec3f,n:vec3f,rough:f32,direct:Illumination) -> vec3f {
    let reflectRay=reflect(ray,n);
    let reflected=oe_sample_sky(dome,tile,reflectRay,rough*5.);

    return reflected*oe.sky.z+direct.mirror*mix(3.8,.77,rough);
}
fn liquidRadiance(layer:u32,uv:vec2f,ray:vec3f,hit:f32,path:f32) -> vec3f {
    let b=848u*layer;
    let size=flow[b+2u].xyz;
    let point=oe.eye.xyz+ray*hit;
    let p=localPoint(b,point);
    let u=p/size;
    let tint=flow[b+5u];
    let absorption=flow[b+6u];
    let gloss=flow[b+7u];
    let sample0=atlas(lit,layer,u);
    let time=flow[b+8u].w/60.;
    let n=interfaceNormal(layer,ray,point,sample0);
    let mu=saturate(-dot(n,ray));
    let f0=(gloss.x-1.)/(gloss.x+1.);
    let fresnel=f0*f0+(1.-f0*f0)*pow(1.-mu,5.);
    let incident=liquidLight(point,n,ray,gloss.y);
    var reflection=glossy(ray,n,gloss.y,incident);
    if (absorption.w<.01 && mu<.89){
        reflection=localReflection(point+.006*n,reflect(ray,n),hit,reflection,gloss.y);
    }
    let bent=refract(ray,n,1./gloss.x);
    let glass=oe_uv(oe.clip*vec4f(point+bent*min(path,.64),1.));
    let offset=clamp(glass-uv,vec2f(-.055),vec2f(.055));
    let shifted=opaque(uv+offset);
    let behind=select(opaque(uv).rgb,shifted.rgb,shifted.a>hit);
    let opacity=exp(-path*(absorption.rgb+.48*tint.w));
    let illumination=vec3f(.28)+.24*incident.diffuse;
    var diffuse=mix(tint.rgb*illumination,behind,opacity);
    diffuse=mix(diffuse,vec3f(.88,.95,1.1)*illumination,.89*saturate(sample0.y));
    if (absorption.w>0.){
        let hot=incandescent(b,p,u,time,sample0,tint.rgb);
        diffuse=mix(diffuse,vec3f(.046,.032,.025),smoothstep(.32,1.7,absorption.w));
        diffuse+=absorption.w*hot;
    }
    let rim=max(0.,.14*(1.-gloss.y)-fresnel);
    let glitter=sample0.z*.029*select(0.,1.,flow[b].y>=4.);
    return mix(diffuse,reflection,clamp(fresnel+rim+glitter,0.,.91));
}

fn liquidLight(p:vec3f,n:vec3f,ray:vec3f,rough:f32) -> Illumination {
    let energy=oe.direct.rgb;
    let lobe=pow(max(0.,dot(reflect(ray,n),oe.sun.xyz)),mix(520.,18.,rough));
    return Illumination(energy*max(.08,dot(n,oe.sun.xyz)),energy*lobe);
}

// Neighbouring lanes evaluate one contiguous ray. Parallel ordered reduction
// integrates gas transmittance or finds the first liquid surface and path.
var<workgroup> segment:array<vec4f,128>;
var<workgroup> response:array<vec4f,128>;
fn spanOf(b:u32,ray:vec3f,stop:f32) -> vec2f {
    let eye=localPoint(b,oe.eye.xyz);
    let d=rotate(inverse(flow[b+4u]),ray);
    let inv=1./select(d,vec3f(.000001),abs(d)<vec3f(.000001));
    let a=-eye*inv;
    let z=(flow[b+2u].xyz-eye)*inv;
    let lo=min(a,z);
    let hi=max(a,z);
    let start=max(max(lo.x,lo.y),max(.001,lo.z));
    let end=min(min(hi.x,hi.y),min(stop,hi.z));
    return vec2f(start,end);
}
// Reconstruct the occluder where the coarse ray actually falls. A
// nearest full-resolution texel can lie on either side of a thin film.
fn surfaceStop(uv:vec2f) -> f32 {
    let q=uv*oe.screen.xy-.5;
    let anchor=opaque(uv).w;
    let high=vec2i(oe.screen.xy)-1;
    let corner=vec2i(floor(q));
    var depth=0.;
    // oe:repeat 4 i
    let off=vec2i(i32(i&1u),i32(i>>1u));
    let weight=select(1.-fract(q),fract(q),off>vec2i(0));
    let d=textureLoad(scene,clamp(corner+off,vec2i(0),high),0).w;
    depth+=weight.x*weight.y*select(anchor,d,abs(d-anchor)<anchor*.023);
    // oe:end
    return min(depth,60000.);
}
@compute @workgroup_size(64,2,1)
fn cs_main(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) lane:vec3u){
    let layer=group.z;
    let b=layer*848u;
    let j=lane.x;
    let ix=j+64u*lane.y;
    let px=vec2u(group.x*2u+lane.y,group.y);
    let pixel=px+vec2u(0,layer*288u);
    let size=windowSize();
    if (2u*group.x>=size.x || group.y>=size.y){return;}
    if (!enabled(b)){return;}
    let uv=(vec2f(px)+.5)/vec2f(size);
    let ray=oe_ray(uv);
    if (j==0u){segment[ix].x=surfaceStop(uv);}
    workgroupBarrier();
    let stop=segment[lane.y*64u].x;
    workgroupBarrier();
    let span=spanOf(b,ray,stop);
    let gas=flow[b].y<3.;
    let count=select(64u,32u,compact());
    let step=(span.y-span.x)/f32(count);
    var m=vec4f(0.);
    var optical=vec4f(0.);
    if (j<count && step>0.){
        let shallow=flow[b].y==3.;
        let distance=span.x+(f32(j)+select(.5,.997,shallow))*step;
        let u=localPoint(b,oe.eye.xyz+ray*distance)/flow[b+2u].xyz;
        let tap=atlas(lit,layer,u);
        if (gas){
            let tau=max(0.,flow[b+5u].w*tap.x*step);
            let coverage=1.-exp(-tau);
            m=vec4f(coverage*gasRadiance(b,ray,tap,u),tau);
            let fraction=(f32(j)+.5)/f32(count);
            optical=coverage*vec4f(tap.z,fraction,fraction*fraction,1.);
        }else{
            m=vec4f(tap.x,distance,tap.w,step);
        }
    }
    segment[ix]=m;
    response[ix]=optical;
    workgroupBarrier();
    if (!gas){
        // A lane's first interval starts at the entry point. Never mix in
        // another ray when the preceding workgroup index belongs to lane 0.
        let prev=segment[ix-min(1u,j)].x;
        let ratio=clamp(prev/max(1e-6,prev-m.x),0.,1.);
        let hit=select(m.y-step*(1.-ratio),span.x,j==0u);
        // Detect both ends of a sub-voxel film in one interval.
        // A thin wet front may lie wholly between successive samples.
        let shallow=flow[b].y==3.;
        // The last sample uses a half-precision scene depth. Allow its
        // quantization interval when a film touches the solid beneath it.
        let allowance=select(0.,stop*.00055+.0002,shallow&&j+1u==count);
        let inside=m.x<=allowance &&(!shallow || (m.z>.0003 && (prev>0.||m.x+m.z>=-.003)));
        let coverage=select(1.,max(.03,1.-ratio),shallow&&prev>0.);
        let amount=select(0.,step*coverage,m.w>0.&&inside);
        m=vec4f(select(1e8,hit,amount>0.),0.,amount,0.);
    }
    workgroupBarrier();
    segment[ix]=m;
    workgroupBarrier();
    // oe:repeat 6 t
    let stride=1u<<t;
    if (j%(2u*stride)==0u){
        let nearPart=segment[ix];
        let farPart=segment[ix+stride];
        if (gas){
            let transmittance=exp(-nearPart.w);
            segment[ix]=vec4f(nearPart.rgb+transmittance*farPart.rgb,nearPart.w+farPart.w);
            response[ix]+=transmittance*response[ix+stride];
        }else{
            segment[ix]=vec4f(min(nearPart.x,farPart.x),0.,nearPart.z+farPart.z,0.);
        }
    }
    workgroupBarrier();
    // oe:end
    if (j==0u){
        let total=segment[ix];
        var color=vec4f(0.);
        var metrics=vec4f(60000.,stop,0.,0.);
        var visibility=vec4f(0.);
        if (step>0.){
            metrics.z=f32(count);
            if (gas && total.w>0.){
                let alpha=1.-exp(-total.w);
                color=vec4f(total.rgb,alpha);
                metrics.x=span.x;
                metrics.w=min(60000.,total.w);
                let moments=response[ix];
                let weight=max(1.e-6,moments.w);
                let fraction=clamp(moments.y/weight,0.,1.);
                let width=sqrt(max(0.,moments.z/weight-fraction*fraction));
                let center=mix(span.x,span.y,fraction);
                visibility=vec4f(moments.x,center*weight,width*(span.y-span.x)*weight,moments.w);
            }else if (!gas && total.z>0.){
                color=vec4f(liquidRadiance(layer,uv,ray,total.x,total.z),1.);
                metrics.x=total.x;
                metrics.w=min(60000.,total.z);
            }
        }
        textureStore(radiance,pixel,clamp(color,vec4f(0.),vec4f(60000.)));
        textureStore(ranges,pixel,metrics);
        textureStore(scattering,pixel,clamp(visibility,vec4f(),vec4f(60000.)));
    }
}
