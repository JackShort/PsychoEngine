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
