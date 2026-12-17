struct SeaVertex {
    @builtin(position) clip:vec4f,
    @location(0) pos:vec3f,
    @location(1) speed:f32,
}

// Concentric, logarithmic rings grow with distance from the camera.
// Allocate more azimuth samples to the view wedge except when looking
// near vertical. A ring at r=0 always closes the patch beneath the camera.
@vertex fn vs_main(@builtin(vertex_index) v:u32) -> SeaVertex {
    let corners = array(vec2u(0,0),vec2u(1,0),vec2u(0,1),
                        vec2u(0,1),vec2u(1,0),vec2u(1,1));
    let size = oe_params.xy;
    let square = v/6u;
    let cell = vec2u(square%size.x,square/size.x) + corners[v%6u];
    let st = vec2f(cell)/vec2f(size);
    let look = oe_ray(vec2f(.5));
    var forward = look.xz/max(1e-6,length(look.xz));
    if (length(look.xz)<1e-4) { forward=vec2f(1.,0.); }
    let arc = mix(1.49,3.14159265,smoothstep(.32,.75,abs(look.y)));
    let angle = (2.*st.x-1.)*arc;
    let datum = sea[0].x;
    let base = clamp(2.+abs(oe.eye.y-datum)*.21,2.,250.);
    let radius = base * (exp2(st.y*log2(1.+2048./base))-1.);
    let spot = oe.eye.xz + radius * (cos(angle)*forward + sin(angle)*vec2f(-forward.y,forward.x));
    let ocean = waves(spot);
    let depthOffset = coastal(spot).x;
    // Remove unresolved capillary displacement at the swash front. Sampling
    // *thickness* at the same resolution as bathymetry prevents a short wave
    // inside one 50 cm cell from lifting a detached sheet over dry ground.
    let film = interaction(spot).w;
    let shallow = coastFade(spot)*(1.-smoothstep(.021,.34,film));
    let signedDepth = textureSampleLevel(drive,oClamp,coastUV(spot),0.).z;
    let sheet = film-signedDepth-.005*(1.-smoothstep(.0,.025,film));
    let displacement = mix(ocean.x+depthOffset,sheet,shallow);
    let height = datum + displacement*(1.-smoothstep(80.,650.,radius));
    let pos = vec3f(spot.x,height,spot.y);
    let speed = ocean.y + interaction(spot).y;
    return SeaVertex(oe.clip*vec4f(pos,1.),pos,speed);
}
// March the reflected ray through the opaque HDR distance layer. Fade at
// silhouettes, on a miss or outside the view, retaining sky for the residual.
fn localMirror(p:vec3f,r:vec3f,background:vec3f)->vec3f {
    let stepV = oe.clip*vec4f(r,0.);
    let initial = oe.clip*vec4f(p,1.);
    if (r.y < .012 || initial.w > 145.) {return background;}
    var found = vec4f();
    var last = .03;
    // oe:repeat 9 i
    let t = .22 + .155*f32(i*i) + .016*f32(i*i*i);
    let h = initial + t*stepV;
    let uv = oe_uv(h);
    if (found.w == 0. && all(uv>vec2f(0.)) && all(uv<vec2f(1.)) && h.w>.04) {
        let sample = sceneAt(uv);
        let through = length(p+r*t-oe.eye.xyz)-sample.w;
        let span = t-last;
        if (through >= -.025 && through < span+.32 && sample.a>.02) {
            let edge = min(uv,1.-uv);
            let visibility = smoothstep(.0,.06,min(edge.x,edge.y));
            let confidence = 1.-smoothstep(span-.06,span+.32,through);
            found = vec4f(sample.rgb,visibility*confidence);
        }
    }
    last = t;
    // oe:end
    return mix(background,found.rgb,found.w);
}

fn bubbleSheet(q:vec2f,drift:vec2f)->vec3f {
    let core = textureSampleLevel(bubbles,oRepeat,q*.084+drift,0.);
    let fingers = textureSampleLevel(bubbles,oRepeat,q*.192+.42*(core.yx-.5),0.);
    let froth = textureSampleLevel(bubbles,oRepeat,q*.44+.30*(fingers.xy-.5),0.);
    return vec3f(.58*fingers.x+.42*core.x,.7*core.y+.3*fingers.y,froth.z);
}
fn froth(p:vec2f, cap:f32, slope:vec2f, metres:f32, wash:f32)->f32 {
    if (cap<.016) {return 0.;}
    let w = sea[1].xy;
    let q = p-sea[0].y*(sea[1].zw+.024*sea[0].z*w);
    let coords = vec2f(dot(w,q),dot(vec2f(-w.y,w.x),q));
    let uv = mix(q,coords,.999*min(length(w),1.))*vec2f(.072,.145);
    let swirls = textureSampleLevel(bubbles,oRepeat,uv,0.);
    let fibres = textureSampleLevel(bubbles,oRepeat,uv*2.67 + swirls.xy*.21 + slope*.063,0.);
    let cells = textureSampleLevel(bubbles,oRepeat,uv*6.78 + fibres.xy*.23,0.);
    let detail = (.5-swirls.r)*1.65 + (.5-fibres.g)*1.33
               + (.5-cells.r)*.79 + .13*(fibres.b-.3)+.13*(cells.b-.3);
    let d = 1.-smoothstep(.035,.23,metres);
    // Bubbles in the turbulent wash gather in long, wind-strained
    // filaments. Advect them in the foam frame, independent of the helm.
    var streak = 0.;
    if (wash>.025 && d>.0) {
        let jets = textureSampleLevel(bubbles,oRepeat,
            uv*vec2f(.85,3.96)+(swirls.yx-.5)*.42+(fibres.xy-.5)*.21,0.);
        streak = smoothstep(.025,.92,wash)*(2.07*(jets.x-.52)+.18*(jets.z-.33));
    }
    let coverage = smoothstep(.46,.83,cap + d*(detail+streak));
    return min(.98, coverage*(.53+.31*cap)+.064*cap);
}
fn filmLevel(p:vec2f)->f32 {
    let uv = coastUV(p);
    return textureSampleLevel(wake,oClamp,uv,0.).w-textureSampleLevel(drive,oClamp,uv,0.).z;
}
@fragment fn fs_main(v:SeaVertex) -> OESurface {
    let p = v.pos;
    let dist = max(.001,distance(oe.eye.xyz,p));
    let view = (oe.eye.xyz-p)/dist;
    let metres = dist*oe.screen.w;
    let q = p.xz;
    let shore = coastal(q);
    let local = interaction(q);
    // A dry cell never contains a reflective face. The geometric mesh is
    // coarser than the signed water film at oblique angles near the shore.
    // Interpolating the conserved film here also masks isolated FFT peaks.
    let interactionWeight = coastFade(q);
    if (interactionWeight>.998 && local.w<.0035) {discard;}
    let halfTexel = vec2f(.5/128.);
    let swell = textureSampleLevel(fftLong,oRepeat,q/192.+halfTexel,0.);
    let chop = textureSampleLevel(fftMid,oRepeat,q/48.+halfTexel,0.);
    let fine = textureSampleLevel(fftShort,oRepeat,q/8.+halfTexel,0.);
    let fadeS = smoothstep(.019,.18,metres);
    let fadeM = smoothstep(.08,.57,metres);
    let fadeL = smoothstep(.5,2.14,metres);
    let gradient = swell.zw*(1.-.83*fadeL) + chop.zw*(1.-.92*fadeM) + fine.zw*(1.-fadeS);
    // A central difference only for the non-spectral part of the displacement.
    let changes = vec2f(coastal(q+vec2f(.28,0.)).x - coastal(q-vec2f(.28,0.)).x,
                        coastal(q+vec2f(0.,.28)).x - coastal(q-vec2f(0.,.28)).x) / .56;
    var slope = gradient + changes;
    if (interactionWeight>.995 && local.w<.34) {
        let ex = vec2f(.23,.0);
        let sheetSlope = vec2f(filmLevel(q+ex)-filmLevel(q-ex),
                               filmLevel(q+ex.yx)-filmLevel(q-ex.yx))/.46;
        slope = mix(sheetSlope,slope,smoothstep(.021,.34,local.w));
    }
    var n = normalize(vec3f(-slope.x,1.,-slope.y));
    let below = oe.eye.y < sea[0].x + waves(oe.eye.xz).x + coastal(oe.eye.xz).x;
    if (below) {
        let opticalDepth = exp(-.32*dist);
        let transmission = skyRay(normalize(-view+.22*n),.55);
        let submerged = mix(vec3f(.012,.145,.174)*ambientSky(),transmission,opticalDepth*.36);
        return oe_surface(submerged,p,p,.82);
    }
    n = normalize(n + view*max(0.,.025-dot(n,view)));
    let noV = clamp(dot(n,view),.001,1.);
    let refl = reflect(-view,n);
    let alpha = clamp(.034+.0037*sea[0].z+.046*fadeS+.051*fadeM+.055*fadeL,.035,.28);
    let sky = skyRay(refl,alpha*3.);
    var mirror = localMirror(p,refl,sky);
    let fresnel = .02037 + .97963 * power5(1.-noV) * (1.-.48*alpha);
    let uv = v.clip.xy*oe.screen.zw;
    let raw = sceneAt(uv);
    let thickness = clamp(raw.a-dist,0.,60.);
    let refr = refract(-view,n,.7502);
    let behind = p + refr*min(3.5,thickness*.48);
    let bent = oe_uv(oe.clip*vec4f(behind,1.));
    let hit = sceneAt(bent);
    let valid = all(bent>vec2f(0.)) && all(bent<vec2f(1.)) && hit.a>dist+.01;
    let margin = min(bent,1.-bent);
    let screenWeight = smoothstep(.0,.069,min(margin.x,margin.y));
    let nearWeight = smoothstep(.014,.144,hit.a-dist);
    let floorSample = mix(raw,hit,select(0.,screenWeight*nearWeight,valid));
    let depth = max(.001,floorSample.a-dist);
    let attenuation = exp(-vec3f(.55,.204,.135)*depth);
    // Wavelength-dependent extinction, in-scattering and backlit crests.
    var chine = 0.;
    var contact = 0.;
    // Sample the actual displaced interface against the scene casters.
    // Retain the analytical chine for diffuse contact only.
    let directVisibility = oe_shadow_visibility(p,n);
    var skyVisibility = 1.;
    var exposed = 1.;
    if (sea[5].x>.5 && interactionWeight>0.) {
        let rawMask = textureSampleLevel(waterplane,oClamp,coastUV(q),0.).zw;
        let mask = vec2f(smoothstep(.0,1.,rawMask.x),rawMask.y);
        exposed = mask.x;
        chine = 4.*mask.x*(1.-mask.x)*smoothstep(.28,.83,local.z);
        // Near the shell the hull also blocks part of the diffuse dome.
        skyVisibility -= interactionWeight*(.38*(1.-mask.x)+.16*mask.y);
        // At a wet shell the opaque depth immediately behind the water
        // occludes the sky and provides a local reflected colour. Reject
        // background geometry where the hull footprint is fully exposed.
        let wet = (1.-mask.x)*interactionWeight*smoothstep(.08,.4,local.w);
        contact = select(0.,wet*exp(-1.3*thickness),raw.a>dist-.05);
        skyVisibility *= 1.-.46*contact;
        mirror = mix(mirror,raw.rgb,.81*contact);
    }
    let aeration = smoothstep(.025,.82,local.z) * smoothstep(.02,.41,shore.z);
    var velocity = vec2f(0.);
    var filaments = vec3f(.5,.5,.3);
    if (aeration>.001 && metres<.25) {
        velocity = washCurrent(q,exposed);
        let trace = washTrace(sea[0].y);
        let base = q-sea[0].y*(sea[1].zw+.024*sea[0].z*sea[1].xy);
        let drift = .21*slope;
        let first = bubbleSheet(base-trace.x*velocity,drift);
        let second = bubbleSheet(base-trace.y*velocity,drift);
        let strands = mix(first,second,trace.z);
        filaments = mix(filaments,strands,1.-smoothstep(.04,.21,metres));
    }
    let incident = irradiance()*directVisibility;
    let skyDiffuse = ambientSky()*skyVisibility;
    let lamps = harbourLight(p,n,view,alpha);
    let diffuse = skyDiffuse + (lamps.diffuse + incident*max(.0,dot(n,oe.sun.xyz)))*.33;
    let sh = (1.-smoothstep(.5,7.,local.w))*coastFade(q);
    let crest = smoothstep(-.14,1.48,p.y-sea[0].x);
    let forward = power5(max(0.,dot(-view,oe.sun.xyz)));
    let transmitted = vec3f(.017,.19,.146)*crest*(.11+.62*forward)*incident;
    let pigment = mix(vec3f(.011,.078,.125),vec3f(.022,.242,.212),sh);
    let scatter = pigment*diffuse*(.81+.51*crest)+transmitted;
    // White air below the surface returns blue-green light before the
    // floating film saturates. Limit the return to actual optical thickness.
    let entrainment = clamp(.68+1.8*(filaments.y-.5),.15,1.);
    let veil = aeration * entrainment * (1.-exp(-3.*thickness));
    let milk = (diffuse+.065*incident)*vec3f(.17,.52,.48);
    let through = mix(mix(scatter,floorSample.rgb,attenuation),milk,veil);
    var radiance = mix(through,mirror,fresnel) + surfaceSun(n,view,alpha)*directVisibility + lamps.specular;

    let openSea = smoothstep(.15,.35,length(gradient)) * smoothstep(.15,.74,swell.x+chop.x);
    let cap = select(0.,openSea,(u32(sea[4].y)&1u)!=0u);
    let offshore = (1.-coastFade(q))*cap;
    let coating = mix(.36,.76,sh)*shore.z*(.35+.65*shore.z);
    // Thin fast run-up leaves a narrow fringe. Require actual entrained
    // bubbles, so a quiet flat beach never gets a permanent white outline.
    let taper = smoothstep(.003,.021,local.w)*(1.-smoothstep(.045,.245,local.w));
    let lace = taper*smoothstep(.08,.63,shore.z)*interactionWeight;
    let undertow = .18*shore.y*sh*smoothstep(.09,.53,shore.z);
    let breaking = smoothstep(.22,.45,length(gradient)) * smoothstep(.18,.94,p.y-sea[0].x);
    let emission = u32(sea[4].y);
    let roller = select(0.,.33*shore.y*sh,(emission&2u)!=0u);
    let fresh = select(0.,.25*shore.y*breaking,(emission&1u)!=0u);
    let density = clamp(coating + fresh + .54*local.z+.09*chine
                        + offshore*.35 + .58*lace + undertow + roller,0.,1.);
    // A variable film thickness makes the lee side of each rib reveal
    // turbulent water, while its rim catches the direct light.
    let rib = 2.3*(filaments.x-.5) + .21*(filaments.z-.30);
    let coverage = clamp(density+aeration*(.16+rib),0.,1.);
    let floe = froth(q,coverage,slope,metres,local.z);
    let holes = smoothstep(.04,.4,-rib)*aeration;
    let fill = clamp(.25+.52*rib,.0,.66);
    let foam = min(.985, floe+aeration*(1.-floe)*fill)*(1.-.57*holes)*(1.-.71*contact);
    let penumbra = irradiance()*(.039*(1.-directVisibility));
    let white = (diffuse+penumbra)*vec3f(.82,.931,.97)*(.78+.36*crest) + .12*mirror;
    let bubbleLight = .095*incident + .35*skyDiffuse;
    let breaker = white + aeration*clamp(1.+1.4*rib,.23,1.45)*bubbleLight;
    radiance = mix(radiance,breaker,foam);

    // Converge toward the atmospheric horizon without a hard mesh edge.
    let haze = oe_aerial_transmittance(oe.eye.xyz,p)*exp(-.004*dist)*(1.-smoothstep(480.,1450.,dist));
    let farLight = skyRay(vec3f(-view.x,.017,-view.z),.74);
    // Local hull radiance is already aerially attenuated in the opaque
    // scene. Suppress the second atmospheric veil at a shallow contact.
    var color = mix(farLight,radiance,mix(haze,1.,contact));
    let wash = entrained(contact,local.z,shore.z);
    if (wash>.01) {color = washFilm(color,p,0.,wash,metres,exposed,incident+lamps.diffuse);}
    let drift = (velocity+sea[1].zw+.024*sea[0].z*sea[1].xy)*foam;
    let old = p-min(oe.clock.y,.093)*vec3f(drift.x,v.speed,drift.y);
    return oe_surface(max(color,vec3f(0.)),p,old,.25+.44*foam);
}
