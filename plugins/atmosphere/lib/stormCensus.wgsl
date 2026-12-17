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

fn hash32(x:u32) -> u32 {
    var n=(x^(x>>16u))*0x7feb352du;
    n=(n^(n>>15u))*0x846ca68bu;
    return n^(n>>16u);
}
fn rand1(x:u32) -> f32 { return f32(hash32(x)>>8u)*(1./16777216.); }
fn rand3(x:u32) -> vec3f { return vec3f(rand1(x),rand1(x+3517u),rand1(x+7231u)); }
fn unit(angle:f32) -> vec2f { return vec2f(cos(angle),sin(angle)); }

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

// The same sort order, field masks, OBB/SDF boundaries and finite-core swirl
// as field.rs. Sampling is cosmetic. Only guest state controls gameplay.
struct WeatherCell {
    wind:vec3f, precip:vec3f, sizes:vec4f, speed:vec4f, response:vec3f, extinction:f32,
}
fn inward(k:u32,p:vec3f) -> f32 {
    let r=storm[k+2u].xyz;
    let delta=p-storm[k+1u].xyz;
    let d=localPoint(storm[k+3u],delta);
    let box=r-abs(d);
    var distance=min(box.x,min(box.y,box.z));
    let shape=storm[k].y;
    if (shape==2.) {distance=r.x-length(delta);}
    if (shape==3.) {distance=(1.-length(d/r))*min(r.x,min(r.y,r.z));}
    if (distance<0.) {return 0.;}
    let f=storm[k+1u].w;
    if (f<=0.) {return 1.;}
    return smoothstep(0.,f,distance);
}
fn radialField(k:u32,p:vec3f,params:vec4f) -> vec3f {
    let axis=storm[k+7u].xyz;
    let delta=p-storm[k+1u].xyz;
    let v=delta-axis*dot(delta,axis);
    let r=length(v);
    if (r<.00001 || r>=params.w) {return vec3f(0.);}
    let u=r/params.w;
    let f=(1.-smoothstep(0.,1.,u))*smoothstep(0.,1.,20.*u)/((1.+storm[k+7u].w*u)*r);
    return (v*params.y+cross(axis,v)*params.z)*f;
}
fn velocityField(k:u32,p:vec3f) -> vec3f {
    return radialField(k,p,storm[k+6u]);
}
fn wave3(x:vec3f) -> vec3f {
    return 2.*smoothstep(vec3f(0),vec3f(1),abs(2.*fract(x)-1.))-1.;
}
fn fieldAt(p:vec3f) -> WeatherCell {
    var cell:WeatherCell;
    cell.precip=storm[20].xyz;
    cell.sizes=storm[22];
    cell.speed=storm[23];
    cell.response=storm[24].xyz;
    cell.extinction=storm[21].y;
    var mean=storm[16];
    var gust=storm[17];
    var span=storm[18].x;
    var seed=select(storm[1].w,storm[14].w,(u32(storm[12].z)&1536u)!=0u);
    var flow=velocityField(12u,p);
    // oe:repeat 8 i
    if (i<u32(storm[2].x)) {
        let k=25u+i*13u;
        let a=inward(k,p);
        if (a>0.) {
            let m=u32(storm[k].z);
            let bit=vec3f(select(vec3f(0.),vec3f(a),(vec3u(m)&vec3u(16u,32u,256u))!=vec3u(0u)));
            cell.precip=mix(cell.precip,storm[k+8u].xyz,bit);
            if ((m&2u)!=0u) {cell.extinction=mix(cell.extinction,storm[k+9u].y,a);}
            let weights=vec4f(vec3f(select(0.,a,(m&4u)!=0u)),select(0.,a,(m&4096u)!=0u));
            mean=mix(mean,storm[k+4u],weights);
            let rates=vec4f(vec3f(select(0.,a,(m&512u)!=0u)),select(0.,a,(m&1024u)!=0u));
            gust=mix(gust,storm[k+5u],rates);
            if ((m&2048u)!=0u) {span=mix(span,storm[k+6u].x,a);}
            if ((m&1536u)!=0u) {seed=mix(seed,storm[k+2u].w,a);}
            flow+=a*velocityField(k,p);
            if (storm[k+12u].w>.5) {
                cell.sizes=mix(cell.sizes,storm[k+10u],a);
                cell.speed=mix(cell.speed,storm[k+11u],a);
                cell.response=mix(cell.response,storm[k+12u].xyz,a);
            }
        }
    }
    // oe:end
    let phase=storm[3].z/max(.0001,mean.w)+seed/16777216.;
    let q=p/max(.0001,span);
    let k=phase*vec3f(1.5,1.81,2.12);
    let wobble=.65*wave3(q+.4*q.yzx+k)+.35*wave3(1.7*q.zxy-.8*q.yzx-1.3*k);
    cell.wind=mean.xyz+flow+gust.xyz*wave3(vec3f(phase))+gust.w*wobble;
    return cell;
}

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

// Reset only immediately before this frame's particle dispatch. All readbacks
// therefore describe a single presented sample, including offline frames.
@compute @workgroup_size(32,1,1)
fn cs_main(@builtin(local_invocation_index) i:u32) {
    var count=0u;
    if (i==11u) {
        // oe:repeat 8 j
        if (cloudEnabled(j)){count|=1u<<u32(storm[132u+j*6u].w);}
        // oe:end
    }
    atomicStore(&stormStats[i],countOneBits(count));
    if (i>=8u){return;}
    let c=5u*i;
    let valid=cloudEnabled(i);
    let updated=valid && !sameShape(i);
    let relit=valid && !sameLight(i);
    stormCache[c]=shapeKey(i);
    stormCache[c+1u]=shapeClock(i);
    stormCache[c+2u]=storm[134u+6u*i];
    stormCache[c+3u]=oe.sun;
    stormCache[c+4u]=vec4f(select(0.,1.,valid),storm[135u+6u*i].w,
                           select(0.,1.,updated),select(0.,1.,relit));
    let b=4u*i;
    var site=vec4f(0.);
    var mask=vec4f(0.);
    var precip=vec4f(0.);
    var air=vec4f(0.);
    if (i<u32(storm[2].z)) {
        site=storm[180u+b];
        mask=surfaceAt(site.xyz);
        let cell=fieldAt(site.xyz);
        precip=vec4f(castShadow(site.xyz),cell.precip*(1.-mask.w));
        air=vec4f(cell.wind,cell.extinction);
    }
    stormReceivers[b]=site;
    stormReceivers[b+1u]=mask;
    stormReceivers[b+2u]=precip;
    stormReceivers[b+3u]=air;
}
