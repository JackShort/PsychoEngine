// Predictor. A midpoint trace carries velocity and scalars to every cell.
// The fourth velocity lane keeps the vorticity magnitude for confinement.
fn seed(g:Grid,x:vec3f) -> array<vec4f,2> {
    let u=x/vec3f(g.n);
    let p=x*g.d;
    let rough=vec3f(noise(p*3.7+2.),noise(p.yzx*4.1+9.),noise(p.zxy*3.9+5.))-.5;
    let a=coarseAt(g.r,u+.09*rough);
    let grain=clamp(2.2*fractal(p*2.6+4.)-.35,0.,2.);
    let e=min(u,1.-u);
    let rim=smoothstep(0.,.08,min(e.x,min(e.y,e.z)));
    let hot=a.heat*(.55+.9*grain);
    return array(vec4f(a.v,0.),rim*vec4f(a.d*grain,hot,0.,0.));
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok || s.g.kind!=1u){return;}
    let g=s.g;
    let state=ctl[96u*g.r];
    let px=texelOf(g,s.c);
    let x=vec3f(s.c)+.5;
    if (state.y>.5){
        let start=seed(g,x);
        textureStore(vb,px,start[0]);
        textureStore(sb,px,start[1]);
        return;
    }
    let k=state.z/g.d;
    let v0=textureLoad(va,px,0).xyz;
    let v1=tap(va,g,x-.5*k*v0).xyz;
    let back=x-k*v1;
    let v=tap(va,g,back).xyz;
    var q=tap(sa,g,back);
    // Clean air enters through an open face.
    let size=vec3f(g.n);
    let lo=vec3<bool>((g.open&1u)!=0u,(g.open&4u)!=0u,(g.open&16u)!=0u);
    let hi=vec3<bool>((g.open&2u)!=0u,(g.open&8u)!=0u,(g.open&32u)!=0u);
    if (any((back<vec3f(0.))&lo) || any((back>size)&hi)){q=vec4f(0.);}
    let e=vec3i(1,0,0);
    let top=vec3i(g.n)-1;
    let c=vec3i(s.c);
    let dx=(textureLoad(va,texelOf(g,vec3u(min(c+e.xyy,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.xyy,vec3i(0)))),0).xyz)/(2.*g.d.x);
    let dy=(textureLoad(va,texelOf(g,vec3u(min(c+e.yxy,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.yxy,vec3i(0)))),0).xyz)/(2.*g.d.y);
    let dz=(textureLoad(va,texelOf(g,vec3u(min(c+e.yyx,top))),0).xyz-textureLoad(va,texelOf(g,vec3u(max(c-e.yyx,vec3i(0)))),0).xyz)/(2.*g.d.z);
    let curl=vec3f(dy.z-dz.y,dz.x-dx.z,dx.y-dy.x);
    textureStore(vb,px,vec4f(v,length(curl)));
    textureStore(sb,px,q);
}
