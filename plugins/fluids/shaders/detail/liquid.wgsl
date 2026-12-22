// Full-resolution liquid surface: refine the hit, then shade refraction,
// absorption, reflection, foam and thick opaque mud from one material.
fn slopeAt(g:Grid,x:vec3f,h:f32) -> vec3f {
    let e=vec3f(h,0.,0.);
    return vec3f(surfaceAt(g,x-e.xyy)-surfaceAt(g,x+e.xyy),surfaceAt(g,x-e.yxy)-surfaceAt(g,x+e.yxy),
        surfaceAt(g,x-e.yyx)-surfaceAt(g,x+e.yyx))/g.d;
}
fn sceneAt(uv:vec2f) -> vec4f {
    let px=clamp(vec2i(uv*oe.screen.xy),vec2i(0),vec2i(oe.screen.xy)-1);
    return textureLoad(scene,px,0);
}
// Follow a reflected ray over the depth buffer for up to a few metres.
fn mirrorAt(p:vec3f,ray:vec3f,sky:vec3f,reach:f32) -> vec3f {
    var color=sky;
    var seen=false;
    // oe:repeat 14 i
    if (!seen){
        let k=(f32(i)+1.)/14.;
        let q=p+ray*reach*k*k;
        let clip=oe.clip*vec4f(q,1.);
        let uv=oe_uv(clip);
        if (clip.w>.01 && all(uv>vec2f(.01)) && all(uv<vec2f(.99))){
            let hit=sceneAt(uv);
            let gap=distance(q,oe.eye.xyz)-hit.w;
            if (gap>0. && gap<.35*reach*k+.1){
                let edge=smoothstep(0.,.12,min(min(uv.x,uv.y),min(1.-uv.x,1.-uv.y)));
                color=mix(sky,hit.rgb,edge);
                seen=true;
            }
        }
    }
    // oe:end
    return color;
}
fn liquidDetail(r:u32,uv:vec2f,stop:f32,window:vec4f) -> Detailed {
    let none=Detailed(vec4f(0.),60000.,60000.);
    if (any(uv<window.xy) || any(uv>window.zw)){return none;}
    let size=vec2f(raySize());
    let tex=clamp((uv-window.xy)/(window.zw-window.xy)*size-.5,vec2f(0.),size-1.);
    let base=vec2i(floor(tex));
    let f=fract(tex);
    var front=60000.;
    var last=0.;
    var path=0.;
    var back=0.;
    var foam=0.;
    var total=0.;
    // oe:repeat 16 i
    // A wide search keeps thin splashes whose own texel was a miss.
    let o=vec2i(i32(i&3u),i32(i>>2u))-1;
    let xy=clamp(base+o,vec2i(0),vec2i(size)-1)+vec2i(0,i32(288u*r));
    let m=textureLoad(ranges,xy,0);
    if (m.x<59000.){
        front=min(front,m.x);
        last=max(last,m.x);
        let d=abs(vec2f(o)-f);
        let w=max(0.,1.5-d.x)*max(0.,1.5-d.y)+1e-4;
        path+=w*m.z;
        back+=w*m.w;
        foam+=w*textureLoad(radiance,xy,0).x;
        total+=w;
    }
    // oe:end
    if (total<=0.){return none;}
    path/=total;
    back/=total;
    foam/=total;
    let g=gridOf(r);
    let b=80u*r;
    let ray=oe_ray(uv);
    let turnQ=spec[b+2u];
    let eye=regionPoint(r,oe.eye.xyz);
    let dir=turn(vec4f(-turnQ.xyz,turnQ.w),ray);
    let unit=min(g.d.x,min(g.d.y,g.d.z));
    let start=max(.01,front-1.2*unit);
    let step=clamp((last-front+2.4*unit)/16.,.22*unit,1.4*unit);
    var t=start;
    var before=surfaceAt(g,(eye+t*dir)/g.d);
    var peak=before;
    var at0=t;
    var found=before>=.5;
    // oe:repeat 16 i
    if (!found){
        let next=t+step;
        let v=surfaceAt(g,(eye+next*dir)/g.d);
        if (v>peak){peak=v;at0=next;}
        if (v>=.5){
            found=true;
            var lo=t;
            var hi=next;
            t=mix(lo,hi,clamp((.5-before)/max(.001,v-before),0.,1.));
            let w=surfaceAt(g,(eye+t*dir)/g.d);
            if (w<.5){lo=t;}else{hi=t;}
            t=mix(lo,hi,.5);
        }else{t=next;before=v;}
    }
    // oe:end
    var cover=1.;
    if (!found){
        cover=smoothstep(.34,.5,peak);
        t=at0;
        path=min(path,unit);
    }
    if (cover<=.004 || t>stop+.02){return none;}
    let world=oe.eye.xyz+ray*t;
    let x=(eye+t*dir)/g.d;
    // Blend a tight and a wide gradient: crisp ripples, few particle lumps.
    var n=slopeAt(g,x,.55)+1.4*slopeAt(g,x,1.15);
    n=n/max(1e-5,length(n));
    if (dot(n,dir)>0.){n=normalize(n-1.02*dir*dot(n,dir));}
    n=turn(turnQ,n);
    let tint=spec[b+13u].rgb;
    let murk=spec[b+13u].w;
    let absorb=spec[b+14u].rgb;
    let look=spec[b+15u];
    let mu=saturate(-dot(n,ray));
    let f0=pow((look.x-1.)/(look.x+1.),2.);
    let fresnel=f0+(1.-f0)*pow(1.-mu,5.)*(1.-.6*look.y);
    let lit=oe_shadow_visibility(world+.02*n,n);
    let self0=.35+.65*sunThroughLiquid(g,(eye+t*dir)+.0*n,turnQ,unit);
    let sun=max(vec3f(0.),oe.direct.rgb)*lit*self0;
    let ndl=max(0.,dot(n,oe.sun.xyz));
    let sky=oe_sample_sky(dome,tile,normalize(n+vec3f(0.,.6,0.)),5.)*oe.sky.z;
    let ambient=sky*(.45+.55*n.y*.5+.275);
    // Light scattered inside, plus a soft wrap for translucent slime.
    let wrap=max(0.,(dot(n,oe.sun.xyz)+.35)/1.35);
    let body=tint*(ambient*.9+sun*.31831*mix(wrap,ndl,look.y));
    let bent=refract(ray,n,1./max(1.0001,look.x));
    let depth=min(path,max(.02,stop-t));
    let goal=oe_uv(oe.clip*vec4f(world+bent*min(depth,1.2),1.));
    let shift=clamp(goal-uv,vec2f(-.09),vec2f(.09));
    var behind=sceneAt(uv+shift);
    if (behind.w<t){behind=sceneAt(uv);}
    let clear=exp(-path*(absorb+murk));
    var color=behind.rgb*clear+body*(1.-clear);
    let bounce=reflect(ray,n);
    var mirror=oe_sample_sky(dome,tile,bounce,look.y*5.)*oe.sky.z;
    if (look.y<.45){mirror=mirrorAt(world+.02*n,bounce,mirror,4.+.5*t);}
    let gloss=max(.03,look.y*look.y);
    let h=normalize(oe.sun.xyz-ray);
    let nh=max(0.,dot(n,h));
    let k=nh*nh*(gloss*gloss-1.)+1.;
    let sparkle=min(60.,gloss*gloss/(3.14159*k*k))*.25*ndl*fresnelAt(f0,max(0.,dot(h,oe.sun.xyz)));
    color=mix(color,mirror,fresnel)+sun*sparkle;
    // Foam is a rough white scatterer broken up by fine grain.
    let grain=noise(world*38.)*.55+noise(world*91.)*.45;
    let froth=smoothstep(.18,.85,foam*1.35+.4*(grain-.5)*step01(foam));
    color=mix(color,vec3f(.86,.9,.92)*(ambient+sun*.31831*(.35+.65*ndl)),froth*.92);
    return Detailed(vec4f(color*cover,cover),t,t);
}
fn step01(x:f32) -> f32 {return smoothstep(.02,.2,x);}
fn fresnelAt(f0:f32,c:f32) -> f32 {return f0+(1.-f0)*pow(1.-c,5.);}
// A short march towards the sun shades folds and undercuts of thick liquid.
fn sunThroughLiquid(g:Grid,p:vec3f,q:vec4f,unit:f32) -> f32 {
    let l=turn(vec4f(-q.xyz,q.w),oe.sun.xyz);
    var shade=0.;
    // oe:repeat 5 i
    let k=(f32(i)+1.3)*1.6*unit;
    shade+=smoothstep(.35,.75,surfaceAt(g,(p+k*l)/g.d));
    // oe:end
    return exp(-.7*shade);
}
