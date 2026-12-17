// Public storm channel v1. Only the committed guest supplies time and seeds.
fn compactProfile() -> bool { return (oe.ids.w & 4u) != 0u; }
fn viewport() -> vec2u { return select(vec2u(384,216),vec2u(192,108),compactProfile()); }
fn effect(flag:u32) -> bool { return (u32(storm[3].x) & flag) != 0u; }
fn layers() -> u32 { return min(u32(storm[3].w),select(2u,1u,compactProfile())); }
fn cloudEnabled(i:u32) -> bool {
    return effect(1u) && i<u32(storm[2].y) && u32(storm[132u+i*6u].w)<=layers();
}
fn flashes() -> f32 {
    var peak=0.;
    if (effect(8u)) {
        // oe:repeat 8 k
        if (k<u32(storm[2].w)){peak=max(peak,storm[213u+5u*k].w);}
        // oe:end
    }
    return peak;
}
fn primaryLight() -> vec3f { return oe.direct.rgb; }
fn ambientLight() -> vec3f {
    return vec3f(.065,.097,.159)*(.24+.76*oe.direct.w)*(.44+.56*max(.0,oe.sun.y))
        +vec3f(.28,.355,.456)*oe.direct.w;
}

fn rotateBy(q:vec4f,p:vec3f) -> vec3f {
    return p+2.*cross(q.xyz,cross(q.xyz,p)+q.w*p);
}
fn localPoint(q:vec4f,p:vec3f) -> vec3f {
    return rotateBy(vec4f(-q.xyz,q.w),p);
}
// Explicit shelter volumes occlude precipitation independently of the
// script's retained wetness, standing-water and frozen surface channels.
fn surfaceAt(point:vec3f) -> vec4f {
    var response=vec4f(0.);
    // oe:repeat 8 i
    if (i<u32(storm[2].z)) {
        let k=180u+4u*i;
        let q=localPoint(storm[k+2u],point-storm[k].xyz);
        if (all(abs(q)<=storm[k+1u].xyz)) {
            let v=storm[k+3u].xyz;
            response=vec4f(v,max(response.w,storm[k+1u].w));
        }
    }
    // oe:end
    return response;
}

fn turbulence(p:vec3f) -> vec4f {
    let q=fract(p);
    let z=q.z*64.;
    let i=u32(z);
    let j=(i+1u)%64u;
    let sub=q.xy*63.+.5;
    let uv0=(vec2f(vec2u(i%8u,i/8u)*64u)+sub)/512.;
    let uv1=(vec2f(vec2u(j%8u,j/8u)*64u)+sub)/512.;
    return mix(textureSampleLevel(stormNoise3D,linearClamp,uv0,0.),
               textureSampleLevel(stormNoise3D,linearClamp,uv1,0.),fract(z));
}

struct Quad {
    @builtin(position) clip:vec4f,
}
@vertex fn vs_main(@builtin(vertex_index) v:u32) -> Quad {
    return Quad(vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[v],0.,1.));
}
struct Integration {
    light:vec4f, shade:f32, weight:f32,
}
fn tap(pixel:vec2i,depth:f32,w:f32) -> Integration {
    let xy=clamp(pixel,vec2i(0),vec2i(viewport())-1);
    let m=textureLoad(stormMetrics,xy,0);
    let light=textureLoad(stormRadiance,xy,0);
    let delta=(m.a-depth)/max(.18,depth*.056);
    let weight=w/(1.+min(delta*delta,1e8));
    return Integration(weight*light,weight*m.z,weight);
}
// Depth-aware upsampling keeps distant cloud radiance off railings and roofs.
fn integralAt(uv:vec2f,depth:f32) -> Integration {
    let tex=uv*vec2f(viewport())-.5;
    let uv2=clamp(tex+.5,vec2f(.5),vec2f(viewport())-.5)/vec2f(384,216);
    let metrics=textureSampleLevel(stormMetrics,linearClamp,uv2,0.);
    if (abs(metrics.w-depth)<max(.15,depth*.038)) {
        return Integration(textureSampleLevel(stormRadiance,linearClamp,uv2,0.),metrics.z,1.);
    }
    let xy=vec2i(floor(tex));
    let a=fract(tex);
    let b=1.-a;
    let p=tap(xy,depth,b.x*b.y);
    let q=tap(xy+vec2i(1,0),depth,a.x*b.y);
    let r=tap(xy+vec2i(0,1),depth,b.x*a.y);
    let s=tap(xy+vec2i(1,1),depth,a.x*a.y);
    let total=p.weight+q.weight+r.weight+s.weight;
    if (total<.0001){return Integration(vec4f(0,0,0,1),0.,0.);}
    return Integration((p.light+q.light+r.light+s.light)/total,(p.shade+q.shade+r.shade+s.shade)/total,total);
}
fn positionAt(xy:vec2i) -> vec3f {
    let p=clamp(xy,vec2i(0),vec2i(oe.screen.xy)-1);
    let clip=((vec2f(p)+.5)*oe.screen.zw*2.-1.)*vec2f(1,-1);
    let h=oe.inverseClip*vec4f(clip,textureLoad(zbuffer,p,0),1.);
    return h.xyz/max(.000001,h.w);
}
fn edgeNormal(xy:vec2i,p:vec3f) -> vec3f {
    let x0=p-positionAt(xy-vec2i(1,0));
    let x1=positionAt(xy+vec2i(1,0))-p;
    let y0=p-positionAt(xy-vec2i(0,1));
    let y1=positionAt(xy+vec2i(0,1))-p;
    let dx=select(x1,x0,dot(x0,x0)<dot(x1,x1));
    let dy=select(y1,y0,dot(y0,y0)<dot(y1,y1));
    let raw=cross(dx,dy);
    let n=raw*inverseSqrt(max(.000000000001,dot(raw,raw)));
    return select(-n,n,dot(n,oe.eye.xyz-p)>0.);
}
// Keep retained coatings in the controlling receiver's space. The receiver
// can translate or rotate. Occlusion, normal and light positions remain world-space.
struct FilmLayer { local:vec3f, mask:vec3f }
fn filmAt(point:vec3f) -> FilmLayer {
    var v=FilmLayer(vec3f(0.),vec3f(0.));
    // oe:repeat 8 i
    if (i<u32(storm[2].z)) {
        let k=180u+4u*i;
        let q=localPoint(storm[k+2u],point-storm[k].xyz);
        if (all(abs(q)<=storm[k+1u].xyz)) {
            v=FilmLayer(q,storm[k+3u].xyz);
        }
    }
    // oe:end
    return v;
}
fn materialResponse(rgb:vec3f,xy:vec2i,p:vec3f,ray:vec3f,film:FilmLayer,shade:f32) -> vec3f {
    let mask=film.mask;
    let uvw=film.local;
    let n=edgeNormal(xy,p);
    let upward=smoothstep(.26,.87,n.y);
    // The noise atlas contains a cellular channel for clouds. Surfaces use
    // the smooth and band-limited channels to avoid a visible grid of pits.
    let span=vec3f(.832*uvw.x-.555*uvw.z,uvw.y,.555*uvw.x+.832*uvw.z);
    let broad=turbulence(span*.053+vec3f(.173,.417,.235));
    let fine=turbulence(uvw*.182+broad.xzw*.124);
    let grit=turbulence(span*.62+fine.zwx*.082);
    let pixel=length(p-oe.eye.xyz)*oe.screen.w/max(.21,abs(dot(ray,n)));
    let nearDetail=1.-smoothstep(.014,.052,pixel);
    let relief=.50*broad.x+.35*fine.x+.15*mix(.5,grit.z,nearDetail);
    let depression=clamp(.5+1.86*(relief-.5),.10,.90);
    let pond=smoothstep(depression-.097,depression+.097,mask.y)*upward;
    let wet=clamp(mask.x+pond*.92,0.,1.);
    let normal=normalize(n+vec3f(.00001,.012,.00001));
    let ripple=turbulence(uvw*.32+vec3f(.017,0.,-.029)*storm[3].z);
    let waterNormal=normalize(mix(normal,vec3f(0,1,0),pond*.9)+vec3f(ripple.x-.5,0.,ripple.z-.5)*.045);
    let incoming=reflect(ray,waterNormal);
    let skyDir=vec2f(atan2(incoming.z,incoming.x)*.159154943,clamp(incoming.y,.008,.992));
    let sky=textureSampleLevel(stormDome,tile,skyDir,0.).rgb;
    let fresnel=.023+.963*pow(clamp(1.+dot(ray,waterNormal),0.,1.),5.);
    let lobe=pow(max(0.,dot(incoming,oe.sun.xyz)),mix(34.,210.,pond));
    // The opaque scene already contains its direct illumination. Shade the
    // deposited layer only. Skip incomplete proxy tests to prevent leaks.
    let light=primaryLight()*(1.-shade)*oe_shadow_visibility(p,normal);
    var irradiance=vec3f(0.);
    var reflection=vec3f(0.);
    // oe:repeat 8 j
    let lamp=oe_local_light(p,normal,j);
    if (lamp.complete && lamp.cosine>0.) {
        let incident=lamp.radiance*lamp.cosine;
        irradiance+=incident;
        let align=max(0.,dot(incoming,lamp.wi));
        let highlight=pow(align,mix(20.,94.,pond));
        reflection+=incident*highlight;
    }
    // oe:end
    let glossy=sky*(1.-.46*shade)+(light*lobe+reflection)*(.34+2.1*pond);
    let base=rgb*(1.-wet*(.43-.14*fine.x));
    let liquid=mix(base,glossy,clamp(wet*(fresnel+.069*pond)*(.37+.63*pond),0.,1.));
    // Partial snow forms connected patches. Fine grain fades into the larger
    // slopes as world space per pixel increases, preserving a bounded edge.
    let distribution=.46*broad.z+.36*fine.x+.18*mix(.5,grit.x,nearDetail);
    let snowline=clamp(.5+1.85*(distribution-.5),.11,.89);
    let width=.046+.058*(1.-nearDetail);
    let ice=upward*smoothstep(snowline-width,snowline+width,mask.z);
    let bounce=ambientLight()+light*(.29*max(0.,dot(normal,oe.sun.xyz)))+irradiance*.318309886;
    let surface=(vec3f(.78,.87,.99)*bounce+.14*rgb)*(.815+.26*mix(.5,grit.w,nearDetail)+.12*fine.z);
    return mix(liquid,surface,ice);
}
@fragment fn fs_main(q:Quad) -> @location(0) vec4f {
    let xy=vec2i(q.clip.xy);
    let scene=textureLoad(background,xy,0);
    if (!effect(1u|4u|8u)){return scene;}
    let uv=q.clip.xy*oe.screen.zw;
    let ray=oe_ray(uv);
    let solid=textureLoad(zbuffer,xy,0)<1. && scene.w>0.;
    let meters=min(60000.,select(60000.,scene.w,solid));
    let bank=integralAt(uv,meters);
    let shade=bank.shade;
    var rgb=scene.rgb;
    if (solid) {
        let strength=length(primaryLight())/(length(primaryLight())+length(ambientLight())+.00001);
        rgb*=1.-vec3f(.67,.61,.53)*shade*strength;
        if (effect(4u)) {
            let coords=clamp(uv*vec2f(viewport()),vec2f(.5),vec2f(viewport())-.5)/vec2f(384,216);
            let guess=textureSampleLevel(stormMask,linearClamp,coords,0.);
            if (any(guess.xyz>vec3f(0.))) {
                let surface=positionAt(xy);
                let film=filmAt(surface);
                if (any(film.mask>vec3f(0.))) {rgb=materialResponse(rgb,xy,surface,ray,film,shade);}
            }
        }
    }
    let flash=flashes();
    rgb+=flash*vec3f(.39,.51,.84)*(.21+rgb);
    return vec4f(rgb*bank.light.w+bank.light.rgb,scene.w);
}
