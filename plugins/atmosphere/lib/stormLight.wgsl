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

// A shape depends on local coordinates, independent of translation. Reuse
// density and lighting across motion, zero deformation, camera cuts and views.
fn shapeKey(i:u32) -> vec4f {
    let k=132u+i*6u;
    return vec4f(storm[k].yz,storm[k+1u].w,storm[k+5u].x);
}
fn shapeClock(i:u32) -> vec4f {
    let k=132u+i*6u;
    return vec4f(storm[k+3u].xyz,storm[k+3u].w*storm[3].z);
}
fn sameShape(i:u32) -> bool {
    let b=i*5u;
    // Shape now consumes XYZ extent. The density in W is a lighting-only edit.
    return all(stormCache[b+2u].xyz==storm[134u+i*6u].xyz) &&
           stormCache[b+4u].x>0. && stormCache[b+4u].y==storm[135u+i*6u].w &&
           all(stormCache[b]==shapeKey(i)) && all(stormCache[b+1u]==shapeClock(i));
}
fn sameLight(i:u32) -> bool {
    let b=i*5u;
    // The atlas stores optical attenuation along the primary direction.
    // Camera-local intensity in sun.w belongs to the view integral.
    return sameShape(i) && all(stormCache[b+2u]==storm[134u+i*6u]) &&
           all(stormCache[b+3u].xyz==oe.sun.xyz);
}

// Short light-space cone quadrature, evaluated only at occupied voxels.
// The direct and sky paths remain separate until the view integral.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    if (!cloudEnabled(gid.z) || sameLight(gid.z)) {return;}
    let k=132u+6u*gid.z;
    let uvw=voxel(gid);
    let mat=textureLoad(stormShape3D,texel(gid),0);
    var incident=1.;
    var skylight=1.;
    if (mat.x>0.) {
        let size=cloudSize(k);
        let dir=oe.sun.xyz/size;
        let step=.052/max(.000001,length(dir));
        let delta=step*dir;
        let rho=mat.x*.4+
            volume(stormShape3D,gid.z,uvw+delta).x*1.2+
            volume(stormShape3D,gid.z,uvw+delta*2.55).x*1.86+
            volume(stormShape3D,gid.z,uvw+delta*5.08).x*3.1+
            volume(stormShape3D,gid.z,uvw+delta*9.15).x*4.6;
        // At high optical thickness a cone sees gaps between dense parcels.
        // Average unresolved path extinction for lighting only. The camera
        // integral and receiver shadows still use the full authored density.
        let sigma=storm[k+2u].w;
        let path=sigma*inverseSqrt(1.+sigma*sigma*9.);
        let tau=rho*step*path;
        // Broad lobe models light returning after multiple scattering events.
        incident=.74*exp(-tau)+.26*exp(-tau*.21);
        let overhead=mat.x*.38+volume(stormShape3D,gid.z,uvw+vec3f(0,.15,0)).x;
        let visibility=exp(-overhead*size.y*.44*path);
        skylight=.085+.36*uvw.y+.48*visibility+.075*mat.y;
        let rise=riseFactor(k);
        if (rise>0.) {
            // Limit the broad return from the deep core. The underside sees
            // less sky and the sun-facing turrets retain their bright rims.
            let forward=.89*exp(-tau*1.32)+.11*exp(-tau*.29);
            incident=mix(incident,forward,rise);
            skylight*=1.-rise*.43*(1.-uvw.y*visibility);
        }
    }
    textureStore(stormLight3D,texel(gid),vec4f(mat.x,incident,skylight,mat.w));
}
