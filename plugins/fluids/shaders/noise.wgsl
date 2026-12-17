fn hash3(x:vec3f) -> f32 {
    var p=fract(x*vec3f(.1031,.1030,.0973));
    p+=dot(p,p.yzx+33.33);
    return fract((p.x+p.y)*p.z);
}
fn noise(x:vec3f) -> f32 {
    let i=floor(x);
    let a=fract(x);
    let w=a*a*(3.-2.*a);
    let u=vec3f(1,0,0);
    let v=vec3f(0,1,0);
    let r=vec3f(0,0,1);
    return mix(mix(mix(hash3(i),hash3(i+u),w.x),mix(hash3(i+v),hash3(i+u+v),w.x),w.y),
               mix(mix(hash3(i+r),hash3(i+r+u),w.x),mix(hash3(i+r+v),hash3(i+r+u+v),w.x),w.y),w.z);
}
fn fractal(p:vec3f) -> f32 {return .61*noise(p)+.275*noise(p.zxy*2.14+7.)+.115*noise(p.yzx*4.98-3.);}
