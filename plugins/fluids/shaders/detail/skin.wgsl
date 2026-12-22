// Two binomial blurs turn the splatted density into a smooth surface field.
// A texel packs four Z slices. The first pass flattens the interior, so the
// half level sits on the liquid's edge. The second clears the accumulator.
var<workgroup> A:array<f32,1728>;
var<workgroup> B:array<f32,1728>;
fn at(c:vec3u) -> u32 {return c.x+12u*(c.y+12u*c.z);}
fn fineIndex(g:Grid,c:vec3u) -> u32 {
    let n=2u*g.n;
    return 4096u*g.base+c.x+n.x*(c.y+n.y*c.z);
}
fn sheetTexel(g:Grid,c:vec3u) -> vec2u {
    let k=c.z/4u;
    return c.xy+vec2u((k%g.columns)*2u*g.n.x,g.row+(k/g.columns)*2u*g.n.y);
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
    let part=id.x+64u*id.y;
    let s=siteOf(part/8u,vec3u(0u));
    if (!s.ok || s.g.kind!=2u){return;}
    let g=s.g;
    let o=part%8u;
    let corner=2u*s.c+8u*vec3u(o&1u,(o>>1u)&1u,o>>2u);
    let n=vec3i(2u*g.n);
    let second=oe_params.x==1u;
    // oe:repeat 7 j
    let i=lane+256u*j;
    if (i<1728u){
        let h=vec3u(i%12u,(i/12u)%12u,i/144u);
        // Mirror at the walls, or a full tank would sag along its sides.
        var c=vec3i(corner)+vec3i(h)-2;
        c=select(c,-1-c,c<vec3i(0));
        c=select(c,2*n-1-c,c>=n);
        let q=vec3u(clamp(c,vec3i(0),n-1));
        if (second){A[i]=textureLoad(sheet,sheetTexel(g,q),0)[q.z&3u];}
        else{
            let k=fineIndex(g,q);
            A[i]=f32((atomicLoad(&fine[k>>1u])>>(16u*(k&1u)))&65535u)*(1./256.);
        }
    }
    // oe:end
    workgroupBarrier();
    // oe:repeat 7 j
    let i=lane+256u*j;
    if (i<1728u){
        let x=i%12u;
        if (x>1u && x<10u){B[i]=.0625*(A[i-2u]+A[i+2u])+.25*(A[i-1u]+A[i+1u])+.375*A[i];}
    }
    // oe:end
    workgroupBarrier();
    // oe:repeat 7 j
    let i=lane+256u*j;
    if (i<1728u){
        let y=(i/12u)%12u;
        if (y>1u && y<10u){A[i]=.0625*(B[i-24u]+B[i+24u])+.25*(B[i-12u]+B[i+12u])+.375*B[i];}
    }
    // oe:end
    workgroupBarrier();
    if (l.z<2u){
        var out=vec4f(0.);
        // oe:repeat 4 k
        let i=at(vec3u(l.xy+2u,2u+4u*l.z+k));
        out[k]=.0625*(A[i-288u]+A[i+288u])+.25*(A[i-144u]+A[i+144u])+.375*A[i];
        // oe:end
        if (!second){out=min(out*1.05,vec4f(1.));}
        textureStore(sheetOut,sheetTexel(g,corner+vec3u(l.xy,4u*l.z)),out);
    }
    if (second){
        let k=fineIndex(g,corner+vec3u(l.x&6u,l.y,l.z+select(0u,4u,(l.x&1u)==1u)));
        atomicStore(&fine[k>>1u],0u);
    }
}
