fn carryTap(source:texture_2d<f32>,sam:sampler,uv:vec2f,motion:bool)->vec2f {
    let tap=textureSampleLevel(source,sam,uv,0.);
    if (motion){
        // Interpolation touching a shallow discharge is invalid for this
        // representation. Reject it before applying the cubic weights.
        return select(vec2f(0.),tap.yz,tap.w<-.9999);
    }
    return tap.xy;
}
// Nine filtered taps implement separable Catmull-Rom interpolation. Simple
// bilinear advection at sub-texel speeds quickly erases the wave train.
fn transport(uv:vec2f,source:texture_2d<f32>,sam:sampler,motion:bool)->vec2f {
    let cell = uv*256.-.5;
    let f = fract(cell);
    let f2 = f*f;
    let f3 = f*f2;
    let a = f2 - .5*(f3 + f);
    let b = 1. - 2.5*f2 + 1.5*f3;
    let c = .5*f + 2.*f2 - 1.5*f3;
    let d = .5*(f3 - f2);
    let m = b+c;
    let center = floor(cell) + .5;
    let lo = (center-1.)/256.;
    let mid = (center+c/m)/256.;
    let hi = (center+2.)/256.;
    let top = a.x*carryTap(source,sam,lo,motion)
            + m.x*carryTap(source,sam,vec2f(mid.x,lo.y),motion)
            + d.x*carryTap(source,sam,vec2f(hi.x,lo.y),motion);
    let row = a.x*carryTap(source,sam,vec2f(lo.x,mid.y),motion)
            + m.x*carryTap(source,sam,mid,motion)
            + d.x*carryTap(source,sam,vec2f(hi.x,mid.y),motion);
    let bot = a.x*carryTap(source,sam,vec2f(lo.x,hi.y),motion)
            + m.x*carryTap(source,sam,vec2f(mid.x,hi.y),motion)
            + d.x*carryTap(source,sam,hi,motion);
    return a.y*top + m.y*row + d.y*bot;
}

// Local-inertial finite volumes. Each interface is evaluated in both adjacent
// invocations, from the same old state with opposite signs. The stored surface
// is [elevation, east discharge, north discharge, hydraulic front strength].
// Offshore the no-longer-needed discharge lanes hold local XZ momentum
// in m/s. A negative W strictly partitions that state from swash discharge.
// Changing beds switch representation without injecting either into the other.
// Neighbour vectors are always east, west, north (+Z), south (-Z).
@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let cell = vec2i(gid.xy);
    // Choose a nominal 60 Hz integration interval, with extra substeps
    // for coalesced updates and fixed upper bounds on elapsed time. Copy
    // finished histories exactly through the remaining ping-pong passes.
    let steps = clamp(u32(ceil(60.*oe.clock.y-.0001)),1u,oe_params.y);
    if (oe_params.x>=steps) {
        textureStore(newSurf,cell,textureLoad(oldSurf,cell,0));
        textureStore(newWave,cell,textureLoad(oldWave,cell,0));
        return;
    }
    let east = min(cell+vec2i(1,0),vec2i(255));
    let west = max(cell-vec2i(1,0),vec2i(0));
    let north = min(cell+vec2i(0,1),vec2i(255));
    let south = max(cell-vec2i(0,1),vec2i(0));
    let d = textureLoad(coastDrive,cell,0);
    let h0 = d.z;
    let src = textureLoad(coastPressure,cell,0);
    let depthN = vec4f(textureLoad(coastDrive,east,0).z,textureLoad(coastDrive,west,0).z,
                       textureLoad(coastDrive,north,0).z,textureLoad(coastDrive,south,0).z);
    // dx = .5 m, max resolved face depth 1.8 m. Bound the Courant number
    // below .6 per substep even when presentation missed many fixed ticks.
    let dt = min(.070,oe.clock.y/f32(steps));
    let stepRatio = 2.*dt;
    let offshore=h0>=1.65 && all(depthN>=vec4f(1.65));
    if (!offshore) {
        let was = textureLoad(oldSurf,cell,0);
        let e = textureLoad(oldSurf,east,0);
        let w = textureLoad(oldSurf,west,0);
        let n = textureLoad(oldSurf,north,0);
        let s = textureLoad(oldSurf,south,0);
        let eta = max(-h0,was.x);
        let etaN = max(-depthN,vec4f(e.x,w.x,n.x,s.x));
        let oldFlux = select(vec4f(was.y,-w.y,was.z,-s.z),vec4f(0.),
                             vec4f(was.w,w.w,was.w,s.w)<vec4f(0.));
        let top = max(vec4f(eta),etaN);
        let face = clamp(top+min(vec4f(h0),depthN),vec4f(0.),vec4f(1.8));
        let drag = .22 + .022*abs(oldFlux)/max(vec4f(.00024),face*face);
        let pressure = 9.81*stepRatio*face*(etaN-eta);
        var flux = (oldFlux-pressure)/(1.+dt*drag);
        // A face can drain at most 24% of its donor cell per substep. Use the
        // higher bed as a sill: two dry cells never exchange water.
        let capacity = .24/max(.0001,stepRatio);
        flux = clamp(flux,-capacity*(etaN+depthN),vec4f(capacity*(eta+h0)));
        flux *= smoothstep(vec4f(.0001),vec4f(.004),face);
        if (cell.x==0) { flux.y=0.; }
        if (cell.x==255) { flux.x=0.; }
        if (cell.y==0) { flux.w=0.; }
        if (cell.y==255) { flux.z=0.; }
        var level = eta-stepRatio*dot(flux,vec4f(1.));
        // Relax the offshore boundary band towards depth-transformed incident
        // forcing. The inner swash zone has no prescribed surface or front.
        let relax = 1.-exp(-10.*dt*smoothstep(.29,1.25,h0));
        let blend = mix(relax,1.,smoothstep(1.20,1.65,h0));
        level = mix(level,d.x,blend);
        level -= .011*dt*(1.-smoothstep(-.2,.02,h0));
        level = max(-h0,level);
        if ((oe.ids.w&1u)!=0u && oe_params.x==0u) {
            level = max(-h0,d.x*smoothstep(.0,.6,h0));
            flux = vec4f(0.);
        }
        let wet = max(0.,level+h0);
        let front = length(flux.xz) / max(.015,wet*sqrt(9.81*wet));
        let rising = smoothstep(.0,.17,(level-eta)/max(.0001,dt));
        let breaker = smoothstep(.40,1.16,front) * smoothstep(.008,.04,wet)
                    * (.23+.77*rising)
                    * (1.-smoothstep(.43,.94,h0));
        // A bore can remain steep while the velocity at its crest is small.
        // The centred rise spans one metre. Require moving water and a wet
        // donor so the silhouette of a dry ledge cannot emit by itself.
        let faceSlope = length(etaN.xz-etaN.yw);
        let roller = smoothstep(.135,.32,faceSlope)*smoothstep(.018,.138,wet)
                   * smoothstep(.022,.136,length(flux.xz))
                   * (1.-smoothstep(.91,1.62,h0))*(.32+.68*rising);
        textureStore(newSurf,cell,vec4f(level,flux.x,flux.z,max(breaker,roller)));
    }
    if (h0<=.001) {
        textureStore(newWave,cell,vec4f(0.,0.,1.,0.));
        return;
    }

    // Short, interactive waves use a separate signed perturbation. Conservative
    // variable-depth flux lets simultaneous rings cross and scatter at banks.
    let ripple = textureLoad(oldWave,cell,0);
    let qe=textureLoad(oldWave,east,0).xy;
    let qw=textureLoad(oldWave,west,0).xy;
    let qn=textureLoad(oldWave,north,0).xy;
    let qs=textureLoad(oldWave,south,0).xy;
    let around=vec4f(qe.x,qw.x,qn.x,qs.x);
    let c2 = 9.81*clamp(min(vec4f(h0),depthN),vec4f(0.),vec4f(.72));
    let laplacian = 4.*dot(c2,around-ripple.x);
    let edge = max(abs(f32(cell.x)-127.5),abs(f32(cell.y)-127.5));
    let damping = .62 + 5.*smoothstep(106.,127.,edge) + 2.*(1.-smoothstep(.0,.48,h0));
    if (offshore) {
        var previous=textureLoad(oldSurf,cell,0);
        if (oe_params.x==0u && any(sea[1].zw!=vec2f(0.))){
            // Use the same material frame as the scalar pressure history.
            let uv=(vec2f(cell)+.5)/256.;
            let trace=uv-sea[1].zw*min(.35,oe.clock.y)/128.;
            let advected=transport(trace,oldSurf,velocityClamp,true);
            previous=vec4f(0.,advected,-1.);
        }
        let transported=select(vec2f(0.),previous.yz,previous.w<-.998);
        // Integrate du/dt + gamma u = -g grad(eta) at half-step.
        // 2 dx = 1 metre. A centred difference therefore needs no rescaling.
        let mid=vec2f(1.,.5*dt);
        let core=vec2f(dot(qe-qw,mid),dot(qn-qs,mid));
        // Fourth-order derivative in the interior. At a bank or a patch
        // edge keep the physically valid one-cell neighbours.
        var gradient=core;
        if (all(cell>=vec2i(2)) && all(cell<=vec2i(253)) && h0>4.){
            let ex=vec2i(2,0);
            let ez=vec2i(0,2);
            let dx=textureLoad(oldWave,cell+ex,0).xy-textureLoad(oldWave,cell-ex,0).xy;
            let dz=textureLoad(oldWave,cell+ez,0).xy-textureLoad(oldWave,cell-ez,0).xy;
            let deepX = min(textureLoad(coastDrive,cell+ex,0).z,textureLoad(coastDrive,cell-ex,0).z);
            let deepZ = min(textureLoad(coastDrive,cell+ez,0).z,textureLoad(coastDrive,cell-ez,0).z);
            let fourth = (8.*core-vec2f(dot(dx,mid),dot(dz,mid)))/6.;
            gradient = select(core,fourth,vec2f(deepX,deepZ)>=vec2f(1.65));
        }
        let halfDecay=exp(-.25*damping*dt);
        let velocity=halfDecay*(halfDecay*transported-9.81*dt*gradient);
        let capped=velocity*(2.657668/max(2.657668,length(velocity)));
        // Quantize before storing recurrent state. This avoids a systematic
        // loss of momentum on devices whose half-float writes truncate.
        textureStore(newSurf,cell,vec4f(d.x,quantizeToF16(capped),-1.));
    }
    let v = (ripple.y+dt*(laplacian+src.x-.12*ripple.x))*exp(-dt*damping);
    var hit = 0.;
    if ((u32(sea[4].y)&8u)!=0u && sea[5].y>0.) {
        // Route each commit to its own substep. A pulse born on the newest
        // tick is still at full amplitude on that frame. The channel can
        // retain its record for several frames without re-triggering it.
        let span = max(1u,oe.ids.y);
        let p = vec2f(cell)*.5-64.;
        // oe:repeat 8 i
        let age = oe.ids.x-u32(sea[38u+i].x);
        if (f32(i)<sea[5].y && age<span && age*steps/span==steps-1u-oe_params.x) {
            let command = sea[22u+i];
            let offset = (p-command.xy)/max(.46,command.w);
            let r2 = dot(offset,offset);
            hit += command.z*(1.-r2)*exp(-r2);
        }
        // oe:end
    }
    let z = ripple.x+dt*v+hit;
    // Carry this tick's signed clearance and soft hull shadow through
    // the ping-pong passes without accumulating either in the history.
    textureStore(newWave,cell,vec4f(quantizeToF16(vec2f(clamp(z,-.9,.9),clamp(v,-6.,6.))),
                                   ripple.z,ripple.w));
}
