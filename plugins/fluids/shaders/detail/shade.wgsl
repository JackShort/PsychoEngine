// March the medium away from the sun and record a Beer shadow map.
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
    let r=id.x/256u;
    let g=gridOf(r);
    if (g.kind==0u || oe.sun.y<.005){return;}
    let b=80u*r;
    let f=sunFrame(r);
    let uv=(vec2f(vec2u(id.x%256u,id.y))+.5)/256.;
    let start=f.c+f.radius*((2.*uv.x-1.)*f.u+(2.*uv.y-1.)*f.v+oe.sun.xyz);
    let q=spec[b+2u];
    let undo=vec4f(-q.xyz,q.w);
    let eye=turn(undo,start-f.c)+.5*spec[b+3u].xyz;
    let ray=turn(undo,-oe.sun.xyz);
    let inv=1./select(ray,vec3f(1e-6),abs(ray)<vec3f(1e-6));
    let a=-eye*inv;
    let z=(spec[b+3u].xyz-eye)*inv;
    let lo=min(a,z);
    let hi=max(a,z);
    let near=max(max(lo.x,lo.y),max(0.,lo.z));
    let span=min(hi.x,min(hi.y,hi.z))-near;
    var front=1e4;
    var back=0.;
    var tau=0.;
    if (span>0.){
        let step=span/64.;
        let sigma=spec[b+13u].w;
        // oe:repeat 64 i
        let t=near+(f32(i)+.5)*step;
        let x=(eye+t*ray)/g.d;
        let e=thick(g,x)*sigma*step;
        if (e>.0004){
            front=min(front,t-.5*step);
            back=t+.5*step;
            tau+=e;
        }
        // oe:end
    }
    var out=vec4f(2.*f.radius,0.,0.,2.*f.radius);
    if (tau>0.){out=vec4f(front,tau/max(1e-3,back-front),min(tau,200.),back);}
    textureStore(sunmapOut,id.xy,out);
}
