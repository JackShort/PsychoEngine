// Grid indices correspond to the nodes, not the corners of texture pixels.
// The ABI sampler is linear and periodic. Explicit LOD also works in vertices.
fn waves(p:vec2f)->vec4f {
    let halfTexel = vec2f(.5 / 128.);
    return textureSampleLevel(fftLong, oRepeat, p/192. + halfTexel, 0.)
         + textureSampleLevel(fftMid, oRepeat, p/48. + halfTexel, 0.)
         + textureSampleLevel(fftShort, oRepeat, p/8. + halfTexel, 0.);
}

// Grid nodes run from (-64, -64) to (63.5, 63.5) metres. The final 6 m
// absorb outgoing interactions and cross-fade corrections to the open FFT.
fn coastUV(p:vec2f)->vec2f { return (p + 64.25) / 128.; }
fn coastFade(p:vec2f)->f32 {
    let r = abs(p + .25);
    return 1. - smoothstep(57.5,63.75,max(r.x,r.y));
}
fn coastal(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(coast,oClamp,coastUV(p),0.);
}
fn interaction(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(wake,oClamp,coastUV(p),0.);
}
fn seafloor(p:vec2f)->f32 {
    let g = clamp((p + 64.) * 2., vec2f(0.),vec2f(255.));
    let i = min(vec2u(g),vec2u(254u));
    let a = g-vec2f(i);
    let j = i.y*256u + i.x;
    return mix(mix(bed[j],bed[j+1u],a.x),mix(bed[j+256u],bed[j+257u],a.x),a.y);
}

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

// Drying sand remains visible above the retreating waterline. Test recovered
// scene positions against the public terrain, not a screen-space depth edge.
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) frag:vec4f)->@location(0) vec4f {
    let uv = frag.xy*oe.screen.zw;
    let raw = sceneAt(uv);
    let eye = oe.eye.xyz;
    let ray = oe_ray(uv);
    let p = eye + ray*raw.a;
    // Reconstruct geometric slope from the composed scene. The steep
    // shell can hold climbing froth, while the sea itself already has
    // bubbles. A smooth incidence gate keeps shoals and decks clear.
    let g = cross(dpdx(p),dpdy(p));
    let upright = 1.-smoothstep(.44,.82,abs(g.y)/max(1.e-8,length(g)));
    let height = sea[0].x+waves(eye.xz).x+coastal(eye.xz).x;
    if (eye.y < height) {
        let fog = exp(-vec3f(.41,.172,.119)*max(0.,raw.a));
        return vec4f(mix(ambientSky()*vec3f(.03,.13,.17),raw.rgb,fog),raw.a);
    }
    if (raw.a<=0. || max(abs(p.x),abs(p.z))>64. || abs(p.y-sea[0].x)>5.) {return raw;}
    let k = coastal(p.xz);
    var fringe=vec3f();
    var coatTint=vec3f();
    // A wet contact fringe climbs the shell only in aerated wash.
    // Reconstruct the visible point against the local displaced water
    // and carry the same sub-grid bubbles along the surface current.
    if (sea[5].x>.5 && k.z>.10 && upright>.01) {
        let plane = smoothstep(.0,1.,textureSampleLevel(waterplane,oClamp,coastUV(p.xz),0.).z);
        if (plane<.96) {
            let local = interaction(p.xz);
            let area = upright*(1.-plane)*smoothstep(.08,.4,local.w);
            let wash = entrained(area,local.z,k.z);
            let dh = p.y - (sea[0].x+k.x+waves(p.xz).x);
            if (wash>.01 && dh>-.03 && dh<1.6) {
                // Backscatter from the neighbouring aerated water gives
                // the wet planks a broad, low gloss. Reject unrelated
                // geometry and distant sunlight across a depth break.
                let lift = max(.0,dh);
                let along = -ray.xz/max(.12,length(ray.xz));
                let source = p + vec3f(along.x,.0,along.y)*(.36+lift)
                               - vec3f(0.,lift,0.);
                let clip = oe.clip*vec4f(source,1.);
                let screen = oe_uv(vec4f(clip.xyz,max(.01,clip.w)));
                let reflected = sceneAt(screen);
                let err = abs(reflected.a-length(source-eye));
                let margin = min(screen,1.-screen);
                let confidence = (1.-smoothstep(.22,1.44,err))
                               * smoothstep(.0,.04,min(margin.x,margin.y))
                               * smoothstep(.02,.14,clip.w);
                let ambient = ambientSky();
                let bounded = min(reflected.rgb,ambient*2.+irradiance()*.24);
                let light = mix(ambient,bounded,confidence);
                let damping = 1.-smoothstep(.0,1.6,lift);
                let coat = mix(raw.rgb,.76*raw.rgb+.18*light,wash*damping);
                fringe=vec3f(lift,wash,plane);
                coatTint=coat;
            }
        }
    }
    if (fringe.y==0. && (k.w<.02 || abs(p.y-seafloor(p.xz))>.14 || p.y+.03<sea[0].x+k.x+waves(p.xz).x)) {
        return raw;
    }
    let n = select(vec3f(0.,1.,0.),-ray,fringe.y>0.);
    let gloss = (.04+.75*power5(1.-clamp(-ray.y,0.,1.)));
    let lamps = harbourLight(p,n,-ray,.14);
    if (fringe.y>0.) {
        let incoming=irradiance()*oe_shadow_visibility(p,n)+lamps.diffuse;
        return vec4f(washFilm(coatTint,p,fringe.x,fringe.y,raw.a*oe.screen.w,fringe.z,incoming),raw.a);
    }
    let sheen = skyRay(reflect(ray,n),.88)*gloss + surfaceSun(n,-ray,.14)*oe_shadow_visibility(p,n) + lamps.specular;
    let damp = raw.rgb*.53+sheen*.47;
    return vec4f(mix(raw.rgb,damp,clamp(k.w,0.,1.)),raw.a);
}
