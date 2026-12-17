// Build the incident boundary condition, trace back transported histories,
// and apply sources once per observed tick, independent of solver substeps.
fn coastDir(d:vec2f)->vec2f {
    return select(vec2f(-1.,0.), d / max(.0001,length(d)), dot(d,d) > .00001);
}

@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let cell = gid.xy;
    let p = vec2f(cell)*.5-64.;
    let uv = (vec2f(cell)+.5)/256.;
    let dt = min(.35,oe.clock.y);
    let flags = u32(sea[4].y);
    let wind = sea[1].xy*sea[0].z;
    let current = sea[1].zw;
    let bearing = coastDir(.015*wind + sea[2].xy*sea[2].z + sea[3].xy*sea[3].z);
    let local = textureLoad(coastBase,cell,0);
    let depth = local.x;
    let open = waves(p);
    var arrival = open;
    var shift = 0.;
    if (depth < 5. && depth > -.5) {
        // Short wave-ray quadrature. Extra phase = integral of (c0/c-1) ds.
        // Its spatial gradient turns incident crests as the bed shoals.
        // oe:repeat 8 i
        let up = uv - bearing*((f32(i)+.5)*1.75/128.);
        shift += 1.75 * textureSampleLevel(coastBase,oClamp,up,0.).y;
        // oe:end
        shift *= 1.-smoothstep(3.6,5.,depth);
        arrival = waves(p+bearing*shift);
    }
    // A²c ≈ constant before depth-limited breaking. Narrow the trough less
    // than the crest, and remove excess energy at the breaker line.
    let gain = 1./sqrt(local.z);
    let incoming = arrival.x*gain;
    let limit = .43*max(depth,.1)+.045;
    let surf = smoothstep(.68,1.18,incoming/limit) * smoothstep(.15,.55,depth);
    let targetH = clamp(incoming,-1.12*limit,limit);
    let shoreH = mix(targetH,open.x,smoothstep(4.2,5.,depth));
    let steep = length(arrival.zw) + .048*max(0.,arrival.y);
    let white = smoothstep(.125,.34,steep) * smoothstep(.015,.27,arrival.x)
              * smoothstep(.68,2.1,depth);
    textureStore(coastDrive,cell,vec4f(shoreH,surf,depth,white));

    var push = 0.;
    var froth = 0.;
    var jet = vec2f(0.);
    var clearance = 2.;
    var shade = 0.;
    if (sea[5].x > 0. && depth > -.05) {
        // Carry the pressure head beneath the hull. Only its exposed
        // fraction can generate a free-surface perturbation. This keeps
        // outward propagation and the wash behind the transom intact.
        // oe:repeat 4 i
        if (f32(i) < sea[5].x) {
            let b = 6u+4u*i;
            let hull = sea[b];
            let velocity = sea[b+1u];
            let force = clamp(sea[b+3u].w,0.,3.);
            let rel = velocity.xz-current;
            let speed = min(length(rel),16.);
            let lengthH = max(.65,hull.w);
            let beam = max(.42,velocity.w);
            let delta = p - hull.xz;
            let front = sea[b+2u];
            let top = sea[b+3u].xyz;
            let right = cross(front.xyz,top);
            let water = vec3f(delta.x,sea[0].x+shoreH-hull.y,delta.y);
            // The incident-light packet omits shadows from plugin geometry.
            // Project a bounded soft hull shadow along the light, evaluated
            // on the actual incident surface, independently of wake emission.
            if (dot(delta,delta) < 25.*(lengthH*lengthH+beam*beam)) {
                let extent = vec3f(lengthH,max(.2,front.w),beam);
                let body = vec3f(dot(water,front.xyz),dot(water,top),dot(water,right))/extent;
                let sun = vec3f(dot(oe.sun.xyz,front.xyz),dot(oe.sun.xyz,top),dot(oe.sun.xyz,right))/extent;
                let at = clamp(-dot(body,sun)/max(dot(sun,sun),1e-6),0.,3.*lengthH);
                let separation = body+at*sun;
                // A rounded box keeps the full transom at the projected
                // stern. Use the waterplane's finer entry at the bow.
                let u = clamp(separation.x,-1.,1.);
                let entry = max(0.,u);
                let width = max(.12,1.-.25*u*u-.63*entry*entry*entry*entry);
                let b = vec3f(separation.xy,separation.z/width);
                let q = b*b;
                shade = max(shade,1.-smoothstep(.58,1.43,dot(q,q)));
            }
            if (force > .001 && dot(delta,delta) < 5.*(lengthH*lengthH+beam*beam)) {
                let fwd = coastDir(sea[b+2u].xz);
                let side = vec2f(-fwd.y,fwd.x);
                let signF = select(-1.,1.,dot(fwd,rel)>=0.);
                let along = signF*dot(delta,fwd)/lengthH;
                let across = dot(delta,side)/beam;
                let a2 = across*across;
                let bow = exp(-13.*(along-.72)*(along-.72));
                let stern = exp(-9.*(along+.81)*(along+.81));
                let hollow = (2.*a2-1.)*exp(-a2);
                let shoulders = exp(-5.*(abs(across)-.82)*(abs(across)-.82));
                // Intersect the incident surface with the local vessel frame,
                // including pitch and heel. Taper the entry more than the
                // transom, and let high or submerged ends release the sheet.
                let station = dot(water,front.xyz)/lengthH;
                let localY = dot(water,top);
                let immersion = 1.-smoothstep(max(.0,front.w-.25),front.w+.25,abs(localY));
                let trim = clamp(1.+.20*localY/max(.25,front.w),.72,1.06);
                let entry = clamp(station,0.,1.);
                let width = beam*trim*max(.12,1.-.25*min(1.,station*station)-.63*entry*entry*entry*entry);
                let sideM = abs(dot(water,right))-width;
                let endM = (abs(station)-1.)*lengthH;
                // Transverse coverage smooths the chine over a grid cell.
                // At either end, let the pressure head recover over a flow-
                // dependent length. Cap it by hull scale, with a cell-size
                // floor to avoid a false normal spike at a square transom.
                let head = speed*speed/(2.*9.81);
                let recovery = clamp(.75+.22*head,.75,.75+.16*lengthH);
                // Interpolate signed distance *before* applying the
                // coverage ramp. Filtering the ramp twice broadens the
                // release and leaks suppressed currents into a wet hull.
                let hullEdge = max((sideM+.20)/.81,(endM-.16)/(recovery-.16));
                var gap = hullEdge;
                if (immersion<1.) {
                    let low = max(.0,front.w-.25);
                    let high = front.w+.25;
                    let vertical = (abs(localY)-low)/(high-low);
                    gap = max(gap,vertical);
                    if (gap<1. && hullEdge>0.) {
                        // Invert smoothstep on the original union so
                        // the sampled free surface keeps its nodal value
                        // when side and immersion ramps both intersect.
                        let f = 1.-immersion*(1.-smoothstep(.0,1.,hullEdge));
                        gap = .5-sin(asin(clamp(1.-2.*f,-1.,1.))/3.);
                    }
                }
                clearance = min(clearance,max(-1.,gap));

                // An even pressure dipole. Its integral across the beam
                // vanishes on the complete subsurface stencil.
                if ((flags & 4u)!=0u) {
                    push += force*.34*speed*speed/lengthH * hollow*(bow+.72*stern);
                    froth += force*speed*(1.35*shoulders*bow+(1.85*exp(-1.7*a2)+.64*shoulders)*stern);
                    jet += force*speed*(.42*side*across*exp(-.75*a2)*bow-.26*signF*fwd*stern*exp(-a2));
                }
            }
        }
        // oe:end
    }
    textureStore(coastPressure,cell,vec4f(push,froth,gain,open.x));

    let old = textureLoad(coastSurfA,cell,0);
    let water = depth+old.x;
    let flow = select(old.yz/max(.10,water),vec2f(0.),old.w<0.);
    let drift = mix(flow,current,smoothstep(.1,1.55,depth));
    // Advect foam and propeller tracers with the local pressure velocity.
    // Keep pressure itself in the background frame to avoid self-advection.
    let exposed=smoothstep(.0,1.,clearance);
    let pressureDrift=select(vec2f(0.),old.yz,old.w<0.)*exposed*smoothstep(1.65,5.,depth);
    let trail = uv-(drift+jet+pressureDrift)*dt/128.;
    let driftFoam = drift+jet+pressureDrift+.022*wind + bearing*clamp(.42*shoreH,-.48,.48);
    let foam = textureSampleLevel(coast,oClamp,uv-driftFoam*dt/128.,0.).z;
    let sand = textureLoad(coast,cell,0).w;
    let prop = textureSampleLevel(wake,oClamp,trail,0.).z;
    let past = transport(uv-drift*dt/128.,wake,oClamp,false);
    textureStore(coastMemory,cell,vec4f(foam,sand,prop,shift));
    textureStore(coastWaveA,cell,vec4f(quantizeToF16(past),clearance,shade));
}
