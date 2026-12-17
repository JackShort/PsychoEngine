fn liquidNormal(layer:u32,u:vec3f,size:vec3f,ray:vec3f) -> vec3f {
    let h=.74/64.;
    let x=vec3f(h,0,0);
    let y=vec3f(0,h,0);
    let z=vec3f(0,0,h);
    let grad=vec3f(
        atlas(lit,layer,u+x).x-atlas(lit,layer,u-x).x,
        atlas(lit,layer,u+y).x-atlas(lit,layer,u-y).x,
        atlas(lit,layer,u+z).x-atlas(lit,layer,u-z).x
    )/size;
    let n=rotate(flow[848u*layer+4u],grad);
    return select(-ray,normalize(n),dot(n,n)>1e-10);
}

fn interfaceNormal(layer:u32,ray:vec3f,point:vec3f,sample0:vec4f) -> vec3f {
    let b=layer*848u;
    let p=localPoint(b,point);
    let size=flow[b+2u].xyz;
    let u=p/size;
    let absorption=flow[b+6u];
    var n=liquidNormal(layer,u,size,ray);
    let time=flow[b+8u].w/60.;
    let waves=vec3f(sin(76.*p.z-46.*p.x+4.*time),0.,cos(69.*p.x+42.*p.z+2.5*time));
    n=normalize(n+.011*waves);
    if (flow[b].y>=4. && absorption.w<.05){
        // Small ripples in the free jet. Keep the pool normal intact and
        // use the local splat support as the envelope of the disturbance.
        let exposed=smoothstep(.018,.11,p.y-flow[b+8u].x)*smoothstep(.14,.39,sample0.z);
        let radius=vec3f(73.,43.,71.)*p;
        let wavelet=sin(radius.yzx+radius.zxy*.53-time*vec3f(2.7,7.3,5.1)
                      +.82*sin(radius*1.52+time*4.9));
        n=normalize(n+.086*exposed*rotate(flow[b+4u],wavelet));
    }
    if (dot(n,ray)>0.){n=-n;}
    return n;
}
