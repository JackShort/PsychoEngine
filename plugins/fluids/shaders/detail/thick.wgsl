// Contents along a light ray: smoke for gas, filled volume for liquid.
fn thick(g:Grid,x:vec3f) -> f32 {
    if (g.kind==1u){return tap(sa,g,x).x;}
    return 1.6*smoothstep(.2,.6,surfaceAt(g,x));
}
