// Reconstruct from admitted birth indices (analytic path: `emit_particles`),
// and optional ping-pong stateful GPU Niagara-style presentation simulation
// (`simulate_sub_particles` + `simulate_particles`) with 3D curl-noise turbulence,
// point/vortex attractors, 3D scene BoxProxy BVH + Reverse-Z depth collisions,
// connected trail ribbons / velocity-stretched sparks, and atomic sub-emitter bursts.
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
    evaluated:atomic<u32>,
    hit:atomic<u32>,
    submerged:atomic<u32>,
    inView:atomic<u32>,
    sceneHit:atomic<u32>,
    subSpawned:atomic<u32>,
    subCursor:atomic<u32>,
    reserved:atomic<u32>,
}
struct SimEmitter {
    slot_info: vec4u,     // x = first primary slot, y = capacity, z = seed, w = sprite kind
    ribbon_info: vec4u,   // x = ribbon segments (0=billboard, 1=spark, 2..16=ribbon), y = first sprite offset, z = first trail slot, w = flags
    origin_rate: vec4f,   // xyz = world origin, w = rate (particles/sec)
    volume_life: vec4f,   // xyz = spawn half extent, w = lifetime
    velocity_drag: vec4f, // xyz = mean velocity, w = drag
    spread_wind: vec4f,   // xyz = velocity spread, w = wind multiplier
    accel_rain: vec4f,    // xyz = acceleration, w = rain attenuation
    color_opacity: vec4f, // rgb = linear color, a = opacity
    size_spin: vec4f,     // x = start radius, y = end radius, z = aspect, w = spin
    turb_floor: vec4f,    // x = curl strength, y = curl freq, z = curl scroll, w = floor Y
    collide_cfg: vec4f,   // x = friction, y = scene restitution, z = radius scale, w = floor restitution
    attr_pos: vec4f,      // xyz = attractor center, w = strength
    attr_axis: vec4f,     // xyz = unit vortex axis, w = radius (0 = infinite)
    attr_weights: vec4f,  // x = radial, y = swirl, z = ribbon half-width (0 = radius), w = spark stretch
    sub_color: vec4f,     // rgb = sub linear color, a = sub lifetime
    sub_cfg: vec4f,       // x = burst count, y = spread, z = speed, w = sub radius
}
struct ParticleState {
    pos_age: vec4f,       // xyz = world pos, w = age (< 0 = inactive/queued)
    vel_life: vec4f,      // xyz = velocity, w = lifetime
    color_alpha: vec4f,   // rgb = linear color, a = base opacity
    state_meta: vec4u,    // x = emitter_idx (bit 31 = sub), y = rng_state, z = flags, w = local_slot
    prev_pos_size: vec4f, // xyz = previous pos, w = current radius
}
struct SimStepParams {
    dt_time: vec4f, // x = clamped dt [0, 0.05], y = wall seconds, z = depth_valid (0/1), w = reserved
    counts: vec4u,  // x = primary_count, y = sub_offset, z = sub_capacity, w = reset (0/1)
    offsets: vec4u, // x = sub_sprite_base, y = emitter_count, z = frame_index, w = ribbon_history_offset
}
struct SceneNode {
    lo: vec4f,
    hi: vec4f,
    reflectance: vec4f,
}
struct BvhHit {
    hit: bool,
    pos: vec3f,
    normal: vec3f,
    t: f32,
}

const SIM_FLAG_ENABLED: u32 = 1u;
const SIM_FLAG_COLLIDE_SCENE: u32 = 2u;
const SIM_FLAG_COLLIDE_DEPTH: u32 = 4u;
const SIM_FLAG_EXTINGUISH_WATER: u32 = 8u;
const SIM_FLAG_ATTR_LOCAL: u32 = 16u;
const SIM_FLAG_SUB_COLLISION: u32 = 32u;
const SIM_FLAG_SUB_WATER: u32 = 64u;
const SIM_FLAG_FLOOR: u32 = 128u;
const PARTICLE_SUB_BIT: u32 = 0x80000000u;
const PARTICLE_FLAG_SUBMERGED: u32 = 1u;

@group(0) @binding(1) var<storage,read> blocks:array<SourceBlock>;
@group(0) @binding(2) var<storage,read_write> sprites:array<Simulated>;
@group(0) @binding(3) var<storage,read_write> stats:Statistics;
@group(0) @binding(4) var<storage,read> trail_samples:array<TrailSample>;
@group(0) @binding(5) var<storage,read> sim_emitters:array<SimEmitter>;
@group(0) @binding(6) var<storage,read> state_in:array<ParticleState>;
@group(0) @binding(7) var<storage,read_write> state_out:array<ParticleState>;
@group(0) @binding(8) var depth_map:texture_depth_2d;
@group(0) @binding(10) var<uniform> sim_params:SimStepParams;
@group(0) @binding(13) var<storage,read> scene_nodes:array<SceneNode>;

fn roll_id(v:u32)->u32{
    var x=v;
    x=(x^(x>>16u))*0x7feb352du;
    x=(x^(x>>15u))*0x846ca68bu;
    return x^(x>>16u);
}
fn noise3_id(v:u32)->vec3f{
    return vec3f(vec3u(roll_id(v),roll_id(v+1u),roll_id(v+2u))>>vec3u(8u))*(2./16777216.)-1.;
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

// Smooth 3D value noise and divergence-free 3D curl noise for organic turbulence.
fn hash31(p:vec3f)->f32{
    var q=fract(p*vec3f(.1031,.1030,.0973));
    q+=dot(q,q.yxz+33.33);
    return fract((q.x+q.y)*q.z);
}
fn value_noise3(p:vec3f)->f32{
    let i=floor(p);
    let u=fract(p);
    let w=u*u*u*(u*(u*6.-15.)+10.);
    let n000=hash31(i+vec3f(0.,0.,0.));
    let n100=hash31(i+vec3f(1.,0.,0.));
    let n010=hash31(i+vec3f(0.,1.,0.));
    let n110=hash31(i+vec3f(1.,1.,0.));
    let n001=hash31(i+vec3f(0.,0.,1.));
    let n101=hash31(i+vec3f(1.,0.,1.));
    let n011=hash31(i+vec3f(0.,1.,1.));
    let n111=hash31(i+vec3f(1.,1.,1.));
    let nx00=mix(n000,n100,w.x);
    let nx10=mix(n010,n110,w.x);
    let nx01=mix(n001,n101,w.x);
    let nx11=mix(n011,n111,w.x);
    let nxy0=mix(nx00,nx10,w.y);
    let nxy1=mix(nx01,nx11,w.y);
    return mix(nxy0,nxy1,w.z)*2.-1.;
}
fn curl_potential(p:vec3f)->vec3f{
    return vec3f(
        value_noise3(p),
        value_noise3(p+vec3f(31.416,17.321,47.853)),
        value_noise3(p+vec3f(-23.17,59.41,11.73)),
    );
}
fn curl_noise_3d(world_p:vec3f,freq:f32,scroll:f32,time:f32)->vec3f{
    let q=world_p*freq+vec3f(.37,.71,-.53)*(time*scroll);
    let e=.05;
    let inv2e=1./(2.*e);
    let px=curl_potential(q+vec3f(e,0.,0.))-curl_potential(q-vec3f(e,0.,0.));
    let py=curl_potential(q+vec3f(0.,e,0.))-curl_potential(q-vec3f(0.,e,0.));
    let pz=curl_potential(q+vec3f(0.,0.,e))-curl_potential(q-vec3f(0.,0.,e));
    return vec3f(py.z-pz.y,pz.x-px.z,px.y-py.x)*inv2e;
}

// Swept sphere-inflated segment intersection against the engine's BoxProxy BVH.
fn collide_scene_bvh(prev_p:vec3f,next_p:vec3f,radius:f32)->BvhHit{
    var res=BvhHit(false,next_p,vec3f(0.,1.,0.),1.001);
    let count=f.counts.y;
    if count==0u{return res;}
    let seg=next_p-prev_p;
    let inv=1./select(vec3f(1e-12),seg,abs(seg)>vec3f(1e-12));
    let r_vec=vec3f(max(.005,radius));
    var i=0u;
    for(var step=0u;step<256u;step=step+1u){
        if i>=count{break;}
        let node=scene_nodes[i];
        let lo=node.lo.xyz-r_vec;
        let hi=node.hi.xyz+r_vec;
        let a=(lo-prev_p)*inv;
        let b=(hi-prev_p)*inv;
        let c=min(a,b);
        let e=max(a,b);
        let entry=max(c.x,max(c.y,c.z));
        let exit=min(e.x,min(e.y,e.z));
        if entry>res.t||exit<max(0.,entry){
            i=u32(node.lo.w);
            continue;
        }
        if node.hi.w>0.{
            if node.hi.w>=2.{
                let row=scene_nodes[count+u32(node.hi.w)-2u];
                let basis=mat3x3f(row.lo.xyz,row.hi.xyz,row.reflectance.xyz);
                let ext=vec3f(row.lo.w,row.hi.w,row.reflectance.w)+r_vec;
                let center=.5*(node.lo.xyz+node.hi.xyz);
                let o_loc=(prev_p-center)*basis;
                let d_loc=seg*basis;
                let inv_l=1./select(vec3f(1e-12),d_loc,abs(d_loc)>vec3f(1e-12));
                let la=(-ext-o_loc)*inv_l;
                let lb=(ext-o_loc)*inv_l;
                let lc=min(la,lb);
                let le=max(la,lb);
                let l_entry=max(lc.x,max(lc.y,lc.z));
                let l_exit=min(le.x,min(le.y,le.z));
                if l_entry<=res.t&&l_exit>=max(0.,l_entry){
                    if l_entry>0.{
                        let axis=select(select(2u,1u,lc.y>=lc.z),0u,lc.x>=max(lc.y,lc.z));
                        let s=select(1.,-1.,d_loc[axis]>=0.);
                        let n=normalize(basis[axis]*s);
                        res.hit=true;
                        res.t=l_entry;
                        res.normal=n;
                        res.pos=prev_p+seg*l_entry+n*.002;
                    }else{
                        let p_loc=(next_p-center)*basis;
                        let pen=ext-abs(p_loc);
                        if all(pen>=vec3f(0.)){
                            let axis=select(select(2u,1u,pen.y<=pen.z),0u,pen.x<=min(pen.y,pen.z));
                            let s=select(-1.,1.,p_loc[axis]>=0.);
                            let n=normalize(basis[axis]*s);
                            res.hit=true;
                            res.t=0.;
                            res.normal=n;
                            res.pos=next_p+n*(pen[axis]+.002);
                        }
                    }
                }
            }else if entry>0.{
                var axis=vec3f(0.,0.,1.);
                if c.x>=max(c.y,c.z){axis=vec3f(1.,0.,0.);}
                else if c.y>=c.z{axis=vec3f(0.,1.,0.);}
                let s_dir=select(vec3f(1.),sign(seg),abs(seg)>vec3f(1e-7));
                let n=-s_dir*axis;
                res.hit=true;
                res.t=entry;
                res.normal=n;
                res.pos=prev_p+seg*entry+n*.002;
            }else{
                let d0=next_p-lo;
                let d1=hi-next_p;
                let pen=min(d0,d1);
                if all(pen>=vec3f(0.)){
                    var k=0u;
                    if pen.y<pen.x{k=1u;}
                    if pen.z<pen[k]{k=2u;}
                    var n=vec3f(0.);
                    let s=select(-1.,1.,d0[k]>d1[k]);
                    n[k]=s;
                    res.hit=true;
                    res.t=0.;
                    res.normal=n;
                    res.pos=next_p+n*(pen[k]+.002);
                }
            }
        }
        i=i+1u;
    }
    return res;
}

fn reflect_with_friction(vel:vec3f,n:vec3f,restitution:f32,friction:f32)->vec3f{
    let vn=dot(vel,n);
    if vn>=0.{return vel;}
    let vt=vel-n*vn;
    let vt_len=length(vt);
    let impulse=(1.+restitution)*abs(vn);
    let fric_scale=max(0.,1.-min(1.,friction*(.5+impulse/max(vt_len,.25))));
    return vt*fric_scale+n*(-vn*restitution);
}

fn collide_depth_buffer(pos:vec3f,vel:vec3f,radius:f32,dt:f32)->BvhHit{
    var res=BvhHit(false,pos,vec3f(0.,1.,0.),1.);
    if sim_params.dt_time.z<.5{return res;}
    let clip=f.clip*vec4f(pos,1.);
    if clip.w<=camera_near()||clip.z<=0.||clip.z>=clip.w{return res;}
    let uv=uv_for(clip);
    if any(uv<=vec2f(.002))||any(uv>=vec2f(.998)){return res;}
    let dims=vec2i(textureDimensions(depth_map,0));
    if dims.x<=2||dims.y<=2{return res;}
    let px=clamp(vec2i(uv*vec2f(dims)),vec2i(1),dims-vec2i(2));
    let scene_z=textureLoad(depth_map,px,0);
    if scene_z<=1e-6{return res;}
    let p_z=clip.z/clip.w;
    let scene_dist=camera_axial(scene_z);
    let p_dist=camera_axial(p_z);
    let thickness=max(.35,radius*3.+length(vel)*dt*2.);
    if p_dist>scene_dist&&(p_dist-scene_dist)<thickness{
        let inv_dim=1./vec2f(dims);
        let p0=point((vec2f(px)+.5)*inv_dim,scene_z);
        let zx=textureLoad(depth_map,px+vec2i(1,0),0);
        let zy=textureLoad(depth_map,px+vec2i(0,1),0);
        let px_w=point((vec2f(px+vec2i(1,0))+.5)*inv_dim,zx);
        let py_w=point((vec2f(px+vec2i(0,1))+.5)*inv_dim,zy);
        var n=cross(py_w-p0,px_w-p0);
        let n_len=length(n);
        let to_eye=normalize(f.eye.xyz-pos);
        n=select(to_eye,n/n_len,n_len>1e-5);
        if dot(n,to_eye)<0.{n=-n;}
        if dot(vel,n)<0.{
            res.hit=true;
            res.normal=n;
            res.pos=p0+n*(radius+.015);
            res.t=0.;
        }
    }
    return res;
}

fn find_emitter_for_primary(gid:u32)->u32{
    let count=sim_params.offsets.y;
    for(var i=0u;i<count;i=i+1u){
        let first=sim_emitters[i].slot_info.x;
        let cap=sim_emitters[i].slot_info.y;
        if gid>=first&&gid<first+cap{return i;}
    }
    return 0u;
}

fn sprite_visible(center:vec3f,radius:f32,aspect:f32,opacity:f32)->bool{
    let clip=f.clip*vec4f(center,1.);
    let margin=radius*max(1.,aspect)*2.*f.lens.x/max(f.screen.xy,vec2f(1.));
    return clip.w>max(camera_near(),radius)&&clip.z>=0.&&clip.z<=clip.w&&
        all(abs(clip.xy)<vec2f(clip.w)+margin)&&opacity>.001;
}

fn apply_forces(pos:vec3f,vel:vec3f,em:SimEmitter,dt:f32,time:f32)->vec3f{
    var acc=em.accel_rain.xyz;
    let wind_vec=vec3f(f.weather.x*.62,0.,f.weather.x*.24)*em.spread_wind.w;
    if em.turb_floor.x>0.{
        acc+=curl_noise_3d(pos,em.turb_floor.y,em.turb_floor.z,time)*em.turb_floor.x;
    }
    if abs(em.attr_pos.w)>1e-5{
        let is_local=(em.ribbon_info.w&SIM_FLAG_ATTR_LOCAL)!=0u;
        let center=select(em.attr_pos.xyz,em.origin_rate.xyz+em.attr_pos.xyz,is_local);
        let to_c=center-pos;
        let dist=length(to_c);
        var falloff=1.;
        if em.attr_axis.w>1e-4{
            let f_lin=sat(1.-dist/em.attr_axis.w);
            falloff=f_lin*f_lin;
        }else{
            falloff=1./(1.+.05*dist*dist);
        }
        let dir=to_c/max(dist,.25);
        acc+=dir*(em.attr_pos.w*em.attr_weights.x*falloff);
        if abs(em.attr_weights.y)>1e-5{
            let tang=cross(em.attr_axis.xyz,-dir);
            let t_len=length(tang);
            let t_dir=select(vec3f(0.),tang/t_len,t_len>1e-5);
            acc+=t_dir*(em.attr_pos.w*em.attr_weights.y*falloff);
        }
    }
    var next_vel=vel+acc*dt+wind_vec*dt;
    let drag=em.velocity_drag.w;
    if drag>0.{
        let damp=exp(-drag*dt);
        next_vel=vec3f(next_vel.x*damp,next_vel.y,next_vel.z*damp);
    }
    return next_vel;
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

// Pass 1 of stateful GPU simulation: advance active sub-emitter burst particles
// in [sub_offset .. sub_offset + sub_capacity) before primary particles spawn
// any fresh bursts into state_out (race-free across compute passes).
@compute @workgroup_size(64)
fn simulate_sub_particles(@builtin(global_invocation_id) gid:vec3u){
    let sub_idx=gid.x;
    let sub_cap=sim_params.counts.z;
    if sub_idx>=sub_cap{return;}
    let state_slot=sim_params.counts.y+sub_idx;
    let sprite_dst=sim_params.offsets.x+sub_idx;
    let do_reset=(f.settings.y!=0u)||(sim_params.counts.w!=0u);
    if do_reset{
        state_out[state_slot]=ParticleState(vec4f(0.,0.,0.,-1.),vec4f(0.,0.,0.,1.),vec4f(0.),vec4u(0u),vec4f(0.));
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    var st=state_in[state_slot];
    let dt=clamp(sim_params.dt_time.x,0.,.05);
    let age=st.pos_age.w+dt;
    let life=max(.01,st.vel_life.w);
    if st.pos_age.w<0.||age>=life{
        st.pos_age.w=-1.;
        state_out[state_slot]=st;
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    let em_idx=min((st.state_meta.x&(~PARTICLE_SUB_BIT)),max(sim_params.offsets.y,1u)-1u);
    let em=sim_emitters[em_idx];
    let flags=em.ribbon_info.w;
    let prev_p=st.pos_age.xyz;
    var vel=st.vel_life.xyz+em.accel_rain.xyz*dt;
    if em.velocity_drag.w>0.{
        let damp=exp(-em.velocity_drag.w*dt);
        vel=vec3f(vel.x*damp,vel.y,vel.z*damp);
    }
    var pos=prev_p+vel*dt;
    let r=max(.002,st.prev_pos_size.w*(1.-.6*(age/life)));
    if (flags&SIM_FLAG_FLOOR)!=0u&&pos.y-r<em.turb_floor.w{
        pos.y=em.turb_floor.w+r;
        if vel.y<0.{
            vel.y=-vel.y*em.collide_cfg.w;
            vel.x*=1.-em.collide_cfg.x;
            vel.z*=1.-em.collide_cfg.x;
        }
    }
    if (flags&SIM_FLAG_COLLIDE_SCENE)!=0u{
        let hit=collide_scene_bvh(prev_p,pos,r*em.collide_cfg.z);
        if hit.hit{
            pos=hit.pos;
            vel=reflect_with_friction(vel,hit.normal,em.collide_cfg.y,em.collide_cfg.x);
            atomicAdd(&stats.sceneHit,1u);
        }
    }
    st.pos_age=vec4f(pos,age);
    st.vel_life=vec4f(vel,life);
    st.prev_pos_size=vec4f(prev_p,st.prev_pos_size.w);
    state_out[state_slot]=st;

    let rel=sat(age/life);
    let fade=smoothstep(0.,.06,rel)*(1.-smoothstep(.45,1.,rel));
    let alpha=st.color_alpha.a*fade;
    atomicAdd(&stats.evaluated,1u);
    if !sprite_visible(pos,r,1.,alpha){
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    atomicAdd(&stats.inView,1u);
    // Emit velocity-stretched spark for energetic sub-particles, or ember billboard.
    let seg_half=vel*(min(dt,.033)*.55);
    if length(seg_half)>r*.5{
        sprites[sprite_dst]=Simulated(vec4f(pos-seg_half,r),vec4f(st.color_alpha.rgb,alpha),vec4f(7.,seg_half.x,seg_half.y,seg_half.z));
    }else{
        let rand=f32(roll_id(st.state_meta.y)>>8u)/16777216.;
        sprites[sprite_dst]=Simulated(vec4f(pos,r),vec4f(st.color_alpha.rgb,alpha),vec4f(3.,rand*TAU,rand,1.));
    }
}

// Pass 2 of stateful GPU simulation: advance primary particles, update connected
// ribbon histories, collide against scene BVH + Reverse-Z depth + floor + water,
// and spawn secondary bursts atomically into the sub-particle pool.
@compute @workgroup_size(64)
fn simulate_particles(@builtin(global_invocation_id) gid:vec3u){
    let pid=gid.x;
    if pid>=sim_params.counts.x{return;}
    let em_idx=find_emitter_for_primary(pid);
    let em=sim_emitters[em_idx];
    let local_slot=pid-em.slot_info.x;
    let cap=max(1u,em.slot_info.y);
    let flags=em.ribbon_info.w;
    let enabled=(flags&SIM_FLAG_ENABLED)!=0u;
    let ribbon_segs=em.ribbon_info.x;
    let stride_sprites=max(1u,ribbon_segs);
    let sprite_base=em.ribbon_info.y+local_slot*stride_sprites;
    let dt=clamp(sim_params.dt_time.x,0.,.05);
    let time=sim_params.dt_time.y;
    let life=max(.01,em.volume_life.w);
    let do_reset=(f.settings.y!=0u)||(sim_params.counts.w!=0u);

    var st:ParticleState;
    if do_reset{
        let init_rng=roll_id((em.slot_info.z^local_slot)+0x9e3779b9u);
        let rate=max(.001,em.origin_rate.w);
        let emit_period=min(life,f32(cap)/rate);
        // Stagger initial birth ages across (-emit_period, 0] so slot 0 spawns on step 1.
        let init_age=-((f32(local_slot)/f32(cap))*emit_period)-1e-5;
        st=ParticleState(
            vec4f(em.origin_rate.xyz,init_age),
            vec4f(em.velocity_drag.xyz,life),
            em.color_opacity,
            vec4u(em_idx,init_rng,0u,local_slot),
            vec4f(em.origin_rate.xyz,em.size_spin.x),
        );
        if ribbon_segs>=2u{
            let t_base=em.ribbon_info.z+local_slot*(ribbon_segs+1u);
            for(var k=0u;k<=ribbon_segs;k=k+1u){
                state_out[t_base+k]=ParticleState(vec4f(em.origin_rate.xyz,em.size_spin.x),vec4f(0.),vec4f(0.),vec4u(0u),vec4f(0.));
            }
        }
    }else{
        st=state_in[pid];
    }

    var rng=st.state_meta.y;
    var age=st.pos_age.w+dt;
    var just_spawned=false;
    if (st.pos_age.w<0.&&age>=0.)||(age>=life){
        if !enabled||em.origin_rate.w<=0.{
            st.pos_age.w=-1.;
            state_out[pid]=st;
            for(var k=0u;k<stride_sprites;k=k+1u){
                sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            }
            return;
        }
        rng=roll_id((rng+0x9e3779b9u)^(sim_params.offsets.z+local_slot));
        let spawn_pos=em.origin_rate.xyz+noise3_id(rng)*em.volume_life.xyz;
        let spawn_vel=em.velocity_drag.xyz+noise3_id(rng+3u)*em.spread_wind.xyz;
        age=select(fract(age/life)*min(dt,life*.25),min(age,dt),st.pos_age.w<0.);
        st.pos_age=vec4f(spawn_pos,age);
        st.vel_life=vec4f(spawn_vel,life);
        st.color_alpha=em.color_opacity;
        st.state_meta=vec4u(em_idx,rng,0u,local_slot);
        st.prev_pos_size=vec4f(spawn_pos,em.size_spin.x);
        just_spawned=true;
    }

    if st.pos_age.w<0.{
        st.pos_age.w=age;
        state_out[pid]=st;
        for(var k=0u;k<stride_sprites;k=k+1u){
            sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        }
        return;
    }

    let prev_p=st.pos_age.xyz;
    var vel=st.vel_life.xyz;
    var pos=prev_p;
    let rel=sat(age/life);
    let radius=mix(em.size_spin.x,em.size_spin.y,rel);
    var collided=false;
    var water_trigger=false;
    var impact_pos=pos;
    var impact_n=vec3f(0.,1.,0.);
    var p_flags=st.state_meta.z;

    if dt>0.{
        vel=apply_forces(prev_p,vel,em,dt,time);
        pos=prev_p+vel*dt;
        let col_r=max(.005,radius*em.collide_cfg.z);

        // 1. Explicit floor collision.
        if (flags&SIM_FLAG_FLOOR)!=0u&&pos.y-col_r<em.turb_floor.w{
            pos.y=em.turb_floor.w+col_r;
            if vel.y<0.{
                vel=reflect_with_friction(vel,vec3f(0.,1.,0.),em.collide_cfg.w,em.collide_cfg.x);
            }
            atomicAdd(&stats.hit,1u);
            collided=true;
            impact_pos=pos;
            impact_n=vec3f(0.,1.,0.);
        }

        // 2. 3D scene BoxProxy BVH collision (works off-screen too).
        if (flags&SIM_FLAG_COLLIDE_SCENE)!=0u{
            let bvh=collide_scene_bvh(prev_p,pos,col_r);
            if bvh.hit{
                pos=bvh.pos;
                vel=reflect_with_friction(vel,bvh.normal,em.collide_cfg.y,em.collide_cfg.x);
                atomicAdd(&stats.sceneHit,1u);
                collided=true;
                impact_pos=bvh.pos;
                impact_n=bvh.normal;
            }else if (flags&SIM_FLAG_COLLIDE_DEPTH)!=0u{
                // 3. Optional Reverse-Z screen-space depth buffer fallback.
                let db=collide_depth_buffer(pos,vel,col_r,dt);
                if db.hit{
                    pos=db.pos;
                    vel=reflect_with_friction(vel,db.normal,em.collide_cfg.y,em.collide_cfg.x);
                    atomicAdd(&stats.sceneHit,1u);
                    collided=true;
                    impact_pos=db.pos;
                    impact_n=db.normal;
                }
            }
        }
    }

    // 4. Water surface immersion and optional extinguish/splash sub-emitter.
    var alive=true;
    if immersed(pos){
        atomicAdd(&stats.submerged,1u);
        if (p_flags&PARTICLE_FLAG_SUBMERGED)==0u{
            p_flags=p_flags|PARTICLE_FLAG_SUBMERGED;
            if (flags&SIM_FLAG_SUB_WATER)!=0u{
                water_trigger=true;
                impact_pos=pos;
                impact_n=vec3f(0.,1.,0.);
            }
        }
        if (flags&SIM_FLAG_EXTINGUISH_WATER)!=0u{
            alive=false;
        }
    }else{
        p_flags=p_flags&(~PARTICLE_FLAG_SUBMERGED);
    }

    // 5. Atomic sub-emitter burst on solid collision or water entry.
    let burst_n=u32(em.sub_cfg.x);
    let sub_cap=sim_params.counts.z;
    let trigger_sub=burst_n>0u&&sub_cap>0u&&
        ((collided&&((flags&SIM_FLAG_SUB_COLLISION)!=0u))||water_trigger);
    if trigger_sub{
        let base_cursor=atomicAdd(&stats.subCursor,burst_n);
        atomicAdd(&stats.subSpawned,burst_n);
        let sub_life=max(.05,em.sub_color.a);
        let sub_r=max(.002,em.sub_cfg.w);
        for(var k=0u;k<burst_n;k=k+1u){
            let sub_slot=(base_cursor+k)%sub_cap;
            let state_idx=sim_params.counts.y+sub_slot;
            let spr_idx=sim_params.offsets.x+sub_slot;
            let s_rng=roll_id((rng+k*747796405u)^(base_cursor+sim_params.offsets.z));
            let jitter=noise3_id(s_rng);
            var launch_dir=impact_n+jitter*.85;
            let l_len=length(launch_dir);
            launch_dir=select(impact_n,launch_dir/l_len,l_len>1e-4);
            if dot(launch_dir,impact_n)<.05{launch_dir=normalize(launch_dir+impact_n);}
            let s_vel=launch_dir*em.sub_cfg.z+jitter*em.sub_cfg.y;
            let s_pos=impact_pos+impact_n*.01;
            state_out[state_idx]=ParticleState(
                vec4f(s_pos,.001),
                vec4f(s_vel,sub_life),
                vec4f(em.sub_color.rgb,1.),
                vec4u(em_idx|PARTICLE_SUB_BIT,s_rng,0u,sub_slot),
                vec4f(s_pos,sub_r),
            );
            if sprite_visible(s_pos,sub_r,1.,1.){
                let seg_h=s_vel*(min(dt,.033)*.5);
                sprites[spr_idx]=Simulated(
                    vec4f(s_pos,sub_r),
                    vec4f(em.sub_color.rgb,1.),
                    vec4f(7.,seg_h.x,seg_h.y,seg_h.z),
                );
            }
        }
    }

    st.pos_age=vec4f(pos,select(-1.,age,alive));
    st.vel_life=vec4f(vel,life);
    st.state_meta=vec4u(em_idx,rng,p_flags,local_slot);
    st.prev_pos_size=vec4f(prev_p,radius);
    state_out[pid]=st;

    let fade=smoothstep(0.,.04,rel)*(1.-smoothstep(.66,1.,rel));
    let opacity=st.color_alpha.a*fade*sat(1.-em.accel_rain.w*f.weather.z);
    atomicAdd(&stats.evaluated,1u);

    if !alive||!enabled||opacity<=.001{
        for(var k=0u;k<stride_sprites;k=k+1u){
            sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        }
        return;
    }

    let eff_width=select(em.attr_weights.z,radius,em.attr_weights.z<=0.);
    if ribbon_segs>=2u{
        // Connected multi-segment world-space ribbon trail.
        let t_base=em.ribbon_info.z+local_slot*(ribbon_segs+1u);
        state_out[t_base]=ParticleState(vec4f(pos,eff_width),vec4f(0.),vec4f(0.),vec4u(0u),vec4f(0.));
        var any_vis=false;
        for(var k=0u;k<ribbon_segs;k=k+1u){
            let prev_slot=t_base+max(k,1u)-1u;
            let p_a=select(state_in[prev_slot].pos_age.xyz,pos,k==0u||just_spawned);
            let p_b=select(state_in[t_base+k].pos_age.xyz,pos,just_spawned);
            state_out[t_base+k+1u]=ParticleState(vec4f(p_a,eff_width),vec4f(0.),vec4f(0.),vec4u(0u),vec4f(0.));
            let half_d=(p_b-p_a)*.5;
            let mid=(p_a+p_b)*.5;
            let taper=1.-f32(k)/f32(ribbon_segs);
            let seg_w=eff_width*max(.15,taper);
            let seg_a=opacity*taper;
            if length(half_d)>1e-4&&sprite_visible(mid,max(seg_w,length(half_d)),1.,seg_a){
                sprites[sprite_base+k]=Simulated(
                    vec4f(mid,seg_w),
                    vec4f(st.color_alpha.rgb,seg_a),
                    vec4f(6.,half_d.x,half_d.y,half_d.z),
                );
                any_vis=true;
            }else{
                sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            }
        }
        if any_vis{atomicAdd(&stats.inView,1u);}
        return;
    }

    if ribbon_segs==1u{
        // Velocity-stretched spark.
        let stretch_dt=max(dt,.016)*em.attr_weights.w;
        let half_d=vel*(.5*stretch_dt);
        let mid=pos-half_d;
        let bound_r=max(eff_width,length(half_d));
        if !sprite_visible(mid,bound_r,1.,opacity){
            sprites[sprite_base]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            return;
        }
        atomicAdd(&stats.inView,1u);
        sprites[sprite_base]=Simulated(
            vec4f(mid,eff_width),
            vec4f(st.color_alpha.rgb,opacity),
            vec4f(7.,half_d.x,half_d.y,half_d.z),
        );
        return;
    }

    // Standard camera-facing billboard sprite (vapor, mote, ember).
    if !sprite_visible(pos,radius,em.size_spin.z,opacity){
        sprites[sprite_base]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    atomicAdd(&stats.inView,1u);
    let rand=f32(roll_id(rng+6u)>>8u)/16777216.;
    let angle=rand*TAU+em.size_spin.w*age;
    sprites[sprite_base]=Simulated(
        vec4f(pos,radius),
        vec4f(st.color_alpha.rgb,opacity),
        vec4f(f32(em.slot_info.w),angle,rand,em.size_spin.z),
    );
}
