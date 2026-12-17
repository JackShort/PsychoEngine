struct Quad {@builtin(position) clip:vec4f}
@vertex fn vs_main(@builtin(vertex_index) i:u32) -> Quad {
    return Quad(vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0.,1.));
}
struct Layer {rgba:vec4f,range:f32}
fn upsample(layer:u32,uv:vec2f,stop:f32) -> Layer {
    let g=gatherFlow(layer,uv,stop);
    if (g.total==0.) {return Layer(vec4f(),60000.);}
    let b=layer*848u;
    let ray=oe_ray(uv);
    if (flow[b].y<3.) {
        let corrected=g.rgba.rgb+gasLight(b,layer,ray,max(.001,stop),g.scatter)/g.total;
        return Layer(vec4f(max(vec3f(),corrected),g.rgba.a),g.front);
    }
    var col=vec3f();
    let near=g.nearSum;
    let far=g.farSum;
    if (near.x>0.) {
        col+=near.x*liquidRadiance(layer,uv,ray,near.x/near.y,near.z/near.x);
    }
    if (far.x>0.) {
        col+=far.x*liquidRadiance(layer,uv,ray,far.x/far.y,far.z/far.x);
    }
    return Layer(vec4f(col/g.total,g.rgba.a),g.front);
}
fn over(src:vec4f,dst:vec3f) -> vec3f {return src.rgb+(1.-src.a)*dst;}
@fragment fn fs_main(q:Quad) -> @location(0) vec4f {
    let uv=q.clip.xy*oe.screen.zw;
    let bg=textureLoad(scene,vec2i(q.clip.xy),0);
    let stop=min(60000.,bg.w);
    let a=upsample(0u,uv,stop);
    let b=upsample(1u,uv,stop);
    let rgb=select(over(b.rgba,over(a.rgba,bg.rgb)),over(a.rgba,over(b.rgba,bg.rgb)),a.range<=b.range);
    return vec4f(rgb,bg.w);
}
