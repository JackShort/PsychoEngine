// Camera-space strokes are expanded to quads for a constant pixel width.
// The original depth texture supplies hidden-line fading without moving or
// writing the scene camera, depth buffer or any simulation object.
struct DiagnosticLine{a:vec4f,b:vec4f,color:vec4f}
@group(0) @binding(1) var<storage,read> strokes:array<DiagnosticLine>;
@group(0) @binding(2) var observed:texture_depth_2d;
struct StrokePoint{
    @builtin(position) p:vec4f,
    @location(0) local:vec2f,
    @location(1) @interpolate(flat) size:vec2f,
    @location(2) @interpolate(flat) color:vec4f,
}
@vertex fn diagnostic_stroke(@builtin(vertex_index) vertex:u32,@builtin(instance_index) index:u32)->StrokePoint{
    let line=strokes[index];
    var a=f.clip*vec4f(line.a.xyz,1.);
    var b=f.clip*vec4f(line.b.xyz,1.);
    let na=a.w-a.z;
    let nb=b.w-b.z;
    if na<=0.&&nb<=0.{
        return StrokePoint(vec4f(0.,0.,-1.,1.),vec2f(0.),vec2f(0.),vec4f(0.));
    }
    if na<0.{a=mix(a,b,clamp(-na/max(.000001,nb-na),0.,1.));}
    if nb<0.{b=mix(b,a,clamp(-nb/max(.000001,na-nb),0.,1.));}
    let delta=(b.xy/b.w-a.xy/a.w)*f.screen.xy*.5;
    let extent=length(delta);
    let tangent=select(vec2f(1.,0.),delta/max(.00001,extent),extent>.00001);
    let axis=vec2f(-tangent.y,tangent.x);
    let end=vertex==1u||vertex==2u||vertex==4u;
    let high=vertex==2u||vertex>=4u;
    let radius=line.a.w;
    let offset=vec2f(select(-1.,1.,end),select(-1.,1.,high))*(radius+1.);
    var p=select(a,b,end);
    let shift=(tangent*offset.x+axis*offset.y)*2.*p.w/f.screen.xy;
    p=vec4f(p.xy+shift,p.zw);
    return StrokePoint(p,(offset+vec2f(select(0.,extent,end),0.))*p.w,vec2f(extent,radius),line.color);
}
@fragment fn paint(v:StrokePoint)->@location(0) vec4f{
    let local=v.local*v.p.w;
    let spine=vec2f(clamp(local.x,0.,v.size.x),0.);
    let distance_to_edge=length(local-spine)-v.size.y;
    let weight=1.-smoothstep(-.58,.58,distance_to_edge);
    if weight<.01{discard;}
    let z=textureLoad(observed,vec2u(v.p.xy),0);
    let hidden=f.mask.w==0u&&v.p.z<z-max(.000001,.003*z);
    if hidden&&v.size.x>9.&&fract(local.x/9.)>.63{discard;}
    return vec4f(v.color.rgb,v.color.a*weight*select(1.,.72,hidden));
}
