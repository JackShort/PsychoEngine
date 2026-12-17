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

fn voxel(g:vec3u) -> vec3f {
    return (vec3f(vec3u(g.x%64u,g.y%40u,g.x/64u+8u*(g.y/40u)))+.5)/vec3f(64,40,64);
}
fn texel(g:vec3u) -> vec2u { return g.xy+vec2u(0u,g.z*320u); }
fn packedUV(i:u32,slice:u32,xy:vec2f) -> vec2f {
    let offset=vec2f(vec2u(64u*(slice%8u),40u*(slice/8u)+i*320u));
    return (offset+xy)/vec2f(512,2560);
}
// Trilinear lookup without a custom texture format or filtering across atlas tiles.
fn volume(t:texture_2d<f32>,i:u32,uvw:vec3f) -> vec4f {
    if (any(uvw<vec3f(0.)) || any(uvw>vec3f(1.))){return vec4f(0.);}
    let q=clamp(uvw*vec3f(64,40,64),vec3f(.5),vec3f(63.5,39.5,63.5));
    let z=q.z-.5;
    let a=u32(z);
    let b=min(63u,a+1u);
    return mix(textureSampleLevel(t,linearClamp,packedUV(i,a,q.xy),0.),
               textureSampleLevel(t,linearClamp,packedUV(i,b,q.xy),0.),fract(z));
}
fn broadening(k:u32) -> f32 {
    return 1.+storm[k+3u].x*select(.63,1.3,storm[k].y==1.);
}
fn cloudSize(k:u32) -> vec3f {
    let r=2.*broadening(k);
    return storm[k+2u].xyz*vec3f(r,1,r);
}
// Footprints span twice the lateral radii. Tower morphology depends on
// the authored parcel before its crown spreads. Thin layers keep their
// earlier turbulence exactly. Taller parcels use approximately equal noise
// periods in metres, clamped to stay within the fixed voxel budget.
fn riseFactor(k:u32) -> f32 {
    let radii=storm[k+2u].xyz;
    return smoothstep(.41,.9,.5*radii.y*inverseSqrt(max(.00000001,radii.x*radii.z)));
}
fn parcelRatio(k:u32) -> vec3f {
    let size=cloudSize(k);
    return clamp(size*inverseSqrt(max(.00000001,size.x*size.z)),vec3f(.55),vec3f(1.55));
}
// Rotate the dense core away from the lattice axes in feature space.
fn rollTower(p:vec3f,w:f32) -> vec3f {
    let turn=vec4f(-.28284271,.14142136,-.84852814,.42426407);
    let q=normalize(mix(vec4f(0.,0.,0.,1.),turn,w));
    return p+2.*cross(q.xyz,cross(q.xyz,p)+q.w*p);
}
fn cloudMin(k:u32) -> vec3f {return storm[k+1u].xyz-cloudSize(k)*vec3f(.5,0,.5);}

// Slab intersection in metres with a guard for axis-parallel sightlines.
fn interval(origin:vec3f,direction:vec3f,k:u32) -> vec2f {
    let lo=cloudMin(k)-origin;
    let safe=select(vec3f(.0000001),direction,abs(direction)>vec3f(.0000001));
    let a=lo/safe;
    let b=(lo+cloudSize(k))/safe;
    let mn=min(a,b);
    let mx=max(a,b);
    return vec2f(max(0.,max(mn.x,max(mn.y,mn.z))),min(mx.x,min(mx.y,mx.z)));
}
fn castShadow(point:vec3f) -> f32 {
    var remaining=1.;
    // oe:repeat 8 i
    if (cloudEnabled(i)) {
        let k=132u+i*6u;
        let span=interval(point,oe.sun.xyz,k);
        if (span.y>span.x && storm[k+4u].w>0.) {
            let step=(span.y-span.x)*.25;
            let start=(point+oe.sun.xyz*(span.x+.5*step)-cloudMin(k))/cloudSize(k);
            let dir=oe.sun.xyz*step/cloudSize(k);
            let integral=volume(stormLight3D,i,start).x+volume(stormLight3D,i,start+dir).x+
                volume(stormLight3D,i,start+2.*dir).x+volume(stormLight3D,i,start+3.*dir).x;
            let T=exp(-integral*storm[k+2u].w*step);
            remaining*=mix(1.,T,storm[k+4u].w);
        }
    }
    // oe:end
    return 1.-remaining;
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

// Bounds for the view integral are clipped to real, already rendered depth.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let size=viewport();
    if (any(gid.xy>=size)){return;}
    let uv=(vec2f(gid.xy)+.5)/vec2f(size);
    let px=vec2u(uv*oe.screen.xy);
    let depth=textureLoad(zbuffer,px,0);
    let distance=textureLoad(background,px,0).w;
    let solid=depth<1. && distance>0.;
    let far=min(60000.,select(60000.,distance,solid));
    let direction=oe_ray(uv);
    var entry=far;
    var exit=0.;
    var low=vec2f(far,0.);
    var high=vec2f(far,0.);
    // oe:repeat 8 i
    if (cloudEnabled(i)) {
        let pair=interval(oe.eye.xyz,direction,132u+i*6u);
        let limit=min(far,pair.y);
        if (pair.x<limit) {
            entry=min(entry,pair.x);
            exit=max(exit,limit);
            if (storm[132u+i*6u].w==1.) {
                low=vec2f(min(low.x,pair.x),max(low.y,limit));
            } else {
                high=vec2f(min(high.x,pair.x),max(high.y,limit));
            }
        }
    }
    // oe:end
    var mask=vec4f(0.);
    var shade=0.;
    if (solid) {
        let point=oe.eye.xyz+direction*far;
        mask=surfaceAt(point);
        shade=castShadow(point);
    }
    // Skip the empty gap between disjoint layers. Otherwise integrate
    // their union exactly once so overlapping densities remain additive.
    var spans=vec4f(entry,exit,0.,0.);
    if (low.y>low.x && high.y>high.x) {
        if (low.y<high.x){spans=vec4f(low,high);}
        if (high.y<low.x){spans=vec4f(high,low);}
    }
    textureStore(stormLayers,gid.xy,spans);
    textureStore(stormMask,gid.xy,mask);
    textureStore(stormPlan,gid.xy,vec4f(entry,exit,far,shade));
}
