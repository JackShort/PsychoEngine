// Principal dimensions of a block chip, a brittle shard, a wood splinter,
// dense grit, a metal flake and a crystal. In local coordinates all
// silhouettes share a three-point foot at y = -0.56 before scaling.
fn shard_dimensions(index:f32)->vec3f {
    let profile=array(vec3f(.95,.62,.8),vec3f(1.4,.13,.68),
                       vec3f(1.83,.26,.27),vec3f(.69,.61,.61),
                       vec3f(1.3,.12,1.1),vec3f(1.,1.3,.66));
    return profile[min(5u,u32(index))];
}
fn shard_rotate(q:vec4f,v:vec3f)->vec3f {
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
fn shard_scale(style:f32,variation:f32)->vec3f {
    let r=fract(vec2f(variation*33.2,variation*71.8));
    return shard_dimensions(style)*vec3f(.71+.41*r.x,1.,.61+.55*r.y);
}

// One 32-wide workgroup per retained source. Reconstruct at sample time so
// replay, slow playback and camera cuts do not integrate the same chip twice.
fn chip_random(x:u32) -> f32 {
    var bits=x+0x9e3779b9u;
    bits=(bits^(bits>>16u))*0x85ebca6bu;
    bits=(bits^(bits>>13u))*0xc2b2ae35u;
    return f32((bits^(bits>>16u))>>8u)*(1./16777216.);
}

struct Flight {
    centre:vec3f,
    angle:f32,
    landed:f32,
    stopped:f32,
    repose:f32,
}

fn chip_flight(t:f32, base:vec3f, v:vec3f, spin:f32, physics:vec4f, cleanup:vec4f,
               floor_y:f32, wind:vec2f) -> Flight {
    let g=max(.01,physics.z);
    let ground=max(0.,base.y-floor_y);
    let speed=sqrt(max(.00001,v.y*v.y+2.*g*ground));
    let first=max(0.,(speed+v.y)/g);
    let elapsed=max(0.,t-first);
    let air=min(t,first);
    let impact=v.xz+wind*air;
    let drag=max(.001,cleanup.x);
    // Approximate repeated inelastic bounces in closed form per arc.
    var y=max(0.,ground+air*(v.y-.5*g*air));
    var left=elapsed;
    var rebound=speed*physics.w;
    var moving=first;
// oe:repeat 3 bounce
        let duration=2.*rebound/g;
        if(left>0. && left<duration) { y=left*(rebound-.5*g*left); }
        moving+=duration;
        left=max(0.,left-duration);
        rebound*=physics.w;
// oe:end
    let settle=max(.02,cleanup.y);
    let drift_time=min(elapsed,moving-first+settle);
    let friction=(1.-exp(-drift_time*drag))/drag;
    let xz=base.xz+v.xz*air+.5*wind*air*air+impact*friction;
    let spin_t=min(t,moving);
    return Flight(vec3f(xz.x,y+floor_y,xz.y),spin*spin_t,
                  select(0.,1.,t>=first),select(0.,1.,t>=moving+settle),smoothstep(moving,moving+settle,t));
}

// Conserve the spin direction during flight, then settle onto the broad
// face. The hemisphere choice is fixed at the final spin angle, preventing
// the choice of quaternion sign from flipping during a shutter interval.
fn orientation(flight:Flight,axis:vec3f,phase:f32,yaw:f32)->vec4f{
    let half_angle=.5*(phase+flight.angle);
    let air=vec4f(sin(half_angle)*axis,cos(half_angle));
    let rest=vec4f(0.,sin(yaw),0.,cos(yaw));
    let target_q=select(rest,-rest,dot(air,rest)<0.);
    return normalize(mix(air,target_q,flight.repose));
}

var<workgroup> tally:array<vec4u,32>;

@compute @workgroup_size(32,1,1)
fn cs_main(@builtin(workgroup_id) group:vec3u, @builtin(local_invocation_index) lane:u32){
    let k=8u*group.x;
    let origin=emitters[k];
    let palette=emitters[k+1u];
    let launch=emitters[k+2u];
    let physics=emitters[k+3u];
    let cleanup=emitters[k+4u];
    let quota=emitters[k+5u];
    let effect=emitters[k+6u];
    let source=u32(quota.y)|(u32(effect.w)<<24u);
    let seed=source+lane*1447u;
    // The lease is at most 60 seconds. Modular subtraction keeps subframe
    // resolution even after a long-running game crosses the f32 integer limit.
    let age=(f32((oe.ids.x-u32(origin.w))&65535u)+oe.clock.w-1.)/60.;
    let lifetime=cleanup.z*(.77+.23*chip_random(seed+26u));
    let distance_m=distance(origin.xyz,oe.eye.xyz);
    let pixels=.5*oe.screen.y*physics.x*length(vec3f(oe.clip[0].y,oe.clip[1].y,oe.clip[2].y))/max(.05,distance_m);
    let preview=min(oe.screen.x,oe.screen.y)<185.;
    let compact=(oe.ids.w&4u)!=0u;
    let ratio=select(1.,.5,compact)*clamp(pixels/1.6,0.,1.);
    let cap=select(u32(ceil(quota.w*ratio)),0u,preview||pixels<.17);
    let o=5u*(32u*group.x+lane);
    let enabled=lane<cap && quota.z>0. && age>=0. && age<lifetime;
    var counts=vec4u();
    if(enabled){
        let jitter=vec3f(chip_random(seed+11u),chip_random(seed+7u),chip_random(seed+2u))*2.-1.;
        let axis=normalize(jitter.yzx+vec3f(.0011,.022,.033));
        let phase=6.283185*chip_random(seed+6u);
        let amplitude=physics.x*(.54+.65*chip_random(seed+5u));
        let velocity=launch.xyz+jitter*launch.w;
        let floor_y=quota.x+.34*amplitude;
        let wind=select(effect.yz,vec2f(oe.weather.x*effect.y,0.),effect.z < -8000.);
        let rate=physics.y*(.6+chip_random(seed+23u));
        let a=chip_flight(age,origin.xyz,velocity,rate,physics,cleanup,floor_y,wind);
        let b=chip_flight(max(0.,age-1./60.),origin.xyz,velocity,rate,physics,cleanup,floor_y,wind);
        let reentry=effect.x<0. && a.landed>0.;
        let fade=smoothstep(.74*lifetime,lifetime,age);
        let sink=select(0.,fade*amplitude*2.2,cleanup.w>1.5);
        let radius=select(amplitude,amplitude*(1.-fade),abs(cleanup.w-1.)<.5);
        let coverage=select(1.,1.-fade,cleanup.w<.5);
        let previous_fade=smoothstep(.74*lifetime,lifetime,max(0.,age-1./60.));
        let previous_radius=select(amplitude,amplitude*(1.-previous_fade),abs(cleanup.w-1.)<.5);
        let previous_sink=select(0.,previous_fade*amplitude*2.2,cleanup.w>1.5);
        let foot=shard_dimensions(palette.w).y*.56;
        let rise=foot*radius-.34*amplitude;
        let prev_rise=foot*previous_radius-.34*amplitude;
        let yaw=chip_random(seed+9u)*3.14159265;
        pieces[o]=vec4f(a.centre+vec3f(0.,a.repose*rise-sink,0.),radius);
        pieces[o+1u]=vec4f(b.centre+vec3f(0.,b.repose*prev_rise-previous_sink,0.),previous_radius);
        pieces[o+2u]=orientation(a,axis,phase,yaw);
        pieces[o+3u]=orientation(b,axis,phase,yaw);
        pieces[o+4u]=vec4f(.66+.52*chip_random(seed+13u),coverage,palette.w,a.stopped);
        // A stable ordinal limits attributed first landings per burst.
        let cue=lane<u32(max(0.,effect.x)) && a.landed>0.;
        counts=vec4u(1u,u32(a.landed),u32(a.stopped),select(0u,1u,cue));
        if(reentry) {
            pieces[o]=vec4f();
            pieces[o+1u]=vec4f();
            pieces[o+4u]=vec4f();
            counts=vec4u();
        }
    }else{
        pieces[o]=vec4f();
        pieces[o+1u]=vec4f();
        pieces[o+2u]=vec4f();
        pieces[o+3u]=vec4f();
        pieces[o+4u]=vec4f();
    }
    tally[lane]=counts;
    workgroupBarrier();
// oe:repeat 5 reduction
    let stride=16u>>reduction;
    if(lane<stride){tally[lane]+=tally[lane+stride];}
    workgroupBarrier();
// oe:end
    if(lane==0u){
        summary[group.x*2u]=tally[0];
        summary[group.x*2u+1u]=vec4u(u32(quota.z),cap,u32(quota.z)-cap,source);
    }
}
