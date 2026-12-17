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
fn air_density(a:AirCell,p:vec3f)->f32{
    let delta=p-a.center.xyz;
    let r=delta/a.radius.xyz;
    let env=1.-smoothstep(.12,1.,dot(r,r));
    if env<=0. {return 0.;}
    let advect=vec3f(f.weather.x*.23,.02,f.weather.x*.054)*f.eye.w;
    let u=(delta-advect)/a.center.w;
    let n=air_noise(u,a.style.x)*.74+air_noise(u*2.37+7.13,a.style.x)*.26;
    let cover=select(smoothstep(a.albedo.w-.14,a.albedo.w+.18,n+.22*(env-.5)),
                     mix(1.,.24+.76*n,a.albedo.w),a.style.y!=0u);
    return env*cover*a.radius.w;
}
fn medium_phase(cosine:f32,g:f32)->f32{
    let d=1.+g*g-2.*g*cosine;
    return (1.-g*g)*.07957747*inverseSqrt(d*d*d);
}
// Local sources scatter only within authored volumes. Sample the emitter
// tile at each point of integration, including volumes that cross tiles.
fn air_lamps(p:vec3f,ray:vec3f,sigma:f32)->vec3f{
    let tile=light_tile(p);
    var light=vec3f(0.);
    for(var i=0u;i<8u;i++){
        let key=tile_index(tile,i);
        if key==0u{break;}
        let lamp=lights[key-1u];
        if lamp.cone.y<=0.{continue;}
        let d=lamp.pos_radius.xyz-p;
        let dd=dot(d,d);
        if dd>=sq(lamp.pos_radius.w)||dd<.000001{continue;}
        let wi=d*inverseSqrt(dd);
        let power=source_power(lamp,wi,dd)*lamp.cone.y;
        if all(power<vec3f(.002)){continue;}
        let phase=medium_phase(dot(ray,wi),.24);
        let visibility=local_visibility(key-1u,lamp,p,vec3f(0.));
        light+=min(power,vec3f(50.))*visibility*phase*exp(-sigma*sqrt(dd));
    }
    return light;
}
fn integrate_air(base:vec3f,ray:vec3f,limit:f32,px:vec2f)->vec3f{
    // Sort entry and exit planes to integrate overlaps once. Each interval
    // has a fixed set of active media, including when the eye is inside.
    let first=film_near_along(ray);
    var knots:array<f32,16>;
    var masks:array<u32,16>;
    var count=0u;
    for(var i=0u;i<f.air_counts.x;i++){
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
                knots[k]=knots[k-1u];masks[k]=masks[k-1u];k--;
            }
            knots[k]=t;masks[k]=1u<<i;count++;
        }
    }
    if count==0u{return base;}
    let jitter=.14+.72*hash2(floor(px)+vec2f(f.lens.y,-f.lens.z)*f.screen.xy);
    let mu=dot(ray,f.sun.xyz);
    let phase=mix(medium_phase(mu,.52),medium_phase(mu,-.18),.29);
    let illumination=sunlight()*(phase+.068);
    let ambient=sky_ambient()*(.68+.48*sat(ray.y+.35))
        +vec3f(.66,.81,1.29)*f.storm.y;
    var throughput=1.;
    var radiance=vec3f(0.);
    var media=0u;
    for(var edge=1u;edge<count;edge++){
        media^=masks[edge-1u];
        if media==0u{continue;}
        let width=knots[edge]-knots[edge-1u];
        if width<.001{continue;}
        let ceiling=select(select(13u,7u,f.settings.x==1u),22u,f.aux.x<0.);
        let steps=clamp(u32(ceil(width*.82)),3u,ceiling);
        let stride=width/f32(steps);
        for(var j=0u;j<steps;j++){
            let distance_along=knots[edge-1u]+(f32(j)+jitter)*stride;
            let p=f.eye.xyz+distance_along*ray;
            var extinction=0.;
            var scatter=vec3f(0.);
            var weight=vec3f(0.);
            var active_media=media;
            while active_media!=0u {
                let index=firstTrailingBit(active_media);
                active_media&=active_media-1u;
                let volume=f.air[index];
                let sigma=air_density(volume,p);
                if sigma<=0.00001{continue;}
                let reach=volume.center.w*.57;
                let sun_point=p+f.sun.xyz*reach;
                let shade=exp(-reach*(.54*air_density(volume,sun_point)+sigma*.25));
                let powder=1.-exp(-sigma*reach*2.);
                let lighting=ambient+illumination*(.1+.9*shade)*(.84+powder*.45);
                scatter+=sigma*lighting*volume.albedo.xyz;
                weight+=sigma*volume.albedo.xyz;
                extinction+=sigma;
            }
            if extinction>0.&&f.air_counts.y>0u{
                scatter+=weight*air_lamps(p,ray,extinction);
            }
            let trans=exp(-stride*extinction);
            radiance+=throughput*(1.-trans)*scatter/max(extinction,.00001);
            throughput*=trans;
            if throughput<.009{return radiance+throughput*base;}
        }
    }
    return radiance+throughput*base;
}
// Each real-time ray integrates local light, sunlight and extinction into
// front-to-back layers once. Resolve to the actual opaque/water depth (no
// low-resolution depth test). An offline sample keeps the per-pixel integral.
@group(0) @binding(30) var medium_grid:texture_storage_3d<rgba16float,write>;
@group(0) @binding(31) var integrated_medium:texture_3d<f32>;
fn air_extent()->f32{
    return f32(max(f.air_counts.z,4u));
}
@compute @workgroup_size(8,8)
fn inject_medium(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(medium_grid);
    if any(id.xy>=size.xy){return;}
    let uv=(vec2f(id.xy)+.5)/vec2f(size.xy);
    let ray=normalize(point(uv,.9999)-f.eye.xyz);
    let mu=dot(ray,f.sun.xyz);
    let phase=mix(medium_phase(mu,.52),medium_phase(mu,-.18),.29);
    let illumination=sunlight()*(phase+.068);
    let ambient=sky_ambient()*(.68+.48*sat(ray.y+.35))
        +vec3f(.66,.81,1.29)*f.storm.y;
    let step=log2(1.+air_extent())/f32(size.z-1u);
    var throughput=1.;
    var radiance=vec3f(0.);
    var lo=0.;
    textureStore(medium_grid,vec3u(id.xy,0u),vec4f(0.,0.,0.,1.));
    for(var z=1u;z<size.z;z++){
        let hi=exp2(f32(z)*step)-1.;
        let p=f.eye.xyz+ray*((hi+lo)*.5);
        let stride=hi-lo;
        lo=hi;
        var extinction=0.;
        var scatter=vec3f(0.);
        var weight=vec3f(0.);
        for(var k=0u;k<f.air_counts.x;k++){
            let volume=f.air[k];
            let sigma=air_density(volume,p);
            if sigma<=.00001{continue;}
            let reach=volume.center.w*.57;
            let shade=exp(-reach*(.54*air_density(volume,p+f.sun.xyz*reach)+sigma*.25));
            let powder=1.-exp(-sigma*reach*2.);
            let lighting=ambient+illumination*(.1+.9*shade)*(.84+powder*.45);
            scatter+=sigma*lighting*volume.albedo.xyz;
            weight+=sigma*volume.albedo.xyz;
            extinction+=sigma;
        }
        if extinction>0.&&throughput>.001{
            if f.air_counts.y>0u{scatter+=weight*air_lamps(p,ray,extinction);}
            let trans=exp(-stride*extinction);
            radiance+=throughput*(1.-trans)*scatter/extinction;
            throughput*=trans;
        }
        textureStore(medium_grid,vec3u(id.xy,z),vec4f(radiance,throughput));
    }
}
fn resolve_medium(base:vec3f,uv:vec2f,d:f32)->vec3f{
    let count=f32(textureDimensions(integrated_medium).z);
    let log_slice=sat(log2(1.+max(0.,d))/log2(1.+air_extent()));
    let z=(log_slice*(count-1.)+.5)/count;
    let air=textureSampleLevel(integrated_medium,interpolate_color,vec3f(uv,z),0.);
    return base*air.a+air.rgb;
}
