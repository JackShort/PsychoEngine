// Fire light inside the smoke. Every brick gathers from every hot brick with
// inverse-square falloff. The result is one small filtered texture.
var<workgroup> gathered:array<f32,256>;
@compute @workgroup_size(256,1,1)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    let s=siteOf(brick,vec3u(4u));
    var sum=0.;
    if (s.ok && s.g.kind==1u){
        let g=s.g;
        let m=g.n/8u;
        let size=8.*g.d;
        let k=vec3f(s.c/8u);
        let volume=size.x*size.y*size.z;
        let soft=.12*dot(size,size);
        let thickness=.5*spec[80u*g.r+13u].w;
        let own=bricks[4u*brick+3u].y;
        // oe:repeat 2 j
        let i=lane+256u*j;
        if (i<m.x*m.y*m.z){
            let o=vec3f(vec3u(i%m.x,(i/m.x)%m.y,i/(m.x*m.y)));
            let d=(o-k)*size;
            let from0=bricks[4u*(g.base+i)+3u];
            let r=length(d);
            // Smoke along the way absorbs. Both ends stand in for the path.
            sum+=from0.x*volume/(dot(d,d)+soft)*exp(-.5*thickness*r*(from0.y+own));
        }
        // oe:end
    }
    gathered[lane]=sum;
    workgroupBarrier();
    // oe:repeat 8 t
    let stride=1u<<t;
    if (lane%(2u*stride)==0u){gathered[lane]+=gathered[lane+stride];}
    workgroupBarrier();
    // oe:end
    if (lane!=0u || !s.ok){return;}
    let g=s.g;
    let k=s.c/8u;
    let m=g.n/8u;
    let columns=256u/m.x;
    let own=bricks[4u*brick+3u];
    textureStore(glowOut,vec2u((k.z%columns)*m.x+k.x,16u*g.r+(k.z/columns)*m.y+k.y),
        vec4f(gathered[0],own.y,own.z,own.w));
}
