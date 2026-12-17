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
