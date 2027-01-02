// Reconstruct from admitted birth indices (analytic path: `emit_particles`),
// and optional ping-pong stateful GPU presentation simulation
// (`simulate_sub_particles` + `simulate_particles`) with 3D curl-noise turbulence,
// point/vortex attractors, 3D scene BoxProxy BVH + Reverse-Z depth collisions,
// connected trail ribbons / velocity-stretched sparks, and atomic sub-emitter bursts.
struct SourceBlock {
    indices: vec4u, // first admission, one past end, birth count, output index
    schedule: vec4u, // demand period, slots/period, seed, sprite type
    trail: vec4u, // first trail sample, sample count (0 = local space), then as bits of an f32: size spread, speed away from the upright axis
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
    counts: vec4u, // x = cumulative births, y = f32 size and z = f32 speed of the births before this sample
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
    slot_info: vec4u,     // x = first primary slot, y = capacity, z = seed, w = sprite kind (+ SCENE_LIT)
    ribbon_info: vec4u,   // x = ribbon segments (0=billboard, 1=spark, 2..256=ribbon), y = first sprite offset, z = first trail slot, w = flags
    origin_life: vec4f,   // xyz = world origin, w = lifetime
    air: vec4f,           // x = drag, y = wind multiplier, zw = reserved
    accel_rain: vec4f,    // xyz = acceleration, w = rain attenuation
    size_spin: vec4f,     // x = start radius, y = end radius, z = aspect, w = spin
    turb_floor: vec4f,    // x = curl strength, y = curl freq, z = curl scroll, w = floor Y
    collide_cfg: vec4f,   // x = friction, y = scene restitution, z = radius scale, w = floor restitution
    attr_pos: vec4f,      // xyz = attractor center, w = strength
    attr_axis: vec4f,     // xyz = unit vortex axis, w = radius (0 = infinite)
    attr_weights: vec4f,  // x = radial, y = swirl, z = ribbon half-width (0 = radius), w = spark stretch
    sub_color: vec4f,     // rgb = sub linear color, a = sub lifetime
    sub_cfg: vec4f,       // x = burst count, y = spread, z = speed, w = sub radius
    carry: vec4f,         // xyz = how far the frame of its particles moved since the last step: a local emitter, or the origin of the world
}
struct ParticleState {
    pos_age: vec4f,       // xyz = world pos, w = age (< 0 = inactive)
    vel_life: vec4f,      // xyz = velocity, w = size of a primary, lifetime of a sub-particle
    color_alpha: vec4f,   // rgb = linear color, a = base opacity
    state_meta: vec4u,    // x = emitter_idx (bit 31 = sub), y = rng_state, z = flags, w = local_slot
    prev_pos_size: vec4f, // xyz = previous pos, w = current radius
}
struct SimStepParams {
    dt_time: vec4f, // x = clamped dt [0, MAX_STEP], y = wall seconds, z = depth_valid (0/1), w = ticks since the newest ribbon point (0, 1]
    counts: vec4u,  // x = primary_count, y = sub_offset, z = sub_capacity, w = reset (0/1)
    offsets: vec4u, // x = sub_sprite_base, y = emitter_count, z = reserved, w = ribbon points that this step passes
    shift: vec4f,   // xyz = how far the origin of the world moved since the last step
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
// The actor was destroyed: drop the particles it had.
const SIM_FLAG_CLEAR: u32 = 256u;
// A liquid, which liquid_shape.wgsl draws from the states. It has no sprites.
const SIM_FLAG_LIQUID: u32 = 512u;
// Longest step in seconds. A longer frame slows the particles down instead.
const MAX_STEP: f32 = .1;
const TRAIL_STEP: f32 = 1./60.; // Ribbon segment, and exposure of a spark: one tick.
// Most steps a particle takes to reach its age when it joins late. MAX_STEP times this is the
// longest lifetime.
const MAX_CATCH_UP: u32 = 300u;
const SCENE_LIT: u32 = 8u; // particles.wgsl: added to a sprite type lit by the scene
const PARTICLE_SUB_BIT: u32 = 0x80000000u;
const PARTICLE_FLAG_SUBMERGED: u32 = 1u;
const PARTICLE_FLAG_BORN: u32 = 2u; // written by the CPU at birth, cleared by its first step
const PARTICLE_FLAG_LANDED: u32 = 4u; // liquid that hit something and stays there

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
@group(0) @binding(27) var<storage,read> water_records:array<vec4f>;

fn roll_id(v:u32)->u32{
    var x=v;
    x=(x^(x>>16u))*0x7feb352du;
    x=(x^(x>>15u))*0x846ca68bu;
    return x^(x>>16u);
}
fn noise3_id(v:u32)->vec3f{
    return vec3f(vec3u(roll_id(v),roll_id(v+1u),roll_id(v+2u))>>vec3u(8u))*(2./16777216.)-1.;
}
// Where in the birth volume a particle starts, as shares of its half extents, and which way is
// outward from the upright axis there (zero when it is not pushed outward).
struct Birth{place:vec3f,away:vec3f}
fn birth_draw(n:vec3f,outward:f32)->Birth{
    if outward==0.{return Birth(n,vec3f(0.));}
    let a=n.x*3.14159265;
    let way=vec3f(cos(a),0.,sin(a));
    return Birth(way*sqrt(.5+.5*n.z)+vec3f(0.,n.y,0.),way*outward);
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
// Self-contained bounded-water immersion test matching pe-ocean hydrology::pack_gpu:
// word 0 = [patch_count, wave_count, dry_count, wake_count], word 1 = [enabled, eye_depth, 0, 0],
// word 2 = [patch_offset, wave_offset, dry_offset, wake_offset] (falling back to 4/124/188/224 when zero).
fn water_patch_offset()->u32{let o=u32(water_records[2].x);return select(4u,o,o>=4u);}
fn water_wave_offset()->u32{let o=u32(water_records[2].y);return select(124u,o,o>=4u);}
fn water_dry_offset()->u32{let o=u32(water_records[2].z);return select(188u,o,o>=4u);}
fn water_clipped(p:vec3f)->bool{
    let base=water_dry_offset();
    let end=base+3u*u32(water_records[0].z);
    for(var k=base;k<end;k+=3u){
        let v=p-water_records[k].xyz;
        let q=water_records[k+2u];
        let t=2.*cross(q.xyz,v);
        let local=v+q.w*t+cross(q.xyz,t);
        if all(abs(local)<=water_records[k+1u].xyz){return true;}
    }
    return false;
}
fn water_patch_immersed(p:vec3f,head:vec4f,span:vec4f,params:vec4f)->bool{
    let q=p.xz;
    let v=q-span.xy;
    var height=params.x;
    var edge=1e6;
    if head.x==2.{
        let local=vec2f(dot(v,params.zw),dot(v,vec2f(-params.w,params.z)))/span.zw;
        let r=length(local);
        edge=select((1.-r)*length(v)/max(r,1e-6),min(span.z,span.w),r<=1e-6);
    }
    if head.x==3.{
        let u=dot(v,span.zw)*params.w;
        let x=clamp(u,0.,1.);
        edge=params.z-length(v-x*span.zw);
        let ends=(u32(head.w)>>5u)&3u;
        if (ends&1u)!=0u{edge=min(edge,u*length(span.zw));}
        if (ends&2u)!=0u{edge=min(edge,(1.-u)*length(span.zw));}
        height+=params.y*x;
    }
    if edge<0.{return false;}
    let start=water_wave_offset()+2u*u32(head.y);
    let end=start+2u*u32(head.z);
    for(var j=start;j<end;j+=2u){
        let w=water_records[j];
        let a=dot(q,w.xy)+(w.w*f.eye.w+water_records[j+1u].x);
        height+=w.z*sin(a);
    }
    return p.y<=height;
}
fn immersed(p:vec3f)->bool{
    if water_records[1].x>.5{
        if water_clipped(p){return false;}
        let base=water_patch_offset();
        let end=base+5u*u32(water_records[0].x);
        for(var k=base;k<end;k+=5u){
            let head=water_records[k];
            let bounds=water_records[k+4u];
            if head.x==4.||any(p.xz<bounds.xy)||any(p.xz>bounds.zw){continue;}
            if water_patch_immersed(p,head,water_records[k+1u],water_records[k+2u]){return true;}
        }
        return false;
    }
    if f.lake.w>.5&&p.y<=f.weather.w{
        if f.lake.w>1.5{return true;}
        let channel=47.7+2.71*sin(p.z*.093)+1.18*cos(p.z*.15);
        return abs(p.x-channel)<4.67&&abs(p.z)<68.;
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
    // The eddies stay in place when the origin of the world moves.
    let q=opening_place(world_p)*freq+vec3f(.37,.71,-.53)*(time*scroll);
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
        // An inner row leads to the first one below it, and a leaf to the next.
        i=u32(select(node.lo.w,node.reflectance.y,node.hi.w==0.));
        if node.hi.w>0.{
            if node.hi.w>=2.{
                let row=scene_nodes[u32(node.hi.w)-2u];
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
                    let s=select(-1.,1.,d0[k]>d1[k]);
                    let n=select(vec3f(0.),vec3f(s),vec3u(0u,1u,2u)==vec3u(k));
                    res.hit=true;
                    res.t=0.;
                    res.normal=n;
                    res.pos=next_p+n*(pen[k]+.002);
                }
            }
        }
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

// Simulation packs contiguous ranges in emitter order, including disabled sites.
// The caller rejects dispatch padding, so the last start at or before gid owns it.
fn find_emitter_for_primary(gid:u32)->u32{
    var low=0u;
    var high=sim_params.offsets.y;
    while high-low>1u{
        let middle=(low+high)/2u;
        if sim_emitters[middle].slot_info.x<=gid{low=middle;}else{high=middle;}
    }
    return low;
}

// Births and the last step both leave the owner in state_meta.x, even for dead
// slots. Check the current range before using the hint. Fresh or reset buffers
// can start with every owner set to zero.
fn primary_owner(pid:u32,hint:u32)->u32{
    if hint<sim_params.offsets.y{
        let slots=sim_emitters[hint].slot_info;
        if pid>=slots.x&&pid-slots.x<slots.y{return hint;}
    }
    return find_emitter_for_primary(pid);
}

// Three draws of a particle that no other of its attributes uses.
fn sheet_sprite(s:Sheet,kind:u32,center:vec3f,radius:f32,color:vec4f,age:f32,life:f32,seed:u32,spin:f32)->Simulated{
    let draw=.5+.5*noise3_id(seed+12u);
    let angle=(2.*draw.x-1.)*s.play.z+spin*age;
    return Simulated(vec4f(center,radius),color,vec4f(f32(kind),angle,draw.y,sheet_frame(s,age,life,draw.z)));
}
// Random size of a particle around one. `Birth::size` in emission.rs draws the same.
fn size_draw(seed:u32,spread:f32)->f32{return 1.+spread*noise3_id(seed+9u).x;}
// The cull at one radius keeps a passing billboard from covering the
// entire view. Fade gas over two radii of travel. Colour sheets need
// to cover one another at ordinary viewing distances, so their fade
// ends one radius from the cutoff. Never change trail history here.
fn near_fade(depth:f32,radius:f32,row:u32)->f32{
    let edge=max(camera_near(),radius);
    var width=2.*radius;
    if row>0u&&!sheet_flag(sheets.at[row-1u],SHEET_GAS){width=radius;}
    return smoothstep(edge,edge+max(width,.0001),depth);
}
fn sprite_visible(center:vec3f,radius:f32,aspect:f32,opacity:f32)->bool{
    let clip=f.clip*vec4f(center,1.);
    let margin=radius*max(1.,aspect)*2.*f.lens.x/max(f.screen.xy,vec2f(1.));
    return clip.w>max(camera_near(),radius)&&clip.z>=0.&&clip.z<=clip.w&&
        all(abs(clip.xy)<vec2f(clip.w)+margin)&&opacity>.001;
}

fn apply_forces(pos:vec3f,vel:vec3f,em:SimEmitter,dt:f32,time:f32)->vec3f{
    var acc=em.accel_rain.xyz;
    let wind_vec=vec3f(f.weather.x*.62,0.,f.weather.x*.24)*em.air.y;
    if em.turb_floor.x>0.{
        acc+=curl_noise_3d(pos,em.turb_floor.y,em.turb_floor.z,time)*em.turb_floor.x;
    }
    if abs(em.attr_pos.w)>1e-5{
        let is_local=(em.ribbon_info.w&SIM_FLAG_ATTR_LOCAL)!=0u;
        let center=select(em.attr_pos.xyz,em.origin_life.xyz+em.attr_pos.xyz,is_local);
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
    let drag=em.air.x;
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
    // (n%slots)*period/slots, split so that a high rate does not overflow.
    let lap=n%slots;
    let birth=(n/slots)*period+lap*(period/slots)+lap*(period%slots)/slots;
    let seed=roll_id(birth^src.schedule.z);
    var age:f32;
    var start:vec3f;
    var v0:vec3f;
    var tint_color:vec4f;
    var size=1.;
    let birth_at=birth_draw(noise3_id(seed),bitcast<f32>(src.trail.w));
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
        size=bitcast<f32>(s1.counts.y);
        start=emit_pos+quat_rotate(emit_rot,birth_at.place*src.volume.xyz*size);
        v0=quat_rotate(emit_rot,src.velocity.xyz+birth_at.away+noise3_id(seed+3u)*src.spread.xyz)*bitcast<f32>(s1.counts.z);
        tint_color=mix(s0.color,s1.color,frac);
    }else{
        age=(f32(src.indices.z-1u-birth)+src.volume.w)*src.origin.w;
        v0=src.velocity.xyz+birth_at.away+noise3_id(seed+3u)*src.spread.xyz;
        start=src.origin.xyz+birth_at.place*src.volume.xyz;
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
    let radius=mix(src.size.x,src.size.y,relative)*size*size_draw(seed,bitcast<f32>(src.trail.z));
    let row=src.schedule.w>>SHEET_SHIFT;
    var fade=smoothstep(0.,.035,relative)*(1.-smoothstep(.66,1.,relative));
    var reach=max(1.,src.size.z);
    if row>0u{
        fade=sheet_fade(sheets.at[row-1u],relative);
        reach=sheets.at[row-1u].play.w;
    }
    let clip=f.clip*vec4f(center,1.);
    let opacity=tint_color.a*fade*sat(1.-src.response.z*f.weather.z)*near_fade(clip.w,radius,row);
    let margin=radius*reach*2.*f.lens.x/f.screen.xy;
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
    if row>0u{
        sprites[dst]=sheet_sprite(sheets.at[row-1u],src.schedule.w,center,radius,vec4f(tint_color.rgb,opacity),age,src.velocity.w,seed,src.size.w);
        return;
    }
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
    let do_reset=sim_params.counts.w!=0u;
    if do_reset{
        state_out[state_slot]=ParticleState(vec4f(0.,0.,0.,-1.),vec4f(0.,0.,0.,1.),vec4f(0.),vec4u(0u),vec4f(0.));
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    var st=state_in[state_slot];
    let dt=clamp(sim_params.dt_time.x,0.,MAX_STEP);
    let age=st.pos_age.w+dt;
    let life=max(.01,st.vel_life.w);
    let em_idx=min((st.state_meta.x&(~PARTICLE_SUB_BIT)),max(sim_params.offsets.y,1u)-1u);
    let em=sim_emitters[em_idx];
    let flags=em.ribbon_info.w;
    if st.pos_age.w<0.||age>=life||(flags&SIM_FLAG_CLEAR)!=0u{
        st.pos_age.w=-1.;
        state_out[state_slot]=st;
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    let lit=f32(em.slot_info.w&SCENE_LIT);
    let prev_p=st.pos_age.xyz+sim_params.shift.xyz;
    var vel=st.vel_life.xyz+em.accel_rain.xyz*dt;
    if em.air.x>0.{
        let damp=exp(-em.air.x*dt);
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
    let alpha=st.color_alpha.a*fade*select(0.,1.,(flags&(SIM_FLAG_ENABLED|SIM_FLAG_LIQUID))==SIM_FLAG_ENABLED);
    atomicAdd(&stats.evaluated,1u);
    if !sprite_visible(pos,r,1.,alpha){
        sprites[sprite_dst]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        return;
    }
    atomicAdd(&stats.inView,1u);
    // Emit velocity-stretched spark for energetic sub-particles, or ember billboard.
    let seg_half=vel*(TRAIL_STEP*.55);
    if length(seg_half)>r*.5{
        sprites[sprite_dst]=Simulated(vec4f(pos-seg_half,r),vec4f(st.color_alpha.rgb,alpha),vec4f(7.+lit,seg_half.x,seg_half.y,seg_half.z));
    }else{
        let rand=f32(roll_id(st.state_meta.y)>>8u)/16777216.;
        sprites[sprite_dst]=Simulated(vec4f(pos,r),vec4f(st.color_alpha.rgb,alpha),vec4f(3.+lit,rand*TAU,rand,1.));
    }
}

// Pass 2 of stateful GPU simulation: advance primary particles, update connected
// ribbon histories, collide against scene BVH + Reverse-Z depth + floor + water,
// and spawn secondary bursts atomically into the sub-particle pool.
@compute @workgroup_size(64)
fn simulate_particles(@builtin(global_invocation_id) gid:vec3u){
    let pid=gid.x;
    if pid>=sim_params.counts.x{return;}
    var st=state_in[pid];
    let em_idx=primary_owner(pid,st.state_meta.x);
    let em=sim_emitters[em_idx];
    let local_slot=pid-em.slot_info.x;
    let flags=em.ribbon_info.w;
    let lit=f32(em.slot_info.w&SCENE_LIT);
    let liquid=(flags&SIM_FLAG_LIQUID)!=0u;
    let enabled=(flags&SIM_FLAG_ENABLED)!=0u&&!liquid;
    let ribbon_segs=em.ribbon_info.x;
    let stride_sprites=select(max(1u,ribbon_segs),0u,liquid);
    let sprite_base=em.ribbon_info.y+local_slot*stride_sprites;
    let frame_dt=clamp(sim_params.dt_time.x,0.,MAX_STEP);
    let time=sim_params.dt_time.y;
    let life=max(.01,em.origin_life.w);
    let do_reset=sim_params.counts.w!=0u;

    // The CPU schedules every birth and writes it into this step's input slot, already
    // turned and placed by the emitter's pose at that birth. A birth carries its own age, so
    // particles born between two presented frames stay evenly spaced along their path.
    let just_spawned=(st.state_meta.z&PARTICLE_FLAG_BORN)!=0u;
    if (do_reset||(flags&SIM_FLAG_CLEAR)!=0u)&&!just_spawned{
        st=ParticleState(vec4f(em.origin_life.xyz,-1.),vec4f(0.,0.,0.,1.),vec4f(0.),vec4u(em_idx,0u,0u,local_slot),vec4f(0.));
    }
    // Local particles travel with their emitter, and all of them with the origin of the world.
    // A newborn is already in place.
    let carry=select(em.carry.xyz,vec3f(0.),just_spawned);
    st.pos_age=vec4f(st.pos_age.xyz+carry,st.pos_age.w);
    // One step, except for a particle born some time ago: after a loaded save or in a new
    // renderer it flies its path up to now.
    let span=select(frame_dt,st.pos_age.w,just_spawned);
    let steps=select(1u,clamp(u32(ceil(span*60.-.01)),1u,MAX_CATCH_UP),just_spawned);
    let dt=span/f32(steps);
    let age=select(st.pos_age.w+frame_dt,st.pos_age.w,just_spawned);
    let rng=st.state_meta.y;
    if st.pos_age.w<0.||age>=life{
        st.pos_age.w=-1.;
        st.state_meta.z=0u;
        state_out[pid]=st;
        for(var k=0u;k<stride_sprites;k=k+1u){
            sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        }
        return;
    }

    let start=st.pos_age.xyz;
    var prev_p=start;
    var vel=st.vel_life.xyz;
    var pos=prev_p;
    let rel=sat(age/life);
    let size=st.vel_life.w;
    let radius=mix(em.size_spin.x,em.size_spin.y,rel)*size;
    var collided=false;
    var water_trigger=false;
    var impact_pos=pos;
    var impact_n=vec3f(0.,1.,0.);
    var alive=true;
    var p_flags=st.state_meta.z&(~PARTICLE_FLAG_BORN);

    for(var i=0u;i<steps&&alive&&(p_flags&PARTICLE_FLAG_LANDED)==0u;i=i+1u){
        let left=f32(steps-1u-i)*dt;
        // Impacts further back count for the path alone. Their bursts are long over.
        let recent=left<=max(frame_dt,.02);
        var struck=false;
        if dt>0.{
            prev_p=pos;
            vel=apply_forces(prev_p,vel,em,dt,time-left);
            pos=prev_p+vel*dt;
            let col_r=max(.005,mix(em.size_spin.x,em.size_spin.y,sat((age-left)/life))*size*em.collide_cfg.z);

            // 1. Explicit floor collision.
            if (flags&SIM_FLAG_FLOOR)!=0u&&pos.y-col_r<em.turb_floor.w{
                pos.y=em.turb_floor.w+col_r;
                struck=true;
                if vel.y<0.{
                    vel=reflect_with_friction(vel,vec3f(0.,1.,0.),em.collide_cfg.w,em.collide_cfg.x);
                }
                if recent{
                    atomicAdd(&stats.hit,1u);
                    collided=true;
                    impact_pos=pos;
                    impact_n=vec3f(0.,1.,0.);
                }
            }

            // 2. 3D scene BoxProxy BVH collision (works off-screen too).
            if (flags&SIM_FLAG_COLLIDE_SCENE)!=0u{
                var solid=collide_scene_bvh(prev_p,pos,col_r);
                // A wound's own skin is no obstacle to what leaves it.
                if !solid.hit&&(flags&SIM_FLAG_COLLIDE_DEPTH)!=0u&&(!liquid||age-left>.06){
                    // 3. Optional Reverse-Z screen-space depth buffer fallback.
                    solid=collide_depth_buffer(pos,vel,col_r,dt);
                }
                if solid.hit{
                    pos=solid.pos;
                    struck=true;
                    vel=reflect_with_friction(vel,solid.normal,em.collide_cfg.y,em.collide_cfg.x);
                    if recent{
                        atomicAdd(&stats.sceneHit,1u);
                        collided=true;
                        impact_pos=solid.pos;
                        impact_n=solid.normal;
                    }
                }
            }
        }

        // Liquid wets what it hits and stays there, where the rest of its strand still ends.
        if liquid&&struck{
            vel=vec3f(0.);
            p_flags=p_flags|PARTICLE_FLAG_LANDED;
        }

        // 4. Water surface immersion and optional extinguish/splash sub-emitter.
        if immersed(pos){
            if i+1u==steps{atomicAdd(&stats.submerged,1u);}
            if (p_flags&PARTICLE_FLAG_SUBMERGED)==0u{
                p_flags=p_flags|PARTICLE_FLAG_SUBMERGED;
                if recent&&(flags&SIM_FLAG_SUB_WATER)!=0u{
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
    }

    // 5. Atomic sub-emitter burst on solid collision or water entry.
    let burst_n=u32(em.sub_cfg.x);
    let sub_cap=sim_params.counts.z;
    let trigger_sub=burst_n>0u&&sub_cap>0u&&
        ((collided&&((flags&SIM_FLAG_SUB_COLLISION)!=0u))||water_trigger);
    if trigger_sub{
        let base_cursor=atomicAdd(&stats.subCursor,burst_n);
        atomicAdd(&stats.subSpawned,burst_n);
        // The order of the bursts in a step is up to the graphics card. Where droplets fly depends
        // on their particle and on its age alone.
        let burst=roll_id(rng^u32(age*240.+.5));
        let sub_life=max(.05,em.sub_color.a);
        let sub_r=max(.002,em.sub_cfg.w*size);
        for(var k=0u;k<burst_n;k=k+1u){
            let sub_slot=(base_cursor+k)%sub_cap;
            let state_idx=sim_params.counts.y+sub_slot;
            let spr_idx=sim_params.offsets.x+sub_slot;
            let s_rng=roll_id(burst+k*747796405u);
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
            if enabled&&sprite_visible(s_pos,sub_r,1.,1.){
                let seg_h=s_vel*(TRAIL_STEP*.5);
                sprites[spr_idx]=Simulated(
                    vec4f(s_pos,sub_r),
                    vec4f(em.sub_color.rgb,1.),
                    vec4f(7.+lit,seg_h.x,seg_h.y,seg_h.z),
                );
            }
        }
    }

    st.pos_age=vec4f(pos,select(-1.,age,alive));
    st.vel_life=vec4f(vel,size);
    st.state_meta=vec4u(em_idx,rng,p_flags,local_slot);
    st.prev_pos_size=vec4f(prev_p,radius);
    state_out[pid]=st;
    if liquid{
        atomicAdd(&stats.evaluated,1u);
        return;
    }

    let row=em.slot_info.w>>SHEET_SHIFT;
    var fade=smoothstep(0.,.04,rel)*(1.-smoothstep(.66,1.,rel));
    if row>0u{fade=sheet_fade(sheets.at[row-1u],rel);}
    let shown=select(0.,1.,alive&&enabled);
    if ribbon_segs==0u{
        fade*=near_fade((f.clip*vec4f(pos,1.)).w,radius,row);
    }
    let opacity=st.color_alpha.a*fade*sat(1.-em.accel_rain.w*f.weather.z)*shown;
    atomicAdd(&stats.evaluated,1u);

    // A ribbon records its path from birth, before the fade-in makes it visible.
    if !alive||(opacity<=.001&&ribbon_segs<2u){
        for(var k=0u;k<stride_sprites;k=k+1u){
            sprites[sprite_base+k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        }
        return;
    }

    let eff_width=select(em.attr_weights.z*size,radius,em.attr_weights.z<=0.);
    if ribbon_segs>=2u{
        // Connected multi-segment world-space ribbon trail over the last `ribbon_segs` ticks.
        // The history keeps one point per tick, on ticks that all particles share.
        // Stream directly through `state_out` with zero fixed-size private array so any
        // `ribbon_segs` up to the storage buffer budget works without register pressure.
        let t_base=em.ribbon_info.z+local_slot*(ribbon_segs+1u);
        let passed=sim_params.offsets.w;
        let since=sim_params.dt_time.w;
        // A particle that caught up with its age has no path to show yet.
        let from_p=select(start,pos,just_spawned&&span>frame_dt+.001);
        var any_vis=false;
        var p_a=pos;
        var prev_tail=pos;
        for(var k=0u;k<=ribbon_segs;k=k+1u){
            var pt:vec3f;
            if k<passed||just_spawned{
                pt=mix(pos,from_p,sat((since+f32(k))*TRAIL_STEP/max(span,1e-6)));
            }else{
                pt=state_in[t_base+k-passed].pos_age.xyz+carry;
            }
            state_out[t_base+k]=ParticleState(vec4f(pt,eff_width),vec4f(0.),vec4f(0.),vec4u(0u),vec4f(0.));
            if k+1u==ribbon_segs{
                prev_tail=pt;
                continue;
            }
            // The far end lies between the last two points, so that the length never jumps.
            let seg_k=select(k,ribbon_segs-1u,k==ribbon_segs);
            let p_b=select(pt,mix(prev_tail,pt,1.-since),k==ribbon_segs);
            let half_d=(p_b-p_a)*.5;
            let mid=(p_a+p_b)*.5;
            p_a=p_b;
            let taper=1.-max(0.,f32(seg_k)+since-1.)/f32(ribbon_segs);
            let seg_w=eff_width*max(.15,taper);
            let seg_a=opacity*taper;
            if length(half_d)>1e-4&&sprite_visible(mid,max(seg_w,length(half_d)),1.,seg_a){
                sprites[sprite_base+seg_k]=Simulated(
                    vec4f(mid,seg_w),
                    vec4f(st.color_alpha.rgb,seg_a),
                    vec4f(6.+lit,half_d.x,half_d.y,half_d.z),
                );
                any_vis=true;
            }else{
                sprites[sprite_base+seg_k]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            }
        }
        if any_vis{atomicAdd(&stats.inView,1u);}
        return;
    }

    if ribbon_segs==1u{
        // Velocity-stretched spark.
        let stretch_dt=TRAIL_STEP*em.attr_weights.w;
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
            vec4f(7.+lit,half_d.x,half_d.y,half_d.z),
        );
        return;
    }

    if row>0u{
        let sheet=sheets.at[row-1u];
        if !sprite_visible(pos,radius,sheet.play.w,opacity){
            sprites[sprite_base]=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
            return;
        }
        atomicAdd(&stats.inView,1u);
        sprites[sprite_base]=sheet_sprite(sheet,em.slot_info.w,pos,radius,vec4f(st.color_alpha.rgb,opacity),age,life,rng,em.size_spin.w);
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
