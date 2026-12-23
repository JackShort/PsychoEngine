// Shared between the opaque renderer, irradiance updates and GPU scene queries.
// World metres, normalized normal, light vector pointing towards the source.
fn oe_sun_tap(near:bool,uv:vec2f,z:f32)->f32{
    if near{return textureSampleCompareLevel(oe_shadow_a,oe_shadow_compare,uv,z);}
    return textureSampleCompareLevel(oe_shadow_b,oe_shadow_compare,uv,z);
}
fn oe_sun_cascade_sample(near:bool,p:vec3f,n:vec3f,sun:vec3f,wide:bool,
                         clip:mat4x4f,spacing:f32)->f32{
    let ndl=clamp(dot(n,sun),0.,1.);
    let q=p+n*(.68-.44*ndl)*spacing+sun*spacing*.34;
    let coord=clip*vec4f(q,1.);
    let uv=coord.xy/max(coord.w,.000001)*vec2f(.5,-.5)+.5;
    if any(uv<vec2f(.002))||any(uv>vec2f(.998))||coord.z<0.||coord.z>1.{return 1.;}
    if !wide{return oe_sun_tap(near,uv,coord.z);}
    // 22.5-degree rotated 4-tap PCF disk with hardware bilinear comparison (16 depth taps).
    let inv=vec2f(1.)/vec2f(textureDimensions(oe_shadow_a));
    let r=1.15*inv;
    let d0=vec2f(.3827,-.9239)*r;
    let d1=vec2f(.9239,.3827)*r;
    let a=oe_sun_tap(near,uv+d0,coord.z);
    let b=oe_sun_tap(near,uv-d0,coord.z);
    let c=oe_sun_tap(near,uv+d1,coord.z);
    let e=oe_sun_tap(near,uv-d1,coord.z);
    return (a+b+c+e)*.25;
}
fn oe_cascade_visibility(p:vec3f,n:vec3f,sun:vec3f,wide:bool,
                          clipA:mat4x4f,clipB:mat4x4f,pitch:vec2f)->f32{
    let near_ndc=(clipA*vec4f(p,1.)).xy;
    let edge=max(abs(near_ndc.x),abs(near_ndc.y));
    if edge<.88{
        return oe_sun_cascade_sample(true,p,n,sun,wide,clipA,pitch.x);
    }
    if edge>=.985{
        return oe_sun_cascade_sample(false,p,n,sun,wide,clipB,pitch.y);
    }
    let a=oe_sun_cascade_sample(true,p,n,sun,wide,clipA,pitch.x);
    let b=oe_sun_cascade_sample(false,p,n,sun,wide,clipB,pitch.y);
    return mix(a,b,smoothstep(.88,.985,edge));
}
