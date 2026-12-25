fn black_body(kelvin:f32)->vec3f{
 let x=clamp((kelvin-500.)/40.,0.,254.);let i=u32(x);
 return mix(body[i].rgb,body[i+1u].rgb,fract(x))*view.fire.x;
}
// Light given off in a metre. Young soot and dark smoke glow alike.
fn glow(g:vec4f)->vec3f{
 let dark=1.-dot(view.smoke.rgb,vec3f(1./3.));
 let soot=view.smoke.w*(g.w+g.x*dark);
 if soot<=0.||g.y<250.{return vec3f(0.);}
 return soot*black_body(g.y+view.fire.y+view.fire.z);
}
