// Animated volumes. Link with gpu::shader_source::link(source, true).
// The camera supplies rays for both directions through an object and views inside it.
// All colour is premultiplied scene-linear HDR. Alpha returned here is opacity.
struct GasRow {
    rect:vec4f,       // conservative NDC bounds *without* lens jitter: min, max
    u:vec4f, v:vec4f, w:vec4f, // render-space point (xyz,1) -> fixed unit cube
    first:vec4f,      // first frame base texel xyz and edge of the mapped cube
    second:vec4f,     // second frame base texel xyz, frame blend
    smoke:vec4f,      // linear single-scattering albedo, fade
    warm:vec4f,       // emission B per metre, extinction R per metre
    hot:vec4f,        // emission A per metre, self-shadow optical depth G
    quality:vec4f,    // samples per voxel, distortion, lamp gain, min samples
    drift:vec4f,      // crop minimum in fixed UVW, vertical detail phase
    curve:vec4f,      // use the artist heat ramp, normalisation per metre, xz drift or shear
    upper:vec4f,      // crop maximum in fixed UVW, plume base (negative for translation)
    from_a:vec4f, from_b:vec4f,
    xy:vec4f, yz:vec4f, zx:vec4f, // pairwise sum min/max, difference min/max in fixed UVW
}
@group(0) @binding(1) var<storage,read> gas_instances:array<GasRow>;
@group(0) @binding(2) var gas_opaque:texture_depth_2d;
@group(0) @binding(3) var gas_atlas:texture_3d<f32>;
@group(0) @binding(4) var gas_linear:sampler;
@group(0) @binding(5) var gas_composed:texture_2d<f32>;
@group(0) @binding(6) var gas_veil:texture_2d<f32>;
@group(0) @binding(7) var gas_detail:texture_3d<f32>;
@group(0) @binding(31) var gas_air:texture_3d<f32>;

struct GasQuad {
    @builtin(position) pos:vec4f,
    @location(0) @interpolate(flat) index:u32,
    @location(1) @interpolate(flat) ambient:vec3f,
}
fn gas_quad(k:u32,i:u32,jitter:vec2f)->GasQuad {
    let corner=array<vec2f,6>(vec2f(0.,0.),vec2f(1.,0.),vec2f(0.,1.),
                              vec2f(0.,1.),vec2f(1.,0.),vec2f(1.,1.));
    let box=gas_instances[i].rect;
    let pos=mix(box.xy,box.zw,corner[k])+jitter;
    let ambient=sky_light(vec3f(0.,1.,0.))*.67+vec3f(.66,.81,1.29)*f.storm.y;
    return GasQuad(vec4f(pos,.5,1.),i,ambient);
}
@vertex fn gas_vertex(@builtin(vertex_index) k:u32,@builtin(instance_index) i:u32)->GasQuad {
    return gas_quad(k,i,f.lens.yz);
}
@vertex fn gas_vertex_layer(@builtin(vertex_index) k:u32,@builtin(instance_index) i:u32)->GasQuad {
    return gas_quad(k,i,vec2f(0.));
}

// As for the atmospheric shafts, one filtered comparison against the appropriate sun cascade.
fn gas_sun(p:vec3f)->f32 {
    if f.sun.w<=.001||f.sun.y<=.02{return 0.;}
    let a=f.sun_near*vec4f(p,1.);
    let ua=uv_for(a);
    if all(ua>vec2f(.008))&&all(ua<vec2f(.992))&&a.z>=0.&&a.z<=1.{
        return textureSampleCompareLevel(sun_pair,local_filter,ua,0,a.z-.0012);
    }
    let b=f.sun_far*vec4f(p,1.);
    let ub=uv_for(b);
    if all(ub>vec2f(.008))&&all(ub<vec2f(.992))&&b.z>=0.&&b.z<=1.{
        return textureSampleCompareLevel(sun_pair,local_filter,ub,1,b.z-.0022);
    }
    return 1.;
}
fn gas_phase(cosine:f32,g:f32)->f32 {
    let d=1.+g*g-2.*g*cosine;
    return (1.-g*g)*.07957747*inverseSqrt(d*d*d);
}
// Evaluate clusters once at the centroid of visible scattering, in world metres.
// Use the engine's falloff, spot profiles, area shape and single shadow comparison.
fn gas_lamps(p:vec3f,ray:vec3f)->vec3f {
    var light=vec3f(0.);
    let list=lamp_list(p);
    for(var i=0u;i<list.count;i++){
        let lit=lamp_sample(lamp_at(list,i),p,vec3f(0.),vec3f(0.),1u|8u|16u);
        light+=lit.radiance*gas_phase(dot(ray,lit.wi),.28);
    }
    return light;
}
// A premultiplied foreground at distance t, over a picture that already has air.
// The front part of the air replaces only the opacity hidden by the new volume.
fn gas_haze(source:vec3f,opacity:f32,p:vec3f,ray:vec3f,uv:vec2f,t:f32)->vec3f {
    let air=aerial_perspective(f.eye.xyz,p,t);
    var c=source*air.through;
    if any(air.share>vec3f(0.)){c+=horizon(ray)*(opacity*air.share);}
    if f.air_counts.w!=0u{
        let n=f32(textureDimensions(gas_air).z);
        let start=1.+f.air_reach.x;
        let end=1.+f32(max(f.air_counts.z,4u));
        let z=sat(log2((1.+t)/start)/max(1e-6,log2(end/start)));
        let fog=textureSampleLevel(gas_air,gas_linear,vec3f(uv,(z*(n-1.)+.5)/n),0.);
        c=c*fog.a+fog.rgb*opacity;
    }
    return c;
}
struct GasPixel {
    @location(0) layer:vec4f,
    @location(1) hidden:vec4f,
}
const GAS_CLEAR=GasPixel(vec4f(0.),vec4f(0.));
// Intersect the extra diagonal slabs only after the primary box/depth test.
// A parallel axis leaves the interval open rather than introducing a false rejection.
fn gas_slabs(o:vec3f,d:vec3f,lower:vec3f,upper:vec3f)->vec2f {
    let parallel=abs(d)<vec3f(1e-9);
    let inv=1./select(d,vec3f(1.),parallel);
    let a=(lower-o)*inv;
    let b=(upper-o)*inv;
    let lo=select(min(a,b),vec3f(-1e18),parallel);
    let hi=select(max(a,b),vec3f(1e18),parallel);
    return vec2f(max(lo.x,max(lo.y,lo.z)),min(hi.x,min(hi.y,hi.z)));
}

fn gas_pixel(v:GasQuad,jitter:vec2f,layer:bool)->GasPixel {
    let row=gas_instances[v.index];
    let fade=sat(row.smoke.w);
    if fade<=0.{return GAS_CLEAR;}
    let pixel=vec2i(v.pos.xy);
    let uv=v.pos.xy/f.screen.xy+jitter*vec2f(.5,-.5);
    // camera_ray removes the projection jitter. For the detached layer uv puts it
    // back. All density samples then follow an unjittered, world-anchored ray.
    let direction=camera_ray(uv);
    let axial=length(direction);
    let ray=direction/axial;
    let eye=vec4f(f.eye.xyz,1.);
    let o=vec3f(dot(row.u,eye),dot(row.v,eye),dot(row.w,eye));
    let d=vec3f(dot(row.u.xyz,ray),dot(row.v.xyz,ray),dot(row.w.xyz,ray));
    let parallel=abs(d)<vec3f(1e-9);
    if any(parallel&((o<row.drift.xyz)|(o>row.upper.xyz))){return GAS_CLEAR;}
    let inv=1./select(d,vec3f(1.),parallel);
    let a=(row.drift.xyz-o)*inv;
    let b=(row.upper.xyz-o)*inv;
    let lo=select(min(a,b),vec3f(-1e18),parallel);
    let hi=select(max(a,b),vec3f(1e18),parallel);
    let entry=max(lo.x,max(lo.y,lo.z));
    let leave=min(hi.x,min(hi.y,hi.z));
    let near_t=near_along(ray);
    let front=max(entry,near_t);
    if leave<=front{return GAS_CLEAR;}
    let depth=axial*camera_axial(textureLoad(gas_opaque,pixel,0));
    let back=min(leave,depth);
    if back<=front{
        // A hard occluder crossing this pixel. Report the outline only at
        // depth discontinuities: the overlay does not need to search a flat wall.
        if layer{
            let last=vec2i(f.screen.xy)-1;
            let side=select(vec2i(-1),vec2i(1),jitter*vec2f(1.,-1.)>vec2f(0.));
            let q=clamp(pixel+side,vec2i(0),last);
            let z=min(textureLoad(gas_opaque,q,0),min(textureLoad(gas_opaque,vec2i(q.x,pixel.y),0),textureLoad(gas_opaque,vec2i(pixel.x,q.y),0)));
            if axial*camera_axial(z)>front{
                let ct=select(1.,cloud_transmittance(f.eye.xyz,f.eye.xyz+ray*front,front),f.cloud_ctrl.x!=0u);
                return GasPixel(vec4f(0.),vec4f(fade*ct));
            }
        }
        return GAS_CLEAR;
    }

    let sum_span=gas_slabs(o+o.yzx,d+d.yzx,vec3f(row.xy.x,row.yz.x,row.zx.x),vec3f(row.xy.y,row.yz.y,row.zx.y));
    let diff_span=gas_slabs(o-o.yzx,d-d.yzx,vec3f(row.xy.z,row.yz.z,row.zx.z),vec3f(row.xy.w,row.yz.w,row.zx.w));
    let first_gas=max(front,max(sum_span.x,diff_span.x));
    let last_gas=min(back,min(sum_span.y,diff_span.y));
    if last_gas<=first_gas{return GAS_CLEAR;}
    // Camera-to-effect cloud extinction is monotonic along the ray: skip the
    // 3D atlas march completely when a thick foreground cloud hides the entry.
    if f.cloud_ctrl.x!=0u&&cloud_transmittance(f.eye.xyz,f.eye.xyz+ray*first_gas,first_gas)<=1e-5{
        return GAS_CLEAR;
    }

    let n=row.first.w;
    let scale=1./vec3f(textureDimensions(gas_atlas));
    let blend=sat(row.second.w);

    // All three scales, including the rotated curl, wrap after eight tile turns.
    let detail_hz=0.062;
    let advection=fract(vec3f(row.curve.z,row.drift.w,row.curve.w)*(detail_hz*.125))*8.;
    let thermal=row.curve.x>0.;
    // The near cap is continuous when the camera crosses into the gas.
    // Subdivide the first voxel more finely. Anchoring the planes to the
    // back of the camera can otherwise leave bands one step wide inside a
    // dense plume. Physical spacing is independent of the dominant axis.
    // Derive the midpoint lattice from the original clip, never the moving
    // occupied bounds. Otherwise even an unchanged wisp jumps at a new pair.
    let first=-o*inv;
    let last=(1.-o)*inv;
    let low=select(min(first,last),vec3f(-1e18),parallel);
    let high=select(max(first,last),vec3f(1e18),parallel);
    let base=max(near_t,max(low.x,max(low.y,low.z)));
    let end_t=min(depth,min(high.x,min(high.y,high.z)));
    // Focused frames gain detail at constant memory. Both grids see the
    // same world-space position and the same phase of turbulent motion.
    let zoom=mix(row.from_a.w,row.from_b.w,blend);
    let steps=clamp(row.quality.x*n,4.,72.)*zoom;
    let floor_steps=clamp(row.quality.w,1.,steps);
    let stride=clamp(1./max(1e-8,length(d)*steps),(back-front)/144.,(end_t-base)/floor_steps);
    if stride<=1e-7{return GAS_CLEAR;}
    let fraction=.5;
    // Skip only entire steps. The first two cells are split into five, so
    // retain those if the crop intersects either. The final step is likewise
    // sampled in full, bounded by the true far cap and opaque depth.
    let skip=floor(max(0.,(first_gas-base)/stride));
    let initial=select(0u,u32(skip)+3u,skip>=2.);
    var t=base+select(0.,skip,skip>=2.)*stride;
    // The translucent pass accumulates a premultiplied depth and opacity.
    // Only the segment behind that surface passes through the veil.
    let veil=textureLoad(gas_veil,pixel,0).xy;
    let veil_alpha=select(0.,sat(veil.y),veil.y>.002);
    let veil_t=veil.x/max(veil.y,.002);
    var through=1.;
    var seen=0.;
    var weight=0.;
    var sun_weight=0.;
    var sky_weight=0.;
    var fire=vec2f(0.);
    var indirect=0.;
    var moment=0.;
    var energy=0.;
    // 144 cells plus the split cells and rounding guard. ds is always in world metres.
    for(var k=initial;k<initial+152u;k++){
        let intervals=array<f32,5>(.125,.375,.75,1.25,2.);
        let distance=select(f32(k)-2.,intervals[min(k,4u)],k<5u);
        let stop=min(end_t,base+distance*stride);
        let ds=max(0.,stop-t);
        let mid=t+fraction*ds;
        t=stop;
        let raw=clamp(o+d*mid,vec3f(0.),vec3f(1.))*n;
        var eddy=vec4f(0.);
        var small=vec4f(0.);
        if row.quality.y>0.{
            // All octaves move through one continuous coordinate system.
            // Linear translation follows finite bursts independent of crop.
            var noise_uv=raw*detail_hz-advection;
            if row.upper.w>=0.{
                // For a rising column, the xz shear follows its mean wind.
                // Translate along a travel-time coordinate so that slow gas
                // near the source accelerates without accumulating distortion.
                let h=max(0.,raw.y-row.upper.w);
                let rise=raw.y-h+h*(.375+6./(h+2.));
                noise_uv=vec3f(raw.x-row.curve.z*h,rise,raw.z-row.curve.w*h)*detail_hz-vec3f(0.,advection.y,0.);
            }
            eddy=(textureSampleLevel(gas_detail,sky_sampler,noise_uv,0.)*2.-1.)*row.quality.y;
            let twisted=noise_uv.yzx*2.625+eddy.zxy*.031;
            small=(textureSampleLevel(gas_detail,sky_sampler,twisted,0.)*2.-1.)*row.quality.y;
            // Very close to the eye, a coarse vortex can fill the whole
            // frame. Project a finer curl through the same moving gas.
            // Fade in clip space so a crop change never resets the phase.
            let local_range=length(d)*mid;
            if local_range<0.405{
                let near_share=(1.-smoothstep(0.105,0.405,local_range))*row.quality.y;
                // Rotate the finest octave away from the axes of the voxel grid.
                // Orthogonal integer columns keep the eight-tile advection period.
                let spin=mat3x3f(vec3f(1.,-2.,2.),vec3f(2.,2.,1.),vec3f(-2.,1.,2.));
                let curl_uv=(spin*noise_uv)*2.5+eddy.yzx*0.046+small.xyz*.058;
                let curl=(textureSampleLevel(gas_detail,sky_sampler,curl_uv,0.)*2.-1.)*near_share;
                small+=curl*vec4f(0.535,0.535,0.535,0.865);
            }
        }
        let perturb=clamp(eddy.xyz*0.82+small.xyz*0.46,vec3f(-1.28),vec3f(1.28));
        let q=clamp(raw*row.from_a.w+row.from_a.xyz+perturb,vec3f(.5),vec3f(n-.5));
        // Each frame carries a clear voxel rim. At a shared face the samples
        // on both sides of the atlas seam are transparent.
        var field=textureSampleLevel(gas_atlas,gas_linear,(row.first.xyz+q)*scale,0.);
        field*=field;
        if blend>0.{
            let next_q=clamp(raw*row.from_b.w+row.from_b.xyz+perturb,vec3f(.5),vec3f(n-.5));
            let next_field=textureSampleLevel(gas_atlas,gas_linear,(row.second.xyz+next_q)*scale,0.);
            field=mix(field,next_field*next_field,blend);
        }
        if field.r+field.b+field.a>0.{
            let ridges=clamp(eddy.w+.68*small.w+.18*eddy.x,-1.,1.);
            let lobe=smoothstep(-.33,.42,ridges+.075*small.x-.13*eddy.y);
            let billow=clamp(1.+ridges*1.35,.04,2.75);
            let tau=field.r*row.warm.w*ds*billow;
            let clear=exp(-tau);
            // (1-exp(-tau))/tau including the limit for a flame with no smoke.
            let factor=select((1.-clear)/max(tau,1e-6),1.-tau*(.5-tau*(1./6.)),tau<.001);
            var visible=factor;
            if veil_alpha>0.&&stop>veil_t{
                let part=sat(1.-(stop-veil_t)/max(ds,1e-8));
                var before=0.;
                if part>0.{
                    let x=tau*part;
                    before=select((1.-exp(-x))/max(tau,1e-6),part*(1.-x*(.5-x/6.)),x<.001);
                }
                visible=mix(factor,before,veil_alpha);
            }
            let absorbed=through*factor*tau;
            // The heat moments are density-weighted, just like extinction.
            // Match their path integral to the optical depth of the same sample.
            let amount=select(1.,row.curve.y,thermal);
            let flame=clamp(1.+(lobe-.54)*1.685,.02,1.67);
            let hot=select(1.,min(1.46,flame*(1.+.26*(lobe-.54)*(1.-smoothstep(.4,.94,field.b)))),thermal&&row.quality.y>0.);
            let emitted=through*factor*(ds*billow*amount)*field.ba*vec2f(hot,hot*hot);
            weight+=absorbed;
            // The direct path saturates deep in soot. Use a shorter second
            // optical path to approximate light returned by the overcast sky.
            let light_d=exp(-row.hot.w*(field.g+0.312*field.r)*0.513);
            let crevice=select(1.,clamp(.97+1.424*(lobe-.58),.08,1.46),row.quality.y>0.);
            sun_weight+=absorbed*light_d*crevice;
            sky_weight+=absorbed*sqrt(light_d)*crevice;
            // A hot pocket behind a veil of soot still lights the outer layers.
            // Estimate the broader lobe with a second transmittance in the same march.
            if thermal{
                let halo=sqrt(through)-through;
                indirect+=halo*factor*ds*billow*amount*field.b*hot;
            }
            fire+=emitted;
            let w=absorbed+emitted.x+emitted.y;
            moment+=mid*w;
            seen+=w*visible/max(factor,1e-8);
            energy+=w;
            through*=clear;
        }
        if t>=last_gas||through<.0001{break;}
    }
    if energy<=1e-8{return GAS_CLEAR;}
    let distance_to_gas=clamp(moment/energy,front,back);
    let p=f.eye.xyz+ray*distance_to_gas;
    var radiance=fire.x*row.warm.rgb+fire.y*row.hot.rgb;
    var heat=0.;
    if thermal{
        // Weight comes from the full ray. The variance term restores small
        // hot inclusions without making every thinning cloud edge luminous.
        let variance=max(0.,fire.y*weight-fire.x*fire.x);
        let hot_spot=fire.x+0.152*sqrt(variance);
        let spread=0.158*indirect/(1.+indirect*.7)+0.132*hot_spot;
        let base_heat=hot_spot+spread*(1.-smoothstep(0.11,.63,hot_spot));
        heat=sat((base_heat-0.096*weight)*1.017);
        let red=vec3f(.077,.007,.0006)*smoothstep(.02,.27,heat);
        let amber=vec3f(.36,.074,.006)*smoothstep(.235,.60,heat);
        let gold=vec3f(.59,.28,.044)*smoothstep(.52,.84,heat);
        let white=vec3f(.455,.56,.227)*smoothstep(.875,1.,heat);
        radiance=row.warm.rgb*(red+amber+gold+white)*0.86;
    }
    if weight>1e-6{
        let mu=dot(ray,f.sun.xyz);
        let phase=mix(gas_phase(mu,.52),gas_phase(mu,-.18),.29)+.068;
        let airfill=mix(v.ambient,vec3f(dot(v.ambient,vec3f(.24,.68,.08))),.62);
        var scatter=airfill*mix(weight,sky_weight,.835)*1.086+vec3f(0.001)*sky_weight;
        if sun_weight>1e-6&&f.sun.w>.001{
            scatter+=sunlight()*sun_glass_near(sun_pair,p)*(sun_weight*phase*.91*gas_sun(p)*cloud_shadow(p));
        }
        if row.quality.z>0.&&f.counts.z>0u{
            // Light reaching the centroid must cross the surrounding soot.
            // Use optical depth from the integrated shadow channel as an
            // estimate in the absence of per-light volume shadow maps.
            let local=gas_lamps(p,ray);
            let inside=mix(weight,sun_weight,.91);
            let peak=max(local.x,max(local.y,local.z));
            scatter+=local*(0.35*inside*row.quality.z/(1.+peak*.24));
        }
        // Hot soot absorbs much of the reflected daylight.
        let dark=1.-smoothstep(.03,.65,heat)*.75;
        radiance+=scatter*(row.smoke.rgb*1.16*dark*mix(0.918,.31,smoothstep(.01,.31,heat)));
    }
    let opacity=sat(weight);
    radiance=gas_haze(radiance,opacity,p,ray,uv,distance_to_gas);
    let cloud_t=select(1.,cloud_transmittance(f.eye.xyz,p,distance_to_gas),f.cloud_ctrl.x!=0u);
    let shown=fade*cloud_t*seen/max(energy,1e-8);
    return GasPixel(vec4f(clamp(radiance*shown,vec3f(0.),vec3f(65000.)),opacity*shown),vec4f(0.));
}
@fragment fn gas_scene(v:GasQuad)->@location(0) vec4f {
    return gas_pixel(v,vec2f(0.),false).layer;
}
@fragment fn gas_layer(v:GasQuad)->GasPixel {
    // This image is available only in the detached layer pipeline.
    if textureLoad(gas_composed,vec2i(v.pos.xy),0).w<0.{
        return GasPixel(vec4f(0.),vec4f(1.));
    }
    return gas_pixel(v,f.lens.yz,true);
}
