// Lighting for traced hits. The walk is in trace_walk.wgsl, linked with the
// native light sources.
// The ground: near heights a metre apart, then wide ones around them, then the
// surface shares of both in the same order, behind all else in the light list:
// see lighting/relief.rs. The ground of a streamed world has its colour in place
// of the shares.
const FLOOR_WORDS:u32=602304u;
const FLOOR_CELLS:u32=16641u;
fn floor_square(p:vec2f)->vec4f{
    let near=p-f.domain.zw;
    if all(abs(near)<vec2f(63.9)){return vec4f(near+64.,0.,1.);}
    return vec4f(clamp((p-f.terrain_wide.xy)/max(f.terrain_wide.z,.001)+64.,vec2f(0.),vec2f(127.9999)),1.,f.terrain_wide.z);
}
// A height 65536 too low starts a cell of ground that is missing.
fn floor_sample(i:u32)->f32{
    let y=bitcast<f32>(clusters[FLOOR_WORDS+i]);
    return select(y,y+65536.,y<-32768.);
}
fn floor_at(p:vec2f)->f32{
    let s=floor_square(p);
    let u=vec2u(floor(s.xy));let w=fract(s.xy);
    let i=u.x+u.y*129u+select(0u,FLOOR_CELLS,s.z>0.);
    return mix(mix(floor_sample(i),floor_sample(i+1u),w.x),mix(floor_sample(i+129u),floor_sample(i+130u),w.x),w.y);
}
fn floor_open(p:vec2f)->bool{
    let s=floor_square(p);
    let u=vec2u(floor(s.xy));
    return bitcast<f32>(clusters[FLOOR_WORDS+u.x+u.y*129u+select(0u,FLOOR_CELLS,s.z>0.)])<-32768.;
}
fn floor_streamed()->bool{return f.terrain_wide.w>0.;}
fn floor_shares(xz:vec2f)->u32{
    let s=floor_square(xz);
    let u=vec2u(round(s.xy));
    return u32(bitcast<f32>(clusters[FLOOR_WORDS+select(2u,3u,s.z>0.)*FLOOR_CELLS+u.x+u.y*129u]));
}
// Ground without layers of its own, with its paths and the colour it has by
// the water.
fn plain_ground(p:vec3f)->vec3f{
    let path=f32(floor_shares(p.xz)&31u)/31.;
    let bank=f.ground_albedo[0];
    let low=1.-smoothstep(f.weather.w+.12,f.weather.w+.66,p.y);
    return mix(mix(f.land.rgb,f.ground_albedo[1].rgb,path),bank.rgb,bank.a*low)*(1.-.27*f.weather.z);
}
fn ground_reflectance(xz:vec2f)->vec3f{
    let packed=floor_shares(xz);
    if floor_streamed(){
        let c=vec3f((vec3u(packed)>>vec3u(0u,8u,16u))&vec3u(255u))/255.;
        return c*c;
    }
    let w=vec4f((vec4u(packed)>>vec4u(0u,5u,10u,15u))&vec4u(31u))/31.;
    let tiles=f.ground_albedo;
    var c=mix(tiles[0].rgb,tiles[2].rgb,w.w*tiles[2].a);
    c=mix(c,tiles[1].rgb,w.x*tiles[1].a);
    c=mix(c,tiles[4].rgb,w.y*tiles[4].a);
    c=mix(c,tiles[3].rgb,w.z*tiles[3].a);
    return c*(1.-.27*f.storm.z);
}
// Where a ray meets the ground within `range`, which is also the answer where
// it does not.
struct GroundHit{t:f32,n:vec3f,albedo:vec3f}
fn ground_hit(o:vec3f,d:vec3f,range:f32)->GroundHit{
    var h=GroundHit(range,vec3f(0.,1.,0.),vec3f(0.));
    if f.trail.w>=.5||d.y>=-.003{return h;}
    let t=(floor_at(o.xz)-o.y)/d.y;
    let t2=(floor_at(o.xz+d.xz*min(range,t))-o.y)/d.y;
    let pos=o.xz+d.xz*t2;
    if t2<=.012||t2>=range||floor_open(pos){return h;}
    h.t=t2;h.albedo=plain_ground(o+d*t2);
    if f.ground_layers[0].x!=0u||floor_streamed(){
        h.albedo=ground_reflectance(pos);
        let k=vec2f(.5,0.);
        h.n=normalize(vec3f(floor_at(pos-k.xy)-floor_at(pos+k.xy),1.,floor_at(pos-k.yx)-floor_at(pos+k.yx)));
    }
    return h;
}
// What stands in each square metre around the camera, and in 4 by 4 of them, for
// pictures without rays: see lighting/stands.rs. The first word holds the top
// and the foot of it, the second the lowest floor and the highest roof.
const STANDS:u32=668868u;
const STANDS_WIDE:u32=701636u;
const STANDS_BASE:u32=703684u;
fn stands_at(i:u32)->vec2f{
    let w=clusters[i];
    return vec2f(f32(bitcast<i32>(w)>>16u),f32(bitcast<i32>(w<<16u)>>16u))/64.+bitcast<f32>(clusters[STANDS_BASE]);
}
// Whether a ray crosses nothing of it until `range`. The model it starts on is
// on the map as well, so what stands very close does not count.
fn passes(o:vec3f,d:vec3f,range:f32)->bool{
    let across=max(length(d.xz),1e-4);
    let way=d.xz/across;let rise=d.y/across;let end=range*across;
    let start=o.xz-f.domain.zw+64.;
    let ahead=1./select(vec2f(1e-5),way,abs(way)>vec2f(1e-5));
    var s=0.;var y=o.y;var level=vec2f(0.);
    for(var i=0u;i<48u;i++){
        let p=start+way*s;
        // A floor or a roof at the rim goes on behind it.
        if any(p<vec2f(0.))||any(p>=vec2f(128.)){
            if rise>=0.{return level.y<y;}
            return level.x>y||level.x<=o.y+rise*end;
        }
        let wide=s>=10.;let size=select(1.,4.,wide);
        let cell=floor(p/size);
        let at=select(STANDS,STANDS_WIDE,wide)+2u*(u32(cell.x)+u32(cell.y)*select(128u,32u,wide));
        let left=(select(cell,cell+1.,way>vec2f(0.))*size-p)*ahead;
        let next=min(end,s+max(0.,min(left.x,left.y))+.002);
        let then=o.y+rise*next;
        if s>=1.5{
            let solid=stands_at(at);
            if solid.x>min(y,then)&&solid.y<max(y,then){return false;}
        }
        level=stands_at(at+1u);
        if (level.x<=y&&then<level.x)||(y<=level.y&&level.y<then){return false;}
        if next>=end{return true;}
        s=next;y=then;
    }
    return true;
}
// Light leaving a traced surface: sun with the probe update's single
// shadow comparison, lamps, the diffuse field, scalar emission and rich HDR emissive RGB.
fn mesh_radiance_rich(p:vec3f,n:vec3f,albedo:vec3f,emission:f32,emissive_rgb:vec3f)->vec3f{
    let ndl=sat(dot(f.sun.xyz,n));
    var sun=vec3f(0.);
    if ndl>0.{sun=sunlight()*ndl*umbra_on(p,n,n,false,vec2f(0.))*sun_glass_near(sun_pair,p)*cloud_shadow(p);}
    var incident=(sun+lamps(p,n))*.31831;
    if f.settings.w!=3u{incident+=min(vec3f(3.1),indirect(p+n*.05,n));}
    return min(vec3f(16.),incident*min(albedo,vec3f(.88))+albedo*emission+emissive_rgb);
}
fn mesh_radiance(p:vec3f,n:vec3f,albedo:vec3f,emission:f32)->vec3f{
    return mesh_radiance_rich(p,n,albedo,emission,vec3f(0.));
}
// Reflection rays meet the ground up to this many metres away, as those of the
// probes do.
const MIRRORED_GROUND=400.;
// Raw geometry hit of a reflection ray (before shading), so callers such as glossy.wgsl
// can query the world-space spatial-hash radiance cache before evaluating full direct+DDGI.
struct MirroredHit{t:f32,share:f32,p:vec3f,n:vec3f,albedo:vec3f,emission:f32,emissive_rgb:vec3f,front:bool}
fn mirrored_hit(o:vec3f,d:vec3f,reach:f32)->MirroredHit{
    let soil=ground_hit(o,d,MIRRORED_GROUND);
    let near=min(reach,soil.t);
    let hit=mesh_trace(o,d,.002,near,u32(f.mesh_reach.w),false);
    if hit.t>=near{
        let sh=1.-smoothstep(.75*MIRRORED_GROUND,MIRRORED_GROUND,soil.t);
        return MirroredHit(soil.t,sh,o+d*soil.t,soil.n,soil.albedo,0.,vec3f(0.),true);
    }
    let sh=1.-smoothstep(.75*reach,reach,hit.t);
    return MirroredHit(hit.t,sh,o+d*hit.t,hit.n,hit.albedo,hit.emission,hit.emissive_rgb,hit.front);
}
// What a reflection ray meets first: a model within `reach`, or the ground.
// `share` is what counts of it, and the rest of the ray goes on.
struct Mirrored{t:f32,share:f32,rgb:vec3f}
fn mirrored(o:vec3f,d:vec3f,reach:f32)->Mirrored{
    let mh=mirrored_hit(o,d,reach);
    var m=Mirrored(mh.t,mh.share,vec3f(0.));
    if !mh.front{
        // The back of a closed surface faces its own inside, which is dark.
        return m;
    }
    if m.share>0.{m.rgb=mesh_radiance_rich(mh.p,mh.n,mh.albedo,mh.emission,mh.emissive_rgb)*m.share;}
    return m;
}
// Past both lies the sky. Plants and far hills stand in no ray's way, so the
// light that the probes find in its direction, over what an open sky gives
// there, tells whether something does: below the first share the light of the
// probes stays, above the second the ray sees the sky. The colour that is
// missing most counts, since a wall in the sun is as bright as the sky. The
// other pair is for pictures that look for no models in the way.
const OPEN_SKY=vec2f(.1,.4);
const OPEN_UNSEEN=vec2f(.5,.9);
fn sky_open(way:vec3f,near:vec3f,limits:vec2f)->f32{
    let found=near/max(environment_diffuse(way),vec3f(1e-6));
    return smoothstep(limits.x,limits.y,min(found.r,min(found.g,found.b)));
}
fn sky_along(way:vec3f,r:f32)->vec3f{
    if f.sky.x>.5{return environment_lobe(way,r);}
    return sky_light(way);
}
// The light along `way` past everything that a ray can meet. `near` is what the
// probes find there.
fn open_light(way:vec3f,r:f32,near:vec3f)->vec3f{
    if f.trail.w<.5&&way.y<=0.{return near;}
    return mix(near,sky_along(way,r),sky_open(way,near,OPEN_SKY));
}
// A glossy reflection of the static scene where the trace is available.
// Returns radiance and coverage. Coverage fades with roughness and `share`,
// the largest channel of the reflection's weight in the pixel, so a rough lobe
// or a faint dielectric reflection keeps the box probes and the sky. The lobe
// is one ray spread by roughness. Live frames turn it with the jitter. `boxes`
// is the light of the box probes and their coverage. They show what a ray
// misses, and `near` the light of the other probes.
const MESH_SHARE=vec2f(.04,.1);
// Glass seen head on reflects about as much as MESH_SHARE starts at, and a ray
// costs the same however little it counts. Glass keeps the probes where a ray
// would replace less than the first share of them. The ray fades in up to the
// second, so no ring shows where a curved piece turns away. A lamp is bright
// enough to be seen at a twentieth, so the fade ends there.
const GLASS_LEAST=vec2f(.02,.05);
// Set by the transparent program for glass.
var<private> on_glass:bool=false;
fn traced_environment(p:vec3f,gn:vec3f,reflected:vec3f,r:f32,px:vec2f,share:f32,near:vec3f,boxes:vec4f)->vec4f{
    if share<=MESH_SHARE.x{return vec4f(0.);}
    if !mesh_enabled(MESH_REFLECTIONS){
        let seen=(1.-smoothstep(.2,.42,r))*smoothstep(MESH_SHARE.x,MESH_SHARE.y,share);
        if seen<=0.{return vec4f(0.);}
        if oe_has(oe_traced){
            // Rays are only switched off. What stands below can be a floor.
            let up=select(smoothstep(0.,.03,reflected.y),1.,f.trail.w>.5);
            let open=seen*up*sky_open(reflected,near,OPEN_UNSEEN);
            return vec4f(boxes.rgb+sky_along(reflected,r)*(1.-boxes.a),1.)*open;
        }
        let o=p+gn*.03;
        let soil=ground_hit(o,reflected,MIRRORED_GROUND);
        if !passes(o,reflected,soil.t){return vec4f(0.);}
        var light=open_light(reflected,r,near);
        if soil.t<MIRRORED_GROUND{
            let ground=mesh_radiance(o+reflected*soil.t,soil.n,soil.albedo,0.);
            light=mix(ground,light,smoothstep(.75*MIRRORED_GROUND,MIRRORED_GROUND,soil.t));
        }
        return vec4f(boxes.rgb+light*(1.-boxes.a),1.)*seen;
    }
    if r>=f.mesh_reach.z{return vec4f(0.);}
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
    let met=mirrored(p+gn*.03,d,f.mesh_reach.x);
    var rgb=met.rgb;
    if met.share<1.{rgb+=(boxes.rgb+open_light(d,r,near)*(1.-boxes.a))*(1.-met.share);}
    return vec4f(rgb,1.)*weight;
}
