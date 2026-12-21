// Reconstruct from admitted birth indices. No state from the preceding
// dispatch, so a replay seek and a jittered offline sample share the kernel.
struct SourceBlock {
    indices: vec4u, // first admission, one past end, birth count, output index
    schedule: vec4u, // demand period, slots/period, seed, sprite type
    trail: vec4u, // first trail sample, sample count (0 = local space), reserved, reserved
    origin: vec4f, // world xyz, seconds/birth
    volume: vec4f, // spawn half extent, phase
    velocity: vec4f, // mean, lifetime
    spread: vec4f, // speed half extent, drag
    acceleration: vec4f, // m/s^2, wind response
    color: vec4f, // linear, opacity
    size: vec4f, // start, end, aspect, spin
    response: vec4f, // floor, restitution (negative disables), rain, water
}
struct TrailSample {
    pos_time: vec4f, // world xyz at sample tick, sample_seconds - eval_seconds
    rot: vec4f, // world unit quaternion (x, y, z, w)
    color: vec4f, // linear rgb * tint * emission, opacity
    counts: vec4u, // x = cumulative births
}
struct Simulated {pos:vec4f, color:vec4f, shape:vec4f}
struct Statistics {
    evaluated:atomic<u32>, hit:atomic<u32>, submerged:atomic<u32>, inView:atomic<u32>
}
@group(0) @binding(1) var<storage,read> blocks:array<SourceBlock>;
@group(0) @binding(2) var<storage,read_write> sprites:array<Simulated>;
@group(0) @binding(3) var<storage,read_write> stats:Statistics;
@group(0) @binding(4) var<storage,read> trail_samples:array<TrailSample>;

fn roll_id(v:u32)->u32{
    var x=v;
    x=(x^(x>>16u))*0x7feb352du;
    x=(x^(x>>15u))*0x846ca68bu;
    return x^(x>>16u);
}
fn noise3_id(v:u32)->vec3f{
    return vec3f(vec3u(roll_id(v),roll_id(v+1u),roll_id(v+2u))>>vec3u(8))*(2./16777216.)-1.;
}
fn q_nlerp(a:vec4f,b:vec4f,t:f32)->vec4f{
    let b_aligned=select(b,-b,dot(a,b)<0.);
    let q=mix(a,b_aligned,t);
    let len=length(q);
    return select(vec4f(0.,0.,0.,1.),q/len,len>1e-6);
}
fn quat_rotate(q:vec4f,v:vec3f)->vec3f{
    let t=2.*cross(q.xyz,v);
    return v+q.w*t+cross(q.xyz,t);
}
fn immersed(p:vec3f)->bool{
    if !hydro_enabled()||hydro_clipped(p){return false;}
    let end=4u+5u*u32(hydro_records[0].x);
    for(var k=4u;k<end;k+=5u){
        let head=hydro_records[k];
        let bounds=hydro_records[k+4u];
        if head.x==4.||any(p.xz<bounds.xy)||any(p.xz>bounds.zw){continue;}
        let surface=hydro_shape(p.xz,head,hydro_records[k+1u],hydro_records[k+2u]);
        if surface.edge>=0.&&p.y<=surface.height{return true;}
    }
    return false;
}
@compute @workgroup_size(64)
fn emit_particles(@builtin(workgroup_id) group_id:vec3u,@builtin(local_invocation_index) lane:u32){
    let src=blocks[group_id.x];
    let n=src.indices.x+lane;
    if n>=src.indices.y{return;}
    let dst=src.indices.w+lane;
    let period=src.schedule.x;
    let slots=src.schedule.y;
    let birth=(n/slots)*period+((n%slots)*period)/slots;
    let seed=roll_id(birth^src.schedule.z);
    var age:f32;
    var start:vec3f;
    var v0:vec3f;
    var tint_color:vec4f;
    if src.trail.y>=2u{
        let first=src.trail.x;
        let count=src.trail.y;
        var lo=0u;
        var hi=count-1u;
        loop{
            if lo+1u>=hi{break;}
            let mid=(lo+hi)>>1u;
            if trail_samples[first+mid].counts.x<=birth{lo=mid;}else{hi=mid;}
        }
        let s0=trail_samples[first+lo];
        let s1=trail_samples[first+hi];
        if birth<s0.counts.x||birth>=s1.counts.x{
            sprites[dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            return;
        }
        let span=s1.counts.x-s0.counts.x;
        let frac=(f32(birth-s0.counts.x)+.5)/f32(span);
        age=-mix(s0.pos_time.w,s1.pos_time.w,frac);
        if age<0.||age>=src.velocity.w{
            sprites[dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            return;
        }
        let emit_pos=mix(s0.pos_time.xyz,s1.pos_time.xyz,frac);
        let emit_rot=q_nlerp(s0.rot,s1.rot,frac);
        start=emit_pos+quat_rotate(emit_rot,noise3_id(seed)*src.volume.xyz);
        v0=quat_rotate(emit_rot,src.velocity.xyz+noise3_id(seed+3u)*src.spread.xyz);
        tint_color=mix(s0.color,s1.color,frac);
    }else{
        age=(f32(src.indices.z-1u-birth)+src.volume.w)*src.origin.w;
        v0=src.velocity.xyz+noise3_id(seed+3u)*src.spread.xyz;
        start=src.origin.xyz+noise3_id(seed)*src.volume.xyz;
        tint_color=src.color;
    }
    let relative=sat(age/src.velocity.w);
    let rand=f32(roll_id(seed+6u)>>8u)/16777216.;
    let acc=src.acceleration.xyz;
    let wind=f.weather.x*vec2f(.62,.24)*src.acceleration.w;
    let drag=src.spread.w;
    // Integrate horizontal linear drag exactly. Use the series near zero.
    let k=age*drag;
    var dt=age*(1.-k*.5+k*k/6.);
    var dt2=age*age*(.5-k/6.+k*k/24.);
    if k>.025{
        dt=(1.-exp(-k))/drag;
        dt2=(age-dt)/drag;
    }
    let lateral=start.xz+v0.xz*dt+acc.xz*dt2+wind*age;
    var y=start.y+v0.y*age+.5*acc.y*age*age;
    if src.response.y>=0.{
        let level=src.response.x;
        let g=-acc.y;
        let h=max(0.,start.y-level);
        let speed=sqrt(v0.y*v0.y+2.*g*h);
        let impact=(v0.y+speed)/g;
        y=level+h+v0.y*age-.5*g*age*age;
        if age>=impact{
            atomicAdd(&stats.hit,1u);
            var v=speed*src.response.y;
            var remaining=age-impact;
            y=level;
            // Settle after four rebounds, even at perfect restitution.
            for(var i=0;i<4;i++){
                let span=2.*v/g;
                if remaining<span{
                    y+=remaining*(v-remaining*g*.5);
                    break;
                }
                remaining-=span;
                v*=src.response.y;
            }
        }
    }
    let center=vec3f(lateral.x,y,lateral.y);
    let radius=mix(src.size.x,src.size.y,relative);
    let fade=smoothstep(0.,.035,relative)*(1.-smoothstep(.66,1.,relative));
    let opacity=tint_color.a*fade*sat(1.-src.response.z*f.weather.z);
    let clip=f.clip*vec4f(center,1.);
    let margin=radius*max(1.,src.size.z)*2.*f.lens.x/f.screen.xy;
    atomicAdd(&stats.evaluated,1u);
    var visible=clip.w>max(camera_near(),radius)&&clip.z>=0.&&clip.z<=clip.w&&
        all(abs(clip.xy)<vec2f(clip.w)+margin)&&opacity>.001;
    if src.response.w>0.&&immersed(center){
        visible=false;
        atomicAdd(&stats.submerged,1u);
    }
    if !visible{
        sprites[dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    atomicAdd(&stats.inView,1u);
    let angle=rand*TAU+src.size.w*age;
    sprites[dst]=Simulated(vec4f(center,radius),vec4f(tint_color.rgb,opacity),
                            vec4f(f32(src.schedule.w),angle,rand,src.size.z));
}
