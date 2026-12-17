// Surface reflection and diffuse illumination share the same visibility.
fn liquidLight(p:vec3f,n:vec3f,ray:vec3f,rough:f32) -> Illumination {
    let reflected=reflect(ray,n);
    let power=mix(520.,18.,rough);
    let sunlight=oe.direct.rgb*oe_shadow_visibility(p,n);
    let lobe=pow(max(0.,dot(reflected,oe.sun.xyz)),power);
    var result=Illumination(sunlight*max(.08,dot(n,oe.sun.xyz)),sunlight*lobe);
    return result;
}
// Directional scattering is already present in the compute result. Remove
// just its shadowed fraction. Heat, fire and the dome remain independent.
// Two atmosphere samples straddle the opacity-weighted centre of the plume.
fn gasLight(b:u32,lane:u32,ray:vec3f,stop:f32,terms:vec4f) -> vec3f {
    if (terms.w<.0003) {return vec3f();}
    let d=clamp(terms.y/terms.w,.001,stop);
    let spread=max(0.,terms.z/terms.w);
    let nearPoint=oe.eye.xyz+ray*max(.001,d-spread);
    let farPoint=oe.eye.xyz+ray*min(stop,d+spread);
    let visibility=.5*(oe_shadow_visibility(nearPoint,oe.sun.xyz)+oe_shadow_visibility(farPoint,oe.sun.xyz));
    let albedo=flow[b+5u].rgb*flow[b+7u].z;
    let phase=.65+.58*pow(max(dot(ray,oe.sun.xyz),0.),5.);
    let loss=(1.-visibility)*.31*phase*terms.x*max(vec3f(0.),oe.direct.rgb);
    return -albedo*loss;
}
