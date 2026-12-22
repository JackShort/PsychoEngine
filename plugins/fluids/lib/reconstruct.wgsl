fn compact() -> bool {return (oe.ids.w & 6u)==4u;}
fn windowSize() -> vec2u {return select(vec2u(512,288),vec2u(256,144),compact());}
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b:u32) -> bool {return flow[b].x>0. && flow[b].z!=2. && flow[b+15u].x==0.;}
fn toPixel(i:vec3u) -> vec2u {return i.xy+64u*vec2u(i.z%8u,i.z/8u);}
fn volumeIndex(i:vec3u) -> u32 {return i.x+64u*(i.y+64u*i.z);}
fn rotate(q:vec4f,v:vec3f) -> vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn inverse(q:vec4f) -> vec4f {return vec4f(-q.xyz,q.w);}
fn world(b:u32,p:vec3f) -> vec3f {
    return flow[b+1u].xyz+rotate(flow[b+4u],p-flow[b+2u].xyz*.5);
}
fn localPoint(b:u32,p:vec3f) -> vec3f {
    return rotate(inverse(flow[b+4u]),p-flow[b+1u].xyz)+flow[b+2u].xyz*.5;
}

// Field kind 9. Inputs in world metres, angular acceleration in rad/s^2.
// Its gameplay counterpart lives in Layer::field.
fn fieldAcceleration(b:u32,p:vec3f) -> vec3f {
    let center=flow[b+10u];
    let scale=flow[b+11u];
    let axis=flow[b+12u];
    if (axis.w<.5){return vec3f(0.);}
    let r=p-center.xyz;
    let q=r/scale.xyz;
    let r2=dot(q,q);
    let gain=max(0.,1.-r2)/(1.+scale.w*r2);
    return cross(axis.xyz,r)*(center.w*gain);
}

fn hash3(x:vec3f) -> f32 {
    var p=fract(x*vec3f(.1031,.1030,.0973));
    p+=dot(p,p.yzx+33.33);
    return fract((p.x+p.y)*p.z);
}
fn noise(x:vec3f) -> f32 {
    let i=floor(x);
    let a=fract(x);
    let w=a*a*(3.-2.*a);
    let u=vec3f(1,0,0);
    let v=vec3f(0,1,0);
    let r=vec3f(0,0,1);
    return mix(mix(mix(hash3(i),hash3(i+u),w.x),mix(hash3(i+v),hash3(i+u+v),w.x),w.y),
               mix(mix(hash3(i+r),hash3(i+r+u),w.x),mix(hash3(i+r+v),hash3(i+r+u+v),w.x),w.y),w.z);
}
fn fractal(p:vec3f) -> f32 {return .61*noise(p)+.275*noise(p.zxy*2.14+7.)+.115*noise(p.yzx*4.98-3.);}

struct Sample {v:vec3f,d:f32,heat:f32,bed:f32,solid:f32}
fn gather(b:u32,u:vec3f) -> Sample {
    let count=vec3u(flow[b+3u].xyz);
    let p=clamp(u*vec3f(count)-.5,vec3f(0.),vec3f(count)-1.);
    let g=vec3u(p);
    let w=fract(p);
    var raw=vec4f(0.);
    var detail=vec4f(0.);
    // oe:repeat 8 j
    let corner=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let q=min(g+corner,count-1u);
    let weight=select(1.-w,w,corner>vec3u(0));
    let k=weight.x*weight.y*weight.z;
    if (k>.000001){
        let i=b+16u+2u*(q.x+count.x*(q.y+count.y*q.z));
        raw+=k*flow[i];
        let t=flow[i+1u];
        detail+=k*vec4f(t.xyz,min(1.,t.w));
    }
    // oe:end
    return Sample(raw.xyz,raw.w,detail.x,detail.z,detail.w);
}
fn vapor(b:u32,u:vec3f,size:vec3f,p:vec3f,time:f32) -> vec4f {
    let seed=flow[b+2u].w*.00001;
    let wind=rotate(inverse(flow[b+4u]),flow[b+9u].xyz);
    let sample0=gather(b,u);
    let travel=sample0.v+wind+rotate(inverse(flow[b+4u]),fieldAcceleration(b,world(b,p)))*.14;
    let drift=p-vec3f(wind.x*.31,.35,wind.z*.31)*time-travel*.135;
    let a=fractal(drift*2.+seed);
    let d=noise(drift.yzx*3.5+9.+a);
    let v=noise(drift.zxy*3.-seed-15.);
    let warp=vec3f(a,d,v)-.5;
    let point=u+warp*vec3f(.22,.057,.19);
    let cell=gather(b,point);
    let edge=min(u,1.-u);
    let rim=smoothstep(0.,.15,min(min(edge.x,edge.z),edge.y*1.3));
    let detail=fractal(6.7*drift+2.9*warp-.5*time);
    let density=cell.d*max(.04,2.47*detail-.19+(a-.5)*.9)*rim*(1.-smoothstep(.05,.6,sample0.solid));
    var heat=cell.heat*max(0.,1.+1.45*warp.x+.96*(detail-.5));
    var detailD=density;
    if (flow[b+12u].w>.5 && flow[b].y==1.){
        // Tangential streaks suspended in the advected density. Handedness
        // and phase derive from the same signed field that advects the gas.
        let r=(u.xy-.5)*size.xy;
        let speed=flow[b+10u].w;
        let theta=atan2(r.y,r.x)-.297*time*speed;
        let swirl=theta+(.61*a+2.76*length(r))*sign(speed);
        let line=pow(.5+.5*cos(5.*swirl),5.);
        heat*=.54+2.54*line;
        detailD*=.37+1.81*line;
    }else if(flow[b+6u].w>2.){
        // Turbulent mixing separates fine hot sheets from colder smoke.
        // Heat controls their support and emission. The breakup has no
        // influence on the committed heat and optical-depth queries.
        let rising=drift-vec3f(.014,.51,.03)*time;
        let flame=rising*vec3f(5.52,1.93,5.63)+warp*2.21;
        let cells=fractal(flame+.53*vec3f(a,d,v));
        let curl=noise(flame.yzx*1.92+1.62*warp.zyx);
        let mixture=.71*cells+.16*curl+.13*detail;
        let tongues=smoothstep(.404,.554,mixture+.08*cell.heat);
        let ribbons=1.-smoothstep(.018,.093,abs(mixture-.51));
        let oxygen=mix(1.,.67,smoothstep(.33,.83,cell.d));
        let flameZone=smoothstep(.026,.153,cell.heat);
        let reaction=(.18+.42*tongues+1.26*ribbons*oxygen)*flameZone;
        heat=pow(max(0.,cell.heat),.79)*reaction*(.61+.86*detail+.63*warp.x);
        detailD*=mix(1.46,.31+.22*tongues+.55*ribbons,flameZone);
    }
    return vec4f(min(detailD,128.),min(heat,32.),0.,min(1.,cell.solid));
}
fn front(b:u32,u:vec3f,p:vec3f,time:f32) -> vec4f {
    let cell=gather(b,u);
    let speed=length(cell.v);
    let uv=p.xz-.074*cell.v.xz;
    let phase=uv.x*13.7+uv.y*8.1-.1;
    let ripple=.45*sin(phase-2.*time)+.32*cos(32.*uv.y-7.*uv.x+time)+.23*sin(53.*uv.x-39.*uv.y-5.*time);
    let wave=ripple*min(.34*cell.d,.0013+.002*speed);
    let foam=smoothstep(.86,3.5,speed+.68*ripple);
    let wet=cell.d>.0004 && cell.solid<.56;
    let dist=p.y-(cell.bed+cell.d+wave);
    return vec4f(dist,foam,speed,select(0.,cell.d,wet));
}
fn liquid(b:u32,i:vec3u,u:vec3f,p:vec3f,time:f32) -> vec4f {
    let k=f32(atomicLoad(&kernels[volumeIndex(i)]))*(1./65536.);
    let fill=flow[b+8u].x;
    let point=flow[b+14u];
    let impact=distance(point.xz,p.xz);
    let energy=smoothstep(.2,2.6,point.w);
    let wave=(.011*energy*sin(impact*31.-16.*time)*exp(-1.75*impact)
        +.0014*sin(p.x*23.+p.z*6.-1.7*time)*cos(p.z*28.+1.3*time));
    let pool=select(.4,p.y-fill-wave,fill>.0005);
    let stream=.16*(.375-k);
    let sdf=min(pool,stream);
    let foam=(.5+.5*sin(53.*impact-24.*time))*energy*exp(-6.*impact);
    if (flow[b+13u].w>.5 && gather(b,u).solid>.52){return vec4f(.24,0.,0.,0.);}
    return vec4f(max(-3.,sdf),foam,k,fill);
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(global_invocation_id) i:vec3u){
    let b=i.z/64u*848u;
    if (!enabled(b)){return;}
    let u=(vec3f(i%64u)+.5)/64.;
    let size=flow[b+2u].xyz;
    let p=u*size;
    let t=flow[b+8u].w/60.;
    var result=vec4f(0.);
    if (flow[b].y<3.) {result=vapor(b,u,size,p,t);}
    else if (flow[b].y==3.) {result=front(b,u,p,t);}
    else {result=liquid(b,i,u,p,t);}
    textureStore(fields,toPixel(i),result);
}
