// Lighting for traced hits. The walk is in trace_walk.wgsl, linked with the
// native light sources.
// Light leaving a traced surface: sun with the probe update's single
// shadow comparison, lamps, the diffuse field and emission.
fn mesh_radiance(p:vec3f,n:vec3f,albedo:vec3f,emission:f32)->vec3f{
    let ndl=sat(dot(f.sun.xyz,n));
    var sun=vec3f(0.);
    if ndl>0.{sun=sunlight()*ndl*umbra(p,n,false,vec2f(0.))*cloud_shadow(p);}
    var incident=(sun+lamps(p,n))*.31831;
    if f.settings.w!=3u{incident+=min(vec3f(3.1),indirect(p+n*.05,n));}
    return min(vec3f(16.),incident*min(albedo,vec3f(.88))+albedo*emission);
}
// A glossy reflection of the static scene where the trace is available.
// Returns radiance and coverage. Coverage fades with roughness, reach and
// `share`, the largest channel of the reflection's weight in the pixel, so
// a miss, a rough lobe or a faint dielectric reflection keeps the box
// probes and the sky. The lobe is one ray spread by roughness. Live frames
// turn it with the jitter.
const MESH_SHARE=vec2f(.04,.1);
// Glass seen head on reflects about as much as MESH_SHARE starts at, and a ray
// costs the same however little it counts. Glass keeps the probes where a ray
// would replace less than the first share of them. The ray fades in up to the
// second, so no ring shows where a curved piece turns away. A lamp is bright
// enough to be seen at a twentieth, so the fade ends there.
const GLASS_LEAST=vec2f(.02,.05);
// Set by the transparent program for glass.
var<private> on_glass:bool=false;
fn traced_environment(p:vec3f,gn:vec3f,reflected:vec3f,r:f32,px:vec2f,share:f32)->vec4f{
    if !mesh_enabled(MESH_REFLECTIONS)||r>=f.mesh_reach.z||share<=MESH_SHARE.x{return vec4f(0.);}
    var weight=(1.-smoothstep(f.mesh_reach.y,f.mesh_reach.z,r))*smoothstep(MESH_SHARE.x,MESH_SHARE.y,share);
    if on_glass{
        weight*=smoothstep(GLASS_LEAST.x,GLASS_LEAST.y,weight);
        if weight<=0.{return vec4f(0.);}
    }
    let axis=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(reflected.y)>.9);
    let u=normalize(cross(axis,reflected));let v=cross(reflected,u);
    let phase=dot(f.lens.yz*f.screen.xy,vec2f(2.83,4.57));
    let spin=TAU*fract(52.9829189*fract(dot(px,vec2f(.06711056,.00583715)))+phase);
    let spread=.5*r*r*sqrt(fract(spin*.1591549+.5));
    var d=normalize(reflected+(u*cos(spin)+v*sin(spin))*spread);
    if dot(d,gn)<.01{d=reflected;}
    let o=p+gn*.03;
    let reach=f.mesh_reach.x;
    let hit=mesh_trace(o,d,.002,reach,u32(f.mesh_reach.w),false);
    if hit.t>=reach{return vec4f(0.);}
    let fade=weight*(1.-smoothstep(.75*reach,reach,hit.t));
    // The back of a closed surface faces its own inside, which is dark.
    if !hit.front{return vec4f(0.,0.,0.,fade);}
    let q=o+d*hit.t;
    return vec4f(mesh_radiance(q,hit.n,hit.albedo,hit.emission)*fade,fade);
}
