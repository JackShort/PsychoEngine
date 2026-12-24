
// A surface consumes one tail record in the same storage buffer. Its three
// columns transform logical panel coordinates directly to WebGPU clip space.
@vertex fn surfaceVertex(@builtin(vertex_index) i:u32,@builtin(instance_index) k:u32)->Vary{
    let d=draws[k];
    if(d.x.w > -1.5){return screenVertex(i,k);}
    let record=draws[u32(-d.x.w-2.-screen.panelShift)];
    let p=array<vec2f,6>(vec2f(0,0),vec2f(0,1),vec2f(1,0),vec2f(1,0),vec2f(0,1),vec2f(1,1))[i];
    let local=vec3f(d.rect.xy+d.rect.zw*p,1);
    let xy=vec2f(dot(local,d.x.xyz),dot(local,d.y.xyz));
    let clip=record.rect*xy.x+record.x*xy.y+record.y;
    return Vary(clip,p,xy,k);
}
@fragment fn surfaceFragment(p:Vary)->@location(0) vec4f{
    let d=draws[p.id];
    if(d.x.w > -1.5){return screenFragment(p);}
    let record=draws[u32(-d.x.w-2.-screen.panelShift)];
    let visible=p.logical-d.clip.xy;
    if(any(visible<vec2f(0))||any(visible>=d.clip.zw)){discard;}
    let clip=record.rect*p.logical.x+record.x*p.logical.y+record.y;
    let uv=(clip.xy/clip.w)*vec2f(.5,-.5)+vec2f(.5);
    let outer=uv/screen.inverseSize-record.clip.xy;
    if(any(outer<vec2f(0))||any(outer>=record.clip.zw)){discard;}
    if(record.sprite.x>.5){
        let dims=vec2i(textureDimensions(depthBuffer));
        let coord=clamp(vec2i((uv+screen.sceneDepthOffset)*vec2f(dims)),vec2i(0),dims-1);
        let z=textureLoad(depthBuffer,coord,0);
        if(p.pos.z<z-max(.000001,.002*z)){discard;}
    }
    return paintElement(p,d);
}
