// Shared between the opaque renderer, irradiance updates and GPU scene queries.
// World metres, normalized normal, light vector pointing towards the source.
fn oe_sun_tap(near:bool,uv:vec2f,z:f32)->f32{
    if near{return textureSampleCompareLevel(oe_shadow_a,oe_shadow_compare,uv,z);}
    return textureSampleCompareLevel(oe_shadow_b,oe_shadow_compare,uv,z);
}
fn oe_cascade_visibility(p:vec3f,n:vec3f,sun:vec3f,wide:bool,
                          clipA:mat4x4f,clipB:mat4x4f,pitch:vec2f)->f32{
    let near=all(abs((clipA*vec4f(p,1.)).xy)<vec2f(.985));
    let spacing=select(pitch.y,pitch.x,near);
    let q=p+n*(.77-.46*clamp(dot(n,sun),0.,1.))*spacing+sun*spacing*.43;
    let coord=select(clipB*vec4f(q,1.),clipA*vec4f(q,1.),near);
    let uv=coord.xy/max(coord.w,.000001)*vec2f(.5,-.5)+.5;
    if any(uv<vec2f(.002))||any(uv>vec2f(.998))||coord.z<0.||coord.z>1.{return 1.;}
    if !wide{return oe_sun_tap(near,uv,coord.z);}
    let d=.61*(vec2f(1.)/vec2f(textureDimensions(oe_shadow_a)));
    let a=oe_sun_tap(near,uv-d,coord.z);
    let b=oe_sun_tap(near,uv+vec2f(d.x,-d.y),coord.z);
    let c=oe_sun_tap(near,uv+vec2f(-d.x,d.y),coord.z);
    let e=oe_sun_tap(near,uv+d,coord.z);
    return (a+b+c+e)*.25;
}
