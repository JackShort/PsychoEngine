
// Finite water fields. gpu.rs builds these coefficients for both samplers.
@group(0) @binding(27) var<storage,read> hydro_records:array<vec4f,256>;

struct HydroHit {
    kind:u32,
    distance:f32,
    position:vec3f,
    normal:vec3f,
    velocity:vec3f,
    edge:f32,
    foam:f32,
    wake:f32,
    variance:f32,
    coherence:f32,
}
struct HydroShape {
    height:f32,
    gradient:vec2f,
    rate:f32,
    crest:f32,
    edge:f32,
}

fn hydro_enabled()->bool{return hydro_records[1].x>0.5;}
fn hydro_underwater()->f32{return hydro_records[1].y;}

fn hydro_clipped(p:vec3f)->bool{
    let end=188u+3u*u32(hydro_records[0].z);
    for(var k=188u;k<end;k+=3u){
        let v=p-hydro_records[k].xyz;
        let q=hydro_records[k+2u];
        let t=2.*cross(q.xyz,v);
        let local=v+q.w*t+cross(q.xyz,t);
        if all(abs(local)<=hydro_records[k+1u].xyz){return true;}
    }
    return false;
}

fn hydro_wake(xz:vec2f,body:f32)->f32{
    let end=224u+2u*u32(hydro_records[0].w);
    var result=0.;
    for(var k=224u;k<end;k+=2u){
        let w=hydro_records[k+1u];
        if w.w!=body{continue;}
        let data=hydro_records[k];
        let rel=xz-data.xy;
        let along=-dot(rel,data.zw);
        if along< -w.x||along>w.y{continue;}
        let side=abs(dot(rel,vec2f(-data.w,data.z)));
        let trail=max(0.,along);
        let edge=abs(side-(w.x*.65+trail*.32));
        let arm=1.-smoothstep(0.,.14+w.x*.32+trail*.055,edge);
        let froth=1.-smoothstep(0.,w.x*1.25+trail*.13,side);
        let fade=smoothstep(-w.x,0.,along)*(1.-smoothstep(0.,w.y,trail));
        result=max(result,min(1.,arm+froth*.48)*fade*w.z);
    }
    return result;
}

// A world-space wave phase K·p seen through one pixel changes by
// dot(K - N*dot(K,ray)/dot(N,ray), dRay)*t on the local mean sheet.
// Approximate a separable tent filter by a Gaussian with the same second
// moment (1/6 pixel²). Keep unresolved slope variance for the specular lobe.
// Per-patch validation allows four harmonics. Evaluate weights once so every
// iteration of the ray solver uses the same height field and differential.
struct HydroBand {
    gain:vec4f,
    variance:f32,
    resolved:f32,
    spread:f32,
}
fn hydro_band(header:vec4f,slope:vec2f,ray:vec3f,signed_cos:f32,pixel:f32)->HydroBand{
    let normal=vec3f(-slope.x,1.,-slope.y);
    let incidence=select(signed_cos,select(-1e-6,1e-6,signed_cos>=0.),abs(signed_cos)<1e-6);
    let projection=normal/incidence;
    var band=HydroBand(vec4f(1.),0.,0.,0.);
    let start=124u+2u*u32(header.y);
    for(var j=0u;j<u32(header.z);j++){
        let w=hydro_records[start+2u*j];
        let wave=vec3f(w.x,0.,w.y);
        let k=(wave-projection*dot(wave,ray))*pixel;
        let gain=exp(-dot(k,k)*(1./12.));
        band.gain[j]=gain;
        let power=.5*w.z*w.z*dot(w.xy,w.xy);
        band.variance+=(1.-gain*gain)*power;
        // A plane wave stays sharp along its entire crest. On open ocean
        // approximate short-crested directional spread over the long pixel
        // axis. Transfer only shading slopes to roughness. Shape, velocity
        // and the geometric normal keep the anisotropic filter above.
        if header.x==1.{
            let phase=length(w.xy)*abs(pixel/incidence);
            let visible=gain*gain*power;
            band.resolved+=visible;
            band.spread+=visible*smoothstep(.045,.275,phase);
        }
    }
    return band;
}

// Differential of the same height field used by Archimedes and flow drag.
fn hydro_profile(q:vec2f,header:vec4f,span:vec4f,params:vec4f,gain:vec4f)->HydroShape{
    let v=q-span.xy;
    var result:HydroShape;
    result.height=params.x;
    result.edge=1e6;
    if header.x==2.{
        let local=vec2f(dot(v,params.zw),dot(v,vec2f(-params.w,params.z)))/span.zw;
        let r=length(local);
        result.edge=select((1.-r)*length(v)/max(r,1e-6),min(span.z,span.w),r<=1e-6);
    }
    if header.x==3.{
        let u=dot(v,span.zw)*params.w;
        let x=clamp(u,0.,1.);
        result.edge=params.z-length(v-x*span.zw);
        // Round internal joints, trim the source and mouth to their endpoints.
        let ends=u32(header.w)>>5u;
        if (ends&1u)!=0u{ result.edge=min(result.edge,u*length(span.zw)); }
        if (ends&2u)!=0u{ result.edge=min(result.edge,(1.-u)*length(span.zw)); }
        result.height+=params.y*x;
        if u>=0.&&u<=1.{result.gradient=span.zw*(params.y*params.w);}
    }
    let start=124u+2u*u32(header.y);
    let end=start+2u*u32(header.z);
    let mean=result.height;
    for(var k=start;k<end;k+=2u){
        let w=hydro_records[k];
        let a=dot(q,w.xy)+(w.w*f.eye.w+hydro_records[k+1u].x);
        let amplitude=w.z*gain[(k-start)/2u];
        let term=amplitude*cos(a);
        result.height+=amplitude*sin(a);
        result.gradient+=w.xy*term;
        result.rate+=term*w.w;
    }
    result.crest=result.height-mean;
    return result;
}

// Particle emission tests a point, without pixel averaging.
fn hydro_shape(q:vec2f,header:vec4f,span:vec4f,params:vec4f)->HydroShape{
    return hydro_profile(q,header,span,params,vec4f(1.));
}

// Opaque hits bound every trace. Intersect the mean sheet first, then
// refine its displacement using the analytic differential. A bounded
// bracket search handles rays tangent to the crest or rounded river end.
fn hydro_trace_filtered(origin:vec3f,ray:vec3f,limit:f32,pixel_angle:f32)->HydroHit{
    return hydro_trace_window(origin,ray,limit,pixel_angle,0.);
}
// Clip the candidate interval without moving the eye. All hit distances,
// projected footprints and wave frequency filtering retain the real origin.
fn hydro_trace_window(origin:vec3f,ray:vec3f,limit:f32,pixel_angle:f32,first:f32)->HydroHit{
    var hit:HydroHit;
    hit.distance=limit;
    let inv=1./select(ray,vec3f(1e-9),abs(ray)<vec3f(1e-9));
    let end=4u+5u*u32(hydro_records[0].x);
    for(var k=4u;k<end;k+=5u){
        let header=hydro_records[k];
        let span=hydro_records[k+1u];
        let params=hydro_records[k+2u];
        let flow=hydro_records[k+3u];
        let footprint=hydro_records[k+4u];
        let low=params.x+min(0.,params.y)-flow.w;
        let high=params.x+max(0.,params.y)+flow.w;
        let a=(vec3f(footprint.x,low,footprint.y)-origin)*inv;
        let b=(vec3f(footprint.z,high,footprint.w)-origin)*inv;
        let l=min(a,b);
        let h=max(a,b);
        let nearT=max(max(.0005,first),max(l.x,max(l.y,l.z))-.001);
        let farT=min(hit.distance,min(h.x,min(h.y,h.z))+.001);
        if nearT>farT{continue;}

        if header.x==4.{
            let n=normalize(vec3f(-span.w,0.,span.z));
            let side=dot(ray,n);
            if abs(side)<1e-6{continue;}
            let t=dot(span.xy-origin.xz,n.xz)/side;
            if t<nearT||t>farT||t>=hit.distance{continue;}
            let p=origin+ray*t;
            let u=dot(p.xz-span.xy,span.zw)*params.w;
            if u<0.||u>1.||p.y<low||p.y>high||hydro_clipped(p){continue;}
            let nFace=select(n,-n,side>0.);
            let edge=min(u,1.-u)*length(span.zw);
            let foam=.35+.65*(1.-smoothstep(0.,1.,p.y-low));
            hit=HydroHit(4u,t,p,nFace,flow.xyz,edge,foam,0.,0.,1.);
            continue;
        }

        var slope=vec2f(0.);
        if header.x==3.{slope=span.zw*(params.y*params.w);}
        let projected=ray.y-dot(slope,ray.xz);
        var t=(nearT+farT)*.5;
        if abs(projected)>1e-6{
            t=clamp((params.x+dot(slope,origin.xz-span.xy)-origin.y)/projected,nearT,farT);
        }
        let band=hydro_band(header,slope,ray,projected,pixel_angle*t);
        var p=origin+ray*t;
        var shape=hydro_profile(p.xz,header,span,params,band.gain);
        if header.z>0.||header.x==3.{
            for(var j=0;j<5;j++){
                let gap=p.y-shape.height;
                let derivative=ray.y-dot(shape.gradient,ray.xz);
                if abs(gap)<.0003||abs(derivative)<.00001{break;}
                let next=clamp(t-gap/derivative,nearT,farT);
                if abs(next-t)<.00001{break;}
                t=next;
                p=origin+ray*t;
                shape=hydro_profile(p.xz,header,span,params,band.gain);
            }
            if abs(p.y-shape.height)>.002{
                var lT=nearT;
                var left=origin+ray*lT;
                var startGap=left.y-hydro_profile(left.xz,header,span,params,band.gain).height;
                for(var j=1;j<=8;j++){
                    var rT=mix(nearT,farT,f32(j)*.125);
                    let right=origin+ray*rT;
                    var endGap=right.y-hydro_profile(right.xz,header,span,params,band.gain).height;
                    if startGap*endGap<=0.{
                        for(var n=0;n<9;n++){
                            let ratio=clamp(abs(startGap)/max(1e-9,abs(startGap)+abs(endGap)),.125,.875);
                            t=mix(lT,rT,ratio);
                            p=origin+ray*t;
                            shape=hydro_profile(p.xz,header,span,params,band.gain);
                            let gap=p.y-shape.height;
                            if abs(gap)<.0003{break;}
                            if gap*startGap>0.{lT=t;startGap=gap;}else{rT=t;endGap=gap;}
                        }
                        break;
                    }
                    lT=rT;startGap=endGap;
                }
            }
        }
        if t>=hit.distance||abs(p.y-shape.height)>.002||shape.edge<0.||hydro_clipped(p){continue;}
        let n=normalize(vec3f(-shape.gradient.x,1.,-shape.gradient.y));
        let velocity=flow.xyz+vec3f(0.,shape.rate+dot(flow.xz,shape.gradient),0.);
        let crest=smoothstep(.55,1.,shape.crest/max(flow.w,.001));
        let wake=hydro_wake(p.xz,f32(u32(header.w)&31u));
        let foam=max(wake,min(1.,(1.-smoothstep(0.,.85,shape.edge))*.7+crest*.3));
        let coherence=sqrt(clamp(1.-band.spread/max(1e-12,band.resolved),0.,1.));
        hit=HydroHit(u32(header.x),t,p,n,velocity,shape.edge,foam,wake,
            band.variance+band.spread,coherence);
    }
    return hit;
}

// The query entry point is independent of camera settings and pixel scale.
fn hydro_trace(origin:vec3f,ray:vec3f,limit:f32)->HydroHit{
    return hydro_trace_filtered(origin,ray,limit,0.);
}

