// Scene-linear light. Simple procedural skies may leave oe.direct unset.
fn irradiance() -> vec3f {
    let day = smoothstep(-.09,.12,oe.sun.y);
    let sunColor = mix(vec3f(1.,.62,.34),vec3f(1.,.963,.88),smoothstep(.03,.3,oe.sun.y));
    return select(sunColor*day*oe.sun.w, oe.direct.rgb, any(oe.direct > vec4f()));
}
fn ambientSky() -> vec3f {
    let intensity = select(.045+.955*smoothstep(-.11,.22,oe.sun.y),oe.direct.w,any(oe.direct>vec4f()));
    return vec3f(.39,.52,.64)*intensity*oe.tint.xyz;
}
fn skyRay(ray:vec3f,blur:f32)->vec3f {
    let d = normalize(vec3f(ray.x,max(.009,ray.y),ray.z));
    let sky = oe_sample_sky(dome,oRepeat,d,blur);
    // In simple skies the legacy atmospheric draw has no incident-light
    // panorama. Use its projected clear-sky pixels where available and a
    // hemispheric approximation elsewhere.
    let strength = 1.-smoothstep(.015,.72,d.y);
    let albedo = mix(vec3f(.56,.68,.84),vec3f(1.25,1.14,1.02),strength);
    let overcast = ambientSky() * albedo;
    var fallback = overcast;
    let proj = oe.clip * vec4f(d,0.);
    let uv = oe_uv(proj);
    if (proj.w>.02 && all(uv>vec2f(.0)) && all(uv<vec2f(1.))) {
        let sample = sceneAt(uv);
        let edge = min(uv,1.-uv);
        let weight = smoothstep(.0,.09,min(edge.x,edge.y))*smoothstep(380.,650.,sample.a);
        fallback = mix(overcast,sample.rgb,weight);
    }
    let useSky = any(oe.direct>vec4f()) || oe.sky.x > .5;
    return select(fallback,sky,useSky);
}
fn sceneAt(uv:vec2f)->vec4f {
    let pix = vec2i(clamp(uv*oe.screen.xy,vec2f(0.),oe.screen.xy-1.));
    return textureLoad(sceneColor,pix,0);
}
fn power5(x:f32)->f32 {
    let x2=x*x;
    return x2*x2*x;
}
// A dielectric microfacet response for unit incident radiance.
// The direction, angle and irradiance belong to the same source.
fn interfaceLobe(n:vec3f,v:vec3f,l:vec3f,noL:f32,alpha:f32)->f32 {
    let halfDir = (v+l)/max(.001,length(v+l));
    let noH = clamp(dot(n,halfDir),0.,1.);
    let noV = max(dot(n,v),.014);
    let a2 = alpha*alpha;
    let f = noH*noH*(a2-1.)+1.;
    let d = a2/(3.141593*f*f);
    let visibility = .5/max(.0001,
        noL*sqrt(noV*noV*(1.-a2)+a2) + noV*sqrt(noL*noL*(1.-a2)+a2));
    let fresnel = .02037+.97963*power5(1.-clamp(dot(v,halfDir),0.,1.));
    return min(18., d*visibility*noL*fresnel);
}

struct SurfaceLight {
    diffuse:vec3f, specular:vec3f,
}
fn harbourLight(p:vec3f,n:vec3f,v:vec3f,rough:f32)->SurfaceLight {
    var total=SurfaceLight(vec3f(),vec3f());
    // The published radiance includes falloff, cone and occlusion.
    // oe:repeat 8 i
    let beam=oe_local_light(p,n,i);
    if (beam.source>0u && beam.cosine>0.) {
        total.diffuse+=beam.radiance*beam.cosine;
        total.specular+=beam.radiance*interfaceLobe(n,v,beam.wi,beam.cosine,rough);
    }
    // oe:end
    return total;
}
fn surfaceSun(n:vec3f,v:vec3f,alpha:f32)->vec3f {
    return irradiance()*interfaceLobe(n,v,oe.sun.xyz,max(0.,dot(n,oe.sun.xyz)),alpha);
}

// The offshore lanes carry horizontal pressure velocity in metres per
// second. Never read the near-shore discharge as momentum, even when a
// bilinear tap straddles a bank. The exposed fraction follows the shell.
fn washCurrent(p:vec2f,exposed:f32)->vec2f {
    let sample = textureSampleLevel(flow,oClamp,coastUV(p),0.);
    return select(vec2f(0.),sample.yz,sample.w<-.9999)*exposed*coastFade(p);
}
// Two short material traces meet with zero derivative at their resets.
// A single trace integrated from t=0 stretches a texture indefinitely in
// shear. Each half-cycle here is shorter than a crest's overturning time.
fn washTrace(seconds:f32)->vec3f {
    let period = .76;
    let t = fract(seconds/period);
    return vec3f((t-.5)*period,(fract(t+.5)-.5)*period,smoothstep(.0,.5,abs(t-.5)));
}
// A narrow layer of aerated wash overlaps a wet shell and the water below.
// Both faces use the same advected coordinates at the intersection. A
// height-dependent domain warp bends the climbing tips into short curls.
fn entrained(footprint:f32, wash:f32, bubblesAt:f32) -> f32 {
    return footprint*smoothstep(.18,.88,wash)*smoothstep(.15,.65,bubblesAt);
}
fn washFilm(color:vec3f,atShell:vec3f,dh:f32,power:f32,metres:f32,exposed:f32,totalIncident:vec3f) -> vec3f {
    let drift = sea[1].zw+.024*sea[0].z*sea[1].xy;
    let p=atShell.xz;
    let at = p - sea[0].y*drift;
    let flowAt = washCurrent(p,exposed);
    let trace = washTrace(sea[0].y);
    let a = textureSampleLevel(bubbles,oRepeat,(at-flowAt*trace.x)*.151,0.);
    let b = textureSampleLevel(bubbles,oRepeat,(at-flowAt*trace.y)*.151,0.);
    let eddy = mix(a,b,trace.z);
    let warp = textureSampleLevel(bubbles,oRepeat,at*.341+vec2f(.19,-.25)*dh,0.);
    let change = (.18+.74*dh)*(warp.xy-.5);
    let foam = textureSampleLevel(bubbles,oRepeat,(at+change)*.523+vec2f(-.45,.26)*dh,0.);
    let resolution = 1.-smoothstep(.018,.14,metres);
    // Retained bubbles limit the rise on a receding wet shell.
    // Erode the tips while keeping the base connected to the sea.
    let roll = .43*eddy.x+.57*warp.y;
    let fleck = smoothstep(.19,.71,roll+resolution*(.47*(foam.x-.5)+.25*(foam.z-.30)));
    let rise = .046+.56*power*fleck;
    let edge = 1.-smoothstep(.31*rise,rise+.04,dh);
    let bubblesLit=ambientSky()*.92 + totalIncident*.112;
    let lace = edge*power*(.13+.59*fleck);
    return mix(color,bubblesLit,lace);
}
