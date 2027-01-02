// Fragment pipelines may specialize only absent, immutable resources.
// Other stages and switching worlds keep every path by default.
override oe_forward_absent:u32=0u;
const oe_air_cells:u32=1u;
const oe_ground_tiles:u32=2u;
const oe_reflection_boxes:u32=4u;
const oe_local_depth:u32=8u;
const oe_sky_image:u32=16u;
const oe_lamps:u32=32u;
const oe_lamp_shapes:u32=64u;
const oe_traced:u32=128u;
// Absent from the program of unlit see-through surfaces alone.
const oe_lit:u32=256u;
const oe_standard:u32=512u;
fn oe_has(flag:u32)->bool{return (oe_forward_absent&flag)==0u;}
// Only a world list can carry the wrapping half-metre mask. All other
// lists use the original mesh position for their skinned assignments.
fn decal_bind_bins(local_p:vec3f)->vec3u{
    return vec3u(clamp(local_p*vec3f(8.,4.,16.)+vec3f(3.,.5,3.),vec3f(0.),vec3f(5.,7.,5.)));
}
fn decal_world_bins(p:vec3f)->vec3u{
    return bitcast<vec3u>(vec3i(floor(p*vec3f(16.,8.,16.))))&vec3u(7u,3u,7u);
}
fn decal_bin_bits(p:vec3f,local_p:vec3f,world_only:bool)->u32{
    let local_bin=decal_bind_bins(local_p);
    let world_bin=decal_world_bins(p);
    let bit=select(local_bin+vec3u(12u,18u,26u),world_bin+vec3u(12u,20u,24u),world_only);
    return (1u<<bit.x)|(1u<<bit.y)|(1u<<bit.z);
}
// Linear light in metres, world Y up. Textures are top left, Reverse-Z clip Z in [0,1] (near=1, far=0).
struct AirCell {
    center:vec4f,     // moving centre and noise scale
    radius:vec4f,     // ellipsoid half axes and peak optical depth/m
    albedo:vec4f,     // single scattering albedo and erosion
    style:vec4u,      // procedural seed, 0 cloud / 1 mist
}
struct ReflectionBox {
    center_fade:vec4f,
    extent_gain:vec4f,
    capture:vec4f,
}
struct FoliageBend {
    base:vec4f,   // centre of the underside, eased strength
    turn:vec4f,   // rotation
    size:vec4f,   // half width, height, half length, soft edge outside them
    reach:vec4f,  // squared reach from base, 1 / fully bending weight, clearance or negative splay, motion stir heat in [0, 1]
}
struct Frame {
    clip: mat4x4f,
    previous: mat4x4f,
    inv_clip: mat4x4f,
    sun_near: mat4x4f,
    sun_far: mat4x4f,
    eye: vec4f,       // position, seconds
    view: vec4f,      // target, previous seconds
    sun: vec4f,       // direction to light, irradiance
    weather: vec4f,   // wind, clouds, rain, water level
    grade: vec4f,     // fog, exposure, near shadow pitch, far shadow pitch
    screen: vec4f,    // internal resolution, output resolution
    lens: vec4f,      // pixel focal length, current jitter in NDC, scale
    grid0: vec4f,     // cell origin + xz spacing
    grid1: vec4f,
    grid2: vec4f,
    dims0: vec4u,     // dimensions, cell count
    dims1: vec4u,
    grid_params: vec4f, // height spacing coarse, fine, wide, output transfer
    counts: vec4u,    // clusters, bvh nodes, lights, frame
    settings: vec4u,  // compact, reset, debug view, GI mode
    trace: vec4u,     // probes to update, rays, all probes, invalidate
    aux: vec4f,       // focus, camera flag, previous jitter
    mask: vec4u,      // optional isolated tag range and material class
    land: vec4f,      // mean colour of ground without layers, legacy valley
    trail: vec4f,     // path tint, no terrain in space
    lake: vec4f,      // water tint, 0 dry / 1 river / 2 sea
    sky: vec4f,       // sky mode, yaw in turns, indirect gain
    zenith: vec4f,    // linear tint multiplied by sky brightness
    storm: vec4f,     // snowfall, flash, surface moisture, snow accumulation
    air_counts:vec4u,
    air:array<AirCell,64>,
    material_ids:array<vec4u,64>,
    ground_layers:array<vec4u,2>, // +1 encoded. ground trail variation rock / shore and 3 cover species
    ground_rates:array<vec4f,2>,
    ground_albedo:array<vec4f,5>,
    sky_diffuse:array<vec4f,9>, // RGB: cosine-weighted, normalized by pi. W[0..2,3..5]: current and previous manual plant origin.
    reflection_counts:vec4u,   // active volumes, cube face width, scheduled rays, first layer offset
    reflections:array<ReflectionBox,341>,
    shadow_slots:array<vec4u,256>, // 1024 lamps. 6 4-bit face slots + mode per lamp
    shadow_clip:array<mat4x4f,12>,
    shadow_pitch:vec4f, // one over resolution, normal bias, depth bias, reserved
    display:array<vec4f,5>, // world::grading::Transform
    optics:vec4f, // realtime lens DoF parameters
    solar:vec4f, lunar:vec4f, direct:vec4f, aerial:vec4f,
    domain:vec4f, // light tile xz origin, near terrain samples' xz origin
    exposure_ctrl:vec4f, // auto-exposure key, min, max, speed
    prev_eye:vec4f, // previous frame eye position and volumetric reach
    motion_ctrl:vec4f, // shutter fraction, max blur px, aperture blades, least share of a new frame while history settles
    shading:vec4u,       // enabled lighting features, skin screen filter active, mesh lamp shadow visits, proxy lamp shadow visits
    occlusion:vec4f,     // ambient occlusion radius in metres, strength, slices, steps per side
    occlusion_range:vec4f, // fade start and end in metres, largest footprint in pixels, reserved
    cluster:vec4u,       // light cluster levels, lights per cell, lights assigned, list words
    cluster_grid:array<vec4f,3>, // per level: origin xz, cell size, half extent
    cascade:vec4u,       // sun cascades, blocker search taps, filter taps, detail cascade ready
    sun_wide:array<mat4x4f,3>, // distant cascades after sun_near and sun_far, then the detail cascade
    cascade_pitch:vec4f, // texel size in metres of every cascade
    cascade_depth:vec4f, // metres spanned by clip depth of every cascade
    soft:vec4f,          // penumbra radius per metre to the blocker, largest radius m, search radius m, detail cascade texel m
    cascade_mid:vec4f,   // clip depth of every cascade's centre
    refraction:vec4f,    // scene taps per glass pixel, smallest thickness m, largest blur in frame heights, largest thickness m
    decal:vec4u,         // decal grid levels, first grid word, first row word, rows
    decal_grid:array<vec4f,3>, // origin x and z, cell size and half extent of each decal level
    mesh:vec4u,          // traced geometry: first row, instance tree rows, uses, visits per probe ray
    mesh_reach:vec4f,    // traced reflections: reach m, roughness fade start and end, visits per ray
    cloud_shell:vec4f,   // planet radius m, cloud base world Y, thickness m, cirrus world Y
    cloud_shape:vec4f,   // coverage, cloud type, density, anvil
    cloud_detail:vec4f,  // detail erosion, macro erosion, curl, cirrus coverage
    cloud_light:vec4f,   // multi-scatter, silver lining, shadow strength, shadow reach m
    cloud_motion:vec4f,  // wind xz m/s, evolution, temporal frame phase
    cloud_ctrl:vec4u,    // active, shadow active, seed, flags (bit0=temporal, bit1=sky coupled, bit2=cirrus)
    cloud_shadow_u:vec4f,// orthographic sun-aligned shadow projection U row
    cloud_shadow_v:vec4f,// orthographic sun-aligned shadow projection V row
    haze_u:vec4f,        // soft shadows of see-through pieces: row to the share of the map across
    haze_v:vec4f,        // and down
    haze_z:vec4f,        // row to the depth behind its centre
    haze_ctrl:vec4f,     // drawn this frame, its edge and that of the clouds' map in texels, least spread
    clip_planes:vec4f,   // near, far, 1/near, 1/far (metres, Reverse-Z)
    camera_dir:vec4f,    // unit-axial view center ray xyz, directed clip flag w
    material_params:array<vec4f,64>, // per-tick runtime game.gpu.materials[].params
    pass_params:array<vec4f,64>,     // per-tick runtime game.gpu.passes[].params
    rtt:vec4u,           // x: 0 display / r+1 during RTT pass r, y: populated layer mask, z/w: hidden entity tags
    cluster_y:vec4f,     // 3D froxel light cluster Y origins (xyz) and height slice count (w)
    bend:vec4u,          // tracks now and last frame. Moving: pressure^2, stir^2. Still: 0, pressure^2. Centred at the first base.
    bends:array<FoliageBend,128>, // 64 for this frame, then 64 for the last one
    dims2:vec4u,                 // wide probe grid: dimensions, cell count
    grid_shift:array<vec4u,3>,   // per level: slot of cell 0, now in the low half and in the frame before in the high half
    grid_old:array<vec4f,3>,     // per level: origin in the frame before, whether it left records
    grid_reach:array<vec4f,3>,   // per level: centre, which moves smoothly where the grid moves by cells, and cells the edge fades over
    terrain_wide:vec4f,          // wide terrain samples: xz origin, metres between them
    origin:vec4f,        // xyz: how far the origin of a streamed world has moved since the level opened, in metres
                         // w: how far away the ground of a streamed world is drawn, 0 in other worlds
    shadow_book:vec4u,   // overflow local shadow book in clusters: faces offset, views offset, active views, tables of enclosed lamps
    air_reach:vec4f,     // where the grid of the air begins, now and in the frame before, in metres from the eye. It ends at air_counts.z
    clear_air:vec4f,     // the air itself: one over the scale heights of its molecules and its dust, what a metre of dust takes at sea level, and the radius of the planet
}/*OE_FRAME_GEOMETRY*/
@group(0) @binding(0) var<uniform> f: Frame;
/*OE_GEOMETRY_ACCESS*/
// A sequential press can only move a point after the first contact.
// Before that first hit the swayed position lies in at least one reach
// sphere. Reject only outside the bound enclosing both complete lists.
fn outside_pressure(p:vec3f)->bool{
    let bound=bitcast<f32>(select(f.bend.w,f.bend.z,f.bend.z!=0u));
    let d=p-f.bends[select(64u,0u,f.bend.x>0u)].base.xyz;
    return bound>0.&&dot(d,d)>bound;
}
// A Compact renderer always sets settings.x to one. Its fragment pipelines
// can discard the other branch at compile time. Shared pipelines keep the
// dynamic check, including all code compiled without overrides.
fn oe_compact()->bool{return !oe_has(oe_standard)||f.settings.x!=0u;}
@group(0) @binding(22) var sky_image:texture_2d<f32>;
@group(0) @binding(23) var sky_sampler:sampler;
@group(0) @binding(47) var cloud_shadow_map:texture_2d<f32>;
const PI = 3.14159265;
const TAU = 6.28318531;
fn sat(x:f32) -> f32 { return clamp(x,0.0,1.0); }
fn reflection_exit(volume:ReflectionBox,p:vec3f,d:vec3f)->f32{
    let rel=p-volume.center_fade.xyz;
    let wall=volume.extent_gain.xyz-sign(d)*rel;
    let step=select(vec3f(1e16),wall/max(abs(d),vec3f(1e-7)),abs(d)>vec3f(1e-7));
    return min(step.x,min(step.y,step.z));
}
fn sq(x:f32) -> f32 {return x*x;}
// Probe grids. Level 0 is coarse, 1 fine and 2 wide, stored in that order.
// Each follows the focus on all three axes, and a probe keeps its slot, the
// remainder of its world cell, while the grid moves: see lighting/field.rs.
fn grid_dims(level:u32)->vec4u{
   if level==0u{return f.dims0;}
   return select(f.dims2,f.dims1,level==1u);
}
fn grid_origin(level:u32)->vec4f{
   if level==0u{return f.grid0;}
   return select(f.grid2,f.grid1,level==1u);
}
fn grid_first(level:u32)->u32{
   return select(0u,f.dims0.w,level>0u)+select(0u,f.dims1.w,level>1u);
}
fn grid_spacing(level:u32)->vec3f{
   let d=max(grid_origin(level).w,.001);
   return vec3f(d,max(f.grid_params[level],.001),d);
}
// Slot of a cell counted from the grid's origin.
fn grid_wrap(cell:vec3u,shift:vec3u,dims:vec4u)->vec3u{
   let c=cell+shift;
   return select(c,c-dims.xyz,c>=dims.xyz);
}
// Share of a level's light at a place: one inside, zero before the outermost
// cells, whose probes may be new.
fn grid_weight(p:vec3f,level:u32)->f32{
   let dims=grid_dims(level);
   if dims.w==0u{return 0.;}
   let half=.5*(vec3f(dims.xyz)-1.)-vec3f(1.,.75,1.);
   let reach=f.grid_reach[level];
   let m=(half-abs(p-reach.xyz)/grid_spacing(level))/(reach.w*vec3f(1.,.667,1.));
   return sat(min(m.x,min(m.y,m.z)));
}
fn rgb(x:vec3f) -> vec3f { return x*x; }
// Sunflower points cover a disk evenly for any tap count. Point `k` lies this
// far from the middle, with `per` as one over the count, and each next one a
// golden angle further round. Turning a vector on costs much less than a sine
// and cosine per tap.
fn disk_reach(k:u32,per:f32)->f32{return sqrt((f32(k)+.5)*per);}
fn golden_turn(v:vec2f)->vec2f{return vec2f(-.7373689*v.x-.6754903*v.y,.6754903*v.x-.7373689*v.y);}
fn luma(c:vec3f) -> f32 {return dot(c,vec3f(.2126,.7152,.0722));}
fn uv_for(clip:vec4f) -> vec2f {return clip.xy/max(clip.w,.000001)*vec2f(.5,-.5)+.5;}
// Unified Reverse-Z depth helpers (near=1, far=0) shared across live and film views.
fn camera_near()->f32{return select(.07,f.clip_planes.x,f.clip_planes.x>0.);}
fn camera_far()->f32{return select(490.,f.clip_planes.y,f.clip_planes.y>0.);}
fn clip_directed()->bool{return f.camera_dir.w>.5;}
fn camera_axial(z:f32)->f32{
    let n=camera_near();let far=camera_far();
    return n*far/max(1e-7,n+z*(far-n));
}
fn camera_ray(uv:vec2f)->vec3f{
    let xy=(uv-.5)*vec2f(2.,-2.);
    return f.camera_dir.xyz+f.inv_clip[0].xyz*xy.x+f.inv_clip[1].xyz*xy.y;
}
fn camera_forward()->vec3f{
    return normalize(cross(f.inv_clip[1].xyz,f.inv_clip[0].xyz));
}
fn near_along(ray:vec3f)->f32{
    if !clip_directed(){return 0.;}
    return camera_near()/max(1e-7,dot(ray,camera_forward()));
}
fn point(uv:vec2f,depth:f32) -> vec3f {
    // Computing the axial distance before adding translation avoids cancellation
    // at large far/near ratios and large world camera coordinates.
    return f.eye.xyz+camera_ray(uv)*camera_axial(depth);
}
fn hash2(v:vec2f) -> f32 {
    var a=fract(vec3f(v.xyx)*vec3f(.1031,.1030,.0973));
    a+=dot(a,a.yzx+33.33);
    return fract((a.x+a.y)*a.z);
}
fn hash1(x:f32) -> f32 {return hash2(vec2f(x,x*.9123));}
// The origin of a streamed world moves. A pattern made from a place stays where it was if it leaves
// out what the origin adds, wrapped to the pattern's own period: far from the start the whole sum
// would cost a place its fraction. For a wave along `k` that is a phase, and `turns` full turns
// have to be a whole number of turns for every multiple of the phase that the wave uses.
fn origin_phase(k:vec3f,turns:f32)->f32{
    return origin_phase_at(f.origin.xyz,k,turns);
}
fn wind_origin(old:bool)->vec3f{
    // Streamed shifts translate models into the current local frame.
    // A manual effect origin instead adds to a point for its opening place.
    let here=vec3f(f.sky_diffuse[0].w,f.sky_diffuse[1].w,f.sky_diffuse[2].w);
    let before=vec3f(f.sky_diffuse[3].w,f.sky_diffuse[4].w,f.sky_diffuse[5].w);
    return f.origin.xyz-select(here,before,old);
}
fn origin_phase_at(origin:vec3f,k:vec3f,turns:f32)->f32{
    let phase=dot(origin,k);
    let period=turns*6.28318531;
    return phase-period*round(phase/period);
}
// A place for patterns without a known period, such as those of custom materials. It counts from where
// the level opened, but starts over every 16 km: otherwise its steps would grow to millimetres and
// more. The choice keeps every bit in a world that never moved, whatever a compiler does with the sum.
fn opening_place(p:vec3f)->vec3f{
    return select(p,p-(f.origin.xyz-16384.*round(f.origin.xyz/16384.)),any(f.origin.xyz!=vec3f(0.)));
}
// `o` is what the origin adds to `p`.
fn anchored_noise(p:vec2f,o:vec2f)->f32{
   let q=p-fract(o);
   let cell=floor(q)-floor(o);
   let t=fract(q);
   let u=t*t*(3.-2.*t);
   return mix(mix(hash2(cell),hash2(cell+vec2f(1.,0.)),u.x),
       mix(hash2(cell+vec2f(0.,1.)),hash2(cell+1.),u.x),u.y);
}
fn noise(p:vec2f)->f32{return anchored_noise(p,vec2f(0.));}
fn fbm(p:vec2f)->f32 {
    let w=mat2x2f(1.6,1.2,-1.2,1.6);
    let b=w*p+3.11;
    let c=w*b-2.25;
    return noise(p)*.52+noise(b)*.27+noise(c)*.144+noise(w*c)*.066;
}
fn sunlight()->vec3f{
    return f.direct.rgb+f.storm.y*vec3f(4.12,4.84,6.25);
}
fn sky_factor()->f32{return f.direct.w;}
// The mean light of the sky that is shown, without the gain of the fill light. `zenith` alone is that
// only while no picture hangs there. With one it is the tint of the picture.
fn sky_mean()->vec3f{
    let avg=select(vec3f(1.),max(vec3f(0.),f.sky_diffuse[0].xyz),(oe_has(oe_sky_image)&&f.sky.x>1.5));
    return f.zenith.rgb*avg;
}
fn sky_ambient()->vec3f{return sky_mean()*f.sky.z;}
// Cancellation-free altitude above sea level on the curved planetary sphere.
fn planet_altitude(p:vec3f)->f32{
    let r=max(f.cloud_shell.x,20000.);
    let h=p.y-f.aerial.z;
    let xz2=dot(p.xz,p.xz);
    let rh=r+h;
    let dist=sqrt(max(1.,xz2+rh*rh));
    return (xz2+h*(2.*r+h))/(dist+r);
}
// Altitude can increase by at most one metre per metre along a view ray.
// A wall closer than even the nearest cloud shell cannot be veiled by one.
// Test both shells, since a scene can place its cirrus below the cumulus.
fn below_clouds(d: f32) -> bool {
    let bottom = min(f.cloud_shell.y, f.cloud_shell.w) - f.aerial.z;
    return d < bottom - planet_altitude(f.eye.xyz);
}
// Cancellation-free ray intersection with a planetary shell at altitude `alt`
// above sea level (`f.aerial.z`), matching `cloud_intersect_sphere` in clouds.wgsl.
fn cloud_sphere_hits(eye:vec3f,d:vec3f,alt:f32)->vec2f{
    let r=max(f.cloud_shell.x,20000.);
    let h_eye=eye.y-f.aerial.z;
    let o=vec3f(eye.x,r+h_eye,eye.z);
    let b=dot(o,d);
    let c=dot(eye.xz,eye.xz)+(h_eye-alt)*(2.*r+h_eye+alt);
    let disc=b*b-c;
    if disc<=0.{return vec2f(-1.,-1.);}
    let s=sqrt(disc);
    if b>=0.{return vec2f(-b-s,-c/max(b+s,1e-5));}
    return vec2f(c/max(-b+s,1e-5),-b+s);
}
// Effective normalized top fraction of the cumulus layer for `f.cloud_shape.y`
// (cloud_type) and `f.cloud_shape.w` (anvil), matching `cloud_height_profile`.
fn cloud_top_fraction()->f32{
    let ctype=sat(f.cloud_shape.y);
    let t0=sat(ctype*2.);
    let t1=sat(ctype*2.-1.);
    var top=mix(mix(.375,.625,t0),.89,t1);
    if f.cloud_shape.w>.01&&ctype>.5{
        top=max(top,mix(top,.98,sat(f.cloud_shape.w)*smoothstep(.5,.92,ctype)));
    }
    return clamp(top,.20,1.);
}
// Closed-form antiderivative and value of a C^1 smoothstep density envelope on
// u in [0, 1] (rising over [0, a], plateau on [a, 1 - b], falling over [1 - b, 1]).
fn cloud_profile_cdf(u_in:f32,a:f32,b:f32)->f32{
    let u=sat(u_in);
    if u<=a{
        let x=u/max(a,1e-5);
        return a*x*x*x*(1.-.5*x);
    }
    let top=1.-b;
    let base_area=.5*a;
    if u<=top{return base_area+(u-a);}
    let v=(u-top)/max(b,1e-5);
    return base_area+(top-a)+b*(v-v*v*v*(1.-.5*v));
}
fn cloud_profile_weight(u:f32,a:f32,b:f32)->f32{
    if u<=0.||u>=1.{return 0.;}
    return smoothstep(0.,a,u)*(1.-smoothstep(1.-b,1.,u));
}
fn cloud_mono_path(eye:vec3f,ray:vec3f,ta:f32,tb:f32,h0:f32,inv_span:f32,a:f32,b:f32)->f32{
    let len=tb-ta;
    if len<=1e-4{return 0.;}
    let ua=sat((planet_altitude(eye+ray*ta)-h0)*inv_span);
    let ub=sat((planet_altitude(eye+ray*tb)-h0)*inv_span);
    let du=abs(ub-ua);
    let w=select(cloud_profile_weight(.5*(ua+ub),a,b),abs(cloud_profile_cdf(ub,a,b)-cloud_profile_cdf(ua,a,b))/max(du,1e-5),du>.001);
    return len*w;
}
// Strictly monotonic, C^2-smooth vertical-profile-weighted path length along
// [ta, tb] inside [h0, h0 + span], splitting at the planetary tangent point.
fn cloud_weighted_span(eye:vec3f,ray:vec3f,ta:f32,tb:f32,h0:f32,inv_span:f32,a:f32,b:f32,t_min:f32)->f32{
    if tb<=ta+1e-4{return 0.;}
    if ta<t_min&&t_min<tb{
        return cloud_mono_path(eye,ray,ta,t_min,h0,inv_span,a,b)+cloud_mono_path(eye,ray,t_min,tb,h0,inv_span,a,b);
    }
    return cloud_mono_path(eye,ray,ta,tb,h0,inv_span,a,b);
}
// Profile-weighted optical path through the active cumulus shell along [near_t, t_limit].
fn cloud_cumulus_path(eye:vec3f,ray:vec3f,near_t:f32,t_limit:f32)->f32{
    if f.cloud_shape.x<=.0001||f.cloud_shape.z<=.0001||f.cloud_shell.z<=0.||t_limit<=near_t{return 0.;}
    let h0=f.cloud_shell.y-f.aerial.z;
    let thick=max(f.cloud_shell.z,100.);
    let top_f=cloud_top_fraction();
    let span=max(thick*top_f,20.);
    let h1=h0+span;
    let alt_eye=planet_altitude(eye);
    let s0=cloud_sphere_hits(eye,ray,h0);
    let s1=cloud_sphere_hits(eye,ray,h1);
    var t0=0.;var t1=0.;var t2=0.;var t3=0.;
    if alt_eye<h0{
        if s0.y>0.&&s1.y>s0.y{
            t0=max(near_t,s0.y);t1=min(t_limit,s1.y);
        }
    }else if alt_eye<=h1{
        if s0.x>0.{
            t0=near_t;t1=min(t_limit,s0.x);
            if s0.y>s0.x&&s0.y<t_limit&&s1.y>s0.y{
                t2=max(near_t,s0.y);t3=min(t_limit,s1.y);
            }
        }else if s1.y>near_t{
            t0=near_t;t1=min(t_limit,s1.y);
        }
    }else{
        if s1.y>0.&&s1.x<t_limit{
            if s0.x>0.&&s0.x>s1.x{
                t0=max(near_t,s1.x);t1=min(t_limit,s0.x);
                if s0.y>s0.x&&s0.y<t_limit&&s1.y>s0.y{
                    t2=max(near_t,s0.y);t3=min(t_limit,s1.y);
                }
            }else{
                t0=max(near_t,max(0.,s1.x));t1=min(t_limit,s1.y);
            }
        }
    }
    if t1<=t0+1e-4&&t3<=t2+1e-4{return 0.;}
    let r=max(f.cloud_shell.x,20000.);
    let o=vec3f(eye.x,r+(eye.y-f.aerial.z),eye.z);
    let t_min=-dot(o,ray);
    let ctype=sat(f.cloud_shape.y);
    let base_soft=clamp(mix(.05,.11,ctype)/top_f,.05,.35);
    let top_soft=clamp(mix(.10,.22,1.-ctype*.5)/top_f,.10,.45);
    let inv_span=1./span;
    return cloud_weighted_span(eye,ray,t0,t1,h0,inv_span,base_soft,top_soft,t_min)
          +cloud_weighted_span(eye,ray,t2,t3,h0,inv_span,base_soft,top_soft,t_min);
}
// Ray intersection distance with the upper cirrus shell inside (near_t, t_limit),
// or -1 when cirrus is inactive or missed.
fn cloud_cirrus_hit(eye:vec3f,ray:vec3f,near_t:f32,t_limit:f32)->f32{
    if f.cloud_detail.w<=.0001{return -1.;}
    let h_c=f.cloud_shell.w-f.aerial.z;
    let sc=cloud_sphere_hits(eye,ray,h_c);
    let t_c=select(sc.x,sc.y,planet_altitude(eye)<h_c);
    if t_c<=near_t||t_c>=t_limit{return -1.;}
    return t_c;
}
// Partition a screen-space raymarched cloud sample `(cl.rgb, cl.a)` (integrated
// over `[near_t, scene_d]`) to the foreground segment `[near_t, effect_d]` in
// front of a transparent surface/effect at distance `effect_d`.
fn cloud_layer_to(cl:vec4f,log_cloud_d:f32,eye:vec3f,ray:vec3f,near_t:f32,scene_d:f32,solid:bool,effect_d:f32)->vec4f{
    let tr=sat(cl.a);
    if tr>=.9999&&all(cl.rgb<=vec3f(1e-5)){return vec4f(0.,0.,0.,1.);}
    if solid&&effect_d>=scene_d*.999{return cl;}
    var eff_limit=scene_d;
    if !solid{
        let r=max(f.cloud_shell.x,20000.);
        let alt_eye=planet_altitude(eye);
        eff_limit=max(95000.,sqrt(max(0.,alt_eye)*(2.*r+max(0.,alt_eye)))+f.cloud_shell.z*6.);
        let hit_g=cloud_sphere_hits(eye,ray,-250.);
        if alt_eye>-250.&&hit_g.x>0.{eff_limit=min(eff_limit,hit_g.x);}
    }
    var frac=0.;
    if f.cloud_shell.z<=0.{
        if log_cloud_d>.05{
            let cd=exp2(clamp(log_cloud_d,0.,20.))-1.;
            frac=smoothstep(cd*.5,cd*1.5,effect_d);
        }
    }else{
        let w_total=cloud_cumulus_path(eye,ray,near_t,eff_limit);
        let w_eff=cloud_cumulus_path(eye,ray,near_t,min(effect_d,eff_limit));
        let t_c=cloud_cirrus_hit(eye,ray,near_t,eff_limit);
        var w_opt=w_total;
        if w_total>1e-3&&log_cloud_d>.05{
            let avg_d=exp2(clamp(log_cloud_d,0.,20.))-1.;
            let w_mean=cloud_cumulus_path(eye,ray,near_t,min(avg_d,eff_limit));
            if w_mean>1e-3{
                let tau=-log(max(tr,1e-4));
                let ratio=select(2.+tau*(1./3.),tau*(1.-tr)/max(1.-(1.+tau)*tr,1e-4),tau>.05);
                w_opt=clamp(w_mean*ratio,1e-3,w_total);
            }else if t_c>0.{
                w_opt=0.;
            }
            if t_c>0.&&avg_d>t_c-clamp(t_c*.02,20.,250.)&&cloud_cumulus_path(eye,ray,near_t,min(t_c,eff_limit))>=w_total*.999{
                w_opt=0.;
            }
        }
        var w_cir_tot=0.;
        var w_cir_eff=0.;
        if t_c>0.{
            let band=clamp(t_c*.02,20.,250.);
            w_cir_tot=80.*f.cloud_detail.w;
            w_cir_eff=w_cir_tot*smoothstep(t_c-band,t_c+band,effect_d);
        }
        let denom=w_opt+w_cir_tot;
        if denom>1e-4{
            frac=sat((min(w_eff,w_opt)+w_cir_eff)/denom);
        }
    }
    if frac<=1e-5{return vec4f(0.,0.,0.,1.);}
    if frac>=.9999{return cl;}
    let tau=-log(max(tr,1e-4));
    let tr_v=exp(-tau*frac);
    let op=1.-tr;
    let rad_scale=select(frac,(1.-tr_v)/op,op>1e-4);
    return vec4f(cl.rgb*rad_scale,tr_v);
}
// Analytic camera-to-effect cloud transmittance along `origin -> target_p`
// (distance `d`) using only the Frame uniform. Shares the curved-planet shell
// geometry and vertical density profile with `cloud_layer_to` so gas plumes
// and particles before, inside and beyond cloud decks extinguish smoothly.
fn cloud_transmittance(origin:vec3f,target_p:vec3f,d:f32)->f32{
    if f.cloud_ctrl.x==0u||d<=1e-4{return 1.;}
    let has_cumulus=f.cloud_shape.x>.0001&&f.cloud_shape.z>.0001&&f.cloud_shell.z>0.;
    let has_cirrus=f.cloud_detail.w>.0001;
    if !has_cumulus&&!has_cirrus{return 1.;}
    let h0=f.cloud_shell.y-f.aerial.z;
    let h_c=f.cloud_shell.w-f.aerial.z;
    let lowest=select(h_c,select(h0,min(h0,h_c),has_cirrus),has_cumulus);
    let alt_eye=planet_altitude(origin);
    let alt_p=planet_altitude(target_p);
    if alt_eye<=lowest&&alt_p<=lowest{return 1.;}
    let ray=(target_p-origin)/d;
    var tau=0.;
    if has_cumulus{
        let w_path=cloud_cumulus_path(origin,ray,0.,d);
        if w_path>1e-4{
            let cov=sat(f.cloud_shape.x);
            let ramp=smoothstep(0.,.06,cov);
            let boost=smoothstep(.82,1.,cov)*.45;
            let thr_k=mix(.82,.55,sat(f.cloud_detail.y));
            let erode_k=1.-.42*sat(f.cloud_detail.x)*mix(.24,.52,sat(f.cloud_detail.y));
            let w0=sat(.55*1.15-(1.-cov)*1.05+boost)*ramp;
            let w1=sat(.76*1.15-(1.-cov)*1.05+boost)*ramp;
            let t0=(1.-w0)*thr_k;
            let t1=(1.-w1)*thr_k;
            let d0=sat((.32-t0)/max(1.-t0,1e-5))*w0;
            let d1=sat((.46-t1)/max(1.-t1,1e-5))*w1;
            let sigma=(.55*d0+.45*d1)*erode_k*.96*f.cloud_shape.z*.016;
            tau+=w_path*sigma;
        }
    }
    if has_cirrus{
        let t_c=cloud_cirrus_hit(origin,ray,0.,1e7);
        if t_c>0.{
            let band=clamp(t_c*.02,20.,250.);
            let cir_frac=smoothstep(t_c-band,t_c+band,d);
            if cir_frac>1e-4{
                let c_cov=sat(f.cloud_detail.w);
                let thr=mix(.84,.22,c_cov);
                let dens=smoothstep(thr,min(.99,thr+.36),.56)*c_cov;
                let r=max(f.cloud_shell.x,20000.);
                let p_c=origin+ray*t_c;
                let up_p=normalize(vec3f(p_c.x,r+(p_c.y-f.aerial.z),p_c.z));
                let cos_v=max(abs(dot(up_p,ray)),.14);
                let od=(dens*.42/cos_v)*exp(-t_c*.0000065);
                tau+=od*cir_frac;
            }
        }
    }
    if tau<=1e-6{return 1.;}
    return exp(-min(tau,32.));
}
// Smoke and other see-through pieces that only cast shadows. The map holds how much light their
// layers take, and that times their depth and its square: see haze_shadow.rs.
fn haze_shadow(p:vec3f)->f32{
    let at=vec4f(p,1.);
    let uv=vec2f(dot(f.haze_u,at),dot(f.haze_v,at));
    let margin=min(min(uv.x,1.-uv.x),min(uv.y,1.-uv.y));
    if margin<=0.{return 1.;}
    let side=f.haze_ctrl.y;
    let s=textureSampleLevel(cloud_shadow_map,sky_sampler,clamp(uv*side,vec2f(.5),vec2f(side-.5))/vec2f(textureDimensions(cloud_shadow_map,0)),0.);
    if s.x<.002{return 1.;}
    let mean=s.y/s.x;
    let spread=sqrt(max(0.,s.z/s.x-mean*mean))+f.haze_ctrl.w;
    let above=smoothstep(-1.7,1.7,(dot(f.haze_z,at)-mean)/spread);
    return mix(1.,exp(-s.x*above),smoothstep(0.,.08,margin));
}
// Volumetric cloud shadow lookup (from the sun-aligned 2D cloud optical-depth
// shadow map) combined with finite AirCell volume chords.
fn cloud_shadow(p:vec3f)->f32{
    var shadow=1.-f.weather.z*.24;
    if f.cloud_ctrl.y!=0u&&f.sun.y>.015{
        let uv=vec2f(dot(f.cloud_shadow_u,vec4f(p,1.)),dot(f.cloud_shadow_v,vec4f(p,1.)));
        let margin=min(min(uv.x,1.-uv.x),min(uv.y,1.-uv.y));
        if margin>0.{
            // Soft shadows share the texture, left of the clouds.
            let whole=vec2f(textureDimensions(cloud_shadow_map,0));
            let dim=select(whole,vec2f(f.haze_ctrl.z),f.haze_ctrl.y>0.);
            let place=clamp(uv*dim,vec2f(.5),max(vec2f(.5),dim-.5))+vec2f(f.haze_ctrl.y,0.);
            let s=textureSampleLevel(cloud_shadow_map,sky_sampler,place/whole,0.);
            let alt=planet_altitude(p);
            var col_t=s.x;
            if alt>=s.z{
                col_t=1.;
            }else if alt>s.y&&s.z>s.y+1.{
                let above=sat((s.z-alt)/(s.z-s.y));
                col_t=mix(1.,s.x,above);
            }
            shadow*=mix(1.,col_t,smoothstep(0.,.10,margin));
        }
    }
    shadow=max(.10,shadow);
    if f.haze_ctrl.x>0.{shadow*=haze_shadow(p);}
    // Cheap sun-ray chord for probe and forward illumination. The view
    // integral uses the eroded 3D density field in the composition pass.
    for(var i=0u;oe_has(oe_air_cells)&&i<f.air_counts.x;i++){
        let cell=f.air[i];
        let origin=(p-cell.center.xyz)/cell.radius.xyz;
        let u=f.sun.xyz/cell.radius.xyz;
        let a=dot(u,u);let b=dot(u,origin);
        let q=b*b-a*(dot(origin,origin)-1.);
        if q>0.{
            let t=max(0.,(-b+sqrt(q))/a)-max(0.,(-b-sqrt(q))/a);
            let depth=t*cell.radius.w*mix(.15,.42,1.-cell.albedo.w);
            shadow*=.26+.74*exp(-depth*sat(q/a));
        }
    }
    return shadow;
}
fn panorama(v:vec3f,mip:f32)->vec3f{
    if f.sky.x<1.5{return f.zenith.xyz;}
    // The compact texture begins at the second logical mip. Bound latitude
    // to pixel centres so wrapping at the longitude seam cannot mix poles.
    let base=f32(f.settings.x);
    let logical=select(mip+base,mip,(oe_has(oe_sky_image)&&f.sky.w>.5));
    let edge=exp2(clamp(ceil(logical),base,6.))*(1./2048.);
    return panorama_lookup(v,max(0.,logical-base),edge);
}
fn panorama_lookup(v:vec3f,level:f32,edge:f32)->vec3f{
    let uv=vec2f(.5+atan2(v.z,v.x+.000001)*.159154943+f.sky.y,
        clamp(acos(clamp(v.y,-1.,1.))*.318309886,edge,1.-edge));
    let color=textureSampleLevel(sky_image,sky_sampler,uv,level).rgb;
    return (exp2(color*15.)-1.)*(1./512.)*f.zenith.rgb;
}
fn environment_lobe(v:vec3f,rough:f32)->vec3f{
    let mip=select(rough*rough*5.8,6.*sqrt(sat(rough)),(oe_has(oe_sky_image)&&f.sky.w>.5));
    return panorama(v,mip)*f.sky.z;
}
fn cloud_sky_coupled()->bool{
    return f.sky.x<.5&&(f.cloud_ctrl.w&2u)!=0u;
}
fn cloud_sky_panorama(v:vec3f)->vec3f{
    let d=normalize(v+vec3f(0.,1e-7,0.));
    let h=max(1.,f32(textureDimensions(sky_image,0).y));
    let edge=.5/h;
    let uv=vec2f(.5+atan2(d.z,d.x+1e-6)*.159154943,clamp(acos(clamp(d.y,-1.,1.))*.318309886,edge,1.-edge));
    return textureSampleLevel(sky_image,sky_sampler,uv,0.).rgb;
}
// The nine terms of the sky's light on a surface. Keep the loop: Apple's compiler holds every
// frame value that a shader spells out in registers. With these 27 written out, the forward pass
// was 8 to 16 values short of a fault that stops the compiler ("Failed to encode", macOS 27).
fn sky_harmonics(n:vec3f)->vec3f{
    var terms=array<f32,9>(1.,n.x,n.y,n.z,n.x*n.y,n.y*n.z,n.z*n.x,3.*n.y*n.y-1.,n.x*n.x-n.z*n.z);
    var sum=vec3f(0.);
    for(var i=0u;i<9u;i++){sum+=f.sky_diffuse[i].rgb*terms[i];}
    return max(vec3f(0.),sum);
}
fn environment_diffuse(n:vec3f)->vec3f{
    if cloud_sky_coupled(){
        return sky_harmonics(n)*f.sky.z;
    }
    if (!oe_has(oe_sky_image)||f.sky.x<1.5){
        // Hemispherical approximation outside the diffuse probe grids.
        // A solid earth occludes the lower hemisphere, a void does not.
        let openness=select(.5+.5*n.y,1.,f.trail.w>.5);
        // What sky_ambient is without a sky image. Don't call it: with its read of
        // sky_diffuse in this branch, Apple's compiler fails on streamed ground.
        return f.zenith.rgb*f.sky.z*mix(.22,1.,sat(openness));
    }
    let yaw=f.sky.y*TAU;
    let turned=vec3f(cos(yaw)*n.x-sin(yaw)*n.z,n.y,sin(yaw)*n.x+cos(yaw)*n.z);
    return sky_harmonics(turned)*f.zenith.rgb*f.sky.z;
}
fn environment_brdf(nv:f32,r:f32,f0:vec3f)->vec3f{
    // The 128×64 radiance level holds two 64-square integrals in alpha.
    let p=(clamp(vec2f(nv,r),vec2f(0.),vec2f(1.))*63.+.5)/vec2f(128.,64.);
    let lod=4.-f32(f.settings.x);
    let a=textureSampleLevel(sky_image,sky_sampler,p,lod).a;
    let b=textureSampleLevel(sky_image,sky_sampler,p+vec2f(.5,0.),lod).a;
    return f0*a+b;
}
// The share of light a GGX lobe reflects, f0 times a plus b, as the
// prefiltered table above holds it (alpha the square of roughness,
// height-correlated Smith, Schlick Fresnel), for skies without that table.
// A least-squares polynomial in the view cosine and roughness, with the
// Fresnel term b fitted in log space: within 7 percent for f0 .04 and 0.06
// for metals, from cosines .02 and roughness .03.
fn lobe_albedo(nv:f32,r:f32,f0:vec3f)->vec3f{
    let x=clamp(nv,.02,1.);
    let y=clamp(r,.03,1.);
    let k0=vec2f(-0.1138431,0.2054407)+y*(vec2f(1.689592,-2.7721)+y*(vec2f(3.716014,-4.060428)+y*(vec2f(-9.214408,5.16019)+y*(vec2f(4.874023,-1.5951)))));
    let k1=vec2f(7.215432,-9.396203)+y*(vec2f(-42.13005,58.37255)+y*(vec2f(73.12699,-157.5198)+y*(vec2f(-48.00529,167.2343)+y*(vec2f(7.214236,-66.04195)))));
    let k2=vec2f(-21.55344,20.56777)+y*(vec2f(238.7062,-217.9992)+y*(vec2f(-643.7868,611.1631)+y*(vec2f(667.3913,-680.8568)+y*(vec2f(-234.5174,279.0395)))));
    let k3=vec2f(34.481,-50.35018)+y*(vec2f(-528.1975,353.5384)+y*(vec2f(1634.019,-722.7357)+y*(vec2f(-1872.083,609.9373)+y*(vec2f(722.7097,-212.7848)))));
    let k4=vec2f(-27.93251,35.33278)+y*(vec2f(508.2303,-302.7799)+y*(vec2f(-1672.301,438.2005)+y*(vec2f(1999.433,-110.3802)+y*(vec2f(-800.6428,-40.03159)))));
    let k5=vec2f(8.925376,-3.123343)+y*(vec2f(-178.866,111.9088)+y*(vec2f(608.5026,-167.5598)+y*(vec2f(-744.4217,13.10166)+y*(vec2f(303.8376,39.33918)))));
    let p=k0+x*(k1+x*(k2+x*(k3+x*(k4+x*(k5)))));
    return f0*sat(p.x)+vec3f(max(0.,exp(p.y)-.001));
}
fn integrated_sky(v:vec3f)->vec3f{
    let size=vec2f(textureDimensions(sky_image,0));
    let t=vec2f((1.-dot(v,f.sun.xyz))*.5,v.y);
    let uv=(.5+sqrt(clamp(t,vec2f(0.),vec2f(1.)))*(size-1.))/size;
    return textureSampleLevel(sky_image,sky_sampler,uv,0.).rgb;
}
fn sky_light(v:vec3f)->vec3f{
    if (oe_has(oe_sky_image)&&f.sky.x>.5){return panorama(v,select(4.45,3.14,(oe_has(oe_sky_image)&&f.sky.w>.5)))*f.sky.z;}
    if cloud_sky_coupled(){return cloud_sky_panorama(v)*f.sky.z;}
    return integrated_sky(v)*f.sky.z;
}
fn horizon(v:vec3f)->vec3f{
    if (oe_has(oe_sky_image)&&f.sky.x>.5){return panorama(v,0.);}
    if cloud_sky_coupled(){return cloud_sky_panorama(v);}
    return integrated_sky(v);
}
// Air has two parts, and both thin with height. Its molecules take blue first and reach far up, its
// dust takes all colours nearly alike and stays low. They are those of the sky (`SkySpectrum`), so a
// mountain fades into the sky behind it. Fog lies near the ground, and rain and snow fill the air below the clouds.
const AIR_MOLECULES=vec3f(6.7666e-6,1.32e-5,2.9456e-5);
const AIR_DUST=vec3f(.84615,1.,1.22222);
struct Air{
    through:vec3f, // what is left of the light from behind
    share:vec3f,   // how much of the sky behind it the air shows
}
// The mean density of a layer between two heights, in units of its scale height.
fn air_mean(h:vec2f)->f32{
    let span=abs(h.y-h.x);
    return exp(-min(h.x,h.y))*select(1.-span*.5,(1.-exp(-span))/max(.0001,span),span>.001);
}
// Metres of air as at sea level from a height to space, on a round planet (after Schueler 2012).
fn air_beyond(per_metre:f32,height:f32,rise:f32)->f32{
    let level=sqrt(1.5707963*f.clear_air.w*per_metre);
    return exp(-height*per_metre)/per_metre*level/((level-1.)*max(rise,0.)+1.);
}
// Rain and snow fall from the clouds: the share of a way between two heights that is below their base.
fn below_base(y:vec2f)->f32{
    let base=select(1500.,f.cloud_shell.y-f.aerial.z,f.cloud_shell.z>0.);
    let low=min(y.x,y.y);
    return sat((base-low)/max(max(y.x,y.y)-low,1.));
}
fn aerial_perspective(origin:vec3f,p:vec3f,d:f32)->Air{
    return air_between(origin,p,d,1.);
}
// `falling` is 0 to leave out rain and snow.
fn air_between(origin:vec3f,p:vec3f,d:f32,falling:f32)->Air{
    let y=max(vec2f(0.),vec2f(origin.y,p.y)-f.aerial.z);
    let fog=d*(f.aerial.x*air_mean(y/max(.001,f.aerial.y))+f.aerial.w*falling*below_base(y));
    var air=vec3f(0.);
    var whole=vec3f(1.);
    if f.clear_air.x>0.{
        air=d*(AIR_MOLECULES*air_mean(y*f.clear_air.x)+AIR_DUST*(f.clear_air.z*air_mean(y*f.clear_air.y)));
        // The sky holds the light of all the air behind it. What lies in front of `p` is a part of that.
        let rise=(p.y-origin.y)/max(d,.001);
        whole=1.-exp(-AIR_MOLECULES*air_beyond(f.clear_air.x,y.x,rise)-AIR_DUST*(f.clear_air.z*air_beyond(f.clear_air.y,y.x,rise)));
    }
    let depth=air+fog;
    let through=exp(-depth);
    return Air(through,min(vec3f(1.),(1.-through)/max(depth,vec3f(1e-6))*(air/max(whole,vec3f(1e-4))+fog)));
}
// The same as one number, for green light.
fn aerial_transmittance(origin:vec3f,p:vec3f,d:f32)->f32{
    return aerial_perspective(origin,p,d).through.g;
}
// How much a metre of fog and dust scatters at a height, for shafts of light.
fn haze_density(y:f32)->f32{
    let h=max(0.,y-f.aerial.z);
    return f.aerial.x*exp(-h/max(.001,f.aerial.y))+f.aerial.w*below_base(vec2f(h))+f.clear_air.z*exp(-h*f.clear_air.y);
}
// Whether there is enough in the air for shafts of light, from 0 to 1.
fn haze_shafts()->f32{
    return sat((f.aerial.w+f.clear_air.z+f.aerial.x)*510.);
}
fn atmosphere(p:vec3f,c:vec3f,dir:vec3f,d:f32)->vec3f{
    let air=aerial_perspective(f.eye.xyz,p,d);
    return c*air.through+horizon(dir)*air.share;
}
// Shared-exponent HDR linear RGB packing (9-bit R, 9-bit G, 8-bit B, 6-bit
// exponent biased by 32 -> [2^-32, 2^31], ~0.2-0.4% precision) used to carry
// separated forward environment specular and DDGI diffuse into screen.wgsl.
// 20-bit shared-exponent HDR RGB (R5G5B5E5, exponent biased by 15 -> [2^-15, 2^16])
// and 11-bit perceptual sqrt-encoded RGB (R4G4B3) packed into a 64-bit Rgba16Uint MRT
// so forward shaders preserve TBDR Early-Z/HSR and keep writes in on-chip tile memory.
fn pack_hdr20(c_in:vec3f)->u32{
    let c=clamp(c_in,vec3f(0.),vec3f(65504.));
    let m=max(c.r,max(c.g,c.b));
    if m<=1e-5{return 0u;}
    let ef=clamp(floor(log2(m))+1.,-15.,16.);
    let scale=exp2(-ef);
    let r=min(31u,u32(round(c.r*scale*31.)));
    let g=min(31u,u32(round(c.g*scale*31.)));
    let b=min(31u,u32(round(c.b*scale*31.)));
    let e=u32(ef+15.);
    return r|(g<<5u)|(b<<10u)|(e<<15u);
}
fn unpack_hdr20(bits:u32)->vec3f{
    if bits==0u{return vec3f(0.);}
    let r=f32(bits&31u)*(1./31.);
    let g=f32((bits>>5u)&31u)*(1./31.);
    let b=f32((bits>>10u)&31u)*(1./31.);
    let e=f32((bits>>15u)&31u)-15.;
    return vec3f(r,g,b)*exp2(e);
}
fn pack_rgb11(c_in:vec3f)->u32{
    let s=sqrt(clamp(c_in,vec3f(0.),vec3f(1.)));
    let r=min(15u,u32(round(s.r*15.)));
    let g=min(15u,u32(round(s.g*15.)));
    let b=min(7u,u32(round(s.b*7.)));
    return r|(g<<4u)|(b<<8u);
}
fn unpack_rgb11(bits:u32)->vec3f{
    let s=vec3f(f32(bits&15u)*(1./15.),f32((bits>>4u)&15u)*(1./15.),f32((bits>>8u)&7u)*(1./7.));
    return s*s;
}
struct IndirectSample{
    env_spec:vec3f,
    gi_fwd:vec3f,
    spec_weight:vec3f,
    diffuse_tint:vec3f,
    gi_ok:bool,
    valid:bool,
}
fn pack_indirect_gbuf(env_spec:vec3f,gi_fwd:vec3f,spec_weight:vec3f,diffuse_tint:vec3f,gi_ok:bool)->vec4u{
    let e0=pack_hdr20(env_spec);
    let g0=pack_hdr20(gi_fwd);
    let sw=pack_rgb11(spec_weight);
    let dt=pack_rgb11(diffuse_tint);
    let w0=e0&0xffffu;
    let w1=g0&0xffffu;
    let w2=((e0>>16u)&15u)|(((g0>>16u)&15u)<<4u)|((sw&255u)<<8u);
    let w3=((sw>>8u)&7u)|((dt&2047u)<<3u)|(select(0u,1u,gi_ok)<<14u)|0x8000u;
    return vec4u(w0,w1,w2,w3);
}
fn unpack_indirect_gbuf(raw:vec4u)->IndirectSample{
    let valid=(raw.w&0x8000u)!=0u;
    let e0=(raw.x&0xffffu)|((raw.z&15u)<<16u);
    let g0=(raw.y&0xffffu)|(((raw.z>>4u)&15u)<<16u);
    let sw=((raw.z>>8u)&255u)|((raw.w&7u)<<8u);
    let dt=(raw.w>>3u)&2047u;
    return IndirectSample(
        unpack_hdr20(e0),
        unpack_hdr20(g0),
        unpack_rgb11(sw),
        unpack_rgb11(dt),
        (raw.w&0x4000u)!=0u,
        valid,
    );
}
// Shared octahedral normal and RGB9E5 HDR packing helpers for visibility buffer
// and Phase 3 thin G-buffer deferred custom-material shading.
fn oct_sign(v:vec2f)->vec2f{
    return select(vec2f(-1.),vec2f(1.),v>=vec2f(0.));
}
fn oct_encode(n_in:vec3f)->vec2f{
    let n=normalize(n_in+vec3f(0.,1e-20,0.));
    var p=n.xy*(1./(abs(n.x)+abs(n.y)+abs(n.z)));
    if n.z<0.{
        p=(1.-abs(p.yx))*oct_sign(p);
    }
    return clamp(p,vec2f(-1.),vec2f(1.));
}
fn vis_oct_decode(e:vec2f)->vec3f{
    var v=vec3f(e.xy,1.-abs(e.x)-abs(e.y));
    if v.z<0.{
        let s=select(vec2f(-1.),vec2f(1.),v.xy>=vec2f(0.));
        let folded=(1.-abs(v.yx))*s;
        v=vec3f(folded.x,folded.y,v.z);
    }
    return normalize(v+vec3f(0.,1e-20,0.));
}
// Explicit bit-packing helpers for Phase 3 thin G-buffer MRT outputs.
// Avoids Metal AGX compiler register-clobbering miscompilation observed when
// multiple `pack4x8unorm`/`pack2x16snorm`/`pack4x8snorm` intrinsics feed dual
// `Rgba32Uint` MRT outputs in the same fragment entry point.
fn pack_u4x8(v:vec4f)->u32{
    let q=vec4u(round(clamp(v,vec4f(0.),vec4f(1.))*255.));
    return q.x|(q.y<<8u)|(q.z<<16u)|(q.w<<24u);
}
fn pack_s2x16(v:vec2f)->u32{
    let q=vec2i(round(clamp(v,vec2f(-1.),vec2f(1.))*32767.));
    return (u32(q.x)&0xffffu)|((u32(q.y)&0xffffu)<<16u);
}
fn pack_oct2x8(n:vec3f)->u32{
    let q=vec2i(round(clamp(oct_encode(n),vec2f(-1.),vec2f(1.))*127.));
    return (u32(q.x)&255u)|((u32(q.y)&255u)<<8u);
}
fn unpack_oct2x8(bits:u32)->vec3f{
    return vis_oct_decode(unpack4x8snorm(bits&0xffffu).xy);
}
fn pack_rgb9e5(rgb_in:vec3f)->u32{
    let c=clamp(rgb_in,vec3f(0.),vec3f(65408.));
    let max_c=max(c.r,max(c.g,c.b));
    if max_c<1e-7{return 0u;}
    var exp_shared=clamp(i32(floor(log2(max_c)))+16,0,31);
    var denom=exp2(f32(exp_shared-24));
    if round(max_c/denom)>=512.&&exp_shared<31{
        exp_shared+=1;
        denom*=2.;
    }
    let r=min(u32(round(c.r/denom)),511u);
    let g=min(u32(round(c.g/denom)),511u);
    let b=min(u32(round(c.b/denom)),511u);
    return r|(g<<9u)|(b<<18u)|(u32(exp_shared)<<27u);
}
fn unpack_rgb9e5(packed:u32)->vec3f{
    let exp_shared=i32(packed>>27u);
    let scale=exp2(f32(exp_shared-24));
    return vec3f(f32(packed&511u),f32((packed>>9u)&511u),f32((packed>>18u)&511u))*scale;
}
const CGBUF_UNLIT:u32=1u;
const CGBUF_CANOPY:u32=2u;
const CGBUF_ORGANIC:u32=4u;
const CGBUF_ALLOW_LIGHT:u32=8u;
const CGBUF_HAS_COAT:u32=16u;
const CGBUF_HAS_SHEEN:u32=32u;
const CGBUF_FABRIC:u32=64u;
const CGBUF_CONDUCTOR:u32=128u;
struct Quad {
  @builtin(position) pos:vec4f,
  @location(0) uv:vec2f,
}
@vertex fn fullscreen(@builtin(vertex_index) i:u32)->Quad{
  let uv=vec2f(f32((i<<1u)&2u),f32(i&2u));
  var o:Quad;o.pos=vec4f(uv*vec2f(2.,-2.)+vec2f(-1.,1.),0.,1.);o.uv=uv;return o;
}

// Tinted glass. `tone` is what passes a flat piece head on, as a share of each
// colour. How much of its absorption glass of this weight shows:
fn glass_depth(weight:f32)->f32{return mix(.18,.43,weight);}
// How much longer than straight across a ray is in flat glass that it meets
// at the cosine `c`.
fn glass_slant(c:f32,reflectance:f32)->f32{
    let root=sqrt(reflectance);
    return inverseSqrt(max(.04,1.-(1.-c*c)*sq((1.-root)/(1.+root))));
}
// What a face lets straight through of light that goes `across` times the depth
// of the glass and meets it at the cosine `c`. Each face of a closed piece takes
// its part of what the depth absorbs, and the way in alone what the glass holds
// back.
fn glass_passes(tone:vec3f,weight:f32,reflectance:f32,c:f32,across:f32,closed:bool,into:bool)->vec3f{
    let kept=pow(clamp(tone,vec3f(.05),vec3f(.995)),vec3f(glass_depth(weight)*across));
    let fresnel=reflectance+(1.-reflectance)*pow(1.-c,5.);
    return kept*(select(weight,1.,closed&&!into)*(1.-fresnel)/select(1.+fresnel,1.,closed));
}
// Set in custom_mat.z of a piece that light takes the colour of, if what enters it
// has to leave it again. Match instance_rows.
const CLOSED_PIECE:u32=2147483648u;
// How far along the axis of a lamp's view a point lies, as a share of the range,
// or through the map of the sun, whose frame has zero in place of the range. A
// half has few steps near one, so the share counts through all halves from the
// least normal one to one, which keeps the order. `packed` in local_blit.wgsl
// reads it.
fn pane_reach(p:vec3f)->f32{
    let at=f.sun_near*vec4f(p,1.);
    return unpack2x16float(1024u+u32(sat(select(at.w*f.sun.w,at.z,f.sun.w==0.))*14335.)).x;
}
// What all panes before a texel of the near map of the sun let through of each
// colour, and how deep in the map the nearest of them is: `pack_sun_panes` in
// local_blit.wgsl packed it into the bits of a depth. No glass is a depth of one.
fn sun_pane_unpack(depth:f32)->vec4f{
    let bits=bitcast<u32>(depth)-0x800000u;
    if bits>=0x3f000000u{return vec4f(1.,1.,1.,8.);}
    let c=vec3f(f32((bits>>24u)&31u),f32((bits>>18u)&63u),f32((bits>>13u)&31u))/vec3f(31.,63.,31.);
    return vec4f(c*c,f32(bits&8191u)*(1./8191.));
}
// How much deeper than the glass that it finds so many texels away a point has to
// be to lie behind it. Otherwise glass that the sun meets at a slant would stand
// before itself.
fn sun_pane_near(texels:f32)->f32{return 2.*texels*f.cascade_pitch[0]/max(f.cascade_depth.x,1e-3);}
// The colour that the sun has at `p` behind tinted glass, from the four texels
// around it. The maps of the sun have a third layer for it once such glass
// stands in the near one: see sun_panes.blood.
fn sun_glass_near(map:texture_depth_2d_array,p:vec3f)->vec3f{
    if textureNumLayers(map)<3u{return vec3f(1.);}
    let at=f.sun_near*vec4f(p,1.);
    let uv=at.xy*vec2f(.5,-.5)+.5;
    if any(uv<vec2f(.008))||any(uv>vec2f(.992)){return vec3f(1.);}
    let texel=uv*f32(textureDimensions(map).x)-.5;
    let corner=floor(texel);
    let w=texel-corner;
    let here=at.z-sun_pane_near(1.);
    var sum=vec3f(0.);
    for(var k=0u;k<4u;k++){
        let c=vec2f(f32(k&1u),f32(k>>1u));
        let pane=sun_pane_unpack(textureLoad(map,vec2i(corner+c),2,0));
        let share=mix(1.-w,w,c);
        sum+=share.x*share.y*select(vec3f(1.),pane.rgb,here>pane.a);
    }
    return sum;
}
// How much a model bends at a point: one over the radius in metres.
fn pane_round(p:vec3f,normal:vec3f)->f32{
    let n=normalize(normal+vec3f(1e-15));
    return max(length(dpdx(n)),length(dpdy(n)))/max(max(length(dpdx(p)),length(dpdy(p))),1e-6);
}
// The same at a point of a model that the lamp at `f.eye` shines on.
fn pane_passes(p:vec3f,normal:vec3f,bent:f32,tone:vec3f,opacity:f32,weight:f32,reflectance:f32,closed:bool)->vec3f{
    let n=normalize(normal+vec3f(1e-15));
    let facing=dot(n,normalize(f.eye.xyz-p+vec3f(1e-15)));
    let c=max(abs(facing),.05);
    let slant=glass_slant(c,reflectance);
    // The rim of a round piece is thinner, which makes up for the slant.
    let across=select(slant,.5*mix(slant,1.,smoothstep(.05,.4,bent)),closed);
    return mix(vec3f(1.),glass_passes(tone,weight,reflectance,c,across,closed,facing>0.),opacity);
}

// Model vertices, packed in groups of up to 1024. `Head` in
// crates/art/src/visual/pack.rs describes the 16 words of a group's header.
// An index holds the group's first block of 64 words and the vertex in it.
@group(0) @binding(60) var<storage,read> model_words:array<u32>;
struct ModelVertex{
  pos:vec3f,
  norm:vec4f,
  color:vec4f,
  joints:vec4u,
  uv:vec2f,
  weights:vec4f,
  // With its handedness. Zero when the model has none.
  tangent:vec4f,
}
// Bits of a group's records, counted from its word `data`. A count from the
// start of the buffer would pass 32 bits at 512 MiB.
fn model_bits(data:u32,at:u32,n:u32)->u32{
  let word=data+(at>>5u);
  let shift=at&31u;
  var v=model_words[word]>>shift;
  if shift+n>32u{v|=model_words[word+1u]<<(32u-shift);}
  return extractBits(v,0u,n);
}
// A header's least value, and one vertex's distance from it.
fn model_coordinate(word:u32,data:u32,at:u32)->f32{
  let n=(word>>24u)&31u;
  let least=extractBits(bitcast<i32>(word),0u,24u);
  if n==0u{return f32(least);}
  return f32(least+bitcast<i32>(model_bits(data,at,n)));
}
// Most packed positions fit two aligned words, with Y crossing their
// boundary. Align once, then split the channels in registers. The last
// physical load stays in the record even at the very end of a page.
fn model_xyz(words:vec3u,width:vec3u,data:u32,at:u32)->vec3f{
  let xy=width.x+width.y;
  let total=xy+width.z;
  if xy>=32u&&total>32u&&total<=64u{
    let k=data+(at>>5u);
    let s=at&31u;
    let a=model_words[k];
    let b=model_words[k+1u];
    let c=model_words[k+select(1u,2u,s+total>64u)];
    let aligned=(vec2u(a,b)>>vec2u(s))|
      select(vec2u(0u),vec2u(b,c)<<vec2u((32u-s)&31u),s!=0u);
    let yhi=xy-32u;
    let x=extractBits(aligned.x,0u,width.x);
    let y=(aligned.x>>width.x)|(extractBits(aligned.y,0u,yhi)<<(32u-width.x));
    let z=extractBits(aligned.y,yhi,width.z);
    let least=extractBits(bitcast<vec3i>(words),0u,24u);
    return vec3f(least+bitcast<vec3i>(vec3u(x,y,z)));
  }
  return vec3f(model_coordinate(words.x,data,at),model_coordinate(words.y,data,at+width.x),
               model_coordinate(words.z,data,at+xy));
}
fn model_uv(words:vec2u,width:vec2u,data:u32,at:u32)->vec2f{
  let total=width.x+width.y;
  if total>32u{return vec2f(model_coordinate(words.x,data,at),model_coordinate(words.y,data,at+width.x));}
  let least=extractBits(bitcast<vec2i>(words),0u,24u);
  if total==0u{return vec2f(least);}
  let packed=model_bits(data,at,total);
  return vec2f(least+bitcast<vec2i>(vec2u(extractBits(packed,0u,width.x),packed>>width.x)));
}
// Up to four bytes at once: their least values, and widths of four bits each.
fn model_bytes(least:u32,widths:u32,data:u32,at:u32)->vec4u{
  let w=(vec4u(widths)>>vec4u(0u,4u,8u,12u))&vec4u(15u);
  let low=(vec4u(least)>>vec4u(0u,8u,16u,24u))&vec4u(255u);
  let n=w.x+w.y+w.z+w.w;
  if n==0u{return low;}
  let v=model_bits(data,at,n);
  return low+vec4u(extractBits(v,0u,w.x),extractBits(v,w.x,w.y),extractBits(v,w.x+w.y,w.z),extractBits(v,w.x+w.y+w.z,w.w));
}
fn nibbles(widths:u32)->u32{return (widths&15u)+((widths>>4u)&15u)+((widths>>8u)&15u)+((widths>>12u)&15u);}
// The number of a vertex within its scene, which blend shapes count by.
fn model_vertex_number(index:u32)->u32{return model_words[(index>>10u)*64u]+(index&1023u);}
// Only morph/stream descriptors and user vertex programs consume the
// original number. Baked light requests its own number in visual_lit.
fn model_effect_index(corner:u32,refs:vec4u,flags:u32)->u32{
  if (refs.w>>8u)==0u&&(flags&16u)==0u{return 0u;}
  return model_vertex_number(corner);
}
// Read neighboring skin channels together. Four joint IDs can exceed
// a word, so retain the individual reads for wide palettes. Skipping
// zero-width groups also avoids a read past a record's last bit.
fn model_channels(data:u32,at:u32,w:vec4u)->vec4u{
  let n=w.x+w.y+w.z+w.w;
  if n==0u{return vec4u(0u);}
  if n>32u{
    return vec4u(model_bits(data,at,w.x),model_bits(data,at+w.x,w.y),model_bits(data,at+w.x+w.y,w.z),model_bits(data,at+w.x+w.y+w.z,w.w));
  }
  let v=model_bits(data,at,n);
  return vec4u(extractBits(v,0u,w.x),extractBits(v,w.x,w.y),extractBits(v,w.x+w.y,w.z),extractBits(v,w.x+w.y+w.z,w.w));
}
// Offset accounting is shared by surface, depth and shadow decoders.
// An undeformed depth draw needs only XYZ. A skin still needs the final
// channels, but can step across unused channels without decoding them.
fn model_decode(index:u32,uv_color:bool,normal:bool,tangent:bool,skinned:bool)->ModelVertex{
  let head=(index>>10u)*64u;
  let px=model_words[head+1u];
  let py=model_words[head+2u];
  let pz=model_words[head+3u];
  let format=model_words[head+4u];
  let data=head+16u;
  var at=(index&1023u)*(format>>16u);
  var v:ModelVertex;
  let unit=bitcast<f32>(((format&255u)-1u)<<23u);
  let nx=(px>>24u)&31u;
  let ny=(py>>24u)&31u;
  let nz=(pz>>24u)&31u;
  v.pos=model_xyz(vec3u(px,py,pz),vec3u(nx,ny,nz),data,at)*unit;
  // PackHead guarantees a stride equal to the sum of all channel widths.
  // Count back from the record end so skinned depth and caster vertices
  // need no UV, color, normal or tangent headers to find their weights.
  if skinned{
    let skin=model_words[head+13u];
    let j=(vec4u(skin)>>vec4u(0u,5u,10u,15u))&vec4u(31u);
    let j01=model_words[head+11u];
    let j23=model_words[head+12u];
    v.joints=vec4u(j01&65535u,j01>>16u,j23&65535u,j23>>16u);
    let w=(vec3u(skin)>>vec3u(20u,24u,28u))&vec3u(15u);
    let l=model_words[head+14u];
    var share=vec3u(l&255u,(l>>8u)&255u,(l>>16u)&255u);
    if skin!=0u{
      let end=at+(format>>16u);
      // On rigidly articulated parts only the first joint varies.
      if skin<32u{
        v.joints.x+=model_bits(data,end-j.x,j.x);
      }else{
        let weights=end-(w.x+w.y+w.z);
        let joints=weights-(j.x+j.y+j.z+j.w);
        v.joints+=model_channels(data,joints,j);
        share+=model_channels(data,weights,vec4u(w,0u)).xyz;
      }
    }
    v.weights=vec4f(vec3f(share),255.-f32(share.x+share.y+share.z))/255.;
  }
  if !uv_color&&!normal&&(!tangent||!skinned){return v;}
  at+=nx+ny+nz;
  let tx=model_words[head+5u];
  let ty=model_words[head+6u];
  let nu=(tx>>24u)&31u;
  let nv=(ty>>24u)&31u;
  if uv_color{
    v.uv=model_uv(vec2u(tx,ty),vec2u(nu,nv),data,at)*bitcast<f32>((((format>>8u)&255u)-1u)<<23u);
  }
  at+=nu+nv;
  let widths=model_words[head+9u];
  if uv_color{v.color=vec4f(model_bytes(model_words[head+7u],widths,data,at))/255.;}
  if !normal&&(!tangent||!skinned){return v;}
  at+=nibbles(widths);
  var turned:vec4i;
  if normal{
    turned=vec4i(model_bytes(model_words[head+8u],widths>>16u,data,at))-vec4i(128);
    v.norm=max(vec4f(turned)/127.,vec4f(-1.));
  }
  if !tangent{return v;}
  at+=nibbles(widths>>16u);
  let side=model_words[head+10u];
  let ns=(side>>16u)&15u;
  if tangent{
    var turn=side&65535u;
    if ns!=0u{turn+=model_bits(data,at,ns);}
    v.tangent=vec4f(0.);
    if turn>0u{
      // The angle around the normal from a direction that the normal alone
      // decides: `across` in pack.rs.
      let raw=vec3f(turned.xyz);
      let n=select(vec3f(0.,1.,0.),normalize(raw),any(turned.xyz!=vec3i(0)));
      let s=select(1.,-1.,turned.z<0);
      let a=-1./(s+n.z);
      let b=n.x*n.y*a;
      let angle=f32((turn-1u)>>1u)*(6.283185307/511.);
      v.tangent=vec4f(vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x)*cos(angle)+vec3f(b,s+n.y*n.y*a,-n.y)*sin(angle),select(1.,-1.,((turn-1u)&1u)!=0u));
    }
  }
  return v;
}
fn model_vertex(index:u32)->ModelVertex{
  return model_decode(index,true,true,true,true);
}
// A morph descriptor alone needs no normal. Wind reads normal.w only for
// the two plant families. Custom hooks also see UV, color and normal.
// Shadow cutouts can always read the UV and vertex alpha.
fn projected_vertex(index:u32,refs:vec4u,flags:u32,shadow:bool,slab_w:u32)->ModelVertex{
  let hook=(flags&16u)!=0u;
  let family=(refs.z>>8u)&7u;
  let plant=(family==0u||family==6u)&&((refs.z>>18u)&127u)!=0u;
  let normal=hook||(slab_w&2047u)!=0u||plant;
  return model_decode(index,shadow||hook,normal,false,(refs.y&0x000fffffu)!=0u);
}
