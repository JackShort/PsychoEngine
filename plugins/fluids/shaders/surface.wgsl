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
