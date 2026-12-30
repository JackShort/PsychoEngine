// Portable UI on the final game surface. Positions and clips are logical.
// Scene depth samples use unscaled display coordinates for dynamic resolution.
struct Draw {
    rect: vec4f, x: vec4f, y: vec4f, clip: vec4f, sprite: vec4f,
    fill: vec4f, edge: vec4f, shape: vec4f
}
@group(0) @binding(0) var<storage, read> draws: array<Draw>;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var linearClamp: sampler;
struct Display {
    inverseSize: vec2f, srgb: f32, planar: f32,
    sceneDepthOffset: vec2f, panelShift: f32, padding: f32,
}
@group(0) @binding(3) var<uniform> screen: Display;
@group(0) @binding(4) var depthBuffer: texture_depth_2d;
// How much of each texel a letter covers.
@group(0) @binding(5) var glyphs: texture_2d_array<f32>;
struct Vary {
    @builtin(position) pos: vec4f,
    @location(0) coord: vec2f,
    @location(1) logical: vec2f,
    @location(2) @interpolate(flat) id:u32
}
@vertex fn uiVertex(@builtin(vertex_index) i:u32,@builtin(instance_index) k:u32)->Vary{
    return screenVertex(i,k);
}
fn screenVertex(i:u32,k:u32)->Vary{
    let p=array<vec2f,6>(vec2f(0,0),vec2f(0,1),vec2f(1,0),vec2f(1,0),vec2f(0,1),vec2f(1,1))[i];
    let d=draws[k];
    let local=vec3f(d.rect.xy+d.rect.zw*p,1);
    let xy=vec2f(dot(local,d.x.xyz),dot(local,d.y.xyz));
    let ndc=xy*screen.inverseSize*vec2f(2,-2)+vec2f(-1,1);
    return Vary(vec4f(ndc,0,1),p,xy,k);
}
@fragment fn uiFragment(p:Vary)->@location(0) vec4f{
    return screenFragment(p);
}
fn screenFragment(p:Vary)->vec4f{
    let d=draws[p.id];
    let visible=p.logical-d.clip.xy;
    if(any(visible<vec2f(0))||any(visible>=d.clip.zw)){discard;}
    if(d.x.w>=0. && screen.planar<.5){
        let dims=vec2i(textureDimensions(depthBuffer));
        let coord=clamp(vec2i((p.logical*screen.inverseSize+screen.sceneDepthOffset)*vec2f(dims)),vec2i(0),dims-1);
        // Reverse-Z places the nearer fragment at the larger depth.
        // Match the tolerance used by world-space UI panels.
        let z=textureLoad(depthBuffer,coord,0);
        if(d.x.w<z-max(.000001,.002*z)){discard;}
    }
    return paintElement(p,d);
}
fn paintElement(p:Vary,d:Draw)->vec4f{
    var c=d.fill;
    var kind=d.shape.z;
    if(d.shape.w>0.5){
        // A gradient samples no image. That slot holds the positions of its
        // two colors, twelve bits each.
        kind=0.;
        let start=floor(d.shape.z/4096.);
        let stops=vec2f(start,d.shape.z-start*4096.)/4095.;
        let angle=radians(d.shape.w-1.);
        let v=vec2f(sin(angle),-cos(angle))*d.rect.zw;
        let along=.5+dot(v,p.coord-.5)/max(.0001,abs(v.x)+abs(v.y));
        let t=clamp((along-stops.x)/max(.0001,stops.y-stops.x),0.,1.);
        let a=mix(c.a,d.sprite.a,t);
        c=vec4f(mix(c.rgb*c.a,d.sprite.rgb*d.sprite.a,t)/max(a,.0001),a);
    }
    if(kind>3.5){
        let uv=d.sprite.xy+p.coord*d.sprite.zw;
        let page=i32(-d.shape.w);
        if(kind>4.5){
            let size=vec2f(textureDimensions(glyphs));
            let first=d.sprite.xy*size;
            c.a*=textureLoad(glyphs,vec2i(clamp(uv*size,first+.5,first+d.sprite.zw*size-.5)),page,0).r;
        }
        else{c.a*=textureSampleLevel(glyphs,linearClamp,uv,page,0.).r;}
        // The border of a filtered letter fades like the one of an image.
        kind=select(1.,3.,kind>4.5);
    }else if(kind>1.5){
        // Clamp to the selected sprite, not the full texture. Frames can
        // touch on the source sheet without bleeding into each other.
        let edge=d.sprite.xy+d.sprite.zw;
        let texels=vec2f(textureDimensions(atlas));
        let halfTexel=.5/texels;
        let uv=clamp(d.sprite.xy+p.coord*d.sprite.zw,min(d.sprite.xy,edge)+halfTexel,max(d.sprite.xy,edge)-halfTexel);
        if(kind>2.5){c*=textureLoad(atlas,vec2i(uv*texels),0);}
        else{c*=textureSampleLevel(atlas,linearClamp,uv,0.);}
    }else if(kind>0.5){c*=textureSampleLevel(atlas,linearClamp,d.sprite.xy+p.coord*d.sprite.zw,0.);}
    let half=d.rect.zw*.5;
    let radius=min(d.shape.x,min(half.x,half.y));
    let q=abs((p.coord-.5)*d.rect.zw)-half+radius;
    let signedDistance=length(max(q,vec2f(0.)))+min(max(q.x,q.y),0.)-radius;
    let aa=max(1./d.y.w,.25);
    if(d.shape.y>0.){
        c=mix(c,d.edge,smoothstep(-d.shape.y-aa*.5,-d.shape.y+aa*.5,signedDistance));
    }
    let alpha=select(c.a*(1.-smoothstep(-aa*.5,aa*.5,signedDistance)),c.a,kind<0.||kind>1.5);
    if(screen.srgb>0.){c=vec4f(select(c.rgb/12.92,pow((c.rgb+.055)/1.055,vec3f(2.4)),c.rgb>vec3f(.04045))*screen.srgb,c.a);}
    return vec4f(c.rgb,alpha);
}
