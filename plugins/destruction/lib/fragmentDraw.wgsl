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

// Tapered solids have three supporting corners. Current and prior poses
// share the same persistent lane and deterministic shape variation.
struct Chip {
    @builtin(position) clip:vec4f,
    @location(0) point:vec3f,
    @location(1) prior:vec3f,
    @location(2) @interpolate(flat) normal:vec3f,
    @location(3) @interpolate(flat) tint:vec4f,
    @location(4) @interpolate(flat) finish:vec4f,
    @location(5) local:vec3f,
}

@vertex fn vs_main(@builtin(instance_index) index:u32,@builtin(vertex_index) vertex:u32)->Chip{
    let o=index*5u;
    let data=pieces[o];
    if(data.w<=0.){
        return Chip(vec4f(2.,2.,2.,1.),vec3f(),vec3f(),vec3f(),vec4f(),vec4f(),vec3f());
    }
    let previous=pieces[o+1u];
    let r=pieces[o+2u];
    let old=pieces[o+3u];
    let look=pieces[o+4u];
    let source=8u*(index/32u);
    let palette=emitters[source+1u];
    let finish=emitters[source+7u];
    let dims=shard_scale(look.z,look.x);
    let notch=fract(look.x*47.23);
    let tooth=fract(look.x*27.47);
    let warp=look.x-.88;
    let corners=array(
        vec3f(-.87,-.56,-.33-.55*tooth),vec3f(.94+warp,-.56,-.52),
        vec3f(.22+.59*tooth,-.56,.36+.52*notch),vec3f(-.56+warp,-.37,.91),
        vec3f(-.31-.47*notch,.43,-.57+warp),vec3f(.82,.81+warp,-.2-.26*tooth),
        vec3f(.32+warp,.48,.3+.31*notch),vec3f(-.6-.22*notch,.73,.55-warp));
    let faces=array(vec3u(0,1,2),vec3u(0,2,3),vec3u(4,6,5),vec3u(4,7,6),
                    vec3u(0,4,1),vec3u(1,4,5),vec3u(1,5,2),vec3u(2,5,6),
                    vec3u(2,6,3),vec3u(3,6,7),vec3u(3,7,0),vec3u(0,7,4));
    let face=faces[vertex/3u];
    let n=normalize(cross((corners[face.y]-corners[face.x])*dims,
                          (corners[face.z]-corners[face.x])*dims));
    let local=corners[face[vertex%3u]];
    let point=data.xyz+shard_rotate(r,local*dims*data.w);
    let prior=previous.xyz+shard_rotate(old,local*dims*previous.w);
    let tint=vec4f(palette.xyz*look.x,look.y);
    return Chip(oe.clip*vec4f(point,1.),point,prior,shard_rotate(r,n),tint,finish,local);
}

// The directional irradiance and local samples are pre-attenuated.
// Apply the material and cosine once per source. Limit the GGX peak to
// suppress subpixel glints. Grain follows the rotating splinter.
struct ChipMaterial {
    n:vec3f, v:vec3f, f0:vec3f, diffuse:vec3f, transmission:vec3f,
    a2:f32, k:f32, mask:f32,
}
fn chip_light(surface:ChipMaterial,wi:vec3f,nl:f32)->vec3f {
    let halfv=surface.v+wi;
    let h=halfv*inverseSqrt(max(1.e-10,dot(halfv,halfv)));
    let nh=clamp(dot(surface.n,h),0.,1.);
    let vh=clamp(dot(surface.v,h),0.,1.);
    let f=surface.f0+(1.-surface.f0)*pow(1.-vh,5.);
    let d=nh*nh*(surface.a2-1.)+1.;
    let visibility=surface.mask/(nl*(1.-surface.k)+surface.k);
    let spec=f*min(5.,.3183099*visibility*surface.a2/(d*d));
    let diffuse=surface.diffuse*(1.-f)*.3183099;
    let back=max(0.,dot(-surface.n,wi));
    return (diffuse+spec)*nl+surface.transmission*back;
}
@fragment fn fs_main(v:Chip)->OESurface{
    if(v.tint.w<1.){
        let noise=fract(52.982*fract(dot(v.clip.xy,vec2f(.06711,.005837))));
        if(noise>=v.tint.w){discard;}
    }
    let day=smoothstep(-.12,.18,oe.sun.y);
    let physical=any(oe.direct>vec4f());
    let sun=select(vec3f(1.,.954,.865)*oe.sun.w*day,oe.direct.xyz,physical);
    let ambient=select(vec3f(.52,.63,.77)*(.14+.68*day),vec3f(oe.direct.w),physical);
    let view=normalize(oe.eye.xyz-v.point);
    let n=normalize(v.normal);
    let nl=max(0.,dot(n,oe.sun.xyz));
    let nv=clamp(dot(n,view),.001,1.);
    let rough=clamp(v.finish.x+.09*oe.weather.z,.19,1.);
    let m=v.finish.y;
    let grain=sin(dot(v.local,vec3f(18.,9.,4.)))*cos(dot(v.local,vec3f(-5.,12.,25.)));
    let albedo=clamp(v.tint.rgb*(1.+v.finish.w*grain),vec3f(),vec3f(1.));
    let f0=mix(vec3f(.04),albedo,m);
    let k=(rough+1.)*(rough+1.)*.125;
    let a2=rough*rough*rough*rough;
    let mask=.25/(nv*(1.-k)+k);
    let diffuse=albedo*(1.-m);
    let material=ChipMaterial(n,view,f0,diffuse,diffuse*(.16*v.finish.z),a2,k,mask);
    let incident=reflect(-view,n);
    let sky=oe_sample_sky(dome,tileSampler,incident,rough*5.);
    let fill=mix(ambient*.22,max(sky,ambient*.48),smoothstep(-.28,.27,incident.y));
    let fresnel=f0+(max(vec3f(1.-rough),f0)-f0)*pow(1.-nv,5.);
    var rgb=fill*fresnel+diffuse*(1.-fresnel)*ambient*(.38+.23*n.y);
    let exposed=oe_shadow_visibility(v.point,n);
    rgb+=chip_light(material,oe.sun.xyz,nl)*sun*exposed;
    // oe:repeat 8 slot
    let lamp=oe_local_light(v.point,n,slot);
    if(lamp.source>0u && lamp.cosine>0.){
        rgb+=lamp.radiance*chip_light(material,lamp.wi,lamp.cosine);
    }
    // oe:end
    let tr=oe_aerial_transmittance(oe.eye.xyz,v.point);
    return oe_surface(mix(ambient,rgb,tr),v.point,v.prior,.43);
}
