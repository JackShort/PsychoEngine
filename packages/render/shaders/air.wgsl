// Authored moving cloud and mist volumes. Density field and hash mirror
// world::climate::Volume. Scattering is presentation only.
fn air_value(k:u32)->f32{
    var a=k;
    a=(a^(a>>16u))*0x7feb352du;
    a=(a^(a>>15u))*0x846ca68bu;
    return f32((a^(a>>16u))&0x00ffffffu)*(1./16777216.);
}
fn air_slice(m:u32,t:vec2f)->f32{
    return mix(mix(air_value(m),air_value(m+1u),t.x),
               mix(air_value(m+199u),air_value(m+200u),t.x),t.y);
}
fn air_noise(p:vec3f,seed:u32)->f32{
    let q=bitcast<vec3u>(vec3i(floor(p)));
    let m=q.x+q.y*199u+q.z*39119u+seed;
    let t=smoothstep(vec3f(0.),vec3f(1.),fract(p));
    return mix(air_slice(m,t.xy),air_slice(m+39119u,t.xy),t.z);
}
fn air_density_adv(a:AirCell,p:vec3f,advect:vec3f)->f32{
    let delta=p-a.center.xyz;
    let r=delta/a.radius.xyz;
    let env=1.-smoothstep(.12,1.,dot(r,r));
    if env<=0. {return 0.;}
    let u=(delta-advect)/a.center.w;
    let n=air_noise(u,a.style.x)*.74+air_noise(u*2.37+7.13,a.style.x)*.26;
    let cover=select(smoothstep(a.albedo.w-.14,a.albedo.w+.18,n+.22*(env-.5)),
                     mix(1.,.24+.76*n,a.albedo.w),a.style.y!=0u);
    return env*cover*a.radius.w;
}
fn air_density(a:AirCell,p:vec3f)->f32{
    return air_density_adv(a,p,vec3f(f.weather.x*.23,.02,f.weather.x*.054)*f.eye.w);
}
fn medium_phase(cosine:f32,g:f32)->f32{
    let d=1.+g*g-2.*g*cosine;
    return (1.-g*g)*.07957747*inverseSqrt(d*d*d);
}
// Local sources scatter in authored volumes and ambient height fog. Sample
// the emitter tile at each point of integration, including across tiles.
fn air_sun_shadow(p:vec3f)->f32{
    if f.sun.w<=.001||f.sun.y<=.02{return 0.;}
    let c0=f.sun_near*vec4f(p,1.);
    let uv0=c0.xy/max(c0.w,.000001)*vec2f(.5,-.5)+.5;
    if all(uv0>vec2f(.008))&&all(uv0<vec2f(.992))&&c0.z>=0.&&c0.z<=1.{
        return textureSampleCompareLevel(sun_shadows,local_filter,uv0,0,c0.z-.0012);
    }
    let c1=f.sun_far*vec4f(p,1.);
    let uv1=c1.xy/max(c1.w,.000001)*vec2f(.5,-.5)+.5;
    if all(uv1>vec2f(.008))&&all(uv1<vec2f(.992))&&c1.z>=0.&&c1.z<=1.{
        return textureSampleCompareLevel(sun_shadows,local_filter,uv1,1,c1.z-.0022);
    }
    return 1.;
}
// Its light at a point, as a share of each colour.
fn air_sun(p:vec3f)->vec3f{
    return sun_glass_near(sun_shadows,p)*(air_sun_shadow(p)*cloud_shadow(p));
}
fn air_lamps(p:vec3f,ray:vec3f,sigma:f32)->vec3f{
    if f.counts.z==0u||(f.shading.x&(1u<<28u))!=0u{return vec3f(0.);}
    let list=lamp_list(p);
    var light=vec3f(0.);
    for(var i=0u;i<list.count;i++){
        let index=lamp_at(list,i);
        let lamp=lights[index];
        if lamp.cone.y<=0.{continue;}
        let d=lamp.pos_radius.xyz-p;
        let dd=dot(d,d);
        if dd>=sq(lamp.pos_radius.w)||dd<.000001{continue;}
        let inv_d=inverseSqrt(dd);
        let wi=d*inv_d;
        var power=oe_source_power(lamp,wi,dd);
        if all(power<=vec3f(0.)){continue;}
        if lamp.cone.x>0.&&lamp.cone.z>=64.&&(f.shading.x&LIGHT_PROFILE_BIT)!=0u{
            power*=lamp_profile(lamp,wi);
        }
        power*=lamp.cone.y;
        if all(power<vec3f(.002)){continue;}
        let phase=medium_phase(dot(ray,wi),.28);
        let visibility=local_visibility(index,lamp,p,vec3f(0.));
        light+=min(power,vec3f(50.))*lamp_tint*visibility*phase*exp(-sigma*(dd*inv_d));
    }
    return light;
}
// What the eye sees of the light `glow` of a piece of mist that hides the share `hides` of what
// is behind it: the air in front of it fades it as it fades everything else.
fn medium_seen(glow:vec3f,hides:f32,p:vec3f,d:f32,sky:vec3f)->vec3f{
    let air=aerial_perspective(f.eye.xyz,p,d);
    return glow*air.through+sky*(hides*air.share);
}
fn integrate_air(base:vec3f,ray:vec3f,limit:f32,px:vec2f)->vec3f{
    // Sort entry and exit planes to integrate overlaps once. Each interval
    // has a fixed set of active media (64-bit mask across two u32 lanes),
    // including when the eye is inside.
    let first=near_along(ray);
    let vol_count=min(f.air_counts.x,64u);
    var knots:array<f32,128>;
    var event_vol:array<u32,128>;
    var count=0u;
    for(var i=0u;i<vol_count;i++){
        let c=f.air[i];
        let o=(f.eye.xyz-c.center.xyz)/c.radius.xyz;
        let u=ray/c.radius.xyz;
        let a=dot(u,u);let b=dot(o,u);
        let q=b*b-a*(dot(o,o)-1.);
        if q<=0.{continue;}
        let t0=max(first,(-b-sqrt(q))/a);
        let t1=min(limit,(-b+sqrt(q))/a);
        if t1<=t0{continue;}
        for(var j=0u;j<2u;j++){
            let t=select(t0,t1,j==1u);
            var k=count;
            while k>0u && knots[k-1u]>t{
                knots[k]=knots[k-1u];event_vol[k]=event_vol[k-1u];k--;
            }
            knots[k]=t;event_vol[k]=i;count++;
        }
    }
    if count==0u{return base;}
    let jitter=.14+.72*hash2(floor(px)+vec2f(f.lens.y,-f.lens.z)*f.screen.xy);
    let mu=dot(ray,f.sun.xyz);
    let phase=mix(medium_phase(mu,.52),medium_phase(mu,-.18),.29);
    let illumination=sunlight()*(phase+.068);
    let ambient=sky_ambient()*(.68+.48*sat(ray.y+.35))
        +vec3f(.66,.81,1.29)*f.storm.y;
    let sky=horizon(ray);
    var throughput=1.;
    var radiance=vec3f(0.);
    var media=vec2u(0u,0u);
    for(var edge=1u;edge<count;edge++){
        let vol=event_vol[edge-1u];
        if vol<32u{media.x^=1u<<vol;}else{media.y^=1u<<(vol-32u);}
        if (media.x|media.y)==0u{continue;}
        let width=knots[edge]-knots[edge-1u];
        if width<.001{continue;}
        let ceiling=select(select(13u,7u,f.settings.x==1u),22u,f.aux.x<0.);
        let steps=clamp(u32(ceil(width*.82)),3u,ceiling);
        let stride=width/f32(steps);
        for(var j=0u;j<steps;j++){
            let distance_along=knots[edge-1u]+(f32(j)+jitter)*stride;
            let p=f.eye.xyz+distance_along*ray;
            let sun_vis=air_sun(p);
            var extinction=0.;
            var scatter=vec3f(0.);
            var weight=vec3f(0.);
            for(var word=0u;word<2u;word++){
                var active_media=select(media.y,media.x,word==0u);
                let base_idx=word*32u;
                while active_media!=0u {
                    let index=base_idx+firstTrailingBit(active_media);
                    active_media&=active_media-1u;
                    let volume=f.air[index];
                    let sigma=air_density(volume,p);
                    if sigma<=0.00001{continue;}
                    let reach=volume.center.w*.57;
                    let sun_point=p+f.sun.xyz*reach;
                    let shade=exp(-reach*(.54*air_density(volume,sun_point)+sigma*.25));
                    let powder=1.-exp(-sigma*reach*2.);
                    let lighting=ambient+illumination*sun_vis*(.1+.9*shade)*(.84+powder*.45);
                    scatter+=sigma*lighting*volume.albedo.xyz;
                    weight+=sigma*volume.albedo.xyz;
                    extinction+=sigma;
                }
            }
            if extinction>0.&&f.air_counts.y>0u{
                scatter+=weight*air_lamps(p,ray,extinction);
            }
            let trans=exp(-stride*extinction);
            radiance+=throughput*medium_seen((1.-trans)*scatter/max(extinction,.00001),1.-trans,p,distance_along,sky);
            throughput*=trans;
            if throughput<.009{return radiance+throughput*base;}
        }
    }
    return radiance+throughput*base;
}
// The logarithmic slices can be wider than a distant volume. Clip the
// segment (t in [-1,1]) to the ellipsoid in its own unit sphere. Returning
// the midpoint and half length in t also gives the fraction of this slice
// that contains mist. Use the closest point to avoid subtracting two large
// squared distances in a grazing intersection.
fn air_chord(origin:vec3f,delta:vec3f,delta_sq:f32)->vec2f{
    let t=-dot(origin,delta)/delta_sq;
    let closest=origin+delta*t;
    let discriminant=1.-dot(closest,closest);
    if discriminant<=0.{return vec2f(0.);}
    let extent=sqrt(discriminant/delta_sq);
    let a=max(-1.,t-extent);
    let b=min(1.,t+extent);
    return vec2f(a+b,max(0.,b-a))*.5;
}
// Temporal view-aligned 3D froxel pipeline:
// Stage 1 (inject_medium): evaluates authored volumes, ambient height-fog
// shadowed sun shafts and local-light scattering with temporal reprojection.
// Stage 2 (integrate_medium): front-to-back transmittance/radiance accumulation.
@group(0) @binding(30) var medium_grid:texture_storage_3d<rgba16float,write>;
@group(0) @binding(31) var integrated_medium:texture_3d<f32>;
@group(0) @binding(32) var medium_prev:texture_3d<f32>;
// Written by the depth pyramid: the farthest depth of each 64 by 64 pixels, or
// one texel of zero where this frame has none.
@group(1) @binding(0) var air_behind:texture_2d<f32>;
// The alpha of a cell that nobody could see. Any share of it in a lookup of the
// history gives a number below zero.
const AIR_UNSEEN:f32=-1000.;
fn air_extent()->f32{
    return f32(max(f.air_counts.z,4u));
}
// How far along the grid a distance lies, from 0 where it begins to 1.
fn air_depth(d:f32,near:f32,far:f32)->f32{
    return sat(log2((1.+max(0.,d))/(1.+near))/log2((1.+far)/(1.+near)));
}
// The farthest depth that the picture shows in a cell or the ones around it.
fn air_farthest(cell:vec2u,cells:vec2u)->f32{
    let last=vec2i(textureDimensions(air_behind))-1;
    let scale=f.screen.xy/(64.*vec2f(cells));
    let a=min(vec2i(max(vec2f(0.),(vec2f(cell)-1.)*scale)),last);
    let b=min(vec2i((vec2f(cell)+2.)*scale),last);
    return min(min(textureLoad(air_behind,a,0).x,textureLoad(air_behind,vec2i(b.x,a.y),0).x),
               min(textureLoad(air_behind,vec2i(a.x,b.y),0).x,textureLoad(air_behind,b,0).x));
}
@compute @workgroup_size(4,4,4)
fn inject_medium(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(medium_grid);
    if any(id>=size){return;}
    if id.z==0u{
        textureStore(medium_grid,id,vec4f(0.));
        return;
    }
    let uv=(vec2f(id.xy)+.5)/vec2f(size.xy);
    let ray=normalize(camera_ray(uv));
    let start=1.+f.air_reach.x;
    let step=log2((1.+air_extent())/start)/f32(size.z-1u);
    let r_step=exp2(step);
    let base_scale=start*exp2(f32(id.z-1u)*step);
    // Nobody looks up the air behind what the picture shows. Two cells more
    // stay, for lookups between cells and for the next frame.
    if id.z>2u{
        let inv_r2=1./(r_step*r_step);
        let front=f.clip*vec4f(f.eye.xyz+ray*(base_scale*inv_r2-1.),1.);
        if front.w>0.&&front.z<air_farthest(id.xy,size.xy)*front.w{
            textureStore(medium_grid,id,vec4f(0.,0.,0.,AIR_UNSEEN));
            return;
        }
    }
    let lo=base_scale-1.;
    let hi=base_scale*r_step-1.;
    let jittered=(f.settings.y&1u)==0u&&any(f.lens.yz!=vec2f(0.));
    let jz=select(.5,fract(hash2(vec2f(id.xy)+f32(id.z)*17.31)+f32(f.counts.w&31u)*.61803399),jittered);
    let dist=mix(lo,hi,jz);
    let p=f.eye.xyz+ray*dist;
    let p_center=f.eye.xyz+ray*((lo+hi)*.5);

    let mu=dot(ray,f.sun.xyz);
    // The sun's share, once something here takes light.
    var sun_vis=vec3f(-1.);

    var extinction=0.;
    var scatter=vec3f(0.);
    var weight=vec3f(0.);
    if f.air_counts.x>0u{
        let vol_phase=mix(medium_phase(mu,.52),medium_phase(mu,-.18),.29);
        let illumination=sunlight()*(vol_phase+.068);
        let ambient=sky_ambient()*(.68+.48*sat(ray.y+.35))+vec3f(.66,.81,1.29)*f.storm.y;
        let advect=vec3f(f.weather.x*.23,.02,f.weather.x*.054)*f.eye.w;
        let half_ray=ray*((hi-lo)*.5);
        let padding=abs(half_ray);
        for(var k=0u;k<f.air_counts.x;k++){
            let volume=f.air[k];
            let offset=p_center-volume.center.xyz;
            if any(abs(offset)>volume.radius.xyz+padding){continue;}
            let axis=half_ray/volume.radius.xyz;
            let axis_sq=dot(axis,axis);
            let thin=axis_sq>.25;
            var location=p;
            var fraction=1.;
            var sigma=0.;
            if thin{
                let chord=air_chord(offset/volume.radius.xyz,axis,axis_sq);
                if chord.y<=0.{continue;}
                fraction=chord.y;
                location=p_center+half_ray*chord.x;
                // Three-point Gauss quadrature over the occupied interval.
                // A single jittered tap can miss it or fill the entire slice.
                let dx=half_ray*(fraction*.7745966692);
                let edges=air_density_adv(volume,location-dx,advect)+air_density_adv(volume,location+dx,advect);
                sigma=(8.*air_density_adv(volume,location,advect)+5.*edges)/18.;
            }else{
                sigma=air_density_adv(volume,p,advect);
            }
            if sigma<=.00001{continue;}
            var visibility=sun_vis;
            if thin{
                visibility=air_sun(location);
            }else if sun_vis.x<0.{
                sun_vis=air_sun(p);
                visibility=sun_vis;
            }
            // Self-shadow uses local density. Only the integrated terms are
            // averaged over the full step that integrate_medium will take.
            let reach=volume.center.w*.57;
            let shade=exp(-reach*(.54*air_density_adv(volume,location+f.sun.xyz*reach,advect)+sigma*.25));
            let powder=1.-exp(-sigma*reach*2.);
            let lighting=ambient+illumination*visibility*(.1+.9*shade)*(.84+powder*.45);
            let mean=sigma*fraction;
            scatter+=mean*lighting*volume.albedo.xyz;
            weight+=mean*volume.albedo.xyz;
            extinction+=mean;
        }
        if extinction>0.&&f.air_counts.y>0u{
            scatter+=weight*air_lamps(p,ray,extinction);
        }
    }
    // Global height-exponential volumetric fog: injects true 3D CSM-shadowed
    // sun shafts and local-lamp haze cones without double-counting analytical fog.
    let haze=haze_shafts();
    if haze>.01{
        let sigma_fog=haze_density(p.y);
        if sigma_fog>.00002{
            let shaft_phase=mix(medium_phase(mu,.72),medium_phase(mu,-.22),.18);
            let shaft_gain=smoothstep(.08,.68,mu)*.52+.065;
            if sun_vis.x<0.{sun_vis=air_sun(p);}
            scatter+=sunlight()*sun_vis*shaft_phase*sigma_fog*shaft_gain;
            if f.counts.z>0u{
                scatter+=air_lamps(p,ray,sigma_fog)*sigma_fog*2.6;
            }
        }
    }
    var cur=vec4f(min(scatter,vec3f(64.)),extinction);
    // Temporal reprojection into previous frame's froxel scatter grid.
    if (f.settings.y&1u)==0u&&f.prev_eye.w>3.5{
        // Scatter texel i represents interval [i-1,i] in logarithmic depth.
        // Reproject its log midpoint to the corresponding texel centre. The
        // integrated grid in resolve_medium still stores the far boundaries.
        let history_p=f.eye.xyz+ray*(base_scale*sqrt(r_step)-1.);
        let prev_clip=f.previous*vec4f(history_p,1.);
        let prev_uv=uv_for(prev_clip);
        let prev_d=length(history_p-f.prev_eye.xyz);
        if prev_clip.w>.05&&all(prev_uv>vec2f(.005))&&all(prev_uv<vec2f(.995))&&prev_d<f.prev_eye.w*.99{
            let prev_slice=air_depth(prev_d,f.air_reach.y,f.prev_eye.w);
            let prev_z=(prev_slice*(f32(size.z)-1.)+1.)/f32(size.z);
            let hist=textureSampleLevel(medium_prev,interpolate_color,vec3f(prev_uv,prev_z),0.);
            let blend=select(.82,.87,jittered);
            // What was behind something then has no history.
            if hist.a>=0.{cur=mix(cur,hist,blend);}
        }
    }
    textureStore(medium_grid,id,cur);
}
@compute @workgroup_size(8,8)
fn integrate_medium(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(medium_grid);
    if any(id.xy>=size.xy){return;}
    let start=1.+f.air_reach.x;
    let step=log2((1.+air_extent())/start)/f32(size.z-1u);
    var throughput=1.;
    var radiance=vec3f(0.);
    var lo=f.air_reach.x;
    // Integrate only the part of each interval behind the camera's near
    // plane. The cached volume itself stays in uncut world coordinates.
    var first=0.;
    let ray=normalize(camera_ray((vec2f(id.xy)+.5)/vec2f(size.xy)));
    if clip_directed(){first=near_along(ray);}
    let sky=horizon(ray);
    textureStore(medium_grid,vec3u(id.xy,0u),vec4f(0.,0.,0.,1.));
    for(var z=1u;z<size.z;z++){
        let hi=start*exp2(f32(z)*step)-1.;
        let stride=max(0.,hi-max(lo,first));
        let middle=.5*(max(lo,first)+hi);
        lo=hi;
        let cell=textureLoad(medium_prev,vec3i(vec2i(id.xy),i32(z)),0);
        let sigma=max(0.,cell.a);
        if sigma>1e-5&&throughput>.001{
            let trans=exp(-stride*sigma);
            radiance+=throughput*medium_seen((1.-trans)*cell.rgb/sigma,1.-trans,f.eye.xyz+ray*middle,middle,sky);
            throughput*=trans;
        }else if throughput>.001&&any(cell.rgb>vec3f(0.)){
            radiance+=throughput*medium_seen(cell.rgb*stride,0.,f.eye.xyz+ray*middle,middle,sky);
        }
        textureStore(medium_grid,vec3u(id.xy,z),vec4f(min(radiance,vec3f(64.)),throughput));
        // Nobody looks up what comes after.
        if cell.a<0.{break;}
    }
}
fn resolve_medium(base:vec3f,uv:vec2f,d:f32)->vec3f{
    let count=f32(textureDimensions(integrated_medium).z);
    let log_slice=air_depth(d,f.air_reach.x,air_extent());
    let z=(log_slice*(count-1.)+.5)/count;
    let air=textureSampleLevel(integrated_medium,interpolate_color,vec3f(uv,z),0.);
    return base*air.a+air.rgb;
}
// Opt-in ReSTIR DI volumetric reservoir evaluation hook for froxel fog / translucent media.
// Zero extra `@group(0)` bindings; existing `air_lamps` and `inject_medium` remain 100% bit-exact.
fn restir_di_air_reservoir(light_id:u32,weight_w:f32,p:vec3f,ray:vec3f,sigma:f32,phase_g:f32)->vec3f{
    if (light_id==0xffffffffu)||(light_id>=f.counts.z)||!(weight_w>0.){return vec3f(0.);}
    let lamp=lights[light_id];
    if lamp.cone.y<=0.{return vec3f(0.);}
    let delta=lamp.pos_radius.xyz-p;
    let dd=dot(delta,delta);
    if (dd>=sq(lamp.pos_radius.w))||(dd<1e-6){return vec3f(0.);}
    let dist_v=sqrt(dd);
    let wi=delta/dist_v;
    let power=source_power(lamp,wi,dd)*lamp.cone.y;
    if all(power<=vec3f(0.)){return vec3f(0.);}
    let phase=medium_phase(dot(ray,wi),phase_g);
    let vis=local_visibility(light_id,lamp,p,vec3f(0.));
    return min(power,vec3f(50.))*lamp_tint*(vis*phase*exp(-sigma*dist_v)*weight_w);
}
// W12-WIRE-1 MegaLights Froxel Volumetric Integration: reads `MegaLightsLiveStage.froxel_scatter_buf()`
// alongside `medium_prev` (`air.grid.scatter[turn]`), trilinearly maps MegaLights' [fx, fy, fz] froxel
// in-scattering into `air.grid.seen`, and integrates front-to-back radiance + transmittance.
// Uses `@group(1) @binding(1..3)` so existing `inject_medium` (`@binding(0)`) & `integrate_medium`
// keep 100% identical auto-layouts.
@group(1) @binding(1) var<storage,read> mega_froxel_scatter:array<vec4f>;
@group(1) @binding(2) var<uniform> mega_froxel_dims:vec4u;
@group(1) @binding(3) var<uniform> mega_froxel_params:vec4f;
fn mega_sample_froxel(uv:vec2f,dist:f32)->vec3f{
    let fx=mega_froxel_dims.x;
    let fy=mega_froxel_dims.y;
    let fz=mega_froxel_dims.z;
    if fx==0u||fy==0u||fz==0u{return vec3f(0.);}
    let near_m=max(mega_froxel_params.x,.05);
    let far_m=max(mega_froxel_params.y,near_m+1.);
    if dist<near_m||dist>far_m{return vec3f(0.);}
    let tz=clamp(log2(max(dist,near_m)/near_m)/max(log2(far_m/near_m),1e-4),0.,1.);
    let cx=clamp(uv.x*f32(fx)-.5,0.,f32(fx-1u));
    let cy=clamp(uv.y*f32(fy)-.5,0.,f32(fy-1u));
    let cz=clamp(tz*f32(fz)-.5,0.,f32(fz-1u));
    let x0=u32(floor(cx));let x1=min(x0+1u,fx-1u);let wx=cx-f32(x0);
    let y0=u32(floor(cy));let y1=min(y0+1u,fy-1u);let wy=cy-f32(y0);
    let z0=u32(floor(cz));let z1=min(z0+1u,fz-1u);let wz=cz-f32(z0);
    let stride_z=fx*fy;
    let s000=mega_froxel_scatter[z0*stride_z+y0*fx+x0].rgb;
    let s100=mega_froxel_scatter[z0*stride_z+y0*fx+x1].rgb;
    let s010=mega_froxel_scatter[z0*stride_z+y1*fx+x0].rgb;
    let s110=mega_froxel_scatter[z0*stride_z+y1*fx+x1].rgb;
    let s001=mega_froxel_scatter[z1*stride_z+y0*fx+x0].rgb;
    let s101=mega_froxel_scatter[z1*stride_z+y0*fx+x1].rgb;
    let s011=mega_froxel_scatter[z1*stride_z+y1*fx+x0].rgb;
    let s111=mega_froxel_scatter[z1*stride_z+y1*fx+x1].rgb;
    let c00=mix(s000,s100,wx);let c10=mix(s010,s110,wx);
    let c01=mix(s001,s101,wx);let c11=mix(s011,s111,wx);
    let c0=mix(c00,c10,wy);let c1=mix(c01,c11,wy);
    return max(mix(c0,c1,wz),vec3f(0.));
}
@compute @workgroup_size(8,8)
fn integrate_medium_megalights(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(medium_grid);
    if any(id.xy>=size.xy){return;}
    let uv=(vec2f(id.xy)+.5)/vec2f(size.xy);
    let start=1.+f.air_reach.x;
    let step=log2((1.+air_extent())/start)/f32(size.z-1u);
    var throughput=1.;
    var radiance=vec3f(0.);
    var lo=f.air_reach.x;
    var first=0.;
    let ray=normalize(camera_ray(uv));
    if clip_directed(){first=near_along(ray);}
    let sky=horizon(ray);
    let has_base=mega_froxel_dims.w!=0u;
    let fog_sigma=max(mega_froxel_params.z,0.);
    let mega_gain=max(mega_froxel_params.w,0.);
    textureStore(medium_grid,vec3u(id.xy,0u),vec4f(0.,0.,0.,1.));
    for(var z=1u;z<size.z;z++){
        let hi=start*exp2(f32(z)*step)-1.;
        let stride=max(0.,hi-max(lo,first));
        let mid_d=.5*(max(lo,first)+hi);
        lo=hi;
        let base_cell=select(vec4f(0.),textureLoad(medium_prev,vec3i(vec2i(id.xy),i32(z)),0),has_base);
        let unseen=has_base&&(base_cell.a<0.);
        var sigma=select(max(0.,base_cell.a),0.,unseen);
        var scatter=select(max(vec3f(0.),base_cell.rgb),vec3f(0.),unseen);
        if !unseen&&mega_gain>0.{
            let ml=mega_sample_froxel(uv,mid_d);
            let eff_sigma=max(sigma,fog_sigma);
            scatter+=ml*(eff_sigma*mega_gain);
            sigma=eff_sigma;
        }
        if sigma>1e-5&&throughput>.001{
            let trans=exp(-stride*sigma);
            radiance+=throughput*medium_seen((1.-trans)*scatter/sigma,1.-trans,f.eye.xyz+ray*mid_d,mid_d,sky);
            throughput*=trans;
        }else if throughput>.001&&any(scatter>vec3f(0.)){
            radiance+=throughput*medium_seen(scatter*stride,0.,f.eye.xyz+ray*mid_d,mid_d,sky);
        }
        textureStore(medium_grid,vec3u(id.xy,z),vec4f(min(radiance,vec3f(64.)),throughput));
        if unseen{break;}
    }
}
