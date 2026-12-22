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

// Compact radial reconstruction. Q16 accumulation is independent of lane order.
// Two workgroups form the 8^3 support of one parcel. No scatter to other regions.
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u){
    let b=group.y*848u;
    if (!enabled(b) || flow[b].y<4. || group.x>=u32(flow[b+3u].w)){return;}
    let bead=flow[b+656u+group.x*2u];
    if (bead.w<=0.){return;}
    let dx=flow[b+2u].xyz/64.;
    let center=bead.xyz/dx;
    let pixel=vec3i(floor(center))-vec3i(4)+vec3i(local)+vec3i(0,0,i32(group.z)*4);
    if (any(pixel<vec3i(0)) || any(pixel>=vec3i(64))){return;}
    let delta=vec3f(pixel)+.5-center;
    let radius=pow(.2387324*bead.w,.33333333);
    let support=clamp(2.48*radius/dx,vec3f(2.35),vec3f(3.87));
    let u=delta/support;
    let k=max(0.,1.-dot(u,u));
    if (k>0.){
        let pos=vec3u(pixel)+vec3u(0,0,64u*group.y);
        atomicAdd(&kernels[volumeIndex(pos)],u32(round(65536.*k*k*k)));
    }
}
