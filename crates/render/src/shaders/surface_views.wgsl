// What the views of a mesh compute alike in the real-time renderer
// (diagnostic_surface.wgsl) and in the path tracer (path_trace.wgsl).
// How position moves along +U and along -V, up the image, from what the two do
// across the pixel. Zero where the coordinates have no area.
fn view_along(dx:vec3f,dy:vec3f,s:vec2f,t:vec2f)->mat2x3f{
    let area=s.x*t.y-s.y*t.x;
    if abs(area)<1e-20{return mat2x3f(vec3f(0.),vec3f(0.));}
    let side=sign(area);
    return mat2x3f((dx*t.y-dy*s.y)*side,(dx*t.x-dy*s.x)*side);
}
fn view_unit(v:vec3f)->vec3f{return v*inverseSqrt(max(dot(v,v),1e-30));}
// Matte clay under a high lamp, a low one and a rim: smooth shapes shade
// smoothly, and a dent or a pinch breaks the gradient. `n` is seen from +Z.
fn view_clay(n:vec3f)->vec3f{
    let key=view_unit(vec3f(-.45,.65,.6));
    let fill=view_unit(vec3f(.75,-.3,.45));
    var c=vec3f(.034,.031,.03)+vec3f(.46,.41,.37)*pow(sat(dot(n,key)*.85+.15),1.6);
    c+=vec3f(.05,.06,.078)*sat(dot(n,fill));
    c+=vec3f(.42)*pow(sat(dot(n,view_unit(key+vec3f(0.,0.,1.)))),48.);
    return c*mix(.45,1.,smoothstep(0.,.45,n.z));
}
// The clay from `eye`, a direction to the camera, whose picture has `up` upward.
fn view_matcap(n:vec3f,eye:vec3f,up:vec3f)->vec3f{
    let x=view_unit(cross(view_unit(up),eye));
    let seen=select(n,-n,dot(n,eye)<0.);
    return view_clay(vec3f(dot(seen,x),dot(seen,cross(eye,x)),dot(seen,eye)));
}
// The frame that a normal map is read in, and the sign that the texture
// coordinates ask for. The two signs differ where a mesh stores a wrong one.
struct ViewFrame{tangent:vec3f,hand:f32,turn:f32,stored:f32}
fn view_frame(n:vec3f,tangent:vec4f,stored:bool,dx:vec3f,dy:vec3f,s:vec2f,t:vec2f)->ViewFrame{
    let along=view_along(dx,dy,s,t);
    let turn=sign(dot(cross(n,along[0]),along[1]));
    if stored{return ViewFrame(view_unit(tangent.xyz-n*dot(tangent.xyz,n)),sign(tangent.w),turn,1.);}
    return ViewFrame(view_unit(along[0]-n*dot(along[0],n)),turn,turn,0.);
}
