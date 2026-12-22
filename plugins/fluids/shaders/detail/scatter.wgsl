// Add every particle's momentum and weight to the eight nearest faces of
// each axis in 16.16 fixed point, so the sum does not depend on the order.
fn deposit(g:Grid,x:vec3f,k:u32,speed:f32){
    let q=x-.5+.5*vec3f(f32(k==0u),f32(k==1u),f32(k==2u));
    let base=floor(q);
    let f=q-base;
    // oe:repeat 8 j
    let o=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let c=vec3i(base)+vec3i(o);
    if (holds(g,c)){
        let w3=select(1.-f,f,o>vec3u(0u));
        let w=w3.x*w3.y*w3.z;
        let i=7u*cellIndex(g,vec3u(c))+2u*k;
        atomicAdd(&cells[i],bitcast<u32>(i32(w*speed*65536.)));
        atomicAdd(&cells[i+1u],u32(w*65536.));
    }
    // oe:end
}
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(global_invocation_id) id:vec3u){
    let s=slotOf(id.x);
    if (!s.ok || ctl[96u*s.r].y>.5){return;}
    let a=bodies[2u*id.x];
    if (a.w<=0.){return;}
    let b=bodies[2u*id.x+1u];
    let g=gridOf(s.r);
    let x=clamp(a.xyz/g.d,vec3f(.001),vec3f(g.n)-.001);
    deposit(g,x,0u,clamp(b.x,-60.,60.));
    deposit(g,x,1u,clamp(b.y,-60.,60.));
    deposit(g,x,2u,clamp(b.z,-60.,60.));
    atomicAdd(&cells[7u*cellIndex(g,vec3u(x))+6u],65536u+u32(127.*saturate(b.w)));
}
